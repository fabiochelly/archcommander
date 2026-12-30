//! Visionneuse (F3 et aperçu rapide) : texte et hexa de toute taille, images.
//!
//! Le fichier n'est jamais chargé : seul un index clairsemé des lignes (une
//! position toutes les 64) est construit en arrière-plan, et l'on ne lit que ce
//! qui est affiché. Pas de mmap : un journal tronqué pendant la lecture
//! ferait tomber le programme (SIGBUS).

use i18n::tr;
use crate::card::Card;
use crate::doc::{self, Doc};
use crate::grid::{self, Grid};
use crate::sheet::{self, Sheet};
use crate::theme::Theme;
use crate::util::{date, human, thousands};
use egui::{pos2, vec2, Align2, FontId, Key, Rect, Sense, Ui};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

const STEP: u64 = 64;
/// Hauteur du pied de page.
const FOOT: f32 = 26.0;
/// Avant de dire qu'un fichier se fait attendre.
const PATIENCE: Duration = Duration::from_millis(600);

enum Src {
    File(File),
    Mem(Vec<u8>),
}

pub struct Text {
    src: Src,
    size: u64,
    idx: RwLock<Vec<u64>>,
    lines: AtomicU64,
    done: AtomicBool,
    cancel: AtomicBool,
    latin1: bool,
    binary: bool,
    /// Couleurs des premières lignes, à mesure qu'elles sont calculées.
    spans: RwLock<Vec<Vec<crate::code::Span>>>,
    /// Dernière ligne à l'écran : au-delà, inutile de réveiller l'affichage.
    seen: AtomicU64,
    /// Résultat de recherche : -1 rien demandé, -2 en cours, -3 introuvable.
    hit: AtomicI64,
}

impl Text {
    fn new(src: Src) -> Text {
        let mut t = Text {
            size: match &src {
                Src::File(f) => f.metadata().map_or(0, |m| m.len()),
                Src::Mem(v) => v.len() as u64,
            },
            src,
            idx: RwLock::new(vec![0]),
            lines: AtomicU64::new(1),
            done: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            latin1: false,
            binary: false,
            spans: Default::default(),
            seen: AtomicU64::new(100),
            hit: AtomicI64::new(-1),
        };
        let head = t.read(0, 64 << 10);
        t.binary = head.contains(&0);
        t.latin1 = matches!(std::str::from_utf8(&head), Err(e) if e.error_len().is_some() || head.len() < 64 << 10);
        t
    }

    fn read(&self, off: u64, len: usize) -> Vec<u8> {
        match &self.src {
            Src::Mem(v) => {
                let a = (off as usize).min(v.len());
                v[a..(a + len).min(v.len())].to_vec()
            }
            Src::File(f) => {
                let mut b = vec![0; len];
                let mut n = 0;
                while n < len {
                    match f.read_at(&mut b[n..], off + n as u64) {
                        Ok(0) | Err(_) => break,
                        Ok(k) => n += k,
                    }
                }
                b.truncate(n);
                b
            }
        }
    }

    fn build(&self, wake: &dyn Fn()) {
        let (mut off, mut line) = (0u64, 0u64);
        while !self.cancel.load(Relaxed) {
            let b = self.read(off, 1 << 20);
            if b.is_empty() {
                break;
            }
            let mut marks = vec![];
            for i in memchr::memchr_iter(b'\n', &b) {
                line += 1;
                if line % STEP == 0 {
                    marks.push(off + i as u64 + 1);
                }
            }
            self.idx.write().unwrap().extend(marks);
            self.lines.store(line + 1, Relaxed);
            let first = off == 0;
            off += b.len() as u64;
            if first {
                wake();
            }
        }
        self.done.store(true, Relaxed);
        wake();
    }

    /// Colore tout le fichier, dans l'ordre : une ligne dépend des précédentes.
    fn paint(&self, path: &Path, wake: &dyn Fn()) {
        if self.binary || self.size > crate::code::MAX {
            return;
        }
        let Some(mut p) = crate::code::Painter::new(path, self.get(0, 1).first().map_or("", |s| s)) else { return };
        let total = self.lines.load(Relaxed);
        let mut at = 0;
        while at < total {
            let mut lot = vec![];
            for l in self.get(at, STEP as usize) {
                if self.cancel.load(Relaxed) {
                    return;
                }
                lot.push(p.line(&l));
            }
            if lot.is_empty() {
                return;
            }
            let from = at;
            at += lot.len() as u64;
            self.spans.write().unwrap().extend(lot);
            if from <= self.seen.load(Relaxed) {
                wake();
            }
        }
    }

    fn decode(&self, b: &[u8]) -> String {
        let b = &b[..b.len().min(4000)];
        let s: String = if self.latin1 { b.iter().map(|&c| c as char).collect() } else { String::from_utf8_lossy(b).into_owned() };
        s.trim_end_matches('\r').replace('\t', "    ").chars().map(|c| if c.is_control() { '·' } else { c }).collect()
    }

    fn get(&self, from: u64, n: usize) -> Vec<String> {
        let start = {
            let i = self.idx.read().unwrap();
            i[((from / STEP) as usize).min(i.len() - 1)]
        };
        let mut skip = (from % STEP) as usize;
        let mut out = vec![];
        let mut cap = 64 << 10;
        loop {
            let b = self.read(start, cap);
            let full = b.len() == cap;
            let mut it = b.split(|c| *c == b'\n').peekable();
            out.clear();
            while let Some(l) = it.next() {
                // La dernière tranche d'un bloc plein est incomplète.
                if it.peek().is_none() && full && cap < (8 << 20) {
                    break;
                }
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                out.push(self.decode(l));
                if out.len() == n {
                    return out;
                }
            }
            if !full || cap >= (8 << 20) {
                return out;
            }
            cap *= 4;
            skip = (from % STEP) as usize;
        }
    }

    /// Cherche en avant ou en arrière depuis `from` (ligne, exclue).
    fn search(&self, needle: &str, from: i64, back: bool, wake: &dyn Fn()) {
        let Ok(re) = regex::bytes::RegexBuilder::new(&regex::escape(needle)).case_insensitive(true).build() else { return };
        let (mut off, mut line, mut last) = (0u64, 0i64, -3i64);
        let mut rest: Vec<u8> = vec![];
        'out: while !self.cancel.load(Relaxed) {
            let b = self.read(off, 1 << 20);
            let end = b.is_empty();
            off += b.len() as u64;
            rest.extend(b);
            let cut = if end || rest.len() > (16 << 20) { rest.len() } else { memchr::memrchr(b'\n', &rest).map_or(0, |i| i + 1) };
            let (mut pos, mut l) = (0, line);
            for m in re.find_iter(&rest[..cut]) {
                l += memchr::memchr_iter(b'\n', &rest[pos..m.start()]).count() as i64;
                pos = m.start();
                if !back && l > from {
                    last = l;
                    break 'out;
                }
                if back && l >= from {
                    break 'out;
                }
                last = if back { l } else { last };
            }
            line = l + memchr::memchr_iter(b'\n', &rest[pos..cut]).count() as i64;
            rest.drain(..cut);
            if end {
                break;
            }
        }
        self.hit.store(last, Relaxed);
        wake();
    }
}

pub enum Body {
    Loading,
    Text(Arc<Text>),
    /// PDF ou image.
    Sheet(Box<Sheet>),
    /// Document texte.
    Doc(Box<Doc>),
    /// Classeur.
    Grid(Box<Grid>),
    /// Vidéo, son, archive, programme…
    Card(Box<Card>),
    Error(String),
}

/// Façon de montrer un fichier.
#[derive(Clone, Copy, PartialEq)]
enum Show {
    /// La plus parlante.
    Best,
    /// Son texte, ou ce qu'en disent les outils.
    Plain,
    /// Ses octets.
    Raw,
}

pub struct Viewer {
    pub path: PathBuf,
    size: u64,
    mtime: i64,
    body: Arc<Mutex<Body>>,
    top: u64,
    left: f32,
    /// Fraction de ligne pas encore défilée (trackpad).
    rest: f32,
    hex: Option<bool>,
    find: String,
    pub finding: bool,
    focus_find: bool,
    mark: Option<u64>,
    cache: Option<((u64, usize, u64), Vec<String>)>,
    page: u64,
    /// Fichier temporaire à effacer à la fermeture (extrait d'une archive).
    pub temp: Option<PathBuf>,
    show: Show,
    /// Une autre présentation existe : pages d'un PDF, fiche.
    rich: bool,
    since: Instant,
    /// Le fichier a changé : à relire, l'ancien restant à l'écran en attendant.
    stale: bool,
}

impl Drop for Viewer {
    fn drop(&mut self) {
        if let Body::Text(t) = &*self.body.lock().unwrap() {
            t.cancel.store(true, Relaxed);
        }
        if let Some(t) = &self.temp {
            let _ = std::fs::remove_dir_all(t);
        }
    }
}

/// Classeur ou document texte, sous quelque forme qu'il soit montré.
fn is_office(p: &Path) -> bool {
    p.extension().is_some_and(|e| {
        let e = e.to_string_lossy().to_lowercase();
        grid::is_book(&e) || doc::is_doc(&e)
    })
}

fn output(bin: &str, args: &[&str], p: &Path) -> Option<Vec<u8>> {
    let mut c = Command::new(bin);
    for a in args {
        if *a == "{}" { c.arg(p) } else { c.arg(a) };
    }
    let o = c.stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    (o.status.success() && !o.stdout.is_empty()).then_some(o.stdout)
}

fn load(p: &Path, show: Show, ctx: &egui::Context) -> Body {
    let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    const PIX: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "heic", "avif", "svg", "psd", "xcf"];
    if PIX.contains(&ext.as_str()) {
        let img = crate::photo::Photo::open(p).or_else(|| {
            let b = output("magick", &["{}", "-auto-orient", "-filter", "MagicKernelSharp2021", "-resize", "2048x2048>", "-define", "png:compression-level=1", "png:-"], p)
                .or_else(|| output("magick", &["{}", "-auto-orient", "-resize", "2048x2048>", "png:-"], p))?;
            Some(image::load_from_memory(&b).ok()?.into())
        });
        if let Some(i) = img {
            return Body::Sheet(Box::new(sheet::image(i, ctx)));
        }
    }
    if ext == "pdf" && show == Show::Best {
        return match sheet::pdf(p, ctx) {
            Ok(s) => Body::Sheet(Box::new(s)),
            Err(e) => Body::Error(e),
        };
    }
    let book = grid::is_book(&ext);
    if book
        && show == Show::Best
        && let Some(g) = grid::open(p, ctx)
    {
        return g.map_or_else(Body::Error, |g| Body::Grid(Box::new(g)));
    }
    if doc::is_doc(&ext)
        && show != Show::Raw
        && let Some(d) = doc::open(p)
    {
        return match d {
            Ok(d) if show == Show::Plain => Body::Text(Arc::new(Text::new(Src::Mem(d.text().into_bytes())))),
            Ok(d) => Body::Doc(Box::new(d)),
            Err(e) => Body::Error(e),
        };
    }
    // Le détail d'un classeur, c'est sa fiche.
    if (show == Show::Best || book && show == Show::Plain)
        && let Some(c) = Card::open(p)
    {
        return Body::Card(Box::new(c));
    }
    let text = match ext.as_str() {
        _ if show == Show::Raw => None,
        "pdf" => output("pdftotext", &["-layout", "-l", "40", "{}", "-"], p),
        x if crate::card::is_media(x) => output("mediainfo", &["{}"], p),
        _ => None,
    };
    if let Some(t) = text {
        return Body::Text(Arc::new(Text::new(Src::Mem(t))));
    }
    match File::open(p) {
        Ok(mut f) if f.metadata().is_ok_and(|m| m.len() == 0) => {
            // Taille nulle : vraiment vide, ou fichier virtuel (/proc).
            let mut v = vec![];
            let _ = f.by_ref().take(4 << 20).read_to_end(&mut v);
            Body::Text(Arc::new(Text::new(Src::Mem(v))))
        }
        Ok(f) => {
            let t = Text::new(Src::File(f));
            if t.binary && show == Show::Best { Body::Card(Box::new(Card::plain(p))) } else { Body::Text(Arc::new(t)) }
        }
        Err(e) => Body::Error(crate::ops::explain(&e)),
    }
}

/// Tour de décodage : quatre places.
pub struct Turn;
static TURNS: (Mutex<u8>, std::sync::Condvar) = (Mutex::new(4), std::sync::Condvar::new());

pub fn turn() -> Turn {
    let mut n = TURNS.1.wait_while(TURNS.0.lock().unwrap(), |n| *n == 0).unwrap();
    *n -= 1;
    Turn
}

impl Drop for Turn {
    fn drop(&mut self) {
        *TURNS.0.lock().unwrap() += 1;
        TURNS.1.notify_one();
    }
}

impl Viewer {
    pub fn open(path: &Path, find: &str, ctx: &egui::Context) -> Viewer {
        // Venu d'une recherche de texte : c'est lui qu'il faut montrer.
        Self::open_as(path, find, if find.is_empty() { Show::Best } else { Show::Plain }, ctx)
    }

    fn open_as(path: &Path, find: &str, show: Show, ctx: &egui::Context) -> Viewer {
        let m = std::fs::metadata(path).ok();
        let body = Arc::new(Mutex::new(Body::Loading));
        let special = m.as_ref().is_some_and(|m| !m.is_file());
        if special {
            *body.lock().unwrap() = Body::Error(tr!("No preview for this kind of item").into());
        } else {
            let (b, p, c) = (body.clone(), path.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                // Quelques décodages à la fois : dérouler vite une liste de photos
                // n'en empile pas trente. Un aperçu refermé n'est pas décodé.
                let turn = turn();
                if Arc::strong_count(&b) < 2 {
                    return;
                }
                let r = load(&p, show, &c);
                drop(turn);
                let t = if let Body::Text(t) = &r { Some(t.clone()) } else { None };
                let visual = if let Body::Card(c) = &r { Some(c.visual()) } else { None };
                *b.lock().unwrap() = r;
                c.request_repaint();
                if let Some(v) = visual {
                    // Refermé entre-temps, l'aperçu doit pouvoir l'arrêter.
                    drop(b);
                    return v(&|| c.request_repaint());
                }
                if let Some(t) = t {
                    if Arc::strong_count(&b) > 1 {
                        t.build(&|| c.request_repaint());
                        crate::index::low_priority(5, false);
                        t.paint(&p, &|| c.request_repaint());
                    }
                }
            });
        }
        let mut v = Viewer {
            path: path.into(),
            size: m.as_ref().map_or(0, |m| m.len()),
            mtime: m.as_ref().map_or(0, std::os::unix::fs::MetadataExt::mtime),
            body,
            top: 0,
            left: 0.0,
            rest: 0.0,
            hex: (show == Show::Raw).then_some(true),
            find: find.into(),
            finding: false,
            focus_find: false,
            mark: None,
            cache: None,
            page: 20,
            temp: None,
            show,
            rich: path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) || is_office(path),
            since: Instant::now(),
            stale: false,
        };
        if !find.is_empty() {
            v.mark = Some(u64::MAX); // cherche dès que le texte est prêt
        }
        v
    }

    /// Avance ce qui reste à faire avant de pouvoir le montrer dans `rect`, d'un
    /// seul coup et sans vide. Vrai : prêt.
    fn prepare(&mut self, rect: Rect, ctx: &egui::Context) -> bool {
        let area = rect.with_max_y(rect.bottom() - FOOT);
        match &mut *self.body.lock().unwrap() {
            Body::Loading => false,
            Body::Sheet(s) => s.prepare(area, ctx),
            Body::Grid(g) => g.ready() || self.since.elapsed() > PATIENCE,
            // Un visuel qui tarde (réseau) arrivera sur la fiche déjà affichée.
            Body::Card(c) => c.ready() || self.since.elapsed() > PATIENCE,
            _ => true,
        }
    }

    fn weight(&self) -> usize {
        match &*self.body.lock().unwrap() {
            Body::Sheet(s) => s.weight(),
            Body::Card(c) => c.weight(),
            _ => 0,
        }
    }

    /// Le fichier est-il encore celui qu'on a lu ?
    fn current(&self) -> bool {
        std::fs::metadata(&self.path).is_ok_and(|m| (m.len(), std::os::unix::fs::MetadataExt::mtime(&m)) == (self.size, self.mtime))
    }

    /// Image entière : les flèches passent à la suivante.
    pub fn is_image(&self) -> bool {
        matches!(&*self.body.lock().unwrap(), Body::Sheet(s) if s.is_image() && !s.is_zoomed())
    }

    fn is_card(&self) -> bool {
        matches!(&*self.body.lock().unwrap(), Body::Card(_))
    }

    /// Change de présentation : pages ou fiche, texte, octets.
    fn swap(&mut self, show: Show, ctx: &egui::Context) {
        let temp = self.temp.take();
        *self = Self::open_as(&self.path.clone(), "", show, ctx);
        (self.temp, self.rich) = (temp, true);
    }

    /// Caractères tapés : zoom, et texte d'un PDF ou d'une fiche.
    pub fn typed(&mut self, c: &str, ctx: &egui::Context) {
        let steps = match c {
            // Cellules et documents se cherchent dans l'aperçu même.
            "/" if is_office(&self.path) => {
                if self.is_card() {
                    self.swap(Show::Best, ctx);
                }
                return self.start_find();
            }
            "/" => {
                if (self.rich || self.is_card()) && self.show == Show::Best {
                    self.swap(Show::Plain, ctx);
                }
                return self.start_find();
            }
            "t" if self.rich || self.is_card() => return self.swap(if self.show == Show::Best { Show::Plain } else { Show::Best }, ctx),
            "+" | "=" => 1.0,
            "-" => -1.0,
            "0" => 0.0,
            _ => return,
        };
        match &mut *self.body.lock().unwrap() {
            Body::Sheet(s) => s.zoom_by(steps),
            _ => {
                text_zoom(ctx, |z| if steps == 0.0 { 1.0 } else { z * 1.1f32.powf(steps) });
            }
        }
    }

    fn text(&self) -> Option<Arc<Text>> {
        if let Body::Text(t) = &*self.body.lock().unwrap() { Some(t.clone()) } else { None }
    }

    fn next(&mut self, back: bool, ctx: &egui::Context) {
        if let Body::Grid(g) = &mut *self.body.lock().unwrap() {
            return g.search(&self.find, back, ctx);
        }
        if let Body::Doc(d) = &mut *self.body.lock().unwrap() {
            return d.search(&self.find, back);
        }
        let Some(t) = self.text() else { return };
        if self.find.is_empty() || t.hit.load(Relaxed) == -2 {
            return;
        }
        t.hit.store(-2, Relaxed);
        let from = match self.mark {
            Some(u64::MAX) | None => self.top as i64 - 1,
            Some(m) => m as i64,
        };
        let (n, c) = (self.find.clone(), ctx.clone());
        std::thread::spawn(move || t.search(&n, from, back, &|| c.request_repaint()));
    }

    /// Rend `false` si la touche n'est pas pour la visionneuse.
    pub fn key(&mut self, key: Key, ctrl: bool, ctx: &egui::Context) -> bool {
        if ctrl && key == Key::F && is_office(&self.path) {
            self.typed("/", ctx);
            return true;
        }
        if matches!(&*self.body.lock().unwrap(), Body::Grid(_) | Body::Doc(_)) {
            return self.office_key(key, ctrl, ctx);
        }
        if self.is_card() && (key == Key::H || ctrl && key == Key::F) {
            self.swap(if key == Key::H { Show::Raw } else { Show::Plain }, ctx);
            if key == Key::F {
                self.start_find();
            }
            return true;
        }
        if let Body::Card(c) = &mut *self.body.lock().unwrap() {
            match key {
                Key::ArrowDown | Key::J => c.scroll(0.12),
                Key::ArrowUp | Key::K => c.scroll(-0.12),
                Key::PageDown | Key::Space => c.scroll(0.9),
                Key::PageUp => c.scroll(-0.9),
                Key::Home => c.scroll(-1e6),
                Key::End => c.scroll(1e6),
                Key::ArrowRight => c.turn(1),
                Key::ArrowLeft => c.turn(-1),
                _ => return false,
            }
            return true;
        }
        if let Body::Sheet(s) = &mut *self.body.lock().unwrap() {
            match key {
                Key::ArrowDown | Key::J => s.go(vec2(0.0, 0.12)),
                Key::ArrowUp | Key::K => s.go(vec2(0.0, -0.12)),
                Key::ArrowRight => s.go(vec2(0.12, 0.0)),
                Key::ArrowLeft => s.go(vec2(-0.12, 0.0)),
                Key::Space => s.go(vec2(0.0, 0.9)),
                Key::PageDown => s.turn(1),
                Key::PageUp => s.turn(-1),
                Key::Home => s.go(vec2(0.0, -1e6)),
                Key::End => s.go(vec2(0.0, 1e6)),
                _ => return false,
            }
            return true;
        }
        let page = self.page.saturating_sub(1).max(1);
        match key {
            Key::ArrowDown | Key::J => self.top += 1,
            Key::ArrowUp | Key::K => self.top = self.top.saturating_sub(1),
            Key::PageDown | Key::Space => self.top += page,
            Key::PageUp => self.top = self.top.saturating_sub(page),
            Key::Home => (self.top, self.left) = (0, 0.0),
            Key::End => self.top = u64::MAX / 4,
            Key::ArrowRight => self.left += 60.0,
            Key::ArrowLeft => self.left = (self.left - 60.0).max(0.0),
            Key::F if ctrl => (self.finding, self.focus_find) = (true, true),
            Key::N => self.next(false, ctx),
            Key::P => self.next(true, ctx),
            Key::H => {
                let bin = self.text().is_some_and(|t| t.binary);
                self.hex = Some(!self.hex.unwrap_or(bin));
                (self.top, self.left, self.cache) = (0, 0.0, None);
            }
            _ => return false,
        }
        true
    }

    fn office_key(&mut self, key: Key, ctrl: bool, ctx: &egui::Context) -> bool {
        match key {
            Key::H => {
                self.swap(Show::Raw, ctx);
                return true;
            }
            Key::N | Key::P => {
                self.next(key == Key::P, ctx);
                return true;
            }
            _ => {}
        }
        let mut body = self.body.lock().unwrap();
        if let Body::Doc(d) = &mut *body {
            match key {
                Key::ArrowDown | Key::J => d.go(60.0, 0.0),
                Key::ArrowUp | Key::K => d.go(-60.0, 0.0),
                Key::PageDown | Key::Space => d.go(0.0, 1.0),
                Key::PageUp => d.go(0.0, -1.0),
                Key::Home => d.home(),
                Key::End => d.end(),
                _ => return false,
            }
            return true;
        }
        let Body::Grid(g) = &mut *body else { return false };
        match key {
            Key::PageDown if ctrl => g.turn(1, ctx),
            Key::PageUp if ctrl => g.turn(-1, ctx),
            Key::ArrowDown | Key::J => g.go(0.0, 1.0, 0.0),
            Key::ArrowUp | Key::K => g.go(0.0, -1.0, 0.0),
            Key::ArrowRight => g.go(90.0, 0.0, 0.0),
            Key::ArrowLeft => g.go(-90.0, 0.0, 0.0),
            Key::PageDown | Key::Space => g.go(0.0, 0.0, 1.0),
            Key::PageUp => g.go(0.0, 0.0, -1.0),
            Key::Home => g.home(),
            Key::End => g.go(0.0, 1e9, 0.0),
            _ => return false,
        }
        true
    }

    pub fn start_find(&mut self) {
        (self.finding, self.focus_find) = (true, true);
    }

    pub fn ui(&mut self, ui: &mut Ui, rect: Rect, th: &Theme, size: f32) {
        let ctx = ui.ctx().clone();
        ui.painter().rect_filled(rect, 0.0, th.bg);
        let foot = Rect::from_min_max(pos2(rect.left(), rect.bottom() - FOOT), rect.max);
        let area = Rect::from_min_max(rect.min, pos2(rect.right(), foot.top()));
        let resp = ui.interact(area, ui.scope_id().with("vue"), Sense::hover());
        let p = ui.painter_at(area);
        let mut info = format!("{}   {}", human(self.size), date(self.mtime));

        let body = self.body.clone();
        // Rendu avant le pied de page : une recherche validée le reprend.
        {
            let mut g = body.lock().unwrap();
            match &mut *g {
                // Souvent prêt avant qu'on ait pu lire le mot.
                Body::Loading if self.since.elapsed() < PATIENCE => ctx.request_repaint_after(PATIENCE - self.since.elapsed()),
                Body::Loading => {
                    p.text(area.center(), Align2::CENTER_CENTER, tr!("Loading…"), FontId::proportional(size), th.dim);
                }
                Body::Error(e) => {
                    p.text(area.center(), Align2::CENTER_CENTER, &*e, FontId::proportional(size), th.dim);
                }
                Body::Sheet(s) => {
                    info = format!("{}   {info}", s.ui(ui, area, th, size));
                }
                Body::Doc(d) => {
                    if resp.hovered() {
                        let k = crate::wheel::zoom(&ctx);
                        if k != 1.0 {
                            text_zoom(&ctx, |z| z * k);
                        }
                    }
                    let size = (size * text_zoom(&ctx, |z| z) * 2.0).round() / 2.0;
                    info = tr!("{}   {info}   / find   t text", d.ui(ui, area, th, size));
                }
                Body::Grid(g) => {
                    if resp.hovered() {
                        let k = crate::wheel::zoom(&ctx);
                        if k != 1.0 {
                            text_zoom(&ctx, |z| z * k);
                        }
                    }
                    let size = (size * text_zoom(&ctx, |z| z) * 2.0).round() / 2.0;
                    info = tr!("{}   {info}   / find   t details", g.ui(ui, area, th, size));
                }
                Body::Card(c) => {
                    info = tr!("{}   {info}   t text   h hex", c.ui(ui, area, th, size * text_zoom(&ctx, |z| z)));
                }
                Body::Text(t) => {
                    let t = t.clone();
                    drop(g);
                    if resp.hovered() {
                        let k = crate::wheel::zoom(&ctx);
                        if k != 1.0 {
                            text_zoom(&ctx, |z| z * k);
                        }
                    }
                    // Demi-points : chaque taille de police a ses glyphes à dessiner.
                    let size = (size * text_zoom(&ctx, |z| z) * 2.0).round() / 2.0;
                    let f = FontId::monospace(size - 0.5);
                    let lh = (size * 1.45).round();
                    let rows = ((area.height() - 12.0) / lh) as u64;
                    self.page = rows;
                    if resp.hovered() {
                        let d = crate::wheel::take(&ctx);
                        self.rest += d.y / lh;
                        let n = self.rest.trunc() as i64;
                        self.rest -= n as f32;
                        self.top = self.top.saturating_add_signed(-n);
                        self.left = (self.left - d.x).max(0.0);
                    }
                    if self.mark == Some(u64::MAX) && t.hit.load(Relaxed) == -1 {
                        self.next(false, &ctx);
                    }
                    let hit = t.hit.load(Relaxed);
                    if hit >= 0 {
                        self.mark = Some(hit as u64);
                        t.hit.store(-1, Relaxed);
                        if !(self.top..self.top + rows.saturating_sub(2)).contains(&(hit as u64)) {
                            self.top = (hit as u64).saturating_sub(rows / 3);
                        }
                    }
                    let hex = self.hex.unwrap_or(t.binary);
                    let total = if hex { t.size.div_ceil(16) } else { t.lines.load(Relaxed) };
                    self.top = self.top.min(total.saturating_sub(rows.max(1)));
                    let key = (self.top, rows as usize + 1, if hex { u64::MAX } else { total });
                    if self.cache.as_ref().is_none_or(|c| c.0 != key) {
                        let l = if hex {
                            let b = t.read(self.top * 16, (rows as usize + 1) * 16);
                            b.chunks(16).enumerate().map(|(i, c)| hex_line(self.top * 16 + i as u64 * 16, c)).collect()
                        } else {
                            t.get(self.top, rows as usize + 1)
                        };
                        self.cache = Some((key, l));
                    }
                    let gutter = if hex { 14.0 } else { 26.0 + total.to_string().len() as f32 * size * 0.6 };
                    let clip = Rect::from_min_max(pos2(area.left() + gutter - 4.0, area.top()), area.max);
                    let tp = p.with_clip_rect(clip);
                    t.seen.store(self.top + rows, Relaxed);
                    let spans = t.spans.read().unwrap();
                    for (i, l) in self.cache.as_ref().unwrap().1.iter().enumerate() {
                        let y = area.top() + 6.0 + i as f32 * lh;
                        let n = self.top + i as u64;
                        if self.mark == Some(n) && !hex {
                            p.rect_filled(Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), lh)), 0.0, th.sel);
                        }
                        if !hex {
                            p.text(pos2(area.left() + gutter - 14.0, y), Align2::RIGHT_TOP, n + 1, f.clone(), crate::theme::mix(th.bg, th.dim, 0.6));
                        }
                        let at = pos2(area.left() + gutter - self.left, y);
                        match spans.get(n as usize).filter(|s| !hex && !s.is_empty()) {
                            Some(s) => {
                                let mut j = egui::text::LayoutJob::default();
                                let mut from = 0;
                                for (len, class) in s {
                                    // Bornes vérifiées : les couleurs viennent d'une autre lecture du fichier.
                                    let Some(part) = l.get(from..from + *len as usize) else { break };
                                    j.append(part, 0.0, egui::TextFormat::simple(f.clone(), crate::code::color(*class, th)));
                                    from += *len as usize;
                                }
                                if let Some(rest) = l.get(from..).filter(|r| !r.is_empty()) {
                                    j.append(rest, 0.0, egui::TextFormat::simple(f.clone(), th.text));
                                }
                                j.wrap.max_width = f32::INFINITY;
                                tp.galley(at, tp.layout_job(j), th.text);
                            }
                            None => {
                                tp.text(at, Align2::LEFT_TOP, l, f.clone(), th.text);
                            }
                        }
                    }
                    info = if hex {
                        tr!("Hex   {info}")
                    } else {
                        let more = if t.done.load(Relaxed) { "" } else { "+" };
                        tr!("{}{more} lines   {}   {info}", thousands(total), if t.latin1 { "Latin-1" } else { "UTF-8" })
                    };
                    match hit {
                        -2 => info = tr!("Searching…   {info}"),
                        -3 => info = tr!("“{}”: nothing more   {info}", self.find),
                        _ => {}
                    }
                }
            }
        }

        let fp = ui.painter_at(foot);
        fp.rect_filled(foot, 0.0, th.deep);
        fp.text(foot.right_center() - vec2(12.0, 0.0), Align2::RIGHT_CENTER, info, FontId::proportional(size - 1.5), th.dim);
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        if self.finding {
            let r = Rect::from_min_size(foot.min + vec2(8.0, 1.0), vec2(260.0, 24.0));
            let e = ui.put(r, egui::TextEdit::singleline(&mut self.find).id(egui::Id::unique("vue-chercher")).hint_text(tr!("Find…")));
            if std::mem::take(&mut self.focus_find) {
                e.request_focus();
            }
            if e.lost_focus() {
                self.finding = false;
                if ctx.input(|i| i.key_pressed(Key::Enter)) {
                    match &mut *self.body.lock().unwrap() {
                        Body::Grid(g) => g.restart(),
                        Body::Doc(d) => d.restart(),
                        _ => {}
                    }
                    if let Some(t) = self.text() {
                        t.hit.store(-1, Relaxed);
                    }
                    self.next(false, &ctx);
                }
            }
        } else {
            fp.text(foot.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(size - 1.0), th.text);
        }
    }
}

/// Passage d'un fichier à l'autre : le précédent reste à l'écran jusqu'à ce que
/// le suivant soit prêt, et les images voisines sont préparées d'avance.
#[derive(Default)]
pub struct Reel {
    coming: Option<Viewer>,
    cards: Vec<Viewer>,
    /// Dernière position dans la liste, et sens de la marche.
    at: usize,
    back: bool,
}

/// Images décodées gardées d'avance, au plus.
const AHEAD: usize = 256 << 20;

impl Reel {
    pub fn is_empty(&self) -> bool {
        self.coming.is_none() && self.cards.is_empty()
    }

    /// Annonce le fichier à montrer.
    pub fn call(&mut self, shown: Option<&Viewer>, p: &Path, ctx: &egui::Context) {
        if shown.is_some_and(|v| v.path == p && !v.stale) {
            let old = self.coming.take();
            self.keep(old);
        } else if self.coming.as_ref().is_none_or(|v| v.path != p) {
            let ready = self.cards.iter().position(|v| v.path == p).map(|i| self.cards.remove(i)).filter(Viewer::current);
            let mut v = ready.unwrap_or_else(|| Viewer::open(p, "", ctx));
            v.since = Instant::now();
            let old = self.coming.replace(v);
            self.keep(old);
        }
    }

    /// Le fichier à montrer est déjà ouvert.
    pub fn bring(&mut self, v: Viewer) {
        self.coming = Some(v);
    }

    /// Ces fichiers viennent de changer.
    pub fn outdated(&mut self, shown: Option<&mut Viewer>, v: &[PathBuf]) {
        self.cards.retain(|c| !v.contains(&c.path));
        self.coming.take_if(|c| v.contains(&c.path));
        if let Some(s) = shown.filter(|s| v.contains(&s.path)) {
            s.stale = true;
        }
    }

    /// Plus rien n'est attendu.
    pub fn halt(&mut self) {
        self.coming = None;
    }

    fn keep(&mut self, v: Option<Viewer>) {
        // Un fichier temporaire part avec son aperçu.
        self.cards.extend(v.filter(|v| v.temp.is_none() && !v.stale));
    }

    /// À chaque image : montre celui qui vient s'il est prêt.
    pub fn turn(&mut self, shown: &mut Option<Viewer>, rect: Rect, ctx: &egui::Context) {
        let Some(v) = &mut self.coming else { return };
        // Rien à garder à l'écran : autant montrer ce qui vient.
        if v.prepare(rect, ctx) || shown.is_none() {
            let old = std::mem::replace(shown, self.coming.take());
            self.keep(old);
        }
    }

    /// Celui qui vient se fait attendre : le dire sans rien effacer.
    pub fn sign(&self, ui: &Ui, rect: Rect, th: &Theme, size: f32) {
        let Some(v) = &self.coming else { return };
        if v.since.elapsed() < PATIENCE {
            return ui.ctx().request_repaint_after(PATIENCE - v.since.elapsed());
        }
        let p = ui.painter_at(rect);
        let g = p.layout_no_wrap(tr!("Loading {}…", v.path.file_name().unwrap_or_default().to_string_lossy()), FontId::proportional(size - 1.0), th.text);
        let r = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - FOOT - 22.0), g.size() + vec2(24.0, 10.0));
        p.rect_filled(r, r.height() / 2.0, crate::theme::alpha(th.deep, 0.9));
        p.galley(r.center() - g.size() / 2.0, g, th.text);
    }

    /// Prépare les voisines, dans l'ordre affiché : d'abord dans le sens de la
    /// marche. `image` : le chemin de la ligne, si c'est une image.
    pub fn ahead(&mut self, shown: Option<&Viewer>, at: usize, rows: usize, rect: Rect, ctx: &egui::Context, image: impl Fn(usize) -> Option<PathBuf>) {
        if at != self.at {
            (self.back, self.at) = (at < self.at, at);
        }
        let near = |back: bool, n: usize| {
            let of = |d: usize| if back { at.checked_sub(d) } else { Some(at + d).filter(|r| *r < rows) };
            (1..=40).map_while(of).filter_map(&image).take(n).collect::<Vec<_>>()
        };
        let mut want = near(self.back, 3);
        want.extend(near(!self.back, 1));
        self.cards.retain(|v| want.contains(&v.path));
        let busy = self.cards.iter_mut().filter_map(|v| (!v.prepare(rect, ctx)).then_some(())).count();
        // Deux à la fois, et jamais avant celle qu'on attend.
        if busy > 1 || self.coming.is_some() || self.cards.iter().map(Viewer::weight).sum::<usize>() > AHEAD {
            return;
        }
        if let Some(p) = want.iter().find(|p| self.cards.iter().all(|v| v.path != **p) && shown.is_none_or(|v| v.path != **p)) {
            self.cards.push(Viewer::open(p, "", ctx));
        }
    }

    pub fn clear(&mut self) {
        if !self.is_empty() {
            (self.coming, self.cards) = (None, vec![]);
            crate::index::tidy();
        }
    }
}

/// Zoom du texte, gardé d'un fichier à l'autre.
fn text_zoom(ctx: &egui::Context, f: impl FnOnce(f32) -> f32) -> f32 {
    let id = egui::Id::unique("zoom-texte");
    ctx.data_mut(|d| {
        let z = f(d.get_temp(id).unwrap_or(1.0)).clamp(0.5, 4.0);
        d.insert_temp(id, z);
        z
    })
}

fn hex_line(off: u64, b: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = format!("{off:08x}  ");
    for i in 0..16 {
        match b.get(i) {
            Some(c) => write!(s, "{c:02x} ").unwrap(),
            None => s.push_str("   "),
        }
        if i == 7 {
            s.push(' ');
        }
    }
    s.push(' ');
    s.extend(b.iter().map(|&c| if (32..127).contains(&c) { c as char } else { '·' }));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lignes_et_recherche() {
        let s: String = (0..5000).map(|i| format!("ligne {i}{}\n", if i % 1000 == 7 { " CIBLE" } else { "" })).collect();
        let t = Text::new(Src::Mem(s.into_bytes()));
        t.build(&|| ());
        assert_eq!(t.lines.load(Relaxed), 5001);
        assert_eq!(t.get(4097, 2), ["ligne 4097", "ligne 4098"]);
        assert_eq!(t.get(4999, 10), ["ligne 4999", ""]);
        let go = |from, back| {
            t.search("cible", from, back, &|| ());
            t.hit.load(Relaxed)
        };
        assert_eq!((go(-1, false), go(7, false), go(4007, false), go(1007, true), go(7, true)), (7, 1007, -3, 7, -3));
        assert_eq!(hex_line(16, b"Ab\0"), format!("00000010  41 62 00 {}  Ab·", "   ".repeat(13)));
    }

    #[test]
    fn encodages_et_longues_lignes() {
        let t = Text::new(Src::Mem(b"caf\xe9".to_vec()));
        assert!(t.latin1 && t.get(0, 1) == ["café"]);
        let mut v = vec![b'x'; 200_000];
        v.extend(b"\nfin");
        let t = Text::new(Src::Mem(v));
        let l = t.get(0, 5);
        assert_eq!((l.len(), l[0].len(), l[1].as_str()), (2, 4000, "fin"));
    }

    /// Temps d'aperçu par genre de fichier : AC_FICHIERS, un chemin par ligne.
    #[test]
    #[ignore]
    fn mesure_apercus() {
        let ctx = egui::Context::default();
        let mut all: std::collections::BTreeMap<String, Vec<[u128; 2]>> = Default::default();
        for l in std::env::var("AC_FICHIERS").unwrap().lines() {
            let p = Path::new(l);
            let t = Instant::now();
            let b = load(p, Show::Best, &ctx);
            let read = t.elapsed().as_millis();
            if let Body::Card(c) = &b {
                c.visual()(&|| ());
            }
            all.entry(p.extension().unwrap_or_default().to_string_lossy().to_lowercase()).or_default().push([read, t.elapsed().as_millis()]);
        }
        for (e, mut v) in all {
            v.sort_by_key(|x| x[1]);
            println!("{e:>8} : {:2} fichiers, médiane {:?} ms, pire {:?} ms (lecture, avec visuel)", v.len(), v[v.len() / 2], v[v.len() - 1]);
        }
    }

    /// Dessine sans fenêtre chaque document de AC_FICHIERS, en haut, au milieu et à
    /// la fin, large et étroit.
    #[test]
    #[ignore]
    fn dessine_documents() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts(&crate::config::Config::default()));
        let th = Theme::load();
        let (mut n, mut slow) = (0, vec![]);
        for l in std::env::var("AC_FICHIERS").unwrap().lines() {
            let mut b = load(Path::new(l), Show::Best, &ctx);
            for (w, page) in [(1400.0, 0.0), (420.0, 3.0), (420.0, 1e5), (900.0, 0.0), (900.0, -2.0)] {
                let t = Instant::now();
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    let r = Rect::from_min_size(egui::Pos2::ZERO, vec2(w, 800.0));
                    match &mut b {
                        Body::Doc(d) => {
                            d.go(0.0, page as f32);
                            d.ui(ui, r, &th, 14.0);
                        }
                        Body::Grid(g) => {
                            while !g.ready() {
                                std::thread::sleep(Duration::from_micros(100));
                            }
                            g.go(page * 100.0, 0.0, page);
                            g.ui(ui, r, &th, 14.0);
                        }
                        _ => {}
                    }
                });
                out.textures_delta.clear();
                slow.push((t.elapsed().as_secs_f64() * 1e3, w, page, n));
            }
            n += matches!(b, Body::Doc(_) | Body::Grid(_)) as usize;
        }
        slow.sort_by(|a, b| a.0.total_cmp(&b.0));
        slow.iter().rev().take(5).for_each(|x| println!("{x:?}"));
        println!("{n} dessinés ; image médiane {:.2} ms, 99 % {:.2} ms, pire {:.2} ms", slow[slow.len() / 2].0, slow[slow.len() * 99 / 100].0, slow[slow.len() - 1].0);
    }
}
