//! Dossiers spéciaux : la corbeille et les volumes amovibles.

use i18n::tr;
use crate::app::Msg;
use std::fs;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Sender;
use std::time::Duration;

// --------------------------------------------------------------- corbeille
/// Racine de la corbeille (le parent de « files ») qui contient ce chemin :
/// celle du dossier personnel, ou « .Trash-1000 » à la racine d'un volume.
pub fn trash_root(dir: &Path) -> Option<&Path> {
    #[cfg(target_os = "macos")]
    return dir.ancestors().find(|a| a.file_name().is_some_and(|n| n == ".Trash") || a.parent().and_then(Path::file_name).is_some_and(|p| p == ".Trashes"));
    #[cfg(not(target_os = "macos"))]
    dir.ancestors().filter(|a| a.file_name().is_some_and(|n| n == "files")).filter_map(Path::parent).find(|r| {
        let n = r.file_name().unwrap_or_default().as_bytes();
        n == b"Trash" || n.starts_with(b".Trash-") || r.parent().and_then(Path::file_name).is_some_and(|p| p == ".Trash")
    })
}

/// Le dossier d'une corbeille où sont ses éléments.
pub fn files(root: &Path) -> PathBuf {
    if cfg!(target_os = "macos") { root.into() } else { root.join("files") }
}

/// Met à la corbeille.
pub fn throw(p: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return crate::mac::trash(p);
    #[cfg(not(target_os = "macos"))]
    trash::delete(p).map_err(|e| e.to_string())
}

/// Fiche qui dit d'où vient un élément placé directement dans la corbeille.
pub fn info_of(p: &Path) -> Option<PathBuf> {
    let root = trash_root(p.parent()?)?;
    #[cfg(target_os = "macos")]
    return (p.parent()? == root).then(|| crate::mac::note_of(p));
    #[cfg(not(target_os = "macos"))]
    {
    if p.parent()? != root.join("files") {
        return None;
    }
    let mut n = p.file_name()?.to_os_string();
    n.push(".trashinfo");
    Some(root.join("info").join(n))
    }
}

pub fn origin(p: &Path) -> io::Result<PathBuf> {
    let none = || io::Error::new(io::ErrorKind::NotFound, tr!("unknown original location"));
    let s = fs::read(info_of(p).ok_or_else(none)?).map_err(|_| none())?;
    let l = s.split(|b| *b == b'\n').find_map(|l| l.strip_prefix(b"Path=")).ok_or_else(none)?;
    let to = PathBuf::from(std::ffi::OsString::from_vec(crate::util::percent(l.trim_ascii_end())));
    if to.is_absolute() {
        return Ok(to);
    }
    // Corbeille d'un volume : le chemin part de la racine du volume.
    let root = trash_root(p).ok_or_else(none)?;
    let top = root.ancestors().find(|a| !a.file_name().is_some_and(|n| n.as_bytes().starts_with(b".Trash")) && *a != root).ok_or_else(none)?;
    if to.components().any(|c| c == std::path::Component::ParentDir) {
        return Err(none());
    }
    Ok(top.join(to))
}

/// Partage monté par GVFS : tous ont le même numéro de disque.
pub fn share(p: &Path) -> Option<String> {
    let s = p.to_str()?;
    Some(s.split_once("/gvfs/")?.1.split('/').next()?.into())
}

/// Disque à plateaux, clé USB, carte SD ou réseau : y lire ou écrire de front
/// ralentit tout. Rend le nom du disque, le même pour toutes ses partitions.
pub fn slow_disk(p: &Path) -> Option<String> {
    let p = fs::canonicalize(p).unwrap_or_else(|_| p.into());
    if crate::index::is_remote(&p) {
        use std::os::unix::fs::MetadataExt;
        return share(&p).or_else(|| Some(fs::metadata(&p).map_or(String::new(), |m| m.dev().to_string())));
    }
    if cfg!(target_os = "macos") {
        return None;
    }
    let all = fs::read("/proc/self/mountinfo").map_or(vec![], |s| parse(&s));
    let Some(m) = all.iter().filter(|m| p.starts_with(&m.at)).max_by_key(|m| m.at.as_os_str().len()) else { return None };
    let dev = fs::canonicalize(&m.dev).unwrap_or_else(|_| m.dev.clone().into());
    let dev = slave(&dev).unwrap_or(dev);
    let (d, usb) = disk_of(&dev)?;
    let slow = usb || d.as_os_str().as_bytes().starts_with(b"/dev/mmcblk") || sys(&d).and_then(|s| fs::read_to_string(s.join("queue/rotational")).ok()).is_some_and(|r| r.trim() == "1");
    slow.then(|| d.to_string_lossy().into_owned())
}

// ---------------------------------------------------------------- volumes
#[derive(Clone, Debug, PartialEq)]
pub struct Mount {
    pub dev: String,
    pub at: PathBuf,
}

impl Mount {
    pub fn name(&self) -> String {
        self.at.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }
}

pub fn is_media(dir: &Path) -> bool {
    if cfg!(target_os = "macos") {
        return dir.starts_with("/Volumes");
    }
    ["/run/media", "/media", "/mnt"].iter().any(|m| dir.starts_with(m))
}

/// Pour l'affichage, à chaque image : relus deux fois par seconde au plus.
pub fn mounts_shown() -> Vec<Mount> {
    use std::time::{Duration, Instant};
    static LAST: std::sync::Mutex<Option<(Instant, Vec<Mount>)>> = std::sync::Mutex::new(None);
    let mut l = LAST.lock().unwrap();
    if l.as_ref().is_none_or(|x| x.0.elapsed() > Duration::from_millis(500)) {
        *l = Some((Instant::now(), mounts()));
    }
    l.as_ref().map(|x| x.1.clone()).unwrap_or_default()
}

/// Volumes montés là où se montent les médias. Lit une table du noyau, sans
/// toucher aux disques : jusqu'à une demi-milliseconde.
pub fn mounts() -> Vec<Mount> {
    #[cfg(target_os = "macos")]
    return crate::mac::media();
    #[cfg(not(target_os = "macos"))]
    fs::read("/proc/self/mountinfo").map_or(vec![], |s| parse(&s)).into_iter().filter(|m| is_media(&m.at)).collect()
}

fn parse(s: &[u8]) -> Vec<Mount> {
    s.split(|b| *b == b'\n')
        .filter_map(|l| {
            let mut f = l.split(|b| *b == b' ');
            let at = PathBuf::from(std::ffi::OsString::from_vec(octal(f.nth(4)?)));
            let dev = octal(f.skip_while(|x| *x != b"-").nth(2)?);
            dev.starts_with(b"/dev/").then(|| Mount { dev: String::from_utf8_lossy(&dev).into_owned(), at })
        })
        .collect()
}

/// Le noyau écrit « \040 » pour une espace.
fn octal(b: &[u8]) -> Vec<u8> {
    let (mut o, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let n = b.get(i + 1..i + 4).filter(|d| b[i] == b'\\' && d.iter().all(|c| (b'0'..b'8').contains(c)));
        o.push(n.map_or(b[i], |d| d.iter().fold(0u8, |a, c| a.wrapping_mul(8) + (c - b'0'))));
        i += if n.is_some() { 4 } else { 1 };
    }
    o
}

/// Volume à éjecter depuis ce dossier : celui où l'on est, sinon celui sous
/// le curseur, sinon le seul monté dessous.
pub fn target(all: &[Mount], dir: &Path, under: Option<&Path>) -> Option<Mount> {
    let holds = |p: &Path| all.iter().filter(|m| p.starts_with(&m.at)).max_by_key(|m| m.at.as_os_str().len());
    let below = |p: &Path| {
        let mut v = all.iter().filter(|m| m.at.starts_with(p));
        v.next().filter(|_| v.next().is_none())
    };
    holds(dir).or_else(|| under.and_then(|u| holds(u).or_else(|| below(u)))).or_else(|| below(dir)).cloned()
}

/// Démonte, puis coupe l'alimentation d'un disque USB dont plus rien n'est
/// monté : il peut alors être débranché.
pub fn eject(m: Mount, tx: Sender<Msg>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let (s, bad) = match try_eject(&m) {
            Ok(s) => (s, false),
            Err(s) => (s, true),
        };
        let _ = tx.send(Msg::Toast(s, bad));
        ctx.request_repaint();
    });
}

#[cfg(not(target_os = "macos"))]
fn udisks(verb: &str, dev: &str) -> Result<(), String> {
    match Command::new("udisksctl").args([verb, "-b", dev]).output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or(tr!("failed")).into()),
        Err(_) => Err(tr!("udisksctl not found (package udisks2)").into()),
    }
}

#[cfg(target_os = "macos")]
use crate::mac::eject as try_eject;

#[cfg(not(target_os = "macos"))]
fn try_eject(m: &Mount) -> Result<String, String> {
    let name = m.name();
    let mut tries = 0;
    while let Err(e) = udisks("unmount", &m.dev) {
        if !e.contains("busy") {
            return Err(e);
        }
        // Nos propres lectures en cours se terminent en un instant.
        tries += 1;
        if tries > 8 {
            return Err(tr!("“{name}” is still in use by a program"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let done = tr!("“{name}” is unmounted");
    // Volume chiffré : refermer, puis remonter au disque qui le porte.
    let mut dev = fs::canonicalize(&m.dev).unwrap_or_else(|_| m.dev.clone().into());
    if let Some(s) = slave(&dev) {
        // Jamais le disque interne, ni un volume encore monté ailleurs.
        let used = fs::read("/proc/self/mountinfo").map_or(vec![], |t| parse(&t)).iter().any(|x| x.dev == m.dev);
        if used || !disk_of(&s).is_some_and(|d| d.1) || udisks("lock", &s.to_string_lossy()).is_err() {
            return Ok(done);
        }
        dev = s;
    }
    let Some((disk, usb)) = disk_of(&dev) else { return Ok(done) };
    let all = fs::read("/proc/self/mountinfo").map_or(vec![], |s| parse(&s));
    let shares = |d: &str| {
        let d = fs::canonicalize(d).unwrap_or_else(|_| d.into());
        let d = slave(&d).unwrap_or(d);
        disk_of(&d).is_some_and(|x| x.0 == disk)
    };
    if all.iter().any(|x| shares(&x.dev)) {
        return Ok(tr!("{done}; another partition of the disk is still mounted"));
    }
    if disk.to_string_lossy().starts_with("/dev/sr") {
        let _ = Command::new("eject").arg(&disk).output();
        return Ok(tr!("“{name}” is ejected"));
    }
    Ok(if usb && udisks("power-off", &disk.to_string_lossy()).is_ok() { tr!("“{name}” can be unplugged") } else { done })
}

fn sys(dev: &Path) -> Option<PathBuf> {
    fs::canonicalize(Path::new("/sys/class/block").join(dev.file_name()?)).ok()
}

fn slave(dev: &Path) -> Option<PathBuf> {
    Some(Path::new("/dev").join(fs::read_dir(sys(dev)?.join("slaves")).ok()?.flatten().next()?.file_name()))
}

/// Disque entier d'une partition, et s'il est branché en USB.
fn disk_of(dev: &Path) -> Option<(PathBuf, bool)> {
    let s = sys(dev)?;
    let d = if s.join("partition").exists() { s.parent()? } else { &s };
    Some((Path::new("/dev").join(d.file_name()?), s.components().any(|c| c.as_os_str().as_bytes().starts_with(b"usb"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn corbeilles_reconnues() {
        let r = |p: &'static str| trash_root(Path::new(p)).map(|p| p.to_str().unwrap());
        assert_eq!(r("/h/.local/share/Trash/files"), Some("/h/.local/share/Trash"));
        assert_eq!(r("/h/.local/share/Trash/files/a/files/b"), Some("/h/.local/share/Trash"));
        assert_eq!(r("/run/media/f/CLE/.Trash-1000/files/x"), Some("/run/media/f/CLE/.Trash-1000"));
        assert_eq!(r("/mnt/.Trash/1000/files"), Some("/mnt/.Trash/1000"));
        assert_eq!((r("/h/files"), r("/h/Trash")), (None, None));
        assert_eq!(info_of(Path::new("/t/Trash/files/a b")), Some("/t/Trash/info/a b.trashinfo".into()));
        assert_eq!(info_of(Path::new("/t/Trash/files/d/x")), None);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn volumes_montes() {
        let v = parse(b"36 25 8:1 / /run/media/f/MA\\040CLE rw - vfat /dev/sda1 rw\n40 25 0:50 / /proc rw shared:1 - proc proc rw\n41 25 8:2 / /run/media/f/B rw shared:2 - ext4 /dev/sda2 rw\n");
        assert_eq!(v.iter().map(Mount::name).collect::<Vec<_>>(), ["MA CLE", "B"]);
        let t = |d: &str, u: Option<&str>| target(&v, Path::new(d), u.map(Path::new)).map(|m| m.dev);
        assert_eq!(t("/run/media/f/MA CLE/photos", None).as_deref(), Some("/dev/sda1"));
        assert_eq!(t("/run/media/f", Some("/run/media/f/B")).as_deref(), Some("/dev/sda2"));
        assert_eq!(t("/run/media", Some("/run/media/f")), None);
        assert_eq!(target(&v[..1], Path::new("/run/media"), None).map(|m| m.name()).as_deref(), Some("MA CLE"));
    }
}
