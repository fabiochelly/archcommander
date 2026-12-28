//! Lecture et tri d'un dossier.

use crate::index::{child_key, path_key, Dir, Key};
use crate::util::{natural, split_ext};
use rustix::fs::{AtFlags, FileType};
#[cfg(not(target_os = "macos"))]
use rustix::fs::{statx, StatxFlags};
use rayon::prelude::*;
use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    /// Nom affichable. Dans une liste de résultats, chemin relatif à la base.
    pub name: String,
    /// Nom brut, seulement s'il n'est pas de l'UTF-8 valide.
    pub raw: Option<OsString>,
    pub is_dir: bool,
    pub link: bool,
    pub broken: bool,
    pub size: u64,
    pub mtime: i64,
    pub btime: i64,
    pub mode: u32,
    /// Taille inconnue (membre de certaines archives).
    pub unknown: bool,
    pub key: Key,
}

impl Entry {
    pub fn os_name(&self) -> &OsStr {
        self.raw.as_deref().unwrap_or(OsStr::new(&self.name))
    }
    pub fn hidden(&self) -> bool {
        self.name.starts_with('.')
    }
    pub fn ext(&self) -> &str {
        if self.is_dir { "" } else { split_ext(&self.name).1 }
    }
    pub fn exec(&self) -> bool {
        !self.is_dir && self.mode & 0o111 != 0
    }
    /// Un vrai dossier, dont la taille récursive a un sens.
    pub fn sizable(&self) -> bool {
        self.is_dir && !self.link
    }
}

fn from_os(name: &OsStr) -> (String, Option<OsString>) {
    match name.to_str() {
        Some(s) => (s.to_owned(), None),
        None => (name.to_string_lossy().into_owned(), Some(name.to_owned())),
    }
}

#[cfg(not(target_os = "macos"))]
fn stat_at(fd: impl std::os::fd::AsFd, name: &OsStr, parent: Key) -> Option<Entry> {
    let want = StatxFlags::BASIC_STATS | StatxFlags::BTIME;
    let mut st = statx(&fd, name, AtFlags::SYMLINK_NOFOLLOW, want).ok()?;
    let link = FileType::from_raw_mode(st.stx_mode as _) == FileType::Symlink;
    let mut broken = false;
    if link {
        match statx(&fd, name, AtFlags::empty(), want) {
            Ok(t) => st = t,
            Err(_) => broken = true,
        }
    }
    let is_dir = !broken && FileType::from_raw_mode(st.stx_mode as _) == FileType::Directory;
    let (n, raw) = from_os(name);
    Some(Entry {
        name: n,
        raw,
        is_dir,
        link,
        broken,
        size: if is_dir { 0 } else { st.stx_size },
        mtime: st.stx_mtime.tv_sec,
        btime: if st.stx_mask & StatxFlags::BTIME.bits() != 0 { st.stx_btime.tv_sec } else { 0 },
        unknown: false,
        mode: st.stx_mode as u32,
        key: if is_dir { name.as_bytes().split(|b| *b == b'/').fold(parent, child_key) } else { 0 },
    })
}

#[cfg(target_os = "macos")]
fn stat_at(fd: impl std::os::fd::AsFd, name: &OsStr, parent: Key) -> Option<Entry> {
    use rustix::fs::statat;
    let mut st = statat(&fd, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
    let link = FileType::from_raw_mode(st.st_mode) == FileType::Symlink;
    let mut broken = false;
    if link {
        match statat(&fd, name, AtFlags::empty()) {
            Ok(t) => st = t,
            Err(_) => broken = true,
        }
    }
    let is_dir = !broken && FileType::from_raw_mode(st.st_mode) == FileType::Directory;
    let (n, raw) = from_os(name);
    Some(Entry {
        name: n,
        raw,
        is_dir,
        link,
        broken,
        size: if is_dir { 0 } else { st.st_size as u64 },
        mtime: st.st_mtime,
        btime: st.st_birthtime,
        unknown: false,
        mode: st.st_mode as u32,
        key: if is_dir { name.as_bytes().split(|b| *b == b'/').fold(parent, child_key) } else { 0 },
    })
}

/// À partir d'ici, répartir le travail rapporte plus qu'il ne coûte.
const MANY: usize = 2000;

pub fn read(dir: &Path) -> std::io::Result<Vec<Entry>> {
    let fd = std::fs::File::open(dir)?;
    let parent = path_key(dir);
    let names = std::fs::read_dir(dir)?.map(|e| e.map(|e| e.file_name())).collect::<std::io::Result<Vec<_>>>()?;
    // Une entrée disparue entre readdir et stat est simplement ignorée.
    if names.len() < MANY {
        return Ok(names.iter().filter_map(|n| stat_at(&fd, n, parent)).collect());
    }
    Ok(names.par_iter().with_min_len(256).filter_map(|n| stat_at(&fd, n, parent)).collect())
}

/// Relit une liste de résultats (chemins relatifs à `base`).
pub fn read_list(base: &Path, rel: &[PathBuf]) -> Vec<Entry> {
    let Ok(fd) = std::fs::File::open(base) else { return vec![] };
    let k = path_key(base);
    rel.iter().filter_map(|r| stat_at(&fd, r.as_os_str(), k)).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Sort {
    Name,
    Ext,
    Size,
    Mtime,
    Btime,
    Random,
    /// Nature du fichier (dossier, image, code…), puis extension.
    Kind,
    /// Nombre de fichiers contenus.
    Count,
}

/// Rend les indices visibles, triés, dossiers en tête.
pub fn arrange(
    es: &[Entry],
    sort: Sort,
    rev: bool,
    hidden: bool,
    filter: &str,
    size_of: impl Fn(Key) -> Option<Dir>,
) -> Vec<u32> {
    let q = crate::fuzzy::Query::new(filter);
    let seen = |i: &u32| hidden || !es[*i as usize].hidden();
    // Pertinence de chaque élément retenu, tant qu'un filtre est posé.
    let mut score: Vec<i32> = vec![];
    let mut v: Vec<u32> = if q.is_empty() {
        (0..es.len() as u32).filter(seen).collect()
    } else {
        score = {
            let one = |e: &Entry| q.score(&e.name).unwrap_or(0);
            if es.len() < MANY { es.iter().map(one).collect() } else { es.par_iter().with_min_len(512).map(one).collect() }
        };
        (0..es.len() as u32).filter(|i| score[*i as usize] > 0 && seen(i)).collect()
    };
    let sizes: Vec<u64> = if sort == Sort::Size {
        es.iter().map(|e| if e.sizable() { size_of(e.key).map_or(0, |d| d.size) } else { e.size }).collect()
    } else {
        vec![]
    };
    let ranks: Vec<u32> = match sort {
        Sort::Kind => es.iter().map(|e| crate::theme::kind(e) as u32).collect(),
        Sort::Count => es.iter().map(|e| if e.sizable() { size_of(e.key).map_or(0, |d| d.files) } else { 0 }).collect(),
        _ => vec![],
    };
    let mix = |i: u32| (i as u64 ^ es.len() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 20;
    let order = |&a: &u32, &b: &u32| {
        let (x, y) = (&es[a as usize], &es[b as usize]);
        // Filtré : le plus proche de la saisie d'abord, puis l'ordre habituel.
        let near = if score.is_empty() { Ordering::Equal } else { score[b as usize].cmp(&score[a as usize]) };
        near.then_with(|| y.is_dir.cmp(&x.is_dir)).then_with(|| {
            let name = || natural(&x.name, &y.name);
            let o = match sort {
                Sort::Name => Ordering::Equal,
                Sort::Ext => natural(x.ext(), y.ext()),
                Sort::Size => sizes[a as usize].cmp(&sizes[b as usize]),
                Sort::Mtime => x.mtime.cmp(&y.mtime),
                Sort::Btime => x.btime.cmp(&y.btime),
                Sort::Kind => ranks[a as usize].cmp(&ranks[b as usize]).then_with(|| natural(x.ext(), y.ext())),
                Sort::Count => ranks[a as usize].cmp(&ranks[b as usize]),
                Sort::Random => mix(a).cmp(&mix(b)),
            };
            match (sort, rev) {
                (Sort::Name, true) => name().reverse(),
                (Sort::Name, false) => name(),
                (_, true) => o.reverse().then_with(name),
                _ => o.then_with(name),
            }
        })
    };
    if v.len() < MANY { v.sort_unstable_by(order) } else { v.par_sort_unstable_by(order) }
    v
}

/// Motif « à la Total Commander » : `*.rs;*.toml|cible*` (exclusions après `|`).
/// Sans joker, un motif est une sous-chaîne, sans casse ni accents.
pub struct Mask {
    yes: Vec<Pat>,
    no: Vec<Pat>,
}

enum Pat {
    Sub(String),
    Glob(globset::GlobMatcher),
}

impl Mask {
    pub fn new(s: &str) -> Self {
        let parse = |s: &str| {
            s.split(';')
                .map(str::trim)
                .filter(|p| !p.is_empty() && *p != "*" && *p != "*.*")
                .map(|p| {
                    let p = crate::util::folded(p);
                    if p.contains(['*', '?', '[']) {
                        if let Ok(g) = globset::GlobBuilder::new(&p).literal_separator(false).build() {
                            return Pat::Glob(g.compile_matcher());
                        }
                    }
                    Pat::Sub(p)
                })
                .collect::<Vec<_>>()
        };
        let (y, n) = s.split_once('|').unwrap_or((s, ""));
        Mask { yes: parse(y), no: parse(n) }
    }
    pub fn matches(&self, name: &str) -> bool {
        if self.yes.is_empty() && self.no.is_empty() {
            return true;
        }
        let n = crate::util::folded(name);
        let hit = |p: &Pat| match p {
            Pat::Sub(s) => n.contains(s.as_str()),
            Pat::Glob(g) => g.is_match(&n),
        };
        (self.yes.is_empty() || self.yes.iter().any(hit)) && !self.no.iter().any(hit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motifs() {
        let m = Mask::new("*.rs;*.toml|cible*");
        assert!(m.matches("main.rs") && m.matches("Cargo.TOML"));
        assert!(!m.matches("cible.rs") && !m.matches("a.txt"));
        assert!(Mask::new("ete").matches("Photos d'Été.jpg"));
        // « é » en un ou deux caractères, dans le nom comme dans la saisie.
        for name in ["Petit déjeuner.jpg", "Petit de\u{301}jeuner.jpg", "PETIT DÉJEUNER"] {
            for typed in ["dej", "déj", "DÉJ", "de\u{301}j"] {
                assert!(crate::util::folded(name).contains(&crate::util::folded(typed)), "{typed} dans {name}");
            }
        }
        assert_eq!(crate::util::folded("Cœur d’Île"), "coeur d'ile");
        assert!(Mask::new("*.*").matches("Makefile"));
    }

    #[test]
    fn tri() {
        let e = |n: &str, d: bool, s: u64| Entry { name: n.into(), is_dir: d, size: s, ..Default::default() };
        let es = [e("b10.txt", false, 5), e("b2.txt", false, 9), e(".cache", true, 0), e("Z", true, 0)];
        let go = |s, r, h| arrange(&es, s, r, h, "", |_| None).iter().map(|&i| es[i as usize].name.clone()).collect::<Vec<_>>();
        assert_eq!(go(Sort::Name, false, false), ["Z", "b2.txt", "b10.txt"]);
        assert_eq!(go(Sort::Size, true, true), [".cache", "Z", "b2.txt", "b10.txt"]);
        assert_eq!(go(Sort::Size, false, false), ["Z", "b10.txt", "b2.txt"]);
    }

    #[test]
    fn tri_par_extension_puis_nom() {
        let e = |n: &str, d: bool| Entry { name: n.into(), is_dir: d, ..Default::default() };
        let es = [e("z.txt", false), e("b10.md", false), e("sans", false), e("a.txt", false), e("b2.md", false), e("dos.zip", true), e("autre", true), e("x.png", false)];
        let go = |s, r| arrange(&es, s, r, true, "", |_| None).iter().map(|&i| es[i as usize].name.clone()).collect::<Vec<_>>();
        assert_eq!(go(Sort::Ext, false), ["autre", "dos.zip", "sans", "b2.md", "b10.md", "x.png", "a.txt", "z.txt"]);
        // Inversé : les extensions seulement, les noms restent dans l'ordre.
        assert_eq!(go(Sort::Ext, true), ["autre", "dos.zip", "a.txt", "z.txt", "x.png", "b2.md", "b10.md", "sans"]);
        assert_eq!(go(Sort::Kind, false)[2..4], ["x.png", "b2.md"]);
    }
}
