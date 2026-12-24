//! Comparaison (touche « = ») : BioMerge, affiché dans la fenêtre à la place
//! des panneaux. Échap revient ; ses réglages sont gardés à part.

use crate::theme::Theme;
use crate::util::home;
use biomerge::{App as BioMerge, HostColors, Leave, Request};
use egui::{Context, Style};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

pub struct Diff {
    app: BioMerge,
    /// L'apparence des panneaux, à remettre en partant.
    styles: [Arc<Style>; 2],
}

#[derive(Default)]
struct Settings(BTreeMap<String, String>);

fn file() -> PathBuf {
    crate::config::state_file().with_file_name("comparaison.toml")
}

impl Settings {
    fn load() -> Self {
        if let Some(m) = std::fs::read_to_string(file()).ok().and_then(|s| toml::from_str(&s).ok()) {
            return Settings(m);
        }
        // La première fois : ceux du programme BioMerge, sauf son thème.
        let s = std::fs::read_to_string(home().join(".local/share/biomerge/app.ron")).unwrap_or_default();
        Settings(parse_ron(&s))
    }
}

/// Une ligne `"clé": "valeur",` par réglage.
fn parse_ron(s: &str) -> BTreeMap<String, String> {
    let line = |l: &str| {
        let (k, v) = l.trim().trim_end_matches(',').split_once(": ")?;
        let v: toml::Table = toml::from_str(&format!("v = {v}")).ok()?;
        Some((k.trim_matches('"').to_string(), v["v"].as_str()?.to_string()))
    };
    s.lines().filter_map(line).filter(|(k, _)| !["theme", "code_tone", "transparent_window", "egui", "window", "ui_theme", "doc_theme"].contains(&k.as_str())).collect()
}

impl eframe::Storage for Settings {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.into(), value);
    }
    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }
    fn flush(&mut self) {
        if let Ok(s) = toml::to_string(&self.0) {
            crate::config::write_atomic(&file(), &s);
        }
    }
}

fn colors(th: &Theme) {
    biomerge::set_host_colors(HostColors {
        dark: th.dark,
        background: th.bg,
        deep: th.deep,
        text: th.text,
        bright: th.bright,
        dim: th.dim,
        accent: th.accent,
        on_accent: if th.dark { th.deep } else { egui::Color32::WHITE },
        red: th.red,
        orange: th.orange,
        yellow: th.yellow,
        green: th.green,
        cyan: th.cyan,
        magenta: th.magenta,
    });
}

fn styles(ctx: &Context) -> [Arc<Style>; 2] {
    [egui::Theme::Dark, egui::Theme::Light].map(|t| ctx.style_of(t))
}

impl Diff {
    pub fn open(ctx: &Context, th: &Theme, fonts: &egui::FontDefinitions, request: Request) -> Diff {
        let styles = styles(ctx);
        colors(th);
        Diff { app: BioMerge::embedded(ctx, &Settings::load(), fonts.clone(), request), styles }
    }

    /// Rend `Some` quand la comparaison est finie.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<Leave> {
        self.app.root(ui);
        self.app.leaving()
    }

    /// La fenêtre va se fermer : faux s'il reste des modifications, la question
    /// est alors posée.
    pub fn may_close(&mut self) -> bool {
        self.app.may_close()
    }

    /// Le thème Omarchy a changé et vient d'être appliqué aux panneaux.
    pub fn restyle(&mut self, ctx: &Context, th: &Theme) {
        self.styles = styles(ctx);
        colors(th);
        self.app.restyle(ctx);
    }

    pub fn close(self, ctx: &Context, th: &Theme, fonts: &egui::FontDefinitions) {
        let mut s = Settings::load();
        self.app.store(&mut s);
        eframe::Storage::flush(&mut s);
        if self.app.changed_fonts() {
            ctx.set_fonts(fonts.clone());
        }
        ctx.set_theme(if th.dark { egui::Theme::Dark } else { egui::Theme::Light });
        for (t, s) in [egui::Theme::Dark, egui::Theme::Light].into_iter().zip(self.styles) {
            ctx.set_style_of(t, s);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reglages_de_biomerge() {
        let m = super::parse_ron("{\n    \"theme\": \"verre\",\n    \"link_style\": \"lines\",\n    \"folder_filter\": \"*.\\\"a\\\"\",\n}");
        assert_eq!(m.into_iter().collect::<Vec<_>>(), [("folder_filter".into(), "*.\"a\"".into()), ("link_style".into(), "lines".into())]);
    }
}
