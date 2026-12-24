//! Visionneuse (F3 et aperçu rapide) : texte et hexa de toute taille, images.
//!
//! Le fichier n'est jamais chargé : seul un index clairsemé des lignes (une
//! position toutes les 64) est construit en arrière-plan, et l'on ne lit que ce
//! qui est affiché. Pas de mmap : un journal tronqué pendant la lecture
//! ferait tomber le programme (SIGBUS).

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

const STEP: u64 = 64;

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
    Error(String),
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
    /// Montrer le texte d'un PDF, et non ses pages.
    plain: bool,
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

fn output(bin: &str, args: &[&str], p: &Path) -> Option<Vec<u8>> {
    let mut c = Command::new(bin);
    for a in args {
        if *a == "{}" { c.arg(p) } else { c.arg(a) };
    }
    let o = c.stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    (o.status.success() && !o.stdout.is_empty()).then_some(o.stdout)
}

fn load(p: &Path, plain: bool, ctx: &egui::Context) -> Body {
    let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    const PIX: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "heic", "avif", "svg", "psd", "xcf"];
    if PIX.contains(&ext.as_str()) {
        let direct = image::ImageReader::open(p).ok().and_then(|r| r.with_guessed_format().ok()).and_then(|r| r.decode().ok());
        let img = direct.or_else(|| {
            let b = output("magick", &["{}", "-resize", "2048x2048>", "png:-"], p)?;
            image::load_from_memory(&b).ok()
        });
        if let Some(i) = img {
            return Body::Sheet(Box::new(sheet::image(i.to_rgba8(), ctx)));
        }
    }
    if ext == "pdf" && !plain {
        return match sheet::pdf(p, ctx) {
            Ok(s) => Body::Sheet(Box::new(s)),
            Err(e) => Body::Error(e),
        };
    }
    let text = match ext.as_str() {
        "pdf" => output("pdftotext", &["-layout", "-l", "40", "{}", "-"], p),
        "docx" | "odt" => output("office2txt", &["--width=110", "{}"], p),
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" => output("mediainfo", &["{}"], p),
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
        Ok(f) => Body::Text(Arc::new(Text::new(Src::File(f)))),
        Err(e) => Body::Error(crate::ops::explain(&e)),
    }
}

/// Tour de décodage : deux places.
struct Turn;
static TURNS: (Mutex<u8>, std::sync::Condvar) = (Mutex::new(2), std::sync::Condvar::new());

fn turn() -> Turn {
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
        Self::open_as(path, find, !find.is_empty(), ctx)
    }

    fn open_as(path: &Path, find: &str, plain: bool, ctx: &egui::Context) -> Viewer {
        let m = std::fs::metadata(path).ok();
        let body = Arc::new(Mutex::new(Body::Loading));
        let special = m.as_ref().is_some_and(|m| !m.is_file());
        if special {
            *body.lock().unwrap() = Body::Error("Pas d'aperçu pour ce type d'élément".into());
        } else {
            let (b, p, c) = (body.clone(), path.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                // Deux décodages à la fois : dérouler vite une liste de photos
                // n'en empile pas trente. Un aperçu refermé n'est pas décodé.
                let turn = turn();
                if Arc::strong_count(&b) < 2 {
                    return;
                }
                let r = load(&p, plain, &c);
                drop(turn);
                let t = if let Body::Text(t) = &r { Some(t.clone()) } else { None };
                *b.lock().unwrap() = r;
                c.request_repaint();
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
            hex: None,
            find: find.into(),
            finding: false,
            focus_find: false,
            mark: None,
            cache: None,
            page: 20,
            temp: None,
            plain,
        };
        if !find.is_empty() {
            v.mark = Some(u64::MAX); // cherche dès que le texte est prêt
        }
        v
    }

    /// Image entière : les flèches passent à la suivante.
    pub fn is_image(&self) -> bool {
        matches!(&*self.body.lock().unwrap(), Body::Sheet(s) if s.is_image() && !s.is_zoomed())
    }

    fn is_pdf(&self) -> bool {
        self.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
    }

    /// Le PDF en texte, ou l'inverse.
    fn swap(&mut self, ctx: &egui::Context) {
        let temp = self.temp.take();
        *self = Self::open_as(&self.path.clone(), "", !self.plain, ctx);
        self.temp = temp;
    }

    /// Caractères tapés : zoom, et texte d'un PDF.
    pub fn typed(&mut self, c: &str, ctx: &egui::Context) {
        let steps = match c {
            "/" => {
                if self.is_pdf() && !self.plain {
                    self.swap(ctx);
                }
                return self.start_find();
            }
            "t" if self.is_pdf() => return self.swap(ctx),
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

    pub fn start_find(&mut self) {
        (self.finding, self.focus_find) = (true, true);
    }

    pub fn ui(&mut self, ui: &mut Ui, rect: Rect, th: &Theme, size: f32) {
        let ctx = ui.ctx().clone();
        ui.painter().rect_filled(rect, 0.0, th.bg);
        let foot = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 26.0), rect.max);
        let area = Rect::from_min_max(rect.min, pos2(rect.right(), foot.top()));
        let resp = ui.interact(area, ui.scope_id().with("vue"), Sense::hover());
        let p = ui.painter_at(area);
        let mut info = format!("{}   {}", human(self.size), date(self.mtime));

        let body = self.body.clone();
        let mut g = body.lock().unwrap();
        match &mut *g {
            Body::Loading => {
                p.text(area.center(), Align2::CENTER_CENTER, "Chargement…", FontId::proportional(size), th.dim);
            }
            Body::Error(e) => {
                p.text(area.center(), Align2::CENTER_CENTER, &*e, FontId::proportional(size), th.dim);
            }
            Body::Sheet(s) => {
                info = format!("{}   {info}", s.ui(ui, area, th, size));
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
                    format!("Hexa   {info}")
                } else {
                    let more = if t.done.load(Relaxed) { "" } else { "+" };
                    format!("{}{more} lignes   {}   {info}", thousands(total), if t.latin1 { "Latin-1" } else { "UTF-8" })
                };
                match hit {
                    -2 => info = format!("Recherche…   {info}"),
                    -3 => info = format!("« {} » : plus rien   {info}", self.find),
                    _ => {}
                }
            }
        }

        let fp = ui.painter_at(foot);
        fp.rect_filled(foot, 0.0, th.deep);
        fp.text(foot.right_center() - vec2(12.0, 0.0), Align2::RIGHT_CENTER, info, FontId::proportional(size - 1.5), th.dim);
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        if self.finding {
            let r = Rect::from_min_size(foot.min + vec2(8.0, 1.0), vec2(260.0, 24.0));
            let e = ui.put(r, egui::TextEdit::singleline(&mut self.find).id(egui::Id::unique("vue-chercher")).hint_text("Chercher…"));
            if std::mem::take(&mut self.focus_find) {
                e.request_focus();
            }
            if e.lost_focus() {
                self.finding = false;
                if ctx.input(|i| i.key_pressed(Key::Enter)) {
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
}
