//! L'éditeur de réglages : tous les paramètres, rangés par groupe, chacun avec
//! son explication, son contrôle et sa valeur par défaut. Un changement
//! s'applique aussitôt et s'écrit dans settings.json, qui reste modifiable à la
//! main : le fichier est surveillé, et l'éditeur suit.

use i18n::{tr, trn};
use crate::app::App;
use crate::config::{self, Config, Key, Kind, KEYS};
use crate::dialogs::Dialog;
use crate::flair;
use crate::pick::{Target, What};
use crate::icons::Icon;
use crate::theme::{mix, Theme};
use egui::{vec2, Align, Color32, Context, FontId, Layout, RichText, Stroke, TextEdit, Ui};
use serde_json::Value;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Prefs {
    search: String,
    opened: bool,
    /// Champs en cours de frappe : appliqués avec Entrée ou en les quittant.
    typing: HashMap<&'static str, String>,
    /// Curseur en cours de déplacement : appliqué quand on le lâche.
    sliding: Option<(&'static str, f64)>,
    /// Le fichier est illisible : on n'y touche pas.
    broken: Option<String>,
    /// Les langues trouvées en ouvrant.
    langs: Vec<(String, String)>,
    /// « Parcourir » cliqué : réglage, si c'est une police, texte du champ.
    browse: Option<(&'static str, bool, String)>,
    /// L'éditeur du système, par son nom.
    editor: Option<String>,
}

impl App {
    /// Relit settings.json, modifié ailleurs.
    pub fn read_settings(&mut self) {
        if self.doc_at.is_some() {
            return; // le nôtre va partir
        }
        match config::read() {
            Ok(d) if d == self.doc => {}
            Ok(d) => {
                self.doc = d;
                self.adopt();
            }
            Err(e) => self.warn(e),
        }
    }

    /// Applique les réglages à ce qui est déjà ouvert.
    fn adopt(&mut self) {
        let (new, warn) = Config::from_doc(&self.doc);
        let old = std::mem::replace(&mut self.cfg, new);
        if let Some(w) = warn {
            self.warn(w);
        }
        if old.langue != self.cfg.langue {
            i18n::set_lang(&self.cfg.langue);
        }
        if old.taille_police != self.cfg.taille_police {
            self.th.apply(&self.ctx, self.cfg.taille_police);
        }
        if (&old.police, &old.police_mono) != (&self.cfg.police, &self.cfg.police_mono) {
            self.refont();
        }
        self.ctx.request_repaint();
    }

    /// Écrit les réglages un instant après le dernier changement.
    pub fn save_settings(&mut self, now: bool) {
        let Some(t) = self.doc_at else { return };
        let left = t.saturating_duration_since(Instant::now());
        if !now && !left.is_zero() {
            return self.ctx.request_repaint_after(left);
        }
        self.doc_at = None;
        if let Err(e) = config::write(&self.doc) {
            self.warn(tr!("Settings not saved: {e}"));
        }
    }

    /// Fichier choisi pour une police ou un programme.
    pub fn set_picked(&mut self, key: &'static str, p: &std::path::Path) {
        let Some(k) = KEYS.iter().find(|k| k.key == key) else { return };
        let font = matches!(k.kind, Kind::Font(_));
        let s = match p.to_str() {
            // Une commande passe par bash.
            Some(s) if !font && !s.chars().all(|c| c.is_alphanumeric() || "/._-+".contains(c)) => crate::util::quote(p).to_string_lossy().replace('%', "%%"),
            Some(s) => s.into(),
            None => return self.warn(tr!("This path is not valid text")),
        };
        if font && !crate::theme::is_font(p) {
            return self.warn(tr!("This file is not a usable font"));
        }
        if let Some(Dialog::Settings(p)) = &mut self.dialog {
            p.typing.remove(key);
        }
        k.set(&mut self.doc, Some(s.into()));
        self.adopt();
        self.doc_at = Some(Instant::now());
    }

    pub fn prefs_ui(&mut self, ctx: &Context, th: &Theme, p: &mut Prefs) -> bool {
        // Le fichier a pu devenir illisible, ou être réparé, depuis l'ouverture.
        if self.doc_at.is_none() {
            let stamp = std::fs::metadata(config::settings_file()).and_then(|m| m.modified()).ok();
            if !p.opened || self.doc_seen != stamp {
                self.doc_seen = stamp;
                p.broken = config::read().err();
            }
        }
        let mut change: Option<(&Key, Option<Value>)> = None;
        let (mut done, mut file) = (false, false);
        let close = crate::dialogs::modal(ctx, th, 660.0, "#reglages", |ui| {
            // Taille fixe : la boîte ne bouge pas pendant qu'on règle celle du texte.
            ui.style_mut().override_font_id = Some(FontId::proportional(13.5));
            let n = KEYS.iter().filter(|k| self.doc.contains_key(k.key)).count();
            let sub = match n {
                0 => tr!("Everything is at its default").into(),
                n => trn!(n, "{n} setting changed", "{n} settings changed"),
            };
            flair::hero(ui, th, Icon::Lines, th.accent, tr!("Settings"), &sub);
            let r = ui.add(TextEdit::singleline(&mut p.search).hint_text(tr!("Search for a setting…")).desired_width(f32::INFINITY).margin(vec2(10.0, 7.0)));
            if !std::mem::replace(&mut p.opened, true) {
                p.editor = crate::desktop::editor().map(|o| tr!("{}, the system's", o.desc));
                r.request_focus();
            }
            if let Some(e) = &p.broken {
                ui.add_space(8.0);
                ui.label(RichText::new(tr!("{e}\nFix the file to change settings here.")).color(th.red));
            }
            ui.add_space(10.0);
            let fold = |s: &str| s.chars().map(crate::util::fold).collect::<String>().to_lowercase();
            let words: Vec<String> = fold(&p.search).split_whitespace().map(String::from).collect();
            let fits = |k: &&Key| {
                let hay = fold(&format!("{} {} {} {}", i18n::tr(k.group), k.key, i18n::tr(k.label), i18n::tr(k.doc)));
                words.iter().all(|w| hay.contains(w))
            };
            let list: Vec<&Key> = KEYS.iter().filter(fits).collect();
            let h = (ctx.content_rect().height() - 330.0).max(160.0);
            let enabled = p.broken.is_none();
            egui::ScrollArea::vertical().max_height(h).min_scrolled_height(h).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(ui.available_width() - 12.0);
                if list.is_empty() {
                    ui.label(RichText::new(tr!("No matching setting")).color(th.dim));
                }
                ui.add_enabled_ui(enabled, |ui| {
                    let mut group = "";
                    for k in list {
                        if k.group != group {
                            ui.add_space(if group.is_empty() { 2.0 } else { 14.0 });
                            flair::section(ui, th, i18n::tr(k.group));
                            group = k.group;
                        }
                        let old = self.doc.get(k.key);
                        if let Some(v) = row(ui, th, k, old, p) {
                            change = Some((k, v));
                        }
                    }
                });
            });
            ui.add_space(12.0);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                done = flair::primary(ui, th, tr!("Close"), th.accent, true).clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| file = flair::quiet(ui, th, tr!("Open settings.json")).clicked());
            });
        });
        if let Some((k, v)) = change {
            k.set(&mut self.doc, v);
            self.adopt();
            self.doc_at = Some(Instant::now() + Duration::from_millis(400));
        }
        if let Some((key, font, s)) = p.browse.take() {
            // Un programme : son premier mot, s'il est donné par son chemin.
            let at = crate::util::expand_tilde(if font { &s } else { s.split_whitespace().next().unwrap_or_default().trim_matches('\'') });
            let (what, rest) = if font { (What::Font, "/usr/share/fonts") } else { (What::File, "/usr/bin") };
            self.browse(Target::Setting(key), what, if at.is_absolute() { at } else { rest.into() });
        }
        if file {
            self.save_settings(true);
            self.run(crate::cmd::Cmd::EditConfig);
        }
        if done || close {
            // Un champ encore en frappe compte aussi, sauf si Échap l'abandonne.
            if !ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !p.typing.is_empty() {
                for (name, s) in p.typing.drain() {
                    if let Some(k) = KEYS.iter().find(|k| k.key == name) {
                        k.set(&mut self.doc, Some(s.into()));
                    }
                }
                self.adopt();
                self.doc_at = Some(Instant::now());
            }
            self.save_settings(true);
        }
        !(done || close || file)
    }
}

/// Un réglage. Rend sa nouvelle valeur ; `Some(None)` : celle par défaut.
fn row(ui: &mut Ui, th: &Theme, k: &'static Key, old: Option<&Value>, p: &mut Prefs) -> Option<Option<Value>> {
    let mut out = None;
    let edge = if old.is_some() { mix(mix(th.bg, th.text, 0.12), th.accent, 0.45) } else { mix(th.bg, th.text, 0.12) };
    let frame = egui::Frame::new().fill(mix(th.bg, th.text, 0.045)).stroke(Stroke::new(1.0, edge)).corner_radius(10.0).inner_margin(egui::Margin::symmetric(14, 10));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new(i18n::tr(k.label)).font(flair::semi(13.5)).color(th.bright));
            ui.label(RichText::new(k.key).font(FontId::monospace(11.0)).color(th.dim));
            if old.is_some() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let b = egui::Button::new(RichText::new(tr!("Default")).size(11.5).color(th.dim)).small();
                    if ui.add(b).on_hover_text(tr!("Removes this setting from the file")).clicked() {
                        p.typing.remove(k.key);
                        out = Some(None);
                    }
                });
            }
        });
        let def = k.default();
        let hint = |s: &str| RichText::new(s.to_string()).size(11.5).color(th.dim);
        let now = old.and_then(|v| k.check(v)).unwrap_or_else(|| def.clone());
        match k.kind {
            Kind::Number(min, max, step, unit) => {
                let unit = i18n::tr(unit);
                let d = def.as_f64().unwrap_or(min);
                ui.label(hint(&tr!("{} Default: {}{}{unit}", i18n::tr(k.doc), french(d), if unit.is_empty() { "" } else { " " })));
                let mut x = p.sliding.filter(|s| s.0 == k.key).map_or(now.as_f64().unwrap_or(d), |s| s.1);
                ui.spacing_mut().slider_width = (ui.available_width() - 130.0).max(80.0);
                ui.visuals_mut().selection.bg_fill = th.accent;
                let s = egui::Slider::new(&mut x, min..=max)
                    .step_by(step)
                    .trailing_fill(true)
                    .suffix(if unit.is_empty() { String::new() } else { format!(" {unit}") })
                    .custom_formatter(|v, _| french(v))
                    .custom_parser(|s| {
                        let s = s.trim().trim_end_matches(unit).trim().replace(i18n::thousands(), "");
                        s.replace(',', ".").replace([' ', '\u{202f}', '\u{a0}'], "").parse().ok()
                    });
                let r = ui.add(s);
                if r.dragged() {
                    p.sliding = Some((k.key, x));
                } else if p.sliding.is_some_and(|s| s.0 == k.key) {
                    p.sliding = None;
                    out = Some(Some(x.into()));
                } else if r.changed() {
                    out = Some(Some(x.into()));
                }
            }
            Kind::Switch => {
                let mut on = now.as_bool().unwrap_or(true);
                let was = on;
                flair::switch(ui, th, &mut on, if was { tr!("Yes") } else { tr!("No") }, i18n::tr(k.doc), th.accent);
                if on != was {
                    out = Some(Some(on.into()));
                }
            }
            Kind::Language => {
                ui.label(hint(i18n::tr(k.doc)));
                if p.langs.is_empty() {
                    p.langs = i18n::languages();
                }
                ui.horizontal_wrapped(|ui| {
                    for (code, name) in &p.langs {
                        let on = i18n::code() == code;
                        let mut chosen = on;
                        flair::chip(ui, th, &mut chosen, name, true, th.accent);
                        if chosen && !on {
                            out = Some(Some(code.as_str().into()));
                        }
                    }
                });
            }
            Kind::Text(empty) | Kind::Font(empty) => {
                let empty = p.editor.as_deref().filter(|_| k.key == "editeur").unwrap_or(i18n::tr(empty)).to_string();
                ui.label(hint(i18n::tr(k.doc)));
                let set = old.and_then(Value::as_str).unwrap_or_default();
                let mut s = p.typing.get(k.key).cloned().unwrap_or_else(|| set.to_string());
                let font = matches!(k.kind, Kind::Font(_));
                let bad = font && !s.trim().is_empty() && !crate::theme::is_font(&crate::util::expand_tilde(s.trim()));
                let ink: Color32 = if bad { th.red } else { th.text };
                let (r, look) = flair::beside(ui, th, |ui| ui.add(
                    TextEdit::singleline(&mut s).id(egui::Id::unique("reglage").with(k.key)).font(FontId::monospace(12.0)).text_color(ink)
                        .hint_text(tr!("Default: {empty}")).desired_width(f32::INFINITY).margin(vec2(8.0, 5.0)),
                ));
                if look {
                    p.browse = Some((k.key, font, s.trim().into()));
                }
                if bad {
                    ui.label(RichText::new(tr!("No font at this location")).size(11.5).color(th.red));
                }
                if r.changed() {
                    p.typing.insert(k.key, s.clone());
                }
                if r.lost_focus() && p.typing.contains_key(k.key) && !bad {
                    p.typing.remove(k.key);
                    if s.trim() != set {
                        out = Some(Some(s.into()));
                    }
                }
            }
        }
    });
    ui.add_space(6.0);
    out
}

/// « 13,5 », « 10 000 ».
fn french(x: f64) -> String {
    if x >= 1000.0 {
        return crate::util::thousands(x.round() as u64);
    }
    let s = format!("{x:.2}");
    i18n::decimal(s.trim_end_matches('0').trim_end_matches('.').into())
}
