//! Ce que partagent les documents bureautiques : un zip de fichiers XML.
//!
//! Le XML est lu sur place, sans arbre ni copie : ces fichiers viennent de
//! logiciels, et font parfois des dizaines de mégaoctets.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

pub struct Tag<'a> {
    /// Sans son préfixe : certains logiciels écrivent « x:row ».
    pub name: &'a [u8],
    pub attrs: &'a [u8],
    pub close: bool,
    pub empty: bool,
}

pub struct Xml<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Xml<'a> {
    pub fn new(b: &'a [u8]) -> Xml<'a> {
        Xml { b, at: 0 }
    }

    /// Texte jusqu'à la prochaine balise.
    pub fn text(&self) -> &'a [u8] {
        let r = &self.b[self.at..];
        &r[..memchr::memchr(b'<', r).unwrap_or(r.len())]
    }
}

impl<'a> Iterator for Xml<'a> {
    type Item = Tag<'a>;
    fn next(&mut self) -> Option<Tag<'a>> {
        loop {
            let from = self.at + memchr::memchr(b'<', &self.b[self.at..])? + 1;
            let mut end = from;
            // Un « > » entre guillemets ne ferme rien.
            loop {
                end += memchr::memchr3(b'>', b'"', b'\'', self.b.get(end..)?)?;
                match self.b[end] {
                    b'>' => break,
                    q => end += 2 + memchr::memchr(q, &self.b[end + 1..])?,
                }
            }
            self.at = end + 1;
            let mut s = &self.b[from..end];
            if matches!(s.first(), None | Some(b'!' | b'?')) {
                continue;
            }
            let close = s[0] == b'/';
            let empty = s.ends_with(b"/") && !close;
            s = &s[close as usize..s.len() - empty as usize];
            let n = s.iter().position(u8::is_ascii_whitespace).unwrap_or(s.len());
            let (name, attrs) = s.split_at(n);
            let name = &name[memchr::memchr(b':', name).map_or(0, |i| i + 1)..];
            return Some(Tag { name, attrs, close, empty });
        }
    }
}

/// Les attributs d'une balise, un par un.
pub fn attrs(mut s: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        s = s.trim_ascii_start();
        let eq = memchr::memchr(b'=', s)?;
        let k = s[..eq].trim_ascii_end();
        let r = s[eq + 1..].trim_ascii_start();
        let (q, r) = r.split_first()?;
        let end = memchr::memchr(*q, r)?;
        s = &r[end + 1..];
        Some((k, &r[..end]))
    })
}

pub fn attr<'a>(s: &'a [u8], k: &str) -> Option<&'a [u8]> {
    attrs(s).find(|a| a.0 == k.as_bytes()).map(|a| a.1)
}

pub fn int(b: &[u8]) -> Option<usize> {
    (!b.is_empty() && b.len() < 12).then(|| b.iter().try_fold(0usize, |n, c| c.is_ascii_digit().then(|| n * 10 + (c - b'0') as usize)))?
}

pub fn yes(b: Option<&[u8]>) -> bool {
    matches!(b, Some(b"1" | b"true"))
}

/// Ajoute un texte XML, entités comprises.
pub fn decode(b: &[u8], out: &mut String) {
    let s = String::from_utf8_lossy(b);
    let mut r = &*s;
    while let Some(i) = r.find('&') {
        out.push_str(&r[..i]);
        r = &r[i..];
        let Some(end) = r.bytes().take(12).position(|c| c == b';') else {
            out.push('&');
            r = &r[1..];
            continue;
        };
        let e = &r[1..end];
        let c = match e {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => e.strip_prefix('#').and_then(|n| n.strip_prefix(['x', 'X']).map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok())).and_then(char::from_u32),
        };
        match c {
            Some(c) => out.push(c),
            None => out.push_str(&r[..=end]),
        }
        r = &r[end + 1..];
    }
    out.push_str(r);
}

pub fn string(b: &[u8]) -> String {
    let mut s = String::new();
    decode(b, &mut s);
    s
}

/// Attribut quel que soit son préfixe : « w:val » comme « val ».
pub fn near<'a>(s: &'a [u8], k: &str) -> Option<&'a [u8]> {
    attrs(s).find(|a| a.0.strip_suffix(k.as_bytes()).is_some_and(|p| p.is_empty() || p.ends_with(b":"))).map(|a| a.1)
}

pub type Zip = zip::ZipArchive<BufReader<File>>;

pub fn unzip(p: &Path) -> Option<Zip> {
    zip::ZipArchive::new(BufReader::with_capacity(64 << 10, File::open(p).ok()?)).ok()
}

/// Un fichier du classeur, en entier : seulement les petits.
pub fn part(z: &mut Zip, name: &str) -> Option<Vec<u8>> {
    let mut b = vec![];
    z.by_name(name).ok()?.take(64 << 20).read_to_end(&mut b).ok()?;
    Some(b)
}

/// Liens d'un fichier vers d'autres : identifiant, genre, chemin complet.
pub fn links(z: &mut Zip, of: &str) -> Vec<(String, String, String)> {
    let (dir, name) = of.rsplit_once('/').unwrap_or(("", of));
    let rels = if dir.is_empty() { format!("_rels/{name}.rels") } else { format!("{dir}/_rels/{name}.rels") };
    let b = part(z, &rels).unwrap_or_default();
    Xml::new(&b)
        .filter(|t| t.name == b"Relationship" && !t.close)
        .filter_map(|t| {
            let get = |k| attr(t.attrs, k).map(string);
            let to = get("Target")?;
            let to = crate::util::normalize(&Path::new("/").join(dir).join(to)).to_string_lossy().trim_start_matches('/').to_string();
            Some((get("Id")?, get("Type")?.rsplit('/').next()?.into(), to))
        })
        .collect()
}

/// Document chiffré : Office le range dans un autre conteneur.
pub fn locked(p: &Path) -> bool {
    let mut b = [0; 8];
    File::open(p).and_then(|mut f| f.read_exact(&mut b)).is_ok() && b == *b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"
}
