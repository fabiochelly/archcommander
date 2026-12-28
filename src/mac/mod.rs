//! Ce qui est propre à macOS. Rien d'ici n'est compilé sous Linux.
//!
//! Version simple : ni mémoire, ni SSH, ni partages réseau, et les terminaux
//! s'arrêtent avec l'application.

pub mod archive;
mod watch;
pub use watch::Watcher;

use crate::special::Mount;
use i18n::tr;
use std::collections::HashMap;
use std::ffi::CStr;
use std::fs::{self, File};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

// --------------------------------------------------------------- démarrage
/// Lancée depuis le Finder, l'application n'a ni les outils de Homebrew dans
/// son PATH, ni de langue : les terminaux en hériteraient.
/// À appeler avant tout autre fil.
pub fn environment() {
    let path = std::env::var("PATH").unwrap_or("/usr/bin:/bin:/usr/sbin:/sbin".into());
    let more: Vec<_> = ["/opt/homebrew/bin", "/usr/local/bin"].into_iter().filter(|d| !path.split(':').any(|p| p == *d)).collect();
    // SAFETY : un seul fil à cet instant.
    unsafe {
        std::env::set_var("PATH", more.into_iter().chain([path.as_str()]).collect::<Vec<_>>().join(":"));
        if ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|k| std::env::var_os(k).is_none()) {
            std::env::set_var("LANG", "en_US.UTF-8");
        }
    }
}

// --------------------------------------------------------------- raccourcis
/// Cmd vaut Ctrl, et Ctrl garde son sens. `term` : la frappe va à un terminal,
/// où Cmd prend les raccourcis de l'application (Ctrl+Maj sous Linux) ;
/// `typing` : elle va à un champ, qui a déjà ses touches de Mac.
pub fn keys(raw: &mut egui::RawInput, term: bool, typing: bool) {
    use egui::{Event, Key, Modifiers};
    let both = |m: &mut Modifiers| m.ctrl |= m.mac_cmd;
    for e in &mut raw.events {
        match e {
            Event::Key { key, modifiers: m, .. } if m.mac_cmd => {
                let edits = matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Backspace | Key::Delete);
                m.ctrl |= !(typing && edits);
                m.shift |= term && *key != Key::Comma;
            }
            Event::ModifiersChanged(m) => both(m),
            Event::PointerButton { modifiers, .. } | Event::MouseWheel { modifiers, .. } => both(modifiers),
            _ => {}
        }
    }
    if term {
        let copy = |pressed| Event::Key { key: Key::C, physical_key: None, pressed, repeat: false, modifiers: Modifiers { shift: true, ctrl: true, ..Default::default() } };
        raw.events.retain(|e| !matches!(e, Event::Cut));
        for e in &mut raw.events {
            if matches!(e, Event::Copy) {
                *e = copy(true);
            }
        }
    }
}

/// « Ctrl+T » s'écrit « Cmd+T ». Restent à Ctrl : Tab, que macOS garde pour
/// changer d'application, et Q, qui quitterait.
pub fn shown(keys: &'static str) -> &'static str {
    static DONE: LazyLock<Mutex<HashMap<&str, &str>>> = LazyLock::new(Default::default);
    if !keys.contains("Ctrl+") {
        return keys;
    }
    DONE.lock().unwrap().entry(keys).or_insert_with(|| {
        let one = |k: &str| if k.contains("Tab") || k.ends_with("Ctrl+Q") { k.to_string() } else { k.replace("Ctrl+", "Cmd+") };
        keys.split(" · ").map(one).collect::<Vec<_>>().join(" · ").leak()
    })
}

// ------------------------------------------------------------------ disques
pub struct Volume {
    pub dev: String,
    pub at: PathBuf,
    pub kind: String,
    pub local: bool,
}

fn text(c: &[libc::c_char]) -> String {
    // SAFETY : le noyau termine ces chaînes par un zéro.
    unsafe { CStr::from_ptr(c.as_ptr()) }.to_string_lossy().into_owned()
}

/// Tout ce qui est monté. Le noyau répond sans interroger les disques.
pub fn volumes() -> Vec<Volume> {
    // SAFETY : la taille donnée est celle du tampon ; seules les entrées remplies sont lues.
    let all = unsafe {
        let n = libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT).max(0) as usize + 8;
        let mut v: Vec<libc::statfs> = Vec::with_capacity(n);
        let n = libc::getfsstat(v.as_mut_ptr(), (n * size_of::<libc::statfs>()) as _, libc::MNT_NOWAIT).max(0) as usize;
        v.set_len(n);
        v
    };
    all.iter().map(|s| Volume { dev: text(&s.f_mntfromname), at: text(&s.f_mntonname).into(), kind: text(&s.f_fstypename), local: s.f_flags & libc::MNT_LOCAL as u32 != 0 }).collect()
}

/// Dossiers à ne jamais traverser en mesurant : réseau, pseudo-systèmes, et
/// `/System/Volumes`, où le disque principal apparaît une seconde fois.
pub fn skipped() -> Vec<PathBuf> {
    let far = volumes().into_iter().filter(|v| !v.local || v.kind == "devfs" || v.kind == "autofs").map(|v| v.at);
    far.chain(["/dev", "/System/Volumes"].map(PathBuf::from)).collect()
}

/// Volumes amovibles, images disque et partages : ceux de `/Volumes`.
pub fn media() -> Vec<Mount> {
    volumes().into_iter().filter(|v| v.at.starts_with("/Volumes")).map(|v| Mount { dev: v.dev, at: v.at }).collect()
}

pub fn eject(m: &Mount) -> Result<String, String> {
    let name = m.name();
    let o = Command::new("diskutil").arg("eject").arg(&m.at).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if o.status.success() {
        return Ok(tr!("“{name}” is ejected"));
    }
    let e = [o.stderr, o.stdout].concat();
    Err(String::from_utf8_lossy(&e).lines().find(|l| !l.trim().is_empty()).unwrap_or(tr!("failed")).into())
}

// ---------------------------------------------------------------- corbeille
/// Fiches des éléments jetés d'ici : macOS ne dit pas d'où vient ce qui est dans
/// sa corbeille. Chaque fiche porte la clé du chemin qu'il y a pris.
fn notes() -> PathBuf {
    crate::config::state_file().with_file_name("corbeille")
}

pub fn note_of(p: &Path) -> PathBuf {
    notes().join(format!("{:016x}.trashinfo", crate::index::path_key(p)))
}

pub fn trash(p: &Path) -> Result<(), String> {
    use objc2_foundation::{NSFileManager, NSURL};
    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::from_file_path(p).ok_or(tr!("invalid path"))?;
        let mut to = None;
        NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, Some(&mut to)).map_err(|e| e.localizedDescription().to_string())?;
        if let Some(to) = to.and_then(|u| u.to_file_path()) {
            let _ = fs::create_dir_all(notes());
            let _ = fs::write(note_of(&to), format!("[Trash Info]\nPath={}\nAt={}\n", crate::util::uri(p), crate::util::uri(&to)));
        }
        Ok(())
    })
}

/// L'élément de la corbeille qui était en `at`.
pub fn in_trash(at: &Path, ino: u64) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::MetadataExt;
    fs::read_dir(notes()).ok()?.flatten().find_map(|n| {
        let s = fs::read(n.path()).ok()?;
        let get = |k: &[u8]| s.split(|b| *b == b'\n').find_map(|l| l.strip_prefix(k)).map(|v| PathBuf::from(std::ffi::OsString::from_vec(crate::util::percent(v))));
        let p = get(b"At=")?;
        (get(b"Path=")? == at && fs::symlink_metadata(&p).is_ok_and(|m| m.ino() == ino)).then_some(p)
    })
}

// -------------------------------------------------------------------- copie
/// Clone instantané, si le disque le permet (APFS) : contenu, dates, droits et
/// attributs. `to` ne doit pas exister.
pub fn clone(from: &File, to: &Path) -> bool {
    rustix::fs::fclonefileat(from, rustix::fs::CWD, to, rustix::fs::CloneFlags::empty()).is_ok()
}

/// Étiquettes du Finder, provenance, règles d'accès : tout ce qui n'est pas le contenu.
pub fn copy_attributes(i: &File, o: &File) {
    // SAFETY : deux descripteurs ouverts ; pas d'état à rendre.
    unsafe { libc::fcopyfile(i.as_raw_fd(), o.as_raw_fd(), std::ptr::null_mut(), libc::COPYFILE_XATTR | libc::COPYFILE_ACL) };
}

/// Attend que le disque qui porte `f` ait vraiment tout écrit.
pub fn flush(f: &File) -> io::Result<()> {
    unsafe extern "C" {
        fn fsync_volume_np(fd: libc::c_int, flags: libc::c_int) -> libc::c_int;
    }
    const FULL: libc::c_int = 1;
    const WAIT: libc::c_int = 2;
    // SAFETY : simple appel système sur un descripteur ouvert.
    if unsafe { fsync_volume_np(f.as_raw_fd(), FULL | WAIT) } == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    // Chaque fichier a déjà été écrit à sa fermeture (voir `ops::close`).
    if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL | libc::ENOTTY)) { Ok(()) } else { Err(e) }
}

// ---------------------------------------------------------------- processus
pub fn comm(pid: i32) -> Option<String> {
    let mut b = [0u8; 256];
    // SAFETY : la taille est celle du tampon.
    let n = unsafe { libc::proc_name(pid, b.as_mut_ptr().cast(), b.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&b[..n as usize]).into_owned())
}

pub fn cwd(pid: i32) -> Option<PathBuf> {
    // SAFETY : structure de nombres, remplie par le noyau et de la taille annoncée.
    let i = unsafe {
        let mut i: libc::proc_vnodepathinfo = std::mem::zeroed();
        let n = size_of_val(&i) as libc::c_int;
        if libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, (&raw mut i).cast(), n) != n {
            return None;
        }
        i
    };
    Some(text(i.pvi_cdir.vip_path.as_flattened()).into()).filter(|p: &PathBuf| p.is_absolute())
}

/// Le fil courant passe après le reste.
pub fn low_priority(idle: bool) {
    let q = if idle { libc::qos_class_t::QOS_CLASS_BACKGROUND } else { libc::qos_class_t::QOS_CLASS_UTILITY };
    // SAFETY : ne touche que le fil courant.
    unsafe { libc::pthread_set_qos_class_self_np(q, 0) };
}

/// Laisse trois secondes à un terminal qu'on ferme, puis force.
pub fn finish(shell: i32, front: i32) {
    let end = Instant::now() + Duration::from_secs(3);
    let alive = |p: i32| {
        // SAFETY : signal nul, simple question.
        p > 0 && unsafe { libc::kill(p, 0) } == 0
    };
    let mut done = false;
    while Instant::now() < end && !(done && (front == shell || !alive(-front))) {
        // SAFETY : c'est notre enfant ; son état ne nous intéresse pas.
        done = done || unsafe { libc::waitpid(shell, std::ptr::null_mut(), libc::WNOHANG) } != 0;
        std::thread::sleep(Duration::from_millis(30));
    }
    // SAFETY : le groupe au premier plan de ce terminal, puis son shell.
    unsafe {
        if front > 1 && front != shell {
            libc::killpg(front, libc::SIGKILL);
        }
        if !done {
            libc::kill(shell, libc::SIGKILL);
            libc::waitpid(shell, std::ptr::null_mut(), 0);
        }
    }
}

/// Réveille le fil d'un terminal (un `eventfd` sous Linux).
pub struct Wake(OwnedFd, OwnedFd);

impl Wake {
    pub fn new() -> io::Result<Wake> {
        let (r, w) = io::pipe()?;
        let (r, w) = (OwnedFd::from(r), OwnedFd::from(w));
        for f in [&r, &w] {
            rustix::fs::fcntl_setfl(f, rustix::fs::fcntl_getfl(f)? | rustix::fs::OFlags::NONBLOCK)?;
        }
        Ok(Wake(r, w))
    }
    pub fn door(&self) -> &OwnedFd {
        &self.1
    }
}
impl AsFd for Wake {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

/// L'autre bout d'un pty.
pub fn pty_user(pty: &OwnedFd) -> io::Result<OwnedFd> {
    use std::os::unix::fs::OpenOptionsExt;
    unsafe extern "C" {
        fn ptsname_r(fd: libc::c_int, buf: *mut libc::c_char, len: libc::size_t) -> libc::c_int;
    }
    let mut b = [0 as libc::c_char; 128];
    // SAFETY : la taille est celle du tampon, terminé par un zéro en cas de succès.
    if unsafe { ptsname_r(pty.as_raw_fd(), b.as_mut_ptr(), b.len()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    rustix::io::fcntl_setfd(pty, rustix::io::FdFlags::CLOEXEC)?;
    Ok(fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY).open(text(&b))?.into())
}

// ------------------------------------------------------------------- bureau
pub fn notify(title: &str, body: &str) {
    let s = ["on run a", "display notification (item 2 of a) with title (item 1 of a)", "end run"];
    let _ = Command::new("osascript").args(s.iter().flat_map(|l| ["-e", l])).args([title, body]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// Commande qui ouvre l'application de terminal `app` dans `cwd`. Une commande
/// à y lancer passe par un petit script, qui s'efface en démarrant.
pub fn terminal(app: &str, cmd: Option<&std::ffi::OsStr>, cwd: &Path) -> io::Result<Command> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    let mut c = Command::new("open");
    c.args(["-a", if app.is_empty() { "Terminal" } else { app }]);
    let Some(cmd) = cmd else {
        c.arg(cwd);
        return Ok(c);
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let f = std::env::temp_dir().join(format!("archcommander-{}-{now:x}.command", std::process::id()));
    let mut s = b"#!/bin/bash\nrm -f -- \"$0\"\ncd ".to_vec();
    s.extend_from_slice(crate::util::quote(cwd).as_bytes());
    s.extend_from_slice(b" || exit\n");
    s.extend_from_slice(cmd.as_bytes());
    s.push(b'\n');
    let mut o = fs::OpenOptions::new().write(true).create_new(true).mode(0o700).open(&f)?;
    io::Write::write_all(&mut o, &s)?;
    c.arg(f);
    Ok(c)
}

pub fn clipboard_set(files: &[PathBuf]) -> bool {
    arboard::Clipboard::new().and_then(|mut c| c.set().file_list(files)).is_ok()
}

pub fn clipboard_get() -> Option<Vec<PathBuf>> {
    Some(arboard::Clipboard::new().ok()?.get().file_list().unwrap_or_default())
}

// ------------------------------------------------------------------ polices
/// Police du système qui couvre presque toutes les écritures.
pub const ANY: &str = "/System/Library/Fonts/Supplemental/Arial Unicode.ttf";
const SYMBOLS: &str = "/System/Library/Fonts/Apple Symbols.ttf";

/// Polices du système qui ont un de ces caractères.
pub fn seek_fonts(want: &[char]) -> Vec<(PathBuf, u32)> {
    use skrifa::MetadataProvider;
    let has = |f: &&str| {
        let Some(b) = crate::theme::Map::open(Path::new(f)) else { return false };
        skrifa::FontRef::new(b.as_ref()).is_ok_and(|r| want.iter().any(|c| r.charmap().map(*c).is_some()))
    };
    [SYMBOLS, ANY].iter().filter(|f| has(f)).map(|f| (f.into(), 0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().canonicalize().unwrap().join(format!("ac-mac-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn disques() {
        let v = volumes();
        assert!(v.iter().any(|v| v.at == Path::new("/") && v.local));
        assert!(skipped().contains(&PathBuf::from("/dev")));
    }

    #[test]
    fn processus() {
        let me = std::process::id() as i32;
        assert_eq!(cwd(me), std::env::current_dir().ok());
        assert!(comm(me).is_some_and(|n| !n.is_empty()));
        assert_eq!(comm(-1), None);
    }

    #[test]
    fn corbeille_et_retour() {
        use std::os::unix::fs::MetadataExt;
        let f = dir("corbeille").join("été 1.txt");
        fs::write(&f, "x").unwrap();
        let ino = fs::metadata(&f).unwrap().ino();
        trash(&f).unwrap();
        assert!(!f.exists());
        let t = in_trash(&f, ino).expect("retrouvé");
        assert_eq!(crate::special::origin(&t).unwrap(), f);
        let j = crate::ops::Job::start(crate::ops::Kind::Restore(vec![t.clone()]), || ());
        until("restauration", || j.finished.load(std::sync::atomic::Ordering::Relaxed));
        assert!(j.errors.lock().unwrap().is_empty(), "{:?}", j.errors.lock().unwrap());
        assert!(f.exists() && !t.exists() && !note_of(&t).exists());
        fs::remove_dir_all(f.parent().unwrap()).unwrap();
    }

    #[test]
    fn cmd_vaut_ctrl() {
        use egui::{Event, Key, Modifiers};
        let press = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers { mac_cmd: true, command: true, ..Default::default() } };
        let run = |e: Event, term, typing| {
            let mut r = egui::RawInput { events: vec![e], ..Default::default() };
            keys(&mut r, term, typing);
            match r.events.pop() {
                Some(Event::Key { key, modifiers: m, .. }) => Some((key, m.ctrl, m.shift)),
                _ => None,
            }
        };
        assert_eq!(run(press(Key::T), false, false), Some((Key::T, true, false)));
        assert_eq!(run(press(Key::T), true, false), Some((Key::T, true, true)));
        assert_eq!(run(press(Key::ArrowLeft), false, true), Some((Key::ArrowLeft, false, false)));
        assert_eq!(run(Event::Copy, true, false), Some((Key::C, true, true)));
        assert_eq!(shown("Ctrl+Tab · ]"), "Ctrl+Tab · ]");
        assert_eq!(shown("F · Ctrl+S"), "F · Cmd+S");
        assert_eq!(shown("q · Ctrl+Q"), "q · Ctrl+Q");
    }

    fn until(what: &str, mut f: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !f() {
            assert!(Instant::now() < end, "{what} : trop long");
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    #[test]
    fn terminal_reel() {
        let (d, sub) = (dir("terminal"), "sous dossier");
        fs::create_dir(d.join(sub)).unwrap();
        let mut s = crate::term::Shell::open(&egui::Context::default(), &d, 100, &crate::theme::Theme::load()).unwrap();
        s.paste(&format!("cd '{sub}' && pwd > vu; sleep 30\r"));
        let vu = d.join(sub).join("vu");
        until("commande", || fs::read_to_string(&vu).is_ok_and(|t| t.trim_end() == d.join(sub).to_str().unwrap()));
        until("dossier", || s.cwd() == Some(d.join(sub)));
        until("programme", || s.busy().as_deref() == Some("sleep"));
        assert!(!s.exited());
        s.paste("\x03");
        until("interruption", || s.busy().is_none());
        s.paste("exit\r");
        until("fin", || s.exited());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn surveillance() {
        let (a, b) = (dir("vue-a"), dir("vue-b"));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut w = Watcher::start(tx, Default::default()).unwrap();
        w.set(&[a.clone(), b.clone()]);
        std::thread::sleep(Duration::from_millis(500));
        while rx.try_recv().is_ok() {}
        fs::write(b.join("neuf"), "x").unwrap();
        until("changement", || matches!(rx.try_recv(), Ok(crate::app::Msg::Changed([_, true]))));
        [a, b].iter().for_each(|d| fs::remove_dir_all(d).unwrap());
    }

    /// Vers un disque FAT, sans clone ni attributs, puis dans l'autre sens, puis éjection.
    #[test]
    fn cle_usb() {
        use crate::ops::{Job, Kind};
        use std::sync::atomic::Ordering::Relaxed;
        let d = dir("cle");
        let img = d.join("cle.dmg");
        let o = Command::new("hdiutil").args(["create", "-size", "40m", "-fs", "MS-DOS", "-volname", "ACESSAI", "-attach"]).arg(&img).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let m = media().into_iter().find(|m| m.at.ends_with("ACESSAI")).expect("montée");
        fs::create_dir(d.join("src")).unwrap();
        fs::write(d.join("src/gros"), vec![7u8; 5 << 20]).unwrap();
        let go = |from: PathBuf, to: &Path, mv| {
            let j = Job::start(Kind::Copy { src: vec![from], dest: to.into(), exact: false, mv, clobber: false }, || ());
            until("copie", || j.finished.load(Relaxed));
            assert!(j.errors.lock().unwrap().is_empty(), "{:?}", j.errors.lock().unwrap());
        };
        let same = |p: PathBuf| assert_eq!(fs::read(p).unwrap(), vec![7u8; 5 << 20]);
        go(d.join("src"), &m.at, true);
        assert!(!d.join("src").exists());
        same(m.at.join("src/gros"));
        go(m.at.join("src"), &d, false);
        same(d.join("src/gros"));
        // Sur le même disque : un clone.
        fs::create_dir(d.join("autre")).unwrap();
        go(d.join("src"), &d.join("autre"), false);
        same(d.join("autre/src/gros"));
        eject(&m).unwrap();
        assert!(!m.at.exists());
        fs::remove_dir_all(d).unwrap();
    }
}
