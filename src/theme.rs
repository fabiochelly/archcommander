//! Couleurs du thème Omarchy courant, polices et icônes dessinées.

use crate::config::{first_existing, Config};
use crate::util::home;
use egui::{vec2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Painter, Pos2, Rect, Stroke, StrokeKind};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub struct Theme {
    pub dark: bool,
    pub bg: Color32,
    pub deep: Color32,
    pub raised: Color32,
    pub sel: Color32,
    /// Surbrillance des menus, en couleur pleine, et son texte.
    pub cur: Color32,
    pub on_cur: Color32,
    pub line: Color32,
    pub text: Color32,
    pub bright: Color32,
    pub dim: Color32,
    pub accent: Color32,
    /// Bleu vif du contour du panneau actif.
    pub glow: Color32,
    pub red: Color32,
    pub yellow: Color32,
    pub green: Color32,
    pub cyan: Color32,
    pub magenta: Color32,
    pub orange: Color32,
    /// Texte brut du thème et ses 16 couleurs, pour les terminaux.
    pub fg: Color32,
    pub ansi: [Color32; 16],
}

pub fn dir() -> PathBuf {
    let new = home().join(".local/state/omarchy/current");
    if new.is_dir() { new } else { home().join(".config/omarchy/current") }
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

pub fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a * 255.0) as u8)
}

/// Luminance relative (WCAG).
pub fn luminance(c: Color32) -> f32 {
    let c = egui::Rgba::from(c);
    0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b()
}

impl Theme {
    pub fn load() -> Self {
        let t = std::fs::read_to_string(dir().join("theme/colors.toml")).ok().and_then(|s| s.parse::<toml::Table>().ok()).unwrap_or_default();
        let c = |k: &str, d: &str| {
            let hex = |s: &str| Color32::from_hex(s).ok();
            t.get(k).and_then(|v| v.as_str()).and_then(hex).or_else(|| hex(d)).unwrap()
        };
        let (bg, fg) = (c("background", "#1a1b26"), c("foreground", "#a9b1d6"));
        let dark = t.get("mode").and_then(|v| v.as_str()).map_or_else(|| bg.intensity() < 0.5, |m| m != "light");
        let accent = c("accent", "#7aa2f7");
        let bright = t.get("bright_foreground").map_or(mix(fg, if dark { Color32::WHITE } else { Color32::BLACK }, 0.25), |_| c("bright_foreground", "#c0caf5"));
        let cur = mix(bg, accent, if dark { 0.56 } else { 0.85 });
        // Lisible quel que soit l'accent du thème.
        let on_cur = if luminance(cur) > 0.3 { Color32::from_gray(16) } else { Color32::WHITE };
        Theme {
            dark,
            cur,
            on_cur,
            bg,
            deep: mix(bg, Color32::BLACK, if dark { 0.22 } else { 0.05 }),
            raised: mix(bg, fg, 0.07),
            sel: mix(bg, accent, 0.24),
            line: mix(bg, fg, 0.13),
            text: mix(fg, bright, 0.5),
            bright,
            // Toujours calculé : « muted » du thème est souvent trop sombre à lire.
            dim: mix(bg, fg, 0.58),
            accent,
            glow: mix(c("blue", "#7aa2f7"), if dark { Color32::from_rgb(0x2f, 0x9b, 0xff) } else { Color32::from_rgb(0x0a, 0x6c, 0xf0) }, 0.7),
            red: c("red", "#f7768e"),
            yellow: c("yellow", "#e0af68"),
            green: c("green", "#9ece6a"),
            magenta: c("magenta", "#ad8ee6"),
            orange: c("orange", "#eb927b"),
            cyan: c("cyan", "#449dab"),
            fg,
            ansi: {
                let hue = |n: &str, d: &str| c(n, d);
                let base = [bg, c("red", "#f7768e"), c("green", "#9ece6a"), c("yellow", "#e0af68"), c("blue", "#7aa2f7"), c("magenta", "#ad8ee6"), c("cyan", "#449dab"), fg];
                let light = |i: usize, n: &str| t.get(n).map_or(base[i], |_| hue(n, "#ffffff"));
                let mut a = [bg; 16];
                a[..8].copy_from_slice(&base);
                a[8] = c("muted", "#414868");
                for (i, n) in ["bright_red", "bright_green", "bright_yellow", "bright_blue", "bright_magenta", "bright_cyan"].iter().enumerate() {
                    a[9 + i] = light(1 + i, n);
                }
                a[15] = bright;
                a
            },
        }
    }

    pub fn apply(&self, ctx: &egui::Context, size: f32) {
        ctx.set_theme(if self.dark { egui::Theme::Dark } else { egui::Theme::Light });
        ctx.all_styles_mut(|s| {
            let v = &mut s.visuals;
            v.panel_fill = self.bg;
            v.window_fill = mix(self.bg, self.text, 0.035);
            v.window_stroke = Stroke::new(1.0, mix(self.bg, self.text, 0.2));
            v.window_corner_radius = CornerRadius::same(10);
            v.menu_corner_radius = CornerRadius::same(10);
            v.extreme_bg_color = self.deep;
            v.text_edit_bg_color = Some(self.deep);
            v.faint_bg_color = self.raised;
            v.override_text_color = None;
            v.text_cursor.blink = false;
            v.selection.bg_fill = alpha(self.accent, 0.35);
            v.selection.stroke = Stroke::new(1.0, self.bright);
            v.hyperlink_color = self.accent;
            v.warn_fg_color = self.yellow;
            v.error_fg_color = self.red;
            let shadow = egui::epaint::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(if self.dark { 130 } else { 50 }) };
            v.window_shadow = shadow;
            v.popup_shadow = shadow;
            let r = CornerRadius::same(5);
            let set = |w: &mut egui::style::WidgetVisuals, fill: Color32, line: Color32, fg: Color32| {
                (w.bg_fill, w.weak_bg_fill, w.corner_radius, w.expansion) = (fill, fill, r, 0.0);
                w.bg_stroke = Stroke::new(1.0, line);
                w.fg_stroke = Stroke::new(1.0, fg);
            };
            let ink = |t| mix(self.bg, self.text, t);
            set(&mut v.widgets.noninteractive, self.bg, ink(0.13), self.text);
            set(&mut v.widgets.inactive, ink(0.09), ink(0.16), self.text);
            set(&mut v.widgets.hovered, ink(0.16), ink(0.28), self.bright);
            set(&mut v.widgets.active, mix(self.bg, self.accent, 0.4), self.accent, self.bright);
            set(&mut v.widgets.open, ink(0.13), ink(0.2), self.bright);
            s.spacing.item_spacing = vec2(8.0, 7.0);
            s.spacing.button_padding = vec2(10.0, 4.0);
            s.spacing.menu_margin = egui::Margin::same(6);
            s.spacing.interact_size.y = 24.0;
            s.interaction.selectable_labels = false;
            // Fondu bref à l'ouverture des menus et boîtes ; la saisie n'attend jamais.
            s.animation_time = 0.04;
            use egui::{FontId, TextStyle::*};
            s.text_styles = [
                (Small, FontId::proportional(size - 2.0)),
                (Body, FontId::proportional(size)),
                (Button, FontId::proportional(size)),
                (Heading, FontId::proportional(size + 2.5)),
                (Monospace, FontId::monospace(size - 0.5)),
            ]
            .into();
        });
    }
}

/// Fichier partagé en mémoire : seules les pages lues comptent, et les autres
/// programmes qui utilisent la même police se servent des mêmes.
/// Le dernier champ : à rendre au système (une police du programme lui reste).
pub struct Map(*mut std::ffi::c_void, usize, bool);
unsafe impl Send for Map {}
unsafe impl Sync for Map {}

impl Map {
    pub fn open(f: &std::path::Path) -> Option<Map> {
        use rustix::mm::{mmap, MapFlags, ProtFlags};
        let f = std::fs::File::open(f).ok()?;
        let n = f.metadata().ok()?.len() as usize;
        let p = unsafe { mmap(std::ptr::null_mut(), n, ProtFlags::READ, MapFlags::PRIVATE, &f, 0) }.ok()?;
        Some(Map(p, n, true))
    }
    /// Une police livrée dans le programme, lue sur place.
    fn built_in(b: &'static [u8]) -> Map {
        Map(b.as_ptr().cast_mut().cast(), b.len(), false)
    }
}
impl Map {
    /// Lectures éparses : ne pas charger les pages voisines.
    pub fn sparse(self) -> Map {
        let _ = unsafe { rustix::mm::madvise(self.0, self.1, rustix::mm::Advice::Random) };
        self
    }
    /// Sans ligatures, comme foot : elles redessinent ce qu'on vient de taper.
    /// La table des substitutions change de nom, dans cette copie en mémoire
    /// seulement ; le nouveau garde l'ordre alphabétique que les lecteurs exigent.
    fn unligated(self) -> Map {
        use rustix::mm::{mprotect, MprotectFlags};
        let b = self.as_ref();
        let int = |at: usize, n: usize| b.get(at..at + n).map(|v| v.iter().fold(0usize, |a, x| a << 8 | *x as usize));
        // Un recueil de polices : la première.
        let base = if b.starts_with(b"ttcf") { int(12, 4) } else { Some(0) };
        let at = base.and_then(|o| Some((0..int(o + 4, 2)?).map(|i| o + 12 + 16 * i).find(|i| b.get(*i..i + 4) == Some(b"GSUB"))? + 3));
        let Some(at) = at else { return self };
        // Celle des Mac à puce Apple, multiple de celle des autres.
        const PAGE: usize = if cfg!(target_os = "macos") { 16384 } else { 4096 };
        // SAFETY : `at` est dans le fichier ; copie privée, encore à nous seuls.
        unsafe {
            let page = self.0.cast::<u8>().add(at / PAGE * PAGE).cast();
            if mprotect(page, PAGE, MprotectFlags::READ | MprotectFlags::WRITE).is_ok() {
                self.0.cast::<u8>().add(at).write(b'X');
                let _ = mprotect(page, PAGE, MprotectFlags::READ);
            }
        }
        self
    }
    /// Oublie les pages lues ; elles reviendront du cache disque au besoin.
    pub fn forget(&self) {
        // macOS reprend de lui-même les pages d'un fichier.
        #[cfg(not(target_os = "macos"))]
        let _ = unsafe { rustix::mm::madvise(self.0, self.1, rustix::mm::Advice::LinuxDontNeed) };
    }
}
impl AsRef<[u8]> for Map {
    fn as_ref(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.0.cast(), self.1) }
    }
}
impl Drop for Map {
    fn drop(&mut self) {
        if self.2 {
            let _ = unsafe { rustix::mm::munmap(self.0, self.1) };
        }
    }
}

/// Livrées avec le programme, pour que tout s'affiche partout pareil. JetBrains Mono Nerd est
/// sans ligatures, et ses gras et italiques sans les icônes, prises dans la première.
macro_rules! font {
    ($f:literal) => {
        (concat!("/", $f), include_bytes!(concat!("../assets/fonts/", $f)))
    };
}
type BuiltIn = (&'static str, &'static [u8]);
const INTER: BuiltIn = font!("InterVariable.ttf");
const MONO: BuiltIn = font!("JetBrainsMonoNerd-Regular.ttf");
const BOLD: BuiltIn = font!("JetBrainsMonoNerd-Bold.ttf");
const ITALIC: BuiltIn = font!("JetBrainsMonoNerd-Italic.ttf");
const BOLD_ITALIC: BuiltIn = font!("JetBrainsMonoNerd-BoldItalic.ttf");

enum Face {
    File(PathBuf),
    BuiltIn(BuiltIn),
}

pub fn is_font(f: &std::path::Path) -> bool {
    use std::io::Read;
    let mut b = [0; 4];
    f.is_file() && std::fs::File::open(f).and_then(|mut f| f.read_exact(&mut b)).is_ok() && matches!(&b, [0, 1, 0, 0] | b"OTTO" | b"ttcf" | b"true")
}

pub fn fonts(cfg: &Config) -> FontDefinitions {
    let mut maps: std::collections::HashMap<(PathBuf, bool), Arc<Map>> = Default::default();
    let mut d = FontDefinitions::default();
    let mut ui = None;
    let mut add = |face: Option<Face>, name: &str, fams: &[(FontFamily, bool)]| {
        let Some(face) = face else { return };
        // Le terminal et les textes à chasse fixe.
        let mono = name.starts_with("mono");
        let f = (match &face { Face::File(f) => f.clone(), Face::BuiltIn(b) => b.0.into() }, mono);
        let b = match maps.get(&f) {
            Some(b) => b.clone(),
            None => {
                let b = match face {
                    Face::File(f) => Map::open(&f).map(|b| if mono { b.unligated() } else { b }),
                    Face::BuiltIn(b) => Some(Map::built_in(b.1)),
                };
                let Some(b) = b.map(Arc::new) else { return };
                maps.insert(f, b.clone());
                b
            }
        };
        if name == "ui" {
            ui = Some(b.clone());
        }
        d.font_data.insert(name.into(), Arc::new(FontData::from_blob(b, 0)));
        for (fam, first) in fams {
            let l = d.families.entry(fam.clone()).or_default();
            if *first { l.insert(0, name.into()) } else { l.push(name.into()) }
        }
    };
    // Un fichier qui n'est pas une police arrêterait tout : on l'ignore.
    let chosen = |c: &str| Some(c).filter(|c| !c.is_empty()).map(crate::util::expand_tilde).filter(|f| is_font(f));
    let system = |f: &str| first_existing([f]).map(Face::File);
    let h = home();
    let mono = h.join(".local/share/fonts/MonolisaNerd/MonolisaNerd-Regular.ttf");
    let (p, m) = (FontFamily::Proportional, FontFamily::Monospace);
    add(Some(chosen(&cfg.police).map_or(Face::BuiltIn(INTER), Face::File)), "ui", &[(p.clone(), true)]);
    let own = chosen(&cfg.police_mono);
    let lisa = own.is_none() && is_font(&mono);
    let face = own.clone().or_else(|| lisa.then(|| mono.clone()));
    add(Some(face.map_or(Face::BuiltIn(MONO), Face::File)), "mono", &[(m.clone(), true)]);
    let mut styles = vec![];
    // Icônes des menus : une police Nerd contient celles de VS Code.
    let icons = FontFamily::Name("icones".into());
    add(Some(Face::BuiltIn(MONO)), "icones", &[(icons.clone(), true)]);
    // Replis pour les noms exotiques ; le CJK (20 Mo) n'est chargé qu'au besoin.
    add(system("/usr/share/fonts/noto/NotoSans-Regular.ttf"), "repli-icones", &[(icons, false)]);
    // Monolisa Nerd a les icônes Nerd, mais peu de flèches et de symboles
    // techniques ou mathématiques : les Noto les apportent.
    let noto = ["Sans", "SansSymbols2", "SansMono", "SansSymbols", "SansMath"].map(|n| format!("/usr/share/fonts/noto/Noto{n}-Regular.ttf"));
    for (i, f) in noto.iter().enumerate() {
        add(system(f), &format!("repli{i}"), &[(p.clone(), false), (m.clone(), false)]);
    }
    // Terminal : vrais gras et italiques de la même police.
    for (name, style, built_in) in [("mono-gras", "Bold", BOLD), ("mono-italique", "RegularItalic", ITALIC), ("mono-gras-italique", "BoldItalic", BOLD_ITALIC)] {
        let f = mono.with_file_name(format!("MonolisaNerd-{style}.ttf"));
        let fam = FontFamily::Name(name.into());
        let face = if lisa { Some(f).filter(|f| is_font(f)).map(Face::File) } else { own.is_none().then_some(Face::BuiltIn(built_in)) };
        add(face, name, &[(fam.clone(), true)]);
        styles.push(fam);
    }
    for fam in styles {
        let base = d.families[&m].clone();
        d.families.entry(fam).or_default().extend(base);
    }
    // Graisses de la comparaison, tirées du même fichier s'il est variable.
    for (name, weight) in [("ui-medium", 500.0), ("ui-semibold", 600.0), ("ui-bold", 700.0)] {
        let mut l = d.families[&p].clone();
        if let Some(b) = &ui {
            let coords = egui::epaint::text::VariationCoords::new([(b"wght", weight)]);
            let face = FontData::from_blob(b.clone(), 0).tweak(egui::FontTweak { coords, ..Default::default() });
            d.font_data.insert(name.into(), Arc::new(face));
            l.insert(0, name.into());
        }
        d.families.insert(FontFamily::Name(name.into()), l);
    }
    d
}

pub fn needs_cjk(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x1100..=0x11ff | 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xffef))
}

pub fn add_cjk(d: &mut FontDefinitions) -> bool {
    const CJK: &str = if cfg!(target_os = "macos") { "/System/Library/Fonts/Supplemental/Arial Unicode.ttf" } else { "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc" };
    let Some(b) = first_existing([CJK]).and_then(|f| Map::open(&f)) else { return false };
    d.font_data.insert("cjk".into(), Arc::new(FontData::from_blob(Arc::new(b), 0)));
    for l in d.families.values_mut() {
        l.push("cjk".into());
    }
    true
}

/// Polices installées qui ont ces caractères, dans l'ordre de fontconfig, comme
/// le fait foot. Une centaine de millisecondes : jamais dans le fil d'affichage.
pub fn seek_fonts(want: &[char]) -> Vec<(PathBuf, u32)> {
    #[cfg(target_os = "macos")]
    return crate::mac::seek_fonts(want);
    #[cfg(not(target_os = "macos"))]
    {
    let out = std::process::Command::new("fc-match").args(["-s", "monospace", "--format", "%{file}|%{index}|%{color}|%{outline}|%{charset}\n"]).output();
    out.map(|o| pick_fonts(&String::from_utf8_lossy(&o.stdout), want)).unwrap_or_default().into_iter().filter(|f| is_font(&f.0)).collect()
    }
}

fn pick_fonts(list: &str, want: &[char]) -> Vec<(PathBuf, u32)> {
    let mut left: Vec<u32> = want.iter().map(|c| *c as u32).collect();
    let mut v = vec![];
    for l in list.lines() {
        let f: Vec<&str> = l.splitn(5, '|').collect();
        // Ni bitmaps ni emojis en couleur : egui ne dessine que des contours.
        let [file, index, color, outline, set] = f[..] else { continue };
        if left.is_empty() || color == "True" || outline == "False" {
            continue;
        }
        let has: Vec<(u32, u32)> = set
            .split_whitespace()
            .filter_map(|r| {
                let (a, b) = r.split_once('-').unwrap_or((r, r));
                Some((u32::from_str_radix(a, 16).ok()?, u32::from_str_radix(b, 16).ok()?))
            })
            .collect();
        let n = left.len();
        left.retain(|c| !has.iter().any(|(a, b)| (a..=b).contains(&c)));
        if left.len() < n {
            // Les 16 bits du haut désignent une variante d'une police variable.
            v.push((file.into(), index.parse::<u32>().unwrap_or(0) & 0xffff));
        }
    }
    v
}

/// Ajoute une police de secours, après toutes les autres.
pub fn add_spare(d: &mut FontDefinitions, file: &std::path::Path, index: u32) {
    let name = format!("secours {} {index}", file.display());
    if d.font_data.contains_key(&name) {
        return;
    }
    let Some(b) = Map::open(file) else { return };
    d.font_data.insert(name.clone(), Arc::new(FontData::from_blob(Arc::new(b), index)));
    for l in d.families.values_mut() {
        l.push(name.clone());
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Folder,
    Image,
    Video,
    Audio,
    Archive,
    Code,
    Doc,
    Exec,
    Other,
}

pub fn kind(e: &crate::listing::Entry) -> Kind {
    kind_of(&e.name, e.is_dir, e.exec() && !e.broken)
}

pub fn kind_of(name: &str, is_dir: bool, exec: bool) -> Kind {
    if is_dir {
        return Kind::Folder;
    }
    if crate::archive::is_archive(name) {
        return Kind::Archive;
    }
    let mut b = [0u8; 8];
    let x = crate::util::split_ext(name).1.trim_start_matches('.').as_bytes();
    if x.len() <= 8 && !x.is_empty() {
        b[..x.len()].copy_from_slice(x);
        b.make_ascii_lowercase();
        match std::str::from_utf8(&b[..x.len()]).unwrap_or("") {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" | "tif" | "tiff" | "heic" | "avif" | "psd" | "xcf" => return Kind::Image,
            "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "mpg" | "ts" | "wmv" | "flv" => return Kind::Video,
            "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" => return Kind::Audio,
            "gz" | "xz" | "zst" | "bz2" => return Kind::Archive,
            "rs" | "py" | "js" | "tsx" | "jsx" | "mjs" | "php" | "c" | "h" | "cpp" | "hpp" | "go" | "java" | "rb" | "lua" | "sh" | "zsh" | "bash" | "html" | "css" | "scss"
            | "vue" | "json" | "toml" | "yaml" | "yml" | "xml" | "sql" | "qml" | "nix" => return Kind::Code,
            "pdf" | "doc" | "docx" | "odt" | "xls" | "xlsx" | "ods" | "csv" | "ppt" | "pptx" | "md" | "txt" | "rtf" | "epub" => return Kind::Doc,
            _ => {}
        }
    }
    if exec { Kind::Exec } else { Kind::Other }
}

/// Icône d'un fichier ou dossier, 16 points. `fade` : 1 pour un élément normal,
/// moins s'il est caché ou coupé.
pub fn icon(p: &Painter, c: Pos2, k: Kind, name: &str, th: &Theme, fade: f32) {
    crate::icons::paint(p, c, crate::icons::pick(k, name), th, fade);
}

/// Coche du compteur de sélection.
pub fn check(p: &Painter, c: Pos2, on: bool, col: Color32) {
    let r = Rect::from_center_size(c, vec2(16.0, 16.0));
    p.rect_stroke(r, 4.0, Stroke::new(1.4, if on { col } else { alpha(col, 0.55) }), StrokeKind::Inside);
    if on {
        p.line(vec![c + vec2(-3.8, 0.2), c + vec2(-1.0, 3.0), c + vec2(4.0, -3.0)], Stroke::new(1.8, col));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polices_de_secours() {
        let l = "/a.ttf|0|False|True|20-7e e01\n/emoji.ttf|0|True|True|1f680\n/b.ttc|65538|False|True|905-939 e01-e3a\n/c.pcf|0|False|False|5d0\n";
        assert_eq!(pick_fonts(l, &['ก']), [("/a.ttf".into(), 0)]);
        assert_eq!(pick_fonts(l, &['ह', '🚀', 'א']), [("/b.ttc".into(), 2)]);
        assert!(pick_fonts("", &['x']).is_empty());
    }

    /// Un caractère que la liste fixe n'a pas, trouvé puis affichable.
    #[test]
    fn secours_reel() {
        let c = 'ก';
        let found = seek_fonts(&[c]);
        if found.is_empty() {
            return; // pas de police thaïe sur cette machine
        }
        let mut d = fonts(&Config::default());
        let has = |d: &FontDefinitions| {
            let ctx = egui::Context::default();
            ctx.set_fonts(d.clone());
            let mut yes = false;
            let mut out = ctx.run_ui(Default::default(), |ui| yes = ui.fonts_mut(|x| x.has_glyph(&egui::FontId::monospace(12.0), c)));
            out.textures_delta.clear();
            yes
        };
        assert!(!has(&d));
        found.iter().for_each(|f| add_spare(&mut d, &f.0, f.1));
        assert!(has(&d));
    }

    /// Ce qu'affiche Claude, et un échantillon de chaque famille de symboles.
    #[test]
    fn le_terminal_a_tous_ses_caracteres() {
        if !std::path::Path::new("/usr/share/fonts/noto/NotoSansMath-Regular.ttf").exists() {
            return; // machine sans les Noto
        }
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts(&Config::default()));
        let mut none = String::new();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let f = egui::FontId::monospace(12.0);
            none = "⎿✶✻✢✽✳❯…←↓↑→⏸⏵∷·●○◯☐☒✔✘⚠⏺⧉⇡⇣↳⤷⌘⏎⌫∀∑≠①Ⓐ⟨⟩⬢◐⠋\u{e0b0}\u{f0c4}".chars().filter(|c| !ui.fonts_mut(|x| x.has_glyph(&f, *c))).collect();
        });
        out.textures_delta.clear();
        assert!(none.is_empty(), "absents : {none}");
        assert!(!is_font(std::path::Path::new("/etc/passwd")));
    }

    #[test]
    fn sans_ligatures() {
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts(&Config::default()));
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let f = egui::FontId::monospace(20.0);
            // Dans le mot ou tout seul, chaque signe garde le même dessin.
            let looks = |s: &str| ui.painter().layout_no_wrap(s.into(), f.clone(), Color32::WHITE).rows[0].glyphs.iter().map(|g| g.uv_rect.size).collect::<Vec<_>>();
            for s in ["=>", "!=", "->", "==", "fi"] {
                let alone: Vec<_> = s.chars().flat_map(|c| looks(&c.to_string())).collect();
                // Un pixel d'écart au plus : le décalage du signe sur la grille.
                assert!(looks(s).iter().zip(&alone).all(|(a, b)| (*a - *b).abs().max_elem() <= 1.0), "{s} : {:?} {alone:?}", looks(s));
            }
        });
        out.textures_delta.clear();
    }
}
