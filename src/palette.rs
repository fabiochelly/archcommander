//! Palette de commandes (F1, Ctrl+P) et gestion des dossiers favoris.

use i18n::tr;
use crate::app::{App, Do};
use crate::art::{self, Art, Base};
use crate::cmd::{Cmd, Family, MENUS};
use crate::config::Bookmark;
use crate::flair;
use crate::fuzzy::Query;
use crate::icons::{self, Icon};
use crate::panel::elide;
use crate::theme::{alpha, mix, Theme};
use crate::util::tilde;
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{pos2, vec2, Align2, Color32, Context, FontId, Key, Rect, RichText, Sense, Stroke, StrokeKind, Ui};

const ROW: f32 = 34.0;

struct Item {
    name: String,
    /// Menu, ou chemin.
    soft: String,
    keys: String,
    /// Sans elle, un dossier.
    art: Option<Art>,
    run: Do,
}

pub struct Palette {
    text: String,
    cur: usize,
    fresh: bool,
    items: Vec<Item>,
    /// Lignes montrées, pour ce texte.
    list: Vec<usize>,
}

impl Palette {
    pub fn new(app: &App) -> Palette {
        let mut items = vec![];
        for c in Cmd::ALL.iter().copied().filter(|c| *c != Cmd::Palette) {
            let menu = MENUS.iter().find(|(_, v)| v.contains(&Some(c))).map_or("", |m| i18n::tr(m.0));
            items.push(Item { name: c.label().into(), soft: menu.into(), keys: c.keys().into(), art: Some(art::of(c)), run: Do::Cmd(c) });
        }
        // Les dernières choisies d'abord.
        items.sort_by_key(|i| app.st.recent.iter().position(|r| *r == i.name).unwrap_or(usize::MAX));
        for b in &app.st.bookmarks {
            let keys = if b.key.is_empty() { String::new() } else { format!("g {}", b.key) };
            items.push(Item { name: b.name.clone(), soft: tilde(&b.path), keys, art: None, run: Do::Go(b.path.clone()) });
        }
        for (n, p) in &app.st.slots {
            items.push(Item { name: tr!("Slot {n}"), soft: tilde(p), keys: n.clone(), art: None, run: Do::Go(p.clone()) });
        }
        for (s, p) in app.panels.iter().enumerate() {
            for (i, t) in p.tabs.iter().enumerate() {
                let side = if s == 0 { tr!("on the left") } else { tr!("on the right") };
                let here = s == app.focus && i == p.active;
                // Un groupe : chacun de ses terminaux, avec le nom du groupe.
                if let Some(g) = t.terms().filter(|g| g.many()) {
                    for (j, x) in g.shells().iter().enumerate().filter(|(j, _)| !here || *j != g.on()) {
                        items.push(Item { name: tr!("Tab {}", g.label(j)), soft: format!("{} · {side} · {}", t.title(), tilde(&x.dir)), keys: String::new(), art: Some((Base::Screen, Family::Go, None)), run: Do::Term(s, i, j) });
                    }
                    continue;
                }
                if here {
                    continue;
                }
                items.push(Item { name: tr!("Tab {}", t.title()), soft: format!("{side} · {}", tilde(&t.dir)), keys: String::new(), art: Some((Base::Tab, Family::Go, None)), run: Do::Tab(s, i) });
            }
        }
        let mut p = Palette { text: String::new(), cur: 0, fresh: true, items, list: vec![] };
        p.search();
        p
    }

    fn search(&mut self) {
        let q = Query::new(&self.text);
        self.cur = 0;
        if q.is_empty() {
            self.list = (0..self.items.len()).collect();
            return;
        }
        // Le nom compte plus que le menu ou le chemin.
        let mut v: Vec<(i32, usize)> = self.items.iter().enumerate().filter_map(|(i, x)| {
            let s = q.score(&x.name).map(|s| s + 100_000).or_else(|| q.score(&format!("{} {}", x.name, x.soft)))?;
            Some((s, i))
        }).collect();
        v.sort_by_key(|&(s, i)| (std::cmp::Reverse(s), i));
        self.list = v.into_iter().map(|x| x.1).collect();
    }
}

/// Texte sur une ligne, lettres trouvées en couleur.
fn lit(p: &egui::Painter, s: &str, q: &Query, f: FontId, ink: Color32, hit: Color32, w: f32) -> std::sync::Arc<egui::Galley> {
    let mut j = LayoutJob { wrap: TextWrapping { max_width: w.max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') }, ..Default::default() };
    let mut at = 0;
    for r in q.spans(s) {
        j.append(&s[at..r.start], 0.0, TextFormat::simple(f.clone(), ink));
        j.append(&s[r.clone()], 0.0, TextFormat::simple(f.clone(), hit));
        at = r.end;
    }
    j.append(&s[at..], 0.0, TextFormat::simple(f, ink));
    p.layout_job(j)
}

impl App {
    pub fn palette_ui(&mut self, ctx: &Context, th: &Theme, p: &mut Palette) -> bool {
        let screen = ctx.content_rect();
        let size = self.cfg.taille_police;
        let w = 640f32.min(screen.width() - 40.0);
        let fresh = std::mem::take(&mut p.fresh);
        let id = egui::Id::unique("palette");
        let area = egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, (screen.height() * 0.1).min(84.0)));
        let mut pick = None;
        let re = egui::Modal::new(id)
            .area(area)
            .backdrop_color(Color32::from_black_alpha(if th.dark { 90 } else { 45 }))
            .frame(egui::Frame::window(&ctx.global_style()).inner_margin(10))
            .show(ctx, |ui| {
                ui.set_width(w);
                let old = p.text.clone();
                flair::input(ui, th, w, "palette-texte", Icon::Search, tr!("Command, favorite or tab"), &mut p.text, tr!("a few letters are enough"), fresh.then_some((0, 0)), th.accent);
                let typed = p.text != old;
                if typed {
                    p.search();
                }
                let rows = (((screen.height() * 0.8 - 134.0) / ROW) as usize).clamp(3, 11);
                let n = p.list.len();
                // La touche qui ouvre la palette ne doit pas y agir.
                let key = |k| !fresh && ui.input(|i| i.key_pressed(k));
                let from = p.cur;
                if n > 0 {
                    if key(Key::ArrowDown) { p.cur = (p.cur + 1) % n }
                    if key(Key::ArrowUp) { p.cur = (p.cur + n - 1) % n }
                    if key(Key::PageDown) { p.cur = (p.cur + rows - 1).min(n - 1) }
                    if key(Key::PageUp) { p.cur = p.cur.saturating_sub(rows - 1) }
                    if key(Key::Enter) { pick = Some(p.cur) }
                }
                let mut pin = (n > 0 && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::D))).then_some(p.cur);
                let follow = p.cur != from || typed;
                let moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(8.0);
                let q = Query::new(&p.text);
                let h = rows as f32 * ROW;
                egui::ScrollArea::vertical().min_scrolled_height(h).max_height(h).auto_shrink([false, false]).show(ui, |ui| {
                    if n == 0 {
                        ui.add_space(24.0);
                        ui.vertical_centered(|ui| ui.label(RichText::new(tr!("Nothing like that")).color(th.dim)));
                    }
                    for (k, &i) in p.list.iter().enumerate() {
                        let x = &p.items[i];
                        let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                        if re.contains_pointer() && moved {
                            p.cur = k;
                        }
                        let hot = p.cur == k;
                        if hot && follow {
                            ui.scroll_to_rect(r, None);
                        }
                        if re.clicked() {
                            pick = Some(k);
                        }
                        if !ui.is_rect_visible(r) {
                            continue;
                        }
                        let pt = ui.painter();
                        if hot {
                            pt.rect_filled(r.shrink2(vec2(0.0, 1.0)), 7.0, th.cur);
                        }
                        let (main, soft) = if hot { (th.on_cur, mix(th.cur, th.on_cur, 0.78)) } else { (th.text, th.dim) };
                        let hit = if hot { mix(th.on_cur, th.yellow, 0.55) } else { th.accent };
                        let c = pos2(r.left() + 21.0, r.center().y);
                        let back = if hot { th.cur } else { th.bg };
                        match x.art {
                            Some(a) => art::paint(pt, c, 20.0, a, th, back, main, 1.0),
                            None => icons::paint(pt, c, Icon::Folder, th, 1.0),
                        }
                        // Au bout de la ligne : l'épingle, allumée si la commande est dans la barre.
                        let mut right = r.right() - 40.0;
                        if let Do::Cmd(cmd) = x.run {
                            let on = crate::toolbar::pinned(&self.st, cmd);
                            let b = Rect::from_center_size(pos2(r.right() - 20.0, c.y), vec2(26.0, 26.0));
                            let pr = ui.interact(b, re.id.with("épingle"), Sense::click());
                            if hot || on {
                                if pr.hovered() {
                                    pt.rect_filled(b, 7.0, mix(back, main, 0.2));
                                }
                                let ink = if on { flair::legible(cmd.family().color(th), back, main) } else if pr.hovered() { main } else { mix(back, soft, 0.75) };
                                art::draw(pt, b.center(), 17.0, (Base::Pin, cmd.family(), None), ink, Color32::TRANSPARENT, 1.0);
                            }
                            if pr.clicked() {
                                pin = Some(k);
                            }
                            pr.on_hover_text(if on { tr!("Remove from the toolbar  (Ctrl+D)") } else { tr!("Pin to the toolbar  (Ctrl+D)") });
                        }
                        if !x.keys.is_empty() {
                            let g = pt.layout_no_wrap(x.keys.clone(), FontId::proportional(size - 1.5), soft);
                            right -= g.size().x;
                            pt.galley(pos2(right, c.y - g.size().y / 2.0), g, soft);
                            right -= 16.0;
                        }
                        let left = r.left() + 42.0;
                        let g = lit(pt, &x.name, &q, FontId::proportional(size), main, hit, (right - left).max(40.0));
                        let end = left + g.size().x + 12.0;
                        pt.galley(pos2(left, c.y - g.size().y / 2.0), g, main);
                        if right - end > 40.0 {
                            // Sans le nom, ce sont ces lettres-là qui ont été trouvées.
                            let none = Query::new("");
                            let q = if q.score(&x.name).is_some() { &none } else { &q };
                            let g = lit(pt, &x.soft, q, FontId::proportional(size - 1.5), mix(if hot { th.cur } else { th.bg }, soft, 0.8), hit, right - end);
                            pt.galley(pos2(end, c.y - g.size().y / 2.0 + 0.5), g, soft);
                        }
                    }
                });
                ui.add_space(8.0);
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
                ui.painter().text(r.center(), Align2::CENTER_CENTER, tr!("Enter runs  ·  Ctrl+D pins to the toolbar"), FontId::proportional(size - 2.0), th.dim);
                if let Some(Do::Cmd(c)) = pin.and_then(|k| p.list.get(k)).map(|&i| &p.items[i].run) {
                    crate::toolbar::toggle(&mut self.st, *c);
                    self.write_state();
                    ui.ctx().request_repaint();
                }
            });
        if fresh {
            ctx.request_discard("palette ouverte");
        }
        if let Some(k) = pick {
            let x = &p.items[p.list[k]];
            if matches!(x.run, Do::Cmd(_)) {
                let r = &mut self.st.recent;
                r.retain(|n| *n != x.name);
                r.insert(0, x.name.clone());
                r.truncate(6);
            }
            self.act(x.run.clone());
            return false;
        }
        let again = !fresh && ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::P) || i.key_pressed(Key::F1));
        !(re.should_close() || again)
    }
}

/// Fenêtre de gestion des favoris.
#[derive(Default)]
pub struct Favs {
    cur: usize,
    /// En attente de la nouvelle lettre de cette ligne.
    wait: bool,
    /// Dernier retiré, et sa place.
    gone: Option<(usize, Bookmark)>,
    note: String,
    seen: bool,
}

/// Donne la touche `k` au favori `i` ; si elle est prise, les deux échangent
/// la leur. Rend le nom de l'autre.
pub fn set_key(v: &mut [Bookmark], i: usize, k: &str) -> Option<String> {
    let old = std::mem::replace(&mut v[i].key, k.into());
    let (_, o) = v.iter_mut().enumerate().find(|(j, b)| *j != i && !k.is_empty() && b.key == k)?;
    o.key = old;
    Some(o.name.clone())
}

fn small_button(ui: &Ui, th: &Theme, r: Rect, id: egui::Id, tip: &str) -> (bool, bool) {
    let re = ui.interact(r, id, Sense::click());
    if re.hovered() {
        ui.painter().rect_filled(r, 6.0, mix(th.bg, th.red, 0.3));
    }
    let out = (re.clicked(), re.hovered());
    re.on_hover_text(tip);
    out
}

impl App {
    pub fn favs_ui(&mut self, ctx: &Context, th: &Theme, f: &mut Favs) -> bool {
        const H: f32 = 40.0;
        let screen = ctx.content_rect();
        let size = self.cfg.taille_police;
        let fresh = !std::mem::replace(&mut f.seen, true);
        let mut saved = false;
        let mut done = false;
        let was_waiting = f.wait;
        // Lu d'avance : la boîte absorbe la touche.
        let esc = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut add = false;
        let here = self.tab().folder().map(|(_, d)| d.to_path_buf()).filter(|d| self.st.bookmarks.iter().all(|b| b.path != *d));
        let close = crate::dialogs::modal(ctx, th, 640.0, "#favoris", |ui| {
            let v = &mut self.st.bookmarks;
            let sub = tr!("Enter or click the letter to change it, Del to remove");
            flair::hero(ui, th, Icon::Place, th.accent, tr!("Favorite folders"), sub);
            ui.add_space(6.0);
            let n = v.len();
            f.cur = f.cur.min(n.saturating_sub(1));
            let from = f.cur;
            let mut out = None;
            let mut undo = false;
            if !fresh && n > 0 {
                if f.wait {
                    let (text, none, move_) = ui.input(|i| {
                        let t = i.events.iter().find_map(|e| if let egui::Event::Text(t) = e { t.chars().next() } else { None });
                        (t, i.key_pressed(Key::Backspace) || i.key_pressed(Key::Delete), i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowUp))
                    });
                    if let Some(c) = text {
                        if c.is_whitespace() || "+-,".contains(c) {
                            f.note = tr!("This key is already used in the favorites list: choose another one").into();
                        } else {
                            let me = v[f.cur].name.clone();
                            f.note = match set_key(v, f.cur, &c.to_string()) {
                                Some(o) => tr!("{c} belonged to “{o}”: the two swapped keys"),
                                None => tr!("“{me}”: g then {c}"),
                            };
                            (f.wait, saved) = (false, true);
                        }
                    } else if none {
                        set_key(v, f.cur, "");
                        f.note = tr!("“{}” no longer has a key", v[f.cur].name);
                        (f.wait, saved) = (false, true);
                    } else if move_ {
                        f.wait = false;
                    }
                }
                if !was_waiting {
                    ui.input(|i| {
                        if i.key_pressed(Key::ArrowDown) { f.cur = (f.cur + 1) % n }
                        if i.key_pressed(Key::ArrowUp) { f.cur = (f.cur + n - 1) % n }
                        if i.key_pressed(Key::Home) { f.cur = 0 }
                        if i.key_pressed(Key::End) { f.cur = n - 1 }
                        if i.key_pressed(Key::Enter) { f.wait = true }
                        if i.key_pressed(Key::Delete) { out = Some(f.cur) }
                    });
                }
            }
            let follow = f.cur != from;
            let room = (screen.height() - 340.0).max(H * 3.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            if n == 0 {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| ui.label(RichText::new(tr!("No favorites yet")).color(th.dim)));
                ui.add_space(20.0);
            }
            egui::ScrollArea::vertical().max_height((H * 11.0).min(room)).auto_shrink([false, true]).show(ui, |ui| {
                for (i, b) in v.iter().enumerate() {
                    let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), H), Sense::click());
                    let on = i == f.cur;
                    if on && follow {
                        ui.scroll_to_rect(r, None);
                    }
                    let r = r.shrink2(vec2(0.0, 1.5));
                    if on {
                        ui.painter().rect(r, 8.0, alpha(th.accent, 0.2), Stroke::new(1.0, alpha(th.accent, 0.8)), StrokeKind::Inside);
                    } else if re.hovered() {
                        ui.painter().rect_filled(r, 8.0, mix(th.bg, th.text, 0.07));
                    }
                    if re.clicked() {
                        (f.cur, f.wait) = (i, false);
                    }
                    let cy = r.center().y;
                    // Lettre, puis croix, au bout de la ligne.
                    let x = Rect::from_center_size(pos2(r.right() - 24.0, cy), vec2(26.0, 26.0));
                    let k = Rect::from_center_size(pos2(r.right() - 66.0, cy), vec2(34.0, 26.0));
                    let kr = ui.interact(k, re.id.with("touche"), Sense::click());
                    let wait = on && f.wait;
                    let p = ui.painter();
                    let c = if wait { th.glow } else { th.accent };
                    if wait {
                        flair::glow(p, k, 7.0, c, 1.0);
                    }
                    p.rect(k, 7.0, mix(th.bg, c, if wait { 0.45 } else if kr.hovered() { 0.28 } else { 0.12 }), Stroke::new(if wait { 1.5 } else { 1.0 }, alpha(c, if wait { 1.0 } else { 0.45 })), StrokeKind::Inside);
                    let s = if wait { "?" } else if b.key.is_empty() { "–" } else { &b.key };
                    p.text(k.center(), Align2::CENTER_CENTER, s, FontId::monospace(size), if wait { th.bright } else { c });
                    if kr.clicked() {
                        (f.cur, f.wait) = (i, true);
                    }
                    kr.on_hover_text(tr!("Change the letter"));
                    icons::paint(p, pos2(r.left() + 22.0, cy), Icon::Folder, th, 1.0);
                    let room = k.left() - r.left() - 58.0;
                    let g = elide(p, &b.name, FontId::proportional(size), if on { th.bright } else { th.text }, room * 0.5);
                    let end = r.left() + 42.0 + g.size().x + 14.0;
                    p.galley(pos2(r.left() + 42.0, cy - g.size().y / 2.0), g, th.text);
                    let path = if wait { tr!("type the new letter… (Backspace: none)").into() } else { tilde(&b.path) };
                    let g = elide(p, &path, FontId::proportional(size - 1.5), if wait { mix(th.glow, th.bright, 0.3) } else { th.dim }, k.left() - 14.0 - end);
                    p.galley(pos2(end, cy - g.size().y / 2.0 + 0.5), g, th.dim);
                    let (hit, over) = small_button(ui, th, x, re.id.with("retirer"), tr!("Remove from favorites (the folder is not touched)"));
                    let (o, d) = (x.center(), 4.0);
                    let st = Stroke::new(1.5, if over { th.bright } else { th.dim });
                    ui.painter().line_segment([o - vec2(d, d), o + vec2(d, d)], st);
                    ui.painter().line_segment([o + vec2(-d, d), o + vec2(d, -d)], st);
                    if hit {
                        out = Some(i);
                    }
                }
            });
            ui.add_space(12.0);
            // Hauteur fixe : la boîte ne bouge pas quand un message arrive.
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_height(24.0);
                ui.label(RichText::new(&f.note).color(th.dim));
                if f.gone.is_some() && ui.link(tr!("Put back")).clicked() {
                    undo = true;
                }
            });
            ui.add_space(8.0);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                done = flair::primary(ui, th, tr!("Done"), th.accent, true).clicked();
                if here.is_some() {
                    add = flair::quiet(ui, th, tr!("Add the current folder")).clicked();
                }
            });
            if saved {
                f.gone = None;
            }
            if let Some(i) = out {
                let b = v.remove(i);
                f.note = tr!("“{}” removed.", b.name);
                f.gone = Some((i, b));
                (f.wait, saved) = (false, true);
            }
            if undo && let Some((i, b)) = f.gone.take() {
                f.note = tr!("“{}” put back", b.name);
                f.cur = i.min(v.len());
                v.insert(f.cur, b);
                saved = true;
            }
        });
        if add {
            self.bookmark_here();
            (f.cur, f.gone, f.wait) = (self.st.bookmarks.len() - 1, None, true);
            f.note = tr!("Added. Type another letter to change the suggested one").into();
        }
        if saved {
            self.write_state();
        }
        // Échap abandonne d'abord le choix de la lettre.
        if close && was_waiting && esc {
            f.wait = false;
            return true;
        }
        !(close || done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echange_de_touches() {
        let b = |k: &str, n: &str| Bookmark { key: k.into(), name: n.into(), path: "/".into() };
        let mut v = vec![b("a", "un"), b("b", "deux"), b("", "trois"), b("", "quatre")];
        assert_eq!(set_key(&mut v, 0, "b"), Some("deux".into()));
        assert_eq!((v[0].key.as_str(), v[1].key.as_str()), ("b", "a"));
        assert_eq!(set_key(&mut v, 0, "b"), None);
        // Sans touche : rien à échanger entre deux favoris qui n'en ont pas.
        assert_eq!(set_key(&mut v, 0, ""), None);
        assert_eq!(set_key(&mut v, 2, "z"), None);
        assert_eq!(v[3].key, "");
    }
}
