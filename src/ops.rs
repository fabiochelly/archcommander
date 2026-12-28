//! Copie, déplacement, suppression, archives : une tâche = un thread.
//!
//! Règles de sûreté :
//!  - une cible n'est jamais écrite en place : on remplit un fichier temporaire
//!    du même dossier, puis on le renomme ; une copie interrompue ne laisse donc
//!    jamais un fichier tronqué ni n'abîme l'ancien ;
//!  - rien n'est écrasé sans réponse explicite (RENAME_NOREPLACE) ;
//!  - la source d'un déplacement n'est supprimée qu'une fois la copie complète
//!    et confirmée par le disque d'arrivée ;
//!  - rien n'est supprimé là où un autre disque est monté : son contenu partirait.

use i18n::tr;
use crate::util::split_ext;
use rustix::fs::{RenameFlags, CWD};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[path = "undo.rs"]
pub mod undo;

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Answer {
    Overwrite,
    Older,
    Skip,
    Rename,
    Cancel,
}

pub struct Question {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub src_meta: (u64, i64),
    pub dst_meta: (u64, i64),
}

pub struct RootAsk {
    pub paths: Vec<PathBuf>,
    /// Refus du mot de passe précédent.
    pub refused: Option<String>,
    pub need: Need,
    /// Droits déjà obtenus : il ne manque que l'accord.
    pub live: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Need {
    Delete,
    /// Ils devaient aller à la corbeille, et seront supprimés pour de bon.
    Trash,
    Copy,
}

pub enum RootAnswer {
    Password(String),
    /// Avec les droits déjà obtenus.
    Go,
    Skip,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub enum Kind {
    /// `dest` : dossier d'accueil, ou nom final si `exact`.
    Copy { src: Vec<PathBuf>, dest: PathBuf, exact: bool, mv: bool, clobber: bool },
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    /// Racine de la corbeille.
    EmptyTrash(PathBuf),
    /// Éléments de la corbeille, à remettre d'où ils viennent.
    Restore(Vec<PathBuf>),
    Pack { base: PathBuf, list: Vec<(Vec<OsString>, PathBuf)>, level: u8, trash: bool },
    /// Extrait `members` (vide = tout) en retirant `strip` niveaux. `mv` les
    /// retire ensuite de l'archive.
    Unpack { archive: PathBuf, members: Vec<String>, strip: usize, dest: PathBuf, mv: bool },
    /// Archives entières, chacune dans ce dossier, ou à côté d'elle (`None`)
    /// dans un dossier neuf.
    UnpackAll(Vec<(PathBuf, Option<PathBuf>)>),
    Modify { archive: PathBuf, edits: Vec<Edit> },
    /// Défait ce qu'une tâche a fait.
    Undo { title: String, what: Vec<undo::Trace> },
}

/// Modification du contenu d'une archive ; les chemins sont ceux des membres.
#[derive(serde::Serialize, serde::Deserialize)]
pub enum Edit {
    Delete(Vec<String>),
    /// Copie `src` dans le dossier `into` ("" = racine), en remplaçant.
    Add { src: Vec<PathBuf>, into: String, mv: bool },
    /// Réintègre un fichier modifié sous ce nom exact.
    Put { file: PathBuf, member: String },
    Rename(Vec<(String, String)>),
    /// Dossier vide, ou fichier vide.
    New { member: String, dir: bool },
}

/// Deux modifications simultanées d'une archive se perdraient l'une l'autre.
static ARCHIVES: Mutex<()> = Mutex::new(());

pub struct Job {
    pub title: String,
    /// Suppression, corbeille ou vidage : proposer sudo a un sens.
    pub removes: bool,
    pub cancel: AtomicBool,
    pub paused: AtomicBool,
    pub total: AtomicU64,
    pub done: AtomicU64,
    /// Avancement en octets (sinon en éléments).
    pub bytes: bool,
    pub current: Mutex<String>,
    pub errors: Mutex<Vec<String>>,
    /// Chemins refusés pour cause de droits, pour proposer sudo.
    pub denied: Mutex<Vec<PathBuf>>,
    pub question: Mutex<Option<Question>>,
    /// Place insuffisante : octets à copier, octets libres.
    pub short: Mutex<Option<(u64, u64)>>,
    /// Temps passé à attendre un disque, en millisecondes.
    pub idle: AtomicU64,
    /// Éléments qui demandent les droits administrateur, avant d'y toucher.
    pub root: Mutex<Option<RootAsk>>,
    root_answer: Mutex<Option<RootAnswer>>,
    granting: Mutex<()>,
    answer: Mutex<Option<(Answer, bool)>>,
    cv: Condvar,
    /// Ce qui a été fait, pour Ctrl+Z.
    pub log: Mutex<Vec<undo::Trace>>,
    /// Une partie ne pourra pas être défaite.
    pub fixed: AtomicBool,
    pub finished: AtomicBool,
    pub started: Instant,
    /// À remesurer une fois la tâche finie.
    pub touched: Vec<PathBuf>,
}

/// Fils d'une tâche, d'après `mesure_fils`. Écrire ou supprimer sur btrfs : quatre,
/// au-delà ses verrous ralentissent tout (cinq fois plus lent à seize). Copier vers
/// un autre système de fichiers : huit, car lire un SSD y gagne encore.
fn threads(k: &Kind) -> usize {
    #[cfg(test)]
    if let n @ 1.. = tests::FILS.load(Relaxed) {
        return n;
    }
    // Un Mac n'a guère que des SSD : quatre fils partout.
    if cfg!(target_os = "macos") {
        return crate::util::cores().clamp(1, 4);
    }
    const BTRFS: i64 = 0x9123_683e;
    let far = if let Kind::Copy { dest, .. } = k {
        // La cible peut ne pas exister encore.
        dest.ancestors().find_map(|d| rustix::fs::statfs(d).ok()).is_some_and(|f| f.f_type as i64 != BTRFS)
    } else {
        false
    };
    crate::util::cores().clamp(1, if far { 8 } else { 4 })
}

impl Job {
    pub fn blank(bytes: bool) -> Job {
        Job {
            title: String::new(),
            removes: false,
            cancel: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            total: AtomicU64::new(0),
            done: AtomicU64::new(0),
            bytes,
            current: Default::default(),
            errors: Default::default(),
            denied: Default::default(),
            question: Mutex::new(None),
            short: Mutex::new(None),
            idle: AtomicU64::new(0),
            root: Mutex::new(None),
            root_answer: Mutex::new(None),
            granting: Mutex::new(()),
            answer: Mutex::new(None),
            cv: Condvar::new(),
            log: Default::default(),
            fixed: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            started: Instant::now(),
            touched: vec![],
        }
    }

    pub fn start(kind: Kind, wake: impl Fn() + Send + Sync + 'static) -> Arc<Job> {
        let n = |v: &[PathBuf]| match v {
            [one] => tr!("“{}”", one.file_name().unwrap_or_default().to_string_lossy()),
            _ => tr!("{} items", v.len()),
        };
        let (title, bytes, touched) = match &kind {
            Kind::Copy { src, dest, exact, mv, .. } => {
                let t = if *exact {
                    vec![dest.clone()]
                } else {
                    src.iter().filter_map(|s| s.file_name()).map(|f| dest.join(f)).collect()
                };
                (if *mv { tr!("Moving {} → {}", n(src), crate::util::tilde(dest)) } else { tr!("Copying {} → {}", n(src), crate::util::tilde(dest)) }, true, t)
            }
            Kind::Trash(v) => (tr!("Moving {} to the trash", n(v)), false, vec![]),
            Kind::Delete(v) => (tr!("Deleting {}", n(v)), false, vec![]),
            Kind::EmptyTrash(_) => (tr!("Emptying the trash").into(), false, vec![]),
            Kind::Restore(v) => (tr!("Restoring {}", n(v)), false, vec![]),
            Kind::Pack { list, .. } => match &list[..] {
                [(_, out)] => (tr!("Compressing to {}", crate::util::tilde(out)), false, vec![]),
                _ => (tr!("Compressing into {} archives", list.len()), false, vec![]),
            },
            Kind::UnpackAll(v) => {
                let a: Vec<PathBuf> = v.iter().map(|x| x.0.clone()).collect();
                (tr!("Extracting {}", n(&a)), false, v.iter().filter_map(|x| x.1.clone()).collect())
            }
            Kind::Unpack { archive, dest, .. } => {
                (tr!("Extracting {}", n(std::slice::from_ref(archive))), false, vec![dest.clone()])
            }
            Kind::Modify { archive, .. } => (tr!("Updating {}", n(std::slice::from_ref(archive))), false, vec![]),
            Kind::Undo { title, .. } => (tr!("Undo: {title}"), false, vec![]),
        };
        let removes = matches!(kind, Kind::Trash(_) | Kind::Delete(_) | Kind::EmptyTrash(_));
        let job = Arc::new(Job { title, touched, removes, ..Job::blank(bytes) });
        let j = job.clone();
        std::thread::Builder::new()
            .name("tache".into())
            .spawn(move || {
                let mut r = Runner::new(&j, &wake);
                // Un groupe de fils par tâche : l'affichage garde les siens.
                match rayon::ThreadPoolBuilder::new().num_threads(threads(&kind)).build() {
                    Ok(p) => p.install(|| r.run(kind)),
                    Err(_) => r.run(kind),
                }
                j.finished.store(true, Relaxed);
                wake();
            })
            .unwrap();
        job
    }

    pub fn reply(&self, a: Answer, all: bool) {
        *self.question.lock().unwrap() = None;
        *self.short.lock().unwrap() = None;
        *self.answer.lock().unwrap() = Some((a, all));
        self.cv.notify_all();
    }

    pub fn reply_root(&self, a: RootAnswer) {
        *self.root.lock().unwrap() = None;
        *self.root_answer.lock().unwrap() = Some(a);
        self.cv.notify_all();
    }

    pub fn stop(&self) {
        self.cancel.store(true, Relaxed);
        self.paused.store(false, Relaxed);
        *self.root.lock().unwrap() = None;
        self.reply(Answer::Cancel, true);
    }

    pub fn fraction(&self) -> Option<f32> {
        let t = self.total.load(Relaxed);
        (t > 0).then(|| (self.done.load(Relaxed) as f32 / t as f32).min(1.0))
    }
}

struct Runner<'a> {
    j: &'a Job,
    sticky: Option<Answer>,
    /// Au moins un élément a été laissé de côté.
    skipped: bool,
    /// Plusieurs archives de front : l'avancement compte les archives finies.
    many: bool,
    wake: &'a (dyn Fn() + Sync),
    /// Dernier réveil de l'affichage.
    woke: Mutex<Option<Instant>>,
    /// Couples de disques qui refusent (clone, copie par le noyau).
    refused: Mutex<[Vec<(u64, u64)>; 2]>,
    /// Disques déjà examinés, et leur nom s'ils sont lents.
    slow: Vec<((u64, Option<String>), Option<String>)>,
    turn: Turn,
    /// Déplacement entre disques : originaux à retirer une fois tout écrit.
    moved: Mutex<Vec<Moved>>,
    /// Disques d'arrivée, ouverts avant d'y écrire : c'est depuis là que le
    /// noyau signale les écritures ratées.
    disks: Mutex<Vec<(u64, File)>>,
    /// Les originaux seront supprimés : la copie doit être sûre.
    moving: bool,
    /// Ne rien noter pour Ctrl+Z : déjà compris dans ce qui est noté.
    quiet: bool,
    /// Mise en place depuis une archive ou la corbeille : créé, et non déplacé.
    fitting: bool,
}

/// Disques lents occupés par une copie, et laquelle.
static BUSY: (Mutex<Vec<(u64, String)>>, Condvar) = (Mutex::new(vec![]), Condvar::new());

/// Tour de la tâche sur les disques lents : deux copies de front vers une même
/// clé iraient moins vite que l'une après l'autre. Prend tout ou rien, pour que
/// deux tâches ne s'attendent jamais l'une l'autre.
struct Turn {
    id: u64,
    keys: Vec<String>,
    held: Mutex<bool>,
}

impl Turn {
    fn new() -> Turn {
        static N: AtomicU64 = AtomicU64::new(0);
        Turn { id: N.fetch_add(1, Relaxed), keys: vec![], held: Mutex::new(false) }
    }

    fn free(&self) {
        let mut held = self.held.lock().unwrap();
        if std::mem::take(&mut *held) {
            BUSY.0.lock().unwrap().retain(|b| b.0 != self.id);
            BUSY.1.notify_all();
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.free();
    }
}

/// Même disque, dont les copies partagent les données au lieu d'occuper de la place.
fn shared(a: &Path, b: &Path) -> bool {
    #[cfg(target_os = "macos")]
    return rustix::fs::statfs(a).is_ok_and(|s| s.f_fstypename.iter().map(|c| *c as u8).take(5).eq(*b"apfs\0")) && fs::metadata(a).ok().zip(fs::metadata(b).ok()).is_some_and(|(a, b)| a.dev() == b.dev());
    #[cfg(not(target_os = "macos"))]
    {
    const CLONE: [i64; 2] = [0x9123_683e, 0x5846_5342]; // btrfs, xfs
    match (rustix::fs::statfs(a), rustix::fs::statfs(b)) {
        // Les sous-volumes ont chacun leur numéro : comparer le disque lui-même.
        (Ok(a), Ok(b)) => CLONE.contains(&(a.f_type as i64)) && (a.f_type, a.f_blocks) == (b.f_type, b.f_blocks),
        _ => false,
    }
    }
}

/// Original déjà copié, tel qu'il était avant sa copie.
struct Moved {
    from: PathBuf,
    to: PathBuf,
    was: fs::Metadata,
}

type Res<T = ()> = io::Result<T>;

/// Dossier de travail caché, effacé quoi qu'il arrive.
struct WorkDir(PathBuf);

impl WorkDir {
    fn new(near: &Path) -> Res<WorkDir> {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = near.join(format!(".ac-{}-{}.d", std::process::id(), N.fetch_add(1, Relaxed)));
        fs::create_dir(&p)?;
        Ok(WorkDir(p))
    }
}
impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, tr!("cancelled"))
}

fn other(s: impl Into<String>) -> io::Error {
    io::Error::other(s.into())
}

/// Mot de passe effacé de la mémoire dès qu'il ne sert plus.
struct Secret(String);

impl Drop for Secret {
    fn drop(&mut self) {
        crate::dialogs::wipe(&mut self.0);
    }
}

/// Ce que répond un disque qui ne sait pas renommer sans écraser.
const NO_EXCL: rustix::io::Errno = if cfg!(target_os = "macos") { rustix::io::Errno::NOTSUP } else { rustix::io::Errno::NOSYS };

pub fn rename_noreplace(a: &Path, b: &Path) -> Res {
    match rustix::fs::renameat_with(CWD, a, CWD, b, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        // Système de fichiers sans RENAME_NOREPLACE (réseau, vieux FUSE).
        Err(e) if matches!(e, rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS) || e == NO_EXCL => {
            match fs::symlink_metadata(b) {
                Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(a, b),
                // Illisible n'est pas libre.
                Err(e) => Err(e),
            }
        }
        Err(e) => Err(e.into()),
    }
}

/// « photo.jpg » → « photo_1.jpg », premier nom libre.
pub fn free_name(p: &Path) -> PathBuf {
    let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (head, ext) = split_ext(&name);
    (1..)
        .map(|k| p.with_file_name(if ext.is_empty() { format!("{head}_{k}") } else { format!("{head}_{k}.{ext}") }))
        .find(|c| fs::symlink_metadata(c).is_err())
        .unwrap()
}

impl<'a> Runner<'a> {
    fn new(j: &'a Job, wake: &'a (dyn Fn() + Sync)) -> Runner<'a> {
        Runner { j, sticky: None, skipped: false, many: false, wake, woke: Mutex::new(None), refused: Default::default(), slow: vec![], turn: Turn::new(), moved: Default::default(), disks: Default::default(), moving: false, quiet: false, fitting: false }
    }

    /// Avant d'écrire dans le dossier `d` ce qui sera retiré ailleurs.
    fn watch(&self, d: &Path) -> Res {
        if !self.moving {
            return Ok(());
        }
        let dev = fs::metadata(d)?.dev();
        let mut v = self.disks.lock().unwrap();
        if !v.iter().any(|x| x.0 == dev) {
            v.push((dev, File::open(d)?));
        }
        Ok(())
    }

    /// Fin d'un déplacement, même interrompu : attend que les disques d'arrivée
    /// aient tout écrit, puis retire les originaux de ce qui est bien arrivé.
    fn settle(&mut self) {
        use rayon::prelude::*;
        self.moving = false;
        let (moved, disks) = (std::mem::take(self.moved.get_mut().unwrap()), std::mem::take(self.disks.get_mut().unwrap()));
        if moved.is_empty() {
            return;
        }
        *self.j.current.lock().unwrap() = tr!("writing to disk…").into();
        (self.wake)();
        for (_, f) in &disks {
            #[cfg(not(target_os = "macos"))]
            let r = rustix::fs::syncfs(f).map_err(io::Error::from);
            #[cfg(target_os = "macos")]
            let r = crate::mac::flush(f);
            if let Err(e) = r {
                // Même après une annulation, cela doit se savoir.
                self.j.errors.lock().unwrap().push(tr!("The destination disk did not confirm the write, the originals are kept: {}", explain(&e)));
                return;
            }
        }
        let (mut dirs, files): (Vec<_>, Vec<_>) = moved.into_iter().partition(|m| m.was.is_dir());
        files.par_iter().for_each(|m| {
            if let Err(e) = m.retire() {
                self.fail(&m.from, &e);
            }
        });
        // Les sous-dossiers d'abord.
        dirs.sort_by_key(|m| std::cmp::Reverse(m.from.components().count()));
        for m in dirs {
            if let Err(e) = leave(&m.from) {
                self.fail(&m.from, &e);
            }
        }
    }

    /// Copié : l'original partira avec les autres.
    fn done_with(&self, from: &Path, to: &Path, was: &fs::Metadata) -> Res {
        if self.moving {
            self.moved.lock().unwrap().push(Moved { from: from.into(), to: to.into(), was: was.clone() });
            return Ok(());
        }
        // Mise en place d'une archive extraite : l'original n'est qu'un temporaire.
        if was.is_dir() { leave(from) } else { fs::remove_file(from) }
    }

    fn check(&self) -> Res {
        while self.j.paused.load(Relaxed) && !self.j.cancel.load(Relaxed) {
            // En pause, laisser passer les autres.
            self.turn.free();
            std::thread::sleep(std::time::Duration::from_millis(80));
        }
        self.queue()?;
        if self.j.cancel.load(Relaxed) { Err(cancelled()) } else { Ok(()) }
    }

    /// Attend que les disques lents de cette tâche soient libres, et les prend.
    fn queue(&self) -> Res {
        let mine = &self.turn;
        if mine.keys.is_empty() {
            return Ok(());
        }
        let mut held = mine.held.lock().unwrap();
        if *held {
            return Ok(());
        }
        let t = Instant::now();
        let mut b = BUSY.0.lock().unwrap();
        while b.iter().any(|x| mine.keys.contains(&x.1)) {
            if self.j.cancel.load(Relaxed) {
                return Err(cancelled());
            }
            let mut c = self.j.current.lock().unwrap();
            let wait = tr!("waiting: another copy is using this disk");
            if *c != wait {
                *c = wait.into();
                (self.wake)();
            }
            drop(c);
            b = BUSY.1.wait_timeout(b, Duration::from_millis(200)).unwrap().0;
        }
        b.extend(mine.keys.iter().map(|k| (mine.id, k.clone())));
        *held = true;
        self.j.idle.fetch_add(t.elapsed().as_millis() as u64, Relaxed);
        Ok(())
    }

    /// Prévient s'il manque de la place à l'arrivée. L'utilisateur peut passer
    /// outre : des fichiers ignorés ou remplacés en demanderont moins.
    fn room(&self, need: u64, dest: &Path) -> Res {
        let Some(s) = dest.ancestors().find_map(|d| rustix::fs::statvfs(d).ok()).filter(|s| s.f_blocks > 0) else { return Ok(()) };
        let free = s.f_bavail * s.f_frsize;
        if need <= free {
            return Ok(());
        }
        *self.j.answer.lock().unwrap() = None;
        *self.j.short.lock().unwrap() = Some((need, free));
        if self.answer().0 == Answer::Cancel {
            self.j.cancel.store(true, Relaxed);
            return Err(cancelled());
        }
        Ok(())
    }

    /// Écarte, en le disant, ce qui contient un disque monté.
    fn unmounted(&self, v: Vec<PathBuf>) -> Vec<PathBuf> {
        let table = mounts();
        v.into_iter()
            .filter(|p| {
                let r = table.as_ref().map_err(|e| other(e.to_string())).and_then(|t| no_mount(p, t));
                if let Err(e) = &r {
                    self.fail(p, e);
                    self.j.done.fetch_add(1, Relaxed);
                }
                r.is_ok()
            })
            .collect()
    }

    /// Met de côté ce qui demande les droits administrateur et les demande
    /// **avant** de toucher à quoi que ce soit. Rend ce qui reste à traiter.
    fn as_root(&self, v: Vec<PathBuf>, trash: bool) -> Vec<PathBuf> {
        use rayon::prelude::*;
        let v = self.unmounted(v);
        let hard: Vec<bool> = v.par_iter().map(|p| needs_root(p, trash)).collect();
        let (mut mine, mut root) = (vec![], vec![]);
        for (p, h) in v.into_iter().zip(hard) {
            if h { root.push(p) } else { mine.push(p) }
        }
        if root.is_empty() {
            return mine;
        }
        let Some(admin) = self.grant(&root, if trash { Need::Trash } else { Need::Delete }) else {
            if self.j.cancel.load(Relaxed) {
                return vec![];
            }
            self.j.done.fetch_add(root.len() as u64, Relaxed);
            return mine;
        };
        self.j.fixed.store(true, Relaxed);
        for lot in root.chunks(400) {
            if self.check().is_err() {
                return vec![];
            }
            self.label(&lot[0]);
            let r = admin.run(&crate::admin::Step::Erase(lot.to_vec()));
            for p in lot {
                if fs::symlink_metadata(p).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
                    let _ = crate::special::info_of(p).map(fs::remove_file);
                } else {
                    let e = r.as_ref().err().map_or(tr!("still there").into(), |e| e.to_string());
                    self.fail(p, &other(e));
                }
                self.j.done.fetch_add(1, Relaxed);
            }
        }
        mine
    }

    /// Les droits administrateur, demandés s'il le faut. `None` : refusés.
    fn grant(&self, paths: &[PathBuf], need: Need) -> Option<Arc<crate::admin::Session>> {
        // Une question à la fois, même quand plusieurs archives avancent de front.
        let _one = self.j.granting.lock().unwrap();
        let mut refused = None;
        loop {
            let live = crate::admin::live();
            // Une copie n'a rien de plus à faire confirmer ; une suppression, si.
            if live.is_some() && need == Need::Copy {
                return live;
            }
            *self.j.root_answer.lock().unwrap() = None;
            *self.j.root.lock().unwrap() = Some(RootAsk { paths: paths.to_vec(), refused: refused.take(), need, live: live.is_some() });
            (self.wake)();
            let mut g = self.j.root_answer.lock().unwrap();
            let a = loop {
                if self.j.cancel.load(Relaxed) {
                    return None;
                }
                if let Some(a) = g.take() {
                    break a;
                }
                g = self.j.cv.wait_timeout(g, Duration::from_millis(300)).unwrap().0;
            };
            drop(g);
            match a {
                RootAnswer::Skip => return None,
                // Expirés entre-temps : redemander.
                RootAnswer::Go => match crate::admin::live() {
                    Some(s) => return Some(s),
                    None => continue,
                },
                RootAnswer::Password(w) => {
                    let w = Secret(w);
                    match crate::admin::open(&w.0) {
                        Ok(s) => return Some(s),
                        Err(e) => refused = Some(e.to_string()),
                    }
                }
            }
        }
    }

    /// Fait faire la copie en administrateur.
    fn elevated(&self, paths: &[PathBuf], k: Kind) -> Res {
        let Some(s) = self.grant(paths, Need::Copy) else {
            self.j.cancel.store(true, Relaxed);
            return Err(cancelled());
        };
        self.j.fixed.store(true, Relaxed);
        s.job(k, self.j, |q| self.reply_to(q), self.wake)
    }

    fn fail(&self, p: &Path, e: &io::Error) {
        // Plein une fois, plein pour la suite : un seul message, et on s'arrête.
        if matches!(e.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded) {
            if !self.j.cancel.swap(true, Relaxed) {
                self.j.errors.lock().unwrap().push(tr!("{}: {}. Stopped there; what was finished is kept.", crate::util::tilde(p), explain(e)));
            }
            return;
        }
        if self.j.cancel.load(Relaxed) {
            return;
        }
        if e.kind() == io::ErrorKind::PermissionDenied {
            self.j.denied.lock().unwrap().push(p.to_path_buf());
        }
        self.j.errors.lock().unwrap().push(tr!("{}: {}", crate::util::tilde(p), explain(e)));
    }

    fn run(&mut self, kind: Kind) {
        match kind {
            Kind::Copy { src, dest, exact, mv, clobber } => {
                // Un déplacement sur le même disque est un simple renommage :
                // ni octets à compter, ni place à trouver, ni disque à attendre.
                let into = if exact { dest.parent().unwrap_or(&dest).to_path_buf() } else { dest.clone() };
                let same = |s: &Path| matches!((fs::symlink_metadata(s), fs::metadata(&into)), (Ok(a), Ok(b)) if a.dev() == b.dev());
                let real: Vec<&PathBuf> = src.iter().filter(|s| !(mv && same(s))).collect();
                if !real.is_empty() {
                    let mut keys: Vec<String> = real.iter().map(|s| s.as_path()).chain(into.ancestors().find(|d| d.exists())).filter_map(|p| self.disk(p)).collect();
                    keys.sort();
                    keys.dedup();
                    self.turn.free();
                    self.turn.keys = keys;
                    if self.queue().is_err() {
                        return;
                    }
                }
                let mut heavy = 0;
                for s in &real {
                    let before = self.j.total.load(Relaxed);
                    self.count(s);
                    if !into.ancestors().find(|d| d.exists()).is_some_and(|d| shared(s, d)) {
                        heavy += self.j.total.load(Relaxed) - before;
                    }
                }
                // En administrateur, la question a déjà été posée par la fenêtre.
                if !crate::admin::acting() && self.room(heavy, &into).is_err() {
                    return;
                }
                let need = crate::admin::needed(&src, &dest, exact, mv);
                if !need.is_empty() {
                    self.j.total.store(0, Relaxed); // compté à nouveau de l'autre côté
                    if let Err(e) = self.elevated(&need, Kind::Copy { src, dest: dest.clone(), exact, mv, clobber }) {
                        self.fail(&dest, &e);
                    }
                    return;
                }
                if clobber {
                    self.sticky = Some(Answer::Overwrite);
                }
                self.moving = mv;
                for s in &src {
                    if self.check().is_err() {
                        break;
                    }
                    let Some(name) = s.file_name() else { continue };
                    let mut d = if exact { dest.clone() } else { dest.join(name) };
                    if d == *s {
                        if mv {
                            continue;
                        }
                        d = free_name(&d); // copie sur place : « nom_1 »
                    }
                    if let Err(e) = self.one(s, &d, mv) {
                        self.fail(s, &e);
                    }
                }
                self.settle();
            }
            Kind::Trash(v) | Kind::Delete(v) if v.is_empty() => {}
            Kind::Trash(v) => {
                self.j.total.store(v.len() as u64, Relaxed);
                for p in self.as_root(v, true) {
                    if self.check().is_err() {
                        break;
                    }
                    self.label(&p);
                    let ino = fs::symlink_metadata(&p).map_or(0, |m| m.ino());
                    match crate::special::throw(&p) {
                        Err(e) => {
                            let k = if parent_writable(&p) { io::ErrorKind::Other } else { io::ErrorKind::PermissionDenied };
                            self.fail(&p, &io::Error::new(k, e));
                        }
                        Ok(()) => self.note(undo::Trace::Trashed { at: p, ino }),
                    }
                    self.j.done.fetch_add(1, Relaxed);
                }
            }
            Kind::Delete(v) => {
                self.j.fixed.store(true, Relaxed);
                self.j.total.store(v.len() as u64, Relaxed);
                for p in self.as_root(v, false) {
                    if self.check().is_err() {
                        break;
                    }
                    self.label(&p);
                    match erase(&p) {
                        Err(e) => self.fail(&p, &e),
                        // Supprimé depuis la corbeille : sa fiche n'a plus d'objet.
                        Ok(()) => drop(crate::special::info_of(&p).map(fs::remove_file)),
                    }
                    self.j.done.fetch_add(1, Relaxed);
                }
            }
            Kind::EmptyTrash(root) => {
                let list = |d: PathBuf| -> Vec<PathBuf> { fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect() };
                let v = list(crate::special::files(&root));
                self.j.fixed.store(true, Relaxed);
                self.j.total.store(v.len() as u64, Relaxed);
                for p in self.as_root(v, false) {
                    if self.check().is_err() {
                        return;
                    }
                    self.label(&p);
                    match erase(&p) {
                        Err(e) => self.fail(&p, &e),
                        Ok(()) => drop(crate::special::info_of(&p).map(fs::remove_file)),
                    }
                    self.j.done.fetch_add(1, Relaxed);
                }
                // Fiches dont l'élément n'existe plus.
                for i in list(root.join("info")) {
                    let gone = i.file_stem().is_some_and(|n| fs::symlink_metadata(root.join("files").join(n)).is_err());
                    if gone && i.extension().is_some_and(|x| x == "trashinfo") {
                        let _ = fs::remove_file(i);
                    }
                }
                let _ = fs::remove_file(root.join("directorysizes"));
            }
            Kind::Restore(v) => {
                self.fitting = true;
                for p in v {
                    if self.check().is_err() {
                        break;
                    }
                    let to = match crate::special::origin(&p).and_then(|t| t.parent().map_or(Ok(()), fs::create_dir_all).map(|_| t)) {
                        Ok(t) => t,
                        Err(e) => {
                            self.fail(&p, &e);
                            continue;
                        }
                    };
                    self.run(Kind::Copy { src: vec![p.clone()], dest: to, exact: true, mv: true, clobber: false });
                    // Déplacé pour de bon, et non passé après une question.
                    if fs::symlink_metadata(&p).is_err() {
                        let _ = crate::special::info_of(&p).map(fs::remove_file);
                    }
                }
                self.fitting = false;
            }
            Kind::Undo { what, .. } => self.undo(what),
            Kind::Pack { base, list, level, trash } => {
                // 7-Zip et zstd occupent déjà plusieurs cœurs chacun.
                self.each(&list, 3, |me, (names, out)| {
                    // Relue en entier avant de se séparer des originaux.
                    // Et sur le disque pour de bon : une coupure de courant n'y change rien.
                    let check = |_| if trash { crate::archive::verify(out).map_err(other).and_then(|()| File::open(out)?.sync_all()) } else { Ok(()) };
                    if let Err(e) = me.pack(&base, names, out, level).and_then(check) {
                        me.fail(out, &e);
                    }
                });
                if trash && self.clean() {
                    self.run(Kind::Trash(list.iter().flat_map(|l| &l.0).map(|n| base.join(n)).collect()));
                }
            }
            Kind::UnpackAll(list) => {
                // Décompresser de front, puis mettre en place à tour de rôle :
                // c'est là que se posent les questions.
                let out: Mutex<Vec<(usize, WorkDir)>> = Default::default();
                let all: Vec<_> = list.iter().enumerate().collect();
                self.each(&all, 6, |me, (i, (archive, dest))| {
                    let r = match dest {
                        Some(d) => me.stage(archive, &[], d).map(|w| out.lock().unwrap().push((*i, w))),
                        None => me.unpack_here(archive),
                    };
                    if let Err(e) = r {
                        me.fail(archive, &e);
                    }
                });
                let mut out = out.into_inner().unwrap();
                out.sort_by_key(|x| x.0);
                for (i, w) in out {
                    let (archive, dest) = &list[i];
                    if let Err(e) = self.place(w, 0, dest.as_ref().unwrap()) {
                        self.fail(archive, &e);
                    }
                }
            }
            Kind::Unpack { archive, members, strip, dest, mv } => {
                if let Err(e) = self.unpack(&archive, &members, strip, &dest) {
                    return self.fail(&archive, &e);
                }
                // On ne retire de l'archive que si tout est bien sorti.
                if mv && !self.skipped && self.clean() {
                    if let Err(e) = self.modify(&archive, vec![Edit::Delete(members)]) {
                        self.fail(&archive, &e);
                    }
                }
            }
            Kind::Modify { archive, edits } => {
                if let Err(e) = self.modify(&archive, edits) {
                    self.fail(&archive, &e);
                }
            }
        }
    }

    /// Traite une liste sur `n` fils au plus.
    fn each<T: Sync>(&mut self, v: &[T], n: usize, f: impl Fn(&Runner, &T) + Sync) {
        self.many = v.len() > 1;
        if self.many {
            self.j.total.store(v.len() as u64, Relaxed);
        }
        let me = &*self;
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..n.min(v.len()) {
                s.spawn(|| {
                    while let Some(x) = v.get(next.fetch_add(1, Relaxed)) {
                        if me.check().is_err() {
                            break;
                        }
                        f(me, x);
                        if me.many {
                            me.j.done.fetch_add(1, Relaxed);
                        }
                    }
                });
            }
        });
        self.many = false;
    }

    fn clean(&self) -> bool {
        self.j.errors.lock().unwrap().is_empty() && !self.j.cancel.load(Relaxed)
    }

    fn pack(&self, base: &Path, names: &[OsString], out: &Path, level: u8) -> Res {
        static N: AtomicU64 = AtomicU64::new(0);
        let name = out.file_name().unwrap_or_default().to_string_lossy();
        let f = crate::archive::format(&name).ok_or_else(|| other(tr!("unknown archive extension")))?;
        // Créée sous un autre nom : une archive incomplète ne remplace rien.
        let tmp = out.with_file_name(format!(".ac-{}-{}.{name}", std::process::id(), N.fetch_add(1, Relaxed)));
        let mut c = crate::archive::compression(f, &tmp, names, level);
        c.current_dir(base);
        let old = fs::symlink_metadata(out).is_ok();
        let r = self.external(c, out).and_then(|()| fs::rename(&tmp, out));
        match r {
            Err(_) => drop(fs::remove_file(&tmp)),
            Ok(()) if old => self.note(undo::Trace::Replaced(out.into())),
            Ok(()) => self.note(undo::Trace::Made { at: out.into(), of: None }),
        }
        r
    }

    /// Extrait à côté de l'archive : dans un dossier à son nom, sauf si elle
    /// ne contient déjà qu'un élément. Rien d'existant n'est touché.
    fn unpack_here(&self, archive: &Path) -> Res {
        let near = archive.parent().unwrap_or(Path::new("/"));
        if crate::admin::locked(near) {
            // Décompressé sans droits, dans un dossier à nous ; seule la mise en place les demande.
            let w = WorkDir::new(&crate::config::cache_dir())?;
            let d = w.0.join(crate::archive::stem(&archive.file_name().unwrap_or_default().to_string_lossy()));
            fs::create_dir(&d)?;
            self.extract(archive, &[], &d)?;
            return self.elevated(&[near.into()], Kind::Copy { src: vec![d], dest: near.into(), exact: false, mv: true, clobber: false });
        }
        let w = WorkDir::new(near)?;
        self.extract(archive, &[], &w.0)?;
        self.check()?;
        let mut root = fs::read_dir(&w.0)?.flatten();
        let (one, more) = (root.next().ok_or_else(|| other(tr!("empty archive")))?, root.next().is_some());
        // Toujours un dossier : celui de l'archive si elle n'en a qu'un à sa
        // racine, sinon un à son nom. Un simple fichier compressé (.gz) sort nu.
        let name = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let wrap = more || !(one.file_type()?.is_dir() || crate::archive::is_solo(&name));
        let (from, mut to) = if wrap {
            (w.0.clone(), near.join(crate::archive::stem(&archive.file_name().unwrap_or_default().to_string_lossy())))
        } else {
            (one.path(), near.join(one.file_name()))
        };
        loop {
            match rename_noreplace(&from, &to) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => to = free_name(&to),
                Ok(()) => {
                    self.note(undo::Trace::Made { at: to, of: None });
                    return Ok(());
                }
                r => return r,
            }
        }
    }

    /// Extrait à côté, puis met en place avec les mêmes questions qu'une copie.
    fn unpack(&mut self, archive: &Path, members: &[String], strip: usize, dest: &Path) -> Res {
        let w = self.stage(archive, members, dest)?;
        self.place(w, strip, dest)
    }

    fn stage(&self, archive: &Path, members: &[String], dest: &Path) -> Res<WorkDir> {
        let w = if crate::admin::locked(dest) {
            WorkDir::new(&crate::config::cache_dir())?
        } else {
            let new = undo::first_new(Path::new("/"), &dest.to_string_lossy()).filter(|_| !dest.exists());
            fs::create_dir_all(dest)?;
            if let Some(at) = new {
                self.note(undo::Trace::Made { at, of: None });
            }
            WorkDir::new(dest)?
        };
        self.extract(archive, members, &w.0)?;
        Ok(w)
    }

    fn place(&mut self, w: WorkDir, strip: usize, dest: &Path) -> Res {
        let mut from = vec![w.0.clone()];
        for _ in 0..strip {
            from = from.iter().filter_map(|d| fs::read_dir(d).ok()).flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        }
        if crate::admin::locked(dest) {
            let src = from.iter().filter_map(|d| fs::read_dir(d).ok()).flatten().flatten().map(|e| e.path()).collect();
            return self.elevated(&[dest.into()], Kind::Copy { src, dest: dest.into(), exact: false, mv: true, clobber: false });
        }
        for e in from.iter().filter_map(|d| fs::read_dir(d).ok()).flatten().flatten() {
            self.check()?;
            self.fitting = true;
            let r = self.one(&e.path(), &dest.join(e.file_name()), true);
            self.fitting = false;
            if let Err(err) = r {
                self.fail(&dest.join(e.file_name()), &err);
            }
        }
        Ok(())
    }

    fn extract(&self, archive: &Path, members: &[String], to: &Path) -> Res {
        if members.is_empty() && crate::archive::is_windows_zip(archive) {
            #[cfg(target_os = "macos")]
            let c = crate::mac::archive::windows_zip(archive, to);
            // `unzip` décode aussi les accents de l'époque, que 7z perd. Son
            // code 1 n'est qu'un avertissement, justement sur ces chemins.
            #[cfg(not(target_os = "macos"))]
            let mut c = Command::new("sh");
            #[cfg(not(target_os = "macos"))]
            c.arg("-c").arg("unzip -qq -O cp850 -P '' -d \"$1\" -- \"$2\"; r=$?; [ $r -eq 82 ] && echo \"$3\" >&2; [ $r -le 1 ]").arg("sh").arg(to).arg(archive).arg(tr!("encrypted archive"));
            self.external(c, archive)?;
            return straighten(to);
        }
        let c = crate::archive::extraction(archive, members, to).map_err(other)?;
        self.external(c, archive)?;
        // Un fichier décompressé garde la date de son archive.
        if crate::archive::is_solo(&archive.file_name().unwrap_or_default().to_string_lossy()) {
            let t = fs::metadata(archive).and_then(|m| m.modified());
            for e in fs::read_dir(to)?.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())) {
                if let (Ok(t), Ok(f)) = (&t, fs::File::options().write(true).open(e.path())) {
                    let _ = f.set_modified(*t);
                }
            }
        }
        Ok(())
    }

    /// Modifie une archive : tout se fait sur une copie voisine, qui ne prend
    /// la place de l'original qu'une fois complète et relue.
    fn modify(&mut self, archive: &Path, edits: Vec<Edit>) -> Res {
        let was = std::mem::replace(&mut self.quiet, true);
        let r = self.rewrite(archive, edits);
        self.j.fixed.fetch_or(r.is_ok(), Relaxed);
        self.quiet = was;
        r
    }

    fn rewrite(&mut self, archive: &Path, edits: Vec<Edit>) -> Res {
        let _un_a_la_fois = ARCHIVES.lock().unwrap_or_else(|e| e.into_inner());
        self.check()?;
        let archive = &fs::canonicalize(archive)?;
        let name = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let how = crate::archive::writable(&name).ok_or_else(|| other(tr!("this archive format cannot be modified")))?;
        let before = fs::metadata(archive)?;
        let w = WorkDir::new(archive.parent().unwrap_or(Path::new("/")))?;
        let (stage, out) = (w.0.join("ajouts"), w.0.join("sortie"));
        fs::create_dir(&stage)?;
        fs::create_dir(&out)?;

        // 1. Préparer ce qui entre, et lister ce qui sort.
        let (mut del, mut add, mut moved): (Vec<String>, Vec<String>, Vec<PathBuf>) = Default::default();
        let place = |stage: &Path, m: &str| -> Res<PathBuf> {
            let p = stage.join(m);
            fs::create_dir_all(p.parent().unwrap())?;
            Ok(p)
        };
        for e in edits {
            match e {
                Edit::Delete(v) => del.extend(v),
                Edit::New { member, dir } => {
                    let p = place(&stage, &member)?;
                    if dir { fs::create_dir_all(p)? } else { File::create(p).map(drop)? }
                    add.push(member);
                }
                Edit::Put { file, member } => {
                    fs::copy(&file, place(&stage, &member)?)?;
                    del.push(member.clone());
                    add.push(member);
                }
                Edit::Add { src, into, mv } => {
                    let real = crate::archive::Archive::open(archive).map_err(other)?;
                    for s in src {
                        let n = s.file_name().unwrap_or_default().to_str().ok_or_else(|| other(tr!("name is not UTF-8")))?;
                        let m = if into.is_empty() { n.to_string() } else { format!("{into}/{n}") };
                        if archive.starts_with(fs::canonicalize(&s)?) {
                            return Err(other(tr!("the archive cannot contain itself")));
                        }
                        let p = place(&stage, &m)?;
                        self.one(&s, &p, false)?;
                        // Un dossier fusionne, un fichier remplace.
                        if !(real.is_dir(&m) && p.is_dir()) {
                            del.push(m.clone());
                        }
                        add.push(m);
                        if mv {
                            moved.push(s);
                        }
                    }
                }
                Edit::Rename(v) => {
                    let old = w.0.join("anciens");
                    fs::create_dir(&old)?;
                    self.extract(archive, &v.iter().map(|x| x.0.clone()).collect::<Vec<_>>(), &old)?;
                    for (a, b) in v {
                        fs::rename(old.join(&a), place(&stage, &b)?)?;
                        del.push(a);
                        add.push(b);
                    }
                }
            }
        }
        if !self.clean() {
            return Err(other(tr!("nothing was changed in the archive")));
        }
        self.j.total.store(0, Relaxed);
        self.j.done.store(0, Relaxed);

        // 2. Retirer puis ajouter. `./` protège des noms commençant par @ ou -.
        let safe = |m: &String| if m.starts_with(['@', '-']) { format!("./{m}") } else { m.clone() };
        let mut cur = archive.clone();
        #[cfg(target_os = "macos")]
        let del = crate::archive::raw_names(archive, &del);
        match how {
            crate::archive::Tool::Tar => {
                for step in 0..2 {
                    if [&del, &add][step].is_empty() {
                        continue;
                    }
                    let next = out.join(step.to_string());
                    fs::create_dir(&next)?;
                    // Étape intermédiaire, relue aussitôt : zstd au plus rapide, sans
                    // passer par le compresseur, parfois très lent, de l'archive.
                    let half = step == 0 && !add.is_empty() && matches!(crate::archive::format(&name), Some(crate::archive::Format::Tar(t)) if !t.is_empty());
                    let next = next.join(if !half { &name } else if cfg!(target_os = "macos") { "etape.tar" } else { "etape.tar.zst" });
                    let mut at = OsString::from("@");
                    at.push(&cur);
                    let mut c = Command::new("bsdtar");
                    c.arg("-caf").arg(&next);
                    #[cfg(target_os = "macos")]
                    c.args(crate::mac::archive::container(&name)).args(crate::mac::archive::NO_PASSWORD).env("COPYFILE_DISABLE", "1");
                    if half && !cfg!(target_os = "macos") {
                        c.arg("--options=zstd:compression-level=1");
                    }
                    if step == 0 {
                        for d in &del {
                            c.arg("--exclude").arg(format!("^{}", crate::archive::escape_glob(d)));
                        }
                    }
                    c.arg("--").arg(at);
                    if step == 1 {
                        c.arg("-C").arg(&stage).args(add.iter().map(safe));
                    }
                    self.external(c, archive)?;
                    cur = next;
                }
            }
            crate::archive::Tool::SevenZ => {
                cur = out.join(&name);
                self.data(archive, &cur, &before)?;
                let ty = if name.to_lowercase().ends_with(".7z") { "-t7z" } else { "-tzip" };
                for (verb, list) in [("d", &del), ("a", &add)] {
                    if list.is_empty() {
                        continue;
                    }
                    let mut c = Command::new("7z");
                    c.args([verb, ty, "-bsp1", "-bso0", "-y", "-spd", "-snl"]).arg(&cur).arg("--").args(list.iter().map(safe)).current_dir(&stage);
                    self.external(c, archive)?;
                }
            }
        }

        // 3. Relire le résultat, puis remplacer d'un coup.
        self.check()?;
        if !cur.exists() {
            return Err(other(tr!("7z deletes an archive that becomes empty: delete the file itself instead")));
        }
        crate::archive::verify(&cur).map_err(other)?;
        let now = fs::metadata(archive)?;
        if (now.len(), now.mtime(), now.ino()) != (before.len(), before.mtime(), before.ino()) {
            return Err(other(tr!("the archive changed in the meantime, nothing was replaced")));
        }
        fs::set_permissions(&cur, fs::Permissions::from_mode(before.mode() & 0o777))?;
        File::open(&cur)?.sync_all()?;
        fs::rename(&cur, archive)?;
        for s in moved {
            if let Err(e) = remove(&s) {
                self.fail(&s, &e);
            }
        }
        Ok(())
    }

    /// Une seule recherche par disque : elle coûte autant que copier un fichier.
    fn disk(&mut self, p: &Path) -> Option<String> {
        let Ok(dev) = fs::metadata(p).map(|m| m.dev()) else { return crate::special::slow_disk(p) };
        let key = (dev, crate::special::share(p));
        if let Some(x) = self.slow.iter().find(|x| x.0 == key) {
            return x.1.clone();
        }
        let slow = crate::special::slow_disk(p);
        self.slow.push((key, slow.clone()));
        slow
    }

    fn is_slow(&mut self, p: &Path) -> bool {
        self.disk(p).is_some()
    }

    fn label(&self, p: &Path) {
        *self.j.current.lock().unwrap() = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        // Mille petits fichiers par seconde ne valent pas mille images.
        let mut w = self.woke.lock().unwrap();
        if w.is_some_and(|t| t.elapsed() < Duration::from_millis(80)) {
            return;
        }
        *w = Some(Instant::now());
        drop(w);
        (self.wake)();
    }

    fn external(&self, mut c: Command, about: &Path) -> Res {
        self.label(about);
        let mut child = match c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
            Ok(c) => c,
            Err(e) => {
                return Err(other(tr!("{} not found ({e})", c.get_program().to_string_lossy())));
            }
        };
        let mut err = child.stderr.take().unwrap();
        let errs = std::thread::spawn(move || {
            let mut s = Vec::new();
            let _ = err.read_to_end(&mut s);
            String::from_utf8_lossy(&s).into_owned()
        });
        let mut out = child.stdout.take().unwrap();
        let (j, many) = (self.j, self.many);
        std::thread::scope(|sc| {
            // 7z écrit « 42% » suivi de retours arrière.
            sc.spawn(move || {
                let mut b = [0; 512];
                while let Ok(n) = out.read(&mut b) {
                    if n == 0 {
                        break;
                    }
                    let t = String::from_utf8_lossy(&b[..n]);
                    if let Some(i) = t.rfind('%').filter(|_| !many) {
                        let d: String = t[..i].chars().rev().take_while(|c| c.is_ascii_digit()).collect();
                        if let Ok(v) = d.chars().rev().collect::<String>().parse::<u64>() {
                            j.total.store(100, Relaxed);
                            j.done.store(v, Relaxed);
                        }
                    }
                }
            });
            loop {
                if j.cancel.load(Relaxed) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(cancelled());
                }
                match child.try_wait() {
                    Ok(Some(st)) if st.success() => return Ok(()),
                    Ok(Some(_)) => {
                        let e = errs.join().unwrap_or_default();
                        let e = other(e.lines().filter(|l| !l.trim().is_empty()).take(6).collect::<Vec<_>>().join(" — "));
                        return Err(e);
                    }
                    // Rend la main dès la fin du programme ; sinon, revoir l'annulation.
                    Ok(None) => wait_exit(&child, 60),
                    Err(e) => return Err(e),
                }
            }
        })
    }

    fn count(&self, p: &Path) {
        if self.j.cancel.load(Relaxed) {
            return;
        }
        let Ok(m) = fs::symlink_metadata(p) else { return };
        if m.is_dir() {
            use rayon::prelude::*;
            let v: Vec<PathBuf> = fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
            v.par_iter().with_min_len(64).for_each(|p| self.count(p));
        } else if m.is_file() {
            self.j.total.fetch_add(m.len(), Relaxed);
        }
    }

    fn ask(&mut self, s: &Path, d: &Path, sm: &fs::Metadata, dm: &fs::Metadata) -> Answer {
        if let Some(a) = self.sticky {
            return a;
        }
        let (a, all) = self.reply_to(Question { src: s.into(), dst: d.into(), src_meta: (sm.len(), sm.mtime()), dst_meta: (dm.len(), dm.mtime()) });
        if all {
            self.sticky = Some(a);
        }
        a
    }

    /// Pose la question et attend : la réponse, et si elle vaut pour la suite.
    fn reply_to(&self, q: Question) -> (Answer, bool) {
        *self.j.answer.lock().unwrap() = None;
        *self.j.question.lock().unwrap() = Some(q);
        self.answer()
    }

    fn answer(&self) -> (Answer, bool) {
        (self.wake)();
        let mut g = self.j.answer.lock().unwrap();
        loop {
            if self.j.cancel.load(Relaxed) {
                return (Answer::Cancel, true);
            }
            if let Some(a) = g.take() {
                return a;
            }
            g = self.j.cv.wait_timeout(g, std::time::Duration::from_millis(300)).unwrap().0;
        }
    }

    /// Copie ou déplace `s` vers le chemin exact `d`.
    fn one(&mut self, s: &Path, d: &Path, mv: bool) -> Res {
        self.check()?;
        self.label(s);
        let sm = fs::symlink_metadata(s)?;
        if sm.is_dir() {
            // Résoudre les liens : « a » copié dans « lien-vers-a/b » bouclerait.
            let rs = fs::canonicalize(s)?;
            let rd = d.parent().and_then(|p| fs::canonicalize(p).ok()).unwrap_or_default();
            if rd.starts_with(&rs) {
                return Err(other(tr!("cannot copy a folder into itself")));
            }
        }
        if mv {
            match rename_noreplace(s, d) {
                Ok(()) => {
                    self.placed(s, d, true, false);
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
                Err(e) => return Err(e),
            }
            // Vider un dossier viderait aussi le disque monté dedans.
            if sm.is_dir() {
                no_mount(s, &mounts()?)?;
            }
        }
        let mut d = d.to_path_buf();
        let mut replace = false;
        if let Ok(dm) = fs::symlink_metadata(&d) {
            if (dm.dev(), dm.ino()) == (sm.dev(), sm.ino()) {
                return Err(other(tr!("source and target are the same file")));
            }
            let d_is_dir = fs::metadata(&d).is_ok_and(|m| m.is_dir());
            if sm.is_dir() && d_is_dir {
                return self.tree(s, &d, &sm, mv, true); // fusion
            }
            match self.ask(s, &d, &sm, &dm) {
                Answer::Cancel => {
                    self.j.cancel.store(true, Relaxed);
                    return Err(cancelled());
                }
                a if a == Answer::Skip || (a == Answer::Older && dm.mtime() >= sm.mtime()) => {
                    self.skipped = true;
                    self.j.done.fetch_add(self.weight(s, &sm), Relaxed);
                    return Ok(());
                }
                Answer::Rename => {
                    d = free_name(&d);
                    if mv && rename_noreplace(s, &d).is_ok() {
                        self.placed(s, &d, true, false);
                        return Ok(());
                    }
                }
                _ => {
                    if sm.is_dir() || dm.is_dir() {
                        return Err(other(tr!("a folder cannot replace a file, nor the other way round")));
                    }
                    if mv && fs::rename(s, &d).is_ok() {
                        self.placed(s, &d, true, true);
                        return Ok(());
                    }
                    replace = true;
                }
            }
        }
        if sm.is_dir() {
            // Dossier neuf : aucune question possible, les fichiers se copient de front.
            // Sauf sur un disque que des accès simultanés ralentiraient.
            if self.is_slow(s) || self.is_slow(d.parent().unwrap_or(&d)) {
                let was = std::mem::replace(&mut self.quiet, true);
                let r = self.tree(s, &d, &sm, mv, false);
                self.quiet = was;
                return self.arrived(s, &d, mv, r);
            }
            if mv {
                let r = self.fresh(s, &d, &sm, true);
                return self.arrived(s, &d, true, r);
            }
            // Rempli sous un nom caché, puis mis en place d'un coup : aucun
            // fichier tronqué ne se voit, sans renommer chacun d'eux.
            static N: AtomicU64 = AtomicU64::new(0);
            let tmp = d.with_file_name(format!(".ac-{}-{}.dir", std::process::id(), N.fetch_add(1, Relaxed)));
            let r = self.fresh(s, &tmp, &sm, false);
            // Même interrompue, la copie garde les fichiers déjà complets.
            return match rename_noreplace(&tmp, &d) {
                Ok(()) => self.arrived(s, &d, false, r),
                Err(e) if r.is_ok() || e.kind() != io::ErrorKind::NotFound => {
                    let _ = fs::remove_dir_all(&tmp);
                    r.and(Err(e))
                }
                _ => r,
            };
        }
        if mv {
            self.watch(d.parent().unwrap_or(&d))?;
        }
        self.leaf(s, &d, &sm, replace)?;
        self.placed(s, &d, mv, replace);
        if mv { self.done_with(s, &d, &sm) } else { Ok(()) }
    }

    /// Même incomplet, un dossier arrivé se note : il pourra repartir.
    fn arrived(&self, s: &Path, d: &Path, mv: bool, r: Res) -> Res {
        if fs::symlink_metadata(d).is_ok() {
            self.placed(s, d, mv, false);
        }
        r
    }

    fn weight(&self, p: &Path, m: &fs::Metadata) -> u64 {
        if m.is_dir() {
            fs::read_dir(p).into_iter().flatten().flatten().filter_map(|e| Some(self.weight(&e.path(), &e.metadata().ok()?))).sum()
        } else {
            m.len()
        }
    }

    fn tree(&mut self, s: &Path, d: &Path, sm: &fs::Metadata, mv: bool, merge: bool) -> Res {
        if !merge {
            fs::create_dir(d)?;
            crate::admin::adopt(d);
        }
        for e in fs::read_dir(s)? {
            self.check()?;
            let e = e?;
            if let Err(err) = self.one(&e.path(), &d.join(e.file_name()), mv) {
                if self.j.cancel.load(Relaxed) {
                    return Err(err);
                }
                self.fail(&e.path(), &err);
            }
        }
        if !merge {
            return self.close_dir(s, d, sm, mv);
        }
        if mv { self.done_with(s, d, sm) } else { Ok(()) }
    }

    /// Copie `s` dans un dossier `d` qui n'existe pas encore.
    fn fresh(&self, s: &Path, d: &Path, sm: &fs::Metadata, mv: bool) -> Res {
        use rayon::prelude::*;
        fs::create_dir(d)?;
        if mv {
            self.watch(d)?;
        }
        crate::admin::adopt(d);
        let v = fs::read_dir(s)?.collect::<Res<Vec<_>>>()?;
        v.par_iter().for_each(|e| {
            let (s, d) = (e.path(), d.join(e.file_name()));
            let r = self.check().and_then(|_| {
                let m = fs::symlink_metadata(&s)?;
                if m.is_dir() {
                    return self.fresh(&s, &d, &m, mv);
                }
                self.label(&s);
                if mv {
                    self.leaf(&s, &d, &m, false)?;
                    return self.done_with(&s, &d, &m);
                }
                self.fill(&s, &d, &m).inspect_err(|e| {
                    if e.kind() != io::ErrorKind::AlreadyExists {
                        let _ = fs::remove_file(&d);
                    }
                })
            });
            if let Err(e) = r {
                self.fail(&s, &e);
            }
        });
        self.check()?;
        self.close_dir(s, d, sm, mv)
    }

    /// Dossier rempli : dates et droits d'origine, puis retrait de la source.
    fn close_dir(&self, s: &Path, d: &Path, sm: &fs::Metadata, mv: bool) -> Res {
        if let Ok(f) = File::open(d) {
            stamp(&f, sm);
        }
        let _ = fs::set_permissions(d, fs::Permissions::from_mode(sm.mode() & 0o7777));
        if mv { self.done_with(s, d, sm) } else { Ok(()) }
    }

    /// Fichier simple ou lien : temporaire puis renommage atomique.
    fn leaf(&self, s: &Path, d: &Path, sm: &fs::Metadata, replace: bool) -> Res {
        static N: AtomicU64 = AtomicU64::new(0);
        let tmp = d.with_file_name(format!(".ac-{}-{}.part", std::process::id(), N.fetch_add(1, Relaxed)));
        let r = (|| {
            self.fill(s, &tmp, sm)?;
            if replace { fs::rename(&tmp, d) } else { rename_noreplace(&tmp, d) }
        })();
        if r.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        r
    }

    /// Écrit le contenu de `s` dans `d`, qui n'existe pas.
    fn fill(&self, s: &Path, d: &Path, sm: &fs::Metadata) -> Res {
        if sm.file_type().is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(s)?, d).map_err(|e| match e.raw_os_error() {
                Some(libc::EIO | libc::EPERM | libc::EOPNOTSUPP | libc::ENOSYS) if crate::net::split(d).is_some() => other(tr!("symbolic link: a network share does not accept them")),
                _ => e,
            })?;
            crate::admin::adopt(d);
            Ok(())
        } else if sm.is_file() {
            self.data(s, d, sm)
        } else {
            Err(other(tr!("special file (pipe, socket, device) skipped")))
        }
    }

    /// Laisse le noyau copier. Faux : il ne l'a pas fait, tout reste à lire et à écrire.
    #[cfg(not(target_os = "macos"))]
    fn kernel_copy(&self, i: &File, o: &File, sm: &fs::Metadata) -> Res<bool> {
        // btrfs / xfs : clone instantané, sans dupliquer les données.
        let pair = (sm.dev(), o.metadata()?.dev());
        // Un disque qui refuse une fois refuse toujours : ne pas redemander.
        let skip = |k: usize| self.refused.lock().unwrap()[k].contains(&pair);
        let note = |k: usize, e: rustix::io::Errno| {
            use rustix::io::Errno;
            if matches!(e, Errno::XDEV | Errno::OPNOTSUPP | Errno::NOTTY | Errno::NOSYS) {
                let r = &mut self.refused.lock().unwrap()[k];
                if !r.contains(&pair) {
                    r.push(pair);
                }
            }
        };
        if !skip(0) && rustix::fs::ioctl_ficlone(o, i).map_err(|e| note(0, e)).is_ok() {
            self.j.done.fetch_add(sm.len(), Relaxed);
            return Ok(true);
        }
        {
            let mut copied = 0u64;
            while !skip(1) {
                self.check()?;
                match rustix::fs::copy_file_range(i, None, o, None, 8 << 20) {
                    Ok(0) => break,
                    Ok(n) => {
                        copied += n as u64;
                        self.j.done.fetch_add(n as u64, Relaxed);
                    }
                    Err(rustix::io::Errno::INTR) => {}
                    Err(e) if copied > 0 => return Err(e.into()),
                    Err(e) => {
                        note(1, e);
                        break;
                    }
                }
            }
            Ok(copied > 0)
        }
    }

    fn data(&self, s: &Path, tmp: &Path, sm: &fs::Metadata) -> Res {
        let mut i = File::open(s)?;
        #[cfg(target_os = "macos")]
        if crate::mac::clone(&i, tmp) {
            self.j.done.fetch_add(sm.len(), Relaxed);
            crate::admin::adopt(tmp);
            return Ok(());
        }
        let mut o = OpenOptions::new().write(true).create_new(true).mode(0o600).open(tmp)?;
        #[cfg(not(target_os = "macos"))]
        let copied = self.kernel_copy(&i, &o, sm)?;
        #[cfg(target_os = "macos")]
        let copied = false;
        // Repli lecture/écriture : disques différents, ou fichiers virtuels
        // pour lesquels copy_file_range rend 0.
        if !copied {
            // Un tampon par fil, gardé d'un fichier à l'autre.
            thread_local!(static BUF: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(vec![]) });
            BUF.with_borrow_mut(|b| -> Res {
                b.resize(1 << 20, 0);
                loop {
                    self.check()?;
                    let n = i.read(b)?;
                    if n == 0 {
                        return Ok(());
                    }
                    o.write_all(&b[..n])?;
                    self.j.done.fetch_add(n as u64, Relaxed);
                }
            })?;
        }
        copy_xattrs(&i, &o);
        crate::admin::adopt(tmp);
        // Un partage Windows n'a pas de droits Unix : la copie n'en est pas moins bonne.
        if let Err(e) = o.set_permissions(fs::Permissions::from_mode(sm.mode() & 0o777)) && !matches!(e.raw_os_error(), Some(libc::EOPNOTSUPP | libc::ENOSYS)) {
            return Err(e);
        }
        stamp(&o, sm);
        if self.moving { close(o) } else { Ok(()) }
    }
}

impl Moved {
    /// Supprime l'original, s'il n'a pas bougé et que sa copie est entière.
    fn retire(&self) -> Res {
        // Pas l'inode : un partage réseau peut en changer d'une lecture à l'autre.
        let id = |m: &fs::Metadata| (m.len(), m.mtime(), m.mtime_nsec());
        if id(&fs::symlink_metadata(&self.from)?) != id(&self.was) {
            return Err(other(tr!("modified during the move, the original is kept")));
        }
        let ok = fs::symlink_metadata(&self.to).is_ok_and(|m| m.file_type() == self.was.file_type() && (!m.is_file() || m.len() == self.was.len()));
        if !ok {
            return Err(other(tr!("the copy is missing or incomplete, the original is kept")));
        }
        fs::remove_file(&self.from)
    }
}

/// Ferme un fichier écrit sans taire ce que la fermeture révèle : un partage
/// réseau n'annonce souvent qu'à ce moment une écriture ratée.
fn close(o: File) -> Res {
    use std::os::fd::IntoRawFd;
    const FUSE: i64 = 0x6573_5546;
    // `syncfs` ne va pas jusqu'au programme qui tient un tel montage (gvfs, sshfs).
    // macOS : par précaution pour tous, voir `mac::flush`.
    if cfg!(target_os = "macos") || rustix::fs::fstatfs(&o).is_ok_and(|s| s.f_type as i64 == FUSE) {
        match o.sync_all() {
            #[cfg(target_os = "macos")]
            Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => {}
            Err(e) if !matches!(e.raw_os_error(), Some(libc::EOPNOTSUPP | libc::ENOSYS | libc::EINVAL)) => return Err(e),
            _ => {}
        }
    }
    // SAFETY : `into_raw_fd` nous a cédé le descripteur, fermé ici une seule fois.
    match unsafe { libc::close(o.into_raw_fd()) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()).or_else(|e| if e.kind() == io::ErrorKind::Interrupted { Ok(()) } else { Err(e) }),
    }
}

/// Tous les points de montage.
fn mounts() -> Res<Vec<PathBuf>> {
    #[cfg(target_os = "macos")]
    return Ok(crate::mac::volumes().into_iter().map(|v| v.at).collect());
    #[cfg(not(target_os = "macos"))]
    Ok(mount_points(&fs::read("/proc/self/mountinfo")?))
}

#[cfg(not(target_os = "macos"))]
fn mount_points(table: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    // Espaces et autres y sont écrits en octal : « \040 ».
    let plain = |f: &[u8]| {
        let (mut v, mut i) = (vec![], 0);
        while i < f.len() {
            let n = f.get(i + 1..i + 4).filter(|d| f[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)));
            v.push(n.map_or(f[i], |d| d.iter().fold(0u8, |a, c| a.wrapping_mul(8).wrapping_add(c - b'0'))));
            i += if n.is_some() { 4 } else { 1 };
        }
        PathBuf::from(OsString::from_vec(v))
    };
    table.split(|b| *b == b'\n').filter_map(|l| l.split(|b| *b == b' ').nth(4)).map(plain).collect()
}

/// Refuse un dossier où un disque est monté, à sa racine ou plus bas. Le numéro
/// de disque ne suffirait pas : un sous-volume btrfs a le sien sans être monté,
/// et un montage « bind » partage celui de son dossier.
fn no_mount(p: &Path, mounts: &[PathBuf]) -> Res {
    if !fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    let p = fs::canonicalize(p)?;
    match mounts.iter().find(|m| m.starts_with(&p)) {
        Some(m) if *m == p => Err(other(tr!("a disk is mounted here, eject it first"))),
        Some(m) => Err(other(tr!("a disk is mounted inside ({}), eject it first", crate::util::tilde(m)))),
        None => Ok(()),
    }
}

/// Même refus, pour une liste entière et avant d'y toucher.
pub fn no_mounts(v: &[PathBuf]) -> Res {
    if !v.iter().any(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())) {
        return Ok(());
    }
    let t = mounts()?;
    v.iter().try_for_each(|p| no_mount(p, &t))
}

fn stamp(f: &File, m: &fs::Metadata) {
    let t = fs::FileTimes::new();
    let t = m.modified().map_or(t, |x| t.set_modified(x));
    let t = m.accessed().map_or(t, |x| t.set_accessed(x));
    let _ = f.set_times(t);
}

pub fn copy_xattrs(i: &File, o: &File) {
    #[cfg(target_os = "macos")]
    return crate::mac::copy_attributes(i, o);
    #[cfg(not(target_os = "macos"))]
    {
    let mut names = [0u8; 4096];
    let Ok(n) = rustix::fs::flistxattr(i, &mut names[..]) else { return };
    for name in names[..n].split(|b| *b == 0).filter(|n| n.starts_with(b"user.")) {
        let mut v = vec![0u8; 65536];
        if let Ok(k) = rustix::fs::fgetxattr(i, name, &mut v[..]) {
            let _ = rustix::fs::fsetxattr(o, name, &v[..k], rustix::fs::XattrFlags::empty());
        }
    }
    }
}

/// Attend la fin du programme, au plus `ms` millisecondes.
pub fn wait_exit(c: &std::process::Child, ms: i32) {
    #[cfg(target_os = "macos")]
    {
        let _ = c;
        std::thread::sleep(Duration::from_millis(ms.clamp(1, 5) as u64));
    }
    // SAFETY : simples appels système ; le descripteur est refermé ici.
    #[cfg(not(target_os = "macos"))]
    unsafe {
        let fd = libc::syscall(libc::SYS_pidfd_open, c.id() as libc::pid_t, 0) as libc::c_int;
        if fd < 0 {
            return std::thread::sleep(Duration::from_millis(5));
        }
        let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        libc::poll(&mut p, 1, ms);
        libc::close(fd);
    }
}

fn parent_writable(p: &Path) -> bool {
    p.parent().is_some_and(|d| rustix::fs::access(d, rustix::fs::Access::WRITE_OK).is_ok())
}

/// Rend modifiables les dossiers qui peuvent l'être : un dossier en lecture
/// seule ne se vide pas. Celui d'un autre reste tel quel, sans arrêter le reste.
fn open_up(p: &Path) {
    let Ok(m) = fs::symlink_metadata(p) else { return };
    if m.is_dir() {
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(m.mode() | 0o700));
        for e in fs::read_dir(p).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                open_up(&e.path());
            }
        }
    }
}

/// Supprime pour de bon. Seul compte le résultat : ce qui a disparu en route
/// n'est pas une erreur.
fn erase(p: &Path) -> Res {
    no_mounts(&[p.into()])?;
    sweep(p);
    let r = remove(p).or_else(|_| {
        open_up(p);
        remove(p)
    });
    match r {
        Err(_) if fs::symlink_metadata(p).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) => Ok(()),
        r => r,
    }
}

/// Vide d'avance un gros dossier sur plusieurs fils, sous-dossier par
/// sous-dossier. Les échecs sont laissés à `erase`, qui repasse et les dit.
fn sweep(p: &Path) {
    use rayon::prelude::*;
    let subs = |p: &Path| -> Vec<PathBuf> { fs::read_dir(p).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect() };
    if !fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
        return;
    }
    // Descendre jusqu'à avoir de quoi occuper chaque fil.
    let mut v = subs(p);
    for _ in 0..4 {
        if v.is_empty() || v.len() >= 32 {
            break;
        }
        let next: Vec<PathBuf> = v.par_iter().flat_map_iter(|d| subs(d)).collect();
        if next.is_empty() {
            break;
        }
        v = next;
    }
    v.par_iter().with_max_len(1).for_each(|d| drop(fs::remove_dir_all(d)));
}

/// Retire un dossier source vidé. Il reste s'il contient encore un élément
/// ignoré ou refusé : c'est voulu.
fn leave(s: &Path) -> Res {
    match fs::remove_dir(s) {
        Err(e) if e.kind() != io::ErrorKind::DirectoryNotEmpty => Err(e),
        _ => Ok(()),
    }
}

/// Supprimer ceci demande-t-il les droits administrateur ? `moving` : c'est un
/// déplacement, qui ne vide pas les dossiers mais doit pouvoir les modifier.
pub fn needs_root(p: &Path, moving: bool) -> bool {
    let me = rustix::process::geteuid().as_raw();
    if me == 0 {
        return false;
    }
    let may = |p: &Path, a| rustix::fs::access(p, a).is_ok();
    use rustix::fs::Access;
    let (Some(up), Ok(m)) = (p.parent(), fs::symlink_metadata(p)) else { return false };
    if !may(up, Access::WRITE_OK | Access::EXEC_OK) {
        return true;
    }
    // Dossier partagé (/tmp) : chacun n'y supprime que ce qui est à lui.
    if m.uid() != me && fs::metadata(up).is_ok_and(|u| u.mode() & 0o1000 != 0 && u.uid() != me) {
        return true;
    }
    if moving {
        return m.is_dir() && m.uid() != me && !may(p, Access::WRITE_OK);
    }
    fn locked(p: &Path, me: u32) -> bool {
        use rayon::prelude::*;
        let Ok(m) = fs::symlink_metadata(p) else { return false };
        let mine = m.uid() == me;
        let Ok(d) = fs::read_dir(p) else { return !mine };
        let (mut any, mut subs) = (false, vec![]);
        for e in d.flatten() {
            any = true;
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                subs.push(e.path());
            }
        }
        (any && !mine && rustix::fs::access(p, rustix::fs::Access::WRITE_OK | rustix::fs::Access::EXEC_OK).is_err()) || subs.par_iter().any(|p| locked(p, me))
    }
    m.is_dir() && locked(p, me)
}

/// Lit le mot de passe sur son entrée, même si on vient de le donner.
pub fn sudo_command(args: &[&OsStr]) -> Command {
    // sudo-rs s'il est installé, sinon l'ancien : mêmes options.
    static RS: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("sudo-rs").is_file())));
    let mut c = Command::new(if *RS { "sudo-rs" } else { "sudo" });
    c.args(["-k", "-S", "-p", "", "--"]).args(args).env("LC_ALL", "C").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}

/// `sudo` lit le mot de passe dans un tube : il n'apparaît nulle part.
pub fn sudo(password: &str, args: &[&OsStr]) -> io::Result<()> {
    let mut c = sudo_command(args)
        .spawn()
        .map_err(|_| other(tr!("sudo not found")))?;
    let mut i = c.stdin.take().unwrap();
    // Sans mot de passe demandé, le tube peut déjà être fermé.
    let _ = i.write_all(password.as_bytes()).and_then(|_| i.write_all(b"\n"));
    drop(i);
    let o = c.wait_with_output()?;
    if o.status.success() {
        return Ok(());
    }
    let e = String::from_utf8_lossy(&o.stderr).into_owned();
    #[cfg(test)]
    eprintln!("{}", tr!("raw message: {e:?}"));
    Err(other(if e.contains("not in the sudoers") || e.contains("not allowed") || e.contains("I'm afraid") {
        tr!("this account has no administrator rights").to_string()
    } else if e.contains("password") || e.contains("try again") {
        tr!("password denied").into()
    } else {
        e.lines().find(|l| !l.trim().is_empty()).unwrap_or(tr!("sudo failed")).to_string()
    }))
}

fn remove(p: &Path) -> Res {
    if fs::symlink_metadata(p)?.is_dir() {
        no_mounts(&[p.into()])?;
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

pub fn explain(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => tr!("permission denied").into(),
        io::ErrorKind::NotFound => "introuvable".into(),
        io::ErrorKind::AlreadyExists => tr!("already exists").into(),
        io::ErrorKind::StorageFull => tr!("disk full").into(),
        io::ErrorKind::QuotaExceeded => tr!("disk quota reached").into(),
        io::ErrorKind::ReadOnlyFilesystem => tr!("read-only file system").into(),
        io::ErrorKind::NotADirectory => tr!("not a folder").into(),
        _ => e.to_string(),
    }
}

/// Crée `rel` sous `dir` : dossier si finit par « / », sinon fichier vide.
pub fn create(dir: &Path, rel: &str) -> Res<PathBuf> {
    let rel_t = rel.trim_end_matches('/');
    if rel_t.is_empty() {
        return Err(other(tr!("empty name")));
    }
    let p = dir.join(rel_t);
    if fs::symlink_metadata(&p).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    if rel.ends_with('/') {
        fs::create_dir_all(&p)?;
    } else {
        if let Some(d) = p.parent() {
            fs::create_dir_all(d)?;
        }
        OpenOptions::new().write(true).create_new(true).open(&p)?;
    }
    Ok(p)
}

/// Remet en dossiers les noms du genre « a\b\c » restés après extraction.
fn straighten(dir: &Path) -> Res {
    use std::os::unix::ffi::OsStrExt;
    for e in fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()? {
        let (p, name) = (e.path(), e.file_name());
        if e.file_type()?.is_dir() {
            straighten(&p)?;
        }
        if !name.as_bytes().contains(&b'\\') {
            continue;
        }
        // « .. » écarté : rien ne sort du dossier d'extraction.
        let parts: Vec<&[u8]> = name.as_bytes().split(|&b| b == b'\\').filter(|s| !matches!(*s, b"" | b"." | b"..")).collect();
        let to = parts.iter().fold(dir.to_path_buf(), |d, s| d.join(OsStr::from_bytes(s)));
        if parts.is_empty() {
            continue;
        }
        // Un lien posé par l'archive ne doit pas mener ailleurs.
        if to.ancestors().take_while(|d| *d != dir).any(|d| d.is_symlink()) {
            return Err(other(tr!("suspicious path in the archive")));
        }
        merge(&p, &to)?;
    }
    Ok(())
}

/// Déplace `a` en `b` ; deux dossiers du même nom sont réunis.
fn merge(a: &Path, b: &Path) -> Res {
    let real = |p: &Path| p.is_dir() && !p.is_symlink();
    if real(a) && real(b) {
        for e in fs::read_dir(a)?.collect::<Result<Vec<_>, _>>()? {
            merge(&e.path(), &b.join(e.file_name()))?;
        }
        return fs::remove_dir(a);
    }
    if let Some(d) = b.parent() {
        fs::create_dir_all(d)?;
    }
    rename_noreplace(a, b)
}

pub fn valid_name(n: &OsStr) -> Res {
    let s = n.to_string_lossy();
    if s.is_empty() || s == "." || s == ".." || s.contains('/') {
        return Err(other(tr!("invalid name")));
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub struct Tmp(pub PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    pub fn tmp(n: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("ac-ops-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("src/sub")).unwrap();
        fs::create_dir_all(p.join("dst")).unwrap();
        fs::write(p.join("src/a.txt"), "neuf").unwrap();
        fs::write(p.join("src/sub/b.txt"), "b").unwrap();
        std::os::unix::fs::symlink("a.txt", p.join("src/lien")).unwrap();
        Tmp(p)
    }
    /// Aller, retour, remplacement et déplacement sur un partage monté en `d`.
    pub fn reseau(d: &Path) {
        let t = tmp("reseau");
        fs::remove_file(t.0.join("src/lien")).unwrap();
        fs::write(t.0.join("src/gros"), vec![7u8; 3 << 20]).unwrap();
        let there = d.join("ac-essai");
        let _ = fs::remove_dir_all(&there);
        fs::create_dir(&there).unwrap();
        let ok = |j: Arc<Job>| assert_eq!(*j.errors.lock().unwrap(), Vec::<String>::new());
        ok(run(&[t.0.join("src")], &there, false, false, None));
        assert_eq!(fs::read(there.join("src/gros")).unwrap().len(), 3 << 20);
        ok(run(&[there.join("src")], &t.0.join("dst"), false, true, None));
        assert_eq!(fs::read_to_string(t.0.join("dst/src/sub/b.txt")).unwrap(), "b");
        assert_eq!(fs::read_dir(&there).unwrap().count(), 0, "restes");
        fs::write(there.join("a.txt"), "vieux").unwrap();
        ok(run(&[t.0.join("src/a.txt")], &there, false, false, Some(Answer::Overwrite)));
        assert_eq!(fs::read_to_string(there.join("a.txt")).unwrap(), "neuf");
        fs::remove_dir_all(&there).unwrap();
    }
    pub fn run(src: &[PathBuf], dest: &Path, exact: bool, mv: bool, ans: Option<Answer>) -> Arc<Job> {
        let j = Job::start(Kind::Copy { src: src.to_vec(), dest: dest.into(), exact, mv, clobber: false }, || ());
        let t = Instant::now();
        while !j.finished.load(Relaxed) {
            assert!(t.elapsed().as_secs() < 10, "tâche bloquée");
            if j.question.lock().unwrap().is_some() {
                j.reply(ans.expect("question inattendue"), true);
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        j
    }
    pub fn txt(p: PathBuf) -> String {
        fs::read_to_string(p).unwrap()
    }

    #[test]
    fn copie_recursive_fidele() {
        let t = tmp("copie");
        let s = t.0.join("src");
        fs::set_permissions(s.join("a.txt"), fs::Permissions::from_mode(0o741)).unwrap();
        let j = run(&[s.clone()], &t.0.join("dst"), false, false, None);
        assert!(j.errors.lock().unwrap().is_empty());
        let d = t.0.join("dst/src");
        assert_eq!(txt(d.join("sub/b.txt")), "b");
        assert_eq!(fs::read_link(d.join("lien")).unwrap(), Path::new("a.txt"));
        let (a, b) = (fs::metadata(s.join("a.txt")).unwrap(), fs::metadata(d.join("a.txt")).unwrap());
        assert_eq!((a.mode(), a.mtime()), (b.mode(), b.mtime()));
        assert!(s.join("a.txt").exists());
    }

    #[test]
    fn conflits() {
        for (ans, src_left, dst, extra) in [
            (Answer::Overwrite, false, "neuf", false),
            (Answer::Skip, true, "vieux", false),
            (Answer::Rename, false, "vieux", true),
        ] {
            let t = tmp(&format!("conf{ans:?}"));
            let (s, d) = (t.0.join("src/a.txt"), t.0.join("dst"));
            fs::write(d.join("a.txt"), "vieux").unwrap();
            run(&[s.clone()], &d, false, true, Some(ans));
            assert_eq!((s.exists(), txt(d.join("a.txt")).as_str(), d.join("a_1.txt").exists()), (src_left, dst, extra), "{ans:?}");
            assert_eq!(fs::read_dir(&d).unwrap().count(), 1 + extra as usize, "aucun temporaire ne reste");
        }
    }

    #[test]
    fn fusion_en_deplacement() {
        let t = tmp("fusion");
        fs::create_dir_all(t.0.join("dst/src/sub")).unwrap();
        fs::write(t.0.join("dst/src/garde"), "g").unwrap();
        run(&[t.0.join("src")], &t.0.join("dst"), false, true, None);
        assert!(!t.0.join("src").exists());
        assert_eq!(txt(t.0.join("dst/src/garde")), "g");
        assert_eq!(txt(t.0.join("dst/src/sub/b.txt")), "b");
    }

    #[test]
    fn garde_fous() {
        let t = tmp("garde");
        let s = t.0.join("src");
        // Dans soi-même.
        let j = run(&[s.clone()], &s.join("sub"), false, false, None);
        assert_eq!(j.errors.lock().unwrap().len(), 1);
        assert!(!s.join("sub/src").exists());
        // Lien physique : même fichier, la source doit survivre.
        fs::hard_link(s.join("a.txt"), t.0.join("dst/a.txt")).unwrap();
        let j = run(&[s.join("a.txt")], &t.0.join("dst"), false, true, Some(Answer::Overwrite));
        assert_eq!(j.errors.lock().unwrap().len(), 1);
        assert!(s.join("a.txt").exists());
        // Copie sur place.
        run(&[s.join("a.txt")], &s, false, false, None);
        assert_eq!(txt(s.join("a_1.txt")), "neuf");
    }

    #[test]
    fn entre_deux_disques() {
        // /dev/shm (tmpfs) → /var/tmp ou cible : force le chemin copie + suppression.
        let shm = Path::new("/dev/shm");
        let t = tmp("disques");
        if !shm.is_dir() || fs::metadata(shm).unwrap().dev() == fs::metadata("/var/tmp").unwrap().dev() {
            return;
        }
        let s = shm.join(format!("ac-src-{}", std::process::id()));
        let d = Path::new("/var/tmp").join(format!("ac-dst-{}", std::process::id()));
        fs::create_dir_all(s.join("x")).unwrap();
        fs::create_dir_all(&d).unwrap();
        fs::write(s.join("x/gros"), vec![7u8; 3 << 20]).unwrap();
        let j = run(&[s.join("x")], &d, false, true, None);
        assert!(j.errors.lock().unwrap().is_empty());
        assert_eq!(fs::read(d.join("x/gros")).unwrap(), vec![7u8; 3 << 20]);
        assert!(!s.join("x").exists());
        assert_eq!(j.done.load(Relaxed), 3 << 20);
        fs::remove_dir_all(s).unwrap();
        fs::remove_dir_all(d).unwrap();
        drop(t);
    }

    /// Une copie vers un disque lent déjà occupé attend son tour ; une pause le cède.
    #[test]
    fn chacun_son_tour() {
        let shm = Path::new("/dev/shm"); // vu comme lent, car sous /dev
        if !shm.is_dir() {
            return;
        }
        let Some(key) = crate::special::slow_disk(shm) else { return };
        let t = tmp("tour");
        let d = shm.join(format!("ac-tour-{}", std::process::id()));
        fs::create_dir(&d).unwrap();
        let (j, wake) = (Job::blank(true), || ());
        let mut first = Runner::new(&j, &wake);
        first.turn.keys = vec![key];
        first.check().unwrap();
        let start = || Job::start(Kind::Copy { src: vec![t.0.join("src/a.txt")], dest: d.clone(), exact: false, mv: false, clobber: true }, || ());
        let wait = |j: &Job, f: &dyn Fn(&Job) -> bool| {
            let t = Instant::now();
            while !f(j) {
                assert!(t.elapsed().as_secs() < 10, "bloqué : {}", j.current.lock().unwrap());
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let queued = |j: &Job| j.current.lock().unwrap().starts_with("en attente");
        let second = start();
        wait(&second, &queued);
        assert!(!d.join("a.txt").exists());
        // Annulée pendant l'attente : elle part sans rien toucher.
        let third = start();
        wait(&third, &queued);
        third.stop();
        wait(&third, &|j| j.finished.load(Relaxed));
        assert!(!second.finished.load(Relaxed) && !d.join("a.txt").exists());
        // La première se met en pause : la seconde passe, puis elle reprend.
        std::thread::scope(|s| {
            j.paused.store(true, Relaxed);
            s.spawn(|| first.check().unwrap());
            wait(&second, &|j| j.finished.load(Relaxed));
            j.paused.store(false, Relaxed);
        });
        assert_eq!((txt(d.join("a.txt")), second.errors.lock().unwrap().len()), ("neuf".into(), 0));
        drop(first);
        wait(&start(), &|j| j.finished.load(Relaxed));
        fs::remove_dir_all(d).unwrap();
    }

    /// L'original ne part que si sa copie est entière et qu'il n'a pas changé.
    #[test]
    fn original_garde_au_moindre_doute() {
        let t = tmp("doute");
        let p = |n: &str| t.0.join(n);
        for n in ["bon", "change", "tronque", "absent"] {
            fs::write(p(n), "contenu").unwrap();
            fs::write(p(&format!("{n}.copie")), "contenu").unwrap();
        }
        let j = Job::blank(true);
        let mut r = Runner::new(&j, &|| ());
        r.moving = true;
        r.watch(&t.0).unwrap();
        for n in ["bon", "change", "tronque", "absent"] {
            r.done_with(&p(n), &p(&format!("{n}.copie")), &fs::symlink_metadata(p(n)).unwrap()).unwrap();
        }
        assert!(p("bon").exists(), "rien ne part avant la fin");
        fs::write(p("change"), "contenu plus récent").unwrap();
        fs::write(p("tronque.copie"), "cont").unwrap();
        fs::remove_file(p("absent.copie")).unwrap();
        r.settle();
        assert_eq!(["bon", "change", "tronque", "absent"].map(|n| p(n).exists()), [false, true, true, true]);
        assert_eq!(j.errors.lock().unwrap().len(), 3);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn points_de_montage() {
        let t = b"30 1 0:26 /@ / rw - btrfs /dev/r rw\n40 30 8:1 / /run/media/f/MA\\040CL\\303\\211 rw - vfat /dev/sda1 rw\n";
        assert_eq!(mount_points(t), [Path::new("/"), Path::new("/run/media/f/MA CLÉ")]);
    }

    /// De vrais montages, dans un espace à part : la machine n'en voit rien.
    #[test]
    fn disque_monte_dans_un_dossier() {
        let o = Command::new("unshare").args(["-Urm"]).arg(std::env::current_exe().unwrap()).args(["--ignored", "--exact", "ops::tests::disque_monte_a_part", "--nocapture"]).output();
        match o {
            Ok(o) if String::from_utf8_lossy(&o.stderr).starts_with("unshare:") => eprintln!("montages impossibles ici, essai passé"),
            Ok(o) => assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("1 passed"), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
            Err(_) => {}
        }
    }

    #[test]
    #[ignore = "lancé par disque_monte_dans_un_dossier"]
    fn disque_monte_a_part() {
        // Jamais hors d'un espace à part.
        assert_ne!(fs::read_link("/proc/self/ns/mnt").unwrap(), fs::read_link(format!("/proc/{}/ns/mnt", std::os::unix::process::parent_id())).unwrap_or_default());
        let t = tmp("montage");
        let mount = |a: &[&OsStr]| assert!(Command::new("mount").args(a).status().unwrap().success());
        let (cle, lie) = (t.0.join("dossier/sous/ma clé"), t.0.join("lie/ici"));
        for d in [&cle, &lie, &t.0.join("vrai"), &t.0.join("ailleurs"), &t.0.join("Trash/files"), &t.0.join("libre/a/b")] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(t.0.join("vrai/précieux"), "x").unwrap();
        fs::write(t.0.join("dossier/voisin"), "x").unwrap();
        mount(&["-t".as_ref(), "tmpfs".as_ref(), "tmpfs".as_ref(), cle.as_ref()]);
        mount(&["-t".as_ref(), "tmpfs".as_ref(), "tmpfs".as_ref(), t.0.join("ailleurs").as_ref()]);
        // Même disque des deux côtés : seul le tableau des montages le sait.
        mount(&["--bind".as_ref(), t.0.join("vrai").as_ref(), lie.as_ref()]);
        fs::write(cle.join("photo"), "x").unwrap();
        let go = |k| {
            let j = Job::start(k, || ());
            while !j.finished.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
            }
            let e = j.errors.lock().unwrap().clone();
            e
        };
        let (d, l) = (t.0.join("dossier"), t.0.join("lie"));
        let intact = || cle.join("photo").exists() && d.join("voisin").exists() && lie.join("précieux").exists();
        for k in [Kind::Delete(vec![d.clone(), l.clone()]), Kind::Trash(vec![d.clone(), l.clone()])] {
            let e = go(k);
            assert!(e.len() == 2 && e[0].contains("un disque est monté dedans") && intact(), "{e:?}");
        }
        // Vers un autre disque : ce serait vider la clé.
        let e = go(Kind::Copy { src: vec![d.clone()], dest: t.0.join("ailleurs"), exact: false, mv: true, clobber: false });
        assert!(e.len() == 1 && intact(), "{e:?}");
        assert!(no_mounts(&[cle.clone()]).is_err() && crate::admin::Step::Erase(vec![d.clone()]).run().is_err() && intact());
        // Un dossier parti à la corbeille avec son montage.
        fs::rename(&d, t.0.join("Trash/files/dossier")).unwrap();
        assert_eq!(go(Kind::EmptyTrash(t.0.join("Trash"))).len(), 1);
        assert!(t.0.join("Trash/files/dossier/sous/ma clé/photo").exists());
        // Ce qui n'a rien de monté part comme avant, un lien vers un disque aussi.
        std::os::unix::fs::symlink(&lie, t.0.join("lien")).unwrap();
        assert!(go(Kind::Delete(vec![t.0.join("libre"), t.0.join("lien")])).is_empty());
        assert!(!t.0.join("libre").exists() && fs::symlink_metadata(t.0.join("lien")).is_err() && intact_bind(&lie));
        // Un disque d'un méga-octet : prévenu avant, puis arrêté au premier refus.
        let petit = t.0.join("petit");
        fs::create_dir(&petit).unwrap();
        mount(&["-t".as_ref(), "tmpfs".as_ref(), "-osize=1m".as_ref(), "tmpfs".as_ref(), petit.as_ref()]);
        fs::create_dir(t.0.join("lot")).unwrap();
        (0..40).for_each(|i| fs::write(t.0.join(format!("lot/{i}")), vec![1u8; 100 << 10]).unwrap());
        for (go, mv) in [(false, false), (true, false), (true, true)] {
            let j = Job::start(Kind::Copy { src: vec![t.0.join("lot")], dest: petit.clone(), exact: false, mv, clobber: true }, || ());
            let mut asked = 0;
            while !j.finished.load(Relaxed) {
                let q = *j.short.lock().unwrap();
                if let Some((need, free)) = q {
                    asked += 1;
                    assert!(need == 4000 << 10 && free <= 1 << 20, "{need} {free}");
                    j.reply(if go { Answer::Overwrite } else { Answer::Cancel }, false);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            let e = j.errors.lock().unwrap().clone();
            assert_eq!((asked, e.len()), (1, usize::from(go)), "{e:?}");
            assert!(!go || e[0].contains("disque plein") && e[0].contains("Arrêté là"), "{e:?}");
            // Rien de tronqué, et aucun original perdu.
            for i in 0..40 {
                let (from, to) = (fs::metadata(t.0.join(format!("lot/{i}"))), fs::metadata(petit.join(format!("lot/{i}"))));
                assert!(to.as_ref().map_or(true, |m| m.len() == 100 << 10) && (from.is_ok() || to.is_ok()), "{i}");
            }
            let _ = fs::remove_dir_all(petit.join("lot"));
        }
        assert!(Command::new("umount").arg(&petit).status().unwrap().success());
        for m in [t.0.join("Trash/files/dossier/sous/ma clé"), t.0.join("ailleurs"), lie.clone()] {
            assert!(Command::new("umount").arg(m).status().unwrap().success());
        }
    }

    fn intact_bind(lie: &Path) -> bool {
        lie.join("précieux").exists()
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn corbeille_restaurer_vider() {
        use std::os::unix::fs::PermissionsExt;
        let t = tmp("corbeille");
        let (r, back) = (t.0.join("Trash"), t.0.join("à moi"));
        fs::create_dir_all(r.join("files/lu/seul")).unwrap();
        fs::create_dir_all(r.join("info")).unwrap();
        for n in ["a b.txt", "c.txt"] {
            fs::write(r.join("files").join(n), "x").unwrap();
            fs::write(r.join(format!("info/{n}.trashinfo")), format!("[Trash Info]\nPath={}/%C3%A0%20moi/{}\nDeletionDate=2026-01-01T00:00:00\n", t.0.display(), n.replace(' ', "%20"))).unwrap();
        }
        fs::write(r.join("info/fantôme.trashinfo"), "").unwrap();
        fs::write(r.join("files/lu/seul/f"), "").unwrap();
        for d in ["files/lu/seul", "files/lu"] {
            fs::set_permissions(r.join(d), fs::Permissions::from_mode(0o555)).unwrap();
        }
        let go = |k| {
            let j = Job::start(k, || ());
            while !j.finished.load(Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let n = j.errors.lock().unwrap().len();
            n
        };
        // Sans fiche, l'origine est inconnue : l'élément reste.
        assert_eq!(go(Kind::Restore(vec![r.join("files/a b.txt"), r.join("files/lu")])), 1);
        assert!(back.join("a b.txt").exists() && !r.join("info/a b.txt.trashinfo").exists() && r.join("files/lu").exists());
        assert_eq!(go(Kind::EmptyTrash(r.clone())), 0);
        assert_eq!((fs::read_dir(r.join("files")).unwrap().count(), fs::read_dir(r.join("info")).unwrap().count()), (0, 0));
        assert!(back.join("a b.txt").exists());
    }

    #[test]
    fn droits_necessaires() {
        let t = tmp("droits");
        let d = t.0.join("a/lecture seule");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("f"), "").unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o555)).unwrap();
        // À moi : je peux rouvrir le dossier, pas besoin d'administrateur.
        assert!(!needs_root(&t.0.join("a"), false));
        // Dans un dossier fermé, ou qui appartient au système.
        assert!(needs_root(&d.join("f"), false));
        assert!(needs_root(Path::new("/usr/bin"), false) && needs_root(Path::new("/usr/bin/env"), true));
        assert!(erase(&t.0.join("a")).is_ok() && !t.0.join("a").exists());
        assert!(erase(&t.0.join("déjà parti")).is_ok(), "ce qui n'est plus là n'est pas une erreur");
    }

    #[test]
    fn plusieurs_archives_de_front() {
        let t = tmp("front");
        let go = |k| {
            let j = Job::start(k, || ());
            while !j.finished.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
            }
            let e = j.errors.lock().unwrap().clone();
            assert!(e.is_empty(), "{e:?}");
        };
        let names: Vec<OsString> = (0..7).map(|i| format!("n{i}.txt").into()).collect();
        for n in &names {
            fs::write(t.0.join(n), n.to_string_lossy().repeat(50)).unwrap();
        }
        let out = |n: &OsString| t.0.join(format!("{}.zip", n.to_string_lossy()));
        go(Kind::Pack { base: t.0.clone(), list: names.iter().map(|n| (vec![n.clone()], out(n))).collect(), level: 1, trash: false });
        go(Kind::UnpackAll(names.iter().map(|n| (out(n), Some(t.0.join("vers").join(n)))).collect()));
        for n in &names {
            assert_eq!(txt(t.0.join("vers").join(n).join(n)), txt(t.0.join(n)));
        }
    }

    /// Mesures : `cargo test --release mesure_disque -- --ignored --nocapture`,
    /// avec AC_SOURCE (dossier à copier) et AC_CIBLE (dossier de travail).
    /// À lancer dans un système isolé (compte et mot de passe de test).
    #[test]
    #[ignore]
    fn sudo_reel() {
        let w = std::env::var("ESSAI_MDP").unwrap();
        let run = |w: &str, a: &[&str]| sudo(w, &a.iter().map(OsStr::new).collect::<Vec<_>>()).map_err(|e| e.to_string());
        println!("bon : {:?}", run(&w, &["true"]));
        println!("suppression : {:?}, reste {}", run(&w, &["rm", "-rf", "--one-file-system", "--", "/racine/a b"]), Path::new("/racine/a b").exists());
        println!("mauvais : {:?}", run("faux", &["true"]));
        println!("vide : {:?}", run("", &["true"]));
    }

    /// Nombre de fils imposé par `mesure_fils`.
    pub static FILS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// AC_SOURCE=dossier AC_CIBLE=dossier1:dossier2 cargo test mesure_fils -- --ignored --nocapture
    #[cfg(not(target_os = "macos"))]
    #[test]
    #[ignore]
    fn mesure_fils() {
        let (Some(s), Some(d)) = (std::env::var_os("AC_SOURCE"), std::env::var_os("AC_CIBLE")) else { return };
        let s = PathBuf::from(s);
        fn cold(p: &Path) {
            for e in fs::read_dir(p).unwrap().flatten() {
                if e.file_type().unwrap().is_dir() {
                    cold(&e.path());
                } else if let Ok(f) = File::open(e.path()) {
                    let _ = rustix::fs::fadvise(&f, 0, None, rustix::fs::Advice::DontNeed);
                }
            }
        }
        let go = |k| {
            let t = Instant::now();
            let j = Job::start(k, || ());
            while !j.finished.load(Relaxed) {
                std::thread::sleep(Duration::from_micros(200));
            }
            assert!(j.errors.lock().unwrap().is_empty());
            t.elapsed().as_secs_f32() * 1000.0
        };
        const N: [usize; 8] = [1, 2, 3, 4, 6, 8, 12, 16];
        for d in std::env::split_paths(&d) {
            let d = d.join(format!("ac-mesure-{}", std::process::id()));
            fs::create_dir_all(&d).unwrap();
            let c = d.join(s.file_name().unwrap());
            let copy = || Kind::Copy { src: vec![s.clone()], dest: d.clone(), exact: false, mv: false, clobber: false };
            let mut v = vec![[vec![], vec![], vec![]]; N.len()];
            // À tour de rôle : une dérive de la machine touche tous les réglages.
            for turn in 0..5 {
                for k in 0..N.len() {
                    let i = (k * 3 + turn) % N.len();
                    FILS.store(N[i], Relaxed);
                    v[i][0].push(go(copy()));
                    v[i][2].push(go(Kind::Delete(vec![c.clone()])));
                    cold(&s);
                    v[i][1].push(go(copy()));
                    v[i][2].push(go(Kind::Delete(vec![c.clone()])));
                }
            }
            println!("{} : ms, médiane\n  fils  à chaud  à froid  suppression", d.display());
            for (n, v) in N.iter().zip(&mut v) {
                let m = v.each_mut().map(|v| {
                    v.sort_by(f32::total_cmp);
                    v[v.len() / 2]
                });
                println!("  {n:4} {:8.0} {:8.0} {:8.0}", m[0], m[1], m[2]);
            }
            fs::remove_dir(&d).unwrap();
        }
        FILS.store(0, Relaxed);
    }

    #[test]
    #[ignore]
    fn mesure_disque() {
        let (Some(s), Some(d)) = (std::env::var_os("AC_SOURCE"), std::env::var_os("AC_CIBLE")) else { return };
        let (s, d) = (PathBuf::from(s), PathBuf::from(d).join(format!("ac-mesure-{}", std::process::id())));
        fs::create_dir_all(&d).unwrap();
        let go = |n: &str, k| {
            let t = Instant::now();
            let j = Job::start(k, || ());
            while !j.finished.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            println!("{n} : {:?}, {} erreur(s)", t.elapsed(), j.errors.lock().unwrap().len());
        };
        for _ in 0..2 {
            go("copie", Kind::Copy { src: vec![s.clone()], dest: d.clone(), exact: false, mv: false, clobber: false });
            let c = d.join(s.file_name().unwrap());
            let n = Command::new("diff").args(["-rq", "--no-dereference"]).arg(&s).arg(&c).output().unwrap().stdout.len();
            assert_eq!(n, 0, "copie différente");
            go("suppression", Kind::Delete(vec![c]));
        }
        fs::remove_dir(&d).unwrap();
    }
}
