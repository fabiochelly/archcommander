//! Archives parcourues comme des dossiers.
//!
//! Trois moteurs, choisis à l'ouverture d'après le contenu : libarchive
//! (`bsdtar`) pour l'essentiel, 7-Zip pour les rar et les formats rares, et
//! une simple décompression pour un fichier seul (`journal.gz`).

use i18n::{tr, tr_noop};
use crate::listing::Entry;
use crate::util::unescape_octal;
use crate::util::cores;
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Les documents (docx, epub…) et disques virtuels n'y sont pas : Entrée doit
/// les ouvrir dans leur programme.
const EXT: &[&str] = &[
    "zip", "7z", "rar", "tar", "tgz", "taz", "tbz", "tbz2", "txz", "tlz", "tzst", "jar", "war", "ear", "aar", "cbz", "cbr", "cb7", "cbt", "iso", "deb", "udeb", "rpm", "apk", "xpi", "crx", "vsix", "whl",
    "nupkg", "crate", "gem", "cab", "cpio", "ar", "a", "lzh", "lha", "arj", "wim", "swm", "esd", "squashfs", "sqfs", "dmg", "xar", "msi", "ova", "zipx", "001",
];
const TAR2: &[&str] = &["tar.gz", "tar.xz", "tar.zst", "tar.bz2", "tar.lz4", "tar.lzma", "tar.z", "tar.lz", "tar.lzo"];
/// Un seul fichier compressé, sans nom ni dossier à l'intérieur.
const SOLO: &[&str] = &["gz", "gzip", "zst", "zstd", "xz", "lzma", "bz2", "bz", "bzip2", "lz4", "lz", "lzo", "z", "br"];

fn ext(name: &str) -> String {
    name.rsplit_once('.').filter(|x| !x.0.is_empty()).map_or(String::new(), |x| x.1.to_lowercase())
}

fn is_tar2(name: &str) -> bool {
    let n = name.to_lowercase();
    TAR2.iter().any(|t| n.ends_with(&format!(".{t}")))
}

pub fn is_archive(name: &str) -> bool {
    let e = ext(name);
    EXT.contains(&e.as_str()) || SOLO.contains(&e.as_str())
}

/// Fichier compressé seul, d'après son nom.
pub fn is_solo(name: &str) -> bool {
    SOLO.contains(&ext(name).as_str()) && !is_tar2(name)
}

/// Nom sans son extension d'archive, pour le dossier d'extraction.
pub fn stem(name: &str) -> &str {
    let n = name.to_lowercase();
    for t in TAR2 {
        if n.ends_with(&format!(".{t}")) {
            return &name[..name.len() - t.len() - 1];
        }
    }
    crate::util::split_ext(name).0
}

/// Format à créer, d'après l'extension demandée.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    /// Type au sens de 7-Zip.
    Seven(&'static str),
    /// Filtre de bsdtar ("" : tar nu).
    Tar(&'static str),
    /// Un seul fichier, par ce compresseur.
    Solo(&'static str),
}

pub fn format(name: &str) -> Option<Format> {
    let n = name.to_lowercase();
    // Un Mac ne sait pas les faire sans outils de plus.
    #[cfg(target_os = "macos")]
    if ["zst", "tzst", "lz4", "br"].contains(&ext(&n).as_str()) {
        return None;
    }
    let tar = |f| Some(Format::Tar(f));
    for (e, f) in [("tar.gz", "gzip"), ("tar.zst", "zstd"), ("tar.xz", "xz"), ("tar.bz2", "bzip2"), ("tar.lz4", "lz4"), ("tar.lzma", "lzma")] {
        if n.ends_with(&format!(".{e}")) {
            return tar(f);
        }
    }
    match ext(&n).as_str() {
        "7z" | "cb7" => Some(Format::Seven("7z")),
        "zip" | "jar" | "cbz" | "xpi" | "whl" => Some(Format::Seven("zip")),
        "tar" => tar(""),
        "tgz" => tar("gzip"),
        "tzst" => tar("zstd"),
        "txz" => tar("xz"),
        "tbz2" | "tbz" => tar("bzip2"),
        "gz" => Some(Format::Solo("gzip")),
        "zst" => Some(Format::Solo("zstd")),
        "xz" => Some(Format::Solo("xz")),
        "bz2" => Some(Format::Solo("bzip2")),
        "lz4" => Some(Format::Solo("lz4")),
        "br" => Some(Format::Solo("brotli")),
        _ => None,
    }
}

pub const LEVELS: [&str; 5] = [tr_noop!("None"), tr_noop!("Fast"), tr_noop!("Normal"), tr_noop!("High"), tr_noop!("Maximum")];

/// Niveau propre au compresseur, pour chacun des `LEVELS`.
pub fn strength(tool: &str, level: u8) -> u32 {
    let l = match tool {
        "7z" | "zip" => [0, 1, 5, 7, 9],
        "gzip" => [1, 1, 6, 8, 9],
        "zstd" => [1, 1, 3, 12, 19],
        "xz" | "lzma" => [0, 1, 6, 8, 9],
        "bzip2" => [1, 1, 9, 9, 9],
        "lz4" => [1, 1, 1, 6, 9],
        _ => [1, 2, 6, 9, 11],
    };
    l[level.min(4) as usize]
}

/// Commande qui crée `out` à partir de `names`, lancée dans leur dossier.
pub fn compression(f: Format, out: &Path, names: &[std::ffi::OsString], level: u8) -> Command {
    // « @nom » désignerait une liste ou une archive à inclure.
    let names = names.iter().map(|n| if n.as_encoded_bytes().starts_with(b"@") { Path::new(".").join(n).into() } else { n.clone() });
    #[cfg(target_os = "macos")]
    if let Some(c) = crate::mac::archive::compression(f, out, &names.clone().collect::<Vec<_>>(), level) {
        return c;
    }
    match f {
        Format::Seven(t) => {
            let mut c = Command::new("7z");
            c.arg("a").arg(format!("-t{t}")).arg(format!("-mx={}", strength(t, level)));
            // Le nombre de cœurs offerts varie : ne pas se fier à celui du moment.
            // Au plus fort, chaque fil prend beaucoup de mémoire.
            let n = if level >= 4 { cores().min(8) } else { cores() };
            c.arg(format!("-mmt={n}")).args(["-bsp1", "-bso0", "-y", "-spd"]).arg(out).arg("--").args(names);
            c
        }
        Format::Tar(t) => {
            let mut c = Command::new("bsdtar");
            c.arg("-cf").arg(out);
            // Sans fichiers « ._nom » en plus.
            #[cfg(target_os = "macos")]
            c.env("COPYFILE_DISABLE", "1");
            if !t.is_empty() {
                let threads = match t {
                    "zstd" => format!(",zstd:threads={}", cores()),
                    "xz" => ",xz:threads=0".into(),
                    _ => String::new(),
                };
                c.arg(format!("--{t}")).arg(format!("--options={t}:compression-level={}{threads}", strength(t, level)));
            }
            c.arg("--").args(names);
            c
        }
        Format::Solo(t) => {
            let n = strength(t, level);
            let tool = match t {
                "zstd" => format!("zstd -q -c -T{} -{n}", cores()),
                "xz" => format!("xz -c -T0 -{n}"),
                "brotli" => format!("brotli -c -q {n}"),
                _ => format!("{t} -c -{n}"),
            };
            let mut c = Command::new("sh");
            c.arg("-c").arg(format!("exec {tool} < \"$1\" > \"$2\"")).arg("sh");
            c.args(names.map(|n| Path::new("./").join(n))).arg(out);
            c
        }
    }
}

pub enum Tool {
    Tar,
    SevenZ,
}

/// Outil capable de modifier ce format ; `None` = lecture seule (rar, iso…).
pub fn writable(name: &str) -> Option<Tool> {
    let n = name.to_lowercase();
    let e = n.rsplit('.').next().unwrap_or("");
    if ["7z", "zip", "jar", "cbz", "cb7", "xpi", "whl", "apk"].contains(&e) {
        Some(if cfg!(target_os = "macos") { Tool::Tar } else { Tool::SevenZ })
    } else if ["tar", "tgz", "tbz2", "txz", "tzst"].contains(&e) || TAR2.iter().any(|t| n.ends_with(&format!(".{t}"))) {
        #[cfg(target_os = "macos")]
        format(name)?;
        Some(Tool::Tar)
    } else {
        None
    }
}

#[derive(Clone, Debug)]
struct Member {
    size: u64,
    mtime: i64,
    is_dir: bool,
    /// Taille que le format n'indique pas.
    unknown: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Engine {
    Tar,
    Seven,
    Solo,
}

/// Moteur retenu pour les archives déjà ouvertes : l'extraction reprend le même.
static KNOWN: Mutex<Option<HashMap<PathBuf, (Option<SystemTime>, Engine)>>> = Mutex::new(None);

#[derive(Clone)]
pub struct Archive {
    pub file: PathBuf,
    members: Arc<BTreeMap<String, Member>>,
    /// Dossier courant dans l'archive, sans « / » final ("" = racine).
    pub inner: String,
    /// Archive contenant celle-ci (dont `file` est alors une copie extraite).
    pub outer: Option<Box<Archive>>,
    pub label: String,
    stamp: Option<SystemTime>,
}

impl Archive {
    pub fn open(file: &Path) -> Result<Archive, String> {
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let (m, engine) = read(file, &name)?;
        KNOWN.lock().unwrap().get_or_insert_default().insert(file.into(), (mtime(file), engine));
        Ok(Archive {
            file: file.into(),
            members: Arc::new(m),
            inner: String::new(),
            outer: None,
            label: name,
            stamp: mtime(file),
        })
    }

    /// Le fichier a été modifié depuis la lecture de son sommaire.
    pub fn stale(&self) -> bool {
        mtime(&self.file) != self.stamp
    }

    /// Modifiable sur place ? Une archive dans une archive ne l'est pas : on ne
    /// toucherait que la copie extraite.
    pub fn why_readonly(&self) -> Option<&'static str> {
        if self.outer.is_some() {
            Some(tr!("Nested archive: read-only (F5 to extract it)"))
        } else if writable(&self.label).is_none() {
            Some(tr!("This archive format is read-only"))
        } else {
            None
        }
    }

    pub fn is_dir(&self, member: &str) -> bool {
        self.members.get(member).is_some_and(|m| m.is_dir)
    }
    pub fn exists(&self, member: &str) -> bool {
        self.members.contains_key(member)
    }
    /// Nombre de fichiers, de dossiers, et taille une fois extraits.
    pub fn totals(&self) -> (usize, usize, u64) {
        self.members.values().fold((0, 0, 0), |(f, d, n), m| if m.is_dir { (f, d + 1, n) } else { (f + 1, d, n + m.size) })
    }
    /// Contenu direct du dossier courant.
    pub fn names(&self) -> Vec<String> {
        self.list().into_iter().map(|e| self.full(&e.name)).collect()
    }

    pub fn list(&self) -> Vec<Entry> {
        let p = if self.inner.is_empty() { String::new() } else { format!("{}/", self.inner) };
        self.members
            .range(p.clone()..)
            .take_while(|(k, _)| k.starts_with(&p))
            .filter(|(k, _)| k.len() > p.len() && !k[p.len()..].contains('/'))
            .map(|(k, m)| Entry {
                name: k[p.len()..].into(),
                is_dir: m.is_dir,
                size: m.size,
                mtime: m.mtime,
                mode: 0o644,
                unknown: m.unknown,
                // Taille des dossiers déjà cumulée : affichée comme celle d'un fichier.
                link: m.is_dir,
                ..Default::default()
            })
            .collect()
    }

    pub fn full(&self, name: &str) -> String {
        if self.inner.is_empty() { name.into() } else { format!("{}/{name}", self.inner) }
    }

    pub fn depth(&self) -> usize {
        if self.inner.is_empty() { 0 } else { self.inner.split('/').count() }
    }
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

type Members = BTreeMap<String, Member>;

fn read(file: &Path, name: &str) -> Result<(Members, Engine), String> {
    let mut head = vec![];
    std::fs::File::open(file).and_then(|f| f.take(512).read_to_end(&mut head)).map_err(|e| crate::ops::explain(&e))?;
    if is_solo(name) {
        return solo(file, name);
    }
    // Un simple texte serait pris par libarchive pour un sommaire mtree.
    let text = head.iter().all(|&c| c >= 32 || matches!(c, b'\n' | b'\r' | b'\t'));
    if text && !head.starts_with(b"!<arch>") && !head.starts_with(b"07070") {
        return Err(tr!("not an archive").into());
    }
    // Le rar est mieux lu par 7-Zip ; ailleurs il sert de recours.
    if ["rar", "cbr", "001"].contains(&ext(name).as_str()) {
        return seven(file).map(|m| (m, Engine::Seven)).or_else(|e| tar(file).map(|m| (m, Engine::Tar)).map_err(|_| e));
    }
    // Zip et 7z ont un sommaire : 7-Zip ne lit que lui, là où bsdtar
    // décompresserait tout le contenu.
    if is_seven(&head) {
        if let Ok(m) = seven(file) {
            // Sur un Mac, 7-Zip ne retrouve pas toujours un nom accentué.
            return Ok((m, if cfg!(target_os = "macos") { Engine::Tar } else { Engine::Seven }));
        }
    }
    tar(file).map(|m| (m, Engine::Tar)).or_else(|e| seven(file).map(|m| (m, Engine::Seven)).map_err(|_| e))
}

fn is_seven(head: &[u8]) -> bool {
    [&b"PK\x03\x04"[..], b"PK\x05\x06", b"7z\xBC\xAF\x27\x1C"].iter().any(|m| head.starts_with(m))
}

/// Relit tout le contenu d'une archive qu'on vient d'écrire.
pub fn verify(file: &Path) -> Result<(), String> {
    let mut head = [0; 8];
    let n = std::fs::File::open(file).and_then(|mut f| f.read(&mut head)).map_err(|e| crate::ops::explain(&e))?;
    #[cfg(target_os = "macos")]
    if head.starts_with(b"PK") && !crate::mac::archive::zip_whole(file).unwrap_or(false) {
        return Err(tr!("the resulting archive is unreadable").into());
    }
    if is_seven(&head[..n]) && !cfg!(target_os = "macos") {
        let o = seven_cmd("t").args(["-bso0", "--"]).arg(file).output().map_err(|_| tr!("7z not found (package 7zip)").to_string())?;
        return if o.status.success() { Ok(()) } else { Err(tr!("the resulting archive is unreadable").into()) };
    }
    if is_solo(&file.file_name().unwrap_or_default().to_string_lossy()) {
        let ok = Command::new("sh").arg("-c").arg(format!("exec {} \"$1\"", unpacker(file))).arg("sh").arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        return if ok { Ok(()) } else { Err(tr!("the resulting archive is unreadable").into()) };
    }
    // Pour afficher une archive abîmée, ce qui s'en lit suffit ; pas ici.
    let (o, _) = mtree(file)?;
    if o.status.success() { Ok(()) } else { Err(tr!("the resulting archive is unreadable").into()) }
}

fn mtree(file: &Path) -> Result<(std::process::Output, Members), String> {
    // Le format mtree donne des champs nets, noms compris (échappés en octal).
    let mut arg = std::ffi::OsString::from("@");
    arg.push(file);
    let mut c = Command::new("bsdtar");
    #[cfg(target_os = "macos")]
    crate::mac::archive::apart(&mut c);
    let o = c
        .args(["-c", "-f", "-", "--format=mtree", "--options=!all,type,size,time"])
        .arg(arg)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| tr!("bsdtar not found (package libarchive)").to_string())?;
    let m = parse_mtree(&String::from_utf8_lossy(&o.stdout));
    Ok((o, m))
}

fn tar(file: &Path) -> Result<Members, String> {
    let (o, m) = mtree(file)?;
    // Lue sans 7-Zip, une archive chiffrée s'arrête à son premier fichier.
    #[cfg(target_os = "macos")]
    if !o.status.success() && ["assphrase", "encrypted"].iter().any(|k| String::from_utf8_lossy(&o.stderr).contains(k)) {
        return Err(tr!("encrypted archive").into());
    }
    if m.is_empty() && !o.status.success() {
        let e = String::from_utf8_lossy(&o.stderr);
        return Err(tr!("unreadable archive: {}", e.lines().next().unwrap_or(tr!("unknown format"))));
    }
    Ok(m)
}

fn seven_cmd(verb: &str) -> Command {
    let mut c = Command::new("7z");
    // `-p` : mot de passe vide, plutôt qu'une question à laquelle nul ne répond.
    c.arg(verb).args(["-p", "-y", "-bd"]).env("LC_ALL", "C.UTF-8").env("TZ", "UTC0").stdin(Stdio::null());
    c
}

fn seven(file: &Path) -> Result<Members, String> {
    let o = seven_cmd("l").args(["-slt", "-ba", "--"]).arg(file).output().map_err(|_| tr!("7z not found (package 7zip)").to_string())?;
    let m = parse_slt(&String::from_utf8_lossy(&o.stdout));
    if m.is_empty() && !o.status.success() {
        let e = String::from_utf8_lossy(&o.stderr).to_string() + &String::from_utf8_lossy(&o.stdout);
        return Err(if e.contains("assword") { tr!("encrypted archive").into() } else { tr!("unreadable archive").into() });
    }
    Ok(m)
}

fn unpacker(file: &Path) -> &'static str {
    // Le gzip d'un Mac lit aussi bz2, xz et Z ; les autres demandent leur outil.
    #[cfg(target_os = "macos")]
    match ext(&file.to_string_lossy()).as_str() {
        "zst" | "zstd" => return "zstd -dc",
        "lz4" => return "lz4 -dc",
        "lzma" => return "xz -dc",
        "br" => {}
        _ => return "gzip -dcf",
    }
    if ext(&file.to_string_lossy()) == "br" { "brotli -dc" } else { "bsdcat" }
}

/// Fichier compressé seul : un unique membre, du nom de l'archive sans son
/// extension. S'il cache un tar (`x.gz` mal nommé), autant montrer celui-ci.
fn solo(file: &Path, name: &str) -> Result<(Members, Engine), String> {
    let mut words = unpacker(file).split(' ');
    let mut ch = Command::new(words.next().unwrap())
        .args(words)
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| tr!("{} not found", unpacker(file)))?;
    let mut out = ch.stdout.take().unwrap();
    let mut buf = vec![0u8; 1 << 16];
    let (mut size, mut head, mut whole) = (0u64, vec![], false);
    let t = Instant::now();
    // Peu de formats disent la taille finale : on la compte si c'est rapide.
    while t.elapsed() < Duration::from_millis(60) || head.len() < 512 {
        match out.read(&mut buf) {
            Ok(0) | Err(_) => {
                whole = true;
                break;
            }
            Ok(n) => {
                size += n as u64;
                let need = 512usize.saturating_sub(head.len());
                head.extend_from_slice(&buf[..n.min(need)]);
            }
        }
    }
    drop(out);
    if !whole {
        let _ = ch.kill();
    }
    let ok = ch.wait().is_ok_and(|s| s.success());
    if whole && !ok {
        return Err(tr!("unreadable compressed file").into());
    }
    if head.get(257..262) == Some(b"ustar") {
        if let Ok(m) = tar(file) {
            return Ok((m, Engine::Tar));
        }
    }
    let told = if whole { Some(size) } else { announced(file).filter(|n| *n >= size) };
    let time = std::fs::metadata(file).map_or(0, |m| std::os::unix::fs::MetadataExt::mtime(&m));
    let m = Member { size: told.unwrap_or(0), mtime: time, is_dir: false, unknown: told.is_none() };
    Ok((BTreeMap::from([(solo_name(name).to_string(), m)]), Engine::Solo))
}

fn solo_name(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |x| x.0)
}

/// Taille décompressée écrite dans le fichier (gz, xz, certains zst).
fn announced(file: &Path) -> Option<u64> {
    let o = seven_cmd("l").args(["-slt", "-ba", "--"]).arg(file).output().ok()?;
    let n = String::from_utf8_lossy(&o.stdout).lines().find_map(|l| l.strip_prefix("Size = ")?.trim().parse().ok())?;
    // Le gzip ne garde que 32 bits : au-delà de 4 Go, il ment.
    let packed = file.metadata().ok()?.len();
    (ext(&file.to_string_lossy()) != "gz" || packed < (1 << 28)).then_some(n)
}

/// Commande qui extrait `members` (vide = tout) dans le dossier `to`.
pub fn extraction(file: &Path, members: &[String], to: &Path) -> Result<Command, String> {
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let find = || KNOWN.lock().unwrap().as_ref().and_then(|k| k.get(file).copied()).filter(|x| x.0 == mtime(file)).map(|x| x.1);
    let usual = is_tar2(&name) || ["tar", "tgz", "txz", "tzst", "tbz2"].contains(&ext(&name).as_str());
    let engine = match find() {
        Some(e) => e,
        None if usual => Engine::Tar,
        None => {
            Archive::open(file)?;
            find().unwrap_or(Engine::Tar)
        }
    };
    Ok(match engine {
        Engine::Tar => {
            #[cfg(target_os = "macos")]
            let members = &raw_names(file, members);
            let mut c = Command::new("bsdtar");
            #[cfg(target_os = "macos")]
            c.args(crate::mac::archive::NO_PASSWORD);
            c.arg("-xf").arg(file).arg("-C").arg(to).arg("--").args(members.iter().map(|m| escape_glob(m)));
            c
        }
        Engine::Seven => {
            let mut o = std::ffi::OsString::from("-o");
            o.push(to);
            let mut c = seven_cmd("x");
            // -spd : les noms ne sont pas des motifs.
            // Et `-i!` évite qu'un nom en « @ » soit lu comme une liste.
            c.arg("-spd").arg(o).args(members.iter().map(|m| format!("-i!{m}"))).arg("--").arg(file);
            c
        }
        Engine::Solo => {
            let mut c = Command::new("sh");
            c.arg("-c").arg(format!("exec {} \"$1\" > \"$2\"", unpacker(file))).arg("sh").arg(file).arg(to.join(solo_name(&name)));
            c
        }
    })
}

/// Zip fait par certains outils Windows : chemins en « \\ » au lieu de « / ».
/// Lit seulement le sommaire, à la fin du fichier.
pub fn is_windows_zip(file: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let scan = || -> Option<bool> {
        let mut f = std::fs::File::open(file).ok()?;
        let len = f.seek(SeekFrom::End(0)).ok()?;
        f.seek(SeekFrom::Start(len.saturating_sub(65_557))).ok()?;
        let mut end = vec![];
        f.read_to_end(&mut end).ok()?;
        let at = end.windows(4).rposition(|w| w == b"PK\x05\x06")?;
        let n32 = |b: &[u8], i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize);
        let n16 = |b: &[u8], i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize);
        let (size, start) = (n32(&end, at + 12)?, n32(&end, at + 16)?);
        if (start + size) as u64 > len {
            return None;
        }
        f.seek(SeekFrom::Start(start as u64)).ok()?;
        let mut d = vec![0; size];
        f.read_exact(&mut d).ok()?;
        let mut i = 0;
        while d.get(i..i + 4)? == b"PK\x01\x02" {
            let n = n16(&d, i + 28)?;
            if d.get(i + 46..i + 46 + n)?.contains(&b'\\') {
                return Some(true);
            }
            i += 46 + n + n16(&d, i + 30)? + n16(&d, i + 32)?;
        }
        Some(false)
    };
    scan().unwrap_or(false)
}

/// Ajoute un membre, ses dossiers parents (pas toujours listés) et y cumule
/// sa taille. Les chemins qui sortiraient de l'archive sont ignorés.
fn put(out: &mut Members, name: &str, mut m: Member) {
    let name = name.trim_start_matches("./").trim_matches('/');
    if name.is_empty() || name == "." || name.split('/').any(|c| c == "..") {
        return;
    }
    #[cfg(target_os = "macos")]
    let name = &*crate::mac::archive::nfc(name);
    let (sz, t) = (m.size, m.mtime);
    for (i, _) in name.match_indices('/') {
        let d = out.entry(name[..i].into()).or_insert(Member { size: 0, mtime: t, is_dir: true, unknown: false });
        d.is_dir = true;
        d.size += sz;
    }
    if m.is_dir {
        m.size = out.get(name).map_or(0, |p| if p.is_dir { p.size } else { 0 });
    }
    out.insert(name.into(), m);
}

fn parse_mtree(s: &str) -> Members {
    let mut out = Members::new();
    for l in s.lines().filter(|l| !l.starts_with(['#', '/']) && !l.is_empty()) {
        let mut it = l.split(' ');
        let name = unescape_octal(it.next().unwrap_or(""));
        let mut m = Member { size: 0, mtime: 0, is_dir: false, unknown: false };
        for kv in it {
            match kv.split_once('=') {
                Some(("type", t)) => m.is_dir = t == "dir",
                Some(("size", v)) => m.size = v.parse().unwrap_or(0),
                Some(("time", v)) => m.mtime = v.split('.').next().and_then(|v| v.parse().ok()).unwrap_or(0),
                _ => {}
            }
        }
        put(&mut out, &name.to_string_lossy(), m);
    }
    out
}

/// Voir `mac::archive::raw_names`.
#[cfg(target_os = "macos")]
pub fn raw_names(file: &Path, names: &[String]) -> Vec<String> {
    if names.iter().all(|n| n.is_ascii()) {
        return names.to_vec();
    }
    let o = mtree(file).map_or(vec![], |x| x.0.stdout);
    let all: Vec<String> = String::from_utf8_lossy(&o).lines().filter_map(|l| Some(unescape_octal(l.split(' ').next()?).to_string_lossy().into_owned())).collect();
    crate::mac::archive::raw_names(&all, names)
}

/// Sortie de `7z l -slt -ba` : un bloc « Clé = valeur » par membre.
fn parse_slt(s: &str) -> Members {
    let mut out = Members::new();
    let mut cur: Option<(String, Member)> = None;
    for l in s.lines() {
        let (k, v) = l.split_once(" = ").unwrap_or((l.trim_end_matches(" ="), ""));
        match (k, &mut cur) {
            ("Path", _) => {
                if let Some((n, m)) = cur.take() {
                    put(&mut out, &n, m);
                }
                cur = Some((v.into(), Member { size: 0, mtime: 0, is_dir: false, unknown: true }));
            }
            ("Size", Some((_, m))) => {
                if let Ok(n) = v.parse() {
                    (m.size, m.unknown) = (n, false);
                }
            }
            ("Folder", Some((_, m))) => m.is_dir |= v == "+",
            ("Attributes", Some((_, m))) => m.is_dir |= v.starts_with('D'),
            ("Modified", Some((_, m))) => m.mtime = utc(v).unwrap_or(0),
            _ => {}
        }
    }
    if let Some((n, m)) = cur {
        put(&mut out, &n, m);
    }
    out
}

/// « 2026-12-23 13:59:38 » (UTC) en secondes.
fn utc(s: &str) -> Option<i64> {
    let v: Vec<i64> = s.split(['-', ' ', ':', '.']).take(6).filter_map(|x| x.parse().ok()).collect();
    let [y, m, d, h, mi, s] = v[..] else { return None };
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d - 1 - 719_468;
    Some(days * 86400 + h * 3600 + mi * 60 + s)
}

/// bsdtar lit ses arguments comme des motifs.
pub fn escape_glob(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(k: crate::ops::Kind) -> Vec<String> {
        let j = crate::ops::Job::start(k, || ());
        while !j.finished.load(std::sync::atomic::Ordering::Relaxed) {
            assert!(j.question.lock().unwrap().is_none(), "question inattendue");
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        let e = j.errors.lock().unwrap().clone();
        e
    }

    /// Coupée en route, une archive se lit en partie : ne pas la croire bonne,
    /// les originaux partiraient à la corbeille.
    #[test]
    fn archive_tronquee() {
        let d = std::env::temp_dir().join(format!("ac-coupe-{}", std::process::id()));
        std::fs::create_dir_all(d.join("src")).unwrap();
        for i in 0..3000 {
            std::fs::write(d.join(format!("src/un-fichier-{i}.txt")), format!("{}", i * 7919)).unwrap();
        }
        std::fs::write(d.join("seul"), (0..90_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect::<Vec<_>>()).unwrap();
        for name in ["a.tar", "a.tar.gz", "a.tar.zst", "a.zip", "a.7z", "seul.gz", "seul.zst"].into_iter().filter(|n| format(n).is_some()) {
            let (f, cut) = (d.join(name), d.join(format!("coupe-{name}")));
            let what = if name.starts_with("seul") { "seul" } else { "src" };
            let o = compression(format(name).unwrap(), &f, &[what.into()], 1).current_dir(&d).output().unwrap();
            assert!(o.status.success(), "{name}");
            assert_eq!(verify(&f), Ok(()), "{name}");
            let b = std::fs::read(&f).unwrap();
            std::fs::write(&cut, &b[..b.len() * 9 / 10]).unwrap();
            assert!(verify(&cut).is_err(), "{name} coupée");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Refusée tout de suite, sans question dans un terminal.
    #[cfg(target_os = "macos")]
    #[test]
    fn zip_chiffre() {
        let d = std::env::temp_dir().join(format!("ac-chiffre-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a"), "secret").unwrap();
        assert!(Command::new("zip").args(["-qP", "clef", "x.zip", "a"]).current_dir(&d).status().unwrap().success());
        let f = d.join("x.zip");
        assert_eq!(tar(&f).unwrap_err(), tr!("encrypted archive"));
        assert_eq!(wait(crate::ops::Kind::UnpackAll(vec![(f, None)])).len(), 1);
        assert!(!d.join("x").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn zip_windows() {
        let d = std::env::temp_dir().join(format!("ac-zipwin-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // Chemins en « \\ », accents en CP850 (0x82 = é), comme les vieux outils.
        let make = |file: &str, names: &[&[u8]]| {
            let (mut z, mut cd) = (vec![], vec![]);
            for n in names {
                let at = z.len() as u32;
                let mut h = vec![20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0x50];
                h.extend([0u8; 12]);
                h.extend([n.len() as u8, 0, 0, 0]);
                z.extend(b"PK\x03\x04");
                z.extend(&h);
                z.extend(*n);
                cd.extend(b"PK\x01\x02\x14\x00");
                cd.extend(&h);
                cd.extend([0u8; 10]);
                cd.extend(at.to_le_bytes());
                cd.extend(*n);
            }
            let (size, start, n) = (cd.len() as u32, z.len() as u32, names.len() as u8);
            z.extend(cd);
            z.extend(b"PK\x05\x06\0\0\0\0");
            z.extend([n, 0, n, 0]);
            z.extend(size.to_le_bytes());
            z.extend(start.to_le_bytes());
            z.extend([0, 0]);
            std::fs::write(d.join(file), z).unwrap();
        };
        make("win.zip", &[b"doc\\sous\\\x82t\x82.txt", b"doc\\b.txt", b"..\\..\\fuite.txt", b"c.txt"]);
        make("sain.zip", &[b"doc/b.txt"]);
        assert!(is_windows_zip(&d.join("win.zip")) && !is_windows_zip(&d.join("sain.zip")));
        assert_eq!(wait(crate::ops::Kind::UnpackAll(vec![(d.join("win.zip"), None)])), [""; 0]);
        for f in ["win/doc/sous/été.txt", "win/doc/b.txt", "win/c.txt"] {
            assert!(d.join(f).is_file(), "{f}");
        }
        assert!(!d.join("fuite.txt").exists() && !d.parent().unwrap().join("fuite.txt").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn modifications() {
        use crate::ops::{Edit, Kind};
        let d = std::env::temp_dir().join(format!("ac-mod-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (p, t) in [("s/x/a/f", "1"), ("s/a/f", "2"), ("s/ab", "3"), ("s/w[1]*", "4"), ("s/w1", "5"), ("n/@new", "6"), ("n/a/g", "7"), ("n/ab", "neuf")] {
            std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
            std::fs::write(d.join(p), t).unwrap();
        }
        for ext in ["zip", "7z", "tar", "tar.gz", "tar.zst"].into_iter().filter(|x| writable(&format!("a.{x}")).is_some()) {
            let arc = d.join(format!("t.{ext}"));
            let names = ["x", "a", "ab", "w[1]*", "w1"].map(Into::into).to_vec();
            assert!(wait(Kind::Pack { base: d.join("s"), list: vec![(names, arc.clone())], level: 2, trash: false }).is_empty());
            let md = |edits| wait(Kind::Modify { archive: arc.clone(), edits });
            let files = || -> Vec<String> { Archive::open(&arc).unwrap().members.iter().filter(|m| !m.1.is_dir).map(|m| m.0.clone()).collect() };
            // Seuls « a » racine et le nom à jokers partent, pas x/a ni w1.
            assert_eq!(md(vec![Edit::Delete(vec!["a".into(), "w[1]*".into()])]), [""; 0], "{ext}");
            assert_eq!(files(), ["ab", "w1", "x/a/f"], "{ext}");
            // Ajout avec fusion (x/a) et remplacement (ab).
            md(vec![Edit::Add { src: vec![d.join("n/@new"), d.join("n/ab")], into: "".into(), mv: false }]);
            md(vec![Edit::Add { src: vec![d.join("n/a")], into: "x".into(), mv: false }]);
            assert_eq!(files(), ["@new", "ab", "w1", "x/a/f", "x/a/g"], "{ext}");
            // Échange de deux noms, renommage d'un dossier, création.
            md(vec![Edit::Rename(vec![("ab".into(), "w1".into()), ("w1".into(), "ab".into()), ("x/a".into(), "x/é b".into())])]);
            md(vec![Edit::New { member: "vide".into(), dir: true }]);
            assert_eq!(files(), ["@new", "ab", "w1", "x/é b/f", "x/é b/g"], "{ext}");
            assert!(Archive::open(&arc).unwrap().is_dir("vide"));
            // Sortir un élément le retire ; le contenu a suivi l'échange.
            let out = d.join(format!("o-{ext}"));
            assert!(wait(Kind::Unpack { archive: arc.clone(), members: vec!["w1".into(), "x/é b".into()], strip: 0, dest: out.clone(), mv: true }).is_empty());
            assert_eq!(std::fs::read_to_string(out.join("w1")).unwrap(), "neuf", "{ext}");
            assert_eq!(std::fs::read_to_string(out.join("x/é b/g")).unwrap(), "7", "{ext}");
            assert_eq!(files(), ["@new", "ab"], "{ext}");
        }
        // Échec : l'original reste intact et aucun dossier de travail ne traîne.
        let bad = d.join("faux.zip");
        std::fs::write(&bad, "pas un zip").unwrap();
        assert_eq!(wait(Kind::Modify { archive: bad.clone(), edits: vec![Edit::Delete(vec!["a".into()])] }).len(), 1);
        assert_eq!(std::fs::read_to_string(&bad).unwrap(), "pas un zip");
        assert!(!std::fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".ac-")));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn aller_retour_zip_et_tar() {
        let d = std::env::temp_dir().join(format!("ac-arc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src/un dossier/é")).unwrap();
        std::fs::write(d.join("src/un dossier/é/a[1].txt"), "hello").unwrap();
        std::fs::write(d.join("src/b"), "xy").unwrap();
        for ext in ["zip", "7z", "tar.xz", "tar.zst"].into_iter().filter(|x| format(&format!("a.{x}")).is_some()) {
            let out = d.join(format!("t.{ext}"));
            let wait = |k| {
                let j = crate::ops::Job::start(k, || ());
                while !j.finished.load(std::sync::atomic::Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(3));
                }
                assert!(j.errors.lock().unwrap().is_empty(), "{ext} {:?}", j.errors.lock().unwrap());
            };
            wait(crate::ops::Kind::Pack { base: d.join("src"), list: vec![(vec!["un dossier".into(), "b".into()], out.clone())], level: 2, trash: false });
            let mut a = Archive::open(&out).unwrap();
            let l = a.list();
            assert_eq!(l.iter().map(|e| (e.name.as_str(), e.is_dir, e.size)).collect::<Vec<_>>(), [("b", false, 2), ("un dossier", true, 5)], "{ext}");
            a.inner = "un dossier/é".into();
            assert_eq!(a.list()[0].name, "a[1].txt");
            let dst = d.join(format!("x-{ext}"));
            wait(crate::ops::Kind::Unpack { archive: out, members: vec![a.full("a[1].txt")], strip: a.depth(), dest: dst.clone(), mv: false });
            assert_eq!(std::fs::read_to_string(dst.join("a[1].txt")).unwrap(), "hello");
        }
        assert!(is_archive("a.tar.GZ") && is_archive("b.zip") && is_archive("n.log.gz") && !is_archive("c.gz.txt") && !is_archive(".gz") && !is_archive("a.docx"));
        assert!(is_solo("n.log.GZ") && !is_solo("a.tar.gz") && !is_solo("a.zip"));
        assert_eq!(stem("a.b.tar.gz"), "a.b");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Chaque format : lister, puis extraire et comparer le contenu.
    #[test]
    fn tous_les_formats() {
        let d = std::env::temp_dir().join(format!("ac-fmt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("t/é b")).unwrap();
        let text = "salut\n".repeat(5000);
        std::fs::write(d.join("note.txt"), &text).unwrap();
        std::fs::write(d.join("t/é b/x[1].txt"), &text).unwrap();
        std::fs::write(d.join("t/é b/x1.txt"), "autre").unwrap();
        std::fs::write(d.join("@liste"), "arobase").unwrap();
        let sh = |c: &str| assert!(Command::new("sh").arg("-c").arg(c).current_dir(&d).stdout(Stdio::null()).status().unwrap().success(), "{c}");
        for (c, x) in [("gzip -c", "gz"), ("xz -c", "xz"), ("zstd -qc", "zst"), ("bzip2 -c", "bz2"), ("lz4 -qc", "lz4"), ("brotli -c", "br"), ("xz -c --format=lzma", "lzma")] {
            sh(&format!("{c} note.txt > note.txt.{x}"));
            let f = d.join(format!("note.txt.{x}"));
            let a = Archive::open(&f).unwrap();
            assert_eq!(a.list().iter().map(|e| (e.name.as_str(), e.size, e.unknown)).collect::<Vec<_>>(), [("note.txt", 30000, false)], "{x}");
            assert!(a.why_readonly().is_some());
            let out = d.join(format!("o-{x}"));
            assert_eq!(wait(crate::ops::Kind::Unpack { archive: f, members: vec!["note.txt".into()], strip: 0, dest: out.clone(), mv: false }), [""; 0], "{x}");
            assert_eq!(std::fs::read_to_string(out.join("note.txt")).unwrap(), text, "{x}");
        }
        sh("7z a -bd x.wim t && bsdtar -cf x.cpio --format=newc t && bsdtar -cf x.tar t && gzip -c x.tar > cache.gz && xz -c x.tar > x.tar.xz && bsdtar -cf x.iso --format=iso9660 t");
        for x in ["x.wim", "x.cpio", "cache.gz", "x.tar.xz", "x.iso"] {
            // Sans l'avoir parcourue d'abord pour les unes, après pour les autres.
            let f = d.join(x);
            let out = d.join(format!("o-{x}"));
            let mut a = Archive::open(&f).unwrap();
            assert_eq!(a.list().iter().map(|e| (e.name.as_str(), e.is_dir, e.size)).collect::<Vec<_>>(), [("t", true, 30005)], "{x}");
            a.inner = "t/é b".into();
            assert_eq!(a.list().len(), 2, "{x}");
            assert_eq!(wait(crate::ops::Kind::Unpack { archive: f, members: vec![a.full("x[1].txt")], strip: a.depth(), dest: out.clone(), mv: false }), [""; 0], "{x}");
            assert_eq!(std::fs::read_to_string(out.join("x[1].txt")).unwrap(), text, "{x}");
            assert!(!out.join("x1.txt").exists(), "{x}");
        }
        // Dossier entier par 7-Zip, sans ouverture préalable.
        sh("7z a -bd z.wim ./@liste note.txt");
        assert!(wait(crate::ops::Kind::Unpack { archive: d.join("z.wim"), members: vec!["@liste".into()], strip: 0, dest: d.join("z"), mv: false }).is_empty());
        assert_eq!(std::fs::read_dir(d.join("z")).unwrap().count(), 1);
        assert_eq!(std::fs::read_to_string(d.join("z/@liste")).unwrap(), "arobase");
        sh("cp x.wim y.wim; cp note.txt faux.gz; cp note.txt faux.zip");
        assert!(wait(crate::ops::Kind::Unpack { archive: d.join("y.wim"), members: vec![], strip: 0, dest: d.join("tout"), mv: false }).is_empty());
        assert_eq!(std::fs::read_to_string(d.join("tout/t/é b/x1.txt")).unwrap(), "autre");
        // Un texte nommé .gz par erreur se lit tel quel ; un faux zip est refusé.
        assert_eq!(Archive::open(&d.join("faux.gz")).unwrap().list()[0].size, 30000);
        assert!(Archive::open(&d.join("faux.zip")).is_err());
        assert_eq!(utc("2026-12-23 13:59:38.11"), Some(1_798_034_378));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Compression à tous les formats et niveaux, une archive par élément,
    /// puis extraction en une touche.
    #[test]
    fn compresser_et_extraire_ici() {
        use crate::ops::Kind;
        let d = std::env::temp_dir().join(format!("ac-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("un/deux")).unwrap();
        let text = "bonjour ".repeat(4000);
        std::fs::write(d.join("un/deux/a.txt"), &text).unwrap();
        std::fs::write(d.join("@b.txt"), &text).unwrap();
        let all: Vec<std::ffi::OsString> = vec!["un".into(), "@b.txt".into()];
        for x in ["7z", "zip", "tar", "tar.gz", "tar.zst", "tar.xz", "tar.bz2", "tar.lz4", "tgz"].into_iter().filter(|x| format(&format!("a.{x}")).is_some()) {
            for level in if x == "tar" { 2..3 } else { 0..5u8 } {
                let out = d.join(format!("tout {level}.{x}"));
                assert_eq!(wait(Kind::Pack { base: d.clone(), list: vec![(all.clone(), out.clone())], level, trash: false }), [""; 0], "{x} {level}");
                let a = Archive::open(&out).unwrap();
                assert_eq!(a.list().len(), 2, "{x} {level}");
                if level == 0 && x.len() < 4 && x != "tgz" {
                    assert!(out.metadata().unwrap().len() > 60_000, "{x} : rien ne devait être compressé");
                }
            }
        }
        for x in ["gz", "zst", "xz", "bz2", "lz4", "br"].into_iter().filter(|x| format(&format!("a.{x}")).is_some()) {
            let out = d.join(format!("@b.txt.{x}"));
            assert_eq!(wait(Kind::Pack { base: d.clone(), list: vec![(vec!["@b.txt".into()], out.clone())], level: 3, trash: false }), [""; 0], "{x}");
            assert_eq!(Archive::open(&out).unwrap().list()[0].size, 32000, "{x}");
        }
        // Une archive par élément, puis tout extraire à côté, sans rien écraser.
        let list = vec![(vec!["un".into()], d.join("un.7z")), (vec!["@b.txt".into()], d.join("@b.txt.zip"))];
        assert!(wait(Kind::Pack { base: d.clone(), list, level: 2, trash: false }).is_empty());
        let here = |n: &[&str]| wait(Kind::UnpackAll(n.iter().map(|n| (d.join(n), None)).collect()));
        assert_eq!(here(&["un.7z", "tout 2.zip", "@b.txt.gz"]), [""; 0]);
        // Un seul dossier à la racine : il sort tel quel, à côté du premier « un ».
        assert_eq!(std::fs::read_to_string(d.join("un_1/deux/a.txt")).unwrap(), text);
        assert_eq!(std::fs::read_to_string(d.join("@b_1.txt")).unwrap(), text, ".gz : le fichier seul");
        std::fs::rename(d.join("@b.txt.zip"), d.join("seul.zip")).unwrap();
        assert_eq!(here(&["seul.zip"]), [""; 0]);
        assert_eq!(std::fs::read_to_string(d.join("seul/@b.txt")).unwrap(), text, "un seul fichier : dans un dossier quand même");
        assert_eq!(std::fs::read_to_string(d.join("tout 2/un/deux/a.txt")).unwrap(), text);
        assert_eq!(std::fs::read_to_string(d.join("tout 2/@b.txt")).unwrap(), text);
        assert_eq!(std::fs::read_to_string(d.join("@b_1.txt")).unwrap(), text);
        assert!(std::fs::read_dir(&d).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".ac-")));
        // Une archive illisible n'empêche pas les suivantes.
        std::fs::write(d.join("faux.zip"), "pas un zip").unwrap();
        assert_eq!(here(&["faux.zip", "un.7z"]).len(), 1);
        assert!(d.join("un_2/deux/a.txt").exists() && !d.join("faux").exists());
        std::fs::remove_dir_all(d).unwrap();
    }
}
