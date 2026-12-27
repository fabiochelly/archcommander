//! La mémoire du système : qui l'occupe, rangé par groupes, et de quoi en
//! libérer. Rien ne tourne tant que la fenêtre n'est pas ouverte : la mesure
//! vit dans un fil qui s'arrête avec elle.
//!
//! Les groupes se partagent la mémoire sans rien compter deux fois : leur
//! somme, avec ce qui est libre, fait le total.

use i18n::{tr, trn, trn_noop};
use crate::app::Msg;
use crate::util::{home, tilde, unescape_octal};
use egui::Context;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Dans l'ordre de la barre.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum G {
    Apps,
    Omarchy,
    Desk,
    Docker,
    Services,
    Tmp,
    Swap,
    Gpu,
    Kernel,
    Cache,
}

impl G {
    pub fn name(self) -> &'static str {
        match self {
            G::Apps => tr!("Running applications"),
            G::Omarchy => "Omarchy",
            G::Desk => tr!("Desktop and session"),
            G::Docker => "Docker",
            G::Services => tr!("Background services"),
            G::Tmp => tr!("Temporary files in memory"),
            G::Swap => tr!("Swap"),
            G::Gpu => tr!("Video memory"),
            G::Kernel => tr!("Kernel and drivers"),
            G::Cache => tr!("Reclaimable cache"),
        }
    }
}

/// Un processus, reconnu aussi à son heure de départ : un numéro peut resservir.
pub type Id = (i32, u64);

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Fermer les fenêtres, ou demander l'arrêt ; `true` : tuer.
    Close(Vec<Id>, bool),
    /// Relancer la barre d'Omarchy.
    Bar,
    /// Relancer un service ; `true` : de l'utilisateur.
    Unit(String, bool),
    Container(String),
    DockerStop,
    /// Périphériques et priorités.
    Swap(Vec<(PathBuf, i32)>),
    Cache,
    /// Fichiers ; `true` : seulement ceux que rien n'a touchés depuis un jour.
    Tmp(Vec<PathBuf>, bool),
}

impl Act {
    pub fn root(&self) -> bool {
        matches!(self, Act::Unit(_, false) | Act::DockerStop | Act::Swap(_) | Act::Cache)
    }
}

#[derive(Clone, Default, Debug)]
pub struct Item {
    /// Stable d'une mesure à l'autre.
    pub key: String,
    pub name: String,
    pub sub: String,
    pub ram: u64,
    pub swap: u64,
    /// Détail au survol.
    pub tip: String,
    /// Tourne dans un terminal.
    pub term: bool,
    pub act: Option<Act>,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub id: G,
    pub ram: u64,
    pub sub: String,
    pub items: Vec<Item>,
    pub act: Option<Act>,
}

#[derive(Clone, Default, Debug)]
pub struct Snap {
    /// Barrettes, arrondies au Go ; puis ce que Linux en reçoit.
    pub installed: u64,
    pub total: u64,
    pub free: u64,
    /// Rendu par le noyau sans rien fermer.
    pub spare: u64,
    /// Libre et récupérable. Plus que `MemAvailable`, qui retire une marge de
    /// prudence : elle n'est pas utilisée pour autant.
    pub avail: u64,
    pub kernel: u64,
    pub swap: (u64, u64),
    pub groups: Vec<Group>,
}

// ------------------------------------------------------------------ mesure
type Table = FxHashMap<String, u64>;

/// « Clé: 123 kB », en octets.
fn table(s: &str) -> Table {
    s.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            let mut v = v.split_whitespace();
            let n: u64 = v.next()?.parse().ok()?;
            Some((k.to_string(), if v.next() == Some("kB") { n << 10 } else { n }))
        })
        .collect()
}

fn meminfo() -> Table {
    table(&fs::read_to_string("/proc/meminfo").unwrap_or_default())
}

#[derive(Clone, Default, Debug)]
struct Proc {
    pid: i32,
    start: u64,
    ppid: i32,
    mine: bool,
    name: String,
    /// Ligne de commande, pour reconnaître les scripts.
    args: String,
    cg: String,
    anon: u64,
    shm: u64,
    gpu: u64,
    swap: u64,
}

/// (nom, parent, départ), ou rien pour un fil du noyau ou un processus fini.
fn stat(s: &str) -> Option<(&str, i32, u64)> {
    // Le nom peut contenir des parenthèses et des espaces.
    let (a, b) = (s.find('(')?, s.rfind(')')?);
    let f: Vec<&str> = s.get(b + 2..)?.split(' ').collect();
    let flags: u64 = f.get(6)?.parse().ok()?;
    if flags & 0x20_0000 != 0 || matches!(f[0], "Z" | "X") {
        return None;
    }
    Some((&s[a + 1..b], f[1].parse().ok()?, f.get(19)?.parse().ok()?))
}

fn alive(id: &Id) -> bool {
    fs::read_to_string(format!("/proc/{}/stat", id.0)).is_ok_and(|s| stat(&s).is_some_and(|s| s.2 == id.1))
}

const RUNNERS: &[&str] = &["python", "bash", "sh", "node", "ruby", "perl", "bun", "deno", "electron"];

/// Nom d'un programme : celui du script s'il est interprété.
fn title(comm: &str, args: &[&str]) -> String {
    let base = |s: &str| s.rsplit('/').next().unwrap_or(s).to_string();
    let first = args.first().map_or(comm.to_string(), |a| base(a.split(' ').next().unwrap_or(a).trim_end_matches(':').trim_start_matches('-')));
    if RUNNERS.contains(&first.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.'))
        && let Some(s) = args[1..].iter().find(|a| !a.starts_with('-')).filter(|a| a.contains('/'))
    {
        return base(s);
    }
    // Un nom complet plutôt que les 15 caractères du noyau.
    if first.is_empty() || !first.is_ascii() { comm.into() } else { first }
}

fn read_proc(pid: i32, me: u32, gpu: &mut FxHashSet<u64>) -> Option<Proc> {
    let at = PathBuf::from(format!("/proc/{pid}"));
    let s = String::from_utf8_lossy(&fs::read(at.join("stat")).ok()?).into_owned();
    let (comm, ppid, start) = stat(&s)?;
    let mine = fs::metadata(&at).ok()?.uid() == me;
    let raw = fs::read(at.join("cmdline")).unwrap_or_default();
    let args: Vec<String> = raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    let list: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let cg = fs::read_to_string(at.join("cgroup")).unwrap_or_default().lines().find_map(|l| l.strip_prefix("0::")).unwrap_or("").replace("\\x2d", "-");
    // Le partage exact n'est lisible que pour nos processus.
    let (anon, shm, swap) = match fs::read_to_string(at.join("smaps_rollup")).ok().filter(|s| !s.is_empty()) {
        Some(s) => {
            let t = table(&s);
            let g = |k: &str| t.get(k).copied().unwrap_or(0);
            (g("Pss_Anon"), g("Pss_Shmem"), g("SwapPss"))
        }
        None => {
            let t = table(&fs::read_to_string(at.join("status")).unwrap_or_default());
            let g = |k: &str| t.get(k).copied().unwrap_or(0);
            (g("RssAnon"), 0, g("VmSwap"))
        }
    };
    Some(Proc { pid, start, ppid, mine, name: title(comm, &list), args: args.join(" "), cg, anon, shm, gpu: if mine { video(&at, gpu) } else { 0 }, swap })
}

/// Mémoire vidéo prise sur la RAM par ce processus seul.
fn video(at: &Path, seen: &mut FxHashSet<u64>) -> u64 {
    let mut sum = 0;
    for e in fs::read_dir(at.join("fd")).into_iter().flatten().flatten() {
        if !fs::read_link(e.path()).is_ok_and(|l| l.starts_with("/dev/dri")) {
            continue;
        }
        let t = table(&fs::read_to_string(at.join("fdinfo").join(e.file_name())).unwrap_or_default().replace("KiB", "kB"));
        // Un client ouvert plusieurs fois ne compte qu'une fois.
        if t.get("drm-client-id").is_none_or(|c| !seen.insert(*c)) {
            continue;
        }
        let all = |p: &str| t.iter().filter(|(k, _)| k.strip_prefix(p).is_some_and(|r| r.starts_with("gtt") || r.starts_with("system"))).map(|x| *x.1).sum::<u64>();
        sum += all("drm-resident-").saturating_sub(all("drm-shared-"));
    }
    sum
}

// -------------------------------------------------------------- classement
const TERMS: &[&str] = &["archcommander", "archcmd-guard", "foot", "footclient", "alacritty", "kitty", "ghostty", "wezterm-gui", "konsole", "gnome-terminal-server", "xterm", "tmux", "screen", "zellij", "herdr", "zsh", "bash", "fish", "sh", "nu", "sudo", "sudo-rs", "su", "login"];
/// Les applications faites par et pour Omarchy.
const OMARCHY: &[&str] = &["omacut", "omacalc", "omaview", "omasnap", "omawrite", "monologue", "hype", "signed", "folio", "plain", "gliff", "fantasi", "flowtunes", "aether", "cliamp", "owe", "owed", "owe-lockfeed"];
/// Services qu'on peut relancer sans gêner la session ni couper le réseau.
const SAFE: &[&str] = &["cups", "unbound", "avahi-daemon", "packagekit", "limine-snapper-sync", "v4l2-relayd", "postgresql", "mariadb", "mysqld", "redis", "valkey", "mongodb", "nginx", "httpd", "php-fpm", "ollama", "elasticsearch", "opensearch", "syncthing", "smb", "nmb", "tailscaled", "memcached", "rabbitmq"];
const DOCKER: &[&str] = &["dockerd", "containerd", "containerd-shim-runc-v2", "containerd-shim", "docker-proxy"];

/// Familles du bureau, pour ne pas aligner trente petits processus.
fn family(n: &str) -> Option<(&'static str, &'static str)> {
    let is = |l: &[&str]| l.iter().any(|p| n.starts_with(p));
    Some(if is(&["Hyprland", "start-hyprland", "hypr"]) {
        ("Hyprland", tr!("window management"))
    } else if is(&["Xwayland"]) {
        ("Xwayland", tr!("X11 applications"))
    } else if is(&["pipewire", "wireplumber", "pulseaudio"]) {
        ("PipeWire", "son")
    } else if is(&["gvfs"]) {
        ("gvfs", tr!("volumes and shares"))
    } else if is(&["xdg-", "fusermount3"]) {
        (tr!("xdg portals"), tr!("file choosers, screen capture"))
    } else if is(&["dbus-", "at-spi", "dconf"]) {
        (tr!("D-Bus and accessibility"), tr!("messages between applications"))
    } else if is(&["fcitx5", "ibus"]) {
        ("Fcitx5", tr!("keyboard input"))
    } else if is(&["gnome-keyring", "gpg-agent", "ssh-agent", "polkit-", "hyprpolkit"]) {
        (tr!("Keyring and keys"), tr!("passwords"))
    } else if is(&["wl-copy", "wl-paste", "wl-clip"]) {
        (tr!("Clipboard"), "")
    } else {
        return None;
    })
}

/// Conteneur du processus, d'après son groupe de contrôle.
fn container(cg: &str) -> Option<&str> {
    cg.split('/').rev().find_map(|p| {
        let id = p.strip_prefix("docker-").and_then(|p| p.strip_suffix(".scope")).unwrap_or(p);
        (id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
    })
}

/// Unité systemd : le dernier service ou la dernière portée du chemin.
fn unit(cg: &str) -> &str {
    cg.split('/').rev().find(|p| p.ends_with(".service") || p.ends_with(".scope")).unwrap_or("")
}

#[derive(Clone, PartialEq, Debug)]
struct Slot {
    g: G,
    key: String,
    name: String,
    sub: String,
    /// Tourne dans un terminal.
    term: bool,
    act: Kind,
}

#[derive(Clone, PartialEq, Debug)]
enum Kind {
    None,
    Close,
    Bar,
    Unit(String, bool),
    Container(String),
}

struct Sorter<'a> {
    by: FxHashMap<i32, &'a Proc>,
    /// Premier processus de chaque portée d'application.
    lead: FxHashMap<&'a str, &'a Proc>,
    /// Le plus gros, quand le premier n'est qu'un lanceur.
    big: FxHashMap<&'a str, &'a Proc>,
    names: &'a Names,
    me: i32,
}

/// Noms lisibles des applications installées.
type Names = FxHashMap<String, String>;

impl<'a> Sorter<'a> {
    fn new(all: &'a [Proc], names: &'a Names, me: i32) -> Self {
        let (mut lead, mut big): (FxHashMap<&str, &Proc>, FxHashMap<&str, &Proc>) = Default::default();
        for p in all {
            let l = lead.entry(&p.cg).or_insert(p);
            if (p.start, p.pid) < (l.start, l.pid) {
                *l = p;
            }
            let b = big.entry(&p.cg).or_insert(p);
            if p.anon > b.anon {
                *b = p;
            }
        }
        Sorter { by: all.iter().map(|p| (p.pid, p)).collect(), lead, big, names, me }
    }

    /// Ancêtres dans le même groupe de contrôle, du plus haut au processus.
    fn chain(&self, p: &'a Proc) -> Vec<&'a Proc> {
        let mut v = vec![p];
        while let Some(q) = self.by.get(&v[v.len() - 1].ppid)
            && q.cg == p.cg
            && v.len() < 64
        {
            v.push(q);
        }
        v.reverse();
        v
    }

    fn pretty(&self, n: &str) -> String {
        self.names.get(n).cloned().unwrap_or_else(|| n.into())
    }

    fn app(&self, p: &Proc) -> Slot {
        let om = OMARCHY.contains(&p.name.as_str()) || p.name.starts_with("omarchy");
        Slot { g: if om { G::Omarchy } else { G::Apps }, key: p.name.clone(), name: self.pretty(&p.name), sub: String::new(), term: false, act: Kind::Close }
    }

    fn slot(&self, p: &'a Proc) -> Slot {
        let plain = |g, key: &str, name: &str, sub: &str, act| Slot { g, key: key.into(), name: name.into(), sub: sub.into(), term: false, act };
        if let Some(id) = container(&p.cg) {
            return plain(G::Docker, id, &id[..12], tr!("container"), Kind::Container(id.into()));
        }
        if DOCKER.contains(&p.name.as_str()) {
            return plain(G::Docker, "moteur", tr!("Docker engine"), tr!("dockerd and containerd"), Kind::None);
        }
        let u = unit(&p.cg);
        if !p.cg.starts_with("/user.slice") {
            let n = u.trim_end_matches(".service").trim_end_matches(".scope");
            let n = if n.is_empty() || n == "init" { "systemd" } else { n };
            let safe = u.ends_with(".service") && SAFE.contains(&n.split('@').next().unwrap_or(n));
            return plain(G::Services, u, n, tr!("system"), if safe { Kind::Unit(u.into(), false) } else { Kind::None });
        }
        let mut c = self.chain(p);
        if c.iter().any(|q| q.name == "quickshell") || p.name == "omarchy-launch-shell" {
            return plain(G::Omarchy, "quickshell", tr!("Bar and panels"), "Quickshell", Kind::Bar);
        }
        // Ce que Hyprland a lancé lui-même est traité comme une application à part.
        if let Some(i) = c.iter().rposition(|q| matches!(q.name.as_str(), "Hyprland" | "start-hyprland"))
            && i + 1 < c.len()
        {
            c.drain(..=i);
        }
        let scope = u.starts_with("app-") && u.ends_with(".scope");
        let script = |q: &Proc| q.name.starts_with("omarchy-") || q.args.contains("/omarchy/bin/");
        if u.starts_with("omarchy-") || script(self.lead[p.cg.as_str()]) || (!scope && c.iter().any(|q| script(q))) {
            return plain(G::Omarchy, "outils", tr!("Omarchy tools"), tr!("monitoring, sleep, settings"), Kind::None);
        }
        if OMARCHY.contains(&p.name.as_str()) && u.ends_with(".service") {
            return plain(G::Omarchy, u, &self.pretty(&p.name), "service", Kind::Unit(u.into(), true));
        }
        if let Some((n, s)) = family(&p.name).filter(|_| !scope || p.name.starts_with("wl-")) {
            return plain(G::Desk, n, n, s, Kind::None);
        }
        if u.ends_with(".service") && !p.cg.contains("/session.slice/") && u.strip_prefix("user@").is_none() && p.mine {
            let n = u.trim_end_matches(".service");
            return plain(G::Services, u, n, tr!("user service"), Kind::Unit(u.into(), true));
        }
        let own = !scope && !p.cg.contains("/wayland-wm@");
        if own || !p.mine {
            return plain(G::Desk, "session", tr!("Session"), tr!("session start and tracking"), Kind::None);
        }
        let lead = if scope { self.lead[p.cg.as_str()] } else { c[0] };
        let term = |q: &Proc| TERMS.contains(&q.name.as_str());
        if scope && !term(lead) {
            return self.app(lead);
        }
        // Dans un terminal, chaque programme lancé compte à part.
        match c.iter().position(|q| !term(q)) {
            // Un script dont le terminal n'est que l'enveloppe.
            Some(0) => self.app(c[0]),
            Some(i) => {
                let q = c[i];
                let mut s = self.app(q);
                s.key = format!("{}-{}", q.name, q.pid);
                if q.name == "claude" {
                    s.name = "Claude Code".into();
                }
                let cwd = fs::read_link(format!("/proc/{}/cwd", q.pid)).map(|d| tilde(&d)).unwrap_or_default();
                s.term = !cwd.is_empty();
                s.sub = if cwd.is_empty() { tr!("in a terminal").into() } else { tr!("terminal, {cwd}, no. {}", q.pid) };
                s
            }
            None => {
                let q = self.by.get(&self.me).filter(|m| m.cg == p.cg).copied().unwrap_or(lead);
                let q = if scope && matches!(q.name.as_str(), "zsh" | "bash" | "fish" | "sh") { self.big[p.cg.as_str()] } else { q };
                if q.pid == self.me {
                    return plain(G::Apps, "moi", "ArchCommander", tr!("this window and its terminals"), Kind::None);
                }
                Slot { sub: tr!("terminal").into(), term: true, ..self.app(q) }
            }
        }
    }
}

/// « Exec » d'un lanceur → son nom, dans la langue choisie s'il y est.
fn desktop(s: &str) -> Option<(String, String)> {
    let (mut name, mut own, mut exe) = (None, None, None);
    for l in s.lines().skip_while(|l| *l != "[Desktop Entry]").skip(1).take_while(|l| !l.starts_with('[')) {
        match l.split_once('=') {
            Some(("Name", v)) => name = Some(v),
            Some((k, v)) if k.strip_prefix("Name[").and_then(|k| k.strip_suffix(']')) == Some(i18n::code()) => own = Some(v),
            Some(("Exec", v)) => exe = v.split_whitespace().next(),
            _ => {}
        }
    }
    let e = exe?.trim_matches('"').rsplit('/').next()?;
    // Un lanceur commun à plusieurs applications n'en nomme aucune.
    let shared = e.starts_with("omarchy") || matches!(e, "env" | "uwsm" | "uwsm-app" | "flatpak" | "xdg-open") || RUNNERS.contains(&e.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.'));
    (!shared).then_some((e.into(), own.or(name)?.into()))
}

fn names() -> Names {
    let mut files: Vec<PathBuf> = [home().join(".local/share/applications"), "/usr/share/applications".into()].iter().flat_map(|d| fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e == "desktop")).collect();
    // « foot » avant « foot-server » : le plus court est l'application même.
    files.sort_by_key(|p| p.as_os_str().len());
    let mut m = Names::default();
    for (e, n) in files.iter().filter_map(|f| desktop(&fs::read_to_string(f).ok()?)) {
        // « brave-browser-stable » se présente sous le nom « brave ».
        for k in [e.split('-').next().unwrap_or(&e).to_string(), e] {
            m.entry(k).or_insert(n.clone());
        }
    }
    m
}

// ------------------------------------------------------ fichiers temporaires
#[derive(Clone, Debug)]
pub struct Temp {
    path: PathBuf,
    size: u64,
    /// Rien ne l'a touché depuis un jour.
    old: bool,
    why: &'static str,
}

const DAY: u64 = 24 * 3600;

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Dossiers en mémoire : point de montage.
fn tmpfs() -> Vec<PathBuf> {
    let s = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    s.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            let at = unescape_octal(f.get(1)?);
            (matches!(*f.get(2)?, "tmpfs" | "ramfs") && !at.starts_with("/run/credentials")).then_some(at)
        })
        .collect()
}

fn filled(at: &Path) -> u64 {
    rustix::fs::statvfs(at).map_or(0, |s| s.f_blocks.saturating_sub(s.f_bfree) * s.f_frsize)
}

/// Premier niveau sous `root` d'un chemin.
fn top(root: &Path, p: &Path) -> Option<PathBuf> {
    Some(root.join(p.strip_prefix(root).ok()?.components().next()?))
}

/// Ce qu'un programme tient ouvert, projette en mémoire ou écoute.
fn held(roots: &[PathBuf]) -> FxHashSet<PathBuf> {
    let mut v = FxHashSet::default();
    let mut add = |p: &Path| v.extend(roots.iter().filter_map(|r| top(r, p)));
    for e in fs::read_dir("/proc").into_iter().flatten().flatten().filter(|e| e.file_name().as_bytes()[0].is_ascii_digit()) {
        let at = e.path();
        for l in ["cwd", "exe", "root"] {
            let _ = fs::read_link(at.join(l)).map(|p| add(&p));
        }
        for f in fs::read_dir(at.join("fd")).into_iter().flatten().flatten() {
            let _ = fs::read_link(f.path()).map(|p| add(&p));
        }
        for l in fs::read(at.join("maps")).unwrap_or_default().split(|b| *b == b'\n') {
            if let Some(i) = l.iter().position(|b| *b == b'/') {
                add(Path::new(OsStr::from_bytes(&l[i..])));
            }
        }
        // Un dossier peut n'être que désigné, comme TMPDIR.
        for l in fs::read(at.join("environ")).unwrap_or_default().split(|b| *b == 0) {
            if let Some(i) = l.iter().position(|b| *b == b'=').filter(|i| l.get(i + 1) == Some(&b'/')) {
                add(Path::new(OsStr::from_bytes(&l[i + 1..])));
            }
        }
    }
    for l in fs::read_to_string("/proc/net/unix").unwrap_or_default().lines() {
        if let Some(i) = l.find(" /") {
            add(Path::new(&l[i + 1..]));
        }
    }
    v
}

/// (taille, dernier changement, contient une prise réseau ou un fichier d'un autre)
fn walk(p: &Path, dev: u64, me: u32, out: &mut (u64, u64, bool)) {
    let Ok(m) = fs::symlink_metadata(p) else { return };
    if m.dev() != dev {
        out.2 = true; // un autre système de fichiers y est monté
        return;
    }
    out.0 += m.blocks() * 512;
    out.1 = out.1.max(m.mtime().max(m.ctime()) as u64);
    out.2 |= m.file_type().is_socket() || m.uid() != me;
    if m.is_dir() {
        for e in fs::read_dir(p).into_iter().flatten().flatten() {
            walk(&e.path(), dev, me, out);
        }
    }
}

fn look(p: &Path, dev: u64, me: u32, held: &FxHashSet<PathBuf>) -> Temp {
    let mut o = (0, 0, false);
    walk(p, dev, me, &mut o);
    let n = p.file_name().unwrap_or_default().to_string_lossy();
    let sys = n.ends_with("-unix") || (n.starts_with(".X") && n.ends_with("-lock")) || n.starts_with("systemd-private-") || n.starts_with("snap-private");
    let theirs = fs::symlink_metadata(p).map_or(true, |m| m.uid() != me);
    let why = if held.contains(p) || (o.2 && !theirs) { tr!("running") } else if sys || theirs { tr!("system") } else { "" };
    Temp { path: p.into(), size: o.0, old: o.1 + DAY < now(), why }
}

fn temps(root: &Path, held: &FxHashSet<PathBuf>) -> Vec<Temp> {
    let me = rustix::process::getuid().as_raw();
    let Ok(dev) = fs::metadata(root).map(|m| m.dev()) else { return vec![] };
    fs::read_dir(root).into_iter().flatten().flatten().map(|e| look(&e.path(), dev, me, held)).collect()
}

struct Files {
    mounts: Vec<PathBuf>,
    list: Vec<Temp>,
}

fn files() -> Files {
    let mounts = tmpfs();
    let roots: Vec<PathBuf> = ["/tmp", "/dev/shm"].iter().map(PathBuf::from).filter(|r| mounts.contains(r)).collect();
    let held = held(&roots);
    Files { list: roots.iter().flat_map(|r| temps(r, &held)).collect(), mounts }
}

// ------------------------------------------------------------------- relevé
fn swaps() -> Vec<(PathBuf, u64, u64, i32)> {
    let s = fs::read_to_string("/proc/swaps").unwrap_or_default();
    s.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let n = |i: usize| f.get(i).and_then(|v| v.parse::<i64>().ok());
            Some((unescape_octal(f.first()?), n(2)? as u64 * 1024, n(3)? as u64 * 1024, n(4)? as i32))
        })
        .filter(|s| !s.0.as_os_str().as_bytes().ends_with(b"\\040(deleted)") && s.0.is_absolute())
        .collect()
}

/// Taille réelle en RAM d'un swap compressé.
fn zram(dev: &Path) -> Option<u64> {
    let n = dev.file_name()?.to_str().filter(|n| n.starts_with("zram"))?;
    fs::read_to_string(format!("/sys/block/{n}/mm_stat")).ok()?.split_whitespace().nth(2)?.parse().ok()
}

fn installed(total: u64) -> u64 {
    const GO: u64 = 1 << 30;
    let d = Path::new("/sys/devices/system/memory");
    let size = fs::read_to_string(d.join("block_size_bytes")).ok().and_then(|s| u64::from_str_radix(s.trim(), 16).ok()).unwrap_or(0);
    let n = fs::read_dir(d).into_iter().flatten().flatten().filter(|e| e.file_name().as_bytes().strip_prefix(b"memory").is_some_and(|r| r.first().is_some_and(u8::is_ascii_digit))).count() as u64;
    // Il manque toujours un bloc ou deux, gardés par le micrologiciel.
    let all = (n * size).div_ceil(GO) * GO;
    if all >= total { all } else { total }
}

/// Noms des conteneurs. Seulement si Docker tourne : l'appeler le lancerait.
fn containers() -> FxHashMap<String, (String, String)> {
    let o = Command::new("docker").args(["ps", "--no-trunc", "--format", "{{.ID}}\t{{.Names}}\t{{.Image}}"]).stderr(Stdio::null()).output();
    let s = o.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    s.lines()
        .filter_map(|l| {
            let mut f = l.split('\t').map(String::from);
            Some((f.next()?, (f.next()?, f.next()?)))
        })
        .collect()
}

fn plural(n: usize, what: (&'static str, &'static str)) -> String {
    format!("{n} {}", i18n::trn(n, what))
}

pub fn size(n: u64) -> String {
    if n >= 1 << 30 { i18n::decimal(tr!("{:.1} GB", n as f64 / (1u64 << 30) as f64)) } else { crate::util::human(n) }
}

/// Ce que les programmes peuvent prendre. Le noyau oublie d'y mettre la mémoire
/// que le pilote vidéo garde en réserve, alors qu'il la reprend au besoin.
fn avail(t: &Table) -> u64 {
    let m = |k: &str| t.get(k).copied().unwrap_or(0);
    m("MemAvailable") + m("GPUReclaim")
}

fn snapshot(names: &Names, docks: &mut FxHashMap<String, (String, String)>, files: &Files) -> Snap {
    let me = rustix::process::getuid().as_raw();
    let mut seen = FxHashSet::default();
    let all: Vec<Proc> = fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).filter_map(|p| read_proc(p, me, &mut seen)).collect();
    // Après les processus : le total suit leur lecture de près.
    let t = meminfo();
    let m = |k: &str| t.get(k).copied().unwrap_or(0);
    // Un noyau qui ne compte pas la mémoire vidéo l'a déjà mise ailleurs.
    let gpu = t.contains_key("GPUActive");

    let st = Sorter::new(&all, names, std::process::id() as i32);
    let mut found: BTreeMap<(G, String), (Slot, Vec<&Proc>)> = BTreeMap::new();
    for p in &all {
        let s = st.slot(p);
        found.entry((s.g, s.key.clone())).or_insert_with(|| (s, vec![])).1.push(p);
    }
    if found.keys().any(|k| k.0 == G::Docker && k.1 != "moteur" && !docks.contains_key(&k.1)) {
        *docks = containers();
    }
    let ram = |p: &Proc| p.anon + p.shm + if gpu { p.gpu } else { 0 };
    let mut groups: BTreeMap<G, Vec<Item>> = [(G::Apps, vec![]), (G::Omarchy, vec![]), (G::Desk, vec![]), (G::Docker, vec![]), (G::Services, vec![])].into();
    for ((g, key), (s, mut v)) in found {
        v.sort_by_key(|p| std::cmp::Reverse(ram(p)));
        let (mut name, mut sub) = (s.name, s.sub);
        if let Some((n, image)) = docks.get(&key).filter(|_| g == G::Docker) {
            (name, sub) = (n.clone(), image.clone());
        }
        let ids = || v.iter().map(|p| (p.pid, p.start)).collect::<Vec<_>>();
        let act = match s.act {
            Kind::None => None,
            Kind::Close => Some(Act::Close(ids(), false)),
            Kind::Bar => Some(Act::Bar),
            Kind::Unit(u, user) => Some(Act::Unit(u, user)),
            Kind::Container(id) => Some(Act::Container(id)),
        };
        if v.len() > 1 {
            sub = if sub.is_empty() { plural(v.len(), trn_noop!("process", "processes")) } else { format!("{sub}, {}", plural(v.len(), trn_noop!("process", "processes"))) };
        }
        let mut tip: Vec<String> = v.iter().take(10).map(|p| format!("{}   {} ({})", size(ram(p)), p.name, p.pid)).collect();
        if v.len() > 10 {
            tip.push(tr!("… and {} more", v.len() - 10));
        }
        let vid: u64 = v.iter().map(|p| p.gpu).sum();
        if vid > 1 << 20 {
            tip.push(tr!("including {} of video memory", size(vid)));
        }
        let it = Item { key, name, sub, ram: v.iter().map(|p| ram(p)).sum(), swap: v.iter().map(|p| p.swap).sum(), tip: tip.join("\n"), term: s.term, act };
        groups.entry(g).or_default().push(it);
    }

    let used = |g: G| groups.get(&g).map_or(0, |v| v.iter().map(|i| i.ram).sum::<u64>());
    let mut out: Vec<Group> = vec![];
    for g in [G::Apps, G::Omarchy, G::Desk, G::Docker, G::Services] {
        let items = groups[&g].clone();
        let n = items.len();
        let (sub, act) = match g {
            G::Apps => (plural(n, trn_noop!("program", "programs")), None),
            G::Omarchy => (tr!("Omarchy's bar, tools and applications").into(), None),
            G::Desk => (tr!("Windows, sound, portals: needed by the session").into(), None),
            G::Docker => match items.iter().filter(|i| i.key != "moteur").count() {
                _ if n == 0 => (tr!("Stopped: uses nothing").into(), None),
                0 => (tr!("Engine running, no containers").into(), Some(Act::DockerStop)),
                c => (plural(c, trn_noop!("container", "containers")), Some(Act::DockerStop)),
            },
            _ => (plural(n, trn_noop!("service", "services")), None),
        };
        out.push(Group { id: g, ram: used(g), sub, items, act });
    }

    // Fichiers en mémoire : une partie peut être partie dans le swap.
    let shm: u64 = all.iter().map(|p| p.shm).sum();
    let tmp = m("Shmem").saturating_sub(shm);
    let mut items = vec![];
    let mut whole = 0;
    for at in &files.mounts {
        let n = filled(at);
        whole += n;
        if !matches!(at.to_str(), Some("/tmp" | "/dev/shm")) {
            items.push(Item { key: at.to_string_lossy().into(), name: at.display().to_string(), sub: tr!("system").into(), ram: n, ..Default::default() });
        }
    }
    for f in &files.list {
        let sub = match f.why {
            "" if f.old => tr!("unused for more than a day"),
            "" => tr!("recent"),
            w => w,
        };
        items.push(Item { key: f.path.to_string_lossy().into(), name: f.path.display().to_string(), sub: sub.into(), ram: f.size, act: f.why.is_empty().then(|| Act::Tmp(vec![f.path.clone()], false)), ..Default::default() });
    }
    let mut old: Vec<&Temp> = files.list.iter().filter(|f| f.old && f.why.is_empty() && f.path.starts_with("/tmp")).collect();
    old.sort_by_key(|f| std::cmp::Reverse(f.size));
    let gain: u64 = old.iter().map(|f| f.size).sum();
    let mut sub = tr!("/tmp and other folders in RAM: {} of files", size(whole));
    if whole > tmp + (32 << 20) {
        sub += tr!(", partly in swap");
    }
    if gain >= 1 << 20 {
        sub += &tr!("; {} to clean up", size(gain));
    }
    out.push(Group { id: G::Tmp, ram: tmp, sub, items, act: (gain > 0).then(|| Act::Tmp(old.iter().map(|f| f.path.clone()).collect(), true)) });

    let sw = swaps();
    let mut zipped = m("Zswap");
    let mut items = vec![];
    for (dev, all, used, _) in &sw {
        let z = zram(dev);
        zipped += z.unwrap_or(0);
        let sub = tr!("{} of {}{}", size(*used), size(*all), if z.is_some() { tr!(", compressed in RAM") } else { tr!(", on disk") });
        items.push(Item { key: dev.to_string_lossy().into(), name: dev.display().to_string(), sub, ram: z.unwrap_or(0), ..Default::default() });
    }
    let (sused, stotal) = (sw.iter().map(|s| s.2).sum::<u64>(), sw.iter().map(|s| s.1).sum::<u64>());
    // Tout doit tenir en RAM, avec de la marge.
    let fits = sused > 0 && sused + (512 << 20) < m("MemAvailable");
    let sub = match (stotal, sused) {
        (0, _) => tr!("No swap").into(),
        (_, 0) => tr!("Empty, {} available", size(stotal)),
        _ if !fits => tr!("{} stored: too much to go back to RAM", size(sused)),
        _ => tr!("{} stored of {}", size(sused), size(stotal)),
    };
    let act = fits.then(|| Act::Swap(sw.iter().filter(|s| s.2 > 0).map(|s| (s.0.clone(), s.3)).collect()));
    out.push(Group { id: G::Swap, ram: zipped, sub, items, act });

    let vid = if gpu { all.iter().map(|p| p.gpu).sum::<u64>() } else { 0 };
    let line = |k: &str, sub: &str, ram| Item { key: k.into(), name: k.into(), sub: sub.into(), ram, ..Default::default() };
    let (busy, spare) = (m("GPUActive").saturating_sub(vid), m("GPUReclaim"));
    if gpu {
        out.push(Group { id: G::Gpu, ram: busy, sub: tr!("Not counting what is already included in each program").into(), items: vec![line(tr!("Shared"), tr!("window images, screen"), busy)], act: None });
    }

    let mut items = vec![
        line(tr!("Kernel structures"), tr!("files, network, processes"), m("SUnreclaim")),
        line(tr!("Page tables"), tr!("addresses of each program"), m("PageTables") + m("SecPageTables")),
        line(tr!("Stacks and per-core data"), "", m("KernelStack") + m("Percpu")),
    ];
    let cache = m("Cached").saturating_sub(m("Shmem")) + m("Buffers") + m("SwapCached") + m("KReclaimable").max(m("SReclaimable")) + spare;
    let known = out.iter().map(|g| g.ram).sum::<u64>() + items.iter().map(|i| i.ram).sum::<u64>() + cache;
    let rest = (m("MemTotal") - m("MemFree")).saturating_sub(known);
    items.push(line(tr!("Drivers and buffers"), tr!("Wi-Fi, camera…: the kernel gives no details"), rest));
    let kernel = items.iter().map(|i| i.ram).sum();
    out.push(Group { id: G::Kernel, ram: kernel, sub: tr!("Essential, managed by Linux").into(), items, act: None });

    let names = m("KReclaimable").max(m("SReclaimable"));
    let mut items = vec![line(tr!("Recently read files"), "", cache - names - spare), line(tr!("Names and folders"), "", names)];
    if gpu {
        items.push(line(tr!("Video driver reserve"), tr!("released by programs, kept for reuse"), spare));
    }
    out.push(Group { id: G::Cache, ram: cache, sub: tr!("Speeds up disk and video; given back on its own as soon as a program needs it").into(), items, act: Some(Act::Cache) });

    for g in &mut out {
        // Les détails du noyau et du cache gardent leur ordre.
        if g.id < G::Swap {
            g.items.sort_by(|a, b| b.ram.cmp(&a.ram).then_with(|| a.key.cmp(&b.key)));
            // Une traîne de miettes n'apprend rien.
            let n = g.items.iter().take_while(|i| i.ram >= 1 << 20).count().max(3);
            if g.items.len() > n + 1 {
                let v = g.items.split_off(n);
                let tip = v.iter().take(20).map(|i| i.name.clone()).collect::<Vec<_>>().join("\n");
                g.items.push(Item { key: "autres".into(), name: trn!(v.len(), "{} other", "{} others", v.len()), sub: tr!("less than 1 MB each").into(), ram: v.iter().map(|i| i.ram).sum(), tip, ..Default::default() });
            }
        }
    }
    let total = m("MemTotal");
    Snap { installed: installed(total), total, free: m("MemFree"), spare: cache, avail: m("MemFree") + cache, kernel, swap: (sused, stotal), groups: out }
}

/// La mesure en continu. S'arrête quand on la lâche.
pub struct Watch {
    pub snap: Arc<Mutex<Option<Arc<Snap>>>>,
    /// Fenêtre au premier plan : sinon, on ne mesure plus.
    pub awake: Arc<AtomicBool>,
    poke: Sender<()>,
}

impl Watch {
    pub fn start(ctx: Context) -> Watch {
        let (poke, rx) = channel();
        let w = Watch { snap: Default::default(), awake: Arc::new(AtomicBool::new(true)), poke };
        let (snap, awake) = (w.snap.clone(), w.awake.clone());
        let _ = std::thread::Builder::new().name("memoire".into()).spawn(move || {
            let (names, mut docks) = (names(), Default::default());
            // Les programmes d'abord ; le contenu de /tmp est plus long à lire.
            let mut f = Files { mounts: tmpfs(), list: vec![] };
            let mut read: Option<Instant> = None;
            loop {
                *snap.lock().unwrap() = Some(Arc::new(snapshot(&names, &mut docks, &f)));
                ctx.request_repaint();
                if read.is_none_or(|t| t.elapsed() > Duration::from_secs(20)) {
                    f = files();
                    read = Some(Instant::now());
                    if !matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)) {
                        continue;
                    }
                    return;
                }
                loop {
                    match rx.recv_timeout(Duration::from_millis(2500)) {
                        Ok(()) => read = None,
                        Err(RecvTimeoutError::Timeout) if awake.load(Relaxed) => {}
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                    break;
                }
            }
        });
        w
    }

    pub fn again(&self) {
        let _ = self.poke.send(());
    }
}

// ------------------------------------------------------------------ libérer
/// Ce qu'une libération a donné.
pub enum Outcome {
    Done(String),
    Failed(String),
    /// Mot de passe refusé : à redemander.
    Refused(String),
    /// Toujours là : proposer de forcer.
    Stuck(String),
}

/// Agit à côté, puis prévient ; par un message si la fenêtre a été fermée.
pub fn perform(act: Act, name: String, password: String, to: Sender<Outcome>, toast: Sender<Msg>, ctx: Context) {
    std::thread::spawn(move || {
        let o = run(&act, &name, password);
        if let Err(e) = to.send(o) {
            let (s, bad) = match e.0 {
                Outcome::Done(s) => (s, false),
                Outcome::Failed(s) | Outcome::Refused(s) | Outcome::Stuck(s) => (s, true),
            };
            let _ = toast.send(Msg::Toast(s, bad));
        }
        ctx.request_repaint();
    });
}

const SWAP: &str = r#"e=0
while [ $# -gt 1 ]; do
  if swapoff "$1"; then
    if [ "$2" -ge 0 ]; then swapon -p "$2" "$1" || e=1; else swapon "$1" || e=1; fi
  else e=1; fi
  shift 2
done
exit $e"#;

fn run(act: &Act, name: &str, mut password: String) -> Outcome {
    let before = meminfo();
    let root = |a: &[&OsStr]| crate::ops::sudo(&password, a).map_err(|e| e.to_string());
    let words = |a: &[&str]| root(&a.iter().map(OsStr::new).collect::<Vec<_>>());
    let r = match act {
        Act::Close(ids, force) => close(ids, *force),
        Act::Bar => tool("omarchy-restart-shell", &[]),
        Act::Unit(u, true) => tool("systemctl", &["--user", "restart", u]),
        Act::Unit(u, false) => words(&["systemctl", "restart", u]),
        Act::Container(id) => tool("docker", &["stop", id]),
        // La prise reste à l'écoute : Docker revient à la première commande.
        Act::DockerStop => words(&["systemctl", "stop", "docker.service", "containerd.service"]),
        Act::Cache => words(&["sh", "-c", "sync; echo 3 > /proc/sys/vm/drop_caches"]),
        Act::Swap(v) => {
            let p: Vec<String> = v.iter().map(|s| s.1.to_string()).collect();
            let mut a: Vec<&OsStr> = ["sh", "-c", SWAP, "swap"].iter().map(OsStr::new).collect();
            for (s, p) in v.iter().zip(&p) {
                a.extend([s.0.as_os_str(), OsStr::new(p)]);
            }
            root(&a)
        }
        Act::Tmp(v, old) => sweep(v, *old),
    };
    crate::dialogs::wipe(&mut password);
    match r {
        Err(e) if e == tr!("still there") => return Outcome::Stuck(tr!("{name} is still there: it may be waiting for an answer")),
        Err(e) if act.root() && e == tr!("password denied") => return Outcome::Refused(e),
        Err(e) => return Outcome::Failed(tr!("{name}: {e}")),
        Ok(()) => {}
    }
    std::thread::sleep(Duration::from_millis(300));
    let after = meminfo();
    let d = |k: &str| after.get(k).copied().unwrap_or(0).saturating_sub(before.get(k).copied().unwrap_or(0));
    // Vider le cache ne rend rien de plus disponible : on dit ce qui est libre.
    let won = if *act == Act::Cache { d("MemFree") } else { avail(&after).saturating_sub(avail(&before)) };
    let what = match act {
        Act::Close(..) => tr!("closed"),
        Act::Bar | Act::Unit(..) => tr!("restarted"),
        Act::Container(_) | Act::DockerStop => tr!("stopped"),
        Act::Swap(_) | Act::Cache => tr!("emptied"),
        Act::Tmp(..) => tr!("cleaned up"),
    };
    Outcome::Done(if won >= 1 << 20 { tr!("{name}: {what}, {} freed", size(won)) } else { tr!("{name}: {what}") })
}


fn tool(cmd: &str, args: &[&str]) -> Result<(), String> {
    let o = Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output().map_err(|_| tr!("{cmd} not found"))?;
    if o.status.success() {
        return Ok(());
    }
    let e = String::from_utf8_lossy(&o.stderr);
    Err(e.lines().find(|l| !l.trim().is_empty()).unwrap_or(tr!("failed")).trim().into())
}

/// Fenêtres Hyprland de ces processus.
fn windows(ids: &[Id]) -> Vec<String> {
    let o = Command::new("hyprctl").args(["clients", "-j"]).stderr(Stdio::null()).output();
    let v: serde_json::Value = o.ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or_default();
    v.as_array().into_iter().flatten().filter(|w| ids.iter().any(|i| w["pid"].as_i64() == Some(i.0 as i64))).filter_map(|w| Some(w["address"].as_str()?.to_string())).collect()
}

fn signal(ids: &[Id], s: rustix::process::Signal) {
    for i in ids.iter().filter(|i| alive(i)) {
        if let Some(p) = rustix::process::Pid::from_raw(i.0) {
            let _ = rustix::process::kill_process(p, s);
        }
    }
}

fn gone(ids: &[Id], wait: Duration) -> bool {
    let end = Instant::now() + wait;
    while ids.iter().any(alive) {
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    true
}

/// Les fenêtres d'abord, comme à la main : l'application peut proposer
/// d'enregistrer. Sans fenêtre, une demande d'arrêt ordinaire.
fn close(ids: &[Id], force: bool) -> Result<(), String> {
    use rustix::process::Signal;
    let wait = Duration::from_secs(4);
    if force {
        signal(ids, Signal::KILL);
        return if gone(ids, wait) { Ok(()) } else { Err(tr!("still there").into()) };
    }
    let w = windows(ids);
    if !w.is_empty() {
        for a in &w {
            let say = |s: &[&str]| Command::new("hyprctl").arg("dispatch").args(s).output().is_ok_and(|o| o.stdout.trim_ascii() == b"ok");
            // Réglages en Lua, ou anciens.
            let _ = say(&[&format!("hl.dsp.window.close({{ window = \"address:{a}\" }})")]) || say(&["closewindow", &format!("address:{a}")]);
        }
        if gone(ids, wait) {
            return Ok(());
        }
        if !windows(ids).is_empty() {
            return Err(tr!("still there").into());
        }
    }
    // Les parents seulement : ils arrêtent leurs enfants proprement.
    let parent = |i: &Id| fs::read_to_string(format!("/proc/{}/stat", i.0)).ok().and_then(|s| stat(&s).map(|s| s.1)).unwrap_or(0);
    let tops: Vec<Id> = ids.iter().filter(|i| !ids.iter().any(|j| j.0 == parent(i))).copied().collect();
    signal(&tops, Signal::TERM);
    if gone(&tops, wait) && !gone(ids, Duration::from_millis(500)) {
        signal(ids, Signal::TERM);
    }
    if gone(ids, wait) { Ok(()) } else { Err(tr!("still there").into()) }
}

/// Supprime des fichiers temporaires, après avoir revérifié chacun.
fn sweep(v: &[PathBuf], old: bool) -> Result<(), String> {
    let me = rustix::process::getuid().as_raw();
    let mounts = tmpfs();
    let held = held(&["/tmp".into(), "/dev/shm".into()]);
    let mut bad = vec![];
    for p in v {
        let Some(root) = p.parent().filter(|r| mounts.iter().any(|m| m == r)) else { continue };
        let Ok(dev) = fs::metadata(root).map(|m| m.dev()) else { continue };
        let Ok(m) = fs::symlink_metadata(p) else { continue };
        let t = look(p, dev, me, &held);
        if !t.why.is_empty() || (old && !t.old) {
            bad.push(tr!("{} was just used", p.display()));
            continue;
        }
        if let Err(e) = if m.is_dir() { crate::ops::no_mounts(std::slice::from_ref(p)).and_then(|()| fs::remove_dir_all(p)) } else { fs::remove_file(p) } {
            bad.push(tr!("{}: {}", p.display(), crate::ops::explain(&e)));
        }
    }
    match bad.len() {
        0 => Ok(()),
        1 => Err(bad.remove(0)),
        n => Err(tr!("{n} items left, including {}", bad[0])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, ppid: i32, name: &str, cg: &str) -> Proc {
        Proc { pid, start: pid as u64, ppid, mine: !cg.starts_with("/system"), name: name.into(), cg: cg.into(), ..Default::default() }
    }

    #[test]
    fn lectures() {
        assert_eq!(table("A:   12 kB\nB: 3\n")["A"], 12 << 10);
        assert_eq!(avail(&table("MemAvailable: 5 kB\nGPUActive: 9 kB\nGPUReclaim: 2 kB\n")), 7 << 10);
        assert_eq!(avail(&table("MemAvailable: 5 kB\n")), 5 << 10);
        let s = "12 (a (b) c) S 7 1 1 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 99 5";
        assert_eq!(stat(s), Some(("a (b) c", 7, 99)));
        assert_eq!(stat("2 (kthreadd) S 0 0 0 0 -1 2129984 0 0 0 0 0 0 0 0 20 0 1 0 1 5"), None);
        assert_eq!(title("python3", &["/usr/bin/python3", "-I", "/x/server.py"]), "server.py");
        assert_eq!(title("bash", &["-bash"]), "bash");
        assert_eq!(title("Hyprland", &["Hyprland", "--fd", "4"]), "Hyprland");
        assert_eq!(desktop("[Desktop Entry]\nName=Files\nName[fr]=Fichiers\nExec=/usr/bin/nautilus %U\n[Desktop Action x]\nName=Non\nExec=non"), Some(("nautilus".into(), "Fichiers".into())));
        assert_eq!(desktop("[Desktop Entry]\nName=X\nExec=omarchy-launch-webapp https://x"), None);
        let id = "a".repeat(64);
        assert_eq!(container(&format!("/system.slice/docker-{id}.scope")), Some(id.as_str()));
        assert_eq!(top(Path::new("/tmp"), Path::new("/tmp/a/b")), Some("/tmp/a".into()));
        assert_eq!(top(Path::new("/tmp"), Path::new("/tmpx/a")), None);
    }

    #[test]
    fn classement() {
        const U: &str = "/user.slice/user-1000.slice/user@1000.service";
        let (wm, foot, web, svc) = (format!("{U}/session.slice/wayland-wm@h.service"), format!("{U}/app.slice/app-graphical.slice/app-Hyprland-foot-1.scope"), format!("{U}/app.slice/app-graphical.slice/app-Hyprland-brave-2.scope"), format!("{U}/app.slice/sync.service"));
        let all = [
            p(10, 1, "Hyprland", &wm),
            p(11, 10, "omarchy-launch-shell", &wm),
            p(12, 11, "quickshell", &wm),
            p(13, 12, "inotifywait", &wm),
            p(14, 10, "Xwayland", &wm),
            p(20, 10, "foot", &foot),
            p(21, 20, "zsh", &foot),
            p(22, 21, "claude", &foot),
            p(23, 22, "server.py", &foot),
            p(30, 10, "brave", &web),
            p(31, 30, "brave", &web),
            p(32, 1, "chrome_crashpad_handler", &web),
            p(40, 1, "sync", &svc),
            p(50, 1, "cupsd", "/system.slice/system-cups.slice/cups.service"),
            p(51, 1, "NetworkManager", "/system.slice/NetworkManager.service"),
            p(52, 1, "dockerd", "/system.slice/docker.service"),
        ];
        let n = Names::default();
        let s = Sorter::new(&all, &n, 999);
        let at = |pid: i32| {
            let s = s.slot(all.iter().find(|p| p.pid == pid).unwrap());
            (s.g, s.key)
        };
        assert_eq!(at(10), (G::Desk, "Hyprland".into()));
        assert_eq!([at(11), at(12), at(13)].map(|a| a.1), ["quickshell"; 3].map(String::from));
        assert_eq!(at(14), (G::Desk, "Xwayland".into()));
        assert_eq!([at(20), at(21)], [(G::Apps, "foot".into()), (G::Apps, "foot".into())]);
        assert_eq!([at(22), at(23)], [(G::Apps, "claude-22".into()), (G::Apps, "claude-22".into())]);
        assert_eq!([at(30), at(31), at(32)].map(|a| a.1), ["brave"; 3].map(String::from));
        assert_eq!(at(40), (G::Services, "sync.service".into()));
        assert_eq!(s.slot(&all[13]).act, Kind::Unit("cups.service".into(), false));
        assert_eq!(s.slot(&all[14]).act, Kind::None);
        assert_eq!(at(52).0, G::Docker);
    }

    #[test]
    fn menage() {
        // Un dossier hors d'un tmpfs, ou d'un autre niveau, n'est jamais touché.
        let d = std::env::temp_dir().join(format!("ac-ram-{}", std::process::id()));
        fs::create_dir_all(d.join("sous")).unwrap();
        sweep(&[d.join("sous")], false).unwrap();
        assert!(d.join("sous").exists());
        if tmpfs().contains(&PathBuf::from("/tmp")) && d.starts_with("/tmp") {
            // Récent : épargné par le ménage d'ensemble.
            assert!(sweep(&[d.clone()], true).is_err() && d.exists());
            // Tenu ouvert : épargné aussi.
            let f = fs::File::create(d.join("f")).unwrap();
            assert!(sweep(&[d.clone()], false).is_err() && d.exists());
            drop(f);
            sweep(&[d.clone()], false).unwrap();
            assert!(!d.exists());
        } else {
            fs::remove_dir_all(d).unwrap();
        }
    }

    #[test]
    fn arret() {
        let mut c = Command::new("sleep").arg("60").spawn().unwrap();
        let id = |pid| (pid, stat(&fs::read_to_string(format!("/proc/{pid}/stat")).unwrap()).unwrap().2);
        let i = id(c.id() as i32);
        // Un autre processus a repris le numéro : on n'y touche pas.
        close(&[(i.0, i.1 + 1)], true).unwrap();
        assert!(c.try_wait().unwrap().is_none());
        close(&[i], false).unwrap();
        c.wait().unwrap();
    }

    /// `cargo test releve -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn releve() {
        let (n, mut d) = (names(), Default::default());
        let t = Instant::now();
        let f = files();
        println!("fichiers : {:?}", t.elapsed());
        let t = Instant::now();
        let s = snapshot(&n, &mut d, &f);
        println!("processus : {:?}", t.elapsed());
        println!("installée {} totale {} libre {} disponible {}", size(s.installed), size(s.total), size(s.free), size(s.avail));
        for g in &s.groups {
            println!("{:>9}  {} — {} {}", size(g.ram), g.id.name(), g.sub, if g.act.is_some() { "[*]" } else { "" });
            for i in &g.items {
                println!("   {:>9}  {} ({}) swap {} {}", size(i.ram), i.name, i.sub, size(i.swap), if i.act.is_some() { "[*]" } else { "" });
            }
        }
        let sum = s.free + s.groups.iter().map(|g| g.ram).sum::<u64>();
        println!("somme {} écart {}", size(sum), sum as i64 - s.total as i64);
        assert!(sum.abs_diff(s.total) < s.total / 20);
        let real = s.groups.iter().filter(|g| g.id != G::Cache).map(|g| g.ram).sum::<u64>();
        println!("réellement utilisée {} récupérable {}", size(s.total - s.avail), size(s.spare));
        assert!(real.abs_diff(s.total - s.avail) < s.total / 20);
    }
}
