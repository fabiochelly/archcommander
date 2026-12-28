//! Ouverture des fichiers : réutilise les règles `[opener]` / `[open]` de yazi.

use i18n::tr;
use crate::util::{home, quote, quote_all};
use globset::{GlobBuilder, GlobMatcher};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use std::thread::JoinHandle;

#[derive(Clone, Debug, PartialEq)]
pub struct Opener {
    pub run: String,
    pub desc: String,
    pub block: bool,
}

/// Ce qui ouvre un fichier avec son programme habituel.
#[cfg(target_os = "macos")]
macro_rules! open { () => { "open" } }
#[cfg(not(target_os = "macos"))]
macro_rules! open { () => { "xdg-open" } }

/// Extraction faite par l'application. Celles de yazi (« extract », et les
/// scripts qui y renvoient par `ya pub`) ne marchent que si yazi tourne.
pub const EXTRACT: &str = "@extraire";

fn extract() -> Opener {
    Opener { run: EXTRACT.into(), desc: tr!("Extract here, into a folder").into(), block: false }
}

struct Rule {
    url: Option<GlobMatcher>,
    dir_only: bool,
    mime: Option<GlobMatcher>,
    uses: Vec<String>,
}

#[derive(Default)]
pub struct Openers {
    defs: HashMap<String, Vec<Opener>>,
    rules: Vec<Rule>,
}

fn glob(s: &str) -> Option<GlobMatcher> {
    Some(GlobBuilder::new(&s.to_lowercase()).literal_separator(false).build().ok()?.compile_matcher())
}

impl Openers {
    pub fn load() -> Self {
        let s = std::fs::read_to_string(home().join(".config/yazi/yazi.toml")).unwrap_or_default();
        Self::parse(&s)
    }

    fn parse(s: &str) -> Self {
        let mut o = Openers::default();
        let Ok(t) = s.parse::<toml::Table>() else { return o };
        for (name, v) in t.get("opener").and_then(|v| v.as_table()).into_iter().flatten() {
            let list = v.as_array().into_iter().flatten().filter_map(|e| {
                let run = e.get("run")?.as_str()?.to_string();
                Some(Opener {
                    desc: e.get("desc").and_then(|d| d.as_str()).unwrap_or(&run).to_string(),
                    block: e.get("block").and_then(|b| b.as_bool()).unwrap_or(false),
                    run,
                })
            });
            o.defs.insert(name.clone(), list.collect());
        }
        let open = t.get("open").and_then(|v| v.as_table());
        for key in ["prepend_rules", "rules", "append_rules"] {
            for r in open.and_then(|o| o.get(key)).and_then(|v| v.as_array()).into_iter().flatten() {
                let s = |k: &str| r.get(k).or_else(|| if k == "url" { r.get("name") } else { None }).and_then(|v| v.as_str());
                let uses = match r.get("use") {
                    Some(toml::Value::String(s)) => vec![s.clone()],
                    Some(toml::Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(Into::into)).collect(),
                    _ => continue,
                };
                let url = s("url");
                o.rules.push(Rule {
                    dir_only: url.is_some_and(|u| u.ends_with('/')),
                    url: url.map(|u| u.trim_end_matches('/')).and_then(glob),
                    mime: s("mime").and_then(glob),
                    uses,
                });
            }
        }
        o
    }

    pub fn named(&self, name: &str) -> Option<&Opener> {
        self.defs.get(name)?.first()
    }

    /// Programmes proposés pour ce fichier, le premier étant celui d'Entrée.
    pub fn for_path(&self, p: &Path) -> Vec<Opener> {
        let is_dir = p.is_dir();
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let mime = if is_dir { "inode/directory".into() } else { mime(p) };
        let xdg = Opener { run: concat!(open!(), " %s1").into(), desc: tr!("Default application").into(), block: false };
        let mut out: Vec<Opener> = vec![];
        let rule = self.rules.iter().find(|r| {
            (!r.dir_only || is_dir)
                && match (&r.url, &r.mime) {
                    (Some(u), _) => u.is_match(&name),
                    (_, Some(m)) => m.is_match(&mime),
                    _ => false,
                }
        });
        for u in rule.map(|r| r.uses.as_slice()).unwrap_or_default() {
            match self.defs.get(u) {
                _ if u == "extract" => out.push(extract()),
                Some(d) if d.iter().any(|o| o.run.contains("yazi-unzip") || o.run.contains("ya pub extract")) => out.push(extract()),
                Some(d) => out.extend(d.iter().cloned()),
                None if u == "open" => out.push(xdg.clone()),
                None if u == "play" => out.push(Opener { run: "mpv --force-window -- %s".into(), desc: "mpv".into(), block: false }),
                None => {}
            }
        }
        let mut seen = false;
        out.retain(|o| o.run != EXTRACT || !std::mem::replace(&mut seen, true));
        if !out.contains(&xdg) {
            out.push(xdg);
        }
        out
    }
}

/// Type MIME d'après l'extension, sinon coup d'œil au contenu.
fn mime(p: &Path) -> String {
    if let Some(m) = mime_guess::from_path(p).first_raw() {
        let (a, b) = m.split_once('/').unwrap_or((m, ""));
        return format!("{a}/{}", b.trim_start_matches("x-").trim_start_matches("vnd."));
    }
    let mut b = [0u8; 1024];
    match std::fs::File::open(p).and_then(|mut f| f.read(&mut b)) {
        Ok(0) => "inode/empty".into(),
        Ok(n) if !b[..n].contains(&0) => "text/plain".into(),
        _ => "application/octet-stream".into(),
    }
}

/// Remplace %s, %s1, %d1, %h comme yazi.
pub fn substitute(tpl: &str, files: &[PathBuf], hovered: Option<&Path>) -> OsString {
    let mut o: Vec<u8> = vec![];
    let mut s = tpl;
    while let Some(i) = s.find('%') {
        o.extend_from_slice(&s.as_bytes()[..i]);
        s = &s[i + 1..];
        let c = s.chars().next().unwrap_or(' ');
        let rest = s.get(c.len_utf8()..).unwrap_or("");
        let n: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let nth = n.parse::<usize>().ok().and_then(|k| files.get(k.wrapping_sub(1)));
        match c {
            's' if n.is_empty() => o.extend(quote_all(files).into_vec()),
            's' => o.extend(nth.map(|p| quote(p).into_vec()).unwrap_or_default()),
            'd' if !n.is_empty() => o.extend(nth.and_then(|p| p.parent()).map(|p| quote(p).into_vec()).unwrap_or_default()),
            'h' => o.extend(hovered.map(|p| quote(p).into_vec()).unwrap_or_default()),
            '%' => o.push(b'%'),
            _ => {
                o.push(b'%');
                continue;
            }
        }
        s = if matches!(c, 's' | 'd') { &rest[n.len()..] } else { rest };
    }
    o.extend_from_slice(s.as_bytes());
    OsString::from_vec(o)
}

fn detach(mut c: Command) -> Result<(), String> {
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY : setsid est sûre entre fork et exec ; le programme lancé survit
    // ainsi à la fermeture d'ArchCommander.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut ch = c.spawn().map_err(|e| tr!("{}: {}", c.get_program().to_string_lossy(), crate::ops::explain(&e)))?;
    std::thread::spawn(move || ch.wait());
    Ok(())
}

pub fn shell(cmd: &std::ffi::OsStr, cwd: &Path) -> Result<(), String> {
    let mut c = Command::new("bash");
    c.arg("-c").arg(cmd).current_dir(cwd);
    detach(c)
}

/// Lance une commande dans une fenêtre de terminal (vide = shell interactif).
pub fn in_terminal(term: &str, cmd: Option<&std::ffi::OsStr>, cwd: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return detach(crate::mac::terminal(term, cmd, cwd).map_err(|e| e.to_string())?);
    #[cfg(not(target_os = "macos"))]
    {
    let mut parts = term.split_whitespace();
    let mut c = Command::new(parts.next().unwrap_or("xdg-terminal-exec"));
    c.args(parts).current_dir(cwd);
    if term.starts_with("xdg-terminal-exec") {
        let mut a = OsString::from("--dir=");
        a.push(cwd);
        c.arg(a);
    }
    if let Some(cmd) = cmd {
        if !term.starts_with("xdg-terminal-exec") {
            c.arg("-e");
        }
        c.arg("bash").arg("-c").arg(cmd);
    }
    detach(c)
    }
}

pub fn run(o: &Opener, files: &[PathBuf], cwd: &Path, term: &str) -> Result<(), String> {
    let cmd = substitute(&o.run, files, files.first().map(|p| p.as_path()));
    if o.block { in_terminal(term, Some(&cmd), cwd) } else { shell(&cmd, cwd) }
}

/// Place des chemins dans le presse-papiers système (collables dans un autre
/// gestionnaire de fichiers).
pub fn clipboard_files(files: &[PathBuf]) {
    #[cfg(target_os = "macos")]
    let files = files.to_vec();
    #[cfg(not(target_os = "macos"))]
    let s = {
    let mut s = String::new();
    for f in files {
        s.push_str("file://");
        s.push_str(&crate::util::uri(f));
        s.push_str("\r\n");
    }
    s
    };
    // Dans l'ordre, et jamais lu avant d'être en place.
    let mut last = COPYING.lock().unwrap();
    let before = last.take();
    *last = Some(std::thread::spawn(move || {
        let _ = before.map(|t| t.join());
        #[cfg(target_os = "macos")]
        let ok = crate::mac::clipboard_set(&files);
        #[cfg(not(target_os = "macos"))]
        let ok = {
        let c = Command::new("wl-copy").args(["-t", "text/uri-list"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        c.is_ok_and(|mut c| {
            if let Some(mut i) = c.stdin.take() {
                let _ = std::io::Write::write_all(&mut i, s.as_bytes());
            }
            c.wait().is_ok_and(|s| s.success())
        })
        };
        SHARED.store(ok, Relaxed);
    }));
}

/// Copie en route vers le presse-papiers.
static COPYING: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
/// La dernière copie y est bien arrivée.
static SHARED: AtomicBool = AtomicBool::new(true);

/// Fichiers du presse-papiers. `None` : il n'est pas joignable.
pub fn clipboard_read_files() -> Option<Vec<PathBuf>> {
    let t = COPYING.lock().unwrap().take();
    let _ = t.map(|t| t.join());
    if !SHARED.load(Relaxed) {
        return None;
    }
    #[cfg(target_os = "macos")]
    return crate::mac::clipboard_get();
    #[cfg(not(target_os = "macos"))]
    {
    let o = Command::new("wl-paste").args(["-n", "-t", "text/uri-list"]).stderr(Stdio::null()).output().ok()?;
    Some(parse_uris(&String::from_utf8_lossy(&o.stdout)))
    }
}

/// Ce qu'il faut coller, et si c'est un déplacement. Notre propre copie ne vaut
/// que si le presse-papiers la contient encore.
pub fn to_paste(there: Option<Vec<PathBuf>>, ours: Option<(Vec<PathBuf>, bool)>) -> (Vec<PathBuf>, bool) {
    match (there, ours) {
        (Some(v), Some((o, mv))) if v == o => (v, mv),
        (Some(v), _) => (v, false),
        (None, o) => o.unwrap_or_default(),
    }
}

fn parse_uris(s: &str) -> Vec<PathBuf> {
    s.lines()
        .filter_map(|l| l.trim().strip_prefix("file://"))
        .map(|u| {
            PathBuf::from(OsString::from_vec(crate::util::percent(u.as_bytes())))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn que_coller() {
        let v = |s: &str| vec![PathBuf::from(s)];
        let cut = Some((v("/a"), true));
        assert_eq!(to_paste(Some(v("/a")), cut.clone()), (v("/a"), true));
        assert_eq!(to_paste(Some(v("/b")), cut.clone()), (v("/b"), false), "copié ailleurs depuis");
        assert_eq!(to_paste(Some(vec![]), cut.clone()), (vec![], false), "du texte copié depuis");
        assert_eq!(to_paste(None, cut), (v("/a"), true), "sans presse-papiers système");
        assert_eq!(to_paste(Some(v("/b")), None), (v("/b"), false));
    }

    #[test]
    fn regles_yazi() {
        let o = Openers::parse(
            r#"
[opener]
edit = [{ run = "tenet %s", desc = "Tenet" }, { run = "zed %s" }]
run = [{ run = "%s1; read _", desc = "Exécuter", block = true }]
zip = [{ run = "yazi-unzip %s", desc = "Extraire (yazi)" }]
[open]
prepend_rules = [
  { url = "*.{sh,rs}", use = ["edit", "run", "reveal"] },
  { url = "*/", use = "edit" },
  { mime = "application/zip", use = ["zip", "extract", "reveal"] },
  { mime = "image/*", use = ["open", "edit"] },
]"#,
        );
        let d = |p: &str| o.for_path(Path::new(p)).into_iter().map(|o| o.desc).collect::<Vec<_>>();
        assert_eq!(d("/x/A.RS"), ["Tenet", "zed %s", "Exécuter", "Application par défaut"]);
        assert_eq!(d("/x/a.png"), ["Application par défaut", "Tenet", "zed %s"]);
        assert_eq!(d("/tmp")[0], "Tenet");
        // L'extraction de yazi, qui n'existe que chez lui, devient la nôtre, une fois.
        assert_eq!(d("/x/a.zip"), ["Extraire ici, dans un dossier", "Application par défaut"]);
    }

    #[test]
    fn substitutions() {
        let f = [PathBuf::from("/a b/c"), PathBuf::from("/d'e")];
        assert_eq!(substitute("x %s1 %d1 100%% %s %z", &f, None), "x '/a b/c' '/a b' 100% '/a b/c' '/d'\\''e' %z");
        assert_eq!(parse_uris("file:///a%20b\r\n#x\nfile:///c"), [PathBuf::from("/a b"), "/c".into()]);
    }
}
