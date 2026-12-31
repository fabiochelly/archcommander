//! Un panneau : ses onglets, sa sélection, et son dessin.

use i18n::{tr, trn};
use crate::archive::Archive;
use crate::index::{Index, Key as DirKey};
use crate::listing::{arrange, Entry, Sort};
use crate::theme::{alpha, icon, kind, mix, Kind, Theme};
use crate::util::{date, human, natural, thousands};
use egui::text::{LayoutJob, TextWrapping};
use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Rect, Sense, Stroke, StrokeKind, Ui};
use rustc_hash::FxHashSet;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub enum Source {
    Dir,
    /// Résultats de recherche envoyés au panneau : chemins relatifs à `dir`.
    List(String, Vec<PathBuf>),
    Archive(Archive),
    Term(Box<crate::group::Terms>),
    /// « Ordinateur », au-dessus de « / » : disques, montages, réseau.
    Places(Arc<Vec<crate::places::Place>>),
}

/// Ligne « .. » en tête de liste.
pub const UP: u32 = u32::MAX;

/// Au-delà, trier prendrait plus qu'une fraction d'image.
const BIG: usize = 1500;

/// Ce dont dépend l'ordre d'affichage.
#[derive(Clone, PartialEq)]
pub struct Order {
    pub sort: Sort,
    pub rev: bool,
    pub hidden: bool,
    pub filter: String,
    pub up: bool,
}

impl Order {
    pub fn view(&self, es: &[Entry], ix: &Index) -> Vec<u32> {
        let mut v = arrange(es, self.sort, self.rev, self.hidden, &self.filter, |k| ix.get(k));
        if self.up && self.filter.is_empty() {
            v.insert(0, UP);
        }
        v
    }
}

/// Parcours en cours avec Maj+flèches.
struct Sweep {
    /// Ligne de départ et ligne atteinte, avec ce qui s'y trouvait.
    from: (usize, Option<u32>),
    to: (usize, Option<u32>),
    /// Coche, ou décoche si la ligne de départ l'était déjà.
    on: bool,
    /// Coches d'avant, et celles laissées par le dernier pas.
    before: FxHashSet<u32>,
    after: FxHashSet<u32>,
}

pub struct Tab {
    pub dir: PathBuf,
    pub src: Source,
    pub entries: Arc<Vec<Entry>>,
    /// Lignes affichées : indices dans `entries`, et `UP` pour « .. ».
    pub view: Vec<u32>,
    /// Gros dossier : ordre à recalculer hors du fil d'affichage.
    pub stale: bool,
    /// Filtre en cours de frappe : le curseur suit le meilleur résultat.
    pub best: bool,
    pub sorting: bool,
    pub cur: usize,
    /// Éléments cochés : indices dans `entries`. Ne valent que pour cette
    /// liste-là ; `replace` les recale par nom quand elle change.
    pub marks: FxHashSet<u32>,
    sweep: Option<Sweep>,
    pub sort: Sort,
    pub rev: bool,
    pub filter: String,
    pub back: Vec<PathBuf>,
    pub fwd: Vec<PathBuf>,
    /// Dernier élément survolé, par dossier.
    pub mem: HashMap<PathBuf, String>,
    /// Défilement laissé dans chaque dossier.
    pub tops: HashMap<PathBuf, f32>,
    pub top: f32,
    pub reveal: bool,
    pub loaded: bool,
    pub remote: bool,
    /// Lu avec les droits administrateur.
    pub admin: bool,
    pub space: Option<(u64, u64)>,
    /// Version de l'index prise en compte par `recalc`.
    pub ver: u64,
    pub last_calc: std::time::Instant,
    pub max_size: u64,
    pub total: u64,
    pub dirs: usize,
    pub marked_size: u64,
    pub partial: bool,
}

impl Tab {
    pub fn new(dir: PathBuf, sort: Sort, rev: bool) -> Self {
        Tab {
            dir,
            src: Source::Dir,
            entries: Default::default(),
            view: vec![],
            stale: false,
            best: false,
            sorting: false,
            cur: 0,
            marks: Default::default(),
            sweep: None,
            sort,
            rev,
            filter: String::new(),
            back: vec![],
            fwd: vec![],
            mem: HashMap::new(),
            tops: HashMap::new(),
            top: 0.0,
            reveal: true,
            loaded: false,
            remote: false,
            admin: false,
            space: None,
            ver: 0,
            last_calc: std::time::Instant::now(),
            max_size: 0,
            total: 0,
            dirs: 0,
            marked_size: 0,
            partial: false,
        }
    }

    /// Maj+flèche : coche ce qui est parcouru, et le rend à son état d'avant
    /// quand on revient sur ses pas. Parti d'une ligne cochée, il décoche.
    pub fn sweep(&mut self, to: isize) {
        let at = |t: &Tab, r: usize| (r, t.index(r));
        let a = self.cur;
        self.move_to(to);
        let b = self.cur;
        let last = self.sweep.take();
        // Le même parcours continue si rien n'a bougé depuis le dernier pas.
        let same = |s: &Sweep| s.to == at(self, a) && s.from == at(self, s.from.0) && s.after == self.marks && !(a == b && s.from.0 == a);
        let mut s = last.filter(same).unwrap_or_else(|| Sweep {
            from: at(self, a),
            to: at(self, a),
            on: self.index(a).is_none_or(|i| !self.marks.contains(&i)),
            before: self.marks.clone(),
            after: Default::default(),
        });
        let from = s.from.0;
        // La ligne atteinte attend le pas suivant, sauf au bout de la liste.
        let edge = (b == 0 || b + 1 == self.view.len()) && (b != from || a == b);
        self.marks.clone_from(&s.before);
        for r in (from.min(b)..=from.max(b)).filter(|r| *r != b || edge) {
            if let Some(i) = self.index(r) {
                if s.on { self.marks.insert(i); } else { self.marks.remove(&i); }
            }
        }
        (s.to, s.after) = (at(self, b), self.marks.clone());
        self.sweep = Some(s);
    }

    pub fn title(&self) -> String {
        match &self.src {
            Source::Dir => crate::net::root_label(&self.dir).unwrap_or_else(|| name_of(&self.dir)),
            Source::List(t, _) => t.clone(),
            Source::Archive(a) if a.inner.is_empty() => a.label.clone(),
            Source::Archive(a) => a.inner.rsplit('/').next().unwrap_or("").into(),
            Source::Term(s) => s.title(&self.dir),
            Source::Places(_) => i18n::tr(if self.in_servers() { crate::places::SERVERS } else { crate::places::NAME }).into(),
        }
    }

    pub fn term(&self) -> Option<&crate::term::Shell> {
        self.terms().map(|t| t.shown())
    }
    /// Tous les terminaux de l'onglet ; `term` est celui affiché.
    pub fn terms(&self) -> Option<&crate::group::Terms> {
        if let Source::Term(s) = &self.src { Some(s) } else { None }
    }
    pub fn terms_mut(&mut self) -> Option<&mut crate::group::Terms> {
        if let Source::Term(s) = &mut self.src { Some(s) } else { None }
    }
    pub fn term_mut(&mut self) -> Option<&mut crate::term::Shell> {
        self.terms_mut().map(|t| t.shown_mut())
    }

    /// Un vrai dossier où déposer des fichiers.
    pub fn takes(&self) -> bool {
        matches!(self.src, Source::Dir | Source::Term(_))
    }

    pub fn is_dir(&self) -> bool {
        matches!(self.src, Source::Dir)
    }

    /// Dossier à mettre en favori et son nom : celui d'un terminal est le
    /// dossier où il se trouve, celui d'une recherche son point de départ.
    /// « Ordinateur » et ses serveurs SSH ont une adresse à eux.
    pub fn folder(&self) -> Option<(String, &Path)> {
        match self.src {
            Source::Archive(_) => None,
            Source::Places(_) => Some((self.title(), self.view_path())),
            _ => Some((crate::net::root_label(&self.dir).unwrap_or_else(|| name_of(&self.dir)), &self.dir)),
        }
    }

    pub fn entry(&self, row: usize) -> Option<&Entry> {
        self.entries.get(*self.view.get(row)? as usize)
    }
    pub fn current(&self) -> Option<&Entry> {
        self.entry(self.cur)
    }
    pub fn path_of(&self, e: &Entry) -> PathBuf {
        self.dir.join(e.os_name())
    }
    pub fn current_path(&self) -> Option<PathBuf> {
        self.current().map(|e| self.path_of(e))
    }

    /// La sélection dans l'ordre affiché, sinon l'élément sous le curseur.
    pub fn targets(&self) -> Vec<&Entry> {
        if self.marks.is_empty() {
            self.current().into_iter().collect()
        } else {
            self.numbered().filter(|(i, _)| self.marks.contains(i)).map(|(_, e)| e).collect()
        }
    }
    /// Que des JPEG et des PNG, hors d'une archive.
    pub fn can_rotate(&self) -> bool {
        let t = self.targets();
        !t.is_empty() && !matches!(self.src, Source::Archive(_)) && t.iter().all(|e| !e.is_dir && crate::rotate::can(&e.name))
    }
    pub fn target_paths(&self) -> Vec<PathBuf> {
        self.targets().into_iter().map(|e| self.path_of(e)).collect()
    }

    pub fn focus_name(&mut self, name: &str) -> bool {
        let r = (0..self.view.len()).find(|&r| self.entry(r).map_or(name == ".." && self.is_up(r), |e| e.name == name));
        if let Some(r) = r {
            self.cur = r;
            self.reveal = true;
        }
        r.is_some()
    }

    pub fn move_to(&mut self, row: isize) {
        self.cur = row.clamp(0, self.view.len().saturating_sub(1) as isize) as usize;
        self.reveal = true;
    }

    /// Ligne voisine ; `round` : au bout, passer à l'autre bout.
    pub fn walk(&mut self, d: isize, round: bool) {
        let (to, n) = (self.cur as isize + d, self.view.len() as isize);
        self.move_to(if round && n > 0 { to.rem_euclid(n) } else { to });
    }

    /// Éléments affichés, sans la ligne « .. ».
    pub fn shown(&self) -> impl Iterator<Item = &Entry> {
        self.view.iter().filter_map(|i| self.entries.get(*i as usize))
    }
    pub fn numbered(&self) -> impl Iterator<Item = (u32, &Entry)> {
        self.view.iter().filter_map(|i| Some((*i, self.entries.get(*i as usize)?)))
    }
    /// L'indice, dans `entries`, de l'élément de cette ligne.
    pub fn index(&self, row: usize) -> Option<u32> {
        self.view.get(row).copied().filter(|i| *i != UP)
    }
    pub fn marked(&self, row: usize) -> bool {
        !self.marks.is_empty() && self.index(row).is_some_and(|i| self.marks.contains(&i))
    }

    /// Remplace le contenu ; les coches suivent les noms, jamais les positions.
    pub fn replace(&mut self, new: Arc<Vec<Entry>>) -> Arc<Vec<Entry>> {
        let old = std::mem::replace(&mut self.entries, new);
        if self.marks.is_empty() {
            return old;
        }
        let mut marks: Vec<u32> = self.marks.drain().collect();
        marks.sort_unstable();
        // L'ordre du disque bouge peu : chercher d'abord près de l'ancienne place.
        let mut shift = 0isize;
        let mut lost = vec![];
        for i in marks {
            let Some(o) = old.get(i as usize) else { continue };
            let at = |s: isize| usize::try_from(i as isize + s).ok().filter(|&j| self.entries.get(j).is_some_and(|e| e.name == o.name));
            match (0..8).flat_map(|d| [shift + d, shift - d]).find_map(at) {
                Some(j) => {
                    shift = j as isize - i as isize;
                    self.marks.insert(j as u32);
                }
                None => lost.push(o.name.as_str()),
            }
        }
        if !lost.is_empty() {
            let lost: FxHashSet<&str> = lost.into_iter().collect();
            self.marks.extend(self.entries.iter().enumerate().filter(|(_, e)| lost.contains(e.name.as_str())).map(|(i, _)| i as u32));
        }
        old
    }

    pub fn is_up(&self, row: usize) -> bool {
        self.view.get(row) == Some(&UP)
    }
    /// Le premier vrai élément, juste sous « .. ».
    pub fn home(&self) -> usize {
        usize::from(self.is_up(0) && self.view.len() > 1)
    }

    pub fn order(&self, hidden: bool) -> Order {
        // Au-dessus de « / », il y a « Ordinateur ».
        Order { sort: self.sort, rev: self.rev, hidden, filter: self.filter.clone(), up: true }
    }

    /// Retrie et refiltre en gardant le curseur sur le même élément. Un gros
    /// dossier est seulement marqué : `App::sort_big` s'en charge à côté.
    pub fn rearrange(&mut self, hidden: bool, ix: &Index) {
        if self.places().is_some() {
            return;
        }
        if self.entries.len() > BIG {
            self.stale = true;
        } else {
            let v = self.order(hidden).view(&self.entries, ix);
            self.set_view(v, ix);
        }
    }

    pub fn set_view(&mut self, v: Vec<u32>, ix: &Index) {
        let keep = self.view.get(self.cur).copied();
        self.view = v;
        let row = keep.and_then(|k| self.view.iter().position(|v| *v == k));
        self.cur = if std::mem::take(&mut self.best) { 0 } else { row.unwrap_or(self.cur).min(self.view.len().saturating_sub(1)) };
        self.recalc(ix);
    }

    pub fn size_of(&self, e: &Entry, ix: &Index) -> Option<u64> {
        if e.sizable() { ix.get(e.key).map(|d| d.size) } else { Some(e.size) }
    }

    pub fn recalc(&mut self, ix: &Index) {
        let (mut max, mut total, mut marked, mut partial, mut dirs) = (0, 0, 0, false, 0);
        for (i, e) in self.numbered() {
            dirs += usize::from(e.is_dir);
            let s = self.size_of(e, ix);
            partial |= s.is_none();
            let s = s.unwrap_or(0);
            max = max.max(s);
            total += s;
            if !self.marks.is_empty() && self.marks.contains(&i) {
                marked += s;
            }
        }
        (self.max_size, self.total, self.marked_size, self.partial, self.dirs) = (max, total, marked, partial, dirs);
        self.last_calc = std::time::Instant::now();
    }

    /// Fichiers directs et sous-dossiers, pour recaler le total du dossier.
    pub fn direct(&self) -> (u64, u32, Vec<DirKey>) {
        let (mut s, mut n, mut k) = (0, 0, vec![]);
        for e in self.entries.iter() {
            if e.sizable() {
                k.push(e.key);
            } else {
                n += 1;
                s += if e.link { 0 } else { e.size };
            }
        }
        (s, n, k)
    }

    pub fn seek(&mut self, needle: &str, from: usize, back: bool) -> bool {
        let n = self.view.len();
        let f = crate::util::folded(needle);
        if f.is_empty() || n == 0 {
            return false;
        }
        // 0 : commence par, 1 : contient. Sans copie pour les noms ASCII.
        let hit = |r: usize| -> Option<u8> {
            let e = self.entry(r)?;
            let (x, y) = (e.name.as_bytes(), f.as_bytes());
            let at = if e.name.is_ascii() {
                x.windows(y.len()).position(|w| w.eq_ignore_ascii_case(y))
            } else {
                crate::util::folded(&e.name).find(&f)
            };
            at.map(|i| u8::from(i > 0))
        };
        let mut r = None;
        for i in 0..n {
            let row = if back { (from + n - i) % n } else { (from + i) % n };
            match hit(row) {
                Some(0) => {
                    r = Some(row);
                    break;
                }
                Some(_) => r = r.or(Some(row)),
                None => {}
            }
        }
        if let Some(r) = r {
            self.move_to(r as isize);
        }
        r.is_some()
    }

    pub fn set_sort(&mut self, s: Sort, rev: Option<bool>) {
        self.rev = rev.unwrap_or(if self.sort == s { !self.rev } else { matches!(s, Sort::Size | Sort::Mtime | Sort::Btime | Sort::Count) });
        self.sort = s;
        self.reveal = true;
    }
}

pub fn name_of(p: &Path) -> String {
    p.file_name().map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned())
}

pub struct Panel {
    pub tabs: Vec<Tab>,
    pub active: usize,
    /// Renommage en ligne : nom d'origine, texte, premier affichage.
    pub rename: Option<(String, String, bool)>,
    /// Renommage à plusieurs curseurs.
    pub multi: Option<Box<crate::carets::Carets>>,
    pub path_edit: Option<(String, bool)>,
    pub rows: usize,
    pub list_rect: Rect,
    /// Hauteur masquée en bas par la barre de saisie.
    pub cover: f32,
    /// Où dessiner la petite barre d'outils du pied, à cette image.
    pub tools: Option<Rect>,
    /// Dernier appui sur une ligne, pour reconnaître le double-clic.
    pub last_press: Option<(std::time::Instant, egui::Pos2, usize)>,
    /// Double-clic déjà traité : ignorer la souris jusqu'au relâchement.
    pub opened: bool,
    /// Ancre de la sélection Maj+clic.
    pub anchor: usize,
    /// Défilement voulu de la barre d'onglets, quand ils n'y tiennent pas.
    pub tab_to: f32,
    /// Onglet actif, nombre et largeur au dernier affichage : un changement
    /// ramène l'onglet actif à l'écran.
    pub tab_seen: (usize, usize, i32),
    /// Flèche maintenue : heure du prochain pas.
    pub tab_next: f64,
    /// Bords de l'onglet actif à l'écran, pour le contour du panneau.
    pub tab_x: egui::Rangef,
    /// Bords de la rangée à l'écran et son défilement, au dernier affichage.
    pub tab_view: egui::Rangef,
    pub tab_off: f32,
    /// Dernière place de la souris : la lumière des onglets survolés.
    pub light: egui::Pos2,
    pub wave: Option<Wave>,
    /// Onglets en train de s'écarter ou de se ranger, pendant un déplacement.
    pub glide: Option<Glide>,
    /// Où tomberait l'onglet tenu à la souris, s'il était lâché ici.
    pub landing: Option<Landing>,
    /// Sa place à l'écran parmi les terminaux du groupe affiché, s'il y irait.
    pub joint: Option<Rect>,
    /// Et son rang parmi eux.
    pub joint_at: usize,
    /// Onglet terminal qu'il rejoindrait, la souris étant au milieu de son nom.
    pub onto: Option<usize>,
}

/// Onglet tenu à la souris, vu d'un panneau.
#[derive(Clone, Copy)]
pub struct Pull {
    /// Son rang, dans le panneau d'où il vient.
    pub own: Option<usize>,
    /// Il tomberait dans ce panneau ; la souris est sur la barre d'onglets.
    pub here: bool,
    pub band: bool,
    /// Il rejoindrait les terminaux affichés dans ce panneau, au lieu de sa rangée.
    pub join: bool,
    /// C'est un terminal : il peut en rejoindre d'autres.
    pub term: bool,
    /// Ce n'est pas un onglet, mais ce terminal du groupe affiché ici.
    pub sub: Option<usize>,
    /// Lâché, il resterait dans sa rangée ; vrai si la souris y est, pour le ranger.
    pub row: Option<bool>,
    pub pos: egui::Pos2,
    /// Endroit où il est tenu, de 0 (bord gauche) à 1.
    pub grab: f32,
    /// Largeur de son texte, comme `tab_widths` l'attend.
    pub text: f32,
}

/// Place réservée : rang une fois lâché, bord gauche et largeur dans la rangée.
#[derive(Clone, Copy)]
pub struct Landing {
    pub at: usize,
    pub x: f32,
    pub w: f32,
}

/// Bord gauche et largeur affichés, qui rejoignent peu à peu ceux voulus.
pub struct Glide {
    pub tabs: Vec<[f32; 2]>,
    slot: Option<[f32; 2]>,
    end: f32,
}

impl Glide {
    /// Avance vers le but ; vrai une fois arrivé.
    fn step(&mut self, tabs: &[[f32; 2]], slot: Option<[f32; 2]>, end: f32, dt: f32) -> bool {
        let k = 1.0 - (-22.0 * dt).exp();
        let mut done = true;
        let mut go = |v: &mut f32, to: f32| {
            *v += (to - *v) * k;
            if (to - *v).abs() < 0.4 { *v = to } else { done = false }
        };
        for (v, to) in self.tabs.iter_mut().zip(tabs) {
            go(&mut v[0], to[0]);
            go(&mut v[1], to[1]);
        }
        go(&mut self.end, end);
        // La place réservée paraît là où il faut, puis glisse.
        self.slot = slot.map(|to| {
            let mut v = self.slot.unwrap_or([to[0] + to[1] * 0.2, to[1] * 0.6]);
            go(&mut v[0], to[0]);
            go(&mut v[1], to[1]);
            v
        });
        done
    }
}

/// Rang, entre des onglets larges de `ws`, dont le bord est le plus près de `x`.
fn nearest_gap(ws: &[f32], x: f32) -> usize {
    let (mut best, mut edge) = ((x.abs(), 0), 0.0);
    for (i, w) in ws.iter().enumerate() {
        edge += w;
        if (x - edge).abs() < best.0 {
            best = ((x - edge).abs(), i + 1);
        }
    }
    best.1
}

/// Un terminal tenu en `x`, sur des onglets larges de `ws` entre lesquels une
/// place large de `w` est ouverte au rang `at`. Rend le rang de la place, et
/// l'onglet à rejoindre : le milieu d'un terminal (`joins`) réunit, son bout
/// opposé à la place la fait passer de l'autre côté. Rien ne bouge entre les
/// deux : l'onglet visé ne fuit pas sous la souris.
fn aim(ws: &[f32], joins: &[bool], w: f32, mut at: usize, x: f32) -> (usize, Option<usize>) {
    at = at.min(ws.len());
    let edge = |at: usize| ws[..at].iter().sum::<f32>();
    let right = x > edge(at) + w;
    loop {
        // L'onglet voisin de la place, du côté de la souris, et jusqu'où elle y entre.
        let (k, into) = if right { (at, x - edge(at) - w) } else { (at.wrapping_sub(1), edge(at) - x) };
        let Some(&wide) = ws.get(k).filter(|_| into > 0.0) else { return (at, None) };
        let f = into / wide;
        if f < if joins[k] { 0.75 } else { 0.5 } {
            return (at, (joins[k] && f >= 0.2).then_some(k));
        }
        at = if right { at + 1 } else { at - 1 };
    }
}

/// Le même choix pour un terminal venu de l'autre panneau : d'après les onglets
/// tels qu'ils sont sans lui. Celui visé revient à sa place, sous la souris.
fn aim_from_afar(ws: &[f32], joins: &[bool], x: f32) -> (usize, Option<usize>) {
    let mut left = 0.0;
    for (k, w) in ws.iter().enumerate() {
        let f = (x - left) / w;
        if f < if joins[k] { 0.25 } else { 0.5 } {
            return (k, None);
        }
        if joins[k] && f < 0.75 {
            return (k + 1, Some(k));
        }
        if f < 1.0 {
            return (k + 1, None);
        }
        left += w;
    }
    (ws.len(), None)
}

/// Hauteur de la barre d'onglets.
pub const TABS_H: f32 = 42.0;

/// Largeur de tous les onglets quand la place ne manque pas, et celle sous
/// laquelle un nom long n'est plus abrégé : la barre défile.
/// Seconde rangée : les terminaux d'un groupe.
pub const GROUP_H: f32 = 30.0;

/// Police d'un onglet : celle des terminaux pour eux, un peu plus petite, car
/// ses lettres sont plus larges.
fn tab_font(t: &Tab, size: f32) -> FontId {
    if t.term().is_some() { term_font(size) } else { FontId::proportional(size) }
}
fn term_font(size: f32) -> FontId {
    FontId::monospace(size - 1.5)
}

/// Nombre de terminaux du groupe, s'il y en a plusieurs.
fn count(t: &Tab) -> Option<String> {
    t.terms().filter(|g| g.many()).map(|g| g.shells().len().to_string())
}
/// Place du nombre à droite de l'onglet, marge comprise.
const COUNT_W: f32 = 22.0;
/// `cross` : de 0, le nombre, à 1, la croix qui le remplace dans la même pastille.
/// `hot` : la souris est sur la croix. Rend la pastille, où cliquer pour fermer.
#[allow(clippy::too_many_arguments)]
fn paint_count(p: &Painter, tab: Rect, n: Option<&str>, size: f32, th: &Theme, on: bool, cross: f32, hot: impl FnOnce(Rect) -> bool) -> Rect {
    let ink = if on { th.text } else { th.dim };
    let g = n.map(|n| p.layout_no_wrap(n.into(), crate::flair::semi(size - 2.5), Color32::PLACEHOLDER));
    // Sur des pixels entiers, pour des bords nets.
    let ppp = p.pixels_per_point();
    let px = |v: f32| (v * ppp).round() / ppp;
    let side = 16.0;
    let w = px(g.as_ref().map_or(side, |g| (g.mesh_bounds.width() + 9.0).max(side)));
    let r = Rect::from_min_size(pos2(px(tab.right() - 10.0 - w), px(tab.center().y - side / 2.0)), vec2(w, side));
    let hot = hot(r);
    let back = if hot { 0.2 } else if g.is_none() { 0.0 } else if on { 0.13 } else { 0.07 };
    p.rect_filled(r, 5.0, alpha(th.text, back));
    if let Some(g) = g.filter(|_| cross < 1.0) {
        // Centré sur le chiffre lui-même : la ligne garde de la place dessous.
        p.galley(r.center() - g.mesh_bounds.center().to_vec2(), g, alpha(ink, 1.0 - cross));
    }
    if cross > 0.0 {
        let st = Stroke::new(1.3, alpha(if hot { th.bright } else { ink }, cross));
        let (o, d) = (r.center(), 3.0);
        p.line_segment([o - vec2(d, d), o + vec2(d, d)], st);
        p.line_segment([o + vec2(-d, d), o + vec2(d, -d)], st);
    }
    r
}

/// Largeurs dans `room` : les plus longues cèdent d'abord, toutes restent visibles.
fn fit(want: &[f32], room: f32) -> Vec<f32> {
    let mut v = want.to_vec();
    v.sort_by(f32::total_cmp);
    let (mut left, mut n, mut cap) = (room.max(0.0), v.len(), f32::INFINITY);
    for w in v {
        if w > left / n as f32 {
            cap = left / n as f32;
            break;
        }
        left -= w;
        n -= 1;
    }
    want.iter().map(|w| w.min(cap)).collect()
}

const TAB_MAX: f32 = 170.0;
const TAB_MIN: f32 = 92.0;

/// Largeurs des onglets dans `room`, d'après celle de leur texte. Tous égaux
/// tant que c'est possible ; puis seuls les longs gardent plus de place, puis
/// eux aussi sont abrégés. Vrai si, même ainsi, il faut défiler.
fn tab_widths(text: &[f32], room: f32) -> (Vec<f32>, bool) {
    let sum = |f: &dyn Fn(f32) -> f32| text.iter().map(|&t| f(t)).sum::<f32>();
    let set = |f: &dyn Fn(f32) -> f32| text.iter().map(|&t| f(t)).collect::<Vec<_>>();
    // Plus grande largeur `w` de `lo` à TAB_MAX pour laquelle tout tient.
    let best = |f: fn(f32, f32) -> f32, mut lo: f32| {
        let mut hi = TAB_MAX;
        for _ in 0..16 {
            let mid = (lo + hi) / 2.0;
            if sum(&|t| f(t, mid)) <= room { lo = mid } else { hi = mid }
        }
        set(&|t| f(t, lo))
    };
    if sum(&|_| TAB_MAX) <= room {
        (set(&|_| TAB_MAX), false)
    } else if sum(&|t| t) <= room {
        (best(f32::max, 0.0), false)
    } else if sum(&|t| t.min(TAB_MIN)) <= room {
        (best(f32::min, TAB_MIN), false)
    } else {
        (set(&|t| t.min(TAB_MIN)), true)
    }
}

/// Durée du tour de lumière après un clic sur un onglet, en secondes.
const WAVE: f32 = 0.24;

/// Lumière qui se répand sur le contour depuis l'onglet cliqué.
#[derive(Clone, Copy)]
pub struct Wave {
    start: f64,
    x: f32,
    /// Le panneau était déjà actif.
    lit: bool,
}

/// Morceau du contour fermé `pts`, de `a` à `b` points de distance de `from`.
fn along(pts: &[egui::Pos2], from: egui::Pos2, back: bool, a: f32, b: f32) -> Vec<egui::Pos2> {
    let n = pts.len();
    // Le côté qui porte `from`.
    let gap = |i: usize| pts[i].distance(from) + pts[(i + 1) % n].distance(from) - pts[i].distance(pts[(i + 1) % n]);
    let s = (0..n).min_by(|&i, &j| gap(i).total_cmp(&gap(j))).unwrap_or(0);
    let (mut out, mut done, mut at) = (vec![], 0.0, from);
    for k in 0..=n {
        let next = if back { pts[(s + n - k % n) % n] } else { pts[(s + 1 + k) % n] };
        let d = at.distance(next);
        if d > 0.0 {
            if out.is_empty() && done + d >= a {
                out.push(at + (next - at) * ((a - done) / d).clamp(0.0, 1.0));
            }
            if done + d >= b {
                out.push(at + (next - at) * ((b - done) / d).clamp(0.0, 1.0));
                break;
            }
            if !out.is_empty() {
                out.push(next);
            }
        }
        (done, at) = (done + d, next);
    }
    out
}

/// Onglet survolé : son seul contour, levé de `lift` (0 à 1), éclairé depuis `light`.
fn light_tab(p: &Painter, tr: Rect, light: egui::Pos2, lift: f32, th: &Theme) {
    const R: f32 = 7.5;
    let r = Rect::from_min_max(pos2(tr.left() + 0.75, tr.top() + 0.75 + 5.0 * (1.0 - lift)), pos2(tr.right() - 0.75, tr.bottom()));
    // La souris partie, la lumière reste au bord par où elle est sortie.
    let light = r.clamp(light);
    let glow = move |q: egui::Pos2| (1.0 - (q.distance(light) / 110.0).min(1.0).powi(2)).powi(2);
    let (deep, blue) = (th.deep, th.glow);
    let edge = mix(deep, th.text, 0.26);
    // Haut de la forme à l'abscisse `x`, coins arrondis compris.
    let roof = |x: f32| {
        let d = (R - (x - r.left()).min(r.right() - x)).clamp(0.0, R);
        r.top() + R - (R * R - d * d).sqrt()
    };
    let mut xs: Vec<f32> = (0..=6).map(|i| R * (1.0 - (i as f32 * 15.0).to_radians().cos())).collect();
    let steps = ((r.width() - 2.0 * R) / 8.0).ceil().max(1.0);
    xs.extend((1..steps as usize).map(|i| R + (r.width() - 2.0 * R) * i as f32 / steps));
    xs.extend((0..=6).rev().map(|i| r.width() - R * (1.0 - (i as f32 * 15.0).to_radians().cos())));
    let mut v = vec![r.left_bottom(), r.left_top() + vec2(0.0, R + 12.0)];
    v.extend(xs.iter().map(|x| pos2(r.left() + x, roof(r.left() + x))));
    v.extend([r.right_top() + vec2(0.0, R + 12.0), r.right_bottom()]);
    let shade = move |_: Rect, q: egui::Pos2| mix(deep, mix(edge, blue, glow(q)), lift);
    p.add(egui::epaint::PathShape { points: v, closed: false, fill: Color32::TRANSPARENT, stroke: egui::epaint::PathStroke::new_uv(1.25, shade) });
}

/// Contour d'un onglet, ouvert en bas, coins de rayon `k`.
fn tab_shape(r: Rect, k: f32) -> Vec<egui::Pos2> {
    let mut v = vec![r.left_bottom()];
    for (c, from, to) in [(r.left_top() + vec2(k, k), 180.0f32, 270.0f32), (r.right_top() + vec2(-k, k), 270.0, 360.0)] {
        v.extend((0..=6).map(|i| c + k * egui::Vec2::angled((from + (to - from) * i as f32 / 6.0).to_radians())));
    }
    v.push(r.right_bottom());
    v
}

/// Place où tombera l'onglet tenu : sa forme en pointillés, à peine teintée.
fn landing_mark(p: &Painter, tr: Rect, th: &Theme) {
    const R: f32 = 7.5;
    let r = Rect::from_min_max(pos2(tr.left() + 3.0, tr.top() + 1.0), pos2(tr.right() - 3.0, tr.bottom() - 1.0));
    if r.width() < 2.0 * R {
        return;
    }
    p.rect_filled(r, egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, alpha(th.glow, 0.05));
    p.extend(egui::Shape::dashed_line(&tab_shape(r, R), Stroke::new(1.25, alpha(th.glow, 0.6)), 4.0, 4.0));
}

/// L'onglet tenu, tel quel, qui coulisse dans la rangée : `r` est sa place à
/// l'écran. Avec `sub`, ce seul terminal de son groupe.
pub fn held_tab(p: &Painter, r: Rect, t: &Tab, sub: Option<usize>, size: f32, th: &Theme) {
    p.rect_filled(r, egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, th.bg);
    let edge = Rect::from_min_max(r.min + vec2(0.75, 0.75), pos2(r.right() - 0.75, r.bottom()));
    p.line(tab_shape(edge, 7.5), Stroke::new(1.25, th.glow));
    // Même hauteur que les libellés voisins : la forme s'arrête 1 px plus haut.
    let mid = r.center().y + 0.5;
    let at = pos2(r.left() + 16.0, mid);
    let one = t.terms().zip(sub).filter(|(g, j)| *j < g.shells().len());
    let title = one.map_or_else(|| t.title(), |(g, j)| g.label(j));
    if let Some(s) = t.terms() {
        let (i, c) = term_icon(one.map_or(s.urgent(), |(g, j)| &g.shells()[j]), th, true);
        crate::icons::tinted_paint(p, at, i, th, c);
    } else {
        tab_icon(p, at, t, &title, th, 1.0);
    }
    let n = count(t).filter(|_| one.is_none());
    let g = elide(p, &title, tab_font(t, size), th.bright, r.width() - 38.0 - n.as_ref().map_or(0.0, |_| COUNT_W));
    if let Some(n) = n {
        paint_count(p, r.translate(vec2(0.0, 0.5)), Some(&n), size, th, true, 0.0, |_| false);
    }
    p.galley(pos2(r.left() + 29.0, mid - g.size().y / 2.0), g, th.bright);
}

fn tab_icon(p: &Painter, at: egui::Pos2, t: &Tab, title: &str, th: &Theme, fade: f32) {
    let k = match t.src {
        Source::Places(_) if t.in_servers() => return crate::icons::paint(p, at, crate::icons::Icon::Server, th, fade),
        Source::Places(_) => return crate::icons::paint(p, at, crate::icons::Icon::Computer, th, fade),
        Source::Dir => Kind::Folder,
        Source::Archive(_) => Kind::Archive,
        _ => Kind::Other,
    };
    icon(p, at, k, title, th, fade);
}

/// Défilement qui montre l'onglet de `a` à `b` en bougeant le moins possible.
fn reveal_tab(to: f32, a: f32, b: f32, view: f32) -> f32 {
    to.min(a).max(b - view)
}

impl Panel {
    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }
    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }
    /// L'onglet lâché s'est posé en `l` : la lumière en part.
    pub fn landed(&mut self, now: f64, l: Landing, lit: bool) {
        let x = self.tab_view.min - self.tab_off + l.x + l.w / 2.0;
        self.wave = Some(Wave { start: now, x, lit });
    }
}

/// Ce que l'utilisateur a fait dans le panneau.
pub enum Act {
    /// Renommer un onglet terminal.
    NameTab(usize),
    /// Terminaux du groupe affiché, par leur rang.
    SelectTerm(usize),
    CloseTerm(usize),
    NameTerm(usize),
    Focus,
    /// Petit message en bas de la fenêtre.
    Say(String),
    Cursor(usize),
    Toggle(usize),
    Range(usize),
    Open(usize),
    Go(PathBuf),
    GoInner(String),
    /// Ressortir de n archives imbriquées.
    Outer(usize),
    OpenTab(PathBuf),
    SelectTab(usize),
    CloseTab(usize),
    /// Appui sur un onglet, qu'on va peut-être déplacer : rang, endroit tenu
    /// (0 à 1), largeur à l'écran et largeur du texte.
    HoldTab(usize, f32, f32, f32),
    /// De même pour un terminal du groupe affiché.
    HoldTerm(usize, f32, f32, f32),
    /// Double-clic sur l'onglet d'un dossier : liste des favoris.
    Favorites,
    Sort(Sort),
    EditPath,
    PathDone(Option<String>),
    RenameDone(Option<(String, String)>),
    /// Clic hors des noms en cours de frappe.
    CaretsDone,
    DragStart(usize),
    Cmd(crate::cmd::Cmd),
}

pub struct Look<'a> {
    pub th: &'a Theme,
    pub ix: &'a Index,
    pub focused: bool,
    pub bars: bool,
    pub size: f32,
    pub row: f32,
    /// Place à laisser devant les onglets, pour le menu.
    pub start: f32,
    /// Élément survolé par un glisser-déposer.
    pub dragging: bool,
    /// Onglet en cours de déplacement.
    pub pull: Option<Pull>,
    /// Largeur que voudrait la petite barre d'outils.
    pub tools: f32,
    /// Elle a des icônes : même un terminal lui fait alors une place.
    pub foot: bool,
    /// Noms coupés dans le dossier de ce panneau.
    pub cut: Option<&'a FxHashSet<std::ffi::OsString>>,
    /// Terminal : taille du texte, opacité du fond ; fenêtre au premier plan.
    pub term: f32,
    pub glass: f32,
    pub window: bool,
}

/// Bouton enfoncé à l'instant : on agit à l'appui, pas au relâchement.
fn down(re: &egui::Response) -> bool {
    re.contains_pointer() && re.ctx.input(|i| i.pointer.primary_pressed())
}

pub fn elide(p: &Painter, s: &str, f: FontId, c: Color32, w: f32) -> std::sync::Arc<egui::Galley> {
    let mut j = LayoutJob::simple_singleline(s.into(), f, c);
    j.wrap = TextWrapping { max_width: w.max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    p.layout_job(j)
}

/// Texte calé à droite de `at`, tous les chiffres à la même largeur : d'une
/// ligne à l'autre ils tombent les uns sous les autres, dans la police normale.
pub fn figures(p: &Painter, at: egui::Pos2, s: &str, f: &FontId, c: Color32) -> f32 {
    // Largeurs lues une fois par image et par police : sinon 26 lectures par
    // date, les deux tiers du temps passé à dessiner une liste.
    thread_local!(static SEEN: std::cell::RefCell<(u64, Vec<(FontId, [f32; 128])>)> = const { std::cell::RefCell::new((0, Vec::new())) });
    let pass = p.ctx().cumulative_pass_nr();
    let (g, w) = SEEN.with_borrow_mut(|(at, fonts)| {
        if std::mem::replace(at, pass) != pass {
            fonts.clear();
        }
        let i = fonts.iter().position(|x| x.0 == *f).unwrap_or_else(|| {
            fonts.push((f.clone(), [f32::NAN; 128]));
            fonts.len() - 1
        });
        let known = &mut fonts[i].1;
        p.ctx().fonts_mut(|x| {
            let (j, w) = figures_job(s, f, c, |c| match known.get_mut(c as usize) {
                Some(w) => {
                    if w.is_nan() {
                        *w = x.glyph_width(f, c);
                    }
                    *w
                }
                None => x.glyph_width(f, c),
            });
            (x.layout_job(j), w)
        })
    });
    p.galley(pos2(at.x - w, at.y - g.size().y / 2.0), g, c);
    w
}

fn figures_job(s: &str, f: &FontId, c: Color32, mut width: impl FnMut(char) -> f32) -> (LayoutJob, f32) {
    let cell = ('0'..='9').map(&mut width).fold(0.0, f32::max);
    let mut j = LayoutJob { text: String::with_capacity(s.len()), sections: Vec::with_capacity(s.len()), break_on_newline: false, wrap: TextWrapping { max_width: f32::INFINITY, ..Default::default() }, ..Default::default() };
    // Blanc laissé à droite du chiffre précédent.
    let (mut left, mut total) = (0.0, 0.0);
    for d in s.chars() {
        let w = width(d);
        let pad = if d.is_ascii_digit() { (cell - w) / 2.0 } else { 0.0 };
        // Pas `append` : il réunit les voisins, et l'approche les décalerait.
        let from = j.text.len();
        j.text.push(d);
        let byte_range = egui::text::ByteIndex(from)..egui::text::ByteIndex(j.text.len());
        j.sections.push(egui::text::LayoutSection { leading_space: left + pad, wrap_indent: 0.0, byte_range, format: egui::TextFormat::simple(f.clone(), c) });
        left = pad;
        total += w + 2.0 * pad;
    }
    (j, total)
}

/// Boutons propres à un dossier spécial (corbeille, volume amovible,
/// archive), au bout de la barre du chemin. Rend le bord droit restant.
fn special(ui: &Ui, p: &Painter, r: Rect, id: egui::Id, tab: &Tab, lk: &Look, acts: &mut Vec<Act>) -> f32 {
    use crate::cmd::Cmd;
    use crate::icons::{self, Icon};
    let th = lk.th;
    // De droite à gauche : icône, texte, bulle, couleur, actif, commande.
    let mut v: Vec<(Icon, String, &str, Color32, bool, Cmd)> = vec![];
    if let Source::Archive(a) = &tab.src {
        if a.outer.is_none() {
            v.push((Icon::Extract, tr!("Extract all").into(), tr!("Extracts the whole archive into a folder next to it"), th.accent, true, Cmd::UnpackAll));
        }
    } else if let Source::Places(_) = &tab.src {
        if tab.in_servers() {
            v.push((Icon::Add, tr!("New…").into(), tr!("Adds a connection to ~/.ssh/config (F7)"), th.accent, true, Cmd::SshNew));
            v.push((Icon::Pencil, tr!("Edit…").into(), tr!("Name, address, user, port, key and password of this connection (F4)"), th.accent, true, Cmd::SshEdit));
            v.push((Icon::CopyTo, tr!("Clone…").into(), tr!("Creates a connection from this one, with all its options (Shift+F5)"), th.accent, true, Cmd::SshClone));
            v.push((Icon::EmptyTrash, tr!("Delete…").into(), tr!("Removes this connection from ~/.ssh/config, after confirmation (Del)"), th.red, true, Cmd::Trash));
        } else {
            v.push((Icon::Network, tr!("Network…").into(), tr!("Nearby devices and shares, or an address to type"), th.accent, true, Cmd::Network));
        }
        if let Some((i, s, tip, c)) = tab.place().and_then(crate::places::Place::actions) {
            v.push((i, s.into(), tip, if c == Cmd::EmptyTrash { th.red } else { th.accent }, true, c));
        }
    } else if !matches!(tab.src, Source::Dir) {
    } else if let Some(root) = crate::special::trash_root(&tab.dir) {
        let top = tab.dir.parent() == Some(root);
        v.push((Icon::EmptyTrash, tr!("Empty the trash").into(), tr!("Permanently deletes everything in it, after confirmation"), th.red, !top || !tab.entries.is_empty(), Cmd::EmptyTrash));
        if top {
            let n = tab.marks.len();
            v.push((Icon::Restore, if n > 1 { tr!("Restore ({n})") } else { tr!("Restore").into() }, tr!("Puts the selection back in its original place"), th.accent, n > 0 || tab.current().is_some(), Cmd::Restore));
        }
    } else if crate::net::split(&tab.dir).is_some() {
        v.push((Icon::Eject, tr!("Disconnect").into(), tr!("Closes the connection to this share or server"), th.accent, true, Cmd::Eject));
    } else if crate::special::is_media(&tab.dir) {
        let m = crate::special::target(&crate::special::mounts_shown(), &tab.dir, tab.current_path().as_deref());
        match m {
            Some(m) => {
                let s = if tab.dir.starts_with(&m.at) { tr!("Eject").into() } else { tr!("Eject {}", m.name()) };
                v.push((Icon::Eject, s, tr!("Unmounts the volume so that it can be unplugged"), th.accent, true, Cmd::Eject));
            }
            None => {
                // Un volume tout juste branché : le dossier apparaît avant le montage.
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
                v.push((Icon::Disk, tr!("Volumes").into(), tr!("All disks and mounts"), th.accent, true, Cmd::Volumes));
            }
        }
    }
    if matches!(tab.src, Source::Dir) && (tab.admin || lk.focused) && crate::admin::live().is_some() {
        v.push((Icon::Lock, tr!("Administrator").into(), tr!("Administrator rights active. Click to give them up; they end on their own after 5 minutes without use"), th.yellow, true, Cmd::AdminOff));
    }
    let mut x = r.right() - 8.0;
    if v.is_empty() {
        return x - 4.0;
    }
    // Panneau étroit : l'icône seule, la bulle dit le reste.
    let wide = r.width() > 230.0 + 170.0 * v.len() as f32;
    for (i, s, tip, c, on, cmd) in v {
        let ink = if on { mix(c, th.bright, 0.35) } else { mix(th.bg, th.dim, 0.6) };
        let g = elide(p, if wide { &s } else { "" }, FontId::proportional(lk.size - 1.0), ink, 200.0);
        let w = if wide { g.size().x + 37.0 } else { 30.0 };
        let b = Rect::from_min_max(pos2(x - w, r.center().y - 12.5), pos2(x, r.center().y + 12.5));
        let re = ui.interact(b, id.with(("special", cmd.label())), if on { Sense::click() } else { Sense::hover() });
        let k = if !on { 0.05 } else if re.is_pointer_button_down_on() { 0.38 } else if re.hovered() { 0.28 } else { 0.15 };
        p.rect(b, 7.0, mix(th.bg, c, k), Stroke::new(1.0, mix(th.bg, c, if on { k + 0.22 } else { 0.12 })), StrokeKind::Inside);
        icons::paint(p, pos2(if wide { b.left() + 17.0 } else { b.center().x }, b.center().y), i, th, if on { 1.0 } else { 0.35 });
        if wide {
            p.galley(pos2(b.left() + 28.0, b.center().y - g.size().y / 2.0), g, ink);
        }
        if re.clicked() {
            acts.extend([Act::Focus, Act::Cmd(cmd)]);
        }
        re.on_hover_text(if wide { tip.into() } else { format!("{s} — {tip}") });
        x = b.left() - 6.0;
    }
    x - 4.0
}

/// Icône d'un terminal ; celle de Claude dit par sa couleur s'il faut y aller.
/// Oui : rouge, il pose une question ; vert, il a fini. Non : jaune, il
/// travaille ; orange, c'est lu ou rien n'est commencé.
fn term_icon(s: &crate::term::Shell, th: &Theme, on: bool) -> (crate::icons::Icon, Color32) {
    use crate::term::Agent;
    let c = match s.agent() {
        Agent::None => return (crate::icons::Icon::Terminal, if on { th.accent } else { th.dim }),
        Agent::Blocked => th.red,
        _ if s.unseen() => th.green,
        Agent::Working => th.yellow,
        Agent::Idle => Color32::from_rgb(0xd9, 0x77, 0x57),
    };
    (crate::icons::Icon::Claude, c)
}

/// Le terminal affiché : un trait fin sur le bas de la rangée `r`, qui s'efface
/// vers `x.min` et `x.max`, sous un halo à peine visible, comme les onglets de
/// Tenet. Gris si le panneau est inactif.
fn underline(p: &Painter, r: Rect, x: egui::Rangef, th: &Theme, focused: bool) {
    const N: u32 = 32;
    // Du bas vers le haut : la lumière décroît vite.
    const ROWS: [(f32, f32); 4] = [(0.0, 1.0), (0.3, 0.45), (0.65, 0.12), (1.0, 0.0)];
    let c = if focused { th.glow } else { mix(th.line, th.text, 0.45) };
    let half = x.span() / 2.0;
    let (mut halo, mut bar) = (egui::Mesh::default(), egui::Mesh::default());
    for k in 0..=N {
        let t = k as f32 / N as f32 * 2.0 - 1.0;
        let round = 1.0 - t * t;
        for (up, a) in ROWS {
            halo.colored_vertex(pos2(x.center() + t * half * 0.76, r.bottom() - 13.0 * round.sqrt() * up), alpha(c, 0.11 * a * round));
        }
        // Plein au milieu, il s'éteint sur le quart de chaque bout.
        let ink = alpha(c, ((1.0 - t.abs()) * 2.0).min(1.0));
        for y in [r.bottom() - 1.5, r.bottom()] {
            bar.colored_vertex(pos2(x.center() + t * half, y), ink);
        }
    }
    for (m, rows) in [(&mut halo, ROWS.len() as u32), (&mut bar, 2)] {
        for (k, j) in (0..N).flat_map(|k| (0..rows - 1).map(move |j| (k, j))) {
            let (a, b) = (k * rows + j, (k + 1) * rows + j);
            m.add_triangle(a, a + 1, b);
            m.add_triangle(b, a + 1, b + 1);
        }
    }
    p.add(halo);
    p.add(bar);
}

/// Les terminaux d'un groupe, côte à côte, et « + » pour en ajouter un. Rend la
/// place réservée à l'onglet ou au terminal tenu, s'il viendrait ici, et son rang.
fn group_row(ui: &Ui, p: &Painter, r: Rect, id: egui::Id, g: &crate::group::Terms, lk: &Look, acts: &mut Vec<Act>) -> Option<(usize, Rect)> {
    let th = lk.th;
    let font = term_font(lk.size);
    let names: Vec<String> = (0..g.shells().len()).map(|i| g.label(i)).collect();
    let text: Vec<f32> = names.iter().map(|s| p.layout_no_wrap(s.clone(), font.clone(), th.text).size().x.ceil() + 41.0).collect();
    // Le terminal tenu quitte la rangée ; une place s'y ouvre s'il y revient.
    let sub = lk.pull.and_then(|d| d.sub);
    let rest: Vec<usize> = (0..names.len()).filter(|i| Some(*i) != sub).collect();
    let guest = lk.pull.and_then(|d| if d.join { Some(d.text) } else { d.row.and(sub).map(|j| text[j]) });
    let want: Vec<f32> = rest.iter().map(|&i| text[i]).chain(guest).collect();
    let mut ws = fit(&want, r.width() - 46.0);
    let mut x = r.left() + 7.0;
    let guest = guest.and_then(|_| ws.pop()).zip(lk.pull).map(|(w, d)| {
        let at = match d.row {
            Some(true) => nearest_gap(&ws, d.pos.x - d.grab * w - x),
            Some(false) => sub.unwrap_or(0),
            None => ws.len(),
        };
        (at, w)
    });
    // Le trait glisse d'un terminal à l'autre. C'est son rang qui est animé : il
    // reste sous le nom quand la largeur du panneau change.
    let at = ui.ctx().animate_value_with_time(id.with(("trait du groupe", &g.shells()[0].id)), g.on() as f32, 0.16);
    // Celui qu'on tient a déjà son propre contour.
    if sub.is_none() {
        let at = at.clamp(0.0, (ws.len() - 1) as f32);
        let edges = |i: usize| {
            let a = x + ws[..i].iter().sum::<f32>();
            [a + 4.0, a + ws[i] - 6.0]
        };
        let ([a0, a1], [b0, b1]) = (edges(at.floor() as usize), edges(at.ceil() as usize));
        underline(p, r, egui::Rangef::new(egui::lerp(a0..=b0, at.fract()), egui::lerp(a1..=b1, at.fract())), th, lk.focused);
    }
    let mut joint = None;
    let mut open = |k: usize, x: &mut f32| {
        if let Some((at, w)) = guest.filter(|g| g.0 == k) {
            let j = Rect::from_min_size(pos2(*x, r.top() + 3.0), vec2(w, r.height() - 4.0));
            landing_mark(p, j, th);
            joint = Some((at, j));
            *x += w;
        }
    };
    for (k, w) in ws.into_iter().enumerate() {
        open(k, &mut x);
        let i = rest[k];
        let (s, on) = (&g.shells()[i], i == g.on());
        // Les autres s'écartent en glissant, le temps d'un déplacement.
        let slid = ui.ctx().animate_value_with_time(id.with(("place du terminal", &s.id)), x - r.left(), if sub.is_some() { 0.12 } else { 0.0 });
        let b = Rect::from_min_size(pos2(r.left() + slid, r.top() + 4.0), vec2(w - 2.0, r.height() - 8.0));
        x += w;
        let re = ui.interact(b, id.with(("terminal du groupe", &s.id)), Sense::click());
        let hover = lk.pull.is_none() && ui.rect_contains_pointer(b);
        let (icon, c) = term_icon(s, th, on);
        if w > 24.0 {
            crate::icons::tinted_paint(p, pos2(b.left() + 14.0, b.center().y), icon, th, c);
        }
        let ink = if on && lk.focused { th.bright } else if on { th.text } else if hover { mix(th.dim, th.bright, 0.6) } else { th.dim };
        // La croix, au survol, prend sa place sur le nom.
        let cross = hover && w > 60.0;
        let room = b.width() - if cross { 48.0 } else { 34.0 };
        if room > 14.0 {
            let t = elide(p, &names[i], font.clone(), ink, room);
            p.galley(pos2(b.left() + 27.0, b.center().y - t.size().y / 2.0), t, ink);
        }
        let close = Rect::from_center_size(pos2(b.right() - 13.0, b.center().y), vec2(17.0, 17.0));
        let mut gone = re.middle_clicked();
        if cross {
            let cr = ui.interact(close, id.with(("fermer du groupe", &s.id)), Sense::click());
            if cr.hovered() {
                p.rect_filled(close, 4.0, alpha(th.text, 0.14));
            }
            let st = Stroke::new(1.3, if cr.hovered() { th.bright } else { th.dim });
            let (o, d) = (close.center(), 3.3);
            p.line_segment([o - vec2(d, d), o + vec2(d, d)], st);
            p.line_segment([o + vec2(-d, d), o + vec2(d, -d)], st);
            gone |= cr.clicked();
        }
        if gone {
            acts.push(Act::CloseTerm(i));
            continue;
        }
        if lk.pull.is_some() {
            continue;
        }
        let on_cross = cross && ui.input(|i| i.pointer.interact_pos()).is_some_and(|q| close.contains(q));
        let re = re.on_hover_ui(|ui| {
            let status = s.status().map_or(String::new(), |s| s + "\n");
            ui.label(tr!("{status}{}\nDouble-click: {}", crate::util::tilde(&s.dir), tr!("rename")));
        });
        if re.double_clicked() {
            acts.push(Act::NameTerm(i));
        } else if down(&re) && !on_cross {
            acts.push(Act::SelectTerm(i));
            if let Some(q) = ui.input(|i| i.pointer.latest_pos()) {
                acts.push(Act::HoldTerm(i, ((q.x - b.left()) / w).clamp(0.0, 1.0), w, text[i].clamp(TAB_MIN, TAB_MAX)));
            }
        }
    }
    open(rest.len(), &mut x);
    let b = Rect::from_center_size(pos2(x + 13.0, r.center().y), vec2(22.0, 22.0));
    let re = ui.interact(b, id.with("terminal de plus"), Sense::click()).on_hover_text(format!("{}  ({})", crate::cmd::Cmd::TermHere.label(), crate::cmd::Cmd::TermHere.keys()));
    if re.hovered() {
        p.rect_filled(b, 5.0, alpha(th.text, 0.1));
    }
    let (o, st) = (b.center(), Stroke::new(1.3, if re.hovered() { th.bright } else { th.dim }));
    p.line_segment([o - vec2(4.5, 0.0), o + vec2(4.5, 0.0)], st);
    p.line_segment([o - vec2(0.0, 4.5), o + vec2(0.0, 4.5)], st);
    if down(&re) {
        acts.push(Act::Focus);
        acts.push(Act::Cmd(crate::cmd::Cmd::TermHere));
    }
    joint
}

/// La barre d'onglets, percée à la forme de l'onglet `x` : on voit au travers.
fn pierced(r: Rect, x: egui::Rangef, c: Color32) -> egui::Shape {
    const R: f32 = 7.5;
    if x.span() < 2.0 * R {
        return egui::Shape::rect_filled(r, 0.0, c);
    }
    // Jusqu'au milieu du trait de `outline`, qui cache le bord.
    let (top, x) = (r.top() + 5.75, egui::Rangef::new(x.min + 0.75, x.max - 0.75));
    let mut m = egui::Mesh::default();
    for (x0, x1, y1) in [(r.left(), x.min, r.bottom()), (x.max, r.right(), r.bottom()), (x.min, x.max, top)] {
        m.add_colored_rect(Rect::from_min_max(r.min.max(pos2(x0, r.top())), pos2(x1, y1)), c);
    }
    for (at, sx) in [(x.min, 1.0), (x.max, -1.0)] {
        let o = m.vertices.len() as u32;
        m.colored_vertex(pos2(at, top), c);
        for i in 0..=8u32 {
            let (s, k) = (i as f32 / 8.0 * std::f32::consts::FRAC_PI_2).sin_cos();
            m.colored_vertex(pos2(at + sx * R * (1.0 - s), top + R * (1.0 - k)), c);
            if i > 0 {
                m.add_triangle(o, o + i, o + i + 1);
            }
        }
    }
    egui::Shape::mesh(m)
}

impl Panel {
    /// Contour du panneau : un seul trait, qui enveloppe la liste et son
    /// onglet. Même forme pour les deux panneaux, seule la couleur change.
    pub fn outline(&self, p: &Painter, rect: Rect, th: &Theme, on: bool) {
        const R: f32 = 7.0;
        let r = Rect::from_min_max(pos2(rect.left(), rect.top() + TABS_H - 1.0), rect.max).shrink(1.0);
        // Dehors des coins et bord extérieur : la couleur du fond de fenêtre.
        for (x0, x1, y0, y1) in [(rect.left(), r.left(), r.top(), rect.bottom()), (r.right(), rect.right(), r.top(), rect.bottom()), (rect.left(), rect.right(), r.bottom(), rect.bottom())] {
            p.rect_filled(Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)), 0.0, th.deep);
        }
        for (c, sx, sy) in [(r.left_top(), 1.0, 1.0), (r.right_top(), -1.0, 1.0), (r.left_bottom(), 1.0, -1.0), (r.right_bottom(), -1.0, -1.0)] {
            let mut m = egui::Mesh::default();
            m.colored_vertex(c, th.deep);
            for i in 0..=6u32 {
                let (s, o) = (i as f32 / 6.0 * std::f32::consts::FRAC_PI_2).sin_cos();
                m.colored_vertex(c + vec2(sx * R * (1.0 - s), sy * R * (1.0 - o)), th.deep);
                if i > 0 {
                    m.add_triangle(0, i, i + 1);
                }
            }
            p.add(m);
        }
        let mut pts = vec![];
        // Quart de cercle qui finit la ligne au coin `c`, de `a` vers `b`.
        let mut turn = |c: egui::Pos2, a: egui::Vec2, b: egui::Vec2, k: f32| {
            pts.extend((0..=6).map(|i| {
                let (s, o) = (i as f32 / 6.0 * std::f32::consts::FRAC_PI_2).sin_cos();
                c + a * (k * (1.0 - s)) + b * (k * (1.0 - o))
            }));
        };
        let (up, dn, le, ri) = (vec2(0.0, -1.0), vec2(0.0, 1.0), vec2(-1.0, 0.0), vec2(1.0, 0.0));
        turn(r.left_bottom(), ri, up, R);
        turn(r.left_top(), dn, ri, R);
        let t = self.tab_x;
        if t.span() > 20.0 {
            let (a, b, top) = (t.min + 0.75, t.max - 0.75, rect.top() + 5.75);
            turn(pos2(a, r.top()), le, up, 0.0);
            turn(pos2(a, top), dn, ri, 7.5);
            turn(pos2(b, top), le, dn, 7.5);
            turn(pos2(b, r.top()), up, ri, 0.0);
        }
        turn(r.right_top(), le, dn, R);
        turn(r.right_bottom(), up, le, R);
        pts.dedup_by(|a, b| a.distance(*b) < 0.05);
        let rest = if on { th.glow } else { mix(th.bg, th.text, 0.2) };
        let wave = self.wave.filter(|_| on).map(|w| (w, (p.ctx().input(|i| i.time) - w.start) as f32 / WAVE)).filter(|w| w.1 < 1.0);
        let Some((w, t)) = wave else {
            p.add(egui::Shape::closed_line(pts, Stroke::new(1.25, rest)));
            return;
        };
        // Clic : la lumière part de l'onglet et fait le tour par les deux côtés.
        p.ctx().request_repaint();
        let half = (0..pts.len()).map(|i| pts[i].distance(pts[(i + 1) % pts.len()])).sum::<f32>() / 2.0;
        let head = 60.0 + (half - 60.0) * (1.0 - (1.0 - t).powi(3));
        let from = pos2(w.x.clamp(self.tab_x.min + 9.0, (self.tab_x.max - 9.0).max(self.tab_x.min + 9.0)), rect.top() + 5.75);
        p.add(egui::Shape::closed_line(pts.clone(), Stroke::new(1.25, if w.lit { th.glow } else { mix(th.bg, th.text, 0.2) })));
        let spark = mix(th.glow, th.bright, 0.85 * (1.0 - t * t));
        for back in [false, true] {
            if !w.lit {
                p.line(along(&pts, from, back, 0.0, head), Stroke::new(1.25, th.glow));
            }
            // La tête de la lumière, plus claire, s'éteint en route.
            for k in 0..4 {
                let (a, b) = (head - 45.0 * (k + 1) as f32, head - 45.0 * k as f32);
                p.line(along(&pts, from, back, a.max(0.0), b.max(0.0)), Stroke::new(1.25 + 0.75 * (1.0 - t), mix(th.glow, spark, 1.0 - k as f32 / 4.0)));
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, slot: usize, rect: Rect, lk: &Look, acts: &mut Vec<Act>) {
        let th = lk.th;
        let id = ui.scope_id().with(("panneau", slot));
        let p = ui.painter_at(rect);
        // Sous un terminal, rien : le bureau se voit au travers.
        let glass = self.tabs[self.active].term().is_some();
        if !glass {
            p.rect_filled(rect, 0.0, th.bg);
        }
        let small = FontId::proportional(lk.size - 1.5);
        let font = FontId::proportional(lk.size);
        let mut y = rect.top();
        let strip = |y: &mut f32, h: f32| {
            let r = Rect::from_min_size(pos2(rect.left(), *y), vec2(rect.width(), h));
            *y += h;
            r
        };

        // ------------------------------------------------------- onglets
        {
            let r = strip(&mut y, TABS_H);
            // Peinte plus bas, une fois connue la place de l'onglet actif.
            let (band, back) = (r, p.add(egui::Shape::Noop));
            let r = r.with_min_x(r.left() + lk.start);
            self.tab_x = egui::Rangef::NOTHING;
            let n = self.tabs.len();
            // Icône et marges comprises. La croix, au survol seulement, prend sa
            // place sur le texte.
            let text: Vec<f32> = self.tabs.iter().map(|t| (p.layout_no_wrap(t.title(), tab_font(t, lk.size), th.text).size().x.ceil() + 39.0 + count(t).map_or(0.0, |_| COUNT_W)).clamp(TAB_MIN, TAB_MAX)).collect();
            // L'onglet tenu quitte la rangée ; une place s'ouvre là où il irait.
            // Seul de son panneau, il y reste : un panneau n'est jamais vide.
            let pull = lk.pull;
            let here = pull.filter(|d| d.here);
            let out = pull.and_then(|d| d.own).filter(|_| n > 1 || here.is_some());
            let rest: Vec<usize> = (0..n).filter(|i| Some(*i) != out).collect();
            let want: Vec<f32> = rest.iter().map(|&i| text[i]).chain(here.map(|d| d.text)).collect();
            let (mut ws, over) = tab_widths(&want, r.width() - 48.0);
            let mut onto = None;
            let gap = here.map(|d| {
                let w = ws.pop().unwrap_or(TAB_MIN);
                let x = d.pos.x - d.grab * w - self.tab_view.min + self.tab_off;
                let home = d.own.unwrap_or(rest.len());
                if d.band && d.term {
                    // Un terminal ne rejoint pas l'onglet dont il sort.
                    let joins: Vec<bool> = rest.iter().map(|&i| self.tabs[i].term().is_some() && !(d.sub.is_some() && i == self.active)).collect();
                    let x = d.pos.x - self.tab_view.min + self.tab_off;
                    let (at, k) = match d.own {
                        Some(_) => aim(&ws, &joins, w, self.landing.map_or(home, |l| l.at), x),
                        None => aim_from_afar(&ws, &joins, x),
                    };
                    onto = k.map(|k| rest[k]);
                    return (at, w);
                }
                (if d.band { nearest_gap(&ws, x) } else { home }, w)
            });
            self.onto = onto;
            // Bords gauches, puis le bout de la rangée.
            let (mut xs, mut goal, mut slot) = (vec![0.0f32], vec![[0.0f32; 2]; n], None);
            for k in 0..=rest.len() {
                let x = xs[xs.len() - 1];
                if let Some((at, w)) = gap.filter(|g| g.0 == k) {
                    slot = Some([x, w]);
                    if let Some(o) = out {
                        goal[o] = [x, w];
                    }
                    self.landing = Some(Landing { at, x, w });
                    xs.push(x + w);
                }
                if let Some(&i) = rest.get(k) {
                    let x = xs[xs.len() - 1];
                    goal[i] = [x, ws[k]];
                    xs.push(x + ws[k]);
                }
            }
            if gap.is_none() {
                self.landing = None;
            }
            let end = xs[xs.len() - 1];
            // Trop d'onglets : ils défilent, flèches et « + » restent à droite.
            let view = Rect::from_min_max(pos2(r.left() + 8.0, r.top()), pos2(r.right() - if over { 104.0 } else { 40.0 }, r.bottom()));
            let max = (end - view.width()).max(0.0);
            let mut off = 0.0;
            // Où chacun est dessiné : déjà en place, ou en train d'y glisser.
            if pull.is_some() && self.glide.is_none() {
                self.glide = Some(Glide { tabs: goal.clone(), slot, end });
            }
            let dt = ui.input(|i| i.stable_dt).min(0.04);
            if self.glide.as_ref().is_some_and(|g| g.tabs.len() != n) {
                self.glide = None;
            }
            if let Some(g) = &mut self.glide {
                if !g.step(&goal, slot, end, dt) {
                    ui.ctx().request_repaint();
                } else if pull.is_none() {
                    self.glide = None;
                }
            }
            let (at, slot, end) = match &self.glide {
                Some(g) => (g.tabs.clone(), g.slot, g.end),
                None => (goal.clone(), slot, end),
            };
            if over {
                let seen = (self.active, n, view.width() as i32);
                if let Some(d) = pull {
                    match self.landing {
                        // Tenu contre un bout de la rangée : elle défile.
                        Some(_) if d.band => {
                            let edge = (d.pos.x - view.right() + 30.0).max(0.0) - (view.left() + 30.0 - d.pos.x).max(0.0);
                            self.tab_to += edge.clamp(-40.0, 40.0) * 16.0 * dt;
                            if (edge < 0.0 && self.tab_to > 0.0) || (edge > 0.0 && self.tab_to < max) {
                                ui.ctx().request_repaint();
                            }
                        }
                        Some(l) => self.tab_to = reveal_tab(self.tab_to, l.x, l.x + l.w, view.width()),
                        None => {}
                    }
                } else if std::mem::replace(&mut self.tab_seen, seen) != seen {
                    let [x, w] = goal[self.active];
                    self.tab_to = reveal_tab(self.tab_to, x, x + w, view.width());
                }
                if ui.rect_contains_pointer(r) {
                    let d = crate::wheel::take(ui.ctx());
                    self.tab_to -= d.x + d.y;
                }
                for (k, dir) in [(0, -1.0f32), (1, 1.0)] {
                    let b = Rect::from_center_size(pos2(view.right() + 20.0 + 28.0 * k as f32, r.center().y + 2.5), vec2(28.0, 28.0));
                    let on = if dir < 0.0 { self.tab_to > 0.5 } else { self.tab_to < max - 0.5 };
                    let re = ui.interact(b, id.with(("defiler", k)), if on { Sense::click() } else { Sense::hover() });
                    // Un onglet par appui, puis en continu si l'on reste appuyé.
                    let now = ui.input(|i| i.time);
                    let first = down(&re);
                    if on && (first || (re.is_pointer_button_down_on() && now >= self.tab_next)) {
                        let at = self.tab_to;
                        let next = if dir < 0.0 { xs.iter().rev().find(|&&x| x < at - 1.0) } else { xs.iter().find(|&&x| x > at + 1.0) };
                        self.tab_to = next.copied().unwrap_or(at);
                        self.tab_next = now + if first { 0.35 } else { 0.11 };
                    }
                    if on && re.is_pointer_button_down_on() {
                        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((self.tab_next - now).max(0.0)));
                    }
                    if on && re.hovered() {
                        p.rect_filled(b, 6.0, mix(th.deep, th.text, 0.1));
                    }
                    let c = if !on { mix(th.deep, th.dim, 0.35) } else if re.hovered() { th.bright } else { th.dim };
                    let o = b.center();
                    p.line(vec![o + vec2(-2.2 * dir, -4.5), o + vec2(2.3 * dir, 0.0), o + vec2(-2.2 * dir, 4.5)], Stroke::new(1.5, c));
                }
                self.tab_to = self.tab_to.clamp(0.0, max);
                off = ui.ctx().animate_value_with_time(id.with("onglets-defilement"), self.tab_to, 0.12);
            }
            (self.tab_view, self.tab_off) = (view.x_range(), off);
            let whole = &p;
            let p = p.with_clip_rect(if over { view.intersect(p.clip_rect()) } else { p.clip_rect() });
            if let Some(q) = ui.input(|i| i.pointer.hover_pos()) {
                self.light = q;
            }
            if let Some([x, w]) = slot.filter(|_| onto.is_none()) {
                let tr = Rect::from_min_size(pos2(view.left() + x - off, r.top() + 5.0), vec2(w, r.height() - 5.0));
                landing_mark(&p, tr, th);
            }
            for (i, t) in self.tabs.iter().enumerate() {
                if Some(i) == out {
                    continue;
                }
                let (x, w) = (view.left() + at[i][0] - off, at[i][1]);
                let tr = Rect::from_min_max(pos2(x, r.top() + 5.0), pos2(x + w, r.bottom()));
                if over && (tr.right() <= view.left() || tr.left() >= view.right()) {
                    continue;
                }
                let re = ui.interact(if over { tr.intersect(view) } else { tr }, id.with(("onglet", i)), Sense::click());
                let on = i == self.active;
                let top = egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 };
                let hover = pull.is_none() && ui.rect_contains_pointer(if over { tr.intersect(view) } else { tr });
                let lift = ui.ctx().animate_bool_with_time_and_easing(id.with(("lueur", i)), hover, 0.14, egui::emath::easing::cubic_out);
                if on {
                    // Il se fond dans le panneau ; `outline` trace leur contour commun.
                    // Sur un terminal, étiquette et panneau sont une même plaque de verre.
                    p.rect_filled(tr, top, if glass { alpha(th.bg, lk.glass) } else { th.bg });
                    self.tab_x = if over { tr.intersect(view).x_range() } else { tr.x_range() };
                } else if lift > 0.0 {
                    // La forme qu'il prendra une fois actif : elle se lève, et la
                    // lumière y suit la souris.
                    light_tab(&p, tr, self.light, lift, th);
                } else if pull.is_none() && i + 1 != self.active && i + 1 < self.tabs.len() {
                    p.vline(tr.right(), (tr.top() + 11.0)..=(tr.bottom() - 11.0), Stroke::new(1.0, th.line));
                }
                if onto == Some(i) {
                    p.rect_filled(tr, top, alpha(th.glow, 0.14));
                    p.line(tab_shape(Rect::from_min_max(tr.min + vec2(0.75, 0.75), pos2(tr.right() - 0.75, tr.bottom())), 7.5), Stroke::new(1.25, th.glow));
                }
                let title = t.title();
                let o = pos2(tr.left() + 16.0, tr.center().y);
                if let Some(s) = t.terms() {
                    let (i, c) = term_icon(s.urgent(), th, on);
                    crate::icons::tinted_paint(&p, o, i, th, c);
                } else {
                    tab_icon(&p, o, t, &title, th, if on { 1.0 } else { 0.7 });
                }
                let c = if on && lk.focused { th.bright } else if on { th.text } else { mix(th.dim, th.bright, 0.6 * lift) };
                let alone = n == 1 && t.term().is_none();
                // Au survol, le nombre devient la croix, sans que rien d'autre ne bouge.
                let many = count(t);
                let cross = !alone && hover && (!over || tr.right() <= view.right() + 4.0);
                let end = if many.is_some() { 38.0 + COUNT_W } else if cross { 58.0 } else { 38.0 };
                let g = elide(&p, &title, tab_font(t, lk.size), c, w - end);
                // Trois points à peine : autant ne rien écrire.
                if w - end > 14.0 {
                    p.galley(pos2(tr.left() + 29.0, tr.center().y - g.size().y / 2.0), g, c);
                }
                let shown = ui.ctx().animate_bool_with_time(id.with(("croix", i)), cross, 0.12);
                let mut close = Rect::NOTHING;
                if many.is_some() || shown > 0.0 {
                    let mut gone = cross && re.middle_clicked();
                    close = paint_count(&p, tr, many.as_deref(), lk.size, th, on, shown, |r| {
                        if !cross {
                            return false;
                        }
                        let cr = ui.interact(r.expand(2.0), id.with(("fermer", i)), Sense::click());
                        gone |= cr.clicked();
                        cr.hovered()
                    }).expand(2.0);
                    if gone {
                        acts.push(Act::CloseTab(i));
                        continue;
                    }
                }
                if pull.is_some() {
                    continue;
                }
                let twice = if t.term().is_some() { tr!("rename") } else { tr!("favorite folders  (g)") };
                let re = re.on_hover_ui(|ui| {
                    let status = t.terms().and_then(|s| s.status()).map_or(String::new(), |s| s + "\n");
                    ui.label(tr!("{status}{}\nDouble-click: {twice}", crate::util::tilde(&t.dir)));
                });
                if re.double_clicked() {
                    acts.push(if t.term().is_some() { Act::NameTab(i) } else { Act::Favorites });
                } else if down(&re) {
                    if !(on && lk.focused) {
                        self.wave = Some(Wave { start: ui.input(|i| i.time), x: self.light.x, lit: lk.focused });
                    }
                    // L'onglet déjà ouvert : son panneau prend la main.
                    acts.push(if i == self.active { Act::Focus } else { Act::SelectTab(i) });
                    if !(cross && close.contains(self.light)) {
                        acts.push(Act::HoldTab(i, ((self.light.x - tr.left()) / w).clamp(0.0, 1.0), w, text[i]));
                    }
                }
            }
            whole.set(back, if glass { pierced(band, self.tab_x, th.deep) } else { egui::Shape::rect_filled(band, 0.0, th.deep) });
            let p = whole;
            if over {
                // Fondu du côté où il reste des onglets.
                let fade = |solid: f32, clear: f32| {
                    let mut m = egui::Mesh::default();
                    for (x, c) in [(solid, th.deep), (clear, Color32::TRANSPARENT)] {
                        m.colored_vertex(pos2(x, r.top()), c);
                        m.colored_vertex(pos2(x, r.bottom() - 1.0), c);
                    }
                    m.add_triangle(0, 1, 2);
                    m.add_triangle(1, 2, 3);
                    p.add(m);
                };
                // Pas sur l'onglet actif s'il est entier : il reste net jusqu'au bord.
                let (a, w) = (at[self.active][0] - off, at[self.active][1]);
                if off > 0.5 && !(-0.5..22.0).contains(&a) {
                    fade(view.left(), view.left() + 22.0);
                }
                if off < max - 0.5 && !(-22.0..0.5).contains(&(a + w - view.width())) {
                    fade(view.right(), view.right() - 22.0);
                }
            }
            let o = pos2(if over { view.right() + 80.0 } else { view.left() + end + 17.0 }, r.center().y + 2.5);
            let br = Rect::from_center_size(o, vec2(28.0, 28.0));
            let re = ui.interact(br, id.with("nouvel-onglet"), Sense::click());
            if re.hovered() {
                p.rect_filled(br, 5.0, mix(th.deep, th.text, 0.1));
            }
            let st = Stroke::new(1.4, if re.hovered() { th.bright } else { th.dim });
            p.line_segment([o - vec2(5.0, 0.0), o + vec2(5.0, 0.0)], st);
            p.line_segment([o - vec2(0.0, 5.0), o + vec2(0.0, 5.0)], st);
            if down(&re) {
                acts.push(Act::Focus);
                acts.push(Act::Cmd(crate::cmd::Cmd::NewTab));
            }
        }

        self.joint = None;
        // Terminal : toute la place, sans barre de chemin ; un pied seulement s'il a des icônes.
        if let Some(g) = self.tabs[self.active].terms_mut() {
            let mut area = Rect::from_min_max(pos2(rect.left(), y), rect.max);
            if g.many() {
                let r = strip(&mut y, GROUP_H);
                // Pas de trait dessous : une fente dans la plaque de verre, par où
                // le bureau se voit mieux.
                let slit = r.bottom() - 1.0;
                p.rect_filled(r.with_max_y(slit), 0.0, alpha(th.bg, lk.glass));
                p.rect_filled(r.with_min_y(slit), 0.0, alpha(th.bg, lk.glass * 0.4));
                area.min.y = r.bottom();
                let j = group_row(ui, &p, r, id, g, lk, acts);
                (self.joint, self.joint_at) = (j.map(|j| j.1), j.map_or(0, |j| j.0));
            }
            let s = g.shown_mut();
            if lk.foot {
                area.max.y -= FOOT_H;
                let foot = rect.with_min_y(area.bottom());
                p.rect_filled(foot, 0.0, th.deep);
                p.hline(rect.x_range(), foot.top() + 0.5, Stroke::new(1.0, th.line));
                self.tools = Some(tools_at(foot, foot.right() - 12.0, lk.tools));
            }
            self.list_rect = area;
            p.rect_filled(area, 0.0, alpha(th.bg, lk.glass));
            if s.ui(ui, area, id.with("terminal"), th, lk.term, lk.focused && lk.window) && !lk.focused {
                acts.push(Act::Focus);
            }
            if let Some(t) = s.told.take() {
                acts.push(Act::Say(t));
            }
            // Encore seul : la rangée à venir se pose par-dessus, sans que le
            // terminal change de taille tant que rien n'est lâché.
            if !g.many() && lk.pull.is_some_and(|d| d.join) {
                let r = area.with_max_y(area.top() + GROUP_H);
                p.rect_filled(r, 0.0, th.bg);
                self.joint = group_row(ui, &p, r, id, g, lk, acts).map(|j| j.1);
            }
            return;
        }

        // -------------------------------------------------- fil d'Ariane
        let r = strip(&mut y, 40.0);
        let tab = &self.tabs[self.active];
        if let Some((text, fresh)) = &mut self.path_edit {
            let er = r.shrink2(vec2(8.0, 6.0));
            let e = ui.put(er, egui::TextEdit::singleline(text).id(id.with("chemin")).align(egui::Align2::LEFT_CENTER));
            if std::mem::take(fresh) {
                select_text(ui.ctx(), e.id, 0, text.chars().count());
                e.request_focus();
            }
            if e.lost_focus() {
                let ok = ui.input(|i| i.key_pressed(egui::Key::Enter));
                acts.push(Act::PathDone(ok.then(|| text.clone())));
            }
        } else {
            let bg = ui.interact(r, id.with("ariane"), Sense::click());
            let right = special(ui, &p, r, id, tab, lk, acts);
            // Segments (libellé, action) de gauche à droite.
            let home = crate::util::home();
            let mut segs: Vec<(String, Act)> = vec![];
            for a in tab.dir.ancestors() {
                if a == home {
                    segs.push(("~".into(), Act::Go(a.into())));
                    break;
                }
                if let Some(n) = crate::net::root_label(a) {
                    segs.push((n, Act::Go(a.into())));
                    break;
                }
                segs.push((name_of(a), Act::Go(a.into())));
            }
            segs.reverse();
            if let Source::Places(_) = &tab.src {
                segs = vec![(i18n::tr(crate::places::NAME).into(), Act::Focus)];
                if tab.in_servers() {
                    segs = vec![(i18n::tr(crate::places::NAME).into(), Act::Cmd(crate::cmd::Cmd::Volumes)), (i18n::tr(crate::places::SERVERS).into(), Act::Focus)];
                }
            }
            match &tab.src {
                Source::Archive(a) => {
                    let mut o = a.outer.as_deref();
                    let (at, mut n) = (segs.len(), 0);
                    while let Some(x) = o {
                        n += 1;
                        segs.insert(at, (x.label.clone(), Act::Outer(n)));
                        o = x.outer.as_deref();
                    }
                    segs.push((a.label.clone(), Act::GoInner(String::new())));
                    let mut acc = String::new();
                    for c in a.inner.split('/').filter(|c| !c.is_empty()) {
                        acc = if acc.is_empty() { c.into() } else { format!("{acc}/{c}") };
                        segs.push((c.into(), Act::GoInner(acc.clone())));
                    }
                }
                Source::List(t, _) => segs.push((t.clone(), Act::Focus)),
                Source::Dir | Source::Term(_) | Source::Places(_) => {}
            }
            let last = segs.len() - 1;
            let gs: Vec<_> = segs
                .iter()
                .enumerate()
                .map(|(i, (s, _))| {
                    let c = if i == last { if lk.focused { th.bright } else { th.text } } else { th.dim };
                    elide(&p, s, font.clone(), c, if i == last { 420.0 } else { 220.0 })
                })
                .collect();
            const GAP: f32 = 22.0;
            // Au bout de la remontée : l'ordinateur, ses volumes et le réseau.
            const TOP: f32 = 27.0;
            let avail = right - r.left() - 24.0 - TOP;
            let (mut first, mut w) = (last, gs[last].size().x);
            while first > 0 && w + gs[first - 1].size().x + GAP + 14.0 < avail {
                first -= 1;
                w += gs[first].size().x + GAP;
            }
            let cp = p.with_clip_rect(Rect::from_min_max(r.min, pos2(right - 8.0, r.bottom())));
            let mut x = r.left() + 12.0;
            let mut hit = false;
            let here = matches!(tab.src, Source::Places(_)) && !tab.in_servers();
            let b = Rect::from_center_size(pos2(x + 8.0, r.center().y), vec2(24.0, 24.0));
            let re = ui.interact(b, id.with("ordinateur"), Sense::click()).on_hover_text(tr!("Computer: volumes and network"));
            if re.hovered() && !here {
                cp.rect_filled(b, 6.0, mix(th.bg, th.text, 0.12));
            }
            crate::icons::paint(&cp, b.center(), crate::icons::Icon::Computer, th, if here || re.hovered() { 1.0 } else { 0.8 });
            if down(&re) {
                hit = true;
                acts.push(if here { Act::Focus } else { Act::Cmd(crate::cmd::Cmd::Volumes) });
            }
            x += TOP;
            if first > 0 {
                cp.text(pos2(x, r.center().y), Align2::LEFT_CENTER, "…", font.clone(), th.dim);
                x += 16.0;
            }
            for (i, (g, (_, act))) in gs.into_iter().zip(segs).enumerate().skip(first) {
                let gr = Rect::from_min_size(pos2(x, r.center().y - g.size().y / 2.0), g.size());
                let re = ui.interact(gr.expand2(vec2(7.0, 8.0)), id.with(("seg", i)), Sense::click());
                if re.hovered() {
                    cp.rect_filled(gr.expand2(vec2(7.0, 5.0)), 6.0, mix(th.bg, th.text, 0.12));
                }
                x += g.size().x;
                cp.galley(gr.min, g, th.text);
                if i != last {
                    let c = pos2(x + GAP / 2.0, r.center().y);
                    cp.line(vec![c + vec2(-1.8, -3.2), c + vec2(1.4, 0.0), c + vec2(-1.8, 3.2)], Stroke::new(1.1, mix(th.bg, th.dim, 0.7)));
                }
                x += GAP;
                if down(&re) {
                    hit = true;
                    acts.push(act);
                }
            }
            if bg.clicked() && !hit && bg.interact_pointer_pos().is_none_or(|q| q.x < right) {
                acts.push(Act::EditPath);
            }
        }

        // ----------------------------------------------------- colonnes
        let tab = &self.tabs[self.active];
        let r = strip(&mut y, 30.0);
        const PAD: f32 = 8.0;
        let full = rect.width() - 2.0 * PAD;
        // Selon la place : date, puis nombre de fichiers.
        let date_w = if full > 370.0 { 9.7 * lk.size } else { 0.0 };
        let size_w = 6.6 * lk.size;
        let count_w = if full > 520.0 { 4.9 * lk.size } else { 0.0 };
        let x_date = rect.right() - PAD - 4.0 - date_w;
        let x_size = x_date - size_w;
        let x_count = x_size - count_w;
        let x_name = rect.left() + PAD + 34.0;
        let mut head = |l: f32, w: f32, name: &str, s: Option<Sort>, right: bool| {
            let hr = Rect::from_min_size(pos2(l, r.top()), vec2(w, r.height()));
            let re = ui.interact(hr, id.with(("col", name)), Sense::click());
            let on = s == Some(tab.sort);
            let c = if on { th.bright } else if re.hovered() && s.is_some() { th.text } else { th.dim };
            let g = p.layout_no_wrap(name.into(), small.clone(), c);
            let gx = if right { hr.right() - g.size().x - 10.0 } else { hr.left() };
            let gw = g.size().x;
            p.galley(pos2(gx, r.center().y - g.size().y / 2.0), g, c);
            if l > x_name {
                p.vline(l - if right { 0.0 } else { 10.0 }, (r.top() + 9.0)..=(r.bottom() - 9.0), Stroke::new(1.0, th.line));
            }
            if on {
                // Petite flèche pleine, comme dans l'en-tête de File Pilot.
                let c = pos2(if right { gx - 10.0 } else { gx + gw + 10.0 }, r.center().y);
                let d = if tab.rev { 1.0 } else { -1.0 };
                p.line_segment([c - vec2(0.0, 4.0), c + vec2(0.0, 4.0)], Stroke::new(1.3, th.accent));
                p.line(vec![c + vec2(-2.8, 1.2 * d), c + vec2(0.0, 4.0 * d), c + vec2(2.8, 1.2 * d)], Stroke::new(1.3, th.accent));
            }
            if let Some(s) = s.filter(|_| down(&re)) {
                acts.push(Act::Sort(s));
            }
        };
        let name_w = x_count - x_name;
        let places = tab.places().cloned();
        if places.is_some() {
            head(x_name, 200.0, if tab.in_servers() { tr!("Connections from ~/.ssh/config") } else { tr!("Disks, mounts and network") }, None, false);
        } else {
            // La flèche du tri suit le mot, plus ou moins long selon la langue.
            let w = (p.layout_no_wrap(tr!("Name").into(), small.clone(), th.dim).size().x + 18.0).max(52.0);
            head(x_name, w, tr!("Name"), Some(Sort::Name), false);
            head(x_name + w + 12.0, 48.0, tr!("Ext"), Some(Sort::Ext), false);
            if count_w > 0.0 {
                head(x_count, count_w, tr!("Files"), Some(Sort::Count), true);
            }
            head(x_size, size_w, tr!("Size"), Some(Sort::Size), true);
        }
        if date_w > 0.0 && places.is_none() {
            head(x_date, date_w, if tab.sort == Sort::Btime { tr!("Created") } else { tr!("Modified") }, Some(if tab.sort == Sort::Btime { Sort::Btime } else { Sort::Mtime }), true);
        }
        p.hline((rect.left() + PAD)..=(rect.right() - PAD), y - 0.5, Stroke::new(1.0, th.line));

        // -------------------------------------------------------- liste
        let foot = Rect::from_min_max(pos2(rect.left(), rect.bottom() - FOOT_H), rect.max);
        let area = Rect::from_min_max(pos2(rect.left(), y), pos2(rect.right(), foot.top()));
        self.list_rect = area;
        let rh = lk.row;
        self.rows = (area.height() / rh).floor().max(1.0) as usize;
        let resp = ui.interact(area, id.with("liste"), Sense::click_and_drag());
        let tab = &mut self.tabs[self.active];
        let n = tab.view.len();
        let shown = area.height() - std::mem::take(&mut self.cover);
        let max_top = (n as f32 * rh - shown + 4.0).max(0.0);
        if resp.contains_pointer() && !lk.dragging {
            let d = crate::wheel::take(ui.ctx()).y;
            tab.top -= d;
            if d != 0.0 && !(0.0..=max_top).contains(&tab.top) {
                crate::wheel::stop(ui.ctx());
            }
        }
        if std::mem::take(&mut tab.reveal) {
            let (a, b) = (tab.cur as f32 * rh, (tab.cur + 1) as f32 * rh);
            if a < tab.top {
                tab.top = a;
            } else if b > tab.top + shown {
                tab.top = b - shown + 2.0;
            }
        }
        tab.top = tab.top.clamp(0.0, max_top);

        // Barre de défilement : zone de saisie large, trait fin.
        if max_top > 0.0 {
            let track = Rect::from_min_max(pos2(area.right() - 10.0, area.top()), area.max);
            let sr = ui.interact(track, id.with("defil"), Sense::click_and_drag());
            let h = (area.height() * area.height() / (n as f32 * rh)).max(28.0);
            if let Some(m) = sr.interact_pointer_pos() {
                tab.top = ((m.y - area.top() - h / 2.0) / (area.height() - h) * max_top).clamp(0.0, max_top);
            }
            let ty = area.top() + tab.top / max_top * (area.height() - h);
            let on = sr.hovered() || sr.dragged();
            let w = if on { 6.0 } else { 3.0 };
            let c = mix(th.bg, th.text, if on { 0.45 } else { 0.22 });
            ui.painter().rect_filled(Rect::from_min_size(pos2(area.right() - w - 2.0, ty), vec2(w, h)), w / 2.0, c);
        }

        let tab = &self.tabs[self.active];
        let row_at = |pos: egui::Pos2| {
            let r = ((pos.y - area.top() + tab.top) / rh).floor();
            (r >= 0.0 && (r as usize) < n).then_some(r as usize)
        };
        let ptr = resp.interact_pointer_pos().or(resp.hover_pos());
        let over = ptr.filter(|q| area.contains(*q)).and_then(row_at);
        let (pressed, second, mods, hover) =
            ui.input(|i| (i.pointer.primary_pressed(), i.pointer.secondary_pressed(), i.modifiers, i.pointer.hover_pos()));
        let name_box = |row: usize| {
            let ry = area.top() + row as f32 * rh - tab.top;
            Rect::from_min_max(pos2(x_name - 6.0, ry + 2.0), pos2(x_count - 12.0, ry + rh - 2.0))
        };
        // Texte d'un nom en cours de frappe et son bord gauche, décalé s'il
        // est trop long pour que le curseur reste visible.
        let laid = |s: &str, at: usize, b: Rect| {
            let g = p.layout_no_wrap(s.into(), font.clone(), th.bright);
            let cx = g.pos_from_cursor(egui::text::CCursor::new(at)).left();
            (b.left() + 6.0 - (cx - b.width() + 14.0).max(0.0), g)
        };
        let editing = self.multi.is_some();
        if let Some(m) = &mut self.multi {
            let (down, at, shift) = ui.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos(), i.modifiers.shift));
            let hit = |m: &crate::carets::Carets, r: usize| tab.entry(r).and_then(|e| m.row(&e.name).map(|k| (k, name_box(r))));
            let spot = |m: &crate::carets::Carets, k: usize, b: Rect, x: f32| {
                let (left, g) = laid(&m.names[k].text, m.names[k].at, b);
                g.cursor_from_pos(vec2(x - left, 4.0)).index.into()
            };
            if pressed || second {
                match over.filter(|_| pressed && resp.contains_pointer()).and_then(|r| hit(m, r)).zip(at) {
                    Some(((k, b), q)) if b.contains(q) => {
                        let i = spot(m, k, b, q.x);
                        m.click(k, i, shift);
                        m.drag = Some(k);
                    }
                    _ => acts.push(Act::CaretsDone),
                }
            } else if !down {
                m.drag = None;
            } else if let (Some(k), Some(q)) = (m.drag, at)
                && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO)
                && let Some(b) = (0..n).find_map(|r| hit(m, r).filter(|h| h.0 == k)).map(|h| h.1)
            {
                let i = spot(m, k, b, q.x);
                m.click(k, i, true);
            }
        }
        if resp.contains_pointer() && (pressed || second) && !editing {
            acts.push(Act::Focus);
            let now = std::time::Instant::now();
            let plain = pressed && !mods.ctrl && !mods.shift;
            let twice = plain
                && self.last_press.take().zip(ptr).is_some_and(|((t, q, r), at)| over == Some(r) && now - t < std::time::Duration::from_millis(350) && q.distance(at) < 6.0);
            match over {
                Some(r) if pressed && mods.ctrl => acts.push(Act::Toggle(r)),
                Some(r) if pressed && mods.shift => acts.push(Act::Range(r)),
                Some(r) if twice => {
                    self.opened = true;
                    acts.push(Act::Open(r));
                }
                Some(r) => {
                    self.last_press = ptr.filter(|_| plain).map(|q| (now, q, r));
                    acts.push(Act::Cursor(r));
                }
                None => {}
            }
        }
        if resp.middle_clicked() && !editing {
            if let Some(e) = over.and_then(|r| tab.entry(r)).filter(|e| e.is_dir && tab.is_dir()) {
                acts.push(Act::OpenTab(tab.path_of(e)));
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.opened = false;
        } else if !editing && resp.drag_started_by(egui::PointerButton::Primary) && !self.opened {
            let o = ui.input(|i| i.pointer.press_origin()).and_then(row_at);
            acts.extend(o.map(Act::DragStart));
        }
        if !editing { resp.context_menu(|ui| {
            let list = if places.is_some() {
                crate::cmd::CONTEXT_PLACES
            } else if tab.can_rotate() {
                crate::cmd::CONTEXT_IMAGE
            } else {
                crate::cmd::CONTEXT
            };
            if let Some(c) = menu_items(ui, th, list, &|_| true, &|_| None) {
                acts.push(Act::Cmd(c));
            }
        }); }

        let lp = ui.painter_at(area);
        let first = (tab.top / rh) as usize;
        let drop_on = hover.filter(|q| lk.dragging && area.contains(*q)).and_then(row_at).filter(|&r| (tab.is_up(r) && places.is_none()) || tab.entry(r).is_some_and(|e| e.is_dir));
        let shown_rows = first..(first + self.rows + 2).min(n);
        let row_rect = |row: usize| Rect::from_min_size(pos2(area.left() + PAD, area.top() + row as f32 * rh - tab.top), vec2(area.width() - 2.0 * PAD, rh));
        // Fonds : rayures et survol, puis la sélection, puis le curseur.
        for row in shown_rows.clone() {
            let hot = over == Some(row) && resp.hovered() && !lk.dragging && lk.pull.is_none();
            if hot || row % 2 == 1 {
                lp.rect_filled(row_rect(row), 5.0, mix(th.bg, th.text, if hot { 0.085 } else { 0.028 }));
            }
        }
        let mut row = shown_rows.start;
        while row < shown_rows.end {
            if !tab.marked(row) {
                row += 1;
                continue;
            }
            // Des lignes cochées qui se suivent forment un seul bloc, bordé
            // d'un seul trait ; il déborde de l'écran s'il y continue.
            let from = row;
            while row < shown_rows.end && tab.marked(row) {
                row += 1;
            }
            let mut b = row_rect(from).union(row_rect(row - 1));
            if from == shown_rows.start && from > 0 && tab.marked(from - 1) {
                b.min.y -= rh;
            }
            if row == shown_rows.end && row < n && tab.marked(row) {
                b.max.y += rh;
            }
            // Ambre : le bleu est réservé au curseur.
            lp.rect(b, 6.0, alpha(th.yellow, 0.15), Stroke::new(1.0, alpha(th.yellow, 0.75)), StrokeKind::Inside);
        }
        if shown_rows.contains(&tab.cur) {
            // Dans un bloc coché, son contour remplace celui du bloc ; ses coins
            // ne sont ronds qu'aux bouts du bloc. Ailleurs, il s'écarte un peu
            // des blocs voisins.
            let inside = tab.marked(tab.cur);
            let r = row_rect(tab.cur).shrink2(vec2(0.0, if inside { 0.0 } else { 1.0 }));
            let top = if inside && tab.cur > 0 && tab.marked(tab.cur - 1) { 0 } else { 6 };
            let low = if inside && tab.cur + 1 < n && tab.marked(tab.cur + 1) { 0 } else { 6 };
            let round = egui::CornerRadius { nw: top, ne: top, sw: low, se: low };
            if lk.focused {
                lp.rect(r, round, alpha(th.accent, 0.26), Stroke::new(1.0, th.accent), StrokeKind::Inside);
            } else {
                lp.rect_stroke(r, round, Stroke::new(1.0, mix(th.bg, th.accent, 0.45)), StrokeKind::Inside);
            }
            let bar = Rect::from_min_max(pos2(r.left(), r.top() + 6.0), pos2(r.left() + 3.5, r.bottom() - 6.0));
            lp.rect_filled(bar, egui::CornerRadius { nw: 0, sw: 0, ne: 2, se: 2 }, if lk.focused { th.glow } else { mix(th.bg, th.accent, 0.5) });
        }
        if let Some(r) = drop_on {
            lp.rect_stroke(row_rect(r), 6.0, Stroke::new(1.8, th.accent), StrokeKind::Inside);
        }
        // Texte des éléments cochés : l'ambre, éclairci pour rester lisible.
        let picked = mix(th.yellow, th.bright, 0.18);
        let query = crate::fuzzy::Query::new(&tab.filter);
        // Tous les curseurs clignotent ensemble, fixes tant qu'on tape.
        let blink = self.multi.as_ref().is_some_and(|m| {
            let ms = m.moved.elapsed().as_millis() as u64;
            let seen = lk.focused && ui.input(|i| i.focused);
            if seen {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500 - ms % 500));
            }
            seen && (ms / 500) % 2 == 0
        });
        // Toutes les icônes en un seul dessin, sous le texte des lignes.
        let icons_at = lp.add(egui::Shape::Noop);
        let mut sheet = crate::icons::Sheet::new(&lp, th);
        for row in shown_rows {
            let rr = Rect::from_min_size(pos2(area.left(), area.top() + row as f32 * rh - tab.top), vec2(area.width(), rh));
            if let Some(p) = places.as_ref().and_then(|v| v.get(row)) {
                crate::places::row(&lp, th, rr.shrink2(vec2(PAD, 0.0)).translate(vec2(-PAD, 0.0)).with_max_x(rr.right() - PAD), x_name, p, lk.size, row == tab.cur && lk.focused);
                continue;
            }
            let e = tab.entry(row);
            let marked = tab.marked(row);
            let solid = row == tab.cur && lk.focused;
            let soft = if solid || marked { mix(th.dim, if marked { picked } else { th.bright }, 0.5) } else { th.dim };
            let cy = rr.center().y;
            let spot = pos2(rr.left() + PAD + 17.0, cy);
            let Some(e) = e else {
                let st = Stroke::new(1.5, soft);
                lp.line_segment([spot + vec2(0.0, 5.5), spot - vec2(0.0, 5.5)], st);
                lp.line(vec![spot + vec2(-4.5, -1.0), spot - vec2(0.0, 5.5), spot + vec2(4.5, -1.0)], st);
                lp.text(pos2(x_name, cy), Align2::LEFT_CENTER, "..", font.clone(), soft);
                continue;
            };
            let cut = lk.cut.is_some_and(|c| c.contains(e.os_name()));
            let fade = if cut { 0.4 } else if e.hidden() { 0.62 } else { 1.0 };
            let ink = |c: Color32| if fade < 1.0 { mix(th.bg, c, fade) } else { c };
            let k = kind(e);
            sheet.add(spot, crate::icons::pick(k, &e.name), alpha(Color32::WHITE, fade));
            let col = ink(if e.broken { th.red } else if marked { picked } else if e.is_dir || solid { th.bright } else { th.text });
            if let Some((m, i)) = self.multi.as_ref().and_then(|m| m.row(&e.name).map(|i| (m, i))) {
                // Nom en cours de frappe, avec son curseur et sa sélection.
                let (b, nm, row) = (name_box(row), &m.names[i], &m.rows[i]);
                let edge = if row.error.is_some() { th.red } else { th.accent };
                lp.rect(b, 5.0, th.deep, Stroke::new(1.0, alpha(edge, if row.error.is_some() || row.changed { 0.95 } else { 0.5 })), StrokeKind::Inside);
                let mut b = b;
                if let Some(s) = row.error {
                    let g = lp.layout_no_wrap(s.into(), small.clone(), th.red);
                    let x = b.right() - g.size().x - 8.0;
                    if x > b.left() + 60.0 {
                        lp.galley(pos2(x, cy - g.size().y / 2.0), g, th.red);
                        b.max.x = x - 6.0;
                    }
                }
                let count = crate::carets::counters(&nm.text, i);
                if !count.is_empty() && row.error.is_none() {
                    // Ce que donne le compteur : le nom entier, ou sa seule valeur s'il manque de place.
                    let typed = lp.layout_no_wrap(nm.text.clone(), font.clone(), th.bright).size().x;
                    let room = b.width() - typed - 30.0;
                    let whole = lp.layout_no_wrap(format!("→ {}", row.after), small.clone(), th.accent);
                    let g = if whole.size().x <= room { whole } else { lp.layout_no_wrap(count.iter().map(|c| c.1.as_str()).collect::<Vec<_>>().join(" "), small.clone(), th.accent) };
                    let x = b.right() - g.size().x - 8.0;
                    lp.galley(pos2(x, cy - g.size().y / 2.0), g, th.accent);
                    b.max.x = x - 6.0;
                }
                let (left, g) = laid(&nm.text, nm.at, b);
                let ip = lp.with_clip_rect(b.shrink2(vec2(3.0, 0.0)).intersect(area));
                let x_of = |i: usize| left + g.pos_from_cursor(egui::text::CCursor::new(i)).left();
                for (r, _) in &count {
                    let n = |b: usize| nm.text[..b].chars().count();
                    ip.rect_filled(Rect::from_min_max(pos2(x_of(n(r.start)), b.top() + 3.0), pos2(x_of(n(r.end)), b.bottom() - 3.0)), 3.0, alpha(th.accent, 0.24));
                }
                let (from, to) = nm.range();
                if from != to {
                    ip.rect_filled(Rect::from_min_max(pos2(x_of(from), b.top() + 3.0), pos2(x_of(to), b.bottom() - 3.0)), 3.0, alpha(th.accent, 0.42));
                }
                let caret = x_of(nm.at);
                ip.galley(pos2(left, cy - g.size().y / 2.0), g, th.bright);
                if blink {
                    ip.vline(caret.round(), (b.top() + 4.0)..=(b.bottom() - 4.0), Stroke::new(1.6, th.accent));
                }
            } else if self.rename.as_ref().is_none_or(|r| r.0 != e.name) {
                let stem = crate::util::split_ext(&e.name).0.len();
                let hits = if query.is_empty() { vec![] } else { query.spans(&e.name) };
                let g = if !hits.is_empty() {
                    // Filtré : les lettres trouvées ressortent.
                    let mut j = LayoutJob::default();
                    let plain = egui::TextFormat::simple(font.clone(), col);
                    let hot = egui::TextFormat { background: ink(mix(th.bg, th.accent, 0.46)), ..egui::TextFormat::simple(font.clone(), ink(th.bright)) };
                    let mut at = 0;
                    for h in hits {
                        j.append(&e.name[at..h.start], 0.0, plain.clone());
                        j.append(&e.name[h.clone()], 0.0, hot.clone());
                        at = h.end;
                    }
                    j.append(&e.name[at..], 0.0, plain);
                    j.wrap = TextWrapping { max_width: (name_w - 16.0).max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                    lp.layout_job(j)
                } else if tab.sort == Sort::Ext && !e.is_dir && stem < e.name.len() && !marked {
                    // Trié par extension : elle ressort, tout en restant au nom.
                    let mut j = LayoutJob::default();
                    let fmt = |c| egui::TextFormat::simple(font.clone(), c);
                    j.append(&e.name[..stem], 0.0, fmt(col));
                    j.append(&e.name[stem..], 0.0, fmt(ink(th.accent)));
                    j.wrap = TextWrapping { max_width: (name_w - 16.0).max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                    lp.layout_job(j)
                } else {
                    elide(&lp, &e.name, font.clone(), col, name_w - 16.0)
                };
                let gw = g.size().x;
                lp.galley(pos2(x_name, cy - g.size().y / 2.0), g, col);
                if e.link && matches!(tab.src, Source::Dir | Source::List(..)) && gw + 30.0 < name_w {
                    let c = pos2(x_name + gw + 11.0, cy);
                    let st = Stroke::new(1.2, soft);
                    lp.line_segment([c + vec2(-3.0, 3.0), c + vec2(3.0, -3.0)], st);
                    lp.line(vec![c + vec2(-1.2, -3.0), c + vec2(3.0, -3.0), c + vec2(3.0, 1.2)], st);
                }
            }
            let info = if e.sizable() { lk.ix.get(e.key) } else { None };
            if count_w > 0.0 && e.is_dir {
                let s = info.map_or("–".into(), |d| thousands(d.files as u64));
                lp.text(pos2(x_count + count_w - 10.0, cy), Align2::RIGHT_CENTER, s, small.clone(), ink(soft));
            }
            // Taille, avec sa barre proportionnelle.
            let known = if e.sizable() { info.map(|d| d.size) } else { Some(e.size) };
            let cell = Rect::from_min_max(pos2(x_size + 6.0, rr.top() + 6.0), pos2(x_size + size_w - 4.0, rr.bottom() - 6.0));
            if lk.bars && tab.max_size > 0 {
                let f = known.unwrap_or(0) as f64 / tab.max_size as f64;
                if f > 0.004 {
                    let w = (cell.width() * f as f32).max(3.0);
                    let c = alpha(if e.is_dir { th.accent } else { th.dim }, 0.2);
                    lp.rect_filled(Rect::from_min_max(pos2(cell.right() - w, cell.top()), cell.max), 4.0, c);
                }
            }
            let (s, c) = match known {
                Some(_) if e.unknown || (e.is_dir && e.link && tab.is_dir()) => ("–".into(), soft),
                Some(s) => {
                    let less = info.is_some_and(|d| d.denied > 0);
                    (format!("{}{}", if less { "≥ " } else { "" }, human(s)), if marked { picked } else if e.is_dir || solid { th.text } else { mix(th.dim, th.text, 0.5) })
                }
                None => match lk.ix.live(e.key) {
                    Some(v) => (format!("{}…", human(v)), th.cyan),
                    None => (if tab.remote { "–".into() } else { "…".into() }, soft),
                },
            };
            lp.text(pos2(x_size + size_w - 10.0, cy), Align2::RIGHT_CENTER, s, small.clone(), ink(c));
            if date_w > 0.0 {
                let t = if tab.sort == Sort::Btime { e.btime } else { e.mtime };
                figures(&lp, pos2(x_date + date_w - 10.0, cy), &date(t), &small, ink(soft));
            }
        }
        lp.set(icons_at, sheet.shape());
        if places.is_none() && tab.loaded && !tab.stale && tab.shown().next().is_none() {
            let s = if !tab.filter.is_empty() { tr!("Nothing matches the filter") } else if tab.entries.is_empty() { tr!("Empty folder") } else { tr!("Only hidden items (press .)") };
            lp.text(area.center_top() + vec2(0.0, 60.0), Align2::CENTER_CENTER, s, font.clone(), th.dim);
        }
        if lk.dragging && places.is_none() && hover.is_some_and(|q| area.contains(q)) && drop_on.is_none() {
            lp.rect_stroke(area.shrink(1.0), 0.0, Stroke::new(1.5, alpha(th.accent, 0.7)), StrokeKind::Inside);
        }

        // Renommage en ligne, à la place du nom.
        if let Some((orig, text, fresh)) = &mut self.rename {
            let tab = &self.tabs[self.active];
            let is_dir = tab.current().is_some_and(|e| e.is_dir);
            let ry = area.top() + tab.cur as f32 * rh - tab.top;
            let er = Rect::from_min_max(pos2(x_name - 6.0, ry + 1.0), pos2(x_count - 12.0, ry + rh - 1.0));
            let e = ui.put(er, egui::TextEdit::singleline(text).id(id.with("renommer")).margin(egui::Margin::symmetric(4, 2)).align(egui::Align2::LEFT_CENTER));
            if std::mem::take(fresh) {
                let stem = if is_dir { text.as_str() } else { crate::util::split_ext(text).0 };
                select_text(ui.ctx(), e.id, 0, stem.chars().count());
                e.request_focus();
            }
            if e.lost_focus() {
                let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                acts.push(Act::RenameDone((!esc).then(|| (orig.clone(), text.clone()))));
            }
        }

        // ------------------------------------------------------- statut
        let tab = &self.tabs[self.active];
        p.rect_filled(foot, 0.0, th.deep);
        p.hline(rect.x_range(), foot.top() + 0.5, Stroke::new(1.0, th.line));
        let cy = foot.center().y;
        if places.is_some() {
            let s = tab.place().map_or("", |p| if p.at.is_none() && p.actions().is_some_and(|a| a.3 == crate::cmd::Cmd::Enter) { tr!("Enter: mount or connect") } else { tr!("Enter: open") });
            p.text(pos2(foot.left() + 14.0, cy), Align2::LEFT_CENTER, s, small, th.dim);
            self.tools = lk.foot.then(|| tools_at(foot, foot.right() - 12.0, lk.tools));
            return;
        }
        let plus = if tab.partial { "+" } else { "" };
        let (dirs, n) = (tab.dirs, n - usize::from(tab.is_up(0)));
        // À droite, de droite à gauche : total, fichiers, dossiers, cochés.
        let mut x = foot.right() - 12.0;
        let g = p.layout_no_wrap(format!("{}{plus}", human(tab.total)), small.clone(), th.bright);
        let chip = Rect::from_min_max(pos2(x - g.size().x - 16.0, foot.top() + 5.0), pos2(x + 2.0, foot.bottom() - 4.0));
        p.rect_filled(chip, 5.0, mix(th.deep, th.text, 0.1));
        p.galley(pos2(chip.left() + 9.0, cy - g.size().y / 2.0), g, th.bright);
        x = chip.left() - 12.0;
        let mut count = |s: String, c: Color32, draw: &dyn Fn(egui::Pos2, Stroke)| {
            let g = p.layout_no_wrap(s, small.clone(), c);
            x -= g.size().x;
            p.galley(pos2(x, cy - g.size().y / 2.0), g, c);
            x -= 13.0;
            draw(pos2(x, cy), Stroke::new(1.2, c));
            x -= 18.0;
        };
        count(thousands((n - dirs) as u64), th.dim, &|c, st| {
            p.line(vec![c + vec2(1.0, -5.5), c + vec2(-4.5, -5.5), c + vec2(-4.5, 5.5), c + vec2(4.5, 5.5), c + vec2(4.5, -2.0), c + vec2(1.0, -5.5)], st);
        });
        count(thousands(dirs as u64), th.dim, &|c, st| {
            p.line(vec![c + vec2(-6.0, 5.0), c + vec2(-6.0, -4.5), c + vec2(-1.5, -4.5), c + vec2(0.0, -2.5), c + vec2(6.0, -2.5), c + vec2(6.0, 5.0), c + vec2(-6.0, 5.0)], st);
        });
        if !tab.marks.is_empty() {
            count(format!("{}  ·  {}{plus}", thousands(tab.marks.len() as u64), human(tab.marked_size)), th.yellow, &|c, _| crate::theme::check(&p, c, true, th.yellow));
        }
        // La petite barre d'outils, avant les compteurs.
        let w = lk.tools.min(x - foot.left() - 20.0);
        if w > 20.0 {
            self.tools = Some(tools_at(foot, x, w));
            x -= w + 12.0;
        }
        let limit = x;
        // À gauche : le filtre, sinon l'occupation du disque.
        let mut x = foot.left() + 14.0;
        if let Some(m) = &self.multi {
            let (bad, n) = (m.errors(), m.names.len());
            let (s, c) = if bad > 0 { (trn!(bad, "{bad} name to fix out of {n}", "{bad} names to fix out of {n}"), th.red) } else { (tr!("{n} cursors  ·  /1 or /001: counter  ·  Enter confirms, Esc cancels"), th.accent) };
            let g = elide(&p, &s, small, c, limit - x);
            p.galley(pos2(x, cy - g.size().y / 2.0), g, c);
        } else if !tab.filter.is_empty() {
            let c = pos2(x + 3.0, cy - 1.0);
            p.circle_stroke(c, 4.0, Stroke::new(1.3, th.accent));
            p.line_segment([c + vec2(3.0, 3.0), c + vec2(6.0, 6.0)], Stroke::new(1.3, th.accent));
            x += 16.0;
            let g = elide(&p, &tab.filter, small, th.accent, limit - x);
            p.galley(pos2(x, cy - g.size().y / 2.0), g, th.accent);
        } else if let Some((free, all)) = tab.space {
            let g = p.layout_no_wrap(tr!("{} free", human(free)), small, th.dim);
            if x + 82.0 + g.size().x < limit {
                let bar = Rect::from_min_size(pos2(x, cy - 2.5), vec2(70.0, 5.0));
                let used = 1.0 - free as f32 / all.max(1) as f32;
                p.rect_filled(bar, 2.5, mix(th.deep, th.text, 0.16));
                p.rect_filled(bar.with_max_x(bar.left() + (bar.width() * used).max(4.0)), 2.5, if used > 0.92 { th.red } else { th.accent });
                p.galley(pos2(x + 80.0, cy - g.size().y / 2.0), g, th.dim);
            }
        }
    }

    pub fn row_under(&self, pos: egui::Pos2, rh: f32) -> Option<usize> {
        let t = self.tab();
        let r = ((pos.y - self.list_rect.top() + t.top) / rh).floor();
        (self.list_rect.contains(pos) && r >= 0.0 && (r as usize) < t.view.len()).then_some(r as usize)
    }
}

/// Hauteur du pied d'un panneau.
pub const FOOT_H: f32 = 30.0;

/// La petite barre d'outils, dans le pied `foot`, jusqu'à `x`.
pub fn tools_at(foot: Rect, x: f32, w: f32) -> Rect {
    Rect::from_min_max(pos2((x - w).max(foot.left() + 12.0), foot.center().y - 12.0), pos2(x, foot.center().y + 12.0))
}

/// Sélectionne les caractères [a, b[ d'un champ, au premier affichage.
pub fn select_text(ctx: &egui::Context, id: egui::Id, a: usize, b: usize) {
    use egui::text::CCursor;
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    st.cursor.set_char_range(Some(egui::text_selection::CCursorRange::two(CCursor::new(a), CCursor::new(b))));
    st.store(ctx, id);
}

/// Contenu d'un menu, façon VS Code : icône, libellé, raccourci. Une seule
/// surbrillance, qui glisse d'une ligne à l'autre ; flèches et Entrée marchent.
pub fn menu_items(
    ui: &mut Ui,
    th: &Theme,
    items: &[Option<crate::cmd::Cmd>],
    enabled: &dyn Fn(crate::cmd::Cmd) -> bool,
    checked: &dyn Fn(crate::cmd::Cmd) -> Option<bool>,
) -> Option<crate::cmd::Cmd> {
    const ROW: f32 = 30.0;
    let font = egui::TextStyle::Body.resolve(ui.style());
    let small = FontId::proportional(font.size - 1.5);
    let left = 38.0;
    let mut w = 240.0f32;
    for c in items.iter().flatten() {
        let a = ui.painter().layout_no_wrap(c.label().into(), font.clone(), th.text).size().x;
        let b = ui.painter().layout_no_wrap(c.keys().into(), small.clone(), th.text).size().x;
        w = w.max(left + a + b + if b > 0.0 { 58.0 } else { 26.0 });
    }
    ui.spacing_mut().item_spacing.y = 0.0;

    let id = ui.scope_id().with("menu");
    let pass = ui.ctx().cumulative_pass_nr();
    let (seen, mut cur) = ui.data(|d| d.get_temp::<(u64, Option<usize>)>(id)).unwrap_or((0, None));
    let opened = seen + 2 < pass;
    if opened {
        cur = None;
        // egui mesure d'abord le menu sans le montrer : le dessiner aussitôt.
        ui.ctx().request_discard("menu ouvert");
    }
    let live = |i: usize| items.get(i).copied().flatten().is_some_and(enabled);
    let (down, up, go, moved) = ui.input(|i| {
        (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::Enter), i.pointer.delta() != egui::Vec2::ZERO)
    });
    let n = items.len();
    if down || up {
        let from = cur.unwrap_or(if down { n - 1 } else { 0 });
        cur = (1..=n).map(|k| if down { (from + k) % n } else { (from + n - k) % n }).find(|&i| live(i));
    }

    // La surbrillance passe sous le texte : sa place est réservée d'abord.
    let bar = ui.painter().add(egui::Shape::Noop);
    let mut spot = None;
    let mut out = None;
    let mut inside = false;
    for (i, c) in items.iter().enumerate() {
        let Some(c) = c else {
            let (r, _) = ui.allocate_exact_size(vec2(w, 11.0), Sense::hover());
            ui.painter().hline((r.left() + 8.0)..=(r.right() - 8.0), r.center().y, Stroke::new(1.0, mix(th.bg, th.text, 0.16)));
            continue;
        };
        let on = enabled(*c);
        let (r, re) = ui.allocate_exact_size(vec2(w, ROW), Sense::click());
        if re.contains_pointer() {
            inside = true;
            if moved || opened {
                cur = on.then_some(i);
            }
        }
        let hot = cur == Some(i);
        if hot {
            spot = Some(r);
        }
        let ink = |c: Color32| if on { c } else { alpha(c, 0.42) };
        let (main, soft) = if hot { (th.on_cur, mix(th.cur, th.on_cur, 0.82)) } else { (ink(th.text), ink(th.dim)) };
        let p = ui.painter();
        let cy = r.center().y;
        let tick = checked(*c) == Some(true);
        let at = pos2(r.left() + 20.0, cy);
        if tick {
            p.line(vec![at + vec2(-5.0, 0.3), at + vec2(-1.6, 3.7), at + vec2(5.0, -3.7)], Stroke::new(1.8, if hot { main } else { th.accent }));
        } else {
            crate::art::paint(p, at, 19.0, crate::art::of(*c), th, if hot { th.cur } else { th.bg }, if hot { th.on_cur } else { th.text }, if on { 1.0 } else { 0.4 });
        }
        p.text(pos2(r.left() + left, cy), Align2::LEFT_CENTER, c.label(), font.clone(), main);
        p.text(pos2(r.right() - 14.0, cy), Align2::RIGHT_CENTER, c.keys(), small.clone(), soft);
        if on && (re.clicked() || (hot && go)) {
            out = Some(*c);
            ui.close();
        }
    }
    if moved && !inside {
        cur = None;
    }
    if let Some(r) = spot {
        let y = ui.ctx().animate_value_with_time(id.with("y"), r.top(), if opened { 0.0 } else { 0.06 });
        ui.painter().set(bar, egui::Shape::rect_filled(Rect::from_min_size(pos2(r.left(), y), r.size()), 6.0, th.cur));
    }
    ui.data_mut(|d| d.insert_temp(id, (pass, cur)));
    out
}

/// Marque dans chaque panneau ce qui manque ou est plus récent que dans l'autre.
pub fn compare(a: &mut Tab, b: &mut Tab) -> (usize, usize) {
    fn one(x: &Tab, y: &Tab) -> FxHashSet<u32> {
        let m: HashMap<&str, &Entry> = y.entries.iter().map(|e| (e.name.as_str(), e)).collect();
        let vis = x.numbered().filter(|(_, e)| !e.is_dir);
        vis.filter(|(_, e)| m.get(e.name.as_str()).is_none_or(|o| !o.is_dir && (e.mtime > o.mtime + 1 || (e.mtime + 1 >= o.mtime && e.size != o.size))))
            .map(|(i, _)| i)
            .collect()
    }
    let (ma, mb) = (one(a, b), one(b, a));
    let n = (ma.len(), mb.len());
    (a.marks, b.marks) = (ma, mb);
    n
}


pub fn by_name(a: &PathBuf, b: &PathBuf) -> std::cmp::Ordering {
    natural(&a.to_string_lossy(), &b.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn onglet_actif_visible() {
        // Déjà visible : rien ne bouge. À droite, à gauche : juste assez.
        assert_eq!(reveal_tab(0.0, 200.0, 300.0, 350.0), 0.0);
        assert_eq!(reveal_tab(0.0, 500.0, 600.0, 350.0), 250.0);
        assert_eq!(reveal_tab(250.0, 100.0, 200.0, 350.0), 100.0);
    }
    #[test]
    fn groupe_toujours_entier() {
        assert_eq!(fit(&[80.0, 200.0], 300.0), [80.0, 200.0]);
        // Les longs cèdent d'abord, à égalité.
        assert_eq!(fit(&[200.0, 60.0, 150.0], 260.0), [100.0, 60.0, 100.0]);
        assert_eq!(fit(&[90.0; 4], 200.0), [50.0; 4]);
    }
    #[test]
    fn place_la_plus_proche() {
        let ws = [100.0, 60.0, 100.0];
        for (x, k) in [(-50.0, 0), (49.0, 0), (51.0, 1), (129.0, 1), (131.0, 2), (209.0, 2), (900.0, 3)] {
            assert_eq!(nearest_gap(&ws, x), k, "{x}");
        }
        assert_eq!(nearest_gap(&[], 40.0), 0);
    }

    #[test]
    fn viser_un_onglet() {
        // Un dossier et deux terminaux ; place de 100 ouverte au bout.
        let (ws, joins) = ([100.0; 3], [false, true, true]);
        let go = |at, x| aim(&ws, &joins, 100.0, at, x);
        assert_eq!((go(3, 350.0), go(3, 290.0), go(3, 250.0)), ((3, None), (3, None), (3, Some(2))));
        // Le bout opposé : la place passe de l'autre côté, sous la souris.
        assert_eq!((go(3, 210.0), go(2, 210.0)), ((2, None), (2, None)));
        assert_eq!((go(3, 150.0), go(3, 60.0), go(3, 40.0)), ((2, Some(1)), (1, None), (0, None)));
        // Vers la droite, depuis sa propre place.
        assert_eq!((go(1, 150.0), go(1, 210.0), go(1, 250.0), go(1, 280.0)), ((1, None), (1, None), (1, Some(1)), (2, None)));
        assert_eq!((go(0, 900.0), go(3, -50.0)), ((3, None), (0, None)));
        assert_eq!(aim(&[], &[], 100.0, 0, 500.0), (0, None));
        let far = |x| aim_from_afar(&ws, &joins, x);
        assert_eq!((far(-9.0), far(40.0), far(60.0), far(110.0)), ((0, None), (0, None), (1, None), (1, None)));
        assert_eq!((far(150.0), far(190.0), far(250.0), far(900.0)), ((2, Some(1)), (2, None), (3, Some(2)), (3, None)));
    }
    #[test]
    fn largeur_des_onglets() {
        let sum = |v: &[f32]| v.iter().sum::<f32>();
        let t = [80.0, 90.0, 170.0];
        // La place ne manque pas : tous pareils.
        assert_eq!(tab_widths(&t, 700.0), (vec![TAB_MAX; 3], false));
        let (w, _) = tab_widths(&[92.0; 4], 480.0);
        assert!(w.iter().all(|w| (w - 120.0).abs() < 0.1), "{w:?}");
        // Les courts cèdent leur place, le long garde son nom entier.
        let (w, over) = tab_widths(&t, 400.0);
        assert!(!over && w[2] == 170.0 && (sum(&w) - 400.0).abs() < 0.5, "{w:?}");
        // Plus serré : le long s'abrège, les courts restent à leur texte.
        let (w, over) = tab_widths(&t, 300.0);
        assert!(!over && w[..2] == [80.0, 90.0] && (sum(&w) - 300.0).abs() < 0.5, "{w:?}");
        // Seulement ensuite, on défile.
        assert_eq!(tab_widths(&t, 240.0), (vec![80.0, 90.0, TAB_MIN], true));
    }

    #[test]
    fn chiffres_de_meme_largeur() {
        // Le 1 est étroit dans Inter ; chaque chiffre occupe pourtant la même case.
        let w = |c: char| match c { '1' => 4.0, '0'..='9' => 7.0, _ => 3.0 };
        let at = |s: &str| {
            let (j, total) = figures_job(s, &FontId::proportional(12.0), Color32::WHITE, w);
            let mut x = 0.0;
            let v: Vec<f32> = j.sections.iter().zip(s.chars()).map(|(k, c)| { let m = x + k.leading_space + w(c) / 2.0; x += k.leading_space + w(c); m }).collect();
            (v, total)
        };
        assert_eq!(at("11/11/2111 11:11"), at("28/09/2026 00:45"));
    }

    fn names(v: &[&str]) -> Arc<Vec<Entry>> {
        let d = std::env::temp_dir().join(format!("ac-noms-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&d).unwrap();
        for n in v {
            std::fs::write(d.join(n), "").unwrap();
        }
        let rel: Vec<PathBuf> = v.iter().map(Into::into).collect();
        let r = crate::listing::read_list(&d, &rel);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(r.len(), v.len());
        Arc::new(r)
    }

    #[test]
    fn les_coches_suivent_les_noms() {
        let mut t = Tab::new("/tmp".into(), Sort::Name, false);
        let many: Vec<String> = (0..60).map(|i| format!("n{i:02}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        t.replace(names(&many));
        t.marks = [3, 10, 11, 50].into_iter().collect();
        let on = |t: &Tab| {
            let mut v: Vec<String> = t.marks.iter().map(|i| t.entries[*i as usize].name.clone()).collect();
            v.sort();
            v
        };
        // Un ajout en tête, n10 supprimé, n50 parti très loin.
        let mut b = vec!["aaa"];
        b.extend(many.iter().filter(|n| !["n10", "n50"].contains(n)));
        b.insert(1, "n50");
        t.replace(names(&b));
        assert_eq!(on(&t), ["n03", "n11", "n50"]);
        b.reverse();
        t.replace(names(&b));
        assert_eq!(on(&t), ["n03", "n11", "n50"]);
        t.replace(names(&["x", "y"]));
        assert!(t.marks.is_empty());
    }

    #[test]
    fn bout_de_liste() {
        let mut t = Tab::new("/tmp".into(), Sort::Name, false);
        t.replace(names(&["a", "b"]));
        t.view = vec![UP, 0, 1];
        let mut go = |d, round| {
            t.walk(d, round);
            t.cur
        };
        // Maintenue : on s'arrête en bas. Nouvel appui : en haut, et retour.
        assert_eq!([go(1, true), go(1, false), go(1, false), go(1, true), go(-1, false), go(-1, true)], [1, 2, 2, 0, 0, 2]);
        t.view.clear();
        t.walk(1, true);
        assert_eq!(t.cur, 0);
    }

    #[test]
    fn maj_fleches() {
        let mut t = Tab::new("/tmp".into(), Sort::Name, false);
        t.replace(names(&["a", "b", "c", "d", "e"]));
        t.view = vec![UP, 0, 1, 2, 3, 4];
        t.cur = 1;
        let go = |t: &mut Tab, d: isize| {
            t.sweep(t.cur as isize + d);
            let mut v: Vec<u32> = t.marks.iter().copied().collect();
            v.sort();
            v
        };
        assert_eq!(go(&mut t, 1), [0]);
        assert_eq!(go(&mut t, 1), [0, 1]);
        assert_eq!(go(&mut t, 1), [0, 1, 2]);
        // Demi-tour : ce qu'on repasse se décoche, puis on part vers le haut.
        assert_eq!(go(&mut t, -1), [0, 1]);
        assert_eq!(go(&mut t, -2), [] as [u32; 0]);
        // Jusqu'en bas : la dernière ligne vient avec, et repart avec.
        assert_eq!(go(&mut t, 9), [0, 1, 2, 3, 4]);
        assert_eq!(go(&mut t, 1), [0, 1, 2, 3, 4]);
        assert_eq!(go(&mut t, -1), [0, 1, 2]);
        // Un nouveau parcours sur des lignes cochées les décoche, comme Espace.
        t.cur = 1;
        assert_eq!(go(&mut t, 1), [1, 2]);
        assert_eq!(go(&mut t, 1), [2]);
        assert_eq!(go(&mut t, -1), [1, 2]);
        // Seul sur la dernière ligne : elle bascule à chaque appui.
        t.marks.clear();
        t.cur = 5;
        assert_eq!(go(&mut t, 1), [4]);
        assert_eq!(go(&mut t, 1), [] as [u32; 0]);
    }

    #[test]
    fn aller_a_un_nom() {
        let mut t = Tab::new("/tmp".into(), Sort::Name, false);
        t.replace(names(&["avant-ete", "Été.txt", "LOG.txt", "logique"]));
        t.view = vec![UP, 0, 1, 2, 3];
        let mut go = |s: &str, from, back| t.seek(s, from, back).then_some(t.cur);
        assert_eq!(go("ete", 0, false), Some(2)); // le début du nom l'emporte
        assert_eq!(go("nt-é", 0, false), Some(1));
        assert_eq!(go("log", 0, false), Some(3));
        assert_eq!(go("log", 4, false), Some(4));
        assert_eq!(go("log", 2, true), Some(4));
        assert_eq!(go("zzz", 0, false), None);
    }
}
