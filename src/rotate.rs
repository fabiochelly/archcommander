//! Quart de tour sans perte d'un JPEG ou d'un PNG, enregistré sur place.
//!
//! JPEG : seule l'orientation notée dans le fichier (EXIF) change, celle que
//! l'appareil photo y met lui-même. L'image compressée n'est pas touchée, quelle
//! que soit sa taille. PNG : les pixels sont tournés puis recompressés, ce qui
//! n'en change aucun ; profondeur, palette et métadonnées restent.

use i18n::tr;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

type Res<T> = Result<T, String>;

pub fn can(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| ["jpg", "jpeg", "png"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Tourne et remplace le fichier d'un coup, une fois la nouvelle version écrite.
pub fn file(p: &Path, right: bool) -> Res<()> {
    // Deux clics de suite : deux quarts de tour, l'un après l'autre.
    static ONE: Mutex<()> = Mutex::new(());
    static N: AtomicU64 = AtomicU64::new(0);
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let say = |e: io::Error| crate::ops::explain(&e);
    // Un lien reste un lien : c'est sa cible qui tourne.
    let p = &fs::canonicalize(p).map_err(say)?;
    let i = File::open(p).map_err(say)?;
    let m = i.metadata().map_err(say)?;
    if !m.is_file() {
        return Err(tr!("not a file").into());
    }
    let b = fs::read(p).map_err(say)?;
    let new = turned(&b, right)?;
    let tmp = p.with_file_name(format!(".ac-{}-{}-rot.part", std::process::id(), N.fetch_add(1, Relaxed)));
    let r = (|| {
        let mut o = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        o.write_all(&new)?;
        crate::ops::copy_xattrs(&i, &o);
        let own = o.metadata()?;
        if (own.uid(), own.gid()) != (m.uid(), m.gid()) {
            // Celui d'un autre le reste, ou n'est pas touché.
            fchown(&o, Some(m.uid()), Some(m.gid()))?;
        }
        // FAT et partages Windows n'ont pas de droits Unix.
        let _ = o.set_permissions(fs::Permissions::from_mode(m.mode() & 0o7777));
        o.sync_all()?;
        let now = fs::metadata(p)?;
        if (now.len(), now.mtime(), now.mtime_nsec()) != (m.len(), m.mtime(), m.mtime_nsec()) {
            return Err(io::Error::other(tr!("modified in the meantime, nothing was saved")));
        }
        fs::rename(&tmp, p)
    })();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r.map_err(say)
}

fn turned(b: &[u8], right: bool) -> Res<Vec<u8>> {
    if b.starts_with(&[0xff, 0xd8, 0xff]) {
        jpeg(b, right).ok_or(tr!("damaged JPEG file, left as is").into())
    } else if b.starts_with(SIGN) {
        png(b, right)
    } else {
        Err(tr!("neither a JPEG nor a PNG, despite its name").into())
    }
}

/// Orientation EXIF un quart de tour plus loin. 2, 4, 5 et 7 : images en miroir.
fn next(o: u16, right: bool) -> u16 {
    const RING: [[u16; 4]; 2] = [[1, 6, 3, 8], [2, 7, 4, 5]];
    let (r, i) = RING.iter().find_map(|r| Some((r, r.iter().position(|x| *x == o)?))).unwrap_or((&RING[0], 0));
    r[(i + if right { 1 } else { 3 }) % 4]
}

/// Bloc EXIF (TIFF) : lecture dans l'ordre d'octets qu'il annonce.
struct Tiff<'a>(&'a [u8], bool);

impl<'a> Tiff<'a> {
    fn new(b: &'a [u8]) -> Option<Tiff<'a>> {
        match b.get(..4)? {
            b"II*\0" => Some(Tiff(b, false)),
            b"MM\0*" => Some(Tiff(b, true)),
            _ => None,
        }
    }
    fn u16(&self, at: usize) -> Option<u16> {
        let v = self.0.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.1 { u16::from_be_bytes(v) } else { u16::from_le_bytes(v) })
    }
    fn u32(&self, at: usize) -> Option<usize> {
        let v = self.0.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.1 { u32::from_be_bytes(v) } else { u32::from_le_bytes(v) } as usize)
    }
    fn put16(&self, v: u16) -> [u8; 2] {
        if self.1 { v.to_be_bytes() } else { v.to_le_bytes() }
    }
    fn put32(&self, v: u32) -> [u8; 4] {
        if self.1 { v.to_be_bytes() } else { v.to_le_bytes() }
    }
    /// Début du premier répertoire, nombre d'entrées, et celle de l'orientation.
    fn find(&self) -> Option<(usize, usize, Option<usize>)> {
        let d = self.u32(4)?;
        let n = self.u16(d)? as usize;
        self.0.get(d..d + 2 + n * 12 + 4)?;
        Some((d, n, (0..n).map(|i| d + 2 + i * 12).find(|e| self.u16(*e) == Some(0x112))))
    }
    fn value(&self, e: usize) -> u16 {
        self.u16(e + 8).filter(|v| (1..=8).contains(v)).unwrap_or(1)
    }
    fn entry(&self, o: u16) -> [u8; 12] {
        let mut e = [0; 12];
        e[..2].copy_from_slice(&self.put16(0x112));
        e[2..4].copy_from_slice(&self.put16(3));
        e[4..8].copy_from_slice(&self.put32(1));
        e[8..10].copy_from_slice(&self.put16(o));
        e
    }
}

/// Le même bloc, l'orientation changée. Rien d'autre ne bouge : ce qui est
/// repéré par sa position (notes du fabricant) reste lisible.
fn reorient(b: &[u8], right: bool) -> Option<Vec<u8>> {
    let t = Tiff::new(b)?;
    let (d, n, e) = t.find()?;
    let mut v = b.to_vec();
    if let Some(e) = e {
        v[e..e + 12].copy_from_slice(&t.entry(next(t.value(e), right)));
        return Some(v);
    }
    // Pas d'orientation : un répertoire complété, à la fin du bloc.
    if v.len() % 2 == 1 {
        v.push(0);
    }
    let at = v.len() as u32;
    let all = &b[d + 2..d + 2 + n * 12];
    let k = (0..n).find(|i| t.u16(d + 2 + i * 12).unwrap_or(0) > 0x112).unwrap_or(n) * 12;
    v.extend(t.put16(n as u16 + 1));
    v.extend(&all[..k]);
    v.extend(t.entry(next(1, right)));
    v.extend(&all[k..]);
    v.extend(&b[d + 2 + n * 12..][..4]);
    v[4..8].copy_from_slice(&t.put32(at));
    Some(v)
}

const EXIF: &[u8] = b"Exif\0\0";

fn jpeg(b: &[u8], right: bool) -> Option<Vec<u8>> {
    let segment = |tiff: &[u8]| {
        let n = u16::try_from(2 + EXIF.len() + tiff.len()).ok()?;
        Some([&[0xff, 0xe1][..], &n.to_be_bytes(), EXIF, tiff].concat())
    };
    let (mut at, mut after) = (2, 2);
    loop {
        // Des octets de remplissage peuvent précéder un marqueur.
        while b.get(at)? == &0xff && b.get(at + 1)? == &0xff {
            at += 1;
        }
        let [0xff, kind, x, y] = *b.get(at..at + 4)? else { return None };
        let end = at + 2 + u16::from_be_bytes([x, y]) as usize;
        let body = b.get(at + 4..end)?;
        if kind == 0xe1 && body.starts_with(EXIF) {
            return Some([&b[..at], &segment(&reorient(&body[EXIF.len()..], right)?)?, &b[end..]].concat());
        }
        if kind == 0xe0 && at == 2 {
            after = end; // l'en-tête JFIF reste le premier
        }
        if kind == 0xda {
            break;
        }
        at = end;
    }
    let t = Tiff(&[], false);
    let tiff = [b"II*\0\x08\0\0\0\x01\0", &t.entry(next(1, right))[..], &[0; 4]].concat();
    Some([&b[..after], &segment(&tiff)?, &b[after..]].concat())
}

const SIGN: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Morceaux d'un PNG : nom, contenu, et le tout avec longueur et contrôle.
fn chunks(b: &[u8]) -> Option<Vec<(&[u8], &[u8], &[u8])>> {
    let (mut v, mut at) = (vec![], SIGN.len());
    loop {
        let n = u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize;
        let all = b.get(at..at.checked_add(n)?.checked_add(12)?)?;
        v.push((&all[4..8], &all[8..8 + n], all));
        at += all.len();
        if &all[4..8] == b"IEND" {
            return Some(v);
        }
    }
}

fn crc(b: &[u8]) -> u32 {
    !b.iter().fold(!0u32, |c, b| (0..8).fold(c ^ *b as u32, |c, _| if c & 1 == 1 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 }))
}

fn png(b: &[u8], right: bool) -> Res<Vec<u8>> {
    let bad = |e: String| tr!("unreadable PNG, left as is ({e})");
    let old = chunks(b).ok_or_else(|| bad(tr!("truncated").into()))?;
    if old.iter().any(|c| c.0 == b"acTL") {
        return Err(tr!("animated PNG: not supported").into());
    }
    // Une orientation notée en plus s'applique après les pixels ; en miroir,
    // elle retourne aussi le sens de rotation.
    let noted = old.iter().find(|c| c.0 == b"eXIf").and_then(|c| {
        let t = Tiff::new(c.1)?;
        t.find()?.2.map(|e| t.value(e))
    });
    let right = right != matches!(noted, Some(2 | 4 | 5 | 7));

    let mut r = png::Decoder::new_with_limits(io::Cursor::new(b), png::Limits { bytes: usize::MAX }).read_info().map_err(|e| bad(e.to_string()))?;
    let size = r.output_buffer_size().ok_or_else(|| bad(tr!("too large").into()))?;
    let mut px = Vec::new();
    px.try_reserve_exact(size).map_err(|_| tr!("not enough memory").to_string())?;
    px.resize(size, 0);
    let f = r.next_frame(&mut px).map_err(|e| bad(e.to_string()))?;
    let bits = f.color_type.samples() * f.bit_depth as usize;
    let new = quarter(&px, f.width as usize, f.height as usize, f.line_size, bits, right);
    drop(px);

    let mut out = vec![];
    {
        let mut e = png::Encoder::new(&mut out, f.height, f.width);
        e.set_color(f.color_type);
        e.set_depth(f.bit_depth);
        if let Some(p) = &r.info().palette {
            e.set_palette(p.to_vec());
        }
        let mut w = e.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(&new).map_err(|e| e.to_string())?;
        w.finish().map_err(|e| e.to_string())?;
    }
    let fresh = chunks(&out).ok_or(tr!("write failed"))?;
    let mut v = SIGN.to_vec();
    let mut data = false;
    for (name, body, all) in old {
        match name {
            b"IHDR" => v.extend(fresh[0].2),
            b"IDAT" if data => {}
            b"IDAT" => {
                data = true;
                fresh.iter().filter(|c| c.0 == b"IDAT").for_each(|c| v.extend(c.2));
            }
            // Densité : horizontale et verticale s'échangent.
            b"pHYs" if body.len() == 9 => {
                let c = [name, &body[4..8], &body[..4], &body[8..]].concat();
                v.extend(9u32.to_be_bytes());
                v.extend(&c);
                v.extend(crc(&c).to_be_bytes());
            }
            _ => v.extend(all),
        }
    }
    Ok(v)
}

/// Pixels de `bits` bits, en lignes de `line` octets, tournés d'un quart.
fn quarter(px: &[u8], w: usize, h: usize, line: usize, bits: usize, right: bool) -> Vec<u8> {
    let row = (h * bits).div_ceil(8);
    let mut out = vec![0; row * w];
    // Point d'origine de la colonne `x` de la ligne `y` du résultat.
    let from = |x: usize, y: usize| if right { (y, h - 1 - x) } else { (w - 1 - y, x) };
    if bits >= 8 {
        let n = bits / 8;
        // Par carrés : sinon chaque pixel lu est loin du précédent en mémoire.
        const SIDE: usize = 64;
        for top in (0..w).step_by(SIDE) {
            for left in (0..h).step_by(SIDE) {
                for y in top..(top + SIDE).min(w) {
                    for x in left..(left + SIDE).min(h) {
                        let (a, b) = from(x, y);
                        out[y * row + x * n..][..n].copy_from_slice(&px[b * line + a * n..][..n]);
                    }
                }
            }
        }
        return out;
    }
    let mask = (1u8 << bits) - 1;
    let place = |x: usize| (x * bits / 8, 8 - bits - x * bits % 8);
    for y in 0..w {
        for x in 0..h {
            let (a, b) = from(x, y);
            let ((i, s), (j, t)) = (place(a), place(x));
            out[y * row + j] |= (px[b * line + i] >> s & mask) << t;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, GenericImageView, Rgb, RgbImage};

    fn sample(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| Rgb([(x * 7) as u8, (y * 11) as u8, (x * y) as u8]))
    }

    fn encoded(i: &DynamicImage, f: image::ImageFormat) -> Vec<u8> {
        let mut v = io::Cursor::new(vec![]);
        i.write_to(&mut v, f).unwrap();
        v.into_inner()
    }

    /// Comme les visionneuses : l'orientation notée est appliquée.
    fn seen(b: &[u8]) -> DynamicImage {
        use image::ImageDecoder;
        let mut d = image::ImageReader::new(io::Cursor::new(b)).with_guessed_format().unwrap().into_decoder().unwrap();
        let o = d.orientation().unwrap();
        let mut i = DynamicImage::from_decoder(d).unwrap();
        i.apply_orientation(o);
        i
    }

    fn scan(b: &[u8]) -> &[u8] {
        &b[b.windows(2).position(|w| w == [0xff, 0xda]).unwrap()..]
    }

    #[test]
    fn jpeg_sans_perte() {
        // Dimensions qui ne tombent pas sur un bloc de 8 : rien n'est rogné.
        let a = encoded(&sample(37, 21).into(), image::ImageFormat::Jpeg);
        let (r, l) = (jpeg(&a, true).unwrap(), jpeg(&a, false).unwrap());
        assert_eq!(seen(&r), seen(&a).rotate90());
        assert_eq!(seen(&l), seen(&a).rotate270());
        assert_eq!((scan(&r), scan(&l)), (scan(&a), scan(&a)));
        // Quatre tours, ou un aller-retour : le même fichier, à l'octet près.
        let back = |b: &[u8]| jpeg(&jpeg(b, false).unwrap(), true).unwrap();
        assert_eq!(back(&r), r);
        assert_eq!((0..4).fold(r.clone(), |b, _| jpeg(&b, true).unwrap()), r);
        for bad in [&a[..30], &[0xff, 0xd8, 0xff][..]] {
            assert!(jpeg(bad, true).is_none());
        }
    }

    /// EXIF d'appareil photo, dans les deux ordres d'octets, avec ou sans
    /// orientation ; les huit orientations, miroirs compris.
    #[test]
    fn exif_garde() {
        let a = encoded(&sample(37, 21).into(), image::ImageFormat::Jpeg);
        for big in [false, true] {
            for o in 0..=8u16 {
                let t = Tiff(&[], big);
                let mut x = if big { b"MM\0*".to_vec() } else { b"II*\0".to_vec() };
                x.extend(t.put32(8));
                x.extend(t.put16(1 + (o > 0) as u16));
                // Marque, en 0x10f, rangée après le répertoire.
                x.extend([&t.put16(0x10f)[..], &t.put16(2), &t.put32(6), &t.put32(if o > 0 { 38 } else { 26 })].concat());
                if o > 0 {
                    x.extend(t.entry(o));
                }
                x.extend([0; 4]);
                x.extend(b"Canon\0");
                let n = (x.len() + 8) as u16;
                let b = [&a[..2], &[0xff, 0xe1], &n.to_be_bytes(), EXIF, &x, &a[2..]].concat();
                let r = jpeg(&b, true).unwrap();
                assert_eq!(seen(&r), seen(&b).rotate90(), "{big} {o}");
                assert_eq!(seen(&jpeg(&b, false).unwrap()), seen(&b).rotate270(), "{big} {o}");
                let at = r.windows(6).position(|w| w == EXIF).unwrap() + 6;
                let t = Tiff::new(&r[at..]).unwrap();
                let (d, n, _) = t.find().unwrap();
                let v = t.u32(d + 10).unwrap();
                assert!(n == 2 && t.u16(d + 2) == Some(0x10f) && &t.0[v..v + 6] == b"Canon\0", "{big} {o}");
            }
        }
    }

    #[test]
    fn png_sans_perte() {
        let i = DynamicImage::from(sample(37, 21));
        for i in [i.clone(), i.to_rgba8().into(), i.to_luma8().into(), i.to_rgb16().into(), i.to_luma_alpha16().into()] {
            let a = encoded(&i, image::ImageFormat::Png);
            let r = png(&a, true).unwrap();
            assert!(seen(&r) == i.rotate90() && seen(&png(&a, false).unwrap()) == i.rotate270(), "{:?}", i.color());
            assert_eq!(seen(&png(&r, false).unwrap()), i);
        }
        assert!(png(&encoded(&i, image::ImageFormat::Png)[..60], true).is_err());
    }

    /// Palette, pixels de moins d'un octet, densité et textes.
    #[test]
    fn png_palette_et_metadonnees() {
        for (depth, bits) in [(png::BitDepth::One, 1usize), (png::BitDepth::Two, 2), (png::BitDepth::Four, 4), (png::BitDepth::Eight, 8)] {
            let (w, h) = (13usize, 5usize);
            let line = (w * bits).div_ceil(8);
            let colors = 1usize << bits.min(4);
            let mut px = vec![0u8; line * h];
            for y in 0..h {
                for x in 0..w {
                    px[y * line + x * bits / 8] |= (((x * 3 + y) % colors) as u8) << (8 - bits - x * bits % 8);
                }
            }
            let mut a = vec![];
            {
                let mut e = png::Encoder::new(&mut a, w as u32, h as u32);
                e.set_color(png::ColorType::Indexed);
                e.set_depth(depth);
                e.set_palette((0..colors * 3).map(|n| (n * 5) as u8).collect::<Vec<_>>());
                e.set_trns(vec![0u8, 128]);
                e.set_pixel_dims(Some(png::PixelDimensions { xppu: 100, yppu: 200, unit: png::Unit::Meter }));
                e.add_text_chunk("Author".into(), "moi".into()).unwrap();
                e.write_header().unwrap().write_image_data(&px).unwrap();
            }
            let r = png(&a, true).unwrap();
            assert_eq!(seen(&r), seen(&a).rotate90(), "{bits}");
            assert_eq!(seen(&r).dimensions(), (h as u32, w as u32));
            let d = png::Decoder::new(io::Cursor::new(&r)).read_info().unwrap();
            let i = d.info();
            assert_eq!((i.color_type, i.bit_depth, i.pixel_dims.map(|p| (p.xppu, p.yppu))), (png::ColorType::Indexed, depth, Some((200, 100))));
            assert!(i.trns.is_some() && i.uncompressed_latin1_text.iter().any(|t| t.text == "moi"));
        }
    }

    #[test]
    fn enregistre_sur_place() {
        let d = std::env::temp_dir().join(format!("ac-rotation-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let (f, l) = (d.join("a.JPG"), d.join("lien.jpg"));
        let a = encoded(&sample(37, 21).into(), image::ImageFormat::Jpeg);
        fs::write(&f, &a).unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink("a.JPG", &l).unwrap();
        file(&l, true).unwrap();
        assert!(fs::symlink_metadata(&l).unwrap().is_symlink());
        assert_eq!((seen(&fs::read(&f).unwrap()), fs::metadata(&f).unwrap().mode() & 0o777), (seen(&a).rotate90(), 0o640));
        // Un faux JPEG reste tel quel, et rien ne traîne.
        fs::write(d.join("faux.jpg"), "bonjour").unwrap();
        assert!(file(&d.join("faux.jpg"), true).is_err());
        assert_eq!((fs::read(d.join("faux.jpg")).unwrap(), fs::read_dir(&d).unwrap().count()), (b"bonjour".to_vec(), 3));
        assert!(can("a.JPG") && can("b.png") && !can("png") && !can("c.webp"));
        fs::remove_dir_all(d).unwrap();
    }
}
