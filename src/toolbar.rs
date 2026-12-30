//! Les barres d'outils : les commandes épinglées depuis la palette, chacune dans
//! la couleur de sa famille. Une en haut, et de plus petites entre les
//! panneaux et au pied de chacun.
//! Rien n'y bouge par mégarde : on les range dans un mode à part.

use crate::app::App;
use crate::art::{self, Art, Badge, Base};
use crate::cmd::{Cmd, Family};
use crate::config::State;
use crate::flair;
use crate::theme::{alpha, mix, Theme};
use egui::{pos2, vec2, Align2, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use i18n::tr;

/// Un séparateur, parmi les noms de commandes.
pub const SEP: &str = "-";

/// Mesures d'une barre : celle du haut, ou celles des pieds de panneau.
#[derive(Clone, Copy)]
struct Size {
    tile: f32,
    sep: f32,
    gap: f32,
    icon: f32,
    round: f32,
    wrap: bool,
    /// De haut en bas.
    tall: bool,
}
const BIG: Size = Size { tile: 32.0, sep: 13.0, gap: 4.0, icon: 21.0, round: 9.0, wrap: true, tall: false };
const SMALL: Size = Size { tile: 24.0, sep: 9.0, gap: 1.0, icon: 16.0, round: 6.0, wrap: false, tall: false };
const TALL: Size = Size { tile: 28.0, sep: 11.0, gap: 3.0, icon: 18.0, round: 8.0, wrap: false, tall: true };
/// Largeur de la barre du milieu.
pub const MIDDLE: f32 = 36.0;
/// Haut, pied de gauche, pied de droite, milieu.
const ZONES: usize = 4;
const TOP: f32 = 5.0;
/// Place de l'icône du programme, en tête de la barre du haut.
pub const LOGO: f32 = 48.0;

fn size(zone: usize) -> Size {
    match zone {
        0 => BIG,
        3 => TALL,
        _ => SMALL,
    }
}

/// Le mode où l'on range les barres.
#[derive(Default)]
pub struct Edit {
    hand: Option<Hand>,
}

/// Ce qu'on tient à la souris.
struct Hand {
    name: String,
    /// Où la souris l'a pris.
    from: Vec2,
    /// Barre et rang ; aucun pour un séparateur neuf, pas encore posé.
    at: Option<(usize, usize)>,
}

fn list(st: &mut State, zone: usize) -> &mut Vec<String> {
    match zone {
        0 => &mut st.pins,
        3 => &mut st.middle,
        _ => &mut st.feet[zone - 1],
    }
}

fn visible(pins: &[String]) -> bool {
    pins.iter().any(|p| Cmd::named(p).is_some())
}

/// Sans plus aucune commande, les séparateurs partent aussi.
fn tidy(st: &mut State) {
    for z in 0..ZONES {
        let v = list(st, z);
        if !visible(v) {
            v.retain(|p| p != SEP);
        }
    }
}

pub fn pinned(st: &State, c: Cmd) -> bool {
    st.pins.iter().chain(st.feet.iter().flatten()).chain(&st.middle).any(|p| p == c.name())
}

/// Épingle en haut, ou retire de là où elle est.
pub fn toggle(st: &mut State, c: Cmd) {
    if pinned(st, c) {
        (0..ZONES).for_each(|z| list(st, z).retain(|p| p != c.name()));
        tidy(st);
    } else {
        st.pins.push(c.name().into());
        // Épingler, c'est vouloir la voir.
        st.toolbar = true;
    }
}

/// Place de chaque élément, et la taille prise. En haut, à la ligne quand la
/// largeur manque ; en bas, ce qui dépasse n'est pas montré. Un nom inconnu,
/// d'une autre version, est gardé sans être montré non plus.
fn layout(pins: &[String], at: Pos2, width: f32, s: Size) -> (Vec<Option<Rect>>, Vec2) {
    if s.tall {
        // La même chose, couchée.
        let (v, used) = layout(pins, turn(at), width, Size { tall: false, ..s });
        return (v.into_iter().map(|r| r.map(turned)).collect(), vec2(used.y, used.x));
    }
    let (mut x, mut y, mut most) = (0.0, 0.0, 0.0f32);
    let v = pins.iter().map(|p| {
        let w = if p == SEP { s.sep } else { Cmd::named(p).map(|_| s.tile)? };
        if x > 0.0 && x + w > width {
            if !s.wrap {
                return None;
            }
            (x, y) = (0.0, y + s.tile + s.gap);
        }
        let r = Rect::from_min_size(at + vec2(x, y), vec2(w, s.tile));
        x += w + s.gap;
        most = most.max(x - s.gap);
        Some(r)
    }).collect();
    (v, vec2(most, y + s.tile))
}

fn turn(p: Pos2) -> Pos2 {
    pos2(p.y, p.x)
}
fn turned(r: Rect) -> Rect {
    Rect::from_min_max(turn(r.min), turn(r.max))
}

/// Les mêmes places et la souris, comme si la barre était couchée.
fn lying(v: &[Option<Rect>], q: Pos2, s: Size) -> (Vec<Option<Rect>>, Pos2) {
    if s.tall { (v.iter().map(|r| r.map(turned)).collect(), turn(q)) } else { (v.to_vec(), q) }
}

/// Où va l'élément `i` quand la souris est en `q` : il passe un voisin une fois
/// son milieu franchi, ce qui l'empêche d'osciller entre deux places.
fn target(v: &[Option<Rect>], i: usize, q: Pos2) -> usize {
    let row = |r: &Rect| (r.top() - 2.0..r.bottom() + 2.0).contains(&q.y);
    let past = |j: usize| v[j].filter(row).map(|r| q.x - r.center().x);
    let right = (i + 1..v.len()).rev().find(|&j| past(j).is_some_and(|d| d > 0.0));
    right.or_else(|| (0..i).find(|&j| past(j).is_some_and(|d| d < 0.0))).unwrap_or(i)
}

/// Le rang où insérer : l'intervalle le plus proche de la souris.
fn gap_at(v: &[Option<Rect>], q: Pos2) -> usize {
    v.iter().position(|r| r.is_some_and(|r| q.y < r.bottom() + 2.0 && q.x < r.center().x)).unwrap_or(v.len())
}

/// L'état d'une icône : survolée (0 à 1), enfoncée, allumée, utilisable.
struct Mood {
    hover: f32,
    down: bool,
    on: bool,
    live: bool,
}

fn tile(p: &egui::Painter, r: Rect, th: &Theme, c: Cmd, s: Size, m: &Mood) {
    let hue = c.family().color(th);
    // Au pied des panneaux, l'icône seule : la case ne vient qu'au survol.
    let rest = if s.wrap || s.tall { 1.0 } else { 0.0 };
    let back = th.deep;
    let k = if m.live { 0.10 * rest + 0.17 * m.hover + if m.down { 0.12 } else { 0.0 } + if m.on { 0.12 } else { 0.0 } } else { 0.03 * rest };
    if m.live && !m.down && rest > 0.0 {
        flair::glow(p, r, s.round, hue, 0.55 * m.hover);
    }
    let edge = if !m.live { 0.08 * rest } else { (if m.on { 0.55 } else { 0.10 * rest } + 0.4 * m.hover).min(0.8) };
    p.rect(r, s.round, mix(back, hue, k), Stroke::new(1.0, mix(back, hue, edge)), StrokeKind::Inside);
    let up = if m.down || !s.wrap { 0.0 } else { m.hover };
    // Couleurs fixes : seul le fond s'anime, l'icône n'est dessinée qu'une fois.
    art::paint(p, r.center() - vec2(0.0, up), s.icon, art::of(c), th, mix(back, hue, 0.27), th.bright, if m.live { 1.0 } else { 0.35 });
}

fn separator(p: &egui::Painter, r: Rect, th: &Theme, hover: f32) {
    let (w, h) = (1.0 + hover, r.height().max(r.width()) * 0.56);
    let line = Rect::from_center_size(r.center(), if r.width() > r.height() { vec2(h, w) } else { vec2(w, h) });
    p.rect_filled(line, 1.0, mix(mix(th.deep, th.text, 0.24), th.accent, hover));
}

/// Contour en tirets d'un endroit où l'on peut déposer.
fn dashes(p: &egui::Painter, r: Rect, round: f32, st: Stroke) {
    let i = r.shrink(round);
    let corners = [(i.right_bottom(), 0.0f32), (i.left_bottom(), 1.0), (i.left_top(), 2.0), (i.right_top(), 3.0)];
    let mut v: Vec<Pos2> = corners.iter().flat_map(|&(c, q)| (0..=6).map(move |k| c + round * Vec2::angled((q + k as f32 / 6.0) * std::f32::consts::FRAC_PI_2))).collect();
    v.push(v[0]);
    p.extend(egui::Shape::dashed_line(&v, st, 5.0, 4.0));
}

/// Une ligne du petit menu.
fn entry(ui: &mut Ui, th: &Theme, icon: Art, text: &str) -> bool {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let g = ui.painter().layout_no_wrap(text.into(), font, th.text);
    let (r, re) = ui.allocate_exact_size(vec2((g.size().x + 56.0).max(ui.available_width()), 30.0), Sense::click());
    let hot = re.hovered();
    if hot {
        ui.painter().rect_filled(r, 6.0, th.cur);
    }
    let (ink, back) = if hot { (th.on_cur, th.cur) } else { (th.text, th.bg) };
    art::paint(ui.painter(), pos2(r.left() + 20.0, r.center().y), 19.0, icon, th, back, ink, 1.0);
    ui.painter().galley_with_override_text_color(pos2(r.left() + 38.0, r.center().y - g.size().y / 2.0), g, ink);
    if re.clicked() {
        ui.close();
    }
    re.clicked()
}

impl App {
    pub fn toolbar_shown(&self) -> bool {
        self.st.toolbar && visible(&self.st.pins)
    }

    /// Ce que la barre du haut laisse aux panneaux.
    pub fn below_toolbar(&self, full: Rect) -> Rect {
        if !self.toolbar_shown() && self.edit.is_none() {
            return full;
        }
        let h = layout(&self.st.pins, Pos2::ZERO, full.width() - LOGO - 8.0, BIG).1.y;
        full.with_min_y(full.top() + TOP + h + 3.0)
    }

    /// Largeur voulue par la petite barre au pied d'un panneau.
    pub fn foot_tools(&self, slot: usize) -> f32 {
        let w = layout(&self.st.feet[slot], Pos2::ZERO, f32::INFINITY, SMALL).1.x;
        if self.edit.is_some() { (w + 40.0).max(110.0) } else { w }
    }

    /// Écart entre les panneaux, s'il y a une barre au milieu.
    pub fn middle_tools(&self) -> Option<f32> {
        (self.edit.is_some() || visible(&self.st.middle)).then_some(MIDDLE)
    }

    pub fn foot_shown(&self, slot: usize) -> bool {
        visible(&self.st.feet[slot])
    }

    /// Dessine les barres, par-dessus les panneaux : `area` est ce qu'ils occupent.
    pub fn toolbars(&mut self, ui: &mut Ui, full: Rect, area: Rect, rects: [Rect; 2]) {
        let th = self.th.clone();
        let id = egui::Id::unique("barre-outils");
        let editing = self.edit.is_some();
        let strip = full.with_max_y(area.top());
        // En rangeant, tous les pieds se montrent, même sous un terminal.
        let foot = |s: usize| rects[s].with_min_y(rects[s].bottom() - crate::panel::FOOT_H);
        let own = [0, 1].map(|s| self.panels[s].tools.take());
        let feet = [0, 1].map(|s| own[s].or_else(|| editing.then(|| crate::panel::tools_at(foot(s), foot(s).right() - 12.0, self.foot_tools(s)))));
        let between = Rect::from_min_max(pos2(rects[0].right(), area.top() + crate::panel::TABS_H), pos2(rects[1].left(), rects[0].bottom()));
        let zones: [Option<Rect>; ZONES] = [
            (strip.height() > 0.0).then(|| Rect::from_min_max(strip.min + vec2(LOGO, TOP), strip.max - vec2(8.0, 3.0))),
            feet[0],
            feet[1],
            self.middle_tools().map(|_| Rect::from_center_size(between.center(), vec2(TALL.tile, between.height() - 8.0))),
        ];
        if editing {
            // Les panneaux s'effacent et n'écoutent plus.
            ui.interact(full, id.with("voile"), Sense::click_and_drag());
            ui.painter().rect_filled(area, 0.0, alpha(th.deep, 0.62));
            for s in (0..2).filter(|s| own[*s].is_none()) {
                ui.painter().rect_filled(foot(s).shrink(1.0), 7.0, th.deep);
            }
        }
        let place = |st: &mut State, z: usize| zones[z].map(|r| layout(list(st, z), r.min, if size(z).tall { r.height() } else { r.width() }, size(z)).0).unwrap_or_default();

        let (q, held) = ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_down()));
        let mut bin = false;
        if editing {
            bin = self.edit_card(ui, &th, area);
        }
        let mut save = false;
        let mut hand = self.edit.as_mut().and_then(|e| e.hand.take());
        if let Some(h) = &mut hand && let Some(q) = q.filter(|_| held) {
            let near = |z: &usize| zones[*z].is_some_and(|r| r.expand2(vec2(12.0, 6.0)).contains(q));
            if let Some(z) = (0..ZONES).find(near) {
                let (v, q) = lying(&place(&mut self.st, z), q, size(z));
                match h.at {
                    Some((was, i)) if was == z => {
                        let j = target(&v, i, q);
                        if j != i {
                            let l = list(&mut self.st, z);
                            let x = l.remove(i);
                            l.insert(j, x);
                            h.at = Some((z, j));
                        }
                    }
                    was => {
                        if let Some((o, i)) = was {
                            list(&mut self.st, o).remove(i);
                        }
                        let j = gap_at(&v, q);
                        list(&mut self.st, z).insert(j, h.name.clone());
                        h.at = Some((z, j));
                    }
                }
            }
        }
        // Lâché : ici, ou dans la case qui retire.
        if !held && let Some(h) = hand.take() {
            if bin && let Some((z, i)) = h.at {
                list(&mut self.st, z).remove(i);
            }
            save = true;
        }

        let (mut run, mut act) = (None, None);
        for (z, zone) in zones.iter().enumerate() {
            let Some(zone) = *zone else { continue };
            let s = size(z);
            if editing {
                let r = zone.expand2(if z == 0 { vec2(3.0, 2.0) } else if s.tall { vec2(2.0, 3.0) } else { vec2(4.0, 1.0) });
                let on = hand.as_ref().is_some_and(|h| h.at.is_some_and(|a| a.0 == z));
                ui.painter().rect_filled(r, s.round + 2.0, mix(th.deep, th.accent, if on { 0.16 } else { 0.05 }));
                dashes(ui.painter(), r, s.round + 2.0, Stroke::new(1.0, alpha(th.accent, if on { 0.95 } else { 0.5 })));
                if !visible(list(&mut self.st, z)) && !on && s.tall {
                    // Trop étroite pour un texte.
                    for d in [vec2(5.0, 0.0), vec2(0.0, 5.0)] {
                        ui.painter().line_segment([r.center() - d, r.center() + d], Stroke::new(1.5, th.dim));
                    }
                } else if !visible(list(&mut self.st, z)) && !on {
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, tr!("Drop icons here"), FontId::proportional(11.5), th.dim);
                }
            }
            let v = place(&mut self.st, z);
            // Le vide de la barre a aussi son menu.
            let back = (z == 0 && !editing).then(|| ui.interact(strip.with_min_x(zone.left()), id, Sense::click()));
            let mut seps = 0;
            for (i, slot) in v.iter().enumerate() {
                let Some(slot) = *slot else { continue };
                let name = list(&mut self.st, z)[i].clone();
                let c = Cmd::named(&name);
                seps += usize::from(c.is_none());
                let key = id.with((z, if c.is_some() { name.as_str() } else { SEP }, if c.is_some() { 0 } else { seps }));
                if hand.as_ref().is_some_and(|h| h.at == Some((z, i))) {
                    // La place l'attend ; lui suit la souris.
                    ui.painter().rect_filled(slot, s.round, alpha(th.accent, 0.22));
                    ui.ctx().animate_value_with_time(key.with("x"), if s.tall { slot.top() } else { slot.left() }, 0.0);
                    continue;
                }
                // En rangeant, les voisins glissent vers leur nouvelle place.
                let x = ui.ctx().animate_value_with_time(key.with("x"), if s.tall { slot.top() } else { slot.left() }, if editing { 0.12 } else { 0.0 });
                let r = Rect::from_min_size(if s.tall { pos2(slot.left(), x) } else { pos2(x, slot.top()) }, slot.size());
                let re = ui.interact(slot, key, if editing { Sense::drag() } else { Sense::click() });
                let hover = ui.ctx().animate_bool_with_time(key.with("survol"), re.hovered() && hand.is_none(), 0.1);
                if editing {
                    match c {
                        Some(c) => tile(ui.painter(), r, &th, c, s, &Mood { hover, down: false, on: false, live: true }),
                        None => separator(ui.painter(), r, &th, hover),
                    }
                    if re.contains_pointer() && hand.is_none() && ui.input(|i| i.pointer.primary_pressed()) && let Some(q) = q {
                        hand = Some(Hand { name, from: q - slot.min, at: Some((z, i)) });
                    }
                    let re = re.on_hover_cursor(egui::CursorIcon::Grab);
                    if let Some(c) = c.filter(|_| hand.is_none()) {
                        re.on_hover_text(c.label());
                    }
                    continue;
                }
                self.tool_menu(&th, &re, &v, z, Some(i), &mut act);
                let Some(c) = c else {
                    separator(ui.painter(), r, &th, 0.0);
                    continue;
                };
                // Au pied d'un panneau, c'est de lui qu'il s'agit.
                let was = self.focus;
                if let 1 | 2 = z {
                    self.focus = z - 1;
                }
                let (live, on) = (self.can(c), self.checked(c) == Some(true));
                self.focus = was;
                tile(ui.painter(), r, &th, c, s, &Mood { hover: if live { hover } else { 0.0 }, down: re.is_pointer_button_down_on(), on, live });
                if re.clicked() && live {
                    run = Some((z, c));
                }
                re.on_hover_ui(|ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        ui.label(egui::RichText::new(c.label()).color(th.bright));
                        if !c.keys().is_empty() {
                            ui.label(egui::RichText::new(c.keys()).color(th.dim));
                        }
                    });
                });
            }
            if let Some(b) = &back {
                self.tool_menu(&th, b, &v, z, None, &mut act);
            }
        }

        if let Some(h) = &hand && let Some(q) = q {
            // Au-dessus de tout, à la taille de la barre où il est.
            let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, id.with("main")));
            let s = size(h.at.map_or(0, |a| a.0));
            match Cmd::named(&h.name) {
                Some(c) => tile(&p, Rect::from_center_size(q - (h.from - Vec2::splat(16.0)).clamp(Vec2::splat(-8.0), Vec2::splat(8.0)), Vec2::splat(s.tile)), &th, c, Size { wrap: true, ..s }, &Mood { hover: 1.0, down: false, on: false, live: true }),
                None => separator(&p, Rect::from_center_size(q, if s.tall { vec2(s.tile, s.sep) } else { vec2(s.sep, s.tile) }), &th, 1.0),
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if let Some(e) = &mut self.edit {
            // Le séparateur pris dans la carte a pu y être mis à l'instant.
            if hand.is_some() {
                e.hand = hand;
            }
        }

        if act.is_some() {
            // L'icône dont c'est le menu peut disparaître à l'instant : le fermer d'ici.
            egui::Popup::close_all(ui.ctx());
        }
        match act {
            Some(Act::Split(z, i)) => {
                let l = list(&mut self.st, z);
                l.insert(i.min(l.len()), SEP.into());
            }
            Some(Act::Remove(z, i)) => drop(list(&mut self.st, z).remove(i)),
            Some(Act::Run(c)) => run = Some((0, c)),
            None => {}
        }
        if save || act.is_some() {
            if self.edit.is_none() {
                tidy(&mut self.st);
            }
            self.write_state();
            ui.ctx().request_repaint();
        }
        if let Some((z, c)) = run {
            if let 1 | 2 = z {
                self.set_focus(z - 1);
            }
            self.run(c);
            // L'effet se voit dès cette image, pas à la suivante.
            ui.ctx().request_discard("barre d'outils");
        }
    }

    pub fn end_edit(&mut self) {
        self.edit = None;
        tidy(&mut self.st);
        self.write_state();
        self.ctx.request_repaint();
    }

    /// La carte du mode rangement. Vrai si la souris est sur la case qui retire.
    fn edit_card(&mut self, ui: &Ui, th: &Theme, area: Rect) -> bool {
        let (mut bin, mut done, mut add) = (false, false, false);
        let holding = self.edit.as_ref().is_some_and(|e| e.hand.is_some());
        let mut grabbed = None;
        egui::Area::new(egui::Id::unique("ranger-barres")).order(egui::Order::Foreground).pivot(Align2::CENTER_CENTER).fixed_pos(area.center()).show(ui.ctx(), |ui| {
            egui::Frame::window(ui.style()).inner_margin(20).show(ui, |ui| {
                let w = 470f32.min(area.width() - 60.0);
                ui.set_width(w);
                flair::hero(ui, th, crate::icons::Icon::Pencil, th.accent, tr!("Arrange the toolbars"), tr!("Drag the icons to a dashed area: top, middle or foot of the panels"));
                let (row, _) = ui.allocate_exact_size(vec2(w, 54.0), Sense::hover());
                let half = (w - 12.0) / 2.0;
                let (a, b) = (Rect::from_min_size(row.min, vec2(half, 54.0)), Rect::from_min_size(row.min + vec2(half + 12.0, 0.0), vec2(half, 54.0)));
                let label = |ui: &Ui, r: Rect, s: &str, c| {
                    let g = crate::panel::elide(ui.painter(), s, FontId::proportional(13.0), c, r.width() - 62.0);
                    ui.painter().galley(pos2(r.left() + 50.0, r.center().y - g.size().y / 2.0), g, c);
                };
                // Un séparateur neuf, à prendre autant de fois qu'on veut.
                let re = ui.interact(a, ui.scope_id().with("trait"), Sense::drag()).on_hover_cursor(egui::CursorIcon::Grab);
                let k = ui.ctx().animate_bool_with_time(re.id, re.hovered(), flair::FAST);
                ui.painter().rect(a, 10.0, mix(th.bg, th.text, 0.05 + 0.05 * k), Stroke::new(1.0, mix(mix(th.bg, th.text, 0.14), th.accent, k)), StrokeKind::Inside);
                separator(ui.painter(), Rect::from_center_size(pos2(a.left() + 27.0, a.center().y), vec2(BIG.sep, BIG.tile)), th, 1.0);
                label(ui, a, tr!("Drag a separator"), th.text);
                if re.contains_pointer() && ui.input(|i| i.pointer.primary_pressed()) {
                    grabbed = Some(Hand { name: SEP.into(), from: Vec2::ZERO, at: None });
                }
                bin = holding && ui.input(|i| i.pointer.interact_pos()).is_some_and(|q| b.contains(q));
                ui.painter().rect_filled(b, 10.0, mix(th.bg, th.red, if bin { 0.3 } else if holding { 0.12 } else { 0.05 }));
                dashes(ui.painter(), b, 10.0, Stroke::new(1.0, alpha(th.red, if bin { 1.0 } else if holding { 0.7 } else { 0.35 })));
                art::paint(ui.painter(), pos2(b.left() + 27.0, b.center().y), 21.0, art::of(Cmd::Trash), th, th.bg, th.text, 1.0);
                label(ui, b, tr!("Drop here to remove"), if holding { th.bright } else { th.dim });
                flair::rule(ui, th);
                ui.allocate_ui_with_layout(vec2(w, 32.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    done = flair::primary(ui, th, tr!("Done"), th.accent, true).clicked();
                    add = flair::quiet(ui, th, tr!("Add a command…")).clicked();
                });
            });
        });
        if let Some(e) = &mut self.edit && grabbed.is_some() {
            e.hand = grabbed;
        }
        if done {
            self.end_edit();
        }
        if add {
            self.run(Cmd::Palette);
        }
        bin
    }

    fn tool_menu(&self, th: &Theme, re: &egui::Response, v: &[Option<Rect>], z: usize, i: Option<usize>, act: &mut Option<Act>) {
        // Là où le menu s'est ouvert, pas là où est la souris ensuite.
        let spot = re.id.with("clic");
        if re.secondary_clicked() && let Some(q) = re.interact_pointer_pos() {
            re.ctx.data_mut(|d| d.insert_temp(spot, q));
        }
        re.context_menu(|ui| {
            ui.set_width(ui.available_width().min(270.0));
            ui.spacing_mut().item_spacing.y = 0.0;
            if entry(ui, th, art::of(Cmd::Arrange), Cmd::Arrange.label()) {
                *act = Some(Act::Run(Cmd::Arrange));
            }
            if entry(ui, th, (Base::Ribbon, Family::Show, Some((Badge::Plus, Family::Create))), tr!("Add a command…")) {
                *act = Some(Act::Run(Cmd::Palette));
            }
            if entry(ui, th, (Base::Even, Family::Go, None), tr!("Put a separator here")) {
                let q = ui.data(|d| d.get_temp::<Pos2>(spot)).unwrap_or(re.rect.right_center());
                let (v, q) = lying(v, q, size(z));
                *act = Some(Act::Split(z, gap_at(&v, q)));
            }
            if let Some(i) = i && entry(ui, th, (Base::Pin, Family::Remove, Some((Badge::Cross, Family::Change))), tr!("Remove from the toolbar")) {
                *act = Some(Act::Remove(z, i));
            }
            if z == 0 && entry(ui, th, (Base::EyeOff, Family::Show, None), tr!("Hide the toolbar")) {
                *act = Some(Act::Run(Cmd::Toolbar));
            }
        });
    }
}

#[derive(Clone, Copy)]
enum Act {
    Split(usize, usize),
    Remove(usize, usize),
    Run(Cmd),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pins(s: &str) -> Vec<String> {
        s.split(' ').map(String::from).collect()
    }

    #[test]
    fn epingler_et_retirer() {
        let mut st = State { toolbar: false, ..Default::default() };
        toggle(&mut st, Cmd::Copy);
        assert!(st.toolbar && visible(&st.pins));
        // Rangée au pied d'un panneau, elle est toujours épinglée ; la retirer
        // emporte les séparateurs qui restent seuls.
        st.feet[1] = vec![SEP.into(), st.pins.remove(0)];
        assert!(pinned(&st, Cmd::Copy));
        toggle(&mut st, Cmd::Copy);
        assert!(!pinned(&st, Cmd::Copy) && st.feet[1].is_empty() && st.pins.is_empty());
    }

    #[test]
    fn places() {
        // Un nom inconnu ne prend pas de place ; la deuxième ligne commence au besoin.
        let v = pins("Copy - Inconnue Move Trash");
        let (r, h) = layout(&v, pos2(0.0, 0.0), 1000.0, BIG);
        assert_eq!(r.iter().map(|r| r.map(|r| r.left())).collect::<Vec<_>>(), [Some(0.0), Some(36.0), None, Some(53.0), Some(89.0)]);
        assert_eq!(h, vec2(121.0, 32.0));
        let (r, h) = layout(&v, pos2(0.0, 0.0), 90.0, BIG);
        assert_eq!((r[4].unwrap().left(), h.y), (0.0, 68.0));
        // Au pied d'un panneau, une seule ligne.
        assert!(layout(&v, pos2(0.0, 0.0), 40.0, SMALL).0[4].is_none());
    }

    #[test]
    fn glisser() {
        let mut v = pins("- Copy Move");
        let q = pos2(35.0, 20.0);
        // Le trait passe derrière l'icône une fois son milieu franchi, et y reste.
        let r = layout(&v, pos2(0.0, 0.0), 500.0, BIG).0;
        assert_eq!(target(&r, 0, pos2(32.0, 20.0)), 0);
        assert_eq!(target(&r, 0, q), 1);
        v.swap(0, 1);
        assert_eq!(target(&layout(&v, pos2(0.0, 0.0), 500.0, BIG).0, 1, q), 1);
        assert_eq!(target(&r, 2, pos2(2.0, 20.0)), 0);
        // Un séparateur va dans l'intervalle le plus proche.
        let r = layout(&pins("Copy Move"), pos2(0.0, 0.0), 500.0, BIG).0;
        assert_eq!([3.0, 30.0, 40.0, 60.0, 300.0].map(|x| gap_at(&r, pos2(x, 20.0))), [0, 1, 1, 2, 2]);
    }

    #[test]
    fn barre_verticale() {
        let v = pins("Copy - Move");
        let (r, used) = layout(&v, pos2(10.0, 50.0), 500.0, TALL);
        let r0 = r[0].unwrap();
        assert_eq!((r0.min, r[1].unwrap().top(), r[2].unwrap().left()), (pos2(10.0, 50.0), 81.0, 10.0));
        assert_eq!(used, vec2(28.0, 73.0));
        // Vers le bas, on passe les suivants ; de côté, rien ne change.
        let go = |q| {
            let (v, q) = lying(&r, q, TALL);
            target(&v, 0, q)
        };
        assert_eq!([go(pos2(24.0, 115.0)), go(pos2(24.0, 60.0))], [2, 0]);
    }
}
