//! Disque en anneaux de l'aperçu rapide : ce qui pèse dans un dossier, quatre
//! niveaux en profondeur. Les tailles des dossiers viennent de l'index ; seuls les
//! noms, et les tailles des fichiers, sont lus, à côté de l'affichage.

use crate::flair::{self, bold, semi};
use crate::index::{child_key, path_key, Dir, Index, Key};
use crate::panel::{elide, name_of};
use crate::theme::{mix, Theme};
use crate::util::{human, thousands};
use egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, Mesh, Painter, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use std::f32::consts::TAU;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DEPTH: usize = 4;
/// Part du disque en dessous de laquelle un élément rejoint « les autres ».
const MIN: f64 = 0.006;
/// Attente avant de remplacer le disque précédent par « Lecture… ».
const HOLD: Duration = Duration::from_millis(150);
/// Entre deux lectures d'un même dossier qui change.
const PAUSE: Duration = Duration::from_millis(1500);

/// Huit teintes que les daltoniens séparent aussi, dans cet ordre ; ensuite, du gris.
pub const DARK: [u32; 8] = [0x338ced, 0xe76624, 0x00a888, 0xd28e05, 0xe24d8b, 0x0aac23, 0x9887ef, 0xeb6263];
pub const LIGHT: [u32; 8] = [0x257de0, 0xf47230, 0x00b894, 0xf2a600, 0xee7fac, 0x008a17, 0x6a4ce2, 0xec4647];

#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
    Dir,
    File,
    /// Éléments trop petits, regroupés ; le chemin est celui de leur dossier.
    Rest(usize),
}

#[derive(Debug)]
struct Part {
    path: PathBuf,
    what: What,
    size: u64,
    depth: usize,
    /// Rang de l'élément qui donne sa teinte à ce qu'il contient.
    hue: usize,
    /// Début et largeur, en fraction de tour.
    at: f64,
    span: f64,
}

impl Part {
    fn name(&self) -> String {
        match self.what {
            What::Rest(1) => "1 autre".into(),
            What::Rest(n) => format!("{} autres", thousands(n as u64)),
            _ => name_of(&self.path),
        }
    }
}

type Stamp = (Option<(u64, u32, u32)>, u64, i64);

struct Disc {
    root: PathBuf,
    real: PathBuf,
    parts: Vec<Part>,
    total: u64,
    /// Des sous-dossiers sans taille connue : le total est un minimum.
    less: bool,
    remote: bool,
    failed: bool,
}

struct Item {
    path: PathBuf,
    size: u64,
    dir: Option<Key>,
}

/// Contenu d'un dossier, du plus lourd au plus léger, et s'il manque des tailles.
fn list(dir: &Path, key: Key, size: &dyn Fn(Key) -> Option<Dir>, stop: &AtomicBool) -> Option<(Vec<Item>, bool)> {
    let (mut v, mut less) = (vec![], false);
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        if stop.load(Relaxed) {
            return None;
        }
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            let k = child_key(key, e.file_name().as_bytes());
            let d = size(k);
            less |= d.is_none_or(|d| d.denied > 0);
            v.push(Item { path: e.path(), size: d.map_or(0, |d| d.size), dir: Some(k) });
        } else {
            let size = if t.is_file() { e.metadata().map_or(0, |m| m.len()) } else { 0 };
            v.push(Item { path: e.path(), size, dir: None });
        }
    }
    v.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    Some((v, less))
}

struct Walk<'a> {
    size: &'a dyn Fn(Key) -> Option<Dir>,
    stop: &'a AtomicBool,
    out: Vec<Part>,
}

impl Walk<'_> {
    /// Range `items`, contenu de `dir`, entre `at` et `at + span`. `split` : chaque
    /// élément prend sa teinte, à partir de `hue` ; sinon tous prennent `hue`.
    fn place(&mut self, dir: &Path, items: Vec<Item>, whole: u64, (mut at, span): (f64, f64), depth: usize, hue: usize, split: bool) {
        // L'index peut retarder sur le disque : ne jamais déborder du parent.
        let sum = items.iter().map(|i| i.size).sum::<u64>().max(whole).max(1) as f64;
        let (mut n, mut left) = (0, 0);
        for (i, it) in items.into_iter().enumerate() {
            let w = it.size as f64 / sum * span;
            if w < MIN {
                n += 1;
                left += it.size;
                continue;
            }
            let hue = if split { hue + i } else { hue };
            let what = if it.dir.is_some() { What::Dir } else { What::File };
            self.out.push(Part { path: it.path.clone(), what, size: it.size, depth, hue, at, span: w });
            if let Some(k) = it.dir.filter(|_| depth + 1 < DEPTH) {
                if let Some((v, _)) = list(&it.path, k, self.size, self.stop) {
                    // Presque tout est là : les teintes départagent plutôt son contenu.
                    let on = split && w > 0.8;
                    self.place(&it.path, v, it.size, (at, w), depth + 1, hue + usize::from(on), on);
                }
            }
            at += w;
        }
        if n > 0 && (depth == 0 || left as f64 / sum * span >= MIN) {
            let hue = if split { usize::MAX } else { hue };
            self.out.push(Part { path: dir.into(), what: What::Rest(n), size: left, depth, hue, at, span: left as f64 / sum * span });
        }
    }
}

fn scan(root: PathBuf, size: &dyn Fn(Key) -> Option<Dir>, stop: &AtomicBool) -> Disc {
    let remote = crate::index::is_remote(&root);
    let mut d = Disc { real: root.clone(), root, parts: vec![], total: 0, less: false, remote, failed: false };
    if remote {
        return d;
    }
    // L'index ne suit pas les liens : il connaît leur cible.
    if d.root.is_symlink() {
        d.real = d.root.canonicalize().unwrap_or(d.real);
        d.remote = crate::index::is_remote(&d.real);
        if d.remote {
            return d;
        }
    }
    let Some((items, less)) = list(&d.real, path_key(&d.real), size, stop) else {
        d.failed = true;
        return d;
    };
    d.less = less;
    d.total = items.iter().map(|i| i.size).sum();
    let mut w = Walk { size, stop, out: vec![] };
    w.place(&d.real, items, d.total, (0.0, 1.0), 0, 0, true);
    d.parts = w.out;
    d
}

struct Reading {
    root: PathBuf,
    stop: Arc<AtomicBool>,
    out: Arc<Mutex<Option<Disc>>>,
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

#[derive(Default)]
pub struct Rings {
    disc: Option<Disc>,
    reading: Option<Reading>,
    since: Option<Instant>,
    stamp: Stamp,
    /// Date du dossier, relue une fois par seconde au plus.
    mtime: Option<(Instant, i64)>,
}

/// Ce qu'un clic demande.
pub enum Go {
    /// Entrer dans ce dossier, curseur sur « .. » : le disque reste le sien.
    Into(PathBuf),
    /// Placer le curseur sur ce fichier.
    On(PathBuf),
    /// Ouvrir ce dossier en carte.
    Map(PathBuf),
}

impl Rings {
    fn follow(&mut self, root: &Path, ix: &Arc<Index>, ctx: &egui::Context) {
        if let Some(r) = &self.reading {
            let got = r.out.lock().unwrap().take();
            if let Some(d) = got {
                self.disc = Some(d);
                (self.reading, self.since, self.mtime) = (None, Some(Instant::now()), None);
            }
        }
        if self.reading.as_ref().is_some_and(|r| r.root == root) {
            return;
        }
        let known = self.disc.as_ref().filter(|d| d.root == root);
        if known.is_some_and(|d| d.remote) {
            self.reading = None;
            return;
        }
        let d = ix.get(path_key(known.map_or(root, |d| &d.real)));
        let sizes = d.map(|d| (d.size, d.files, d.dirs));
        let ver = if d.is_none() || known.is_some_and(|d| d.less) { ix.version.load(Relaxed) } else { 0 };
        if known.is_some() {
            if self.mtime.is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(1)) {
                let m = std::fs::metadata(root).map_or(0, |m| m.mtime() ^ (m.mtime_nsec() << 32));
                if self.mtime.is_none() {
                    self.stamp.2 = m;
                }
                self.mtime = Some((Instant::now(), m));
            }
            let new = (sizes, ver, self.mtime.map_or(0, |m| m.1));
            if new == self.stamp {
                self.reading = None;
                return;
            }
            let age = self.since.map_or(PAUSE, |t| t.elapsed());
            if age < PAUSE {
                return ctx.request_repaint_after(PAUSE - age);
            }
        }
        self.stamp = (sizes, ver, 0);
        self.since = Some(Instant::now());
        let r = Reading { root: root.into(), stop: Default::default(), out: Default::default() };
        let (stop, out, ix, ctx, root) = (r.stop.clone(), r.out.clone(), ix.clone(), ctx.clone(), root.to_path_buf());
        std::thread::spawn(move || {
            let d = scan(root, &|k| ix.get(k), &stop);
            if !stop.load(Relaxed) {
                *out.lock().unwrap() = Some(d);
                ctx.request_repaint();
            }
        });
        self.reading = Some(r);
    }

    pub fn ui(&mut self, ui: &mut Ui, rect: Rect, root: &Path, ix: &Arc<Index>, th: &Theme, size: f32) -> Option<Go> {
        self.follow(root, ix, ui.ctx());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, th.bg);
        // Curseur qui défile : le disque précédent reste, sans clignoter.
        let mine = self.disc.as_ref().is_some_and(|d| d.root == root);
        let wait = self.since.map_or(HOLD, |t| t.elapsed());
        let shown = self.disc.as_ref().filter(|_| mine || wait < HOLD);
        if !mine && wait < HOLD {
            ui.ctx().request_repaint_after(HOLD - wait);
        }
        let real = shown.map_or(root, |d| &d.real);
        let sum = ix.get(path_key(real));
        let r = rect.shrink2(vec2(20.0, 16.0));
        let top = r.center_top();
        let g = elide(&p, &shown.map_or_else(|| name_of(root), |d| name_of(&d.root)), bold(size + 5.0), th.bright, r.width() - 190.0);
        p.galley(top - vec2(g.size().x / 2.0, 0.0), g, th.bright);
        let sub = match sum {
            Some(d) => format!("{} fichiers, {} dossiers", thousands(d.files as u64), thousands(d.dirs as u64)),
            None => String::new(),
        };
        p.text(top + vec2(0.0, size + 14.0), Align2::CENTER_TOP, sub, FontId::proportional(size), th.dim);
        let r = r.with_min_y(r.top() + size * 2.0 + 30.0);
        let note = match shown {
            None => Some("Lecture…".into()),
            Some(d) if d.remote => Some("Les tailles ne sont pas calculées sur un partage".into()),
            Some(d) if d.failed => Some("Dossier illisible".into()),
            Some(d) if d.total == 0 && d.less => Some(ix.live(path_key(real)).filter(|n| *n > 0).map_or("Calcul des tailles…".into(), |n| format!("Calcul des tailles… {}", human(n)))),
            Some(d) if d.parts.is_empty() => Some("Dossier vide".into()),
            Some(d) if d.total == 0 => Some("Rien qui prenne de la place".into()),
            _ => None,
        };
        if let Some(s) = note {
            p.text(r.center_top() + vec2(0.0, r.height() * 0.35), Align2::CENTER_CENTER, s, FontId::proportional(size), th.dim);
            return None;
        }
        let d = shown?;
        // Disque et liste, l'un sous l'autre ou côte à côte selon la place.
        let line = (size + 11.0).round();
        let (side, rows) = if r.width() > r.height() * 1.25 {
            let s = r.height().min(r.width() * 0.55);
            (s, Rect::from_min_max(pos2(r.left() + s + 20.0, r.top()), r.max))
        } else {
            let s = r.width().min(r.height() * 0.64).min(560.0);
            (s, r.with_min_y(r.top() + s + 14.0))
        };
        let c = if rows.top() > r.top() { pos2(r.center().x, r.top() + side / 2.0) } else { r.min + Vec2::splat(side / 2.0) };
        let geo = Geo { c, hole: side * 0.13, ring: side * 0.37 / DEPTH as f32 };

        let re = ui.interact(rect, Id::unique("anneaux"), Sense::click());
        let at = re.hover_pos();
        let first: Vec<&Part> = d.parts.iter().filter(|q| q.depth == 0).collect();
        let room = (rows.height() / line).floor().max(0.0) as usize;
        let fit = if first.len() > room { room.saturating_sub(1) } else { first.len() };
        let row = |i: usize| Rect::from_min_size(rows.min + vec2(0.0, i as f32 * line), vec2(rows.width(), line));
        let up = d.real.parent().filter(|_| at.is_some_and(|q| q.distance(c) < geo.hole));
        let over = at.and_then(|q| d.parts.iter().find(|s| geo.hit(s, q)).or_else(|| (0..fit).find(|&i| row(i).contains(q)).map(|i| first[i])));

        // Toutes les parts d'un seul tenant, puis les séparations par-dessus.
        let paint = |s: &Part| {
            let hues = if th.dark { DARK } else { LIGHT };
            let base = hues.get(s.hue).map_or(mix(th.bg, th.text, 0.42), |h| Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, *h as u8));
            let far = s.depth as f32 * 0.13 + if s.what == What::Dir { 0.0 } else { 0.22 };
            mix(base, th.bg, if over.is_none_or(|o| lit(o, s)) { far } else { 0.45 + far / 2.0 })
        };
        let mut m = Mesh::default();
        d.parts.iter().for_each(|s| geo.fill(&mut m, s, paint(s)));
        p.add(m);
        for s in d.parts.iter().filter(|s| s.span < 0.9999) {
            let (a, b) = geo.radii(s);
            let w = (s.span as f32 * TAU * a * 0.3).clamp(0.4, 1.6);
            for t in [s.at, s.at + s.span] {
                p.line_segment([geo.point(a, t as f32), geo.point(b, t as f32)], Stroke::new(w, th.bg));
            }
        }
        for i in 0..=DEPTH {
            p.circle_stroke(c, geo.hole + geo.ring * i as f32, Stroke::new(2.0, th.bg));
        }
        for s in first.iter().filter(|s| s.span as f32 * TAU * (geo.hole + geo.ring / 2.0) > size * 2.6 && geo.ring > size * 1.6) {
            let k = paint(s);
            p.text(geo.point(geo.hole + geo.ring / 2.0, (s.at + s.span / 2.0) as f32), Align2::CENTER_CENTER, percent(s.span), semi(size - 2.0), flair::on(k, th));
        }
        if up.is_some() {
            p.circle_filled(c, geo.hole - 3.0, mix(th.bg, th.text, 0.12));
        }
        let big = if up.is_some() { "Remonter".into() } else { format!("{}{}", if d.less { "≥ " } else { "" }, human(d.total)) };
        let f = bold((geo.hole * 0.32).clamp(9.0, size + 5.0));
        p.text(c, Align2::CENTER_CENTER, big, f, if up.is_some() { th.bright } else { th.accent });

        self::rows(&p, th, size, &first[..fit], over, row, paint);
        if fit < first.len() && room > 0 {
            p.text(row(fit).left_center() + vec2(26.0, 0.0), Align2::LEFT_CENTER, format!("et {} de plus", first.len() - fit), FontId::proportional(size), th.dim);
        }
        if let (Some(q), Some(s)) = (at.filter(|q| q.distance(c) <= geo.hole + geo.ring * DEPTH as f32), over) {
            let mut name = s.path.strip_prefix(&d.real).unwrap_or(&s.path).to_string_lossy().into_owned();
            if let What::Rest(_) = s.what {
                name = if name.is_empty() { s.name() } else { format!("{name} : {}", s.name()) };
            }
            tip(&p, rect, q, th, size, &name, &format!("{}  ·  {}", human(s.size), percent(s.span)));
        }
        let b = Rect::from_min_size(pos2(rect.right() - 96.0, rect.top() + 14.0), vec2(80.0, 26.0));
        if crate::ram_ui::pill(ui, b, Id::unique("anneaux-carte"), th, "Carte", th.accent) {
            return Some(Go::Map(d.real.clone()));
        }
        if up.is_some() || over.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if !re.clicked() {
            return None;
        }
        match (up, over) {
            (Some(u), _) => Some(Go::Into(u.into())),
            (_, Some(s)) if s.what == What::File => Some(Go::On(s.path.clone())),
            (_, Some(s)) => Some(Go::Into(s.path.clone())),
            _ => None,
        }
    }
}

/// `s` reste vive quand `o` est survolée : elle-même, ce qu'elle contient, ce qui la contient.
fn lit(o: &Part, s: &Part) -> bool {
    let rest = |x: &Part| matches!(x.what, What::Rest(_));
    std::ptr::eq(o, s) || (!rest(o) && s.path.starts_with(&o.path)) || (!rest(s) && o.path.starts_with(&s.path))
}

fn percent(f: f64) -> String {
    if f < 0.01 { "< 1 %".into() } else { format!("{:.0} %", f * 100.0) }
}

fn rows(p: &Painter, th: &Theme, size: f32, parts: &[&Part], over: Option<&Part>, row: impl Fn(usize) -> Rect, paint: impl Fn(&Part) -> Color32) {
    let f = FontId::proportional(size);
    for (i, s) in parts.iter().enumerate() {
        let r = row(i);
        if over.is_some_and(|o| std::ptr::eq(o, *s)) {
            p.rect_filled(r, 5.0, mix(th.bg, th.text, 0.1));
        }
        let y = r.center().y;
        p.rect_filled(Rect::from_center_size(pos2(r.left() + 13.0, y), vec2(10.0, 10.0)), 3.0, paint(s));
        let right = r.right() - 8.0;
        p.text(pos2(right, y), Align2::RIGHT_CENTER, percent(s.span), f.clone(), th.dim);
        p.text(pos2(right - size * 4.0, y), Align2::RIGHT_CENTER, human(s.size), f.clone(), th.text);
        let x = r.left() + 26.0;
        let ink = if s.what == What::Dir { th.bright } else { th.text };
        let g = elide(p, &s.name(), f.clone(), ink, right - size * 9.5 - x);
        p.galley(pos2(x, y - g.size().y / 2.0), g, ink);
    }
}

pub fn tip(p: &Painter, area: Rect, q: Pos2, th: &Theme, size: f32, name: &str, info: &str) {
    let a = elide(p, name, semi(size), th.bright, area.width() - 40.0);
    let b = p.layout_no_wrap(info.into(), FontId::proportional(size), th.text);
    let s = vec2(a.size().x.max(b.size().x) + 20.0, a.size().y + b.size().y + 14.0);
    let x = (q.x + 14.0).min(area.right() - s.x - 6.0).max(area.left() + 6.0);
    let y = if q.y + 18.0 + s.y > area.bottom() { q.y - s.y - 10.0 } else { q.y + 18.0 };
    let r = Rect::from_min_size(pos2(x, y), s);
    p.rect(r, 7.0, th.raised, Stroke::new(1.0, mix(th.bg, th.text, 0.25)), egui::StrokeKind::Inside);
    let y = r.top() + 7.0 + a.size().y;
    p.galley(r.min + vec2(10.0, 7.0), a, th.bright);
    p.galley(pos2(r.left() + 10.0, y), b, th.text);
}

struct Geo {
    c: Pos2,
    hole: f32,
    ring: f32,
}

impl Geo {
    fn radii(&self, s: &Part) -> (f32, f32) {
        let a = self.hole + self.ring * s.depth as f32;
        (a, a + self.ring)
    }
    /// `t` en tours, depuis le haut, dans le sens des aiguilles.
    fn point(&self, r: f32, t: f32) -> Pos2 {
        let (s, c) = (t * TAU).sin_cos();
        self.c + vec2(s, -c) * r
    }
    fn hit(&self, s: &Part, q: Pos2) -> bool {
        let (v, (a, b)) = (q - self.c, self.radii(s));
        let t = (v.x.atan2(-v.y) / TAU).rem_euclid(1.0) as f64;
        (a..b).contains(&v.length()) && t >= s.at && t < s.at + s.span
    }
    fn fill(&self, m: &mut Mesh, s: &Part, c: Color32) {
        let (a, b) = self.radii(s);
        let n = (s.span as f32 * TAU * b / 4.0).ceil().max(1.0) as u32;
        let i0 = m.vertices.len() as u32;
        for i in 0..=n {
            let t = s.at as f32 + s.span as f32 * i as f32 / n as f32;
            m.colored_vertex(self.point(a, t), c);
            m.colored_vertex(self.point(b, t), c);
        }
        for i in (0..n).map(|i| i0 + 2 * i) {
            m.add_triangle(i, i + 1, i + 2);
            m.add_triangle(i + 1, i + 3, i + 2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_du_disque() {
        let t = crate::ops::tests::tmp("anneaux");
        let r = t.0.clone();
        std::fs::create_dir_all(r.join("gros/dedans")).unwrap();
        std::fs::create_dir(r.join("inconnu")).unwrap();
        std::fs::write(r.join("gros/dedans/x"), vec![0; 6000]).unwrap();
        std::fs::write(r.join("gros/y"), vec![0; 2100]).unwrap();
        std::fs::write(r.join("z"), vec![0; 1890]).unwrap();
        (0..5).for_each(|i| std::fs::write(r.join(format!("p{i}")), [0; 2]).unwrap());
        let (g, d) = (path_key(&r.join("gros")), path_key(&r.join("gros/dedans")));
        let size = |k: Key| (k == g).then_some(8100).or((k == d).then_some(6000)).map(|size| Dir { size, ..Default::default() });
        let disc = scan(r.clone(), &size, &AtomicBool::new(false));
        assert!(disc.less && !disc.remote && !disc.failed);
        assert_eq!(disc.total, 10_000);
        let v: Vec<_> = disc.parts.iter().map(|s| (s.path.strip_prefix(&r).unwrap().to_str().unwrap(), s.depth, s.hue, (s.at * 1000.0).round() as u32, (s.span * 1000.0).round() as u32)).collect();
        assert_eq!(v, [("gros", 0, 0, 0, 810), ("gros/dedans", 1, 1, 0, 600), ("gros/dedans/x", 2, 1, 0, 600), ("gros/y", 1, 2, 600, 210), ("z", 0, 1, 810, 189), ("", 0, usize::MAX, 999, 1)]);
        assert_eq!(disc.parts[5].what, What::Rest(8));

        // Le point au milieu d'une part tombe dans elle, et dans elle seule.
        let geo = Geo { c: pos2(100.0, 100.0), hole: 20.0, ring: 15.0 };
        for (i, s) in disc.parts.iter().enumerate() {
            let q = geo.point(geo.radii(s).0 + 7.0, (s.at + s.span / 2.0) as f32);
            assert_eq!(disc.parts.iter().position(|s| geo.hit(s, q)), Some(i));
        }
        let on = |o: usize| (0..6).filter(|&i| lit(&disc.parts[o], &disc.parts[i])).collect::<Vec<_>>();
        assert_eq!((on(0), on(3), on(5)), (vec![0, 1, 2, 3], vec![0, 3], vec![5]));
    }
}
