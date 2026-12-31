//! L'application : navigation, clavier, tâches, et assemblage de l'écran.

use i18n::{tr, trn};
use crate::archive::{is_archive, stem, Archive};
use crate::cmd::{Cmd, MENUS, SPLITS};
use crate::group::Terms;
use crate::config::{Bookmark, Config, Doc, SideState, State, TabState, TermState};
use crate::dialogs::{Dialog, FindUi, Mode, Prompt, PromptKind};
use crate::index::Index;
use crate::listing::{self, Entry, Mask, Sort};
use crate::openers::{self, Opener, Openers};
use crate::ops::undo::{Deed, What};
use crate::ops::{explain, Job, Kind};
use crate::panel::{compare, menu_items, name_of, Act, Landing, Look, Order, Panel, Pull, Source, Tab};
use crate::theme::{self, alpha, mix, Theme};
use crate::util::{duration, expand_tilde, home, human, normalize, tilde};
use crate::viewer::Viewer;
use egui::{pos2, vec2, Align2, Context, Event, FontId, Key, Rect, Sense, Stroke, Ui};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub enum NavKind {
    Go,
    Back,
    Fwd,
    Reload,
}

pub struct Nav {
    pub dir: PathBuf,
    pub want: Option<String>,
    pub kind: NavKind,
}

fn home_trash() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("Trash")
}

/// Préparé dans des fils à part pendant l'ouverture de la fenêtre.
pub struct Prep {
    st: State,
    map: std::thread::JoinHandle<crate::index::Table>,
    rest: std::thread::JoinHandle<(Config, Doc, Option<String>, Theme, egui::FontDefinitions, Openers)>,
}

impl Prep {
    pub fn start(st: State) -> Prep {
        let scale = st.scale;
        Prep {
            st,
            map: std::thread::spawn(|| crate::index::cached(&crate::config::cache_dir().join("tailles.bin"))),
            rest: std::thread::spawn(move || {
                let _ = rayon::ThreadPoolBuilder::new().num_threads(crate::util::cores().clamp(2, 8)).build_global();
                let th = Theme::load();
                let (cfg, doc, warn, fonts, openers) = std::thread::scope(|s| {
                    s.spawn(|| crate::icons::prepare(scale, &th));
                    let (cfg, doc, warn) = Config::load();
                    let fonts = theme::fonts(&cfg);
                    (cfg, doc, warn, fonts, Openers::load())
                });
                (cfg, doc, warn, th, fonts, openers)
            }),
        }
    }
}

pub struct Loaded {
    entries: Arc<Vec<Entry>>,
    order: Order,
    view: Vec<u32>,
    cjk: bool,
    space: Option<(u64, u64)>,
    remote: bool,
    admin: bool,
    took: Duration,
}

#[derive(Clone, Copy)]
pub enum Then {
    View,
    Open,
    Edit,
    EditTerm,
    Browse,
}

/// Fichier d'archive ouvert dans un programme : s'il change, on propose de le
/// réintégrer.
pub struct Tracked {
    pub archive: PathBuf,
    /// `None` : `archive` est le fichier protégé lui-même.
    pub member: Option<String>,
    pub file: PathBuf,
    pub seen: Option<std::time::SystemTime>,
    /// Ce qu'en garde le disque (voir `opened`).
    pub note: Option<PathBuf>,
}

pub fn changed_at(p: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

pub enum Msg {
    /// Ordre d'un gros dossier, calculé à côté.
    Sorted { slot: usize, of: Arc<Vec<Entry>>, order: Order, view: Vec<u32> },
    Listing { slot: usize, req: u64, nav: Nav, res: std::io::Result<Loaded> },
    Archive { slot: usize, dir: PathBuf, res: Result<Archive, String> },
    Extracted { slot: usize, tmp: PathBuf, file: PathBuf, then: Then, origin: Option<(PathBuf, String)>, outer: Box<Archive> },
    /// Fichier d'archive prêt pour l'aperçu, ou `None` ; et son annulation.
    Peeked(Option<(PathBuf, PathBuf)>, Arc<AtomicBool>),
    Changed([bool; 2]),
    Theme,
    /// Polices qui ont les caractères manquants.
    Fonts(Vec<(PathBuf, u32)>),
    /// settings.json a changé sur le disque.
    Settings,
    Toast(String, bool),
    Go(usize, PathBuf),
    Places(Vec<crate::places::Place>),
    /// Images tournées, et ce qui a échoué.
    Rotated(Vec<PathBuf>, Vec<String>),
    /// Réponse des droits administrateur, et ce qu'on voulait en faire.
    Admin(crate::admin_ui::Want, Result<(), String>),
    Did(crate::admin_ui::Did),
    /// Chemin choisi dans la boîte du système ; `None` : abandon.
    Picked(crate::pick::Target, Option<PathBuf>),
    /// Le système n'a pas de boîte de choix : ouvrir la nôtre.
    PickHere(crate::pick::Target, crate::pick::What, PathBuf),
    /// Partage réseau ouvert, ou non.
    Net(Box<crate::net_ui::Opened>),
    Paste { src: Option<Vec<PathBuf>>, slot: usize, dir: PathBuf, clobber: bool },
    /// Archive rangée dans une autre, sommaire lu.
    Nested { slot: usize, dir: PathBuf, outer: Box<Archive>, res: Result<Archive, String> },
}

#[derive(Clone, Copy, PartialEq)]
pub enum Chord {
    Copy,
    Sort,
    Go,
    Book,
    BookDel,
    Sync,
}

#[derive(Clone)]
pub enum Do {
    Cmd(Cmd),
    Sort(Sort, bool),
    Go(PathBuf),
    Forget(usize),
    /// Panneau, onglet.
    Tab(usize, usize),
    /// Et rang dans le groupe.
    Term(usize, usize, usize),
    Chord(Chord),
    Sync(&'static str),
}

/// Panneau, numéro de lecture, et « plus personne n'attend ».
type Waiting = (usize, u64, Arc<std::sync::atomic::AtomicBool>);

/// Repère les images redessinées pour rien, et qui les a demandées.
#[derive(Default)]
pub struct Waste {
    last: u64,
    frames: u32,
    same: u32,
    who: std::collections::BTreeMap<String, u32>,
}

impl Waste {
    fn see(&mut self, ctx: &Context) {
        use std::fmt::Write;
        struct Sum(rustc_hash::FxHasher);
        impl Write for Sum {
            fn write_str(&mut self, s: &str) -> std::fmt::Result {
                std::hash::Hasher::write(&mut self.0, s.as_bytes());
                Ok(())
            }
        }
        let ids: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
        let mut h = Sum(Default::default());
        ctx.graphics(|g| {
            for l in ids.iter().filter_map(|i| g.get(*i)) {
                for s in l.all_entries() {
                    let _ = write!(h, "{:?}", s);
                }
            }
        });
        let h = std::hash::Hasher::finish(&h.0);
        self.frames += 1;
        if h == self.last {
            self.same += 1;
            for c in ctx.repaint_causes() {
                *self.who.entry(format!("{}:{} {}", c.file, c.line, c.reason)).or_default() += 1;
            }
        }
        self.last = h;
    }
}

/// Onglet sous le bouton de la souris ; `live` dès qu'elle a vraiment bougé.
struct TabDrag {
    from: usize,
    i: usize,
    /// Nombre d'onglets au départ : s'il change, on abandonne.
    n: usize,
    grab: f32,
    w: f32,
    text: f32,
    start: egui::Pos2,
    live: bool,
    /// Bord gauche à l'écran, et son retard sur la place voulue.
    x: f32,
    lag: f32,
    /// Panneau visé et souris sur la rangée, à l'image précédente.
    last: (usize, bool),
    /// De 0, dans la rangée des onglets, à 1, dans celle des terminaux.
    sink: f32,
    /// Un terminal du groupe affiché, et non l'onglet : son rang, et leur nombre.
    sub: Option<(usize, usize)>,
}

struct Press {
    n: char,
    /// Touche physique : son nom change si Maj est relâchée avant elle.
    key: Option<Key>,
    start: Instant,
    saved: bool,
}

/// Aperçu d'un fichier rangé dans une archive.
struct Peek {
    file: PathBuf,
    member: String,
    since: Instant,
    /// Lève-le pour arrêter l'extraction.
    stop: Arc<AtomicBool>,
    state: Peeked,
}

#[derive(PartialEq)]
enum Peeked {
    Waiting,
    Running,
    Ready,
    Failed,
}

impl Drop for Peek {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// Au-delà, l'aperçu n'extrait pas de lui-même.
const PEEK_MAX: u64 = 200 << 20;

/// Extrait un seul fichier dans un dossier temporaire neuf : (dossier, fichier).
/// `keep` : gardé sur le disque, car on pourra le modifier ; sinon en mémoire.
fn pull(file: &Path, member: &str, keep: bool, stop: &AtomicBool) -> Option<(PathBuf, PathBuf)> {
    use std::os::unix::fs::DirBuilderExt;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let base = if keep { crate::opened::dir() } else { std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir) };
    // L'heure : un numéro de processus peut resservir à côté d'un fichier gardé.
    let now = std::time::SystemTime::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_millis());
    let tmp = base.join(format!("archcommander-{}-{}-{now}", std::process::id(), N.fetch_add(1, Relaxed)));
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&tmp);
    let run = || {
        let null = std::process::Stdio::null;
        let mut c = crate::archive::extraction(file, &[member.to_string()], &tmp).ok()?.stdin(null()).stdout(null()).stderr(null()).spawn().ok()?;
        loop {
            if let Some(s) = c.try_wait().ok()? {
                return s.success().then_some(());
            }
            if stop.load(Relaxed) {
                let _ = c.kill();
                let _ = c.wait();
                return None;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let f = tmp.join(member);
    if run().is_some() && f.exists() {
        return Some((tmp, f));
    }
    let _ = std::fs::remove_dir_all(&tmp);
    None
}

pub struct App {
    pub ctx: Context,
    pub cfg: Config,
    /// settings.json tel quel, à écrire quand l'heure est venue, et sa dernière date vue.
    pub doc: Doc,
    pub doc_at: Option<Instant>,
    pub doc_seen: Option<std::time::SystemTime>,
    pub st: State,
    pub th: Theme,
    pub ix: Arc<Index>,
    pub openers: Openers,
    pub tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub panels: [Panel; 2],
    pub focus: usize,
    req: [u64; 2],
    /// Dernière lecture reçue.
    got: [u64; 2],
    reload_at: [Option<Instant>; 2],
    load_cost: [Duration; 2],
    loaded_at: [Instant; 2],
    watcher: Option<Watcher>,
    keys: Vec<Event>,
    pub dialog: Option<Dialog>,
    pub find: FindUi,
    /// Choix d'un chemin pour un champ, et si une boîte est ouverte.
    pub picker: Option<(crate::pick::Target, Box<crate::pick::Picker>)>,
    pub picking: bool,
    pub viewer: Option<Viewer>,
    diff: Option<Box<crate::diff::Diff>>,
    quick: bool,
    quick_view: Option<Viewer>,
    /// Suite de l'aperçu ou de la visionneuse.
    pub reel: crate::viewer::Reel,
    rings: crate::rings::Rings,
    /// Carte du disque, en pleine fenêtre.
    map: Option<Box<crate::map::Map>>,
    hover: crate::hover::Hover,
    /// Dernier coup d'œil aux disques, quand « Ordinateur » est affiché.
    pub places_at: Instant,
    peek: Option<Peek>,
    pub chord: Option<Chord>,
    /// Favoris : ligne en surbrillance, et ouverts dans cette image même.
    fav: (Option<usize>, bool),
    pub toast: Option<(String, Instant, bool)>,
    pub jobs: Vec<Arc<Job>>,
    pub clip: Option<(Vec<PathBuf>, bool)>,
    /// Éléments coupés, par dossier : consulté à chaque ligne dessinée.
    cut: rustc_hash::FxHashMap<PathBuf, rustc_hash::FxHashSet<std::ffi::OsString>>,
    /// Mot de passe en cours de saisie, effacé dès qu'il est remis.
    secret: String,
    pub tracked: Vec<Tracked>,
    /// Réintégrations en cours : la tâche, la note, et la version réintégrée.
    putting: Vec<(Arc<Job>, PathBuf, Option<std::time::SystemTime>)>,
    last_track: Instant,
    /// Ce que Ctrl+Z peut défaire, le plus récent à la fin.
    pub deeds: Vec<Deed>,
    /// Renommage protégé en cours d'annulation.
    undoing: Option<Vec<(PathBuf, PathBuf)>>,
    press: Option<Press>,
    wheel: crate::wheel::Wheel,
    active: Option<bool>,
    last_key: Option<Key>,
    last_seek: String,
    drag: Option<(usize, Vec<PathBuf>)>,
    tab_drag: Option<TabDrag>,
    fonts: egui::FontDefinitions,
    /// Polices de secours trouvées par fontconfig, et caractères déjà cherchés.
    spare: Vec<(PathBuf, u32)>,
    sought: rustc_hash::FxHashSet<char>,
    cjk: bool,
    title: String,
    quitting: bool,
    pub watch: bool,
    /// Images, dont trop lentes, et la pire (ms).
    seen: (u32, u32, f32),
    /// Élément qui recevait la frappe à l'image précédente (mode mesure).
    typing: Option<egui::Id>,
    /// Mode `--inutiles` : images identiques à la précédente, par demandeur.
    pub waste: Option<Waste>,
    /// Dossier demandé, pas encore affiché.
    going: [Option<PathBuf>; 2],
    save_at: Option<Instant>,
    saver: Option<std::thread::JoinHandle<()>>,
    pub started: Instant,
    /// Mode mesure : affiche le temps de démarrage puis quitte.
    probe: bool,
    frames: u32,
    /// Dernière transparence demandée au bureau.
    clear: Option<bool>,
    /// Plus grande image acceptée par la carte graphique.
    side: usize,
    /// Dernier Échap resté sans effet : un second, aussitôt, quitte.
    esc: Option<Instant>,
    /// La touche vient d'être enfoncée ; faux quand elle se répète.
    fresh: bool,
    /// Sous-menu ouvert dans le menu principal.
    menu_sub: Option<usize>,
    /// On range les barres d'outils.
    pub edit: Option<crate::toolbar::Edit>,
    logo: Option<egui::TextureHandle>,
}

fn wake(ctx: &Context) -> impl Fn() + Send + Sync + 'static {
    let c = ctx.clone();
    move || c.request_repaint()
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, prep: Prep, args: Vec<PathBuf>, started: Instant, probe: bool) -> Self {
        let ctx = cc.egui_ctx.clone();
        let (cfg, doc, warn, th, fonts, openers) = prep.rest.join().unwrap();
        let mut st = prep.st;
        st.scale = cc.egui_ctx.native_pixels_per_point().unwrap_or(st.scale);
        ctx.set_fonts(fonts.clone());
        crate::emoji::install(&ctx);
        th.apply(&ctx, cfg.taille_police);
        let _ = std::fs::create_dir_all(crate::config::cache_dir());
        let ix = Index::start(prep.map.join().unwrap_or_default(), crate::config::cache_dir().join("tailles.bin"), home(), {
            // Les tailles arrivent en rafale : au plus une image toutes les 60 ms.
            let c = ctx.clone();
            move || c.request_repaint_after(Duration::from_millis(60))
        });
        let (tx, rx) = channel();
        let side = |i: usize| {
            let s = st.sides.get(i).cloned().unwrap_or_default();
            let mut tabs: Vec<Tab> = s
                .tabs
                .into_iter()
                .map(|t| {
                    let mut tab = Tab::new(t.dir, t.sort, t.rev);
                    // Terminal laissé en marche : le reprendre où il en est. Après
                    // un redémarrage du PC, un shell neuf dans le même dossier.
                    if let Some(shown) = t.term.filter(|_| !probe) {
                        let n = cfg.historique_terminal;
                        let all = if t.terms.is_empty() { vec![TermState { id: shown.clone(), dir: tab.dir.clone(), name: t.name }] } else { t.terms };
                        let (mut list, mut on) = (vec![], 0);
                        for x in all {
                            let s = crate::term::Shell::resume(&ctx, &x.id, n, &th).or_else(|taken| {
                                // Deuxième fenêtre : le terminal reste à la première.
                                if taken { Err(()) } else { crate::term::Shell::open(&ctx, &x.dir, n, &th).map_err(|_| ()) }
                            });
                            if let Ok(mut s) = s {
                                if x.id == shown {
                                    on = list.len();
                                }
                                s.name = x.name;
                                list.push(s);
                            }
                        }
                        if let Some(g) = Terms::of(list, on, t.group) {
                            tab.dir = g.shown().dir.clone();
                            tab.src = Source::Term(Box::new(g));
                        }
                    }
                    tab
                })
                .collect();
            if tabs.is_empty() {
                tabs.push(Tab::new(home(), Sort::Name, false));
            }
            Panel {
                tab_to: 0.0,
                tab_seen: (usize::MAX, 0, 0),
                tab_next: 0.0,
                cover: 0.0,
                tools: None,
                last_press: None,
                opened: false,
                active: s.active.min(tabs.len() - 1),
                tab_x: egui::Rangef::NOTHING,
                light: Default::default(),
                wave: None,
                glide: None,
                landing: None,
                joint: None,
                joint_at: 0,
                onto: None,
                tab_view: egui::Rangef::new(0.0, 0.0),
                tab_off: 0.0,
                tabs,
                rename: None,
                multi: None,
                path_edit: None,
                rows: 20,
                list_rect: Rect::NOTHING,
                anchor: 0,
            }
        };
        let mut panels = [side(0), side(1)];
        // Terminaux en marche qu'aucun onglet ne connaît : ne pas les perdre.
        if !probe {
            for id in crate::keeper::orphans() {
                if let Ok(s) = crate::term::Shell::resume(&ctx, &id, cfg.historique_terminal, &th) {
                    let mut t = Tab::new(s.cwd().unwrap_or_else(home), Sort::Name, false);
                    t.src = Source::Term(Box::new(Terms::one(s)));
                    panels[st.focus.min(1)].tabs.push(t);
                }
            }
        }
        let t0 = Instant::now();
        let mut a = App {
            focus: st.focus.min(1),
            watcher: Watcher::start(tx.clone(), ctx.clone()),
            openers,
            cfg,
            doc,
            doc_at: None,
            doc_seen: None,
            st,
            th,
            ix,
            tx,
            rx,
            panels,
            req: [0; 2],
            got: [0; 2],
            reload_at: [None; 2],
            load_cost: [Duration::ZERO; 2],
            loaded_at: [t0; 2],
            keys: vec![],
            dialog: None,
            picker: None,
            picking: false,
            find: FindUi::default(),
            viewer: None,
            diff: None,
            quick: false,
            quick_view: None,
            reel: Default::default(),
            rings: Default::default(),
            map: None,
            hover: Default::default(),
            places_at: t0,
            peek: None,
            chord: None,
            fav: (None, false),
            toast: warn.map(|w| (w, t0, true)),
            jobs: vec![],
            clip: None,
            cut: Default::default(),
            secret: String::new(),
            tracked: if probe { vec![] } else { crate::opened::resume(&crate::opened::dir()) },
            putting: vec![],
            last_track: t0,
            deeds: vec![],
            undoing: None,
            press: None,
            wheel: Default::default(),
            active: None,
            last_key: None,
            last_seek: String::new(),
            drag: None,
            tab_drag: None,
            fonts,
            spare: vec![],
            sought: Default::default(),
            cjk: false,
            title: String::new(),
            quitting: false,
            watch: false,
            seen: (0, 0, 0.0),
            typing: None,
            waste: None,
            going: [None, None],
            save_at: None,
            saver: None,
            started,
            probe,
            frames: 0,
            clear: None,
            side: PLANK,
            esc: None,
            fresh: false,
            menu_sub: None,
            edit: None,
            logo: None,
            ctx,
        };
        // Chemins en argument : premier à gauche, second à droite.
        for (i, p) in args.into_iter().take(2).enumerate() {
            let p = normalize(&std::path::absolute(&p).unwrap_or(p));
            let (d, w) = if p.is_dir() { (p, None) } else { (p.parent().unwrap_or(Path::new("/")).into(), p.file_name().map(|n| n.to_string_lossy().into_owned())) };
            if a.panels[i].tab().term().is_some() {
                let p = &mut a.panels[i];
                p.active += 1;
                p.tabs.insert(p.active, Tab::new(d.clone(), Sort::Name, false));
            }
            a.panels[i].tab_mut().dir = d;
            if let Some(w) = w {
                let t = a.panels[i].tab_mut();
                t.mem.insert(t.dir.clone(), w);
            }
            a.focus = 0;
        }
        a.reload_both();
        a
    }

    // ------------------------------------------------------------ accès
    pub fn tab(&self) -> &Tab {
        self.panels[self.focus].tab()
    }
    pub fn tab_mut(&mut self) -> &mut Tab {
        self.panels[self.focus].tab_mut()
    }
    pub fn other(&self) -> &Tab {
        self.panels[1 - self.focus].tab()
    }
    pub fn say(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now(), false));
    }
    pub fn warn(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now(), true));
    }
    fn check(&mut self, r: Result<(), String>) {
        if let Err(e) = r {
            self.warn(e);
        }
    }

    // ------------------------------------------------------- navigation
    pub fn load(&mut self, slot: usize, nav: Nav) {
        // « Ordinateur » ou ses serveurs SSH, mis en favori.
        match crate::places::view_of(&nav.dir) {
            Some(true) => return self.servers(slot),
            Some(false) => return self.computer(slot),
            None => {}
        }
        // Un terminal ne devient pas un dossier : un onglet s'ouvre à côté.
        if nav.kind != NavKind::Reload && self.panels[slot].tab().term().is_some() {
            return self.new_tab_at(slot, nav.dir, nav.want);
        }
        // Partage pas encore ouvert (favori, retour, adresse tapée) : se connecter d'abord.
        if nav.kind != NavKind::Reload
            && let Some((s, rest)) = crate::net::split(&nav.dir)
            && s.mounted().is_none()
        {
            return self.join(slot, s, rest, None, false);
        }
        let l = self.ask(slot, nav, false);
        self.await_listings([l, None]);
    }

    /// Les deux lectures vont de front : une seule attente.
    pub fn reload_both(&mut self) {
        let l = [0, 1].map(|s| {
            let dir = self.panels[s].tab().dir.clone();
            self.ask(s, Nav { dir, want: None, kind: NavKind::Reload }, false)
        });
        self.await_listings(l);
    }

    /// Lance une lecture. `quiet` : personne ne l'attend, elle s'affichera
    /// quand elle sera prête, sans retenir l'image en cours.
    fn ask(&mut self, slot: usize, nav: Nav, quiet: bool) -> Option<Waiting> {
        self.req[slot] += 1;
        self.reload_at[slot] = None;
        let req = self.req[slot];
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let list = match &self.panels[slot].tab().src {
            Source::Term(_) => return None,
            Source::Places(_) if nav.kind == NavKind::Reload => {
                self.reload_places();
                return None;
            }
            Source::List(_, l) if nav.kind == NavKind::Reload => Some(l.clone()),
            Source::Archive(a) if nav.kind == NavKind::Reload => {
                // Modifiée (par nous ou par un autre) : relire le sommaire.
                if a.stale() && a.file.exists() {
                    let (f, dir, tx, ctx) = (a.file.clone(), nav.dir, self.tx.clone(), self.ctx.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(Msg::Archive { slot, dir, res: Archive::open(&f) });
                        ctx.request_repaint();
                    });
                }
                return None;
            }
            _ => None,
        };
        let t = self.panels[slot].tab();
        let mut order = t.order(self.st.hidden);
        if nav.kind != NavKind::Reload {
            order.filter = String::new();
            self.going[slot] = Some(nav.dir.clone());
        }
        let ix = self.ix.clone();
        // Personne n'attend plus ? Alors il faudra une image pour l'afficher.
        let late = Arc::new(std::sync::atomic::AtomicBool::new(quiet));
        let l2 = late.clone();
        std::thread::spawn(move || {
            use std::sync::atomic::Ordering::SeqCst;
            let t = Instant::now();
            let res = match &list {
                Some(l) => Ok(listing::read_list(&nav.dir, l)),
                None => listing::read(&nav.dir),
            };
            // Illisible : par les droits administrateur, s'ils sont déjà donnés.
            let (res, admin) = match (res, crate::admin::live()) {
                (Err(e), Some(s)) if e.kind() == std::io::ErrorKind::PermissionDenied => match s.list(&nav.dir) {
                    Ok((v, space)) => (Ok(v), Some(space)),
                    Err(e) => (Err(e), None),
                },
                (r, _) => (r, None),
            };
            let res = res.map(|entries| Loaded {
                view: order.view(&entries, &ix),
                order,
                cjk: entries.iter().any(|e| !e.name.is_ascii() && theme::needs_cjk(&e.name)),
                entries: Arc::new(entries),
                admin: admin.is_some(),
                space: admin.flatten().or_else(|| rustix::fs::statvfs(&nav.dir).ok().filter(|s| s.f_blocks > 0).map(|s| (s.f_bavail * s.f_frsize, s.f_blocks * s.f_frsize))),
                // Ses sous-dossiers ne se mesurent pas d'ici non plus.
                remote: admin.is_some() || crate::index::is_remote(&nav.dir),
                took: t.elapsed(),
            });
            let _ = tx.send(Msg::Listing { slot, req, nav, res });
            if l2.load(SeqCst) {
                ctx.request_repaint();
            }
        });
        (!quiet).then_some((slot, req, late))
    }

    /// La lecture en cours n'intéresse plus personne.
    pub fn drop_listing(&mut self, slot: usize) {
        self.req[slot] += 1;
        (self.reload_at[slot], self.going[slot]) = (None, None);
    }

    fn await_listings(&mut self, l: [Option<Waiting>; 2]) {
        // Un dossier ordinaire se lit en 1 ms : on l'affiche dès cette image
        // (la manquer coûterait 8 ms de toute façon).
        // Au-delà, on rend la main et il s'affichera quand il sera prêt.
        let wait = if self.frames == 0 { 30 } else { 5 };
        let end = Instant::now() + Duration::from_millis(wait);
        while l.iter().flatten().any(|(s, r, _)| self.req[*s] == *r && self.got[*s] != *r) {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                l.iter().flatten().for_each(|x| x.2.store(true, std::sync::atomic::Ordering::SeqCst));
            }
            // Le dernier essai vient après `late` : aucun résultat n'est oublié.
            match self.rx.recv_timeout(left) {
                Ok(m) => {
                    if let Msg::Listing { slot, req, .. } = &m {
                        self.got[*slot] = *req;
                    }
                    self.on_msg(m);
                }
                Err(_) if left.is_zero() => break,
                Err(_) => {}
            }
        }
    }

    /// Trie les gros dossiers hors du fil d'affichage, un calcul à la fois.
    fn sort_big(&mut self) {
        for slot in 0..2 {
            let hidden = self.st.hidden;
            let t = self.panels[slot].tab_mut();
            if !t.stale || t.sorting {
                continue;
            }
            (t.stale, t.sorting) = (false, true);
            let (of, order) = (t.entries.clone(), t.order(hidden));
            let (ix, tx, ctx) = (self.ix.clone(), self.tx.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let view = order.view(&of, &ix);
                let _ = tx.send(Msg::Sorted { slot, of, order, view });
                ctx.request_repaint();
            });
        }
    }

    pub fn go(&mut self, slot: usize, dir: PathBuf, want: Option<String>) {
        self.load(slot, Nav { dir, want, kind: NavKind::Go });
    }
    pub fn cd(&mut self, dir: PathBuf) {
        self.go(self.focus, dir, None);
    }
    pub fn reveal(&mut self, p: &Path) {
        if let (Some(d), Some(n)) = (p.parent(), p.file_name()) {
            self.go(self.focus, d.into(), Some(n.to_string_lossy().into_owned()));
        }
    }
    pub fn reload(&mut self, slot: usize) {
        let dir = self.panels[slot].tab().dir.clone();
        self.load(slot, Nav { dir, want: None, kind: NavKind::Reload });
    }

    fn on_listing(&mut self, slot: usize, nav: Nav, res: std::io::Result<Loaded>) {
        let hidden = self.st.hidden;
        if nav.kind != NavKind::Reload {
            self.going[slot] = None;
        }
        let l = match res {
            Ok(l) => l,
            Err(e) => {
                // Au lancement, un onglet resté là ne réclame rien de lui-même.
                let ours = nav.kind != NavKind::Reload || self.panels[slot].tab().admin;
                if e.kind() == std::io::ErrorKind::PermissionDenied && ours && crate::net::split(&nav.dir).is_none() && crate::admin::live().is_none() {
                    return self.admin(crate::admin_ui::Want::Nav(slot, nav));
                }
                if let Some((s, rest)) = crate::net::split(&nav.dir) {
                    // Serveur muet : ne rien lui demander d'ici, la fenêtre se figerait.
                    if nav.kind == NavKind::Reload && s.mounted().is_none() {
                        return self.join(slot, s, rest, None, false);
                    }
                    if nav.kind == NavKind::Reload && e.kind() == std::io::ErrorKind::NotFound && !rest.as_os_str().is_empty() {
                        self.go(slot, nav.dir.parent().unwrap_or(&nav.dir).into(), None);
                    }
                } else if nav.kind == NavKind::Reload {
                    // Le dossier a disparu : remonter au premier ancêtre lisible.
                    let up = nav.dir.ancestors().skip(1).find(|a| std::fs::read_dir(a).is_ok());
                    if let Some(up) = up {
                        self.go(slot, up.into(), None);
                    }
                }
                self.warn(tr!("{}: {}", tilde(&nav.dir), explain(&e)));
                return;
            }
        };
        if l.cjk {
            self.load_cjk();
        }
        self.load_cost[slot] = l.took;
        self.loaded_at[slot] = Instant::now();
        let ix = self.ix.clone();
        let rh = self.cfg.hauteur_ligne;
        let p = &mut self.panels[slot];
        let rows = p.rows;
        let t = p.tab_mut();
        let first = !t.loaded;
        let keep = t.current().map(|e| e.name.clone());
        let same = nav.kind == NavKind::Reload;
        if !same {
            p.rename = None;
            p.multi = None;
            p.path_edit = None;
            let t = p.tab_mut();
            t.tops.insert(t.dir.clone(), t.top);
            if let Some(k) = keep.clone() {
                t.mem.insert(t.dir.clone(), k);
            }
            let old = std::mem::replace(&mut t.dir, nav.dir);
            let moved = old != t.dir;
            match nav.kind {
                NavKind::Go if moved => {
                    t.back.push(old);
                    t.fwd.clear();
                }
                NavKind::Back => {
                    t.back.pop();
                    t.fwd.push(old);
                }
                NavKind::Fwd => {
                    t.fwd.pop();
                    t.back.push(old);
                }
                _ => {}
            }
            t.src = Source::Dir;
            t.marks.clear();
            t.filter.clear();
        }
        let t = p.tab_mut();
        let old = t.replace(l.entries);
        if old.len() > 5000 {
            // Libérer 100 000 noms coûte aussi : pas ici.
            std::thread::spawn(move || drop(old));
        }
        (t.space, t.remote, t.admin, t.loaded) = (l.space, l.remote, l.admin, true);
        (t.stale, t.sorting) = (false, false);
        let fits = t.order(hidden) == l.order;
        t.view = l.view;
        t.cur = if same && !first { t.cur.min(t.view.len().saturating_sub(1)) } else { t.home() };
        let want = match nav.want {
            Some(w) => Some(w),
            None if same && !first => keep,
            None => t.mem.get(&t.dir).cloned(),
        };
        if let Some(w) = want {
            t.focus_name(&w);
        }
        // Déjà trié à côté ; les totaux suivent dans `sync_sizes`.
        if !fits {
            t.rearrange(hidden, &ix);
        }
        if same && !first {
            t.reveal = false;
        } else {
            // Retrouver la vue telle qu'on l'avait laissée, sinon centrer.
            t.top = t.tops.get(&t.dir).copied().unwrap_or(((t.cur + 1).saturating_sub(rows / 2)) as f32 * rh);
            t.reveal = true;
        }
        t.ver = 0;
        self.attach(slot);
    }

    fn load_cjk(&mut self) {
        if !std::mem::replace(&mut self.cjk, true) && theme::add_cjk(&mut self.fonts) {
            self.ctx.set_fonts(self.fonts.clone());
        }
    }

    /// Les polices choisies ont changé.
    pub fn refont(&mut self) {
        self.fonts = theme::fonts(&self.cfg);
        if self.cjk {
            theme::add_cjk(&mut self.fonts);
        }
        for (f, i) in &self.spare {
            theme::add_spare(&mut self.fonts, f, *i);
        }
        self.ctx.set_fonts(self.fonts.clone());
        for t in self.panels.iter_mut().flat_map(|p| &mut p.tabs) {
            if let Some(g) = t.terms_mut() {
                g.shells_mut().iter_mut().for_each(|s| s.refont());
            }
        }
    }

    /// Branche surveillance et calcul des tailles sur le dossier affiché.
    pub fn attach(&mut self, slot: usize) {
        let dirs = [0, 1].map(|i| self.panels[i].tab().dir.clone());
        if let Some(w) = &mut self.watcher {
            w.set(&dirs);
        }
        let t = self.panels[slot].tab();
        let kids = if t.remote || matches!(t.src, Source::Archive(_)) {
            vec![]
        } else {
            t.shown().chain(t.entries.iter().filter(|e| e.hidden())).filter(|e| e.sizable()).map(|e| t.path_of(e)).collect()
        };
        self.ix.show(slot, &t.dir, kids);
    }

    /// Répercute les nouvelles tailles sur les panneaux.
    fn sync_sizes(&mut self) {
        let ver = self.ix.version.load(Relaxed);
        for slot in 0..2 {
            let ix = self.ix.clone();
            let hidden = self.st.hidden;
            let t = self.panels[slot].tab_mut();
            if t.ver == ver || !t.loaded {
                continue;
            }
            // Gros dossiers : regrouper les mises à jour.
            let gap = Duration::from_micros(100 + t.entries.len() as u64 * 20).min(Duration::from_millis(400));
            if t.ver != 0 && t.last_calc.elapsed() < gap {
                self.ctx.request_repaint_after(gap.saturating_sub(t.last_calc.elapsed()));
                continue;
            }
            let fresh = t.ver == 0;
            t.ver = ver;
            if !fresh && matches!(t.sort, Sort::Size | Sort::Count) && t.entries.iter().any(|e| e.sizable()) {
                t.rearrange(hidden, &ix);
            } else {
                t.recalc(&ix);
            }
            if t.is_dir() && !t.remote {
                let (own, n, subs) = t.direct();
                ix.settle_later(&t.dir, own, n, subs);
            }
        }
    }

    fn on_msg(&mut self, m: Msg) {
        match m {
            Msg::Sorted { slot, of, order, view } => {
                let (ix, hidden) = (self.ix.clone(), self.st.hidden);
                // L'onglet a pu changer de rang entre-temps.
                // Ou de panneau : le sien d'abord, puis l'autre.
                let (a, b) = self.panels.split_at_mut(1);
                let (own, other) = if slot == 0 { (&mut a[0], &mut b[0]) } else { (&mut b[0], &mut a[0]) };
                for t in own.tabs.iter_mut().chain(&mut other.tabs) {
                    if t.sorting && Arc::ptr_eq(&t.entries, &of) {
                        t.sorting = false;
                        if t.order(hidden) == order {
                            t.set_view(view, &ix);
                            t.reveal |= !matches!(t.sort, Sort::Size | Sort::Count);
                        } else {
                            t.stale = true;
                        }
                        break;
                    }
                }
            }
            Msg::Listing { slot, req, nav, res } => {
                if req == self.req[slot] {
                    self.on_listing(slot, nav, res);
                }
            }
            Msg::Archive { slot, dir, res } => match res {
                Ok(a) if self.panels[slot].tab().dir == dir && self.panels[slot].tab().term().is_none() => {
                    let t = self.panels[slot].tab_mut();
                    let mut a = a;
                    if let Source::Archive(old) = &t.src {
                        if old.file == a.file {
                            // Relecture : rester au même endroit, s'il existe encore.
                            let mut i = old.inner.clone();
                            while !i.is_empty() && !a.is_dir(&i) {
                                i = i.rsplit_once('/').map_or(String::new(), |x| x.0.into());
                            }
                            (a.inner, a.outer, a.label) = (i, old.outer.clone(), old.label.clone());
                            let (keep, row) = (t.current().map(|e| e.name.clone()), t.cur);
                            t.src = Source::Archive(a);
                            self.show_archive(slot, None);
                            let t = self.panels[slot].tab_mut();
                            if !keep.is_some_and(|k| t.focus_name(&k)) {
                                t.move_to(row as isize);
                            }
                            return;
                        }
                    }
                    t.mem.insert(dir, a.label.clone());
                    t.src = Source::Archive(a);
                    self.show_archive(slot, None);
                }
                Ok(_) => {}
                Err(e) => self.warn(e),
            },
            Msg::Peeked(got, of) => {
                let mine = self.peek.as_mut().filter(|p| Arc::ptr_eq(&p.stop, &of));
                match (mine, got) {
                    (Some(p), Some((tmp, file))) => {
                        p.state = Peeked::Ready;
                        // Un lien sorti de l'archive pourrait mener n'importe où.
                        if file.symlink_metadata().is_ok_and(|m| m.is_file()) {
                            let mut v = Viewer::open(&file, "", &self.ctx);
                            v.temp = Some(tmp);
                            self.reel.bring(v);
                        } else {
                            p.state = Peeked::Failed;
                            let _ = std::fs::remove_dir_all(&tmp);
                        }
                    }
                    (Some(p), None) => p.state = Peeked::Failed,
                    (None, Some((tmp, _))) => drop(std::fs::remove_dir_all(&tmp)),
                    (None, None) => {}
                }
            }
            Msg::Extracted { slot, tmp, file, then, origin, outer } => match then {
                Then::Browse => {
                    let (tx, ctx, dir) = (self.tx.clone(), self.ctx.clone(), self.panels[slot].tab().dir.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(Msg::Nested { slot, dir, outer, res: Archive::open(&file) });
                        ctx.request_repaint();
                    });
                }
                Then::View => {
                    let mut v = Viewer::open(&file, "", &self.ctx);
                    v.temp = Some(tmp);
                    self.reel.halt();
                    self.viewer = Some(v);
                }
                Then::Open | Then::Edit | Then::EditTerm => {
                    if let Some((archive, member)) = origin {
                        self.tracked.push(crate::opened::track(&crate::opened::dir(), archive, Some(member), file.clone(), tmp));
                    }
                    self.launch_as(then, file);
                }
            },
            Msg::Nested { slot, dir, outer, res } => {
                // On a pu quitter l'archive entre-temps.
                if self.panels[slot].tab().dir != dir || !matches!(self.panels[slot].tab().src, Source::Archive(_)) {
                    return;
                }
                match res {
                    Ok(mut a) => {
                        a.outer = Some(outer);
                        self.panels[slot].tab_mut().src = Source::Archive(a);
                        self.show_archive(slot, None);
                    }
                    Err(e) => self.warn(e),
                }
            }
            Msg::Paste { src, slot, dir, clobber } => {
                if self.focus != slot || self.tab().dir != dir {
                    self.warn(tr!("Paste abandoned: the folder changed in the meantime"));
                } else {
                    let ours = self.clip.clone();
                    let (src, mv) = openers::to_paste(src, ours.clone());
                    // Autre chose a été copié depuis : notre sélection n'a plus cours.
                    if ours.is_some_and(|o| o.0 != src) {
                        self.clip = None;
                        self.cut.clear();
                    }
                    self.paste_files(src, mv, clobber);
                }
            }
            Msg::Changed(w) => {
                for (i, on) in w.into_iter().enumerate() {
                    if on && self.reload_at[i].is_none() {
                        let gap = Duration::from_millis(200) + self.load_cost[i] * 20;
                        self.reload_at[i] = Some((self.loaded_at[i] + gap).max(Instant::now()));
                    }
                }
            }
            Msg::Theme => {
                self.th = Theme::load();
                self.th.apply(&self.ctx, self.cfg.taille_police);
                for t in self.panels.iter().flat_map(|p| &p.tabs) {
                    if let Some(g) = t.terms() {
                        g.shells().iter().for_each(|s| s.recolor(&self.th));
                    }
                }
                if let Some(d) = &mut self.diff {
                    d.restyle(&self.ctx, &self.th);
                }
            }
            Msg::Fonts(v) => {
                self.spare.extend(v);
                self.refont();
            }
            Msg::Settings => self.read_settings(),
            Msg::Toast(s, bad) => self.toast = Some((s, Instant::now(), bad)),
            Msg::Go(s, p) => self.go(s, p, None),
            Msg::Picked(to, p) => self.picked(to, p),
            Msg::PickHere(to, what, start) => self.pick_here(to, what, &start),
            Msg::Net(o) => self.joined(*o),
            Msg::Admin(w, r) => self.admin_answer(w, r),
            Msg::Did(d) => self.admin_did(d),
            Msg::Places(v) => self.on_places(v),
            Msg::Rotated(v, bad) => {
                self.reel.outdated(self.quick_view.as_mut(), &v);
                match &bad[..] {
                    [] if v.len() > 1 => self.say(tr!("{} images rotated", v.len())),
                    [] => {}
                    [one] => self.warn(one),
                    [one, ..] => self.warn(tr!("{} images not rotated, including {one}", bad.len())),
                }
            }
        }
    }

    fn show_archive(&mut self, slot: usize, want: Option<String>) {
        let (ix, hidden) = (self.ix.clone(), self.st.hidden);
        let t = self.panels[slot].tab_mut();
        let Source::Archive(a) = &t.src else { return };
        t.entries = Arc::new(a.list());
        (t.stale, t.sorting) = (false, false);
        t.marks.clear();
        t.filter.clear();
        t.view.clear();
        (t.cur, t.top, t.reveal) = (0, 0.0, true);
        let v = t.order(hidden).view(&t.entries, &ix);
        t.set_view(v, &ix);
        t.cur = t.home();
        if let Some(w) = want {
            t.focus_name(&w);
        }
        self.attach(slot);
    }

    fn go_inner(&mut self, slot: usize, inner: String, want: Option<String>) {
        if let Source::Archive(a) = &mut self.panels[slot].tab_mut().src {
            a.inner = inner;
            self.show_archive(slot, want);
        }
    }

    fn up(&mut self) {
        let s = self.focus;
        let t = self.tab();
        match &t.src {
            Source::Archive(a) if a.inner.is_empty() => {
                let (d, n) = (t.dir.clone(), a.label.clone());
                if let Some(o) = a.outer.clone() {
                    self.tab_mut().src = Source::Archive(*o);
                    self.show_archive(s, Some(n));
                } else {
                    self.go(s, d, Some(n));
                }
            }
            Source::Archive(a) => {
                let (up, last) = a.inner.rsplit_once('/').unwrap_or(("", &a.inner));
                let (up, last) = (up.to_string(), last.to_string());
                self.go_inner(s, up, Some(last));
            }
            Source::List(..) => {
                let d = t.dir.clone();
                self.go(s, d, None);
            }
            Source::Term(_) => {
                if let Some(d) = t.dir.parent() {
                    self.go(s, d.into(), Some(name_of(&t.dir)));
                }
            }
            Source::Places(_) => {
                if t.in_servers() {
                    self.computer(s);
                }
            }
            Source::Dir => {
                // Touche répétée plus vite que le disque : partir de la cible.
                let from = self.going[s].as_ref().unwrap_or(&t.dir);
                match from.parent().filter(|_| crate::net::root_label(from).is_none()) {
                    Some(p) => {
                        let (p, n) = (p.to_path_buf(), name_of(from));
                        self.go(s, p, Some(n));
                    }
                    // Au-dessus de « / », ou de la racine d'un partage.
                    None if crate::net::split(from).is_some_and(|x| x.0.ssh) => self.servers(s),
                    None => self.computer(s),
                }
            }
        }
    }

    fn enter(&mut self) {
        let s = self.focus;
        let t = self.tab();
        if t.places().is_some() {
            return self.open_place();
        }
        if t.is_up(t.cur) {
            return self.up();
        }
        let Some(e) = t.current().cloned() else { return };
        if let Source::Archive(a) = &t.src {
            if e.is_dir {
                let i = a.full(&e.name);
                self.go_inner(s, i, None);
            } else {
                self.extract_then(if is_archive(&e.name) { Then::Browse } else { Then::Open });
            }
            return;
        }
        let p = t.path_of(&e);
        if e.is_dir {
            self.go(s, p, None);
        } else if crate::admin::hidden(&p) {
            self.fetch(p, Then::Open);
        } else if is_archive(&e.name) && t.marks.is_empty() {
            let (tx, ctx, dir) = (self.tx.clone(), self.ctx.clone(), t.dir.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Msg::Archive { slot: s, dir, res: Archive::open(&p) });
                ctx.request_repaint();
            });
        } else {
            let mut v = self.tab().target_paths();
            if !v.contains(&p) {
                v = vec![p];
            }
            self.launch(&v);
        }
    }

    /// Fichier sorti d'ailleurs (archive, dossier protégé) : l'ouvrir ou l'éditer.
    pub fn launch_as(&mut self, then: Then, file: PathBuf) {
        if matches!(then, Then::Open) {
            return self.launch(&[file]);
        }
        let term = matches!(then, Then::EditTerm);
        let o = self.editor(term);
        self.run_opener(&o, &[file]);
    }

    fn launch(&mut self, v: &[PathBuf]) {
        if let Some(o) = v.first().and_then(|p| self.openers.for_path(p).into_iter().next()) {
            self.run_opener(&o, v);
        }
    }

    pub fn archive(&self) -> Option<&Archive> {
        if let Source::Archive(a) = &self.tab().src { Some(a) } else { None }
    }

    /// Un fichier sorti d'une archive a-t-il été modifié depuis ?
    fn check_tracked(&mut self) {
        if self.tracked.is_empty() || self.dialog.is_some() || self.last_track.elapsed() < Duration::from_millis(400) {
            return;
        }
        // Une touche de cette image répondrait à la question avant qu'on la voie.
        if self.ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { .. }))) {
            return self.ctx.request_repaint();
        }
        self.last_track = Instant::now();
        for t in &mut self.tracked {
            let m = changed_at(&t.file);
            if m.is_some() && m != t.seen {
                t.seen = m;
                self.dialog = Some(Dialog::Reinsert { archive: t.archive.clone(), member: t.member.clone(), file: t.file.clone() });
                return;
            }
        }
    }

    /// Réponse à « Mettre à jour l'archive ? ». `job` : sa réintégration, qui
    /// doit réussir pour que cette version ne soit plus proposée.
    pub fn decided(&mut self, file: &Path, job: Option<Arc<Job>>) {
        let Some((n, seen)) = self.tracked.iter().find(|t| t.file == file).and_then(|t| Some((t.note.clone()?, t.seen))) else { return };
        match job {
            Some(j) => self.putting.push((j, n, seen)),
            None => crate::opened::settled(&n, seen),
        }
    }

    pub fn run_opener(&mut self, o: &Opener, v: &[PathBuf]) {
        if o.run == openers::EXTRACT {
            self.tab_mut().marks.clear();
            return self.start(Kind::UnpackAll(v.iter().filter(|p| p.is_file()).map(|p| (p.clone(), None)).collect()));
        }
        // Un programme ne peut pas démarrer dans un dossier qui lui est interdit.
        let dir = &self.tab().dir;
        let dir = if self.tab().admin || crate::admin::hidden(dir) { home() } else { dir.clone() };
        let r = openers::run(o, v, &dir, &self.cfg.terminal);
        self.check(r);
    }

    /// Extrait l'élément courant de l'archive dans un dossier de la session.
    fn extract_then(&mut self, then: Then) {
        let Source::Archive(a) = &self.tab().src else { return };
        let Some(e) = self.tab().current().filter(|e| !e.is_dir) else { return };
        let (file, member, name) = (a.file.clone(), a.full(&e.name), e.name.clone());
        let origin = a.why_readonly().is_none().then(|| (file.clone(), member.clone()));
        let (outer, slot) = (Box::new(a.clone()), self.focus);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let keep = origin.is_some() && matches!(then, Then::Open | Then::Edit | Then::EditTerm);
        std::thread::spawn(move || {
            let _ = tx.send(match pull(&file, &member, keep, &AtomicBool::new(false)) {
                Some((tmp, f)) => Msg::Extracted { slot, tmp, file: f, then, origin, outer },
                None => Msg::Toast(tr!("Cannot extract {name} (encrypted archive?)"), true),
            });
            ctx.request_repaint();
        });
    }

    // ------------------------------------------------------------ onglets
    fn glass(&self) -> bool {
        let on = |s: usize| self.panels[s].tab().term().is_some() && !(self.quick && s != self.focus);
        !eframe::opaque() && self.viewer.is_none() && self.diff.is_none() && self.map.is_none() && self.cfg.opacite_terminal < 1.0 && (on(0) || on(1))
    }

    fn new_tab(&mut self, slot: usize, dir: PathBuf) {
        self.new_tab_at(slot, dir, None);
    }
    pub fn new_tab_at(&mut self, slot: usize, dir: PathBuf, want: Option<String>) {
        let t = self.panels[slot].tab();
        let mut t = Tab::new(dir, t.sort, t.rev);
        if let Some(w) = want {
            t.mem.insert(t.dir.clone(), w);
        }
        let p = &mut self.panels[slot];
        p.active += 1;
        p.tabs.insert(p.active, t);
        self.reload(slot);
    }
    fn select_tab(&mut self, slot: usize, i: usize) {
        let p = &mut self.panels[slot];
        p.active = i % p.tabs.len();
        (p.rename, p.multi, p.path_edit) = (None, None, None);
        self.reload(slot);
        self.attach(slot);
    }
    fn new_term(&mut self, slot: usize) {
        let dir = self.panels[slot].tab().dir.clone();
        match crate::term::Shell::open(&self.ctx, &dir, self.cfg.historique_terminal, &self.th) {
            Ok(s) => {
                let p = &mut self.panels[slot];
                (p.rename, p.multi, p.path_edit) = (None, None, None);
                let mut t = Tab::new(dir, p.tab().sort, p.tab().rev);
                t.src = Source::Term(Box::new(Terms::one(s)));
                p.active += 1;
                p.tabs.insert(p.active, t);
                // Une lecture en route était pour l'onglet d'avant.
                self.req[slot] += 1;
                self.save_at = Some(Instant::now() + Duration::from_millis(300));
            }
            Err(e) => self.warn(tr!("Terminal: {}", explain(&e))),
        }
    }

    /// Un terminal de plus dans l'onglet affiché, si c'en est déjà un.
    fn new_term_here(&mut self, slot: usize) {
        if self.panels[slot].tab().term().is_none() {
            return self.new_term(slot);
        }
        let dir = self.panels[slot].tab().dir.clone();
        match crate::term::Shell::open(&self.ctx, &dir, self.cfg.historique_terminal, &self.th) {
            Ok(s) => {
                if let Some(g) = self.panels[slot].tab_mut().terms_mut() {
                    g.add(s);
                }
                self.group_changed(slot);
            }
            Err(e) => self.warn(tr!("Terminal: {}", explain(&e))),
        }
    }

    /// Un autre terminal est affiché dans l'onglet actif, ou son groupe a changé.
    fn group_changed(&mut self, slot: usize) {
        let t = self.panels[slot].tab_mut();
        if let Some(d) = t.term().map(|s| s.dir.clone()) {
            t.dir = d;
        }
        self.select_tab(slot, self.panels[slot].active);
        self.save_at = Some(Instant::now() + Duration::from_millis(300));
        self.ctx.request_repaint();
    }

    fn select_term(&mut self, slot: usize, i: usize) {
        if let Some(g) = self.panels[slot].tab_mut().terms_mut() {
            g.select(i);
            self.group_changed(slot);
        }
    }
    /// Terminal suivant (1) ou précédent (-1) du groupe.
    fn step_term(&mut self, slot: usize, d: isize) {
        if let Some((on, n)) = self.panels[slot].tab().terms().map(|g| (g.on(), g.shells().len())) {
            self.select_term(slot, on.wrapping_add_signed(n as isize + d));
        }
    }

    /// L'onglet terminal le plus proche dans le même panneau, à gauche d'abord.
    fn near_term(&self, slot: usize) -> Option<usize> {
        let p = &self.panels[slot];
        let is = |k: &usize| p.tabs[*k].term().is_some();
        p.tab().term()?;
        (0..p.active).rev().find(is).or_else(|| (p.active + 1..p.tabs.len()).find(is))
    }
    fn join_term(&mut self, slot: usize) {
        let Some(k) = self.near_term(slot) else { return self.warn(tr!("No other terminal tab in this panel")) };
        let p = &mut self.panels[slot];
        let t = p.tabs.remove(p.active);
        let k = if k > p.active { k - 1 } else { k };
        if let (Some(g), Source::Term(more)) = (p.tabs[k].terms_mut(), t.src) {
            g.join(*more);
        }
        p.active = k;
        self.group_changed(slot);
    }
    /// Sort le terminal `j` du groupe affiché, dans un onglet à lui, à placer.
    fn eject_term(&mut self, slot: usize, j: usize) -> Option<Tab> {
        let t = self.panels[slot].tab_mut();
        let s = t.terms_mut()?.take(j)?;
        if let Some(d) = t.term().map(|s| s.dir.clone()) {
            t.dir = d;
        }
        let mut new = Tab::new(s.dir.clone(), t.sort, t.rev);
        new.src = Source::Term(Box::new(Terms::one(s)));
        Some(new)
    }
    fn split_term(&mut self, slot: usize) {
        let j = self.panels[slot].tab().terms().map_or(0, |g| g.on());
        let Some(t) = self.eject_term(slot, j) else { return self.warn(tr!("This terminal is already alone in its tab")) };
        let p = &mut self.panels[slot];
        p.active += 1;
        p.tabs.insert(p.active, t);
        self.group_changed(slot);
    }

    /// Ferme pour de bon le terminal `id`.
    pub fn end_term(&mut self, id: &str) {
        for slot in 0..2 {
            let Some(i) = self.panels[slot].tabs.iter().position(|t| t.terms().is_some_and(|g| g.shells().iter().any(|s| s.id == id))) else { continue };
            self.save_at = Some(Instant::now() + Duration::from_millis(300));
            // D'un groupe, il part seul.
            let t = &mut self.panels[slot].tabs[i];
            if let Some(g) = t.terms_mut().filter(|g| g.many()) {
                let shown = g.shown().id == id;
                if let Some(k) = g.shells().iter().position(|s| s.id == id) {
                    g.take(k);
                }
                t.dir = t.term().map_or_else(home, |s| s.dir.clone());
                if shown && i == self.panels[slot].active {
                    self.group_changed(slot);
                }
                continue;
            }
            if self.panels[slot].tabs.len() == 1 {
                // Jamais de panneau sans onglet : son dossier prend la place.
                self.panels[slot].tab_mut().src = Source::Dir;
                self.reload(slot);
            } else {
                self.drop_tab(slot, i);
            }
        }
    }

    /// À chaque image : dossier courant, terminaux finis, onglets sous les yeux.
    fn terms(&mut self, focused: bool) {
        if self.panels.iter().any(|p| p.tab().term().is_some_and(|s| s.cjk)) {
            self.load_cjk();
        }
        let lost = self.panels.iter_mut().flat_map(|p| &mut p.tabs).filter_map(Tab::terms_mut).flat_map(|g| g.shells_mut()).flat_map(|s| s.missing.drain(..));
        let lost: Vec<char> = lost.filter(|c| self.sought.insert(*c)).collect();
        if !lost.is_empty() {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let v = theme::seek_fonts(&lost);
                if !v.is_empty() {
                    let _ = tx.send(Msg::Fonts(v));
                    ctx.request_repaint();
                }
            });
        }
        let mut over = vec![];
        let read = Duration::from_secs_f32(self.cfg.lecture_claude);
        let shown = self.viewer.is_none() && self.diff.is_none() && self.map.is_none();
        for (slot, p) in self.panels.iter_mut().enumerate() {
            let active = p.active;
            let hid = !shown || (self.quick && slot != self.focus);
            for (i, t) in p.tabs.iter_mut().enumerate() {
                let Source::Term(g) = &mut t.src else { continue };
                let on = g.on();
                for (j, s) in g.shells_mut().iter_mut().enumerate() {
                    if s.exited() {
                        over.push(s.id.clone());
                        continue;
                    }
                    let vis = i == active && j == on && !hid;
                    s.show(vis, vis && focused, vis && focused && slot == self.focus && self.dialog.is_none(), read);
                    if vis && let Some(d) = s.cwd() {
                        s.dir = d.clone();
                        t.dir = d;
                    }
                }
                g.settle();
            }
        }
        for id in over {
            self.end_term(&id);
        }
    }

    fn close_tab(&mut self, slot: usize, i: usize) {
        if let Some(g) = self.panels[slot].tabs.get(i).and_then(|t| t.terms()) {
            let v = g.shells().iter().map(|s| (s.id.clone(), s.busy())).collect();
            return self.close_terms(v);
        }
        self.drop_tab(slot, i);
    }
    /// Un seul terminal du groupe affiché.
    fn close_term(&mut self, slot: usize, j: usize) {
        if let Some(s) = self.panels[slot].tab().terms().and_then(|g| g.shells().get(j)) {
            self.close_terms(vec![(s.id.clone(), s.busy())]);
        }
    }
    /// Une seule question, et seulement si un programme y tourne.
    fn close_terms(&mut self, v: Vec<(String, Option<String>)>) {
        let (ids, busy): (Vec<_>, Vec<_>) = v.into_iter().unzip();
        let busy: Vec<String> = busy.into_iter().flatten().collect();
        if busy.is_empty() {
            ids.iter().for_each(|id| self.end_term(id));
        } else {
            self.dialog = Some(Dialog::CloseTerm(ids, busy.join(", ")));
        }
    }
    fn drop_tab(&mut self, slot: usize, i: usize) {
        let p = &mut self.panels[slot];
        if p.tabs.len() > 1 {
            p.tabs.remove(i);
            if p.active > i || p.active == p.tabs.len() {
                p.active -= 1;
            }
            self.select_tab(slot, self.panels[slot].active);
        }
    }

    // ------------------------------------------------------------- tâches
    /// Quitte le volume, puis l'éjecte.
    pub fn eject(&mut self, m: crate::special::Mount) {
        for s in 0..2 {
            if self.panels[s].tab().dir.starts_with(&m.at) {
                self.go(s, home(), None);
            }
        }
        self.say(tr!("Ejecting “{}”…", m.name()));
        crate::special::eject(m, self.tx.clone(), self.ctx.clone());
    }

    pub fn start(&mut self, k: Kind) {
        let j = Job::start(k, wake(&self.ctx));
        if self.cfg.notifications {
            crate::notice::watch(j.clone());
        }
        self.jobs.push(j);
        let ix = self.ix.clone();
        let t = self.tab_mut();
        t.marks.clear();
        t.recalc(&ix);
    }

    pub fn did_rename(&mut self, v: Vec<(PathBuf, PathBuf)>) {
        // Annuler un renommage protégé repasse par ici : ne pas le refaire ensuite.
        if !v.is_empty() && self.undoing.take().as_ref() != Some(&v) {
            self.did(Deed::names(v));
        }
    }

    fn did(&mut self, d: Deed) {
        const MAX: usize = 100;
        if self.deeds.len() == MAX {
            self.deeds.remove(0);
        }
        self.deeds.push(d);
    }

    fn undo_last(&mut self) {
        if self.running() {
            return self.warn(tr!("Undo: wait for the current task to finish, or stop it"));
        }
        let Some(d) = self.deeds.pop() else { return self.warn(tr!("Nothing to undo")) };
        match d.what {
            What::Names(v) => {
                let plan: Vec<_> = v.into_iter().map(|(a, b)| (b, a)).collect();
                self.undoing = Some(plan.clone());
                let Some((_, err)) = self.rename_plan(plan) else { return };
                self.undoing = None;
                match err {
                    Some(e) => self.warn(e),
                    None => self.say(tr!("Undone: {}", d.title)),
                }
                self.reload_both();
            }
            What::Traces(v) if v.is_empty() => self.warn(tr!("Cannot be undone: {}", d.title)),
            What::Traces(what) => {
                let title = if d.fixed { tr!("{} (only partly)", d.title) } else { d.title };
                self.start(Kind::Undo { title, what });
            }
        }
    }

    fn poll_jobs(&mut self) {
        self.putting.retain(|(j, n, seen)| {
            let end = j.finished.load(Relaxed);
            if end && j.errors.lock().unwrap().is_empty() && !j.cancel.load(Relaxed) {
                crate::opened::settled(n, *seen);
            }
            !end
        });
        if self.jobs.iter().any(|j| !j.finished.load(Relaxed)) {
            self.ctx.request_repaint_after(Duration::from_millis(100));
        }
        while let Some(i) = self.jobs.iter().position(|j| j.finished.load(Relaxed)) {
            let errs = !self.jobs[i].errors.lock().unwrap().is_empty();
            if errs && self.dialog.is_some() {
                break; // on attendra que la boîte ouverte se ferme
            }
            let j = self.jobs.remove(i);
            if let Some(d) = Deed::of(&j) {
                self.did(Deed { title: d.title.trim_start_matches(tr!("Undo: ")).to_string(), ..d });
            }
            if !j.touched.is_empty() {
                let (ix, j) = (self.ix.clone(), j.clone());
                std::thread::spawn(move || ix.force(j.touched.iter().filter(|p| p.is_dir()).cloned().collect::<Vec<_>>()));
            }
            for s in 0..2 {
                self.reload_at[s].get_or_insert(Instant::now());
            }
            if let Some(m) = &mut self.map {
                m.refresh(&self.ix, &self.ctx);
            }
            if errs {
                self.dialog = Some(Dialog::Errors {
                    title: j.title.clone(),
                    list: j.errors.lock().unwrap().clone(),
                    denied: j.denied.lock().unwrap().clone(),
                    sudo: j.removes,
                });
            } else if j.cancel.load(Relaxed) {
                self.warn(tr!("Cancelled: {}", j.title));
            } else if let Some(t) = j.title.strip_prefix(tr!("Undo: ")) {
                self.say(tr!("Undone: {t}"));
            } else if j.started.elapsed() > Duration::from_secs(2) {
                self.say(tr!("Done: {}", j.title));
            }
        }
    }

    pub fn running(&self) -> bool {
        self.jobs.iter().any(|j| !j.finished.load(Relaxed))
    }

    fn paste(&mut self, clobber: bool) {
        if matches!(self.tab().src, Source::List(..)) {
            return self.warn(tr!("Pasting is only possible in a real folder"));
        }
        // L'application qui tient le presse-papiers peut tarder à répondre.
        let (tx, ctx, slot, dir) = (self.tx.clone(), self.ctx.clone(), self.focus, self.tab().dir.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Paste { src: openers::clipboard_read_files(), slot, dir, clobber });
            ctx.request_repaint();
        });
    }

    fn paste_files(&mut self, src: Vec<PathBuf>, mv: bool, clobber: bool) {
        if src.is_empty() {
            return self.warn(tr!("Nothing to paste"));
        }
        if mv {
            self.clip = None;
        }
        if let Some(a) = self.archive() {
            // Même confirmation que F5, qui signale ce qui serait remplacé.
            let (dest, mode) = (format!("{}/{}", a.label, a.inner), Mode::Into { archive: a.file.clone(), into: a.inner.clone(), mv });
            self.dialog = Some(Dialog::Transfer { src, dest, mode, fresh: true });
            return;
        }
        let dest = self.tab().dir.clone();
        self.start(Kind::Copy { src, dest, exact: false, mv, clobber });
    }

    pub fn modify(&mut self, e: crate::ops::Edit) {
        if let Some(a) = self.archive() {
            let archive = a.file.clone();
            self.start(Kind::Modify { archive, edits: vec![e] });
        }
    }

    // --------------------------------------------------------- commandes
    fn prompt(&mut self, kind: PromptKind, title: &str, hint: &str, text: String) {
        self.dialog = Some(Dialog::Prompt(Prompt { kind, title: title.into(), hint: hint.into(), text, fresh: true }));
    }

    /// L'éditeur : le réglage, sinon celui du système, sinon celui de yazi.
    pub fn editor(&self, terminal: bool) -> Opener {
        let own = if terminal { &self.cfg.editeur_terminal } else { &self.cfg.editeur };
        let with = |c: &str| Opener { run: if c.contains('%') { c.into() } else { format!("{c} %s") }, desc: String::new(), block: terminal };
        if !own.is_empty() {
            return with(own);
        }
        if terminal {
            let set = ["VISUAL", "EDITOR"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()));
            let yazi = || self.openers.named("micro").map(|o| Opener { block: true, ..o.clone() });
            return set.map(|v| with(&v)).or_else(yazi).unwrap_or_else(|| with("nano"));
        }
        crate::desktop::editor().or_else(|| self.openers.named("edit").cloned()).unwrap_or_else(|| with("xdg-open %s1"))
    }

    fn sort(&mut self, s: Sort, rev: Option<bool>) {
        let (ix, h) = (self.ix.clone(), self.st.hidden);
        let t = self.tab_mut();
        t.set_sort(s, rev);
        t.rearrange(h, &ix);
    }

    /// Les deux éléments à comparer, comme Total Commander : deux cochés dans
    /// ce panneau, ou un de chaque côté (le coché, sinon celui du curseur).
    fn pair(&self, here: Vec<PathBuf>) -> Result<[PathBuf; 2], String> {
        let kind = |v: [PathBuf; 2]| if v[0].is_dir() == v[1].is_dir() { Ok(v) } else { Err(tr!("A folder cannot be compared with a file").to_string()) };
        let a = match <[PathBuf; 2]>::try_from(here) {
            Ok(two) => return kind(two),
            Err(v) if v.len() > 2 => return Err(tr!("{} items marked: exactly two are needed", v.len())),
            Err(v) => v.into_iter().next().ok_or(tr!("Nothing to compare under the cursor"))?,
        };
        let o = self.other();
        if matches!(o.src, Source::Archive(_)) {
            return Err(tr!("The other panel shows an archive: press F5 to extract it first").into());
        }
        let mut face = o.target_paths();
        if face.len() > 1 {
            return Err(tr!("{} items marked in the other panel: exactly one is needed", face.len()));
        }
        let b = face.pop().ok_or(tr!("Nothing to compare under the other panel's cursor"))?;
        if a == b {
            return Err(tr!("Both panels point to the same item").into());
        }
        // Le panneau de gauche à gauche, où que soit le curseur.
        kind(if self.focus == 0 { [a, b] } else { [b, a] })
    }

    fn marks_changed(&mut self) {
        let ix = self.ix.clone();
        self.tab_mut().recalc(&ix);
    }

    fn compare(&mut self, r: biomerge::Request) {
        self.viewer = None;
        self.diff = Some(Box::new(crate::diff::Diff::open(&self.ctx, &self.th, &self.fonts, r)));
        self.ctx.request_repaint();
    }

    pub fn run(&mut self, c: Cmd) {
        let s = self.focus;
        let in_archive = matches!(self.tab().src, Source::Archive(_));
        use Cmd::*;
        if matches!(c, Copy | Move | Unpack | Link | Sync | CompareDirs) && self.other().places().is_some() {
            return self.warn(tr!("The other panel shows “Computer”: open a folder there first"));
        }
        if self.tab().places().is_some() {
            if c == Eject {
                return self.eject_place();
            }
            if self.tab().in_servers() && matches!(c, Edit | Duplicate | Mkdir | Create | Trash | Delete) {
                return match c {
                    Edit => self.ssh_edit(),
                    Duplicate => self.ssh_clone(),
                    Trash | Delete => self.ssh_delete(),
                    _ => self.ssh_new(),
                };
            }
            if crate::places::blocked(c) {
                return self.warn(tr!("Open a disk or a folder first"));
            }
        }
        if in_archive {
            if matches!(c, Duplicate | Pack | Link | ClipCut | ClipCopy | EditTerm | OpenWith | Compare | CompareHead | Props) {
                return self.warn(tr!("Not inside an archive: press F5 to extract first"));
            }
            if matches!(c, Move | Mkdir | Create | Trash | Delete | Rename | MultiRename | ClipPaste | ClipPasteForce) {
                if let Some(w) = self.archive().and_then(|a| a.why_readonly()) {
                    return self.warn(w);
                }
            }
        }
        // Seulement pour qui s'en sert : 100 000 chemins ne se font pas pour rien.
        let uses = matches!(
            c,
            OpenWith | Edit | EditTerm | Copy | Move | Duplicate | Trash | Delete | Pack | Unpack | UnpackHere | Link | ClipCopy | ClipCut | CopyPath | CopyName | CopyStem | Compare
        );
        let targets = if in_archive || !uses { vec![] } else { self.tab().target_paths() };
        let need = |v: &Vec<PathBuf>| !v.is_empty();
        match c {
            Open | Enter => self.enter(),
            OpenWith if need(&targets) => {
                let list = self.openers.for_path(&targets[0]);
                self.dialog = Some(Dialog::OpenWith { paths: targets, list, cur: 0 });
            }
            View => {
                if in_archive {
                    self.extract_then(Then::View);
                } else if let Some(p) = self.tab().current_path() {
                    let dir = self.tab().current().is_some_and(|e| e.is_dir);
                    if !dir && crate::admin::hidden(&p) {
                        self.fetch(p, Then::View);
                    } else if dir {
                        self.ix.force([p]);
                    } else {
                        self.reel.halt();
                        self.viewer = Some(Viewer::open(&p, "", &self.ctx));
                    }
                }
            }
            Edit if in_archive => self.extract_then(Then::Edit),
            // Protégé : une copie s'édite, et le mot de passe ne sert qu'à la remettre.
            Edit | EditTerm if targets.iter().any(|p| crate::admin::fixed(p) && !p.is_dir()) => {
                for p in targets {
                    self.fetch(p, if c == Edit { Then::Edit } else { Then::EditTerm });
                }
            }
            Edit | EditTerm if need(&targets) => {
                let o = self.editor(c == EditTerm);
                self.run_opener(&o, &targets);
            }
            Copy | Move => {
                let o = self.other();
                let same = o.takes();
                let mut dest = if same { o.dir.display().to_string() } else { self.tab().dir.display().to_string() };
                if !dest.ends_with('/') {
                    dest.push('/');
                }
                let mode = if let Source::Archive(a) = &self.tab().src {
                    let members: Vec<String> = self.tab().targets().iter().map(|e| a.full(&e.name)).collect();
                    if members.is_empty() {
                        return;
                    }
                    if matches!(o.src, Source::Archive(_)) {
                        return self.warn(tr!("From archive to archive: go through a folder"));
                    }
                    Mode::Extract { archive: a.file.clone(), members, strip: a.depth(), mv: c == Move }
                } else if targets.is_empty() {
                    return;
                } else if let Source::Archive(a) = &o.src {
                    if let Some(w) = a.why_readonly() {
                        return self.warn(w);
                    }
                    dest = format!("{}/{}", a.label, a.inner);
                    Mode::Into { archive: a.file.clone(), into: a.inner.clone(), mv: c == Move }
                } else if c == Move {
                    Mode::Move
                } else {
                    Mode::Copy
                };
                self.dialog = Some(Dialog::Transfer { src: targets, dest, mode, fresh: true });
            }
            Duplicate if need(&targets) => {
                let dest = self.tab().dir.clone();
                self.start(Kind::Copy { src: targets, dest, exact: false, mv: false, clobber: false });
            }
            Mkdir => self.prompt(PromptKind::Mkdir, tr!("New folder"), tr!("name, or a/b/c"), String::new()),
            Create => self.prompt(PromptKind::Create, tr!("Create"), tr!("file.txt, or folder/"), String::new()),
            Trash | Delete if in_archive => {
                let (a, t) = (self.archive().unwrap(), self.tab().targets());
                let m: Vec<PathBuf> = t.iter().map(|e| a.full(&e.name).into()).collect();
                if need(&m) {
                    self.dialog = Some(Dialog::Delete { paths: m, perm: true, archive: Some(a.file.clone()) });
                }
            }
            Trash | Delete if need(&targets) => {
                // Déjà à la corbeille : il ne reste qu'à supprimer.
                // Un partage réseau n'a pas de corbeille.
                let dir = &self.tab().dir;
                let perm = c == Delete || crate::special::trash_root(dir).is_some() || crate::net::split(dir).is_some();
                self.dialog = Some(Dialog::Delete { paths: targets, perm, archive: None });
            }
            EmptyTrash => {
                let t = self.tab();
                let root = crate::special::trash_root(&t.dir).map_or_else(home_trash, Path::to_path_buf);
                let v = listing::read(&root.join("files")).unwrap_or_default();
                if v.is_empty() {
                    return self.say(tr!("The trash is empty"));
                }
                let size = v.iter().map(|e| t.size_of(e, &self.ix)).sum::<Option<u64>>();
                self.dialog = Some(Dialog::EmptyTrash { root, count: v.len(), size });
            }
            Restore => {
                let v: Vec<_> = self.tab().target_paths().into_iter().filter(|p| crate::special::info_of(p).is_some()).collect();
                if in_archive || v.is_empty() {
                    return self.warn(tr!("Move to an item in the trash (T)"));
                }
                self.start(Kind::Restore(v));
            }
            Eject if crate::net::split(&self.tab().dir).is_some() => {
                if let Some((s, _)) = crate::net::split(&self.tab().dir) {
                    self.leave_share(s);
                }
            }
            Eject => {
                let t = self.tab();
                match crate::special::target(&crate::special::mounts(), &t.dir, t.current_path().as_deref()) {
                    Some(m) => self.eject(m),
                    None => self.run(Volumes),
                }
            }
            UnpackAll => match self.archive() {
                Some(a) if a.outer.is_none() => {
                    let f = a.file.clone();
                    self.start(Kind::UnpackAll(vec![(f, None)]));
                }
                _ => self.run(UnpackHere),
            },
            Rename if self.tab().marks.len() >= 2 => self.carets(),
            Rename => {
                if let Some(n) = self.tab().current().map(|e| e.name.clone()) {
                    self.tab_mut().reveal = true;
                    // Liste de résultats : on ne renomme que la dernière partie.
                    if n.contains('/') {
                        return self.warn(tr!("In a results list, use Ctrl+M"));
                    }
                    self.panels[s].rename = Some((n.clone(), n, true));
                }
            }
            MultiRename if !self.tab().targets().is_empty() => self.dialog = Some(crate::rename_ui::multi(self)),
            RotateLeft | RotateRight if !self.tab().can_rotate() => self.warn(tr!("Rotation: JPEG and PNG only")),
            RotateLeft | RotateRight => {
                let (v, tx, ctx) = (self.tab().target_paths(), self.tx.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    let mut bad = vec![];
                    for p in &v {
                        if let Err(e) = crate::rotate::file(p, c == RotateRight) {
                            bad.push(tr!("{}: {e}", name_of(p)));
                        }
                    }
                    let _ = tx.send(Msg::Rotated(v, bad));
                    ctx.request_repaint();
                });
            }
            Undo => self.undo_last(),
            Pack if need(&targets) => {
                self.pack_dialog();
            }
            UnpackHere => {
                if in_archive {
                    return self.run(Copy);
                }
                let v: Vec<_> = targets.into_iter().filter(|p| is_archive(&name_of(p)) && p.is_file()).map(|p| (p, None)).collect();
                if v.is_empty() {
                    return self.warn(tr!("No archive selected"));
                }
                self.tab_mut().marks.clear();
                self.start(Kind::UnpackAll(v));
            }
            Unpack => {
                let v: Vec<PathBuf> = targets.into_iter().filter(|p| is_archive(&name_of(p))).collect();
                if in_archive {
                    return self.run(Copy);
                }
                if v.is_empty() {
                    return self.warn(tr!("No archive selected"));
                }
                let dest = if self.other().takes() { &self.other().dir } else { &self.tab().dir };
                let dest = format!("{}/", dest.display().to_string().trim_end_matches('/'));
                self.dialog = Some(Dialog::Transfer { src: v, dest, mode: Mode::Unpack { sub: true }, fresh: true });
            }
            Link if need(&targets) => {
                let d = self.other().dir.clone();
                let new: Vec<_> = targets.iter().filter_map(|t| Some(d.join(t.file_name()?))).filter(|p| std::fs::symlink_metadata(p).is_err()).collect();
                self.attempt(crate::admin::Step::Link { targets, dir: d }, tr!("Link created").into());
                let new: Vec<_> = new.into_iter().filter(|p| p.is_symlink()).collect();
                if !new.is_empty() {
                    self.did(Deed::made(new));
                }
            }
            Props => {
                if let Some(p) = self.tab().current_path() {
                    self.dialog = crate::dialogs::props(self, p);
                }
            }
            Quit => self.quit(),

            SelectAll | SelectNone | Invert => {
                let t = self.tab_mut();
                t.marks = match c {
                    SelectAll => {
                        let mut m = rustc_hash::FxHashSet::with_capacity_and_hasher(t.view.len(), Default::default());
                        m.extend(t.numbered().map(|x| x.0));
                        m
                    }
                    SelectNone => Default::default(),
                    _ => t.numbered().map(|x| x.0).filter(|i| !t.marks.contains(i)).collect(),
                };
                self.marks_changed();
            }
            SelectMask => self.prompt(PromptKind::Mask(true), tr!("Select"), "*.jpg;*.png|draft*", "*".into()),
            UnselectMask => self.prompt(PromptKind::Mask(false), tr!("Deselect"), "*.jpg;*.png|draft*", "*".into()),
            SelectExt => {
                if let Some(x) = self.tab().current().map(|e| (e.is_dir, e.ext().to_lowercase())) {
                    let t = self.tab_mut();
                    let v: Vec<_> = t.numbered().filter(|(_, e)| (e.is_dir, e.ext().to_lowercase()) == x).map(|x| x.0).collect();
                    t.marks.extend(v);
                    self.marks_changed();
                }
            }
            CompareDirs => {
                let [a, b] = &mut self.panels;
                let (n, m) = compare(a.tab_mut(), b.tab_mut());
                let ix = self.ix.clone();
                a.tab_mut().recalc(&ix);
                b.tab_mut().recalc(&ix);
                self.say(if n + m == 0 { tr!("Identical files (name, size, date)").into() } else { tr!("{n} on the left, {m} on the right: missing or newer files") });
            }
            ClipCopy | ClipCut if need(&targets) => self.keep(targets, c == ClipCut),
            ClipPaste => self.paste(false),
            ClipPasteForce => self.paste(true),
            CopyPath | CopyDir | CopyName | CopyStem => {
                let v: Vec<String> = if c == CopyDir {
                    vec![self.tab().dir.display().to_string()]
                } else {
                    let f = |p: &PathBuf| match c {
                        CopyPath => p.display().to_string(),
                        CopyName => name_of(p),
                        _ => stem(&name_of(p)).to_string(),
                    };
                    targets.iter().map(f).collect()
                };
                let t = v.join("\n");
                self.say(tr!("Copied: {}", v.first().map_or("", |s| s)));
                self.clip = None;
                self.ctx.copy_text(t);
            }

            Find | FindName | FindText => {
                let d = self.tab().dir.display().to_string();
                self.find.open(d, c == FindText);
                self.dialog = Some(Dialog::Find);
            }
            Seek => self.prompt(PromptKind::Seek, "", tr!("Go to…"), String::new()),
            Filter => {
                let f = self.tab().filter.clone();
                self.prompt(PromptKind::Filter, "", tr!("Filter…"), f)
            }
            Compare => {
                let v = match self.pair(targets) {
                    Ok(v) => v,
                    Err(e) => return self.warn(e),
                };
                match self.cfg.comparer.clone() {
                    c if !c.is_empty() => {
                        let run = if c.contains('%') { c } else { format!("{c} %s") };
                        self.run_opener(&Opener { run, desc: String::new(), block: false }, &v);
                    }
                    _ => self.compare(biomerge::Request { paths: Some(v), ..Default::default() }),
                }
            }
            CompareHead => {
                let Some(p) = self.tab().current_path().filter(|p| p.is_file()) else { return self.warn(tr!("Put the cursor on a file tracked by git")) };
                self.compare(match crate::util::conflicted(&p) {
                    true => biomerge::Request { single: Some(p), ..Default::default() },
                    false => biomerge::Request { head: Some(p), ..Default::default() },
                });
            }
            Terminal => self.new_term(s),
            TermHere => self.new_term_here(s),
            NextTerm => self.step_term(s, 1),
            PrevTerm => self.step_term(s, -1),
            TermJoin => self.join_term(s),
            TermSplit => self.split_term(s),
            RenameTab => match self.tab().term() {
                Some(t) => {
                    let n = t.title(&self.tab().dir);
                    self.prompt(PromptKind::TabName, tr!("Tab name"), tr!("Empty: back to the automatic title"), n);
                }
                None => self.warn(tr!("Only terminal tabs can be renamed")),
            },
            TerminalWindow => {
                let t = self.tab();
                let d = t.current().filter(|e| e.is_dir && t.is_dir()).map_or(t.dir.clone(), |e| t.path_of(e));
                let r = openers::in_terminal(&self.cfg.terminal, None, &d);
                self.check(r);
            }
            Shell => self.prompt(PromptKind::Shell(false), tr!("Command (terminal)"), tr!("%s = selection, %h = under the cursor"), String::new()),
            ShellBg => self.prompt(PromptKind::Shell(true), tr!("Command (background)"), tr!("%s = selection, %h = under the cursor"), String::new()),
            Sync => self.chord = Some(Chord::Sync),
            Volumes => self.computer(s),
            Network => self.network(None),
            SshNew => self.ssh_new(),
            SshEdit => self.ssh_edit(),
            SshClone => self.ssh_clone(),
            AdminOff => {
                if crate::admin::live().is_none() {
                    return self.say(tr!("No administrator rights in use"));
                }
                crate::admin::close();
                for s in 0..2 {
                    if self.panels[s].tab().admin {
                        self.go(s, home(), None);
                    }
                }
                self.say(tr!("Administrator rights given up"));
            }
            Memory => self.dialog = Some(Dialog::Memory(Box::new(crate::ram_ui::Ram::open(&self.ctx)))),
            Jobs => self.dialog = Some(Dialog::Jobs),
            Settings => self.dialog = Some(Dialog::Settings(Default::default())),
            EditConfig => match crate::config::ensure_config() {
                Ok(p) => {
                    let o = self.editor(false);
                    self.run_opener(&o, &[p]);
                }
                Err(e) => self.warn(explain(&e)),
            },

            Quick => {
                self.quick = !self.quick;
                self.quick_view = None;
                self.peek = None;
                self.rings = Default::default();
            }
            Map => self.open_map(),
            Hidden => {
                self.st.hidden = !self.st.hidden;
                let (ix, h) = (self.ix.clone(), self.st.hidden);
                for p in &mut self.panels {
                    p.tab_mut().rearrange(h, &ix);
                    p.tab_mut().reveal = true;
                }
            }
            Bars => self.st.bars = !self.st.bars,
            Toolbar => {
                self.st.toolbar = !self.toolbar_shown();
                if self.st.toolbar && !self.toolbar_shown() {
                    self.say(tr!("The toolbar is empty: in the palette (F1), pin a command with Ctrl+D"));
                }
                self.write_state();
            }
            Arrange => self.edit = Some(Default::default()),
            Refresh => {
                self.reload_both();
            }
            SortName => self.sort(Sort::Name, None),
            SortExt => self.sort(Sort::Ext, None),
            SortKind => self.sort(Sort::Kind, None),
            SortCount => self.sort(Sort::Count, None),
            SortBtime => self.sort(Sort::Btime, None),
            SortDate => self.sort(Sort::Mtime, None),
            SortSize => self.sort(Sort::Size, None),
            NewTab => {
                let d = self.tab().dir.clone();
                self.new_tab(s, d);
            }
            CloseTab => self.close_tab(s, self.panels[s].active),
            NextTab => self.select_tab(s, self.panels[s].active + 1),
            PrevTab => self.select_tab(s, self.panels[s].active + self.panels[s].tabs.len() - 1),
            Swap => {
                self.panels.swap(0, 1);
                self.reload_both();
                self.attach(0);
                self.attach(1);
            }
            SameDir => {
                let d = self.tab().dir.clone();
                self.go(1 - s, d, None);
            }
            OpenOther => {
                let t = self.tab();
                let d = t.current().filter(|e| e.is_dir && !in_archive).map_or(t.dir.clone(), |e| t.path_of(e));
                self.go(1 - s, d, None);
            }
            EvenSplit => self.st.split = 0.5,

            Up => self.up(),
            Back | Forward => {
                let t = self.tab();
                let d = if c == Back { t.back.last() } else { t.fwd.last() };
                if let Some(d) = d.cloned() {
                    let kind = if c == Back { NavKind::Back } else { NavKind::Fwd };
                    // Remonter vers le dossier d'où l'on vient le désigne.
                    let want = t.dir.strip_prefix(&d).ok().and_then(|r| r.iter().next()).map(|n| n.to_string_lossy().into_owned());
                    self.load(s, Nav { dir: d, want, kind });
                }
            }
            GoPath if self.tab().term().is_some() => {
                let d = self.tab().dir.clone();
                self.new_tab(s, d);
                self.run(GoPath);
            }
            GoPath => self.panels[s].path_edit = Some((crate::net::shown(&self.tab().dir).unwrap_or_else(|| self.tab().dir.display().to_string()), true)),
            GoHome => self.cd(home()),
            GoRoot => self.cd("/".into()),
            GoTrash => self.cd(home_trash().join("files")),
            FollowLink => {
                if let Some(p) = self.tab().current_path() {
                    match std::fs::canonicalize(&p) {
                        Ok(r) => self.reveal(&r),
                        Err(e) => self.warn(explain(&e)),
                    }
                }
            }
            Zoxide => self.prompt(PromptKind::Zoxide, tr!("zoxide jump"), tr!("parts of the path"), String::new()),
            Bookmarks => self.open_favs(),
            BookmarkHere => self.bookmark_here(),
            BookmarkAdd => {
                let n = self.tab().folder().map_or(String::new(), |f| f.0);
                self.prompt(PromptKind::Bookmark, tr!("Add to favorites"), tr!("key, space, name"), format!(" {n}"));
            }
            BookmarkEdit => self.dialog = Some(Dialog::Favs(Default::default())),
            Palette => self.dialog = Some(Dialog::Palette(Box::new(crate::palette::Palette::new(self)))),
            BookmarkDel => self.chord = Some(Chord::BookDel),
            Help => self.dialog = Some(Dialog::Help(String::new())),
            About => self.dialog = Some(Dialog::About(crate::icons::logo(&self.ctx, LOGO))),
            _ => {}
        }
    }

    pub fn submit(&mut self, k: PromptKind, text: String) {
        let t = text.trim();
        let dir = self.tab().dir.clone();
        match k {
            PromptKind::Mkdir | PromptKind::Create => {
                let rel = if k == PromptKind::Mkdir { format!("{}/", t.trim_end_matches('/')) } else { t.into() };
                if let Some(a) = self.archive() {
                    let n = rel.trim_matches('/');
                    if n.is_empty() || n.split('/').any(|c| matches!(c, "" | "." | "..")) {
                        return self.warn(tr!("Invalid name"));
                    }
                    let member = a.full(n);
                    if a.exists(&member) {
                        return self.warn(tr!("{n} already exists"));
                    }
                    self.modify(crate::ops::Edit::New { member, dir: rel.ends_with('/') });
                    return;
                }
                let new = crate::ops::undo::first_new(&dir, &rel);
                match crate::ops::create(&dir, &rel) {
                    Ok(p) => {
                        self.did(Deed::made(new.into_iter().collect()));
                        let first = p.strip_prefix(&dir).ok().and_then(|r| r.iter().next()).map(|n| n.to_string_lossy().into_owned());
                        self.go(self.focus, dir, first);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied || crate::admin::hidden(&dir) => {
                        let focus = rel.split('/').next().map(Into::into);
                        self.admin(crate::admin_ui::Want::Step { step: crate::admin::Step::Create { dir, rel }, say: String::new(), focus });
                    }
                    Err(e) => self.warn(explain(&e)),
                }
            }
            PromptKind::Mask(on) => {
                let m = Mask::new(t);
                let tab = self.tab_mut();
                let v: Vec<u32> = tab.numbered().filter(|(_, e)| !e.is_dir || t != "*").filter(|(_, e)| m.matches(&e.name)).map(|x| x.0).collect();
                for n in v {
                    if on { tab.marks.insert(n); } else { tab.marks.remove(&n); }
                }
                self.marks_changed();
            }
            PromptKind::Shell(bg) if !t.is_empty() => {
                let (files, h) = (self.tab().target_paths(), self.tab().current_path());
                let mut cmd = openers::substitute(t, &files, h.as_deref());
                let r = if bg {
                    openers::shell(&cmd, &dir)
                } else {
                    cmd.push("; echo; read -rsn1 -p ");
                    cmd.push(crate::util::quote(std::path::Path::new(tr!("— press any key to close —"))));
                    openers::in_terminal(&self.cfg.terminal, Some(&cmd), &dir)
                };
                self.check(r);
            }
            PromptKind::Zoxide => {
                let (t, slot, tx, ctx) = (t.to_string(), self.focus, self.tx.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    let o = std::process::Command::new("zoxide").args(["query", "--"]).args(t.split_whitespace()).output();
                    let _ = tx.send(match o {
                        Ok(o) if o.status.success() => Msg::Go(slot, PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())),
                        Ok(_) => Msg::Toast(tr!("zoxide knows nothing similar").into(), true),
                        Err(_) => Msg::Toast(tr!("zoxide is not installed").into(), true),
                    });
                    ctx.request_repaint();
                });
            }
            PromptKind::TabName => {
                let n = (!t.is_empty()).then(|| t.to_string());
                if let Some(s) = self.tab_mut().term_mut() {
                    s.name = n;
                }
                self.save_at = Some(Instant::now() + Duration::from_millis(300));
            }
            PromptKind::GroupName => {
                if let Some(g) = self.tab_mut().terms_mut() {
                    g.name = (!t.is_empty()).then(|| t.to_string());
                }
                self.save_at = Some(Instant::now() + Duration::from_millis(300));
            }
            PromptKind::Bookmark => {
                let mut c = t.chars();
                let (Some(k), rest) = (c.next(), c.as_str().trim()) else { return };
                if rest.is_empty() || !text.trim_start()[k.len_utf8()..].starts_with(' ') {
                    return self.warn(tr!("Expected form: a key, a space, then the name"));
                }
                let Some(dir) = self.tab().folder().map(|f| f.1.to_path_buf()) else {
                    return self.warn(tr!("Only a real folder can become a favorite"));
                };
                if let Some(b) = self.st.bookmarks.iter().find(|b| b.key == k.to_string() && b.path != dir) {
                    return self.warn(tr!("The {k} key already belongs to “{}”", b.name));
                }
                self.st.bookmarks.retain(|b| b.path != dir);
                self.st.bookmarks.push(Bookmark { key: k.into(), name: rest.into(), path: dir });
                self.write_state();
                self.say(tr!("★ “{rest}” added to favorites: g then {k}"));
            }
            PromptKind::Seek => self.last_seek = t.into(),
            _ => {}
        }
    }

    pub fn live(&mut self, k: PromptKind, text: &str) {
        match k {
            PromptKind::Seek => {
                let c = self.tab().cur;
                self.tab_mut().seek(text, c, false);
            }
            PromptKind::Filter => {
                let (ix, h) = (self.ix.clone(), self.st.hidden);
                let t = self.tab_mut();
                t.filter = text.into();
                t.best = !text.trim().is_empty();
                t.rearrange(h, &ix);
                t.reveal = true;
            }
            _ => {}
        }
    }

    /// Un curseur dans chaque nom sélectionné.
    fn carets(&mut self) {
        use crate::rename::Item;
        let t = self.tab();
        let v = t.targets();
        let (shown, dirs) = (v.iter().map(|e| e.name.clone()).collect(), v.iter().map(|e| e.is_dir).collect());
        let (items, present): (Vec<Item>, _) = match &t.src {
            Source::Term(_) | Source::Places(_) => return,
            Source::Archive(a) => (v.iter().map(|e| Item::new(a.full(&e.name).into(), e.mtime, e.is_dir)).collect(), a.names().into_iter().map(PathBuf::from).collect()),
            Source::Dir => (v.iter().map(|e| Item::new(t.path_of(e), e.mtime, e.is_dir)).collect(), t.entries.iter().map(|e| t.path_of(e)).collect()),
            Source::List(..) => {
                let it: Vec<Item> = v.iter().map(|e| Item::new(t.path_of(e), e.mtime, e.is_dir)).collect();
                let p = crate::rename::present_in(&it);
                (it, p)
            }
        };
        let c = crate::carets::Carets::new(items, shown, dirs, present);
        let t = self.tab_mut();
        // Au moins un des noms à l'écran.
        if !t.marked(t.cur) && let Some(r) = (0..t.view.len()).find(|&r| t.marked(r)) {
            t.cur = r;
        }
        t.reveal = true;
        self.panels[self.focus].multi = Some(Box::new(c));
    }

    fn carets_event(&mut self, e: Event) {
        use crate::carets::Out;
        let s = self.focus;
        let Some(c) = &mut self.panels[s].multi else { return };
        match c.event(e) {
            Out::Stay => {}
            Out::Apply => self.carets_done(s, false),
            Out::Cancel => self.panels[s].multi = None,
            Out::Copy(t) => self.ctx.copy_text(t),
            Out::Window => {
                self.panels[s].multi = None;
                self.run(Cmd::MultiRename);
            }
        }
    }

    /// `left` : l'utilisateur a cliqué ailleurs.
    fn carets_done(&mut self, slot: usize, left: bool) {
        let Some(c) = &self.panels[slot].multi else { return };
        if c.errors() > 0 {
            if left && self.focus != slot {
                self.panels[slot].multi = None;
                return self.warn(tr!("Rename abandoned: some names had errors"));
            }
            return self.warn(trn!(c.errors(), "{} name to fix, nothing was renamed", "{} names to fix, nothing was renamed", c.errors()));
        }
        let plan = c.plan();
        self.panels[slot].multi = None;
        if plan.is_empty() {
            return;
        }
        if matches!(self.panels[slot].tab().src, Source::Archive(_)) {
            let s = |p: PathBuf| p.to_string_lossy().into_owned();
            let focus = std::mem::replace(&mut self.focus, slot);
            self.modify(crate::ops::Edit::Rename(plan.into_iter().map(|(a, b)| (s(a), s(b))).collect()));
            self.focus = focus;
            return;
        }
        let Some((done, err)) = self.rename_plan(plan) else { return };
        // Les nouveaux noms tout de suite : curseur et sélection les suivent.
        let to: rustc_hash::FxHashMap<&Path, &Path> = done.iter().map(|(a, b)| (a.as_path(), b.as_path())).collect();
        let t = self.panels[slot].tab_mut();
        let dir = t.dir.clone();
        for e in Arc::make_mut(&mut t.entries) {
            if let Some(n) = to.get(dir.join(e.os_name()).as_path()).and_then(|p| p.strip_prefix(&dir).ok()) {
                (e.name, e.raw) = (n.to_string_lossy().into_owned(), None);
            }
        }
        if let Source::List(_, l) = &mut t.src {
            for p in l {
                if let Some(n) = to.get(dir.join(&*p).as_path()).and_then(|n| n.strip_prefix(&dir).ok()) {
                    *p = n.into();
                }
            }
        }
        t.reveal = true;
        match err {
            Some(e) => self.warn(trn!(done.len(), "{e} ({} renamed before stopping)", "{e} ({} renamed before stopping)", done.len())),
            None => self.say(trn!(done.len(), "{} renamed", "{} renamed", done.len())),
        }
        self.did_rename(done);
        self.reload_both();
    }

    fn rename_done(&mut self, slot: usize, r: Option<(String, String)>) {
        self.panels[slot].rename = None;
        let Some((old, new)) = r.filter(|(a, b)| a != b) else { return };
        let t = self.panels[slot].tab();
        if let Source::Archive(a) = &t.src {
            let (from, to) = (a.full(&old), a.full(&new));
            if crate::ops::valid_name(new.as_ref()).is_err() {
                return self.warn(tr!("Invalid name"));
            }
            if a.exists(&to) {
                return self.warn(tr!("{new} already exists"));
            }
            self.focus = slot;
            return self.modify(crate::ops::Edit::Rename(vec![(from, to)]));
        }
        let Some(e) = t.entries.iter().find(|e| e.name == old) else { return };
        let (from, to) = (t.path_of(e), t.dir.join(&new));
        let res = crate::ops::valid_name(new.as_ref()).and_then(|_| crate::ops::rename_noreplace(&from, &to));
        match res {
            Ok(()) => {
                self.did_rename(vec![(from, to)]);
                let d = self.panels[slot].tab().dir.clone();
                self.load(slot, Nav { dir: d, want: Some(new), kind: NavKind::Reload });
                self.panels[slot].tab_mut().reveal = true;
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                self.focus = slot;
                self.admin(crate::admin_ui::Want::Step { step: crate::admin::Step::Rename(vec![(from, to)]), say: String::new(), focus: Some(new) });
            }
            Err(e) => self.warn(tr!("{new}: {}", explain(&e))),
        }
    }

    // ------------------------------------------------------------ accords
    fn chord_items(&self, c: Chord) -> (&'static str, Vec<(String, String, Do)>) {
        let k = |k: &str, l: &str, d: Do| (k.to_string(), l.to_string(), d);
        match c {
            Chord::Copy => (
                tr!("Copy"),
                [("c", Cmd::CopyPath), ("d", Cmd::CopyDir), ("f", Cmd::CopyName), ("n", Cmd::CopyStem)].map(|(a, c)| k(a, c.label(), Do::Cmd(c))).into(),
            ),
            Chord::Sort => (
                tr!("Sort"),
                vec![
                    k("n", tr!("Name, 2 before 10"), Do::Sort(Sort::Name, false)),
                    k("N", tr!("Name, reversed"), Do::Sort(Sort::Name, true)),
                    k("s", tr!("Size: smallest first"), Do::Sort(Sort::Size, false)),
                    k("S", tr!("Size: largest first"), Do::Sort(Sort::Size, true)),
                    k("m", tr!("Modified: oldest first"), Do::Sort(Sort::Mtime, false)),
                    k("M", tr!("Modified: newest first"), Do::Sort(Sort::Mtime, true)),
                    k("b", tr!("Created: oldest first"), Do::Sort(Sort::Btime, false)),
                    k("B", tr!("Created: newest first"), Do::Sort(Sort::Btime, true)),
                    k("e", tr!("Extension A→Z, then name"), Do::Sort(Sort::Ext, false)),
                    k("E", tr!("Extension Z→A, then name"), Do::Sort(Sort::Ext, true)),
                    k("t", tr!("Type, then extension"), Do::Sort(Sort::Kind, false)),
                    k("f", tr!("Number of files: fewest first"), Do::Sort(Sort::Count, false)),
                    k("F", tr!("Number of files: most first"), Do::Sort(Sort::Count, true)),
                    k("r", tr!("Random"), Do::Sort(Sort::Random, false)),
                ],
            ),
            Chord::Go | Chord::BookDel => {
                let del = c == Chord::BookDel;
                let f = |(i, b): (usize, &Bookmark)| (b.key.clone(), format!("{}   {}", b.name, tilde(&b.path)), if del { Do::Forget(i) } else { Do::Go(b.path.clone()) });
                let mut v: Vec<_> = self.st.bookmarks.iter().enumerate().map(f).collect();
                if !del && let Some((name, dir)) = self.tab().folder() {
                    v.push(match self.st.bookmarks.iter().position(|b| b.path == dir) {
                        Some(i) => ("-".into(), tr!("Remove “{}” from favorites", self.st.bookmarks[i].name), Do::Forget(i)),
                        None => ("+".into(), tr!("Add “{}” to favorites", name), Do::Cmd(Cmd::BookmarkHere)),
                    });
                }
                if !del {
                    v.push((",".into(), Cmd::BookmarkEdit.label().into(), Do::Cmd(Cmd::BookmarkEdit)));
                }
                (if del { tr!("Delete a favorite") } else { tr!("Favorite folders") }, v)
            }
            Chord::Book => (
                tr!("Favorite folders"),
                vec![k("g", tr!("Go…"), Do::Cmd(Cmd::Bookmarks)), k("a", tr!("Add this folder…"), Do::Cmd(Cmd::BookmarkAdd)), k("e", tr!("Manage…"), Do::Cmd(Cmd::BookmarkEdit)), k("d", tr!("Delete…"), Do::Chord(Chord::BookDel))],
            ),
            Chord::Sync => (
                tr!("Synchronize to the other panel"),
                vec![
                    k("u", tr!("What is missing or newer"), Do::Sync("rsync -ahP --update")),
                    k("i", tr!("Only what is missing"), Do::Sync("rsync -ahP --ignore-existing")),
                    k("n", tr!("Dry run of the mirror (writes nothing)"), Do::Sync("rsync -ahPn --update --delete")),
                    k("m", tr!("Mirror: deletes on the other side what is no longer here"), Do::Sync("rsync -ahP --update --delete")),
                ],
            ),
        }
    }

    pub fn act(&mut self, d: Do) {
        self.chord = None;
        match d {
            Do::Cmd(c) => self.run(c),
            Do::Sort(s, r) => self.sort(s, Some(r)),
            Do::Go(p) if crate::net::split(&p).is_some() => self.cd(p),
            Do::Go(p) if p.is_file() => self.reveal(&p),
            // Rien de branché : proposer les volumes à monter.
            Do::Go(p) if crate::special::is_media(&p) && std::fs::read_dir(&p).map_or(true, |mut d| d.next().is_none()) => self.run(crate::cmd::Cmd::Volumes),
            Do::Go(p) => self.cd(p),
            Do::Chord(c) => self.chord = Some(c),
            Do::Tab(s, i) => {
                self.set_focus(s);
                self.select_tab(s, i);
            }
            Do::Term(s, i, j) => {
                self.set_focus(s);
                self.select_tab(s, i);
                self.select_term(s, j);
            }
            Do::Forget(i) => {
                let b = self.st.bookmarks.remove(i);
                self.write_state();
                self.say(tr!("“{}” removed from favorites", b.name));
            }
            Do::Sync(cmd) => {
                let d = crate::util::quote(&self.other().dir.join("")).to_string_lossy().into_owned();
                self.prompt(PromptKind::Shell(false), tr!("Synchronize (rsync)"), "", format!("{cmd} -- %s {d}"));
            }
        }
    }

    /// Chiffre enfoncé : on attend de savoir s'il est tapé ou maintenu.
    fn slot_key(&mut self, n: char) {
        if self.press.as_ref().is_none_or(|p| p.n != n) {
            self.press = Some(Press { n, key: self.last_key, start: Instant::now(), saved: false });
        }
    }

    /// Chiffre relâché : y aller, sauf si l'appui long vient de mémoriser.
    fn slot_release(&mut self) {
        let Some(p) = self.press.take().filter(|p| !p.saved) else { return };
        match self.st.slots.get(&p.n.to_string()).cloned() {
            Some(d) => self.cd(d),
            None => self.say(tr!("Slot {0} is free: hold {0} to store this folder there", p.n)),
        }
    }

    /// Chiffre toujours enfoncé : au bout d'une demi-seconde, mémoriser.
    fn slot_hold(&mut self, focused: bool) {
        if self.press.is_none() {
            return;
        }
        if !focused || !self.grab() {
            // Le relâchement ne nous parviendra pas.
            self.press = None;
            return;
        }
        const HOLD: Duration = Duration::from_millis(500);
        let p = self.press.as_mut().unwrap();
        if p.saved {
            return;
        }
        match HOLD.checked_sub(p.start.elapsed()).filter(|d| !d.is_zero()) {
            Some(left) => self.ctx.request_repaint_after(left),
            None => {
                p.saved = true;
                let n = p.n;
                let d = self.tab().dir.clone();
                self.save_slot(n, d);
            }
        }
    }

    fn save_slot(&mut self, n: char, d: PathBuf) {
        self.say(tr!("Slot {n} → {}", tilde(&d)));
        self.st.slots.insert(n.into(), d);
        self.write_state();
    }

    // ------------------------------------------------------------ clavier
    /// Donne la main au panneau survolé, avant les touches qui suivent.
    fn follow(&mut self, ctx: &Context, events: &[Event], grab: bool) {
        let busy = !grab || self.edit.is_some() || !self.cfg.survol_actif || self.quick || self.viewer.is_some() || self.map.is_some() || self.chord.is_some() || self.press.is_some() || self.drag.is_some() || self.tab_drag.is_some();
        let busy = busy || self.panels[self.focus].multi.is_some() || ctx.input(|i| i.pointer.any_down());
        for e in events {
            match e {
                Event::PointerMoved(q) => self.hover.moved(*q, self.focus, Instant::now()),
                Event::PointerGone | Event::PointerButton { .. } => self.hover.forget(),
                Event::Text(_) | Event::Key { pressed: true, .. } | Event::Copy | Event::Cut | Event::Paste(_) | Event::PasteImage(_) if !busy => {
                    if let Some(s) = self.hover.typed() {
                        self.set_focus(s);
                    }
                }
                _ => {}
            }
        }
        if busy {
            self.hover.forget();
        }
    }

    fn grab(&self) -> bool {
        let p = &self.panels;
        if self.diff.is_some() {
            return false;
        }
        let editing = p.iter().any(|p| p.rename.is_some() || p.path_edit.is_some());
        if let Some(v) = &self.viewer {
            return !v.finding;
        }
        self.dialog.is_none() && !editing && !egui::Popup::is_any_open(&self.ctx) && self.question().is_none()
    }

    fn keys(&mut self) {
        let mut alt = self.ctx.input(|i| i.modifiers.alt);
        let mut keys = std::mem::take(&mut self.keys).into_iter().peekable();
        // Barres d'outils en rangement : le clavier ne sert qu'à en sortir.
        if self.edit.is_some() {
            if keys.any(|e| matches!(e, Event::Key { key: Key::Escape | Key::Enter, pressed: true, .. })) {
                self.end_edit();
            }
            return;
        }
        // Un onglet à la main : Échap le repose, le reste attend.
        if self.tab_drag.as_ref().is_some_and(|d| d.live) {
            if keys.any(|e| matches!(e, Event::Key { key: Key::Escape, pressed: true, .. })) {
                self.tab_drag = None;
            }
            return;
        }
        while let Some(e) = keys.next() {
            if self.viewer.is_some() {
                self.viewer_key(e);
                continue;
            }
            if self.map.is_some() {
                if self.dialog.is_some() {
                    break;
                }
                if let Event::Key { key, pressed: true, modifiers: m, .. } = e
                    && !m.ctrl
                    && !m.alt
                {
                    let go = self.map.as_mut().and_then(|v| v.key(key, &self.ix, &self.ctx));
                    self.map_go(go);
                }
                continue;
            }
            if self.dialog.is_none() && self.panels[self.focus].multi.is_some() {
                self.carets_event(e);
                continue;
            }
            if self.dialog.is_none() && self.chord.is_none() && self.tab().term().is_some() {
                if let Event::Key { modifiers: m, .. } = &e {
                    alt = m.alt;
                }
                // Une touche qui écrit n'est que son caractère, quel que soit
                // le nom que lui donne un clavier inhabituel.
                let writes = matches!(e, Event::Key { pressed: true, .. }) && matches!(keys.peek(), Some(Event::Text(_)));
                // Super+C : `eframe` le signale par ce relâché, juste après.
                let copy = matches!(e, Event::Copy) && keys.next_if(|e| matches!(e, Event::Key { key: Key::Copy, pressed: false, .. })).is_some();
                if copy {
                    if let Some(t) = self.tab().term() {
                        t.copy();
                    }
                } else if !writes {
                    self.term_key(e, alt);
                }
                continue;
            }
            // Une touche précédente a ouvert une boîte : le reste lui revient.
            if self.dialog.is_some() || self.panels[self.focus].rename.is_some() {
                break;
            }
            match e {
                Event::Text(t) if !alt => t.chars().for_each(|c| self.letter(c)),
                Event::Copy => self.run(Cmd::ClipCopy),
                Event::Cut => self.run(Cmd::ClipCut),
                Event::Paste(_) | Event::PasteImage(_) => self.run(Cmd::ClipPaste),
                Event::Key { key, physical_key, pressed: false, .. } => {
                    let same = |p: &Press| p.key == physical_key.or(Some(key)) || key.name() == p.n.to_string();
                    if self.press.as_ref().is_some_and(same) {
                        self.slot_release();
                    }
                }
                // Échap maintenu ne vaut pas un double appui.
                Event::Key { key: Key::Escape, repeat: true, .. } => {}
                Event::Key { key, modifiers: m, physical_key, repeat, .. } => {
                    alt = m.alt;
                    self.last_key = physical_key.or(Some(key));
                    self.fresh = !repeat;
                    self.key(key, m, physical_key);
                }
                _ => {}
            }
        }
    }

    /// Dans un terminal, tout va au programme, sauf ces quelques raccourcis.
    fn term_key(&mut self, e: Event, alt: bool) {
        // Ctrl+P reste au programme (historique du shell) : F1 ouvre la palette.
        if matches!(&e, Event::Key { key: Key::F1, pressed: true, modifiers: m, .. } if m.is_none()) {
            return self.run(Cmd::Palette);
        }
        if let Event::Key { key, pressed: true, modifiers: m, .. } = &e
            && m.ctrl
            && !m.alt
        {
            let s = self.focus;
            let many = self.tab().terms().is_some_and(|g| g.many());
            match (m.shift, key) {
                (false, Key::Tab) => return self.run(Cmd::NextTab),
                (true, Key::Tab) => return self.run(Cmd::PrevTab),
                (true, Key::ArrowLeft | Key::ArrowRight) => return self.set_focus(1 - s),
                // Celui-ci seulement, pas tout le groupe.
                (true, Key::W) => return self.close_term(s, self.tab().terms().map_or(0, |g| g.on())),
                (true, Key::T) => return self.run(Cmd::TermHere),
                (true, Key::ArrowDown) if many => return self.run(Cmd::NextTerm),
                (true, Key::ArrowUp) if many => return self.run(Cmd::PrevTerm),
                (true, Key::P) => return self.run(Cmd::Palette),
                (true, Key::M) => return self.run(Cmd::Memory),
                (true, Key::N) => return self.run(Cmd::Network),
                (false, Key::Comma) => return self.run(Cmd::Settings),
                (true, Key::R) => return self.run(Cmd::RenameTab),
                _ => {}
            }
        }
        if let Some(t) = self.tab_mut().term_mut() {
            t.event(e, alt);
        }
    }

    fn viewer_key(&mut self, e: Event) {
        let ctx = self.ctx.clone();
        let Some(v) = &mut self.viewer else { return };
        match e {
            Event::Text(t) => v.typed(&t, &ctx),
            Event::Key { key, pressed: true, modifiers: m, .. } => match key {
                Key::Escape | Key::F3 | Key::Q | Key::F10 => self.viewer = None,
                Key::F4 => {
                    self.viewer = None;
                    self.run(Cmd::Edit);
                }
                Key::ArrowLeft | Key::ArrowRight if v.is_image() && self.dialog.is_none() && v.temp.is_none() => {
                    let d: isize = if key == Key::ArrowRight { 1 } else { -1 };
                    let t = self.tab_mut();
                    let mut r = t.cur as isize + d;
                    while let Some(e) = usize::try_from(r).ok().and_then(|r| t.entry(r)).cloned() {
                        if crate::theme::kind(&e) == crate::theme::Kind::Image {
                            t.move_to(r);
                            let p = t.current_path().unwrap();
                            self.reel.call(self.viewer.as_ref(), &p, &ctx);
                            break;
                        }
                        r += d;
                    }
                }
                _ => {
                    v.key(key, m.ctrl, &ctx);
                }
            },
            _ => {}
        }
    }

    fn letter(&mut self, c: char) {
        if let Some(ch) = self.chord {
            let (_, items) = self.chord_items(ch);
            match items.into_iter().find(|i| i.0 == c.to_string()) {
                Some(i) => self.act(i.2),
                None => self.chord = None,
            }
            return;
        }
        use Cmd::*;
        let cmd = match c {
            ' ' => return self.toggle_down(true),
            'j' => return self.walk(1),
            'k' => return self.walk(-1),
            'G' => return self.step(isize::MAX / 2),
            'h' => Up,
            'l' => Enter,
            'H' => Back,
            'L' => Forward,
            'y' => Copy,
            'm' => Move,
            'x' => ClipCut,
            'p' => ClipPaste,
            'P' => ClipPasteForce,
            'Y' | 'X' => {
                self.clip = None;
                return;
            }
            'd' => Trash,
            'D' => Delete,
            'a' => Create,
            'e' => Edit,
            'r' => Rename,
            'R' => Sync,
            '.' => Hidden,
            'f' => Filter,
            's' => FindName,
            'S' => FindText,
            '/' => Seek,
            'n' | 'N' => {
                let (s, cur, len) = (self.last_seek.clone(), self.tab().cur, self.tab().view.len().max(1));
                let from = if c == 'n' { (cur + 1) % len } else { (cur + len - 1) % len };
                self.tab_mut().seek(&s, from, c == 'N');
                return;
            }
            'c' => return self.chord = Some(Chord::Copy),
            'o' | ',' => return self.chord = Some(Chord::Sort),
            'B' => BookmarkHere,
            'b' => return self.chord = Some(Chord::Book),
            'g' => Bookmarks,
            'C' => Pack,
            'E' => UnpackHere,
            'O' => OpenWith,
            't' => Terminal,
            'T' => GoTrash,
            'F' => Find,
            '=' => Compare,
            'M' => Volumes,
            'u' | 'U' => Unpack,
            'w' if self.panels[self.focus].tabs.len() == 1 => return self.say(tr!("Last tab of the panel: it stays open")),
            'w' => CloseTab,
            'W' => Jobs,
            'z' => Zoxide,
            ':' => Shell,
            ';' => ShellBg,
            'i' => Props,
            '?' | '~' => Help,
            'q' => Quick,
            'Q' => Map,
            '+' => SelectMask,
            '-' => UnselectMask,
            '*' => Invert,
            '[' => PrevTab,
            ']' => NextTab,
            '1'..='9' => return self.slot_key(c),
            _ => return,
        };
        self.run(cmd);
    }

    /// Copie ou coupe en mémoire, à coller plus tard.
    pub fn keep(&mut self, targets: Vec<PathBuf>, cut: bool) {
        openers::clipboard_files(&targets);
        let n = targets.len();
        self.say(if cut { trn!(n, "{n} item to move", "{n} items to move") } else { trn!(n, "{n} item copied to memory: p to paste", "{n} items copied to memory: p to paste") });
        self.cut.clear();
        if cut {
            for p in &targets {
                if let (Some(d), Some(n)) = (p.parent(), p.file_name()) {
                    self.cut.entry(d.into()).or_default().insert(n.into());
                }
            }
        }
        self.clip = Some((targets, cut));
        self.tab_mut().marks.clear();
        self.marks_changed();
    }

    fn step(&mut self, d: isize) {
        let t = self.tab_mut();
        t.move_to((t.cur as isize).saturating_add(d));
        self.panels[self.focus].anchor = self.tab().cur;
    }

    /// Une ligne plus bas ou plus haut. Au bout de la liste, une touche maintenue
    /// s'arrête ; un nouvel appui passe à l'autre bout.
    fn walk(&mut self, d: isize) {
        let round = self.fresh;
        self.tab_mut().walk(d, round);
        self.panels[self.focus].anchor = self.tab().cur;
    }

    fn toggle_down(&mut self, measure: bool) {
        let t = self.tab_mut();
        let Some(e) = t.current().cloned() else { return self.step(1) };
        let i = t.index(t.cur).unwrap();
        if !t.marks.remove(&i) {
            t.marks.insert(i);
        }
        let p = t.path_of(&e);
        self.step(1);
        // Espace mesure aussi un dossier que le calcul automatique évite (réseau).
        if measure && e.sizable() && self.ix.get(e.key).is_none() && !matches!(self.tab().src, Source::Archive(_)) {
            self.ix.force([p]);
        }
        self.marks_changed();
    }

    fn sweep(&mut self, to: isize) {
        self.tab_mut().sweep(to);
        self.marks_changed();
    }

    fn key(&mut self, k: Key, m: egui::Modifiers, phys: Option<Key>) {
        use Cmd::*;
        let page = self.panels[self.focus].rows.saturating_sub(1).max(1) as isize;
        let cur = self.tab().cur as isize;
        let end = isize::MAX / 2;
        let esc = self.esc.take();
        if k == Key::Escape {
            if self.chord.take().is_some() || self.drag.take().is_some() {
                return;
            }
            self.toast = None;
            // Ce qui annule quelque chose ne compte pas pour quitter.
            let mut used = self.clip.take().is_some() || !self.tab().marks.is_empty();
            if !self.tab().filter.is_empty() {
                self.live(PromptKind::Filter, "");
                used = true;
            }
            if self.quick {
                self.run(Quick);
                used = true;
            }
            self.run(SelectNone);
            if !used {
                if esc.is_some_and(|t| t.elapsed() < Duration::from_millis(800)) {
                    return self.quit();
                }
                self.esc = Some(Instant::now());
                self.toast = Some((tr!("Press Esc once more to quit").into(), Instant::now(), false));
            }
            return;
        }
        if self.chord.is_some() {
            if self.chord == Some(Chord::Go) {
                self.fav_key(k);
            }
            return; // les accords se jouent au caractère
        }
        let cmd = match (m.ctrl, m.alt, m.shift, k) {
            (false, false, false, Key::ArrowDown) => return self.walk(1),
            (false, false, false, Key::ArrowUp) => return self.walk(-1),
            (false, false, false, Key::PageDown) => return self.step(page),
            (false, false, false, Key::PageUp) => return self.step(-page),
            (false, false, false, Key::Home) => return self.step(-end),
            (false, false, false, Key::End) => return self.step(end),
            (false, false, true, Key::ArrowDown) => return self.sweep(cur + 1),
            (false, false, true, Key::ArrowUp) => return self.sweep(cur - 1),
            (false, false, true, Key::PageDown) => return self.sweep(cur + page),
            (false, false, true, Key::PageUp) => return self.sweep(cur - page),
            (false, false, true, Key::Home) => return self.sweep(0),
            (false, false, true, Key::End) => return self.sweep(end),
            (false, false, false, Key::ArrowLeft | Key::Backspace) | (true, _, _, Key::PageUp) => Up,
            (false, false, false, Key::ArrowRight | Key::Enter) | (true, _, _, Key::PageDown) => Enter,
            (false, false, false, Key::Insert) => return self.toggle_down(false),
            (false, false, _, Key::Tab) => return self.set_focus(1 - self.focus),
            (false, false, false, Key::Delete | Key::F8) => Trash,
            (false, false, true, Key::Delete | Key::F8) => Delete,
            (false, false, false, Key::F1) => Palette,
            (false, false, false, Key::F2) => Rename,
            (false, false, true, Key::F2) => CompareDirs,
            (false, false, false, Key::F3) => View,
            (false, false, false, Key::F4) => Edit,
            (false, false, true, Key::F4) => EditTerm,
            (false, false, false, Key::F5) => Copy,
            (false, false, true, Key::F5) => Duplicate,
            (false, false, false, Key::F6) => Move,
            (false, false, true, Key::F6) => Rename,
            (false, false, false, Key::F7) => Mkdir,
            (false, true, _, Key::ArrowLeft) => Back,
            (false, true, _, Key::ArrowRight) => Forward,
            (false, true, _, Key::Enter) => Props,
            (false, false, true, Key::Enter) => OpenWith,
            (false, true, _, Key::L) => FollowLink,
            (false, true, _, Key::F1 | Key::F2) => {
                self.set_focus((k == Key::F2) as usize);
                Volumes
            }
            (false, true, _, Key::F5) => Pack,
            (false, true, _, Key::F7) => Find,
            (false, true, _, Key::F9) => Unpack,
            (false, true, _, Key::O) => SameDir,
            (false, true, _, Key::R) => Rename,
            (false, true, _, Key::Plus) => SelectExt,
            (false, true, false, Key::Equals) => CompareHead,
            (false, true, ..) => {
                let d = [k, phys.unwrap_or(k)].into_iter().find_map(|k| k.name().parse::<u8>().ok()).filter(|d| (1..=9).contains(d));
                if let Some(d) = d {
                    let dir = self.tab().dir.clone();
                    self.save_slot((b'0' + d) as char, dir);
                }
                return;
            }
            (true, _, _, Key::Comma) => Settings,
            (true, _, _, Key::A) => SelectAll,
            (true, _, _, Key::R) => Refresh,
            (true, _, _, Key::T) => NewTab,
            (true, _, _, Key::W) => CloseTab,
            (true, _, false, Key::Tab) => NextTab,
            (true, _, true, Key::Tab) => PrevTab,
            (true, _, true, Key::ArrowLeft | Key::ArrowRight) => return self.set_focus(1 - self.focus),
            (true, _, _, Key::U) => Swap,
            (true, _, true, Key::D) => BookmarkHere,
            (true, _, _, Key::D) => Bookmarks,
            (true, _, true, Key::M) => Memory,
            (true, _, true, Key::N) => Network,
            (true, _, _, Key::M) => MultiRename,
            (true, _, _, Key::P) => Palette,
            (true, _, _, Key::Q) => Quick,
            (true, _, _, Key::S) => Filter,
            (true, _, _, Key::F) => Find,
            (true, _, _, Key::L) => GoPath,
            (true, _, _, Key::H) => Hidden,
            (true, _, _, Key::V) => ClipPaste,
            (true, _, false, Key::Z) => Undo,
            (true, _, _, Key::Insert) => ClipCopy,
            (true, _, _, Key::Backslash) => GoRoot,
            (true, _, _, Key::ArrowLeft | Key::ArrowRight) => OpenOther,
            (true, _, _, Key::F3) => SortName,
            (true, _, _, Key::F4) => SortExt,
            (true, _, _, Key::F5) => SortDate,
            (true, _, _, Key::F6) => SortSize,
            _ => return,
        };
        self.run(cmd);
    }

    pub fn set_focus(&mut self, s: usize) {
        if self.focus != s {
            let p = &mut self.panels[self.focus];
            (p.rename, p.path_edit) = (None, None);
            self.focus = s;
        }
    }

    fn end_diff(&mut self) {
        if let Some(d) = self.diff.take() {
            d.close(&self.ctx, &self.th, &self.fonts);
        }
    }

    fn quit(&mut self) {
        if self.running() && !self.quitting {
            self.dialog = Some(Dialog::Quit);
        } else {
            self.quitting = true;
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    pub fn quit_now(&mut self) {
        self.jobs.iter().for_each(|j| j.stop());
        self.quitting = true;
        self.quit();
    }

    /// `--images` : durée de l'image précédente, et un bilan en quittant.
    fn report(&mut self, last: Option<f32>) {
        let Some(ms) = last.map(|s| s * 1000.0).filter(|_| self.frames > 4) else { return };
        let slow = ms > 1000.0 / 120.0;
        self.seen = (self.seen.0 + 1, self.seen.1 + u32::from(slow), self.seen.2.max(ms));
        if slow {
            println!("{}", tr!("frame {}: {ms:.1} ms", self.frames));
        }
    }

    fn save_state(&mut self) {
        let tab_state = |t: &Tab| {
            let g = t.terms().filter(|g| g.many());
            TabState {
                dir: t.dir.clone(),
                sort: t.sort,
                rev: t.rev,
                term: t.term().map(|s| s.id.clone()),
                name: t.term().and_then(|s| s.name.clone()),
                group: g.and_then(|g| g.name.clone()),
                terms: g.map_or(vec![], |g| g.shells().iter().map(|s| TermState { id: s.id.clone(), dir: s.dir.clone(), name: s.name.clone() }).collect()),
            }
        };
        self.st.focus = self.focus;
        self.st.sides = self
            .panels
            .iter()
            .map(|p| SideState { active: p.active, tabs: p.tabs.iter().map(tab_state).collect() })
            .collect();
        self.write_state();
    }

    /// Le disque peut faire attendre : jamais dans le fil d'affichage.
    pub fn write_state(&mut self) {
        self.save_at = None;
        if let Some(h) = self.saver.take() {
            let _ = h.join();
        }
        let st = self.st.clone();
        self.saver = Some(std::thread::spawn(move || st.save()));
    }

    // ------------------------------------------------------------- écran
    fn panel_acts(&mut self, slot: usize, acts: Vec<Act>) {
        for a in acts {
            match a {
                Act::Focus => {
                    self.set_focus(slot);
                    self.chord = None;
                }
                Act::Say(t) => self.say(t),
                Act::Cursor(r) => {
                    self.panels[slot].tab_mut().cur = r;
                    self.panels[slot].anchor = r;
                }
                Act::Toggle(r) => {
                    let t = self.panels[slot].tab_mut();
                    t.cur = r;
                    if let Some(n) = t.index(r) {
                        if !t.marks.remove(&n) {
                            t.marks.insert(n);
                        }
                    }
                    self.panels[slot].anchor = r;
                    self.marks_changed();
                }
                Act::Range(r) => {
                    let a = self.panels[slot].anchor;
                    let t = self.panels[slot].tab_mut();
                    // Départ et arrivée déjà cochés : on décoche l'intervalle.
                    let off = t.marked(a) && t.marked(r);
                    for n in (a.min(r)..=a.max(r)).filter_map(|i| t.index(i)).collect::<Vec<_>>() {
                        if off {
                            t.marks.remove(&n);
                        } else {
                            t.marks.insert(n);
                        }
                    }
                    t.cur = r;
                    self.marks_changed();
                }
                Act::Open(r) => {
                    self.panels[slot].tab_mut().cur = r;
                    self.enter();
                }
                Act::Go(p) => {
                    self.set_focus(slot);
                    let want = self.panels[slot].tab().dir.strip_prefix(&p).ok().and_then(|r| r.iter().next()).map(|n| n.to_string_lossy().into_owned());
                    self.go(slot, p, want);
                }
                Act::GoInner(i) => {
                    self.set_focus(slot);
                    self.go_inner(slot, i, None);
                }
                Act::Outer(n) => {
                    self.set_focus(slot);
                    for _ in 0..n {
                        self.go_inner(slot, String::new(), None);
                        self.up();
                    }
                }
                Act::OpenTab(p) => self.new_tab(slot, p),
                Act::SelectTab(i) => {
                    self.set_focus(slot);
                    self.select_tab(slot, i);
                }
                Act::CloseTab(i) => self.close_tab(slot, i),
                Act::HoldTab(i, grab, w, text) => {
                    let Some(start) = self.ctx.input(|i| i.pointer.latest_pos()) else { continue };
                    self.tab_drag = Some(TabDrag { from: slot, i, n: self.panels[slot].tabs.len(), grab, w, text, start, live: false, x: start.x - grab * w, lag: 0.0, last: (slot, true), sink: 0.0, sub: None });
                }
                Act::HoldTerm(j, grab, w, text) => {
                    let Some(start) = self.ctx.input(|i| i.pointer.latest_pos()) else { continue };
                    let p = &self.panels[slot];
                    let sub = p.tab().terms().map(|g| (j, g.shells().len()));
                    self.tab_drag = Some(TabDrag { from: slot, i: p.active, n: p.tabs.len(), grab, w, text, start, live: false, x: start.x - grab * w, lag: 0.0, last: (slot, true), sink: 1.0, sub });
                }
                Act::NameTab(i) => {
                    self.set_focus(slot);
                    self.select_tab(slot, i);
                    match self.tab().terms().filter(|g| g.many()) {
                        Some(_) => {
                            let n = self.tab().title();
                            self.prompt(PromptKind::GroupName, tr!("Group name"), tr!("Empty: back to the project name"), n);
                        }
                        None => self.run(Cmd::RenameTab),
                    }
                }
                Act::SelectTerm(i) => {
                    self.set_focus(slot);
                    if self.panels[slot].tab().terms().is_some_and(|g| g.on() != i) {
                        self.select_term(slot, i);
                    }
                }
                Act::CloseTerm(i) => {
                    self.set_focus(slot);
                    self.close_term(slot, i);
                }
                Act::NameTerm(i) => {
                    self.set_focus(slot);
                    self.select_term(slot, i);
                    self.run(Cmd::RenameTab);
                }
                Act::Favorites => {
                    let open = self.chord == Some(Chord::Go) && self.focus == slot;
                    self.set_focus(slot);
                    if open { self.chord = None } else { self.open_favs() }
                }
                Act::Sort(s) => {
                    self.set_focus(slot);
                    self.sort(s, None);
                }
                Act::EditPath => {
                    self.set_focus(slot);
                    self.run(Cmd::GoPath);
                }
                Act::PathDone(p) => {
                    self.panels[slot].path_edit = None;
                    if let Some(s) = p.as_ref().and_then(|p| crate::net::server_only(p.trim())) {
                        self.network(Some(s));
                    } else if let Some(p) = p {
                        let p = normalize(&self.panels[slot].tab().dir.join(expand_tilde(p.trim())));
                        if crate::net::split(&p).is_none() && p.is_file() { self.reveal(&p) } else { self.go(slot, p, None) }
                    }
                }
                Act::RenameDone(r) => self.rename_done(slot, r),
                Act::CaretsDone => self.carets_done(slot, true),
                Act::DragStart(r) => {
                    let t = self.panels[slot].tab();
                    if let Source::Archive(a) = &t.src {
                        let Some(e) = t.entry(r) else { continue };
                        let m = |n: &str| PathBuf::from(a.full(n));
                        let v = if t.marked(r) { t.targets().iter().map(|e| m(&e.name)).collect() } else { vec![m(&e.name)] };
                        self.drag = Some((slot, v));
                        continue;
                    }
                    let v = match t.entry(r) {
                        Some(_) if t.marked(r) => t.target_paths(),
                        Some(e) => vec![t.path_of(e)],
                        None => continue,
                    };
                    self.drag = Some((slot, v));
                }
                Act::Cmd(c) => self.run(c),
            }
        }
    }

    /// Suit l'onglet tenu : ce que chaque panneau doit en montrer.
    fn pull_tab(&mut self, rects: [Rect; 2], full: Rect) -> [Option<Pull>; 2] {
        let Some(d) = &mut self.tab_drag else { return [None; 2] };
        let (held, freed, pos) = self.ctx.input(|i| (i.pointer.primary_down(), i.pointer.primary_released(), i.pointer.latest_pos()));
        let from = &self.panels[d.from];
        // Lâché sans avoir bougé, ou la rangée a changé entre-temps.
        let lost = from.active != d.i || from.tabs.len() != d.n || self.dialog.is_some() || d.sub.is_some_and(|(j, n)| from.tab().terms().is_none_or(|g| g.on() != j || g.shells().len() != n));
        let Some(pos) = pos.filter(|_| !lost && (held || freed)) else {
            self.tab_drag = None;
            return [None; 2];
        };
        d.live |= held && pos.distance(d.start) > 6.0;
        if !d.live {
            if !held {
                self.tab_drag = None;
            }
            return [None; 2];
        }
        // Hors de la fenêtre, ou sur son propre panneau : il revient à sa place.
        let (inside, near) = (full.contains(pos), if pos.x < (rects[0].right() + rects[1].left()) / 2.0 { 0 } else { 1 });
        let to = if inside && !self.quick { near } else { d.from };
        // Un terminal lâché sur celui de l'autre panneau rejoint son onglet.
        let term = from.tab().term().is_some();
        let join = to != d.from && term && self.panels[to].tab().term().is_some() && pos.y >= rects[to].top() + crate::panel::TABS_H;
        let band = !join && inside && rects[to].x_range().contains(pos.x) && pos.y < rects[to].top() + crate::panel::TABS_H + 14.0;
        // Un terminal de groupe : hors des rangées d'onglets, il reste dans la sienne.
        let sub = d.sub.map(|s| s.0);
        let low = pos.y - rects[to].top() - crate::panel::TABS_H;
        let band = band && !(sub.is_some() && to == d.from && low >= 0.0);
        let row = (sub.is_some() && to == d.from && !band).then_some(inside && (0.0..crate::panel::GROUP_H + 14.0).contains(&low));
        [0, 1].map(|s| Some(Pull { own: (s == d.from && sub.is_none()).then_some(d.i), sub: sub.filter(|_| s == d.from), row: row.filter(|_| s == to), here: s == to && !join && row.is_none(), band, join: s == to && join, term, pos, grab: d.grab, text: d.text }))
    }

    /// L'onglet tenu coulisse dans la rangée ; lâché, il prend sa place.
    fn drop_tab_held(&mut self, pulls: [Option<Pull>; 2], rects: [Rect; 2]) {
        let Some(d) = self.tab_drag.as_mut().filter(|d| d.live) else { return };
        let Some((to, pull)) = pulls.iter().enumerate().find_map(|(s, p)| p.filter(|p| p.here || p.join || p.row.is_some()).map(|p| (s, p))) else { return };
        self.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let q = &self.panels[to];
        let (view, off) = (q.tab_view, q.tab_off);
        let onto = q.onto;
        // Bord gauche à l'écran et largeur de sa place.
        let place = if pull.join || pull.row.is_some() { q.joint.map(|r| (r.left(), r.width())) } else { q.landing.map(|l| (view.min - off + l.x, l.w)) };
        let Some((left, wide)) = place else { return };
        if self.ctx.input(|i| i.pointer.primary_down()) {
            // Il prend peu à peu la largeur de sa place.
            let dt = self.ctx.input(|i| i.stable_dt).min(0.04);
            let gap = wide - d.w;
            d.w += if gap.abs() > 0.5 { gap * (1.0 - (-18.0 * dt).exp()) } else { gap };
            // Sur la rangée il suit la souris ; ailleurs il attend à sa place.
            let follow = pull.band || pull.row == Some(true);
            let goal = if follow {
                let view = if pull.band { view } else { q.list_rect.x_range().shrink(7.0) };
                (pull.pos.x - d.grab * d.w).min(view.max - d.w).max(view.min)
            } else {
                left
            };
            if !follow || d.last != (to, follow) {
                d.lag = d.x - goal;
            }
            d.last = (to, follow);
            d.lag *= (-20.0 * dt).exp();
            if d.lag.abs() < 0.4 {
                d.lag = 0.0;
            }
            d.x = goal + d.lag;
            // Au-dessus d'un onglet à rejoindre, il descend : on voit lequel.
            let deep = (pull.join || pull.row.is_some() || onto.is_some()) as u8 as f32;
            d.sink += (deep - d.sink) * (1.0 - (-20.0 * dt).exp());
            if (deep - d.sink).abs() < 0.01 {
                d.sink = deep;
            }
            if d.lag != 0.0 || gap.abs() > 0.5 || d.sink != deep {
                self.ctx.request_repaint();
            }
            // Posé sur la rangée, au-dessus du trait du panneau.
            let top = rects[to].top();
            let (high, low) = (top + 5.0 + (crate::panel::TABS_H - 2.0) * d.sink, top + crate::panel::TABS_H - 1.0 + crate::panel::GROUP_H * d.sink);
            let r = Rect::from_min_max(pos2(d.x, high), pos2(d.x + d.w, low));
            let p = self.ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("onglet-tenu")));
            crate::panel::held_tab(&p, r, self.panels[d.from].tab(), d.sub.map(|s| s.0), self.cfg.taille_police, &self.th);
            return;
        }
        let (from, i, x, w, sub) = (d.from, d.i, d.x - view.min + off, d.w, d.sub);
        self.tab_drag = None;
        if let Some((j, _)) = sub {
            let onto = onto.or(pull.join.then_some(self.panels[to].active));
            self.drop_term(from, j, to, onto, pull.row, [x, w]);
            return self.ctx.request_discard("terminal déplacé");
        }
        if let Some(k) = onto.or(pull.join.then_some(self.panels[to].active)) {
            self.join_tab(from, i, to, k);
            return self.ctx.request_discard("onglet réuni");
        }
        let Some(land) = self.panels[to].landing else { return };
        // De là où on le lâche, il glisse jusqu'à sa place.
        self.move_tab(from, i, to, land, [x, w]);
        self.ctx.request_discard("onglet déplacé");
    }

    /// Le terminal `j` du groupe affiché dans `from`, lâché : rangé parmi les siens,
    /// réuni à l'onglet `onto` du panneau `to`, ou mis dans son propre onglet.
    fn drop_term(&mut self, from: usize, j: usize, to: usize, onto: Option<usize>, row: Option<bool>, seen: [f32; 2]) {
        if let Some(moved) = row {
            let at = self.panels[from].joint_at;
            if moved && at != j {
                if let Some(g) = self.panels[from].tab_mut().terms_mut() {
                    g.shift(j, at);
                }
                self.group_changed(from);
            }
            return;
        }
        let land = self.panels[to].landing;
        if onto.is_none() && land.is_none() {
            return;
        }
        let Some(t) = self.eject_term(from, j) else { return };
        let q = &mut self.panels[to];
        if let Some(k) = onto {
            if let (Source::Term(more), Some(g)) = (t.src, q.tabs[k].terms_mut()) {
                g.join(*more);
            }
            q.active = k;
        } else if let Some(land) = land {
            let at = land.at.min(q.tabs.len());
            q.tabs.insert(at, t);
            if let Some(g) = &mut q.glide {
                g.tabs.insert(at, seen);
            }
            q.active = at;
            q.landed(self.ctx.input(|i| i.time), land, from == to);
        }
        self.set_focus(to);
        if from != to {
            self.select_tab(from, self.panels[from].active);
        }
        self.group_changed(to);
    }

    /// Retire l'onglet `i` d'un panneau, pour le mettre ailleurs.
    fn pluck_tab(&mut self, slot: usize, i: usize) -> Tab {
        let p = &mut self.panels[slot];
        let t = if p.tabs.len() == 1 {
            // Jamais de panneau sans onglet : son dossier reste.
            let stay = Tab::new(p.tab().dir.clone(), p.tab().sort, p.tab().rev);
            std::mem::replace(&mut p.tabs[0], stay)
        } else {
            if let Some(g) = &mut p.glide {
                g.tabs.remove(i);
            }
            p.tabs.remove(i)
        };
        p.active = p.active.min(p.tabs.len() - 1);
        t
    }

    /// Les terminaux de l'onglet `i` rejoignent ceux de l'onglet `k` du panneau `to`.
    fn join_tab(&mut self, from: usize, i: usize, to: usize, k: usize) {
        let is = |s: usize, i: usize| self.panels[s].tabs.get(i).is_some_and(|t| t.term().is_some());
        if !is(from, i) || !is(to, k) || (from, i) == (to, k) {
            return;
        }
        let t = self.pluck_tab(from, i);
        let k = if from == to && k > i { k - 1 } else { k };
        let q = &mut self.panels[to];
        if let (Source::Term(more), Some(g)) = (t.src, q.tabs[k].terms_mut()) {
            g.join(*more);
        }
        q.active = k;
        self.set_focus(to);
        if from != to {
            self.select_tab(from, self.panels[from].active);
        }
        self.group_changed(to);
    }

    fn move_tab(&mut self, from: usize, i: usize, to: usize, land: Landing, seen: [f32; 2]) {
        let at = land.at;
        if from == to {
            let p = &mut self.panels[from];
            let t = p.tabs.remove(i);
            p.tabs.insert(at, t);
            p.active = at;
            if let Some(g) = &mut p.glide {
                g.tabs.remove(i);
                g.tabs.insert(at, seen);
            }
        } else {
            let t = self.pluck_tab(from, i);
            let q = &mut self.panels[to];
            q.tabs.insert(at, t);
            if let Some(g) = &mut q.glide {
                g.tabs.insert(at, seen);
            }
            self.set_focus(to);
            self.select_tab(from, self.panels[from].active);
            self.select_tab(to, at);
        }
        let now = self.ctx.input(|i| i.time);
        self.panels[to].landed(now, land, from == to);
        self.save_at = Some(Instant::now() + Duration::from_millis(300));
    }

    fn drop_files(&mut self) {
        let Some((from, v)) = &self.drag else { return };
        self.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let (up, pos, shift) = self.ctx.input(|i| (i.pointer.any_released(), i.pointer.interact_pos(), i.modifiers.shift));
        let Some(pos) = pos else { return };
        if !up {
            let n = v.len();
            let s = if n == 1 { name_of(&v[0]) } else { tr!("{n} items") };
            let p = self.ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("glisse")));
            let g = p.layout_no_wrap(s, FontId::proportional(self.cfg.taille_police), self.th.bright);
            let r = Rect::from_min_size(pos + vec2(14.0, 12.0), g.size()).expand2(vec2(8.0, 4.0));
            p.rect(r, 5.0, self.th.raised, Stroke::new(1.0, self.th.accent), egui::StrokeKind::Inside);
            p.galley(r.min + vec2(8.0, 4.0), g, self.th.bright);
            return;
        }
        let (from, v) = (*from, v.clone());
        self.drag = None;
        let rh = self.cfg.hauteur_ligne;
        for (i, p) in self.panels.iter().enumerate() {
            if !p.list_rect.contains(pos) || matches!(p.tab().src, Source::List(..) | Source::Places(_)) {
                continue;
            }
            let t = p.tab();
            let mv = shift || i == from;
            // Lâché sur « .. » : vers le dossier parent.
            if p.row_under(pos, rh).is_some_and(|r| t.is_up(r)) {
                let (true, true, Some(up)) = (t.is_dir(), self.panels[from].tab().is_dir(), t.dir.parent()) else { return };
                let dest = format!("{}/", up.display().to_string().trim_end_matches('/'));
                self.focus = from;
                self.dialog = Some(Dialog::Transfer { src: v, dest, mode: if mv { Mode::Move } else { Mode::Copy }, fresh: true });
                return;
            }
            let on_dir = p.row_under(pos, rh).and_then(|r| t.entry(r)).filter(|e| e.is_dir);
            let source = self.panels[from].tab();
            match (&source.src, &t.src) {
                (Source::Archive(_), Source::Archive(_)) => return,
                (Source::Archive(a), _) => {
                    let d = on_dir.map_or(t.dir.clone(), |e| t.path_of(e));
                    let members = v.iter().map(|p| p.to_string_lossy().into_owned()).collect();
                    let mv = mv && a.why_readonly().is_none();
                    let mode = Mode::Extract { archive: a.file.clone(), members, strip: a.depth(), mv };
                    self.focus = from;
                    self.dialog = Some(Dialog::Transfer { src: v, dest: format!("{}/", d.display()), mode, fresh: true });
                    return;
                }
                (_, Source::Archive(a)) => {
                    if let Some(w) = a.why_readonly() {
                        return self.warn(w);
                    }
                    let into = on_dir.map_or(a.inner.clone(), |e| a.full(&e.name));
                    let dest = format!("{}/{into}", a.label);
                    self.focus = from;
                    self.dialog = Some(Dialog::Transfer { src: v, dest, mode: Mode::Into { archive: a.file.clone(), into, mv: shift }, fresh: true });
                    return;
                }
                _ => {}
            }
            let sub = p.row_under(pos, rh).and_then(|r| t.entry(r)).filter(|e| e.is_dir).map(|e| t.path_of(e)).filter(|d| !v.contains(d));
            if i == from && sub.is_none() {
                return;
            }
            let d = sub.unwrap_or(t.dir.clone());
            let dest = format!("{}/", d.display().to_string().trim_end_matches('/'));
            self.focus = from;
            self.dialog = Some(Dialog::Transfer { src: v, dest, mode: if mv { Mode::Move } else { Mode::Copy }, fresh: true });
            return;
        }
    }

    fn question(&self) -> Option<Arc<Job>> {
        self.jobs.iter().find(|j| j.question.lock().unwrap().is_some() || j.short.lock().unwrap().is_some() || j.root.lock().unwrap().is_some()).cloned()
    }

    fn overlay(&mut self, full: Rect) {
        let size = self.cfg.taille_police;
        // Accord en cours : ses suites possibles, façon which-key.
        if self.chord == Some(Chord::Go) {
            self.favorites(full);
        } else if let Some(c) = self.chord {
            let (title, items) = self.chord_items(c);
            let mut pick = None;
            let th = self.th.clone();
            let half = self.panels[self.focus].list_rect;
            egui::Area::new(egui::Id::unique("accord"))
                .order(egui::Order::Foreground)
                .anchor(Align2::CENTER_BOTTOM, vec2(half.center().x - full.center().x, -44.0))
                .show(&self.ctx, |ui| {
                    egui::Frame::popup(ui.style()).inner_margin(14).show(ui, |ui| {
                        ui.set_max_width((half.width() - 60.0).clamp(260.0, 560.0));
                        ui.label(egui::RichText::new(title).color(th.dim).small());
                        if items.is_empty() {
                            ui.label(tr!("No favorites. “B” adds the current folder."));
                        }
                        for (k, l, d) in items {
                            let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), size + 8.0), Sense::click());
                            let p = ui.painter();
                            if re.hovered() {
                                p.rect_filled(r, 4.0, th.raised);
                            }
                            p.text(r.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, &k, FontId::monospace(size), th.accent);
                            let g = crate::panel::elide(p, &l, FontId::proportional(size), th.text, r.width() - 34.0);
                            p.galley(pos2(r.left() + 30.0, r.center().y - g.size().y / 2.0), g, th.text);
                            if re.clicked() {
                                pick = Some(d);
                            }
                        }
                    });
                });
            if let Some(d) = pick {
                self.act(d);
            }
        }
        // Tâches qui durent.
        let long: Vec<_> = self.jobs.iter().filter(|j| !j.finished.load(Relaxed) && j.started.elapsed() > Duration::from_millis(350)).cloned().collect();
        if !long.is_empty() && !matches!(self.dialog, Some(Dialog::Jobs)) {
            egui::Area::new(egui::Id::unique("taches")).order(egui::Order::Foreground).anchor(Align2::RIGHT_BOTTOM, vec2(-14.0, -38.0)).show(&self.ctx, |ui| {
                egui::Frame::popup(ui.style()).inner_margin(12).show(ui, |ui| {
                    ui.set_width(360.0);
                    for j in &long {
                        job_ui(ui, j, &self.th);
                    }
                });
            });
        }
        // Message bref.
        if let Some((s, t, bad)) = &self.toast {
            let life = Duration::from_millis(if *bad { 5000 } else { 2200 });
            if t.elapsed() > life {
                self.toast = None;
            } else {
                self.ctx.request_repaint_after(life - t.elapsed());
                let p = self.ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("message")));
                let c = if *bad { self.th.red } else { self.th.bright };
                let g = p.layout(s.clone(), FontId::proportional(size), c, (full.width() - 60.0).min(620.0));
                let r = Rect::from_center_size(pos2(full.center().x, full.bottom() - 52.0 - g.size().y / 2.0), g.size()).expand2(vec2(16.0, 9.0));
                p.rect(r, 8.0, mix(self.th.bg, self.th.text, 0.09), Stroke::new(1.0, alpha(if *bad { self.th.red } else { self.th.accent }, 0.6)), egui::StrokeKind::Inside);
                p.galley(r.min + vec2(16.0, 9.0), g, c);
            }
        }
    }

    fn open_favs(&mut self) {
        self.chord = Some(Chord::Go);
        self.fav = (None, true);
    }

    /// Ajoute le dossier affiché aux favoris, sans rien demander.
    pub fn bookmark_here(&mut self) {
        let Some((name, path)) = self.tab().folder().map(|(n, d)| (n, d.to_path_buf())) else {
            return self.warn(tr!("Only a real folder can become a favorite"));
        };
        let hint = |k: &str| if k.is_empty() { String::new() } else { tr!(": g then {k}") };
        if let Some(b) = self.st.bookmarks.iter().find(|b| b.path == path) {
            return self.say(tr!("“{}” is already in favorites{}", b.name, hint(&b.key)));
        }
        let key = crate::config::free_key(&name, &self.st.bookmarks);
        self.say(tr!("★ “{name}” added to favorites{}", hint(&key)));
        self.st.bookmarks.push(Bookmark { key, name, path });
        self.write_state();
    }

    /// Flèches et Entrée dans la liste des favoris ; ses lettres passent par `letter`.
    fn fav_key(&mut self, k: Key) {
        let (_, mut items) = self.chord_items(Chord::Go);
        let n = items.len();
        if n == 0 {
            return;
        }
        let cur = self.fav.0;
        self.fav.0 = match k {
            Key::ArrowDown => Some(cur.map_or(0, |c| (c + 1) % n)),
            Key::ArrowUp => Some(cur.map_or(n - 1, |c| (c + n - 1) % n)),
            Key::Home => Some(0),
            Key::End => Some(n - 1),
            Key::Enter => match cur.filter(|&c| c < n) {
                Some(c) => return self.act(items.swap_remove(c).2),
                None => return,
            },
            _ => return,
        };
        self.ctx.data_mut(|d| d.insert_temp(egui::Id::unique("favoris-voir"), true));
    }

    /// Dossiers favoris, déroulés sous l'onglet actif du panneau.
    fn favorites(&mut self, full: Rect) {
        const ROW: f32 = 30.0;
        let size = self.cfg.taille_police;
        let (_, items) = self.chord_items(Chord::Go);
        let marks = self.st.bookmarks.len();
        let th = self.th.clone();
        let panel = &self.panels[self.focus];
        let x = if panel.tab_x.span() > 0.0 { panel.tab_x.min } else { panel.list_rect.left() + 8.0 };
        let top = full.top() + crate::panel::TABS_H + 3.0;
        let w = 400f32.min(full.width() - 40.0);
        let fresh = std::mem::take(&mut self.fav.1);
        let show = self.ctx.data_mut(|d| d.remove_temp::<bool>(egui::Id::unique("favoris-voir"))).is_some();
        let moved = self.ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let mut cur = self.fav.0;
        let mut pick = None;
        let area = egui::Area::new(egui::Id::unique("favoris")).order(egui::Order::Foreground).fixed_pos(pos2(x, top)).constrain_to(full.shrink(8.0)).show(&self.ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(6).show(ui, |ui| {
                ui.set_width(w);
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut row = |ui: &mut Ui, i: usize, key: &str, name: &str, path: &str, extra: bool, icon: crate::icons::Icon| {
                    let (r, re) = ui.allocate_exact_size(vec2(w, ROW), Sense::click());
                    if re.contains_pointer() && moved {
                        cur = Some(i);
                    }
                    let hot = cur == Some(i);
                    if hot && show {
                        re.scroll_to_me(None);
                    }
                    let p = ui.painter();
                    if hot {
                        p.rect_filled(r, 6.0, th.cur);
                    }
                    let (main, soft) = if hot { (th.on_cur, mix(th.cur, th.on_cur, 0.82)) } else { (if extra && key != "," { mix(th.glow, th.bright, 0.25) } else { th.text }, th.dim) };
                    let cy = r.center().y;
                    let add = extra && key != ",";
                    if key == "," && extra {
                        crate::art::paint(p, pos2(r.left() + 20.0, cy), 19.0, crate::art::of(Cmd::BookmarkEdit), &th, if hot { th.cur } else { th.bg }, if hot { th.on_cur } else { th.text }, 1.0);
                    } else if add {
                        // Étoile : pleine si le dossier est déjà un favori.
                        let o = pos2(r.left() + 20.0, cy + 0.5);
                        let v: Vec<_> = (0..10).map(|k| {
                            let (s, c) = (k as f32 * std::f32::consts::PI / 5.0).sin_cos();
                            o + vec2(s, -c) * if k % 2 == 0 { 7.0 } else { 3.2 }
                        }).collect();
                        if key == "-" {
                            let mut m = egui::Mesh::default();
                            m.colored_vertex(o, main);
                            v.iter().for_each(|q| m.colored_vertex(*q, main));
                            (0..10).for_each(|k| m.add_triangle(0, k + 1, (k + 1) % 10 + 1));
                            p.add(m);
                        }
                        p.add(egui::Shape::closed_line(v, Stroke::new(1.3, main)));
                    } else {
                        crate::icons::paint(p, pos2(r.left() + 20.0, cy), icon, &th, 1.0);
                    }
                    let k = Rect::from_center_size(pos2(r.right() - 19.0, cy), vec2(22.0, 20.0));
                    if !key.is_empty() {
                        p.rect(k, 5.0, mix(if hot { th.cur } else { th.bg }, if hot { th.on_cur } else { th.text }, 0.09), Stroke::new(1.0, alpha(soft, 0.3)), egui::StrokeKind::Inside);
                        p.text(k.center(), Align2::CENTER_CENTER, key, FontId::monospace(size - 1.0), if hot { main } else { th.accent });
                    }
                    let room = k.left() - 10.0 - r.left() - 38.0;
                    let g = crate::panel::elide(p, name, FontId::proportional(size), main, if extra { room } else { room * 0.6 });
                    let used = g.size().x;
                    p.galley(pos2(r.left() + 38.0, cy - g.size().y / 2.0), g, main);
                    if !path.is_empty() && room - used > 50.0 {
                        let g = crate::panel::elide(p, path, FontId::proportional(size - 1.5), soft, room - used - 14.0);
                        p.galley(pos2(k.left() - 10.0 - g.size().x, cy - g.size().y / 2.0), g, soft);
                    }
                    re.clicked()
                };
                if marks == 0 {
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| ui.label(egui::RichText::new(tr!("No favorites yet")).color(th.dim)));
                    ui.add_space(8.0);
                }
                let room = full.bottom() - top - 2.0 * ROW - 50.0;
                egui::ScrollArea::vertical().max_height(room.max(ROW * 3.0)).show(ui, |ui| {
                    for (i, b) in self.st.bookmarks.iter().enumerate() {
                        let icon = match crate::places::view_of(&b.path) {
                            Some(true) => crate::icons::Icon::Server,
                            Some(false) => crate::icons::Icon::Computer,
                            None => crate::icons::Icon::Folder,
                        };
                        if row(ui, i, &b.key, &b.name, &tilde(&b.path), false, icon) {
                            pick = Some(i);
                        }
                    }
                });
                {
                    let (r, _) = ui.allocate_exact_size(vec2(w, 11.0), Sense::hover());
                    ui.painter().hline((r.left() + 8.0)..=(r.right() - 8.0), r.center().y, Stroke::new(1.0, mix(th.bg, th.text, 0.16)));
                    for (i, (k, l, _)) in items.iter().enumerate().skip(marks) {
                        if row(ui, i, k, l, "", true, crate::icons::Icon::Folder) {
                            pick = Some(i);
                        }
                    }
                }
            });
        });
        self.fav.0 = cur;
        if fresh {
            // egui mesure d'abord sans montrer : dessiner aussitôt.
            self.ctx.request_discard("favoris ouverts");
        }
        let out = self.ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|q| !area.response.rect.contains(q)));
        if let Some(d) = pick.and_then(|i| items.into_iter().nth(i)) {
            self.act(d.2);
        } else if out && !fresh {
            self.chord = None;
        }
    }

    /// La commande a-t-elle un sens maintenant ?
    pub fn can(&self, c: Cmd) -> bool {
        let t = self.panels[self.focus].tab();
        match c {
            Cmd::Undo => !self.deeds.is_empty(),
            Cmd::RotateLeft | Cmd::RotateRight => self.tab().can_rotate(),
            Cmd::Back => !t.back.is_empty(),
            Cmd::Forward => !t.fwd.is_empty(),
            Cmd::Duplicate | Cmd::Pack | Cmd::Link | Cmd::OpenWith | Cmd::EditTerm | Cmd::ClipCut | Cmd::ClipCopy | Cmd::Props => self.archive().is_none(),
            Cmd::CloseTab => self.panels[self.focus].tabs.len() > 1 || t.term().is_some(),
            Cmd::NextTerm | Cmd::PrevTerm | Cmd::TermSplit => t.terms().is_some_and(|g| g.many()),
            Cmd::TermJoin => self.near_term(self.focus).is_some(),
            _ => true,
        }
    }

    /// Coché ou non, pour ce qui s'allume et s'éteint.
    pub fn checked(&self, c: Cmd) -> Option<bool> {
        let t = self.panels[self.focus].tab();
        match c {
            Cmd::Hidden => Some(self.st.hidden),
            Cmd::Bars => Some(self.st.bars),
            Cmd::Toolbar => Some(self.toolbar_shown()),
            Cmd::Quick => Some(self.quick),
            Cmd::SortName => Some(t.sort == Sort::Name),
            Cmd::SortExt => Some(t.sort == Sort::Ext),
            Cmd::SortKind => Some(t.sort == Sort::Kind),
            Cmd::SortCount => Some(t.sort == Sort::Count),
            Cmd::SortBtime => Some(t.sort == Sort::Btime),
            Cmd::SortDate => Some(t.sort == Sort::Mtime),
            Cmd::SortSize => Some(t.sort == Sort::Size),
            _ => None,
        }
    }

    /// L'icône de l'application, en tête de la rangée d'onglets de gauche : tous les
    /// menus, en sous-menus.
    fn main_menu(&mut self, ui: &mut Ui, r: Rect) {
        let mut pick = None;
        let id = egui::Id::unique("menu");
        let re = ui.interact(r, id.with("bouton"), Sense::click());
        let open = egui::Popup::is_id_open(ui.ctx(), id);
        let p = ui.painter();
        // Un peu en retrait ; le survol l'allume.
        let lit = ui.ctx().animate_bool_with_time(id.with("allumée"), open || re.hovered(), 0.12);
        // Dessinée une fois, à la taille exacte en pixels.
        const SIDE: f32 = 26.0;
        let ppp = p.pixels_per_point();
        let logo = match self.logo.take() {
            Some(t) if t.resolution()[0] == (SIDE * ppp).round() as usize => t,
            _ => crate::icons::logo(ui.ctx(), SIDE),
        };
        let at = ((r.center() - vec2(SIDE, SIDE) / 2.0) * ppp).round() / ppp;
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        p.image(logo.id(), Rect::from_min_size(at, logo.resolution_vec2() / ppp), uv, egui::Color32::from_gray((190.0 + 65.0 * lit) as u8));
        self.logo = Some(logo);
        // Vérification des tailles en arrière-plan : un point discret.
        let sweeping = self.ix.sweeping.load(Relaxed);
        if sweeping {
            p.circle(r.right_top() + vec2(-6.0, 6.0), 3.0, self.th.accent, Stroke::new(1.5, self.th.deep));
        }
        // S'ouvre à l'appui.
        let set = (re.contains_pointer() && ui.input(|i| i.pointer.primary_pressed())).then_some(egui::SetOpenCommand::Toggle);
        let frame = egui::Frame::popup(ui.style()).inner_margin(6);
        let th = &self.th;
        let on = |c: Cmd| self.can(c);
        let checked = |c: Cmd| self.checked(c);
        let mut sub = self.menu_sub;
        let ctx = ui.ctx().clone();
        // Fenêtre basse : des lignes plus serrées, pour tenir sous l'icône.
        let room = ctx.content_rect().bottom() - r.bottom() - 28.0 - 11.0 * SPLITS.len() as f32;
        let row = (room / MENUS.len() as f32).floor().clamp(18.0, 30.0);
        let shown = egui::Popup::menu(&re).id(id).align(egui::RectAlign::BOTTOM_START).gap(4.0).frame(frame).close_behavior(egui::PopupCloseBehavior::IgnoreClicks).open_memory(set).show(|ui| {
            ui.set_width(196.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            if !open {
                sub = None;
            }
            // En route vers le sous-menu, à droite, on traverse d'autres lignes
            // sans vouloir les ouvrir.
            let v = ui.input(|i| i.pointer.velocity());
            let toward = sub.is_some() && v.x > 40.0 && v.x.abs() > v.y.abs() * 0.4;
            let mut at = 0.0;
            for (i, (name, _)) in MENUS.iter().enumerate() {
                if SPLITS.contains(name) {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 11.0), Sense::hover());
                    ui.painter().hline((r.left() + 8.0)..=(r.right() - 8.0), r.center().y, Stroke::new(1.0, mix(th.bg, th.text, 0.16)));
                }
                let (tr, re) = ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::click());
                if re.hovered() && sub != Some(i) {
                    if toward {
                        ui.ctx().request_repaint_after(Duration::from_millis(60));
                    } else {
                        sub = Some(i);
                    }
                }
                let hot = sub == Some(i);
                if hot {
                    at = tr.top();
                }
                let p = ui.painter();
                if hot {
                    p.rect_filled(tr, 6.0, th.cur);
                }
                let c = if hot { th.on_cur } else { th.text };
                let o = pos2(tr.right() - 12.0, tr.center().y);
                p.line(vec![o + vec2(-2.0, -4.0), o + vec2(2.0, 0.0), o + vec2(-2.0, 4.0)], Stroke::new(1.4, if hot { th.on_cur } else { th.dim }));
                p.text(tr.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, i18n::tr(name), egui::TextStyle::Button.resolve(ui.style()), c);
            }
            at
        });
        if let Some(main) = shown {
            let mut rects = vec![r, main.response.rect];
            if let Some(i) = sub {
                let corner = pos2(main.response.rect.right() + 4.0, main.inner - 7.0);
                let area = egui::Area::new(id.with(("sous-menu", i))).order(egui::Order::Foreground).fixed_pos(corner).constrain_to(ctx.content_rect().shrink(4.0));
                let a = area.show(&ctx, |ui| egui::Frame::popup(ui.style()).inner_margin(6).show(ui, |ui| menu_items(ui, th, MENUS[i].1, &on, &checked)).inner);
                pick = a.inner;
                rects.push(a.response.rect);
            }
            let away = ctx.input(|i| i.key_pressed(Key::Escape) || i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|q| !rects.iter().any(|r| r.contains(q))));
            if away {
                egui::Popup::close_id(&ctx, id);
            }
        }
        self.menu_sub = sub;
        re.on_hover_text(if sweeping { tr!("Menu  (all commands: F1)\nChecking sizes in the background") } else { tr!("Menu  (all commands: F1)") });
        if let Some(c) = pick {
            egui::Popup::close_id(ui.ctx(), id);
            self.run(c);
        }
    }

    /// Aperçu dans une archive : le fichier sous le curseur en est extrait, seul,
    /// dans un dossier temporaire qui disparaît avec l'aperçu.
    fn peek_ui(&mut self, ui: &mut Ui, rect: Rect, what: Option<(PathBuf, String, String, bool, u64)>) {
        let Some((file, member, name, is_dir, size)) = what else {
            (self.peek, self.quick_view) = (None, None);
            ui.painter().rect_filled(rect, 0.0, self.th.bg);
            return;
        };
        let now = Instant::now();
        if self.peek.as_ref().is_none_or(|p| p.member != member || p.file != file) {
            if self.peek.is_none() {
                self.quick_view = None;
            }
            self.reel.halt();
            self.peek = Some(Peek { file: file.clone(), member: member.clone(), since: now, stop: Default::default(), state: Peeked::Waiting });
        }
        let Some(p) = &mut self.peek else { return };
        let still = p.since.elapsed();
        let huge = size > PEEK_MAX;
        if p.state == Peeked::Waiting && !is_dir && !huge {
            // Curseur qui défile : on attend qu'il se pose.
            const REST: Duration = Duration::from_millis(60);
            if still < REST {
                self.ctx.request_repaint_after(REST - still);
            } else {
                p.state = Peeked::Running;
                let (tx, ctx, stop) = (self.tx.clone(), self.ctx.clone(), p.stop.clone());
                std::thread::spawn(move || {
                    let got = pull(&file, &member, false, &stop);
                    let _ = tx.send(Msg::Peeked(got, stop));
                    ctx.request_repaint();
                });
            }
        }
        // L'aperçu précédent reste un instant : pas de clignotement.
        const HOLD: Duration = Duration::from_millis(250);
        let busy = matches!(p.state, Peeked::Waiting | Peeked::Running) && !is_dir && !huge;
        if p.state == Peeked::Ready || busy && still < HOLD {
            if busy {
                self.ctx.request_repaint_after(HOLD - still);
            }
            self.reel.turn(&mut self.quick_view, rect, &self.ctx);
            if let Some(v) = &mut self.quick_view {
                v.ui(ui, rect, &self.th, self.cfg.taille_police);
                return self.reel.sign(ui, rect, &self.th, self.cfg.taille_police);
            }
        }
        let note = match p.state {
            _ if is_dir => tr!("Archive folder"),
            _ if huge => tr!("Too large for an automatic preview: F3 to open it"),
            Peeked::Failed => tr!("Cannot preview (encrypted archive?)"),
            _ if still < HOLD => "",
            _ => tr!("Extracting…"),
        };
        if !busy {
            self.quick_view = None;
        }
        let (pt, c, s) = (ui.painter_at(rect), rect.center(), self.cfg.taille_police);
        pt.rect_filled(rect, 0.0, self.th.bg);
        if !note.is_empty() {
            pt.text(c - vec2(0.0, 40.0), Align2::CENTER_CENTER, name, FontId::proportional(s + 5.0), self.th.bright);
            pt.text(c - vec2(0.0, 6.0), Align2::CENTER_CENTER, human(size), FontId::proportional(s + 10.0), self.th.accent);
            pt.text(c + vec2(0.0, 24.0), Align2::CENTER_CENTER, note, FontId::proportional(s), self.th.dim);
        }
    }

    /// La carte du dossier dont l'aperçu montre les anneaux, sinon de celui du panneau.
    fn open_map(&mut self) {
        let t = self.tab();
        if !matches!(t.src, Source::Dir | Source::Term(_)) {
            return self.warn(tr!("The map shows a folder on disk: open one first"));
        }
        let dir = t.current_path().filter(|_| self.quick && t.current().is_some_and(|e| e.is_dir)).unwrap_or_else(|| t.dir.clone());
        if crate::index::is_remote(&dir) || crate::net::split(&dir).is_some() {
            return self.warn(tr!("Sizes are not computed on a network share"));
        }
        self.map = Some(Box::new(crate::map::Map::open(&dir, &self.ix, &self.ctx)));
    }

    fn map_go(&mut self, go: Option<crate::map::Go>) {
        use crate::map::Go;
        match go {
            Some(Go::Close) => self.map = None,
            Some(Go::On(p)) => {
                self.map = None;
                if !self.st.hidden && name_of(&p).starts_with('.') {
                    self.say(tr!("Hidden file: press “.” to show hidden files"));
                }
                self.reveal(&p);
            }
            Some(Go::Trash(paths)) => {
                let perm = paths.iter().any(|p| crate::special::trash_root(p).is_some());
                self.dialog = Some(Dialog::Delete { paths, perm, archive: None });
            }
            None => return,
        }
        self.ctx.request_repaint();
    }

    fn quick_ui(&mut self, ui: &mut Ui, rect: Rect) {
        let t = self.tab();
        if let Source::Archive(a) = &t.src {
            let what = t.current().map(|e| (a.file.clone(), a.full(&e.name), e.name.clone(), e.is_dir, e.size));
            return self.peek_ui(ui, rect, what);
        }
        self.peek = None;
        let t = self.tab();
        // Sur « .. », le dossier du panneau lui-même.
        let here = || (matches!(t.src, Source::Dir | Source::List(..)) && t.loaded).then(|| t.dir.clone());
        let Some(p) = t.current_path().or_else(here) else {
            ui.painter().rect_filled(rect, 0.0, self.th.bg);
            return;
        };
        if t.current().is_none_or(|e| e.is_dir) {
            self.quick_view = None;
            match self.rings.ui(ui, rect, &p, &self.ix, &self.th, self.cfg.taille_police) {
                Some(crate::rings::Go::Into(d)) => self.go(self.focus, d, Some("..".into())),
                Some(crate::rings::Go::On(f)) if !self.st.hidden && name_of(&f).starts_with('.') => self.say(tr!("Hidden file: press “.” to show hidden files")),
                Some(crate::rings::Go::On(f)) => self.reveal(&f),
                Some(crate::rings::Go::Map(d)) => self.map = Some(Box::new(crate::map::Map::open(&d, &self.ix, &self.ctx))),
                None => {}
            }
            return;
        }
        self.reel.call(self.quick_view.as_ref(), &p, &self.ctx);
        self.reel.turn(&mut self.quick_view, rect, &self.ctx);
        self.neighbours(false, rect);
        if let Some(v) = &mut self.quick_view {
            v.ui(ui, rect, &self.th, self.cfg.taille_police);
        }
        self.reel.sign(ui, rect, &self.th, self.cfg.taille_police);
    }

    /// Prépare les images, vidéos et morceaux voisins de celui du curseur.
    fn neighbours(&mut self, full: bool, rect: Rect) {
        let t = self.panels[self.focus].tab();
        let image = |r: usize| t.entry(r).filter(|e| matches!(crate::theme::kind(e), crate::theme::Kind::Image | crate::theme::Kind::Video | crate::theme::Kind::Audio)).map(|e| t.path_of(e));
        let shown = if full { &self.viewer } else { &self.quick_view };
        self.reel.ahead(shown.as_ref(), t.cur, t.view.len(), rect, &self.ctx, image);
    }
}

pub fn job_ui(ui: &mut Ui, j: &Job, th: &Theme) {
    let (done, total) = (j.done.load(Relaxed), j.total.load(Relaxed));
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button(tr!("Cancel")).clicked() {
                j.stop();
            }
            let p = j.paused.load(Relaxed);
            if j.bytes && ui.small_button(if p { tr!("Resume") } else { tr!("Pause") }).clicked() {
                j.paused.store(!p, Relaxed);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Label::new(egui::RichText::new(&j.title).color(th.bright)).truncate()));
        });
    });
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
    ui.painter().rect_filled(r, 2.5, mix(th.bg, th.text, 0.14));
    if let Some(f) = j.fraction() {
        ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(r.width() * f, 5.0)), 2.5, th.accent);
    }
    let secs = (j.started.elapsed().as_secs_f64() - j.idle.load(Relaxed) as f64 / 1000.0).max(0.0);
    let info = if j.bytes && total > 0 {
        let v = done as f64 / secs.max(0.1);
        let eta = if v > 1.0 { duration(total.saturating_sub(done) as f64 / v) } else { "…".into() };
        tr!("{} of {}   {}/s   {eta} left", human(done), human(total), human(v as u64))
    } else if total > 1 {
        tr!("{done} of {total}")
    } else {
        duration(secs)
    };
    let cur = j.current.lock().unwrap().clone();
    ui.add(egui::Label::new(egui::RichText::new(format!("{info}   {cur}")).color(th.dim).small()).truncate());
}

/// Côté de l'icône dans « À propos ».
pub const LOGO: f32 = 176.0;
/// Place du menu au bout des onglets de droite.
const MENU_W: f32 = 42.0;
/// Largeur de la planche de lettres, en pixels.
const PLANK: usize = 2048;

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        // La planche de lettres d'egui prend toute la largeur permise par la
        // carte, soit 8 Mo de vide : 2048 suffit. La vraie limite, utile aux
        // images, est remise dès le début de `ui`.
        self.side = raw.max_texture_side.filter(|n| *n > PLANK).unwrap_or(self.side);
        raw.max_texture_side = Some(PLANK);
        if self.diff.is_none() && matches!(self.dialog, None | Some(Dialog::Find)) && self.question().is_none() {
            self.wheel.feed(ctx, &mut raw.events, self.cfg.hauteur_ligne, self.cfg.defilement, Instant::now());
        }
        let grab = self.grab();
        self.follow(ctx, &raw.events, grab);
        if !grab {
            return;
        }
        let keys = &mut self.keys;
        raw.events.retain(|e| {
            let k = matches!(e, Event::Key { .. } | Event::Text(_) | Event::Copy | Event::Cut | Event::Paste(_) | Event::PasteImage(_));
            if k {
                keys.push(e.clone());
            }
            !k
        });
    }

    /// Seuls des terminaux ont changé : eux seuls sont redessinés.
    fn shortcut(&mut self, ctx: &Context, raw: &mut egui::RawInput) -> Option<Vec<(Rect, Vec<egui::epaint::ClippedShape>)>> {
        let calm = self.keys.is_empty()
            && !self.hover.aimed()
            && self.dialog.is_none()
            && self.viewer.is_none()
            && self.map.is_none()
            && self.diff.is_none()
            && self.toast.is_none()
            && self.chord.is_none()
            && self.press.is_none()
            && self.drag.is_none()
            && self.tab_drag.is_none()
            && self.waste.is_none()
            && self.edit.is_none()
            && !self.watch
            && !self.running()
            && self.active == Some(raw.focused)
            && raw.hovered_files.is_empty()
            && raw.dropped_files.is_empty()
            && !ctx.input(|i| i.modifiers.alt);
        if !calm || !self.grab() {
            return None;
        }
        let (focus, quick, ppp) = (self.focus, self.quick, ctx.pixels_per_point());
        let mut shown = 0;
        for (i, p) in self.panels.iter().enumerate().filter(|(i, _)| !quick || *i == focus) {
            match p.tab().term() {
                Some(t) if !t.ready(ppp) => return None,
                Some(_) => shown |= 1 << i,
                None => {}
            }
        }
        let typing = shown & (1 << focus) != 0;
        // Des touches simples, rien d'autre ; Échap et les raccourcis suivent
        // le chemin ordinaire.
        let simple = |e: &Event| match e {
            Event::Text(_) => typing,
            Event::Key { key: Key::Escape | Key::Insert | Key::F1, .. } => false,
            // Le relâché d'une touche qu'egui croit enfoncée lui revient.
            Event::Key { key, pressed: false, .. } => !ctx.input(|i| i.key_down(*key)),
            Event::Key { modifiers: m, .. } => typing && !m.ctrl && !m.alt && !m.command,
            _ => false,
        };
        if shown == 0 || !raw.events.iter().all(simple) {
            return None;
        }
        let mut keys = std::mem::take(&mut raw.events).into_iter().peekable();
        while let Some(e) = keys.next() {
            let writes = matches!(e, Event::Key { .. }) && matches!(keys.peek(), Some(Event::Text(_)));
            if !writes && let Some(t) = self.panels[focus].tab_mut().term_mut() {
                t.event(e, false);
            }
        }
        let mut out = vec![];
        for i in (0..2).filter(|i| shown & (1 << i) != 0) {
            if let Some(t) = self.panels[i].tab_mut().term_mut()
                && t.pending()
            {
                out.push(t.alone(ctx, &self.th)?);
            }
        }
        Some(out)
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let side = self.side;
        ui.ctx().input_mut(|i| i.max_texture_side = side);
        if self.watch {
            self.report(frame.info().cpu_usage);
        }
        while let Ok(m) = self.rx.try_recv() {
            self.on_msg(m);
        }
        self.keys();
        let now = Instant::now();
        match self.hover.rested(now) {
            Ok(s) => self.set_focus(s),
            Err(Some(left)) => self.ctx.request_repaint_after(left),
            Err(None) => {}
        }
        for s in 0..2 {
            // Pas de relecture sous les doigts pendant un renommage.
            if let Some(t) = self.reload_at[s].filter(|_| self.panels[s].rename.is_none() && self.panels[s].multi.is_none()) {
                if t <= now {
                    let dir = self.panels[s].tab().dir.clone();
                    self.ask(s, Nav { dir, want: None, kind: NavKind::Reload }, true);
                } else { self.ctx.request_repaint_after(t - now) }
            }
        }
        self.save_settings(false);
        self.sync_sizes();
        self.sort_big();
        self.poll_jobs();
        self.check_tracked();
        self.watch_places();
        let (focused, closing, inner, nav) = self.ctx.input(|i| {
            let b = |b| i.pointer.button_pressed(b);
            let nav = if b(egui::PointerButton::Extra1) { Some(Cmd::Back) } else if b(egui::PointerButton::Extra2) { Some(Cmd::Forward) } else { None };
            (i.focused, i.viewport().close_requested(), i.content_rect(), nav)
        });
        if self.active != Some(focused) {
            self.active = Some(focused);
            self.ix.set_active(focused);
        }
        self.slot_hold(focused);
        self.terms(focused);
        // La fenêtre n'est translucide que s'il y a un terminal à l'écran.
        let glass = self.glass();
        if self.clear != Some(glass) {
            self.clear = Some(glass);
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Transparent(glass));
        }
        // Une comparaison modifiée pose sa question avant tout.
        if closing && let Some(d) = &mut self.diff {
            if d.may_close() {
                self.end_diff();
            } else {
                self.ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        if closing && self.diff.is_none() && self.running() && !self.quitting {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit();
        }
        self.st.size = [inner.width(), inner.height()];
        if let Some(c) = nav.filter(|_| self.dialog.is_none() && self.diff.is_none()) {
            match &mut self.map {
                Some(m) if c == Cmd::Back => m.up(&self.ix, &self.ctx),
                Some(_) => {}
                None => self.run(c),
            }
        }
        let title = format!("{} — ArchCommander", self.map.as_ref().map_or_else(|| tilde(&self.tab().dir), |m| tr!("Map of {}", m.title())));
        if title != self.title {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
            self.save_at = Some(now + Duration::from_secs(2));
        }
        if let Some(t) = self.save_at {
            if t <= now && self.saver.as_ref().is_some_and(|h| !h.is_finished()) {
                self.save_at = Some(now + Duration::from_millis(200)); // disque lent
            } else if t <= now {
                self.st.scale = self.ctx.pixels_per_point();
                self.save_state();
            } else {
                self.ctx.request_repaint_after(t - now);
            }
        }

        let full = ui.max_rect();
        // Sans la barre d'outils, quand elle est là.
        let mut seen = full;
        if self.viewer.is_none() && !self.quick {
            self.reel.clear();
        }
        if let Some(d) = &mut self.diff {
            if let Some(how) = d.ui(ui) {
                self.end_diff();
                if how == biomerge::Leave::Window {
                    self.quit();
                }
                self.ctx.request_repaint();
            }
        } else if let Some(v) = &mut self.viewer {
            // Une copie temporaire n'a pas de voisines ; un texte non plus.
            let reel = v.temp.is_none() && v.is_image();
            self.reel.turn(&mut self.viewer, full, &self.ctx);
            if reel {
                self.neighbours(true, full);
            }
            if let Some(v) = &mut self.viewer {
                v.ui(ui, full, &self.th, self.cfg.taille_police);
            }
            self.reel.sign(ui, full, &self.th, self.cfg.taille_police);
        } else if let Some(m) = &mut self.map {
            let go = m.ui(ui, full, &self.ix, &self.th, self.cfg.taille_police);
            self.map_go(go);
        } else {
            let area = self.below_toolbar(full);
            // Avec une barre en haut, l'icône du programme s'y met et laisse sa place aux onglets.
            let barred = area.top() > full.top();
            seen = area;
            let sx = (area.left() + area.width() * self.st.split).round();
            let mid = self.middle_tools();
            // Séparateur : trait de 1 px, prise de 9 px, ou toute la barre du milieu.
            let grip = Rect::from_center_size(pos2(sx, area.center().y), vec2(mid.unwrap_or(9.0), area.height()));
            // Léger retrait : les contours ne touchent ni la fenêtre ni l'un l'autre.
            const AIR: f32 = 6.0;
            let end = area.bottom() - AIR;
            let half = mid.unwrap_or(AIR) / 2.0;
            let rects = [Rect::from_min_max(pos2(area.left() + AIR, area.top()), pos2(sx - half, end)), Rect::from_min_max(pos2(sx + half, area.top()), pos2(area.right() - AIR, end))];
            self.hover.zones = Some(rects.map(|r| r.with_min_y(r.top() + crate::panel::TABS_H)));
            // Le fond évite les terminaux, étiquette comprise : on doit voir au travers.
            let holes = [0, 1].map(|s| {
                let on = self.panels[s].tab().term().is_some() && !(self.quick && s != self.focus);
                on.then_some(rects[s])
            });
            around(ui.painter(), area, holes, self.th.deep);
            let pulls = self.pull_tab(rects, full);
            for slot in 0..2 {
                if self.quick && slot != self.focus {
                    // À hauteur du panneau voisin ; la rangée d'onglets reste au menu.
                    let r = rects[slot].with_min_y(rects[slot].top() + crate::panel::TABS_H - 1.0);
                    ui.painter().rect_filled(rects[slot].with_max_y(r.top()), 0.0, self.th.deep);
                    self.quick_ui(ui, r);
                    // Même cadre arrondi que les panneaux ; le premier trait couvre les coins.
                    let r = r.shrink(1.0);
                    ui.painter().rect_stroke(r, 7.0, Stroke::new(4.0, self.th.deep), egui::StrokeKind::Outside);
                    ui.painter().rect_stroke(r, 7.0, Stroke::new(1.25, mix(self.th.bg, self.th.text, 0.2)), egui::StrokeKind::Middle);
                    continue;
                }
                let mut acts = vec![];
                let lk = Look {
                    th: &self.th,
                    ix: &self.ix,
                    focused: slot == self.focus,
                    bars: self.st.bars,
                    size: self.cfg.taille_police,
                    row: self.cfg.hauteur_ligne,
                    term: self.cfg.taille_terminal,
                    glass: self.cfg.opacite_terminal.clamp(0.0, 1.0),
                    window: focused && self.dialog.is_none(),
                    start: if slot == 0 && !barred { MENU_W } else { 0.0 },
                    dragging: self.drag.is_some(),
                    pull: pulls[slot],
                    tools: self.foot_tools(slot),
                    foot: self.foot_shown(slot),
                    cut: self.clip.as_ref().and_then(|_| self.cut.get(&self.panels[slot].tab().dir)),
                };
                self.panels[slot].ui(ui, slot, rects[slot], &lk, &mut acts);
                if !acts.is_empty() {
                    self.panel_acts(slot, acts);
                    // L'effet se voit dès cette image, pas à la suivante.
                    self.ctx.request_discard("action à la souris");
                }
            }
            let c = if barred {
                let strip = full.with_max_y(area.top());
                ui.painter().rect_filled(strip, 0.0, self.th.deep);
                pos2(strip.left() + 25.0, strip.top() + 21.0)
            } else {
                pos2(rects[0].left() + 18.0, rects[0].top() + crate::panel::TABS_H / 2.0)
            };
            self.main_menu(ui, Rect::from_center_size(c, vec2(36.0, 36.0)));
            let g = ui.interact(grip, egui::Id::unique("separateur"), Sense::click_and_drag()).on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
            if let Some(p) = g.interact_pointer_pos().filter(|_| g.dragged()) {
                self.st.split = ((p.x - area.left()) / area.width()).clamp(0.15, 0.85);
            }
            if g.double_clicked() {
                self.st.split = 0.5;
            }
            // Au milieu d'une barre d'outils, le curseur suffit à le dire.
            let hot = g.dragged() || g.hovered() && mid.is_none();
            for slot in (0..2).filter(|s| !self.quick || *s == self.focus) {
                self.panels[slot].outline(&ui.painter_at(area), rects[slot], &self.th, slot == self.focus);
            }
            // Pas de trait entre les deux barres d'onglets.
            let seam = Rect::from_min_max(pos2(sx - 1.0, area.top()), pos2(sx + 1.0, area.top() + crate::panel::TABS_H - 1.0));
            ui.painter().rect_filled(seam, 0.0, self.th.deep);
            // Les contours séparent déjà les panneaux.
            if hot && mid.is_some() {
                ui.painter().rect_filled(grip.with_min_y(area.top() + crate::panel::TABS_H).shrink2(vec2(3.0, 0.0)), 6.0, crate::theme::alpha(self.th.accent, 0.12));
            } else if hot {
                ui.painter().vline(sx, (area.top() + crate::panel::TABS_H - 1.0)..=area.bottom(), Stroke::new(2.0, self.th.accent));
            }
            self.drop_files();
            self.drop_tab_held(pulls, rects);
            self.toolbars(ui, full, area, rects);
        }
        self.overlay(seen);
        if let Some(j) = self.question() {
            if j.root.lock().unwrap().is_some() {
                crate::dialogs::ask_root(&self.ctx, &j, &self.th, &mut self.secret);
            } else if j.short.lock().unwrap().is_some() {
                crate::dialogs::short(&self.ctx, &j, &self.th);
            } else {
                crate::dialogs::conflict(&self.ctx, &j, &self.th);
            }
        } else if self.viewer.is_none() && self.diff.is_none() {
            self.dialogs();
        }

        self.frames += 1;
        if let Some(w) = self.waste.as_mut().filter(|_| !self.ctx.will_discard()) {
            w.see(&self.ctx);
        }
        if self.watch {
            let f = self.ctx.memory(|m| m.focused());
            if let Some(old) = self.typing.filter(|o| Some(*o) != f) {
                println!("{}", tr!("focus lost at frame {}: {old:?} → {f:?}", self.frames));
            }
            self.typing = f;
        }
        if self.probe && self.frames == 2 {
            println!("{}", tr!("second frame at {:?}, {} folders in cache", self.started.elapsed(), self.ix.len()));
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.probe {
            self.ctx.request_repaint();
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if let Some(w) = &self.waste {
            println!("{}", tr!("{} frames, {} of them identical to the previous one", w.frames, w.same));
            let mut v: Vec<_> = w.who.iter().collect();
            v.sort_by_key(|x| std::cmp::Reverse(x.1));
            v.iter().for_each(|(c, n)| println!("{n:6}  {c}"));
        }
        if self.watch {
            println!("{}", tr!("{} frames, {} over 8.3 ms, worst: {:.1} ms", self.seen.0, self.seen.1, self.seen.2));
        }
        self.save_settings(true);
        self.save_state();
        if let Some(h) = self.saver.take() {
            let _ = h.join();
        }
        // Les terminaux continuent sans nous.
        for t in self.panels.iter_mut().flat_map(|p| &mut p.tabs) {
            if let Source::Term(s) = std::mem::replace(&mut t.src, Source::Dir) {
                s.into_shells().into_iter().for_each(|s| s.leave());
            }
        }
        self.ix.shutdown();
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        if self.glass() { [0.0; 4] } else { self.th.bg.to_normalized_gamma_f32() }
    }
    fn persist_egui_memory(&self) -> bool {
        false
    }
}

/// Remplit `r` sauf les trous, l'un à gauche, l'autre à droite.
fn around(p: &egui::Painter, r: Rect, holes: [Option<Rect>; 2], c: egui::Color32) {
    let mut x = r.left();
    for h in holes.into_iter().flatten() {
        p.rect_filled(Rect::from_min_max(pos2(x, r.top()), pos2(h.left(), r.bottom())), 0.0, c);
        p.rect_filled(Rect::from_min_max(pos2(h.left(), r.top()), h.right_top()), 0.0, c);
        p.rect_filled(Rect::from_min_max(h.left_bottom(), pos2(h.right(), r.bottom())), 0.0, c);
        x = h.right();
    }
    p.rect_filled(Rect::from_min_max(pos2(x, r.top()), r.max), 0.0, c);
}

// ----------------------------------------------------------- surveillance
/// inotify sur les deux dossiers affichés, le thème et les réglages, rien de plus.
struct Watcher {
    w: inotify::Watches,
    map: Arc<Mutex<Vec<(inotify::WatchDescriptor, PathBuf, [bool; 2])>>>,
}

impl Watcher {
    fn start(tx: Sender<Msg>, ctx: Context) -> Option<Watcher> {
        let mut ino = inotify::Inotify::init().ok()?;
        let mut w = ino.watches();
        let map: Arc<Mutex<Vec<(inotify::WatchDescriptor, PathBuf, [bool; 2])>>> = Default::default();
        let theme = w.add(theme::dir(), inotify::WatchMask::CREATE | inotify::WatchMask::MOVED_TO | inotify::WatchMask::CLOSE_WRITE).ok();
        // Retouché dans un éditeur, settings.json s'applique aussitôt.
        let conf = crate::config::settings_file();
        let dir = conf.parent().unwrap_or(Path::new("/"));
        let _ = std::fs::create_dir_all(dir);
        let set = w.add(dir, inotify::WatchMask::MOVED_TO | inotify::WatchMask::CLOSE_WRITE).ok();
        let m = map.clone();
        std::thread::Builder::new()
            .name("inotify".into())
            .spawn(move || {
                let mut buf = vec![0u8; 16384];
                loop {
                    let mut hit = [false; 2];
                    let (mut th, mut cf) = (false, false);
                    let mut scan = |evs: inotify::Events| {
                        for e in evs {
                            th |= Some(&e.wd) == theme.as_ref();
                            cf |= Some(&e.wd) == set.as_ref() && e.name == conf.file_name();
                            for x in m.lock().unwrap().iter().filter(|x| x.0 == e.wd) {
                                hit = [hit[0] | x.2[0], hit[1] | x.2[1]];
                            }
                        }
                    };
                    match ino.read_events_blocking(&mut buf) {
                        Ok(e) => scan(e),
                        Err(_) => return,
                    }
                    // Regrouper les rafales.
                    std::thread::sleep(Duration::from_millis(60));
                    while let Ok(e) = ino.read_events(&mut buf) {
                        scan(e);
                    }
                    if th {
                        std::thread::sleep(Duration::from_millis(150));
                        let _ = tx.send(Msg::Theme);
                    }
                    if cf {
                        let _ = tx.send(Msg::Settings);
                    }
                    if hit[0] || hit[1] {
                        let _ = tx.send(Msg::Changed(hit));
                    }
                    if th || cf || hit[0] || hit[1] {
                        ctx.request_repaint();
                    }
                }
            })
            .ok()?;
        Some(Watcher { w, map })
    }

    fn set(&mut self, dirs: &[PathBuf; 2]) {
        let mut m = self.map.lock().unwrap();
        let (keep, gone): (Vec<_>, Vec<_>) = m.drain(..).partition(|x| dirs.contains(&x.1));
        for g in gone {
            let _ = self.w.remove(g.0);
        }
        *m = keep;
        use inotify::WatchMask as W;
        let mask = W::CREATE | W::DELETE | W::MOVED_FROM | W::MOVED_TO | W::MODIFY | W::ATTRIB | W::CLOSE_WRITE | W::DELETE_SELF | W::MOVE_SELF | W::ONLYDIR;
        for d in dirs {
            let on = [&dirs[0] == d, &dirs[1] == d];
            if let Some(x) = m.iter_mut().find(|x| x.1 == *d) {
                x.2 = on;
            } else if let Ok(wd) = self.w.add(d, mask) {
                m.push((wd, d.clone(), on));
            }
        }
    }
}
