//! Boîtes de dialogue.

use crate::flair;
use crate::icons::Icon;
use crate::app::{job_ui, App, Msg};
use crate::find::{Query, Search, MAX_HITS};
use crate::index::path_key;
use crate::openers::Opener;
use crate::ops::{Answer, Edit, Job, Kind};
use crate::panel::{elide, name_of, select_text, Source};
use crate::rename::{self, Case, Item, Rule};
use crate::theme::{mix, Theme};
use crate::util::{date, expand_tilde, human, thousands, tilde};
use crate::viewer::Viewer;
use egui::{pos2, vec2, Align, Align2, Color32, Context, FontId, Key, Layout, Rect, RichText, Sense, Stroke, TextEdit, Ui};
use rustc_hash::FxHashSet;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::Sender;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PromptKind {
    Mkdir,
    Create,
    Mask(bool),
    Shell(bool),
    Zoxide,
    Bookmark,
    TabName,
    Seek,
    Filter,
}

pub struct Prompt {
    pub kind: PromptKind,
    pub title: String,
    pub hint: String,
    pub text: String,
    pub fresh: bool,
}

pub enum Mode {
    Copy,
    Move,
    Unpack { sub: bool },
    Extract { archive: PathBuf, members: Vec<String>, strip: usize, mv: bool },
    Into { archive: PathBuf, into: String, mv: bool },
}

pub struct Volume {
    pub dev: String,
    pub label: String,
    pub info: String,
    pub mount: Option<PathBuf>,
}

pub struct Props {
    path: PathBuf,
    meta: std::fs::Metadata,
    owner: String,
    mode: u32,
}

/// Formulaire de compression, le même pour toutes les façons de l'appeler.
pub struct Pack {
    base: PathBuf,
    names: Vec<std::ffi::OsString>,
    /// Sélection sans dossier : un .gz ou un .zst seul est possible.
    files: bool,
    /// Archive à créer ; « * » dans le nom : une par élément.
    text: String,
    level: u8,
    trash: bool,
    fresh: bool,
    /// Taille à compresser, si elle est connue.
    size: Option<u64>,
    /// Vérification du nom sur disque, refaite seulement quand il change.
    seen: Option<(String, Result<usize, String>)>,
}

/// Extension et ce qui la distingue.
const FORMATS: &[(&str, &str)] =
    &[("7z", "Le plus petit"), ("zip", "S'ouvre partout"), ("tar.zst", "Le plus rapide"), ("tar.gz", "Le classique"), ("tar.xz", "Très compact"), ("tar", "Sans compresser")];

/// Vitesse et compacité, à titre indicatif, par format puis par niveau.
fn feel(name: &str, level: usize) -> (f32, f32) {
    let (v, c) = match name.rsplit('.').next().unwrap_or("") {
        "7z" => ([1.0, 0.72, 0.42, 0.26, 0.14], [0.0, 0.62, 0.82, 0.92, 1.0]),
        "zip" => ([1.0, 0.74, 0.52, 0.34, 0.2], [0.0, 0.42, 0.52, 0.56, 0.6]),
        "zst" | "tzst" => ([0.0, 0.98, 0.92, 0.55, 0.2], [0.0, 0.5, 0.6, 0.72, 0.86]),
        "gz" | "tgz" => ([0.0, 0.72, 0.48, 0.32, 0.2], [0.0, 0.42, 0.52, 0.55, 0.57]),
        "tar" => ([1.0; 5], [0.0; 5]),
        _ => ([0.0, 0.5, 0.26, 0.17, 0.1], [0.0, 0.66, 0.82, 0.9, 0.95]),
    };
    (v[level], c[level])
}

impl Pack {
    fn split(&self) -> (&str, &str) {
        self.text.rfind('/').map_or(("", &self.text), |i| self.text.split_at(i + 1))
    }

    fn each(&self) -> bool {
        self.split().1.contains('*')
    }

    fn own(&self) -> String {
        match &self.names[..] {
            [one] => Path::new(one).file_name().unwrap_or(one).to_string_lossy().into_owned(),
            _ => name_of(&self.base),
        }
    }

    /// Nom sans l'extension d'archive : `photo.jpg` garde la sienne.
    fn bare(&self) -> &str {
        let n = self.split().1;
        if crate::archive::format(n).is_some() { crate::archive::stem(n) } else { n }
    }

    fn set_ext(&mut self, x: &str) {
        self.text = format!("{}{}.{x}", self.split().0, self.bare());
    }

    fn set_each(&mut self, on: bool) {
        let own = if on { "*".to_string() } else { self.own() };
        let x = self.split().1[self.bare().len()..].to_string();
        self.text = format!("{}{own}{x}", self.split().0);
    }

    /// Les archives à créer, et combien en remplaceraient une autre.
    fn plan(&self) -> Result<(Vec<(Vec<std::ffi::OsString>, PathBuf)>, usize), String> {
        let (dir, name) = self.split();
        let Some(f) = crate::archive::format(name) else { return Err("Extension inconnue : .7z .zip .tar.zst .tar.gz .tar.xz .tar…".into()) };
        let each = self.each();
        if matches!(f, crate::archive::Format::Solo(_)) && (!self.files || (self.names.len() > 1 && !each)) {
            return Err(format!("Un .{0} ne contient qu'un fichier : choisir .tar.{0}", name.rsplit('.').next().unwrap_or("")));
        }
        if self.bare().is_empty() {
            return Err("Il manque un nom".into());
        }
        let dir = crate::util::normalize(&self.base.join(expand_tilde(dir)));
        if !dir.is_dir() {
            return Err(format!("{} n'existe pas", tilde(&dir)));
        }
        let groups: Vec<Vec<_>> = if each { self.names.iter().map(|n| vec![n.clone()]).collect() } else { vec![self.names.clone()] };
        let mut seen: FxHashSet<PathBuf> = self.names.iter().map(|n| self.base.join(n)).collect();
        let mut clash = 0;
        let list = groups.into_iter().map(|g| {
            let own = Path::new(&g[0]).file_name().unwrap_or(&g[0]).to_string_lossy().into_owned();
            let out = dir.join(name.replace('*', &own));
            // Ni une source, ni deux fois la même.
            let mut o = out.clone();
            let (mut k, bare) = (1, crate::archive::stem(&name.replace('*', &own)).to_string());
            while !seen.insert(o.clone()) {
                o = dir.join(format!("{bare}_{k}{}", &out.to_string_lossy()[dir.join(&bare).to_string_lossy().len()..]));
                k += 1;
            }
            clash += usize::from(std::fs::symlink_metadata(&o).is_ok());
            (g, o)
        });
        Ok((list.collect(), clash))
    }
}

pub enum Dialog {
    Transfer { src: Vec<PathBuf>, dest: String, mode: Mode, fresh: bool },
    Delete { paths: Vec<PathBuf>, perm: bool, archive: Option<PathBuf> },
    EmptyTrash { root: PathBuf, count: usize, size: Option<u64> },
    Reinsert { archive: PathBuf, member: String, file: PathBuf },
    Prompt(Prompt),
    Pack(Box<Pack>),
    OpenWith { paths: Vec<PathBuf>, list: Vec<Opener>, cur: usize },
    Find,
    Multi(Box<Multi>),
    Props(Box<Props>),
    Errors { title: String, list: Vec<String>, denied: Vec<PathBuf>, sudo: bool },
    Volumes(Option<Vec<Volume>>, usize),
    Memory(Box<crate::ram_ui::Ram>),
    Help(String),
    Palette(Box<crate::palette::Palette>),
    Favs(crate::palette::Favs),
    About(egui::TextureHandle),
    Settings(Box<crate::prefs::Prefs>),
    Jobs,
    Quit,
    /// Fermer un terminal où un programme tourne : session, programme.
    CloseTerm(String, String),
}

/// Cadre commun. Rend `true` s'il faut fermer (Échap, clic au-dehors).
pub fn modal(ctx: &Context, th: &Theme, width: f32, title: &str, body: impl FnOnce(&mut Ui)) -> bool {
    let w = width.min(ctx.content_rect().width() - 80.0);
    egui::Modal::new(egui::Id::unique("dialogue").with(title))
        .backdrop_color(Color32::from_black_alpha(if th.dark { 110 } else { 60 }))
        .frame(egui::Frame::window(&ctx.global_style()).inner_margin(if title.starts_with('#') { 28 } else { 20 }))
        .show(ctx, |ui| {
            ui.set_width(w);
            // « #nom » : boîte qui dessine son propre en-tête.
            if !title.starts_with('#') {
                ui.label(RichText::new(title).heading().color(th.bright));
                ui.add_space(4.0);
            }
            // Fenêtre basse (écran partagé) : la boîte défile, ses boutons restent accessibles.
            let h = ctx.content_rect().height();
            if h < 640.0 && title.starts_with('#') {
                egui::ScrollArea::vertical().max_height(h - 90.0).show(ui, body);
            } else {
                body(ui);
            }
        })
        .should_close()
}

fn enter(ui: &Ui) -> bool {
    ui.input(|i| i.key_pressed(Key::Enter))
}

/// Boutons alignés à droite ; rend (valider, annuler).
fn buttons(ui: &mut Ui, th: &Theme, ok: &str, enabled: bool, danger: bool) -> (bool, bool) {
    let r = buttons_and(ui, th, ok, enabled, danger, None);
    (r.0, r.1)
}

/// Avec un troisième bouton, à gauche.
fn buttons_and(ui: &mut Ui, th: &Theme, ok: &str, enabled: bool, danger: bool, other: Option<&str>) -> (bool, bool, bool) {
    let mut r = (false, false, false);
    ui.add_space(8.0);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
        r.0 = flair::primary(ui, th, ok, if danger { th.red } else { th.accent }, enabled).clicked();
        r.1 = flair::quiet(ui, th, "Annuler").clicked();
        if let Some(t) = other {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| r.2 = flair::quiet(ui, th, t).clicked());
        }
    });
    r
}

/// Champ pleine largeur, focalisé et présélectionné au premier affichage.
fn field(ui: &mut Ui, id: &str, text: &mut String, hint: &str, fresh: &mut bool, sel: Option<(usize, usize)>) -> egui::Response {
    let id = egui::Id::unique(id);
    let r = ui.add(TextEdit::singleline(text).id(id).return_key(None).hint_text(hint.to_string()).desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)));
    if std::mem::take(fresh) {
        let (a, b) = sel.unwrap_or((0, text.chars().count()));
        select_text(ui.ctx(), id, a, b);
        r.request_focus();
    }
    r
}

fn preview(ui: &mut Ui, th: &Theme, v: &[PathBuf]) {
    for p in v.iter().take(6) {
        ui.add(egui::Label::new(RichText::new(name_of(p)).color(th.text)).truncate());
    }
    if v.len() > 6 {
        ui.label(RichText::new(format!("… et {} autres", v.len() - 6)).color(th.dim));
    }
}

fn plural(n: usize) -> String {
    if n > 1 { format!("{} éléments", thousands(n as u64)) } else { "1 élément".into() }
}

impl App {
    pub fn dialogs(&mut self) {
        let Some(mut d) = self.dialog.take() else { return };
        let ctx = self.ctx.clone();
        let th = self.th.clone();
        let keep = match &mut d {
            Dialog::Transfer { src, dest, mode, fresh } => self.transfer(&ctx, &th, src, dest, mode, fresh),
            Dialog::Delete { paths, perm, archive } => {
                let (mut ok, mut no) = (false, false);
                let title = match (&archive, *perm) {
                    (Some(a), _) => format!("Supprimer {} de {} ?", plural(paths.len()), name_of(a)),
                    (_, true) => format!("Supprimer définitivement {} ?", plural(paths.len())),
                    _ => format!("Mettre {} à la corbeille ?", plural(paths.len())),
                };
                let close = modal(&ctx, &th, 480.0, "#supprimer", |ui| {
                    let sub = if *perm { "Ils ne passeront pas par la corbeille" } else { "Ils pourront être restaurés" };
                    flair::hero(ui, &th, Icon::EmptyTrash, if *perm { th.red } else { th.accent }, &title, sub);
                    preview(ui, &th, paths);
                    let (a, b) = buttons(ui, &th, if *perm { "Supprimer" } else { "Corbeille" }, true, *perm);
                    (ok, no) = (a || enter(ui), b);
                });
                if ok {
                    let v = std::mem::take(paths);
                    self.start(match archive.take() {
                        Some(archive) => Kind::Modify { archive, edits: vec![Edit::Delete(v.iter().map(|p| p.to_string_lossy().into_owned()).collect())] },
                        None if *perm => Kind::Delete(v),
                        None => Kind::Trash(v),
                    });
                }
                !(ok || no || close)
            }
            Dialog::EmptyTrash { root, count, size } => {
                let (mut ok, mut no) = (false, false);
                let close = modal(&ctx, &th, 460.0, "#vider", |ui| {
                    flair::hero(ui, &th, Icon::EmptyTrash, th.red, "Vider la corbeille ?", "Sans retour possible");
                    let size = size.map_or(String::new(), |s| format!(" ({})", crate::util::human(s)));
                    let end = if *count > 1 { "seront supprimés" } else { "sera supprimé" };
                    ui.label(format!("{}{size} {end} définitivement.", plural(*count)));
                    let (a, b) = buttons(ui, &th, "Vider", true, true);
                    (ok, no) = (a || enter(ui), b);
                });
                if ok {
                    self.start(Kind::EmptyTrash(root.clone()));
                }
                !(ok || no || close)
            }
            Dialog::Reinsert { archive, member, file } => {
                let (mut ok, mut no) = (false, false);
                let close = modal(&ctx, &th, 460.0, "Mettre à jour l'archive ?", |ui| {
                    ui.label(format!("« {member} » a été modifié."));
                    ui.label(RichText::new(tilde(archive)).color(th.dim));
                    let (a, b) = buttons(ui, &th, "Mettre à jour", true, false);
                    (ok, no) = (a || enter(ui), b);
                });
                if ok {
                    self.start(Kind::Modify { archive: archive.clone(), edits: vec![Edit::Put { file: file.clone(), member: member.clone() }] });
                }
                !(ok || no || close)
            }
            Dialog::Prompt(p) if matches!(p.kind, PromptKind::Seek | PromptKind::Filter) => self.live_prompt(&ctx, p),
            Dialog::Prompt(p) => {
                let (mut ok, mut no) = (false, false);
                let n = p.text.chars().count();
                let sel = match p.kind {
                    PromptKind::Shell(_) => Some((n, n)),
                    PromptKind::Bookmark => Some((0, 0)),
                    _ => None,
                };
                let close = modal(&ctx, &th, if matches!(p.kind, PromptKind::Shell(_)) { 720.0 } else { 520.0 }, &p.title, |ui| {
                    field(ui, "saisie", &mut p.text, "", &mut p.fresh, sel);
                    if !p.hint.is_empty() {
                        ui.label(RichText::new(&p.hint).color(th.dim).small());
                    }
                    let (a, b) = buttons(ui, &th, "OK", !p.text.trim().is_empty() || p.kind == PromptKind::TabName, false);
                    (ok, no) = (a || enter(ui), b);
                });
                if ok {
                    self.submit(p.kind, p.text.clone());
                }
                !(ok || no || close)
            }
            Dialog::Pack(p) => self.pack_form(&ctx, &th, p),
            Dialog::OpenWith { paths, list, cur } => {
                let mut pick = None;
                let pn = &self.panels[self.focus];
                let row = self.cfg.hauteur_ligne;
                let under = pn.list_rect.left_top() + vec2(36.0, (pn.tab().cur + 1) as f32 * row - pn.tab().top + 2.0);
                // Un menu sous le fichier, et non une boîte au milieu de l'écran.
                let id = egui::Id::unique("ouvrir-avec");
                // Près du bas, il s'ouvre au-dessus : le fichier reste visible.
                let fits = under.y + list.len() as f32 * 34.0 + 16.0 < ctx.content_rect().bottom();
                let (pivot, at) = if fits { (Align2::LEFT_TOP, under) } else { (Align2::LEFT_BOTTOM, under - vec2(0.0, row + 4.0)) };
                let area = egui::Area::new(id).kind(egui::UiKind::Modal).sense(Sense::hover()).order(egui::Order::Foreground).pivot(pivot).fixed_pos(at).constrain(true);
                let re = egui::Modal::new(id).area(area).backdrop_color(Color32::TRANSPARENT).frame(egui::Frame::popup(&ctx.global_style()).inner_margin(6)).show(&ctx, |ui| {
                    ui.set_width(330.0);
                    arrows(ui, cur, list.len());
                    for (i, o) in list.iter().enumerate() {
                        let (key, text) = (char::from_digit(i as u32 + 1, 10), &o.desc);
                        if choice(ui, &th, i == *cur, &key.map_or(String::new(), |k| k.to_string()), text, "").clicked() || key.is_some_and(|k| typed(ui, k)) {
                            pick = Some(i);
                        }
                    }
                    if enter(ui) {
                        pick = Some(*cur);
                    }
                });
                let close = re.should_close();
                if let Some(o) = pick.and_then(|i| list.get(i)) {
                    self.run_opener(o, paths);
                }
                pick.is_none() && !close
            }
            Dialog::Find => self.find_ui(&ctx, &th),
            Dialog::Multi(m) => self.multi_ui(&ctx, &th, m),
            Dialog::Props(p) => {
                let mut apply = false;
                let mut no = false;
                let size = if p.meta.is_dir() { self.ix.get(path_key(&p.path)).map(|d| (d.size, Some((d.files, d.dirs, d.denied)))) } else { Some((p.meta.len(), None)) };
                let old = p.meta.permissions().mode() & 0o7777;
                let close = modal(&ctx, &th, 520.0, &name_of(&p.path), |ui| {
                    egui::Grid::new("props").num_columns(2).spacing(vec2(18.0, 7.0)).show(ui, |ui| {
                        let mut row = |k: &str, v: String| {
                            ui.label(RichText::new(k).color(th.dim));
                            ui.add(egui::Label::new(v).selectable(true).wrap());
                            ui.end_row();
                        };
                        row("Dossier", p.path.parent().map_or("/".into(), tilde));
                        if let Ok(l) = std::fs::read_link(&p.path) {
                            row("Lien vers", l.display().to_string());
                        }
                        if let Some((s, d)) = size {
                            row("Taille", format!("{}  ({} octets)", human(s), thousands(s)));
                            if let Some((f, n, x)) = d {
                                row("Contenu", format!("{} fichiers, {} dossiers{}", thousands(f as u64), thousands(n as u64), if x > 0 { format!(", {x} illisibles") } else { String::new() }));
                            }
                        }
                        if !p.meta.is_dir() {
                            row("Sur disque", human(p.meta.blocks() * 512));
                        }
                        row("Modifié", date(p.meta.mtime()));
                        row("Créé", p.meta.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or("–".into(), |d| date(d.as_secs() as i64)));
                        row("Propriétaire", p.owner.clone());
                        row("Droits", format!("{:04o}", p.mode));
                    });
                    ui.add_space(4.0);
                    egui::Grid::new("droits").spacing(vec2(18.0, 4.0)).show(ui, |ui| {
                        for (who, sh) in [("Propriétaire", 6), ("Groupe", 3), ("Autres", 0)] {
                            ui.label(RichText::new(who).color(th.dim));
                            for (what, b) in [("lecture", 4u32), ("écriture", 2), ("exécution", 1)] {
                                let bit = b << sh;
                                let mut on = p.mode & bit != 0;
                                if ui.checkbox(&mut on, what).changed() {
                                    p.mode ^= bit;
                                }
                            }
                            ui.end_row();
                        }
                    });
                    let (a, b) = buttons(ui, &th, "Appliquer", p.mode != old, false);
                    (apply, no) = (a, b || enter(ui));
                });
                if apply {
                    match std::fs::set_permissions(&p.path, std::fs::Permissions::from_mode(p.mode)) {
                        Ok(()) => self.say("Droits modifiés"),
                        Err(e) => self.warn(crate::ops::explain(&e)),
                    }
                }
                !(apply || no || close)
            }
            Dialog::Errors { title, list, denied, sudo } => {
                let mut done = false;
                let mut root = false;
                let close = modal(&ctx, &th, 620.0, title, |ui| {
                    ui.label(RichText::new(format!("{} erreur(s)", list.len())).color(th.red));
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for e in list.iter().take(500) {
                            ui.add(egui::Label::new(e).selectable(true).wrap());
                        }
                    });
                    ui.add_space(6.0);
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), Layout::right_to_left(Align::Center), |ui| {
                        done = ui.button("Fermer").clicked() || enter(ui);
                        if *sudo && !denied.is_empty() {
                            root = ui.button(format!("Supprimer définitivement en administrateur ({})…", denied.len())).clicked();
                        }
                    });
                });
                if root {
                    // La tâche demandera le mot de passe avant de commencer.
                    let v = std::mem::take(denied);
                    self.start(Kind::Delete(v));
                }
                !(done || root || close)
            }
            Dialog::Volumes(list, cur) => {
                let mut pick = None;
                let mut eject = None;
                let close = modal(&ctx, &th, 560.0, "Volumes", |ui| {
                    let Some(l) = list else {
                        ui.label(RichText::new("Lecture…").color(th.dim));
                        return;
                    };
                    arrows(ui, cur, l.len());
                    for (i, v) in l.iter().enumerate() {
                        let k = char::from_digit(i as u32 + 1, 10).map_or(String::new(), |c| c.to_string());
                        let r = match &v.mount {
                            Some(m) => tilde(m),
                            None => "monter".into(),
                        };
                        let re = choice(ui, &th, i == *cur, &k, &format!("{}   {}", v.label, v.info), &r);
                        if re.clicked() || k.chars().next().is_some_and(|k| typed(ui, k)) {
                            pick = Some(i);
                        }
                    }
                    if enter(ui) {
                        pick = Some(*cur);
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Entrée : ouvrir ou monter").color(th.dim).small());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let on = l.get(*cur).is_some_and(|v| v.dev.starts_with("/dev/") && v.mount.as_ref().is_some_and(|m| m.starts_with("/run/media") || m.starts_with("/media") || m.starts_with("/mnt")));
                            if ui.add_enabled(on, egui::Button::new("Éjecter").shortcut_text("d")).clicked() || (on && typed(ui, 'd')) {
                                eject = Some(*cur);
                            }
                        });
                    });
                });
                let vol = |i: usize| list.as_ref().and_then(|l| l.get(i));
                if let Some(v) = pick.and_then(vol) {
                    match &v.mount {
                        Some(m) => self.cd(m.clone()),
                        None => mount(v.dev.clone(), self.focus, self.tx.clone(), ctx.clone()),
                    }
                }
                if let Some(v) = eject.and_then(vol) {
                    if let Some(at) = v.mount.clone() {
                        self.eject(crate::special::Mount { dev: v.dev.clone(), at });
                    }
                }
                pick.is_none() && eject.is_none() && !close
            }
            Dialog::Memory(m) => self.ram_ui(&ctx, &th, m),
            Dialog::Help(q) => {
                let mut fresh = q.is_empty() && ctx.memory(|m| m.focused().is_none());
                let close = modal(&ctx, &th, 860.0, "Raccourcis clavier", |ui| {
                    field(ui, "aide", q, "Filtrer…", &mut fresh, None);
                    help(ui, &th, q);
                });
                !close
            }
            Dialog::Palette(p) => self.palette_ui(&ctx, &th, p),
            Dialog::Favs(f) => self.favs_ui(&ctx, &th, f),
            Dialog::About(logo) => {
                let n = self.ix.len();
                let mut ok = false;
                let close = modal(&ctx, &th, 400.0, "#apropos", |ui| {
                    ui.vertical_centered(|ui| {
                        ui.image((logo.id(), vec2(crate::app::LOGO, crate::app::LOGO)));
                        ui.add_space(10.0);
                        ui.label(RichText::new("Arch Commander").size(26.0).color(th.bright));
                        ui.label(RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).color(th.accent));
                        ui.add_space(10.0);
                        ui.label(RichText::new("Double panneau à la Total Commander, tailles récursives permanentes, touches de yazi, terminaux dans les onglets.").color(th.text));
                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("{} dossiers mesurés en cache", thousands(n as u64))).color(th.dim).small());
                        ui.add_space(14.0);
                        ok = flair::quiet(ui, &th, "Fermer").clicked() || enter(ui);
                    });
                });
                !(ok || close)
            }
            Dialog::Jobs => {
                let v = self.jobs.clone();
                !modal(&ctx, &th, 520.0, "Tâches en cours", |ui| {
                    if v.is_empty() {
                        ui.label(RichText::new("Aucune").color(th.dim));
                    }
                    for j in &v {
                        job_ui(ui, j, &th);
                    }
                })
            }
            Dialog::Settings(p) => self.prefs_ui(&ctx, &th, p),
            Dialog::CloseTerm(id, what) => {
                let (mut ok, mut no) = (false, false);
                let close = modal(&ctx, &th, 420.0, "Fermer ce terminal ?", |ui| {
                    ui.label(format!("« {what} » y tourne encore et sera arrêté."));
                    let (a, b) = buttons(ui, &th, "Fermer", true, true);
                    (ok, no) = (a || ui.input(|i| i.key_pressed(Key::Enter)), b);
                });
                if ok {
                    self.end_term(id);
                }
                !(ok || no || close)
            }
            Dialog::Quit => {
                let (mut ok, mut no) = (false, false);
                let close = modal(&ctx, &th, 420.0, "Des tâches sont en cours", |ui| {
                    ui.label("Les interrompre et quitter ? Aucun fichier ne restera à moitié écrit.");
                    let (a, b) = buttons(ui, &th, "Quitter", true, true);
                    (ok, no) = (a, b);
                });
                if ok {
                    self.quit_now();
                }
                !(ok || no || close)
            }
        };
        if keep && self.dialog.is_none() {
            self.dialog = Some(d);
        }
    }

    fn transfer(&mut self, ctx: &Context, th: &Theme, src: &mut Vec<PathBuf>, dest: &mut String, mode: &mut Mode, fresh: &mut bool) -> bool {
        let n = match mode {
            Mode::Extract { members, .. } => members.len(),
            _ => src.len(),
        };
        let one = match mode {
            Mode::Extract { members, .. } => members[0].rsplit('/').next().unwrap_or("").to_string(),
            _ => name_of(&src[0]),
        };
        let what = if n == 1 { format!("« {one} »") } else { plural(n) };
        let (verb, ok_l) = match mode {
            Mode::Copy => ("Copier", "Copier"),
            Mode::Move => ("Déplacer", "Déplacer"),
            Mode::Unpack { .. } => ("Extraire", "Extraire"),
            Mode::Extract { mv, .. } => if *mv { ("Sortir de l'archive", "Déplacer") } else { ("Extraire", "Extraire") },
            Mode::Into { mv, .. } => if *mv { ("Déplacer dans l'archive", "Déplacer") } else { ("Ajouter à l'archive", "Ajouter") },
        };
        // Ce qui serait remplacé dans l'archive visée.
        let clash = if let Mode::Into { archive, into, .. } = mode {
            let a = self.panels.iter().find_map(|p| if let Source::Archive(a) = &p.tab().src { (a.file == *archive).then_some(a) } else { None });
            a.map_or(0, |a| {
                src.iter()
                    .filter(|p| {
                        let n = name_of(p);
                        let m = if into.is_empty() { n } else { format!("{into}/{n}") };
                        a.exists(&m) && !(a.is_dir(&m) && p.is_dir())
                    })
                    .count()
            })
        } else {
            0
        };
        let (mut ok, mut no, mut keep) = (false, false, false);
        let copying = matches!(mode, Mode::Copy);
        let icon = match mode {
            Mode::Copy => Icon::CopyTo,
            Mode::Move => Icon::MoveTo,
            Mode::Unpack { .. } | Mode::Extract { .. } => Icon::Extract,
            Mode::Into { .. } => Icon::Compress,
        };
        let from = tilde(&self.tab().dir);
        // Avant le champ, pour qui Ctrl+Y veut dire « rétablir ».
        let yank = copying && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::Y));
        let close = modal(ctx, th, 640.0, "#transfert", |ui| {
            flair::hero(ui, th, icon, if icon == Icon::MoveTo { th.orange } else if icon == Icon::Extract { th.green } else { th.accent }, &format!("{verb} {what}"), &format!("Depuis {from}"));
            if let Mode::Into { .. } = mode {
                ui.label(RichText::new(dest.as_str()).color(th.text));
                if clash > 0 {
                    ui.label(RichText::new(format!("{} déjà dans l'archive : sera remplacé", plural(clash))).color(th.yellow));
                }
            } else {
                field(ui, "cible", dest, "dossier de destination", fresh, None);
            }
            match mode {
                Mode::Copy | Mode::Move if src.len() == 1 => {
                    ui.label(RichText::new("Un nom sans « / » final renomme au passage").color(th.dim).small());
                }
                Mode::Unpack { sub } => {
                    ui.checkbox(sub, "Un dossier distinct par archive");
                }
                _ => {}
            }
            let (a, b, c) = buttons_and(ui, th, ok_l, !dest.trim().is_empty(), clash > 0, copying.then_some("Juste copier en mémoire  ·  Ctrl+Y"));
            (ok, no, keep) = (a || enter(ui), b, c || yank);
        });
        if keep {
            self.keep(std::mem::take(src), false);
            return false;
        }
        if ok {
            let here = self.tab().dir.clone();
            let d = crate::util::normalize(&here.join(expand_tilde(dest.trim())));
            let into_dir = dest.trim().ends_with('/') || d.is_dir();
            let src = std::mem::take(src);
            match mode {
                Mode::Copy | Mode::Move => {
                    let mv = matches!(mode, Mode::Move);
                    let exact = src.len() == 1 && !into_dir;
                    let mk = if exact { d.parent().unwrap_or(Path::new("/")) } else { &d };
                    match std::fs::create_dir_all(mk) {
                        Ok(()) => self.start(Kind::Copy { src, dest: d, exact, mv, clobber: false }),
                        Err(e) => self.warn(format!("{} : {}", tilde(mk), crate::ops::explain(&e))),
                    }
                }
                Mode::Unpack { sub } => {
                    let to = |a: &PathBuf| if *sub && !crate::archive::is_solo(&name_of(a)) { d.join(crate::archive::stem(&name_of(a))) } else { d.clone() };
                    self.start(Kind::UnpackAll(src.into_iter().map(|a| { let d = to(&a); (a, Some(d)) }).collect()));
                }
                Mode::Extract { archive, members, strip, mv } => {
                    self.start(Kind::Unpack { archive: archive.clone(), members: std::mem::take(members), strip: *strip, dest: d, mv: *mv });
                }
                Mode::Into { archive, into, mv } => {
                    self.start(Kind::Modify { archive: archive.clone(), edits: vec![Edit::Add { src, into: into.clone(), mv: *mv }] });
                }
            }
        }
        !(ok || no || close)
    }

    pub fn pack_dialog(&mut self) {
        let t = self.tab();
        let v = t.targets();
        let mut p = Pack {
            base: t.dir.clone(),
            files: v.iter().all(|e| !e.is_dir),
            names: v.iter().map(|e| e.os_name().to_owned()).collect(),
            text: String::new(),
            level: self.st.level.min(4),
            trash: false,
            fresh: true,
            size: v.iter().map(|e| t.size_of(e, &self.ix)).sum(),
            seen: None,
        };
        if p.names.is_empty() {
            return;
        }
        let out = p.base.join(format!("{}.7z", p.own()));
        p.text = name_of(&if out.exists() { crate::ops::free_name(&out) } else { out });
        self.dialog = Some(Dialog::Pack(Box::new(p)));
    }

    fn pack_form(&mut self, ctx: &Context, th: &Theme, p: &mut Pack) -> bool {
        let (mut ok, mut no) = (false, false);
        let n = p.names.len();
        let what = if n == 1 { format!("« {} »", p.own()) } else { plural(n) };
        if p.seen.as_ref().is_none_or(|s| s.0 != p.text) {
            p.seen = Some((p.text.clone(), p.plan().map(|x| x.1)));
        }
        let plan = p.seen.as_ref().unwrap().1.clone();
        let sub = match p.size {
            Some(s) => format!("{} à compresser, dans {}", human(s), tilde(&p.base)),
            None => format!("Dans {}", tilde(&p.base)),
        };
        // Chaque format a sa couleur, qui teinte toute la boîte.
        let hues = [th.accent, th.yellow, th.green, th.cyan, th.magenta, th.orange];
        let close = modal(ctx, th, 720.0, "#compresser", |ui| {
            let format = |p: &Pack| crate::archive::format(&p.split().1.to_lowercase());
            let same = |f, x: &str| f == crate::archive::format(&format!("a.{x}"));
            // Alt + ← → : format. ↑ ↓ : niveau. Le champ garde ses touches.
            let (left, right, up, down) = ui.input_mut(|i| {
                let mut k = |m, k| i.consume_key(m, k);
                (k(egui::Modifiers::ALT, Key::ArrowLeft), k(egui::Modifiers::ALT, Key::ArrowRight), k(egui::Modifiers::NONE, Key::ArrowUp), k(egui::Modifiers::NONE, Key::ArrowDown))
            });
            if left || right {
                let i = FORMATS.iter().position(|x| format(p).is_some() && same(format(p), x.0)).unwrap_or(0);
                let l = FORMATS.len();
                p.set_ext(FORMATS[(i + if left { l - 1 } else { 1 }) % l].0);
            }
            let f = format(p);
            let hue = (0..FORMATS.len()).fold(None, |c: Option<Color32>, i| {
                let k = ctx.animate_bool_with_time(egui::Id::unique("teinte").with(i), f.is_some() && same(f, FORMATS[i].0), flair::FAST);
                if k > 0.0 { Some(c.map_or(hues[i], |c| crate::theme::mix(c, hues[i], k))) } else { c }
            });
            let hue = hue.unwrap_or(th.accent);
            flair::hero(ui, th, Icon::Compress, hue, &format!("Compresser {what}"), &sub);

            // Le nom sans son dossier ni son extension.
            let a = p.split().0.chars().count();
            let sel = Some((a, a + p.bare().chars().count()));
            // Espaces posés à la main : larges entre les groupes, serrés dedans.
            ui.spacing_mut().item_spacing.y = 0.0;
            let w = ui.available_width();
            let fresh = std::mem::take(&mut p.fresh).then_some(sel).flatten();
            flair::input(ui, th, w, "archive", Icon::Compress, "NOM DE L'ARCHIVE", &mut p.text, "nom de l'archive", fresh, hue);
            ui.add_space(flair::gap(ui));
            flair::section(ui, th, "FORMAT");

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = flair::NEAR;
                let w = (ui.available_width() - flair::NEAR * (FORMATS.len() - 1) as f32) / FORMATS.len() as f32;
                for (i, (x, tip)) in FORMATS.iter().enumerate() {
                    // « .tar.gz » n'est pas « .gz ».
                    let on = f.is_some() && same(f, x);
                    if flair::card(ui, th, vec2(w, 78.0), &format!(".{x}"), tip, hues[i], on).clicked() {
                        p.set_ext(x);
                    }
                }
            });
            ui.add_space(flair::gap(ui) + 2.0);
            flair::section(ui, th, "NIVEAU");

            let f = format(p);
            let seven = matches!(f, Some(crate::archive::Format::Seven(_)));
            let tar = f == Some(crate::archive::Format::Tar(""));
            let low = u8::from(!seven);
            if !tar && (up || down) {
                p.level = if up { (p.level + 1).min(4) } else { p.level.saturating_sub(1).max(low) };
            }
            flair::notches(ui, th, &mut p.level, &crate::archive::LEVELS, low, !tar, hue);
            ui.add_space(flair::NEAR + 2.0);
            let (v, c) = feel(&p.split().1.to_lowercase(), if tar { 0 } else { p.level.max(low) as usize });
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), egui::Sense::hover());
            let (l, r) = r.split_left_right_at_fraction(0.5);
            flair::gauge(ui, l.with_max_x(l.right() - 18.0), th, "Vitesse", v, hue);
            flair::gauge(ui, r.with_min_x(r.left() + 18.0), th, "Compacité", c, hue);
            ui.add_space(flair::gap(ui) + 2.0);

            if n > 1 {
                let mut each = p.each();
                flair::switch(ui, th, &mut each, "Une archive par élément", &format!("{n} archives au lieu d'une seule"), hue);
                if each != p.each() {
                    p.set_each(each);
                }
                ui.add_space(flair::NEAR);
            }
            flair::switch(ui, th, &mut p.trash, "Originaux à la corbeille", "Une fois l'archive terminée et vérifiée", hue);
            let (msg, color) = match &plan {
                Err(e) => (e.clone(), th.yellow),
                Ok(0) => ("Alt + ← → : format     ↑ ↓ : niveau".into(), th.dim),
                Ok(1) => ("Une archive de ce nom existe : elle sera remplacée".into(), th.yellow),
                Ok(n) => (format!("{n} archives existent déjà : elles seront remplacées"), th.yellow),
            };
            let danger = plan.as_ref().is_ok_and(|n| *n > 0);
            flair::rule(ui, th);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = flair::NEAR;
                ok = flair::primary(ui, th, if danger { "Remplacer" } else { "Compresser" }, if danger { th.red } else { hue }, plan.is_ok()).clicked() || (enter(ui) && plan.is_ok());
                no = flair::quiet(ui, th, "Annuler").clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(RichText::new(msg).color(color).small()).truncate()));
            });
        });
        if ok && let Ok((list, _)) = p.plan() {
            self.st.level = p.level;
            self.tab_mut().marks.clear();
            self.start(Kind::Pack { base: p.base.clone(), list, level: p.level, trash: p.trash });
        }
        !(ok || no || close)
    }

    /// Saisie sous le panneau, avec effet immédiat (/, f).
    fn live_prompt(&mut self, ctx: &Context, p: &mut Prompt) -> bool {
        let r = self.panels[self.focus].list_rect;
        self.panels[self.focus].cover = 46.0;
        let mut keep = true;
        egui::Area::new(egui::Id::unique("saisie-vive")).order(egui::Order::Foreground).fixed_pos(pos2(r.left() + 10.0, r.bottom() - 40.0)).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(5).show(ui, |ui| {
                ui.set_width((r.width() - 34.0).min(380.0));
                let hint = p.hint.clone();
                let e = field(ui, "vive", &mut p.text, &hint, &mut p.fresh, None);
                let (esc, down, up) = ui.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::ArrowDown), i.key_pressed(Key::ArrowUp)));
                if e.changed() {
                    self.live(p.kind, &p.text);
                }
                if (down || up) && !self.tab().view.is_empty() {
                    let (cur, n) = (self.tab().cur, self.tab().view.len());
                    if p.kind == PromptKind::Seek {
                        let from = if down { (cur + 1) % n } else { (cur + n - 1) % n };
                        self.tab_mut().seek(&p.text, from, up);
                    } else {
                        self.tab_mut().move_to(cur as isize + if down { 1 } else { -1 });
                    }
                }
                if e.lost_focus() || enter(ui) {
                    keep = false;
                    if esc && p.kind == PromptKind::Filter {
                        self.live(p.kind, "");
                    } else {
                        self.submit(p.kind, p.text.clone());
                    }
                }
            });
        });
        keep
    }
}

fn typed(ui: &Ui, c: char) -> bool {
    ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(t) if t.chars().eq([c]))))
}

fn arrows(ui: &Ui, cur: &mut usize, n: usize) {
    let (d, u) = ui.input(|i| (i.key_pressed(Key::ArrowDown), i.key_pressed(Key::ArrowUp)));
    if n > 0 {
        *cur = (*cur + if d { 1 } else { 0 } + if u { n - 1 } else { 0 }) % n;
    }
}

fn choice(ui: &mut Ui, th: &Theme, on: bool, key: &str, text: &str, right: &str) -> egui::Response {
    let f = egui::TextStyle::Body.resolve(ui.style());
    let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
    let p = ui.painter();
    if on || re.hovered() {
        p.rect_filled(r, 4.0, if on { th.sel } else { th.raised });
    }
    p.text(r.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, key, FontId::monospace(f.size), th.accent);
    let g = elide(p, right, f.clone(), th.dim, r.width() * 0.45);
    let w = g.size().x;
    p.galley(pos2(r.right() - w - 8.0, r.center().y - g.size().y / 2.0), g, th.dim);
    let g = elide(p, text, f, if on { th.bright } else { th.text }, r.width() - w - 50.0);
    p.galley(pos2(r.left() + 30.0, r.center().y - g.size().y / 2.0), g, th.text);
    re
}

/// Droits administrateur, demandés avant de commencer.
pub fn ask_root(ctx: &Context, th_job: &Arc<Job>, th: &Theme, secret: &mut String) {
    use crate::ops::RootAnswer;
    let j = th_job;
    let g = j.root.lock().unwrap();
    let Some(q) = g.as_ref() else { return };
    let (mut ok, mut skip, mut stop) = (false, false, false);
    let n = q.paths.len();
    let close = modal(ctx, th, 500.0, "#droits", |ui| {
        let sub = if n > 1 { format!("{} sont protégés contre la suppression", plural(n)) } else { "Un élément est protégé contre la suppression".into() };
        flair::hero(ui, th, Icon::Lock, th.yellow, "Droits administrateur nécessaires", &sub);
        for p in q.paths.iter().take(6) {
            ui.add(egui::Label::new(RichText::new(tilde(p)).color(th.text)).truncate());
        }
        if n > 6 {
            ui.label(RichText::new(format!("… et {} autres", n - 6)).color(th.dim));
        }
        if q.from_trash {
            ui.label(RichText::new("La corbeille ne peut pas les recevoir : ils seront supprimés définitivement.").color(th.yellow));
        }
        ui.add_space(4.0);
        let id = egui::Id::unique("mot de passe");
        let r = ui.add(TextEdit::singleline(secret).id(id).password(true).hint_text("Mot de passe").desired_width(f32::INFINITY).margin(vec2(10.0, 8.0)));
        if ui.memory(|m| m.focused().is_none()) {
            r.request_focus();
        }
        ui.label(RichText::new(q.refused.as_deref().unwrap_or("Rien n'a encore été touché. Il sert une fois, et n'est pas gardé.")).color(if q.refused.is_some() { th.red } else { th.dim }).small());
        ui.add_space(8.0);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
            ok = flair::primary(ui, th, "Supprimer", th.red, !secret.is_empty()).clicked() || (enter(ui) && !secret.is_empty());
            skip = flair::quiet(ui, th, if n > 1 { "Les laisser" } else { "Le laisser" }).clicked();
            stop = flair::quiet(ui, th, "Tout annuler").clicked();
        });
    });
    drop(g);
    if ok {
        j.reply_root(RootAnswer::Password(std::mem::take(secret)));
    } else if skip || close {
        j.reply_root(RootAnswer::Skip);
    } else if stop {
        j.stop();
    } else {
        return;
    }
    wipe(secret);
    ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(egui::Id::unique("mot de passe")));
    ctx.request_repaint();
}

pub fn wipe(s: &mut String) {
    let mut b = std::mem::take(s).into_bytes();
    b.fill(0);
    std::hint::black_box(&b);
}

pub fn conflict(ctx: &Context, j: &Arc<Job>, th: &Theme) {
    let g = j.question.lock().unwrap();
    let Some(q) = g.as_ref() else { return };
    let id = egui::Id::unique("tous");
    let mut all = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let mut a = None;
    let newer = q.src_meta.1 > q.dst_meta.1;
    let close = modal(ctx, th, 620.0, "Ce nom existe déjà", |ui| {
        egui::Grid::new("conflit").num_columns(3).spacing(vec2(18.0, 6.0)).show(ui, |ui| {
            for (who, p, m, hot) in [("Nouveau", &q.src, q.src_meta, newer), ("En place", &q.dst, q.dst_meta, q.dst_meta.1 > q.src_meta.1)] {
                ui.label(RichText::new(who).color(th.dim));
                ui.vertical(|ui| {
                    ui.set_width(300.0);
                    ui.add(egui::Label::new(RichText::new(name_of(p)).color(th.bright)).truncate());
                    ui.add(egui::Label::new(RichText::new(p.parent().map_or(String::new(), tilde)).color(th.dim).small()).truncate());
                });
                let c = if hot { th.green } else { th.text };
                ui.label(RichText::new(format!("{}\n{}{}", human(m.0), date(m.1), if hot { "  (plus récent)" } else { "" })).color(c));
                ui.end_row();
            }
        });
        ui.add_space(6.0);
        ui.checkbox(&mut all, "Appliquer aux conflits suivants");
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (l, k, v) in [
                ("Remplacer", 'r', Answer::Overwrite),
                ("Si plus récent", 'p', Answer::Older),
                ("Ignorer", 'i', Answer::Skip),
                ("Garder les deux", 'g', Answer::Rename),
                ("Tout arrêter", 'a', Answer::Cancel),
            ] {
                if ui.add(egui::Button::new(l).shortcut_text(k.to_string())).clicked() || typed(ui, k) {
                    a = Some(v);
                }
            }
        });
    });
    drop(g);
    ctx.data_mut(|d| d.insert_temp(id, all));
    // Échap ne fait jamais perdre de données : il ignore, sans rien écraser.
    if let Some(a) = a.or(close.then_some(Answer::Skip)) {
        ctx.data_mut(|d| d.insert_temp(id, false));
        j.reply(a, all);
        ctx.request_repaint();
    }
}

fn help(ui: &mut Ui, th: &Theme, q: &str) {
    let q = crate::util::folded(q);
    const MORE: &[(&str, &str)] = &[
        ("Changer de panneau", "Tab"),
        ("Cocher et descendre", "Espace · Inser"),
        ("Étendre la sélection", "Maj+↑ · Maj+↓"),
        ("Haut / bas", "k · j · G"),
        ("Occurrence suivante / précédente", "n · N"),
        ("Trier…", "o · ,"),
        ("Emplacements : y aller", "1 à 9"),
        ("Emplacements : mémoriser", "1 à 9 maintenu · Alt+1 à 9"),
        ("Oublier le presse-papiers", "Y · Échap"),
    ];
    let mut groups: Vec<(&str, Vec<(&str, &str)>)> = vec![("Clavier", MORE.to_vec())];
    for (n, v) in crate::cmd::MENUS {
        groups.push((n, v.iter().flatten().filter(|c| !c.keys().is_empty()).map(|c| (c.label(), c.keys())).collect()));
    }
    egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 220.0).max(120.0)).auto_shrink([false, true]).show(ui, |ui| {
        ui.columns(2, |cols| {
            for (i, (name, v)) in groups.into_iter().enumerate() {
                let v: Vec<_> = v.into_iter().filter(|(a, b)| q.is_empty() || crate::util::folded(a).contains(&q) || crate::util::folded(b).contains(&q)).collect();
                if v.is_empty() {
                    continue;
                }
                let ui = &mut cols[usize::from(i % 2 == 1)];
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.add_space(6.0);
                ui.label(RichText::new(name).color(th.accent).strong());
                for (l, k) in v {
                    ui.horizontal(|ui| {
                        ui.label(l.trim_end_matches('…'));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(12.0);
                            ui.label(RichText::new(k).color(th.dim));
                        });
                    });
                }
            }
        });
    });
}

// -------------------------------------------------------------- propriétés
pub fn props(app: &mut App, path: PathBuf) -> Option<Dialog> {
    let meta = match std::fs::metadata(&path).or_else(|_| std::fs::symlink_metadata(&path)) {
        Ok(m) => m,
        Err(e) => {
            app.warn(crate::ops::explain(&e));
            return None;
        }
    };
    if meta.is_dir() && app.ix.get(path_key(&path)).is_none() {
        app.ix.force([path.clone()]);
    }
    let name = |file: &str, id: u32| {
        let s = std::fs::read_to_string(file).unwrap_or_default();
        s.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f.get(2).and_then(|v| v.parse().ok()) == Some(id)).map_or(id.to_string(), |f| f[0].to_string())
    };
    Some(Dialog::Props(Box::new(Props {
        owner: format!("{} : {}", name("/etc/passwd", meta.uid()), name("/etc/group", meta.gid())),
        mode: meta.permissions().mode() & 0o7777,
        meta,
        path,
    })))
}

// ----------------------------------------------------------------- volumes
pub fn list_volumes(tx: Sender<Msg>, ctx: Context) {
    std::thread::spawn(move || {
        let mut v = vec![
            Volume { dev: String::new(), label: "Racine".into(), info: String::new(), mount: Some("/".into()) },
            Volume { dev: String::new(), label: "Dossier personnel".into(), info: String::new(), mount: Some(crate::util::home()) },
        ];
        let o = std::process::Command::new("lsblk").args(["-Ppo", "NAME,LABEL,SIZE,FSTYPE,MOUNTPOINT,TYPE"]).output();
        for l in o.iter().flat_map(|o| std::str::from_utf8(&o.stdout).unwrap_or("").lines()) {
            v.extend(parse_lsblk(l));
        }
        // Partages montés par gvfs (gio mount smb://…).
        let g = PathBuf::from(format!("/run/user/{}/gvfs", rustix::process::getuid().as_raw()));
        for e in std::fs::read_dir(g).into_iter().flatten().flatten() {
            v.push(Volume { dev: String::new(), label: e.file_name().to_string_lossy().replace("%20", " "), info: String::new(), mount: Some(e.path()) });
        }
        let _ = tx.send(Msg::Volumes(v));
        ctx.request_repaint();
    });
}

fn parse_lsblk(l: &str) -> Option<Volume> {
    let get = |k: &str| {
        let i = l.find(&format!("{k}=\""))? + k.len() + 2;
        Some(l[i..].split('"').next()?.replace("\\x20", " ")).filter(|s| !s.is_empty())
    };
    let fs = get("FSTYPE")?;
    if matches!(fs.as_str(), "swap" | "crypto_LUKS" | "LVM2_member") || get("MOUNTPOINT").is_some_and(|m| m == "/" || m == "[SWAP]") {
        return None;
    }
    let dev = get("NAME")?;
    Some(Volume {
        label: get("LABEL").unwrap_or_else(|| dev.trim_start_matches("/dev/").into()),
        info: format!("{} {}", get("SIZE").unwrap_or_default(), fs),
        mount: get("MOUNTPOINT").map(Into::into),
        dev,
    })
}

fn mount(dev: String, slot: usize, tx: Sender<Msg>, ctx: Context) {
    std::thread::spawn(move || {
        let o = std::process::Command::new("udisksctl").args(["mount", "-b", &dev]).output();
        let m = match o {
            Ok(o) if o.status.success() => {
                let s = String::from_utf8_lossy(&o.stdout).trim().trim_end_matches('.').to_string();
                match s.split_once(" at ") {
                    Some((_, p)) => Msg::Go(slot, p.into()),
                    _ => Msg::Toast(format!("{dev} est monté"), false),
                }
            }
            Ok(o) => Msg::Toast(String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("échec").into(), true),
            Err(_) => Msg::Toast("udisksctl est introuvable (paquet udisks2)".into(), true),
        };
        let _ = tx.send(m);
        ctx.request_repaint();
    });
}

// --------------------------------------------------------------- recherche
#[derive(Default)]
pub struct FindUi {
    q: Query,
    run: Option<Arc<Search>>,
    asked: Option<String>,
    cur: usize,
    top: f32,
    fresh: bool,
    in_text: bool,
    err: String,
}

impl FindUi {
    pub fn open(&mut self, dir: String, text: bool) {
        self.q.root = dir;
        self.fresh = true;
        self.in_text = text;
        if text {
            self.q.name.clear();
        } else {
            self.q.text.clear();
        }
    }
    fn sig(&self) -> String {
        let q = &self.q;
        format!("{}\0{}\0{}\0{}{}{}{}{}", q.root, q.name, q.text, q.case, q.regex, q.word, q.hidden, q.gitignore)
    }
}

impl App {
    fn find_ui(&mut self, ctx: &Context, th: &Theme) -> bool {
        let mut keep = true;
        let scr = ctx.content_rect();
        let (mut go, mut view, mut edit, mut feed, mut start) = (None, None, None, false, false);
        let f = &mut self.find;
        let close = modal(ctx, th, (scr.width() * 0.86).min(1080.0), "#rechercher", |ui| {
            // Par nom ou dans le texte : la couleur de la boîte le dit.
            let k = ctx.animate_bool_with_time(egui::Id::unique("cherche-texte"), !f.q.text.is_empty(), flair::FAST);
            let hue = crate::theme::mix(th.accent, th.magenta, k);
            let running = f.run.as_ref().is_some_and(|r| !r.done.load(Relaxed));
            let sub = match &f.run {
                _ if !f.err.is_empty() => f.err.clone(),
                None => "Un morceau de nom, un motif, ou un texte à trouver dans les fichiers".into(),
                Some(r) => {
                    let n = r.hits.lock().unwrap().len();
                    let more = if n >= MAX_HITS { "+" } else { "" };
                    format!("{}{more} trouvé{} sur {} parcourus{}", thousands(n as u64), if n > 1 { "s" } else { "" }, thousands(r.scanned.load(Relaxed)), if running { "…" } else { "" })
                }
            };
            flair::hero(ui, th, Icon::Search, if f.err.is_empty() { hue } else { th.red }, "Rechercher", &sub);
            let fresh = std::mem::take(&mut f.fresh);
            let all = |s: &str, on: bool| (fresh && on).then_some((0, s.chars().count()));
            let (a, b) = (all(&f.q.name, !f.in_text), all(&f.q.text, f.in_text));
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = flair::NEAR;
                let w = (ui.available_width() - flair::NEAR) / 2.0;
                flair::input(ui, th, w, "f-nom", Icon::Search, "NOM", &mut f.q.name, "facture, ou *.rs;*.toml|cible*", a, th.accent);
                flair::input(ui, th, w, "f-texte", Icon::Lines, "CONTENU", &mut f.q.text, "texte dans les fichiers", b, th.magenta);
            });
            ui.add_space(flair::NEAR);
            let w = ui.available_width();
            flair::input(ui, th, w, "f-dossier", Icon::Place, "DANS", &mut f.q.root, "", None, th.accent);
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                let q = &mut f.q;
                flair::chip(ui, th, &mut q.hidden, "Cachés", true, hue);
                flair::chip(ui, th, &mut q.gitignore, "Respecter .gitignore", true, hue);
                let t = !q.text.is_empty();
                flair::chip(ui, th, &mut q.case, "Casse", t, hue);
                flair::chip(ui, th, &mut q.word, "Mot entier", t, hue);
                flair::chip(ui, th, &mut q.regex, "Expression régulière", t, hue);
            });
            ui.add_space(20.0);
            let sig = f.sig();
            let stale = f.asked.as_ref() != Some(&sig);

            // ------------------------------------------------ résultats
            let h = (scr.height() - 440.0).max(140.0);
            let (area, re) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
            let p = ui.painter_at(area);
            p.rect(area, 11.0, th.deep, Stroke::new(1.0, crate::theme::mix(th.bg, th.text, 0.1)), egui::StrokeKind::Inside);
            let rh = 28.0;
            let hits = f.run.as_ref().map(|r| r.hits.lock().unwrap());
            let n = hits.as_ref().map_or(0, |h| h.len());
            let rows = (area.height() / rh) as usize;
            ui.input(|i| {
                let page = rows.max(2) - 1;
                for (k, d) in [(Key::ArrowDown, 1isize), (Key::ArrowUp, -1), (Key::PageDown, page as isize), (Key::PageUp, -(page as isize))] {
                    if i.key_pressed(k) {
                        f.cur = (f.cur as isize + d).clamp(0, n.saturating_sub(1) as isize) as usize;
                        f.top = f.top.max((f.cur + 1) as f32 * rh - area.height()).min(f.cur as f32 * rh);
                    }
                }
            });
            if re.contains_pointer() {
                f.top -= crate::wheel::take(ui.ctx()).y;
            }
            f.cur = f.cur.min(n.saturating_sub(1));
            f.top = f.top.clamp(0.0, (n as f32 * rh - area.height()).max(0.0));
            let root = expand_tilde(f.q.root.trim());
            let font = egui::TextStyle::Body.resolve(ui.style());
            let small = FontId::proportional(font.size - 1.5);
            let hover = re.hover_pos();
            if n == 0 {
                let c = area.center();
                flair::symbol(&p, c - vec2(0.0, 24.0), Icon::Search, 52.0, crate::theme::mix(th.deep, hue, 0.38));
                let s = if running { "Recherche…" } else if f.run.is_some() && !stale { "Rien trouvé" } else { "Entrée pour lancer" };
                p.text(c + vec2(0.0, 24.0), egui::Align2::CENTER_CENTER, s, FontId::proportional(14.0), th.dim);
            }
            // Ce qui a répondu à la demande ressort dans les noms et les lignes.
            let named = crate::fuzzy::Query::new(if f.q.name.contains(['*', '?', ';', '|']) { "" } else { &f.q.name });
            let word = if f.q.regex { String::new() } else { f.q.text.to_lowercase() };
            let marked = |s: &str, spans: Vec<std::ops::Range<usize>>, font: FontId, c: Color32, hot: Color32, w: f32| {
                let mut j = egui::text::LayoutJob::default();
                let mut at = 0;
                for h in spans {
                    j.append(&s[at..h.start], 0.0, egui::TextFormat::simple(font.clone(), c));
                    j.append(&s[h.clone()], 0.0, egui::TextFormat { background: crate::theme::alpha(hot, 0.42), ..egui::TextFormat::simple(font.clone(), th.bright) });
                    at = h.end;
                }
                j.append(&s[at..], 0.0, egui::TextFormat::simple(font, c));
                j.wrap = egui::text::TextWrapping { max_width: w.max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                p.layout_job(j)
            };
            if let Some(hits) = &hits {
                let first = (f.top / rh) as usize;
                for (i, h) in hits.iter().enumerate().skip(first).take(rows + 2) {
                    let r = Rect::from_min_size(pos2(area.left(), area.top() + i as f32 * rh - f.top), vec2(area.width(), rh));
                    if i == f.cur {
                        p.rect(r.shrink2(vec2(5.0, 1.0)), 7.0, crate::theme::alpha(hue, 0.22), Stroke::new(1.0, hue), egui::StrokeKind::Inside);
                    } else if hover.is_some_and(|q| r.contains(q)) {
                        p.rect_filled(r.shrink2(vec2(5.0, 1.0)), 7.0, crate::theme::alpha(th.text, 0.06));
                    }
                    let cy = r.center().y;
                    let name = name_of(&h.path);
                    crate::theme::icon(&p, pos2(r.left() + 23.0, cy), crate::theme::kind_of(&name, h.is_dir, false), &name, th, 1.0);
                    let g = marked(&name, named.spans(&name), font.clone(), th.bright, th.accent, area.width() * 0.34 - 40.0);
                    p.galley(pos2(r.left() + 39.0, cy - g.size().y / 2.0), g, th.text);
                    let x = r.left() + area.width() * 0.36 + 10.0;
                    let dir = h.path.parent().map_or(String::new(), |d| d.strip_prefix(&root).map_or_else(|_| tilde(d), |r| r.display().to_string()));
                    let mut s = dir;
                    let mut c = th.dim;
                    if let Some((n, l)) = &h.line {
                        s = format!("{n}: {l}");
                        c = th.text;
                    }
                    let meta = format!("{}   {}", if h.is_dir { String::new() } else { human(h.size) }, date(h.mtime));
                    let mw = crate::panel::figures(&p, pos2(r.right() - 16.0, cy), &meta, &small, th.dim);
                    // Repérage sans tenir compte de la casse, quand les octets se correspondent.
                    let low = if h.line.is_some() && !word.is_empty() { s.to_lowercase() } else { String::new() };
                    let from = s.find(": ").map_or(0, |i| i + 2);
                    let spans = if low.len() == s.len() && s.is_char_boundary(from) {
                        low[from..].match_indices(&word).map(|(i, w)| from + i..from + i + w.len()).filter(|r| s.is_char_boundary(r.start) && s.is_char_boundary(r.end)).collect()
                    } else {
                        vec![]
                    };
                    let g = marked(&s, spans, if h.line.is_some() { FontId::monospace(font.size - 1.5) } else { small.clone() }, c, th.magenta, r.right() - mw - 30.0 - x);
                    p.galley(pos2(x, cy - g.size().y / 2.0), g, c);
                }
            }
            if let Some(q) = re.interact_pointer_pos().filter(|_| re.clicked() || re.double_clicked()) {
                let i = ((q.y - area.top() + f.top) / rh) as usize;
                if i < n {
                    f.cur = i;
                    if re.double_clicked() {
                        go = hits.as_ref().and_then(|h| h.get(i)).map(|h| h.path.clone());
                    }
                }
            }
            let sel = hits.as_ref().and_then(|h| h.get(f.cur)).map(|h| h.path.clone());
            drop(hits);
            if running {
                flair::sweep(ui, Rect::from_min_size(area.min + vec2(10.0, 0.0), vec2(area.width() - 20.0, 2.0)), hue, th);
                // Les cœurs sont à la recherche : trente images par seconde suffisent.
                ctx.request_repaint_after(std::time::Duration::from_millis(33));
            }

            // --------------------------------------------------- pied
            ui.add_space(20.0);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = flair::NEAR;
                start = flair::primary(ui, th, if running && !stale { "Arrêter" } else { "Chercher" }, if running && !stale { th.red } else { hue }, true).clicked();
                ui.add_enabled_ui(n > 0, |ui| {
                    feed = flair::quiet(ui, th, "Vers le panneau").on_hover_text("Travailler sur les résultats comme sur un dossier").clicked();
                    let sel = sel.as_ref();
                    if flair::quiet(ui, th, "Éditer  F4").clicked() {
                        edit = sel.cloned();
                    }
                    if flair::quiet(ui, th, "Voir  F3").clicked() {
                        view = sel.cloned();
                    }
                    if flair::quiet(ui, th, "Y aller  Entrée").clicked() {
                        go = sel.cloned();
                    }
                });
            });
            if ui.input(|i| i.key_pressed(Key::F4)) {
                edit = sel.clone();
            }
            if ui.input(|i| i.key_pressed(Key::F3)) {
                view = sel.clone();
            }
            if enter(ui) {
                if stale { start = true } else { go = sel };
            }
            if start {
                if running && !stale {
                    if let Some(r) = &f.run {
                        r.cancel.store(true, Relaxed);
                    }
                } else {
                    if let Some(r) = f.run.take() {
                        r.cancel.store(true, Relaxed);
                    }
                    (f.cur, f.top) = (0, 0.0);
                    f.err.clear();
                    let c = ctx.clone();
                    match Search::start(&f.q, move || c.request_repaint()) {
                        Ok(s) => f.run = Some(s),
                        Err(e) => f.err = e,
                    }
                    f.asked = Some(sig);
                }
            }
        });
        if let Some(p) = view.filter(|p| p.is_file()) {
            // Expression régulière : la visionneuse cherche du texte brut.
            let t = if self.find.q.regex { String::new() } else { self.find.q.text.clone() };
            self.viewer = Some(Viewer::open(&p, &t, ctx));
        }
        if let Some(p) = edit {
            let o = Opener { run: self.editor(false), desc: String::new(), block: false };
            self.run_opener(&o, &[p]);
        }
        let stop = |a: &App| {
            if let Some(r) = &a.find.run {
                r.cancel.store(true, Relaxed);
            }
        };
        if feed {
            stop(self);
            let root = crate::util::normalize(&expand_tilde(self.find.q.root.trim()));
            let mut rel: Vec<PathBuf> = self.find.run.as_ref().map_or(vec![], |r| {
                r.hits.lock().unwrap().iter().filter_map(|h| h.path.strip_prefix(expand_tilde(self.find.q.root.trim())).ok().map(Into::into)).collect()
            });
            rel.sort_by(crate::panel::by_name);
            let t = format!("Résultats ({})", rel.len());
            let s = self.focus;
            self.go(s, root, None);
            self.panels[s].tab_mut().src = Source::List(t, rel);
            self.panels[s].tab_mut().loaded = false;
            self.reload(s);
            keep = false;
        }
        if let Some(p) = go {
            stop(self);
            self.reveal(&p);
            keep = false;
        }
        if close {
            stop(self);
        }
        keep && !close
    }
}

// ----------------------------------------------------- renommage multiple
#[derive(PartialEq, Clone, Copy)]
enum Tool {
    None,
    Ruler,
    Counter,
}

pub struct Multi {
    items: Vec<Item>,
    rule: Rule,
    rows: Result<Vec<rename::Row>, String>,
    present: FxHashSet<PathBuf>,
    archive: Option<PathBuf>,
    fresh: bool,
    caret: usize,
    tool: Tool,
    sample: usize,
    pick: Option<(usize, usize)>,
    cnt: [String; 3],
    dims: bool,
}

pub fn multi(app: &mut App) -> Dialog {
    let t = app.tab();
    let (items, present, archive) = if let Source::Archive(a) = &t.src {
        let it: Vec<Item> = t.targets().iter().map(|e| Item::new(a.full(&e.name).into(), e.mtime, e.is_dir)).collect();
        (it, a.names().into_iter().map(PathBuf::from).collect(), Some(a.file.clone()))
    } else {
        let it: Vec<Item> = t.targets().iter().map(|e| Item::new(t.path_of(e), e.mtime, e.is_dir)).collect();
        let p = rename::present_in(&it);
        (it, p, None)
    };
    let mut m = Multi {
        rows: Ok(vec![]),
        items,
        present,
        archive,
        rule: Rule::default(),
        fresh: true,
        caret: 3,
        tool: Tool::None,
        sample: 0,
        pick: None,
        cnt: ["1".into(), "1".into(), String::new()],
        dims: false,
    };
    m.recompute();
    Dialog::Multi(Box::new(m))
}

impl Multi {
    fn recompute(&mut self) {
        // Dimensions : lues (en-têtes seuls) la première fois qu'on les demande.
        if !self.dims && self.archive.is_none() && (self.rule.expr.contains("[W]") || self.rule.expr.contains("[H]")) {
            use rayon::prelude::*;
            self.dims = true;
            self.items.par_iter_mut().for_each(|i| {
                i.dim = image::ImageReader::open(&i.path).ok().and_then(|r| r.with_guessed_format().ok()).and_then(|r| r.into_dimensions().ok());
            });
        }
        self.rows = rename::compute(&self.items, &self.rule, &self.present);
    }

    fn insert(&mut self, t: &str) {
        let at = self.rule.expr.char_indices().nth(self.caret).map_or(self.rule.expr.len(), |x| x.0);
        self.rule.expr.insert_str(at, t);
        self.caret += t.chars().count();
        self.recompute();
    }
}

const TOKENS: &[(&str, &str, &str)] = &[
    ("N", "[N]", "le nom, sans l'extension"),
    ("Nx:y", "", "une partie du nom, à choisir sur la règle"),
    ("E", "[E]", "l'extension"),
    ("e", "[e]", "l'extension en minuscules"),
    ("C", "", "un compteur"),
    ("P", "[P]", "le nom du dossier parent"),
    ("Y", "[Y]", "l'année (date du fichier)"),
    ("M", "[M]", "le mois"),
    ("D", "[D]", "le jour"),
    ("h", "[h]", "l'heure"),
    ("m", "[m]", "les minutes"),
    ("s", "[s]", "les secondes"),
    ("W", "[W]", "la largeur de l'image"),
    ("H", "[H]", "la hauteur de l'image"),
];

impl App {
    fn multi_ui(&mut self, ctx: &Context, th: &Theme, m: &mut Multi) -> bool {
        let (mut apply, mut cancel) = (false, false);
        let mut hint = String::new();
        let size = self.cfg.taille_police;
        // Échap ferme d'abord l'outil ouvert.
        let tool_open = m.tool != Tool::None;
        let close = modal(ctx, th, (ctx.content_rect().width() * 0.86).min(980.0), &format!("Renommage multiple — {}", plural(m.items.len())), |ui| {
            let id = egui::Id::unique("mr-expr");
            let was = m.rule.expr.clone();
            let out = TextEdit::singleline(&mut m.rule.expr).id(id).font(FontId::monospace(size + 1.0)).desired_width(f32::INFINITY).margin(vec2(10.0, 8.0)).show(ui);
            if std::mem::take(&mut m.fresh) {
                select_text(ctx, id, 0, 3); // [N] seul : taper remplace le nom
                ctx.memory_mut(|x| x.request_focus(id));
            }
            if let Some(c) = out.cursor_range {
                m.caret = c.primary.index.into();
            }
            let mut dirty = was != m.rule.expr;
            let mut add: Option<String> = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (l, tok, h) in TOKENS {
                    let tool = match *l { "Nx:y" => Tool::Ruler, "C" => Tool::Counter, _ => Tool::None };
                    let b = ui.add(egui::Button::new(RichText::new(*l).monospace()).selected(tool != Tool::None && m.tool == tool));
                    if b.hovered() {
                        hint = format!("[{l}] : {h}");
                    }
                    if b.clicked() {
                        if tool == Tool::None {
                            add = Some(tok.to_string());
                        } else {
                            m.tool = if m.tool == tool { Tool::None } else { tool };
                        }
                    }
                }
            });
            match m.tool {
                Tool::Ruler => add = add.or(ruler(ui, th, m, size)),
                Tool::Counter => {
                    ui.horizontal(|ui| {
                        for (i, (l, w)) in [("Début", 60.0), ("Pas", 45.0), ("Chiffres", 45.0)].into_iter().enumerate() {
                            ui.label(RichText::new(l).color(th.dim));
                            let alpha = !m.cnt[0].is_empty() && m.cnt[0].bytes().all(|b| b.is_ascii_alphabetic());
                            ui.add_enabled(i != 2 || !alpha, TextEdit::singleline(&mut m.cnt[i]).id(egui::Id::unique("compteur").with(i)).desired_width(w).hint_text(if i == 2 { "auto" } else { "1" }));
                        }
                        let or = |s: &str| if s.is_empty() { "1".to_string() } else { s.to_string() };
                        let mut spec = format!(":{}:{}", or(&m.cnt[0]), or(&m.cnt[1]));
                        if !m.cnt[2].is_empty() {
                            spec += &format!(":{}", m.cnt[2]);
                        }
                        let n = m.items.len();
                        let at = |i| rename::counter(&spec, i, n);
                        let ok = at(0).is_some() && at(n - 1).is_some();
                        let mut s: Vec<String> = (0..n.min(6)).filter_map(at).collect();
                        if n > 6 {
                            s.push("…".into());
                            s.extend(at(n - 1));
                        }
                        if ui.add_enabled(ok, egui::Button::new(format!("Insérer [C{spec}]"))).clicked() {
                            add = Some(format!("[C{spec}]"));
                            m.tool = Tool::None;
                        }
                        ui.label(RichText::new(if ok { s.join("   ") } else { "série impossible".into() }).monospace().color(if ok { th.text } else { th.red }));
                    });
                }
                Tool::None => {}
            }
            if let Some(t) = add {
                m.insert(&t);
                select_text(ctx, id, m.caret, m.caret);
                ctx.memory_mut(|x| x.request_focus(id));
            }
            ui.horizontal(|ui| {
                for (l, c) in [("MAJUSCULES", Case::Upper), ("minuscules", Case::Lower), ("Première Lettre", Case::Title)] {
                    let mut on = m.rule.case == c;
                    if ui.checkbox(&mut on, l).changed() {
                        m.rule.case = if on { c } else { Case::Keep };
                        dirty = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 330.0) / 2.0;
                ui.label(RichText::new("Chercher").color(th.dim));
                dirty |= ui.add(TextEdit::singleline(&mut m.rule.find).id(egui::Id::unique("multi-chercher")).desired_width(w)).changed();
                ui.label(RichText::new("Remplacer par").color(th.dim));
                dirty |= ui.add(TextEdit::singleline(&mut m.rule.with).id(egui::Id::unique("multi-remplacer")).desired_width(w)).changed();
                dirty |= ui.checkbox(&mut m.rule.regex, "regex").changed();
            });
            if dirty {
                m.recompute();
            }

            // -------------------------------------------------- aperçu
            // Au moins dix lignes (si la fenêtre le permet), au plus la place disponible.
            let room = (ctx.content_rect().height() - if m.tool == Tool::None { 330.0 } else { 410.0 }).max(100.0);
            let h = (m.items.len() as f32 * 24.0).max(240.0).min(room);
            egui::Frame::new().fill(th.deep).corner_radius(6).inner_margin(6).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                egui::ScrollArea::vertical().max_height(h).min_scrolled_height(h).auto_shrink(false).show_rows(ui, 24.0, m.items.len(), |ui, range| {
                    for i in range {
                        let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                        let p = ui.painter();
                        let f = FontId::proportional(size);
                        if i == m.sample && m.tool == Tool::Ruler {
                            p.rect_filled(r, 3.0, th.raised);
                        }
                        if re.clicked() {
                            (m.sample, m.pick) = (i, None);
                        }
                        p.text(r.left_center() + vec2(34.0, 0.0), Align2::RIGHT_CENTER, i + 1, FontId::monospace(size - 2.0), th.dim);
                        let half = (r.width() - 90.0) / 2.0;
                        let y = |g: &egui::Galley| r.center().y - g.size().y / 2.0;
                        let g = elide(p, &m.items[i].name, f.clone(), th.dim, half);
                        p.galley(pos2(r.left() + 46.0, y(&g)), g, th.dim);
                        let x = r.left() + 50.0 + half;
                        p.text(pos2(x + 8.0, r.center().y), Align2::CENTER_CENTER, "→", f.clone(), th.dim);
                        if let Some(row) = m.rows.as_ref().ok().and_then(|v| v.get(i)) {
                            let (c, note) = match (row.error, row.shifted, row.changed) {
                                (Some(e), ..) => (th.red, format!("   {e}")),
                                (_, true, _) => (th.yellow, "   nom déjà pris".into()),
                                (_, _, true) => (th.bright, String::new()),
                                _ => (mix(th.bg, th.dim, 0.8), String::new()),
                            };
                            let g = elide(p, &format!("{}{note}", row.after), f, c, half);
                            p.galley(pos2(x + 24.0, y(&g)), g, c);
                        }
                    }
                });
            });
            let (msg, c, ok) = match &m.rows {
                Err(e) => (e.clone(), th.red, false),
                Ok(v) => {
                    let (n, bad, sh) = (v.iter().filter(|r| r.changed && r.error.is_none()).count(), v.iter().filter(|r| r.error.is_some()).count(), v.iter().filter(|r| r.shifted).count());
                    if bad > 0 {
                        (format!("{bad} nom(s) à corriger"), th.red, false)
                    } else if sh > 0 {
                        (format!("{n} à renommer, dont {sh} décalé(s) en _1"), th.yellow, true)
                    } else {
                        (format!("{n} à renommer"), th.dim, n > 0)
                    }
                }
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(if hint.is_empty() { msg } else { hint }).color(c));
                let (a, b) = buttons(ui, th, "Renommer", ok, false);
                (apply, cancel) = (a || (ok && enter(ui)), b);
            });
        });
        if apply {
            let rows = m.rows.as_ref().unwrap();
            let plan: Vec<(PathBuf, PathBuf)> = m.items.iter().zip(rows).filter(|(_, r)| r.changed).map(|(i, r)| (i.path.clone(), i.dir.join(&r.after))).collect();
            if let Some(archive) = &m.archive {
                let s = |p: PathBuf| p.to_string_lossy().into_owned();
                self.start(Kind::Modify { archive: archive.clone(), edits: vec![Edit::Rename(plan.into_iter().map(|(a, b)| (s(a), s(b))).collect())] });
            } else {
                let (done, err) = rename::apply(plan);
                match err {
                    Some(e) => self.warn(format!("{e} ({} renommé(s) avant l'arrêt)", done.len())),
                    None => self.say(format!("{} renommé(s)", done.len())),
                }
                self.undo = done;
                self.tab_mut().marks.clear();
                self.reload_both();
            }
        }
        if close && tool_open {
            m.tool = Tool::None;
            return true;
        }
        !(apply || cancel || close)
    }
}

/// La règle [Nx:y] : une case par lettre, on glisse sur la partie à garder.
fn ruler(ui: &mut Ui, th: &Theme, m: &mut Multi, size: f32) -> Option<String> {
    let c: Vec<char> = m.items[m.sample].base.chars().collect();
    let cw = ((ui.available_width() - 4.0) / c.len().max(1) as f32).min(size * 0.95);
    let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click_and_drag());
    let p = ui.painter();
    let at = |x: f32| (((x - r.left()) / cw).max(0.0) as usize).min(c.len().saturating_sub(1));
    let down = re.is_pointer_button_down_on();
    if let Some(q) = re.interact_pointer_pos().filter(|_| down) {
        let i = at(q.x);
        m.pick = Some(match m.pick {
            Some((a, _)) if !ui.input(|i| i.pointer.any_pressed()) => (a, i),
            _ => (i, i),
        });
    }
    let sel = m.pick.map(|(a, b)| (a.min(b), a.max(b)));
    for (i, ch) in c.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(r.left() + i as f32 * cw, r.top()), vec2(cw, 24.0));
        let on = sel.is_some_and(|(a, b)| (a..=b).contains(&i));
        p.rect_filled(cell.shrink(0.5), 2.0, if on { th.sel } else { th.deep });
        p.text(cell.center(), Align2::CENTER_CENTER, ch, FontId::monospace(size.min(cw * 1.5)), if on { th.bright } else { th.text });
        if i == 0 || (i + 1) % 5 == 0 {
            p.text(pos2(cell.center().x, r.top() + 32.0), Align2::CENTER_CENTER, i + 1, FontId::monospace(size - 4.0), th.dim);
        }
    }
    let (a, b) = sel?;
    let tok = if a == b { format!("[N{}]", a + 1) } else { format!("[N{}:{}]", a + 1, b + 1) };
    if re.drag_stopped() || re.clicked() {
        m.pick = None;
        return Some(tok);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulaire_de_compression() {
        let d = std::env::temp_dir().join(format!("ac-form-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let new = |names: &[&str], files| Pack { base: d.clone(), names: names.iter().map(|n| n.into()).collect(), files, text: "projet v1.2.7z".into(), level: 2, trash: false, fresh: false, size: None, seen: None };
        let outs = |p: &Pack| p.plan().map(|x| x.0.iter().map(|l| name_of(&l.1)).collect::<Vec<_>>());
        let mut p = new(&["a.txt", "b"], false);
        p.set_ext("tar.gz");
        assert_eq!(p.text, "projet v1.2.tar.gz");
        p.set_each(true);
        assert_eq!((p.text.as_str(), outs(&p).unwrap()), ("*.tar.gz", vec!["a.txt.tar.gz".to_string(), "b.tar.gz".into()]));
        p.set_ext("zip");
        p.set_each(false);
        assert_eq!(p.text, format!("{}.zip", name_of(&d)));
        p.text = "x.gz".into();
        assert!(outs(&p).is_err());
        p.text = "x.docx".into();
        assert!(outs(&p).is_err());
        p.text = "nulle/part/x.7z".into();
        assert!(outs(&p).is_err());
        // Jamais par-dessus une source.
        std::fs::write(d.join("a.7z"), "").unwrap();
        let mut p = new(&["a.7z"], true);
        p.text = "a.7z".into();
        assert_eq!(outs(&p).unwrap(), ["a_1.7z"]);
        assert_eq!(p.plan().unwrap().1, 0);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn lsblk() {
        let v = parse_lsblk(r#"NAME="/dev/sda1" LABEL="MA CLE" SIZE="14,9G" FSTYPE="vfat" MOUNTPOINT="/run/media/f/MA CLE" TYPE="part""#).unwrap();
        assert_eq!((v.label.as_str(), v.info.as_str(), v.mount), ("MA CLE", "14,9G vfat", Some("/run/media/f/MA CLE".into())));
        assert!(parse_lsblk(r#"NAME="/dev/nvme0n1p1" LABEL="" SIZE="1G" FSTYPE="crypto_LUKS" MOUNTPOINT="" TYPE="part""#).is_none());
        assert!(parse_lsblk(r#"NAME="/dev/sdb" LABEL="" SIZE="1G" FSTYPE="" MOUNTPOINT="" TYPE="disk""#).is_none());
    }
}
