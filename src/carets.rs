//! Renommage à plusieurs curseurs : un curseur dans chaque nom sélectionné, et
//! chaque frappe s'applique à tous. Les touches sont celles d'un champ simple.

use i18n::tr;
use crate::rename::{Item, Row, settle};
use crate::util::split_ext;
use egui::{Event, Key, Modifiers};
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::PathBuf;
use std::time::Instant;
use unicode_normalization::char::is_combining_mark;

/// Un nom en cours de frappe. Positions en caractères.
#[derive(Clone, PartialEq, Debug)]
pub struct Name {
    pub text: String,
    pub at: usize,
    /// Autre bout de la sélection ; égal à `at` s'il n'y en a pas.
    pub from: usize,
}

pub struct Carets {
    pub items: Vec<Item>,
    pub names: Vec<Name>,
    pub rows: Vec<Row>,
    /// Nom affiché dans la liste → rang.
    by_name: FxHashMap<String, usize>,
    dirs: Vec<bool>,
    present: FxHashSet<PathBuf>,
    undo: Vec<Vec<Name>>,
    redo: Vec<Vec<Name>>,
    /// La dernière action était une frappe : la suivante s'annule avec elle.
    typing: bool,
    /// Dernier mouvement, pour le clignotement.
    pub moved: Instant,
    /// Glissement de souris commencé dans ce nom.
    pub drag: Option<usize>,
}

pub enum Out {
    Stay,
    Apply,
    Cancel,
    Copy(String),
    /// Passer à la fenêtre de renommage multiple.
    Window,
}

/// Compteurs d'un nom : `/1`, `/001`, `/100`, `/a`, et un `/` de plus pour finir
/// si un chiffre suit. « / » est le seul signe qu'aucun nom ne peut contenir :
/// rien d'autre ne peut être pris pour un compteur. Octets, et valeur au rang `i`.
pub fn counters(s: &str, i: usize) -> Vec<(std::ops::Range<usize>, String)> {
    let (mut v, mut at) = (vec![], 0);
    while let Some(k) = s[at..].find('/').map(|k| at + k) {
        at = k + 1;
        let t = &s[at..];
        let digits = t.bytes().take_while(u8::is_ascii_digit).count();
        let letters = t.chars().take_while(|c| c.is_alphanumeric()).count();
        let (n, val) = if (1..=18).contains(&digits) {
            // Autant de chiffres que tapés, ni plus ni moins.
            (digits, t[..digits].parse::<u64>().ok().map(|n| format!("{:0digits$}", n + i as u64)))
        } else if letters == 1 && t.as_bytes()[0].is_ascii_alphabetic() {
            (1, crate::rename::counter(&t[..1], i, i + 1))
        } else {
            continue;
        };
        let Some(val) = val else { continue };
        at += n;
        at += usize::from(s[at..].starts_with('/'));
        v.push((k..at, val));
    }
    v
}

fn numbered(s: &str, i: usize) -> String {
    let mut o = s.to_string();
    counters(s, i).into_iter().rev().for_each(|(r, v)| o.replace_range(r, &v));
    o
}

fn byte(s: &str, i: usize) -> usize {
    s.char_indices().nth(i).map_or(s.len(), |x| x.0)
}

impl Name {
    fn len(&self) -> usize {
        self.text.chars().count()
    }
    pub fn range(&self) -> (usize, usize) {
        (self.at.min(self.from), self.at.max(self.from))
    }
    pub fn stem(&self, is_dir: bool) -> usize {
        if is_dir {
            return self.len();
        }
        // « .tar.gz » est une seule extension.
        let h = split_ext(&self.text).0;
        h.strip_suffix(".tar").filter(|b| !b.is_empty() && h.len() < self.text.len()).unwrap_or(h).chars().count()
    }
    /// Position voisine, d'un caractère (avec ses accents séparés) ou d'un mot.
    fn step(&self, back: bool, word: bool) -> usize {
        let c: Vec<char> = self.text.chars().collect();
        let mut i = self.at;
        let mark = |i: usize| c.get(i).is_some_and(|&c| is_combining_mark(c));
        let alnum = |i: usize| c[i].is_alphanumeric() || is_combining_mark(c[i]);
        if back {
            i = i.saturating_sub(1);
            while i > 0 && mark(i) {
                i -= 1;
            }
            if word {
                while i > 0 && !alnum(i) {
                    i -= 1;
                }
                while i > 0 && alnum(i) && alnum(i - 1) {
                    i -= 1;
                }
            }
        } else {
            i = (i + 1).min(c.len());
            while mark(i) {
                i += 1;
            }
            if word {
                while i < c.len() && !alnum(i) {
                    i += 1;
                }
                while i < c.len() && alnum(i) {
                    i += 1;
                }
            }
        }
        i
    }
    fn put(&mut self, s: &str) {
        let (a, b) = self.range();
        self.text.replace_range(byte(&self.text, a)..byte(&self.text, b), s);
        self.at = a + s.chars().count();
        self.from = self.at;
    }
    fn picked(&self) -> &str {
        let (a, b) = self.range();
        &self.text[byte(&self.text, a)..byte(&self.text, b)]
    }
}

impl Carets {
    /// `shown` : noms tels qu'affichés dans la liste (chemins relatifs dans une
    /// liste de résultats), dans le même ordre que `items`.
    pub fn new(items: Vec<Item>, shown: Vec<String>, dirs: Vec<bool>, present: FxHashSet<PathBuf>) -> Self {
        // Curseur à la fin du nom, avant l'extension : écrire complète, sans
        // jamais donner d'emblée le même nom à tout le monde.
        let names = items.iter().zip(&dirs).map(|(i, &d)| {
            let mut n = Name { text: i.name.clone(), at: 0, from: 0 };
            n.at = n.stem(d);
            n.from = n.at;
            n
        });
        let mut c = Carets {
            names: names.collect(),
            by_name: shown.into_iter().enumerate().map(|(i, n)| (n, i)).collect(),
            items,
            rows: vec![],
            dirs,
            present,
            undo: vec![],
            redo: vec![],
            typing: false,
            moved: Instant::now(),
            drag: None,
        };
        c.check();
        c
    }

    pub fn row(&self, shown: &str) -> Option<usize> {
        self.by_name.get(shown).copied()
    }

    /// Même contrôle que la fenêtre de renommage multiple, mais un nom déjà
    /// pris est refusé au lieu d'être décalé dans le dos de l'utilisateur.
    fn check(&mut self) {
        self.rows = settle(&self.items, self.names.iter().enumerate().map(|(i, n)| numbered(&n.text, i)).collect(), &self.present, false);
        for r in &mut self.rows {
            if r.after.contains('/') {
                r.error = Some(tr!("counter: /1, /001, /a"));
            }
            if r.shifted {
                r.error = Some(tr!("already exists"));
            }
        }
    }

    pub fn errors(&self) -> usize {
        self.rows.iter().filter(|r| r.error.is_some()).count()
    }

    pub fn plan(&self) -> Vec<(PathBuf, PathBuf)> {
        self.items.iter().zip(&self.rows).filter(|(_, r)| r.changed && r.error.is_none()).map(|(i, r)| (i.path.clone(), i.dir.join(&r.after))).collect()
    }

    fn save(&mut self, typing: bool) {
        self.redo.clear();
        if !(typing && self.typing) {
            // Borne la mémoire quand des milliers de noms sont édités.
            let max = (200_000 / self.names.len().max(1)).clamp(10, 500);
            if self.undo.len() >= max {
                self.undo.remove(0);
            }
            self.undo.push(self.names.clone());
        }
        self.typing = typing;
    }

    fn insert(&mut self, s: &str, typing: bool) {
        self.save(typing);
        self.names.iter_mut().for_each(|n| n.put(s));
        self.check();
    }

    fn erase(&mut self, back: bool, word: bool) {
        self.save(false);
        for n in &mut self.names {
            if n.at == n.from {
                n.from = n.step(back, word);
            }
            n.put("");
        }
        self.check();
    }

    fn walk(&mut self, keep: bool, to: impl Fn(&Name, bool) -> usize) {
        self.typing = false;
        for (n, &d) in self.names.iter_mut().zip(&self.dirs) {
            n.at = to(n, d);
            if !keep {
                n.from = n.at;
            }
        }
    }

    fn pick(&mut self, f: impl Fn(&Name, bool) -> (usize, usize)) {
        self.typing = false;
        for (n, &d) in self.names.iter_mut().zip(&self.dirs) {
            (n.from, n.at) = f(n, d);
        }
    }

    /// Clic au caractère `i` du nom `k` : même endroit dans tous les noms,
    /// compté depuis le début, ou depuis l'extension si le clic y est.
    pub fn click(&mut self, k: usize, i: usize, keep: bool) {
        self.moved = Instant::now();
        let stem = self.names[k].stem(self.dirs[k]);
        self.walk(keep, |n, d| {
            let s = n.stem(d);
            if i >= stem { (s + i - stem).min(n.len()) } else { i.min(s) }
        });
    }

    fn swap(&mut self, back: bool) {
        let (a, b) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        if let Some(v) = a.pop() {
            b.push(std::mem::replace(&mut self.names, v));
            self.typing = false;
            self.check();
        }
    }

    pub fn event(&mut self, e: Event) -> Out {
        self.moved = Instant::now();
        match e {
            Event::Text(t) => {
                let t: String = t.chars().filter(|c| !c.is_control()).collect();
                if !t.is_empty() {
                    self.insert(&t, true);
                }
            }
            Event::Paste(t) => {
                // Autant de lignes que de noms : chacun reçoit la sienne.
                let lines: Vec<&str> = t.lines().map(|l| l.trim_end_matches('\r')).collect();
                if lines.len() == self.names.len() {
                    self.save(false);
                    self.names.iter_mut().zip(lines).for_each(|(n, l)| n.put(l));
                    self.check();
                } else if !t.is_empty() {
                    self.insert(&lines.join(" "), false);
                }
            }
            Event::Copy | Event::Cut => {
                let v: Vec<&str> = self.names.iter().map(Name::picked).collect();
                if v.iter().any(|s| !s.is_empty()) {
                    let s = v.join("\n");
                    if matches!(e, Event::Cut) {
                        self.insert("", false);
                    }
                    return Out::Copy(s);
                }
            }
            Event::Key { key, pressed: true, modifiers: m, .. } => return self.key(key, m),
            _ => {}
        }
        Out::Stay
    }

    fn key(&mut self, key: Key, m: Modifiers) -> Out {
        let (word, keep) = (m.ctrl, m.shift);
        match key {
            Key::Enter => return Out::Apply,
            Key::Escape => return Out::Cancel,
            Key::M if m.ctrl => return Out::Window,
            Key::Backspace => self.erase(true, word),
            Key::Delete => self.erase(false, word),
            // Une sélection se referme du côté de la flèche.
            Key::ArrowLeft => self.walk(keep, |n, _| if keep || word || n.at == n.from { n.step(true, word) } else { n.range().0 }),
            Key::ArrowRight => self.walk(keep, |n, _| if keep || word || n.at == n.from { n.step(false, word) } else { n.range().1 }),
            Key::Home => self.walk(keep, |_, _| 0),
            // Fin du nom, puis fin de l'extension.
            Key::End => self.walk(keep, |n, d| if n.at == n.stem(d) { n.len() } else { n.stem(d) }),
            Key::A if m.ctrl => self.pick(|n, _| (0, n.len())),
            // F2 : le nom seul, puis tout, puis plus rien.
            Key::F2 => {
                let r: Vec<_> = self.names.iter().zip(&self.dirs).map(|(n, &d)| (n.range(), n.stem(d), n.len())).collect();
                if r.iter().all(|&(r, _, l)| r == (0, l)) {
                    self.pick(|n, d| (n.stem(d), n.stem(d)));
                } else if r.iter().all(|&(r, s, _)| r == (0, s)) {
                    self.pick(|n, _| (0, n.len()));
                } else {
                    self.pick(|n, d| (0, n.stem(d)));
                }
            }
            Key::Z if m.ctrl => self.swap(!m.shift),
            Key::Y if m.ctrl => self.swap(false),
            _ => {}
        }
        Out::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(v: &[&str], other: &[&str]) -> Carets {
        let items = v.iter().map(|n| Item::new(format!("/d/{n}").into(), 0, false)).collect();
        let present = v.iter().chain(other).map(|n| format!("/d/{n}").into()).collect();
        Carets::new(items, v.iter().map(|s| s.to_string()).collect(), vec![false; v.len()], present)
    }
    fn texts(c: &Carets) -> Vec<&str> {
        c.names.iter().map(|n| n.text.as_str()).collect()
    }
    fn k(c: &mut Carets, key: Key, m: Modifiers) {
        c.key(key, m);
    }
    fn ty(c: &mut Carets, s: &str) {
        s.chars().for_each(|x| drop(c.event(Event::Text(x.into()))));
    }
    const NO: Modifiers = Modifiers::NONE;
    const CTRL: Modifiers = Modifiers::CTRL;

    #[test]
    fn frappe_partout() {
        assert_eq!(set(&["a.tar.gz", "b.tar", ".tar.gz"], &[]).names.iter().map(|n| n.at).collect::<Vec<_>>(), [1, 1, 4]);
        let mut c = set(&["été.jpg", "b.tar", "sans"], &[]);
        ty(&mut c, "_ok");
        assert_eq!(texts(&c), ["été_ok.jpg", "b_ok.tar", "sans_ok"]);
        k(&mut c, Key::Home, NO);
        ty(&mut c, "à ");
        assert_eq!(texts(&c), ["à été_ok.jpg", "à b_ok.tar", "à sans_ok"]);
        assert_eq!((c.errors(), c.plan().len()), (0, 3));
        assert_eq!(c.plan()[1].1, PathBuf::from("/d/à b_ok.tar"));
        // Une suite de lettres s'annule d'un coup.
        k(&mut c, Key::Z, CTRL);
        assert_eq!(texts(&c), ["été_ok.jpg", "b_ok.tar", "sans_ok"]);
        k(&mut c, Key::Z, CTRL);
        assert_eq!(texts(&c), ["été.jpg", "b.tar", "sans"]);
        assert!(c.plan().is_empty());
        k(&mut c, Key::Y, CTRL);
        assert_eq!(texts(&c)[2], "sans_ok");
    }

    #[test]
    fn effacer_et_bouger() {
        let mut c = set(&["photo 01.jpg", "a 2.jpg"], &[]);
        k(&mut c, Key::Backspace, NO);
        assert_eq!(texts(&c), ["photo 0.jpg", "a .jpg"]);
        k(&mut c, Key::Backspace, CTRL);
        assert_eq!(texts(&c), ["photo .jpg", ".jpg"]);
        // Au début du nom, effacer ne fait rien et ne déborde pas.
        k(&mut c, Key::Home, NO);
        k(&mut c, Key::Backspace, NO);
        k(&mut c, Key::ArrowLeft, NO);
        assert_eq!(texts(&c), ["photo .jpg", ".jpg"]);
        // Accent séparé : un seul caractère à l'œil.
        let mut c = set(&["e\u{301}", "xy"], &[]);
        k(&mut c, Key::Backspace, NO);
        assert_eq!(texts(&c), ["", "x"]);
        assert_eq!(c.errors(), 1);
    }

    #[test]
    fn conflits() {
        let mut c = set(&["a.txt", "b.txt"], &["z.txt"]);
        k(&mut c, Key::F2, NO);
        ty(&mut c, "z");
        assert_eq!(texts(&c), ["z.txt", "z.txt"]);
        assert_eq!(c.errors(), 2);
        ty(&mut c, "/");
        assert_eq!(c.errors(), 2);
    }

    #[test]
    fn compteur_dans_les_noms() {
        let after = |t: &str| {
            let mut c = set(&["x.jpg", "y.jpg", "z.jpg"], &[]);
            k(&mut c, Key::F2, NO);
            ty(&mut c, t);
            assert_eq!(texts(&c)[0], format!("{t}.jpg"));
            c.rows.iter().map(|r| r.error.map_or_else(|| r.after.trim_end_matches(".jpg").to_string(), |_| "!".into())).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(after("/1"), "1 2 3");
        assert_eq!(after("p-/001"), "p-001 p-002 p-003");
        assert_eq!(after("/99_/A"), "99_A 100_B 101_C");
        assert_eq!(after("/9/2024"), "92024 102024 112024");
        assert_eq!(after("/a/bis"), "abis bbis cbis");
        assert_eq!(after(":1/1"), ":11 :12 :13");
        for bad in ["/", "a/", "/1//", "/ab", "/é", "/1234567890123456789"] {
            assert_eq!(after(bad), "! ! !", "{bad}");
        }
        let mut c = set(&["x.jpg", "y.jpg"], &["y1.jpg"]);
        ty(&mut c, "/0");
        assert_eq!((c.errors(), c.rows[1].error), (1, Some("existe déjà")));
    }

    #[test]
    fn coller_et_cliquer() {
        let mut c = set(&["a.txt", "bcd.txt"], &[]);
        k(&mut c, Key::F2, NO);
        assert!(matches!(c.event(Event::Copy), Out::Copy(s) if s == "a\nbcd"));
        c.event(Event::Paste("un\ndeux\n".into()));
        assert_eq!(texts(&c), ["un.txt", "deux.txt"]);
        c.event(Event::Paste("+".into()));
        assert_eq!(texts(&c), ["un+.txt", "deux+.txt"]);
        // Dans l'extension, on compte depuis elle ; sinon depuis le début.
        c.click(0, 4, false);
        assert_eq!((c.names[0].at, c.names[1].at), (4, 6));
        c.click(1, 5, false);
        assert_eq!((c.names[0].at, c.names[1].at), (3, 5));
        c.click(1, 1, true);
        assert_eq!((c.names[1].range(), c.names[0].range()), ((1, 5), (1, 3)));
    }
}
