//! Copie, déplacement, suppression, archives : une tâche = un thread.
//!
//! Règles de sûreté :
//!  - une cible n'est jamais écrite en place : on remplit un fichier temporaire
//!    du même dossier, puis on le renomme ; une copie interrompue ne laisse donc
//!    jamais un fichier tronqué ni n'abîme l'ancien ;
//!  - rien n'est écrasé sans réponse explicite (RENAME_NOREPLACE) ;
//!  - la source d'un déplacement n'est supprimée qu'après copie complète.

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

#[derive(Clone, Copy, PartialEq, Debug)]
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
    /// Ils devaient aller à la corbeille, et seront supprimés pour de bon.
    pub from_trash: bool,
}

pub enum RootAnswer {
    Password(String),
    Skip,
}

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
}

/// Modification du contenu d'une archive ; les chemins sont ceux des membres.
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
    /// Éléments qui demandent les droits administrateur, avant d'y toucher.
    pub root: Mutex<Option<RootAsk>>,
    root_answer: Mutex<Option<RootAnswer>>,
    answer: Mutex<Option<(Answer, bool)>>,
    cv: Condvar,
    pub finished: AtomicBool,
    pub started: Instant,
    /// À remesurer une fois la tâche finie.
    pub touched: Vec<PathBuf>,
}

impl Job {
    pub fn start(kind: Kind, wake: impl Fn() + Send + Sync + 'static) -> Arc<Job> {
        let n = |v: &[PathBuf]| match v {
            [one] => format!("« {} »", one.file_name().unwrap_or_default().to_string_lossy()),
            _ => format!("{} éléments", v.len()),
        };
        let (title, bytes, touched) = match &kind {
            Kind::Copy { src, dest, exact, mv, .. } => {
                let t = if *exact {
                    vec![dest.clone()]
                } else {
                    src.iter().filter_map(|s| s.file_name()).map(|f| dest.join(f)).collect()
                };
                (format!("{} {} → {}", if *mv { "Déplacement de" } else { "Copie de" }, n(src), crate::util::tilde(dest)), true, t)
            }
            Kind::Trash(v) => (format!("Mise à la corbeille de {}", n(v)), false, vec![]),
            Kind::Delete(v) => (format!("Suppression de {}", n(v)), false, vec![]),
            Kind::EmptyTrash(_) => ("Vidage de la corbeille".into(), false, vec![]),
            Kind::Restore(v) => (format!("Restauration de {}", n(v)), false, vec![]),
            Kind::Pack { list, .. } => match &list[..] {
                [(_, out)] => (format!("Compression vers {}", crate::util::tilde(out)), false, vec![]),
                _ => (format!("Compression en {} archives", list.len()), false, vec![]),
            },
            Kind::UnpackAll(v) => {
                let a: Vec<PathBuf> = v.iter().map(|x| x.0.clone()).collect();
                (format!("Extraction de {}", n(&a)), false, v.iter().filter_map(|x| x.1.clone()).collect())
            }
            Kind::Unpack { archive, dest, .. } => {
                (format!("Extraction de {}", n(std::slice::from_ref(archive))), false, vec![dest.clone()])
            }
            Kind::Modify { archive, .. } => (format!("Mise à jour de {}", n(std::slice::from_ref(archive))), false, vec![]),
        };
        let job = Arc::new(Job {
            title,
            cancel: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            total: AtomicU64::new(0),
            done: AtomicU64::new(0),
            bytes,
            current: Default::default(),
            errors: Default::default(),
            denied: Default::default(),
            question: Mutex::new(None),
            root: Mutex::new(None),
            root_answer: Mutex::new(None),
            answer: Mutex::new(None),
            cv: Condvar::new(),
            finished: AtomicBool::new(false),
            started: Instant::now(),
            touched,
        });
        let j = job.clone();
        std::thread::Builder::new()
            .name("tache".into())
            .spawn(move || {
                let mut r = Runner { j: &j, sticky: None, skipped: false, many: false, wake: &wake, woke: Mutex::new(None), refused: Default::default(), slow: vec![] };
                // Un groupe de fils par tâche : l'affichage garde les siens.
                // Quatre : au-delà, les verrous de btrfs ralentissent tout (mesuré).
                match rayon::ThreadPoolBuilder::new().num_threads(crate::util::cores().clamp(1, 4)).build() {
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
    /// Disques déjà examinés : lent ou non.
    slow: Vec<(u64, bool)>,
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
    io::Error::new(io::ErrorKind::Interrupted, "annulé")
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

pub fn rename_noreplace(a: &Path, b: &Path) -> Res {
    match rustix::fs::renameat_with(CWD, a, CWD, b, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        // Système de fichiers sans RENAME_NOREPLACE (réseau, vieux FUSE).
        Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS) => {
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

impl Runner<'_> {
    fn check(&self) -> Res {
        while self.j.paused.load(Relaxed) && !self.j.cancel.load(Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(80));
        }
        if self.j.cancel.load(Relaxed) { Err(cancelled()) } else { Ok(()) }
    }

    /// Met de côté ce qui demande les droits administrateur et les demande
    /// **avant** de toucher à quoi que ce soit. Rend ce qui reste à traiter.
    fn as_root(&self, v: Vec<PathBuf>, trash: bool) -> Vec<PathBuf> {
        use rayon::prelude::*;
        let hard: Vec<bool> = v.par_iter().map(|p| needs_root(p, trash)).collect();
        let (mut mine, mut root) = (vec![], vec![]);
        for (p, h) in v.into_iter().zip(hard) {
            if h { root.push(p) } else { mine.push(p) }
        }
        if root.is_empty() {
            return mine;
        }
        let mut refused = None;
        let password = loop {
            *self.j.root_answer.lock().unwrap() = None;
            *self.j.root.lock().unwrap() = Some(RootAsk { paths: root.clone(), refused: refused.take(), from_trash: trash });
            (self.wake)();
            let mut g = self.j.root_answer.lock().unwrap();
            let a = loop {
                if self.j.cancel.load(Relaxed) {
                    return vec![];
                }
                if let Some(a) = g.take() {
                    break a;
                }
                g = self.j.cv.wait_timeout(g, Duration::from_millis(300)).unwrap().0;
            };
            drop(g);
            match a {
                RootAnswer::Skip => {
                    self.j.done.fetch_add(root.len() as u64, Relaxed);
                    return mine;
                }
                RootAnswer::Password(w) => {
                    let w = Secret(w);
                    match sudo(&w.0, &[OsStr::new("true")]) {
                        Ok(()) => break w,
                        Err(e) => refused = Some(e.to_string()),
                    }
                }
            }
        };
        for lot in root.chunks(400) {
            if self.check().is_err() {
                return vec![];
            }
            self.label(&lot[0]);
            let mut a = vec![OsStr::new("rm"), OsStr::new("-rf"), OsStr::new("--one-file-system"), OsStr::new("--")];
            a.extend(lot.iter().map(|p| p.as_os_str()));
            let r = sudo(&password.0, &a);
            for p in lot {
                if fs::symlink_metadata(p).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
                    let _ = crate::special::info_of(p).map(fs::remove_file);
                } else {
                    let e = r.as_ref().err().map_or("toujours là".into(), |e| e.to_string());
                    self.fail(p, &other(e));
                }
                self.j.done.fetch_add(1, Relaxed);
            }
        }
        mine
    }

    fn fail(&self, p: &Path, e: &io::Error) {
        if self.j.cancel.load(Relaxed) {
            return;
        }
        if e.kind() == io::ErrorKind::PermissionDenied {
            self.j.denied.lock().unwrap().push(p.to_path_buf());
        }
        self.j.errors.lock().unwrap().push(format!("{} : {}", crate::util::tilde(p), explain(e)));
    }

    fn run(&mut self, kind: Kind) {
        match kind {
            Kind::Copy { src, dest, exact, mv, clobber } => {
                if clobber {
                    self.sticky = Some(Answer::Overwrite);
                }
                // Un déplacement sur le même disque est un simple renommage :
                // inutile de compter les octets avant.
                let same = |s: &Path| {
                    let d = if exact { dest.parent().unwrap_or(&dest) } else { &dest };
                    matches!((fs::symlink_metadata(s), fs::metadata(d)), (Ok(a), Ok(b)) if a.dev() == b.dev())
                };
                for s in src.iter().filter(|s| !(mv && same(s))) {
                    self.count(s);
                }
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
            }
            Kind::Trash(v) | Kind::Delete(v) if v.is_empty() => {}
            Kind::Trash(v) => {
                self.j.total.store(v.len() as u64, Relaxed);
                for p in self.as_root(v, true) {
                    if self.check().is_err() {
                        break;
                    }
                    self.label(&p);
                    if let Err(e) = trash::delete(&p) {
                        let k = if parent_writable(&p) { io::ErrorKind::Other } else { io::ErrorKind::PermissionDenied };
                        self.fail(&p, &io::Error::new(k, e.to_string()));
                    }
                    self.j.done.fetch_add(1, Relaxed);
                }
            }
            Kind::Delete(v) => {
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
                let list = |d: &str| -> Vec<PathBuf> { fs::read_dir(root.join(d)).into_iter().flatten().flatten().map(|e| e.path()).collect() };
                let v = list("files");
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
                for i in list("info") {
                    let gone = i.file_stem().is_some_and(|n| fs::symlink_metadata(root.join("files").join(n)).is_err());
                    if gone && i.extension().is_some_and(|x| x == "trashinfo") {
                        let _ = fs::remove_file(i);
                    }
                }
                let _ = fs::remove_file(root.join("directorysizes"));
            }
            Kind::Restore(v) => {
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
            }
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
        let f = crate::archive::format(&name).ok_or_else(|| other("extension d'archive inconnue"))?;
        // Créée sous un autre nom : une archive incomplète ne remplace rien.
        let tmp = out.with_file_name(format!(".ac-{}-{}.{name}", std::process::id(), N.fetch_add(1, Relaxed)));
        let mut c = crate::archive::compression(f, &tmp, names, level);
        c.current_dir(base);
        let r = self.external(c, out).and_then(|()| fs::rename(&tmp, out));
        if r.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        r
    }

    /// Extrait à côté de l'archive : dans un dossier à son nom, sauf si elle
    /// ne contient déjà qu'un élément. Rien d'existant n'est touché.
    fn unpack_here(&self, archive: &Path) -> Res {
        let near = archive.parent().unwrap_or(Path::new("/"));
        let w = WorkDir::new(near)?;
        self.extract(archive, &[], &w.0)?;
        self.check()?;
        let mut root = fs::read_dir(&w.0)?.flatten();
        let (one, more) = (root.next().ok_or_else(|| other("archive vide"))?, root.next().is_some());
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
        fs::create_dir_all(dest)?;
        let w = WorkDir::new(dest)?;
        self.extract(archive, members, &w.0)?;
        Ok(w)
    }

    fn place(&mut self, w: WorkDir, strip: usize, dest: &Path) -> Res {
        let mut from = vec![w.0.clone()];
        for _ in 0..strip {
            from = from.iter().filter_map(|d| fs::read_dir(d).ok()).flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        }
        for e in from.iter().filter_map(|d| fs::read_dir(d).ok()).flatten().flatten() {
            self.check()?;
            if let Err(err) = self.one(&e.path(), &dest.join(e.file_name()), true) {
                self.fail(&dest.join(e.file_name()), &err);
            }
        }
        Ok(())
    }

    fn extract(&self, archive: &Path, members: &[String], to: &Path) -> Res {
        if members.is_empty() && crate::archive::is_windows_zip(archive) {
            // `unzip` décode aussi les accents de l'époque, que 7z perd. Son
            // code 1 n'est qu'un avertissement, justement sur ces chemins.
            let mut c = Command::new("sh");
            c.arg("-c").arg("unzip -qq -O cp850 -P '' -d \"$1\" -- \"$2\"; r=$?; [ $r -eq 82 ] && echo 'archive chiffrée' >&2; [ $r -le 1 ]").arg("sh").arg(to).arg(archive);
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
        let _un_a_la_fois = ARCHIVES.lock().unwrap_or_else(|e| e.into_inner());
        self.check()?;
        let archive = &fs::canonicalize(archive)?;
        let name = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let how = crate::archive::writable(&name).ok_or_else(|| other("ce format d'archive ne peut pas être modifié"))?;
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
                        let n = s.file_name().unwrap_or_default().to_str().ok_or_else(|| other("nom non UTF-8"))?;
                        let m = if into.is_empty() { n.to_string() } else { format!("{into}/{n}") };
                        if archive.starts_with(fs::canonicalize(&s)?) {
                            return Err(other("l'archive ne peut pas se contenir elle-même"));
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
            return Err(other("rien n'a été modifié dans l'archive"));
        }
        self.j.total.store(0, Relaxed);
        self.j.done.store(0, Relaxed);

        // 2. Retirer puis ajouter. `./` protège des noms commençant par @ ou -.
        let safe = |m: &String| if m.starts_with(['@', '-']) { format!("./{m}") } else { m.clone() };
        let mut cur = archive.clone();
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
                    let next = next.join(if half { "etape.tar.zst" } else { &name });
                    let mut at = OsString::from("@");
                    at.push(&cur);
                    let mut c = Command::new("bsdtar");
                    c.arg("-caf").arg(&next);
                    if half {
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
            return Err(other("7z supprime une archive devenue vide : supprimer plutôt le fichier lui-même"));
        }
        crate::archive::verify(&cur).map_err(other)?;
        let now = fs::metadata(archive)?;
        if (now.len(), now.mtime(), now.ino()) != (before.len(), before.mtime(), before.ino()) {
            return Err(other("l'archive a changé entre-temps, rien n'a été remplacé"));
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
    fn is_slow(&mut self, p: &Path) -> bool {
        let Ok(dev) = fs::metadata(p).map(|m| m.dev()) else { return crate::special::is_slow(p) };
        if let Some(x) = self.slow.iter().find(|x| x.0 == dev) {
            return x.1;
        }
        let slow = crate::special::is_slow(p);
        self.slow.push((dev, slow));
        slow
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
                return Err(other(format!("{} introuvable ({e})", c.get_program().to_string_lossy())));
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
        *self.j.answer.lock().unwrap() = None;
        *self.j.question.lock().unwrap() = Some(Question {
            src: s.into(),
            dst: d.into(),
            src_meta: (sm.len(), sm.mtime()),
            dst_meta: (dm.len(), dm.mtime()),
        });
        (self.wake)();
        let mut g = self.j.answer.lock().unwrap();
        loop {
            if self.j.cancel.load(Relaxed) {
                return Answer::Cancel;
            }
            if let Some((a, all)) = g.take() {
                if all {
                    self.sticky = Some(a);
                }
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
                return Err(other("impossible de copier un dossier dans lui-même"));
            }
        }
        if mv {
            match rename_noreplace(s, d) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
                Err(e) => return Err(e),
            }
        }
        let mut d = d.to_path_buf();
        let mut replace = false;
        if let Ok(dm) = fs::symlink_metadata(&d) {
            if (dm.dev(), dm.ino()) == (sm.dev(), sm.ino()) {
                return Err(other("la source et la cible sont le même fichier"));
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
                        return Ok(());
                    }
                }
                _ => {
                    if sm.is_dir() || dm.is_dir() {
                        return Err(other("un dossier ne peut pas remplacer un fichier, ni l'inverse"));
                    }
                    if mv && fs::rename(s, &d).is_ok() {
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
                return self.tree(s, &d, &sm, mv, false);
            }
            if mv {
                return self.fresh(s, &d, &sm, true);
            }
            // Rempli sous un nom caché, puis mis en place d'un coup : aucun
            // fichier tronqué ne se voit, sans renommer chacun d'eux.
            static N: AtomicU64 = AtomicU64::new(0);
            let tmp = d.with_file_name(format!(".ac-{}-{}.dir", std::process::id(), N.fetch_add(1, Relaxed)));
            let r = self.fresh(s, &tmp, &sm, false);
            // Même interrompue, la copie garde les fichiers déjà complets.
            return match rename_noreplace(&tmp, &d) {
                Err(e) if r.is_ok() || e.kind() != io::ErrorKind::NotFound => {
                    let _ = fs::remove_dir_all(&tmp);
                    r.and(Err(e))
                }
                _ => r,
            };
        }
        self.leaf(s, &d, &sm, replace)?;
        if mv {
            fs::remove_file(s)?;
        }
        Ok(())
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
        if mv { leave(s) } else { Ok(()) }
    }

    /// Copie `s` dans un dossier `d` qui n'existe pas encore.
    fn fresh(&self, s: &Path, d: &Path, sm: &fs::Metadata, mv: bool) -> Res {
        use rayon::prelude::*;
        fs::create_dir(d)?;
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
                    return fs::remove_file(&s);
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
        if mv { leave(s) } else { Ok(()) }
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
            std::os::unix::fs::symlink(fs::read_link(s)?, d)
        } else if sm.is_file() {
            self.data(s, d, sm)
        } else {
            Err(other("fichier spécial (tube, socket, périphérique) ignoré"))
        }
    }

    fn data(&self, s: &Path, tmp: &Path, sm: &fs::Metadata) -> Res {
        let mut i = File::open(s)?;
        let mut o = OpenOptions::new().write(true).create_new(true).mode(0o600).open(tmp)?;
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
        if !skip(0) && rustix::fs::ioctl_ficlone(&o, &i).map_err(|e| note(0, e)).is_ok() {
            self.j.done.fetch_add(sm.len(), Relaxed);
        } else {
            let mut copied = 0u64;
            while !skip(1) {
                self.check()?;
                match rustix::fs::copy_file_range(&i, None, &o, None, 8 << 20) {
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
            // Repli lecture/écriture : disques différents, ou fichiers virtuels
            // pour lesquels copy_file_range rend 0.
            if copied == 0 {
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
        }
        copy_xattrs(&i, &o);
        o.set_permissions(fs::Permissions::from_mode(sm.mode() & 0o777))?;
        stamp(&o, sm);
        Ok(())
    }
}

fn stamp(f: &File, m: &fs::Metadata) {
    let t = fs::FileTimes::new();
    let t = m.modified().map_or(t, |x| t.set_modified(x));
    let t = m.accessed().map_or(t, |x| t.set_accessed(x));
    let _ = f.set_times(t);
}

fn copy_xattrs(i: &File, o: &File) {
    let mut names = [0u8; 4096];
    let Ok(n) = rustix::fs::flistxattr(i, &mut names[..]) else { return };
    for name in names[..n].split(|b| *b == 0).filter(|n| n.starts_with(b"user.")) {
        let mut v = vec![0u8; 65536];
        if let Ok(k) = rustix::fs::fgetxattr(i, name, &mut v[..]) {
            let _ = rustix::fs::fsetxattr(o, name, &v[..k], rustix::fs::XattrFlags::empty());
        }
    }
}

/// Attend la fin du programme, au plus `ms` millisecondes.
pub fn wait_exit(c: &std::process::Child, ms: i32) {
    // SAFETY : simples appels système ; le descripteur est refermé ici.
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
fn needs_root(p: &Path, moving: bool) -> bool {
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

/// `sudo` lit le mot de passe dans un tube : il n'apparaît nulle part.
pub fn sudo(password: &str, args: &[&OsStr]) -> io::Result<()> {
    // sudo-rs s'il est installé, sinon l'ancien : mêmes options.
    static RS: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("sudo-rs").is_file())));
    let mut c = Command::new(if *RS { "sudo-rs" } else { "sudo" })
        .args(["-k", "-S", "-p", "", "--"])
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| other("sudo est introuvable"))?;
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
    eprintln!("message brut : {e:?}");
    Err(other(if e.contains("not in the sudoers") || e.contains("not allowed") || e.contains("I'm afraid") {
        "ce compte n'a pas les droits administrateur".to_string()
    } else if e.contains("password") || e.contains("try again") {
        "mot de passe refusé".into()
    } else {
        e.lines().find(|l| !l.trim().is_empty()).unwrap_or("sudo a échoué").to_string()
    }))
}

fn remove(p: &Path) -> Res {
    if fs::symlink_metadata(p)?.is_dir() { fs::remove_dir_all(p) } else { fs::remove_file(p) }
}

pub fn explain(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => "permission refusée".into(),
        io::ErrorKind::NotFound => "introuvable".into(),
        io::ErrorKind::AlreadyExists => "existe déjà".into(),
        io::ErrorKind::StorageFull => "disque plein".into(),
        io::ErrorKind::ReadOnlyFilesystem => "système de fichiers en lecture seule".into(),
        io::ErrorKind::NotADirectory => "n'est pas un dossier".into(),
        _ => e.to_string(),
    }
}

/// Crée `rel` sous `dir` : dossier si finit par « / », sinon fichier vide.
pub fn create(dir: &Path, rel: &str) -> Res<PathBuf> {
    let rel_t = rel.trim_end_matches('/');
    if rel_t.is_empty() {
        return Err(other("nom vide"));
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
            return Err(other("chemin suspect dans l'archive"));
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
        return Err(other("nom invalide"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn tmp(n: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("ac-ops-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("src/sub")).unwrap();
        fs::create_dir_all(p.join("dst")).unwrap();
        fs::write(p.join("src/a.txt"), "neuf").unwrap();
        fs::write(p.join("src/sub/b.txt"), "b").unwrap();
        std::os::unix::fs::symlink("a.txt", p.join("src/lien")).unwrap();
        Tmp(p)
    }
    fn run(src: &[PathBuf], dest: &Path, exact: bool, mv: bool, ans: Option<Answer>) -> Arc<Job> {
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
    fn txt(p: PathBuf) -> String {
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
