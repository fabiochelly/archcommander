//! Réglages (settings.json, écrit par l'éditeur intégré ou à la main) et état (state.toml, écrit
//! par le programme : onglets, favoris, emplacements…).

use i18n::{tr, tr_noop};
use crate::listing::Sort;
use crate::util::home;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn xdg(var: &str, def: &str) -> PathBuf {
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(def)).join("archcommander")
}
pub fn settings_file() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("settings.json")
}
/// Les traductions ajoutées ou corrigées, au format gettext.
pub fn lang_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("lang")
}
pub fn state_file() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join("state.toml")
}
pub fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache")
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Config {
    /// Un fichier de `lang/`, ou du dossier `lang` à côté de settings.json.
    pub langue: String,
    pub editeur: String,
    pub editeur_terminal: String,
    pub terminal: String,
    pub comparer: String,
    pub police: String,
    pub police_mono: String,
    pub taille_police: f32,
    pub hauteur_ligne: f32,
    pub defilement: f32,
    pub taille_terminal: f32,
    pub opacite_terminal: f32,
    pub historique_terminal: usize,
    pub lecture_claude: f32,
    pub notifications: bool,
    pub survol_actif: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            langue: "en".into(),
            editeur: String::new(),
            editeur_terminal: String::new(),
            terminal: "xdg-terminal-exec".into(),
            comparer: String::new(),
            police: String::new(),
            police_mono: String::new(),
            taille_police: 13.5,
            hauteur_ligne: 32.0,
            defilement: 1.0,
            taille_terminal: 12.0,
            opacite_terminal: 0.75,
            historique_terminal: 10_000,
            lecture_claude: 2.0,
            notifications: true,
            survol_actif: true,
        }
    }
}

/// Le contenu de settings.json : seulement ce qui diffère des valeurs par
/// défaut, et les clés inconnues, gardées telles quelles.
pub type Doc = serde_json::Map<String, Value>;

pub enum Kind {
    /// Bornes, pas, unité.
    Number(f64, f64, f64, &'static str),
    /// Texte montré quand le champ est vide.
    Text(&'static str),
    /// Fichier de police.
    Font(&'static str),
    Switch,
    /// Une des langues de l'interface.
    Language,
}

/// Un réglage, tel que l'éditeur le montre.
pub struct Key {
    pub key: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub doc: &'static str,
    pub kind: Kind,
}

const fn key(group: &'static str, key: &'static str, label: &'static str, doc: &'static str, kind: Kind) -> Key {
    Key { key, group, label, doc, kind }
}

use Kind::{Font, Language, Number, Switch, Text};
/// Tous les réglages. Un test vérifie qu'il n'en manque aucun.
pub const KEYS: &[Key] = &[
    key(tr_noop!("Appearance"), "langue", tr_noop!("Language"), tr_noop!("Other languages: .po files in ~/.config/archcommander/lang."), Language),
    key(tr_noop!("Appearance"), "taille_police", tr_noop!("Text size"), tr_noop!("Lists, menus and dialogs."), Number(9.0, 24.0, 0.5, "pt")),
    key(tr_noop!("Appearance"), "hauteur_ligne", tr_noop!("Row height"), tr_noop!("In file lists."), Number(18.0, 60.0, 1.0, "px")),
    key(tr_noop!("Appearance"), "police", tr_noop!("Interface font"), tr_noop!(".ttf or .otf file."), Font("Inter")),
    key(tr_noop!("Appearance"), "police_mono", tr_noop!("Monospace font"), tr_noop!("Terminals and code. .ttf or .otf file."), Font("JetBrains Mono")),
    key(tr_noop!("Navigation"), "defilement", tr_noop!("Scrolling speed"), tr_noop!("Wheel and trackpad. 2: twice as fast."), Number(0.25, 5.0, 0.25, "×")),
    key(tr_noop!("Navigation"), "survol_actif", tr_noop!("The hovered panel takes focus"), tr_noop!("No click needed: typing goes where the mouse is."), Switch),
    key(tr_noop!("Navigation"), "notifications", tr_noop!("Desktop notifications"), tr_noop!("Long task finished, failed or waiting for an answer, when the window is not active."), Switch),
    key(tr_noop!("Terminal"), "taille_terminal", tr_noop!("Text size"), tr_noop!("12 matches “size=9” in foot."), Number(6.0, 32.0, 0.5, "pt")),
    key(tr_noop!("Terminal"), "opacite_terminal", tr_noop!("Background opacity"), tr_noop!("1: opaque. Below that, it is see-through."), Number(0.0, 1.0, 0.05, "")),
    key(tr_noop!("Terminal"), "historique_terminal", tr_noop!("History"), tr_noop!("Lines kept. Applies to terminals opened afterwards."), Number(0.0, 100_000.0, 1000.0, tr_noop!("lines"))),
    key(tr_noop!("Terminal"), "lecture_claude", tr_noop!("Claude: answer read after"), tr_noop!("Time on screen before the green icon turns orange again."), Number(0.0, 30.0, 0.5, "s")),
    key(tr_noop!("Programs"), "editeur", tr_noop!("Editor (F4)"), tr_noop!("%s: the chosen files."), Text(tr_noop!("the system's"))),
    key(tr_noop!("Programs"), "editeur_terminal", tr_noop!("Terminal editor (Shift+F4)"), tr_noop!("%s: the chosen files."), Text("$VISUAL, $EDITOR")),
    key(tr_noop!("Programs"), "comparer", tr_noop!("Compare (=)"), tr_noop!("%s: the two files."), Text(tr_noop!("built-in comparison"))),
    key(tr_noop!("Programs"), "terminal", tr_noop!("External terminal"), tr_noop!("To open a terminal in its own window."), Text("xdg-terminal-exec")),
];

impl Key {
    pub fn default(&self) -> Value {
        serde_json::to_value(Config::default()).ok().and_then(|v| v.get(self.key).cloned()).unwrap_or_default()
    }

    /// La valeur, ramenée dans ses bornes. `None` : elle n'est pas du bon type.
    pub fn check(&self, v: &Value) -> Option<Value> {
        match self.kind {
            Number(min, max, step, _) => Some(self.number(v.as_f64()?.clamp(min, max), step)),
            Switch => v.is_boolean().then(|| v.clone()),
            Text(_) | Font(_) | Language => v.as_str().map(|s| s.trim().into()),
        }
    }

    fn number(&self, x: f64, step: f64) -> Value {
        // Une valeur entière s'écrit sans virgule ; les autres, à 2 décimales.
        let x = if step >= 1000.0 { x.round() } else { (x * 100.0).round() / 100.0 };
        if x.fract() == 0.0 { (x as u64).into() } else { x.into() }
    }

    /// Écrit la valeur ; `None`, vide ou celle par défaut : retire la clé.
    pub fn set(&self, d: &mut Doc, v: Option<Value>) {
        match v.and_then(|v| self.check(&v)).filter(|v| v.as_str() != Some("") && !self.is_default(v)) {
            Some(v) => d.insert(self.key.into(), v),
            None => d.remove(self.key),
        };
    }

    fn is_default(&self, v: &Value) -> bool {
        let d = self.default();
        *v == d || v.as_f64().is_some_and(|x| Some(x) == d.as_f64())
    }
}

/// Lit settings.json ; absent : vide, ou repris de l'ancien config.toml.
pub fn read() -> Result<Doc, String> {
    let f = settings_file();
    match std::fs::read_to_string(&f) {
        Ok(s) if s.trim().is_empty() => Ok(Doc::new()),
        Ok(s) => serde_json::from_str(&s).map_err(|e| tr!("settings.json unreadable, line {}: {e}", e.line())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let old = std::fs::read_to_string(f.with_file_name("config.toml")).ok().and_then(|s| toml::from_str::<Doc>(&s).ok());
            if let Some(d) = &old {
                let _ = write(d);
            }
            Ok(old.unwrap_or_default())
        }
        Err(e) => Err(tr!("settings.json: {e}")),
    }
}

pub fn write(d: &Doc) -> std::io::Result<()> {
    // Un lien symbolique (dotfiles) reste un lien.
    let f = settings_file();
    let f = std::fs::canonicalize(&f).unwrap_or(f);
    std::fs::create_dir_all(f.parent().unwrap_or(Path::new("/")))?;
    let t = f.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&t, serde_json::to_string_pretty(d)? + "\n")?;
    std::fs::rename(&t, &f)
}

impl Config {
    pub fn load() -> (Self, Doc, Option<String>) {
        match read() {
            Ok(d) => {
                let (c, warn) = Self::from_doc(&d);
                (c, d, warn)
            }
            Err(e) => (Self::default(), Doc::new(), Some(e)),
        }
    }

    /// Une valeur du mauvais type garde celle par défaut, sans gêner les autres.
    pub fn from_doc(d: &Doc) -> (Self, Option<String>) {
        let mut all = serde_json::to_value(Config::default()).unwrap_or_default();
        let mut bad = vec![];
        for k in KEYS {
            match d.get(k.key).map(|v| k.check(v)) {
                Some(Some(v)) if v != "" => all[k.key] = v,
                Some(None) => bad.push(k.key),
                _ => {}
            }
        }
        let warn = (!bad.is_empty()).then(|| tr!("settings.json, value ignored: {}", bad.join(", ")));
        (serde_json::from_value(all).unwrap_or_default(), warn)
    }
}

/// Un terminal d'un groupe.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct TermState {
    pub id: String,
    pub dir: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct TabState {
    pub dir: PathBuf,
    pub sort: Sort,
    pub rev: bool,
    /// Session de terminal tenue par le gardien.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Groupe : son nom, et tous ses terminaux ; `term` est celui affiché.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terms: Vec<TermState>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct SideState {
    pub active: usize,
    pub tabs: Vec<TabState>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Bookmark {
    pub key: String,
    pub name: String,
    pub path: PathBuf,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct State {
    pub focus: usize,
    pub split: f32,
    pub hidden: bool,
    pub bars: bool,
    /// Niveau de compression choisi la dernière fois.
    pub level: u8,
    /// Dernières commandes choisies dans la palette.
    pub recent: Vec<String>,
    /// Barre d'outils : commandes épinglées, dans l'ordre, et « - » pour un trait.
    pub pins: Vec<String>,
    /// Les mêmes, en petit, au pied de chaque panneau.
    pub feet: [Vec<String>; 2],
    /// Et entre les panneaux, de haut en bas.
    pub middle: Vec<String>,
    pub toolbar: bool,
    /// Derniers modèles de nom du renommage multiple.
    pub renames: Vec<String>,
    pub size: [f32; 2],
    /// Échelle de l'écran, pour préparer les icônes avant la fenêtre.
    pub scale: f32,
    pub slots: BTreeMap<String, PathBuf>,
    pub sides: Vec<SideState>,
    pub bookmarks: Vec<Bookmark>,
}

impl Default for State {
    fn default() -> Self {
        State {
            focus: 0,
            split: 0.5,
            hidden: false,
            bars: true,
            level: 2,
            recent: vec![],
            pins: vec![],
            feet: Default::default(),
            middle: vec![],
            toolbar: true,
            renames: vec![],
            size: [1280.0, 800.0],
            scale: 1.0,
            slots: Default::default(),
            sides: vec![],
            bookmarks: vec![],
        }
    }
}

impl State {
    pub fn load() -> Self {
        match std::fs::read_to_string(state_file()) {
            Ok(s) => toml::from_str(&s).unwrap_or_else(|_| {
                // Illisible : on le met de côté plutôt que de l'écraser.
                let _ = std::fs::rename(state_file(), state_file().with_extension("toml.illisible"));
                State::first_run()
            }),
            Err(_) => State::first_run(),
        }
    }

    /// Premier lancement : reprend favoris et emplacements de yazi.
    fn first_run() -> Self {
        let read = |p: &str| std::fs::read_to_string(home().join(p)).unwrap_or_default();
        State {
            bookmarks: parse_yamb(&read(".config/yazi/bookmark")),
            slots: read(".local/state/yazi/emplacements")
                .lines()
                .filter_map(|l| l.split_once('\t'))
                .map(|(n, p)| (n.into(), p.into()))
                .collect(),
            ..Default::default()
        }
    }

    pub fn save(&self) {
        if let Ok(s) = toml::to_string(self) {
            write_atomic(&state_file(), &s);
        }
    }
}

/// Écrit à côté puis remplace, pour ne jamais laisser un fichier tronqué.
pub fn write_atomic(f: &std::path::Path, s: &str) {
    let _ = std::fs::create_dir_all(f.parent().unwrap());
    let t = f.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&t, s).is_ok() {
        let _ = std::fs::rename(&t, f);
    }
}

/// Touche libre pour un favori : une lettre de son nom si possible, sinon la
/// première disponible ; vide s'il n'en reste aucune.
pub fn free_key(name: &str, used: &[Bookmark]) -> String {
    let own = name.chars().map(crate::util::fold).filter(char::is_ascii_alphanumeric);
    let caps = own.clone().map(|c| c.to_ascii_uppercase());
    own.chain(caps).chain('a'..='z').chain('A'..='Z').chain('0'..='9').map(String::from).find(|k| used.iter().all(|b| b.key != *k)).unwrap_or_default()
}

fn parse_yamb(s: &str) -> Vec<Bookmark> {
    let mut v: Vec<Bookmark> = s
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (name, path, key) = (f.next()?, f.next()?, f.next()?);
            let p = if path == "/" { path } else { path.trim_end_matches('/') };
            (key.chars().count() == 1).then(|| Bookmark { key: key.into(), name: name.into(), path: p.into() })
        })
        .collect();
    v.sort_by_key(|b| b.name.to_lowercase());
    v
}

/// Premier fichier existant.
pub fn first_existing<'a>(ps: impl IntoIterator<Item = &'a str>) -> Option<PathBuf> {
    ps.into_iter().map(PathBuf::from).find(|p| p.is_file())
}

pub fn ensure_config() -> std::io::Result<PathBuf> {
    let f = settings_file();
    if !f.exists() {
        write(&Doc::new())?;
    }
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touche_libre() {
        let b = |k: &str| Bookmark { key: k.into(), name: String::new(), path: "/".into() };
        assert_eq!(free_key("Été", &[]), "e");
        assert_eq!(free_key("Été", &[b("e"), b("t")]), "E");
        assert_eq!(free_key("…", &[b("a")]), "b");
        let all: Vec<_> = ('a'..='z').chain('A'..='Z').chain('0'..='9').map(|c| b(&c.to_string())).collect();
        assert_eq!(free_key("a", &all), "");
    }

    #[test]
    fn reglages() {
        // Chaque réglage est dans l'éditeur, et l'inverse.
        let all = serde_json::to_value(Config::default()).unwrap();
        let mut a: Vec<_> = all.as_object().unwrap().keys().map(String::as_str).collect();
        let mut b: Vec<_> = KEYS.iter().map(|k| k.key).collect();
        (a.sort(), b.sort());
        assert_eq!(a, b);
        for k in KEYS {
            assert_eq!(k.check(&k.default()).and_then(|v| v.as_f64()), k.default().as_f64(), "{}", k.key);
        }
        let doc = |s: &str| serde_json::from_str::<Doc>(s).unwrap();
        let d = doc(r#"{"taille_police": 15, "hauteur_ligne": 9999, "historique_terminal": 500.0, "defilement": "vite", "terminal": "", "autre": [1]}"#);
        let (c, warn) = Config::from_doc(&d);
        assert_eq!((c.taille_police, c.hauteur_ligne, c.historique_terminal, c.defilement), (15.0, 60.0, 500, 1.0));
        assert_eq!(c.terminal, "xdg-terminal-exec");
        assert!(warn.unwrap().ends_with(": defilement"));
        // Remis à sa valeur par défaut, un réglage quitte le fichier ; le reste demeure.
        let get = |n: &str| KEYS.iter().find(|k| k.key == n).unwrap();
        let mut d = d;
        get("taille_police").set(&mut d, Some(13.5.into()));
        get("opacite_terminal").set(&mut d, Some(0.55000001.into()));
        assert!(!d.contains_key("taille_police") && d.contains_key("autre"));
        assert_eq!(d["opacite_terminal"], 0.55);
    }

    #[test]
    fn etat_et_yamb() {
        let b = parse_yamb("Home\t/home/x/\th\nracine\t/\t/\ncassé\n");
        assert_eq!(b[0], Bookmark { key: "h".into(), name: "Home".into(), path: "/home/x".into() });
        assert_eq!(b[1].path, PathBuf::from("/"));
        let mut s = State { bookmarks: b, ..Default::default() };
        s.slots.insert("1".into(), "/tmp".into());
        s.sides = vec![SideState { active: 0, tabs: vec![TabState { dir: "/".into(), sort: Sort::Size, rev: true, term: None, name: None, group: Some("g".into()), terms: vec![TermState { id: "a".into(), dir: "/".into(), name: None }] }] }];
        let t = toml::to_string(&s).unwrap();
        let r: State = toml::from_str(&t).unwrap();
        assert_eq!((r.bookmarks, r.sides[0].tabs[0].sort), (s.bookmarks, Sort::Size));
    }
}
