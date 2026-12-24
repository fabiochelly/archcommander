//! Emojis en couleur, tirés de Noto Color Emoji. egui ne sait dessiner que des
//! contours : ces images-là lui sont données toutes faites, à la bonne taille,
//! et seulement pour les caractères qu'aucune police ne contient.

use crate::theme::Map;
use egui::epaint::text::{GlyphBitmap, GlyphRasterizer, GlyphRasterizerRequest, RasterizedGlyph};
use egui::{vec2, Color32, ColorImage};
use image::imageops::{resize, FilterType};
use skrifa::bitmap::{BitmapData, BitmapStrikes};
use skrifa::instance::Size;
use skrifa::{FontRef, MetadataProvider};
use std::sync::OnceLock;

const FILE: &str = "/usr/share/fonts/noto/NotoColorEmoji.ttf";
/// Largeur, en hauteurs de police : tient dans deux cases du terminal.
const WIDE: f32 = 1.16;

pub fn install(ctx: &egui::Context) {
    ctx.add_glyph_rasterizer(GlyphRasterizer::new("archcommander::emoji", draw));
}

fn font() -> Option<FontRef<'static>> {
    // Ouverte au premier emoji ; seules les pages lues comptent.
    static FONT: OnceLock<Option<Map>> = OnceLock::new();
    let map = FONT.get_or_init(|| Map::open(FILE.as_ref()).map(Map::sparse)).as_ref()?;
    FontRef::new(map.as_ref()).ok()
}

pub fn has(c: char) -> bool {
    font().is_some_and(|f| f.charmap().map(c).is_some())
}

fn draw(r: &GlyphRasterizerRequest<'_>) -> Option<RasterizedGlyph> {
    let font = font()?;
    let id = font.charmap().map(r.cluster.chars().next()?)?;
    let g = BitmapStrikes::new(&font).glyph_for_size(Size::new(r.font_size_px), id)?;
    let BitmapData::Png(png) = g.data else { return None };
    let mut img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.into_rgba8();
    // Prémultiplié avant de réduire : pas de liseré sombre sur les bords.
    for p in img.pixels_mut() {
        p.0 = Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]).to_array();
    }
    let k = r.font_size_px * WIDE / img.width().max(1) as f32;
    let (w, h) = ((img.width() as f32 * k).round().max(1.0), (img.height() as f32 * k).round().max(1.0));
    let img = resize(&img, w as u32, h as u32, FilterType::Triangle);
    let px = img.pixels().map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3])).collect();
    // Posé un peu sous la ligne de base, comme les lettres à jambage.
    let offset_px = vec2(0.0, -(h * 0.8).round());
    Some(RasterizedGlyph { bitmap: GlyphBitmap { image: ColorImage::new([w as usize, h as usize], px), offset_px, is_color: true }, advance_px: w })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn en_couleur() {
        if !std::path::Path::new(FILE).exists() {
            return;
        }
        let ask = |cluster| draw(&GlyphRasterizerRequest { cluster, family: &egui::FontFamily::Monospace, font_size_px: 24.0, subpixel_offset_px: 0.0 });
        for c in ["🚀", "✅", "😀", "🔥", "🤖", "🧪"] {
            let g = ask(c).unwrap_or_else(|| panic!("{c} absent"));
            assert_eq!(g.bitmap.image.resolution()[0], 28);
            assert!(g.bitmap.image.pixels().iter().any(|p| p.a() > 200 && (p.r().abs_diff(p.b()) > 40 || p.g().abs_diff(p.r()) > 40)), "{c} sans couleur");
        }
        assert!(ask("ก").is_none() && !has('ก') && has('✅'));
    }
}
