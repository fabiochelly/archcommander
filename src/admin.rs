//! Droits administrateur, demandés seulement quand un geste les réclame.
//!
//! Le mot de passe sert une fois, à lancer ce même programme par `sudo` avec
//! `--admin` ; il n'est pas gardé. Ce second processus n'a pas de fenêtre : il
//! lit des ordres sur son entrée et répond sur sa sortie. Il s'arrête quand on
//! le demande, quand la fenêtre se ferme, ou après cinq minutes sans servir.

use i18n::{tr, trn};
use crate::listing::Entry;
use crate::ops::{Answer, Job, Kind, Question};
use rustc_hash::FxHashMap;
use rustix::fs::{access, Access};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{fchown, lchown, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Sans servir pendant ce temps, les droits sont rendus.
const IDLE: Duration = Duration::from_secs(300);
const HELLO: &str = "archcommander-admin";

// ------------------------------------------------------------------ ordres
/// Geste simple, fait d'abord sans droits particuliers.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Step {
    Create { dir: PathBuf, rel: String },
    Rename(Vec<(PathBuf, PathBuf)>),
    Chmod(PathBuf, u32),
    Link { targets: Vec<PathBuf>, dir: PathBuf },
    /// Remplace le contenu de `to`, qui garde ses droits et son propriétaire.
    Put { file: PathBuf, to: PathBuf },
    /// Remplit `to`, un fichier vide que l'utilisateur vient de créer chez lui.
    Fetch { from: PathBuf, to: PathBuf },
    Erase(Vec<PathBuf>),
}

impl Step {
    pub fn run(&self) -> io::Result<()> {
        match self {
            Step::Create { dir, rel } => crate::ops::create(dir, rel).map(|p| {
                // Les dossiers créés en chemin suivent aussi celui qui les accueille.
                let mut v: Vec<&Path> = p.ancestors().take_while(|a| *a != dir).collect();
                v.reverse();
                v.into_iter().for_each(adopt);
            }),
            Step::Rename(plan) => {
                // Refusé dès le premier : dire pourquoi, et n'avoir rien fait.
                if let [(a, b)] = &plan[..] {
                    return crate::ops::rename_noreplace(a, b);
                }
                if plan.iter().any(|(a, b)| [a, b].iter().any(|p| p.parent().is_some_and(locked))) {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                match crate::rename::apply(plan.clone()) {
                    (_, None) => Ok(()),
                    (done, Some(e)) => Err(io::Error::other(trn!(done.len(), "{e} ({} renamed before stopping)", "{e} ({} renamed before stopping)", done.len()))),
                }
            }
            Step::Chmod(p, m) => fs::set_permissions(p, fs::Permissions::from_mode(*m)),
            Step::Link { targets, dir } => targets.iter().try_for_each(|t| std::os::unix::fs::symlink(t, dir.join(t.file_name().unwrap_or_default()))),
            Step::Put { file, to } => {
                // Un lien reste un lien : c'est sa cible qui change.
                let to = fs::canonicalize(to)?;
                let m = fs::metadata(&to)?;
                let tmp = to.with_file_name(format!(".ac-{}-remise.part", std::process::id()));
                let r = (|| {
                    let mut o = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
                    io::copy(&mut fs::File::open(file)?, &mut o)?;
                    // FAT n'a ni propriétaire ni droits : le reste vaut quand même.
                    let _ = fchown(&o, Some(m.uid()), Some(m.gid()));
                    let _ = o.set_permissions(fs::Permissions::from_mode(m.mode() & 0o7777));
                    o.sync_all()?;
                    fs::rename(&tmp, &to)
                })();
                if r.is_err() {
                    let _ = fs::remove_file(&tmp);
                }
                r
            }
            Step::Fetch { from, to } => {
                if !fs::metadata(from)?.is_file() {
                    return Err(io::Error::other(tr!("not a regular file")));
                }
                let mut o = fs::OpenOptions::new().write(true).custom_flags(libc::O_NOFOLLOW).open(to)?;
                io::copy(&mut fs::File::open(from)?, &mut o).map(drop)
            }
            Step::Erase(v) => {
                crate::ops::no_mounts(v)?;
                // Ne pas déborder sur un autre disque.
                let stay = if cfg!(target_os = "macos") { "-x" } else { "--one-file-system" };
                let o = std::process::Command::new("rm").args(["-rf", stay, "--"]).args(v).env("LC_ALL", "C").stdin(Stdio::null()).output()?;
                if o.status.success() { Ok(()) } else { Err(io::Error::other(String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or(tr!("failed")).to_string())) }
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
enum Order {
    List(PathBuf),
    Do(Step),
    Job(Kind),
    Answer(u64, Answer, bool),
    Pause(u64, bool),
    Stop(u64),
}

#[derive(Serialize, Deserialize, Debug)]
struct Fault(Option<i32>, String);

impl From<io::Error> for Fault {
    fn from(e: io::Error) -> Fault {
        Fault(e.raw_os_error().or(match e.kind() {
            io::ErrorKind::PermissionDenied => Some(libc::EACCES),
            io::ErrorKind::AlreadyExists => Some(libc::EEXIST),
            io::ErrorKind::NotFound => Some(libc::ENOENT),
            _ => None,
        }), e.to_string())
    }
}
impl From<Fault> for io::Error {
    fn from(f: Fault) -> io::Error {
        f.0.map_or_else(|| io::Error::other(f.1), io::Error::from_raw_os_error)
    }
}

#[derive(Serialize, Deserialize)]
enum Reply {
    List(Result<(Vec<Entry>, Option<(u64, u64)>), Fault>),
    Did(Result<(), Fault>),
    Tick { total: u64, done: u64, current: String, errors: Vec<String> },
    Ask { src: PathBuf, dst: PathBuf, src_meta: (u64, i64), dst_meta: (u64, i64) },
    End,
}

// ------------------------------------------------------------ côté fenêtre
type Waiters = Arc<Mutex<Option<FxHashMap<u64, Sender<Reply>>>>>;

pub struct Session {
    to: Mutex<Box<dyn Write + Send>>,
    wait: Waiters,
    next: AtomicU64,
    used: Mutex<Instant>,
    jobs: AtomicU64,
}

static LIVE: Mutex<Option<Arc<Session>>> = Mutex::new(None);

/// Les droits en cours, s'il y en a.
pub fn live() -> Option<Arc<Session>> {
    let mut l = LIVE.lock().unwrap();
    let over = l.as_ref().is_some_and(|s| s.wait.lock().unwrap().is_none() || (s.jobs.load(Relaxed) == 0 && s.used.lock().unwrap().elapsed() > IDLE));
    if over {
        *l = None;
    }
    l.clone()
}

/// Rend les droits ; une tâche en cours va d'abord à son terme.
pub fn close() {
    *LIVE.lock().unwrap() = None;
}

/// Demande les droits. L'erreur est à montrer telle quelle.
pub fn open(password: &str) -> io::Result<Arc<Session>> {
    crate::ops::sudo(password, &["true".as_ref()])?;
    let me = std::env::current_exe()?;
    // Recompilé depuis son lancement : l'original reste joignable par là.
    let me = if me.exists() { me } else { format!("/proc/{}/exe", std::process::id()).into() };
    let mut c = crate::ops::sudo_command(&[me.as_os_str(), "--lang".as_ref(), i18n::code().as_ref(), "--admin".as_ref()]).stderr(Stdio::null()).spawn()?;
    let (mut i, o) = (c.stdin.take().unwrap(), c.stdout.take().unwrap());
    i.write_all(password.as_bytes())?;
    i.write_all(b"\n")?;
    let (tx, rx) = channel();
    let wait: Waiters = Arc::new(Mutex::new(Some(Default::default())));
    let w = wait.clone();
    std::thread::spawn(move || {
        let mut o = BufReader::new(o);
        let mut l = String::new();
        let ok = o.read_line(&mut l).is_ok() && l.trim() == HELLO;
        let _ = tx.send(ok);
        if ok {
            receive(o, &w);
        }
        *w.lock().unwrap() = None;
        let _ = c.wait();
    });
    if !rx.recv_timeout(Duration::from_secs(20)).unwrap_or(false) {
        return Err(io::Error::other(tr!("sudo could not start ArchCommander as administrator")));
    }
    let s = Arc::new(Session::new(i, wait));
    *LIVE.lock().unwrap() = Some(s.clone());
    // L'oubli ne dépend pas d'une fenêtre qui se redessine.
    std::thread::spawn(|| {
        while live().is_some() {
            std::thread::sleep(Duration::from_secs(10));
        }
    });
    Ok(s)
}

fn receive(o: impl BufRead, w: &Waiters) {
    for l in o.lines().map_while(Result::ok) {
        let Ok((id, r)) = serde_json::from_str::<(u64, Reply)>(&l) else { continue };
        if let Some(t) = w.lock().unwrap().as_ref().and_then(|m| m.get(&id)) {
            let _ = t.send(r);
        }
    }
}

fn gone() -> io::Error {
    io::Error::other(tr!("administrator rights have been given up"))
}

impl Session {
    fn new(to: impl Write + Send + 'static, wait: Waiters) -> Session {
        Session { to: Mutex::new(Box::new(to)), wait, next: AtomicU64::new(1), used: Mutex::new(Instant::now()), jobs: AtomicU64::new(0) }
    }

    fn send(&self, id: u64, o: &Order) -> io::Result<()> {
        *self.used.lock().unwrap() = Instant::now();
        let mut l = serde_json::to_vec(&(id, o)).map_err(|_| io::Error::other(tr!("file name that sudo cannot pass on")))?;
        l.push(b'\n');
        let mut t = self.to.lock().unwrap();
        t.write_all(&l).and_then(|_| t.flush()).map_err(|_| gone())
    }

    fn ask(&self, o: &Order) -> io::Result<(u64, Receiver<Reply>)> {
        let (id, (tx, rx)) = (self.next.fetch_add(1, Relaxed), channel());
        self.wait.lock().unwrap().as_mut().ok_or_else(gone)?.insert(id, tx);
        self.send(id, o)?;
        Ok((id, rx))
    }

    fn forget(&self, id: u64) {
        if let Some(m) = self.wait.lock().unwrap().as_mut() {
            m.remove(&id);
        }
        *self.used.lock().unwrap() = Instant::now();
    }

    pub fn list(&self, dir: &Path) -> io::Result<(Vec<Entry>, Option<(u64, u64)>)> {
        let (id, rx) = self.ask(&Order::List(dir.into()))?;
        let r = rx.recv();
        self.forget(id);
        match r {
            Ok(Reply::List(r)) => Ok(r?),
            _ => Err(gone()),
        }
    }

    pub fn run(&self, s: &Step) -> io::Result<()> {
        let (id, rx) = self.ask(&Order::Do(s.clone()))?;
        let r = rx.recv();
        self.forget(id);
        match r {
            Ok(Reply::Did(r)) => Ok(r?),
            _ => Err(gone()),
        }
    }

    /// Fait faire une tâche entière ; avancement, questions, pause et arrêt
    /// passent par `j`, comme si elle se faisait ici.
    pub fn job(&self, k: Kind, j: &Job, ask: impl Fn(Question) -> (Answer, bool), wake: &dyn Fn()) -> io::Result<()> {
        self.jobs.fetch_add(1, Relaxed);
        let r = self.relay(k, j, ask, wake);
        self.jobs.fetch_sub(1, Relaxed);
        r
    }

    fn relay(&self, k: Kind, j: &Job, ask: impl Fn(Question) -> (Answer, bool), wake: &dyn Fn()) -> io::Result<()> {
        let (id, rx) = self.ask(&Order::Job(k))?;
        let base = (j.total.load(Relaxed), j.done.load(Relaxed));
        let (mut stopped, mut paused) = (false, false);
        let r = loop {
            if j.cancel.load(Relaxed) && !std::mem::replace(&mut stopped, true) {
                let _ = self.send(id, &Order::Stop(id));
            }
            let p = j.paused.load(Relaxed);
            if p != std::mem::replace(&mut paused, p) {
                let _ = self.send(id, &Order::Pause(id, p));
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Reply::Tick { total, done, current, errors }) => {
                    if j.bytes {
                        j.total.store(base.0 + total, Relaxed);
                        j.done.store(base.1 + done, Relaxed);
                    }
                    *j.current.lock().unwrap() = current;
                    j.errors.lock().unwrap().extend(errors);
                    wake();
                }
                Ok(Reply::Ask { src, dst, src_meta, dst_meta }) => {
                    let (a, all) = ask(Question { src, dst, src_meta, dst_meta });
                    let _ = self.send(id, &Order::Answer(id, a, all));
                }
                Ok(Reply::End) => break Ok(()),
                Ok(Reply::Did(Err(e))) => break Err(e.into()),
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break Err(gone()),
            }
        };
        self.forget(id);
        r
    }
}

// ------------------------------------------------------ côté administrateur
/// Ce processus agit-il pour un autre ?
static ACTING: AtomicBool = AtomicBool::new(false);

pub fn acting() -> bool {
    ACTING.load(Relaxed)
}

/// Ce qu'on crée appartient à qui possède le dossier d'accueil : un fichier
/// sorti de /boot vers le dossier personnel n'y reste pas à root.
pub fn adopt(p: &Path) {
    if ACTING.load(Relaxed)
        && let Some(m) = p.parent().and_then(|d| fs::metadata(d).ok())
    {
        let _ = lchown(p, Some(m.uid()), Some(m.gid()));
    }
}

/// `archcommander --admin`, lancé par sudo.
pub fn main() {
    // SAFETY : réglage du processus, avant tout autre fil.
    unsafe { libc::umask(0o022) };
    ACTING.store(true, Relaxed);
    println!("{HELLO}");
    let _ = io::stdout().flush();
    serve(io::stdin(), io::stdout());
}

fn serve(i: impl Read, o: impl Write + Send + 'static) {
    let o = Arc::new(Mutex::new(o));
    let say = move |id: u64, r: Reply| {
        let Ok(mut l) = serde_json::to_vec(&(id, r)) else { return };
        l.push(b'\n');
        let mut o = o.lock().unwrap();
        let _ = o.write_all(&l).and_then(|_| o.flush());
    };
    let jobs: Arc<Mutex<FxHashMap<u64, Arc<Job>>>> = Default::default();
    for l in BufReader::new(i).split(b'\n').map_while(Result::ok) {
        // Une ligne étrangère (le mot de passe, si sudo n'en voulait pas) est ignorée.
        let Ok((id, order)) = serde_json::from_slice::<(u64, Order)>(&l) else { continue };
        let job = |id| jobs.lock().unwrap().get(&id).cloned();
        match order {
            Order::Answer(id, a, all) => drop(job(id).map(|j| j.reply(a, all))),
            Order::Pause(id, on) => drop(job(id).map(|j| j.paused.store(on, Relaxed))),
            Order::Stop(id) => drop(job(id).map(|j| j.stop())),
            Order::List(d) => {
                let say = say.clone();
                std::thread::spawn(move || {
                    let space = rustix::fs::statvfs(&d).ok().filter(|s| s.f_blocks > 0).map(|s| (s.f_bavail * s.f_frsize, s.f_blocks * s.f_frsize));
                    say(id, Reply::List(crate::listing::read(&d).map(|v| (v, space)).map_err(Fault::from)));
                });
            }
            Order::Do(s) => {
                let say = say.clone();
                std::thread::spawn(move || say(id, Reply::Did(s.run().map_err(Fault::from))));
            }
            Order::Job(k) => {
                // Le dossier d'accueil peut manquer, comme pour une copie ordinaire.
                if let Kind::Copy { dest, exact, .. } = &k {
                    let d = if *exact { dest.parent().unwrap_or(dest) } else { dest };
                    let mut new: Vec<&Path> = d.ancestors().take_while(|a| !a.exists()).collect();
                    new.reverse();
                    if let Err(e) = fs::create_dir_all(d) {
                        say(id, Reply::Did(Err(e.into())));
                        continue;
                    }
                    new.into_iter().for_each(adopt);
                }
                let j = Job::start(k, || ());
                jobs.lock().unwrap().insert(id, j.clone());
                let (say, jobs) = (say.clone(), jobs.clone());
                std::thread::spawn(move || {
                    let (mut told, mut last, mut asked) = (0, (0, 0, String::new()), false);
                    loop {
                        let end = j.finished.load(Relaxed);
                        let errors: Vec<String> = j.errors.lock().unwrap()[told..].to_vec();
                        told += errors.len();
                        let now = (j.total.load(Relaxed), j.done.load(Relaxed), j.current.lock().unwrap().clone());
                        if now != last || !errors.is_empty() {
                            say(id, Reply::Tick { total: now.0, done: now.1, current: now.2.clone(), errors });
                            last = now;
                        }
                        if end {
                            break;
                        }
                        let q = j.question.lock().unwrap().as_ref().map(|q| Reply::Ask { src: q.src.clone(), dst: q.dst.clone(), src_meta: q.src_meta, dst_meta: q.dst_meta });
                        let on = q.is_some();
                        if let Some(q) = q.filter(|_| !asked) {
                            say(id, q);
                        }
                        asked = on;
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    jobs.lock().unwrap().remove(&id);
                    say(id, Reply::End);
                });
            }
        }
    }
    // La fenêtre est partie : arrêter proprement, sans laisser de fichier partiel.
    jobs.lock().unwrap().values().for_each(|j| j.stop());
    let t = Instant::now();
    while !jobs.lock().unwrap().is_empty() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

// -------------------------------------------------------------- faut-il ?
fn refused(p: &Path, a: Access) -> bool {
    matches!(access(p, a), Err(Errno::ACCESS | Errno::PERM))
}

/// Fichier ou dossier que les droits interdisent de lire.
pub fn hidden(p: &Path) -> bool {
    crate::net::split(p).is_none() && refused(p, Access::READ_OK)
}

/// Fichier que les droits interdisent de modifier.
pub fn fixed(p: &Path) -> bool {
    crate::net::split(p).is_none() && refused(p, Access::WRITE_OK)
}

/// Dossier (existant ou à créer) où les droits interdisent d'écrire.
pub fn locked(d: &Path) -> bool {
    if rustix::process::geteuid().is_root() || crate::net::split(d).is_some() {
        return false;
    }
    for a in d.ancestors() {
        match access(a, Access::WRITE_OK | Access::EXEC_OK) {
            Err(Errno::NOENT) => {}
            Err(Errno::ACCESS | Errno::PERM) => return true,
            _ => return false,
        }
    }
    false
}

/// Contient quelque chose d'illisible.
fn unreadable(p: &Path) -> bool {
    use rayon::prelude::*;
    let m = match fs::symlink_metadata(p) {
        Err(e) => return e.kind() == io::ErrorKind::PermissionDenied,
        Ok(m) => m,
    };
    if !m.is_dir() {
        return m.is_file() && refused(p, Access::READ_OK);
    }
    match fs::read_dir(p) {
        Err(e) => e.kind() == io::ErrorKind::PermissionDenied,
        Ok(d) => {
            let v: Vec<PathBuf> = d.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir() || t.is_file())).map(|e| e.path()).collect();
            v.par_iter().with_min_len(64).any(|p| unreadable(p))
        }
    }
}

/// Ce qu'une copie ou un déplacement ne pourrait pas faire sans ces droits.
pub fn needed(src: &[PathBuf], dest: &Path, exact: bool, mv: bool) -> Vec<PathBuf> {
    if rustix::process::geteuid().is_root() {
        return vec![];
    }
    let d = if exact { dest.parent().unwrap_or(dest) } else { dest };
    let mut v: Vec<PathBuf> = locked(d).then(|| d.to_path_buf()).into_iter().collect();
    v.extend(src.iter().filter(|s| crate::net::split(s).is_none() && ((mv && crate::ops::needs_root(s, true)) || unreadable(s))).cloned());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Les deux côtés dans le même processus, sans droits particuliers.
    fn pair() -> Session {
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let (r, w) = (a.try_clone().unwrap(), a);
        let (r2, w2) = (b.try_clone().unwrap(), b);
        std::thread::spawn(move || serve(r2, w2));
        let wait: Waiters = Arc::new(Mutex::new(Some(Default::default())));
        let k = wait.clone();
        std::thread::spawn(move || {
            receive(BufReader::new(r), &k);
            *k.lock().unwrap() = None;
        });
        Session::new(w, wait)
    }

    #[test]
    fn ordres() {
        let d = std::env::temp_dir().join(format!("ac-admin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("src/sous")).unwrap();
        fs::write(d.join("src/a"), "un").unwrap();
        fs::write(d.join("src/sous/b"), "deux").unwrap();
        let s = pair();
        // Une ligne illisible ne dérange pas la suite.
        s.to.lock().unwrap().write_all(b"mot de passe\n").unwrap();
        let (v, space) = s.list(&d.join("src")).unwrap();
        assert_eq!((v.len(), space.is_some()), (2, true));
        assert_eq!(s.list(&d.join("rien")).unwrap_err().kind(), io::ErrorKind::NotFound);
        s.run(&Step::Create { dir: d.clone(), rel: "x/y/".into() }).unwrap();
        assert!(d.join("x/y").is_dir());
        assert_eq!(s.run(&Step::Create { dir: d.clone(), rel: "x".into() }).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        s.run(&Step::Rename(vec![(d.join("x"), d.join("z"))])).unwrap();
        // Remise en place : contenu neuf, droits gardés, lien respecté.
        fs::write(d.join("conf"), "vieux").unwrap();
        fs::set_permissions(d.join("conf"), fs::Permissions::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink("conf", d.join("lien")).unwrap();
        fs::write(d.join("copie"), "").unwrap();
        s.run(&Step::Fetch { from: d.join("lien"), to: d.join("copie") }).unwrap();
        assert_eq!(fs::read_to_string(d.join("copie")).unwrap(), "vieux");
        fs::write(d.join("copie"), "neuf").unwrap();
        s.run(&Step::Put { file: d.join("copie"), to: d.join("lien") }).unwrap();
        assert_eq!(fs::read_to_string(d.join("conf")).unwrap(), "neuf");
        assert_eq!(fs::metadata(d.join("conf")).unwrap().mode() & 0o777, 0o640);
        assert!(d.join("lien").is_symlink());
        // Tâche complète, dossier d'accueil à créer, puis une question.
        let job = |mv, ans: Option<Answer>| {
            let k = Kind::Copy { src: vec![d.join("src")], dest: d.join("neuf/la"), exact: false, mv, clobber: false };
            let j = Job::blank(true);
            s.job(k, &j, |_| (ans.expect("question inattendue"), true), &|| ()).unwrap();
            assert!(j.errors.lock().unwrap().is_empty());
            j.done.load(Relaxed)
        };
        assert_eq!(job(false, None), 6);
        assert_eq!(fs::read_to_string(d.join("neuf/la/src/sous/b")).unwrap(), "deux");
        fs::write(d.join("src/a"), "trois").unwrap();
        job(true, Some(Answer::Overwrite));
        assert_eq!(fs::read_to_string(d.join("neuf/la/src/a")).unwrap(), "trois");
        assert!(!d.join("src").exists());
        s.run(&Step::Erase(vec![d.join("neuf")])).unwrap();
        assert!(!d.join("neuf").exists());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn besoin() {
        if rustix::process::geteuid().is_root() {
            return;
        }
        let d = std::env::temp_dir().join(format!("ac-besoin-{}", std::process::id()));
        fs::create_dir_all(d.join("a/b")).unwrap();
        fs::write(d.join("a/b/c"), "x").unwrap();
        let src = [d.join("a")];
        assert!(needed(&src, &d, false, false).is_empty());
        assert!(needed(&src, &d.join("à/créer"), false, true).is_empty());
        assert_eq!(needed(&src, Path::new("/etc"), false, false), [PathBuf::from("/etc")]);
        assert_eq!(needed(&src, Path::new("/etc/nouveau/dossier"), false, false).len(), 1);
        assert_eq!(needed(&["/etc/passwd".into()], &d, false, true), [PathBuf::from("/etc/passwd")]);
        assert!(needed(&["/etc/passwd".into()], &d, false, false).is_empty());
        fs::set_permissions(d.join("a/b/c"), fs::Permissions::from_mode(0)).unwrap();
        assert_eq!(needed(&src, &d, false, false), src);
        assert!(fixed(Path::new("/etc/passwd")) && !hidden(Path::new("/etc/passwd")) && !hidden(&d.join("absent")));
        fs::remove_dir_all(d).unwrap();
    }
}
