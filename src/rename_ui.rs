//! Fenêtre de renommage multiple : le modèle de nom, une zone d'options dessous
//! (toujours avec les vraies valeurs d'un des fichiers), les retouches, l'aperçu.

use i18n::{tr, trn, tr_noop};
use crate::app::App;
use crate::dialogs::{buttons, enter, modal, plural, Dialog};
use crate::flair::{self, semi, FAST};
use crate::icons::Icon;
use crate::meta::{media, Media, Meta};
use crate::ops::{Edit, Kind};
use crate::panel::{elide, select_text, Source};
use crate::rename::{self, Case, Item, Row, Rule};
use crate::theme::{mix, Theme};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{pos2, vec2, Align, Align2, Color32, Context, FontId, Id, Key, Rect, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui};
use rustc_hash::FxHashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

const SAME: &str = "[N].[E]";

#[derive(PartialEq, Clone, Copy, Debug)]
enum Tool {
    Models,
    Name,
    Counter,
    Date,
    Photo,
    Music,
}

/// Lecture des infos des fichiers, à côté ; s'arrête avec la fenêtre.
struct Reading {
    stop: Arc<AtomicBool>,
    out: Arc<Mutex<Option<Vec<Meta>>>>,
}
impl Drop for Reading {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

pub struct Multi {
    items: Vec<Item>,
    /// L'ordre du panneau, pour y revenir.
    order: Vec<PathBuf>,
    by_date: bool,
    rule: Rule,
    rows: Result<Vec<Row>, String>,
    present: FxHashSet<PathBuf>,
    archive: Option<PathBuf>,
    fresh: bool,
    caret: usize,
    tool: Tool,
    /// Photos ou vidéos, musique, dans la sélection.
    has: (bool, bool),
    sample: usize,
    pick: Option<(usize, usize)>,
    from_end: bool,
    /// Dernière partie de nom posée : un nouveau tracé la corrige.
    part: Option<String>,
    cnt: [String; 3],
    of: usize,
    reading: Option<Reading>,
    read: bool,
    recent: Vec<String>,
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
    let kinds: Vec<Media> = if archive.is_some() { vec![] } else { items.iter().filter_map(|i| media(&i.name)).collect() };
    let has = (kinds.iter().any(|k| *k != Media::Audio), kinds.contains(&Media::Audio));
    let mut m = Multi {
        rows: Ok(vec![]),
        order: items.iter().map(|i| i.path.clone()).collect(),
        by_date: false,
        items,
        present,
        archive,
        rule: Rule { apart: true, ..Default::default() },
        fresh: true,
        caret: 3,
        tool: Tool::Models,
        has,
        sample: 0,
        pick: None,
        from_end: false,
        part: None,
        cnt: ["1".into(), "1".into(), String::new()],
        of: usize::from(!has.0),
        reading: None,
        read: has == (false, false),
        recent: app.st.renames.clone(),
    };
    m.recompute();
    Dialog::Multi(Box::new(m))
}

impl Multi {
    fn recompute(&mut self) {
        self.rows = rename::compute(&self.items, &self.rule, &self.present);
    }

    /// Lance la lecture des infos, ou en reçoit le résultat.
    fn listen(&mut self, ctx: &Context) {
        if let Some(v) = self.reading.as_ref().and_then(|r| r.out.lock().unwrap().take()) {
            self.reading = None;
            self.read = true;
            // Lues dans l'ordre du panneau, inchangé tant que la lecture dure.
            self.items.iter_mut().zip(v).for_each(|(i, m)| i.meta = m);
            self.sort();
        }
        if self.read || self.reading.is_some() {
            return;
        }
        let r = Reading { stop: Default::default(), out: Default::default() };
        let (stop, out, ctx) = (r.stop.clone(), r.out.clone(), ctx.clone());
        let paths = self.order.clone();
        std::thread::spawn(move || {
            let (next, got) = (AtomicUsize::new(0), Mutex::new(vec![Meta::default(); paths.len()]));
            std::thread::scope(|s| {
                for _ in 0..crate::util::cores().clamp(2, 8) {
                    s.spawn(|| {
                        while !stop.load(Relaxed) {
                            let i = next.fetch_add(1, Relaxed);
                            let Some(p) = paths.get(i) else { break };
                            let m = crate::meta::read(p);
                            got.lock().unwrap()[i] = m;
                        }
                    });
                }
            });
            if !stop.load(Relaxed) {
                *out.lock().unwrap() = Some(got.into_inner().unwrap());
                ctx.request_repaint();
            }
        });
        self.reading = Some(r);
    }

    /// Range la sélection : par date de prise de vue, ou comme dans le panneau.
    fn sort(&mut self) {
        let shown = self.items[self.sample].path.clone();
        if self.by_date && self.read {
            self.items.sort_by_key(|i| {
                let d = i.meta.taken.unwrap_or_else(|| crate::util::local(i.mtime));
                (d.y, d.mo, d.d, d.h, d.mi, d.s)
            });
        } else {
            let at: rustc_hash::FxHashMap<&PathBuf, usize> = self.order.iter().enumerate().map(|(i, p)| (p, i)).collect();
            self.items.sort_by_key(|i| at.get(&i.path).copied());
        }
        self.sample = self.items.iter().position(|i| i.path == shown).unwrap_or(0);
        self.recompute();
    }

    fn example(&self, expr: &str) -> String {
        rename::expand(expr, &self.items[self.sample], self.sample, self.items.len(), &mut None)
    }

    /// Le premier jeton pour lequel `f` est vrai.
    fn find(&self, f: impl Fn(&str) -> bool) -> Option<std::ops::Range<usize>> {
        let e = &self.rule.expr;
        rename::tokens(e).into_iter().find(|(r, ok)| *ok && f(&e[r.start + 1..r.end - 1])).map(|x| x.0)
    }

    /// Pose `t` : à la place de `over`, ou au curseur, séparé de ses voisins par « _ ».
    fn put(&mut self, t: &str, over: Option<std::ops::Range<usize>>) {
        let e = &mut self.rule.expr;
        let (r, t) = match over {
            Some(r) => (r, t.to_string()),
            None => {
                let at = e.char_indices().nth(self.caret).map_or(e.len(), |x| x.0);
                // Jamais au milieu d'un autre jeton.
                let at = rename::tokens(e).into_iter().find(|(r, _)| r.start < at && at < r.end).map_or(at, |(r, _)| r.end);
                let (a, b) = (e[..at].chars().next_back(), e[at..].chars().next());
                let near = |c: Option<char>, k| c.is_some_and(|c| c.is_alphanumeric() || c == k);
                (at..at, format!("{}{t}{}", if near(a, ']') { "_" } else { "" }, if near(b, '[') { "_" } else { "" }))
            }
        };
        e.replace_range(r.clone(), &t);
        self.caret = e[..r.start + t.len()].chars().count();
    }

    /// Retire `t`, et le « _ » qui le séparait.
    fn cut(&mut self, t: &str) {
        let e = &mut self.rule.expr;
        let Some(k) = e.find(t) else { return };
        let (mut a, mut b) = (k, k + t.len());
        if e[..a].ends_with('_') {
            a -= 1;
        } else if e[b..].starts_with('_') {
            b += 1;
        }
        e.replace_range(a..b, "");
        self.caret = e[..a].chars().count();
    }

    fn series(&self, spec: &str) -> Option<String> {
        let n = self.items.len();
        let at = |i| rename::counter(spec, i, n);
        let last = at(n - 1)?;
        let mut s: Vec<String> = (0..n.min(3)).map(at).collect::<Option<_>>()?;
        if n > 3 {
            s.extend(["…".into(), last]);
        }
        Some(s.join("  "))
    }
}

/// Un morceau de nom à poser : ce que c'est, et ce que ça donne.
fn bit(ui: &mut Ui, th: &Theme, title: &str, value: &str, wide: Option<f32>, on: bool) -> bool {
    let p = ui.painter();
    let blank = value.trim().is_empty();
    let ink = if blank { th.dim } else { th.bright };
    let g = elide(p, if blank { "–" } else { value }, FontId::proportional(13.5), ink, wide.map_or(230.0, |w| w - 28.0));
    let t = elide(p, title, FontId::proportional(11.5), if on { th.text } else { th.dim }, wide.map_or(230.0, |w| w - 28.0));
    let w = wide.unwrap_or((g.size().x.max(t.size().x) + 28.0).max(84.0));
    let (r, re) = ui.allocate_exact_size(vec2(w, 48.0), Sense::click());
    let (k, h) = (ui.ctx().animate_bool_with_time(re.id, on, FAST), ui.ctx().animate_bool_with_time(re.id.with("survol"), re.hovered(), FAST));
    let p = ui.painter();
    p.rect(r, 9.0, mix(mix(th.bg, th.text, 0.06 + 0.05 * h), th.accent, 0.2 * k), Stroke::new(1.0, mix(mix(th.bg, th.text, 0.14 + 0.16 * h), th.accent, 0.85 * k)), StrokeKind::Inside);
    p.galley(pos2(r.left() + 14.0, r.top() + 15.0 - t.size().y / 2.0), t, th.dim);
    p.galley(pos2(r.left() + 14.0, r.top() + 33.0 - g.size().y / 2.0), g, ink);
    re.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Choix exclusif, d'un seul tenant.
fn choice<T: PartialEq + Copy>(ui: &mut Ui, th: &Theme, cur: &mut T, all: &[(T, &str)]) {
    let f = FontId::proportional(12.5);
    let ws: Vec<f32> = all.iter().map(|(_, s)| ui.painter().layout_no_wrap(s.to_string(), f.clone(), th.text).size().x + 26.0).collect();
    let (r, _) = ui.allocate_exact_size(vec2(ws.iter().sum::<f32>() + 6.0, 30.0), Sense::hover());
    ui.painter().rect(r, 9.0, th.deep, Stroke::new(1.0, mix(th.bg, th.text, 0.12)), StrokeKind::Inside);
    let mut x = r.left() + 3.0;
    for ((v, s), w) in all.iter().zip(ws) {
        let c = Rect::from_min_size(pos2(x, r.top() + 3.0), vec2(w, 24.0));
        x += w;
        let re = ui.interact(c, ui.scope_id().with(("choix", *s)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if re.clicked() {
            *cur = *v;
        }
        let on = *cur == *v;
        if on || re.hovered() {
            ui.painter().rect_filled(c, 7.0, if on { mix(th.bg, th.accent, 0.32) } else { mix(th.deep, th.text, 0.07) });
        }
        ui.painter().text(c.center(), Align2::CENTER_CENTER, s, f.clone(), if on { th.bright } else { th.text });
    }
}

/// Petit champ nommé, sur une ligne.
fn small(ui: &mut Ui, th: &Theme, i: usize, name: &str, w: f32, hint: &str, text: &mut String) -> bool {
    ui.label(RichText::new(name).size(12.5).color(th.text));
    ui.add(TextEdit::singleline(text).id(Id::unique("compteur").with(i)).return_key(None).desired_width(w).margin(vec2(9.0, 6.0)).hint_text(hint)).changed()
}

/// Le modèle de nom ; les jetons y sont en pastilles.
fn model(ui: &mut Ui, th: &Theme, m: &mut Multi, size: f32) {
    let id = Id::unique("mr-expr");
    let ctx = ui.ctx().clone();
    let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::hover());
    let pressed = re.contains_pointer() && ui.input(|i| i.pointer.primary_pressed());
    let focus = ui.memory(|x| x.has_focus(id));
    let k = ctx.animate_bool_with_time(id.with("actif"), focus, FAST);
    let p = ui.painter();
    flair::glow(p, r, 11.0, th.accent, 0.45 * k);
    p.rect(r, 11.0, mix(th.deep, th.accent, 0.05 * k), Stroke::new(1.0 + 0.4 * k, mix(mix(th.bg, th.text, 0.16), th.accent, k)), StrokeKind::Inside);
    p.text(pos2(r.left() + 18.0, r.top() + 17.0), Align2::LEFT_CENTER, tr!("New name"), FontId::proportional(11.5), mix(th.dim, th.accent, k));
    p.text(pos2(r.right() - 18.0, r.top() + 17.0), Align2::RIGHT_CENTER, tr!("text, and the parts chosen below"), FontId::proportional(11.5), th.dim);
    // Un jeton s'efface d'un coup, pas crochet par crochet.
    if focus {
        let (back, del) = ui.input(|i| (i.key_pressed(Key::Backspace), i.key_pressed(Key::Delete)));
        let one = TextEdit::load_state(&ctx, id).and_then(|s| s.cursor.char_range()).filter(|c| c.is_empty()).map(|c| usize::from(c.primary.index));
        if let Some(at) = one.filter(|_| back || del) {
            let e = &m.rule.expr;
            let n = |b: usize| e[..b].chars().count();
            if let Some((t, _)) = rename::tokens(e).into_iter().find(|(t, ok)| *ok && at == n(if back { t.end } else { t.start })) {
                select_text(&ctx, id, n(t.start), n(t.end));
            }
        }
    }
    let font = FontId::monospace(size + 2.0);
    let (bright, pill, red) = (th.bright, mix(th.deep, th.accent, 0.38), th.red);
    let mut lay = |ui: &Ui, s: &dyn egui::TextBuffer, _: f32| {
        let s = s.as_str();
        let mut j = LayoutJob::default();
        let mut at = 0;
        for (r, ok) in rename::tokens(s) {
            j.append(&s[at..r.start], 0.0, TextFormat::simple(font.clone(), bright));
            let mut f = TextFormat::simple(font.clone(), if ok { bright } else { red });
            f.background = if ok { pill } else { Color32::TRANSPARENT };
            j.append(&s[r.clone()], 0.0, f);
            at = r.end;
        }
        j.append(&s[at..], 0.0, TextFormat::simple(font.clone(), bright));
        ui.painter().layout_job(j)
    };
    let er = Rect::from_min_max(pos2(r.left() + 18.0, r.top() + 28.0), pos2(r.right() - 18.0, r.bottom() - 8.0));
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(er));
    let out = TextEdit::singleline(&mut m.rule.expr).id(id).return_key(None).frame(egui::Frame::NONE).margin(egui::Margin::ZERO).desired_width(er.width()).layouter(&mut lay).show(&mut inner);
    if std::mem::take(&mut m.fresh) {
        select_text(&ctx, id, 0, 3); // [N] seul : taper remplace le nom
        out.response.request_focus();
    } else if pressed && !focus {
        out.response.request_focus();
    }
    if let Some(c) = out.cursor_range.filter(|_| out.response.has_focus()) {
        m.caret = c.primary.index.into();
    }
}

const DATES: &[(&str, &str)] = &[
    (tr_noop!("Date"), "Y-M-D"),
    (tr_noop!("Date and time"), "Y-M-D_h-m-s"),
    (tr_noop!("Compact"), "YMD"),
    (tr_noop!("Compact, with time"), "YMD_hms"),
    (tr_noop!("Day first"), "D-M-Y"),
    (tr_noop!("Year and month"), "Y-M"),
    (tr_noop!("Year"), "Y"),
    (tr_noop!("Time"), "h-m-s"),
];
const SOURCES: [&str; 3] = ["prise", "fichier", "jour"];

fn dated(s: &str) -> bool {
    s.split_once(':').is_some_and(|(a, _)| SOURCES.contains(&a))
}

/// La zone d'options sous le modèle.
fn options(ui: &mut Ui, th: &Theme, m: &mut Multi) {
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    // Poser un morceau, ou le retirer s'il y est déjà.
    let flip = |ui: &mut Ui, m: &mut Multi, title: &str, t: &str| {
        let on = m.rule.expr.contains(t);
        if bit(ui, th, title, &m.example(t), None, on) {
            if on { m.cut(t) } else { m.put(t, None) }
        }
    };
    match m.tool {
        Tool::Models => {
            let mut v: Vec<(&str, String)> = vec![(tr!("Original name"), SAME.into())];
            if m.has.0 {
                v.push((tr!("Date taken"), "[prise:Y-M-D_h-m-s].[E]".into()));
                v.push((tr!("Date taken, then name"), "[prise:Y-M-D]_[N].[E]".into()));
            } else if m.has.1 {
                v.push((tr!("Track and title"), "[piste] - [titre].[E]".into()));
                v.push((tr!("Artist and title"), "[artiste] - [titre].[E]".into()));
            } else {
                v.push((tr!("File date, then name"), "[fichier:Y-M-D]_[N].[E]".into()));
                v.push((tr!("Number, then name"), "[C]_[N].[E]".into()));
            }
            v.push((tr!("Folder name, numbered"), "[P]_[C].[E]".into()));
            let new: Vec<_> = m.recent.iter().filter(|r| !v.iter().any(|x| x.1 == **r)).map(|r| (tr!("Used before"), r.clone())).collect();
            v.extend(new);
            let w = (ui.available_width() - 16.0) / 3.0;
            egui::Grid::new("modeles").spacing(vec2(8.0, 8.0)).show(ui, |ui| {
                for (i, (name, e)) in v.iter().take(6).enumerate() {
                    if bit(ui, th, name, &m.example(e), Some(w.floor()), m.rule.expr == *e) {
                        m.rule.expr = e.clone();
                        m.caret = e.rfind(".[").map_or(e.chars().count(), |k| e[..k].chars().count());
                        m.part = None;
                    }
                    if i % 3 == 2 {
                        ui.end_row();
                    }
                }
            });
        }
        Tool::Name => {
            ui.horizontal(|ui| {
                flip(ui, m, tr!("Whole name"), "[N]");
                flip(ui, m, tr!("Extension"), "[E]");
                flip(ui, m, tr!("Folder"), "[P]");
            });
            ruler(ui, th, m);
        }
        Tool::Counter => {
            let cur = m.find(|s| s.starts_with('C')).map(|r| m.rule.expr[r].to_string());
            let mut set: Option<String> = None;
            ui.horizontal(|ui| {
                for (name, spec) in [(tr!("Depending on the count"), ""), (tr!("Three digits"), ":1:1:3"), (tr!("By tens"), ":10:10"), (tr!("Letters"), ":A"), (tr!("Lowercase letters"), ":a")] {
                    let t = format!("[C{spec}]");
                    let on = cur.as_ref() == Some(&t);
                    if bit(ui, th, name, &m.series(spec).unwrap_or_default(), None, on) {
                        if on { m.cut(&t) } else { set = Some(t) }
                        let v: Vec<&str> = spec.split(':').collect();
                        m.cnt = [1, 2, 3].map(|i| v.get(i).map_or(if i == 3 { "" } else { "1" }, |s| s).to_string());
                    }
                }
            });
            ui.horizontal(|ui| {
                let letters = !m.cnt[0].is_empty() && m.cnt[0].bytes().all(|b| b.is_ascii_alphabetic());
                let mut edited = small(ui, th, 0, tr!("Starts at"), 56.0, "1", &mut m.cnt[0]);
                ui.add_space(8.0);
                edited |= small(ui, th, 1, tr!("Step"), 44.0, "1", &mut m.cnt[1]);
                ui.add_space(8.0);
                ui.add_enabled_ui(!letters, |ui| edited |= small(ui, th, 2, tr!("Digits"), 60.0, "auto", &mut m.cnt[2]));
                let or = |s: &str| if s.is_empty() { "1".to_string() } else { s.trim().to_string() };
                let mut spec = format!(":{}:{}", or(&m.cnt[0]), or(&m.cnt[1]));
                if !m.cnt[2].is_empty() && !letters {
                    spec += &format!(":{}", m.cnt[2].trim());
                }
                let s = m.series(&spec);
                if edited && s.is_some() {
                    set = Some(format!("[C{spec}]"));
                }
                if s.is_none() {
                    ui.label(RichText::new(tr!("This sequence does not work")).size(12.5).color(th.red));
                }
                if m.has.0 {
                    ui.add_space(12.0);
                    let was = m.by_date;
                    flair::chip(ui, th, &mut m.by_date, tr!("Number by date taken"), true, th.accent);
                    if was != m.by_date {
                        m.sort();
                    }
                }
            });
            if let Some(t) = set {
                let over = m.find(|s| s.starts_with('C'));
                m.put(&t, over);
            }
        }
        Tool::Date => {
            ui.horizontal(|ui| {
                let was = m.of;
                let all: &[(usize, &str)] = &[(0, tr!("Photo date")), (1, tr!("File modification")), (2, tr!("Today"))];
                choice(ui, th, &mut m.of, if m.has.0 { all } else { &all[1..] });
                // Changer de source garde le format déjà posé.
                if let Some(r) = m.find(dated).filter(|_| was != m.of) {
                    let t = m.rule.expr[r.clone()].split_once(':').map(|x| format!("[{}:{}", SOURCES[m.of], x.1));
                    m.put(&t.unwrap(), Some(r));
                }
                if m.of == 0 {
                    ui.label(RichText::new(tr!("Failing that, the file date: the list points it out")).size(12.0).color(th.dim));
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (name, f) in DATES {
                    let t = format!("[{}:{f}]", SOURCES[m.of]);
                    let on = m.rule.expr.contains(&t);
                    if bit(ui, th, name, &m.example(&t), None, on) {
                        let over = m.find(dated);
                        if on { m.cut(&t) } else { m.put(&t, over) }
                    }
                }
            });
        }
        Tool::Photo => {
            ui.horizontal_wrapped(|ui| {
                for (name, t) in [(tr!("Device"), "[appareil]"), (tr!("Lens"), "[objectif]"), (tr!("Dimensions"), "[W]x[H]"), (tr!("Width"), "[W]"), (tr!("Height"), "[H]")] {
                    flip(ui, m, name, t);
                }
            });
            ui.label(RichText::new(tr!("The date taken is in the Date tab")).size(12.0).color(th.dim));
        }
        Tool::Music => {
            ui.horizontal_wrapped(|ui| {
                for (name, t) in [(tr!("Track"), "[piste]"), (tr!("Title"), "[titre]"), (tr!("Artist"), "[artiste]"), (tr!("Album"), "[album]")] {
                    flip(ui, m, name, t);
                }
            });
        }
    }
}

/// Une case par lettre du nom : on glisse sur la partie à garder.
fn ruler(ui: &mut Ui, th: &Theme, m: &mut Multi) {
    let c: Vec<char> = m.items[m.sample].base.chars().collect();
    let n = c.len();
    if n == 0 {
        return;
    }
    let sel = m.pick.map(|(a, b)| (a.min(b), a.max(b).min(n - 1))).filter(|s| s.0 < n);
    let was = m.from_end;
    ui.horizontal(|ui| {
        ui.set_height(27.0);
        let s = match sel {
            None => tr!("Or only a part: drag over the letters to keep").to_string(),
            Some((a, b)) if a == b => tr!("Keeps letter {}", a + 1),
            Some((a, b)) => tr!("Keeps letters {} to {}", a + 1, if b == n - 1 { tr!("the last").into() } else { (b + 1).to_string() }),
        };
        ui.label(RichText::new(s).size(12.5).color(th.text));
        if sel.is_some() {
            flair::chip(ui, th, &mut m.from_end, tr!("Count from the end"), true, th.accent);
        }
        if m.part.is_some() && ui.add(egui::Button::new(RichText::new(tr!("Add another part")).size(12.5)).corner_radius(13)).clicked() {
            (m.part, m.pick) = (None, None);
        }
    });
    let cw = (ui.available_width() / n as f32).min(24.0);
    let (r, re) = ui.allocate_exact_size(vec2(cw * n as f32, 30.0), Sense::click_and_drag());
    let re = re.on_hover_cursor(egui::CursorIcon::Text);
    let at = |x: f32| (((x - r.left()) / cw).max(0.0) as usize).min(n - 1);
    let down = re.is_pointer_button_down_on();
    if let Some(q) = re.interact_pointer_pos().filter(|_| down) {
        let i = at(q.x);
        m.pick = Some(match m.pick {
            Some((a, _)) if !ui.input(|i| i.pointer.any_pressed()) => (a, i),
            _ => (i, i),
        });
    }
    let p = ui.painter();
    p.rect(r, 7.0, th.deep, Stroke::new(1.0, mix(th.bg, th.text, 0.14)), StrokeKind::Inside);
    let over = re.hover_pos().map(|q| at(q.x));
    let sel = m.pick.map(|(a, b)| (a.min(b), a.max(b).min(n - 1))).filter(|s| s.0 < n);
    if let Some((a, b)) = sel {
        let s = Rect::from_min_max(pos2(r.left() + a as f32 * cw, r.top()), pos2(r.left() + (b + 1) as f32 * cw, r.bottom()));
        p.rect(s, 7.0, mix(th.deep, th.accent, 0.4), Stroke::new(1.0, th.accent), StrokeKind::Inside);
    }
    for (i, ch) in c.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(r.left() + i as f32 * cw, r.top()), vec2(cw, 30.0));
        let on = sel.is_some_and(|(a, b)| (a..=b).contains(&i));
        if over == Some(i) && !on {
            p.rect_filled(cell.shrink(2.0), 5.0, mix(th.deep, th.text, 0.12));
        }
        p.text(cell.center(), Align2::CENTER_CENTER, if *ch == ' ' { '·' } else { *ch }, FontId::monospace((cw * 1.4).min(15.0)), if on { th.bright } else { th.text });
    }
    if re.drag_stopped() || re.clicked() || was != m.from_end {
        if let Some((a, b)) = sel {
            let t = slice(a, b, n, m.from_end);
            let last = m.part.take();
            let over = m.find(|s| last.as_ref().is_some_and(|l| l[1..l.len() - 1] == *s)).or_else(|| m.find(|s| s == "N"));
            m.put(&t, over);
            m.part = Some(t);
        }
    }
}

/// Le jeton des lettres `a` à `b` (dès 0, incluses) d'un nom de `n` lettres.
fn slice(a: usize, b: usize, n: usize, from_end: bool) -> String {
    if a == 0 && b + 1 == n {
        return "[N]".into();
    }
    let end = b + 1 == n;
    match (from_end, end) {
        (true, true) => format!("[N-{}:]", n - a),
        (true, false) => format!("[N-{}:-{}]", n - a, n - b),
        (false, true) => format!("[N{}:]", a + 1),
        (false, false) => format!("[N{}:{}]", a + 1, b + 1),
    }
}

/// `after`, où ce qui n'est pas dans `before` ressort.
fn changed(before: &str, after: &str) -> (usize, usize) {
    let pre: usize = before.chars().zip(after.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    let post: usize = before[pre..].chars().rev().zip(after[pre..].chars().rev()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    (pre, after.len() - post)
}

const LINE: f32 = 26.0;

fn preview(ui: &mut Ui, th: &Theme, m: &mut Multi, size: f32, h: f32) {
    let f = FontId::proportional(size);
    egui::Frame::new().fill(th.deep).stroke(Stroke::new(1.0, mix(th.bg, th.text, 0.1))).corner_radius(11).inner_margin(8).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        let h = (h - 18.0).max(LINE * 3.0);
        egui::ScrollArea::vertical().max_height(h).min_scrolled_height(h).auto_shrink(false).show_rows(ui, LINE, m.items.len(), |ui, range| {
            for i in range {
                let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), LINE), Sense::click());
                if re.clicked() {
                    (m.sample, m.pick, m.part) = (i, None, None);
                }
                let p = ui.painter();
                if i == m.sample || re.hovered() {
                    p.rect_filled(r, 6.0, mix(th.deep, th.text, if i == m.sample { 0.09 } else { 0.045 }));
                }
                p.text(r.left_center() + vec2(38.0, 0.0), Align2::RIGHT_CENTER, i + 1, FontId::monospace(size - 2.0), th.dim);
                let half = (r.width() - 100.0) / 2.0;
                let y = |g: &egui::Galley| r.center().y - g.size().y / 2.0;
                let old = &m.items[i].name;
                let g = elide(p, old, f.clone(), th.dim, half);
                p.galley(pos2(r.left() + 52.0, y(&g)), g, th.dim);
                let x = r.left() + 56.0 + half;
                p.text(pos2(x + 8.0, r.center().y), Align2::CENTER_CENTER, "→", f.clone(), th.dim);
                let Some(row) = m.rows.as_ref().ok().and_then(|v| v.get(i)) else { continue };
                let (note, c) = match (row.error, row.note, row.shifted) {
                    (Some(e), ..) => (e, th.red),
                    (_, Some(n), _) => (n, th.yellow),
                    (_, _, true) => (tr!("numbered"), th.yellow),
                    _ => ("", th.dim),
                };
                let n = p.layout_no_wrap(note.into(), FontId::proportional(size - 1.0), c);
                let room = half - if note.is_empty() { 0.0 } else { n.size().x + 14.0 };
                p.galley(pos2(r.right() - 10.0 - n.size().x, y(&n)), n, c);
                let ink = if row.error.is_some() { th.red } else if row.changed { th.text } else { mix(th.bg, th.dim, 0.8) };
                let hot = if row.error.is_some() || !row.changed { ink } else { mix(th.accent, th.bright, 0.35) };
                let (a, b) = changed(old, &row.after);
                let mut j = LayoutJob { wrap: TextWrapping { max_width: room.max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') }, ..Default::default() };
                for (s, c) in [(&row.after[..a], ink), (&row.after[a..b], hot), (&row.after[b..], ink)] {
                    j.append(s, 0.0, TextFormat::simple(f.clone(), c));
                }
                let g = p.layout_job(j);
                p.galley(pos2(x + 24.0, y(&g)), g, ink);
            }
        });
    });
}

impl App {
    pub fn multi_ui(&mut self, ctx: &Context, th: &Theme, m: &mut Multi) -> bool {
        let (mut apply, mut cancel) = (false, false);
        let size = self.cfg.taille_police;
        let full = ctx.content_rect();
        m.listen(ctx);
        let close = modal(ctx, th, (full.width() * 0.92).min(1100.0), "#renommer", |ui| {
            let top = ui.cursor().top();
            let was = m.rule.clone();
            ui.spacing_mut().item_spacing.y = 0.0;
            flair::hero(ui, th, Icon::Lines, th.accent, &tr!("Rename {}", plural(m.items.len())), &tr!("Examples with “{}”; click a line of the preview to change it", m.items[m.sample].name));
            model(ui, th, m, size);
            ui.add_space(12.0);

            let (expr, tool) = (m.rule.expr.clone(), m.tool);
            let mut tabs = vec![(Tool::Models, tr!("Templates")), (Tool::Name, tr!("Name")), (Tool::Counter, tr!("Counter")), (Tool::Date, tr!("Date"))];
            tabs.extend(m.has.0.then_some((Tool::Photo, tr!("Photo"))));
            tabs.extend(m.has.1.then_some((Tool::Music, tr!("Music"))));
            egui::Frame::new().fill(mix(th.bg, th.text, 0.035)).stroke(Stroke::new(1.0, mix(th.bg, th.text, 0.1))).corner_radius(11).inner_margin(12).show(ui, |ui| {
                ui.set_width(ui.available_width());
                choice(ui, th, &mut m.tool, &tabs);
                ui.add_space(12.0);
                // Hauteur fixe : rien ne saute d'un onglet à l'autre.
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 122.0), egui::Layout::top_down(Align::Min), |ui| {
                    ui.set_min_height(122.0);
                    options(ui, th, m);
                });
            });
            if m.tool != tool {
                (m.pick, m.part) = (None, None);
            }
            // Posé d'un clic : la main revient au modèle, juste après.
            if m.rule.expr != expr && !(0..3).any(|i| ui.memory(|x| x.has_focus(Id::unique("compteur").with(i)))) {
                let id = Id::unique("mr-expr");
                select_text(ctx, id, m.caret, m.caret);
                ui.memory_mut(|x| x.request_focus(id));
            }
            ui.add_space(12.0);

            ui.horizontal(|ui| {
                let w = (ui.available_width() - 10.0) / 2.0;
                ui.spacing_mut().item_spacing.x = 10.0;
                flair::input(ui, th, w, "multi-chercher", Icon::Search, tr!("Find in the name"), &mut m.rule.find, tr!("nothing to replace"), None, th.accent);
                flair::input(ui, th, w, "multi-remplacer", Icon::MoveTo, tr!("Replace with"), &mut m.rule.with, tr!("empty: erase"), None, th.accent);
            });
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                choice(ui, th, &mut m.rule.case, &[(Case::Keep, tr!("Original case")), (Case::Lower, tr!("lowercase")), (Case::Upper, tr!("UPPERCASE")), (Case::Title, tr!("Each Word")), (Case::First, tr!("Start only"))]);
                flair::chip(ui, th, &mut m.rule.low_ext, tr!("Lowercase extension"), true, th.accent);
                flair::chip(ui, th, &mut m.rule.plain, tr!("No accents"), true, th.accent);
                flair::chip(ui, th, &mut m.rule.under, tr!("Spaces to _"), true, th.accent);
                flair::chip(ui, th, &mut m.rule.regex, "Regex", !m.rule.find.is_empty(), th.accent);
            });
            ui.add_space(12.0);
            if was != m.rule {
                m.recompute();
            }

            // L'aperçu prend toute la place qui reste.
            let left = full.height() - 110.0 - (ui.cursor().top() - top) - 60.0;
            preview(ui, th, m, size, left.clamp(110.0, (m.items.len() as f32 * LINE + 18.0).max(240.0)));
            let e = &m.rule.expr;
            let waits = m.reading.is_some() && (m.by_date || ["[prise:", "[appareil]", "[objectif]", "[W]", "[H]", "[artiste]", "[titre]", "[album]", "[piste]"].iter().any(|t| e.contains(t)));
            let (msg, c, ok) = match &m.rows {
                _ if waits => (tr!("Reading file information…").into(), th.dim, false),
                Err(e) => (e.clone(), th.red, false),
                Ok(v) => {
                    let count = |f: &dyn Fn(&Row) -> bool| v.iter().filter(|r| f(r)).count();
                    let (n, bad, odd) = (count(&|r| r.changed && r.error.is_none()), count(&|r| r.error.is_some()), count(&|r| r.shifted || r.note.is_some()));
                    if bad > 0 {
                        (tr!("{bad} to fix, in red"), th.red, false)
                    } else if n == 0 {
                        (tr!("No name changes").into(), th.dim, false)
                    } else if odd > 0 {
                        (tr!("{n} to rename, {odd} to check in yellow"), th.yellow, true)
                    } else {
                        (tr!("{n} to rename"), th.text, true)
                    }
                }
            };
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(msg).font(semi(size)).color(c));
                let (a, b) = buttons(ui, th, tr!("Rename"), ok, false);
                (apply, cancel) = (a || (ok && enter(ui)), b);
            });
        });
        if apply {
            if m.rule.expr != SAME {
                self.st.renames.retain(|e| *e != m.rule.expr);
                self.st.renames.insert(0, m.rule.expr.clone());
                self.st.renames.truncate(6);
            }
            let rows = m.rows.as_ref().unwrap();
            let plan: Vec<(PathBuf, PathBuf)> = m.items.iter().zip(rows).filter(|(_, r)| r.changed).map(|(i, r)| (i.path.clone(), i.dir.join(&r.after))).collect();
            if let Some(archive) = &m.archive {
                let s = |p: PathBuf| p.to_string_lossy().into_owned();
                self.start(Kind::Modify { archive: archive.clone(), edits: vec![Edit::Rename(plan.into_iter().map(|(a, b)| (s(a), s(b))).collect())] });
            } else {
                let Some((done, err)) = self.rename_plan(plan) else { return false };
                match err {
                    Some(e) => self.warn(trn!(done.len(), "{e} ({} renamed before stopping)", "{e} ({} renamed before stopping)", done.len())),
                    None => self.say(trn!(done.len(), "{} renamed", "{} renamed", done.len())),
                }
                self.did_rename(done);
                self.tab_mut().marks.clear();
                self.reload_both();
            }
        }
        !(apply || cancel || close)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(names: &[&str]) -> Multi {
        let items: Vec<Item> = names.iter().map(|n| Item::new(format!("/d/{n}").into(), 0, false)).collect();
        Multi {
            order: items.iter().map(|i| i.path.clone()).collect(), items, by_date: false, rule: Rule::default(), rows: Ok(vec![]), present: Default::default(), archive: None, fresh: false, caret: 3,
            tool: Tool::Models, has: (true, false), sample: 0, pick: None, from_end: false, part: None, cnt: Default::default(), of: 0, reading: None, read: true, recent: vec![],
        }
    }

    #[test]
    fn morceaux_poses_et_retires() {
        let mut m = m(&["a.jpg"]);
        m.put("[C]", None);
        assert_eq!((m.rule.expr.as_str(), m.caret), ("[N]_[C].[E]", 7));
        m.cut("[C]");
        assert_eq!((m.rule.expr.as_str(), m.caret), (SAME, 3));
        m.caret = 0;
        m.put("[prise:Y]", None);
        assert_eq!(m.rule.expr, "[prise:Y]_[N].[E]");
        let r = m.find(dated);
        m.put("[jour:Y-M]", r);
        assert_eq!(m.rule.expr, "[jour:Y-M]_[N].[E]");
        // Curseur au milieu d'un jeton : après lui.
        m.caret = 2;
        m.put("[P]", None);
        assert_eq!(m.rule.expr, "[jour:Y-M]_[P]_[N].[E]");
    }

    #[test]
    fn parties_du_nom() {
        for (a, b, end, tok, out) in [(0, 6, false, "[N]", "abcdefg"), (2, 6, false, "[N3:]", "cdefg"), (1, 3, false, "[N2:4]", "bcd"), (3, 6, true, "[N-4:]", "defg"), (3, 4, true, "[N-4:-3]", "de"), (6, 6, true, "[N-1:]", "g")] {
            assert_eq!(slice(a, b, 7, end), tok);
            assert_eq!(m(&["abcdefg.x"]).example(tok), out);
        }
        assert_eq!(changed("IMG_1.jpg", "été_1.jpg"), (0, 5));
        assert_eq!((changed("a.b", "a.b"), changed("aa", "a"), changed("é", "è")), ((3, 3), (1, 1), (0, 2)));
    }

    #[test]
    fn ordre_des_prises() {
        let mut m = m(&["a.jpg", "b.jpg", "c.jpg"]);
        let t = |y| crate::util::Local { y, mo: 1, d: 1, h: 0, mi: 0, s: 0 };
        for (i, y) in [2022, 2020, 2021].into_iter().enumerate() {
            m.items[i].meta.taken = Some(t(y));
        }
        let names = |m: &Multi| m.items.iter().map(|i| i.name.clone()).collect::<String>().replace(".jpg", "");
        m.by_date = true;
        m.sort();
        assert_eq!((names(&m).as_str(), m.sample), ("bca", 2));
        m.by_date = false;
        m.sort();
        assert_eq!((names(&m).as_str(), m.sample), ("abc", 0));
    }
}
