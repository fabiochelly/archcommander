//! Choisir un dossier ou un fichier : par la boîte du système s'il en a une,
//! sinon par la nôtre, un arbre à dérouler repris de Tenet.

use crate::app::{App, Msg};
use crate::dialogs::{modal, Dialog};
use crate::flair;
use crate::icons::Icon;
use crate::theme::{alpha, icon, kind_of, mix, Theme};
use crate::panel::name_of;
use crate::util::{expand_tilde, home, tilde};
use egui::{pos2, vec2, Align, Align2, Context, FontId, Key, Layout, Modifiers, Rect, RichText, Sense, Stroke, TextEdit, Ui};
use i18n::tr;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Le champ qui attend un chemin.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    Find,
    Transfer,
    Pack,
    SshKey,
    Setting(&'static str),
}

/// Ce qu'on cherche.
#[derive(Clone, Copy, PartialEq)]
pub enum What {
    Folder,
    File,
    Font,
}

const FONTS: [&str; 3] = ["ttf", "otf", "ttc"];

impl What {
    fn fits(self, p: &Path) -> bool {
        match self {
            What::Folder => false,
            What::File => true,
            What::Font => p.extension().is_some_and(|e| FONTS.iter().any(|x| e.eq_ignore_ascii_case(x))),
        }
    }

    fn title(self) -> &'static str {
        match self {
            What::Folder => tr!("Choose a folder"),
            What::File => tr!("Choose a file"),
            What::Font => tr!("Choose a font"),
        }
    }
}

/// Le système a-t-il sa boîte de choix ? Le portail ne montre cette interface
/// que si un programme la remplit.
fn system_has() -> bool {
    let ok = |c: &str, a: &[&str]| Command::new(c).args(a).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    const P: [&str; 3] = ["org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.FileChooser"];
    ok("busctl", &["--user", "--timeout=3", "get-property", P[0], P[1], P[2], "version"])
        || ok("gdbus", &["call", "--session", "--timeout", "3", "--dest", P[0], "--object-path", P[1], "--method", "org.freedesktop.DBus.Properties.Get", P[2], "version"])
        || std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("zenity").is_file()))
}

impl App {
    /// Ouvre la boîte de choix sur `start`, ou son premier parent qui existe.
    pub fn browse(&mut self, to: Target, what: What, start: PathBuf) {
        if self.picking {
            return; // déjà ouverte
        }
        self.picking = true;
        let start = start.ancestors().find(|p| p.is_dir()).map_or_else(home, Into::into);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let m = if system_has() {
                let d = rfd::FileDialog::new().set_title(what.title()).set_directory(&start);
                Msg::Picked(to, match what {
                    What::Folder => d.pick_folder(),
                    What::File => d.pick_file(),
                    What::Font => d.add_filter(tr!("Fonts"), &FONTS).pick_file(),
                })
            } else {
                Msg::PickHere(to, what, start)
            };
            let _ = tx.send(m);
            ctx.request_repaint();
        });
    }

    pub fn pick_here(&mut self, to: Target, what: What, start: &Path) {
        let marks = self.st.bookmarks.iter().filter(|b| crate::places::view_of(&b.path).is_none()).map(|b| (b.name.clone(), b.path.clone())).collect();
        self.picker = Some((to, Box::new(Picker::new(what, start, marks))));
    }

    /// Le chemin choisi va dans son champ, si la boîte d'où il vient est encore là.
    pub fn picked(&mut self, to: Target, p: Option<PathBuf>) {
        self.picking = false;
        let Some(p) = p else { return };
        let slash = |p: &Path| if p == Path::new("/") { "/".into() } else { format!("{}/", p.display()) };
        match (to, &mut self.dialog) {
            (Target::Find, Some(Dialog::Find)) => self.find.set_root(tilde(&p)),
            (Target::Transfer, Some(Dialog::Transfer { dest, .. })) => *dest = slash(&p),
            (Target::Pack, Some(Dialog::Pack(k))) => k.set_dir(&slash(&p)),
            (Target::SshKey, Some(Dialog::Ssh(f))) => f.set_key(tilde(&p)),
            (Target::Setting(k), Some(Dialog::Settings(_))) => self.set_picked(k, &p),
            _ => {}
        }
    }

    /// Notre boîte, posée sur celle qui l'a demandée : à dessiner avant elle,
    /// pour que ses touches ne la traversent pas.
    pub fn picker_ui(&mut self) {
        let Some((to, mut k)) = self.picker.take() else { return };
        let (ctx, th) = (self.ctx.clone(), self.th.clone());
        let out = k.show(&ctx, &th);
        ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Paste(_))));
        match out {
            Some(p) => {
                self.picked(to, p);
                ctx.request_repaint();
            }
            None => self.picker = Some((to, k)),
        }
    }
}

const ROW: f32 = 24.0;

struct Row {
    path: PathBuf,
    depth: usize,
    dir: bool,
}

pub struct Picker {
    what: What,
    /// Le haut de l'arbre : le dossier personnel, ou / pour un chemin hors de lui.
    top: PathBuf,
    open: HashSet<PathBuf>,
    /// Contenu des dossiers déjà lus, et s'ils en sont.
    kids: HashMap<PathBuf, Vec<(PathBuf, bool)>>,
    cur: PathBuf,
    typed: String,
    hidden: bool,
    marks: Vec<(String, PathBuf)>,
    rows: Option<Vec<Row>>,
    /// Donner la main au champ ; amener le choix à l'écran.
    focus: bool,
    reveal: bool,
}

/// Dossiers d'abord, puis les fichiers voulus, sans tenir compte de la casse.
fn read(dir: &Path, what: What) -> Vec<(PathBuf, bool)> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let (p, t) = (e.path(), e.file_type().ok()?);
            let d = t.is_dir() || (t.is_symlink() && p.is_dir());
            (d || what.fits(&p)).then_some((p, d))
        })
        .collect();
    v.sort_by_cached_key(|(p, d)| (!d, name_of(p).to_lowercase()));
    v
}

fn secret(p: &Path) -> bool {
    p.ancestors().any(|a| a.file_name().is_some_and(|n| n.as_encoded_bytes().starts_with(b".")))
}

impl Picker {
    fn new(what: What, start: &Path, marks: Vec<(String, PathBuf)>) -> Self {
        let mut k = Picker { what, top: home(), open: HashSet::new(), kids: HashMap::new(), cur: PathBuf::new(), typed: String::new(), hidden: false, marks, rows: None, focus: true, reveal: true };
        k.go(start);
        k.open.insert(start.into());
        k
    }

    fn shown(p: &Path, dir: bool) -> String {
        let s = tilde(p);
        if dir && !s.ends_with('/') { s + "/" } else { s }
    }

    /// Choisit `p`, ses parents déroulés.
    fn go(&mut self, p: &Path) {
        self.top = if p.starts_with(home()) { home() } else { "/".into() };
        self.open.extend(p.ancestors().skip(1).filter(|a| a.starts_with(&self.top)).map(PathBuf::from));
        self.hidden |= p.strip_prefix(&self.top).is_ok_and(secret);
        self.select(p.into(), p.is_dir());
        self.rows = None;
    }

    fn select(&mut self, p: PathBuf, dir: bool) {
        self.typed = Self::shown(&p, dir);
        self.cur = p;
        self.reveal = true;
    }

    fn list(&mut self, dir: &Path) -> Vec<(PathBuf, bool)> {
        let what = self.what;
        let v = self.kids.entry(dir.into()).or_insert_with(|| read(dir, what));
        v.iter().filter(|(p, _)| self.hidden || !name_of(p).starts_with('.')).cloned().collect()
    }

    fn build(&mut self) -> Vec<Row> {
        let mut out = vec![];
        let mut todo = vec![(self.top.clone(), 0, true)];
        while let Some((path, depth, dir)) = todo.pop() {
            if dir && (depth == 0 || self.open.contains(&path)) {
                todo.extend(self.list(&path).into_iter().rev().map(|(p, d)| (p, depth + 1, d)));
            }
            out.push(Row { path, depth, dir });
        }
        out
    }

    /// Tab : complète le nom jusqu'au plus long début commun.
    fn complete(&mut self) {
        let Some(i) = self.typed.rfind('/') else { return };
        let (head, low) = (self.typed[..=i].to_string(), self.typed[i + 1..].to_lowercase());
        let what = self.what;
        let v = read(&expand_tilde(&head), what);
        let v: Vec<_> = v.iter().map(|(p, d)| (name_of(p), *d)).filter(|(n, _)| n.to_lowercase().starts_with(&low) && (!low.is_empty() || !n.starts_with('.'))).collect();
        let Some((first, dir)) = v.first() else { return };
        let n = v.iter().map(|(n, _)| first.chars().zip(n.chars()).take_while(|(a, b)| a.to_lowercase().eq(b.to_lowercase())).count()).min().unwrap_or(0);
        if n < low.chars().count() {
            return;
        }
        self.typed = head + &first.chars().take(n).collect::<String>() + if v.len() == 1 && *dir { "/" } else { "" };
        self.follow();
    }

    /// L'arbre suit ce qui est tapé, sans toucher au champ.
    fn follow(&mut self) {
        let p = expand_tilde(self.typed.trim());
        if let Some(p) = p.is_absolute().then(|| p.ancestors().find(|a| a.exists()).map(PathBuf::from)).flatten() {
            let s = std::mem::take(&mut self.typed);
            self.go(&p);
            self.typed = s;
        }
    }

    fn good(&self, p: &Path) -> bool {
        if self.what == What::Folder { p.is_dir() } else { p.is_file() && self.what.fits(p) }
    }

    fn toggle(&mut self, p: &Path) {
        if !self.open.remove(p) {
            self.open.insert(p.into());
        }
        self.rows = None;
    }

    /// `Some(None)` : abandon.
    fn show(&mut self, ctx: &Context, th: &Theme) -> Option<Option<PathBuf>> {
        let id = egui::Id::unique("parcourir-chemin");
        let typing = self.focus || ctx.memory(|m| m.has_focus(id));
        let mut out = None;
        let rows = self.rows.take().unwrap_or_else(|| self.build());
        let at = rows.iter().position(|r| r.path == self.cur);
        let key = |k| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        let (up, down, enter, tab) = (key(Key::ArrowUp), key(Key::ArrowDown), key(Key::Enter), key(Key::Tab));
        self.rows = Some(rows);
        let to = match at {
            Some(i) if up => i.checked_sub(1),
            Some(i) if down => Some(i + 1),
            _ => None,
        };
        if let Some(r) = to.and_then(|i| self.rows.as_ref()?.get(i)) {
            let (p, d) = (r.path.clone(), r.dir);
            self.select(p, d);
            // La main à l'arbre : → et ← déroulent et replient.
            ctx.memory_mut(|m| m.surrender_focus(id));
        } else if tab {
            self.complete();
            self.focus = true;
        } else if enter {
            let p = if typing { expand_tilde(self.typed.trim()) } else { self.cur.clone() };
            if self.good(&p) {
                out = Some(Some(p));
            } else if p.is_dir() {
                self.go(&p);
                self.toggle(&p);
            }
        } else if !typing {
            let cur = self.cur.clone();
            if key(Key::ArrowRight) && cur.is_dir() {
                if self.open.insert(cur.clone()) {
                    self.rows = None;
                } else if let Some((p, d)) = self.list(&cur).into_iter().next() {
                    self.select(p, d);
                }
            } else if key(Key::ArrowLeft) {
                if self.open.contains(&cur) && cur != self.top {
                    self.toggle(&cur);
                } else if let Some(p) = cur.parent() {
                    if cur == self.top { self.go(p) } else { self.select(p.into(), true) }
                }
            }
            let s: String = ctx.input(|i| i.events.iter().filter_map(|e| if let egui::Event::Text(t) = e { Some(t.as_str()) } else { None }).collect());
            if !s.is_empty() {
                self.typed += &s;
                self.follow();
                self.focus = true;
            }
        }
        let close = modal(ctx, th, 760.0, "#parcourir", |ui| {
            flair::hero(ui, th, Icon::Place, th.accent, self.what.title(), tr!("↑↓ choose · → ← expand, collapse · Tab completes the path"));
            let r = ui.add(TextEdit::singleline(&mut self.typed).id(id).return_key(None).font(FontId::monospace(13.0)).desired_width(f32::INFINITY).margin(vec2(10.0, 7.0)));
            if std::mem::take(&mut self.focus) {
                let n = self.typed.chars().count();
                crate::panel::select_text(ctx, id, n, n);
                r.request_focus();
            }
            if r.changed() {
                self.follow();
            }
            ui.add_space(8.0);
            let h = (ctx.content_rect().height() - 330.0).clamp(150.0, 460.0);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(vec2(160.0, h), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(160.0);
                    egui::ScrollArea::vertical().id_salt("parcourir-lieux").max_height(h).show(ui, |ui| self.places(ui, th));
                });
                let w = ui.available_width();
                ui.allocate_ui_with_layout(vec2(w, h), Layout::top_down(Align::Min), |ui| {
                    if let Some(p) = self.tree(ui, th, h, id) {
                        out = Some(Some(p));
                    }
                });
            });
            ui.add_space(10.0);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                let p = expand_tilde(self.typed.trim());
                if flair::primary(ui, th, tr!("Choose"), th.accent, self.good(&p)).clicked() {
                    out = Some(Some(p));
                }
                if flair::quiet(ui, th, tr!("Cancel")).clicked() {
                    out = Some(None);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if ui.checkbox(&mut self.hidden, tr!("Hidden files")).changed() {
                        self.rows = None;
                    }
                });
            });
        });
        out.or(close.then_some(None))
    }

    /// Dossier personnel, racine et favoris.
    fn places(&mut self, ui: &mut Ui, th: &Theme) {
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut v = vec![(tr!("Home").to_string(), home()), ("/".into(), "/".into())];
        v.extend(self.marks.iter().filter(|m| m.1 != home() && m.1 != Path::new("/")).cloned());
        for (i, (name, p)) in v.into_iter().enumerate() {
            if i == 2 {
                ui.add_space(8.0);
                ui.label(RichText::new(tr!("Favorites")).size(11.0).color(th.dim));
            }
            let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::CLICK);
            let on = p == self.cur;
            if on || re.hovered() {
                ui.painter().rect_filled(r, 7.0, if on { alpha(th.accent, 0.22) } else { alpha(th.text, 0.06) });
            }
            let c = pos2(r.left() + 16.0, r.center().y);
            icon(ui.painter(), c, kind_of("", true, false), "", th, 1.0);
            let name = if name.is_empty() { name_of(&p) } else { name };
            let g = crate::panel::elide(ui.painter(), &name, FontId::proportional(13.0), th.text, r.width() - 40.0);
            ui.painter().galley(pos2(r.left() + 32.0, c.y - g.size().y / 2.0), g, th.text);
            if re.on_hover_text(tilde(&p)).clicked() {
                self.go(&p);
                self.open.insert(p);
                self.focus = true;
            }
        }
    }

    /// L'arbre. Rend ce qu'un double-clic a choisi.
    fn tree(&mut self, ui: &mut Ui, th: &Theme, h: f32, field: egui::Id) -> Option<PathBuf> {
        let rows = self.rows.take().unwrap_or_else(|| self.build());
        let (mut out, mut flip, mut pick) = (None, None, None);
        egui::Frame::new().fill(th.deep).stroke(Stroke::new(1.0, mix(th.bg, th.text, 0.1))).corner_radius(10.0).inner_margin(5.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let h = h - 10.0;
            egui::ScrollArea::vertical().id_salt("parcourir-arbre").max_height(h).min_scrolled_height(h).auto_shrink([false, false]).show_viewport(ui, |ui, view| {
                ui.set_height(rows.len() as f32 * ROW);
                let o = ui.max_rect().min;
                let w = ui.available_width();
                let place = |i: usize| Rect::from_min_size(o + vec2(0.0, i as f32 * ROW), vec2(w, ROW));
                if std::mem::take(&mut self.reveal) && let Some(i) = rows.iter().position(|r| r.path == self.cur) {
                    let (a, b) = (i as f32 * ROW, (i + 1) as f32 * ROW);
                    if a < view.top() || b > view.bottom() {
                        // Voisin : juste ce qu'il faut. Loin : au milieu.
                        let near = a > view.top() - 3.0 * ROW && b < view.bottom() + 3.0 * ROW;
                        ui.scroll_to_rect_animation(place(i), (!near).then_some(Align::Center), egui::style::ScrollAnimation::none());
                    }
                }
                let first = (view.top() / ROW).max(0.0) as usize;
                for (i, row) in rows.iter().enumerate().skip(first).take((view.height() / ROW) as usize + 2) {
                    let r = place(i);
                    let re = ui.interact(r, ui.scope_id().with(("ligne", &row.path)), Sense::CLICK);
                    let p = ui.painter();
                    if row.path == self.cur {
                        p.rect(r.shrink(1.0), 6.0, alpha(th.accent, 0.22), Stroke::new(1.0, th.accent), egui::StrokeKind::Inside);
                    } else if re.hovered() {
                        p.rect_filled(r.shrink(1.0), 6.0, alpha(th.text, 0.06));
                    }
                    let (x, y) = (r.left() + 14.0 + row.depth as f32 * 16.0, r.center().y);
                    let hot = Rect::from_center_size(pos2(x, y), vec2(18.0, ROW));
                    if row.dir && row.depth > 0 {
                        let s = Stroke::new(1.4, if ui.rect_contains_pointer(hot) { th.bright } else { th.dim });
                        let at = |a: f32, b: f32| if self.open.contains(&row.path) { pos2(x + b, y + a) } else { pos2(x + a, y + b) };
                        p.line_segment([at(-2.0, -4.0), at(2.0, 0.0)], s);
                        p.line_segment([at(2.0, 0.0), at(-2.0, 4.0)], s);
                    }
                    let name = if row.depth == 0 { Self::shown(&row.path, false) } else { name_of(&row.path) };
                    icon(p, pos2(x + 20.0, y), kind_of(&name, row.dir, false), &name, th, 1.0);
                    let col = if name.starts_with('.') { th.dim } else { th.text };
                    let g = crate::panel::elide(p, &name, FontId::proportional(13.5), col, r.right() - x - 42.0);
                    p.galley(pos2(x + 34.0, y - g.size().y / 2.0), g, col);
                    if re.clicked() && row.dir && row.depth > 0 && re.interact_pointer_pos().is_some_and(|q| hot.contains(q)) {
                        flip = Some(row.path.clone());
                    } else if re.double_clicked() {
                        if self.good(&row.path) { out = Some(row.path.clone()) } else if row.depth > 0 { flip = Some(row.path.clone()) }
                    } else if re.clicked() {
                        pick = Some((row.path.clone(), row.dir));
                    }
                }
                if rows.len() == 1 {
                    ui.painter().text(ui.clip_rect().center(), Align2::CENTER_CENTER, tr!("Nothing to choose here"), FontId::proportional(13.0), th.dim);
                }
            });
        });
        self.rows = Some(rows);
        if let Some((p, d)) = pick {
            self.select(p, d);
            ui.memory_mut(|m| m.surrender_focus(field));
        }
        if let Some(p) = flip {
            self.toggle(&p);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arbre_et_completion() {
        let t = std::env::temp_dir().join(format!("ac-choix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let d = t.as_path();
        for x in ["Beta/sous", "alpha", ".cache"] {
            std::fs::create_dir_all(d.join(x)).unwrap();
        }
        for x in ["a.ttf", "b.txt"] {
            std::fs::write(d.join(x), "").unwrap();
        }
        let names = |k: &mut Picker| k.build().into_iter().filter(|r| r.path.starts_with(d) && r.path != d).map(|r| name_of(&r.path)).collect::<Vec<_>>();
        let mut k = Picker::new(What::Folder, d, vec![]);
        k.hidden = false;
        assert_eq!(names(&mut k), ["alpha", "Beta"]);
        k.go(&d.join("Beta/sous"));
        assert_eq!(names(&mut k), ["alpha", "Beta", "sous"]);
        k.typed = format!("{}/be", d.display());
        k.complete();
        assert!(k.typed.ends_with("/Beta/"), "{}", k.typed);
        assert_eq!(k.cur, d.join("Beta"));
        assert!(k.good(&d.join("alpha")) && !k.good(&d.join("a.ttf")));
        // Un dossier caché visé se montre.
        k.go(&d.join(".cache"));
        assert!(k.hidden);

        let mut k = Picker::new(What::Font, d, vec![]);
        k.hidden = false;
        assert_eq!(names(&mut k), ["alpha", "Beta", "a.ttf"]);
        assert!(k.good(&d.join("a.ttf")) && !k.good(&d.join("b.txt")) && !k.good(d));
        let _ = std::fs::remove_dir_all(d);
    }
}
