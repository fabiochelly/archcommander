//! Renommage multiple « à la Total Commander ».
//!
//! Port Rust du moteur de fabio.multirename (Multirename.qml + multirename.sh,
//! © 2026 Fabio Chelly, MIT) : mêmes jetons, mêmes règles de collision, mêmes
//! cas de test.

use i18n::tr;
use crate::meta::Meta;
use crate::util::{local, split_ext, Local};
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Default, Debug)]
pub struct Item {
    pub path: PathBuf,
    pub dir: PathBuf,
    pub dir_name: String,
    pub name: String,
    pub base: String,
    pub ext: String,
    pub mtime: i64,
    /// Ce que dit le fichier de lui-même, lu à la demande.
    pub meta: Meta,
}

impl Item {
    pub fn new(path: PathBuf, mtime: i64, is_dir: bool) -> Self {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let dir = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        let (b, e) = if is_dir { (name.as_str(), "") } else { split_ext(&name) };
        Item {
            dir_name: dir.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            base: b.into(),
            ext: e.into(),
            dir,
            name,
            path,
            mtime,
            meta: Meta::default(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Case {
    #[default]
    Keep,
    Upper,
    Lower,
    Title,
    /// Majuscule au début seulement.
    First,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Rule {
    pub expr: String,
    pub find: String,
    pub with: String,
    pub regex: bool,
    pub case: Case,
    /// Extension en minuscules, sans accents, espaces en « _ ».
    pub low_ext: bool,
    pub plain: bool,
    pub under: bool,
    /// Deux noms semblables dans la sélection : numérotés plutôt que refusés.
    pub apart: bool,
}

impl Default for Rule {
    fn default() -> Self {
        Rule { expr: "[N].[E]".into(), find: String::new(), with: String::new(), regex: false, case: Case::Keep, low_ext: false, plain: false, under: false, apart: false }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub after: String,
    pub changed: bool,
    pub error: Option<&'static str>,
    /// Décalé en « _1 » : la place était prise par un fichier hors sélection.
    pub shifted: bool,
    /// Donnée absente du fichier, à signaler.
    pub note: Option<&'static str>,
}

/// `[Nx:y]` : bornes 1-basées, incluses toutes les deux, négatives depuis la fin.
fn slice(s: &str, spec: &str) -> Option<String> {
    if spec.is_empty() {
        return Some(s.into());
    }
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let num = |t: &str| digits(t.strip_prefix('-').unwrap_or(t)).then(|| t.parse::<i64>().ok()).flatten();
    let (a, b) = if let Some((x, y)) = spec.split_once('-').filter(|(x, y)| digits(x) && digits(y)) {
        (num(x)?, num(y)?)
    } else if let Some((x, y)) = spec.split_once(':') {
        (if x.is_empty() { 1 } else { num(x)? }, if y.is_empty() { -1 } else { num(y)? })
    } else {
        let v = num(spec)?;
        (v, v)
    };
    let c: Vec<char> = s.chars().collect();
    let len = c.len() as i64;
    let pos = |v: i64| if v < 0 { len + v } else { v - 1 };
    let (i, j) = (pos(a).max(0), pos(b).min(len - 1));
    Some(if j < i { String::new() } else { c[i as usize..=j as usize].iter().collect() })
}

fn letters_to_number(t: &str) -> i64 {
    t.bytes().fold(0i64, |n, b| n.saturating_mul(26).saturating_add((b.to_ascii_uppercase() - 64) as i64))
}

/// Base 26 bijective : Z (26) est suivi de AA (27), comme les colonnes d'Excel.
fn number_to_letters(mut n: i64) -> String {
    let mut o = Vec::new();
    while n > 0 {
        o.push(b'A' + ((n - 1) % 26) as u8);
        n = (n - 1) / 26;
    }
    o.reverse();
    String::from_utf8(o).unwrap()
}

pub fn counter(spec: &str, i: usize, count: usize) -> Option<String> {
    let s = spec.strip_prefix(':').unwrap_or(spec);
    let p: Vec<&str> = s.split(':').collect();
    let get = |k: usize| p.get(k).copied().filter(|s| !s.is_empty());
    let start = get(0).unwrap_or("1");
    let step: i64 = get(1).map_or(Some(1), |s| s.parse().ok())?;
    let width: usize = get(2).map_or(Some(0), |s| s.parse().ok())?;
    let at = |i: usize, from: i64| from.checked_add(step.checked_mul(i as i64)?);
    if start.bytes().all(|b| b.is_ascii_alphabetic()) {
        let r = at(i, letters_to_number(start))?;
        if r < 1 {
            return None;
        }
        let l = number_to_letters(r);
        return Some(if start.chars().all(|c| c.is_ascii_lowercase()) { l.to_lowercase() } else { l });
    }
    let d: i64 = start.parse().ok()?;
    // Sans largeur : zéros calés sur le plus grand nombre de la série.
    let digits = |v: i64| v.unsigned_abs().to_string().len();
    let width = if width == 0 { digits(d).max(digits(at(count.saturating_sub(1), d)?)) } else { width.min(64) };
    let v = at(i, d)?;
    Some(format!("{}{:0width$}", if v < 0 { "-" } else { "" }, v.unsigned_abs()))
}

/// Date selon `fmt` : Y y M D h m s, le reste tel quel.
fn stamp(fmt: &str, d: Local) -> String {
    let mut o = String::new();
    for c in fmt.chars() {
        match c {
            'Y' => o += &d.y.to_string(),
            'y' => o += &format!("{:02}", d.y % 100),
            'M' => o += &format!("{:02}", d.mo),
            'D' => o += &format!("{:02}", d.d),
            'h' => o += &format!("{:02}", d.h),
            'm' => o += &format!("{:02}", d.mi),
            's' => o += &format!("{:02}", d.s),
            c => o.push(c),
        }
    }
    o
}

fn token(spec: &str, f: &Item, i: usize, count: usize, note: &mut Option<&'static str>) -> Option<String> {
    let c = spec.chars().next()?;
    let rest = &spec[c.len_utf8()..];
    match c {
        'N' => return slice(&f.base, rest),
        'E' => return slice(&f.ext, rest),
        'e' => return slice(&f.ext.to_lowercase(), rest),
        'C' => return counter(rest, i, count),
        _ => {}
    }
    if let Some((of, fmt)) = spec.split_once(':') {
        return Some(stamp(fmt, match of {
            "prise" => f.meta.taken.unwrap_or_else(|| {
                *note = Some(tr!("file date"));
                local(f.mtime)
            }),
            "fichier" => local(f.mtime),
            "jour" => local(crate::index::now() as i64),
            _ => return None,
        }));
    }
    let m = &f.meta;
    let said = match spec {
        "appareil" => &m.camera,
        "objectif" => &m.lens,
        "artiste" => &m.artist,
        "titre" => &m.title,
        "album" => &m.album,
        "piste" => &m.track,
        _ => "-",
    };
    if said.is_empty() || (matches!(spec, "W" | "H") && m.dim.is_none()) {
        *note = Some(tr!("missing info"));
    }
    if said != "-" {
        return Some(said.into());
    }
    let d = local(f.mtime);
    Some(match spec {
        "P" => f.dir_name.clone(),
        "W" => m.dim.map_or(String::new(), |d| d.0.to_string()),
        "H" => m.dim.map_or(String::new(), |d| d.1.to_string()),
        "Y" | "y" | "M" | "D" | "h" | "m" | "s" => stamp(spec, d),
        _ => return None,
    })
}

const SEP: [char; 3] = [' ', '_', '-'];

/// Les `[…]` de l'expression, en octets, et s'ils ont un sens.
pub fn tokens(expr: &str) -> Vec<(std::ops::Range<usize>, bool)> {
    let (mut v, mut at) = (vec![], 0);
    let f = Item::new("/d/a.b".into(), 0, false);
    while let Some(k) = expr[at..].find('[').map(|k| at + k) {
        let Some(j) = expr[k..].find(']').map(|j| k + j) else { break };
        v.push((k..j + 1, token(&expr[k + 1..j], &f, 0, 1, &mut None).is_some()));
        at = j + 1;
    }
    v
}

pub fn expand(expr: &str, f: &Item, i: usize, count: usize, note: &mut Option<&'static str>) -> String {
    // Sans extension, le point qui la précède n'a pas lieu d'être.
    let bare;
    let expr = if f.ext.is_empty() {
        bare = expr.replace(".[E]", "").replace(".[e]", "");
        bare.as_str()
    } else {
        expr
    };
    let mut out = String::new();
    let mut s = expr;
    while let Some(k) = s.find('[') {
        out.push_str(&s[..k]);
        let Some(j) = s[k..].find(']') else {
            s = &s[k..];
            break;
        };
        let spec = &s[k + 1..k + j];
        match token(spec, f, i, count, note) {
            // Info absente : le séparateur qui l'accompagne part avec elle.
            Some(v) if v.is_empty() && spec.len() > 1 && spec.bytes().all(|b| b.is_ascii_lowercase()) => {
                out.truncate(out.trim_end_matches(SEP).len());
                if out.is_empty() {
                    s = &s[k + j + 1..];
                    s = s.trim_start_matches(SEP);
                    continue;
                }
            }
            Some(v) => out.push_str(&v),
            None => out.push_str(&s[k..=k + j]), // jeton inconnu : laissé visible
        }
        s = &s[k + j + 1..];
    }
    out + s
}

fn apply_case(s: String, case: Case) -> String {
    let cut = s.rfind('.').filter(|i| *i > 0).unwrap_or(s.len());
    let (h, t) = s.split_at(cut);
    let h = match case {
        Case::Keep => return s,
        Case::Upper => h.to_uppercase(),
        Case::Lower => h.to_lowercase(),
        Case::Title => {
            let mut prev = false;
            let mut o = String::new();
            for c in h.to_lowercase().chars() {
                if prev { o.push(c) } else { o.extend(c.to_uppercase()) }
                prev = c.is_alphanumeric();
            }
            o
        }
        Case::First => {
            let l = h.to_lowercase();
            let k = l.find(char::is_alphabetic).unwrap_or(l.len());
            let n = l[k..].chars().next().map_or(0, char::len_utf8);
            format!("{}{}{}", &l[..k], l[k..k + n].to_uppercase(), &l[k + n..])
        }
    };
    h + t
}

/// Sans accents ni ligatures, casse gardée. Seuls les accents latins partent.
fn unaccent(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let mut o = String::new();
    for c in s.nfd().filter(|c| !('\u{300}'..='\u{36f}').contains(c)) {
        match c {
            'œ' => o += "oe",
            'Œ' => o += "OE",
            'æ' => o += "ae",
            'Æ' => o += "AE",
            'ß' => o += "ss",
            'ø' => o.push('o'),
            'Ø' => o.push('O'),
            'ł' => o.push('l'),
            'Ł' => o.push('L'),
            c => o.push(c),
        }
    }
    o.nfc().collect()
}

fn clean(mut s: String, r: &Rule) -> String {
    if r.low_ext {
        let e = split_ext(&s).1.len();
        let k = s.len() - e;
        s = format!("{}{}", &s[..k], s[k..].to_lowercase());
    }
    if r.plain {
        s = unaccent(&s);
    }
    if r.under { s.trim().replace(char::is_whitespace, "_") } else { s }
}

/// `$1` suivi d'une lettre ou d'un chiffre serait lu `$1x` par la crate regex.
fn js_replacement(s: &str) -> String {
    let mut o = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '$' && it.peek().is_some_and(|c| c.is_ascii_digit()) {
            let mut n = String::new();
            while n.len() < 2 && it.peek().is_some_and(|c| c.is_ascii_digit()) {
                n.push(it.next().unwrap());
            }
            o += &format!("${{{n}}}");
        } else if c == '$' && it.peek() == Some(&'&') {
            it.next();
            o += "${0}";
        } else if c == '$' {
            o += "$$";
        } else {
            o.push(c);
        }
    }
    o
}

/// `present` : tout ce qui existe déjà dans les dossiers concernés.
pub fn compute(items: &[Item], r: &Rule, present: &FxHashSet<PathBuf>) -> Result<Vec<Row>, String> {
    let re = if r.regex && !r.find.is_empty() {
        Some(regex::Regex::new(&r.find).map_err(|_| tr!("Invalid regular expression").to_string())?)
    } else {
        None
    };
    let with = js_replacement(&r.with);
    let mut notes = vec![None; items.len()];
    let raws: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let s = expand(&r.expr, f, i, items.len(), &mut notes[i]);
            let s = match &re {
                Some(re) => re.replace_all(&s, with.as_str()).into_owned(),
                None if r.find.is_empty() => s,
                None => s.replace(&r.find, &r.with),
            };
            clean(apply_case(s, r.case), r).trim().to_string()
        })
        .collect();
    let mut rows = settle(items, raws, present, r.apart);
    rows.iter_mut().zip(notes).for_each(|(r, n)| r.note = n);
    Ok(rows)
}

/// Vérifie les noms voulus, dans l'ordre : interdits, doublons, places prises.
pub fn settle(items: &[Item], raws: Vec<String>, present: &FxHashSet<PathBuf>, apart: bool) -> Vec<Row> {
    // Un fichier de la sélection qui bouge libère sa place ; un qui ne bouge
    // pas la tient, exactement comme un fichier extérieur.
    let leaving: FxHashSet<&Path> = items.iter().zip(&raws).filter(|(f, n)| f.name != **n).map(|(f, _)| f.path.as_path()).collect();
    let own: FxHashSet<&Path> = items.iter().map(|f| f.path.as_path()).collect();
    let mut seen: FxHashSet<PathBuf> = Default::default();
    items
        .iter()
        .zip(raws)
        .map(|(f, n)| {
            let still = n == f.name;
            let mut row = Row { changed: !still, error: None, shifted: false, note: None, after: n };
            row.error = match row.after.as_str() {
                "" => Some(tr!("empty name")),
                s if s.contains('/') => Some(tr!("“/” not allowed")),
                "." | ".." => Some(tr!("reserved name")),
                s if s.len() > 255 => Some(tr!("name too long")),
                _ => None,
            };
            let mut key = f.dir.join(&row.after);
            if row.error.is_none() && !still {
                let taken = |p: &Path| seen.contains(p) || ((present.contains(p) || own.contains(p)) && !leaving.contains(p));
                if seen.contains(&key) && !apart {
                    row.error = Some(tr!("duplicate"));
                } else if taken(&key) {
                    let (h, e) = split_ext(&row.after);
                    let free = (1..=999)
                        .map(|k| if e.is_empty() { format!("{h}_{k}") } else { format!("{h}_{k}.{e}") })
                        .find(|c| !taken(&f.dir.join(c)));
                    match free {
                        Some(c) => {
                            key = f.dir.join(&c);
                            row.after = c;
                            row.shifted = true;
                        }
                        None => row.error = Some(tr!("no free name")),
                    }
                }
            }
            if !still {
                seen.insert(key);
            }
            row.changed = row.after != f.name;
            row
        })
        .collect()
}

pub fn present_in(items: &[Item]) -> FxHashSet<PathBuf> {
    let dirs: FxHashSet<&Path> = items.iter().map(|f| f.dir.as_path()).collect();
    dirs.into_iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().map(|e| e.path()).collect()
}

/// Applique le plan. Jamais dans l'ordre : à chaque tour on ne bouge que ce dont
/// la cible est libre ; ce qui reste sans progrès est un cycle (a→b, b→a), qu'un
/// nom temporaire dénoue. Rend les couples (ancien, nouveau) effectués.
pub fn apply(plan: Vec<(PathBuf, PathBuf)>) -> (Vec<(PathBuf, PathBuf)>, Option<String>) {
    let mut left: Vec<(PathBuf, PathBuf, PathBuf)> =
        plan.into_iter().filter(|(a, b)| a != b).map(|(a, b)| (a.clone(), a, b)).collect();
    let mut done = Vec::new();
    let mut parked = 0;
    while !left.is_empty() {
        let mut again = Vec::new();
        let before = left.len();
        for i in 0..left.len() {
            let (orig, cur, dst) = left[i].clone();
            match crate::ops::rename_noreplace(&cur, &dst) {
                Ok(()) => done.push((orig, dst)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => again.push((orig, cur, dst)),
                Err(e) => {
                    let msg = tr!("{}: {}", orig.display(), crate::ops::explain(&e));
                    again.push((orig, cur, dst));
                    again.extend_from_slice(&left[i + 1..]);
                    unpark(&again);
                    return (done, Some(msg));
                }
            }
        }
        let sources: FxHashMap<&PathBuf, usize> = again.iter().enumerate().map(|(i, t)| (&t.1, i)).collect();
        if again.len() == before {
            // Cible tenue par un étranger : le disque a changé depuis l'aperçu.
            let Some(i) = again.iter().position(|t| sources.contains_key(&t.2)) else {
                unpark(&again);
                return (done, Some(tr!("{} already exists", again[0].2.display())));
            };
            parked += 1;
            let t = again[i].1.with_file_name(format!(".multirename.{}.{parked}", std::process::id()));
            if let Err(e) = crate::ops::rename_noreplace(&again[i].1, &t) {
                unpark(&again);
                return (done, Some(crate::ops::explain(&e)));
            }
            again[i].1 = t;
        }
        left = again;
    }
    (done, None)
}

/// En cas d'abandon, aucun fichier ne reste sous un nom temporaire.
fn unpark(left: &[(PathBuf, PathBuf, PathBuf)]) {
    for (orig, cur, _) in left.iter().filter(|(o, c, _)| o != c) {
        if crate::ops::rename_noreplace(cur, orig).is_err() {
            let _ = crate::ops::rename_noreplace(cur, &crate::ops::free_name(orig));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: &str = "/home/user/Photos";

    fn f_in(name: &str, dir: &str) -> Item {
        // 25/12/2026 09:07:03, heure locale.
        let mtime = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            (tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (126, 11, 25, 9, 7, 3, -1);
            libc::mktime(&mut tm)
        };
        Item::new(Path::new(dir).join(name), mtime, false)
    }
    fn f(name: &str) -> Item {
        f_in(name, D)
    }
    fn go(files: &[Item], r: &Rule, disk: &[&str]) -> Vec<String> {
        let p = disk.iter().map(|n| Path::new(D).join(n)).collect();
        compute(files, r, &p)
            .unwrap()
            .into_iter()
            .map(|r| format!("{}{}{}", r.after, r.error.map_or(String::new(), |e| format!(" <{e}>")), if r.shifted { " *" } else { "" }))
            .collect()
    }
    fn ex(files: &[Item], expr: &str, want: &[&str]) {
        assert_eq!(go(files, &Rule { expr: expr.into(), ..Default::default() }, &[]), want, "{expr}");
    }
    fn photos() -> Vec<Item> {
        vec![f("IMG_0007.jpg"), f("IMG_0042.JPG"), f("note.txt")]
    }

    #[test]
    fn jetons_et_tranches() {
        let p = photos();
        for (e, w) in [
            ("[N].[E]", ["IMG_0007.jpg", "IMG_0042.JPG", "note.txt"]),
            ("[N]", ["IMG_0007", "IMG_0042", "note"]),
            ("[P]-[N].[E]", ["Photos-IMG_0007.jpg", "Photos-IMG_0042.JPG", "Photos-note.txt"]),
            ("[N1:3].[E]", ["IMG.jpg", "IMG.JPG", "not.txt"]),
            ("[N5].[E]", ["0.jpg", "0.JPG", ".txt"]),
            ("[N5:].[E]", ["0007.jpg", "0042.JPG", ".txt"]),
            ("[N:3].[E]", ["IMG.jpg", "IMG.JPG", "not.txt"]),
            ("[N-3:].[E]", ["007.jpg", "042.JPG", "ote.txt"]),
            ("[N2-4].[E]", ["MG_.jpg", "MG_.JPG", "ote.txt"]),
            ("[N].[E1:1]", ["IMG_0007.j", "IMG_0042.J", "note.t"]),
            ("[Z]-[N]", ["[Z]-IMG_0007", "[Z]-IMG_0042", "[Z]-note"]),
            ("[N].[e]", ["IMG_0007.jpg", "IMG_0042.jpg", "note.txt"]),
            ("[N].[e1:2]", ["IMG_0007.jp", "IMG_0042.jp", "note.tx"]),
        ] {
            ex(&p, e, &w);
        }
        ex(&[f("a.txt")], "[N", &["[N"]);
        for (e, w) in [
            ("[N:]", "abcdefgh"), ("[N5:]", "efgh"), ("[N:5]", "abcde"), ("[N-4:]", "efgh"), ("[N:-4]", "abcde"),
            ("[N-1:]", "h"), ("[N:-1]", "abcdefgh"), ("[N-4:-2]", "efg"), ("[E-3:]", "txt"),
        ] {
            ex(&[f("abcdefgh.txt")], e, &[w]);
        }
    }

    #[test]
    fn compteurs() {
        let p = photos();
        for (e, w) in [
            ("p[C].[E]", ["p1.jpg", "p2.JPG", "p3.txt"]),
            ("p[C:8:1].[E]", ["p08.jpg", "p09.JPG", "p10.txt"]),
            ("p[C:1:10].[E]", ["p01.jpg", "p11.JPG", "p21.txt"]),
            ("p[C:1:1:4].[E]", ["p0001.jpg", "p0002.JPG", "p0003.txt"]),
            ("p[C5].[E]", ["p5.jpg", "p6.JPG", "p7.txt"]),
            ("[C:A].[E]", ["A.jpg", "B.JPG", "C.txt"]),
            ("[C:Z].[E]", ["Z.jpg", "AA.JPG", "AB.txt"]),
            ("[C:AZ].[E]", ["AZ.jpg", "BA.JPG", "BB.txt"]),
            ("[C:a:2].[E]", ["a.jpg", "c.JPG", "e.txt"]),
            ("[C:A:1:3].[E]", ["A.jpg", "B.JPG", "C.txt"]),
            ("[C:A:-1].[E]", ["A.jpg", "[C:A:-1].JPG", "[C:A:-1].txt"]),
        ] {
            ex(&p, e, &w);
        }
        for n in 1..=1000 {
            assert_eq!(letters_to_number(&number_to_letters(n)), n);
        }
        assert_eq!(counter(":999999999999999999999", 0, 3), None);
    }

    #[test]
    fn dates_et_images() {
        let p = photos();
        ex(&p, "[Y][M][D]-[C].[E]", &["20261225-1.jpg", "20261225-2.JPG", "20261225-3.txt"]);
        ex(&p, "[y]_[h][m][s]-[C].[E]", &["26_090703-1.jpg", "26_090703-2.JPG", "26_090703-3.txt"]);
        ex(&p[..1], "[M]-[m].[E]", &["12-07.jpg"]);
        ex(&p[..1], "[YMD].[E]", &["[YMD].jpg"]);
        let mut a = f("a.jpg");
        a.meta.dim = Some((1920, 1080));
        ex(&[a, f("note.txt")], "[N]-[W]x[H].[e]", &["a-1920x1080.jpg", "note-x.txt"]);
        ex(&[f("note.txt")], "[W][H]", &[" <nom vide>"]);
        ex(&[Item::new("/d/my.folder".into(), 0, true)], "[N]-[E]x", &["my.folder-x"]);
        ex(&[Item::new("/d/Documents".into(), 0, true), Item::new("/d/Makefile".into(), 0, false)], "[N].[E]", &["Documents", "Makefile"]);
    }

    #[test]
    fn prise_de_vue_et_nettoyage() {
        let mut a = f("a.JPG");
        a.meta.taken = Some(Local { y: 2024, mo: 7, d: 14, h: 15, mi: 32, s: 9 });
        a.meta.camera = "EOS R6".into();
        let e = |x: &str| Rule { expr: x.into(), ..Default::default() };
        let v = [a.clone(), f("b.jpg")];
        ex(&v, "[prise:Y-M-D_hms]_[appareil].[E]", &["2024-07-14_153209_EOS R6.JPG", "2026-12-25_090703.jpg"]);
        ex(&v[1..], "[artiste] - [N]_[titre]_[album].[E]", &["b.jpg"]);
        ex(&v[..1], "[fichier:D-M-y] [autre:Y] [titre]", &["25-12-26 [autre:Y]"]);
        let notes = |x: &str| compute(&v, &e(x), &Default::default()).unwrap().iter().map(|r| r.note).collect::<Vec<_>>();
        assert_eq!(notes("[prise:Y]"), [None, Some("date du fichier")]);
        assert_eq!(notes("[appareil][C]"), [None, Some("info absente")]);
        assert_eq!(notes("[N]"), [None, None]);
        // Rafale : même seconde, donc même nom, départagé.
        let r = Rule { apart: true, ..e("[prise:Y].[e]") };
        assert_eq!(go(&[a.clone(), a.clone(), a], &r, &["2024_1.jpg"]), ["2024.jpg", "2024_2.jpg *", "2024_3.jpg *"]);
        let r = Rule { low_ext: true, plain: true, under: true, ..Default::default() };
        assert_eq!(go(&[f("Été à Nœux.JPG"), f("が 한 e\u{301}.TXT"), f(".Bashrc")], &r, &[]), ["Ete_a_Noeux.jpg", "が_한_e.txt", ".Bashrc"]);
        assert_eq!(go(&[f("12 ÉTÉ Au Lac.txt")], &Rule { case: Case::First, ..Default::default() }, &[]), ["12 Été au lac.txt"]);
        assert_eq!(tokens("a[N]é[zz][C:1]["), [(1..4, true), (6..10, false), (10..15, true)]);
    }

    #[test]
    fn casse_et_remplacement() {
        let p = photos();
        let case = |c| Rule { case: c, ..Default::default() };
        assert_eq!(go(&p, &case(Case::Upper), &[]), ["IMG_0007.jpg", "IMG_0042.JPG", "NOTE.txt"]);
        assert_eq!(go(&p, &case(Case::Lower), &[]), ["img_0007.jpg", "img_0042.JPG", "note.txt"]);
        assert_eq!(go(&[f("LA MAISON DU CAFÉ.txt"), f("rue de l-église.md")], &case(Case::Title), &[]), ["La Maison Du Café.txt", "Rue De L-Église.md"]);
        let rep = |a: &str, b: &str, regex| Rule { find: a.into(), with: b.into(), regex, ..Default::default() };
        assert_eq!(go(&p, &rep("IMG_", "photo-", false), &[]), ["photo-0007.jpg", "photo-0042.JPG", "note.txt"]);
        assert_eq!(go(&p, &rep(".", "_", false), &[]), ["IMG_0007_jpg", "IMG_0042_JPG", "note_txt"]);
        assert_eq!(go(&p, &rep("^IMG_(\\d+)", "p$1x", true), &[]), ["p0007x.jpg", "p0042x.JPG", "note.txt"]);
        assert!(compute(&p, &rep("(", "", true), &Default::default()).is_err());
    }

    #[test]
    fn collisions() {
        let e = |x: &str| Rule { expr: x.into(), ..Default::default() };
        assert_eq!(go(&[f("a.txt"), f("b.txt")], &e("x.txt"), &[]), ["x.txt", "x.txt <doublon>"]);
        assert_eq!(go(&[f_in("a.txt", "/d1"), f_in("b.txt", "/d2")], &e("x.txt"), &[]), ["x.txt", "x.txt"]);
        assert_eq!(go(&[f("a.txt")], &e("sub/[N]"), &[]), ["sub/a <« / » interdit>"]);
        assert_eq!(go(&[f("a.txt")], &e("  [N].[E]  "), &[]), ["a.txt"]);
        assert_eq!(go(&[f("a.txt")], &e("photo.jpg"), &["photo.jpg", "photo_1.jpg"]), ["photo_2.jpg *"]);
        assert_eq!(go(&[f("a.txt")], &e("notes.tar.gz"), &["notes.tar.gz"]), ["notes.tar_1.gz *"]);
        assert_eq!(go(&[f("a.txt")], &e(".bashrc"), &[".bashrc"]), [".bashrc_1 *"]);
        assert_eq!(go(&[f("b.txt"), f("a.txt")], &e("[C:1:1].txt"), &["a.txt", "b.txt"]), ["1.txt", "2.txt"]);
        assert_eq!(go(&[f("keep.txt"), f("other.txt")], &e("keep.txt"), &["keep.txt", "other.txt"]), ["keep.txt", "keep_1.txt *"]);
        assert_eq!(go(&[f("a.txt"), f("b.txt")], &e("photo.jpg"), &["photo.jpg"]), ["photo_1.jpg *", "photo_2.jpg *"]);
    }

    #[test]
    fn rotation_sur_disque() {
        let d = std::env::temp_dir().join(format!("ac-ren-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = |i: usize| d.join(format!("f{i}"));
        for i in 0..5 {
            std::fs::write(p(i), i.to_string()).unwrap();
        }
        let (done, err) = apply((0..5).map(|i| (p(i), p((i + 1) % 5))).collect());
        assert_eq!((done.len(), err), (5, None));
        for i in 0..5 {
            assert_eq!(std::fs::read_to_string(p((i + 1) % 5)).unwrap(), i.to_string());
        }
        // Un étranger tient la place : refus, rien d'écrasé, aucun temporaire.
        std::fs::write(d.join("x"), "x").unwrap();
        let (_, err) = apply(vec![(p(0), d.join("x"))]);
        assert!(err.is_some());
        assert_eq!(std::fs::read_to_string(d.join("x")).unwrap(), "x");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 6);
        std::fs::remove_dir_all(d).unwrap();
    }
}
