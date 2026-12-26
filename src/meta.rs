//! Ce qu'une photo, une vidéo ou un morceau dit de lui-même : date de prise de
//! vue, appareil, titre… EXIF lu ici, le reste par ffprobe s'il est installé.

use crate::theme::{kind_of, Kind};
use crate::util::{local, Local};
use std::path::Path;

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Meta {
    pub dim: Option<(u32, u32)>,
    pub taken: Option<Local>,
    pub camera: String,
    pub lens: String,
    pub artist: String,
    pub title: String,
    pub album: String,
    /// Sur deux chiffres au moins.
    pub track: String,
}

const RAW: &[&str] = &["cr2", "cr3", "nef", "arw", "dng", "orf", "rw2", "raf", "pef", "srw", "heic", "heif", "tif", "tiff"];

#[derive(Clone, Copy, PartialEq)]
pub enum Media {
    Photo,
    Video,
    Audio,
}

pub fn media(name: &str) -> Option<Media> {
    let ext = crate::util::split_ext(name).1.to_lowercase();
    match kind_of(name, false, false) {
        Kind::Image => Some(Media::Photo),
        Kind::Video => Some(Media::Video),
        Kind::Audio => Some(Media::Audio),
        _ => RAW.contains(&ext.as_str()).then_some(Media::Photo),
    }
}

/// « 2024:07:14 15:32:10 » ou « 2024-07-14T15:32:10Z » ; les dates vides ou absurdes, non.
fn parse(s: &str) -> Option<Local> {
    let v: Vec<i32> = s.split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).take(6).filter_map(|x| x.parse().ok()).collect();
    let &[y, mo, d, h, mi, s] = &v[..] else { return None };
    ((1980..=2200).contains(&y) && (1..=12).contains(&mo) && (1..=31).contains(&d) && h < 24 && mi < 60 && s < 61).then_some(Local { y, mo, d, h, mi, s })
}

/// Heure universelle, comme l'écrivent les vidéos, vers l'heure d'ici.
fn from_utc(l: Local) -> Local {
    // SAFETY : `tm` est entièrement initialisée, timegm ne garde rien.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        (tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec) = (l.y - 1900, l.mo - 1, l.d, l.h, l.mi, l.s);
        local(libc::timegm(&mut tm) as i64)
    }
}

/// Utilisable dans un nom de fichier.
fn tidy(s: &str) -> String {
    s.replace('/', "-").replace(char::is_control, " ").trim().into()
}

fn photo(p: &Path) -> Meta {
    let mut m = Meta { dim: image::ImageReader::open(p).ok().and_then(|r| r.with_guessed_format().ok()).and_then(|r| r.into_dimensions().ok()), ..Default::default() };
    let Ok(f) = std::fs::File::open(p) else { return m };
    let Ok(x) = exif::Reader::new().continue_on_error(true).read_from_container(&mut std::io::BufReader::new(f)).or_else(|e| e.distill_partial_result(|_| {})) else { return m };
    use exif::{In, Tag, Value};
    let text = |t| match x.get_field(t, In::PRIMARY).map(|f| &f.value) {
        Some(Value::Ascii(v)) => v.first().map_or(String::new(), |b| tidy(&String::from_utf8_lossy(b))),
        _ => String::new(),
    };
    m.taken = parse(&text(Tag::DateTimeOriginal)).or_else(|| parse(&text(Tag::DateTimeDigitized)));
    (m.camera, m.lens) = (text(Tag::Model), text(Tag::LensModel));
    let num = |t| x.get_field(t, In::PRIMARY).and_then(|f| f.value.get_uint(0));
    m.dim = m.dim.or_else(|| Some((num(Tag::PixelXDimension)?, num(Tag::PixelYDimension)?)));
    m
}

fn probe(p: &Path, video: bool) -> Option<Meta> {
    let s = crate::card::ask("ffprobe", &["-v", "error", "-show_format", "-show_streams", "-of", "json", "-i"], p)?;
    Some(probed(&serde_json::from_str(&s).ok()?, video))
}

fn probed(v: &serde_json::Value, video: bool) -> Meta {
    let streams = v["streams"].as_array().map_or(&[][..], |s| s);
    // Les étiquettes sont celles du fichier ou, en Ogg, celles de la piste.
    let tag = |k: &str| {
        let of = |v: &serde_json::Value| v["tags"].as_object()?.iter().find(|x| x.0.eq_ignore_ascii_case(k))?.1.as_str().map(tidy).filter(|s| !s.is_empty());
        of(&v["format"]).or_else(|| streams.iter().find_map(of)).unwrap_or_default()
    };
    let n = tag("track");
    let n = n.split(['-', ' ']).next().unwrap_or("");
    let mut m = Meta { artist: tag("artist"), title: tag("title"), album: tag("album"), track: n.parse::<u32>().map_or(n.into(), |n| format!("{n:02}")), ..Default::default() };
    if video {
        m.taken = parse(&tag("com.apple.quicktime.creationdate")).or_else(|| parse(&tag("creation_time")).map(from_utc));
        m.camera = tag("com.apple.quicktime.model");
        m.dim = streams.iter().find(|s| s["codec_type"] == "video").and_then(|s| Some((s["width"].as_u64()? as u32, s["height"].as_u64()? as u32)));
    }
    m
}

pub fn read(p: &Path) -> Meta {
    match media(&p.file_name().unwrap_or_default().to_string_lossy()) {
        Some(Media::Photo) => photo(p),
        Some(k) => probe(p, k == Media::Video).unwrap_or_default(),
        None => Meta::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_et_etiquettes() {
        let l = Local { y: 2024, mo: 7, d: 14, h: 15, mi: 32, s: 10 };
        assert_eq!((parse("2024:07:14 15:32:10"), parse("2024-07-14T15:32:10+0200")), (Some(l), Some(l)));
        assert_eq!((parse("0000:00:00 00:00:00"), parse("    :  :  "), parse("1904-01-01T00:00:00Z")), (None, None, None));
        let v = serde_json::json!({"format": {"tags": {"TITLE": "AC/DC", "track": "3/12", "creation_time": "2024-07-14T15:32:10.000000Z"}}, "streams": [{"codec_type": "video", "width": 1920, "height": 1080, "tags": {"artist": "Lui"}}]});
        let m = probed(&v, true);
        assert_eq!((m.title.as_str(), m.artist.as_str(), m.track.as_str(), m.dim), ("AC-DC", "Lui", "03", Some((1920, 1080))));
        assert_eq!(m.taken, Some(from_utc(l)));
        assert_eq!(probed(&v, false).taken, None);
    }

    /// EXIF minimal : le modèle dans le premier répertoire, la date dans le second.
    #[test]
    fn exif_d_un_jpeg() {
        let mut t: Vec<u8> = b"II*\0\x08\0\0\0".into();
        let e = |tag: u16, ty: u16, n: u32, v: [u8; 4]| [&tag.to_le_bytes()[..], &ty.to_le_bytes(), &n.to_le_bytes(), &v].concat();
        t.extend(2u16.to_le_bytes());
        t.extend(e(0x0110, 2, 4, *b"R/6\0"));
        t.extend(e(0x8769, 4, 1, 38u32.to_le_bytes()));
        t.extend([0; 4]);
        t.extend(1u16.to_le_bytes());
        t.extend(e(0x9003, 2, 20, 56u32.to_le_bytes()));
        t.extend([0; 4]);
        assert_eq!(t.len(), 56);
        t.extend(b"2024:07:14 15:32:10\0");
        let mut j = vec![];
        image::DynamicImage::new_rgb8(7, 5).write_to(&mut std::io::Cursor::new(&mut j), image::ImageFormat::Jpeg).unwrap();
        let app = [&[0xff, 0xe1][..], &(t.len() as u16 + 8).to_be_bytes(), b"Exif\0\0", &t].concat();
        j.splice(2..2, app);
        let p = std::env::temp_dir().join(format!("ac-exif-{}.jpg", std::process::id()));
        std::fs::write(&p, j).unwrap();
        let m = read(&p);
        std::fs::remove_file(p).unwrap();
        assert_eq!(m, Meta { dim: Some((7, 5)), taken: Some(Local { y: 2024, mo: 7, d: 14, h: 15, mi: 32, s: 10 }), camera: "R-6".into(), ..Default::default() });
    }
}
