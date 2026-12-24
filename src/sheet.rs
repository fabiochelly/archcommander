//! Pages à parcourir et à zoomer : PDF (rendu par poppler) et images.
//!
//! Rien n'est dessiné sur le fil de l'interface : elle dit ce qu'elle voit, des
//! ouvriers rendent les pages à la bonne finesse, et l'ancien rendu reste étiré
//! à l'écran en attendant. Très agrandie, seule la partie visible d'une page
//! est rendue finement.

use crate::theme::{mix, Theme};
use egui::{pos2, vec2, Align2, Color32, ColorImage, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, Ui, Vec2};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const WORKERS: usize = 2;
const MARGIN: f32 = 12.0;
const GAP: f32 = 10.0;
/// Au-delà, la page entière n'est plus rendue à pleine finesse.
const WHOLE: f32 = 6e6;
/// Hauteur des bandes, et pixels confiés à la carte graphique par image.
const STRIP: usize = 256;
const UPLOAD: usize = 900_000;

enum Source {
    Pdf(PathBuf),
    /// Dans son format d'origine, sur 8 bits : une photo n'a pas de transparence.
    Image(image::DynamicImage),
}

/// Rendu voulu : page, largeur en pixels de la page entière, partie (x, y, l, h).
type Key = (usize, u32, Option<[u32; 4]>);

struct Strip {
    /// En fraction de la page.
    at: Rect,
    image: Option<ColorImage>,
    texture: Option<TextureHandle>,
}

struct Piece {
    key: Key,
    at: Rect,
    strips: Vec<Strip>,
}

impl Piece {
    fn ready(&self) -> bool {
        self.strips.iter().all(|s| s.texture.is_some())
    }
}

#[derive(Default)]
struct Page {
    whole: Option<Piece>,
    detail: Option<Piece>,
    coming: Vec<Piece>,
    failed: bool,
}

#[derive(Default)]
struct Queue {
    wish: Vec<Key>,
    running: Vec<Key>,
    done: Vec<(Key, Option<Piece>)>,
    children: [Option<Child>; WORKERS],
    closed: bool,
}

struct Shared {
    source: Source,
    sizes: Vec<Vec2>,
    queue: Mutex<Queue>,
    bell: Condvar,
}

pub struct Sheet {
    shared: Arc<Shared>,
    /// Cumul des hauteurs avant chaque page, sans les intervalles.
    tops: Vec<f32>,
    widest: f32,
    pages: HashMap<usize, Page>,
    /// Points d'écran par unité de page ; `None` : ajusté.
    zoom: Option<f32>,
    off: Vec2,
    changed: Option<Instant>,
    shown: (f32, usize),
    view: Vec2,
}

impl Drop for Sheet {
    fn drop(&mut self) {
        let mut q = self.shared.queue.lock().unwrap();
        q.closed = true;
        // Un PDF lourd ne doit pas occuper la machine une fois refermé.
        for c in q.children.iter_mut().flatten() {
            let _ = c.kill();
        }
        self.shared.bell.notify_all();
    }
}

/// Lecture d'un PDF : tailles des pages. `Err` : message pour l'utilisateur.
pub fn pdf(path: &Path, ctx: &egui::Context) -> Result<Sheet, String> {
    let o = Command::new("pdfinfo")
        .args(["-f", "1", "-l", "100000"])
        .arg(path)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "pdfinfo est introuvable (paquet poppler)".to_string())?;
    let sizes = page_sizes(&String::from_utf8_lossy(&o.stdout));
    if sizes.is_empty() {
        let e = String::from_utf8_lossy(&o.stderr);
        return Err(if e.contains("assword") { "PDF protégé par un mot de passe".into() } else { "PDF illisible".into() });
    }
    Ok(Sheet::new(Source::Pdf(path.into()), sizes, ctx))
}

pub fn image(i: image::DynamicImage, ctx: &egui::Context) -> Sheet {
    use image::DynamicImage::*;
    let i = match i {
        ImageLuma8(_) | ImageRgb8(_) | ImageRgba8(_) => i,
        _ if i.color().has_alpha() => i.into_rgba8().into(),
        _ => i.into_rgb8().into(),
    };
    let size = vec2(i.width() as f32, i.height() as f32);
    Sheet::new(Source::Image(i), vec![size], ctx)
}

/// « Page    1 size: 595.28 x 841.89 pts (A4) » puis « Page    1 rot:  90 ».
fn page_sizes(s: &str) -> Vec<Vec2> {
    let mut v: Vec<Vec2> = vec![];
    for l in s.lines().filter_map(|l| l.strip_prefix("Page ")) {
        let w: Vec<&str> = l.split_whitespace().collect();
        match w[..] {
            [_, "size:", x, "x", y, ..] => {
                let n = |s: &str| s.parse::<f32>().ok().filter(|n| n.is_finite() && *n >= 1.0).unwrap_or(100.0);
                v.push(vec2(n(x), n(y)));
            }
            [_, "rot:", r] if r == "90" || r == "270" => {
                if let Some(s) = v.last_mut() {
                    *s = vec2(s.y, s.x);
                }
            }
            _ => {}
        }
    }
    v
}

/// Image PPM binaire, telle qu'écrite par pdftoppm.
fn ppm(b: &[u8]) -> Option<ColorImage> {
    let (mut at, mut n) = (2, [0usize; 3]);
    for x in &mut n {
        while b.get(at)?.is_ascii_whitespace() {
            at += 1;
        }
        while b.get(at)?.is_ascii_digit() {
            *x = *x * 10 + (b[at] - b'0') as usize;
            at += 1;
        }
    }
    let px = b.get(at + 1..at + 1 + n[0] * n[1] * 3)?;
    (b.starts_with(b"P6") && n[2] == 255 && !px.is_empty()).then(|| ColorImage::new([n[0], n[1]], px.as_chunks::<3>().0.iter().map(|c| Color32::from_rgb(c[0], c[1], c[2])).collect()))
}

/// Image entière ramenée à `size`, ou une partie telle quelle.
fn picture<P: image::Pixel<Subpixel = u8> + 'static>(i: &image::ImageBuffer<P, Vec<u8>>, part: Option<[u32; 4]>, [w, h]: [u32; 2]) -> ColorImage {
    use image::GenericImageView;
    let ink = |p: P| {
        let [r, g, b, a] = p.to_rgba().0;
        Color32::from_rgba_unmultiplied(r, g, b, a)
    };
    if part.is_none() && w < i.width() {
        let r = image::imageops::thumbnail(i, w, h);
        return ColorImage::new([w as usize, h as usize], r.pixels().map(|p| ink(*p)).collect());
    }
    let [x, y, w, h] = part.unwrap_or([0, 0, i.width(), i.height()]);
    ColorImage::new([w as usize, h as usize], i.view(x, y, w, h).pixels().map(|p| ink(p.2)).collect())
}

impl Shared {
    fn pixels(&self, (page, width, _): Key) -> [u32; 2] {
        let s = self.sizes[page];
        [width.max(1), ((width as f32 * s.y / s.x).round() as u32).max(1)]
    }

    fn render(&self, key: Key, slot: usize) -> Option<ColorImage> {
        let [w, h] = self.pixels(key);
        match &self.source {
            Source::Pdf(path) => {
                let n = (key.0 + 1).to_string();
                let mut c = Command::new("pdftoppm");
                c.args(["-cropbox", "-f", &n, "-l", &n, "-scale-to-x", &w.to_string(), "-scale-to-y", &h.to_string()]);
                if let Some(r) = key.2 {
                    for (a, v) in ["-x", "-y", "-W", "-H"].iter().zip(r) {
                        c.arg(a).arg(v.to_string());
                    }
                }
                let mut ch = c.arg(path).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
                let mut out = ch.stdout.take()?;
                {
                    let mut q = self.queue.lock().unwrap();
                    if q.closed {
                        let _ = ch.kill();
                    }
                    q.children[slot] = Some(ch);
                }
                let mut b = Vec::with_capacity(key.2.map_or(w * h, |r| r[2] * r[3]) as usize * 3 + 32);
                let _ = out.read_to_end(&mut b);
                let ch = self.queue.lock().unwrap().children[slot].take();
                let _ = ch.map(|mut c| c.wait());
                ppm(&b)
            }
            Source::Image(i) => {
                use image::DynamicImage::*;
                match i {
                    ImageLuma8(i) => Some(picture(i, key.2, [w, h])),
                    ImageRgb8(i) => Some(picture(i, key.2, [w, h])),
                    ImageRgba8(i) => Some(picture(i, key.2, [w, h])),
                    _ => None,
                }
            }
        }
    }

    fn work(&self, slot: usize, wake: &egui::Context) {
        loop {
            let key = {
                let mut q = self.queue.lock().unwrap();
                loop {
                    if q.closed {
                        return;
                    }
                    if !q.wish.is_empty() {
                        break;
                    }
                    q = self.bell.wait(q).unwrap();
                }
                let k = q.wish.remove(0);
                q.running.push(k);
                k
            };
            let piece = self.render(key, slot).map(|i| cut(key, self.pixels(key), i));
            let mut q = self.queue.lock().unwrap();
            q.running.retain(|k| *k != key);
            q.done.push((key, piece));
            drop(q);
            wake.request_repaint();
        }
    }
}

/// Découpe en bandes, envoyées à la carte graphique sur plusieurs images.
fn cut(key: Key, [w, h]: [u32; 2], i: ColorImage) -> Piece {
    let [iw, ih] = i.resolution();
    let at = match key.2 {
        Some([x, y, _, _]) => Rect::from_min_size(pos2(x as f32 / w as f32, y as f32 / h as f32), vec2(iw as f32 / w as f32, ih as f32 / h as f32)),
        None => Rect::from_min_size(Pos2::ZERO, vec2(1.0, 1.0)),
    };
    let strips = i
        .pixels()
        .chunks(iw * STRIP)
        .enumerate()
        .map(|(n, px)| {
            let rows = px.len() / iw;
            let y = |r: usize| at.top() + at.height() * r as f32 / ih as f32;
            Strip {
                at: Rect::from_min_max(pos2(at.left(), y(n * STRIP)), pos2(at.right(), y(n * STRIP + rows))),
                image: Some(ColorImage::new([iw, rows], px.to_vec())),
                texture: None,
            }
        })
        .collect();
    Piece { key, at, strips }
}

impl Sheet {
    fn new(source: Source, sizes: Vec<Vec2>, ctx: &egui::Context) -> Sheet {
        let mut y = 0.0;
        let tops = sizes
            .iter()
            .map(|s| {
                y += s.y;
                y - s.y
            })
            .collect();
        let widest = sizes.iter().fold(1.0, |a: f32, s| a.max(s.x));
        let shared = Arc::new(Shared { source, sizes, queue: Default::default(), bell: Condvar::new() });
        for slot in 0..WORKERS {
            let (s, c) = (shared.clone(), ctx.clone());
            std::thread::spawn(move || s.work(slot, &c));
        }
        Sheet { shared, tops, widest, pages: HashMap::new(), zoom: None, off: Vec2::ZERO, changed: None, shown: (1.0, 0), view: Vec2::ZERO }
    }

    pub fn is_image(&self) -> bool {
        matches!(self.shared.source, Source::Image(_))
    }

    /// Unités d'écran d'une page à 100 % : un pixel pour une image, 96 points
    /// par pouce pour un PDF.
    fn natural(&self, ppp: f32) -> f32 {
        if self.is_image() { 1.0 / ppp } else { 96.0 / 72.0 }
    }

    fn fitted(&self, view: Vec2, ppp: f32) -> f32 {
        let w = (view.x - 2.0 * MARGIN).max(20.0) / self.widest;
        if self.is_image() {
            w.min((view.y - 2.0 * MARGIN).max(20.0) / self.shared.sizes[0].y).min(1.0 / ppp)
        } else {
            w.min(2.0 * self.natural(ppp))
        }
    }

    fn top(&self, i: usize, z: f32) -> f32 {
        MARGIN + self.tops[i] * z + GAP * i as f32
    }

    /// Page à cette hauteur du contenu.
    fn page_at(&self, y: f32, z: f32) -> usize {
        let (mut a, mut b) = (0, self.tops.len());
        while b - a > 1 {
            let m = (a + b) / 2;
            if self.top(m, z) <= y { a = m } else { b = m }
        }
        a
    }

    fn content(&self, z: f32) -> Vec2 {
        let last = self.tops.len() - 1;
        vec2(self.widest * z + 2.0 * MARGIN, self.top(last, z) + self.shared.sizes[last].y * z + MARGIN)
    }

    /// Change le zoom en gardant en place ce qui est sous `at` (depuis le coin
    /// de la vue).
    fn zoom_at(&mut self, from: f32, to: f32, at: Vec2) {
        let side = |z: f32| ((self.view.x - self.content(z).x) / 2.0).max(0.0) + MARGIN;
        let c = self.off + at;
        let i = self.page_at(c.y, from);
        let inside = vec2(c.x - side(from), c.y - self.top(i, from)) / from;
        // L'intervalle entre deux pages, lui, ne grandit pas.
        let y = inside.y.min(self.shared.sizes[i].y);
        self.off = vec2(side(to) + inside.x * to, self.top(i, to) + y * to + (inside.y - y) * from) - at;
        self.zoom = Some(to);
        self.changed = Some(Instant::now());
    }

    /// `steps` crans de zoom ; 0 revient à l'ajustement.
    pub fn zoom_by(&mut self, steps: f32) {
        if steps == 0.0 {
            (self.zoom, self.off.x, self.changed) = (None, 0.0, Some(Instant::now()));
        } else {
            let to = self.shown.0 * 1.2f32.powf(steps);
            self.zoom_at(self.shown.0, to, self.view / 2.0);
        }
    }

    pub fn is_zoomed(&self) -> bool {
        self.zoom.is_some()
    }

    /// Déplacement en fractions de la vue.
    pub fn go(&mut self, by: Vec2) {
        self.off += by * self.view;
    }

    /// Page suivante ou précédente.
    pub fn turn(&mut self, d: isize) {
        let i = self.shown.1.saturating_add_signed(d).min(self.tops.len() - 1);
        self.off.y = self.top(i, self.shown.0) - GAP;
    }

    /// Affiche et rend l'état pour le pied de page.
    pub fn ui(&mut self, ui: &mut Ui, area: Rect, th: &Theme, size: f32) -> String {
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let resp = ui.interact(area, ui.scope_id().with("pages"), Sense::click_and_drag());
        self.view = area.size();
        let natural = self.natural(ppp);
        let mut z = self.zoom.unwrap_or_else(|| self.fitted(area.size(), ppp));
        if self.zoom.is_none() && self.shown.0 != z && self.shown.0 > 0.0 {
            // Panneau élargi : rester sur la même page.
            let i = self.page_at(self.off.y, self.shown.0);
            let f = (self.off.y - self.top(i, self.shown.0)) / self.shown.0;
            self.off.y = if self.off.y <= MARGIN { self.off.y } else { self.top(i, z) + f * z };
            self.changed = Some(Instant::now());
        }

        if let Some(p) = ui.input(|i| i.pointer.hover_pos()).filter(|_| resp.contains_pointer()) {
            let k = crate::wheel::zoom(&ctx);
            if k != 1.0 {
                let to = (z * k).clamp(natural * 0.05, natural * 16.0);
                self.zoom_at(z, to, p - area.min);
                z = to;
            }
            let d = crate::wheel::take(&ctx);
            self.off -= d;
        }
        z = z.clamp(natural * 0.02, natural * 16.0);
        if resp.dragged() {
            self.off -= resp.drag_delta();
        }
        let content = self.content(z);
        let max = (content - area.size()).max(Vec2::ZERO);
        let over = max.x > 0.5 || max.y > 0.5;
        if over && resp.hovered() {
            ctx.set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
        let held = self.off.clamp(Vec2::ZERO, max);
        if held.y != self.off.y {
            crate::wheel::stop(&ctx);
        }
        self.off = held;
        bars(ui, area, content, &mut self.off, th);

        // Arrivées : l'image passe par bandes à la carte graphique.
        let done = std::mem::take(&mut self.shared.queue.lock().unwrap().done);
        for (k, p) in done {
            let page = self.pages.entry(k.0).or_default();
            match p {
                Some(p) => {
                    page.coming.retain(|c| c.key.2.is_some() != k.2.is_some());
                    page.coming.push(p);
                }
                None => page.failed = true,
            }
        }

        let snap = |v: f32| (v * ppp).round() / ppp;
        let origin = area.min + vec2(((area.width() - content.x) / 2.0).max(0.0), if self.is_image() { ((area.height() - content.y) / 2.0).max(0.0) } else { 0.0 }) - self.off;
        let first = self.page_at(self.off.y, z);
        let mut last = first;
        while last + 1 < self.tops.len() && self.top(last + 1, z) < self.off.y + area.height() {
            last += 1;
        }
        let settled = self.changed.is_none_or(|t| t.elapsed() > Duration::from_millis(90));
        if !settled {
            ctx.request_repaint_after(Duration::from_millis(95));
        }
        let (mut budget, mut wish) = (UPLOAD as isize, vec![]);
        let painter = ui.painter_at(area);
        // Les voisines d'avance, après celles à l'écran.
        let near = (first..=last).chain((last + 1..self.tops.len()).take(2)).chain((0..first).rev().take(1));
        for i in near {
            let s = self.shared.sizes[i];
            let min = origin + vec2(MARGIN + (self.widest - s.x) * z / 2.0, self.top(i, z));
            let r = Rect::from_min_max(pos2(snap(min.x), snap(min.y)), pos2(snap(min.x + s.x * z), snap(min.y + s.y * z)));
            let on = r.intersects(area);
            let page = self.pages.entry(i).or_default();

            for c in &mut page.coming {
                for s in &mut c.strips {
                    if budget > 0 && s.texture.is_none() {
                        let img = s.image.take().unwrap_or_default();
                        budget -= (img.width() * img.height()) as isize;
                        s.texture = Some(ctx.load_texture("page", img, egui::TextureOptions::LINEAR));
                    }
                }
            }
            if budget <= 0 {
                ctx.request_repaint();
            }
            while let Some(n) = page.coming.iter().position(Piece::ready) {
                let p = page.coming.remove(n);
                let place = if p.key.2.is_some() { &mut page.detail } else { &mut page.whole };
                *place = Some(p);
            }

            // Largeur utile, en pixels de l'écran, sans dépasser ceux de l'image.
            let mut w = (r.width() * ppp).round().max(1.0);
            if let Source::Image(im) = &self.shared.source {
                w = w.min(im.width() as f32);
            }
            let ratio = s.y / s.x;
            let whole = w.min((WHOLE / ratio).sqrt()).max(1.0) as u32;
            let mut ask = |k: Key, page: &Page| {
                if !page.failed && !page.coming.iter().any(|c| c.key == k) {
                    wish.push(k);
                }
            };
            if page.whole.as_ref().is_none_or(|p| p.key.1 != whole && settled) {
                ask((i, whole, None), page);
            }
            if (whole as f32) < w - 1.0 {
                if on && settled {
                    let full = self.shared.pixels((i, w as u32, None)).map(|n| n as f32);
                    let v = r.intersect(area);
                    let px = |p: Pos2| vec2((p.x - r.left()) / r.width() * full[0], (p.y - r.top()) / r.height() * full[1]);
                    let (a, b) = (px(v.min), px(v.max));
                    let seen = Rect::from_min_max(pos2(a.x / full[0], a.y / full[1]), pos2(b.x / full[0], b.y / full[1]));
                    let fine = |p: &Piece| p.key.1 == w as u32 && p.at.expand(2.0 / full[0]).contains_rect(seen);
                    if !page.detail.as_ref().is_some_and(&fine) && !page.coming.iter().any(|p| p.key.2.is_some() && fine(p)) {
                        let more = (b - a) * 0.3;
                        let down = |v: f32| (v.max(0.0) / 256.0).floor() * 256.0;
                        let up = |v: f32, m: f32| ((v / 256.0).ceil() * 256.0).min(m);
                        let (x, y) = (down(a.x - more.x), down(a.y - more.y));
                        let (x2, y2) = (up(b.x + more.x, full[0]), up(b.y + more.y, full[1]));
                        if x2 > x && y2 > y {
                            ask((i, w as u32, Some([x as u32, y as u32, (x2 - x) as u32, (y2 - y) as u32])), page);
                        }
                    }
                }
            } else {
                page.detail = None;
            }

            if !on {
                continue;
            }
            if !self.is_image() {
                painter.rect_filled(r, 0.0, Color32::WHITE);
            }
            let page = &self.pages[&i];
            let part = |u: Rect| {
                let at = |p: Pos2| pos2(snap(r.left() + p.x * r.width()), snap(r.top() + p.y * r.height()));
                Rect::from_min_max(at(u.min), at(u.max))
            };
            for p in page.whole.iter().chain(&page.detail) {
                for s in &p.strips {
                    if let Some(t) = &s.texture {
                        painter.image(t.id(), part(s.at), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
                    }
                }
            }
            if page.failed {
                painter.text(r.center(), Align2::CENTER_CENTER, "Page illisible", FontId::proportional(size), Color32::DARK_GRAY);
            }
            if !self.is_image() {
                painter.rect_stroke(r, 0.0, Stroke::new(1.0, mix(th.bg, th.text, 0.25)), StrokeKind::Outside);
            }
        }
        self.pages.retain(|i, _| (first.saturating_sub(3)..=last + 4).contains(i));
        {
            let mut q = self.shared.queue.lock().unwrap();
            wish.retain(|k| !q.running.contains(k) && !q.done.iter().any(|d| d.0 == *k));
            if q.wish != wish {
                q.wish = wish;
                self.shared.bell.notify_all();
            }
        }

        let middle = self.page_at(self.off.y + area.height() / 2.0, z);
        self.shown = (z, middle);
        let pc = format!("{:.0} %", z / natural * 100.0);
        if self.is_image() {
            let s = self.shared.sizes[0];
            format!("{} × {}   {pc}", s.x, s.y)
        } else {
            format!("Page {} / {}   {pc}", middle + 1, self.tops.len())
        }
    }
}

/// Barres de défilement, seulement là où le contenu dépasse.
fn bars(ui: &Ui, area: Rect, content: Vec2, off: &mut Vec2, th: &Theme) {
    const W: f32 = 12.0;
    for v in [true, false] {
        let (view, all, o) = if v { (area.height(), content.y, &mut off.y) } else { (area.width(), content.x, &mut off.x) };
        if all <= view + 0.5 {
            continue;
        }
        let track = if v {
            Rect::from_min_max(pos2(area.right() - W, area.top()), area.max)
        } else {
            Rect::from_min_max(pos2(area.left(), area.bottom() - W), pos2(area.right() - W, area.bottom()))
        };
        let long = if v { track.height() } else { track.width() };
        let knob = (long * view / all).clamp(28.0, long);
        let re = ui.interact(track, ui.scope_id().with(("barre", v)), Sense::click_and_drag());
        if let Some(p) = re.interact_pointer_pos() {
            let at = if v { p.y - track.top() } else { p.x - track.left() };
            let id = re.id.with("prise");
            let start = |o: f32| o / (all - view) * (long - knob);
            if ui.input(|i| i.pointer.any_pressed()) {
                let k = at - start(*o);
                ui.data_mut(|d| d.insert_temp(id, if (0.0..=knob).contains(&k) { k } else { knob / 2.0 }));
            }
            let grip = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(knob / 2.0);
            *o = ((at - grip) / (long - knob).max(1.0) * (all - view)).clamp(0.0, all - view);
        }
        let a = *o / (all - view) * (long - knob);
        let hot = re.hovered() || re.dragged();
        let t = if hot { 8.0 } else { 6.0 };
        let r = if v {
            Rect::from_min_size(pos2(track.right() - t - 2.0, track.top() + a), vec2(t, knob))
        } else {
            Rect::from_min_size(pos2(track.left() + a, track.bottom() - t - 2.0), vec2(knob, t))
        };
        // Par-dessus les pages, dessinées après.
        ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Middle, re.id)).with_clip_rect(area).rect(
            r.shrink2(if v { vec2(0.0, 2.0) } else { vec2(2.0, 0.0) }),
            t / 2.0,
            crate::theme::alpha(mix(th.bg, th.text, 0.55), if hot { 0.95 } else { 0.7 }),
            Stroke::new(1.0, crate::theme::alpha(th.bg, 0.5)),
            StrokeKind::Outside,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailles_et_ppm() {
        let s = "Title: x\nPages: 2\nPage    1 size: 595.28 x 841.89 pts (A4)\nPage    1 rot:  0\nPage    2 size: 100 x 200 pts\nPage    2 rot:  90\n";
        assert_eq!(page_sizes(s), [vec2(595.28, 841.89), vec2(200.0, 100.0)]);
        let i = ppm(b"P6\n2 1\n255\n\x01\x02\x03\x0a\x0b\x0c").unwrap();
        assert_eq!((i.resolution(), i.pixels()[1]), ([2, 1], Color32::from_rgb(10, 11, 12)));
        assert!(ppm(b"P6\n2 2\n255\n\x01").is_none() && ppm(b"").is_none());
    }

    /// Garder le format d'origine ne change aucun pixel.
    #[test]
    fn formats_d_image() {
        let rgb = image::RgbImage::from_fn(90, 60, |x, y| image::Rgb([x as u8 * 2, y as u8 * 3, (x * y) as u8]));
        let rgba = image::DynamicImage::from(rgb.clone()).into_rgba8();
        for (part, size) in [(None, [90, 60]), (None, [31, 20]), (Some([10, 5, 40, 30]), [900, 600])] {
            let (a, b) = (picture(&rgb, part, size), picture(&rgba, part, size));
            assert!(a.resolution() == b.resolution() && a.pixels() == b.pixels(), "{part:?}");
        }
        assert_eq!(picture(&rgb, Some([10, 5, 40, 30]), [900, 600]).pixels()[41], Color32::from_rgb(22, 18, 66));
    }

    #[test]
    fn zoom_sous_le_pointeur() {
        let c = egui::Context::default();
        let mut s = Sheet::new(Source::Pdf("/nulle/part".into()), vec![vec2(600.0, 800.0); 50], &c);
        s.view = vec2(900.0, 700.0);
        s.off = vec2(0.0, 7100.0);
        let at = vec2(500.0, 300.0);
        let place = |s: &Sheet, z: f32| {
            let p = s.off + at;
            let i = s.page_at(p.y, z);
            let side = ((s.view.x - s.content(z).x) / 2.0).max(0.0) + MARGIN;
            (i, (p.x - side) / z, (p.y - s.top(i, z)) / z)
        };
        let a = place(&s, 1.0);
        s.zoom_at(1.0, 3.0, at);
        let b = place(&s, 3.0);
        assert!(a.0 == b.0 && (a.1 - b.1).abs() < 0.1 && (a.2 - b.2).abs() < 0.1, "{a:?} {b:?}");
        // Vue plus large que la page : elle est centrée, le point reste sous le pointeur.
        assert_eq!(s.page_at(0.0, 1.0), 0);
        assert_eq!(s.page_at(1e9, 1.0), 49);
    }
}
