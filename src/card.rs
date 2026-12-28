//! Fiches : aperçu mis en page des fichiers qui ne sont ni du texte ni une image.
//!
//! Vidéo, son, archive, programme, police, base de données, document : un visuel
//! quand il y en a un, l'essentiel en étiquettes, le détail en rubriques. Les
//! outils déjà présents (ffmpeg, readelf, sqlite3…) font la lecture, hors du fil
//! de l'interface ; sans eux, la fiche dit simplement ce qu'elle sait.

use i18n::{tr, trn_noop};
use crate::icons::Icon;
use crate::panel::elide;
use crate::photo::Photo;
use crate::theme::{alpha, mix, Kind, Theme};
use crate::util::{human, thousands};
use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, TextureHandle, Ui, Vec2};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Vues tirées d'une vidéo.
const SHOTS: usize = 6;
/// Largeur des vues extraites.
const WIDE: f64 = 1280.0;

const VIDEO: &[&str] = &["mp4", "mkv", "webm", "avi", "mov", "m4v", "mpg", "mpeg", "wmv", "flv", "m2ts", "mts", "3gp", "ogv", "vob"];
const AUDIO: &[&str] = &["mp3", "flac", "ogg", "opus", "wav", "m4a", "aac", "wma", "aiff", "aif", "ape", "wv", "oga", "mka"];

pub fn is_media(ext: &str) -> bool {
    VIDEO.contains(&ext) || AUDIO.contains(&ext)
}

struct Row {
    icon: Option<Icon>,
    name: String,
    value: String,
}

struct Section {
    title: String,
    /// Liste de fichiers : nom à gauche, taille à droite.
    list: bool,
    rows: Vec<Row>,
}

/// Ce qui demande un second passage, après la fiche elle-même.
enum Work {
    None,
    /// Durée, taille des vues, plage dynamique étendue.
    Video { long: f64, size: [u32; 2], hdr: bool },
    /// Durée, et numéro de la piste de pochette.
    Audio { long: f64, cover: Option<u64> },
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// Le visuel principal est là, ou n'arrivera pas.
    ready: AtomicBool,
    /// Vue mise en avant.
    first: AtomicUsize,
    shots: Mutex<HashMap<usize, Option<Photo>>>,
    /// Hauteurs de l'onde sonore, de 0 à 1.
    wave: Mutex<Vec<f32>>,
}

pub struct Card {
    icon: Icon,
    title: String,
    sub: String,
    tags: Vec<String>,
    sections: Vec<Section>,
    work: Work,
    path: PathBuf,
    shared: Arc<Shared>,
    /// Vue choisie au clavier.
    pick: Option<usize>,
    /// Échantillon de police : blanc, teinté au dessin.
    tint: bool,
    more: bool,
    off: Vec2,
    /// Hauteur du contenu à la dernière image, et largeur qui l'a donnée.
    long: (f32, f32),
    view: f32,
    tex: HashMap<(usize, [u32; 2]), TextureHandle>,
    tile: Option<((u32, Color32), TextureHandle)>,
}

impl Drop for Card {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
    }
}

// ------------------------------------------------------------------ lecture

/// Sortie d'un programme, arrêté s'il traîne ou si plus personne n'attend.
fn run(c: &mut Command, stop: &AtomicBool, limit: Duration) -> Option<Vec<u8>> {
    let mut ch = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut o = ch.stdout.take()?;
    let read = std::thread::spawn(move || {
        let mut b = vec![];
        let _ = o.by_ref().take(256 << 20).read_to_end(&mut b);
        b
    });
    let t = Instant::now();
    let ok = loop {
        crate::ops::wait_exit(&ch, 50);
        match ch.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if !stop.load(Relaxed) && t.elapsed() < limit => {}
            _ => {
                let _ = ch.kill();
                let _ = ch.wait();
                return None;
            }
        }
    };
    let b = read.join().ok()?;
    (ok && !b.is_empty()).then_some(b)
}

pub fn ask(bin: &str, args: &[&str], p: &Path) -> Option<String> {
    let mut c = Command::new(bin);
    c.env("LC_ALL", "C.UTF-8").args(args).arg(p);
    run(&mut c, &AtomicBool::new(false), Duration::from_secs(8)).map(|b| String::from_utf8_lossy(&b).into_owned())
}

impl Card {
    fn new(p: &Path, icon: Icon, sub: impl Into<String>) -> Card {
        Card {
            icon,
            title: p.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            sub: sub.into(),
            tags: vec![],
            sections: vec![],
            work: Work::None,
            path: p.into(),
            shared: Default::default(),
            pick: None,
            tint: false,
            more: false,
            off: Vec2::ZERO,
            long: (0.0, 0.0),
            view: 0.0,
            tex: HashMap::new(),
            tile: None,
        }
    }

    fn tag(&mut self, s: impl Into<String>) {
        let s = s.into();
        if !s.is_empty() && !self.tags.contains(&s) {
            self.tags.push(s);
        }
    }

    /// Rubrique ; les lignes sans valeur sont omises.
    fn section<N: Into<String>, V: Into<String>>(&mut self, title: &str, rows: impl IntoIterator<Item = (N, V)>) {
        let rows: Vec<Row> = rows.into_iter().map(|(n, v)| Row { icon: None, name: n.into(), value: v.into() }).filter(|r| !r.value.is_empty()).collect();
        if !rows.is_empty() {
            self.sections.push(Section { title: title.into(), list: false, rows });
        }
    }

    fn list(&mut self, title: String, rows: Vec<Row>) {
        if !rows.is_empty() {
            self.sections.push(Section { title, list: true, rows });
        }
    }

    fn picture(&mut self, p: Photo) {
        self.shared.shots.lock().unwrap().insert(0, Some(p));
    }

    /// Fiche d'un fichier reconnu à son nom ou à ses premiers octets.
    pub fn open(p: &Path) -> Option<Card> {
        let name = p.file_name()?.to_string_lossy().into_owned();
        let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let ext = ext.as_str();
        let mut head = vec![];
        std::fs::File::open(p).ok()?.take(4096).read_to_end(&mut head).ok()?;
        if head.is_empty() {
            return None;
        }
        // « .ts » est aussi du TypeScript.
        let ts = ext == "ts" && head[0] == 0x47 && head.get(188).is_none_or(|b| *b == 0x47);
        let c = if VIDEO.contains(&ext) || AUDIO.contains(&ext) || ts {
            media(p)
        } else if head.starts_with(b"\x7fELF") {
            program(p)
        } else if head.starts_with(b"SQLite format 3\0") {
            database(p)
        } else if ["ttf", "otf", "ttc", "otc", "woff", "woff2"].contains(&ext) {
            font(p)
        } else if ["xlsx", "xlsm", "pptx", "ods", "odp", "epub"].contains(&ext) {
            document(p, ext)
        } else if crate::archive::is_archive(&name) {
            archive(p, &name, &head)
        } else {
            None
        };
        c.map(|c| {
            c.shared.ready.store(matches!(c.work, Work::None), Relaxed);
            c
        })
    }

    /// Fichier binaire sans lecteur particulier.
    pub fn plain(p: &Path) -> Card {
        let what = ask("file", &["-b", "--"], p).map(|s| s.trim().to_string()).filter(|s| s != "data").unwrap_or_default();
        let (kind, rest) = what.split_once(", ").unwrap_or((&what, ""));
        let mut c = Card::new(p, crate::icons::pick(crate::theme::kind_of(&p.to_string_lossy(), false, false), &p.to_string_lossy()), if kind.is_empty() { tr!("Binary file") } else { kind });
        let mime = ask("file", &["-b", "--mime-type", "--"], p).map(|s| s.trim().to_string()).filter(|s| s != "application/octet-stream").unwrap_or_default();
        c.section(tr!("Contents"), [(tr!("Details"), rest.to_string()), (tr!("MIME type"), mime)]);
        let mut b = vec![];
        let _ = std::fs::File::open(p).and_then(|f| f.take(128).read_to_end(&mut b));
        c.section(
            tr!("First bytes"),
            b.chunks(8).enumerate().map(|(i, l)| {
                let hex: Vec<String> = l.iter().map(|b| format!("{b:02X}")).collect();
                let txt: String = l.iter().map(|b| if (32..127).contains(b) { *b as char } else { '·' }).collect();
                (format!("{:04X}", i * 8), format!("{:23}   {txt}", hex.join(" ")))
            }),
        );
        c.shared.ready.store(true, Relaxed);
        c
    }

    /// Octets gardés en mémoire.
    pub fn weight(&self) -> usize {
        self.shared.shots.lock().unwrap().values().flatten().map(Photo::weight).sum()
    }

    pub fn ready(&self) -> bool {
        self.shared.ready.load(Relaxed)
    }

    /// Travail du visuel principal, à faire sur un autre fil.
    pub fn visual(&self) -> impl FnOnce(&dyn Fn()) + Send + use<> {
        let (s, p) = (self.shared.clone(), self.path.clone());
        let work = match self.work {
            Work::None => Work::None,
            Work::Video { long, size, hdr } => Work::Video { long, size, hdr },
            Work::Audio { long, cover } => Work::Audio { long, cover },
        };
        move |wake| {
            match work {
                Work::None => {}
                Work::Video { long, size, hdr } => {
                    // Un générique noir ne dit rien : prendre la vue suivante.
                    for i in [1, 2, 3, 0] {
                        let Some(i) = Some(i).filter(|i| *i < count(long)) else { continue };
                        let f = frame(&p, moment(i, long), size, hdr, true, &s.stop);
                        let good = f.as_ref().is_some_and(|f| f.1 > 14);
                        let any = f.is_some();
                        s.shots.lock().unwrap().insert(i, f.map(|f| f.0));
                        if any {
                            s.first.store(i, Relaxed);
                        }
                        if good || s.stop.load(Relaxed) {
                            break;
                        }
                    }
                }
                Work::Audio { cover, .. } => {
                    let img = cover
                        .and_then(|n| {
                            let mut c = Command::new("ffmpeg");
                            c.args(["-v", "error", "-nostdin", "-i"]).arg(&p).args(["-map", &format!("0:{n}"), "-c", "copy", "-frames:v", "1", "-f", "image2pipe", "-"]);
                            image::load_from_memory(&run(&mut c, &s.stop, Duration::from_secs(6))?).ok()
                        })
                        .map(Photo::from)
                        .or_else(|| ["cover", "folder", "front"].iter().flat_map(|n| ["jpg", "png"].map(|e| p.with_file_name(format!("{n}.{e}")))).find_map(|f| Photo::open(&f)));
                    s.shots.lock().unwrap().insert(0, img);
                }
            }
            s.ready.store(true, Relaxed);
            wake();
        }
    }

    /// Ce qui n'est utile qu'une fois à l'écran : autres vues, onde sonore.
    fn extras(&mut self, ctx: &egui::Context) {
        if self.more || !self.ready() {
            return;
        }
        self.more = true;
        let (s, p, ctx) = (self.shared.clone(), self.path.clone(), ctx.clone());
        match self.work {
            Work::Video { long, size, hdr } => {
                let todo: Vec<usize> = (0..count(long)).filter(|i| !s.shots.lock().unwrap().contains_key(i)).collect();
                std::thread::spawn(move || {
                    // Une liste parcourue vite ne lance pas six lectures par fichier.
                    std::thread::sleep(Duration::from_millis(120));
                    let next = AtomicUsize::new(0);
                    std::thread::scope(|t| {
                        for _ in 0..3 {
                            t.spawn(|| {
                                while let Some(&i) = todo.get(next.fetch_add(1, Relaxed)).filter(|_| !s.stop.load(Relaxed)) {
                                    let f = frame(&p, moment(i, long), size, hdr, long > 120.0, &s.stop);
                                    s.shots.lock().unwrap().insert(i, f.map(|f| f.0));
                                    ctx.request_repaint();
                                }
                            });
                        }
                    });
                });
            }
            Work::Audio { long, .. } if long > 0.0 && long < 1200.0 => {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(120));
                    if s.stop.load(Relaxed) {
                        return;
                    }
                    let mut c = Command::new("ffmpeg");
                    c.args(["-v", "error", "-nostdin", "-i"]).arg(&p).args(["-map", "0:a:0", "-ac", "1", "-ar", "4000", "-f", "s16le", "-"]);
                    if let Some(b) = run(&mut c, &s.stop, Duration::from_secs(15)) {
                        *s.wave.lock().unwrap() = peaks(&b, 160);
                        ctx.request_repaint();
                    }
                });
            }
            _ => {}
        }
    }
}

/// Nombre de vues d'une vidéo : une seule quand elle est trop courte.
fn count(long: f64) -> usize {
    if long < 3.0 { 1 } else { SHOTS }
}

fn moment(i: usize, long: f64) -> f64 {
    if count(long) == 1 { 0.0 } else { long * (i as f64 + 0.5) / SHOTS as f64 }
}

/// Une image de la vidéo, et sa clarté moyenne. `quick` : l'image complète la plus
/// proche suffit, deux à cinq fois plus vite que de décoder jusqu'à l'instant exact.
/// Sur une vidéo courte, plusieurs vues tomberaient alors sur la même.
fn frame(p: &Path, at: f64, [w, h]: [u32; 2], hdr: bool, quick: bool, stop: &AtomicBool) -> Option<(Photo, u32)> {
    let _turn = crate::viewer::turn();
    if stop.load(Relaxed) {
        return None;
    }
    let get = |filter: &str| {
        let mut c = Command::new("ffmpeg");
        c.args(["-v", "error", "-nostdin", "-threads", "2"]);
        if quick {
            c.arg("-noaccurate_seek");
        }
        c.args(["-ss", &format!("{at:.3}"), "-i"]).arg(p);
        c.args(["-map", "0:V:0", "-an", "-sn", "-frames:v", "1", "-vf", filter]);
        if quick {
            // Sans quoi ffmpeg jette les images d'avant l'instant demandé.
            c.args(["-fps_mode", "passthrough"]);
        }
        c.args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"]);
        run(&mut c, stop, Duration::from_secs(10)).filter(|b| b.len() == (w * h * 3) as usize)
    };
    let fit = format!("scale={w}:{h}");
    // Sans cette conversion, une vidéo HDR paraît grise et délavée.
    let tone = format!("{fit},zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p");
    let px = hdr.then(|| get(&tone)).flatten().or_else(|| get(&fit))?;
    let light = px.iter().step_by(97).map(|b| *b as u64).sum::<u64>() / (px.len() as u64).div_ceil(97).max(1);
    Some((image::DynamicImage::from(image::RgbImage::from_raw(w, h, px)?).into(), light as u32))
}

/// Crêtes de l'onde (échantillons 16 bits), ramenées à la plus haute.
fn peaks(b: &[u8], n: usize) -> Vec<f32> {
    let s = b.as_chunks::<2>().0;
    let mut v: Vec<f32> = s.chunks(s.len().div_ceil(n).max(1)).map(|c| (c.iter().map(|x| (i16::from_le_bytes(*x) as f32).powi(2)).sum::<f32>() / c.len() as f32).sqrt()).collect();
    let top = v.iter().fold(1.0f32, |a, b| a.max(*b));
    v.iter_mut().for_each(|x| *x /= top);
    v
}

// ------------------------------------------------------------- vidéo et son

fn text(v: &Value, k: &str) -> String {
    match &v[k] {
        Value::String(s) if s != "unknown" && s != "N/A" => s.trim().into(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn number(v: &Value, k: &str) -> f64 {
    text(v, k).parse().unwrap_or(0.0)
}

/// Étiquette du fichier, quelle que soit sa casse.
fn note(v: &Value, k: &str) -> String {
    v["tags"].as_object().and_then(|t| t.iter().find(|x| x.0.eq_ignore_ascii_case(k))).and_then(|x| x.1.as_str()).unwrap_or("").trim().into()
}

/// Durée comme sur un lecteur : 1:55:37.
fn clock(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn comma(x: f64, n: usize) -> String {
    let s = format!("{x:.n$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
    i18n::decimal(s.into())
}

fn rate(bits: f64) -> String {
    match bits {
        x if x >= 1e6 => format!("{} Mb/s", comma(x / 1e6, 1)),
        x if x > 0.0 => format!("{} kb/s", comma(x / 1e3, 0)),
        _ => String::new(),
    }
}

fn codec(s: &Value) -> String {
    let (n, profile) = (text(s, "codec_name"), text(s, "profile"));
    match n.as_str() {
        "h264" => "H.264".into(),
        "hevc" => "H.265 (HEVC)".into(),
        "av1" => "AV1".into(),
        "vp8" | "vp9" | "aac" | "mp3" | "flac" | "alac" | "wmav2" | "gif" => n.trim_end_matches("v2").to_uppercase(),
        "mpeg2video" => "MPEG-2".into(),
        "mpeg4" => "MPEG-4".into(),
        "ac3" => "Dolby Digital".into(),
        "eac3" => if profile.contains("Atmos") { "Dolby Digital Plus, Atmos" } else { "Dolby Digital Plus" }.into(),
        "truehd" => if profile.contains("Atmos") { "Dolby TrueHD, Atmos" } else { "Dolby TrueHD" }.into(),
        "dts" => if profile.is_empty() { "DTS".into() } else { profile },
        "opus" => "Opus".into(),
        "vorbis" => "Vorbis".into(),
        "prores" => format!("ProRes {profile}").trim().into(),
        "subrip" => "SRT".into(),
        "ass" | "ssa" => "ASS".into(),
        "hdmv_pgs_subtitle" => "PGS".into(),
        "dvd_subtitle" => "VobSub".into(),
        "webvtt" => "WebVTT".into(),
        "mov_text" => tr!("text").into(),
        x if x.starts_with("pcm_") => "PCM".into(),
        x => x.to_uppercase(),
    }
}

fn language(s: &Value) -> String {
    let l = note(s, "language");
    match l.to_lowercase().as_str() {
        "" | "und" | "mis" | "zxx" => return String::new(),
        "fre" | "fra" | "fr" => tr!("French"),
        "eng" | "en" => tr!("English"),
        "spa" | "es" => tr!("Spanish"),
        "ger" | "deu" | "de" => tr!("German"),
        "ita" | "it" => tr!("Italian"),
        "por" | "pt" => tr!("Portuguese"),
        "dut" | "nld" => tr!("Dutch"),
        "jpn" | "ja" => tr!("Japanese"),
        "chi" | "zho" => tr!("Chinese"),
        "kor" => tr!("Korean"),
        "rus" => tr!("Russian"),
        "ara" => tr!("Arabic"),
        "pol" => tr!("Polish"),
        "tur" => tr!("Turkish"),
        "swe" => tr!("Swedish"),
        "dan" => tr!("Danish"),
        "nor" | "nob" => tr!("Norwegian"),
        "fin" => tr!("Finnish"),
        "gre" | "ell" => tr!("Greek"),
        "heb" => tr!("Hebrew"),
        "cze" | "ces" => tr!("Czech"),
        "hun" => tr!("Hungarian"),
        "rum" | "ron" => tr!("Romanian"),
        "ukr" => tr!("Ukrainian"),
        _ => return l,
    }
    .into()
}

fn channels(s: &Value) -> String {
    match text(s, "channel_layout").split('(').next().unwrap_or("") {
        "mono" => "mono".into(),
        "stereo" | "downmix" => tr!("stereo").into(),
        "" => match number(s, "channels") as u32 {
            0 => String::new(),
            1 => "mono".into(),
            2 => tr!("stereo").into(),
            n => tr!("{n} channels"),
        },
        x => x.into(),
    }
}

/// « 2024-05-01T10:20:30Z » → « 01/05/2024 10:20 ». Sinon tel quel.
fn day(s: &str) -> String {
    let b = s.as_bytes();
    if b.len() < 10 || !s.is_ascii() || b[4] != b'-' || b[7] != b'-' {
        return s.into();
    }
    let hour = s.get(11..16).filter(|h| *h != "00:00").map_or(String::new(), |h| format!(" {h}"));
    tr!("{y}-{mo}-{d}", y = &s[..4], mo = &s[5..7], d = &s[8..10]) + &hour
}

fn definition(w: u32, h: u32) -> String {
    match w.max(h) {
        7600.. => "8K".into(),
        3800.. => "4K".into(),
        2500.. => "1440p".into(),
        1900.. => "1080p".into(),
        1260.. => "720p".into(),
        _ => format!("{}p", w.min(h)),
    }
}

fn join(v: &[String]) -> String {
    v.iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("  ·  ")
}

fn media(p: &Path) -> Option<Card> {
    let s = ask("ffprobe", &["-v", "error", "-show_format", "-show_streams", "-show_chapters", "-of", "json", "-i"], p)?;
    media_from(p, &serde_json::from_str(&s).ok()?)
}

fn media_from(p: &Path, v: &Value) -> Option<Card> {
    let f = &v["format"];
    let all: Vec<&Value> = v["streams"].as_array()?.iter().collect();
    let has = |s: &Value, k: &str| s["disposition"][k].as_i64() == Some(1);
    let of = |k: &str| all.iter().copied().filter(|s| s["codec_type"] == k && !has(s, "attached_pic")).collect::<Vec<_>>();
    let (video, audio, subs) = (of("video"), of("audio"), of("subtitle"));
    let long = number(f, "duration");
    let main = video.first().copied().filter(|s| number(s, "width") > 0.0);
    if main.is_none() && audio.is_empty() {
        return None;
    }
    let mut c = Card::new(p, if main.is_some() { Icon::Video } else { Icon::Audio }, "");
    let title = note(f, "title");
    let file = std::mem::take(&mut c.title);
    let track = |s: &Value, n: usize, many: bool, kind: &str| {
        let l = language(s);
        match (l.is_empty(), many) {
            (true, true) => format!("{kind} {}", n + 1),
            (true, false) => kind.into(),
            _ => l,
        }
    };
    let sound = |s: &Value, name: bool| {
        let khz = number(s, "sample_rate") / 1000.0;
        let bits = number(s, "bits_per_raw_sample");
        join(&[
            codec(s),
            channels(s),
            rate(number(s, "bit_rate")),
            if khz > 0.0 && !name { format!("{} kHz", comma(khz, 1)) } else { String::new() },
            if bits > 0.0 && !name { format!("{bits} bits") } else { String::new() },
            if name { note(s, "title") } else { String::new() },
            if name && audio.len() > 1 && has(s, "default") { tr!("default").into() } else { String::new() },
        ])
    };

    if let Some(s) = main {
        c.title = if title.is_empty() { file } else { title };
        let side = |k: &str| s["side_data_list"].as_array().into_iter().flatten().find_map(|d| d[k].as_f64());
        let quarter = (side("rotation").unwrap_or(0.0).abs() as i64 / 90) % 2 == 1;
        let pixel = text(s, "sample_aspect_ratio").split_once(':').and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)).filter(|r| r.is_finite() && (0.1..10.0).contains(r)).unwrap_or(1.0);
        let (mut w, mut h) = (number(s, "width") * pixel, number(s, "height"));
        if quarter {
            (w, h) = (h, w);
        }
        let k = (WIDE / w.max(h)).min(1.0);
        let even = |x: f64| ((x * k / 2.0).round() as u32 * 2).max(2);
        let dolby = s["side_data_list"].as_array().is_some_and(|d| d.iter().any(|d| text(d, "side_data_type").starts_with("DOVI")));
        let hdr = match text(s, "color_transfer").as_str() {
            _ if dolby => "Dolby Vision",
            "smpte2084" => "HDR10",
            "arib-std-b67" => "HLG",
            _ => "",
        };
        c.work = Work::Video { long, size: [even(w), even(h)], hdr: !hdr.is_empty() };
        let fps = text(s, "avg_frame_rate").split_once('/').and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)).filter(|x| x.is_finite() && *x > 0.0);
        let fps = fps.map_or(String::new(), |x| tr!("{} fps", comma(x, 3)));
        c.tag(if long > 0.0 { clock(long) } else { String::new() });
        c.tag(definition(w.round() as u32, h.round() as u32));
        c.tag(codec(s));
        c.tag(hdr);
        if let Some(a) = audio.iter().find(|a| has(a, "default")).or(audio.first()) {
            c.tag(channels(a));
        }
        let deep = if text(s, "pix_fmt").contains("10") { "10 bits" } else if text(s, "pix_fmt").contains("12") { "12 bits" } else { "" };
        // Débit de la vidéo seule, ou à défaut celui de tout le fichier.
        let own = number(s, "bit_rate").max(note(s, "BPS").parse().unwrap_or(0.0));
        c.section(
            tr!("Video"),
            [
                (tr!("Image"), join(&[format!("{} × {}", text(s, "width"), text(s, "height")), fps])),
                (tr!("Codec"), join(&[codec(s), text(s, "profile"), deep.into()])),
                (tr!("Bit rate"), if own > 0.0 { rate(own) } else { rate(number(f, "bit_rate")) }),
            ],
        );
        let many = audio.len() > 1;
        c.section(if many { tr!("Audio tracks") } else { tr!("Sound") }, audio.iter().enumerate().map(|(i, s)| (track(s, i, many, if many { tr!("Track") } else { tr!("Codec") }), sound(s, true))));
        let kinds = subs.iter().enumerate().map(|(i, s)| {
            let mut v = vec![codec(s), note(s, "title")];
            for (k, n) in [("forced", tr!("forced")), ("hearing_impaired", tr!("hearing impaired")), ("default", tr!("default"))] {
                v.push(if has(s, k) { n.into() } else { String::new() });
            }
            (track(s, i, true, tr!("Track")), join(&v))
        });
        c.section(tr!("Subtitles"), kinds);
    } else {
        let (artist, album) = (note(f, "artist"), note(f, "album"));
        // Les fichiers Ogg notent leurs étiquettes sur la piste.
        let on = |k: &str| Some(note(f, k)).filter(|s| !s.is_empty()).unwrap_or_else(|| note(audio[0], k));
        let title = on("title");
        c.title = if title.is_empty() { file } else { title };
        c.sub = join(&[if artist.is_empty() { on("artist") } else { artist }, if album.is_empty() { on("album") } else { album }]);
        let cover = all.iter().find(|s| has(s, "attached_pic")).and_then(|s| s["index"].as_u64());
        c.work = Work::Audio { long, cover };
        let a = audio[0];
        c.tag(if long > 0.0 { clock(long) } else { String::new() });
        c.tag(codec(a));
        c.tag(channels(a));
        c.tag(rate(number(a, "bit_rate").max(number(f, "bit_rate"))));
        c.section(
            tr!("Song"),
            [(tr!("Artist"), "artist"), (tr!("Album"), "album"), (tr!("Album artist"), "album_artist"), (tr!("Track"), "track"), (tr!("Disc"), "disc"), (tr!("Year"), "date"), (tr!("Genre"), "genre"), (tr!("Composer"), "composer")].map(|(n, k)| (n, on(k))),
        );
        c.section(tr!("Sound"), [(tr!("Format"), sound(a, false))]);
    }
    let marks = v["chapters"].as_array().map_or(vec![], |a| a.iter().enumerate().map(|(i, x)| (clock(number(x, "start_time")), Some(note(x, "title")).filter(|s| !s.is_empty()).unwrap_or(tr!("Chapter {}", i + 1)))).collect());
    let place = [note(f, "location"), note(f, "com.apple.quicktime.location.ISO6709")].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
    let device = join(&[note(f, "com.apple.quicktime.make"), note(f, "com.apple.quicktime.model")]);
    c.section(
        tr!("File"),
        [
            (tr!("Container"), text(f, "format_long_name")),
            (tr!("Total bit rate"), if main.is_some() { rate(number(f, "bit_rate")) } else { String::new() }),
            (tr!("Created on"), day(&note(f, "creation_time"))),
            (tr!("Device"), device),
            (tr!("Location"), place.trim_end_matches('/').into()),
            (tr!("Software"), note(f, "encoder")),
            (tr!("Comment"), note(f, "comment").chars().take(300).collect()),
        ],
    );
    c.section(tr!("Chapters"), marks);
    Some(c)
}

// ------------------------------------------------------------------- autres

fn program(p: &Path) -> Option<Card> {
    let s = ask("readelf", &["-hldSW", "--"], p)?;
    let get = |k: &str| s.lines().find_map(|l| l.trim().strip_prefix(k)).map_or("", str::trim);
    let inside = |k: &str| -> Vec<String> { s.lines().filter(|l| l.contains(k)).filter_map(|l| Some(l.split_once('[')?.1.split_once(']')?.0.to_string())).collect() };
    let loader = s.lines().find_map(|l| l.split_once("program interpreter: ")).map_or("", |x| x.1.trim_end_matches(']'));
    let needed = inside("(NEEDED)");
    let kind = match get("Type:").split(' ').next().unwrap_or("") {
        "REL" => tr!("Object file"),
        "CORE" => tr!("Core dump"),
        "DYN" if loader.is_empty() && !s.contains("Flags: PIE") && !s.contains(" PIE") => tr!("Shared library"),
        _ => tr!("Program"),
    };
    let mut c = Card::new(p, Icon::Program, kind);
    let bits = match get("Class:") { "ELF64" => "64 bits", "ELF32" => "32 bits", _ => "" };
    let arch = match get("Machine:") {
        "Advanced Micro Devices X86-64" => "x86-64",
        "Intel 80386" => "x86",
        m => m,
    };
    c.tag(arch);
    c.tag(bits);
    if kind == tr!("Program") {
        c.tag(if needed.is_empty() { tr!("static") } else { tr!("dynamic") });
    }
    c.tag(if s.contains(".symtab") { tr!("with symbols") } else { tr!("symbols stripped") });
    if s.contains(".debug_info") {
        c.tag(tr!("debug info"));
    }
    let real = std::fs::canonicalize(p).unwrap_or(p.into());
    let owner = if real.starts_with("/usr") || real.starts_with("/opt") { ask("pacman", &["-Qoq", "--"], &real).unwrap_or_default().trim().replace('\n', ", ") } else { String::new() };
    c.section(tr!("Origin"), [(tr!("Package"), owner), (tr!("Internal name"), inside("(SONAME)").join(", ")), (tr!("Loader"), loader.into()), (tr!("Searches in"), inside("(RUNPATH)").join(", "))]);
    c.list(tr!("Libraries used ({})", needed.len()), needed.into_iter().map(|n| Row { icon: Some(Icon::Program), name: n, value: String::new() }).collect());
    Some(c)
}

fn database(p: &Path) -> Option<Card> {
    // Ouverte en lecture seule, sans créer de fichier à côté.
    let uri = format!("file:{}?mode=ro&immutable=1", crate::util::uri(p));
    let sql = |q: &str| {
        let mut c = Command::new("sqlite3");
        c.args(["-init", "/dev/null", "-batch", "-noheader", "-readonly", "-json", &uri, q]);
        let b = run(&mut c, &AtomicBool::new(false), Duration::from_secs(4))?;
        serde_json::from_slice::<Value>(&b).ok()?.as_array().cloned()
    };
    let all = sql("SELECT type, name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name")?;
    let of = |k: &str| all.iter().filter(|x| x["type"] == k).map(|x| text(x, "name")).collect::<Vec<_>>();
    let tables = of("table");
    let mut c = Card::new(p, Icon::Sql, tr!("SQLite database"));
    c.tag(plural(tables.len(), trn_noop!("table", "tables")));
    for (k, n) in [("view", trn_noop!("view", "views")), ("index", trn_noop!("index", "indexes")), ("trigger", trn_noop!("trigger", "triggers"))] {
        let v = of(k);
        if !v.is_empty() {
            c.tag(plural(v.len(), n));
        }
    }
    // Compter lit toute la table : seulement si la base est petite.
    let small = std::fs::metadata(p).is_ok_and(|m| m.len() < 100 << 20);
    let mut lines = HashMap::new();
    if small && !tables.is_empty() {
        let q: Vec<String> = tables.iter().take(60).map(|t| format!("SELECT '{}' AS t, count(*) AS n FROM \"{}\"", t.replace('\'', "''"), t.replace('"', "\"\""))).collect();
        for x in sql(&q.join(" UNION ALL ")).unwrap_or_default() {
            lines.insert(text(&x, "t"), x["n"].as_u64().unwrap_or(0));
        }
    }
    let rows = tables.into_iter().map(|t| Row { icon: Some(Icon::Sheet), value: lines.get(&t).map_or(String::new(), |n| if *n == 0 { tr!("empty").into() } else { plural(*n as usize, trn_noop!("line", "lines")) }), name: t }).collect();
    c.list(tr!("Tables").into(), rows);
    Some(c)
}

fn plural(n: usize, what: (&'static str, &'static str)) -> String {
    format!("{} {}", thousands(n as u64), i18n::trn(n, what))
}

fn archive(p: &Path, name: &str, head: &[u8]) -> Option<Card> {
    let heavy = std::fs::metadata(p).ok()?.len() > 300 << 20;
    // Sans sommaire, il faudrait tout décompresser pour en faire la liste.
    let seven = head.starts_with(b"PK") || head.starts_with(b"7z\xbc\xaf") || name.to_lowercase().ends_with(".iso");
    let mut c = Card::new(p, Icon::Archive, tr!("Archive"));
    if name.ends_with(".pkg.tar.zst") || name.ends_with(".pkg.tar.xz") {
        let mut b = Command::new("bsdtar");
        b.arg("-xOqf").arg(p).arg(".PKGINFO");
        let s = String::from_utf8_lossy(&run(&mut b, &AtomicBool::new(false), Duration::from_secs(5))?).into_owned();
        let all = |k: &str| s.lines().filter_map(|l| l.split_once(" = ")).filter(|x| x.0 == k).map(|x| x.1.to_string()).collect::<Vec<_>>();
        c.title = all("pkgname").join(" ");
        c.sub = all("pkgdesc").join(" ");
        c.tag(tr!("Arch package"));
        c.tag(all("pkgver").join(" "));
        c.tag(all("arch").join(" "));
        let size = all("size").first().and_then(|s| s.parse().ok()).map_or(String::new(), human);
        let built = all("builddate").first().and_then(|s| s.parse().ok()).map_or(String::new(), crate::util::date);
        c.section(tr!("Package"), [(tr!("Installed"), size), (tr!("Built on"), built), (tr!("Website"), all("url").join(" ")), (tr!("License"), all("license").join(", ")), (tr!("Depends on"), all("depend").join(", "))]);
    }
    if heavy && !seven {
        c.section(tr!("Contents"), [(tr!("Index"), tr!("Enter to open it: this archive has to be read in full"))]);
        return Some(c);
    }
    let mut a = crate::archive::Archive::open(p).ok()?;
    let (files, dirs, bytes) = a.totals();
    if c.tags.is_empty() {
        c.tag(name[crate::archive::stem(name).len()..].trim_start_matches('.').to_uppercase());
    }
    c.tag(plural(files, trn_noop!("file", "files")));
    if dirs > 0 {
        c.tag(plural(dirs, trn_noop!("folder", "folders")));
    }
    let packed = std::fs::metadata(p).map_or(0, |m| m.len());
    if bytes > 0 {
        c.tag(tr!("{} once extracted", human(bytes)));
        if packed < bytes {
            c.tag(tr!("−{}%", 100 - packed * 100 / bytes));
        }
    }
    // Un seul dossier à la racine : montrer ce qu'il contient.
    let mut v = a.list();
    let mut title = tr!("Contents").to_string();
    if let [one] = &v[..]
        && one.is_dir
    {
        title = tr!("Contents of {}", one.name);
        a.inner = one.name.clone();
        v = a.list();
    }
    v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| crate::util::natural(&a.name, &b.name)));
    let more = v.len().saturating_sub(300);
    let mut rows: Vec<Row> = v
        .into_iter()
        .take(300)
        .map(|e| Row { icon: Some(crate::icons::pick(if e.is_dir { Kind::Folder } else { crate::theme::kind_of(&e.name, false, false) }, &e.name)), value: if e.unknown { String::new() } else { human(e.size) }, name: e.name })
        .collect();
    if more > 0 {
        rows.push(Row { icon: None, name: tr!("and {} more", thousands(more as u64)), value: String::new() });
    }
    c.list(title, rows);
    Some(c)
}

fn font(p: &Path) -> Option<Card> {
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::{DrawSettings, OutlinePen};
    use skrifa::string::StringId;
    use skrifa::{FontRef, MetadataProvider};
    let mut c = Card::new(p, Icon::Font, tr!("Typeface"));
    c.tint = true;
    let b = std::fs::read(p).ok()?;
    let Ok(f) = FontRef::from_index(&b, 0) else {
        // Police web compressée : ce qu'en dit fontconfig.
        let s = ask("fc-scan", &["-f", "%{family[0]}\t%{style[0]}\t%{foundry}\n", "--"], p)?;
        let mut l = s.lines().next()?.split('\t');
        c.title = l.next()?.into();
        c.sub = l.next().unwrap_or("").into();
        c.tag(tr!("web font"));
        return Some(c);
    };
    let name = |id| f.localized_strings(id).english_or_first().map_or(String::new(), |s| s.to_string());
    let family = Some(name(StringId::TYPOGRAPHIC_FAMILY_NAME)).filter(|s| !s.is_empty()).unwrap_or_else(|| name(StringId::FAMILY_NAME));
    let style = Some(name(StringId::TYPOGRAPHIC_SUBFAMILY_NAME)).filter(|s| !s.is_empty()).unwrap_or_else(|| name(StringId::SUBFAMILY_NAME));
    if !family.is_empty() {
        c.title = family;
    }
    c.sub = style;
    let map = f.charmap();
    c.tag(plural(map.mappings().count(), trn_noop!("character", "characters")));
    if !f.axes().is_empty() {
        c.tag(tr!("variable"));
    }
    let axes: Vec<String> = f.axes().iter().map(|a| tr!("{} {} to {}", a.tag(), a.min_value(), a.max_value())).collect();
    let cut = |s: String| s.chars().take(300).collect::<String>();
    c.section(tr!("Font"), [(tr!("Version"), name(StringId::VERSION_STRING)), (tr!("Designed by"), name(StringId::DESIGNER)), (tr!("Foundry"), name(StringId::MANUFACTURER)), (tr!("Axes"), axes.join(", ")), (tr!("License"), cut(name(StringId::LICENSE_DESCRIPTION)))]);

    /// Contours rassemblés en un chemin SVG, axe vertical retourné.
    struct Pen(String, f32, f32);
    impl Pen {
        fn add(&mut self, k: char, v: &[f32]) {
            use std::fmt::Write;
            self.0.push(k);
            for q in v.chunks(2) {
                let _ = write!(self.0, "{:.2} {:.2} ", self.1 + q[0], self.2 - q[1]);
            }
        }
    }
    impl OutlinePen for Pen {
        fn move_to(&mut self, x: f32, y: f32) {
            self.add('M', &[x, y]);
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.add('L', &[x, y]);
        }
        fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
            self.add('Q', &[a, b, x, y]);
        }
        fn curve_to(&mut self, a: f32, b: f32, d: f32, e: f32, x: f32, y: f32) {
            self.add('C', &[a, b, d, e, x, y]);
        }
        fn close(&mut self) {
            self.0.push('Z');
        }
    }
    const W: f32 = 1200.0;
    let mut lines: Vec<(String, f32)> = [("Aa Bb Cc 123", 150.0), (tr!("The quick brown fox jumps over the lazy dog"), 60.0), ("ABCDEFGHIJKLMNOPQRSTUVWXYZ", 60.0), ("abcdefghijklmnopqrstuvwxyz éèàçœ", 60.0), ("0123456789 &@€?!%()«»", 60.0)].map(|(s, z)| (s.into(), z)).into();
    if map.map('a').is_none() {
        // Symboles ou autre écriture : ses propres premiers signes.
        let own: Vec<char> = map.mappings().filter_map(|m| char::from_u32(m.0)).filter(|c| !c.is_control() && !c.is_whitespace()).take(48).collect();
        lines = own.chunks(12).map(|l| (l.iter().collect(), 90.0)).collect();
    }
    let (glyphs, mut pen, mut y) = (f.outline_glyphs(), Pen(String::new(), 0.0, 0.0), 0.0);
    for (s, z) in lines {
        let ids: Vec<_> = s.chars().filter_map(|c| map.map(c)).collect();
        let long = |z: f32| ids.iter().map(|g| f.glyph_metrics(Size::new(z), LocationRef::default()).advance_width(*g).unwrap_or(0.0)).sum::<f32>();
        let z = z * (W / long(z).max(1.0)).min(1.0);
        let m = f.glyph_metrics(Size::new(z), LocationRef::default());
        y += z * 1.1;
        (pen.1, pen.2) = (2.0, y);
        for g in ids {
            if let Some(o) = glyphs.get(g) {
                let _ = o.draw(DrawSettings::unhinted(Size::new(z), LocationRef::default()), &mut pen);
            }
            pen.1 += m.advance_width(g).unwrap_or(0.0);
        }
        y += z * 0.3;
    }
    if !pen.0.is_empty() {
        use resvg::{tiny_skia, usvg};
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{W}\" height=\"{y}\"><path fill=\"#fff\" d=\"{}\"/></svg>", pen.0);
        if let (Ok(t), Some(mut m)) = (usvg::Tree::from_str(&svg, &Default::default(), &Default::default()), tiny_skia::Pixmap::new(W as u32, y.ceil() as u32)) {
            resvg::render(&t, Default::default(), &mut m.as_mut());
            // Blanc partout, seule l'opacité dessine.
            let px = m.data().chunks_exact(4).flat_map(|c| [255, 255, 255, c[3]]).collect();
            c.picture(image::DynamicImage::from(image::RgbaImage::from_raw(m.width(), m.height(), px)?).into());
        }
    }
    Some(c)
}

/// Classeur, présentation, livre : un zip de fichiers XML.
fn document(p: &Path, ext: &str) -> Option<Card> {
    let pull = |m: &str| {
        let mut c = Command::new("bsdtar");
        c.arg("-xOqf").arg(p).arg("--").arg(crate::archive::escape_glob(m));
        run(&mut c, &AtomicBool::new(false), Duration::from_secs(5))
    };
    let read = |m: &str| pull(m).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let picture = |m: &str| Some(Photo::from(image::load_from_memory(&pull(m)?).ok()?));
    let (icon, sub) = match ext {
        "pptx" | "odp" => (Icon::Slides, tr!("Presentation")),
        "epub" => (Icon::Doc, tr!("E-book")),
        _ => (Icon::Sheet, tr!("Spreadsheet")),
    };
    let mut c = Card::new(p, icon, sub);
    let set = |c: &mut Card, t: String| {
        if !t.is_empty() {
            c.title = t;
        }
    };
    if ext == "epub" {
        let at = attribute(&read("META-INF/container.xml"), "rootfile", "full-path")?;
        let x = read(&at);
        set(&mut c, tag(&x, "title"));
        c.sub = tag(&x, "creator");
        c.tag("EPUB");
        c.tag(tag(&x, "language"));
        // Couverture : désignée par la version 3 du format, ou par la 2.
        let items: Vec<&str> = x.split("<item ").skip(1).map(|s| s.split('>').next().unwrap_or("")).collect();
        let id = x.split("<meta ").find(|m| m.split('>').next().is_some_and(|m| m.contains("name=\"cover\""))).and_then(|m| value(m, "content"));
        let cover = items.iter().find(|i| i.contains("cover-image")).or_else(|| items.iter().find(|i| id.is_some() && value(i, "id") == id)).and_then(|i| value(i, "href"));
        if let Some(i) = cover.and_then(|h| picture(&crate::util::normalize(&Path::new(&at).with_file_name(h)).to_string_lossy())) {
            c.picture(i);
        }
        c.section(tr!("Book"), [(tr!("Publisher"), tag(&x, "publisher")), (tr!("Date"), day(&tag(&x, "date"))), (tr!("Subject"), tag(&x, "subject")), (tr!("Summary"), tag(&x, "description").chars().take(800).collect())]);
        return Some(c);
    }
    if ext.starts_with("od") {
        let x = read("meta.xml");
        set(&mut c, tag(&x, "title"));
        let names: Vec<String> = read("content.xml").split(if ext == "ods" { "<table:table " } else { "<draw:page " }).skip(1).filter_map(|s| value(s.split('>').next()?, if ext == "ods" { "table:name" } else { "draw:name" })).collect();
        c.tag(plural(names.len(), if ext == "ods" { trn_noop!("sheet", "sheets") } else { trn_noop!("slide", "slides") }));
        c.section(tr!("Document"), [(tr!("Author"), tag(&x, "initial-creator")), (tr!("Modified by"), tag(&x, "creator")), (tr!("Modified on"), day(&tag(&x, "date"))), (tr!("Software"), tag(&x, "generator"))]);
        if ext == "ods" {
            c.list(tr!("Sheets").into(), names.into_iter().map(|name| Row { icon: Some(Icon::Sheet), name, value: String::new() }).collect());
        }
        if let Some(i) = picture("Thumbnails/thumbnail.png") {
            c.picture(i);
        }
        return Some(c);
    }
    let (core, app) = (read("docProps/core.xml"), read("docProps/app.xml"));
    set(&mut c, tag(&core, "title"));
    let row = |icon, name| Row { icon: Some(icon), name, value: String::new() };
    if ext == "pptx" {
        if let Ok(n) = tag(&app, "Slides").parse::<usize>() {
            c.tag(plural(n, trn_noop!("slide", "slides")));
        }
    } else {
        let names: Vec<String> = read("xl/workbook.xml").split("<sheet ").skip(1).filter_map(|s| value(s.split('>').next()?, "name")).collect();
        c.tag(plural(names.len(), trn_noop!("sheet", "sheets")));
        c.list(tr!("Sheets").into(), names.into_iter().map(|n| row(Icon::Sheet, n)).collect());
    }
    c.section(tr!("Document"), [(tr!("Author"), tag(&core, "creator")), (tr!("Modified by"), tag(&core, "lastModifiedBy")), (tr!("Created on"), day(&tag(&core, "created"))), (tr!("Modified on"), day(&tag(&core, "modified"))), (tr!("Company"), tag(&app, "Company")), (tr!("Software"), tag(&app, "Application"))]);
    if let Some(i) = picture("docProps/thumbnail.jpeg") {
        c.picture(i);
    }
    Some(c)
}

fn entities(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#39;", "'").replace("&amp;", "&")
}

/// Texte de la première balise de ce nom, quel que soit son préfixe.
fn tag(x: &str, name: &str) -> String {
    let mut from = 0;
    while let Some(i) = x[from..].find(name).map(|i| i + from) {
        from = i + name.len();
        let open = x[..i].rfind('<').is_some_and(|o| x[o + 1..i].is_empty() || x[o + 1..i].ends_with(':') && !x[o + 1..i].contains(['/', ' ', '>']));
        if !open || !x[from..].starts_with(['>', ' ']) {
            continue;
        }
        let Some((head, rest)) = x[from..].split_once('>') else { break };
        if head.ends_with('/') {
            continue;
        }
        // Le résumé d'un livre contient souvent du HTML.
        let body = entities(rest.split("</").next().unwrap_or(""));
        let mut out = String::new();
        let mut inside = false;
        for ch in body.chars() {
            match ch {
                '<' => inside = true,
                '>' if inside => inside = false,
                _ if !inside => out.push(ch),
                _ => {}
            }
        }
        return out.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    String::new()
}

fn value(s: &str, k: &str) -> Option<String> {
    let i = s.match_indices(k).find(|(i, _)| s[i + k.len()..].starts_with("=\"") && (*i == 0 || s[..*i].ends_with(char::is_whitespace)))?.0;
    s[i + k.len() + 2..].split('"').next().map(entities)
}

fn attribute(x: &str, name: &str, k: &str) -> Option<String> {
    x.split('<').find(|t| t.starts_with(name) && t[name.len()..].starts_with(char::is_whitespace)).and_then(|t| value(t.split('>').next()?, k))
}

// ----------------------------------------------------------------- affichage

/// Le plus grand rectangle de ces proportions, centré.
fn fit(r: Rect, size: [u32; 2]) -> Rect {
    let s = vec2(size[0].max(1) as f32, size[1].max(1) as f32);
    Rect::from_center_size(r.center(), s * (r.width() / s.x).min(r.height() / s.y))
}

impl Card {
    /// Texture de la vue `i` à la taille de `r`, refaite quand elle change.
    fn texture(&mut self, ctx: &egui::Context, i: usize, r: Rect) -> Option<egui::TextureId> {
        let g = self.shared.shots.lock().unwrap();
        let p = g.get(&i)?.as_ref()?;
        let ppp = ctx.pixels_per_point();
        let w = ((r.width() * ppp).round() as u32).clamp(1, p.size[0]);
        let size = if w == p.size[0] { p.size } else { [w, ((r.height() * ppp).round() as u32).clamp(1, p.size[1])] };
        if !self.tex.contains_key(&(i, size)) {
            let img = p.render(size, None, &|| false)?;
            // Deux tailles par vue au plus : en grand et en vignette.
            if self.tex.keys().filter(|k| k.0 == i).count() > 1 {
                self.tex.retain(|k, _| k.0 != i);
            }
            self.tex.insert((i, size), ctx.load_texture("fiche", img, egui::TextureOptions::LINEAR));
        }
        self.tex.get(&(i, size)).map(TextureHandle::id)
    }

    fn image(&mut self, p: &Painter, i: usize, r: Rect, round: f32, c: Color32) -> bool {
        // Une texture chassée pendant cette image est encore dessinée : egui ne
        // la libère qu'à la fin.
        let Some(t) = self.texture(p.ctx(), i, r) else { return false };
        p.add(egui::epaint::RectShape::filled(r, round, c).with_texture(t, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0))));
        true
    }

    pub fn scroll(&mut self, by: f32) {
        self.off.y += by * self.view;
    }

    /// Flèches gauche et droite : une autre vue de la vidéo.
    pub fn turn(&mut self, d: isize) {
        if let Work::Video { long, .. } = self.work {
            let n = count(long) as isize;
            let at = self.pick.unwrap_or(self.shared.first.load(Relaxed)) as isize;
            self.pick = Some((at + d).rem_euclid(n) as usize);
        }
    }

    /// Affiche et rend l'état pour le pied de page.
    pub fn ui(&mut self, ui: &mut Ui, area: Rect, th: &Theme, size: f32) -> String {
        let ctx = ui.ctx().clone();
        self.extras(&ctx);
        self.view = area.height();
        let resp = ui.interact(area, ui.scope_id().with("fiche"), Sense::hover());
        if resp.contains_pointer() {
            self.off.y -= crate::wheel::take(&ctx).y;
        }
        // Borné avant de dessiner : dépasser la fin puis revenir clignoterait.
        if self.long.1 == area.width() {
            let held = self.off.y.clamp(0.0, (self.long.0 - area.height()).max(0.0));
            if held != self.off.y {
                self.off.y = held;
                crate::wheel::stop(&ctx);
            }
        }
        let p = ui.painter_at(area);
        const PAD: f32 = 18.0;
        // Plein écran : le visuel à gauche, les rubriques à droite.
        let big = matches!(self.work, Work::Video { .. }) || self.tint;
        let split = big && area.width() > 1000.0;
        let full = Rect::from_min_max(pos2(area.left() + PAD, area.top() - self.off.y + PAD), pos2(area.right() - PAD, area.bottom()));
        let mut end = full.top();
        let mut body = full;
        if big {
            let r = if split { full.with_max_x(full.left() + full.width() * 0.58) } else { full };
            end = self.visual_ui(ui, &p, r, split, area.height(), th, size);
            if split { body = full.with_min_x(r.right() + 28.0) } else { body.min.y = end + 16.0 }
        }
        end = end.max(self.sheet(&p, body, area, th, size, !big));
        let all = end + self.off.y - area.top() + PAD;
        self.long = (all, area.width());
        // Contenu ou largeur changés à l'instant.
        if self.off.y > (all - area.height()).max(0.0) + 0.5 {
            ctx.request_repaint();
        }
        crate::sheet::bars(ui, area, vec2(area.width(), all), &mut self.off, th);
        self.tags.iter().take(3).cloned().collect::<Vec<_>>().join("   ")
    }

    /// Grande image, et la pellicule dessous. Rend le bas.
    fn visual_ui(&mut self, ui: &Ui, p: &Painter, r: Rect, split: bool, view: f32, th: &Theme, size: f32) -> f32 {
        let (long, dims) = match self.work {
            Work::Video { long, size, .. } => (long, size),
            _ => {
                let Some(d) = self.shared.shots.lock().unwrap().get(&0).and_then(|s| s.as_ref().map(|s| s.size)) else { return r.top() };
                let b = fit(r.with_max_y(r.top() + r.width()), d);
                let b = b.translate(vec2(0.0, r.top() - b.top()));
                self.image(p, 0, b, 0.0, th.bright);
                return b.bottom();
            }
        };
        let n = count(long);
        let tall = (r.width() * dims[1] as f32 / dims[0] as f32).min(view * if split { 0.74 } else if n > 1 { 0.5 } else { 0.6 }).round();
        let frame = Rect::from_min_size(r.min, vec2(r.width(), tall));
        let gap = 6.0;
        let w = (r.width() - gap * (n - 1) as f32) / n as f32;
        let strip = Rect::from_min_size(pos2(r.left(), frame.bottom() + 8.0), vec2(r.width(), if n > 1 { (w * 9.0 / 16.0).round() } else { 0.0 }));
        let cell = |i: usize| Rect::from_min_size(pos2(strip.left() + i as f32 * (w + gap), strip.top()), vec2(w, strip.height()));
        // Survol de la pellicule, ou de la grande image de gauche à droite.
        let over = ui.input(|i| i.pointer.hover_pos()).filter(|q| ui.rect_contains_pointer(Rect::from_min_max(frame.min, strip.max)) && p.clip_rect().contains(*q));
        let hover = over.map(|q| ((q.x - r.left()) / r.width() * n as f32).clamp(0.0, n as f32 - 1.0) as usize);
        let there = |i: &usize| self.shared.shots.lock().unwrap().get(i).is_some_and(Option::is_some);
        let on = hover.or(self.pick).filter(there).unwrap_or(self.shared.first.load(Relaxed));
        p.rect_filled(frame, 8.0, mix(th.bg, Color32::BLACK, if th.dark { 0.45 } else { 0.08 }));
        if !self.image(p, on, fit(frame, dims), 8.0, Color32::WHITE) && self.ready() {
            p.text(frame.center(), Align2::CENTER_CENTER, tr!("No readable image"), FontId::proportional(size), th.dim);
        }
        let pill = |at: Pos2, right: bool, s: String| {
            let g = p.layout_no_wrap(s, FontId::proportional(size - 1.5), Color32::WHITE);
            let b = g.size() + vec2(14.0, 6.0);
            let b = Rect::from_min_size(pos2(if right { at.x - b.x } else { at.x }, at.y - b.y), b);
            p.rect_filled(b, 6.0, Color32::from_black_alpha(170));
            p.galley(b.min + vec2(7.0, 3.0), g, Color32::WHITE);
        };
        if long > 0.0 {
            pill(frame.right_bottom() - vec2(8.0, 8.0), true, clock(long));
        }
        if n > 1 {
            pill(frame.left_bottom() + vec2(8.0, -8.0), false, clock(moment(on, long)));
            for i in 0..n {
                let b = cell(i);
                p.rect_filled(b, 4.0, mix(th.bg, th.text, 0.07));
                self.image(p, i, fit(b, dims), 4.0, if i == on { Color32::WHITE } else { Color32::from_gray(170) });
                if i == on {
                    p.rect_stroke(b.expand(1.0), 5.0, egui::Stroke::new(1.6, th.accent), egui::StrokeKind::Outside);
                }
            }
        }
        strip.bottom()
    }

    /// Titre, étiquettes et rubriques. Rend le bas.
    fn sheet(&mut self, p: &Painter, r: Rect, area: Rect, th: &Theme, size: f32, tile: bool) -> f32 {
        let mut head = r;
        let mut low = r.top();
        if tile {
            // Pochette, couverture ou vignette ; sinon l'icône du genre.
            let d = self.shared.shots.lock().unwrap().get(&0).and_then(|s| s.as_ref().map(|s| s.size));
            let side = if d.is_some() { (r.width() * 0.34).clamp(90.0, 220.0) } else { 64.0 };
            let b = Rect::from_min_size(r.min, vec2(side, side));
            match d {
                Some(d) => {
                    let f = fit(b, d);
                    let f = f.translate(r.min - f.min);
                    self.image(p, 0, f, 8.0, Color32::WHITE);
                    head.min.x = f.right() + 18.0;
                    low = f.bottom();
                }
                None => {
                    p.rect_filled(b, 14.0, mix(th.bg, th.accent, 0.13));
                    let px = (34.0 * p.pixels_per_point()).round() as u32;
                    if self.tile.as_ref().is_none_or(|t| t.0 != (px, th.accent)) {
                        let img = egui::ColorImage::new([px as usize; 2], crate::icons::mono(self.icon, th.accent, px as usize));
                        self.tile = Some(((px, th.accent), p.ctx().load_texture("genre", img, egui::TextureOptions::LINEAR)));
                    }
                    p.image(self.tile.as_ref().unwrap().1.id(), Rect::from_center_size(b.center(), Vec2::splat(34.0)), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
                    head.min.x = b.right() + 16.0;
                    low = b.bottom();
                }
            }
        }
        let wide = head.width().max(60.0);
        let mut y = head.top();
        let g = p.layout(self.title.clone(), FontId::proportional(size + 5.0), th.bright, wide);
        p.galley(pos2(head.left(), y), g.clone(), th.bright);
        y += g.size().y + 3.0;
        if !self.sub.is_empty() {
            let g = p.layout(self.sub.clone(), FontId::proportional(size), th.dim, wide);
            p.galley(pos2(head.left(), y), g.clone(), th.dim);
            y += g.size().y + 3.0;
        }
        y += 6.0;
        let mut x = head.left();
        for (i, t) in self.tags.iter().enumerate() {
            let c = if i == 0 { th.accent } else { th.text };
            let g = elide(p, t, FontId::proportional(size - 1.0), c, wide - 18.0);
            let b = vec2(g.size().x + 18.0, g.size().y + 8.0);
            if x > head.left() && x + b.x > head.right() {
                (x, y) = (head.left(), y + b.y + 6.0);
            }
            let b = Rect::from_min_size(pos2(x, y), b);
            p.rect_filled(b, b.height() / 2.0, alpha(c, if i == 0 { 0.17 } else { 0.09 }));
            p.galley(b.min + vec2(9.0, 4.0), g, c);
            x = b.right() + 6.0;
            if i + 1 == self.tags.len() {
                y = b.bottom();
            }
        }
        y = y.max(low) + 18.0;

        let wave = self.shared.wave.lock().unwrap();
        if matches!(self.work, Work::Audio { long, .. } if long > 0.0 && long < 1200.0) {
            // Place gardée d'avance : rien ne saute quand l'onde arrive.
            let b = Rect::from_min_size(pos2(r.left(), y), vec2(r.width(), 74.0));
            p.rect_filled(b, 8.0, mix(th.bg, th.text, 0.045));
            let step = (b.width() - 24.0) / wave.len().max(1) as f32;
            for (i, v) in wave.iter().enumerate() {
                let c = pos2(b.left() + 12.0 + (i as f32 + 0.5) * step, b.center().y);
                p.rect_filled(Rect::from_center_size(c, vec2((step * 0.62).max(1.0), 2.0 + v * 54.0)), 1.5, mix(th.accent, th.magenta, i as f32 / wave.len() as f32 * 0.6));
            }
            y = b.bottom() + 18.0;
        }
        drop(wave);

        let label = self.sections.iter().filter(|s| !s.list).flat_map(|s| &s.rows).map(|r| r.name.chars().count()).max().unwrap_or(0) as f32;
        let label = (label * size * 0.56 + 16.0).clamp(70.0, (r.width() * 0.38).max(70.0));
        let (f, line) = (FontId::proportional(size), size * 1.75);
        let seen = |y: f32, h: f32| y + h >= area.top() && y <= area.bottom();
        for s in &self.sections {
            let g = p.layout_no_wrap(s.title.clone(), FontId::proportional(size - 0.5), th.accent);
            let (w, h) = (g.size().x, g.size().y);
            p.galley(pos2(r.left(), y), g, th.accent);
            p.line_segment([pos2(r.left() + w + 12.0, y + h / 2.0), pos2(r.right(), y + h / 2.0)], egui::Stroke::new(1.0, mix(th.bg, th.text, 0.12)));
            y += h + 7.0;
            // Des octets se lisent en colonnes.
            let mono = s.title == tr!("First bytes");
            for (i, row) in s.rows.iter().enumerate() {
                if s.list {
                    if seen(y, line) {
                        let cy = y + line / 2.0;
                        if i % 2 == 1 {
                            p.rect_filled(Rect::from_min_size(pos2(r.left() - 6.0, y), vec2(r.width() + 12.0, line)), 4.0, mix(th.bg, th.text, 0.03));
                        }
                        let mut x = r.left();
                        if let Some(k) = row.icon {
                            crate::icons::paint(p, pos2(x + 8.0, cy), k, th, 1.0);
                            x += 24.0;
                        }
                        let g = p.layout_no_wrap(row.value.clone(), FontId::proportional(size - 1.0), th.dim);
                        let w = g.size().x;
                        p.galley(pos2(r.right() - w, cy - g.size().y / 2.0), g, th.dim);
                        let g = elide(p, &row.name, f.clone(), if row.icon.is_some() { th.text } else { th.dim }, r.right() - w - 14.0 - x);
                        p.galley(pos2(x, cy - g.size().y / 2.0), g, th.text);
                    }
                    y += line;
                    continue;
                }
                let (font, w) = if mono { (FontId::monospace(size - 1.0), 60.0) } else { (f.clone(), label) };
                let g = p.layout(row.value.clone(), font.clone(), th.text, (r.width() - w).max(60.0));
                let h = g.size().y;
                if seen(y, h) {
                    let n = elide(p, &row.name, font, th.dim, w - 12.0);
                    p.galley(pos2(r.left(), y), n, th.dim);
                    p.galley(pos2(r.left() + w, y), g, th.text);
                }
                y += h + if mono { 2.0 } else { 6.0 };
            }
            y += 14.0;
        }
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fiche_de_film() {
        let v = serde_json::json!({
            "format": {"duration": "6937.392", "bit_rate": "6766000", "format_long_name": "Matroska / WebM", "tags": {"title": "Le Film", "creation_time": "2024-05-01T10:20:30Z"}},
            "streams": [
                {"index": 0, "codec_type": "video", "codec_name": "hevc", "profile": "Main 10", "width": 3840, "height": 1600, "avg_frame_rate": "24000/1001", "pix_fmt": "yuv420p10le", "color_transfer": "smpte2084", "sample_aspect_ratio": "1:1", "disposition": {"default": 1}},
                {"index": 1, "codec_type": "audio", "codec_name": "eac3", "channel_layout": "5.1(side)", "bit_rate": "640000", "tags": {"language": "fre", "title": "VFF"}, "disposition": {"default": 1}},
                {"index": 2, "codec_type": "audio", "codec_name": "aac", "channel_layout": "stereo", "tags": {"language": "eng"}, "disposition": {"default": 0}},
                {"index": 3, "codec_type": "subtitle", "codec_name": "subrip", "tags": {"language": "fre"}, "disposition": {"forced": 1}},
                {"index": 4, "codec_type": "video", "codec_name": "mjpeg", "width": 600, "height": 900, "disposition": {"attached_pic": 1}}
            ],
            "chapters": [{"start_time": "0.0"}, {"start_time": "600.0", "tags": {"title": "Le départ"}}]
        });
        let c = media_from(Path::new("/x/film.mkv"), &v).unwrap();
        assert_eq!((c.title.as_str(), c.tags.join("|").as_str()), ("Le Film", "1:55:37|4K|H.265 (HEVC)|HDR10|5.1"));
        let get = |s: &str, n: &str| c.sections.iter().find(|x| x.title == s).unwrap().rows.iter().find(|r| r.name == n).unwrap_or_else(|| panic!("{s} {n}")).value.clone();
        assert_eq!(get("Vidéo", "Image"), "3840 × 1600  ·  23,976 i/s");
        assert_eq!(get("Vidéo", "Codec"), "H.265 (HEVC)  ·  Main 10  ·  10 bits");
        assert_eq!(get("Pistes audio", "Français"), "Dolby Digital Plus  ·  5.1  ·  640 kb/s  ·  VFF  ·  par défaut");
        assert_eq!(get("Sous-titres", "Français"), "SRT  ·  forcés");
        assert_eq!((get("Fichier", "Créé le"), get("Chapitres", "10:00")), ("01/05/2024 10:20".into(), "Le départ".into()));
        assert!(matches!(c.work, Work::Video { size: [1280, 534], hdr: true, .. }));
    }

    #[test]
    fn balises_et_formats() {
        let x = r#"<m><dc:title id="a">Tom &amp; Jerry</dc:title><dc:creator/><dc:creator>Moi</dc:creator><subtitle>non</subtitle></m>"#;
        assert_eq!((tag(x, "title").as_str(), tag(x, "creator").as_str(), tag(x, "date").as_str()), ("Tom & Jerry", "Moi", ""));
        assert_eq!((value(r#"id="x" full-path="a/b.opf""#, "full-path").as_deref(), attribute(r#"<rootfiles><rootfile full-path="c"/>"#, "rootfile", "full-path").as_deref()), (Some("a/b.opf"), Some("c")));
        assert_eq!((clock(59.6), clock(3661.0), comma(24.0, 3), rate(4_928_833.0), rate(75_944.0)), ("1:00".into(), "1:01:01".into(), "24".into(), "4,9 Mb/s".into(), "76 kb/s".into()));
        assert_eq!((day("2024"), day("2024-05-01")), ("2024".into(), "01/05/2024".into()));
        assert_eq!(peaks(&[0, 0, 0, 64, 0, 128, 0, 0], 4), [0.0, 0.5, 1.0, 0.0]);
        assert!(peaks(&[], 4).is_empty());
    }

    #[test]
    fn programme_et_binaire() {
        let me = std::env::current_exe().unwrap();
        // Pas de `readelf` sur un Mac : ses programmes ont la fiche générale.
        if cfg!(target_os = "macos") {
            let c = Card::plain(&me);
            assert!(Card::open(&me).is_none() && c.sub.starts_with("Mach-O"), "{}", c.sub);
        } else {
            let c = Card::open(&me).unwrap();
            assert!(c.ready() && c.sub == "Programme" && c.tags.contains(&"64 bits".to_string()), "{} {:?}", c.sub, c.tags);
        }
        let f = std::env::temp_dir().join(format!("ac-fiche-{}.bin", std::process::id()));
        std::fs::write(&f, b"\0\x01ABC\xff").unwrap();
        assert!(Card::open(&f).is_none());
        let c = Card::plain(&f);
        std::fs::remove_file(f).unwrap();
        assert!(c.sections.last().unwrap().rows[0].value.ends_with("··ABC·"));
    }
}
