//! Onglets terminal. Le moteur est celui d'Alacritty ; la lecture du pty, le
//! dessin, le clavier et la souris sont ici. Un fil par terminal, endormi tant
//! que rien n'arrive : au repos, ni image ni calcul.

use i18n::{tr, trn};
use crate::theme::{mix, Theme};
use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{point_to_viewport, viewport_to_point, Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, CursorStyle, NamedColor, Processor, Rgb};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{pos2, vec2, Color32, Context, Event, FontFamily, FontId, Key, Modifiers, Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use rustc_hash::FxHashMap;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering::{Relaxed, SeqCst}};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Agent {
    /// Pas de session Claude : un terminal ordinaire.
    None,
    Idle,
    Working,
    /// Il attend une réponse ou une permission.
    Blocked,
}

/// Ce que partagent le fil de lecture et l'affichage.
struct Shared {
    ctx: Context,
    file: File,
    /// Réveille le fil de lecture.
    #[cfg(target_os = "macos")]
    wake: crate::mac::Wake,
    #[cfg(not(target_os = "macos"))]
    wake: OwnedFd,
    /// Écritures que le pty n'a pas encore pu prendre.
    queue: Mutex<std::collections::VecDeque<u8>>,
    shell: i32,
    /// Groupe au premier plan.
    front: AtomicI32,
    title: Mutex<String>,
    agent: AtomicU8,
    /// Claude annonce lui-même son état (OSC 7501) : plus rien à deviner.
    spoke: AtomicBool,
    /// Ce qu'il en dit : la permission demandée, la tâche de fond en cours…
    note: Mutex<String>,
    /// Il a fini, et on ne l'a pas encore lu.
    unseen: AtomicBool,
    /// L'onglet est à l'écran, dans une fenêtre active.
    seen: AtomicBool,
    visible: AtomicBool,
    /// Une image est déjà demandée.
    dirty: AtomicBool,
    /// Une frappe vient de partir : l'image en cours attend son écho.
    hoping: AtomicBool,
    echo: (Mutex<()>, Condvar),
    exited: AtomicBool,
    quit: AtomicBool,
    /// Onglet fermé : attendre la fin du shell, et le forcer au besoin.
    closing: AtomicBool,
    /// Écran d'une session reprise : ses questions ont déjà eu leur réponse.
    mute: AtomicBool,
    /// Lien avec le gardien.
    link: Mutex<Option<UnixStream>>,
    copied: Mutex<Option<String>>,
    size: Mutex<WindowSize>,
    /// Couleurs de base et des 16 premières, pour qui les demande.
    colors: Mutex<[Color32; 18]>,
}

impl Shared {
    fn send(&self, b: &[u8]) {
        let mut q = self.queue.lock().unwrap();
        let mut b = b;
        if q.is_empty() {
            while !b.is_empty() {
                match (&self.file).write(b) {
                    Ok(n) if n > 0 => b = &b[n..],
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    _ => break,
                }
            }
        }
        if !b.is_empty() {
            q.extend(b);
            drop(q);
            self.poke();
        }
    }

    fn poke(&self) {
        #[cfg(not(target_os = "macos"))]
        let _ = rustix::io::write(&self.wake, &1u64.to_ne_bytes());
        #[cfg(target_os = "macos")]
        let _ = rustix::io::write(self.wake.door(), &1u64.to_ne_bytes());
    }
}

#[derive(Clone)]
pub struct Proxy(Arc<Shared>);

impl EventListener for Proxy {
    fn send_event(&self, e: TermEvent) {
        let s = &self.0;
        if s.mute.load(Relaxed) && !matches!(e, TermEvent::Title(_) | TermEvent::ResetTitle) {
            return;
        }
        match e {
            TermEvent::Title(t) => *s.title.lock().unwrap() = t,
            TermEvent::ResetTitle => s.title.lock().unwrap().clear(),
            TermEvent::PtyWrite(t) => s.send(t.as_bytes()),
            TermEvent::ClipboardStore(_, t) => {
                *s.copied.lock().unwrap() = Some(t);
                s.ctx.request_repaint();
            }
            TermEvent::ColorRequest(i, f) => {
                let c = s.colors.lock().unwrap();
                let c = match i {
                    0..16 => c[i],
                    257 => c[17],
                    i if i < 256 => cube(i as u8),
                    _ => c[16],
                };
                s.send(f(Rgb { r: c.r(), g: c.g(), b: c.b() }).as_bytes());
            }
            TermEvent::TextAreaSizeRequest(f) => {
                let z = *s.size.lock().unwrap();
                s.send(f(z).as_bytes());
            }
            _ => {}
        }
    }
}

struct Size(usize, usize);

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.1
    }
    fn screen_lines(&self) -> usize {
        self.1
    }
    fn columns(&self) -> usize {
        self.0
    }
}

pub struct Shell {
    term: Arc<FairMutex<Term<Proxy>>>,
    sh: Arc<Shared>,
    pump: Option<std::thread::JoinHandle<()>>,
    pub id: String,
    /// Nom donné à la main ; il remplace le titre automatique.
    pub name: Option<String>,
    size: (usize, usize),
    /// Le programme au premier plan croit avoir la main.
    focused: bool,
    wheel: f32,
    /// Dernier point signalé à un programme qui suit la souris.
    mouse: Option<(Point, u8)>,
    /// Caractères à la largeur d'une case dans la police : ils s'écrivent en ligne.
    plain: FxHashMap<char, bool>,
    metrics: Option<(f32, f32, Metrics)>,
    /// Lettres déjà dessinées, donc déjà sur la carte graphique.
    known: rustc_hash::FxHashSet<(char, Flags)>,
    /// Dessins de lettres déjà envoyés à la carte graphique, par leur place sur
    /// la planche. Une lettre en a plusieurs : ligatures, décalages au pixel.
    slots: rustc_hash::FxHashSet<[u16; 4]>,
    /// Remplissage de la planche : il ne baisse que si elle est vidée.
    full: f32,
    /// Où et comment il a été dessiné la dernière fois.
    last: Option<Last>,
    /// Des caractères chinois, japonais ou coréens attendent leur police.
    pub cjk: bool,
    /// Caractères qu'aucune police chargée ne contient.
    pub missing: Vec<char>,
    /// Une frappe vient de partir : son écho mérite cette image-ci.
    typed: bool,
    /// Sélection à la souris en cours.
    picking: bool,
    /// Sélection qui vient d'être copiée, à annoncer.
    pub told: Option<String>,
    /// Depuis quand sa réponse est sous les yeux.
    since: Option<Instant>,
}

#[derive(Clone, Copy)]
struct Last {
    rect: Rect,
    clip: Rect,
    org: Pos2,
    size: f32,
    focused: bool,
    ppp: f32,
}

#[derive(Clone, Copy)]
struct Metrics {
    cell: Vec2,
    /// À ajouter entre les lettres pour tomber sur des pixels entiers.
    gap: f32,
    /// Chasse exacte de la police.
    natural: f32,
}

impl Shell {
    pub fn open(ctx: &Context, dir: &Path, history: usize, th: &Theme) -> std::io::Result<Shell> {
        static N: AtomicI32 = AtomicI32::new(0);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros());
        let id = format!("{:x}-{now:x}-{}", std::process::id(), N.fetch_add(1, Relaxed));
        let (pty, pid) = spawn(dir)?;
        let s = Self::start(ctx, id.clone(), pty, pid, (80, 24), history, th, vec![], None)?;
        // Confié au gardien à côté : la frappe n'attend pas.
        let sh = s.sh.clone();
        std::thread::Builder::new().stack_size(96 << 10).spawn(move || {
            let l = crate::keeper::adopt(&id, pid, &sh.file);
            if let (true, Some(l)) = (sh.closing.load(Relaxed), &l) {
                crate::keeper::end(l);
            }
            *sh.link.lock().unwrap() = l;
        })?;
        Ok(s)
    }

    /// Reprend une session que le gardien a tenue ouverte.
    pub fn resume(ctx: &Context, id: &str, history: usize, th: &Theme) -> Result<Shell, bool> {
        let k = crate::keeper::resume(id)?;
        let mut size = (k.cols as usize, k.rows as usize);
        if size.0 < 2 || size.1 < 1 {
            // L'application avait planté : pas d'écran. Une taille changée,
            // puis remise, fait redessiner le programme.
            let z = rustix::termios::tcgetwinsize(&k.pty).map_err(|_| false)?;
            size = (z.ws_col.max(2) as usize, z.ws_row.max(2) as usize);
            let _ = rustix::termios::tcsetwinsize(&k.pty, rustix::termios::Winsize { ws_row: z.ws_row.saturating_sub(1).max(1), ..z });
        }
        let mut s = Self::start(ctx, id.into(), k.pty, k.pid, size, history, th, k.screen, Some((k.agent, k.unseen))).map_err(|_| false)?;
        s.size = (0, 0);
        *s.sh.link.lock().unwrap() = Some(k.link);
        Ok(s)
    }

    #[allow(clippy::too_many_arguments)]
    fn start(ctx: &Context, id: String, pty: File, shell: i32, size: (usize, usize), history: usize, th: &Theme, screen: Vec<u8>, was: Option<(u8, bool)>) -> std::io::Result<Shell> {
        let (agent, unseen) = was.unwrap_or_default();
        let sh = Arc::new(Shared {
            ctx: ctx.clone(),
            file: pty,
            #[cfg(target_os = "macos")]
            wake: crate::mac::Wake::new()?,
            #[cfg(not(target_os = "macos"))]
            wake: rustix::event::eventfd(0, rustix::event::EventfdFlags::NONBLOCK | rustix::event::EventfdFlags::CLOEXEC)?,
            queue: Default::default(),
            shell,
            front: AtomicI32::new(shell),
            title: Default::default(),
            agent: AtomicU8::new(agent & !SPOKE),
            spoke: AtomicBool::new(agent & SPOKE != 0),
            note: Default::default(),
            unseen: AtomicBool::new(unseen),
            // Repris : on ne l'a pas encore eu sous les yeux.
            seen: AtomicBool::new(was.is_none()),
            visible: AtomicBool::new(true),
            dirty: AtomicBool::new(false),
            hoping: AtomicBool::new(false),
            echo: Default::default(),
            exited: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            mute: AtomicBool::new(!screen.is_empty()),
            link: Default::default(),
            copied: Default::default(),
            size: Mutex::new(WindowSize { num_lines: size.1 as u16, num_cols: size.0 as u16, cell_width: 8, cell_height: 16 }),
            colors: Mutex::new(palette(th)),
        });
        let conf = Config {
            scrolling_history: history,
            default_cursor_style: CursorStyle { shape: CursorShape::Beam, blinking: false },
            ..Default::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(conf, &Size(size.0, size.1), Proxy(sh.clone()))));
        let (t, s) = (term.clone(), sh.clone());
        let pump = std::thread::Builder::new().name("terminal".into()).stack_size(192 << 10).spawn(move || pump(&t, &s, screen))?;
        Ok(Shell { term, sh, pump: Some(pump), id, name: None, size, focused: false, wheel: 0.0, mouse: None, plain: Default::default(), metrics: None, known: Default::default(), slots: Default::default(), full: 0.0, last: None, cjk: false, missing: vec![], typed: false, picking: false, told: None, since: None })
    }

    /// L'application se ferme : le gardien prend la suite.
    pub fn leave(mut self) {
        let Some(link) = self.sh.link.lock().unwrap().take() else { return };
        self.sh.quit.store(true, Relaxed);
        self.sh.poke();
        if let Some(p) = self.pump.take() {
            let _ = p.join();
        }
        if !self.exited() {
            let size = { let t = self.term.lock(); (t.columns(), t.screen_lines()) };
            let screen = snapshot(&mut self.term.lock(), &self.sh.title.lock().unwrap());
            let agent = self.sh.agent.load(Relaxed) | if self.sh.spoke.load(Relaxed) { SPOKE } else { 0 };
            crate::keeper::leave(&link, size, agent, self.unseen(), screen.as_bytes());
        }
        // Ni signal ni fermeture : le shell continue.
        std::mem::forget(self);
    }

    pub fn exited(&self) -> bool {
        self.sh.exited.load(Relaxed)
    }

    pub fn agent(&self) -> Agent {
        agent_of(self.sh.agent.load(Relaxed))
    }

    pub fn unseen(&self) -> bool {
        self.sh.unseen.load(Relaxed)
    }

    /// Où en est Claude, en une phrase.
    pub fn status(&self) -> Option<String> {
        let s = match self.agent() {
            Agent::None => return None,
            Agent::Blocked => tr!("Claude is waiting for your answer"),
            _ if self.unseen() => tr!("Claude is done"),
            Agent::Working => tr!("Claude is working"),
            Agent::Idle => tr!("Claude is idle"),
        };
        let n = self.sh.note.lock().unwrap();
        Some(if n.is_empty() { s.into() } else { tr!("{s}: {n}") })
    }

    /// Dossier où se trouve le shell.
    pub fn cwd(&self) -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        let d = crate::mac::cwd(self.sh.shell);
        #[cfg(not(target_os = "macos"))]
        let d = std::fs::read_link(format!("/proc/{}/cwd", self.sh.shell)).ok();
        d.filter(|d| d.is_dir())
    }

    /// Programme en cours, autre que le shell.
    pub fn busy(&self) -> Option<String> {
        let f = rustix::termios::tcgetpgrp(&self.sh.file).ok()?.as_raw_nonzero().get();
        (f != self.sh.shell && !self.exited()).then(|| comm(f)).filter(|s| !s.is_empty())
    }

    pub fn title(&self, dir: &Path) -> String {
        if let Some(n) = &self.name {
            return n.clone();
        }
        if self.agent() != Agent::None {
            let t = self.sh.title.lock().unwrap();
            let t = t.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '/' && c != '«').trim();
            return if t.is_empty() { "Claude".into() } else { t.into() };
        }
        let f = self.sh.front.load(Relaxed);
        if f != self.sh.shell {
            let s = comm(f);
            if !s.is_empty() {
                return s;
            }
        }
        crate::panel::name_of(dir)
    }

    /// À chaque image, onglet affiché ou non. `seen` : on l'a sous les yeux ;
    /// au bout de `read`, sa réponse est tenue pour lue.
    pub fn show(&mut self, visible: bool, seen: bool, focused: bool, read: Duration) {
        self.sh.visible.store(visible, Relaxed);
        self.sh.seen.store(seen, Relaxed);
        if !visible {
            self.sh.hoping.store(false, SeqCst);
        }
        if seen && self.unseen() {
            let left = read.saturating_sub(self.since.get_or_insert_with(Instant::now).elapsed());
            if left.is_zero() {
                self.sh.unseen.store(false, Relaxed);
            } else {
                self.sh.ctx.request_repaint_after(left);
            }
        } else {
            self.since = None;
        }
        let t = self.sh.copied.lock().unwrap().take();
        if let Some(t) = t {
            self.sh.ctx.copy_text(t);
        }
        if std::mem::replace(&mut self.focused, focused) != focused {
            self.focus(focused);
        }
    }

    pub fn recolor(&self, th: &Theme) {
        *self.sh.colors.lock().unwrap() = palette(th);
    }

    /// Nouvelle police : tout est à remesurer.
    pub fn refont(&mut self) {
        self.metrics = None;
    }

    fn type_in(&mut self, b: &[u8]) {
        if b.is_empty() {
            return;
        }
        // Lui écrire, c'est l'avoir lu.
        if self.sh.unseen.swap(false, Relaxed) {
            self.sh.ctx.request_repaint();
        }
        {
            let mut t = self.term.lock();
            t.selection = None;
            if t.grid().display_offset() != 0 {
                t.scroll_display(Scroll::Bottom);
            }
        }
        eframe::delays::sent();
        self.sh.send(b);
        self.typed = true;
    }

    /// Copie la sélection, s'il y en a une.
    pub fn copy(&self) {
        let s = copied(&mut self.term.lock(), &self.sh);
        if let Some(s) = s.filter(|s| !s.is_empty()) {
            self.sh.ctx.copy_text(s);
        }
    }

    pub fn paste(&mut self, s: &str) {
        let b = if self.term.lock().mode().contains(TermMode::BRACKETED_PASTE) {
            // Sans échappement : le texte collé ne peut pas clore le collage.
            format!("\x1b[200~{}\x1b[201~", s.replace(['\x1b', '\u{9b}'], ""))
        } else {
            s.replace("\r\n", "\r").replace('\n', "\r")
        };
        self.type_in(b.as_bytes());
    }

    /// Touches destinées au programme. `alt` : Alt est enfoncée.
    pub fn event(&mut self, e: Event, alt: bool) {
        // Appelé avant le dessin, dans la même image.
        self.sh.hoping.store(true, SeqCst);
        self.handle(e, alt);
        // Rien d'envoyé (touche relâchée…) : il n'y aura peut-être pas d'image,
        // et la prochaine sortie doit en demander une.
        if !self.typed {
            self.sh.hoping.store(false, SeqCst);
        }
    }

    fn handle(&mut self, e: Event, alt: bool) {
        match e {
            Event::Text(t) => {
                // Option sert à écrire « { » ou « @ » sur un clavier de Mac.
                let b = if alt && !cfg!(target_os = "macos") { format!("\x1b{t}") } else { t };
                self.type_in(b.as_bytes());
            }
            // Ctrl+C interrompt toujours ; Super+C passe par `copy`.
            Event::Copy => self.type_in(b"\x03"),
            Event::Cut => self.type_in(b"\x18"),
            Event::Paste(t) => self.paste(&t),
            // Une image : le programme la lit lui-même dans le presse-papiers.
            Event::PasteImage(_) => self.type_in(b"\x16"),
            Event::Key { key, pressed: true, modifiers: m, .. } => {
                if ((m.ctrl && m.shift && key == Key::C) || (m.ctrl && !m.shift && key == Key::Insert)) && !m.alt {
                    return self.copy();
                }
                if ((m.ctrl && m.shift && key == Key::V) || (m.shift && !m.ctrl && key == Key::Insert)) && !m.alt {
                    self.sh.ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    return;
                }
                let mode = *self.term.lock().mode();
                if m.shift && !m.ctrl && !m.alt && !mode.contains(TermMode::ALT_SCREEN) {
                    let s = match key {
                        Key::PageUp => Some(Scroll::PageUp),
                        Key::PageDown => Some(Scroll::PageDown),
                        Key::Home => Some(Scroll::Top),
                        Key::End => Some(Scroll::Bottom),
                        _ => None,
                    };
                    if let Some(s) = s {
                        return self.term.lock().scroll_display(s);
                    }
                }
                let b = encode(key, m, mode.contains(TermMode::APP_CURSOR));
                self.type_in(&b);
            }
            _ => {}
        }
    }

    fn metrics(&mut self, p: &Painter, size: f32) -> Metrics {
        let ppp = p.pixels_per_point();
        if let Some((s, k, m)) = self.metrics && s == size && k == ppp {
            return m;
        }
        let f = font(size, false, false);
        let advance = p.layout_no_wrap("M".repeat(64), f.clone(), Color32::WHITE).size().x / 64.0;
        // `advance` : ce que la mise en ligne donne, arrondis compris ;
        // `natural` : la vraie chasse, dont foot tire aussi sa case.
        let (h, natural) = p.ctx().fonts_mut(|x| (x.row_height(&f), x.glyph_width(&f, 'M')));
        // Largeur tronquée au pixel, comme foot : même nombre de colonnes.
        // Hauteur : jambages du haut et du bas arrondis au-dessus, comme foot aussi.
        let up = |v: f32| (v * ppp - 0.01).ceil().max(1.0) / ppp;
        let cell = vec2((natural * ppp + 0.01).floor().max(1.0) / ppp, up(h));
        let m = Metrics { cell, gap: cell.x - advance, natural };
        self.metrics = Some((size, ppp, m));
        self.plain.clear();
        self.known.clear();
        m
    }

    fn resize(&mut self, cols: usize, rows: usize, cell: Vec2, ppp: f32) {
        if self.size == (cols, rows) {
            return;
        }
        self.size = (cols, rows);
        let z = WindowSize { num_lines: rows as u16, num_cols: cols as u16, cell_width: (cell.x * ppp) as u16, cell_height: (cell.y * ppp) as u16 };
        *self.sh.size.lock().unwrap() = z;
        self.term.lock().resize(Size(cols, rows));
        // L'historique remis en forme est à ranger de nouveau.
        self.sh.poke();
        let w = rustix::termios::Winsize { ws_row: z.num_lines, ws_col: z.num_cols, ws_xpixel: z.num_cols * z.cell_width, ws_ypixel: z.num_lines * z.cell_height };
        let _ = rustix::termios::tcsetwinsize(&self.sh.file, w);
    }

    /// Dessine le terminal ; rend vrai si on y a cliqué.
    pub fn ui(&mut self, ui: &Ui, rect: Rect, id: egui::Id, th: &Theme, size: f32, focused: bool) -> bool {
        #[cfg(feature = "verif")]
        eprintln!("NEUF {}", self.pending());
        self.await_echo();
        let p = ui.painter_at(rect);
        let ppp = p.pixels_per_point();
        let m = self.metrics(&p, size);
        // Même marge que foot (pad=14x14).
        let inner = rect.shrink(14.0);
        let cols = ((inner.width() / m.cell.x) as usize).clamp(2, 1000);
        let rows = ((inner.height() / m.cell.y) as usize).clamp(1, 500);
        self.resize(cols, rows, m.cell, ppp);
        let px = |v: f32| (v * ppp).round() / ppp;
        let org = pos2(px(inner.left()), px(inner.top()));
        let clicked = self.pointer(ui, rect, id, org, m.cell);
        self.last = Some(Last { rect, clip: p.clip_rect(), org, size, focused, ppp });
        self.draw(&p, th, false);
        clicked
    }

    /// Montre l'écho d'une frappe dans cette image-ci.
    fn await_echo(&mut self) {
        if std::mem::take(&mut self.typed) {
            // Quelques dixièmes de milliseconde d'ordinaire ; sinon, tant pis.
            let sh = &self.sh;
            let g = sh.echo.0.lock().unwrap();
            let _ = sh.echo.1.wait_timeout_while(g, Duration::from_millis(3), |()| !sh.dirty.load(SeqCst));
        }
        self.sh.hoping.store(false, SeqCst);
        self.sh.dirty.store(false, SeqCst);
        eframe::delays::taken();
    }

    /// A-t-il quelque chose de neuf à montrer ?
    pub fn pending(&self) -> bool {
        self.typed || self.sh.dirty.load(SeqCst)
    }

    /// Peut-il se redessiner seul ?
    pub fn ready(&self, ppp: f32) -> bool {
        self.last.as_ref().is_some_and(|l| l.ppp == ppp) && !self.exited() && !self.cjk && !self.picking
    }

    /// Redessine le terminal hors de l'interface. `None` : une lettre inconnue
    /// n'est pas encore sur la carte graphique, il faut une image complète.
    pub fn alone(&mut self, ctx: &Context, th: &Theme) -> Option<(Rect, Vec<egui::epaint::ClippedShape>)> {
        self.await_echo();
        let clip = self.last.as_ref()?.clip;
        let layer = egui::LayerId::new(egui::Order::Background, egui::Id::unique("terminal seul"));
        let known = self.draw(&Painter::new(ctx.clone(), layer, clip), th, true);
        let list = ctx.graphics_mut(|g| std::mem::take(g.entry(layer)));
        #[cfg(feature = "verif")]
        if !known {
            eprintln!("INCONNUE");
        }
        known.then(|| (clip, list.all_entries().cloned().collect()))
    }

    /// Dessine à la dernière place connue. Faux si `strict` et qu'une lettre est
    /// nouvelle ; elle est retenue sinon.
    fn draw(&mut self, p: &Painter, th: &Theme, strict: bool) -> bool {
        let Some(Last { rect, org, size, focused, ppp, .. }) = self.last else { return false };
        let m = self.metrics(p, size);
        let rows = self.size.1;
        let px = |v: f32| (v * ppp).round() / ppp;
        let mut fresh = false;
        let full = p.ctx().fonts_mut(|f| f.font_atlas_fill_ratio());
        if full < self.full {
            self.slots.clear();
        }
        self.full = full;
        let pal = palette(th);
        let sel_bg = mix(th.bg, th.accent, 0.38);
        let mut boxes: Vec<(char, Rect, Color32)> = vec![];
        let mut fills: Vec<(Rect, Color32)> = vec![];
        let mut lines: Vec<(Rect, Flags, Color32)> = vec![];
        let mut texts: Vec<Run> = vec![];
        let (cursor, offset, history);
        {
            let term = self.term.lock();
            let c = term.renderable_content();
            offset = c.display_offset;
            history = term.grid().history_size();
            let paint = |c: Color| -> Color32 {
                let own = |i: usize| term.colors()[i].map(|c| Color32::from_rgb(c.r, c.g, c.b));
                match c {
                    Color::Spec(c) => Color32::from_rgb(c.r, c.g, c.b),
                    Color::Indexed(i) => own(i as usize).unwrap_or_else(|| if i < 16 { pal[i as usize] } else { cube(i) }),
                    Color::Named(n) => {
                        let i = n as usize;
                        own(i).unwrap_or_else(|| match n {
                            NamedColor::Background => pal[17],
                            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::Cursor => pal[16],
                            NamedColor::DimForeground => mix(pal[17], pal[16], 0.6),
                            _ if i < 16 => pal[i],
                            _ => mix(pal[17], pal[(i.saturating_sub(NamedColor::DimBlack as usize)) & 7], 0.66),
                        })
                    }
                }
            };
            let sel = c.selection;
            let mut cjk = false;
            let grid = term.grid();
            // La plupart des cases sont vides et sans couleur : rien à en faire.
            let bare = term.colors()[NamedColor::Background].is_none();
            // Couleurs de la case précédente : souvent les mêmes.
            let mut last = (Color::Named(NamedColor::Foreground), paint(Color::Named(NamedColor::Foreground)));
            let seen = (0..rows.min(grid.screen_lines())).flat_map(|l| {
                let line = Line(l as i32 - offset as i32);
                let picked = sel.is_some_and(|s| s.start.line <= line && line <= s.end.line);
                grid[line][..].iter().enumerate().filter(move |(_, x)| {
                    x.c != ' ' || picked || !bare || !x.flags.is_empty() || x.bg != Color::Named(NamedColor::Background)
                }).map(move |(c, x)| (Point::new(line, Column(c)), Point::new(l, Column(c)), x))
            });
            for (point, v, x) in seen {
                let f = x.flags;
                let at = org + vec2(v.column.0 as f32 * m.cell.x, v.line as f32 * m.cell.y);
                let wide = f.contains(Flags::WIDE_CHAR);
                let r = Rect::from_min_size(at, vec2(m.cell.x * if wide { 2.0 } else { 1.0 }, m.cell.y));
                if x.fg != last.0 {
                    last = (x.fg, paint(x.fg));
                }
                let (mut fg, mut bg) = (last.1, if bare && x.bg == Color::Named(NamedColor::Background) { pal[17] } else { paint(x.bg) });
                if f.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if f.contains(Flags::DIM) {
                    fg = mix(bg, fg, 0.6);
                }
                if sel.is_some_and(|s| s.contains(point)) {
                    bg = sel_bg;
                }
                if bg != pal[17] {
                    match fills.last_mut() {
                        Some((l, c)) if *c == bg && l.top() == r.top() && (l.right() - r.left()).abs() < 0.01 => l.max.x = r.right(),
                        _ => fills.push((r, bg)),
                    }
                }
                if f.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) {
                    lines.push((r, f, fg));
                }
                if f.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN) || matches!(x.c, ' ' | '\t' | '\0') {
                    continue;
                }
                if drawn(x.c) {
                    boxes.push((x.c, r, fg));
                    continue;
                }
                let new = if strict { !self.known.contains(&(x.c, f & (Flags::BOLD | Flags::ITALIC))) } else { self.known.insert((x.c, f & (Flags::BOLD | Flags::ITALIC))) };
                fresh |= new;
                // Une seule fois par caractère ; les idéogrammes ont leur police,
                // et les emojis leurs images en couleur.
                if new && !strict && !x.c.is_ascii() && !crate::theme::needs_cjk(x.c.encode_utf8(&mut [0; 4])) && !p.ctx().fonts_mut(|k| k.has_glyph(&font(size, false, false), x.c)) && !(wide && crate::emoji::has(x.c)) {
                    self.missing.push(x.c);
                    p.ctx().request_repaint();
                }
                cjk |= wide && crate::theme::needs_cjk(x.c.encode_utf8(&mut [0; 4]));
                let zero = x.zerowidth();
                let plain = zero.is_none() && !wide && (x.c.is_ascii() || *self.plain.entry(x.c).or_insert_with(|| {
                    let w = p.ctx().fonts_mut(|k| k.glyph_width(&font(size, false, false), x.c));
                    (w - m.natural).abs() < 0.06
                }));
                let style = (f.contains(Flags::BOLD), f.contains(Flags::ITALIC));
                let col = v.column.0;
                match texts.last_mut() {
                    // Au plus quelques blancs : au-delà, un autre morceau.
                    Some(t) if plain && t.plain && t.row == v.line && col >= t.end && col - t.end < 8 => {
                        for _ in t.end..col {
                            t.text.push(' ');
                        }
                        let gap = t.text.len();
                        t.text.push(x.c);
                        match t.parts.last_mut() {
                            Some(k) if k.1 == fg && k.2 == style => k.0 = t.text.len(),
                            _ => {
                                if let Some(k) = t.parts.last_mut() {
                                    k.0 = gap;
                                }
                                t.parts.push((t.text.len(), fg, style));
                            }
                        }
                        t.end = col + 1;
                    }
                    _ => {
                        let mut s = String::from(x.c);
                        s.extend(zero.into_iter().flatten());
                        texts.push(Run { row: v.line, end: col + 1, plain, parts: vec![(s.len(), fg, style)], text: s, rect: r });
                    }
                }
            }
            self.cjk = cjk;
            cursor = point_to_viewport(offset, c.cursor.point).filter(|v| v.line < rows && c.cursor.shape != CursorShape::Hidden).map(|v| (v, c.cursor.shape));
        }

        for (r, c) in fills {
            p.rect_filled(r, 0.0, c);
        }
        for t in texts {
            let mut job = LayoutJob { wrap: TextWrapping { max_width: f32::INFINITY, ..Default::default() }, break_on_newline: false, ..Default::default() };
            let mut from = 0;
            for (end, c, (bold, italic)) in t.parts {
                let format = TextFormat { font_id: font(size, bold, italic), color: c, extra_letter_spacing: m.gap, line_height: Some(m.cell.y), ..Default::default() };
                job.append(&t.text[from..end], 0.0, format);
                from = end;
            }
            let g = p.layout_job(job);
            for u in g.rows.iter().flat_map(|r| &r.glyphs).map(|g| g.uv_rect).filter(|u| !u.is_nothing()) {
                let k = [u.min[0], u.min[1], u.max[0], u.max[1]];
                fresh |= if strict { !self.slots.contains(&k) } else { self.slots.insert(k) };
            }
            // Venu d'une autre police : centré dans sa case.
            let x = if t.plain { t.rect.left() } else { px(t.rect.center().x - g.size().x / 2.0) };
            p.galley(pos2(x, t.rect.top()), g, Color32::WHITE);
        }
        for (c, r, k) in boxes {
            draw(p, c, r, k, ppp);
        }
        for (r, f, c) in lines {
            let st = Stroke::new((1.0f32).max(1.0 / ppp), c);
            if f.contains(Flags::STRIKEOUT) {
                p.hline(r.x_range(), px(r.center().y), st);
            }
            if f.intersects(Flags::ALL_UNDERLINES) {
                p.hline(r.x_range(), r.bottom() - 1.5, st);
                if f.contains(Flags::DOUBLE_UNDERLINE) {
                    p.hline(r.x_range(), r.bottom() - 3.5, st);
                }
            }
        }
        if let Some((v, shape)) = cursor {
            let r = Rect::from_min_size(org + vec2(v.column.0 as f32 * m.cell.x, v.line as f32 * m.cell.y), m.cell);
            let c = pal[15];
            match shape {
                // Comme foot : seul le bloc se creuse sans le focus ; le trait reste un trait.
                CursorShape::Block if !focused => { p.rect_stroke(r, 1.0, Stroke::new(1.0, mix(th.bg, c, 0.5)), StrokeKind::Inside); }
                CursorShape::Block => { p.rect_filled(r, 0.0, crate::theme::alpha(c, 0.55)); }
                CursorShape::Underline => { p.rect_filled(r.with_min_y(r.bottom() - 2.0), 0.0, c); }
                CursorShape::HollowBlock => { p.rect_stroke(r, 0.0, Stroke::new(1.0, c), StrokeKind::Inside); }
                _ => { p.rect_filled(r.with_max_x(r.left() + 1.5), 0.0, c); }
            }
        }
        // Remonté dans l'historique : où l'on en est.
        if offset > 0 {
            let track = rect.height() - 16.0;
            let h = (track * rows as f32 / (history + rows) as f32).max(24.0);
            let y = rect.top() + 8.0 + (track - h) * (1.0 - offset as f32 / history.max(1) as f32);
            p.rect_filled(Rect::from_min_size(pos2(rect.right() - 7.0, y), vec2(4.0, h)), 2.0, mix(th.bg, th.text, 0.35));
        }
        !(strict && fresh)
    }

    fn pointer(&mut self, ui: &Ui, rect: Rect, id: egui::Id, org: Pos2, cell: Vec2) -> bool {
        let re = ui.interact(rect, id, Sense::click_and_drag());
        let (rows, cols) = (self.size.1, self.size.0);
        let mut term = self.term.lock();
        let mode = *term.mode();
        let (mods, pos, down, held, up) = ui.input(|i| (i.modifiers, i.pointer.interact_pos(), i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released()));
        let off = term.grid().display_offset();
        let spot = |q: Pos2| {
            let d = q - org;
            let (c, l) = ((d.x / cell.x).clamp(0.0, cols as f32 - 0.01), (d.y / cell.y).clamp(0.0, rows as f32 - 0.01));
            (Point::new(l as usize, Column(c as usize)), if c.fract() < 0.5 { Side::Left } else { Side::Right })
        };
        let track = mode.intersects(TermMode::MOUSE_MODE) && !mods.shift;
        let mut out: Vec<u8> = vec![];
        let mut say = |btn: u8, at: Point<usize>, press: bool| {
            let b = btn + if mods.alt { 8 } else { 0 } + if mods.ctrl { 16 } else { 0 };
            let (x, y) = (at.column.0 + 1, at.line + 1);
            if mode.contains(TermMode::SGR_MOUSE) {
                out.extend(format!("\x1b[<{b};{x};{y}{}", if press { 'M' } else { 'm' }).bytes());
            } else if x < 223 && y < 223 {
                out.extend([0x1b, b'[', b'M', 32 + if press { b } else { 3 }, 32 + x as u8, 32 + y as u8]);
            }
        };
        if let Some(q) = pos {
            let (at, side) = spot(q);
            let inside = re.contains_pointer();
            if track {
                let (r_down, r_up, m_down, m_up) = ui.input(|i| {
                    let b = &i.pointer;
                    (b.button_pressed(egui::PointerButton::Secondary), b.button_released(egui::PointerButton::Secondary), b.button_pressed(egui::PointerButton::Middle), b.button_released(egui::PointerButton::Middle))
                });
                for (yes, b, press) in [(down, 0, true), (m_down, 1, true), (r_down, 2, true), (up, 0, false), (m_up, 1, false), (r_up, 2, false)] {
                    if yes && inside {
                        say(b, at, press);
                    }
                }
                let key = (viewport_to_point(0, at), held as u8);
                let any = mode.contains(TermMode::MOUSE_MOTION);
                if inside && !down && !up && (any || (held && mode.contains(TermMode::MOUSE_DRAG))) && self.mouse != Some(key) {
                    say(if held { 32 } else { 35 }, at, true);
                }
                self.mouse = Some(key);
            } else {
                let at = viewport_to_point(off, at);
                if down && inside {
                    let ty = if re.triple_clicked() { SelectionType::Lines } else { SelectionType::Simple };
                    term.selection = Some(Selection::new(ty, at, side));
                } else if held && re.dragged() {
                    if let Some(s) = &mut term.selection {
                        s.update(at, side);
                    }
                    // Tiré au-delà du bord : l'historique suit.
                    let d = if q.y < rect.top() { 1 } else if q.y > rect.bottom() { -1 } else { 0 };
                    if d != 0 {
                        term.scroll_display(Scroll::Delta(d));
                        ui.ctx().request_repaint_after(Duration::from_millis(30));
                    }
                } else if re.double_clicked() || re.triple_clicked() {
                    let ty = if re.triple_clicked() { SelectionType::Lines } else { SelectionType::Semantic };
                    term.selection = Some(Selection::new(ty, at, side));
                }
            }
        }
        if ui.rect_contains_pointer(rect) {
            self.wheel += crate::wheel::take(ui.ctx()).y / cell.y;
            let n = self.wheel.trunc() as i32;
            if n != 0 {
                self.wheel -= n as f32;
                if track {
                    let at = pos.map_or(Point::new(0, Column(0)), |q| spot(q).0);
                    for _ in 0..n.unsigned_abs() {
                        say(if n > 0 { 64 } else { 65 }, at, true);
                    }
                } else if mode.contains(TermMode::ALT_SCREEN) {
                    if mode.contains(TermMode::ALTERNATE_SCROLL) {
                        let k: &[u8] = match (n > 0, mode.contains(TermMode::APP_CURSOR)) {
                            (true, true) => b"\x1bOA",
                            (true, false) => b"\x1b[A",
                            (false, true) => b"\x1bOB",
                            (false, false) => b"\x1b[B",
                        };
                        out.extend(k.repeat(n.unsigned_abs() as usize));
                    }
                } else {
                    term.scroll_display(Scroll::Delta(n));
                }
            }
        }
        // Comme herdr : ce qu'on sélectionne est copié dès qu'on relâche.
        let picked = (up && !track && self.picking).then(|| copied(&mut term, &self.sh)).flatten();
        self.picking = !up && (self.picking || (down && re.contains_pointer() && !track));
        drop(term);
        if let Some(t) = picked.filter(|t| !t.trim().is_empty()) {
            let (n, l) = (t.trim_end().chars().count(), t.trim_end().lines().count());
            let what = if l > 1 { trn!(l, "{l} line copied to the clipboard", "{l} lines copied to the clipboard") } else { trn!(n, "{n} character copied to the clipboard", "{n} characters copied to the clipboard") };
            self.told = Some(what);
            ui.ctx().copy_text(t);
        }
        if !out.is_empty() {
            self.sh.send(&out);
        }
        re.contains_pointer() && ui.input(|i| i.pointer.any_pressed())
    }

    /// Prévient le programme qui le demande que la fenêtre gagne ou perd la main.
    fn focus(&self, on: bool) {
        if self.term.lock().mode().contains(TermMode::FOCUS_IN_OUT) {
            self.sh.send(if on { b"\x1b[I" } else { b"\x1b[O" });
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.sh.closing.store(true, Relaxed);
        self.sh.quit.store(true, Relaxed);
        if let Some(l) = self.sh.link.lock().unwrap().take() {
            crate::keeper::end(&l);
        }
        if !self.exited() && let Some(p) = rustix::process::Pid::from_raw(self.sh.shell) {
            // Le programme en cours aussi ; ce qui a été détaché (nohup) reste.
            let front = rustix::termios::tcgetpgrp(&self.sh.file).unwrap_or(p);
            self.sh.front.store(front.as_raw_nonzero().get(), Relaxed);
            let _ = rustix::process::kill_process_group(front, rustix::process::Signal::HUP);
            let _ = rustix::process::kill_process(p, rustix::process::Signal::HUP);
        }
        self.sh.poke();
    }
}

/// Texte sélectionné. Le lire a pu rouvrir beaucoup de lignes : à ranger.
fn copied(t: &mut Term<Proxy>, s: &Shared) -> Option<String> {
    let text = t.selection_to_string()?;
    if text.len() > 20_000 {
        t.grid_mut().unsettle();
        s.poke();
    }
    Some(text)
}

/// Ouvre un pty et y lance le shell.
fn spawn(dir: &Path) -> std::io::Result<(File, i32)> {
    use rustix::pty::OpenptFlags;
    use std::os::unix::process::CommandExt;
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY;
    #[cfg(not(target_os = "macos"))]
    let flags = flags | OpenptFlags::CLOEXEC;
    let pty = rustix::pty::openpt(flags)?;
    rustix::pty::grantpt(&pty)?;
    rustix::pty::unlockpt(&pty)?;
    #[cfg(not(target_os = "macos"))]
    let user = rustix::pty::ioctl_tiocgptpeer(&pty, flags)?;
    #[cfg(target_os = "macos")]
    let user = crate::mac::pty_user(&pty)?;
    if let Ok(mut t) = rustix::termios::tcgetattr(&user) {
        t.input_modes |= rustix::termios::InputModes::IUTF8;
        let _ = rustix::termios::tcsetattr(&user, rustix::termios::OptionalActions::Now, &t);
    }
    rustix::termios::tcsetwinsize(&pty, rustix::termios::Winsize { ws_row: 24, ws_col: 80, ws_xpixel: 0, ws_ypixel: 0 })?;
    let shell = std::env::var_os("SHELL").filter(|s| !s.is_empty()).unwrap_or("/bin/sh".into());
    let mut c = std::process::Command::new(&shell);
    // Shell de connexion, comme dans Terminal : son PATH vient de là.
    #[cfg(target_os = "macos")]
    c.arg0(format!("-{}", Path::new(&shell).file_name().unwrap_or_default().to_string_lossy()));
    c.current_dir(if dir.is_dir() { dir } else { Path::new("/") });
    c.env("TERM", "xterm-256color").env("COLORTERM", "truecolor").env("TERM_PROGRAM", "ArchCommander");
    c.env_remove("XDG_ACTIVATION_TOKEN").env_remove("DESKTOP_STARTUP_ID").env_remove("TMUX").env_remove("TMUX_PANE");
    c.stdin(user.try_clone()?).stdout(user.try_clone()?).stderr(user);
    unsafe {
        c.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            for s in [libc::SIGCHLD, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGALRM] {
                libc::signal(s, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    let pid = c.spawn()?.id() as i32;
    let fl = rustix::fs::fcntl_getfl(&pty)?;
    rustix::fs::fcntl_setfl(&pty, fl | rustix::fs::OFlags::NONBLOCK)?;
    Ok((pty.into(), pid))
}

/// Morceau de ligne : fin de chaque style, sa couleur, (gras, italique).
struct Run {
    row: usize,
    end: usize,
    plain: bool,
    text: String,
    parts: Vec<(usize, Color32, (bool, bool))>,
    rect: Rect,
}

fn font(size: f32, bold: bool, italic: bool) -> FontId {
    static STYLES: std::sync::LazyLock<[FontFamily; 3]> = std::sync::LazyLock::new(|| ["mono-gras", "mono-italique", "mono-gras-italique"].map(|f| FontFamily::Name(f.into())));
    FontId::new(size, match (bold, italic) {
        (false, false) => FontFamily::Monospace,
        (true, false) => STYLES[0].clone(),
        (false, true) => STYLES[1].clone(),
        (true, true) => STYLES[2].clone(),
    })
}

fn agent_of(n: u8) -> Agent {
    match n {
        1 => Agent::Idle,
        2 => Agent::Working,
        3 => Agent::Blocked,
        _ => Agent::None,
    }
}

fn comm(pid: i32) -> String {
    #[cfg(target_os = "macos")]
    return crate::mac::comm(pid).unwrap_or_default();
    #[cfg(not(target_os = "macos"))]
    std::fs::read_to_string(format!("/proc/{pid}/comm")).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Les 16 couleurs, le texte, le fond.
fn palette(th: &Theme) -> [Color32; 18] {
    let mut p = [th.fg; 18];
    p[..16].copy_from_slice(&th.ansi);
    p[17] = th.bg;
    p
}

/// Couleurs 16 à 255 : cube de 6, puis gris.
fn cube(i: u8) -> Color32 {
    if i >= 232 {
        return Color32::from_gray(8 + (i - 232) * 10);
    }
    let i = i.saturating_sub(16);
    let v = |n: u8| if n == 0 { 0 } else { 55 + n * 40 };
    Color32::from_rgb(v(i / 36), v(i / 6 % 6), v(i % 6))
}

/// Séquence d'une touche, façon xterm. Les lettres simples viennent du texte.
fn encode(k: Key, m: Modifiers, app: bool) -> Vec<u8> {
    let n = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let alt = |b: &[u8]| if m.alt { [b"\x1b", b].concat() } else { b.to_vec() };
    let csi = |c: char| if n > 1 { format!("\x1b[1;{n}{c}") } else if app { format!("\x1bO{c}") } else { format!("\x1b[{c}") }.into_bytes();
    let fkey = |c: char| if n > 1 { format!("\x1b[1;{n}{c}") } else { format!("\x1bO{c}") }.into_bytes();
    let tilde = |c: u8| if n > 1 { format!("\x1b[{c};{n}~") } else { format!("\x1b[{c}~") }.into_bytes();
    match k {
        Key::ArrowUp => csi('A'),
        Key::ArrowDown => csi('B'),
        Key::ArrowRight => csi('C'),
        Key::ArrowLeft => csi('D'),
        Key::Home => csi('H'),
        Key::End => csi('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => fkey('P'),
        Key::F2 => fkey('Q'),
        Key::F3 => fkey('R'),
        Key::F4 => fkey('S'),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        // Maj+Entrée se distingue d'Entrée : saut de ligne dans Claude.
        Key::Enter if m.shift => format!("\x1b[13;{n}u").into_bytes(),
        Key::Enter if m.ctrl => format!("\x1b[27;{n};13~").into_bytes(),
        Key::Enter => alt(b"\r"),
        Key::Tab if m.shift => b"\x1b[Z".to_vec(),
        Key::Tab => alt(b"\t"),
        Key::Escape => alt(b"\x1b"),
        Key::Backspace => alt(if m.ctrl { b"\x08" } else { b"\x7f" }),
        Key::Space if m.ctrl => alt(b"\0"),
        _ if m.ctrl => {
            let c = match k {
                Key::OpenBracket => 0x1b,
                Key::Backslash => 0x1c,
                Key::CloseBracket => 0x1d,
                Key::Slash | Key::Minus => 0x1f,
                _ => match k.name().as_bytes() {
                    [c] if c.is_ascii_alphabetic() => c & 0x1f,
                    _ => return vec![],
                },
            };
            alt(&[c])
        }
        _ => vec![],
    }
}

/// Lignes en attente avant de se réveiller pour les ranger, et combien à la fois
/// (moins de 0,1 ms).
const LOOSE: usize = 256;
const SLICE: usize = 200;

/// Lit le pty et nourrit le moteur, puis dort jusqu'à la suite.
fn pump(term: &FairMutex<Term<Proxy>>, s: &Shared, screen: Vec<u8>) {
    use rustix::event::{poll, PollFd, PollFlags, Timespec};
    let mut parser: Processor = Processor::new();
    let mut buf = vec![0u8; 32 << 10];
    // macOS : la fin du shell ferme le pty, ce qui suffit à la voir.
    #[cfg(target_os = "macos")]
    let child = None::<OwnedFd>;
    #[cfg(not(target_os = "macos"))]
    let child = rustix::process::Pid::from_raw(s.shell).and_then(|p| rustix::process::pidfd_open(p, rustix::process::PidfdFlags::empty()).ok());
    // État de Claude à revoir quand l'écran se sera posé.
    let mut look: Option<Instant> = None;
    let mut ended = false;
    // Historique à ranger, quand la sortie se sera calmée ou après une seconde.
    let (mut calm, mut since): (Option<Instant>, Option<Instant>) = (None, None);
    // Reste à ranger de cette fois-ci ; rangées depuis que la place a été rendue.
    let (mut todo, mut freed) = (0, 0);
    let settle = |loose: usize, since: &mut Option<Instant>| {
        let now = Instant::now();
        (loose >= LOOSE).then(|| (now + Duration::from_millis(150)).min(*since.get_or_insert(now) + Duration::from_secs(1)))
    };
    let shell_name = comm(s.shell);
    let mut ear = Ear::default();
    let mut heard = vec![];
    if !screen.is_empty() {
        // Ce que Claude a annoncé pendant l'absence.
        heard = ear.listen(&screen);
        parser.advance(&mut *term.lock(), &screen);
        drop(screen);
        s.mute.store(false, Relaxed);
        // Claude a pu finir pendant l'absence.
        look = Some(Instant::now() + Duration::from_millis(400));
        s.ctx.request_repaint();
    }
    watch(s, &shell_name);
    heard.iter().for_each(|h| hear(s, h));
    loop {
        let sync = parser.sync_timeout().sync_timeout();
        let wait = [sync, look, calm].into_iter().flatten().min().map(|t| t.saturating_duration_since(Instant::now()));
        let ts = wait.map(|d| Timespec { tv_sec: d.as_secs() as _, tv_nsec: d.subsec_nanos() as _ });
        let full = !s.queue.lock().unwrap().is_empty();
        let mut fds = vec![PollFd::new(&s.file, if full { PollFlags::IN | PollFlags::OUT } else { PollFlags::IN }), PollFd::new(&s.wake, PollFlags::IN)];
        if let Some(c) = &child && !ended {
            fds.push(PollFd::new(c, PollFlags::IN));
        }
        if poll(&mut fds, ts.as_ref()).is_err_and(|e| e != rustix::io::Errno::INTR) || s.quit.load(Relaxed) {
            break;
        }
        ended |= fds.get(2).is_some_and(|f| f.revents().contains(PollFlags::IN));
        if fds[1].revents().contains(PollFlags::IN) {
            let _ = rustix::io::read(&s.wake, &mut [0u8; 8]);
            calm = settle(term.lock().grid().loose(), &mut since).or(calm);
        }
        if fds[0].revents().contains(PollFlags::OUT) {
            let mut q = s.queue.lock().unwrap();
            if let Ok(n) = (&s.file).write(q.as_slices().0) {
                q.drain(..n);
            }
        }
        if sync.is_some_and(|t| t <= Instant::now()) {
            parser.stop_sync(&mut *term.lock());
            repaint(s);
        }
        // Tout ce qui est prêt, dans la limite du tampon : un seul verrou.
        let (mut n, mut gone) = (0, false);
        while n < buf.len() {
            match (&s.file).read(&mut buf[n..]) {
                Ok(0) => gone = true,
                Ok(k) => {
                    n += k;
                    continue;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => gone = e.kind() != ErrorKind::WouldBlock,
            }
            break;
        }
        if n > 0 {
            heard = ear.listen(&buf[..n]);
            // Avant les réponses du moteur : Claude cesse d'attendre dès qu'il
            // reçoit celle à la question suivante.
            if heard.iter().any(|h| h == b"?") {
                s.send(b"\x1b]7501;?\x1b\\");
            }
            let loose = {
                let mut t = term.lock();
                parser.advance(&mut *t, &buf[..n]);
                t.grid().loose()
            };
            calm = settle(loose, &mut since).or(calm);
            // Image en cours d'envoi par le programme : elle viendra entière.
            if parser.sync_bytes_count() < n {
                repaint(s);
            }
            watch(s, &shell_name);
            heard.iter().for_each(|h| hear(s, h));
            if s.agent.load(Relaxed) != 0 && !s.spoke.load(Relaxed) {
                if busy_title(&s.title.lock().unwrap()) {
                    state(s, Agent::Working);
                }
                look.get_or_insert(Instant::now() + Duration::from_millis(300));
            }
        }
        if look.is_some_and(|t| t <= Instant::now()) {
            look = None;
            if s.agent.load(Relaxed) != 0 && !s.spoke.load(Relaxed) {
                let now = judge(&s.title.lock().unwrap(), &bottom(&term.lock(), 16));
                state(s, now);
            }
        }
        if todo == 0 && calm.is_some_and(|t| t <= Instant::now()) {
            (todo, calm) = (term.lock().grid().loose(), None);
        }
        if todo > 0 {
            // Une tranche à la fois : ce qui arrive entre-temps passe devant.
            term.lock().grid_mut().pack(SLICE);
            freed += SLICE.min(todo);
            todo = todo.saturating_sub(SLICE);
            calm = (todo > 0).then(Instant::now);
            if todo == 0 {
                since = None;
                calm = (freed > 2000).then(|| Instant::now() + Duration::from_millis(100));
            }
        } else if n == 0 && freed > 2000 {
            (freed, calm) = (0, None);
            crate::index::tidy();
        }
        if gone || (ended && n == 0) {
            break;
        }
    }
    let quit = s.quit.load(Relaxed);
    if quit && !s.closing.load(Relaxed) {
        return; // laissé au gardien
    }
    s.exited.store(true, Relaxed);
    s.ctx.request_repaint();
    #[cfg(target_os = "macos")]
    if quit {
        return crate::mac::finish(s.shell, s.front.load(Relaxed));
    }
    #[cfg(not(target_os = "macos"))]
    if quit && let Some(c) = &child {
        // Trois secondes pour finir proprement, puis on force.
        let end = Instant::now() + Duration::from_secs(3);
        let front = rustix::process::Pid::from_raw(s.front.load(Relaxed)).filter(|p| p.as_raw_nonzero().get() != s.shell);
        let busy = || front.is_some_and(|p| rustix::process::test_kill_process_group(p).is_ok());
        while busy() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Some(p) = front.filter(|_| busy()) {
            let _ = rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
        }
        let mut f = [PollFd::new(c, PollFlags::IN)];
        let left = end.saturating_duration_since(Instant::now()).max(Duration::from_millis(300));
        if poll(&mut f, Some(&Timespec { tv_sec: left.as_secs() as _, tv_nsec: left.subsec_nanos() as _ })) == Ok(0) {
            let _ = rustix::process::pidfd_send_signal(c, rustix::process::Signal::KILL);
        }
    }
    let _ = rustix::process::waitpid(rustix::process::Pid::from_raw(s.shell), rustix::process::WaitOptions::empty());
}

fn repaint(s: &Shared) {
    if s.visible.load(Relaxed) {
        eframe::delays::output();
    }
    if s.visible.load(Relaxed) && !s.dirty.swap(true, SeqCst) {
        if s.hoping.load(SeqCst) {
            // L'image en cours va le montrer : pas besoin d'une autre.
            drop(s.echo.0.lock());
            s.echo.1.notify_one();
            return;
        }
        // Sans repasser par toute l'interface, si c'est possible.
        eframe::wake();
    }
}

/// Le programme au premier plan a-t-il changé ?
fn watch(s: &Shared, shell: &str) {
    let Ok(f) = rustix::termios::tcgetpgrp(&s.file) else { return };
    let f = f.as_raw_nonzero().get();
    if f == s.front.load(Relaxed) {
        return;
    }
    let name = comm(f);
    // Tout juste dédoublé, il porte encore le nom du shell : on regardera
    // de nouveau à sa première sortie.
    if f != s.shell && (name == shell || name.is_empty()) {
        return;
    }
    s.front.store(f, Relaxed);
    let claude = name == "claude";
    // Session reprise : son état d'avant la fermeture vaut toujours.
    if claude != (s.agent.load(Relaxed) != 0) {
        s.agent.store(claude as u8, Relaxed);
        s.unseen.store(false, Relaxed);
        s.spoke.store(false, Relaxed);
        s.note.lock().unwrap().clear();
    }
    s.ctx.request_repaint();
}

/// Dans l'état confié au gardien : Claude l'annonçait lui-même.
const SPOKE: u8 = 0x10;

/// Repère dans la sortie les messages OSC 7501, que le moteur ignore : c'est
/// par là que Claude dit s'il travaille, attend ou a fini. Il ne le fait que si
/// le terminal répond à sa question, « ? ».
#[derive(Default)]
struct Ear {
    /// Message coupé par la fin d'une lecture.
    held: Vec<u8>,
}

impl Ear {
    const HEAD: &[u8] = b"\x1b]7501;";

    fn listen(&mut self, new: &[u8]) -> Vec<Vec<u8>> {
        let joined;
        let mut b = if self.held.is_empty() {
            new
        } else {
            self.held.extend_from_slice(new);
            joined = std::mem::take(&mut self.held);
            &joined
        };
        let mut out = vec![];
        while let Some(i) = memchr::memmem::find(b, Self::HEAD) {
            let body = &b[i + Self::HEAD.len()..];
            match body.iter().position(|c| matches!(c, 0x07 | 0x1b)) {
                Some(n) => {
                    out.push(body[..n].to_vec());
                    b = &body[n..];
                }
                None => {
                    // Sans fin raisonnable, ce n'en était pas un.
                    if body.len() < 8192 {
                        self.held = b[i..].to_vec();
                    }
                    return out;
                }
            }
        }
        // Le début d'un message, peut-être.
        let k = (1..Self::HEAD.len().min(b.len() + 1)).rev().find(|k| b.ends_with(&Self::HEAD[..*k])).unwrap_or(0);
        self.held = b[b.len() - k..].to_vec();
        out
    }
}

/// Claude annonce son état : `state=working:app=claude-code:msg=…`.
fn hear(s: &Shared, m: &[u8]) {
    if s.agent.load(Relaxed) == 0 {
        return;
    }
    let Some((a, done, note)) = announced(&String::from_utf8_lossy(m)) else { return };
    s.spoke.store(true, Relaxed);
    *s.note.lock().unwrap() = note;
    let old = agent_of(s.agent.swap(a as u8, Relaxed));
    if a == Agent::Working {
        s.unseen.store(false, Relaxed);
    } else if done && old != Agent::Idle && !s.seen.load(Relaxed) {
        s.unseen.store(true, Relaxed);
    }
    s.ctx.request_repaint();
}

/// État annoncé, s'il vient de finir, et son message.
fn announced(m: &str) -> Option<(Agent, bool, String)> {
    let get = |k: &str| m.split(':').find_map(|f| f.strip_prefix(k)?.strip_prefix('='));
    // Une tâche de fond en particulier ; l'état d'ensemble en tient déjà compte.
    if get("id").is_some() {
        return None;
    }
    let a = match get("state")? {
        "working" => Agent::Working,
        "blocked" | "error" => Agent::Blocked,
        "idle" | "done" | "clear" => Agent::Idle,
        _ => return None,
    };
    let note = get("msg").and_then(base64).unwrap_or_default();
    let note = String::from_utf8_lossy(&note).chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect();
    Some((a, get("state") == Some("done"), note))
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let (mut out, mut acc, mut bits) = (vec![], 0u32, 0);
    for c in s.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        acc = (acc << 6 | v as u32) & 0xffff;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Repli, pour un Claude qui n'annonce rien : état déduit de l'écran.
fn state(s: &Shared, a: Agent) {
    let old = agent_of(s.agent.swap(a as u8, Relaxed));
    if old == a {
        return;
    }
    // Il s'arrête pendant qu'on regarde ailleurs : à lire.
    match a {
        Agent::Working => s.unseen.store(false, Relaxed),
        _ if old == Agent::Working && !s.seen.load(Relaxed) => s.unseen.store(true, Relaxed),
        _ => {}
    }
    s.ctx.request_repaint();
}

/// Au travail, Claude anime le début du titre.
fn busy_title(t: &str) -> bool {
    t.chars().next().is_some_and(|c| matches!(c, '\u{2801}'..='\u{28ff}' | '\u{25d0}'..='\u{25d3}'))
}

/// État d'après le titre et le bas de l'écran (en minuscules).
fn judge(title: &str, low: &str) -> Agent {
    let ask = low.contains("do you want to proceed?")
        || low.contains("waiting for permission")
        || (low.contains("esc to cancel") && (low.contains("enter to confirm") || low.contains("enter to select") || low.contains("do you want to")));
    if ask {
        Agent::Blocked
    } else if busy_title(title) || low.contains("esc to interrupt") {
        Agent::Working
    } else {
        Agent::Idle
    }
}

/// L'écran et l'historique, en séquences qui les redessinent. Le terminal ne
/// doit plus servir ensuite.
fn snapshot<T: EventListener>(t: &mut Term<T>, title: &str) -> String {
    let mode = *t.mode();
    let mut out = String::new();
    let shape = match t.cursor_style().shape {
        CursorShape::Block | CursorShape::HollowBlock => 2,
        CursorShape::Underline => 4,
        _ => 6,
    };
    if mode.contains(TermMode::ALT_SCREEN) {
        let mut alt = String::from("\x1b[?1049h\x1b[H");
        screen(t, &mut alt);
        // Sans retour : revenir viderait cet écran.
        t.swap_alt();
        screen(t, &mut out);
        out.push_str(&alt);
    } else {
        screen(t, &mut out);
    }
    let on = [
        (TermMode::APP_CURSOR, "\x1b[?1h"),
        (TermMode::APP_KEYPAD, "\x1b="),
        (TermMode::BRACKETED_PASTE, "\x1b[?2004h"),
        (TermMode::MOUSE_REPORT_CLICK, "\x1b[?1000h"),
        (TermMode::MOUSE_DRAG, "\x1b[?1002h"),
        (TermMode::MOUSE_MOTION, "\x1b[?1003h"),
        (TermMode::SGR_MOUSE, "\x1b[?1006h"),
        (TermMode::FOCUS_IN_OUT, "\x1b[?1004h"),
    ];
    let off = [(TermMode::SHOW_CURSOR, "\x1b[?25l"), (TermMode::LINE_WRAP, "\x1b[?7l"), (TermMode::ALTERNATE_SCROLL, "\x1b[?1007l")];
    on.iter().filter(|m| mode.contains(m.0)).chain(off.iter().filter(|m| !mode.contains(m.0))).for_each(|m| out.push_str(m.1));
    out.push_str(&format!("\x1b[{shape} q"));
    if !title.is_empty() {
        out.push_str(&format!("\x1b]2;{title}\x07"));
    }
    out
}

fn screen<T>(t: &mut Term<T>, out: &mut String) {
    use std::fmt::Write as _;
    let g = t.grid_mut();
    let (top, end) = (-(g.history_size() as i32), g.screen_lines() as i32);
    let blank = |c: &alacritty_terminal::term::cell::Cell| c.c == ' ' && c.bg == Color::Named(NamedColor::Background) && c.zerowidth().is_none() && !c.flags.intersects(Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
    let shown = Flags::BOLD | Flags::DIM | Flags::ITALIC | Flags::INVERSE | Flags::HIDDEN | Flags::STRIKEOUT | Flags::ALL_UNDERLINES;
    let plain = (Color::Named(NamedColor::Foreground), Color::Named(NamedColor::Background), Flags::empty());
    let mut pen = plain;
    for l in top..end {
        let row = &g[Line(l)];
        let wrap = row[Column(g.columns() - 1)].flags.contains(Flags::WRAPLINE);
        let n = if wrap { g.columns() } else { (0..g.columns()).rev().find(|c| !blank(&row[Column(*c)])).map_or(0, |c| c + 1) };
        for c in 0..n {
            let x = &row[Column(c)];
            if x.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let want = (x.fg, x.bg, x.flags & shown);
            if want != pen {
                pen = want;
                out.push_str("\x1b[0");
                for (f, n) in [(Flags::BOLD, "1"), (Flags::DIM, "2"), (Flags::ITALIC, "3"), (Flags::UNDERLINE, "4"), (Flags::DOUBLE_UNDERLINE, "21"), (Flags::UNDERCURL, "4:3"), (Flags::DOTTED_UNDERLINE, "4:4"), (Flags::DASHED_UNDERLINE, "4:5"), (Flags::INVERSE, "7"), (Flags::HIDDEN, "8"), (Flags::STRIKEOUT, "9")] {
                    if want.2.contains(f) {
                        let _ = write!(out, ";{n}");
                    }
                }
                for (c, k) in [(want.0, 30), (want.1, 40)] {
                    let _ = match c {
                        Color::Named(n) if (n as usize) < 8 => write!(out, ";{}", k + n as usize),
                        Color::Named(n) if (n as usize) < 16 => write!(out, ";{}", k + 52 + n as usize),
                        Color::Named(_) => Ok(()),
                        Color::Indexed(i) => write!(out, ";{};5;{i}", k + 8),
                        Color::Spec(c) => write!(out, ";{};2;{};{};{}", k + 8, c.r, c.g, c.b),
                    };
                }
                out.push('m');
            }
            out.push(if x.c < ' ' { ' ' } else { x.c });
            out.extend(x.zerowidth().into_iter().flatten());
        }
        if !wrap && l + 1 < end {
            if pen != plain {
                // Le fond ne doit pas déborder sur la ligne suivante.
                out.push_str("\x1b[0m");
                pen = plain;
            }
            out.push_str("\r\n");
        }
        g[Line(l)].close();
    }
    let c = g.cursor.point;
    let _ = write!(out, "\x1b[0m\x1b[{};{}H", c.line.0 + 1, c.column.0 + 1);
}

/// Dernières lignes non vides de l'écran.
fn bottom<T>(t: &Term<T>, n: usize) -> String {
    let g = t.grid();
    let mut v = vec![];
    for l in (0..g.screen_lines() as i32).rev() {
        let row = &g[Line(l)];
        let s: String = (0..g.columns()).map(|c| row[Column(c)].c).collect();
        if !s.trim().is_empty() {
            v.push(s.trim_end().to_lowercase());
            if v.len() == n {
                break;
            }
        }
    }
    v.reverse();
    v.join("\n")
}

/// Traits et blocs dessinés à la main : ils se rejoignent d'une case à l'autre.
fn drawn(c: char) -> bool {
    matches!(c, '⎿' | '─' | '━' | '│' | '┃' | '┌' | '┐' | '└' | '┘' | '├' | '┤' | '┬' | '┴' | '┼' | '╭' | '╮' | '╯' | '╰' | '\u{2580}'..='\u{259f}')
}

fn draw(p: &Painter, c: char, r: Rect, k: Color32, ppp: f32) {
    let snap = |v: f32| (v * ppp).round() / ppp;
    let w = (1.0 * ppp).round().max(1.0) / ppp;
    let part = |x0: f32, y0: f32, x1: f32, y1: f32, k: Color32| {
        let at = |x: f32, y: f32| pos2(snap(r.left() + r.width() * x), snap(r.top() + r.height() * y));
        p.rect_filled(Rect::from_min_max(at(x0, y0), at(x1, y1)), 0.0, k);
    };
    let (cx, cy) = (snap(r.center().x - w / 2.0), snap(r.center().y - w / 2.0));
    // Branches : gauche, droite, haut, bas, et graisse.
    let arms = |l: bool, d: bool, h: bool, b: bool, w: f32| {
        let (cx, cy) = (snap(r.center().x - w / 2.0), snap(r.center().y - w / 2.0));
        if l || d {
            p.rect_filled(Rect::from_min_max(pos2(if l { r.left() } else { cx }, cy), pos2(if d { r.right() } else { cx + w }, cy + w)), 0.0, k);
        }
        if h || b {
            p.rect_filled(Rect::from_min_max(pos2(cx, if h { r.top() } else { cy }), pos2(cx + w, if b { r.bottom() } else { cy + w })), 0.0, k);
        }
    };
    let (t, f) = (true, false);
    match c {
        '─' => arms(t, t, f, f, w),
        '━' => arms(t, t, f, f, 2.0 * w),
        '│' => arms(f, f, t, t, w),
        '┃' => arms(f, f, t, t, 2.0 * w),
        '┌' => arms(f, t, f, t, w),
        '┐' => arms(t, f, f, t, w),
        '└' => arms(f, t, t, f, w),
        // Claude en fait le crochet de ses réponses ; peu de polices l'ont.
        '⎿' => {
            let (x, y) = (cx, snap(r.top() + r.height() * 0.72));
            p.rect_filled(Rect::from_min_max(pos2(x, r.top()), pos2(x + w, y + w)), 0.0, k);
            p.rect_filled(Rect::from_min_max(pos2(x, y), pos2(r.right(), y + w)), 0.0, k);
        }
        '┘' => arms(t, f, t, f, w),
        '├' => arms(f, t, t, t, w),
        '┤' => arms(t, f, t, t, w),
        '┬' => arms(t, t, f, t, w),
        '┴' => arms(t, t, t, f, w),
        '┼' => arms(t, t, t, t, w),
        '╭' | '╮' | '╯' | '╰' => {
            let (sx, sy) = (if matches!(c, '╭' | '╰') { 1.0 } else { -1.0 }, if matches!(c, '╭' | '╮') { 1.0 } else { -1.0 });
            let o = pos2(cx + w / 2.0, cy + w / 2.0);
            let q = (r.width() / 2.0).min(r.height() / 2.0);
            let mut v = vec![pos2(o.x, if sy > 0.0 { r.bottom() } else { r.top() })];
            v.extend((0..=8).map(|i| {
                let (s, c) = (i as f32 / 8.0 * std::f32::consts::FRAC_PI_2).sin_cos();
                pos2(o.x + sx * q * (1.0 - c), o.y + sy * q * (1.0 - s))
            }));
            v.push(pos2(if sx > 0.0 { r.right() } else { r.left() }, o.y));
            p.line(v, Stroke::new(w, k));
        }
        '▀' => part(0.0, 0.0, 1.0, 0.5, k),
        '\u{2581}'..='█' => part(0.0, 1.0 - (c as u32 - 0x2580) as f32 / 8.0, 1.0, 1.0, k),
        '\u{2589}'..='▏' => part(0.0, 0.0, 1.0 - (c as u32 - 0x2588) as f32 / 8.0, 1.0, k),
        '▐' => part(0.5, 0.0, 1.0, 1.0, k),
        '░' | '▒' | '▓' => part(0.0, 0.0, 1.0, 1.0, crate::theme::alpha(k, (c as u32 - 0x2590) as f32 * 0.25)),
        '▔' => part(0.0, 0.0, 1.0, 0.125, k),
        '▕' => part(0.875, 0.0, 1.0, 1.0, k),
        _ => {
            // Quarts : haut gauche, haut droit, bas gauche, bas droit.
            let q = match c {
                '▖' => 0b0010,
                '▗' => 0b0001,
                '▘' => 0b1000,
                '▙' => 0b1011,
                '▚' => 0b1001,
                '▛' => 0b1110,
                '▜' => 0b1101,
                '▝' => 0b0100,
                '▞' => 0b0110,
                _ => 0b0111,
            };
            for (bit, x, y) in [(8, 0.0, 0.0), (4, 0.5, 0.0), (2, 0.0, 0.5), (1, 0.5, 0.5)] {
                if q & bit != 0 {
                    part(x, y, x + 0.5, y + 0.5, k);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Débit du moteur seul. À lancer avec --release --ignored --nocapture.
    #[test]
    #[ignore]
    fn debit_terminal() {
        struct Mute;
        impl EventListener for Mute {}
        let log: String = (0..300_000).map(|i| format!("\x1b[3{}m{i:06}\x1b[0m ligne de journal avec du texte ordinaire /usr/share/exemple/{}\r\n", i % 8, i * 7)).collect();
        let text: String = (0..300_000).map(|i| format!("{i:06} ligne de journal avec du texte ordinaire, déjà vue /usr/share/exemple/{}\r\n", i * 7)).collect();
        for (name, v) in [("couleurs", &log), ("texte", &text)] {
            for (cols, history) in [(80, 10_000), (200, 10_000), (80, 100)] {
                let mut best = f64::MAX;
                let mut weight = (0, 0);
                for _ in 0..5 {
                    let conf = Config { scrolling_history: history, ..Default::default() };
                    let mut term = Term::new(conf, &Size(cols, 50), Mute);
                    let mut parser: Processor = Processor::new();
                    let t = Instant::now();
                    v.as_bytes().chunks(4096).for_each(|b| parser.advance(&mut term, b));
                    best = best.min(t.elapsed().as_secs_f64());
                    let g = term.grid_mut();
                    let before = g.weight();
                    g.pack(usize::MAX);
                    weight = (before >> 10, g.weight() >> 10);
                }
                println!("{name}, {cols} colonnes, historique {history} : {:.0} Mo/s, {weight:?} Ko avant et après rangement", v.len() as f64 / 1e6 / best);
            }
        }
    }

    #[test]
    fn touches() {
        let m = |ctrl, alt, shift| Modifiers { ctrl, alt, shift, command: ctrl, ..Default::default() };
        let e = |k, mo| encode(k, mo, false);
        assert_eq!(e(Key::A, m(true, false, false)), b"\x01");
        assert_eq!(e(Key::ArrowUp, m(false, false, false)), b"\x1b[A");
        assert_eq!(encode(Key::ArrowUp, m(false, false, false), true), b"\x1bOA");
        assert_eq!(e(Key::ArrowLeft, m(true, false, false)), b"\x1b[1;5D");
        assert_eq!(e(Key::Enter, m(false, false, true)), b"\x1b[13;2u");
        assert_eq!(e(Key::Enter, m(false, true, false)), b"\x1b\r");
        assert_eq!(e(Key::Tab, m(false, false, true)), b"\x1b[Z");
        assert_eq!(e(Key::F5, m(false, false, false)), b"\x1b[15~");
        assert_eq!(e(Key::Backspace, m(false, false, false)), b"\x7f");
        // Une lettre simple arrive en texte : rien ici, sinon elle doublerait.
        assert!(e(Key::A, m(false, false, false)).is_empty());
    }

    #[test]
    fn claude() {
        assert_eq!(judge("◐ Total Commander", "❯ "), Agent::Working);
        assert_eq!(judge("⠋ Tâche", ""), Agent::Working);
        assert_eq!(judge("✳ Export", "❯ \n? for shortcuts"), Agent::Idle);
        assert_eq!(judge("✳ Export", "do you want to proceed?\n❯ 1. yes\n  2. no\nesc to cancel"), Agent::Blocked);
        assert_eq!(judge("◐ x", "enter to select · esc to cancel"), Agent::Blocked);
    }

    /// Messages relevés sur un vrai Claude (2.1.355).
    #[test]
    fn annonces() {
        let a = |m: &str| announced(m);
        assert_eq!(a("state=working:app=claude-code"), Some((Agent::Working, false, String::new())));
        assert_eq!(a("state=done:app=claude-code"), Some((Agent::Idle, true, String::new())));
        assert_eq!(a("state=idle:app=claude-code"), Some((Agent::Idle, false, String::new())));
        // Tour fini, tâche de fond en cours : il travaille encore.
        assert_eq!(a("state=working:app=claude-code:msg=MSBzaGVsbCBzdGlsbCBydW5uaW5n"), Some((Agent::Working, false, "1 shell still running".into())));
        assert_eq!(a("state=blocked:app=claude-code:kind=permission:msg=YXBwcm92ZQ=="), Some((Agent::Blocked, false, "approve".into())));
        assert_eq!(a("state=clear:id=bho8wjafo"), None);
        assert_eq!(a("?"), None);
    }

    #[test]
    fn messages_coupes() {
        let all = b"abc\x1b]0;titre\x07\x1b]7501;?\x07x\x1b]7501;state=done:app=claude-code\x1b\\fin\x1b";
        let want = vec![b"?".to_vec(), b"state=done:app=claude-code".to_vec()];
        for cut in 0..=all.len() {
            let mut e = Ear::default();
            let mut v = e.listen(&all[..cut]);
            v.extend(e.listen(&all[cut..]));
            assert_eq!(v, want, "coupé à {cut}");
        }
        let mut e = Ear::default();
        let v: Vec<_> = all.iter().flat_map(|c| e.listen(&[*c])).collect();
        assert_eq!(v, want);
    }

    /// Ce que le gardien rend doit redonner le même écran.
    #[test]
    fn reprise() {
        use alacritty_terminal::event::VoidListener;
        let new = || Term::new(Config { scrolling_history: 100, ..Default::default() }, &Size(20, 5), VoidListener);
        let feed = |t: &mut Term<VoidListener>, s: &str| Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new().advance(t, s.as_bytes());
        let see = |t: &Term<VoidListener>| {
            let g = t.grid();
            let f = |x: &alacritty_terminal::term::cell::Cell| (x.c, x.fg, x.bg, x.flags, x.zerowidth().map(|z| z.to_vec()));
            let v: Vec<_> = (-(g.history_size() as i32)..5).map(|l| (0..20).map(|c| f(&g[Line(l)][Column(c)])).collect::<Vec<_>>()).collect();
            (v, g.cursor.point, *t.mode())
        };
        let mut a = new();
        let text = "un\r\n\x1b[1;31mrouge\x1b[0m puis \x1b[48;5;24;38;2;9;8;7mfond\x1b[0m\r\nune ligne bien trop longue pour tenir\r\n日本語 e\u{301}\r\n\r\n\x1b[4mfin\x1b[0m\r\n$ ls";
        feed(&mut a, text);
        feed(&mut a, "\x1b[?2004h\x1b[?1h");
        let mut b = new();
        feed(&mut b, &snapshot(&mut a, "titre"));
        assert_eq!(see(&a), see(&b));
        // Plein écran par-dessus : les deux écrans reviennent.
        feed(&mut a, "\x1b[?1049h\x1b[2J\x1b[2;3Hmicro\x1b[?1003h\x1b[?1006h");
        let (mut b, full) = (new(), see(&a));
        feed(&mut b, &snapshot(&mut a, ""));
        assert_eq!(full, see(&b));
        feed(&mut b, "\x1b[?1049l");
        assert_eq!(see(&a), see(&b));
    }

    #[test]
    fn copier_coller() {
        use rustix::pty::OpenptFlags;
        let pty = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        #[cfg(target_os = "macos")]
        rustix::pty::grantpt(&pty).unwrap();
        rustix::pty::unlockpt(&pty).unwrap();
        #[cfg(not(target_os = "macos"))]
        let user = rustix::pty::ioctl_tiocgptpeer(&pty, OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        #[cfg(target_os = "macos")]
        let user = crate::mac::pty_user(&pty).unwrap();
        let mut t = rustix::termios::tcgetattr(&user).unwrap();
        t.make_raw();
        rustix::termios::tcsetattr(&user, rustix::termios::OptionalActions::Now, &t).unwrap();
        let mut user = File::from(user);
        let mut got = |n: usize| {
            let mut b = vec![0; n];
            user.read_exact(&mut b).unwrap();
            b
        };
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let ctx = Context::default();
        let mut s = Shell::start(&ctx, "essai".into(), File::from(pty), child.id() as i32, (20, 5), 100, &Theme::load(), vec![], None).unwrap();
        let clip = || ctx.output_mut(|o| std::mem::take(&mut o.commands));

        // Ctrl+V : le texte est collé ; une image est laissée au programme.
        s.event(Event::Paste("un\ndeux".into()), false);
        assert_eq!(got(7), b"un\rdeux");
        s.event(Event::PasteImage(Arc::new(egui::ColorImage::filled([1, 1], Color32::RED))), false);
        assert_eq!(got(1), b"\x16");

        // Super+C copie sans rien envoyer ; Ctrl+C interrompt, sélection ou pas.
        {
            let mut t = s.term.lock();
            Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new().advance(&mut *t, b"bonjour");
            let mut sel = Selection::new(SelectionType::Simple, Point::new(Line(0), Column(0)), Side::Left);
            sel.update(Point::new(Line(0), Column(6)), Side::Right);
            t.selection = Some(sel);
        }
        s.copy();
        assert!(matches!(&clip()[..], [egui::OutputCommand::CopyText(t)] if t == "bonjour"));
        s.event(Event::Copy, false);
        assert!(clip().is_empty());
        // Un ^C de trop, envoyé à la copie, décalerait cette lecture.
        s.event(Event::Text("x".into()), false);
        assert_eq!(got(2), b"\x03x");
        drop(s);
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn couleurs() {
        assert_eq!(cube(16), Color32::from_rgb(0, 0, 0));
        assert_eq!(cube(196), Color32::from_rgb(255, 0, 0));
        assert_eq!(cube(255), Color32::from_gray(238));
    }
}
