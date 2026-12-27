//! Carte du disque, en pleine fenêtre : un rectangle par fichier, d'autant plus
//! grand qu'il est lourd, rangé dans celui de son dossier. La couleur dit l'âge,
//! ou le type.
//!
//! Les tailles des dossiers viennent de l'index : seuls sont lus, du plus lourd au
//! plus léger, ceux qui sont assez grands pour se voir.

use i18n::{tr, trn, tr_noop};
use crate::flair::{self, bold, semi};
use crate::index::{child_key, path_key, Dir, Index, Key};
use crate::panel::{elide, name_of};
use crate::theme::{kind_of, mix, Kind, Theme};
use crate::util::{human, thousands, tilde};
use egui::{pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Id, Layout, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder};
use rayon::prelude::*;
use std::collections::{BTreeMap, BinaryHeap};
use std::ffi::OsStr;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Part du total sous laquelle un élément rejoint « les autres » : quelques pixels.
const MIN: f64 = 1.2e-5;
/// Dossiers lus ensemble.
const LOT: usize = 32;
const ZOOM: f32 = 0.24;
/// Entre deux relectures quand des tailles manquent encore.
const PAUSE: Duration = Duration::from_secs(4);
const DAY: i64 = 86_400;

/// Bornes d'âge, en jours, et leur nom.
const AGES: [(i64, &str); 6] = [(7, tr_noop!("This week")), (30, tr_noop!("This month")), (182, tr_noop!("< 6 months")), (365, tr_noop!("< 1 year")), (3 * 365, tr_noop!("< 3 years")), (i64::MAX, tr_noop!("Older"))];
/// Du récent (orange) à l'ancien (bleu), en passant par le gris.
const AGE_DARK: [u32; 6] = [0xe76624, 0xc46a3c, 0x97705a, 0x5f7089, 0x457fb8, 0x338ced];
const AGE_LIGHT: [u32; 6] = [0xf47230, 0xf0a07c, 0xe3c7ba, 0xb8c6d6, 0x7fabdc, 0x257de0];
const TYPES: [&str; 8] = [tr_noop!("Videos"), tr_noop!("Images"), tr_noop!("Music"), tr_noop!("Archives"), tr_noop!("Code"), tr_noop!("Documents"), tr_noop!("Programs"), tr_noop!("Others")];

#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
    Dir,
    File,
    /// Éléments trop petits, regroupés.
    Rest(usize),
}

#[derive(Clone, Debug)]
struct Node {
    name: Arc<OsStr>,
    up: u32,
    /// Contenu, à la suite dans l'arbre ; vide si le dossier n'a pas été ouvert.
    kids: Range<u32>,
    size: u64,
    /// Date de modification, moyenne pondérée par la taille pour un dossier ouvert.
    when: i64,
    kind: Kind,
    what: What,
}

struct Tree {
    root: PathBuf,
    /// Un dossier est toujours avant ce qu'il contient.
    v: Vec<Node>,
    less: bool,
    failed: bool,
}

struct Item {
    name: Arc<OsStr>,
    size: u64,
    when: i64,
    kind: Kind,
    dir: Option<Key>,
}

fn list(dir: &Path, key: Key, size: &(dyn Fn(Key) -> Option<Dir> + Sync), stop: &AtomicBool) -> Option<(Vec<Item>, bool)> {
    let (mut v, mut less) = (vec![], false);
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        if stop.load(Relaxed) {
            return None;
        }
        let (Ok(t), n) = (e.file_type(), e.file_name()) else { continue };
        if t.is_dir() {
            let k = child_key(key, n.as_bytes());
            let d = size(k);
            less |= d.is_none_or(|d| d.denied > 0);
            if let Some(d) = d.filter(|d| d.size > 0) {
                v.push(Item { name: n.into(), size: d.size, when: e.metadata().map_or(0, |m| m.mtime()), kind: Kind::Folder, dir: Some(k) });
            }
        } else if t.is_file()
            && let Ok(m) = e.metadata()
            && m.len() > 0
        {
            v.push(Item { size: m.len(), when: m.mtime(), kind: kind_of(&n.to_string_lossy(), false, m.mode() & 0o111 != 0), name: n.into(), dir: None });
        }
    }
    v.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    Some((v, less))
}

/// Moyenne des dates, pondérée par la taille.
fn mean(v: impl Iterator<Item = (u64, i64)>) -> i64 {
    let (s, t) = v.fold((0.0, 0.0), |(s, t), (n, w)| (s + n as f64, t + n as f64 * w as f64));
    if s > 0.0 { (t / s) as i64 } else { 0 }
}

/// Le type qui pèse le plus ; un dossier fermé n'en a pas.
fn main_kind(v: impl Iterator<Item = (u64, Kind)>) -> Kind {
    let mut by: Vec<(Kind, u64)> = vec![];
    for (n, k) in v.filter(|x| x.1 != Kind::Folder) {
        match by.iter_mut().find(|x| x.0 == k) {
            Some(x) => x.1 += n,
            None => by.push((k, n)),
        }
    }
    by.into_iter().max_by_key(|x| x.1).map_or(Kind::Folder, |x| x.0)
}

impl Tree {
    fn path(&self, i: usize) -> PathBuf {
        let (mut names, mut i) = (vec![], i);
        while i != 0 {
            names.push(&self.v[i].name);
            i = self.v[i].up as usize;
        }
        names.iter().rev().fold(self.root.clone(), |p, n| p.join(&***n))
    }

    fn find(&self, p: &Path) -> Option<usize> {
        p.strip_prefix(&self.root).ok()?.iter().try_fold(0, |at, n| self.kids(at).find(|&k| *self.v[k].name == *n && !matches!(self.v[k].what, What::Rest(_))))
    }

    fn kids(&self, i: usize) -> Range<usize> {
        self.v[i].kids.start as usize..self.v[i].kids.end as usize
    }

    fn below(&self, i: usize, top: usize) -> bool {
        let mut i = i;
        while i > top {
            i = self.v[i].up as usize;
        }
        i == top
    }

    /// L'élément de `top` qui contient `i`.
    fn branch(&self, mut i: usize, top: usize) -> usize {
        while i != top && i != 0 && self.v[i].up as usize != top {
            i = self.v[i].up as usize;
        }
        i
    }

    /// Un dossier ouvert pèse ce qu'il contient : l'index peut retarder.
    fn settle(&mut self) {
        for i in (0..self.v.len()).rev() {
            let k = self.kids(i);
            if !k.is_empty() {
                let size = self.v[k.clone()].iter().map(|n| n.size).sum();
                let when = mean(self.v[k.clone()].iter().map(|n| (n.size, n.when)));
                let kind = main_kind(self.v[k].iter().map(|n| (n.size, n.kind)));
                let n = &mut self.v[i];
                (n.size, n.when, n.kind) = (size, when, kind);
            }
        }
    }
}

/// `show` reçoit l'arbre au fil de la lecture, puis une dernière fois, complet.
fn scan(root: PathBuf, size: &(dyn Fn(Key) -> Option<Dir> + Sync), stop: &AtomicBool, show: &mut dyn FnMut(Tree, bool)) {
    let top = path_key(&root);
    let first = Node { name: std::ffi::OsString::from(name_of(&root)).into(), up: 0, kids: 0..0, size: size(top).map_or(0, |d| d.size), when: 0, kind: Kind::Folder, what: What::Dir };
    let mut t = Tree { root, v: vec![first], less: false, failed: false };
    let mut keys = vec![top];
    let mut todo = BinaryHeap::from([(u64::MAX, 0usize)]);
    let (mut min, mut last, mut gap) = (0.0, Instant::now(), Duration::from_millis(60));
    loop {
        // Plusieurs dossiers à la fois : le disque répond mieux ainsi.
        let lot: Vec<usize> = std::iter::from_fn(|| todo.pop()).take(LOT).map(|x| x.1).collect();
        if lot.is_empty() {
            break;
        }
        let read: Vec<_> = lot.par_iter().map(|&i| list(&t.path(i), keys[i], size, stop)).collect();
        if stop.load(Relaxed) {
            return;
        }
        for (i, got) in lot.into_iter().zip(read) {
            let Some((items, less)) = got else {
                t.failed |= i == 0;
                t.less = true;
                continue;
            };
            t.less |= less;
            if i == 0 {
                min = items.iter().map(|x| x.size).sum::<u64>() as f64 * MIN;
            }
            let big = items.partition_point(|x| x.size as f64 >= min);
            if big == 0 {
                // Rien d'assez grand pour se voir seul : le dossier reste d'un bloc.
                if !items.is_empty() {
                    t.v[i].when = mean(items.iter().map(|x| (x.size, x.when)));
                    t.v[i].kind = main_kind(items.iter().map(|x| (x.size, x.kind)));
                }
                continue;
            }
            let at = t.v.len();
            let small = &items[big..];
            let rest = (!small.is_empty()).then(|| Node { name: OsStr::new("").into(), up: i as u32, kids: 0..0, size: small.iter().map(|x| x.size).sum(), when: mean(small.iter().map(|x| (x.size, x.when))), kind: main_kind(small.iter().map(|x| (x.size, x.kind))), what: What::Rest(small.len()) });
            for x in items.into_iter().take(big) {
                if x.dir.is_some() && x.size as f64 >= min * 3.0 {
                    todo.push((x.size, t.v.len()));
                }
                keys.push(x.dir.unwrap_or_default());
                t.v.push(Node { name: x.name, up: i as u32, kids: 0..0, size: x.size, when: x.when, kind: x.kind, what: if x.dir.is_some() { What::Dir } else { What::File } });
            }
            if let Some(r) = rest {
                keys.push(Default::default());
                t.v.push(r);
            }
            t.v[i].kids = at as u32..t.v.len() as u32;
        }
        if last.elapsed() > gap {
            let mut now = Tree { root: t.root.clone(), v: t.v.clone(), less: t.less, failed: false };
            now.settle();
            show(now, false);
            (last, gap) = (Instant::now(), (gap * 2).min(Duration::from_secs(1)));
        }
    }
    t.settle();
    show(t, true);
}

// ------------------------------------------------------------- disposition
#[derive(Default, Clone)]
struct Lay {
    /// `Rect::NOTHING` : hors de la vue.
    r: Vec<Rect>,
    /// Son contenu est montré ; sinon c'est un seul rectangle.
    split: Vec<bool>,
    /// Ne contient (presque) qu'un dossier : les deux ne font qu'un cadre, « a/b ».
    thin: Vec<bool>,
}

const HEAD: f32 = 18.0;

fn headed(r: Rect) -> bool {
    r.width() > 64.0 && r.height() > 46.0
}

/// Range `v` (éléments et tailles) dans `r` en rectangles proches du carré.
fn squares(v: &[(usize, f64)], mut r: Rect, out: &mut [Rect]) {
    let mut left: f64 = v.iter().map(|x| x.1).sum();
    let mut at = 0;
    while at < v.len() && left > 0.0 {
        let area = r.width() as f64 * r.height() as f64;
        let side = r.width().min(r.height()) as f64;
        if area <= 0.0 {
            break;
        }
        let k = area / left;
        // Allonger la rangée tant que ses rectangles s'arrondissent.
        let (mut n, mut sum, mut worst) = (0, 0.0, f64::MAX);
        for x in &v[at..] {
            let s = sum + x.1 * k;
            let (a, b) = (v[at].1 * k, x.1 * k);
            let w = (side * side * a / (s * s)).max(s * s / (side * side * b.max(1e-9)));
            if w > worst {
                break;
            }
            (n, sum, worst) = (n + 1, s, w);
        }
        let thick = (sum / side) as f32;
        let wide = r.width() >= r.height();
        let mut p = 0.0f32;
        for x in &v[at..at + n] {
            let l = (x.1 * k / sum * side) as f32;
            out[x.0] = if wide { Rect::from_min_size(r.min + vec2(0.0, p), vec2(thick, l)) } else { Rect::from_min_size(r.min + vec2(p, 0.0), vec2(l, thick)) };
            p += l;
        }
        if wide {
            r.min.x = (r.min.x + thick).min(r.max.x);
        } else {
            r.min.y = (r.min.y + thick).min(r.max.y);
        }
        left -= v[at..at + n].iter().map(|x| x.1).sum::<f64>();
        at += n;
    }
}

fn layout(t: &Tree, top: usize, area: Rect) -> Lay {
    let mut l = Lay { r: vec![Rect::NOTHING; t.v.len()], split: vec![false; t.v.len()], thin: vec![false; t.v.len()] };
    l.r[top] = area;
    let (mut todo, mut v) = (vec![top], vec![]);
    while let Some(i) = todo.pop() {
        let r = l.r[i];
        let inner = if i == top {
            r
        } else {
            if r.width() < 9.0 || r.height() < 9.0 {
                continue;
            }
            let q = r.shrink(2.0);
            if headed(r) { q.with_min_y(r.top() + HEAD) } else { q }
        };
        let one = t.kids(i).next().filter(|&k| i != top && !t.v[k].kids.is_empty() && t.v[k].size as f64 >= t.v[i].size as f64 * 0.998);
        if let Some(k) = one {
            (l.split[i], l.thin[i], l.r[k]) = (true, true, r);
            todo.push(k);
            continue;
        }
        v.clear();
        v.extend(t.kids(i).map(|k| (k, t.v[k].size as f64)));
        if v.is_empty() {
            continue;
        }
        l.split[i] = true;
        squares(&v, inner, &mut l.r);
        todo.extend(t.kids(i).filter(|&k| !t.v[k].kids.is_empty()));
    }
    l
}

fn hit(t: &Tree, l: &Lay, top: usize, q: Pos2) -> Option<usize> {
    let mut i = Some(top).filter(|&i| l.r.get(i).is_some_and(|r| r.contains(q)))?;
    while l.split[i] {
        match t.kids(i).find(|&k| l.r[k].contains(q)) {
            Some(k) => i = k,
            None => break,
        }
    }
    Some(i)
}

// ----------------------------------------------------------------- couleurs
fn age(when: i64, now: i64) -> usize {
    let d = (now - when).max(0) / DAY;
    AGES.iter().position(|a| d < a.0).unwrap_or(AGES.len() - 1)
}

fn sort(k: Kind) -> usize {
    match k {
        Kind::Video => 0,
        Kind::Image => 1,
        Kind::Audio => 2,
        Kind::Archive => 3,
        Kind::Code => 4,
        Kind::Doc => 5,
        Kind::Exec => 6,
        Kind::Folder | Kind::Other => 7,
    }
}

fn ago(when: i64, now: i64) -> String {
    let d = (now - when).max(0) / DAY;
    match d {
        0 => tr!("modified today").into(),
        1 => tr!("modified yesterday").into(),
        2..=59 => trn!(d, "modified {d} day ago", "modified {d} days ago"),
        60..=729 => trn!(d / 30, "modified {} month ago", "modified {} months ago", d / 30),
        _ => trn!(d / 365, "modified {} year ago", "modified {} years ago", d / 365),
    }
}

fn rgb(h: u32) -> Color32 {
    Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8)
}

fn color(th: &Theme, by_type: bool, c: usize) -> Color32 {
    if by_type {
        let hues = if th.dark { crate::rings::DARK } else { crate::rings::LIGHT };
        return if c == 7 { mix(th.bg, th.text, 0.42) } else { rgb(hues[c]) };
    }
    rgb(if th.dark { AGE_DARK } else { AGE_LIGHT }[c])
}

// -------------------------------------------------------------------- vue
struct Reading {
    stop: Arc<AtomicBool>,
    out: Arc<Mutex<Option<(Arc<Tree>, bool)>>>,
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// Ce qu'une touche ou un clic demande.
pub enum Go {
    Close,
    /// Aller à cet élément dans le panneau.
    On(PathBuf),
    Trash(Vec<PathBuf>),
}

/// Ce dont dépend le dessin des rectangles, gardé d'une image à l'autre.
type Look = (u64, bool, Option<usize>, Color32);

pub struct Map {
    /// Dossier demandé ; la vue le rejoint dès qu'il est lu.
    at: PathBuf,
    tree: Option<Arc<Tree>>,
    top: usize,
    /// Arbres déjà lus : remonter est immédiat.
    seen: Vec<Arc<Tree>>,
    reading: Option<Reading>,
    since: Instant,
    version: u64,
    area: Rect,
    lay: Lay,
    turn: u64,
    old: Option<(Lay, Instant)>,
    mesh: Option<(Look, Arc<Mesh>)>,
    /// Octets par couleur, sous le dossier montré.
    sums: ([u64; 8], [u64; 8]),
    by_type: bool,
    /// Couleur retenue dans la légende.
    only: Option<usize>,
    over: Option<usize>,
    picked: BTreeMap<PathBuf, u64>,
    /// Rang dans l'arbre des éléments cochés qui y sont.
    marks: Vec<usize>,
}

impl Map {
    pub fn open(dir: &Path, ix: &Arc<Index>, ctx: &egui::Context) -> Map {
        let at = dir.canonicalize().unwrap_or_else(|_| dir.into());
        let mut m = Map {
            at: at.clone(), tree: None, top: 0, seen: vec![], reading: None, since: Instant::now(), version: 0, area: Rect::NOTHING, lay: Lay::default(), turn: 0, old: None, mesh: None,
            sums: Default::default(), by_type: false, only: None, over: None, picked: BTreeMap::new(), marks: vec![],
        };
        m.read(at, ix, ctx);
        m
    }

    fn read(&mut self, root: PathBuf, ix: &Arc<Index>, ctx: &egui::Context) {
        (self.since, self.version) = (Instant::now(), ix.version.load(Relaxed));
        if ix.get(path_key(&root)).is_none() {
            ix.force([root.clone()]);
        }
        let r = Reading { stop: Default::default(), out: Default::default() };
        let (stop, out, ix, ctx) = (r.stop.clone(), r.out.clone(), ix.clone(), ctx.clone());
        std::thread::spawn(move || {
            scan(root, &|k| ix.get(k), &stop, &mut |t, done| {
                if !stop.load(Relaxed) {
                    *out.lock().unwrap() = Some((Arc::new(t), done));
                    ctx.request_repaint();
                }
            });
        });
        self.reading = Some(r);
    }

    /// Le disque a changé : relire ce qui est montré.
    pub fn refresh(&mut self, ix: &Arc<Index>, ctx: &egui::Context) {
        self.seen.clear();
        self.picked.retain(|p, _| p.symlink_metadata().is_ok());
        while !self.at.is_dir() && self.at.pop() {}
        self.read(self.at.clone(), ix, ctx);
    }

    fn animating(&self) -> bool {
        self.old.as_ref().is_some_and(|o| o.1.elapsed().as_secs_f32() < ZOOM)
    }

    /// Montre `top` dans `t` ; `from` : disposition d'où glisser.
    fn put(&mut self, t: Arc<Tree>, top: usize, from: Option<Lay>) {
        self.lay = layout(&t, top, self.area);
        self.old = from.map(|l| (l, Instant::now()));
        self.turn += 1;
        let (now, mut sums) = (crate::index::now() as i64, ([0; 8], [0; 8]));
        for (i, n) in t.v.iter().enumerate().filter(|(i, n)| n.kids.is_empty() && self.lay.r[t.branch(*i, top)] != Rect::NOTHING) {
            if t.below(i, top) {
                sums.0[age(n.when, now)] += n.size;
                sums.1[sort(n.kind)] += n.size;
            }
        }
        (self.sums, self.over) = (sums, None);
        self.marks = self.picked.keys().filter_map(|p| t.find(p)).collect();
        (self.tree, self.top) = (Some(t), top);
    }

    fn arrive(&mut self) {
        if self.animating() {
            return;
        }
        let Some(r) = &self.reading else { return };
        let Some((t, done)) = r.out.lock().unwrap().take() else { return };
        let here = self.tree.as_ref().map(|t| t.path(self.top));
        let same = here.as_ref() == Some(&t.root);
        if !done && same && self.seen_whole(&t.root) {
            // Ce qui est montré est déjà plus fin que cette ébauche.
            return;
        }
        if done {
            self.reading = None;
            self.seen.retain(|s| s.root != t.root);
            self.seen.push(t.clone());
            if self.seen.len() > 8 {
                self.seen.remove(0);
            }
        }
        // On remontait : partir de la place qu'avait le dossier quitté.
        let from = here.filter(|_| !same).and_then(|p| t.find(&p)).map(|i| layout(&t, i, self.area));
        self.put(t, 0, from);
    }

    /// Le dossier montré vient d'une lecture achevée, ou d'un arbre plus vaste.
    fn seen_whole(&self, p: &Path) -> bool {
        self.top != 0 || self.seen.iter().any(|s| s.root == p) || self.tree.as_ref().is_some_and(|t| t.root == p && self.reading.is_none())
    }

    fn go(&mut self, p: PathBuf, ix: &Arc<Index>, ctx: &egui::Context) {
        if p == self.at {
            return;
        }
        self.at.clone_from(&p);
        self.reading = None;
        ctx.request_repaint();
        let Some(t) = self.tree.clone() else { return self.read(p, ix, ctx) };
        if let Some(s) = self.seen.iter().find(|s| s.root == p).cloned() {
            // Déjà lu : glisser dans l'arbre qui contient les deux.
            let here = t.path(self.top);
            if let Some(i) = s.find(&here) {
                let from = layout(&s, i, self.area);
                return self.put(s, 0, Some(from));
            }
        }
        match t.find(&p) {
            Some(i) => {
                let from = std::mem::take(&mut self.lay);
                self.put(t, i, Some(from));
                // De plus près, davantage se voit.
                if i != 0 {
                    self.read(p, ix, ctx);
                }
            }
            None => self.read(p, ix, ctx),
        }
    }

    pub fn up(&mut self, ix: &Arc<Index>, ctx: &egui::Context) {
        if let Some(p) = self.at.parent().map(Path::to_path_buf) {
            self.go(p, ix, ctx);
        }
    }

    fn pick(&mut self, i: usize) {
        let Some(t) = &self.tree else { return };
        if i == self.top || matches!(t.v[i].what, What::Rest(_)) {
            return;
        }
        let p = t.path(i);
        // Décocher aussi le dossier coché qui le contient.
        let n = self.picked.len();
        self.picked.retain(|x, _| !p.starts_with(x));
        if self.picked.len() == n {
            self.picked.retain(|x, _| !x.starts_with(&p));
            self.picked.insert(p, t.v[i].size);
        }
        self.marks = self.picked.keys().filter_map(|p| t.find(p)).collect();
    }

    fn doomed(&self) -> Option<Go> {
        if !self.picked.is_empty() {
            return Some(Go::Trash(self.picked.keys().cloned().collect()));
        }
        let (t, i) = (self.tree.as_ref()?, self.over?);
        (i != self.top && !matches!(t.v[i].what, What::Rest(_))).then(|| Go::Trash(vec![t.path(i)]))
    }

    pub fn key(&mut self, k: egui::Key, ix: &Arc<Index>, ctx: &egui::Context) -> Option<Go> {
        use egui::Key::*;
        match k {
            Escape if !self.picked.is_empty() => {
                self.picked.clear();
                self.marks.clear();
            }
            Escape | Q => return Some(Go::Close),
            ArrowLeft | Backspace | H => self.up(ix, ctx),
            ArrowRight | L => {
                if let (Some(t), Some(i)) = (self.tree.clone(), self.over) {
                    self.enter(&t, t.branch(i, self.top), ix, ctx);
                }
            }
            T => (self.by_type, self.only) = (!self.by_type, None),
            R | F5 => self.refresh(ix, ctx),
            Space => {
                if let Some(i) = self.over {
                    self.pick(i);
                }
            }
            Enter => {
                let (t, i) = (self.tree.as_ref()?, self.over?);
                let i = if matches!(t.v[i].what, What::Rest(_)) { t.v[i].up as usize } else { i };
                return Some(Go::On(t.path(i)));
            }
            Delete => return self.doomed(),
            _ => {}
        }
        ctx.request_repaint();
        None
    }

    fn enter(&mut self, t: &Tree, i: usize, ix: &Arc<Index>, ctx: &egui::Context) {
        if i != self.top && t.v[i].what == What::Dir {
            self.go(t.path(i), ix, ctx);
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, full: Rect, ix: &Arc<Index>, th: &Theme, size: f32) -> Option<Go> {
        let ctx = ui.ctx().clone();
        let p = ui.painter_at(full);
        p.rect_filled(full, 0.0, th.deep);
        let r = full.shrink2(vec2(14.0, 10.0));
        let (bar, rest) = r.split_top_bottom_at_y(r.top() + 36.0);
        let (legend, rest) = rest.split_top_bottom_at_y(rest.top() + 30.0);
        let (area, foot) = rest.split_top_bottom_at_y(rest.bottom() - 40.0);
        if area != self.area {
            self.area = area;
            if let Some(t) = self.tree.clone() {
                self.put(t, self.top, None);
            }
        }
        self.arrive();
        let stale = self.tree.as_ref().is_some_and(|t| t.less) && self.reading.is_none() && self.version != ix.version.load(Relaxed);
        if stale && self.since.elapsed() > PAUSE {
            self.read(self.at.clone(), ix, &ctx);
        } else if stale {
            ctx.request_repaint_after(PAUSE);
        }

        let mut go = self.bar(ui, bar, ix, th, size);
        self.legend(ui, legend, th, size);
        let act = self.foot(ui, foot, th, size);
        go = go.or(act);

        let re = ui.interact(area, Id::unique("carte"), Sense::click());
        let Some(t) = self.tree.clone() else {
            p.text(area.center(), Align2::CENTER_CENTER, tr!("Reading…"), FontId::proportional(size + 1.0), th.dim);
            return go;
        };
        let note = match t.v[self.top].size {
            _ if t.failed => Some(tr!("Unreadable folder").into()),
            0 if self.reading.is_some() => Some(tr!("Reading…").into()),
            0 if t.less => Some(ix.live(path_key(&self.at)).filter(|n| *n > 0).map_or(tr!("Computing sizes…").into(), |n| tr!("Computing sizes… {}", human(n)))),
            0 => Some(tr!("Nothing that takes up space").into()),
            _ => None,
        };
        if let Some(s) = note {
            p.text(area.center(), Align2::CENTER_CENTER, s, FontId::proportional(size + 1.0), th.dim);
            ctx.request_repaint_after(Duration::from_millis(500));
            return go;
        }
        let moving = self.animating();
        self.over = if moving { None } else { re.hover_pos().and_then(|q| hit(&t, &self.lay, self.top, q)).filter(|&i| i != self.top) };
        self.paint(&p.with_clip_rect(area), &t, th, size, moving);
        if moving {
            ctx.request_repaint();
            return go;
        }
        self.old = None;
        let Some(i) = self.over else { return go };
        ctx.set_cursor_icon(CursorIcon::PointingHand);
        if let Some(q) = re.hover_pos() {
            self.tip(&p, area, q, &t, i, th, size);
        }
        let alone = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
        if re.secondary_clicked() || (re.clicked() && alone) {
            self.pick(i);
        } else if re.clicked() {
            // Le nom d'un dossier y mène droit ; ailleurs, un niveau à la fois.
            let k = if self.lay.split[i] { i } else { t.branch(i, self.top) };
            if t.v[k].what == What::Dir { self.enter(&t, k, ix, &ctx) } else { self.pick(k) }
        }
        go
    }

    fn paint(&mut self, p: &Painter, t: &Tree, th: &Theme, size: f32, moving: bool) {
        let look = (self.turn, self.by_type, self.only, th.bg);
        let now = crate::index::now() as i64;
        let k = self.old.as_ref().filter(|_| moving).map_or(1.0, |o| (o.1.elapsed().as_secs_f32() / ZOOM).min(1.0));
        let k = 1.0 - (1.0 - k).powi(3);
        // Place à cet instant, et part de présence de ce qui apparaît.
        let place = |i: usize| -> (Rect, f32) {
            let to = self.lay.r[i];
            match self.old.as_ref().filter(|_| moving).map(|o| o.0.r.get(i).copied().unwrap_or(Rect::NOTHING)) {
                Some(from) if from == Rect::NOTHING => (to, k),
                Some(from) => (Rect::from_min_max(from.min.lerp(to.min, k), from.max.lerp(to.max, k)), 1.0),
                None => (to, 1.0),
            }
        };
        let (by_type, only) = (self.by_type, self.only);
        let ink = |n: &Node| {
            let c = if by_type { sort(n.kind) } else { age(n.when, now) };
            let base = color(th, by_type, c);
            if only.is_some_and(|o| o != c) { mix(base, th.deep, 0.82) } else { base }
        };
        let mesh = match &self.mesh {
            Some((l, m)) if *l == look && !moving => m.clone(),
            _ => {
                let mut m = Mesh::default();
                for (i, n) in t.v.iter().enumerate().filter(|(i, _)| self.lay.r[*i] != Rect::NOTHING && *i != self.top) {
                    let (r, a) = place(i);
                    if self.lay.thin[i] {
                        continue;
                    }
                    if self.lay.split[i] {
                        m.add_colored_rect(r.shrink(0.5), mix(th.deep, mix(th.bg, th.text, 0.13), a));
                        continue;
                    }
                    let c = mix(th.deep, ink(n), a);
                    let r = if r.width().min(r.height()) > 3.0 { r.shrink(0.6) } else { r };
                    // Relief : la lumière vient d'en haut à gauche.
                    let (hi, lo) = (mix(c, Color32::WHITE, 0.13), mix(c, Color32::BLACK, 0.2));
                    let v = m.vertices.len() as u32;
                    for (q, c) in [(r.left_top(), hi), (r.right_top(), c), (r.right_bottom(), lo), (r.left_bottom(), c)] {
                        m.colored_vertex(q, c);
                    }
                    m.add_triangle(v, v + 1, v + 2);
                    m.add_triangle(v, v + 2, v + 3);
                }
                let m = Arc::new(m);
                self.mesh = (!moving).then(|| (look, m.clone()));
                m
            }
        };
        p.add(Shape::Mesh(mesh));
        // Les noms, là où ils tiennent.
        let small = FontId::proportional(size - 1.5);
        for (i, n) in t.v.iter().enumerate().filter(|(i, _)| self.lay.r[*i].width() > 44.0 && self.lay.r[*i].height() > 17.0 && *i != self.top) {
            let (r, a) = place(i);
            if a < 0.6 || r.width() < 44.0 || r.height() < 17.0 {
                continue;
            }
            let room = r.width() - 12.0;
            if self.lay.thin[i] {
                continue;
            }
            if self.lay.split[i] {
                if headed(r) {
                    let mut name = n.name.to_string_lossy().into_owned();
                    let mut u = n.up as usize;
                    while self.lay.thin[u] {
                        name = format!("{}/{name}", t.v[u].name.to_string_lossy());
                        u = t.v[u].up as usize;
                    }
                    let g = elide(p, &name, semi(size - 1.5), th.bright, room);
                    let w = g.size().x;
                    p.galley(pos2(r.left() + 6.0, r.top() + (HEAD - g.size().y) / 2.0), g, th.bright);
                    if room - w > 70.0 {
                        p.text(pos2(r.right() - 6.0, r.top() + HEAD / 2.0), Align2::RIGHT_CENTER, human(n.size), small.clone(), th.dim);
                    }
                }
                continue;
            }
            let name = if let What::Rest(k) = n.what { others(k) } else { n.name.to_string_lossy().into_owned() };
            let c = ink(n);
            let c = flair::on(c, th);
            let g = elide(p, &name, small.clone(), c, room);
            let h = g.size().y;
            p.galley(r.min + vec2(6.0, 3.0), g, c);
            if r.height() > h * 2.0 + 8.0 && r.width() > 60.0 {
                p.text(r.min + vec2(6.0, 3.0 + h), Align2::LEFT_TOP, human(n.size), small.clone(), crate::theme::alpha(c, 0.75));
            }
        }
        if moving {
            return;
        }
        for &i in &self.marks {
            let r = self.lay.r[i];
            if r != Rect::NOTHING {
                p.rect(r, 2.0, crate::theme::alpha(th.red, 0.28), Stroke::new(2.0, th.red), StrokeKind::Inside);
                if r.width() > 24.0 && r.height() > 24.0 {
                    crate::theme::check(p, r.right_top() + vec2(-13.0, 13.0), true, th.red);
                }
            }
        }
        if let Some(i) = self.over {
            let b = self.lay.r[t.branch(i, self.top)];
            p.rect_stroke(b, 2.0, Stroke::new(1.0, crate::theme::alpha(th.bright, 0.5)), StrokeKind::Inside);
            p.rect_stroke(self.lay.r[i], 2.0, Stroke::new(2.0, th.bright), StrokeKind::Inside);
        }
    }

    fn tip(&self, p: &Painter, area: Rect, q: Pos2, t: &Tree, i: usize, th: &Theme, size: f32) {
        let n = &t.v[i];
        let part = n.size as f64 / t.v[self.top].size.max(1) as f64;
        let place = t.path(if matches!(n.what, What::Rest(_)) { n.up as usize } else { i });
        let mut name = place.strip_prefix(&self.at).unwrap_or(&place).to_string_lossy().into_owned();
        if let What::Rest(k) = n.what {
            name = if name.is_empty() { others(k) } else { tr!("{name}: {}", others(k)) };
        }
        let share = if part < 0.01 { tr!("< 1%").into() } else { tr!("{:.0}%", part * 100.0) };
        let info = format!("{}  ·  {share}  ·  {}", human(n.size), ago(n.when, crate::index::now() as i64));
        crate::rings::tip(p, area, q, th, size, &name, &info);
    }

    fn bar(&mut self, ui: &mut Ui, r: Rect, ix: &Arc<Index>, th: &Theme, size: f32) -> Option<Go> {
        let mut go = None;
        let mut right = r.right();
        ui.scope_builder(UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)), |ui| {
            if flair::quiet(ui, th, tr!("Close")).clicked() {
                go = Some(Go::Close);
            }
            let mut kind = self.by_type;
            flair::chip(ui, th, &mut kind, tr!("Color by type"), true, th.accent);
            if kind != self.by_type {
                (self.by_type, self.only) = (kind, None);
            }
            right = ui.min_rect().left() - 14.0;
        });
        // Chemin : chaque dossier mène à lui.
        let p = ui.painter_at(r);
        let f = FontId::proportional(size + 1.0);
        let up: Vec<PathBuf> = self.at.ancestors().map(Path::to_path_buf).collect();
        let less = if self.tree.as_ref().is_some_and(|t| t.less) { "≥ " } else { "" };
        let sum = self.tree.as_ref().map_or(String::new(), |t| format!("{less}{}", human(t.v[self.top].size)));
        let g = p.layout_no_wrap(sum, bold(size + 3.0), th.accent);
        right -= g.size().x;
        p.galley(pos2(right, r.center().y - g.size().y / 2.0), g, th.accent);
        right -= 16.0;
        let gs: Vec<_> = up.iter().enumerate().map(|(i, a)| elide(&p, &if a.parent().is_none() { "/".into() } else { name_of(a) }, if i == 0 { bold(size + 3.0) } else { f.clone() }, if i == 0 { th.bright } else { th.dim }, 260.0)).collect();
        const GAP: f32 = 20.0;
        let (mut n, mut w) = (1, gs[0].size().x);
        while n < gs.len() && w + gs[n].size().x + GAP < right - r.left() {
            w += gs[n].size().x + GAP;
            n += 1;
        }
        let mut x = r.left();
        let mut to = None;
        for i in (0..n).rev() {
            let g = gs[i].clone();
            let b = Rect::from_min_size(pos2(x, r.top()), vec2(g.size().x, r.height()));
            if i > 0 {
                let re = ui.interact(b, Id::unique("carte-chemin").with(i), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                if re.hovered() {
                    p.hline(b.x_range(), b.center().y + g.size().y / 2.0, Stroke::new(1.0, th.dim));
                }
                if re.clicked() {
                    to = Some(up[i].clone());
                }
            }
            let w = g.size().x;
            p.galley(pos2(x, r.center().y - g.size().y / 2.0), g, th.text);
            x += w;
            if i > 0 {
                p.text(pos2(x + GAP / 2.0, r.center().y), Align2::CENTER_CENTER, "›", f.clone(), th.dim);
                x += GAP;
            }
        }
        if let Some(d) = to {
            self.go(d, ix, &ui.ctx().clone());
        }
        go
    }

    /// Chaque couleur, ce qu'elle pèse ; un clic ne garde qu'elle.
    fn legend(&mut self, ui: &mut Ui, r: Rect, th: &Theme, size: f32) {
        let p = ui.painter_at(r);
        let f = FontId::proportional(size - 1.0);
        let (names, sums): (Vec<&str>, _) = if self.by_type { (TYPES.map(i18n::tr).to_vec(), &self.sums.1) } else { (AGES.map(|a| i18n::tr(a.1)).to_vec(), &self.sums.0) };
        let tag = |i: usize| (p.layout_no_wrap(names[i].into(), f.clone(), th.text), p.layout_no_wrap(human(sums[i]), f.clone(), th.dim));
        let tags: Vec<_> = (0..names.len()).map(tag).collect();
        let wide = tags.iter().map(|(a, b)| a.size().x + b.size().x + 48.0).sum::<f32>() <= r.width();
        let mut x = r.left();
        let mut only = self.only;
        for (i, (a, b)) in tags.into_iter().enumerate() {
            let w = a.size().x + if wide { b.size().x + 38.0 } else { 30.0 };
            let c = Rect::from_min_size(pos2(x, r.top() + 2.0), vec2(w, 22.0));
            let re = ui.interact(c, Id::unique("carte-légende").with(i), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            if re.clicked() {
                only = if only == Some(i) { None } else { Some(i) };
            }
            if re.hovered() || self.only == Some(i) {
                p.rect_filled(c, 6.0, mix(th.bg, th.text, if self.only == Some(i) { 0.2 } else { 0.1 }));
            }
            let y = c.center().y;
            p.rect_filled(Rect::from_center_size(pos2(x + 12.0, y), vec2(11.0, 11.0)), 3.0, color(th, self.by_type, i));
            let aw = a.size().x;
            p.galley(pos2(x + 23.0, y - a.size().y / 2.0), a, th.text);
            if wide {
                p.galley(pos2(x + 30.0 + aw, y - b.size().y / 2.0), b, th.dim);
            }
            x += w + 10.0;
        }
        self.only = only;
    }

    fn foot(&mut self, ui: &mut Ui, r: Rect, th: &Theme, size: f32) -> Option<Go> {
        let mut go = None;
        let n = self.picked.len();
        let r = r.with_min_y(r.top() + 6.0);
        ui.scope_builder(UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)), |ui| {
            if n > 0 {
                if flair::primary(ui, th, tr!("Move to trash"), th.red, true).clicked() {
                    go = self.doomed();
                }
                if flair::quiet(ui, th, tr!("Unmark all")).clicked() {
                    self.picked.clear();
                    self.marks.clear();
                }
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let (s, c) = if n > 0 {
                    (trn!(n, "{} item marked, {} to free", "{} items marked, {} to free", thousands(n as u64), human(self.picked.values().sum())), th.bright)
                } else {
                    (tr!("Click: enter   ·   ← : up   ·   right-click or Space: mark   ·   Enter: show in the panel   ·   Del: trash   ·   T: age or type").into(), th.dim)
                };
                ui.add(egui::Label::new(egui::RichText::new(s).color(c).size(size - 0.5)).truncate());
            });
        });
        go
    }

    pub fn title(&self) -> String {
        tilde(&self.at)
    }
}

fn others(n: usize) -> String {
    trn!(n, "{} other", "{} others", thousands(n as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> Rect {
        Rect::from_min_size(pos2(10.0, 20.0), vec2(800.0, 500.0))
    }

    fn read(root: &Path, size: &(dyn Fn(Key) -> Option<Dir> + Sync)) -> Tree {
        let mut out = None;
        scan(root.into(), size, &AtomicBool::new(false), &mut |t, done| {
            if done {
                out = Some(t);
            }
        });
        out.unwrap()
    }

    #[test]
    fn arbre_et_disposition() {
        let t = crate::ops::tests::tmp("carte");
        let r = t.0.clone();
        std::fs::create_dir_all(r.join("gros/dedans")).unwrap();
        std::fs::create_dir(r.join("inconnu")).unwrap();
        std::fs::write(r.join("gros/dedans/film.mkv"), vec![0; 600_000]).unwrap();
        std::fs::write(r.join("gros/b.rs"), vec![0; 200_000]).unwrap();
        std::fs::write(r.join("z.zip"), vec![0; 200_000]).unwrap();
        (0..5).for_each(|i| std::fs::write(r.join(format!("p{i}")), [0; 2]).unwrap());
        let (g, d) = (path_key(&r.join("gros")), path_key(&r.join("gros/dedans")));
        // L'index retarde : le contenu lu l'emporte.
        let size = |k: Key| (k == g).then_some(900_000).or((k == d).then_some(600_000)).map(|size| Dir { size, ..Default::default() });
        let t = read(&r, &size);
        assert!(t.less && !t.failed);
        assert_eq!(t.v[0].size, 1_000_010);
        let i = t.find(&r.join("gros/dedans/film.mkv")).unwrap();
        assert_eq!((t.path(i), t.v[i].kind == Kind::Video, t.branch(i, 0)), (r.join("gros/dedans/film.mkv"), true, t.find(&r.join("gros")).unwrap()));
        assert!(t.v.iter().any(|n| n.what == What::Rest(5) && n.size == 10));
        assert_eq!((t.v[0].kind == Kind::Video, main_kind([(5, Kind::Image), (4, Kind::Code), (3, Kind::Code), (99, Kind::Folder)].into_iter()) == Kind::Code), (true, true));
        assert!(t.find(&r.join("absent")).is_none() && t.find(Path::new("/ailleurs")).is_none());

        // Aires proportionnelles, sans débord ni recouvrement entre voisins.
        let l = layout(&t, 0, rect());
        let k: Vec<usize> = t.kids(0).collect();
        for &i in &k {
            let a = l.r[i];
            assert!(rect().expand(0.1).contains_rect(a));
            assert!((a.area() as f64 / rect().area() as f64 - t.v[i].size as f64 / t.v[0].size as f64).abs() < 1e-3);
            for &j in k.iter().filter(|j| **j != i) {
                assert!(a.shrink(0.1).intersect(l.r[j]).area() <= 0.0 || !a.shrink(0.1).intersects(l.r[j]));
            }
        }
        for i in (1..t.v.len()).filter(|&i| !l.split[i] && l.r[i].width() > 1.0 && l.r[i].height() > 1.0) {
            assert_eq!(hit(&t, &l, 0, l.r[i].center()), Some(i));
        }
        // De plus près, le reste sort de la vue.
        let g = t.find(&r.join("gros")).unwrap();
        let l = layout(&t, g, rect());
        assert!(l.r[t.find(&r.join("z.zip")).unwrap()] == Rect::NOTHING && l.r[g] == rect());
        assert!(t.below(i, g) && !t.below(t.find(&r.join("z.zip")).unwrap(), g));
    }

    #[test]
    fn ages() {
        let now = 2_000 * DAY;
        let of = |d: i64| age(now - d * DAY, now);
        assert_eq!([of(-3), of(0), of(6), of(7), of(100), of(300), of(1000), of(1900)], [0, 0, 0, 1, 2, 3, 4, 5]);
        assert_eq!((ago(now, now), ago(now - 800 * DAY, now)), ("modifié aujourd'hui".into(), "modifié il y a 2 ans".into()));
    }

    /// Sur le vrai disque : AC_CARTE=dossier, avec le cache de l'application.
    #[test]
    #[ignore]
    fn mesure() {
        let root = PathBuf::from(std::env::var("AC_CARTE").unwrap());
        let ix = crate::index::cached(&crate::util::home().join(".cache/archcommander/tailles.bin"));
        let t0 = Instant::now();
        let t = read(&root, &|k| ix.get(k));
        let a = t0.elapsed();
        let t0 = Instant::now();
        let l = layout(&t, 0, Rect::from_min_size(Pos2::ZERO, vec2(2560.0, 1300.0)));
        println!("{} éléments, {}, lecture {a:?}, disposition {:?}, {} rectangles visibles", t.v.len(), human(t.v[0].size), t0.elapsed(), l.r.iter().filter(|r| r.width() >= 1.0 && r.height() >= 1.0).count());
    }
}
