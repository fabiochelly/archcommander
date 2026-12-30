//! Petits utilitaires : formats, comparaison naturelle, échappement shell.

use i18n::tr;
use std::cmp::Ordering;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// `\040` → espace, etc. (format de /proc/self/mountinfo et de mtree).
pub fn unescape_octal(s: &str) -> PathBuf {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push(((b[i + 1] - b'0') << 6) | ((b[i + 2] - b'0') << 3) | (b[i + 3] - b'0'));
            i += 4;
        } else if b[i] == b'\\' && i + 1 < b.len() && b[i + 1] == b'\\' {
            out.push(b'\\');
            i += 2;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    PathBuf::from(OsString::from_vec(out))
}

/// 1234567 → « 1,2 Mo » (base 1024, comme Total Commander).
pub fn human(n: u64) -> String {
    if n < 1024 {
        return tr!("{n} B");
    }
    let (mut v, mut i) = (n as f64, 0);
    while v >= 999.5 && i < 5 {
        v /= 1024.0;
        i += 1;
    }
    let unit = match i {
        1 => tr!("KB"),
        2 => tr!("MB"),
        3 => tr!("GB"),
        4 => tr!("TB"),
        _ => tr!("PB"),
    };
    if v < 9.95 {
        i18n::decimal(format!("{v:.1} ")) + unit
    } else {
        format!("{v:.0} {unit}")
    }
}

/// 1234567 → « 1 234 567 », ou « 1,234,567 » selon la langue.
pub fn thousands(n: u64) -> String {
    let (s, sep) = (n.to_string(), i18n::thousands());
    let mut o = String::with_capacity(s.len() * 2);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            o.push_str(sep);
        }
        o.push(c);
    }
    o
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Local {
    pub y: i32,
    pub mo: i32,
    pub d: i32,
    pub h: i32,
    pub mi: i32,
    pub s: i32,
}

pub fn local(t: i64) -> Local {
    // SAFETY : localtime_r n'écrit que dans la structure fournie.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let tt = t as libc::time_t;
        libc::localtime_r(&tt, &mut tm);
        Local { y: tm.tm_year + 1900, mo: tm.tm_mon + 1, d: tm.tm_mday, h: tm.tm_hour, mi: tm.tm_min, s: tm.tm_sec }
    }
}

pub fn date(t: i64) -> String {
    if t == 0 {
        return String::new();
    }
    let l = local(t);
    tr!("{y}-{mo:02}-{d:02} {h:02}:{mi:02}", y = l.y, mo = l.mo, d = l.d, h = l.h, mi = l.mi)
}

pub fn duration(s: f64) -> String {
    let s = s.max(0.0) as u64;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min {:02} s", s / 60, s % 60),
        _ => format!("{} h {:02} min", s / 3600, s / 60 % 60),
    }
}

/// Comparaison naturelle, insensible à la casse, sans allocation :
/// « img2 » avant « img10 ».
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.as_bytes(), b.as_bytes());
    loop {
        match (x.first(), y.first()) {
            (None, None) => return a.cmp(b),
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let num = |s: &[u8]| {
                    let z = s.iter().take_while(|c| **c == b'0').count();
                    let n = s[z..].iter().take_while(|c| c.is_ascii_digit()).count();
                    (z, n)
                };
                let ((za, na), (zb, nb)) = (num(x), num(y));
                let o = na.cmp(&nb).then_with(|| x[za..za + na].cmp(&y[zb..zb + nb]));
                if o != Ordering::Equal {
                    return o;
                }
                x = &x[za + na..];
                y = &y[zb + nb..];
            }
            (Some(c), Some(d)) if c.is_ascii() && d.is_ascii() => {
                let o = c.to_ascii_lowercase().cmp(&d.to_ascii_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x = &x[1..];
                y = &y[1..];
            }
            _ => {
                // Hors ASCII : on compare caractère par caractère, accents repliés.
                let next = |s: &[u8]| {
                    // Toujours au début d'un caractère : son premier octet dit sa longueur.
                    let len = match s[0] { 0..0x80 => 1, 0x80..0xe0 => 2, 0xe0..0xf0 => 3, _ => 4 }.min(s.len());
                    let c = std::str::from_utf8(&s[..len]).ok().and_then(|t| t.chars().next());
                    (fold(c.unwrap_or('\u{fffd}')), len)
                };
                let ((ca, la), (cb, lb)) = (next(x), next(y));
                if ca != cb {
                    return ca.cmp(&cb);
                }
                x = &x[la..];
                y = &y[lb..];
            }
        }
    }
}

/// Minuscule sans accent (latin courant).
pub fn fold(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        _ => c,
    }
}

/// Texte sans casse ni accents, pour comparer. Un « é » peut être un caractère
/// ou deux (e + accent, écrit par macOS et des archives) : les deux donnent « e ».
pub fn folded(s: &str) -> String {
    use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(s.len());
    for c in s.nfkd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase) {
        match c {
            'œ' => out.push_str("oe"),
            'æ' => out.push_str("ae"),
            'ß' => out.push_str("ss"),
            'ø' => out.push('o'),
            'ł' => out.push('l'),
            // Apostrophe et tirets typographiques, qu'on tape rarement.
            '’' => out.push('\''),
            '‑' | '–' | '‐' => out.push('-'),
            '\u{307}' => {}
            _ => out.push(c),
        }
    }
    out
}

/// Coupe « nom.ext » ; un nom caché (`.bashrc`) n'a pas d'extension.
pub fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i + 1..]),
        _ => (name, ""),
    }
}

pub fn quote(p: &Path) -> OsString {
    let mut v = vec![b'\''];
    for &b in p.as_os_str().as_bytes() {
        if b == b'\'' {
            v.extend_from_slice(b"'\\''");
        } else {
            v.push(b);
        }
    }
    v.push(b'\'');
    OsString::from_vec(v)
}

pub fn quote_all(ps: &[PathBuf]) -> OsString {
    let mut o = OsString::new();
    for (i, p) in ps.iter().enumerate() {
        if i > 0 {
            o.push(" ");
        }
        o.push(quote(p));
    }
    o
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())
}

pub fn expand_tilde(s: &str) -> PathBuf {
    if s == "~" {
        home()
    } else if let Some(r) = s.strip_prefix("~/") {
        home().join(r)
    } else {
        crate::net::from_address(s).unwrap_or_else(|| s.into())
    }
}

/// Le chemin tel qu'on l'affiche et qu'on le retape : `expand_tilde` le relit.
pub fn tilde(p: &Path) -> String {
    if let Some(s) = crate::net::shown(p).or_else(|| crate::places::shown(p)) {
        return s;
    }
    match p.strip_prefix(home()) {
        Ok(r) if r.as_os_str().is_empty() => "~".into(),
        Ok(r) => format!("~/{}", r.display()),
        _ => p.display().to_string(),
    }
}

/// Résout `.` et `..` sans toucher au disque.
pub fn normalize(p: &Path) -> PathBuf {
    let mut o = PathBuf::from("/");
    for c in p.components() {
        match c {
            std::path::Component::Normal(n) => o.push(n),
            std::path::Component::ParentDir => {
                o.pop();
            }
            _ => {}
        }
    }
    o
}

/// Fichier laissé par git avec des marques de conflit.
pub fn conflicted(p: &std::path::Path) -> bool {
    let Ok(m) = p.metadata() else { return false };
    m.len() < 16 << 20
        && std::fs::read(p).is_ok_and(|b| {
            let has = |m: &[u8]| b.split(|c| *c == b'\n').any(|l| l.starts_with(m));
            has(b"<<<<<<< ") && has(b">>>>>>> ")
        })
}

/// Cœurs de la machine. `available_parallelism` compte ceux permis à cet
/// instant : 4 au repos sur certains portables, qui en ouvrent 16 ensuite.
pub fn cores() -> usize {
    // SAFETY : simple lecture d'une constante du système.
    let n = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    if n > 0 { n as usize } else { 4 }
}

/// Chemin prêt pour une adresse « file: ».
pub fn uri(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::new();
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { s.push(b as char) } else { s.push_str(&format!("%{b:02X}")) }
    }
    s
}

/// « a%20b » → « a b ».
pub fn percent(b: &[u8]) -> Vec<u8> {
    let (mut o, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = |k: usize| b.get(k).and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                o.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                o.push(c);
                i += 1;
            }
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn naturel() {
        let mut v = vec!["img10", "Img2", "éclair", "zoo", "eau", "img002", "a"];
        v.sort_by(|a, b| natural(a, b));
        assert_eq!(v, ["a", "eau", "éclair", "Img2", "img002", "img10", "zoo"]);
    }

    #[test]
    fn formats() {
        assert_eq!(human(999), "999 o");
        assert_eq!(human(1536), "1,5 Ko");
        assert_eq!(human(1 << 30), "1,0 Go");
        assert_eq!(thousands(1234567), "1\u{a0}234\u{a0}567");
        assert_eq!(unescape_octal("/mnt/a\\040b"), PathBuf::from("/mnt/a b"));
        assert_eq!(quote(Path::new("/a'b")), "'/a'\\''b'");
        assert_eq!(normalize(Path::new("/a/../b/./c")), PathBuf::from("/b/c"));
    }
}
