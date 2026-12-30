//! Réseau : appareils voisins, partages Windows (SMB) et serveurs SSH ouverts
//! par gvfs.
//!
//! Un partage monté est un dossier ordinaire sous `/run/user/N/gvfs`, sans
//! droit administrateur. Rien ne tourne tant que la fenêtre est fermée : la
//! recherche se fait à l'ouverture. Les mots de passe passent par des tubes,
//! jamais par une ligne de commande, et vont au trousseau du bureau.

use i18n::tr;
use crate::dialogs::wipe;
use rustc_hash::{FxHashMap, FxHashSet};
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

// --------------------------------------------------------------- partages
#[derive(Clone, Debug, PartialEq)]
pub struct Share {
    pub server: String,
    pub port: Option<u16>,
    pub name: String,
    /// SMB : imposé par un autre programme qui a monté le partage à ce nom.
    /// SSH : donné dans l'adresse.
    pub user: Option<String>,
    /// Serveur SSH entier, sans nom de partage.
    pub ssh: bool,
}

static ROOT: LazyLock<PathBuf> = LazyLock::new(|| {
    let run = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    run.unwrap_or_else(|| format!("/run/user/{}", rustix::process::getuid().as_raw()).into()).join("gvfs")
});

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { o.push(b as char) } else { o += &format!("%{b:02X}") }
    }
    o
}

fn decode(s: &str) -> String {
    String::from_utf8_lossy(&crate::util::percent(s.as_bytes())).into_owned()
}

impl Share {
    pub fn new(server: &str, port: Option<u16>, name: &str) -> Share {
        Share { server: server.into(), port, name: name.into(), user: None, ssh: false }
    }

    pub fn ssh(server: &str, port: Option<u16>, user: Option<String>) -> Share {
        Share { server: server.to_lowercase(), port, name: String::new(), user, ssh: true }
    }

    fn uri(&self) -> String {
        let user = self.user.as_ref().map_or(String::new(), |u| escape(u) + "@");
        format!("{}://{user}{}{}/{}", if self.ssh { "sftp" } else { "smb" }, escape(&self.server), self.port.map_or(String::new(), |p| format!(":{p}")), escape(&self.name))
    }

    pub fn same(&self, o: &Share) -> bool {
        let low = |s: &str| s.to_lowercase();
        if self.ssh || o.ssh {
            return self.ssh == o.ssh && low(&self.server) == low(&o.server) && self.user == o.user && self.port.unwrap_or(22) == o.port.unwrap_or(22);
        }
        low(&self.server) == low(&o.server) && low(&self.name) == low(&o.name) && self.port.unwrap_or(445) == o.port.unwrap_or(445)
    }

    /// Nom du dossier de gvfs : « smb-share:server=nas,share=photos », « sftp:host=web ».
    fn parse(dir: &str) -> Option<Share> {
        let mut s = Share::new("", None, "");
        let (kind, fields) = dir.split_once(':')?;
        s.ssh = kind == "sftp";
        if !s.ssh && kind != "smb-share" {
            return None;
        }
        for f in fields.split(',') {
            let (k, v) = f.split_once('=')?;
            match k {
                "server" | "host" => s.server = decode(v),
                "share" => s.name = decode(v),
                "port" => s.port = v.parse().ok(),
                "user" => s.user = Some(decode(v)),
                _ => {}
            }
        }
        (!s.server.is_empty() && (s.ssh || !s.name.is_empty())).then_some(s)
    }

    pub fn dir(&self) -> PathBuf {
        if self.ssh {
            let port = self.port.map_or(String::new(), |p| format!(",port={p}"));
            let user = self.user.as_ref().map_or(String::new(), |u| format!(",user={}", escape(u)));
            return ROOT.join(format!("sftp:host={}{port}{user}", escape(&self.server)));
        }
        let port = self.port.map_or(String::new(), |p| format!("port={p},"));
        ROOT.join(format!("smb-share:{port}server={},share={}", escape(&self.server.to_lowercase()), escape(&self.name.to_lowercase())))
    }

    /// Où il est monté. Ne lit que la liste des montages, pas le réseau.
    pub fn mounted(&self) -> Option<PathBuf> {
        mounts().into_iter().find(|m| m.0.same(self)).map(|m| m.1)
    }

    pub fn label(&self) -> String {
        if self.ssh {
            return self.host();
        }
        tr!("{} on {}", self.name, self.server.trim_end_matches(".local"))
    }
}

impl Share {
    /// « bob@web:2222 » : ce qui a été écrit dans l'adresse.
    fn host(&self) -> String {
        format!("{}{}{}", self.user.as_ref().map_or(String::new(), |u| format!("{u}@")), self.server, self.port.map_or(String::new(), |p| format!(":{p}")))
    }

    /// Sous quel nom garder ses identifiants au trousseau.
    pub fn account(&self) -> String {
        if self.ssh { format!("ssh:{}", self.host()) } else { self.server.clone() }
    }
}

pub fn mounts() -> Vec<(Share, PathBuf)> {
    fs::read_dir(&*ROOT).into_iter().flatten().flatten().filter_map(|e| Some((Share::parse(e.file_name().to_str()?)?, e.path()))).collect()
}

/// Partage qui contient ce chemin, monté ou non, et le reste du chemin.
pub fn split(p: &Path) -> Option<(Share, PathBuf)> {
    let mut c = p.strip_prefix(&*ROOT).ok()?.components();
    let s = Share::parse(c.next()?.as_os_str().to_str()?)?;
    Some((s, c.as_path().into()))
}

/// Racine d'un partage : son nom lisible, pour les onglets et le chemin.
pub fn root_label(p: &Path) -> Option<String> {
    split(p).filter(|s| s.1.as_os_str().is_empty()).map(|s| s.0.label())
}

/// Le chemin tel qu'on l'écrit : « smb://nas/photos/2024 ».
pub fn shown(p: &Path) -> Option<String> {
    let (s, rest) = split(p)?;
    if s.ssh {
        return Some(format!("sftp://{}{}{}", s.host(), if rest.as_os_str().is_empty() { "" } else { "/" }, rest.display()));
    }
    let port = s.port.map_or(String::new(), |p| format!(":{p}"));
    let rest = if rest.as_os_str().is_empty() { String::new() } else { format!("/{}", rest.display()) };
    Some(format!("smb://{}{port}/{}{rest}", s.server, s.name))
}

/// Serveur, port, partage et reste d'une adresse « smb://… » ou « \\nas\… ».
fn address(s: &str) -> Option<(String, Option<u16>, String, String)> {
    let s = match s.strip_prefix(r"\\") {
        Some(r) => r.replace('\\', "/"),
        None => s.get(..6).filter(|h| h.eq_ignore_ascii_case("smb://")).map(|_| s[6..].to_string())?,
    };
    let (host, path) = s.split_once('/').unwrap_or((&s, ""));
    let host = host.rsplit_once('@').map_or(host, |x| x.1);
    let (host, port) = match host.rsplit_once(':') {
        Some((h, p)) => (h, Some(p.parse().ok()?)),
        None => (host, None),
    };
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)) || host.starts_with('-') {
        return None;
    }
    let (share, rest) = path.split_once('/').unwrap_or((path, ""));
    Some((host.into(), port, decode(share), rest.into()))
}

/// Serveur et chemin d'une adresse « sftp://bob@web:2222/srv », ou « ssh://… ».
fn ssh_address(s: &str) -> Option<(Share, String)> {
    let (k, r) = s.split_once("://")?;
    if !k.eq_ignore_ascii_case("sftp") && !k.eq_ignore_ascii_case("ssh") {
        return None;
    }
    let (at, path) = r.split_once('/').unwrap_or((r, ""));
    let (user, host) = at.rsplit_once('@').map_or((None, at), |(u, h)| (Some(u), h));
    let (host, port) = match host.rsplit_once(':') {
        Some((h, p)) => (h, Some(p.parse().ok()?)),
        None => (host, None),
    };
    // Un nom qui commence par « - » serait pris pour une option de ssh.
    let ok = |s: &str| !s.is_empty() && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b));
    (ok(host) && user.is_none_or(ok)).then(|| (Share::ssh(host, port, user.map(Into::into)), path.trim_start_matches('/').into()))
}

/// Dossier local d'une adresse complète, même si elle n'est pas montée.
pub fn from_address(s: &str) -> Option<PathBuf> {
    if let Some((s, rest)) = ssh_address(s) {
        let d = s.mounted().unwrap_or_else(|| s.dir());
        return Some(if rest.is_empty() { d } else { d.join(rest) });
    }
    let (h, p, name, rest) = address(s).filter(|a| !a.2.is_empty())?;
    let s = Share::new(&h, p, &name);
    let d = s.mounted().unwrap_or_else(|| s.dir());
    Some(if rest.is_empty() { d } else { d.join(rest) })
}

/// Adresse sans partage : le serveur seul.
pub fn server_only(s: &str) -> Option<(String, Option<u16>)> {
    address(s).filter(|a| a.2.is_empty()).map(|a| (a.0, a.1))
}

// -------------------------------------------------------------- connexion
#[derive(Clone, Default)]
pub struct Login {
    pub user: String,
    pub pass: String,
}

impl Drop for Login {
    fn drop(&mut self) {
        wipe(&mut self.pass);
    }
}

#[derive(Debug, PartialEq)]
pub enum Fail {
    /// Il faut un nom et un mot de passe ; `true` : ceux donnés sont refusés.
    Auth(bool),
    /// SSH : le mot de passe seul, ou la phrase de la clé (`key`).
    Secret { refused: bool, key: bool },
    /// Serveur SSH jamais vu, et son empreinte.
    Stranger(String),
    /// SSH : son `RemoteCommand` interdit sftp.
    Command,
    Other(String),
}

fn missing(tool: &str, pkg: &str) -> Fail {
    Fail::Other(tr!("{tool} not found (package {pkg})"))
}

/// Attend de quoi lire, au plus `d`.
fn ready(f: &impl std::os::fd::AsRawFd, d: Duration) -> bool {
    let mut p = libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY : un seul descripteur, ouvert tant que `f` existe.
    unsafe { libc::poll(&mut p, 1, d.as_millis().min(60_000) as i32) > 0 }
}

fn end(mut c: Child) {
    let _ = c.kill();
    let _ = c.wait();
}

/// Ouvre le partage : identifiants donnés, sinon ceux du trousseau.
/// `trust` : empreinte acceptée d'un serveur SSH encore inconnu.
pub fn connect(s: &Share, login: Option<Login>, keep: bool, trust: Option<&str>) -> Result<PathBuf, Fail> {
    if let Some(d) = s.mounted() {
        return Ok(d);
    }
    let given = login.is_some();
    let login = login.or_else(|| recall(&s.account()));
    mount(s, login.as_ref(), trust)?;
    // gvfs annonce le montage un instant avant que le dossier n'apparaisse.
    let end = Instant::now() + Duration::from_secs(3);
    let d = loop {
        match s.mounted() {
            Some(d) => break d,
            None if Instant::now() > end => return Err(Fail::Other(tr!("the share is open, but its folder does not show up (package gvfs)").into())),
            None => std::thread::sleep(Duration::from_millis(30)),
        }
    };
    if let Some(l) = login.filter(|_| given && keep) {
        store(&s.account(), &l);
    }
    Ok(d)
}

/// Où arriver sur un serveur SSH : là où mène son `RemoteCommand`, sinon le
/// dossier personnel, que gvfs connaît.
pub fn landing(s: &Share, d: PathBuf) -> PathBuf {
    if !s.ssh {
        return d;
    }
    let o = Command::new("gio").args(["mount", "-li"]).env("LC_ALL", "C.UTF-8").stdin(Stdio::null()).output();
    let t = o.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let uri = s.uri();
    let home = t.lines().filter_map(|l| l.trim().strip_prefix("default_location=")).find_map(|l| l.strip_prefix(&uri));
    let home = home.map_or(d.clone(), |h| d.join(decode(h)));
    let start = crate::ssh::configured(&crate::ssh::dir()).into_iter().find(|x| x.share().same(s)).and_then(|x| x.start);
    let start = start.map(|p| match p.strip_prefix("~/") {
        Some(r) => home.join(r),
        None => d.join(p.trim_matches('/')),
    });
    start.filter(|p| p.is_dir()).unwrap_or(home)
}

/// `gio mount` pose ses questions sur sa sortie ; on y répond une fois.
fn mount(s: &Share, login: Option<&Login>, trust: Option<&str>) -> Result<(), Fail> {
    let mut c = Command::new("gio").arg("mount").args((login.is_none() && !s.ssh).then_some("-a")).arg(s.uri()).env("LC_ALL", "C.UTF-8").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|_| missing("gio", "glib2"))?;
    let (mut i, mut o) = (c.stdin.take().unwrap(), c.stdout.take().unwrap());
    let until = Instant::now() + Duration::from_secs(30);
    let (mut buf, mut b, mut asked) = (vec![], [0u8; 1024], 0);
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            end(c);
            return Err(Fail::Other(tr!("the server is not responding").into()));
        }
        if !ready(&o, left) {
            continue;
        }
        let n = o.read(&mut b).unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend(&b[..n]);
        let tail = String::from_utf8_lossy(buf.rsplit(|c| *c == b'\n').next().unwrap_or(&[])).into_owned();
        if !tail.ends_with(": ") {
            continue;
        }
        let (domain, user) = login.map_or(("", ""), |l| l.user.split_once('\\').unwrap_or(("", &l.user)));
        let answer = if s.ssh && tail.starts_with("Choice") {
            // Première rencontre : seule l'empreinte montrée est acceptée.
            let Some(print) = fingerprint(s) else {
                end(c);
                return Err(Fail::Other(tr!("its fingerprint cannot be read; connect to it once with “ssh” in a terminal").into()));
            };
            if trust.is_none_or(|p| p != print) {
                end(c);
                return Err(Fail::Stranger(print));
            }
            "1"
        } else if s.ssh && tail.starts_with("Password") {
            asked += 1;
            let key = String::from_utf8_lossy(&buf).contains("passphrase");
            match login {
                Some(l) if asked == 1 => &l.pass,
                _ => {
                    end(c);
                    return Err(Fail::Secret { refused: login.is_some(), key });
                }
            }
        } else if s.ssh && tail.starts_with("User") {
            ""
        } else if tail.starts_with("User") {
            asked += 1;
            if login.is_none() || asked > 1 {
                end(c);
                return Err(Fail::Auth(login.is_some()));
            }
            user
        } else if tail.starts_with("Domain") {
            domain
        } else if tail.starts_with("Password") {
            login.map_or("", |l| &l.pass)
        } else {
            end(c);
            return Err(Fail::Other(tr!("the server asks an unexpected question").into()));
        };
        buf.clear();
        let _ = i.write_all(answer.as_bytes()).and_then(|_| i.write_all(b"\n"));
    }
    drop(i);
    crate::ops::wait_exit(&c, 5000);
    if !matches!(c.try_wait(), Ok(Some(_))) {
        end(c);
        return Err(Fail::Other(tr!("the server is not responding").into()));
    }
    let r = c.wait_with_output().map_err(|e| Fail::Other(e.to_string()))?;
    let e = String::from_utf8_lossy(&r.stderr);
    if r.status.success() || e.contains("already mounted") {
        return Ok(());
    }
    if s.ssh && e.contains("Connection failed") {
        if let Some(f) = ask_ssh(s, &["-s"], "sftp").and_then(|e| why(&e)) {
            return Err(f);
        }
    }
    Err(match reason(&e, login.is_some()) {
        Fail::Auth(_) if asked > 0 => Fail::Secret { refused: true, key: false },
        Fail::Auth(_) if s.ssh => Fail::Other(tr!("access denied: this server accepts none of the keys offered").into()),
        Fail::Other(_) if s.ssh && e.contains("refused") => Fail::Other(tr!("connection refused: no SSH service at this address").into()),
        f => f,
    })
}

/// Ce que dit `ssh` sans jamais rien demander, avec ces options et cet ordre.
fn ask_ssh(s: &Share, opts: &[&str], order: &str) -> Option<String> {
    let mut c = Command::new("ssh");
    c.args(["-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes", "-o", "ConnectTimeout=10", "-o", "ControlPath=none"]).args(opts);
    if let Some(u) = &s.user {
        c.args(["-l", u]);
    }
    if let Some(p) = s.port {
        c.args(["-p", &p.to_string()]);
    }
    let mut c = c.args(["--", &s.server, order]).env("LC_ALL", "C.UTF-8").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().ok()?;
    crate::ops::wait_exit(&c, 20_000);
    let _ = c.kill(); // sans effet s'il a fini
    Some(String::from_utf8_lossy(&c.wait_with_output().ok()?.stderr).into_owned())
}

/// Empreinte que présente ce serveur, demandée à `ssh` : gvfs ne sait plus la
/// lire. S'arrête avant toute authentification.
fn fingerprint(s: &Share) -> Option<String> {
    // Un `RemoteCommand` de la configuration ferait refuser tout autre ordre.
    presented(&ask_ssh(s, &["-v", "-o", "RemoteCommand=none"], "true")?)
}

/// gvfs dit seulement « Connection failed » : la raison, d'après `ssh`.
fn why(e: &str) -> Option<Fail> {
    if e.contains("Cannot execute command-line and remote command") {
        return Some(Fail::Command);
    }
    let known = ["timed out", "No route to host", "Network is unreachable", "resolve"];
    known.iter().any(|k| e.contains(k)).then(|| reason(e, false))
}

fn presented(log: &str) -> Option<String> {
    let l = log.lines().find_map(|l| l.split_once("Server host key: "))?.1;
    let (kind, print) = l.trim().split_once(' ')?;
    print.starts_with("SHA256:").then(|| format!("{print} ({})", kind.trim_start_matches("ssh-").to_uppercase()))
}

fn reason(e: &str, given: bool) -> Fail {
    let has = |l: &[&str]| l.iter().any(|x| e.contains(x));
    if has(&["ACCESS_DENIED", "LOGON_FAILURE", "Permission denied", "Anonymous access denied", "PASSWORD_", "ACCOUNT_"]) {
        return Fail::Auth(given);
    }
    Fail::Other(if has(&["No route to host", "HOST_UNREACHABLE", "timed out", "IO_TIMEOUT", "NETWORK_UNREACHABLE", "Network is unreachable"]) {
        tr!("the server is not responding").into()
    } else if has(&["Connection refused", "CONNECTION_REFUSED"]) {
        tr!("this server does not share files").into()
    } else if has(&["No such file", "BAD_NETWORK_NAME", "OBJECT_NAME_NOT_FOUND"]) {
        tr!("this share does not exist").into()
    } else if has(&["Unknown host", "Hostname not known", "NOT_FOUND", "resolve", "Invalid argument"]) {
        tr!("server not found").into()
    } else if has(&["ost key verification failed", "dentity"]) {
        tr!("its identity has changed since last time. If that is expected (server reinstalled), remove its old line from ~/.ssh/known_hosts").into()
    } else if has(&["Connection failed"]) {
        tr!("the connection failed").into()
    } else if has(&["not supported", "isn't supported"]) {
        tr!("gvfs cannot open this share (package gvfs-smb)").into()
    } else {
        let l = e.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(tr!("connection failed"));
        l.rsplit(": ").next().unwrap_or(l).to_string()
    })
}

pub fn unmount(s: &Share) -> Result<(), String> {
    for n in 0.. {
        let o = Command::new("gio").args(["mount", "-u"]).arg(s.uri()).env("LC_ALL", "C.UTF-8").stdin(Stdio::null()).output().map_err(|_| tr!("gio not found (package glib2)"))?;
        if o.status.success() || s.mounted().is_none() {
            return Ok(());
        }
        let e = String::from_utf8_lossy(&o.stderr).into_owned();
        if n == 8 || !e.contains("busy") {
            return Err(if e.contains("busy") { tr!("still in use by a program").into() } else { e.lines().next().unwrap_or(tr!("failed")).rsplit(": ").next().unwrap_or(tr!("failed")).into() });
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

// -------------------------------------------------------------- trousseau
const APP: [&str; 3] = ["application", "archcommander", "serveur"];
const ONE_LINE: &str = "v2:";

/// Le secret tient sur une seule ligne, en ASCII : un trousseau sans mot de passe est un fichier texte
/// que gnome-keyring écrit sans protéger les retours à la ligne. Un seul secret sur deux lignes, et il
/// refuse le fichier entier au démarrage suivant : tous les mots de passe de la session disparaissent.
fn seal(l: &Login) -> String {
    let mut pass = escape(&l.pass);
    let s = format!("{ONE_LINE}{}:{pass}", escape(&l.user));
    wipe(&mut pass);
    s
}

/// Relit un secret ; vrai s'il est à l'ancienne forme, sur deux lignes, à réécrire. L'ancienne d'abord :
/// un nom peut commencer par « v2: », mais la nouvelle forme n'a jamais de retour à la ligne.
fn unseal(s: &str) -> Option<(Login, bool)> {
    if let Some((u, p)) = s.split_once('\n') {
        return Some((Login { user: u.into(), pass: p.into() }, true));
    }
    let (u, p) = s.strip_prefix(ONE_LINE)?.split_once(':')?;
    Some((Login { user: decode(u), pass: decode(p) }, false))
}

/// Identifiants gardés pour ce serveur.
pub fn recall(server: &str) -> Option<Login> {
    let o = Command::new("secret-tool").arg("lookup").args(APP).arg(server.to_lowercase()).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let mut s = String::from_utf8(o.stdout).ok()?;
    let l = unseal(&s);
    wipe(&mut s);
    let (l, old) = l?;
    if old {
        store(server, &l);
    }
    Some(l)
}

pub fn store(server: &str, l: &Login) -> bool {
    let c = Command::new("secret-tool").arg("store").arg(format!("--label=ArchCommander : {server}")).args(APP).arg(server.to_lowercase()).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let Ok(mut c) = c else { return false };
    if let Some(mut i) = c.stdin.take() {
        let mut s = seal(l);
        let _ = i.write_all(s.as_bytes());
        wipe(&mut s);
    }
    c.wait().is_ok_and(|s| s.success())
}

/// Oublie les identifiants gardés pour ce serveur.
pub fn forget(server: &str) {
    let _ = Command::new("secret-tool").arg("clear").args(APP).arg(server.to_lowercase()).stdin(Stdio::null()).output();
}

/// Partages d'un serveur : nom et commentaire.
pub fn shares(server: &str, port: Option<u16>, login: Option<&Login>) -> Result<Vec<(String, String)>, Fail> {
    let mut c = Command::new("smbclient");
    c.args(["-g", "-t", "8"]);
    match login {
        Some(_) => c.args(["-A", "/dev/stdin"]),
        None => c.arg("-N"),
    };
    if let Some(p) = port {
        c.args(["-p", &p.to_string()]);
    }
    let mut c = c.args(["-L", server]).env("LC_ALL", "C.UTF-8").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|_| missing("smbclient", "smbclient"))?;
    if let (Some(mut i), Some(l)) = (c.stdin.take(), login) {
        let (d, u) = l.user.split_once('\\').unwrap_or(("", &l.user));
        let mut s = format!("username = {u}\npassword = {}\n", l.pass);
        if !d.is_empty() {
            s += &format!("domain = {d}\n");
        }
        let _ = i.write_all(s.as_bytes());
        wipe(&mut s);
    }
    crate::ops::wait_exit(&c, 15_000);
    if !matches!(c.try_wait(), Ok(Some(_))) {
        end(c);
        return Err(Fail::Other(tr!("the server is not responding").into()));
    }
    let o = c.wait_with_output().map_err(|e| Fail::Other(e.to_string()))?;
    let t = String::from_utf8_lossy(&o.stdout);
    let v = listed(&t);
    if v.is_empty() && !o.status.success() {
        return Err(reason(&format!("{t}\n{}", String::from_utf8_lossy(&o.stderr)), login.is_some()));
    }
    Ok(v)
}

fn listed(t: &str) -> Vec<(String, String)> {
    t.lines()
        .filter_map(|l| {
            let mut f = l.strip_prefix("Disk|")?.splitn(2, '|');
            let n = f.next()?;
            (!n.is_empty() && !n.ends_with('$')).then(|| (n.into(), f.next().unwrap_or("").into()))
        })
        .collect()
}

// -------------------------------------------------------------- appareils
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum What {
    Gateway,
    Server,
    Me,
    Computer,
    Printer,
    Tv,
    Audio,
    Phone,
    House,
    Console,
    Other,
}

impl What {
    pub fn name(self) -> &'static str {
        match self {
            What::Gateway => tr!("Router"),
            What::Server => tr!("File server"),
            What::Me => tr!("This computer"),
            What::Computer => tr!("Computer"),
            What::Printer => tr!("Printer"),
            What::Tv => tr!("Television"),
            What::Audio => tr!("Speaker"),
            What::Phone => tr!("Phone or tablet"),
            What::House => tr!("Smart home"),
            What::Console => tr!("Game console"),
            What::Other => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Files {
    None,
    Reading,
    Shares(Vec<(String, String)>),
    /// La liste elle-même demande un mot de passe.
    Locked,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct Host {
    pub ip: Ipv4Addr,
    pub name: String,
    /// Fiabilité du nom : le plus grand l'emporte.
    rank: u8,
    /// Nom sur le réseau, « nas.local ».
    host: String,
    pub mac: String,
    pub maker: String,
    pub what: What,
    pub web: Option<&'static str>,
    /// Nom ou adresse à qui demander les partages.
    pub server: String,
    pub port: Option<u16>,
    pub files: Files,
    probed: bool,
}

impl Host {
    fn new(ip: Ipv4Addr) -> Host {
        Host { ip, name: String::new(), rank: 0, host: String::new(), mac: String::new(), maker: String::new(), what: What::Other, web: None, server: ip.to_string(), port: None, files: Files::None, probed: false }
    }

    pub fn title(&self) -> String {
        if !self.name.is_empty() {
            self.name.clone()
        } else if self.what == What::Gateway {
            tr!("Internet router").into()
        } else if !self.maker.is_empty() {
            tr!("{} device", self.maker)
        } else {
            tr!("Unnamed device").into()
        }
    }
}

#[derive(Default)]
pub struct Found {
    pub hosts: Mutex<Vec<Host>>,
    pub done: AtomicBool,
    stop: AtomicBool,
    busy: AtomicUsize,
}

impl Found {
    fn edit(&self, ip: Ipv4Addr, f: impl FnOnce(&mut Host)) {
        let mut v = self.hosts.lock().unwrap();
        let i = v.iter().position(|h| h.ip == ip).unwrap_or_else(|| {
            v.push(Host::new(ip));
            v.len() - 1
        });
        f(&mut v[i]);
    }
}

/// Une recherche ; l'abandonner l'arrête.
pub struct Scan(pub Arc<Found>);

impl Drop for Scan {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
    }
}

impl Scan {
    pub fn start(ctx: egui::Context) -> Scan {
        let f = Arc::new(Found::default());
        let g = f.clone();
        std::thread::spawn(move || search(&g, &ctx));
        Scan(f)
    }

    /// Lit les partages d'un serveur, avec ces identifiants s'il y en a.
    pub fn list(&self, ip: Ipv4Addr, login: Option<Login>, keep: bool, ctx: &egui::Context) {
        let (f, ctx) = (self.0.clone(), ctx.clone());
        f.edit(ip, |h| h.files = Files::Reading);
        std::thread::spawn(move || {
            read_shares(&f, ip, login.clone());
            // Accepté : l'ouverture d'un partage s'en servira.
            let on = f.hosts.lock().unwrap().iter().find(|h| h.ip == ip && matches!(h.files, Files::Shares(_))).map(|h| h.server.clone());
            if let (Some(s), Some(l), true) = (on, &login, keep) {
                store(&s, l);
            }
            ctx.request_repaint();
        });
    }

    /// Serveur donné à la main.
    pub fn add(&self, server: &str, port: Option<u16>, ctx: &egui::Context) {
        let (f, ctx, server) = (self.0.clone(), ctx.clone(), server.to_string());
        std::thread::spawn(move || {
            let ip = (server.as_str(), port.unwrap_or(445)).to_socket_addrs().ok().and_then(|mut a| a.find_map(|a| if let IpAddr::V4(i) = a.ip() { Some(i) } else { None }));
            let bad = ip.is_none();
            // Sans adresse, la ligne reste, pour dire pourquoi.
            let ip = ip.unwrap_or(Ipv4Addr::UNSPECIFIED);
            f.edit(ip, |h| {
                if h.name.is_empty() || bad {
                    h.name = server.clone();
                }
                (h.server, h.port, h.probed) = (server, port, true);
                h.files = if bad { Files::Error(tr!("server not found").into()) } else { Files::Reading };
            });
            ctx.request_repaint();
            if !bad {
                read_shares(&f, ip, None);
                ctx.request_repaint();
            }
        });
    }
}

fn read_shares(f: &Found, ip: Ipv4Addr, login: Option<Login>) {
    let Some((server, port)) = f.hosts.lock().unwrap().iter().find(|h| h.ip == ip).map(|h| (h.server.clone(), h.port)) else { return };
    let mut r = shares(&server, port, login.as_ref());
    // Rien sans mot de passe : essayer celui du trousseau.
    if login.is_none() && !matches!(&r, Ok(v) if !v.is_empty()) && !matches!(r, Err(Fail::Other(_)))
        && let Some(l) = recall(&server)
    {
        r = shares(&server, port, Some(&l));
    }
    let files = match r {
        Ok(v) if v.is_empty() && login.is_none() => Files::Locked,
        Ok(v) => Files::Shares(v),
        Err(Fail::Secret { .. } | Fail::Stranger(_) | Fail::Command | Fail::Auth(_)) => Files::Locked,
        Err(Fail::Other(e)) => Files::Error(e),
    };
    f.edit(ip, |h| h.files = files);
}

/// Notre adresse, le masque et la box, d'après la route par défaut.
fn network() -> Option<(Ipv4Addr, u32, Ipv4Addr)> {
    let t = fs::read_to_string("/proc/net/route").ok()?;
    let hex = |s: &str| u32::from_str_radix(s, 16).ok().map(u32::from_be_bytes_ne);
    let (dev, gw) = t.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.get(1) == Some(&"00000000") && f.get(2) != Some(&"00000000")).then(|| Some((f[0].to_string(), hex(f[2])?)))?
    })?;
    let mask = t.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.first() == Some(&dev.as_str()) && f.get(2) == Some(&"00000000") && f.get(1) != Some(&"00000000")).then(|| hex(f.get(7)?))?
    })?;
    // Rien n'est envoyé : le noyau choisit seulement l'adresse de départ.
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect((Ipv4Addr::from(gw), 9)).ok()?;
    let IpAddr::V4(me) = s.local_addr().ok()?.ip() else { return None };
    Some((me, mask, gw.into()))
}

/// Le noyau écrit l'adresse comme un entier dans l'ordre de la machine.
trait NetOrder {
    fn from_be_bytes_ne(self) -> u32;
}
impl NetOrder for u32 {
    fn from_be_bytes_ne(self) -> u32 {
        u32::from_be_bytes(self.to_ne_bytes())
    }
}

fn search(f: &Arc<Found>, ctx: &egui::Context) {
    let net = network();
    if let Some((me, _, gw)) = net {
        f.edit(me, |h| {
            (h.what, h.probed, h.rank) = (What::Me, true, 9);
            h.name = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().into();
        });
        f.edit(gw, |h| h.what = What::Gateway);
        ctx.request_repaint();
    }
    let mdns = {
        let (f, ctx) = (f.clone(), ctx.clone());
        std::thread::spawn(move || browse(&f, &ctx))
    };
    if let Some((me, mask, _)) = net.filter(|n| n.1 >= 0xffff_fe00)
        && let Ok(s) = UdpSocket::bind((me, 0))
    {
        // Un paquet vide à chaque adresse : ceux qui sont là se font connaître
        // du noyau. Jamais au-delà de 510 adresses.
        let _ = s.set_nonblocking(true);
        let base = u32::from(me) & mask;
        for a in base + 1..base | !mask {
            let _ = s.send_to(&[], (Ipv4Addr::from(a), 9));
        }
    }
    let t = Instant::now();
    loop {
        if f.stop.load(Relaxed) {
            return;
        }
        if let Some((me, mask, _)) = net {
            for (ip, mac) in neighbours(&fs::read_to_string("/proc/net/arp").unwrap_or_default()) {
                if u32::from(ip) & mask == u32::from(me) & mask {
                    f.edit(ip, |h| h.mac = mac);
                }
            }
        }
        makers(f);
        let mut fresh = vec![];
        for h in f.hosts.lock().unwrap().iter_mut().filter(|h| !h.probed) {
            h.probed = true;
            fresh.push(h.ip);
        }
        for ip in fresh {
            f.busy.fetch_add(1, Relaxed);
            let (f, ctx) = (f.clone(), ctx.clone());
            std::thread::spawn(move || {
                probe(&f, ip);
                f.busy.fetch_sub(1, Relaxed);
                ctx.request_repaint();
            });
        }
        if t.elapsed() > Duration::from_secs(4) && mdns.is_finished() && f.busy.load(Relaxed) == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    f.done.store(true, Relaxed);
    ctx.request_repaint();
}

fn neighbours(t: &str) -> Vec<(Ipv4Addr, String)> {
    t.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let on = u32::from_str_radix(f.get(2)?.trim_start_matches("0x"), 16).ok()? & 2 != 0;
            (on && f.get(3)? != &"00:00:00:00:00:00").then(|| Some((f[0].parse().ok()?, f[3].to_string())))?
        })
        .collect()
}

/// Constructeur d'après les trois premiers octets de l'adresse matérielle.
fn makers(f: &Found) {
    let key = |m: &str| m.get(..8).map(|m| m.replace(':', "-").to_uppercase());
    static KNOWN: Mutex<Option<FxHashMap<String, String>>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap();
    let known = known.get_or_insert_default();
    let want: FxHashSet<String> = f.hosts.lock().unwrap().iter().filter_map(|h| key(&h.mac)).filter(|k| !known.contains_key(k)).collect();
    if !want.is_empty() {
        let t = fs::read("/usr/share/hwdata/oui.txt").unwrap_or_default();
        for l in t.split(|b| *b == b'\n') {
            if l.get(2) == Some(&b'-')
                && let Some(k) = l.get(..8).and_then(|k| std::str::from_utf8(k).ok()).filter(|k| want.contains(*k))
            {
                let n = String::from_utf8_lossy(l).split('\t').next_back().unwrap_or("").trim().to_string();
                known.insert(k.into(), brand(&n));
            }
        }
        for k in want {
            known.entry(k).or_default();
        }
    }
    for h in f.hosts.lock().unwrap().iter_mut().filter(|h| h.maker.is_empty()) {
        if let Some(n) = key(&h.mac).and_then(|k| known.get(&k)) {
            h.maker.clone_from(n);
        }
    }
}

/// « Samsung Electronics Co.,Ltd » → « Samsung Electronics ».
fn brand(s: &str) -> String {
    const END: &[&str] = &["co", "ltd", "inc", "corp", "corporation", "sas", "sa", "gmbh", "llc", "limited", "company", "ag", "bv"];
    let mut v: Vec<&str> = s.split([' ', ',']).filter(|w| !w.is_empty()).collect();
    while v.len() > 1 && v.last().is_some_and(|w| w.to_lowercase().split('.').filter(|p| !p.is_empty()).all(|p| END.contains(&p))) {
        v.pop();
    }
    v.join(" ")
}

/// Ce qu'un appareil propose : page web, partages.
fn probe(f: &Found, ip: Ipv4Addr) {
    let open = |p: u16| TcpStream::connect_timeout(&SocketAddr::from((ip, p)), Duration::from_millis(700)).is_ok();
    let (http, https, smb) = std::thread::scope(|s| {
        let t = [80, 443, 445].map(|p| s.spawn(move || open(p)));
        let [a, b, c] = t.map(|t| t.join().unwrap_or(false));
        (a, b, c)
    });
    f.edit(ip, |h| {
        h.web = if http { Some("http") } else if https { Some("https") } else { None };
        if smb {
            h.files = Files::Reading;
        }
    });
    if f.stop.load(Relaxed) {
        return;
    }
    if let Some(n) = reverse(ip) {
        f.edit(ip, |h| {
            if h.rank == 0 {
                (h.name, h.rank) = (n.split('.').next().unwrap_or(&n).into(), 1);
            }
        });
    }
    if smb {
        // Le nom survit à un changement d'adresse, s'il se résout bien ici.
        let find = || f.hosts.lock().unwrap().iter().find(|h| h.ip == ip).map(|h| h.host.clone()).unwrap_or_default();
        let mut host = find();
        for _ in 0..10 {
            if !host.is_empty() || f.stop.load(Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
            host = find();
        }
        if !host.is_empty() && (host.as_str(), 445).to_socket_addrs().is_ok_and(|mut a| a.any(|a| a.ip() == ip)) {
            f.edit(ip, |h| h.server = host.clone());
        }
        f.edit(ip, |h| {
            if h.what == What::Other {
                h.what = What::Server;
            }
        });
        read_shares(f, ip, None);
    }
}

fn reverse(ip: Ipv4Addr) -> Option<String> {
    let mut b = [0 as libc::c_char; 256];
    let a = libc::sockaddr_in { sin_family: libc::AF_INET as _, sin_port: 0, sin_addr: libc::in_addr { s_addr: u32::from_ne_bytes(ip.octets()) }, sin_zero: [0; 8] };
    // SAFETY : l'adresse et le tampon vivent jusqu'au retour ; la taille est la leur.
    let r = unsafe { libc::getnameinfo((&raw const a).cast(), size_of_val(&a) as _, b.as_mut_ptr(), b.len() as _, std::ptr::null_mut(), 0, libc::NI_NAMEREQD) };
    // SAFETY : en cas de succès, le tampon contient une chaîne terminée.
    let s = (r == 0).then(|| unsafe { std::ffi::CStr::from_ptr(b.as_ptr()) }.to_string_lossy().into_owned())?;
    (s != "_gateway").then_some(s)
}

/// Annonces mDNS (Bonjour), par avahi.
fn browse(f: &Found, ctx: &egui::Context) {
    let Ok(mut c) = Command::new("avahi-browse").args(["-atrpk"]).env("LC_ALL", "C.UTF-8").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return };
    let mut o = c.stdout.take().unwrap();
    let until = Instant::now() + Duration::from_secs(12);
    let (mut buf, mut b) = (vec![], [0u8; 8192]);
    while Instant::now() < until && !f.stop.load(Relaxed) {
        if !ready(&o, Duration::from_millis(200)) {
            continue;
        }
        let n = o.read(&mut b).unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend(&b[..n]);
        while let Some(i) = buf.iter().position(|c| *c == b'\n') {
            let l: Vec<u8> = buf.drain(..=i).collect();
            if let Some(a) = announce(&String::from_utf8_lossy(&l[..i])) {
                f.edit(a.ip, |h| a.apply(h));
                ctx.request_repaint();
            }
        }
    }
    end(c);
}

struct Announce {
    ip: Ipv4Addr,
    host: String,
    name: String,
    rank: u8,
    what: What,
}

impl Announce {
    fn apply(self, h: &mut Host) {
        if h.host.is_empty() {
            h.host = self.host;
        }
        if self.rank > h.rank {
            (h.name, h.rank) = (self.name, self.rank);
        }
        if h.what == What::Other || (h.what == What::Server && self.what != What::Other) || (h.what, self.what) == (What::Audio, What::Tv) {
            h.what = self.what;
        }
    }
}

/// « \032 » (décimal) pour une espace, « \. » pour un point.
fn plain(s: &str) -> String {
    let (b, mut o, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        let n = b.get(i + 1..i + 4).filter(|d| b[i] == b'\\' && d.iter().all(u8::is_ascii_digit)).and_then(|d| std::str::from_utf8(d).ok()?.parse::<u8>().ok());
        if let Some(n) = n {
            o.push(n);
            i += 4;
        } else {
            i += usize::from(b[i] == b'\\' && i + 1 < b.len());
            o.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&o).chars().filter(|c| !c.is_control()).collect()
}

/// Champs entre guillemets ; « \" » en est un vrai.
fn quoted(s: &str) -> Vec<&str> {
    let (mut v, mut from, mut skip) = (vec![], None, false);
    for (i, c) in s.char_indices() {
        match c {
            _ if std::mem::take(&mut skip) => {}
            '\\' => skip = true,
            '"' => match from.take() {
                Some(a) => v.push(&s[a..i]),
                None => from = Some(i + 1),
            },
            _ => {}
        }
    }
    v
}

fn announce(l: &str) -> Option<Announce> {
    let f: Vec<&str> = l.splitn(10, ';').collect();
    if f.len() < 9 || f[0] != "=" {
        return None;
    }
    let ip: Ipv4Addr = f[7].parse().ok()?;
    let (name, kind, host) = (plain(f[3]), f[4], f[6].to_string());
    let fields = f.get(9).map_or(vec![], |t| quoted(t));
    let txt = |k: &str| fields.iter().find_map(|x| x.strip_prefix(k)?.strip_prefix('=')).map(plain).filter(|s| !s.is_empty());
    let (rank, what, name) = match kind.split('.').next().unwrap_or("") {
        // Premier bit de « ca » : sait afficher une image.
        "_googlecast" => (6, if txt("ca").and_then(|c| c.parse::<u32>().ok()).map_or_else(|| txt("md").is_some_and(|m| m.contains("TV")), |c| c & 1 == 1) { What::Tv } else { What::Audio }, txt("fn").or_else(|| txt("md")).unwrap_or(name)),
        "_androidtvremote2" => (5, What::Tv, name),
        "_ipp" | "_ipps" | "_printer" | "_pdl-datastream" | "_scanner" | "_uscan" => (6, What::Printer, name),
        "_airplay" => (5, if txt("model").is_some_and(|m| m.contains("TV")) { What::Tv } else { What::Audio }, name),
        "_raop" => (4, What::Audio, name.split_once('@').map_or(name.clone(), |x| x.1.into())),
        "_sonos" => (4, What::Audio, name),
        "_hap" | "_kizbox" => (if name.starts_with("gateway-") { 2 } else { 4 }, What::House, name),
        "_adb-tls-connect" => (7, What::Phone, txt("given_name").or_else(|| txt("name")).unwrap_or(name)),
        "_apple-mobdev2" | "_nearbypresence" => (1, What::Phone, host.clone()),
        "_fbx-api" => (7, What::Gateway, name),
        "_smb" | "_afpovertcp" | "_workstation" | "_device-info" => (5, What::Other, name),
        "_ssh" | "_sftp-ssh" | "_rfb" => (4, What::Computer, name),
        "_meshcop" => (3, What::House, name),
        "_spotify-connect" if host.starts_with("PS") => (3, What::Console, host.split('-').next().unwrap_or("").into()),
        "_alexa" | "_http" | "_https" => (2, What::Other, name),
        _ => (1, What::Other, host.clone()),
    };
    let name = name.trim_end_matches(".local").to_string();
    // Un identifiant à rallonge n'est pas un nom.
    let junk = name.len() > 30 && !name.contains(' ');
    Some(Announce { ip, host, rank: if junk { 0 } else { rank }, what, name })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_sur_une_ligne() {
        for (u, p) in [("", "abcd"), ("fabio", "été: 100%\\n\t x"), ("a:b", "deux\nlignes\r\n"), ("v2:x", ""), ("%41", "v2:a:b")] {
            let s = seal(&Login { user: u.into(), pass: p.into() });
            assert!(s.bytes().all(|b| b.is_ascii_graphic() && b != b'\\'), "{s}");
            let (l, old) = unseal(&s).unwrap();
            assert_eq!((l.user.as_str(), l.pass.as_str(), old), (u, p, false));
        }
        // Gardés par une version d'avant : lus, et signalés à réécrire.
        for (s, u, p) in [("fabio\nabcd", "fabio", "abcd"), ("\nabcd", "", "abcd"), ("v2:a:b\nc", "v2:a:b", "c")] {
            let (l, old) = unseal(s).unwrap();
            assert_eq!((l.user.as_str(), l.pass.as_str(), old), (u, p, true));
        }
        assert!(unseal("").is_none() && unseal("abcd").is_none());
    }

    #[test]
    fn chemins_des_partages() {
        let s = Share::parse("smb-share:port=4450,server=127.0.0.1,share=disque%201").unwrap();
        assert_eq!((s.server.as_str(), s.port, s.name.as_str()), ("127.0.0.1", Some(4450), "disque 1"));
        assert_eq!(s.uri(), "smb://127.0.0.1:4450/disque%201");
        assert_eq!(s.dir().file_name().unwrap(), "smb-share:port=4450,server=127.0.0.1,share=disque%201");
        assert!(s.same(&Share::new("127.0.0.1", Some(4450), "Disque 1")));
        assert!(!s.same(&Share::new("127.0.0.1", None, "Disque 1")));
        // Ce qui s'affiche se retape à l'identique, « % » compris.
        for a in ["smb://nas.local/photos", "smb://nas/disque 1/été 100%25/x", "smb://nas:4450/a/b c"] {
            let p = from_address(a).unwrap();
            assert_eq!(shown(&p).as_deref(), Some(a));
            assert_eq!(crate::util::expand_tilde(&crate::util::tilde(&p)), p);
        }
        assert_eq!(from_address(r"\\nas\photos\2024"), from_address("smb://nas/photos/2024"));
        assert_eq!(from_address("SMB://nas/Disque%201"), from_address("smb://nas/disque 1"));
        assert_eq!(root_label(&from_address("smb://nas.local/a").unwrap()).as_deref(), Some("a sur nas"));
        assert_eq!(root_label(&from_address("smb://nas/a/b").unwrap()), None);
        assert_eq!(server_only("smb://nas/"), Some(("nas".into(), None)));
        for a in ["smb://", "smb:///x", "smb://-oops/x", "/home/x", "été", "smb://a b/x"] {
            assert_eq!((from_address(a), server_only(a)), (None, None), "{a}");
        }
        assert_eq!(split(Path::new("/home/a")), None);
        // SSH.
        for a in ["sftp://web", "sftp://web/srv/www", "sftp://bob@web:2222/été 1"] {
            let p = from_address(a).unwrap();
            assert_eq!((shown(&p).as_deref(), Share::parse(split(&p).unwrap().0.dir().file_name().unwrap().to_str().unwrap()).unwrap()), (Some(a), split(&p).unwrap().0));
            assert_eq!(server_only(a), None);
        }
        assert_eq!(from_address("ssh://web/"), from_address("sftp://web"));
        assert_eq!(Share::ssh("web", None, None).uri(), "sftp://web/");
        assert!(!Share::ssh("nas", None, None).same(&Share::new("nas", None, "")));
        assert_eq!((from_address("sftp://-oProxyCommand=x/"), from_address("sftp://-o@web/")), (None, None));
        assert_eq!(presented("debug1: x\r\ndebug1: Server host key: ssh-ed25519 SHA256:ab+/c\r\n").as_deref(), Some("SHA256:ab+/c (ED25519)"));
    }

    #[test]
    fn appareils() {
        let a = announce(r#"=;w;IPv4;Google-TV-Streamer-25a0660d26df4c4c17da4fce812483ad;_googlecast._tcp;local;x.local;192.168.1.12;8009;"id=25" "md=Google TV Streamer" "fn=Salon""#).unwrap();
        assert_eq!((a.name.as_str(), a.what, a.host.as_str()), ("Salon", What::Tv, "x.local"));
        let a = announce(r#"=;w;IPv4;Brother\032HL-L3270CDW\032series;_ipp._tcp;local;BRW.local;192.168.1.50;631;"a=b""#).unwrap();
        assert_eq!((a.name.as_str(), a.what), ("Brother HL-L3270CDW series", What::Printer));
        let a = announce(r#"=;w;IPv4;adb-X;_adb-tls-connect._tcp;local;A.local;192.168.1.118;4;"given_name=S25 de Rapha\195\171l""#).unwrap();
        assert_eq!(a.name, "S25 de Raphaël");
        let a = announce(r#"=;w;IPv4;x;_airplay._tcp;local;A.local;192.168.1.9;4;"model=TV" "a=b\"c""#).unwrap();
        assert_eq!(a.what, What::Tv);
        assert_eq!(quoted(r#""fn=Télé 65\" Salon" "b=1""#), [r#"fn=Télé 65\" Salon"#, "b=1"]);
        assert!(announce("=;w;IPv6;a;_ipp._tcp;local;b;fe80::1;1;").is_none());
        assert!(announce("+;w;IPv4;a;_ipp._tcp;local").is_none());
        assert_eq!(plain(r"Google\032Inc\.\"), r"Google Inc.\");
        assert_eq!(brand("Samsung Electronics Co.,Ltd"), "Samsung Electronics");
        assert_eq!(brand("FREEBOX SAS"), "FREEBOX");
        let t = "IP address HW type Flags HW address Mask Device\n192.168.1.254 0x1 0x2 38:07:16:c1:9b:6e * w\n192.168.1.9 0x1 0x0 00:00:00:00:00:00 * w\n";
        assert_eq!(neighbours(t), [("192.168.1.254".parse().unwrap(), "38:07:16:c1:9b:6e".into())]);
        assert_eq!(listed("IPC|IPC$|x\nDisk|Disque 1|AutoShare\nDisk|C$|\n"), [("Disque 1".into(), "AutoShare".into())]);
    }

    #[test]
    fn raisons() {
        assert_eq!(reason("x: NT_STATUS_LOGON_FAILURE", true), Fail::Auth(true));
        assert_eq!(reason("gio: smb://a/x/: Failed to mount Windows share: No such file or directory", true), Fail::Other("ce partage n'existe pas".into()));
        assert_eq!(reason("gio: x: Failed to mount Windows share: No route to host", false), Fail::Other("le serveur ne répond pas".into()));
        assert_eq!(reason("gio: x: Anonymous access denied", false), Fail::Auth(false));
        assert_eq!(why("Cannot execute command-line and remote command.\r\n"), Some(Fail::Command));
        assert_eq!(why("ssh: connect to host x port 22: Connection timed out\r\n"), Some(Fail::Other("le serveur ne répond pas".into())));
        assert_eq!(why("Pseudo-terminal will not be allocated because stdin is not a terminal.\r\n"), None);
    }

    /// Contre un vrai serveur : AC_SSH=alias, avec AC_PASSE pour la phrase de sa clé.
    #[test]
    #[ignore]
    fn ssh_reel() {
        let v = |k: &str| std::env::var(k).unwrap();
        let s = Share::ssh(&v("AC_SSH"), None, None);
        let l = |p: &str| Some(Login { user: String::new(), pass: p.into() });
        // Inconnu d'abord ; une autre empreinte ne vaut pas accord.
        let Err(Fail::Stranger(p)) = connect(&s, None, false, None) else { panic!("serveur déjà connu") };
        assert!(p.starts_with("SHA256:"), "{p}");
        assert_eq!(connect(&s, None, false, Some("SHA256:autre")), Err(Fail::Stranger(p.clone())));
        assert_eq!(connect(&s, None, false, Some(&p)), Err(Fail::Secret { refused: false, key: true }));
        assert_eq!(connect(&s, l("faux"), false, None), Err(Fail::Secret { refused: true, key: true }));
        let d = connect(&s, l(&v("AC_PASSE")), false, None).unwrap();
        assert_eq!(d, s.dir());
        let home = landing(&s, d.clone());
        assert!(home != d && home.is_dir(), "{}", home.display());
        crate::ops::tests::reseau(&d.join(v("AC_DOSSIER").trim_start_matches('/')));
        unmount(&s).unwrap();
        assert!(matches!(connect(&Share::ssh("mort", None, None), None, false, None), Err(Fail::Other(e)) if e.contains("aucun service")));
        assert!(matches!(connect(&Share::ssh("change", None, None), None, false, None), Err(Fail::Other(e)) if e.contains("changé")));
        assert!(matches!(connect(&Share::ssh("refus", None, None), None, false, None), Err(Fail::Other(e)) if e.contains("aucune des clés")));
    }

    /// Contre un vrai serveur : AC_SMB=hôte:port, AC_PARTAGE, AC_NOM, AC_PASSE.
    #[test]
    #[ignore]
    fn partage_reel() {
        let v = |k: &str| std::env::var(k).unwrap();
        let (h, p) = v("AC_SMB").split_once(':').map(|(h, p)| (h.to_string(), p.parse().ok())).unwrap();
        let s = Share::new(&h, p, &v("AC_PARTAGE"));
        let l = |pass: &str| Some(Login { user: v("AC_NOM"), pass: pass.into() });
        assert_eq!(connect(&s, l("faux"), false, None), Err(Fail::Auth(true)));
        assert!(shares(&h, p, l(&v("AC_PASSE")).as_ref()).unwrap().iter().any(|x| x.0.eq_ignore_ascii_case(&s.name)));
        assert!(matches!(connect(&Share::new(&h, p, "absent"), l(&v("AC_PASSE")), false, None), Err(Fail::Other(_))));
        // Gardé, puis repris sans rien donner.
        let d = connect(&s, l(&v("AC_PASSE")), true, None).unwrap();
        assert_eq!(s.mounted(), Some(d.clone()));
        unmount(&s).unwrap();
        assert_eq!(s.mounted(), None);
        assert_eq!(recall(&h).map(|l| l.pass.clone()), Some(v("AC_PASSE")));
        assert_eq!(connect(&s, None, false, None), Ok(d.clone()));
        // Une copie par les tâches de l'application, dans les deux sens.
        crate::ops::tests::reseau(&d);
        unmount(&s).unwrap();
        forget(&h);
        assert!(recall(&h).is_none());
    }
}
