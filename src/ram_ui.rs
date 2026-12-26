//! La fenêtre de la mémoire : les chiffres, la barre partagée entre les
//! groupes, puis la liste, où l'on ouvre un groupe et libère ce qui peut l'être.

use crate::app::App;
use crate::dialogs::{modal, wipe};
use crate::flair::{self, FAST};
use crate::icons::Icon;
use crate::panel::elide;
use crate::ram::{perform, size, Act, Group, Item, Outcome, Snap, Watch, G};
use crate::theme::{mix, Theme};
use egui::{pos2, vec2, Align, Align2, Color32, Context, FontId, Key, Layout, Rect, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui};
use rustc_hash::FxHashSet;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};

/// Question posée avant d'agir.
struct Ask {
    act: Act,
    key: String,
    name: String,
    title: String,
    body: String,
    ok: &'static str,
    danger: bool,
    refused: Option<String>,
}

pub struct Ram {
    watch: Watch,
    open: FxHashSet<G>,
    /// Ligne choisie : groupe, et élément s'il y en a un.
    cur: (G, Option<String>),
    /// Groupe survolé, dans la barre ou dans la liste.
    hot: Option<G>,
    ask: Option<Ask>,
    secret: String,
    /// Clé et nom de ce qu'on libère en ce moment.
    busy: Option<(String, String)>,
    /// Question à reposer si le mot de passe est refusé.
    last: Option<Ask>,
    note: Option<(String, bool)>,
    /// Ceux qui n'ont pas voulu se fermer.
    stuck: FxHashSet<String>,
    tx: Sender<Outcome>,
    rx: Receiver<Outcome>,
}

impl Drop for Ram {
    fn drop(&mut self) {
        wipe(&mut self.secret);
    }
}

impl Ram {
    pub fn open(ctx: &Context) -> Ram {
        let (tx, rx) = channel();
        Ram { watch: Watch::start(ctx.clone()), open: [G::Apps].into_iter().collect(), cur: (G::Apps, None), hot: None, ask: None, secret: String::new(), busy: None, last: None, note: None, stuck: Default::default(), tx, rx }
    }

    fn listen(&mut self) {
        while let Ok(o) = self.rx.try_recv() {
            let key = self.busy.take().map(|b| b.0).unwrap_or_default();
            let last = self.last.take();
            match o {
                Outcome::Done(s) => {
                    self.stuck.remove(&key);
                    self.note = Some((s, false));
                }
                Outcome::Failed(s) => self.note = Some((s, true)),
                Outcome::Stuck(s) => {
                    self.stuck.insert(key);
                    self.note = Some((s, true));
                }
                Outcome::Refused(e) => self.ask = last.map(|a| Ask { refused: Some(e), ..a }),
            }
            self.watch.again();
        }
    }

    fn question(&mut self, g: &Group, i: Option<&Item>) {
        let Some(mut act) = i.map_or(&g.act, |i| &i.act).clone().filter(|_| self.busy.is_none()) else { return };
        let key = i.map_or(format!("{:?}", g.id), |i| i.key.clone());
        let name = i.map_or(g.id.name().to_string(), |i| i.name.clone());
        let mut danger = false;
        let (title, body, ok) = match &mut act {
            Act::Close(ids, force) => {
                *force = self.stuck.contains(&key);
                danger = *force;
                let n = if ids.len() > 1 { format!("Ses {} processus seront arrêtés. ", ids.len()) } else { String::new() };
                if *force {
                    (format!("Forcer l'arrêt de {name} ?"), format!("{n}Ce qui n'est pas enregistré sera perdu."), "Forcer")
                } else if i.is_some_and(|i| i.sub.starts_with("terminal")) {
                    (format!("Arrêter {name} ?"), format!("{}\n{n}Le travail en cours sera interrompu.", i.map_or("", |i| &i.sub)), "Arrêter")
                } else {
                    (format!("Fermer {name} ?"), format!("{n}S'il reste du travail non enregistré, l'application peut demander quoi en faire."), "Fermer")
                }
            }
            Act::Bar => ("Relancer la barre d'Omarchy ?".into(), "Elle disparaît un instant et repart avec une mémoire neuve. Les fenêtres ouvertes ne sont pas touchées.".into(), "Relancer"),
            Act::Unit(u, _) => (format!("Relancer {name} ?"), format!("{u} s'interrompt un instant, puis repart avec une mémoire neuve."), "Relancer"),
            Act::Container(_) => (format!("Arrêter le conteneur {name} ?"), "Il n'est pas supprimé : « docker start » le relance.".into(), "Arrêter"),
            Act::DockerStop => ("Arrêter Docker ?".into(), format!("{}. Les conteneurs en marche s'arrêtent aussi ; Docker repartira à la prochaine commande docker.", g.sub), "Arrêter"),
            Act::Swap(_) => ("Vider le swap ?".into(), format!("{}. Tout revient en RAM, puis le swap est remis en service. Cela peut prendre une minute.", g.sub), "Vider"),
            Act::Cache => ("Vider le cache ?".into(), "Sans danger, mais rarement utile : Linux rend déjà cette mémoire dès qu'un programme en a besoin, et les prochaines lectures seront plus lentes.".into(), "Vider"),
            Act::Tmp(v, old) => {
                danger = true;
                let n = v.len();
                if *old {
                    let mut l: Vec<String> = v.iter().take(5).map(|p| p.display().to_string()).collect();
                    if n > 5 {
                        l.push(format!("… et {} autres", n - 5));
                    }
                    (format!("Supprimer {n} élément{} de /tmp ?", if n > 1 { "s" } else { "" }), format!("{}.\nAucun programme ne s'en sert et rien ne les a touchés depuis un jour. Ils ne passeront pas par la corbeille.\n\n{}", g.sub, l.join("\n")), "Supprimer")
                } else {
                    let r = if i.is_some_and(|i| i.sub == "récent") { "Il a changé depuis moins d'un jour : un programme peut encore en avoir besoin. " } else { "" };
                    (format!("Supprimer {name} ?"), format!("{r}Il ne passera pas par la corbeille."), "Supprimer")
                }
            }
        };
        self.note = None;
        self.ask = Some(Ask { act, key, name, title, body, ok, danger, refused: None });
    }
}

fn color(g: G, th: &Theme) -> Color32 {
    match g {
        G::Apps => th.accent,
        G::Omarchy => th.orange,
        G::Desk => th.cyan,
        G::Docker => th.magenta,
        G::Services => th.green,
        G::Tmp => mix(th.red, th.magenta, 0.25),
        G::Swap => th.ansi[14],
        G::Gpu => th.yellow,
        G::Kernel => mix(th.bg, th.text, 0.55),
        G::Cache => mix(th.bg, th.text, 0.28),
    }
}

/// Bouton discret au bout d'une ligne.
pub fn pill(ui: &Ui, r: Rect, id: egui::Id, th: &Theme, text: &str, c: Color32) -> bool {
    let re = ui.interact(r, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let k = ui.ctx().animate_bool_with_time(id.with("survol"), re.hovered(), FAST);
    let base = mix(th.bg, th.text, 0.08);
    ui.painter().rect(r, r.height() / 2.0, mix(base, c, 0.1 + 0.3 * k), Stroke::new(1.0, mix(mix(th.bg, th.text, 0.16), c, 0.35 + 0.65 * k)), StrokeKind::Inside);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), mix(th.text, th.bright, k));
    re.clicked()
}

fn verb(a: &Act, stuck: bool) -> &'static str {
    match a {
        Act::Close(..) if stuck => "Forcer",
        Act::Close(..) => "Fermer",
        Act::Bar | Act::Unit(..) => "Relancer",
        Act::Container(_) | Act::DockerStop => "Arrêter",
        Act::Swap(_) | Act::Cache => "Vider",
        Act::Tmp(_, true) => "Nettoyer",
        Act::Tmp(_, false) => "Supprimer",
    }
}

const BTN: f32 = 84.0;

/// Les cinq chiffres.
fn tiles(ui: &mut Ui, th: &Theme, s: &Snap) {
    let real = s.total.saturating_sub(s.avail);
    let firm = s.installed - s.total;
    let own = if firm > 0 { format!("dont {} matériel", size(firm)) } else { "noyau et pilotes".into() };
    let list = [
        ("Totale", s.installed, format!("{} utilisables", size(s.total)), th.bright, "Mémoire installée, et ce que Linux en reçoit"),
        ("Utilisée", s.total - s.free, format!("dont {} récupérables", size(s.spare)), th.bright, "Tout ce qui n'est pas vide, y compris le cache, que Linux rend dès qu'il le faut"),
        ("Réellement utilisée", real, format!("{} % du total", (real * 100).checked_div(s.total).unwrap_or(0)), th.accent, "Ni libre, ni récupérable : programmes, fichiers temporaires, vidéo, noyau"),
        ("Réservée au système", s.kernel + firm, own, th.bright, "Noyau et pilotes, plus la part que le matériel garde pour lui"),
        ("Disponible", s.avail, "sans rien fermer".into(), th.green, "Mémoire libre, plus tout ce que Linux récupère de lui-même. Il en garde une petite marge pour travailler"),
    ];
    let gap = 10.0;
    let w = (ui.available_width() - gap * 4.0) / 5.0;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 78.0), Sense::hover());
    for (i, (name, v, sub, c, tip)) in list.into_iter().enumerate() {
        let r = Rect::from_min_size(row.min + vec2(i as f32 * (w + gap), 0.0), vec2(w, row.height()));
        let p = ui.painter();
        p.rect(r, 10.0, mix(th.bg, th.text, 0.045), Stroke::new(1.0, mix(th.bg, th.text, 0.12)), StrokeKind::Inside);
        let (x, w) = (r.left() + 13.0, w - 22.0);
        for (t, f, c, y) in [(name, FontId::proportional(11.5), th.dim, 17.0), (&size(v), flair::bold(20.0), c, 39.0), (&sub, FontId::proportional(11.0), th.dim, 61.0)] {
            let g = elide(p, t, f, c, w);
            p.galley(pos2(x, r.top() + y - g.size().y / 2.0), g, c);
        }
        ui.interact(r, ui.scope_id().with(("chiffre", i)), Sense::hover()).on_hover_text(tip);
    }
}

/// Toute la RAM en une barre. Rend le groupe survolé et le groupe cliqué.
fn bar(ui: &mut Ui, th: &Theme, s: &Snap, hot: Option<G>) -> (Option<G>, Option<G>) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    ui.painter().rect_filled(r, 4.0, mix(th.bg, th.text, 0.07));
    let sum = s.groups.iter().map(|g| g.ram).sum::<u64>() + s.free;
    let k = r.width() / sum.max(1) as f32;
    let (mut x, mut over, mut hit) = (r.left(), None, None);
    for g in &s.groups {
        let w = g.ram as f32 * k;
        let seg = Rect::from_min_size(pos2(x, r.top()), vec2(w, r.height()));
        x += w;
        if w < 1.5 {
            continue;
        }
        // Prise plus haute que la barre : les petites parts restent accessibles.
        let re = ui.interact(seg.expand2(vec2(0.0, 4.0)), ui.scope_id().with(("part", g.id)), Sense::click());
        if re.hovered() {
            over = Some(g.id);
        }
        if re.clicked() {
            hit = Some(g.id);
        }
        let c = color(g.id, th);
        let c = if hot.is_some_and(|h| h != g.id) { mix(th.bg, c, 0.35) } else { c };
        let left = if seg.left() <= r.left() + 0.5 { 4 } else { 0 };
        let round = egui::CornerRadius { nw: left, sw: left, ne: 0, se: 0 };
        // Deux points de fond entre deux parts.
        ui.painter().rect_filled(seg.with_max_x((seg.right() - 2.0).max(seg.left() + 1.0)), round, c);
        re.on_hover_text(format!("{}\n{}, {:.0} %", g.id.name(), size(g.ram), g.ram as f64 * 100.0 / sum.max(1) as f64));
    }
    let rest = Rect::from_min_max(pos2(x, r.top()), r.max);
    let t = format!("Libre {}", size(s.free));
    let g = ui.painter().layout_no_wrap(t.clone(), FontId::proportional(11.0), th.dim);
    if rest.width() > g.size().x + 14.0 {
        ui.painter().galley(rest.center() - g.size() / 2.0, g, th.dim);
    }
    ui.interact(rest, ui.scope_id().with("libre"), Sense::hover()).on_hover_text(t);
    (over, hit)
}

struct Line<'a> {
    g: &'a Group,
    i: Option<&'a Item>,
}

impl Line<'_> {
    fn id(&self) -> (G, Option<String>) {
        (self.g.id, self.i.map(|i| i.key.clone()))
    }
}

/// Une ligne ; rend (cliquée, bouton, survolée).
fn line(ui: &mut Ui, th: &Theme, l: &Line, st: &Ram, sel: bool, jump: bool) -> (bool, bool, bool) {
    let head = l.i.is_none();
    let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), if head { 44.0 } else { 32.0 }), Sense::click());
    if jump && sel {
        re.scroll_to_me(None);
    }
    let over = ui.rect_contains_pointer(r);
    if !ui.is_rect_visible(r) {
        return (false, false, false);
    }
    let c = color(l.g.id, th);
    let p = ui.painter();
    if sel || over {
        p.rect_filled(r, 7.0, if sel { th.sel } else { mix(th.bg, th.text, 0.06) });
    }
    let y = r.center().y;
    let edge = r.right() - BTN - 18.0;
    let (act, ram, key) = match l.i {
        Some(i) => (&i.act, i.ram, i.key.clone()),
        None => (&l.g.act, l.g.ram, format!("{:?}", l.g.id)),
    };
    let font = if head { flair::semi(14.0) } else { FontId::proportional(13.0) };
    let vw = crate::panel::figures(p, pos2(edge, y), &size(ram), &font, if head { th.bright } else { th.text });
    let _ = vw;
    // Colonne des jauges, puis noms.
    let track = Rect::from_center_size(pos2(edge - 130.0, y), vec2(90.0, 4.0));
    let most = l.g.items.iter().map(|i| i.ram).max().unwrap_or(0).max(1);
    if !head {
        p.rect_filled(track, 2.0, mix(th.bg, th.text, 0.1));
        let w = track.width() * (ram as f32 / most as f32).min(1.0);
        if w >= 1.0 {
            p.rect_filled(Rect::from_min_size(track.min, vec2(w.max(3.0), 4.0)), 2.0, c);
        }
    }
    let w = track.left() - r.left() - 60.0;
    if let Some(i) = l.i {
        let g = elide(p, &i.name, font, th.text, w * 0.62);
        let nw = g.size().x;
        let x = r.left() + 44.0;
        p.galley(pos2(x, y - g.size().y / 2.0), g, th.text);
        let mut sub = i.sub.clone();
        if i.swap >= 1 << 20 {
            sub = format!("{sub}{}{} dans le swap", if sub.is_empty() { "" } else { ", " }, size(i.swap));
        }
        let g = elide(p, &sub, FontId::proportional(11.5), th.dim, w - nw - 10.0);
        p.galley(pos2(x + nw + 10.0, y - g.size().y / 2.0), g, th.dim);
    } else {
        let on = ui.ctx().animate_bool_with_time(ui.scope_id().with(("ouvert", l.g.id)), st.open.contains(&l.g.id), 0.1);
        if !l.g.items.is_empty() {
            let (o, a) = (pos2(r.left() + 14.0, y), on * std::f32::consts::FRAC_PI_2);
            let turn = egui::emath::Rot2::from_angle(a);
            p.line([vec2(-2.0, -4.0), vec2(2.0, 0.0), vec2(-2.0, 4.0)].iter().map(|v| o + turn * *v).collect(), Stroke::new(1.4, th.dim));
        }
        p.rect_filled(Rect::from_center_size(pos2(r.left() + 32.0, y), vec2(10.0, 10.0)), 3.0, c);
        let x = r.left() + 46.0;
        let w = edge - 80.0 - x;
        let g = elide(p, l.g.id.name(), font, th.bright, w);
        p.galley(pos2(x, y - 9.0 - g.size().y / 2.0), g, th.bright);
        let g = elide(p, &l.g.sub, FontId::proportional(11.5), th.dim, w);
        p.galley(pos2(x, y + 9.0 - g.size().y / 2.0), g, th.dim);
    }
    let mut go = false;
    let b = Rect::from_center_size(pos2(r.right() - BTN / 2.0 - 6.0, y), vec2(BTN, 24.0));
    if st.busy.as_ref().is_some_and(|b| b.0 == key) {
        ui.painter().rect_filled(b, 12.0, mix(th.bg, th.text, 0.08));
        flair::sweep(ui, b.shrink2(vec2(6.0, 10.0)), c, th);
    } else if let Some(a) = act.as_ref().filter(|_| st.busy.is_none()) {
        let stuck = st.stuck.contains(&key);
        go = pill(ui, b, ui.scope_id().with(("agir", l.g.id, &key)), th, verb(a, stuck), if stuck || matches!(a, Act::Tmp(..)) { th.red } else { th.accent });
    }
    let clicked = re.clicked();
    if let Some(i) = l.i.filter(|i| !i.tip.is_empty()) {
        re.on_hover_text(&i.tip);
    }
    (clicked, go, over)
}

impl App {
    pub fn ram_ui(&mut self, ctx: &Context, th: &Theme, st: &mut Ram) -> bool {
        st.listen();
        st.watch.awake.store(ctx.input(|i| i.focused), Relaxed);
        let snap = st.watch.snap.lock().unwrap().clone();
        let (mut ok, mut no, mut done) = (false, false, false);
        let close = modal(ctx, th, 860.0, "#memoire", |ui| {
            if let Some(a) = &st.ask {
                (ok, no) = ask_ui(ui, th, a, &mut st.secret);
                return;
            }
            let sub = snap.as_ref().map_or("Lecture…".into(), |s| match s.swap {
                (0, 0) => format!("{} disponibles sur {}", size(s.avail), size(s.total)),
                (u, t) => format!("{} disponibles sur {}, swap {} sur {}", size(s.avail), size(s.total), size(u), size(t)),
            });
            flair::hero(ui, th, Icon::Memory, th.accent, "Mémoire du système", &sub);
            let Some(s) = snap else {
                ui.add_space(260.0);
                return;
            };
            tiles(ui, th, &s);
            ui.add_space(8.0);
            let (mut over, hit) = bar(ui, th, &s, st.hot);
            ui.add_space(6.0);

            let mut lines = vec![];
            for g in &s.groups {
                lines.push(Line { g, i: None });
                if st.open.contains(&g.id) {
                    lines.extend(g.items.iter().map(|i| Line { g, i: Some(i) }));
                }
            }
            // Clavier. L'élément choisi a pu disparaître : on revient au groupe.
            let mut at = lines.iter().position(|l| l.id() == st.cur).or_else(|| lines.iter().position(|l| l.g.id == st.cur.0)).unwrap_or(0);
            let key = |k| ui.input(|i| i.key_pressed(k));
            let old = at;
            if key(Key::ArrowDown) {
                at = (at + 1).min(lines.len() - 1);
            }
            if key(Key::ArrowUp) {
                at = at.saturating_sub(1);
            }
            let (enter, del) = (key(Key::Enter), key(Key::Delete));
            let flip = |open: &mut FxHashSet<G>, g: G| if !open.remove(&g) { open.insert(g); };
            let mut toggle = hit;
            let mut act = None;
            let here = &lines[at];
            if key(Key::ArrowRight) && here.i.is_none() && !st.open.contains(&here.g.id) || key(Key::ArrowLeft) && st.open.contains(&here.g.id) || enter && here.i.is_none() {
                toggle = Some(here.g.id);
                at = lines.iter().position(|l| l.g.id == here.g.id).unwrap_or(at);
            } else if del || enter {
                act = Some(at);
            }
            let jump = at != old || toggle.is_some();
            let mut cur = lines[at].id();

            let h = (ctx.content_rect().height() - 430.0).clamp(110.0, 520.0);
            egui::ScrollArea::vertical().max_height(h).min_scrolled_height(h).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(ui.available_width() - 12.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                for (n, l) in lines.iter().enumerate() {
                    let (click, go, on) = line(ui, th, l, st, cur == l.id(), jump);
                    if on {
                        over = Some(l.g.id);
                    }
                    if click || go {
                        cur = l.id();
                    }
                    if go {
                        act = Some(n);
                    } else if click && l.i.is_none() {
                        toggle = Some(l.g.id);
                    }
                }
            });
            st.cur = cur;
            if st.hot != over {
                st.hot = over;
                ui.ctx().request_repaint();
            }
            if let Some(g) = toggle {
                flip(&mut st.open, g);
                if hit.is_some() {
                    st.cur = (g, None);
                }
                ui.ctx().request_repaint();
            }
            if let Some(l) = act.map(|n| &lines[n]) {
                st.question(l.g, l.i);
                ui.ctx().request_repaint();
            }

            ui.add_space(8.0);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                done = flair::quiet(ui, th, "Fermer").clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let (t, c) = match (&st.busy, &st.note) {
                        (Some((_, n)), _) => (format!("{n} : en cours…"), th.text),
                        (_, Some((s, bad))) => (s.clone(), if *bad { th.red } else { th.green }),
                        _ => ("Entrée : ouvrir ou libérer. Rien n'est mesuré quand cette fenêtre est fermée.".into(), th.dim),
                    };
                    ui.add(egui::Label::new(RichText::new(t).color(c).size(12.5)).truncate());
                });
            });
        });
        if st.ask.is_some() && (no || close) {
            // Échap ne ferme que la question.
            st.ask = None;
            forget(ctx, &mut st.secret);
            ctx.request_repaint();
            return true;
        }
        if ok && let Some(a) = st.ask.take() {
            st.busy = Some((a.key.clone(), a.name.clone()));
            perform(a.act.clone(), a.name.clone(), std::mem::take(&mut st.secret), st.tx.clone(), self.tx.clone(), ctx.clone());
            st.last = Some(a);
            forget(ctx, &mut st.secret);
            ctx.request_repaint();
        }
        !(done || close)
    }
}

const SECRET: &str = "mot de passe mémoire";

/// Efface aussi ce que le champ garde pour annuler une frappe.
fn forget(ctx: &Context, s: &mut String) {
    wipe(s);
    ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(egui::Id::unique(SECRET)));
}

fn ask_ui(ui: &mut Ui, th: &Theme, a: &Ask, secret: &mut String) -> (bool, bool) {
    let root = a.act.root();
    let c = if a.danger { th.red } else { th.accent };
    let icon = if matches!(a.act, Act::Tmp(..)) { Icon::EmptyTrash } else if root { Icon::Lock } else { Icon::Memory };
    flair::hero(ui, th, icon, c, &a.title, if root { "Droits administrateur nécessaires" } else { "" });
    ui.add(egui::Label::new(RichText::new(&a.body).color(th.text)).wrap());
    if root {
        ui.add_space(8.0);
        let r = ui.add(TextEdit::singleline(secret).id(egui::Id::unique(SECRET)).return_key(None).password(true).hint_text("Mot de passe").desired_width(f32::INFINITY).margin(vec2(10.0, 8.0)));
        if ui.memory(|m| m.focused().is_none()) {
            r.request_focus();
        }
        ui.label(RichText::new(a.refused.as_deref().unwrap_or("Il sert une fois, et n'est pas gardé.")).color(if a.refused.is_some() { th.red } else { th.dim }).small());
    }
    ui.add_space(10.0);
    let ready = !root || !secret.is_empty();
    let mut r = (false, false);
    // Garder Entrée appuyée ouvre la question, sans jamais y répondre.
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
        r.0 = flair::primary(ui, th, a.ok, c, ready).clicked() || (ready && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, repeat: false, .. }))));
        r.1 = flair::quiet(ui, th, "Annuler").clicked();
    });
    r
}
