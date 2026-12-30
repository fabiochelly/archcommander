//! Pièces des boîtes de dialogue : dégradés, halos, en-tête, bouton
//! principal, interrupteurs. Rien ne s'anime plus de 160 ms, et la saisie
//! n'attend jamais une animation.

use crate::icons::Icon;
use crate::theme::{alpha, mix, Theme};
use i18n::tr;
use egui::epaint::{RectShape, Shadow};
use egui::{pos2, vec2, Align2, Color32, ColorImage, CornerRadius, FontFamily, FontId, Id, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub const FAST: f32 = 0.16;

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("ui-bold".into()))
}
pub fn semi(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("ui-semibold".into()))
}

/// Rampe blanche de gauche à droite : l'opacité fait le mélange, donc une
/// seule texture sert à tous les dégradés, même animés.
fn ramp(p: &Painter) -> egui::TextureId {
    let c = p.ctx().data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<Option<TextureHandle>>>>(Id::unique("rampe")).clone());
    let mut t = c.lock().unwrap();
    t.get_or_insert_with(|| {
        let v = (0..256).map(|i| Color32::from_white_alpha(i as u8)).collect();
        p.ctx().load_texture("rampe", ColorImage::new([256, 1], v), TextureOptions::LINEAR)
    })
    .id()
}

/// Rectangle arrondi, de `a` (à gauche) à `b` (à droite).
pub fn gradient(p: &Painter, r: Rect, radius: f32, a: Color32, b: Color32) {
    p.rect_filled(r, radius, a);
    let uv = Rect::from_min_max(pos2(0.002, 0.0), pos2(0.998, 1.0));
    p.add(RectShape::filled(r, CornerRadius::same(radius as u8), b).with_texture(ramp(p), uv));
}

pub fn glow(p: &Painter, r: Rect, radius: f32, c: Color32, k: f32) {
    if k > 0.01 {
        p.add(Shadow { offset: [0, 3], blur: 22, spread: 0, color: alpha(c, 0.42 * k) }.as_shape(r, CornerRadius::same(radius as u8)));
    }
}

/// Seconde couleur d'un dégradé : une voisine dans les couleurs du thème.
pub fn partner(c: Color32, th: &Theme) -> Color32 {
    if c == th.red || c == th.yellow { mix(c, th.orange, 0.8) } else if c == th.orange { mix(c, th.red, 0.6) } else if c == th.green { mix(c, th.cyan, 0.8) } else if c == th.cyan { mix(c, th.accent, 0.7) } else if c == th.magenta { mix(c, th.accent, 0.7) } else { mix(c, th.magenta, 0.6) }
}

pub fn on(c: Color32, th: &Theme) -> Color32 {
    if crate::theme::luminance(c) > 0.3 { mix(th.deep, Color32::BLACK, 0.4) } else { Color32::WHITE }
}

/// La couleur, rapprochée de `toward` juste assez pour se lire sur `back` (3:1, WCAG).
pub fn legible(c: Color32, back: Color32, toward: Color32) -> Color32 {
    let l = crate::theme::luminance(back);
    let ok = |c| {
        let x = crate::theme::luminance(c);
        (x.max(l) + 0.05) / (x.min(l) + 0.05) >= 3.0
    };
    (0..=10).map(|i| mix(c, toward, i as f32 / 10.0)).find(|c| ok(*c)).unwrap_or(toward)
}

/// Icône d'une seule couleur, à la taille voulue.
pub fn symbol(p: &Painter, c: Pos2, icon: Icon, size: f32, ink: Color32) {
    type Cache = Arc<Mutex<HashMap<(usize, usize, Color32), TextureHandle>>>;
    let ppp = p.pixels_per_point();
    let px = (size * ppp).round().max(1.0) as usize;
    let cache = p.ctx().data_mut(|d| d.get_temp_mut_or_default::<Cache>(Id::unique("symboles")).clone());
    let mut m = cache.lock().unwrap();
    let t = m.entry((icon as usize, px, ink)).or_insert_with(|| p.ctx().load_texture("symbole", ColorImage::new([px, px], crate::icons::mono(icon, ink, px)), TextureOptions::LINEAR));
    let min = pos2((c.x * ppp - px as f32 / 2.0).round() / ppp, (c.y * ppp - px as f32 / 2.0).round() / ppp);
    p.image(t.id(), Rect::from_min_size(min, egui::Vec2::splat(px as f32 / ppp)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
}

/// En-tête : l'icône sur une tuile lumineuse, le titre et une ligne d'appoint.
pub fn hero(ui: &mut Ui, th: &Theme, icon: Icon, c: Color32, title: &str, sub: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    let p = ui.painter();
    // Lueur d'ambiance derrière la tuile, dans la limite de la boîte.
    let tile = Rect::from_min_size(r.min + vec2(0.0, 2.0), vec2(44.0, 44.0));
    glow(p, tile, 13.0, c, 1.0);
    gradient(p, tile, 13.0, c, partner(c, th));
    p.rect_stroke(tile, 13.0, Stroke::new(1.0, Color32::from_white_alpha(46)), StrokeKind::Inside);
    symbol(p, tile.center(), icon, 24.0, on(c, th));
    let (x, w) = (tile.right() + 15.0, r.width() - 62.0);
    let y = if sub.is_empty() { r.center().y } else { r.top() + 16.0 };
    let g = crate::panel::elide(p, title, semi(17.0), th.bright, w);
    p.galley(pos2(x, y - g.size().y / 2.0), g, th.bright);
    if !sub.is_empty() {
        let g = crate::panel::elide(p, sub, FontId::proportional(12.5), th.dim, w);
        p.galley(pos2(x, r.top() + 36.0 - g.size().y / 2.0), g, th.dim);
    }
    ui.add_space(gap(ui));
}

/// Entre deux groupes, et entre deux éléments d'un même groupe.
pub fn gap(ui: &Ui) -> f32 {
    if ui.ctx().content_rect().height() < 760.0 { 14.0 } else { 24.0 }
}
pub const NEAR: f32 = 10.0;

/// Nom d'un groupe.
pub fn section(ui: &mut Ui, th: &Theme, name: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, name, semi(11.0), th.dim);
    ui.add_space(NEAR);
}

/// Filet qui sépare les réglages des boutons.
pub fn rule(ui: &mut Ui, th: &Theme) {
    ui.add_space(gap(ui));
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, mix(th.bg, th.text, 0.12)));
    ui.add_space(18.0);
}

/// Bouton principal.
pub fn primary(ui: &mut Ui, th: &Theme, text: &str, c: Color32, enabled: bool) -> Response {
    let ink = if enabled { on(c, th) } else { th.dim };
    let g = ui.painter().layout_no_wrap(text.into(), semi(13.5), ink);
    let (r, re) = ui.allocate_exact_size(vec2((g.size().x + 40.0).max(112.0), 32.0), if enabled { Sense::click() } else { Sense::hover() });
    let k = ui.ctx().animate_bool_with_time(re.id.with("survol"), re.hovered() && enabled, FAST);
    let p = ui.painter();
    if enabled {
        glow(p, r, 9.0, c, 0.45 + 0.55 * k);
        let up = |x: Color32| mix(x, Color32::WHITE, 0.10 * k);
        gradient(p, r, 9.0, up(c), up(partner(c, th)));
        p.rect_stroke(r, 9.0, Stroke::new(1.0, Color32::from_white_alpha(40)), StrokeKind::Inside);
    } else {
        p.rect_filled(r, 9.0, mix(th.bg, th.text, 0.09));
    }
    if re.has_focus() {
        p.rect_stroke(r.expand(3.0), 12.0, Stroke::new(1.5, c), StrokeKind::Inside);
    }
    p.galley(r.center() - g.size() / 2.0, g, ink);
    re
}

pub fn quiet(ui: &mut Ui, th: &Theme, text: &str) -> Response {
    let g = ui.painter().layout_no_wrap(text.into(), FontId::proportional(13.5), th.text);
    let (r, re) = ui.allocate_exact_size(vec2((g.size().x + 32.0).max(84.0), 32.0), Sense::click());
    let k = ui.ctx().animate_bool_with_time(re.id.with("survol"), re.hovered(), FAST);
    ui.painter().rect(r, 9.0, mix(th.bg, th.text, 0.07 + 0.09 * k), Stroke::new(1.0, mix(th.bg, th.text, if re.has_focus() { 0.5 } else { 0.15 })), StrokeKind::Inside);
    ui.painter().galley(r.center() - g.size() / 2.0, g, th.text);
    re
}

/// Ligne entière cliquable, avec un interrupteur à droite.
pub fn switch(ui: &mut Ui, th: &Theme, on: &mut bool, title: &str, sub: &str, c: Color32) {
    let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click());
    if re.clicked() {
        *on = !*on;
    }
    let (k, h) = (ui.ctx().animate_bool_with_time(re.id, *on, FAST), ui.ctx().animate_bool_with_time(re.id.with("survol"), re.hovered(), FAST));
    let p = ui.painter();
    p.rect(r, 10.0, mix(mix(th.bg, th.text, 0.045 + 0.035 * h), c, 0.08 * k), Stroke::new(1.0, mix(mix(th.bg, th.text, 0.12), c, 0.45 * k)), StrokeKind::Inside);
    let w = r.width() - 80.0;
    for (s, f, col, y) in [(title, FontId::proportional(13.5), th.bright, 20.0), (sub, FontId::proportional(11.5), th.dim, 39.0)] {
        let g = crate::panel::elide(p, s, f, col, w);
        p.galley(pos2(r.left() + 18.0, r.top() + y - g.size().y / 2.0), g, col);
    }
    let t = Rect::from_center_size(pos2(r.right() - 37.0, r.center().y), vec2(38.0, 21.0));
    p.rect_filled(t, 10.5, mix(mix(th.bg, th.text, 0.22), c, k));
    p.circle_filled(pos2(egui::lerp(t.left() + 10.5..=t.right() - 10.5, k), t.center().y), 7.5, mix(th.text, Color32::WHITE, 0.4 + 0.6 * k));
}

/// Jauge fine et animée (0 à 1).
pub fn gauge(ui: &Ui, r: Rect, th: &Theme, name: &str, v: f32, c: Color32) {
    let p = ui.painter();
    p.text(r.left_center(), Align2::LEFT_CENTER, name, FontId::proportional(11.5), th.dim);
    let b = Rect::from_min_max(pos2(r.left() + 76.0, r.center().y - 2.5), pos2(r.right(), r.center().y + 2.5));
    p.rect_filled(b, 2.5, mix(th.bg, th.text, 0.13));
    let v = ui.ctx().animate_value_with_time(egui::Id::unique("jauge").with(name), v, FAST);
    if v > 0.02 {
        gradient(p, Rect::from_min_size(b.min, vec2((b.width() * v).max(5.0), 5.0)), 2.5, c, partner(c, th));
    }
}

/// Choix d'un cran sur une piste ; `low` : premier cran permis.
pub fn notches(ui: &mut Ui, th: &Theme, cur: &mut u8, names: &[&str], low: u8, enabled: bool, c: Color32) {
    let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let n = names.len();
    let (a, b, y) = (r.left() + 26.0, r.right() - 30.0, r.top() + 13.0);
    let at = |i: f32| egui::lerp(a..=b, i / (n - 1) as f32);
    if let Some(q) = re.interact_pointer_pos().filter(|_| enabled) {
        *cur = (((q.x - a) / (b - a) * (n - 1) as f32).round().max(low as f32) as u8).min(n as u8 - 1);
    }
    let shown = if enabled { (*cur).max(low) } else { 0 };
    let x = at(ui.ctx().animate_value_with_time(re.id, shown as f32, 0.12));
    let h = ui.ctx().animate_bool_with_time(re.id.with("survol"), enabled && (re.hovered() || re.dragged()), FAST);
    let p = ui.painter();
    let track = Rect::from_min_max(pos2(a - 3.0, y - 3.0), pos2(b + 3.0, y + 3.0));
    p.rect_filled(track, 3.0, mix(th.bg, th.text, 0.14));
    if enabled {
        gradient(p, track.with_max_x(x), 3.0, c, partner(c, th));
    }
    for (i, s) in names.iter().enumerate() {
        let can = enabled && i as u8 >= low;
        let sel = shown == i as u8;
        let q = pos2(at(i as f32), y);
        p.circle_filled(q, 2.0, if q.x <= x && enabled { alpha(Color32::WHITE, 0.7) } else { mix(th.bg, th.text, 0.35) });
        let col = if sel { th.bright } else if can { th.dim } else { mix(th.bg, th.dim, 0.45) };
        p.text(pos2(q.x, r.top() + 40.0), Align2::CENTER_CENTER, s, if sel { semi(12.0) } else { FontId::proportional(12.0) }, col);
    }
    if enabled {
        let k = Rect::from_center_size(pos2(x, y), egui::Vec2::splat(17.0 + 3.0 * h));
        glow(p, k, k.width() / 2.0, partner(c, th), 0.8 + 0.2 * h);
        p.circle_filled(k.center(), k.width() / 2.0, Color32::WHITE);
        p.circle_filled(k.center(), k.width() / 2.0 - 4.5, partner(c, th));
    }
}

/// Carte d'un choix parmi quelques-uns.
pub fn card(ui: &mut Ui, th: &Theme, size: egui::Vec2, title: &str, sub: &str, c: Color32, sel: bool) -> Response {
    let (r, re) = ui.allocate_exact_size(size, Sense::click());
    let (s, h) = (ui.ctx().animate_bool_with_time(re.id, sel, FAST), ui.ctx().animate_bool_with_time(re.id.with("survol"), re.hovered(), FAST));
    let p = ui.painter();
    let r = r.translate(vec2(0.0, -2.0 * s.max(h)));
    glow(p, r, 12.0, c, s * 0.9);
    gradient(p, r, 12.0, mix(mix(th.bg, th.text, 0.05), c, 0.05 * h + 0.24 * s), mix(mix(th.bg, th.text, 0.05), partner(c, th), 0.10 * h + 0.30 * s));
    p.rect_stroke(r, 12.0, Stroke::new(1.0 + 0.5 * s, mix(mix(th.bg, th.text, 0.13 + 0.12 * h), c, s)), StrokeKind::Inside);
    p.text(pos2(r.center().x, r.center().y - 11.0), Align2::CENTER_CENTER, title, bold(16.0), mix(mix(th.text, c, 0.25 + 0.45 * h), mix(c, Color32::WHITE, 0.35), s));
    p.text(pos2(r.center().x, r.center().y + 14.0), Align2::CENTER_CENTER, sub, FontId::proportional(11.0), mix(th.dim, th.bright, 0.6 * s));
    re
}

/// Champ de saisie avec son icône et son nom ; s'éclaire quand on y écrit.
/// `fresh` : à l'ouverture, ce qu'il faut présélectionner.
/// `id` fixe : la frappe ne saute jamais, quoi qu'il bouge autour.
pub fn input(ui: &mut Ui, th: &Theme, width: f32, id: &str, icon: Icon, name: &str, text: &mut String, hint: &str, fresh: Option<(usize, usize)>, c: Color32) {
    entry(ui, th, width, id, icon, name, text, hint, fresh, c, false, false);
}

/// Le même pour un chemin, avec « Parcourir » : rend vrai quand on y clique.
pub fn path(ui: &mut Ui, th: &Theme, width: f32, id: &str, icon: Icon, name: &str, text: &mut String, hint: &str, fresh: Option<(usize, usize)>, c: Color32) -> bool {
    entry(ui, th, width, id, icon, name, text, hint, fresh, c, false, true)
}

/// Petit bouton « Parcourir », calé à droite de `r`. Tab passe son chemin.
fn browse_in(ui: &Ui, th: &Theme, id: Id, r: Rect) -> (Rect, bool) {
    let g = ui.painter().layout_no_wrap(tr!("Browse…").into(), FontId::proportional(12.5), th.text);
    let b = Rect::from_min_max(pos2(r.right() - g.size().x - 24.0, r.top()), r.max);
    let re = ui.interact(b, id.with("parcourir"), Sense::CLICK);
    let k = ui.ctx().animate_bool_with_time(re.id.with("survol"), re.hovered(), FAST);
    ui.painter().rect(b, 7.0, mix(th.bg, th.text, 0.08 + 0.09 * k), Stroke::new(1.0, mix(th.bg, th.text, 0.16)), StrokeKind::Inside);
    ui.painter().galley(b.center() - g.size() / 2.0, g, th.text);
    (b, re.clicked())
}

/// Champ simple suivi de « Parcourir ».
pub fn beside(ui: &mut Ui, th: &Theme, field: impl FnOnce(&mut Ui) -> Response) -> (Response, bool) {
    let all = ui.available_rect_before_wrap();
    let w = ui.painter().layout_no_wrap(tr!("Browse…").into(), FontId::proportional(12.5), th.text).size().x + 24.0;
    let re = ui.scope(|ui| {
        ui.set_max_width(all.width() - w - NEAR);
        field(ui)
    }).inner;
    let at = re.rect;
    let (_, go) = browse_in(ui, th, re.id, Rect::from_min_max(at.min, pos2(all.right(), at.bottom())));
    (re, go)
}

/// Le même, dont la frappe est masquée.
pub fn secret(ui: &mut Ui, th: &Theme, width: f32, id: &str, icon: Icon, name: &str, text: &mut String, hint: &str, c: Color32) {
    entry(ui, th, width, id, icon, name, text, hint, None, c, true, false);
}

fn entry(ui: &mut Ui, th: &Theme, width: f32, id: &str, icon: Icon, name: &str, text: &mut String, hint: &str, fresh: Option<(usize, usize)>, c: Color32, masked: bool, browse: bool) -> bool {
    let id = Id::unique(id);
    let (r, re) = ui.allocate_exact_size(vec2(width, 58.0), Sense::hover());
    // Le cadre ne prend pas le focus : Tab va droit au champ suivant.
    let pressed = re.contains_pointer() && ui.input(|i| i.pointer.primary_pressed());
    let k = ui.ctx().animate_bool_with_time(id.with("actif"), ui.memory(|m| m.has_focus(id)), FAST);
    let p = ui.painter();
    glow(p, r, 11.0, c, 0.45 * k);
    p.rect(r, 11.0, mix(th.deep, c, 0.05 * k), Stroke::new(1.0 + 0.4 * k, mix(mix(th.bg, th.text, 0.16), c, k)), StrokeKind::Inside);
    symbol(p, pos2(r.left() + 23.0, r.center().y), icon, 19.0, if k > 0.5 || !text.is_empty() { c } else { th.dim });
    p.text(pos2(r.left() + 44.0, r.top() + 17.0), Align2::LEFT_CENTER, name, FontId::proportional(11.0), mix(th.dim, c, k));
    let (end, go) = if browse {
        let (b, go) = browse_in(ui, th, id, Rect::from_center_size(r.center(), vec2(r.width() - 24.0, 30.0)));
        (b.left(), go)
    } else {
        (r.right(), false)
    };
    let er = Rect::from_min_max(pos2(r.left() + 44.0, r.top() + 26.0), pos2(end - 14.0, r.bottom() - 8.0));
    let hint = egui::RichText::new(hint).color(mix(th.bg, th.dim, 0.65));
    // Entrée valide la boîte sans faire perdre la main au champ.
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(er));
    let e = inner.add(egui::TextEdit::singleline(text).id(id).return_key(None).password(masked).frame(egui::Frame::NONE).hint_text(hint).margin(egui::Margin::ZERO).desired_width(er.width()).align(Align2::LEFT_CENTER));
    if let Some((a, b)) = fresh {
        crate::panel::select_text(ui.ctx(), id, a, b);
    }
    if fresh.is_some() || (pressed && !go && !e.has_focus()) {
        e.request_focus();
    }
    go
}

/// Option à bascule, en pastille.
pub fn chip(ui: &mut Ui, th: &Theme, on: &mut bool, text: &str, enabled: bool, c: Color32) {
    let f = FontId::proportional(12.5);
    let w = ui.painter().layout_no_wrap(text.into(), f.clone(), c).size().x + 40.0;
    let (r, re) = ui.allocate_exact_size(vec2(w, 27.0), if enabled { Sense::click() } else { Sense::hover() });
    if re.clicked() {
        *on = !*on;
    }
    let (k, h) = (ui.ctx().animate_bool_with_time(re.id, *on && enabled, FAST), ui.ctx().animate_bool_with_time(re.id.with("survol"), re.hovered() && enabled, FAST));
    let p = ui.painter();
    p.rect(r, 13.5, mix(mix(th.bg, th.text, 0.05 + 0.05 * h), c, 0.26 * k), Stroke::new(1.0, mix(mix(th.bg, th.text, 0.14 + 0.1 * h), c, 0.8 * k)), StrokeKind::Inside);
    let d = pos2(r.left() + 15.0, r.center().y);
    p.circle(d, 3.5 + 0.8 * k, if k > 0.0 { alpha(c, k) } else { Color32::TRANSPARENT }, Stroke::new(1.2, mix(mix(th.bg, th.dim, 0.8), c, k)));
    let ink = if enabled { mix(th.text, th.bright, k) } else { mix(th.bg, th.dim, 0.5) };
    p.text(pos2(r.left() + 27.0, r.center().y), Align2::LEFT_CENTER, text, f, ink);
}

/// Lueur qui parcourt une ligne tant qu'un travail est en cours.
pub fn sweep(ui: &Ui, r: Rect, c: Color32, th: &Theme) {
    let t = ui.input(|i| i.time) as f32;
    let x = (t * 0.9).fract() * 1.4 - 0.2;
    let w = r.width() * 0.32;
    let m = r.left() + r.width() * x;
    let p = ui.painter().with_clip_rect(r);
    let clear = Color32::TRANSPARENT;
    gradient(&p, Rect::from_min_max(pos2(m - w, r.top()), pos2(m, r.bottom())), 0.0, clear, partner(c, th));
}
