//! Le gardien : un petit processus à part qui tient les terminaux ouverts.
//! Il garde un double de chaque pty, et rien d'autre tant que l'application
//! tourne. Qu'elle se ferme ou plante, les programmes continuent : il reçoit
//! l'écran, y ajoute ce qui s'écrit, et rend le tout à la réouverture.
//!
//! Une connexion par terminal ; tant qu'elle vit, l'application lit le pty.
//! `N id pid` + pty : nouveau. `O id` : reprendre. `L` : terminaux sans
//! fenêtre. Puis `K colonnes lignes état à-lire taille` + écran : garder.
//! `E` : terminé.
//!
//! Ailleurs que dans `/run/user/<uid>` (un essai), rien n'est gardé une fois
//! l'application fermée, sauf si `ARCHCMD_GARDER` est défini.

use rustix::event::{poll, PollFd, PollFlags};
use rustix::net::{recvmsg, sendmsg, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer, SendAncillaryMessage, SendFlags};
use std::fs::File;
use std::io::{BufRead, BufReader, IoSlice, IoSliceMut, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Au-delà, le plus ancien est oublié.
const MAX: usize = 8 << 20;
/// Son nom dans la liste des processus (15 caractères au plus).
const NAME: &std::ffi::CStr = c"archcmd-guard";
/// Sans fenêtre, il vérifie à ce rythme qu'on peut encore le joindre.
const CHECK: Duration = Duration::from_secs(60);

fn socket() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("archcommander-terminaux.sock"))
}

/// Envoie une ligne, avec un descripteur s'il y en a un.
fn send(s: &UnixStream, line: &str, fd: Option<BorrowedFd>) -> std::io::Result<()> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut anc = SendAncillaryBuffer::new(&mut space);
    let fds: Vec<_> = fd.into_iter().collect();
    if !fds.is_empty() {
        anc.push(SendAncillaryMessage::ScmRights(&fds));
    }
    let n = sendmsg(s, &[IoSlice::new(line.as_bytes())], &mut anc, SendFlags::NOSIGNAL)?;
    (&*s).write_all(&line.as_bytes()[n..])
}

/// Lit une ligne ; ce qui la suit reste à lire.
fn recv(s: &UnixStream) -> std::io::Result<(String, Option<OwnedFd>)> {
    let (mut line, mut fd) = (vec![], None);
    loop {
        let mut b = [0u8; 1];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut anc = RecvAncillaryBuffer::new(&mut space);
        let n = recvmsg(s, &mut [IoSliceMut::new(&mut b)], &mut anc, RecvFlags::CMSG_CLOEXEC)?.bytes;
        for m in anc.drain() {
            if let RecvAncillaryMessage::ScmRights(f) = m {
                fd = f.last().or(fd);
            }
        }
        if n == 0 || line.len() > 300 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        if b[0] == b'\n' {
            return Ok((String::from_utf8_lossy(&line).into(), fd));
        }
        line.push(b[0]);
    }
}

// ------------------------------------------------------------- application

fn connect() -> Option<UnixStream> {
    let s = UnixStream::connect(socket()?).ok()?;
    // Il répond en une fraction de milliseconde ; ne jamais rester bloqué.
    let _ = s.set_read_timeout(Some(Duration::from_millis(1500)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(1500)));
    Some(s)
}

/// Confie un terminal au gardien, en le lançant s'il ne tourne pas.
pub fn adopt(id: &str, pid: i32, pty: &File) -> Option<UnixStream> {
    for i in 0..60 {
        if let Some(s) = connect()
            && send(&s, &format!("N {id} {pid}\n"), Some(pty.as_fd())).is_ok()
            && recv(&s).is_ok_and(|r| r.0 == "ok")
        {
            return Some(s);
        }
        if i == 0 {
            launch();
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    None
}

fn launch() {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut c = Command::new("/proc/self/exe");
    c.arg0(NAME.to_str().unwrap_or_default()).arg("--gardien").current_dir("/").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        c.pre_exec(|| {
            rustix::process::setsid()?;
            Ok(())
        });
    }
    if let Ok(mut c) = c.spawn() {
        // S'il se termine avant nous, ne pas laisser de zombie.
        let _ = std::thread::Builder::new().stack_size(32 << 10).spawn(move || c.wait());
    }
}

pub struct Saved {
    pub link: UnixStream,
    pub pty: File,
    pub pid: i32,
    pub cols: u16,
    pub rows: u16,
    pub agent: u8,
    pub unseen: bool,
    pub screen: Vec<u8>,
}

/// Reprend un terminal laissé en marche.
/// `Err(true)` : une autre fenêtre l'affiche déjà.
pub fn resume(id: &str) -> Result<Saved, bool> {
    let mut taken = false;
    ask(id, &mut taken).ok_or(taken)
}

fn ask(id: &str, taken: &mut bool) -> Option<Saved> {
    let s = connect()?;
    send(&s, &format!("O {id}\n"), None).ok()?;
    let (l, fd) = recv(&s).ok()?;
    *taken = l == "pris";
    let v: Vec<usize> = l.strip_prefix("ok ")?.split(' ').filter_map(|x| x.parse().ok()).collect();
    let [pid, cols, rows, agent, unseen, len] = v[..] else { return None };
    let mut screen = vec![0; len.min(2 * MAX)];
    (&s).read_exact(&mut screen).ok()?;
    Some(Saved { link: s, pty: File::from(fd?), pid: pid as i32, cols: cols as u16, rows: rows as u16, agent: agent as u8, unseen: unseen != 0, screen })
}

/// Terminaux en marche que nulle fenêtre n'affiche.
pub fn orphans() -> Vec<String> {
    let ask = || {
        let s = connect()?;
        send(&s, "L\n", None).ok()?;
        let mut l = String::new();
        BufReader::new(&s).read_line(&mut l).ok()?;
        Some(l.split_whitespace().map(String::from).collect())
    };
    ask().unwrap_or_default()
}

/// Laisse le terminal au gardien, avec l'écran tel qu'il est.
pub fn leave(s: &UnixStream, size: (usize, usize), agent: u8, unseen: bool, screen: &[u8]) {
    let screen = recent(screen, 2 * MAX);
    let head = format!("K {} {} {agent} {} {}\n", size.0, size.1, unseen as u8, screen.len());
    let _ = (&*s).write_all(head.as_bytes()).and_then(|()| (&*s).write_all(screen));
}

/// La fin de l'écran, si tout ne tient pas : c'est le début qu'on oublie.
fn recent(screen: &[u8], max: usize) -> &[u8] {
    let rest = &screen[screen.len().saturating_sub(max)..];
    if rest.len() == screen.len() {
        return screen;
    }
    rest.iter().position(|c| *c == b'\n').map_or(rest, |i| &rest[i + 1..])
}

pub fn end(s: &UnixStream) {
    let _ = (&*s).write_all(b"E\n");
}

// ----------------------------------------------------------------- gardien

struct Kept {
    id: String,
    pid: i32,
    pty: File,
    dead: Option<OwnedFd>,
    link: Option<UnixStream>,
    size: (usize, usize),
    agent: u8,
    unseen: bool,
    screen: Vec<u8>,
}

pub fn main() {
    // Lancé par /proc/self/exe, il s'appellerait « exe ».
    let _ = rustix::thread::set_name(NAME);
    let Some(path) = socket() else { return };
    let keep = lasting(&path, rustix::process::getuid().as_raw()) || std::env::var_os("ARCHCMD_GARDER").is_some_and(|v| !v.is_empty());
    guard(&path, keep, CHECK);
}

/// La vraie session, par opposition à un essai dans un dossier à part.
fn lasting(socket: &Path, uid: u32) -> bool {
    socket.parent() == Some(Path::new(&format!("/run/user/{uid}")))
}

/// `lasting` : garder les terminaux quand l'application se ferme.
fn guard(path: &Path, lasting: bool, check: Duration) {
    // Un seul gardien : celui qui tient le verrou.
    let Ok(lock) = File::create(path.with_extension("verrou")) else { return };
    if rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_err() {
        return;
    }
    let _ = std::fs::remove_file(path);
    let Ok(door) = UnixListener::bind(path) else { return };
    let _ = door.set_nonblocking(true);
    let mut v: Vec<Kept> = vec![];
    let (mut idle, mut checked) = (Instant::now(), Instant::now());
    let mut buf = vec![0u8; 16 << 10];
    loop {
        let mut fds = vec![PollFd::new(&door, PollFlags::IN)];
        for k in &v {
            match &k.link {
                Some(l) => fds.push(PollFd::new(l, PollFlags::IN)),
                None => fds.push(PollFd::new(&k.pty, PollFlags::IN)),
            }
            match &k.dead {
                Some(d) => fds.push(PollFd::new(d, PollFlags::IN)),
                None => fds.push(PollFd::new(&door, PollFlags::empty())),
            }
        }
        // Plus rien à garder : il s'en va.
        let alone = v.iter().all(|k| k.link.is_none());
        let wait = if v.is_empty() { Some(Duration::from_secs(3)) } else { alone.then_some(check) };
        let wait = wait.and_then(|d| rustix::event::Timespec::try_from(d).ok());
        let r = poll(&mut fds, wait.as_ref());
        let hit: Vec<bool> = fds.iter().map(|f| !f.revents().is_empty()).collect();
        drop(fds);
        if !v.is_empty() {
            idle = Instant::now();
        } else if r.is_ok() && !hit[0] && idle.elapsed() > Duration::from_secs(2) {
            let _ = std::fs::remove_file(path);
            return;
        }
        // Dossier supprimé : plus aucune fenêtre ne pourra reprendre ses terminaux.
        if alone && !v.is_empty() && checked.elapsed() >= check {
            checked = Instant::now();
            if path.parent().is_some_and(|d| matches!(d.try_exists(), Ok(false))) {
                return;
            }
        }
        for i in (0..v.len()).rev() {
            let (io, dead) = (hit[1 + 2 * i], hit[2 + 2 * i]);
            let k = &mut v[i];
            let mut over = dead;
            if io && k.link.is_some() {
                over |= !unlink(k) || !lasting;
            } else if io {
                match k.pty.read(&mut buf) {
                    Ok(0) => over = true,
                    Ok(n) => keep(&mut k.screen, &buf[..n]),
                    Err(e) => over |= !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted),
                }
            }
            if over {
                v.remove(i);
            }
        }
        if hit[0] && let Ok((s, _)) = door.accept() {
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
            let _ = s.set_write_timeout(Some(Duration::from_secs(1)));
            greet(s, &mut v);
        }
    }
}

fn keep(screen: &mut Vec<u8>, b: &[u8]) {
    screen.extend_from_slice(b);
    if screen.len() > MAX {
        let from = screen.len() - MAX * 3 / 4;
        let cut = screen[from..].iter().position(|c| *c == b'\n').map_or(from, |i| from + i + 1);
        screen.drain(..cut);
    }
}

/// L'application a parlé, ou disparu. Faux : ce terminal est fini.
fn unlink(k: &mut Kept) -> bool {
    let Some(l) = k.link.take() else { return true };
    let Ok((line, _)) = recv(&l) else { return true };
    if line == "E" {
        return false;
    }
    let n: Vec<usize> = line.strip_prefix("K ").unwrap_or("").split(' ').filter_map(|x| x.parse().ok()).collect();
    if let [c, r, a, u, len] = n[..] {
        (k.size, k.agent, k.unseen) = ((c, r), a as u8, u != 0);
        let mut b = vec![0; len.min(2 * MAX)];
        if (&l).read_exact(&mut b).is_ok() {
            k.screen = b;
        }
    }
    true
}

fn greet(s: UnixStream, v: &mut Vec<Kept>) {
    let Ok((line, fd)) = recv(&s) else { return };
    let w: Vec<&str> = line.split(' ').collect();
    match (w[..].first().copied(), &w[1..], fd) {
        (Some("N"), [id, pid], Some(fd)) => {
            let Ok(pid) = pid.parse() else { return };
            let dead = rustix::process::Pid::from_raw(pid).and_then(|p| rustix::process::pidfd_open(p, rustix::process::PidfdFlags::empty()).ok());
            if send(&s, "ok\n", None).is_ok() {
                v.push(Kept { id: id.to_string(), pid, pty: fd.into(), dead, link: Some(s), size: (0, 0), agent: 0, unseen: false, screen: vec![] });
            }
        }
        (Some("O"), [id], _) => match v.iter_mut().find(|k| k.id == *id && k.link.is_none()) {
            Some(k) => {
                let head = format!("ok {} {} {} {} {} {}\n", k.pid, k.size.0, k.size.1, k.agent, k.unseen as u8, k.screen.len());
                if send(&s, &head, Some(k.pty.as_fd())).and_then(|()| (&s).write_all(&k.screen)).is_ok() {
                    // Jusqu'au prochain écran reçu, rien à rendre.
                    (k.screen, k.size, k.link) = (vec![], (0, 0), Some(s));
                }
            }
            None => {
                let _ = send(&s, if v.iter().any(|k| k.id == *id) { "pris\n" } else { "non\n" }, None);
            }
        },
        (Some("L"), ..) => {
            let l: Vec<&str> = v.iter().filter(|k| k.link.is_none()).map(|k| k.id.as_str()).collect();
            let _ = send(&s, &format!("{}\n", l.join(" ")), None);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un gardien dans un dossier à part, et un terminal confié : le dossier,
    /// le gardien, le lien, et l'autre bout du « pty ».
    fn setup(name: &str, lasting: bool) -> (PathBuf, std::thread::JoinHandle<()>, UnixStream, UnixStream) {
        let dir = std::env::temp_dir().join(format!("ac-gardien-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");
        let p = path.clone();
        let t = std::thread::spawn(move || guard(&p, lasting, Duration::from_millis(100)));
        let link = (0..100).find_map(|_| {
            std::thread::sleep(Duration::from_millis(10));
            UnixStream::connect(&path).ok()
        });
        let link = link.unwrap();
        let (pty, far) = UnixStream::pair().unwrap();
        send(&link, &format!("N a {}\n", std::process::id()), Some(pty.as_fd())).unwrap();
        assert_eq!(recv(&link).unwrap().0, "ok");
        (dir, t, link, far)
    }

    /// Le gardien a-t-il lâché le terminal avant ce délai ?
    fn released(mut far: &UnixStream, ms: u64) -> bool {
        far.set_read_timeout(Some(Duration::from_millis(ms))).unwrap();
        matches!(far.read(&mut [0; 8]), Ok(0))
    }

    #[test]
    fn essai_rien_ne_reste() {
        let (dir, t, link, far) = setup("essai", false);
        assert!(!released(&far, 300), "fenêtre ouverte : le terminal reste");
        leave(&link, (80, 24), 0, false, b"ecran");
        drop(link);
        assert!(released(&far, 3000));
        t.join().unwrap();
        assert!(!dir.join("s.sock").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dossier_disparu() {
        // Fenêtre fermée, dossier présent : gardé.
        let (dir, t, link, far) = setup("ferme", true);
        leave(&link, (80, 24), 0, false, b"ecran");
        drop(link);
        assert!(!released(&far, 500));
        std::fs::remove_dir_all(dir).unwrap();
        assert!(released(&far, 3000));
        t.join().unwrap();
        // Fenêtre ouverte : on ne touche à rien avant qu'elle se ferme.
        let (dir, t, link, far) = setup("ouvert", true);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(!released(&far, 500));
        drop(link);
        assert!(released(&far, 3000));
        t.join().unwrap();
    }

    #[test]
    fn vraie_session() {
        let l = |p: &str| lasting(Path::new(p), 1000);
        assert!(l("/run/user/1000/a.sock") && l("/run/user/1000//a.sock"));
        assert!(!l("/tmp/essai/a.sock") && !l("/run/user/1000/essai/a.sock") && !l("/run/user/1001/a.sock"));
    }

    #[test]
    fn historique_trop_long() {
        let r = |s: &str, n| String::from_utf8(super::recent(s.as_bytes(), n).to_vec()).unwrap();
        assert_eq!(r("un\ndeux\ntrois", 20), "un\ndeux\ntrois");
        assert_eq!(r("un\ndeux\ntrois", 9), "trois");
        assert_eq!(r("un\ndeux\ntrois", 11), "deux\ntrois");
    }
}
