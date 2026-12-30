//! Classeurs Excel (.xlsx) : leurs cellules, en tableau.
//!
//! Le fichier est lu au fil de l'eau, hors du fil de l'interface : les premières
//! lignes s'affichent sans attendre la fin. Une cellule tient en 16 octets, et
//! nombres et dates ne sont mis en forme qu'une fois à l'écran.

use crate::panel::{elide, figures};
use crate::theme::{alpha, mix, Theme};
use crate::util::thousands;
use crate::xml::{attr, attrs, decode, int, links, part, string, unzip, yes, Xml, Zip};
use egui::{pos2, vec2, Align2, FontId, Rect, Sense, Stroke, Ui};
use i18n::{tr, trn};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

/// Lu et décodé d'un coup : assez petit pour que le début arrive aussitôt.
const BLOCK: usize = 256 << 10;
/// Cellules gardées par feuille (160 Mo), et octets de textes partagés.
const CELLS: usize = 10_000_000;
const TEXTS: usize = 512 << 20;
/// Lignes mesurées pour donner leur largeur aux colonnes.
const SAMPLE: usize = 300;

pub fn is_book(ext: &str) -> bool {
    ["xlsx", "xlsm", "xltx", "xltm"].contains(&ext)
}

/// Fin du dernier élément `name` complet.
fn cut(b: &[u8], name: &[u8]) -> Option<usize> {
    let mut end = b.len();
    while let Some(i) = memchr::memmem::rfind(&b[..end], name) {
        let to = i + name.len();
        let open = memchr::memrchr(b'<', &b[..i]);
        if b.get(to) == Some(&b'>') && open.is_some_and(|o| b[o + 1] == b'/' && (o + 2 == i || b[i - 1] == b':' && i - o < 40)) {
            return Some(to + 1);
        }
        end = i;
    }
    None
}

// ---------------------------------------------------------- mise en forme

/// Une des parties d'un format de nombre : « #,##0.00 € ».
#[derive(Clone, Debug, Default, PartialEq)]
struct Part {
    general: bool,
    /// Jour, mois ou année ; le jour y est ; heures ; secondes ; durée au-delà de 24 h.
    date: bool,
    day: bool,
    time: bool,
    secs: bool,
    long: bool,
    digits: bool,
    /// Un « 0 » dans le format : zéro s'écrit ; sinon sa place reste vide.
    zero: bool,
    /// Décimales au moins, et au plus.
    dec: (usize, usize),
    group: bool,
    percent: bool,
    sci: bool,
    /// Milliers retirés : « 0, ».
    scale: i32,
    red: bool,
    pre: String,
    post: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Style {
    /// Positifs, négatifs, zéro.
    parts: Vec<Part>,
    bold: bool,
    align: Option<Side>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Left,
    Center,
    Right,
}

fn format_parts(code: &str) -> Vec<Part> {
    let mut v = vec![Part::default()];
    let mut it = code.chars().peekable();
    // Virgules vues depuis le dernier chiffre : elles séparent, ou divisent.
    let (mut commas, mut point) = (0, false);
    let mut fraction = false;
    while let Some(c) = it.next() {
        let p = v.last_mut().unwrap();
        let mut lit = String::new();
        match c {
            ';' => {
                p.scale = commas;
                (commas, point) = (0, false);
                v.push(Part::default());
                continue;
            }
            '"' => lit.extend(it.by_ref().take_while(|c| *c != '"')),
            '\\' => lit.extend(it.next()),
            '_' => {
                it.next();
                lit.push(' ');
            }
            '*' => {
                it.next();
            }
            '[' => {
                let s: String = it.by_ref().take_while(|c| *c != ']').collect();
                let l = s.to_ascii_lowercase();
                if let Some(m) = s.strip_prefix('$') {
                    lit.push_str(m.split('-').next().unwrap_or(""));
                } else if l == "red" {
                    p.red = true;
                } else if !l.is_empty() && l.chars().all(|c| matches!(c, 'h' | 'm' | 's')) {
                    (p.time, p.long) = (true, true);
                    p.secs |= l.starts_with('s');
                }
            }
            '0' | '#' | '?' => {
                if commas > 0 {
                    (p.group, commas) = (true, 0);
                }
                p.digits = true;
                p.zero |= c == '0';
                if point {
                    p.dec.1 += 1;
                    if c == '0' {
                        p.dec.0 = p.dec.1;
                    }
                }
            }
            '.' if p.time => {}
            '.' => point = true,
            ',' if p.digits => commas += 1,
            '%' => {
                p.percent = true;
                lit.push('%');
            }
            'E' | 'e' if p.digits && matches!(it.peek(), Some('+' | '-')) => {
                p.sci = true;
                while it.next_if(|c| matches!(c, '+' | '-' | '0' | '#')).is_some() {}
            }
            'G' | 'g' if it.clone().take(6).collect::<String>().eq_ignore_ascii_case("eneral") => {
                it.nth(5);
                p.general = true;
            }
            'A' | 'a' if matches!(it.peek(), Some('M' | 'm' | '/')) => while it.next_if(|c| matches!(c, 'M' | 'm' | '/' | 'P' | 'p')).is_some() {},
            'y' | 'Y' => p.date = true,
            'd' | 'D' => (p.date, p.day) = (true, true),
            'h' | 'H' => p.time = true,
            's' | 'S' => (p.time, p.secs) = (true, true),
            'm' | 'M' => {
                while it.next_if_eq(&c).is_some() {}
                // Des minutes si l'heure précède ou si les secondes suivent.
                let next = it.clone().find(|c| c.is_ascii_alphabetic() || *c == ';');
                if p.time && !p.date || p.time && !p.post.is_empty() || matches!(next, Some('s' | 'S')) { p.time = true } else { p.date = true }
            }
            '@' => p.general = true,
            '/' if p.digits => fraction = true,
            c => lit.push(c),
        }
        if !lit.is_empty() {
            if p.digits || p.general || p.time { p.post.push_str(&lit) } else { p.pre.push_str(&lit) }
        }
    }
    v.last_mut().unwrap().scale = commas;
    if fraction {
        v.iter_mut().filter(|p| p.digits).for_each(|p| *p = Part { general: true, ..Default::default() });
    }
    v
}

/// Formats que le fichier désigne par leur seul numéro.
fn known_format(id: usize) -> &'static str {
    match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 | 6 | 41 | 42 | 37 | 38 => "#,##0",
        7 | 8 | 39 | 40 | 43 | 44 => "#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 | 48 => "0.00E+00",
        14 | 15 => "d/m/yyyy",
        16 => "d/m/yy",
        17 => "m/yy",
        18 | 20 => "h:mm",
        19 | 21 => "h:mm:ss",
        22 => "d/m/yyyy h:mm",
        27..=31 | 36 | 50..=54 | 57 | 58 => "yyyy/m/d",
        45 | 47 => "mm:ss",
        46 => "[h]:mm:ss",
        _ => "General",
    }
}

fn point() -> String {
    i18n::decimal(".".into())
}

/// Chiffres d'un nombre positif, avec ses séparateurs.
fn digits(v: f64, dec: (usize, usize), group: bool) -> String {
    let s = format!("{v:.*}", dec.1.min(20));
    let (a, mut b) = s.split_once('.').unwrap_or((&s, ""));
    while b.len() > dec.0 && b.ends_with('0') {
        b = &b[..b.len() - 1];
    }
    let mut o = String::with_capacity(s.len() + 8);
    if group {
        let sep = i18n::thousands();
        for (i, c) in a.chars().enumerate() {
            if i > 0 && (a.len() - i) % 3 == 0 {
                o.push_str(sep);
            }
            o.push(c);
        }
    } else {
        o.push_str(a);
    }
    if !b.is_empty() {
        o.push_str(&point());
        o.push_str(b);
    }
    o
}

fn sci(v: f64, dec: (usize, usize)) -> String {
    let s = format!("{v:.*e}", dec.1);
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    let e: i32 = e.parse().unwrap_or(0);
    let m = if m.contains('.') && dec.0 == 0 { m.trim_end_matches('0').trim_end_matches('.') } else { m };
    format!("{}E{}{:02}", i18n::decimal(m.into()), if e < 0 { '-' } else { '+' }, e.abs())
}

/// Sans format : ce qu'il faut de chiffres, sans les restes du calcul binaire.
fn plain(v: f64) -> String {
    let a = v.abs();
    if a != 0.0 && !(1e-6..1e15).contains(&a) {
        return sci(v, (0, 8));
    }
    if v.fract() == 0.0 {
        // « + 0.0 » : zéro n'a pas de signe.
        return format!("{:.0}", v + 0.0);
    }
    let whole = if a < 1.0 { 1 } else { a.log10() as usize + 1 };
    let s = digits(a, (0, 12usize.saturating_sub(whole).max(2)), false);
    if v < 0.0 && s != "0" { format!("-{s}") } else { s }
}

/// Date d'un numéro de jour : année, mois, jour.
fn civil(serial: i64, y1904: bool) -> (i64, i64, i64) {
    // Excel compte un 29 février 1900 qui n'a pas existé.
    let days = if y1904 { serial - 24107 } else { serial - 25569 + (serial < 60) as i64 };
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, doy - (153 * mp + 2) / 5 + 1)
}

impl Part {
    fn when(&self, v: f64, y1904: bool) -> String {
        let secs = (v * 86400.0).round() as i64;
        let (day, t) = (secs.div_euclid(86400), secs.rem_euclid(86400));
        let mut o = String::new();
        if self.date {
            let (y, mo, d) = civil(day, y1904);
            let (y, mo, d) = (format!("{y:04}"), format!("{mo:02}"), format!("{d:02}"));
            o = if self.day { tr!("{y}-{mo}-{d}", y = y, mo = mo, d = d) } else { format!("{y}-{mo}") };
        }
        if self.time {
            if !o.is_empty() {
                o.push(' ');
            }
            let h = if self.long { secs / 3600 } else { t / 3600 };
            o += &format!("{h:02}:{:02}", t / 60 % 60);
            if self.secs {
                o += &format!(":{:02}", t % 60);
            }
        }
        o
    }

    fn show(&self, v: f64, sign: bool, y1904: bool) -> String {
        if (self.date || self.time) && (0.0..2_958_466.0).contains(&v) {
            return self.when(v, y1904);
        }
        if !self.digits && !self.general && !self.date && !self.time {
            return self.pre.trim().into();
        }
        let v = v / 1000f64.powi(self.scale) * if self.percent { 100.0 } else { 1.0 };
        let none = self.digits && !self.zero && v < 0.5 * 0.1f64.powi(self.dec.1 as i32);
        let s = if none { String::new() } else if !self.digits { plain(v) } else if self.sci { sci(v, self.dec) } else { digits(v, self.dec, self.group) };
        let sign = if sign && s.bytes().any(|c| (b'1'..=b'9').contains(&c)) { "-" } else { "" };
        format!("{sign}{}{s}{}", self.pre, self.post).trim().into()
    }
}

impl Style {
    /// Le texte, et s'il est à montrer en rouge.
    fn show(&self, v: f64, y1904: bool) -> (String, bool) {
        let n = self.parts.len();
        let i = if v < 0.0 && n > 1 { 1 } else if v == 0.0 && n > 2 { 2 } else { 0 };
        let Some(p) = self.parts.get(i) else { return (plain(v), false) };
        (p.show(v.abs(), v < 0.0 && i == 0, y1904), p.red)
    }
}

fn styles(b: &[u8]) -> Vec<Style> {
    let (mut own, mut bold, mut out) = (std::collections::HashMap::new(), vec![], vec![]);
    let (mut fonts, mut xfs) = (false, false);
    for t in Xml::new(b) {
        match t.name {
            b"numFmt" if !t.close => {
                if let (Some(i), Some(c)) = (attr(t.attrs, "numFmtId").and_then(int), attr(t.attrs, "formatCode")) {
                    own.entry(i).or_insert_with(|| string(c));
                }
            }
            b"fonts" => fonts = !t.close && !t.empty,
            b"font" if fonts && !t.close => bold.push(false),
            b"b" if fonts && !t.close => {
                if let Some(l) = bold.last_mut() {
                    *l = !matches!(attr(t.attrs, "val"), Some(b"0" | b"false"));
                }
            }
            b"cellXfs" => xfs = !t.close && !t.empty,
            b"xf" if xfs && !t.close => {
                let id = attr(t.attrs, "numFmtId").and_then(int).unwrap_or(0);
                let font = attr(t.attrs, "fontId").and_then(int).unwrap_or(0);
                out.push(Style { parts: format_parts(own.get(&id).map_or(known_format(id), |s| s)), bold: bold.get(font) == Some(&true), align: None });
            }
            b"alignment" if xfs => {
                if let Some(l) = out.last_mut() {
                    l.align = match attr(t.attrs, "horizontal") {
                        Some(b"left") => Some(Side::Left),
                        Some(b"center" | b"centerContinuous") => Some(Side::Center),
                        Some(b"right") => Some(Side::Right),
                        _ => None,
                    };
                }
            }
            _ => {}
        }
    }
    out
}

// ----------------------------------------------------------------- lecture

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Number,
    /// Numéro dans les textes partagés.
    Shared,
    /// Place dans le texte du bloc : début et longueur.
    Text,
    Bool,
    Error,
}

#[derive(Clone, Copy)]
struct Cell {
    data: u64,
    col: u16,
    style: u16,
    kind: Kind,
}

/// Lignes lues d'un coup ; une fois publiées, elles ne changent plus.
#[derive(Default)]
struct Block {
    /// Numéro de la ligne, et sa première cellule.
    rows: Vec<(u32, u32)>,
    cells: Vec<Cell>,
    text: String,
}

impl Block {
    fn row(&self, i: usize) -> &[Cell] {
        let end = self.rows.get(i + 1).map_or(self.cells.len(), |r| r.1 as usize);
        &self.cells[self.rows[i].1 as usize..end]
    }
}

#[derive(Default)]
struct Words {
    first: usize,
    ends: Vec<u32>,
    text: String,
}

#[derive(Default)]
struct Strings {
    blocks: Vec<Words>,
    count: usize,
    done: bool,
}

impl Strings {
    fn get(&self, i: usize) -> Option<&str> {
        let b = self.blocks.get(self.blocks.partition_point(|b| b.first <= i).checked_sub(1)?)?;
        let k = i - b.first;
        b.text.get(k.checked_sub(1).map_or(0, |k| b.ends[k] as usize)..*b.ends.get(k)? as usize)
    }
}

#[derive(Default)]
struct Data {
    blocks: Vec<Block>,
    /// Dernière ligne et colonnes occupées.
    rows: usize,
    cols: usize,
    cells: usize,
    /// Lignes et colonnes figées par le fichier.
    pane: Option<(usize, usize)>,
    /// Textes partagés qu'il faut pour montrer le début.
    need: usize,
    done: bool,
    /// Trop grande : seul le début est gardé. Ou fichier abîmé.
    short: bool,
}

impl Data {
    /// Bloc et rang de la première ligne non vide à partir de `n`.
    fn find(&self, n: usize) -> (usize, usize) {
        let b = self.blocks.partition_point(|b| b.rows.last().is_none_or(|r| (r.0 as usize) < n));
        (b, self.blocks.get(b).map_or(0, |b| b.rows.partition_point(|r| (r.0 as usize) < n)))
    }

    fn row(&self, n: usize) -> Option<(&Block, &[Cell])> {
        let (b, i) = self.find(n);
        let b = self.blocks.get(b)?;
        (b.rows.get(i)?.0 as usize == n).then(|| (b, b.row(i)))
    }

    fn lines(&self) -> impl DoubleEndedIterator<Item = (usize, &Block, &[Cell])> {
        self.blocks.iter().flat_map(|b| (0..b.rows.len()).map(move |i| (b.rows[i].0 as usize, b, b.row(i))))
    }

    /// Lignes de titres : celles que le fichier fige, sinon la première si elle
    /// n'a que des textes et que des données suivent.
    fn heads(&self) -> usize {
        match self.pane {
            Some(p) => p.0,
            None => self.row(0).is_some_and(|(_, r)| r.len() > 1 && self.row(1).is_some_and(|r| r.1.len() > 1) && r.iter().all(|c| matches!(c.kind, Kind::Shared | Kind::Text))) as usize,
        }
    }
}

struct Leaf {
    name: String,
    hidden: bool,
    part: String,
    asked: AtomicBool,
    data: RwLock<Data>,
}

struct Book {
    path: PathBuf,
    y1904: bool,
    styles: Vec<Style>,
    strings: RwLock<Strings>,
    leaves: Vec<Leaf>,
    stop: AtomicBool,
    /// Recherche : rien, en cours, trouvé, rien de plus.
    seek: AtomicU8,
    hit: Mutex<Option<(usize, usize, usize)>>,
}

/// Donne le contenu par blocs, coupés après un élément `name` entier. S'arrête
/// quand `f` le demande. Faux : lecture interrompue par une erreur.
fn stream(z: &mut Zip, part: &str, name: &str, mut f: impl FnMut(&[u8]) -> bool) -> bool {
    let Ok(mut r) = z.by_name(part) else { return false };
    let mut b = vec![];
    // Le premier bloc est petit : c'est lui qu'on attend.
    let mut size = BLOCK / 4;
    loop {
        let from = b.len();
        let got = r.by_ref().take(size as u64).read_to_end(&mut b);
        size = BLOCK;
        if got.is_err() || b.len() == from {
            f(&b);
            return got.is_ok();
        }
        let near = from.saturating_sub(64);
        if let Some(n) = cut(&b[near..], name.as_bytes()).map(|n| n + near) {
            if !f(&b[..n]) {
                return true;
            }
            b.drain(..n);
        } else if b.len() > 64 << 20 {
            return false;
        }
    }
}

/// Colonne de « AB12 », à partir de 0.
fn column(r: &[u8]) -> Option<usize> {
    let n = r.iter().take_while(|c| c.is_ascii_uppercase()).take(4).fold(0, |n, c| n * 26 + (c - b'A') as usize + 1);
    n.checked_sub(1).filter(|n| *n < 16384)
}

fn letters(mut n: usize) -> String {
    let mut s = vec![];
    loop {
        s.push((b'A' + (n % 26) as u8) as char);
        if n < 26 {
            return s.iter().rev().collect();
        }
        n = n / 26 - 1;
    }
}

/// Ce qui se poursuit d'un bloc de feuille à l'autre.
#[derive(Default)]
struct Reader {
    /// Prochaine ligne attendue.
    next: usize,
    pane: Option<(usize, usize)>,
    over: bool,
}

impl Reader {
    fn block(&mut self, b: &[u8]) -> Block {
        let mut o = Block::default();
        let mut x = Xml::new(b);
        let (mut cell, mut raw, mut words) = (None::<(Cell, &[u8])>, None::<&[u8]>, None::<u32>);
        let (mut next, mut mixed, mut quiet) = (0usize, false, false);
        while let Some(t) = x.next() {
            match (t.name, t.close) {
                (b"c", false) => {
                    let (mut c, mut kind) = (Cell { data: 0, col: 0, style: 0, kind: Kind::Number }, &b""[..]);
                    let mut col = None;
                    for (k, v) in attrs(t.attrs) {
                        match k {
                            b"r" => col = column(v),
                            b"s" => c.style = int(v).unwrap_or(0).min(u16::MAX as usize) as u16,
                            b"t" => kind = v,
                            _ => {}
                        }
                    }
                    let n = col.unwrap_or(next).min(16383);
                    mixed |= n < next;
                    next = n + 1;
                    c.col = n as u16;
                    (cell, raw, words) = ((!t.empty).then_some((c, kind)), None, None);
                }
                (b"v", false) if !t.empty => raw = Some(x.text()),
                // Furigana : la prononciation n'est pas le texte.
                (b"rPh", c) => quiet = !c && !t.empty,
                (b"t", false) if !t.empty && !quiet && cell.is_some() => {
                    words.get_or_insert(o.text.len() as u32);
                    decode(x.text(), &mut o.text);
                }
                (b"c", true) => {
                    let Some((mut c, kind)) = cell.take() else { continue };
                    let raw = raw.take();
                    let text = |c: &mut Cell, from: usize, o: &Block| {
                        c.kind = Kind::Text;
                        c.data = (from as u64) << 32 | (o.text.len() - from) as u64;
                        o.text.len() > from
                    };
                    let good = match (kind, raw) {
                        (_, None) => words.is_some_and(|from| text(&mut c, from as usize, &o)),
                        (b"s", Some(v)) => int(v.trim_ascii()).is_some_and(|n| {
                            (c.kind, c.data) = (Kind::Shared, n as u64);
                            true
                        }),
                        (b"b", Some(v)) => {
                            (c.kind, c.data) = (Kind::Bool, (v.trim_ascii() == b"1") as u64);
                            true
                        }
                        (b"" | b"n", Some(v)) if let Some(n) = std::str::from_utf8(v).ok().and_then(|v| v.trim().parse::<f64>().ok()).filter(|n| n.is_finite()) => {
                            c.data = n.to_bits();
                            true
                        }
                        (k, Some(v)) => {
                            let from = o.text.len();
                            decode(v, &mut o.text);
                            let some = text(&mut c, from, &o);
                            if k == b"e" {
                                c.kind = Kind::Error;
                            }
                            some
                        }
                    };
                    if good {
                        o.cells.push(c);
                    }
                }
                (b"row", false) => {
                    let n = attr(t.attrs, "r").and_then(int).and_then(|n| n.checked_sub(1)).filter(|n| (self.next..1 << 21).contains(n)).unwrap_or(self.next);
                    self.next = n + 1;
                    (next, mixed) = (0, false);
                    if !t.empty {
                        o.rows.push((n as u32, o.cells.len() as u32));
                    }
                }
                (b"row", true) => {
                    let from = o.rows.last().map_or(0, |r| r.1 as usize);
                    if from == o.cells.len() {
                        o.rows.pop();
                    } else if mixed {
                        o.cells[from..].sort_by_key(|c| c.col);
                    }
                }
                (b"pane", false) if matches!(attr(t.attrs, "state"), Some(b"frozen" | b"frozenSplit")) => {
                    let get = |k| attr(t.attrs, k).and_then(|v| std::str::from_utf8(v).ok()?.parse::<f32>().ok()).unwrap_or(0.0) as usize;
                    self.pane = Some((get("ySplit"), get("xSplit")));
                }
                (b"sheetData", c) if c || t.empty => {
                    self.over = true;
                    break;
                }
                _ => {}
            }
        }
        o
    }
}

impl Book {
    /// Lit les textes partagés. Beaucoup de fichiers n'en ont pas.
    fn read_strings(&self, part: Option<&str>, wake: &dyn Fn()) {
        let mut first = 0;
        let mut size = 0;
        if let (Some(p), Some(mut z)) = (part, unzip(&self.path)) {
            stream(&mut z, p, "si", |b| {
                let mut w = Words { first, ..Default::default() };
                let mut quiet = false;
                let mut x = Xml::new(b);
                while let Some(t) = x.next() {
                    match (t.name, t.close) {
                        (b"t", false) if !t.empty && !quiet => decode(x.text(), &mut w.text),
                        (b"rPh", c) => quiet = !c && !t.empty,
                        (b"si", c) if c || t.empty => w.ends.push(w.text.len() as u32),
                        _ => {}
                    }
                }
                first += w.ends.len();
                size += w.text.len();
                let mut s = self.strings.write().unwrap();
                s.count = first;
                if !w.ends.is_empty() {
                    s.blocks.push(w);
                }
                drop(s);
                wake();
                size < TEXTS && !self.stop.load(Relaxed)
            });
        }
        self.strings.write().unwrap().done = true;
        wake();
    }

    fn read_leaf(&self, i: usize, wake: &dyn Fn()) {
        let l = &self.leaves[i];
        let mut r = Reader::default();
        let mut full = false;
        let whole = unzip(&self.path).is_some_and(|mut z| {
            stream(&mut z, &l.part, "row", |b| {
                let k = r.block(b);
                let need = k.cells.iter().filter(|c| c.kind == Kind::Shared).map(|c| c.data as usize + 1).max().unwrap_or(0);
                let cols = k.cells.iter().map(|c| c.col as usize + 1).max().unwrap_or(0);
                let mut d = l.data.write().unwrap();
                d.pane = r.pane;
                let begin = d.blocks.is_empty();
                if let Some(n) = k.rows.last() {
                    if begin {
                        d.need = need;
                    }
                    (d.rows, d.cols, d.cells) = (n.0 as usize + 1, d.cols.max(cols), d.cells + k.cells.len());
                    d.blocks.push(k);
                }
                full = d.cells >= CELLS;
                drop(d);
                if begin {
                    wake();
                }
                !r.over && !full && !self.stop.load(Relaxed)
            })
        });
        let mut d = l.data.write().unwrap();
        (d.done, d.short) = (true, full || !(whole || r.over));
        drop(d);
        wake();
    }

    fn text<'a>(&'a self, b: &'a Block, c: &Cell, words: &'a Strings) -> (std::borrow::Cow<'a, str>, bool) {
        let own = || {
            let from = (c.data >> 32) as usize;
            b.text.get(from..from + c.data as u32 as usize).unwrap_or("").into()
        };
        match c.kind {
            Kind::Number => {
                let v = f64::from_bits(c.data);
                let (s, red) = self.styles.get(c.style as usize).map_or_else(|| (plain(v), false), |s| s.show(v, self.y1904));
                (s.into(), red)
            }
            Kind::Shared => (words.get(c.data as usize).unwrap_or("").into(), false),
            Kind::Text => (own(), false),
            Kind::Bool => (if c.data == 1 { "TRUE" } else { "FALSE" }.into(), false),
            Kind::Error => (own(), true),
        }
    }

    /// Cherche dans la feuille après ou avant `from` (ligne, colonne), exclue.
    fn search(&self, leaf: usize, needle: &str, from: Option<(usize, usize)>, back: bool) -> Option<(usize, usize)> {
        // Une feuille encore en lecture pourrait avoir la réponse plus loin.
        while !(self.leaves[leaf].data.read().unwrap().done && self.strings.read().unwrap().done) {
            if self.stop.load(Relaxed) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let re = regex::RegexBuilder::new(&regex::escape(needle)).case_insensitive(true).build().ok()?;
        let (d, words) = (self.leaves[leaf].data.read().unwrap(), self.strings.read().unwrap());
        // Un texte partagé n'est comparé qu'une fois.
        let known: Vec<bool> = words.blocks.iter().flat_map(|b| (0..b.ends.len()).map(|i| re.is_match(words.get(b.first + i).unwrap_or("")))).collect();
        let is = |b: &Block, c: &Cell| if c.kind == Kind::Shared { known.get(c.data as usize) == Some(&true) } else { re.is_match(&self.text(b, c, &words).0) };
        let all = |row: usize| if back { from.is_none_or(|f| row <= f.0) } else { from.is_none_or(|f| row >= f.0) };
        let past = |at: (usize, usize)| from.is_none_or(|f| if back { at < f } else { at > f });
        let find = |(n, b, r): (usize, &Block, &[Cell])| {
            if self.stop.load(Relaxed) || !all(n) {
                return None;
            }
            let good = |c: &&Cell| past((n, c.col as usize)) && is(b, c);
            if back { r.iter().rev().find(good) } else { r.iter().find(good) }.map(|c| (n, c.col as usize))
        };
        if back { d.lines().rev().find_map(find) } else { d.lines().find_map(find) }
    }
}

// --------------------------------------------------------------- affichage

/// Ce qu'on regarde d'une feuille, gardé en passant à une autre.
#[derive(Default)]
struct View {
    /// Défilement, en points ; f64 : un million de lignes en font 25 millions.
    off: (f64, f64),
    /// Largeurs, pour une taille de police de 1.
    wide: Vec<f32>,
}

pub struct Grid {
    book: Arc<Book>,
    on: usize,
    views: Vec<View>,
    /// Cellule trouvée.
    mark: Option<(usize, usize)>,
    /// À amener à l'écran.
    bring: bool,
    /// Lignes par page, et hauteur d'une ligne.
    page: (f64, f64),
    tabs: (f32, bool),
}

impl Drop for Grid {
    fn drop(&mut self) {
        self.book.stop.store(true, Relaxed);
    }
}

/// `None` : pas un classeur lisible. `Err` : message pour l'utilisateur.
pub fn open(p: &Path, ctx: &egui::Context) -> Option<Result<Grid, String>> {
    let Some(mut z) = unzip(p) else {
        return crate::xml::locked(p).then(|| Err(tr!("Password-protected workbook").into()));
    };
    let main = links(&mut z, "").into_iter().find(|l| l.1 == "officeDocument").map_or("xl/workbook.xml".into(), |l| l.2);
    let b = part(&mut z, &main)?;
    let to = links(&mut z, &main);
    let (mut leaves, mut on, mut y1904) = (vec![], 0, false);
    for t in Xml::new(&b).filter(|t| !t.close) {
        match t.name {
            b"sheet" => {
                let id = attrs(t.attrs).find(|a| a.0 == b"id" || a.0.ends_with(b":id")).map(|a| string(a.1));
                // Une feuille de graphique n'a pas de cellules.
                let Some(l) = to.iter().find(|l| Some(&l.0) == id.as_ref() && l.1 == "worksheet") else { continue };
                let hidden = matches!(attr(t.attrs, "state"), Some(b"hidden" | b"veryHidden"));
                leaves.push(Leaf { name: attr(t.attrs, "name").map(string).unwrap_or_default(), hidden, part: l.2.clone(), asked: false.into(), data: Default::default() });
            }
            b"workbookView" => on = attr(t.attrs, "activeTab").and_then(int).unwrap_or(0),
            b"workbookPr" => y1904 = yes(attr(t.attrs, "date1904")),
            _ => {}
        }
    }
    if leaves.get(on).is_none_or(|l| l.hidden) {
        on = leaves.iter().position(|l| !l.hidden).unwrap_or(0);
    }
    if leaves.is_empty() {
        return None;
    }
    let of = |k: &str| to.iter().find(|l| l.1 == k).map(|l| l.2.clone());
    let styles = of("styles").and_then(|s| part(&mut z, &s)).map(|b| styles(&b)).unwrap_or_default();
    let views = leaves.iter().map(|_| View::default()).collect();
    let book = Arc::new(Book { path: p.into(), y1904, styles, strings: Default::default(), leaves, stop: false.into(), seek: 0.into(), hit: Mutex::new(None) });
    let (k, c, s) = (book.clone(), ctx.clone(), of("sharedStrings"));
    std::thread::spawn(move || k.read_strings(s.as_deref(), &|| c.request_repaint()));
    let g = Grid { book, on, views, mark: None, bring: false, page: (20.0, 24.0), tabs: (0.0, true) };
    g.ask(ctx);
    Some(Ok(g))
}

impl Grid {
    /// Lit la feuille affichée, si ce n'est déjà fait.
    fn ask(&self, ctx: &egui::Context) {
        if !self.book.leaves[self.on].asked.swap(true, Relaxed) {
            let (k, c, i) = (self.book.clone(), ctx.clone(), self.on);
            std::thread::spawn(move || k.read_leaf(i, &|| c.request_repaint()));
        }
    }

    /// Le début peut s'afficher, textes compris.
    pub fn ready(&self) -> bool {
        let d = self.book.leaves[self.on].data.read().unwrap();
        let s = self.book.strings.read().unwrap();
        (d.done || !d.blocks.is_empty()) && (s.done || s.count >= d.need)
    }

    fn select(&mut self, i: usize, ctx: &egui::Context) {
        if i != self.on && i < self.views.len() {
            (self.on, self.mark, self.tabs.1) = (i, None, true);
            self.ask(ctx);
        }
    }

    /// Feuille suivante ou précédente.
    pub fn turn(&mut self, d: isize, ctx: &egui::Context) {
        self.select(self.on.saturating_add_signed(d).min(self.views.len() - 1), ctx);
    }

    /// Avance de `x` points, de `y` lignes et de `pages`.
    pub fn go(&mut self, x: f64, y: f64, pages: f64) {
        let o = &mut self.views[self.on].off;
        *o = (o.0 + x, o.1 + (y + pages * (self.page.0 - 1.0).max(1.0)) * self.page.1);
    }

    pub fn home(&mut self) {
        self.views[self.on].off = (0.0, 0.0);
    }

    pub fn search(&mut self, needle: &str, back: bool, ctx: &egui::Context) {
        if needle.is_empty() || self.book.seek.swap(1, Relaxed) == 1 {
            return;
        }
        let (k, c, n, on, from) = (self.book.clone(), ctx.clone(), needle.to_string(), self.on, self.mark);
        std::thread::spawn(move || {
            let r = k.search(on, &n, from, back);
            *k.hit.lock().unwrap() = r.map(|r| (on, r.0, r.1));
            k.seek.store(if r.is_some() { 2 } else { 3 }, Relaxed);
            c.request_repaint();
        });
    }

    /// Un autre texte à chercher : repartir du début.
    pub fn restart(&mut self) {
        self.mark = None;
    }

    /// Onglets des feuilles, en bas.
    fn tabs_ui(&mut self, ui: &mut Ui, r: Rect, th: &Theme, size: f32) {
        let p = ui.painter_at(r);
        p.rect_filled(r, 0.0, th.deep);
        let f = FontId::proportional(size - 1.0);
        let names: Vec<_> = self.book.leaves.iter().enumerate().map(|(i, l)| elide(&p, &l.name, f.clone(), if i == self.on { th.bright } else if l.hidden { mix(th.bg, th.dim, 0.6) } else { th.dim }, 220.0)).collect();
        let all = names.iter().map(|g| g.size().x + 26.0).sum::<f32>() + 12.0;
        if ui.rect_contains_pointer(r) {
            let d = crate::wheel::take(ui.ctx());
            self.tabs.0 -= d.x + d.y;
        }
        if std::mem::take(&mut self.tabs.1) {
            let a: f32 = names[..self.on].iter().map(|g| g.size().x + 26.0).sum();
            let b = a + names[self.on].size().x + 38.0;
            self.tabs.0 = self.tabs.0.min(a).max(b - r.width());
        }
        self.tabs.0 = self.tabs.0.clamp(0.0, (all - r.width()).max(0.0));
        let (mut x, mut pick) = (r.left() + 6.0 - self.tabs.0, None);
        for (i, g) in names.into_iter().enumerate() {
            let b = Rect::from_min_size(pos2(x, r.top()), vec2(g.size().x + 26.0, r.height()));
            x = b.right();
            if !b.intersects(r) {
                continue;
            }
            let re = ui.interact(b.intersect(r), ui.scope_id().with(("feuille", i)), Sense::click());
            let pill = b.shrink2(vec2(2.0, 3.0));
            if i == self.on {
                p.rect_filled(pill, 6.0, mix(th.deep, th.accent, 0.22));
            } else if re.hovered() {
                p.rect_filled(pill, 6.0, mix(th.deep, th.text, 0.08));
            }
            p.galley(b.center() - g.size() / 2.0, g, th.dim);
            if re.clicked() {
                pick = Some(i);
            }
        }
        if let Some(i) = pick {
            self.select(i, ui.ctx());
        }
    }

    /// Affiche et rend l'état pour le pied de page.
    pub fn ui(&mut self, ui: &mut Ui, area: Rect, th: &Theme, size: f32) -> String {
        let ctx = ui.ctx().clone();
        let mut area = area;
        if self.views.len() > 1 {
            let r = area.with_min_y(area.bottom() - 30.0);
            area.max.y = r.top();
            self.tabs_ui(ui, r, th, size.min(18.0));
        }
        if self.book.seek.load(Relaxed) == 2 {
            self.book.seek.store(0, Relaxed);
            if let Some((l, r, c)) = self.book.hit.lock().unwrap().take().filter(|h| h.0 == self.on) {
                debug_assert_eq!(l, self.on);
                (self.mark, self.bring) = (Some((r, c)), true);
            }
        }
        let book = self.book.clone();
        let d = book.leaves[self.on].data.read().unwrap();
        let words = book.strings.read().unwrap();
        let p = ui.painter_at(area);
        let font = FontId::proportional(size);
        let small = FontId::proportional(size - 2.0);
        if d.rows == 0 {
            if d.done {
                p.text(area.center(), Align2::CENTER_CENTER, if d.short { tr!("Unreadable sheet") } else { tr!("Empty sheet") }, font, th.dim);
            }
            return String::new();
        }
        const PAD: f32 = 8.0;
        let lh = (size * 1.75).round();
        let v = &mut self.views[self.on];

        // Largeurs : d'après le début, puis élargies si un nombre n'y tient pas.
        let seen = v.wide.len();
        if seen < d.cols {
            let mut w = vec![0f32; d.cols];
            let mut known = [f32::NAN; 128];
            ctx.fonts_mut(|x| {
                let mut one = |c: char| match known.get_mut(c as usize) {
                    Some(w) => {
                        if w.is_nan() {
                            *w = x.glyph_width(&font, c);
                        }
                        *w
                    }
                    None => x.glyph_width(&font, c),
                };
                let heads = d.heads();
                for (n, b, r) in d.lines().take(SAMPLE) {
                    for c in r.iter().filter(|c| c.col as usize >= seen) {
                        let words_only = matches!(c.kind, Kind::Shared | Kind::Text);
                        // Un titre seul sur sa ligne déborde : il n'élargit rien.
                        if words_only && r.len() == 1 {
                            continue;
                        }
                        let s = book.text(b, c, &words).0;
                        let bold = n < heads || book.styles.get(c.style as usize).is_some_and(|s| s.bold);
                        let long = s.chars().take(80).map(&mut one).sum::<f32>() / size * if bold { 1.12 } else { 1.02 };
                        let w = &mut w[c.col as usize];
                        *w = w.max(if words_only { long.min(24.0) } else { long });
                    }
                }
            });
            v.wide.extend(w[seen..].iter().map(|w| w.max(2.4)));
        }
        let cols = d.cols;
        let gutter = (d.rows.to_string().len() as f32 * small.size * 0.62 + 18.0).round();
        let head = (size * 1.5).round();
        let body = Rect::from_min_max(area.min + vec2(gutter, head), area.max);
        // Bord gauche de chaque colonne, avant défilement.
        let mut xs = Vec::with_capacity(cols + 1);
        let mut x = 0.0;
        for w in &v.wide[..cols] {
            xs.push(x);
            x += (w * size + 2.0 * PAD).round();
        }
        xs.push(x);

        // Lignes et colonnes figées, si elles laissent de la place au reste.
        let mut fr = d.heads().min(d.rows);
        if fr as f32 * lh > body.height() * 0.5 {
            fr = 0;
        }
        let mut fc = d.pane.map_or(0, |p| p.1).min(cols);
        if xs[fc] > body.width() * 0.5 {
            fc = 0;
        }
        let (fw, fh) = (xs[fc], fr as f32 * lh);
        let free = Rect::from_min_max(body.min + vec2(fw, fh), body.max);
        let content = ((xs[cols] - fw + 24.0) as f64, (d.rows - fr) as f64 * lh as f64 + 12.0);
        let max = ((content.0 - free.width() as f64).max(0.0), (content.1 - free.height() as f64).max(0.0));
        self.page = ((free.height() / lh) as f64, lh as f64);

        let resp = ui.interact(area, ui.scope_id().with("grille"), Sense::hover());
        if resp.contains_pointer() {
            let w = crate::wheel::take(&ctx);
            v.off = (v.off.0 - w.x as f64, v.off.1 - w.y as f64);
        }
        if std::mem::take(&mut self.bring)
            && let Some((r, c)) = self.mark
        {
            let y = (r as f64 - fr as f64) * lh as f64;
            if r >= fr && !(v.off.1..v.off.1 + (free.height() - lh) as f64).contains(&y) {
                v.off.1 = y - free.height() as f64 / 3.0;
            }
            let (a, b) = ((xs[c] - fw) as f64, (xs[c + 1] - fw) as f64);
            if c >= fc && (a < v.off.0 || b > v.off.0 + free.width() as f64) {
                v.off.0 = a - free.width() as f64 / 3.0;
            }
        }
        let held = (v.off.0.clamp(0.0, max.0), v.off.1.clamp(0.0, max.1));
        if held.1 != v.off.1 {
            crate::wheel::stop(&ctx);
        }
        v.off = held;
        let was = vec2(v.off.0 as f32, v.off.1 as f32);
        let mut now = was;
        crate::sheet::bars(ui, free, vec2(content.0 as f32, content.1 as f32), &mut now, th);
        // Aller-retour en f32 : ne reprendre que ce qui a bougé.
        if now.x != was.x {
            v.off.0 = now.x as f64;
        }
        if now.y != was.y {
            v.off.1 = now.y as f64;
        }

        let ppp = ctx.pixels_per_point();
        let snap = |v: f32| (v * ppp).round() / ppp;
        let first = fr + (v.off.1 / lh as f64) as usize;
        let shift = (v.off.1 - (first - fr) as f64 * lh as f64) as f32;
        let last = (first + (free.height() / lh) as usize + 2).min(d.rows);
        let left = |c: usize| if c < fc { body.left() + xs[c] } else { snap(body.left() + xs[c] - v.off.0 as f32) };
        let c0 = fc + xs[fc..cols].partition_point(|x| *x <= fw + v.off.0 as f32).saturating_sub(1);
        let c1 = fc + xs[fc..cols].partition_point(|x| *x < v.off.0 as f32 + body.width());
        let top = |r: usize| if r < fr { body.top() + r as f32 * lh } else { snap(free.top() + (r - first) as f32 * lh - shift) };

        let mouse = ui.input(|i| i.pointer.hover_pos()).filter(|q| resp.contains_pointer() && body.contains(*q));
        let over = mouse.map(|q| {
            let r = if q.y < free.top() { ((q.y - body.top()) / lh) as usize } else { first + ((q.y - free.top() + shift) / lh) as usize };
            let c = if q.x < free.left() { xs[..fc].partition_point(|x| *x <= q.x - body.left()) } else { xs[..cols].partition_point(|x| *x <= q.x - body.left() + v.off.0 as f32) };
            (r, c.max(1) - 1)
        });
        // Un titre se range du côté de ses chiffres.
        let under: Vec<u16> = if fr > 0 { d.lines().find(|l| l.0 >= fr).map_or(vec![], |l| l.2.iter().filter(|c| c.kind == Kind::Number).map(|c| c.col).collect()) } else { vec![] };
        let line = mix(th.bg, th.text, 0.09);
        let fixed = mix(th.bg, th.text, 0.045);
        let (mut tip, mut grown) = (None, false);
        for r in (0..fr).chain(first..last) {
            let y = top(r);
            let frozen = r < fr;
            let band = Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), lh));
            let rp = p.with_clip_rect(if frozen { area.with_min_y(body.top()) } else { area.with_min_y(free.top()) });
            if frozen {
                rp.rect_filled(band, 0.0, fixed);
            }
            if over.is_some_and(|o| o.0 == r) {
                rp.rect_filled(band, 0.0, alpha(th.text, 0.06));
            }
            rp.hline(band.x_range(), snap(band.bottom()) - 0.5, Stroke::new(1.0, line));
            rp.text(pos2(body.left() - 8.0, y + lh / 2.0), Align2::RIGHT_CENTER, r + 1, small.clone(), mix(th.bg, th.dim, 0.7));
            let Some((b, cells)) = d.row(r) else { continue };
            for (range, clip) in [(0..fc, body.with_max_x(free.left())), (c0..c1, body.with_min_x(free.left()))] {
                let cp = rp.with_clip_rect(rp.clip_rect().intersect(clip));
                // Un texte commencé plus à gauche peut déborder jusqu'ici.
                let from = cells.partition_point(|c| (c.col as usize) < range.start);
                let from = if range.start > fc && from > 0 { from - 1 } else { from };
                for (i, c) in cells.iter().enumerate().skip(from) {
                    let col = c.col as usize;
                    if col >= range.end {
                        break;
                    }
                    if col < fc && range.start >= fc {
                        continue;
                    }
                    let (s, red) = book.text(b, c, &words);
                    if s.is_empty() {
                        continue;
                    }
                    let st = book.styles.get(c.style as usize);
                    let bold = frozen || st.is_some_and(|s| s.bold);
                    let (x0, x1) = (left(col), left(col) + xs[col + 1] - xs[col]);
                    let ink = if red { th.red } else if bold { th.bright } else { th.text };
                    let f = if bold { crate::flair::semi(size) } else { font.clone() };
                    let number = c.kind == Kind::Number;
                    let side = st.and_then(|s| s.align).unwrap_or(match c.kind {
                        Kind::Number => Side::Right,
                        Kind::Bool | Kind::Error => Side::Center,
                        _ if frozen && under.binary_search(&c.col).is_ok() => Side::Right,
                        _ => Side::Left,
                    });
                    let cy = y + lh / 2.0;
                    if self.mark == Some((r, col)) {
                        cp.rect_filled(Rect::from_min_max(pos2(x0, y), pos2(x1, y + lh)), 3.0, alpha(th.accent, 0.35));
                    }
                    if number && side == Side::Right {
                        let w = figures(&cp, pos2(x1 - PAD, cy), &s, &f, ink);
                        // Un nombre coupé se lirait de travers : la colonne s'élargit.
                        if w > x1 - x0 - 2.0 * PAD + 0.5 {
                            v.wide[col] = (w + 1.0) / size;
                            grown = true;
                        }
                        continue;
                    }
                    // Comme dans Excel, un texte déborde sur les cases vides qui suivent.
                    let stop = if side == Side::Left && !number { cells.get(i + 1).map_or(cols, |n| n.col as usize) } else { col + 1 };
                    let stop = if range.end <= fc { stop.min(fc) } else { stop };
                    let room = left(col) + xs[stop.max(col + 1)] - xs[col] - x0 - 2.0 * PAD;
                    let flat: String = s.chars().take(400).map(|c| if c.is_control() { ' ' } else { c }).collect();
                    let g = elide(&cp, &flat, f, ink, room);
                    let gx = match side {
                        Side::Left => x0 + PAD,
                        Side::Center => (x0 + x1 - g.size().x) / 2.0,
                        Side::Right => x1 - PAD - g.size().x,
                    };
                    if over == Some((r, col)) && (g.elided || s.contains('\n')) {
                        tip = Some(s.chars().take(3000).collect::<String>());
                    }
                    cp.galley(pos2(gx, cy - g.size().y / 2.0), g, ink);
                }
            }
        }

        // Lettres des colonnes, et leurs séparations.
        let bar = area.with_max_y(body.top());
        p.rect_filled(bar, 0.0, th.deep);
        let end = top(last).min(area.bottom());
        for (range, from) in [(0..fc, body.left()), (c0..c1, free.left())] {
            let cp = p.with_clip_rect(area.with_min_x(from));
            for c in range {
                let (x0, x1) = (left(c), left(c) + xs[c + 1] - xs[c]);
                let hot = over.is_some_and(|o| o.1 == c);
                cp.text(pos2((x0 + x1) / 2.0, bar.center().y), Align2::CENTER_CENTER, letters(c), small.clone(), if hot { th.accent } else { th.dim });
                cp.vline(snap(x1) - 0.5, bar.top()..=end, Stroke::new(1.0, mix(th.bg, th.text, 0.06)));
            }
        }
        let edge = Stroke::new(1.0, mix(th.bg, th.text, 0.25));
        p.hline(area.x_range(), free.top() - 0.5, edge);
        if fc > 0 {
            p.vline(free.left() - 0.5, area.top()..=end, edge);
        }
        if grown {
            ctx.request_repaint();
        }
        if let Some(t) = tip {
            resp.on_hover_text_at_pointer(t);
        }
        let more = if d.done && !d.short { "" } else { "+" };
        let mut s = format!("{} × {}", trn!(d.rows, "{}{more} row", "{}{more} rows", thousands(d.rows as u64)), trn!(cols, "{cols} column", "{cols} columns"));
        if d.done && d.short {
            s = tr!("Only the beginning   {s}");
        }
        match book.seek.load(Relaxed) {
            1 => tr!("Searching…   {info}", info = s),
            3 => tr!("Nothing more found   {s}"),
            _ => match self.mark {
                Some((r, c)) => format!("{}{}   {s}", letters(c), r + 1),
                None => s,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;

    fn show(code: &str, v: f64) -> String {
        Style { parts: format_parts(code), ..Default::default() }.show(v, false).0
    }

    #[test]
    fn nombres_et_dates() {
        let t = i18n::thousands();
        assert_eq!([0.1 + 0.2, 1234567.0, -2.5, 1.0 / 3.0, 1e20, -0.0].map(plain), ["0,3", "1234567", "-2,5", "0,33333333333", "1E+20", "0"]);
        assert_eq!(show("#,##0.00\\ \"€\"", 1234.5), format!("1{t}234,50 €"));
        assert_eq!(show("#,##0.00 [$€-40C];[Red]-#,##0.00 [$€-40C]", -1234.5), format!("-1{t}234,50 €"));
        assert!(Style { parts: format_parts("0;[Red]-0"), ..Default::default() }.show(-1.0, false).1);
        assert_eq!((show("0.0%", 0.1234), show("0.##", 2.5), show("0.00", -0.001), show("0,", 12000.0), show("0.00E+00", 12345.0)), ("12,3%".into(), "2,5".into(), "0,00".into(), "12".into(), "1,23E+04".into()));
        assert_eq!((show("_-* #,##0.00_-;-* #,##0.00_-;_-* \"-\"??_-;_-@_-", 0.0), show("(0);(0)", -3.0), show("0;;", -3.0)), ("-".into(), "(3)".into(), "".into()));
        assert_eq!((show("dd/mm/yyyy", 45413.0), show("d/m/yyyy h:mm", 45413.75), show("mmm\\-yy", 45413.0)), ("01/05/2024".into(), "01/05/2024 18:00".into(), "2024-05".into()));
        assert_eq!((show("hh:mm:ss", 0.5), show("[h]:mm", 1.5), show("mm:ss", 0.0106944)), ("12:00:00".into(), "36:00".into(), "00:15:24".into()));
        assert_eq!((civil(1, false), civil(59, false), civil(61, false), civil(0, true)), ((1900, 1, 1), (1900, 2, 28), (1900, 3, 1), (1904, 1, 1)));
    }

    #[test]
    fn cases_et_colonnes() {
        assert_eq!((column(b"A1"), column(b"AB12"), column(b"XFD1"), column(b"12")), (Some(0), Some(27), Some(16383), None));
        assert_eq!([0, 25, 26, 701, 702, 16383].map(letters), ["A", "Z", "AA", "ZZ", "AAA", "XFD"]);
        assert_eq!(string("a &lt;b&gt; &amp;amp; &#233;&#x20AC; & c".as_bytes()), "a <b> &amp; é€ & c");
        assert_eq!((cut(b"<row></row><row>", b"row"), cut(b"<x:row/></x:row>arrow>", b"row"), cut(b"<row><c>", b"row")), (Some(11), Some(16), None));
        let x: Vec<_> = Xml::new(b"<?xml?><s:a k='x>y' b=\"2\"/><!-- c --></s:a>").map(|t| (t.name.to_vec(), t.close, t.empty, attr(t.attrs, "k").map(string))).collect();
        assert_eq!(x, [(b"a".to_vec(), false, true, Some("x>y".into())), (b"a".to_vec(), true, false, None)]);
    }

    fn book(name: &str, sheet: &str) -> PathBuf {
        let f = std::env::temp_dir().join(format!("ac-{name}-{}.xlsx", std::process::id()));
        let mut z = zip::ZipWriter::new(File::create(&f).unwrap());
        let rel = |v: &[(&str, &str, &str)]| format!("<Relationships>{}</Relationships>", v.iter().map(|r| format!("<Relationship Id=\"{}\" Type=\"http://x/{}\" Target=\"{}\"/>", r.0, r.1, r.2)).collect::<String>());
        for (n, s) in [
            ("_rels/.rels", rel(&[("r", "officeDocument", "xl/workbook.xml")])),
            ("xl/_rels/workbook.xml.rels", rel(&[("a", "worksheet", "worksheets/un.xml"), ("b", "worksheet", "/xl/worksheets/un.xml"), ("s", "sharedStrings", "sharedStrings.xml"), ("t", "styles", "styles.xml")])),
            ("xl/workbook.xml", "<workbook><bookViews><workbookView activeTab=\"0\"/></bookViews><sheets><sheet name=\"Caché\" state=\"hidden\" r:id=\"a\"/><sheet name=\"A &amp; B\" r:id=\"b\"/></sheets></workbook>".into()),
            ("xl/styles.xml", "<styleSheet><fonts><font/><font><b/></font></fonts><cellXfs><xf numFmtId=\"0\"/><xf numFmtId=\"14\" fontId=\"1\"><alignment horizontal=\"center\"/></xf></cellXfs></styleSheet>".into()),
            ("xl/sharedStrings.xml", "<sst><si><t>Nom</t></si><si><r><t>Dé</t></r><r><t>but</t></r><rPh><t>non</t></rPh></si></sst>".into()),
            ("xl/worksheets/un.xml", sheet.into()),
        ] {
            z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(s.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        f
    }

    fn wait(g: &Grid) {
        while !(g.book.leaves[g.on].data.read().unwrap().done && g.book.strings.read().unwrap().done) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn cells(g: &Grid, r: usize) -> Vec<(usize, String)> {
        let (d, w) = (g.book.leaves[g.on].data.read().unwrap(), g.book.strings.read().unwrap());
        d.row(r).map_or(vec![], |(b, c)| c.iter().map(|c| (c.col as usize, g.book.text(b, c, &w).0.into_owned())).collect())
    }

    #[test]
    fn classeur() {
        let f = book("petit", r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>é &lt;</t></is></c><c r="C3" s="1"><v>45413</v></c><c r="D3"/><c t="b"><v>1</v></c><c t="e"><v>#N/A</v></c><c t="str"><f>A1</f><v>calc</v></c></row><row r="9"/></sheetData></worksheet>"#);
        let g = open(&f, &egui::Context::default()).unwrap().ok().unwrap();
        wait(&g);
        assert_eq!((g.on, g.book.leaves[1].name.as_str()), (1, "A & B"));
        assert_eq!(cells(&g, 0), [(0, "Nom".into()), (1, "Début".into())]);
        assert_eq!(cells(&g, 1), []);
        assert_eq!(cells(&g, 2), [(0, "é <".into()), (2, "01/05/2024".into()), (4, "TRUE".into()), (5, "#N/A".into()), (6, "calc".into())]);
        let d = g.book.leaves[1].data.read().unwrap();
        assert_eq!((d.rows, d.cols, d.short, g.ready()), (3, 7, false, true));
        assert_eq!((g.book.styles[1].bold, g.book.styles[1].align), (true, Some(Side::Center)));
        drop(d);
        assert_eq!((g.book.search(1, "DÉBUT", None, false), g.book.search(1, "calc", Some((2, 6)), false), g.book.search(1, "nom", Some((2, 0)), true)), (Some((0, 1)), None, Some((0, 0))));
        std::fs::remove_file(f).unwrap();
    }

    #[test]
    fn plusieurs_blocs() {
        let rows: String = (1..=30_000).map(|r| format!("<row r=\"{r}\"><c r=\"A{r}\"><v>{r}</v></c><c r=\"B{r}\" t=\"str\"><v>ligne {r}</v></c></row>")).collect();
        let f = book("grand", &format!("<worksheet><sheetViews><pane xSplit=\"1\" ySplit=\"2\" state=\"frozen\"/></sheetViews><sheetData>{rows}</sheetData></worksheet>"));
        let g = open(&f, &egui::Context::default()).unwrap().ok().unwrap();
        wait(&g);
        let d = g.book.leaves[1].data.read().unwrap();
        assert!(d.blocks.len() > 3 && d.rows == 30_000 && d.cells == 60_000 && d.pane == Some((2, 1)));
        drop(d);
        assert!((0..30_000).step_by(997).all(|r| cells(&g, r) == [(0, (r + 1).to_string()), (1, format!("ligne {}", r + 1))]));
        assert_eq!(g.book.search(1, "ligne 29999", None, false), Some((29_998, 1)));
        std::fs::remove_file(f).unwrap();
    }

    /// AC_FICHIERS, un chemin par ligne : avant le début, puis la fin.
    #[test]
    #[ignore]
    fn mesure_classeurs() {
        let ctx = egui::Context::default();
        let mut all = vec![];
        for l in std::env::var("AC_FICHIERS").unwrap().lines() {
            let t = std::time::Instant::now();
            let Some(Ok(g)) = open(Path::new(l), &ctx) else {
                println!("illisible : {}", l.len());
                continue;
            };
            while !g.ready() {
                std::thread::sleep(Duration::from_micros(50));
            }
            let begin = t.elapsed().as_secs_f64() * 1e3;
            wait(&g);
            let d = g.book.leaves[g.on].data.read().unwrap();
            all.push((begin, t.elapsed().as_secs_f64() * 1e3, d.cells, d.rows, d.short));
        }
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        println!("{} classeurs, médiane {:?}", all.len(), all[all.len() / 2]);
        all.iter().rev().take(3).for_each(|x| println!("début le plus lent {x:?}"));
        all.sort_by_key(|x| x.2);
        all.iter().rev().take(3).for_each(|x| println!("le plus gros {x:?}"));
        println!("abîmés : {}, vides : {}", all.iter().filter(|x| x.4).count(), all.iter().filter(|x| x.2 == 0).count());
    }
}
