//! Icônes de fichiers : des SVG rastérisés par resvg à la taille exacte en
//! pixels, puis dessinés pixel pour pixel. Une seule texture pour toutes.

use crate::theme::{alpha, Kind, Theme};
use egui::{pos2, vec2, Color32, ColorImage, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions};
use std::sync::{Arc, Mutex};

macro_rules! icons {
    ($($v:ident = $f:literal),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Debug)]
        pub enum Icon { $($v),* }
        const SVG: &[&str] = &[$(include_str!(concat!("../assets/icons/", $f, ".svg"))),*];
    };
}
icons! {
    Folder = "folder", Archive = "archive", Image = "image", Video = "video", Audio = "audio", Pdf = "pdf", Doc = "doc",
    Sheet = "tableur", Slides = "diapos", Plain = "fichier", Code = "code", Program = "programme", Config = "config", Css = "css",
    Csv = "csv", Docker = "docker", EditorConfig = "editorConfig", Font = "font", Html = "html", Ignored = "ignored", Js = "javaScript",
    Json = "json", Markdown = "markdown", Patch = "patch", Php = "php", Properties = "properties", Python = "python", Shell = "shell",
    Terminal = "terminal", Claude = "claude", Eject = "ejecter", EmptyTrash = "vider", Restore = "restaurer", Extract = "extraire", Disk = "disque", Memory = "memoire", Network = "reseau", Computer = "ordinateur",
    CopyTo = "copier", MoveTo = "deplacer", Lock = "cadenas", Compress = "compresser", Search = "loupe", Lines = "lignes", Place = "dossier", Pencil = "crayon", Add = "ajouter", Person = "personne", Server = "serveur",
    Sql = "sql", Text = "text", Toml = "toml", Ts = "typeScript", Xml = "xml", Yaml = "yaml",
}

pub fn pick(k: Kind, name: &str) -> Icon {
    match k {
        Kind::Folder => return Icon::Folder,
        Kind::Archive => return Icon::Archive,
        Kind::Video => return Icon::Video,
        Kind::Audio => return Icon::Audio,
        _ => {}
    }
    // Sans allocation : appelé pour chaque ligne de chaque image.
    let mut b = [0u8; 10];
    let x = name.rsplit_once('.').map_or("", |x| x.1).as_bytes();
    let x = if x.len() <= b.len() {
        b[..x.len()].copy_from_slice(x);
        b.make_ascii_lowercase();
        std::str::from_utf8(&b[..x.len()]).unwrap_or("")
    } else {
        ""
    };
    match name {
        "Dockerfile" | "Containerfile" => return Icon::Docker,
        ".gitignore" | ".dockerignore" | ".ignore" => return Icon::Ignored,
        ".editorconfig" => return Icon::EditorConfig,
        _ if name.starts_with(".env") => return Icon::Config,
        _ => {}
    }
    match x {
        "php" | "phtml" => Icon::Php,
        "py" | "pyi" => Icon::Python,
        "js" | "mjs" | "cjs" | "jsx" => Icon::Js,
        "ts" | "tsx" | "mts" => Icon::Ts,
        "css" | "scss" | "sass" | "less" => Icon::Css,
        "html" | "htm" | "twig" | "vue" => Icon::Html,
        "json" | "jsonc" | "lock" => Icon::Json,
        "md" | "markdown" => Icon::Markdown,
        "sh" | "bash" | "zsh" | "fish" => Icon::Shell,
        "sql" | "db" | "sqlite" | "sqlite3" => Icon::Sql,
        "xml" | "xsl" | "qml" => Icon::Xml,
        "yml" | "yaml" => Icon::Yaml,
        "toml" => Icon::Toml,
        "ini" | "conf" | "cfg" | "env" | "htaccess" | "desktop" | "service" => Icon::Config,
        "properties" => Icon::Properties,
        "patch" | "diff" => Icon::Patch,
        "ttf" | "otf" | "woff" | "woff2" | "ttc" => Icon::Font,
        "pdf" => Icon::Pdf,
        "csv" | "tsv" => Icon::Csv,
        "xls" | "xlsx" | "ods" => Icon::Sheet,
        "ppt" | "pptx" | "odp" => Icon::Slides,
        "txt" | "log" | "rst" => Icon::Text,
        _ => match k {
            Kind::Image => Icon::Image,
            Kind::Code => Icon::Code,
            Kind::Doc => Icon::Doc,
            Kind::Exec => Icon::Program,
            _ => Icon::Plain,
        },
    }
}

#[derive(Default)]
struct Atlas {
    tex: Option<TextureHandle>,
    /// Taille d'une icône en pixels, accent et clarté : ce dont dépend la texture.
    key: Key,
}

const COLS: usize = 8;

type Key = (usize, Color32, bool);
/// Planche dessinée d'avance, avant même l'ouverture de la fenêtre.
static READY: Mutex<Option<(Key, ColorImage)>> = Mutex::new(None);

pub fn prepare(ppp: f32, th: &Theme) {
    let px = (16.0 * ppp).round().max(1.0) as usize;
    let img = atlas(px, th);
    *READY.lock().unwrap() = Some(((px, th.accent, th.dark), img));
}

fn atlas(px: usize, th: &Theme) -> ColorImage {
    use rayon::prelude::*;
    let cell = px + 2;
    let (w, h) = (COLS * cell, SVG.len().div_ceil(COLS) * cell);
    let mut img = vec![Color32::TRANSPARENT; w * h];
    let all: Vec<_> = SVG.par_iter().enumerate().map(|(i, s)| raster(&tinted(s, i == 0, th), px)).collect();
    for (i, v) in all.into_iter().enumerate() {
        let (x0, y0) = (i % COLS * cell, i / COLS * cell);
        for (j, q) in v.into_iter().enumerate() {
            img[(y0 + j / px) * w + x0 + j % px] = q;
        }
    }
    ColorImage::new([w, h], img)
}

/// Icône de bouton dans une seule couleur.
pub fn mono(icon: Icon, c: Color32, px: usize) -> Vec<Color32> {
    let hex = format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b());
    raster(&SVG[icon as usize].replace("#010203", &hex).replace("#010204", &hex), px)
}

/// Dessine l'icône (16 points) centrée en `c`.
pub fn paint(p: &Painter, c: Pos2, icon: Icon, th: &Theme, fade: f32) {
    tinted_paint(p, c, icon, th, alpha(Color32::WHITE, fade));
}

/// Icône blanche, teintée au dessin : sa couleur change sans refaire la planche.
pub fn tinted_paint(p: &Painter, c: Pos2, icon: Icon, th: &Theme, tint: Color32) {
    let mut s = Sheet::new(p, th);
    s.add(c, icon, tint);
    p.add(s.shape());
}

/// Plusieurs icônes en un seul dessin. Mêlée au texte, chacune en coûte deux
/// à la carte : le sien, et celui du texte qui la suit.
pub struct Sheet {
    ppp: f32,
    px: usize,
    mesh: egui::Mesh,
}

impl Sheet {
    pub fn new(p: &Painter, th: &Theme) -> Self {
        let ppp = p.pixels_per_point();
        let px = (16.0 * ppp).round().max(1.0) as usize;
        let key = (px, th.accent, th.dark);
        let cache = p.ctx().data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<Atlas>>>(Id::unique("icones")).clone());
        let mut a = cache.lock().unwrap();
        if a.tex.is_none() || a.key != key {
            let img = READY.lock().unwrap().take().filter(|r| r.0 == key).map_or_else(|| atlas(px, th), |r| r.1);
            a.tex = Some(p.ctx().load_texture("icones", img, TextureOptions::LINEAR));
            a.key = key;
        }
        Sheet { ppp, px, mesh: egui::Mesh::with_texture(a.tex.as_ref().unwrap().id()) }
    }

    /// Ajoute l'icône (16 points) centrée en `c`.
    pub fn add(&mut self, c: Pos2, icon: Icon, tint: Color32) {
        let (ppp, px) = (self.ppp, self.px);
        let cell = px + 2;
        let rows = SVG.len().div_ceil(COLS);
        let i = icon as usize;
        let k = vec2((COLS * cell) as f32, (rows * cell) as f32);
        let o = vec2((i % COLS * cell) as f32, (i / COLS * cell) as f32);
        let uv = Rect::from_min_size((o / k).to_pos2(), egui::Vec2::splat(px as f32) / k);
        // Sur des pixels entiers : chaque texel tombe sur un pixel.
        let min = pos2((c.x * ppp - px as f32 / 2.0).round() / ppp, (c.y * ppp - px as f32 / 2.0).round() / ppp);
        self.mesh.add_rect_with_uv(Rect::from_min_size(min, egui::Vec2::splat(px as f32 / ppp)), uv, tint);
    }

    pub fn shape(self) -> egui::Shape {
        if self.mesh.is_empty() { egui::Shape::Noop } else { egui::Shape::mesh(self.mesh) }
    }
}

/// Dossiers aux couleurs du thème ; palette claire d'IntelliJ sur fond clair.
fn tinted(svg: &str, folder: bool, th: &Theme) -> String {
    let hex = |c: Color32| format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b());
    // Icônes des boutons : couleurs du thème, sous un nom de convention.
    let mut s = svg.replace("#010203", &hex(th.accent)).replace("#010204", &hex(th.red));
    if folder {
        s = s.replace("#25324D", &hex(crate::theme::mix(th.bg, th.accent, 0.3))).replace("#548AF7", &hex(th.accent));
    }
    if !th.dark {
        for (a, b) in [
            ("#43454A", "#EBECF0"), ("#CED0D6", "#6C707E"), ("#25324D", "#E7EFFD"), ("#548AF7", "#3574F0"), ("#253627", "#F2FCF3"), ("#57965C", "#208A3C"),
            ("#45322B", "#FFF4EB"), ("#C77D55", "#E66D17"), ("#402929", "#FFF7F7"), ("#DB5C5C", "#DB3B4B"), ("#2F2936", "#FAF5FF"), ("#A571E6", "#834DF0"),
        ] {
            s = s.replace(a, b);
        }
    }
    s
}

pub fn raster(svg: &str, px: usize) -> Vec<Color32> {
    use resvg::{tiny_skia, usvg};
    let blank = vec![Color32::TRANSPARENT; px * px];
    let (Ok(t), Some(mut m)) = (usvg::Tree::from_str(svg, &Default::default(), &Default::default()), tiny_skia::Pixmap::new(px as u32, px as u32)) else { return blank };
    let k = px as f32 / t.size().width().max(t.size().height());
    resvg::render(&t, tiny_skia::Transform::from_scale(k, k), &mut m.as_mut());
    m.data().chunks_exact(4).map(|c| Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3])).collect()
}

/// L'icône de l'application, pour « À propos ». Dessinée à l'ouverture, et sa
/// texture disparaît avec la boîte.
pub fn logo(ctx: &egui::Context, side: f32) -> TextureHandle {
    let px = (side * ctx.pixels_per_point()).round() as usize;
    let img = ColorImage::new([px, px], raster(include_str!("../assets/logo/archcommander.svg"), px));
    ctx.load_texture("logo", img, TextureOptions::LINEAR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toutes_les_icones_se_dessinent() {
        for (i, s) in SVG.iter().enumerate() {
            assert!(raster(s, 32).iter().any(|c| c.a() > 180), "icône {i}");
        }
        assert_eq!(pick(Kind::Code, "a.PHP"), Icon::Php);
        assert_eq!(pick(Kind::Other, "sans"), Icon::Plain);
    }
}
