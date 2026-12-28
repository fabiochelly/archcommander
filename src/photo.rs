//! Images : décodage au plus court, et mise à l'échelle par Magic Kernel Sharp.
//!
//! Une photo n'est pas décodée en entier pour en montrer une réduction : le
//! JPEG sait se décoder au 1/2, au 1/4 ou au 1/8, bien plus vite. La pleine
//! finesse n'est calculée que si l'on zoome.

use egui::{Color32, ColorImage};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder};
use std::ffi::{c_int, c_ulong, c_void, CStr};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

pub struct Photo {
    /// Une fois redressée.
    pub size: [u32; 2],
    /// Fichier JPEG et son orientation, tant qu'il peut resservir.
    jpeg: Option<(Vec<u8>, Orientation)>,
    small: Mutex<Option<Arc<DynamicImage>>>,
    full: OnceLock<Option<Arc<DynamicImage>>>,
}

fn sideways(o: Orientation) -> bool {
    use Orientation::*;
    matches!(o, Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH)
}

/// Décodée et redressée : l'appareil photo note dans le fichier comment il
/// était tenu, sans tourner les pixels.
fn whole(b: &[u8]) -> Option<DynamicImage> {
    let mut d = image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok()?.into_decoder().ok()?;
    let o = d.orientation().unwrap_or(Orientation::NoTransforms);
    let mut i = DynamicImage::from_decoder(d).ok()?;
    i.apply_orientation(o);
    Some(i)
}

impl Photo {
    /// Un JPEG n'est décodé qu'à la demande : seul son en-tête est lu ici.
    pub fn open(p: &Path) -> Option<Photo> {
        let b = std::fs::read(p).ok()?;
        if image::guess_format(&b).ok()? != image::ImageFormat::Jpeg {
            return Some(whole(&b)?.into());
        }
        let mut d = image::ImageReader::with_format(std::io::Cursor::new(&b[..]), image::ImageFormat::Jpeg).into_decoder().ok()?;
        let o = d.orientation().unwrap_or(Orientation::NoTransforms);
        let (w, h) = d.dimensions();
        drop(d);
        let size = if sideways(o) { [h, w] } else { [w, h] };
        Some(Photo { size, jpeg: Some((b, o)), small: Default::default(), full: OnceLock::new() })
    }

    /// Octets gardés en mémoire.
    pub fn weight(&self) -> usize {
        let of = |i: Option<&Arc<DynamicImage>>| i.map_or(0, |i| i.as_bytes().len());
        self.jpeg.as_ref().map_or(0, |j| j.0.len()) + of(self.small.lock().unwrap().as_ref()) + of(self.full.get().and_then(Option::as_ref))
    }

    /// Pixels au moins aussi fins que `w` × `h`. `dead` : plus personne n'attend.
    fn source(&self, [w, h]: [u32; 2], dead: &dyn Fn() -> bool) -> Option<Arc<DynamicImage>> {
        if let Some(f) = self.full.get() {
            return f.clone();
        }
        let (b, o) = self.jpeg.as_ref()?;
        let enough = |[a, b]: [u32; 2]| a >= w && b >= h;
        if let Some(s) = self.small.lock().unwrap().as_ref().filter(|s| enough([s.width(), s.height()])) {
            return Some(s.clone());
        }
        let _turn = crate::viewer::turn();
        if dead() {
            return None;
        }
        let raw = if sideways(*o) { [self.size[1], self.size[0]] } else { self.size };
        let get = |by: u32| {
            let mut i = turbo(b, raw.map(|n| n.div_ceil(by)))?;
            i.apply_orientation(*o);
            Some(Arc::new(i))
        };
        if let Some(by) = [8, 4, 2].into_iter().find(|d| enough(self.size.map(|n| n.div_ceil(*d)))) && let Some(i) = get(by) {
            *self.small.lock().unwrap() = Some(i.clone());
            return Some(i);
        }
        self.full.get_or_init(|| get(1).or_else(|| Some(Arc::new(plain(whole(b)?))))).clone()
    }

    /// L'image à la taille `out`, ou la partie (x, y, l, h) de cette taille.
    pub fn render(&self, out: [u32; 2], part: Option<[u32; 4]>, dead: &dyn Fn() -> bool) -> Option<ColorImage> {
        let i = self.source(out, dead)?;
        let (size, part) = ([i.width(), i.height()], part.unwrap_or([0, 0, out[0], out[1]]));
        let px = match &*i {
            DynamicImage::ImageLuma8(b) => scale::<1>(b, size, out, part, |[l]| Color32::from_gray(l)),
            DynamicImage::ImageRgb8(b) => scale::<3>(b, size, out, part, |[r, g, b]| Color32::from_rgb(r, g, b)),
            // Déjà multipliés par l'opacité ; la netteté ne doit pas la dépasser.
            DynamicImage::ImageRgba8(b) => scale::<4>(b, size, out, part, |[r, g, b, a]| Color32::from_rgba_premultiplied(r.min(a), g.min(a), b.min(a), a)),
            _ => return None,
        };
        Some(ColorImage::new([part[2] as usize, part[3] as usize], px))
    }
}

/// Un des trois formats que `render` connaît, l'opacité déjà appliquée.
fn plain(i: DynamicImage) -> DynamicImage {
    match i {
        DynamicImage::ImageLuma8(_) | DynamicImage::ImageRgb8(_) => i,
        _ if i.color().has_alpha() => {
            let mut i = i.into_rgba8();
            for p in i.pixels_mut().filter(|p| p.0[3] < 255) {
                let [r, g, b, a] = p.0;
                p.0 = Color32::from_rgba_unmultiplied(r, g, b, a).to_array();
            }
            i.into()
        }
        _ => i.into_rgb8().into(),
    }
}

impl From<DynamicImage> for Photo {
    fn from(i: DynamicImage) -> Photo {
        let size = [i.width(), i.height()];
        Photo { size, jpeg: None, small: Default::default(), full: OnceLock::from(Some(Arc::new(plain(i)))) }
    }
}

/// Magic Kernel Sharp : la B-spline quadratique, compensée pour rester nette.
fn mks(x: f32) -> f32 {
    let x = x.abs();
    if x <= 0.5 {
        17.0 / 16.0 - 1.75 * x * x
    } else if x <= 1.5 {
        x * x - 2.75 * x + 1.75
    } else if x <= 2.5 {
        -0.125 * (x - 2.5) * (x - 2.5)
    } else {
        0.0
    }
}

/// Pour chaque point voulu : premier point source, et poids des suivants.
fn weights(from: u32, to: u32, at: u32, n: u32) -> Vec<(usize, Vec<f32>)> {
    let r = from as f32 / to as f32;
    let s = r.max(1.0);
    (at..at + n)
        .map(|o| {
            let c = (o as f32 + 0.5) * r - 0.5;
            let a = (c - 2.5 * s).ceil().max(0.0) as usize;
            let b = ((c + 2.5 * s).floor() as usize).min(from as usize - 1);
            let mut w: Vec<f32> = (a..=b.max(a)).map(|i| mks((i as f32 - c) / s)).collect();
            let sum: f32 = w.iter().sum();
            w.iter_mut().for_each(|x| *x /= sum);
            (a, w)
        })
        .collect()
}

fn scale<const C: usize>(px: &[u8], [sw, sh]: [u32; 2], [w, h]: [u32; 2], [x, y, pw, ph]: [u32; 4], ink: impl Fn([u8; C]) -> Color32 + Sync) -> Vec<Color32> {
    let (line, pw) = (sw as usize * C, pw as usize);
    if [sw, sh] == [w, h] {
        let row = |r: u32| px[r as usize * line + x as usize * C..][..pw * C].as_chunks::<C>().0;
        return (y..y + ph).flat_map(row).map(|p| ink(*p)).collect();
    }
    let (across, down) = (weights(sw, w, x, pw as u32), weights(sh, h, y, ph));
    // Colonnes sources utiles à la partie voulue.
    let left = across.first().map_or(0, |a| a.0) * C;
    let right = across.last().map_or(0, |a| a.0 + a.1.len()) * C;
    let mut out = vec![Color32::TRANSPARENT; pw * ph as usize];
    // Des fils à part : ceux du calcul des tailles peuvent être occupés.
    let share = down.len().div_ceil(std::thread::available_parallelism().map_or(4, |n| n.get()).min(8)).max(16);
    std::thread::scope(|s| {
        for (out, down) in out.chunks_mut(share * pw.max(1)).zip(down.chunks(share)) {
            let (across, ink) = (&across, &ink);
            s.spawn(move || {
                let mut sum = vec![0f32; right - left];
                for (out, (top, k)) in out.chunks_mut(pw).zip(down) {
                    sum.fill(0.0);
                    for (n, k) in k.iter().enumerate() {
                        let row = &px[(top + n) * line..][left..right];
                        for (s, p) in sum.iter_mut().zip(row) {
                            *s += *p as f32 * k;
                        }
                    }
                    for (o, (a, k)) in out.iter_mut().zip(across) {
                        let mut v = [0.5f32; C];
                        for (p, k) in sum[a * C - left..].as_chunks::<C>().0.iter().zip(k) {
                            for c in 0..C {
                                v[c] += p[c] * k;
                            }
                        }
                        *o = ink(v.map(|v| v as u8));
                    }
                }
            });
        }
    });
    out
}

/// libjpeg-turbo, présente partout où il y a un bureau. Cherchée au premier
/// JPEG ; sans elle, le décodeur intégré fait le travail, moins vite.
struct Turbo {
    init: unsafe extern "C" fn() -> *mut c_void,
    #[allow(clippy::type_complexity)]
    decode: unsafe extern "C" fn(*mut c_void, *const u8, c_ulong, *mut u8, c_int, c_int, c_int, c_int, c_int) -> c_int,
    code: unsafe extern "C" fn(*mut c_void) -> c_int,
    end: unsafe extern "C" fn(*mut c_void) -> c_int,
}

fn library() -> Option<&'static Turbo> {
    static LIB: OnceLock<Option<Turbo>> = OnceLock::new();
    LIB.get_or_init(|| {
        // SAFETY : noms et signatures de turbojpeg.h, stables depuis la 1.4 ; la
        // bibliothèque n'est jamais refermée.
        unsafe {
            let name = if cfg!(target_os = "macos") { c"/opt/homebrew/lib/libturbojpeg.0.dylib" } else { c"libturbojpeg.so.0" };
            let l = libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if l.is_null() {
                return None;
            }
            let f = |n: &CStr| Some(libc::dlsym(l, n.as_ptr())).filter(|p| !p.is_null());
            Some(Turbo {
                init: std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> *mut c_void>(f(c"tjInitDecompress")?),
                decode: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *const u8, c_ulong, *mut u8, c_int, c_int, c_int, c_int, c_int) -> c_int>(f(c"tjDecompress2")?),
                code: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void) -> c_int>(f(c"tjGetErrorCode")?),
                end: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void) -> c_int>(f(c"tjDestroy")?),
            })
        }
    })
    .as_ref()
}

/// `size` : celle du fichier, ou sa moitié, son quart, son huitième (par excès).
fn turbo(b: &[u8], [w, h]: [u32; 2]) -> Option<DynamicImage> {
    let l = library()?;
    let mut px = vec![0u8; w as usize * h as usize * 3];
    // SAFETY : `px` a la place de h lignes de w pixels de 3 octets, et la
    // bibliothèque n'écrit jamais plus que la largeur et la hauteur données.
    let ok = unsafe {
        let t = (l.init)();
        if t.is_null() {
            return None;
        }
        let r = (l.decode)(t, b.as_ptr(), b.len() as c_ulong, px.as_mut_ptr(), w as c_int, w as c_int * 3, h as c_int, 0, 0);
        // Un fichier abîmé ou tronqué donne un avertissement, et une image.
        let ok = r == 0 || (l.code)(t) == 0;
        (l.end)(t);
        ok
    };
    ok.then(|| image::RgbImage::from_raw(w, h, px).map(Into::into)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(w: u32, h: u32) -> image::RgbImage {
        image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 200 / w) as u8, (y * 200 / h) as u8, 90]))
    }

    /// Un aplat reste un aplat, bords compris, et une partie est bien un
    /// morceau de l'ensemble.
    #[test]
    fn mise_a_l_echelle() {
        let flat = Photo::from(DynamicImage::from(image::RgbImage::from_pixel(97, 61, image::Rgb([200, 10, 255]))));
        assert!(flat.render([31, 20], None, &|| false).unwrap().pixels().iter().all(|p| *p == Color32::from_rgb(200, 10, 255)));
        let p = Photo::from(DynamicImage::from(sample(300, 200)));
        let (all, part) = (p.render([120, 80], None, &|| false).unwrap(), p.render([120, 80], Some([30, 20, 50, 40]), &|| false).unwrap());
        for (x, y) in [(0, 0), (49, 39), (13, 27)] {
            assert_eq!(part.pixels()[y * 50 + x], all.pixels()[(y + 20) * 120 + x + 30]);
        }
        // L'opacité ne change rien à une image opaque.
        let a = Photo::from(DynamicImage::from(DynamicImage::from(sample(300, 200)).into_rgba8()));
        assert_eq!(a.render([120, 80], None, &|| false).unwrap().pixels(), all.pixels());
    }

    #[test]
    fn jpeg_redresse_et_reduit() {
        let mut b = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut b, 95).encode_image(&sample(803, 401)).unwrap();
        // Orientation 6 : à tourner d'un quart de tour à droite.
        let exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let mut v = b[..2].to_vec();
        v.extend([0xff, 0xe1, 0, exif.len() as u8 + 2]);
        v.extend(exif);
        v.extend(&b[2..]);
        let f = std::env::temp_dir().join(format!("ac-photo-{}.jpg", std::process::id()));
        std::fs::write(&f, v).unwrap();
        let p = Photo::open(&f).unwrap();
        std::fs::remove_file(f).unwrap();
        assert_eq!(p.size, [401, 803]);
        let i = p.render([90, 180], None, &|| false).unwrap();
        // En haut à droite : l'origine du fichier. En bas : sa droite.
        let (a, z) = (i.pixels()[88], i.pixels()[178 * 90 + 88]);
        assert!(a.r() < 12 && a.g() < 12 && z.r() > 185 && z.g() < 12, "{a:?} {z:?}");
        if library().is_some() {
            assert!(p.full.get().is_none() && p.weight() < 401 * 803);
        }
        assert_eq!(p.render([401, 803], None, &|| false).unwrap().resolution(), [401, 803]);
    }

    /// AC_PHOTO=image.jpg cargo test mesure_photo -- --ignored --nocapture
    #[test]
    #[ignore]
    fn mesure_photo() {
        let f = std::env::var("AC_PHOTO").unwrap();
        let ms = |n: &str, f: &mut dyn FnMut()| {
            let mut t: Vec<f32> = (0..9).map(|_| { let t = std::time::Instant::now(); f(); t.elapsed().as_secs_f32() * 1000.0 }).collect();
            t.sort_by(f32::total_cmp);
            println!("{n:32} {:6.1} ms", t[4]);
        };
        let b = std::fs::read(&f).unwrap();
        let p = Photo::open(f.as_ref()).unwrap();
        let out = |w: u32| [w, (w as u64 * p.size[1] as u64 / p.size[0] as u64) as u32];
        let old = whole(&b).unwrap().into_rgb8();
        let [w, h] = out(1400);
        ms("avant : décodage entier", &mut || drop(whole(&b)));
        ms("avant : réduction", &mut || drop(image::imageops::thumbnail(&old, w, h)));
        ms("maintenant : en-tête", &mut || drop(Photo::open(f.as_ref())));
        for by in [8, 4, 2, 1] {
            ms(&format!("libjpeg-turbo 1/{by}"), &mut || drop(turbo(&b, p.size.map(|n| n.div_ceil(by)))));
        }
        for w in [700, 1400, 2800] {
            ms(&format!("maintenant : tout, à {w} px"), &mut || drop(Photo::open(f.as_ref()).unwrap().render(out(w), None, &|| false)));
        }
        let full = Photo::from(DynamicImage::from(old));
        ms("MKS seul, depuis l'entière", &mut || drop(full.render([w, h], None, &|| false)));
    }
}
