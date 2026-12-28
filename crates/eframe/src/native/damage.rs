//! Arch Commander : ne redessiner que ce qui change, comme foot.
//!
//! Une image est une suite de triangles. Comparée à la précédente, elle donne
//! le rectangle où elle en diffère : hors de lui, les mêmes triangles, dans le
//! même ordre, donnent les mêmes pixels. Rien n'a changé : rien n'est envoyé.

use core::cell::Cell;
use std::time::{Duration, Instant};

use egui::{ClippedPrimitive, Rect, epaint::Mesh, epaint::Primitive, mutex::Mutex};
use winit::event_loop::EventLoopProxy;

use super::winit_integration::UserEvent;

/// Zone de l'image, en pixels, origine en haut à gauche.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Nothing,
    Part([i32; 4]),
    All,
}

impl Zone {
    pub fn union(self, o: Self) -> Self {
        match (self, o) {
            (Self::Nothing, z) | (z, Self::Nothing) => z,
            (Self::Part(a), Self::Part(b)) => Self::Part([a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]),
            _ => Self::All,
        }
    }
}

/// Pour réveiller l'affichage depuis un autre fil.
static PROXY: std::sync::LazyLock<Mutex<Option<EventLoopProxy<UserEvent>>>> = std::sync::LazyLock::new(|| Mutex::new(None));

pub fn set_proxy(p: EventLoopProxy<UserEvent>) {
    *PROXY.lock() = Some(p);
}

/// Où une frappe perd du temps : jamais ce qui est tapé, seulement des durées.
pub mod delays {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    use std::sync::{LazyLock, Mutex};
    use std::time::Instant;

    static ON: AtomicBool = AtomicBool::new(false);
    static T0: LazyLock<Instant> = LazyLock::new(Instant::now);
    static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);
    /// Débuts en cours, en microsecondes : touche reçue, touche transmise,
    /// sortie lue, sortie reprise dans l'image en préparation.
    static AT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    /// Pire durée de chaque étape, et nombre de touches.
    static WORST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    static KEYS: AtomicU64 = AtomicU64::new(0);

    /// Note désormais les retards dans ce fichier.
    pub fn start(f: std::fs::File) {
        LazyLock::force(&T0);
        *LOG.lock().unwrap() = Some(f);
        ON.store(true, Relaxed);
    }

    fn now() -> u64 {
        T0.elapsed().as_micros() as u64 + 1
    }

    fn write(s: &str) {
        if let Some(f) = &mut *LOG.lock().unwrap() {
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            writeln!(f, "{t} {s}").ok();
        }
    }

    fn begin(i: usize) {
        AT[i].compare_exchange(0, now(), Relaxed, Relaxed).ok();
    }

    fn end(from: usize, step: usize, limit: u64, what: &str) {
        let t = AT[from].swap(0, Relaxed);
        let d = now().saturating_sub(t);
        // Au-delà de trois secondes, ce n'est plus la réponse à cette touche.
        if t == 0 || d > 3_000_000 {
            return;
        }
        WORST[step].fetch_max(d, Relaxed);
        if d > limit * 1000 {
            write(&format!("{} ms : {what}", d / 1000));
        }
    }

    /// Touche reçue du compositeur.
    pub fn key() {
        if ON.load(Relaxed) {
            begin(0);
            if KEYS.fetch_add(1, Relaxed) % 100 == 99 {
                let w = WORST.each_ref().map(|w| w.swap(0, Relaxed) as f32 / 1000.0);
                write(&format!("100 touches ; au pire : attente d'une image {:.1} ms, réponse du programme {:.1} ms, affichage {:.1} ms", w[0], w[1], w[2]));
            }
        }
    }

    /// Une image commence : les touches reçues partent.
    pub fn frame() {
        if ON.load(Relaxed) {
            end(0, 0, 30, "touche retenue avant l'image suivante (compositeur, ou fenêtre occupée)");
        }
    }

    /// Une touche part vers le programme.
    pub fn sent() {
        if ON.load(Relaxed) {
            begin(1);
        }
    }

    /// Le programme a écrit quelque chose.
    pub fn output() {
        if ON.load(Relaxed) {
            end(1, 1, 50, "programme du terminal lent à répondre");
            begin(2);
        }
    }

    /// L'image en préparation contient tout ce qui a été lu.
    pub fn taken() {
        if ON.load(Relaxed) {
            let t = AT[2].swap(0, Relaxed);
            if t != 0 {
                AT[3].compare_exchange(0, t, Relaxed, Relaxed).ok();
            }
        }
    }

    /// Image remise au compositeur.
    pub fn shown() {
        if ON.load(Relaxed) {
            end(3, 2, 30, "sortie lue mais affichée en retard");
        }
    }
}

/// Demande une image, si possible par le raccourci de l'application.
pub fn wake() {
    if let Some(p) = &*PROXY.lock() {
        p.send_event(UserEvent::Wake).ok();
    }
}

/// Une image complète passe au plus tard ce temps après un raccourci.
const SETTLE: Duration = Duration::from_millis(500);

// Heure de la prochaine image complète attendue.
thread_local!(static DUE: Cell<Option<Instant>> = const { Cell::new(None) });

pub fn due(when: Instant) {
    DUE.set(Some(DUE.get().map_or(when, |t| t.min(when))));
}

/// Autre chose qu'une touche ou un terminal demande une image.
pub fn full_needed() -> bool {
    DUE.get().is_some_and(|t| t <= Instant::now())
}

pub fn full_done() {
    DUE.set(None);
}

/// Après un raccourci : quand passera la prochaine image complète.
pub fn settle() -> Instant {
    let at = Instant::now() + SETTLE;
    due(at);
    DUE.get().unwrap_or(at)
}

thread_local!(static CALM: Cell<Option<Instant>> = const { Cell::new(None) });

/// Des images demandées en boucle et toutes identiques ne sont plus cadencées
/// par l'écran : à nous de le faire.
pub fn not_before(when: Instant) -> Instant {
    CALM.get().map_or(when, |t| when.max(t))
}

/// Ce que l'écran montre, et ce qu'ont changé les dernières images.
#[derive(Default)]
pub struct Canvas {
    prev: Vec<ClippedPrimitive>,
    setup: Option<([u32; 2], f32, [f32; 4])>,
    /// Zones des images d'avant, la plus récente d'abord.
    past: [Option<Zone>; 3],
    /// La fenêtre a changé d'état : le compositeur attend une image.
    pub stale: bool,
    skipped: u32,
    /// Des raccourcis ont été pris depuis la dernière image complète.
    cut: bool,
    #[cfg(feature = "verif")]
    pub shot: Option<egui::ColorImage>,
}

impl Canvas {
    /// L'image affichée peut-elle servir de base ?
    pub fn ready(&self, size: [u32; 2], ppp: f32) -> Option<[f32; 4]> {
        self.setup.filter(|s| !self.stale && s.0 == size && s.1 == ppp).map(|s| s.2)
    }

    /// Remplace ce que contient la découpe `clip`. `None` : introuvable.
    pub fn swap_in(&mut self, clip: Rect, new: Vec<ClippedPrimitive>, ppp: f32, size: [u32; 2]) -> Option<Zone> {
        let own = |p: &ClippedPrimitive| p.clip_rect == clip;
        let from = self.prev.iter().position(own)?;
        let to = from + self.prev[from..].iter().take_while(|p| own(p)).count();
        if self.prev[to..].iter().any(own) || !new.iter().all(own) {
            return None;
        }
        let mut d = Diff::default();
        d.lists(&self.prev[from..to], &new);
        self.prev.splice(from..to, new);
        self.cut = true;
        Some(d.zone(ppp, size))
    }

    /// De quoi redessiner, à rendre par `painted`.
    pub fn take(&mut self) -> Vec<ClippedPrimitive> {
        core::mem::take(&mut self.prev)
    }

    /// Zone où cette image diffère de la précédente.
    pub fn compare(&mut self, new: &[ClippedPrimitive], size: [u32; 2], ppp: f32, clear: [f32; 4], whole: bool, fresh: bool) -> Zone {
        let same = self.setup.replace((size, ppp, clear)) == Some((size, ppp, clear));
        // Une lettre dessinée pour la première fois dans un raccourci n'était pas
        // encore sur la carte.
        let late = core::mem::take(&mut self.cut) && fresh;
        if !same || whole || late || core::mem::take(&mut self.stale) {
            return Zone::All;
        }
        let mut d = Diff::default();
        d.lists(&self.prev, new);
        d.zone(ppp, size)
    }

    /// Zone à redessiner dans un tampon qui date d'il y a `age` images.
    pub fn repaint(&self, now: Zone, age: u32) -> Zone {
        match age as usize {
            0 => Zone::All,
            n if n > self.past.len() + 1 => Zone::All,
            n => self.past[..n - 1].iter().fold(now, |z, p| z.union(p.unwrap_or(Zone::All))),
        }
    }

    pub fn painted(&mut self, new: Vec<ClippedPrimitive>, now: Zone) {
        self.past.rotate_right(1);
        self.past[0] = Some(now);
        self.prev = new;
        self.skipped = 0;
        CALM.set(None);
    }

    pub fn skip(&mut self) {
        self.skipped += 1;
        CALM.set((self.skipped >= 2).then(|| Instant::now() + Duration::from_millis(8)));
    }

    /// Le tampon ne contient plus ce qu'on croit.
    pub fn forget(&mut self) {
        *self = Self::default();
    }
}

#[derive(Default)]
struct Diff {
    rect: Bounds,
    all: bool,
}

struct Bounds(Rect);

impl Default for Bounds {
    fn default() -> Self {
        Self(Rect::NOTHING)
    }
}

impl core::ops::Deref for Bounds {
    type Target = Rect;
    fn deref(&self) -> &Rect {
        &self.0
    }
}

impl Diff {
    fn zone(&self, ppp: f32, size: [u32; 2]) -> Zone {
        if self.all {
            return Zone::All;
        }
        if !self.rect.is_positive() {
            return Zone::Nothing;
        }
        // Un pixel de marge : les découpes s'arrondissent au plus proche.
        let px = |v: f32, by: f32, max: u32| ((v * ppp + by) as i32).clamp(0, max as i32);
        let r = &self.rect;
        let z = [px(r.min.x.max(0.0), -1.0, size[0]), px(r.min.y.max(0.0), -1.0, size[1]), px(r.max.x, 2.0, size[0]), px(r.max.y, 2.0, size[1])];
        if z[0] >= z[2] || z[1] >= z[3] { Zone::Nothing } else { Zone::Part(z) }
    }

    fn lists(&mut self, a: &[ClippedPrimitive], b: &[ClippedPrimitive]) {
        if a.len() == b.len() {
            for (a, b) in a.iter().zip(b) {
                self.one(a, b);
            }
            return;
        }
        // Un menu s'ouvre, un cadre apparaît : seul le milieu diffère.
        let same = |a: &ClippedPrimitive, b: &ClippedPrimitive| {
            a.clip_rect == b.clip_rect && matches!((&a.primitive, &b.primitive), (Primitive::Mesh(m), Primitive::Mesh(n)) if m == n)
        };
        let head = a.iter().zip(b).take_while(|(a, b)| same(a, b)).count();
        let (a, b) = (&a[head..], &b[head..]);
        let tail = a.iter().rev().zip(b.iter().rev()).take_while(|(a, b)| same(a, b)).count();
        for p in a[..a.len() - tail].iter().chain(&b[..b.len() - tail]) {
            self.whole(p);
        }
    }

    fn one(&mut self, a: &ClippedPrimitive, b: &ClippedPrimitive) {
        match (&a.primitive, &b.primitive) {
            (Primitive::Mesh(m), Primitive::Mesh(n)) if a.clip_rect == b.clip_rect && m.texture_id == n.texture_id => {
                if m != n {
                    self.mesh(m, n, a.clip_rect);
                }
            }
            _ => {
                self.whole(a);
                self.whole(b);
            }
        }
    }

    fn whole(&mut self, p: &ClippedPrimitive) {
        match &p.primitive {
            Primitive::Mesh(m) => self.add(bounds(m), p.clip_rect),
            Primitive::Clear(r) => self.add(*r, p.clip_rect),
            Primitive::Callback(_) => self.all = true,
        }
    }

    fn add(&mut self, r: Rect, clip: Rect) {
        let r = r.intersect(clip);
        if r.is_positive() {
            self.rect.0 |= r;
        }
    }

    /// Aligne les deux suites de triangles ; ceux qui restent sans pareil
    /// marquent la zone.
    fn mesh(&mut self, m: &Mesh, n: &Mesh, clip: Rect) {
        // Presque tout est pareil au début et à la fin : vite passé.
        let (head, tail) = alike(m, n);
        let (na, nb) = (m.indices.len() / 3 - tail, n.indices.len() / 3 - tail);
        let tri = |m: &Mesh, t: usize| [0, 1, 2].map(|k| m.vertices[m.indices[3 * t + k] as usize]);
        let eq = |i: usize, j: usize| tri(m, i) == tri(n, j);
        // Quatre d'affilée : assez pour ne pas se recaler sur un hasard.
        let sync = |i: usize, j: usize| i <= na && j <= nb && (0..4).all(|k| if i + k < na && j + k < nb { eq(i + k, j + k) } else { na - i.min(na) == nb - j.min(nb) });
        let mut zone = Rect::NOTHING;
        let mut mark = |m: &Mesh, from: usize, to: usize| {
            for t in from..to {
                for v in tri(m, t) {
                    zone.extend_with(v.pos);
                }
            }
        };
        let (mut i, mut j, mut tries) = (head, head, 0);
        while i < na && j < nb {
            if eq(i, j) {
                (i, j) = (i + 1, j + 1);
                continue;
            }
            tries += 1;
            let next = (tries <= 64)
                .then(|| (1..=48).find_map(|d| [(i + d, j + d), (i + d, j), (i, j + d)].into_iter().find(|(x, y)| sync(*x, *y))))
                .flatten();
            let Some((x, y)) = next else { break };
            mark(m, i, x);
            mark(n, j, y);
            (i, j) = (x, y);
        }
        let tail = (0..(na - i).min(nb - j)).take_while(|k| eq(na - 1 - k, nb - 1 - k)).count();
        mark(m, i, na - tail);
        mark(n, j, nb - tail);
        // Un trait sans épaisseur ne couvre aucun pixel, mais ne pas l'oublier.
        if zone.min.x <= zone.max.x {
            self.add(zone.expand(0.01), clip);
        }
    }
}

/// Combien de triangles sont les mêmes au début, puis à la fin, des deux listes.
fn alike(m: &Mesh, n: &Mesh) -> (usize, usize) {
    const LOT: usize = 32;
    let (a, b) = (&m.vertices[..], &n.vertices[..]);
    let most = a.len().min(b.len());
    let mut v = a.chunks_exact(LOT).zip(b.chunks_exact(LOT)).take_while(|(x, y)| x == y).count() * LOT;
    v += a[v..].iter().zip(&b[v..]).take_while(|(x, y)| x == y).count();
    let mut w = a.rchunks_exact(LOT).zip(b.rchunks_exact(LOT)).take_while(|(x, y)| x == y).count() * LOT;
    w += a[..a.len() - w].iter().rev().zip(b[..b.len() - w].iter().rev()).take_while(|(x, y)| x == y).count();
    debug_assert!(v <= most && w <= most);

    // Mêmes sommets, dans le même ordre : les indices doivent y rester.
    let (k, l) = (&m.indices[..], &n.indices[..]);
    let head = k.iter().zip(l).take_while(|(x, y)| x == y && (**x as usize) < v).count() / 3;
    let (from, to) = (a.len() - w, b.len() - w);
    let end = |(x, y): &(&u32, &u32)| {
        let (x, y) = (**x as usize, **y as usize);
        x >= from && y >= to && x - from == y - to
    };
    let tail = k.iter().rev().zip(l.iter().rev()).take_while(end).count() / 3;
    // Les deux ne se recouvrent pas.
    (head, tail.min(k.len() / 3 - head).min(l.len() / 3 - head))
}

fn bounds(m: &Mesh) -> Rect {
    let mut r = Rect::NOTHING;
    for v in &m.vertices {
        r.extend_with(v.pos);
    }
    r
}

/// Dessine `prims`, limité à la zone ; ils reviennent intacts.
pub fn paint(painter: &mut egui_glow::Painter, prims: &mut [ClippedPrimitive], deltas: &mut egui::TexturesDelta, size: [u32; 2], ppp: f32, clear: [f32; 4], zone: Zone) {
    let Zone::Part([x0, y0, x1, y1]) = zone else {
        painter.clear(size, clear);
        painter.paint_and_update_textures(size, ppp, prims, deltas);
        return;
    };
    {
        use glow::HasContext as _;
        let gl = painter.gl();
        // SAFETY : le contexte de cette fenêtre est courant.
        #[expect(unsafe_code)]
        unsafe {
            gl.viewport(0, 0, size[0] as i32, size[1] as i32);
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(x0, size[1] as i32 - y1, x1 - x0, y1 - y0);
            gl.clear_color(clear[0], clear[1], clear[2], clear[3]);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
    }
    let area = Rect::from_min_max(egui::pos2(x0 as f32 / ppp, y0 as f32 / ppp), egui::pos2(x1 as f32 / ppp, y1 as f32 / ppp));
    // Trier les triangles eux-mêmes coûte plus que de les envoyer.
    let mut kept = Vec::new();
    let mut part = Vec::new();
    for (i, p) in prims.iter_mut().enumerate() {
        let cut = p.clip_rect.intersect(area);
        if cut.is_positive() {
            let own = core::mem::replace(&mut p.primitive, Primitive::Mesh(Mesh::default()));
            part.push(ClippedPrimitive { clip_rect: cut, primitive: own });
            kept.push(i);
        }
    }
    painter.paint_and_update_textures(size, ppp, &part, deltas);
    for (i, p) in kept.into_iter().zip(part) {
        prims[i].primitive = p.primitive;
    }
}

/// Envoie l'image ; le compositeur ne reprend que `now`.
pub fn swap(surface: &glutin::surface::Surface<glutin::surface::WindowSurface>, context: &glutin::context::PossiblyCurrentContext, size: [u32; 2], now: Zone) -> glutin::error::Result<()> {
    use glutin::surface::GlSurface as _;
    // macOS (CGL) ne sait renvoyer que l'image entière.
    #[cfg(target_os = "macos")]
    let _ = (size, now);
    #[cfg(target_os = "macos")]
    return surface.swap_buffers(context);
    #[cfg(not(target_os = "macos"))]
    match (surface, context, now) {
        (glutin::surface::Surface::Egl(s), glutin::context::PossiblyCurrentContext::Egl(c), Zone::Part([x0, y0, x1, y1])) => {
            // Origine en bas à gauche.
            s.swap_buffers_with_damage(c, &[glutin::surface::Rect::new(x0, size[1] as i32 - y1, x1 - x0, y1 - y0)])
        }
        _ => surface.swap_buffers(context),
    }
}

/// Redessine tout et compare : la zone suffisait-elle ?
#[cfg(feature = "verif")]
pub fn check(painter: &mut egui_glow::Painter, prims: &[ClippedPrimitive], size: [u32; 2], ppp: f32, clear: [f32; 4], now: Zone, zone: Zone, age: u32) {
    let got = painter.read_screen_rgba(size);
    painter.clear(size, clear);
    painter.paint_and_update_textures(size, ppp, prims, &mut Default::default());
    let want = painter.read_screen_rgba(size);
    let bad: Vec<usize> = (0..got.pixels().len()).filter(|i| got.pixels()[*i] != want.pixels()[*i]).collect();
    let at = bad.first().map(|i| (i % size[0] as usize, i / size[0] as usize));
    eprintln!("VERIF {} faux={} {at:?} zone={now:?} refait={zone:?} age={age}", if bad.is_empty() { "ok" } else { "ERREUR" }, bad.len());
}
