//! Moteur de tailles récursives.
//!
//! Principe : « périmé mais immédiat, puis revalidé ».
//!  - chaque dossier est identifié par une clé 64 bits chaînée depuis la racine
//!    (`clé(enfant) = hash(clé(parent), nom)`), ce qui évite de fabriquer ou de
//!    stocker le moindre chemin pendant le parcours : 32 octets par dossier ;
//!  - la table est un fichier trié, projeté en mémoire : on n'y charge que les
//!    pages consultées, et seuls les changements vivent dans une table ;
//!  - les dossiers *affichés* sont revérifiés en priorité, puis à un rythme
//!    proportionnel à leur coût (~1 % de CPU au plus) ;
//!  - le dossier personnel complet est revérifié en tâche de fond, en priorité
//!    CPU et disque « idle ».
//!
//! Aucun droit root, aucun démon, aucun watch inotify par dossier.

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use rustix::fs::{openat, AtFlags, FileType, Mode, OFlags, CWD};
#[cfg(not(target_os = "macos"))]
use rustix::fs::{statx, RawDir, StatxFlags};
#[cfg(not(target_os = "macos"))]
use std::cell::Cell;
use std::ffi::{CString, OsStr};
use std::hash::Hasher;
use std::io::{Read, Write};
#[cfg(not(target_os = "macos"))]
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub type Key = u64;
const ROOT: Key = 0x51_7c_c1_b7_27_22_0a_95;
const MAGIC: &[u8; 8] = b"ACSIZES3";

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Dir {
    pub size: u64,
    pub files: u32,
    pub dirs: u32,
    /// Date de dernière vérification (secondes epoch).
    pub seen: u32,
    /// Sous-dossiers illisibles (droits) : la taille est alors un minimum.
    pub denied: u32,
}

impl Dir {
    fn same(&self, o: &Dir) -> bool {
        (self.size, self.files, self.dirs, self.denied) == (o.size, o.files, o.dirs, o.denied)
    }
    fn add(&mut self, o: &Dir) {
        self.size += o.size;
        self.files = self.files.saturating_add(o.files);
        self.dirs = self.dirs.saturating_add(o.dirs);
        self.denied = self.denied.saturating_add(o.denied);
    }
}

pub fn child_key(parent: Key, name: &[u8]) -> Key {
    let mut h = FxHasher::with_seed(parent as usize);
    h.write(name);
    h.finish()
}

pub fn path_key(p: &Path) -> Key {
    p.components().fold(ROOT, |k, c| match c {
        Component::Normal(n) => child_key(k, n.as_bytes()),
        _ => k,
    })
}

pub fn now() -> u32 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0)
}

// ------------------------------------------------------------------ parcours

struct Walk<'a> {
    skip: &'a FxHashSet<Key>,
    cancel: &'a AtomicBool,
    live: &'a AtomicU64,
    /// Une case par thread du pool : jamais de contention en pratique.
    out: Vec<Mutex<Vec<(Key, Dir)>>>,
    stamp: u32,
}

#[cfg(not(target_os = "macos"))]
const BUF: usize = 64 * 1024;
#[cfg(not(target_os = "macos"))]
thread_local! {
    static SCRATCH: Cell<Vec<MaybeUninit<u8>>> = const { Cell::new(Vec::new()) };
}

fn open_dir(at: impl AsFd, name: &std::ffi::CStr) -> rustix::io::Result<OwnedFd> {
    openat(at, name, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
}

impl Walk<'_> {
    /// Ce que contient ce dossier-ci : compte les fichiers, note les sous-dossiers.
    #[inline(always)]
    #[cfg(not(target_os = "macos"))]
    fn files(&self, fd: &OwnedFd, key: Key, tot: &mut Dir, subs: &mut Vec<(CString, Key)>) {
        let mut buf = SCRATCH.take();
        if buf.is_empty() {
            buf.resize(BUF, MaybeUninit::uninit());
        }
        let mut it = RawDir::new(fd, &mut buf);
        while let Some(e) = it.next() {
            let Ok(e) = e else { break };
            let name = e.file_name();
            let b = name.to_bytes();
            if b == b"." || b == b".." {
                continue;
            }
            let mut ty = e.file_type();
            let mut size = None;
            if matches!(ty, FileType::RegularFile | FileType::Unknown) {
                let want = StatxFlags::SIZE | StatxFlags::TYPE;
                if let Ok(st) = statx(fd, name, AtFlags::SYMLINK_NOFOLLOW | AtFlags::STATX_DONT_SYNC, want) {
                    ty = FileType::from_raw_mode(st.stx_mode as _);
                    size = Some(st.stx_size);
                }
            }
            if ty == FileType::Directory {
                let k = child_key(key, b);
                if !self.skip.contains(&k) {
                    subs.push((name.to_owned(), k));
                }
            } else {
                tot.files += 1;
                if ty == FileType::RegularFile {
                    tot.size += size.unwrap_or(0);
                }
            }
        }
        drop(it);
        SCRATCH.set(buf);
    }

    #[cfg(target_os = "macos")]
    fn files(&self, fd: &OwnedFd, key: Key, tot: &mut Dir, subs: &mut Vec<(CString, Key)>) {
        let Ok(it) = rustix::fs::Dir::read_from(fd) else { return };
        for e in it {
            let Ok(e) = e else { break };
            let (name, mut ty) = (e.file_name(), e.file_type());
            let b = name.to_bytes();
            if b == b"." || b == b".." {
                continue;
            }
            let mut size = 0;
            if matches!(ty, FileType::RegularFile | FileType::Unknown) && let Ok(st) = rustix::fs::statat(fd, name, AtFlags::SYMLINK_NOFOLLOW) {
                (ty, size) = (FileType::from_raw_mode(st.st_mode), st.st_size as u64);
            }
            if ty == FileType::Directory {
                let k = child_key(key, b);
                if !self.skip.contains(&k) {
                    subs.push((name.to_owned(), k));
                }
            } else {
                tot.files += 1;
                tot.size += if ty == FileType::RegularFile { size } else { 0 };
            }
        }
    }

    fn dir(&self, fd: OwnedFd, key: Key) -> Dir {
        let mut tot = Dir { seen: self.stamp, ..Default::default() };
        let mut subs: Vec<(CString, Key)> = Vec::new();

        self.files(&fd, key, &mut tot, &mut subs);
        self.live.fetch_add(tot.size, Relaxed);

        if !self.cancel.load(Relaxed) {
            let one = |(name, k): &(CString, Key)| -> Dir {
                if self.cancel.load(Relaxed) {
                    return Dir::default();
                }
                let mut d = match open_dir(&fd, name) {
                    Ok(f) => self.dir(f, *k),
                    Err(_) => Dir { denied: 1, ..Default::default() },
                };
                d.dirs += 1; // vu du parent, le dossier compte lui-même
                d
            };
            let sum = |mut a: Dir, b: Dir| {
                a.add(&b);
                a
            };
            let s = if subs.len() < 2 {
                subs.iter().map(one).fold(Dir::default(), sum)
            } else {
                subs.par_iter().map(one).reduce(Dir::default, sum)
            };
            tot.add(&s);
        }
        let slot = rayon::current_thread_index().unwrap_or(0) % self.out.len();
        self.out[slot].lock().unwrap().push((key, tot));
        tot
    }
}

type Found = (Dir, Vec<Vec<(Key, Dir)>>);

fn scan(pool: &rayon::ThreadPool, path: &Path, skip: &FxHashSet<Key>, cancel: &AtomicBool, live: &AtomicU64) -> Option<Found> {
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    let key = path_key(path);
    if skip.contains(&key) {
        return None;
    }
    let w = Walk {
        skip,
        cancel,
        live,
        out: (0..pool.current_num_threads()).map(|_| Mutex::new(Vec::new())).collect(),
        stamp: now(),
    };
    let tot = match open_dir(CWD, &c) {
        Ok(fd) => pool.install(|| w.dir(fd, key)),
        Err(rustix::io::Errno::NOENT) => return None,
        Err(_) => {
            let d = Dir { denied: 1, seen: w.stamp, ..Default::default() };
            return Some((d, vec![vec![(key, d)]]));
        }
    };
    (!cancel.load(Relaxed)).then(|| (tot, w.out.into_iter().map(|m| m.into_inner().unwrap()).collect()))
}

#[cfg(target_os = "macos")]
fn read_skips() -> Arc<FxHashSet<Key>> {
    static LAST: Mutex<Option<(Instant, Arc<FxHashSet<Key>>)>> = Mutex::new(None);
    let mut l = LAST.lock().unwrap();
    if let Some((_, s)) = l.as_ref().filter(|x| x.0.elapsed() < Duration::from_millis(500)) {
        return s.clone();
    }
    let s = Arc::new(crate::mac::skipped().iter().map(|p| path_key(p)).collect::<FxHashSet<_>>());
    *l = Some((Instant::now(), s.clone()));
    s
}

/// Points de montage à ne jamais traverser : pseudo-systèmes et réseau.
/// Le noyau signale tout montage : la table n'est relue que dans ce cas.
#[cfg(not(target_os = "macos"))]
fn read_skips() -> Arc<FxHashSet<Key>> {
    static TABLE: Mutex<Option<(std::fs::File, Arc<FxHashSet<Key>>)>> = Mutex::new(None);
    let mut t = TABLE.lock().unwrap();
    if let Some((f, s)) = &*t {
        let mut p = libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(f), events: libc::POLLPRI, revents: 0 };
        // SAFETY : un seul descripteur, ouvert tant que `t` le tient.
        if unsafe { libc::poll(&mut p, 1, 0) } == 0 {
            return s.clone();
        }
    }
    let Ok(mut f) = std::fs::File::open("/proc/self/mountinfo") else { return Arc::new(parse_skips("")) };
    let mut b = vec![];
    let _ = f.read_to_end(&mut b);
    let s = Arc::new(parse_skips(&String::from_utf8_lossy(&b)));
    *t = Some((f, s.clone()));
    s
}

#[cfg(not(target_os = "macos"))]
fn parse_skips(table: &str) -> FxHashSet<Key> {
    const LOCAL: &[&str] = &[
        "btrfs", "ext2", "ext3", "ext4", "xfs", "f2fs", "vfat", "exfat", "ntfs", "ntfs3", "fuseblk", "zfs",
        "bcachefs", "tmpfs", "jfs", "hfsplus", "iso9660", "udf", "squashfs", "erofs", "overlay",
    ];
    let mut s = FxHashSet::default();
    for line in table.lines() {
        let Some((l, r)) = line.split_once(" - ") else { continue };
        let (Some(mp), Some(fs)) = (l.split(' ').nth(4), r.split(' ').next()) else { continue };
        if !LOCAL.contains(&fs) {
            s.insert(path_key(&crate::util::unescape_octal(mp)));
        }
    }
    for p in ["/proc", "/sys", "/dev", "/run"] {
        s.insert(path_key(Path::new(p)));
    }
    s
}

pub fn is_remote(p: &Path) -> bool {
    let s = read_skips();
    p.ancestors().any(|a| s.contains(&path_key(a)) && a != Path::new("/run"))
}

#[cfg(target_os = "macos")]
pub fn low_priority(_: i32, idle_io: bool) {
    crate::mac::low_priority(idle_io);
}

#[cfg(not(target_os = "macos"))]
pub fn low_priority(nice: i32, idle_io: bool) {
    // SAFETY : appels système simples, sur le thread courant uniquement.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, nice);
        if idle_io {
            libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13);
        }
    }
}

fn pool(name: &'static str, n: usize, nice: i32, idle: bool) -> rayon::ThreadPool {
    rayon::ThreadPoolBuilder::new()
        .num_threads(n)
        .thread_name(move |i| format!("{name}{i}"))
        .start_handler(move |_| low_priority(nice, idle))
        .stack_size(8 << 20)
        .build()
        .expect("pool")
}

// -------------------------------------------------------------------- moteur

/// Ce qu'un panneau affiche : ses sous-dossiers sont à tenir à jour.
#[derive(Default)]
struct Slot {
    dir: PathBuf,
    todo: Vec<PathBuf>,
    all: Vec<PathBuf>,
    started: Option<Instant>,
    next: Option<Instant>,
    /// Des tailles connues mais anciennes attendent une revérification.
    soon: bool,
}

/// Dossiers mesurés de front : beaucoup de petits occupent ainsi tous les fils.
const LOT: usize = 32;

/// Répit laissé à l'affichage avant de revérifier des tailles déjà connues.
const RESPITE: Duration = Duration::from_millis(400);

type Settle = (PathBuf, u64, u32, Vec<Key>);

#[derive(Default)]
struct Queue {
    slots: [Slot; 2],
    forced: Vec<PathBuf>,
    settles: Vec<Settle>,
    current: Option<(Vec<PathBuf>, Arc<AtomicBool>)>,
    active: bool,
    quit: bool,
}

impl Queue {
    /// Plus pressé que le lot du panneau `of` : Espace, ou le premier panneau.
    fn urgent(&self, of: Option<usize>) -> bool {
        of.is_some_and(|s| !self.forced.is_empty() || (s == 1 && !self.slots[0].todo.is_empty()))
    }
}

pub struct Index {
    map: RwLock<Table>,
    /// Une seule écriture du fichier à la fois.
    saving: Mutex<()>,
    queue: Mutex<Queue>,
    cv: Condvar,
    live: RwLock<FxHashMap<Key, Arc<AtomicU64>>>,
    pub version: AtomicU64,
    /// Un parcours de fond est en cours.
    pub sweeping: AtomicBool,
    quit: AtomicBool,
    dirty: AtomicBool,
    /// Un gros parcours a laissé de la mémoire à rendre.
    messy: AtomicBool,
    file: PathBuf,
    home: PathBuf,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Index {
    pub fn start(map: Table, file: PathBuf, home: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        let ix = Arc::new(Index {
            map: RwLock::new(map),
            saving: Mutex::new(()),
            queue: Mutex::new(Queue { active: true, ..Default::default() }),
            cv: Condvar::new(),
            live: Default::default(),
            version: AtomicU64::new(1),
            sweeping: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            messy: AtomicBool::new(false),
            file,
            home,
            wake: Box::new(wake),
        });
        let a = ix.clone();
        std::thread::Builder::new().name("tailles".into()).spawn(move || a.foreground()).unwrap();
        let b = ix.clone();
        std::thread::Builder::new().name("balayage".into()).spawn(move || b.background()).unwrap();
        let c = ix.clone();
        std::thread::Builder::new().name("recalage".into()).spawn(move || c.settler()).unwrap();
        ix
    }

    pub fn get(&self, k: Key) -> Option<Dir> {
        self.map.read().unwrap().get(k)
    }

    /// Taille en cours d'accumulation d'un dossier jamais mesuré.
    pub fn live(&self, k: Key) -> Option<u64> {
        self.live.read().unwrap().get(&k).map(|a| a.load(Relaxed))
    }

    pub fn len(&self) -> usize {
        self.map.read().unwrap().len()
    }

    fn write(&self, path: &Path, d: Dir) {
        self.map.write().unwrap().news.insert(path_key(path), d);
    }

    /// Déclare ce qu'affiche le panneau `slot`.
    pub fn show(&self, slot: usize, dir: &Path, children: Vec<PathBuf>) {
        let fresh = now().saturating_sub(5);
        // Les inconnus tout de suite (dépilés par la fin, dans l'ordre affiché) ;
        // les connus sont déjà à l'écran, leur contrôle attendra.
        let (mut todo, mut soon, mut hot) = (vec![], false, vec![]);
        {
            let m = self.map.read().unwrap();
            for p in children.iter().rev() {
                let k = path_key(p);
                match m.get(k) {
                    None => todo.push(p.clone()),
                    Some(d) => {
                        soon |= d.seen < fresh;
                        if !m.news.contains_key(&k) && !m.hot.contains_key(&k) {
                            hot.push((k, d));
                        }
                    }
                }
            }
        }
        if !hot.is_empty() {
            let mut m = self.map.write().unwrap();
            if m.hot.len() + hot.len() > 8192 {
                m.hot = Default::default();
            }
            // Changé entre-temps : `news` passe toujours avant.
            m.hot.extend(hot);
        }
        let t = Instant::now();
        let mut q = self.queue.lock().unwrap();
        let s = &mut q.slots[slot];
        if s.dir == dir {
            // Simple relecture : ne pas repousser sans fin un contrôle prévu.
            let new: rustc_hash::FxHashSet<&PathBuf> = todo.iter().collect();
            let kids: rustc_hash::FxHashSet<&PathBuf> = children.iter().collect();
            let left: Vec<PathBuf> = s.todo.drain(..).filter(|p| !new.contains(p) && kids.contains(p)).collect();
            if !left.is_empty() {
                todo.splice(0..0, left);
            }
        } else {
            s.dir = dir.to_path_buf();
            s.next = None;
        }
        s.all = children;
        if todo.is_empty() {
            s.started = None;
            // Sur une simple relecture, le rythme prévu (selon le coût) tient.
            if soon && s.next.is_none() {
                s.next = Some(t + RESPITE);
            }
        } else {
            (s.started, s.next, s.soon) = (Some(t), None, soon);
        }
        // Déjà en cours de mesure : pas une seconde fois.
        if let Some((lot, _)) = q.current.as_ref().filter(|c| !c.1.load(Relaxed)) {
            todo.retain(|p| !lot.contains(p));
        }
        q.slots[slot].todo = todo;
        // Un calcul devenu inutile (on a changé de dossier) est interrompu.
        if let Some((lot, c)) = &q.current {
            let seen: FxHashSet<&PathBuf> = q.slots.iter().flat_map(|s| &s.all).chain(&q.forced).collect();
            if !lot.iter().any(|p| seen.contains(p)) {
                c.store(true, Relaxed);
            }
        }
        self.cv.notify_all();
    }

    /// Recalcul immédiat demandé explicitement (Espace).
    pub fn force(&self, paths: impl IntoIterator<Item = PathBuf>) {
        self.queue.lock().unwrap().forced.extend(paths);
        self.cv.notify_all();
    }

    pub fn set_active(&self, on: bool) {
        let mut q = self.queue.lock().unwrap();
        if q.active != on {
            q.active = on;
            self.cv.notify_all();
        }
    }

    pub fn shutdown(&self) {
        self.quit.store(true, Relaxed);
        {
            let mut q = self.queue.lock().unwrap();
            q.quit = true;
            if let Some((_, c)) = &q.current {
                c.store(true, Relaxed);
            }
        }
        self.cv.notify_all();
        self.save();
    }

    fn commit(&self, path: &Path, tot: Dir, found: Vec<Vec<(Key, Dir)>>) {
        let old = self.get(path_key(path));
        // Par petits lots : l'affichage, qui lit cette table, passe entre deux.
        let mut news = old.is_none_or(|o| !o.same(&tot));
        let mut n = 0;
        let n_all: usize = found.iter().map(Vec::len).sum();
        for lot in found.iter().flat_map(|v| v.chunks(512)) {
            // Presque tout est inchangé : on ne garde que les différences.
            let diff: Vec<(Key, Dir)> = {
                let m = self.map.read().unwrap();
                lot.iter().filter(|(k, d)| m.get(*k).is_none_or(|o| !o.same(d) || d.seen.saturating_sub(o.seen) > REFRESH)).copied().collect()
            };
            if !diff.is_empty() {
                news = true;
                self.map.write().unwrap().news.extend(diff);
            }
            n += lot.len();
            if n > 512 {
                n = 0;
                std::thread::sleep(Duration::from_micros(30));
            }
        }
        drop(found);
        self.write(path, tot);
        // Rien n'a changé : rien à redessiner, ni à réécrire.
        if news {
            self.dirty.store(true, Relaxed);
            // Un dossier inconnu dans un parent connu vient d'apparaître : il compte.
            ripple(&mut self.map.write().unwrap(), path, &old.unwrap_or_default(), &tot);
            self.version.fetch_add(1, Relaxed);
            (self.wake)();
        }
        if self.map.read().unwrap().news.len() > FOLD {
            self.save();
        }
        if n_all > 4096 {
            self.messy.store(true, Relaxed);
            self.cv.notify_all();
        }
    }

    /// Recale le total de `dir` d'après son contenu direct, déjà lu par un
    /// panneau : fichiers + sous-dossiers connus. Rien n'est relu sur disque.
    /// Sans effet tant qu'un sous-dossier reste inconnu.
    pub fn settle_later(&self, dir: &Path, own: u64, files: u32, subs: Vec<Key>) {
        let mut q = self.queue.lock().unwrap();
        q.settles.retain(|s| s.0 != dir);
        q.settles.push((dir.into(), own, files, subs));
        self.cv.notify_all();
    }

    fn settler(&self) {
        let mut q = self.queue.lock().unwrap();
        while !q.quit {
            let Some((dir, own, files, subs)) = q.settles.pop() else {
                q = self.cv.wait(q).unwrap();
                continue;
            };
            drop(q);
            self.settle(&dir, own, files, &subs);
            q = self.queue.lock().unwrap();
        }
    }

    fn settle(&self, dir: &Path, own: u64, files: u32, subs: &[Key]) {
        let k = path_key(dir);
        let mut tot = Dir { size: own, files, seen: now(), ..Default::default() };
        let old = {
            let m = self.map.read().unwrap();
            for s in subs {
                let Some(d) = m.get(*s) else { return };
                tot.add(&d);
                tot.dirs += 1;
            }
            m.get(k)
        };
        if old.is_some_and(|o| (o.size, o.files, o.dirs) == (tot.size, tot.files, tot.dirs)) {
            return;
        }
        let mut m = self.map.write().unwrap();
        m.news.insert(k, tot);
        ripple(&mut m, dir, &old.unwrap_or_default(), &tot);
        drop(m);
        self.dirty.store(true, Relaxed);
        self.version.fetch_add(1, Relaxed);
        (self.wake)();
    }

    fn foreground(&self) {
        // Un cœur reste toujours libre pour l'affichage.
        let make = || pool("taille-", crate::util::cores().saturating_sub(1).clamp(1, 8), 15, false);
        let mut crew: Option<rayon::ThreadPool> = None;
        let mut skips = read_skips();
        loop {
            let (lot, of, cancel) = {
                let mut q = self.queue.lock().unwrap();
                loop {
                    if q.quit {
                        return;
                    }
                    let mut of = None;
                    let mut lot: Vec<PathBuf> = q.forced.pop().into_iter().collect();
                    if lot.is_empty() {
                        let i = usize::from(q.slots[0].todo.is_empty());
                        of = Some(i);
                        let t = &mut q.slots[i].todo;
                        lot = t.split_off(t.len().saturating_sub(LOT));
                        lot.reverse();
                    }
                    if !lot.is_empty() {
                        let c = Arc::new(AtomicBool::new(false));
                        q.current = Some((lot.clone(), c.clone()));
                        break (lot, of, c);
                    }
                    // File vide : planifier la prochaine revérification.
                    let t = Instant::now();
                    let active = q.active;
                    let mut wait = Duration::from_secs(3600);
                    for s in &mut q.slots {
                        if s.all.is_empty() {
                            continue;
                        }
                        if let Some(st) = s.started.take() {
                            let cost = st.elapsed();
                            s.next = Some(if std::mem::take(&mut s.soon) { t + RESPITE } else { t + (cost * 100).clamp(Duration::from_secs(5), Duration::from_secs(1800)) });
                        }
                        let Some(nx) = s.next else { continue };
                        if nx <= t {
                            if active {
                                s.todo = s.all.iter().rev().cloned().collect();
                                s.started = Some(t);
                                wait = Duration::ZERO;
                            }
                        } else {
                            wait = wait.min(nx - t);
                        }
                    }
                    // Plus rien à calculer : c'est le moment, tout est libéré.
                    if !wait.is_zero() && self.messy.swap(false, Relaxed) {
                        drop(q);
                        // Leurs piles ont grossi en descendant dans les dossiers.
                        crew = None;
                        std::thread::sleep(Duration::from_millis(200));
                        tidy();
                        if let Some(f) = &self.map.read().unwrap().file {
                            f.forget();
                        }
                        q = self.queue.lock().unwrap();
                        continue;
                    }
                    if !wait.is_zero() {
                        q = self.cv.wait_timeout(q, wait).unwrap().0;
                    }
                    skips = read_skips();
                }
            };
            let crew = crew.get_or_insert_with(make);
            let (tx, rx) = std::sync::mpsc::channel();
            // Chaque taille s'affiche dès qu'elle est connue, sans attendre le lot.
            crew.in_place_scope(|s| {
                for path in &lot {
                    let (tx, skips, cancel, crew) = (tx.clone(), &skips, &cancel, &*crew);
                    s.spawn(move |_| {
                        // Pas commencé, et plus pressé attend : le remettre en file.
                        if let Some(i) = of {
                            let mut q = self.queue.lock().unwrap();
                            if q.urgent(of) {
                                let s = &mut q.slots[i];
                                if s.all.contains(path) && !s.todo.contains(path) {
                                    s.todo.push(path.clone());
                                }
                                return;
                            }
                        }
                        let key = path_key(path);
                        let live = Arc::new(AtomicU64::new(0));
                        let known = self.get(key).is_some();
                        if !known {
                            self.live.write().unwrap().insert(key, live.clone());
                        }
                        let r = scan(crew, path, skips, cancel, &live);
                        let _ = tx.send((path, known, r));
                    });
                }
                drop(tx);
                for (path, known, r) in rx {
                    if !known {
                        self.live.write().unwrap().remove(&path_key(path));
                    }
                    if let Some((tot, found)) = r {
                        self.commit(path, tot, found);
                    }
                }
            });
            self.queue.lock().unwrap().current = None;
        }
    }

    fn background(&self) {
        // Dort vraiment : réveillé par la fermeture, pas à la petite semaine.
        let pause = |d: Duration| {
            let end = Instant::now() + d;
            let mut q = self.queue.lock().unwrap();
            while !q.quit {
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return true;
                }
                q = self.cv.wait_timeout(q, left).unwrap().0;
            }
            false
        };
        let mut saved = Instant::now();
        if !pause(Duration::from_millis(1500)) {
            return;
        }
        // Le démarrage est fini : ce qu'il a libéré retourne au système.
        tidy();
        let key = path_key(&self.home);
        let marker = child_key(key, b"\0balayage"); // date du dernier balayage complet
        loop {
            let last = self.get(marker).map_or(0, |d| d.seen);
            let active = self.queue.lock().unwrap().active;
            if !active {
                tidy();
            }
            if active && now().saturating_sub(last) > 1800 {
                self.sweeping.store(true, Relaxed);
                (self.wake)();
                let r = scan(&pool("fond-", 2, 19, true), &self.home, &read_skips(), &self.quit, &AtomicU64::new(0));
                self.sweeping.store(false, Relaxed);
                if let Some((tot, mut found)) = r {
                    found.push(vec![(marker, Dir { seen: now(), ..Default::default() })]);
                    self.commit(&self.home, tot, found);
                    self.dirty.store(true, Relaxed);
                }
            }
            // La fermeture enregistre aussi : ceci ne protège que d'un plantage.
            if saved.elapsed() > Duration::from_secs(600) && self.dirty.swap(false, Relaxed) {
                saved = Instant::now();
                self.save();
            }
            if !pause(Duration::from_secs(60)) {
                return;
            }
        }
    }

    /// Fusionne le fichier et les changements, puis repart du nouveau fichier.
    fn save(&self) {
        let _one = self.saving.lock().unwrap();
        let (file, news) = {
            let m = self.map.read().unwrap();
            (m.file.clone(), m.sorted())
        };
        if merge(&self.file, file.as_deref(), &news).is_err() {
            return;
        }
        let Some(f) = open(&self.file) else { return };
        let mut m = self.map.write().unwrap();
        m.file = Some(Arc::new(f));
        // Ce qui a changé pendant l'écriture reste à écrire.
        for (k, d) in &news {
            if m.news.get(k) == Some(d) {
                m.news.remove(k);
                if let Some(h) = m.hot.get_mut(k) {
                    *h = *d;
                }
            }
        }
        m.news.shrink_to_fit();
    }
}

/// Au-delà, les changements rejoignent le fichier (1 Mo de table environ).
const FOLD: usize = 16 << 10;
/// Une date de contrôle plus vieille que cela est rafraîchie (10 jours) : les
/// entrées non revues depuis 60 jours sont oubliées.
const REFRESH: u32 = 10 * 86400;

/// Rend au système la mémoire libérée par un gros travail.
pub fn tidy() {
    // SAFETY : sans effet sur les blocs en service.
    #[cfg(not(target_os = "macos"))]
    unsafe { libc::malloc_trim(1 << 20) };
}

/// Tailles connues : un fichier trié par clé, et ce qui a changé depuis.
#[derive(Default)]
pub struct Table {
    file: Option<Arc<crate::theme::Map>>,
    news: FxHashMap<Key, Dir>,
    /// Copie de ce qui est affiché : relu à chaque image.
    hot: FxHashMap<Key, Dir>,
}

const HEAD: usize = 32;
const REC: usize = 32;

fn rec(r: &[u8]) -> (Key, Dir) {
    let u64at = |i: usize| u64::from_le_bytes(r[i..i + 8].try_into().unwrap());
    let u32at = |i: usize| u32::from_le_bytes(r[i..i + 4].try_into().unwrap());
    (u64at(0), Dir { size: u64at(8), files: u32at(16), dirs: u32at(20), seen: u32at(24), denied: u32at(28) })
}

fn body(m: &crate::theme::Map) -> &[u8] {
    &m.as_ref()[HEAD..]
}

/// Les clés sont des hachages, donc bien réparties : on devine la place, ce qui
/// ne touche qu'une page ou deux du fichier.
fn seek(b: &[u8], k: Key) -> Option<Dir> {
    let key = |i: usize| u64::from_le_bytes(b[i * REC..i * REC + 8].try_into().unwrap());
    let (mut lo, mut hi) = (0, b.len() / REC);
    let (mut a, mut z) = (0u64, u64::MAX);
    let mut turn = 0;
    while lo < hi {
        // Après quelques essais, dichotomie : jamais plus de 64 lectures.
        let i = if turn < 6 { lo + ((k - a) as u128 * (hi - lo) as u128 / ((z - a) as u128 + 1)) as usize } else { lo + (hi - lo) / 2 };
        turn += 1;
        let v = key(i);
        match v.cmp(&k) {
            std::cmp::Ordering::Equal => return Some(rec(&b[i * REC..(i + 1) * REC]).1),
            std::cmp::Ordering::Less => (lo, a) = (i + 1, v),
            std::cmp::Ordering::Greater => (hi, z) = (i, v),
        }
    }
    None
}

impl Table {
    pub fn get(&self, k: Key) -> Option<Dir> {
        self.news.get(&k).or_else(|| self.hot.get(&k)).copied().or_else(|| seek(body(self.file.as_ref()?), k))
    }

    /// À peu près : un dossier du fichier qui a changé compte deux fois.
    pub fn len(&self) -> usize {
        self.news.len() + self.file.as_ref().map_or(0, |f| body(f).len() / REC)
    }

    fn sorted(&self) -> Vec<(Key, Dir)> {
        let mut v: Vec<_> = self.news.iter().map(|(k, d)| (*k, *d)).collect();
        v.sort_unstable_by_key(|x| x.0);
        v
    }
}

/// Écrit à côté puis remplace : un autre ArchCommander garde l'ancien fichier.
fn merge(to: &Path, old: Option<&crate::theme::Map>, news: &[(Key, Dir)]) -> std::io::Result<()> {
    let limit = now().saturating_sub(60 * 86400);
    let tmp = to.with_extension(format!("tmp{}", std::process::id()));
    let run = || -> std::io::Result<()> {
        let mut w = std::io::BufWriter::with_capacity(64 << 10, std::fs::File::create(&tmp)?);
        let mut head = [0; HEAD];
        head[..8].copy_from_slice(MAGIC);
        w.write_all(&head)?;
        let mut put = |(k, d): (Key, Dir)| -> std::io::Result<()> {
            if d.seen <= limit {
                return Ok(());
            }
            w.write_all(&k.to_le_bytes())?;
            w.write_all(&d.size.to_le_bytes())?;
            for v in [d.files, d.dirs, d.seen, d.denied] {
                w.write_all(&v.to_le_bytes())?;
            }
            Ok(())
        };
        let mut n = news.iter().copied().peekable();
        for r in old.map_or(&[][..], body).chunks_exact(REC) {
            let r = rec(r);
            while let Some(x) = n.next_if(|x| x.0 < r.0) {
                put(x)?;
            }
            put(n.next_if(|x| x.0 == r.0).unwrap_or(r))?;
        }
        n.try_for_each(&mut put)?;
        w.flush()?;
        std::fs::rename(&tmp, to)
    };
    run().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

fn open(file: &Path) -> Option<crate::theme::Map> {
    let m = crate::theme::Map::open(file)?;
    let b = m.as_ref();
    (b.len() >= HEAD && b.starts_with(MAGIC) && (b.len() - HEAD) % REC == 0).then(|| m.sparse())
}

/// Les ancêtres déjà connus suivent la variation, sans être relus.
fn ripple(m: &mut Table, path: &Path, old: &Dir, new: &Dir) {
    for a in path.ancestors().skip(1) {
        let k = path_key(a);
        let Some(mut d) = m.get(k) else { break };
        d.size = (d.size + new.size).saturating_sub(old.size);
        d.files = (d.files + new.files).saturating_sub(old.files);
        d.dirs = (d.dirs + new.dirs).saturating_sub(old.dirs);
        m.news.insert(k, d);
    }
}

pub fn cached(file: &Path) -> Table {
    if let Some(m) = open(file) {
        return Table { file: Some(Arc::new(m)), ..Default::default() };
    }
    // Ancien format, non trié : converti une fois pour toutes.
    let Some(b) = std::fs::read(file).ok().filter(|b| b.starts_with(b"ACSIZES2") && (b.len() - 8) % REC == 0) else { return Table::default() };
    let mut v: Vec<_> = b[8..].chunks_exact(REC).map(rec).collect();
    v.sort_unstable_by_key(|x| x.0);
    v.dedup_by_key(|x| x.0);
    if merge(file, None, &v).is_err() {
        return Table { news: v.into_iter().collect(), ..Default::default() };
    }
    Table { file: open(file).map(Arc::new), ..Default::default() }
}

/// `archcommander --bench CHEMIN` : mesure brute du parcours.
pub fn bench(path: &OsStr) {
    let p = std::fs::canonicalize(path).expect("chemin");
    let skips = read_skips();
    for (name, n) in [("4 threads", 4), ("2 threads", 2), ("4 threads", 4)] {
        let pool = pool("bench", n, 0, false);
        let t = Instant::now();
        let (d, v) = scan(&pool, &p, &skips, &AtomicBool::new(false), &AtomicU64::new(0)).expect("scan");
        let n: usize = v.iter().map(Vec::len).sum();
        println!("{name}: {:?}  {} bytes, {} files, {} folders ({n} entries, {} unreadable)", t.elapsed(), d.size, d.files, d.dirs, d.denied);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(name: &str) -> PathBuf {
        let r = std::env::temp_dir().join(format!("ac-index-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&r);
        std::fs::create_dir_all(r.join("a/b/c")).unwrap();
        std::fs::create_dir_all(r.join("vide")).unwrap();
        std::fs::write(r.join("a/un"), vec![0; 100]).unwrap();
        std::fs::write(r.join("a/b/c/deux"), vec![0; 1000]).unwrap();
        std::os::unix::fs::symlink("/", r.join("a/lien")).unwrap();
        r
    }

    #[test]
    fn totaux_et_liens_non_suivis() {
        let r = tree("tot");
        let p = pool("t", 2, 0, false);
        let (d, v) = scan(&p, &r, &Default::default(), &AtomicBool::new(false), &AtomicU64::new(0)).unwrap();
        assert_eq!((d.size, d.files, d.dirs), (1100, 3, 4));
        let m: FxHashMap<_, _> = v.into_iter().flatten().collect();
        assert_eq!(m[&path_key(&r.join("a/b"))].size, 1000);
        assert_eq!(m[&path_key(&r.join("vide"))].size, 0);
        std::fs::remove_dir_all(r).unwrap();
    }

    #[test]
    fn propagation_et_persistance() {
        let r = tree("prop");
        let file = r.join("cache.bin");
        let ix = Index {
            map: Default::default(),
            saving: Default::default(),
            queue: Default::default(),
            cv: Condvar::new(),
            live: Default::default(),
            version: AtomicU64::new(0),
            sweeping: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            messy: AtomicBool::new(false),
            file: file.clone(),
            home: r.clone(),
            wake: Box::new(|| ()),
        };
        let p = pool("t", 2, 0, false);
        let go = |d: &Path| {
            let (t, f) = scan(&p, d, &Default::default(), &AtomicBool::new(false), &AtomicU64::new(0)).unwrap();
            ix.commit(d, t, f);
        };
        go(&r);
        std::fs::write(r.join("a/b/c/deux"), vec![0; 5000]).unwrap();
        go(&r.join("a/b"));
        assert_eq!(ix.get(path_key(&r)).unwrap().size, 5100);
        assert_eq!(ix.get(path_key(&r.join("a"))).unwrap().size, 5100);
        // Suppression vue par un panneau : « a » se recale sans parcours.
        ix.settle(&r.join("a/b"), 0, 0, &[]);
        assert_eq!(ix.get(path_key(&r)).unwrap().size, 100);
        ix.save();
        // Relu du disque : mêmes valeurs, et plus rien en mémoire.
        let (now, back) = (ix.map.read().unwrap(), cached(&file));
        assert!(now.news.is_empty() && now.len() == back.len() && back.len() == 5);
        for d in ["", "a", "a/b", "a/b/c", "vide"] {
            let k = path_key(&r.join(d));
            assert_eq!(now.get(k).unwrap(), back.get(k).unwrap());
        }
        drop(now);
        // Un changement par-dessus le fichier, puis une seconde écriture.
        std::fs::create_dir(r.join("vide/neuf")).unwrap();
        std::fs::write(r.join("vide/neuf/x"), vec![0; 7]).unwrap();
        go(&r.join("vide"));
        assert_eq!(ix.get(path_key(&r)).unwrap().size, 107);
        ix.save();
        let back = cached(&file);
        assert_eq!((back.len(), back.get(path_key(&r)).unwrap().size), (6, 107));
        assert_eq!(back.get(path_key(&r.join("rien"))), None);
        std::fs::remove_dir_all(r).unwrap();
    }

    /// Plusieurs lots, deux panneaux, relectures et Espace en plein calcul :
    /// chaque taille finit par arriver, et elle est juste.
    #[test]
    fn lots() {
        let r = std::env::temp_dir().join(format!("ac-index-lots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&r);
        let kids = |side: &str| (0..150).map(|i| r.join(side).join(i.to_string())).collect::<Vec<_>>();
        let (a, b) = (kids("a"), kids("b"));
        for (i, d) in a.iter().chain(&b).enumerate() {
            std::fs::create_dir_all(d.join("x/y")).unwrap();
            std::fs::write(d.join("x/y/f"), vec![0; i + 1]).unwrap();
        }
        for _ in 0..5 {
            let ix = Index::start(Default::default(), r.join("cache.bin"), r.join("rien"), || ());
            ix.show(1, &r.join("b"), b.clone());
            ix.show(0, &r.join("b"), b[..20].to_vec());
            ix.show(0, &r.join("a"), a.clone());
            for _ in 0..5 {
                ix.show(1, &r.join("b"), b.clone());
                ix.force([a[3].clone()]);
                std::thread::sleep(Duration::from_millis(1));
            }
            let t = Instant::now();
            for (i, d) in a.iter().chain(&b).enumerate() {
                let d = loop {
                    if let Some(d) = ix.get(path_key(d)) { break d }
                    assert!(t.elapsed() < Duration::from_secs(20), "{} jamais mesuré", d.display());
                    std::thread::sleep(Duration::from_millis(1));
                };
                assert_eq!((d.size, d.files, d.dirs), (i as u64 + 1, 1, 2));
            }
            ix.shutdown();
        }
        std::fs::remove_dir_all(r).unwrap();
    }
}

#[cfg(test)]
mod vitesse {
    use super::*;
    /// Mesure : table en mémoire contre fichier trié.
    #[test]
    #[ignore]
    fn lecture() {
        let f = std::env::temp_dir().join(format!("ac-vit-{}", std::process::id()));
        let v: Vec<_> = (0..263_000u64).map(|i| (child_key(ROOT, &i.to_le_bytes()), Dir { size: i, seen: now(), ..Default::default() })).collect();
        let mut s = v.clone();
        s.sort_unstable_by_key(|x| x.0);
        merge(&f, None, &s).unwrap();
        let t = cached(&f);
        let h: FxHashMap<_, _> = v.iter().copied().collect();
        for _ in 0..2 {
            let a = Instant::now();
            let x: u64 = v.iter().step_by(7).map(|(k, _)| t.get(*k).unwrap().size).sum();
            let b = Instant::now();
            let y: u64 = v.iter().step_by(7).map(|(k, _)| h[k].size).sum();
            let n = (v.len() / 7) as u128;
            println!("fichier {} ns, table {} ns", (b - a).as_nanos() / n, b.elapsed().as_nanos() / n);
            assert_eq!(x, y);
        }
        std::fs::remove_file(f).unwrap();
    }
}
