//! Archives avec les seuls outils d'un Mac : `bsdtar` fait aussi les zip et
//! les 7z, mais il n'y a ni 7-Zip, ni zstd, ni lz4.

use crate::archive::{strength, Format};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Command;

/// Rien n'est demandé dans un terminal : une archive chiffrée échoue tout de suite.
pub const NO_PASSWORD: [&str; 2] = ["--passphrase", "-"];

/// La même chose pour `-c`, où cette option fait échouer le bsdtar d'Apple :
/// sans terminal, il n'a personne à qui demander.
pub fn apart(c: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    // SAFETY : simple appel système, permis entre `fork` et `exec`.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        })
    }
}

/// Création par `bsdtar` de ce que d'autres outils font sous Linux.
pub fn compression(f: Format, out: &Path, names: &[OsString], level: u8) -> Option<Command> {
    let (format, filter, options) = match f {
        Format::Seven(t) => {
            let f = if t == "7z" { "7zip" } else { "zip" };
            (f, None, if level == 0 { format!("{f}:compression=store") } else { format!("{f}:compression-level={}", strength(t, level)) })
        }
        Format::Solo("xz") => ("raw", Some("--xz"), format!("xz:compression-level={},xz:threads=0", strength("xz", level))),
        _ => return None,
    };
    let mut c = Command::new("bsdtar");
    c.arg("-cf").arg(out).arg(format!("--format={format}")).args(filter).arg(format!("--options={options}")).arg("--").args(names).env("COPYFILE_DISABLE", "1");
    Some(c)
}

/// Format à demander pour récrire `name`, si ce n'est pas un tar.
pub fn container(name: &str) -> Option<&'static str> {
    match name.rsplit('.').next()?.to_lowercase().as_str() {
        "7z" | "cb7" => Some("--format=7zip"),
        "zip" | "jar" | "cbz" | "xpi" | "whl" | "apk" => Some("--format=zip"),
        _ => None,
    }
}

/// Zip de Windows : accents de l'époque, et rien qui remonte (« .. »).
pub fn windows_zip(file: &Path, to: &Path) -> Command {
    let mut c = Command::new("bsdtar");
    c.arg("-xf").arg(file).arg("-C").arg(to).args(["--options=zip:hdrcharset=CP850", "--exclude", "..", "--exclude", r"..\\*", "--exclude", r"*\\..\\*"]).args(NO_PASSWORD);
    c
}

/// Le sommaire d'un zip est à sa fin, et `bsdtar` se passe de lui sans rien dire.
pub fn zip_whole(file: &Path) -> io::Result<bool> {
    let mut f = File::open(file)?;
    let len = f.seek(SeekFrom::End(0))?;
    f.seek(SeekFrom::Start(len.saturating_sub(65_557)))?;
    let mut b = vec![];
    f.read_to_end(&mut b)?;
    let at = b.windows(4).rposition(|w| w == b"PK\x05\x06").and_then(|i| b.get(i + 12..i + 20));
    Ok(at.is_some_and(|b| {
        let n = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        // Au-delà de 4 Go, la vraie place est écrite ailleurs.
        n(0) == u32::MAX || n(4) == u32::MAX || n(0) as u64 + n(4) as u64 <= len
    }))
}

/// `bsdtar` donne « é » en deux caractères, le clavier et les dossiers en un seul.
pub fn nfc(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    if s.is_ascii() { s.into() } else { s.nfc().collect() }
}

/// Les membres `names` tels que l'archive les écrit (`all`) : `bsdtar` n'en
/// reconnaît pas d'autre. Un dossier n'a pas toujours sa ligne : le début d'un
/// chemin compte aussi.
pub fn raw_names(all: &[String], names: &[String]) -> Vec<String> {
    let mut out = vec![];
    for n in names {
        let depth = n.split('/').count();
        let mut same: Vec<String> = vec![];
        for r in all.iter().filter(|r| !n.is_ascii() && !r.is_ascii()) {
            let r = r.trim_start_matches("./").split('/').take(depth).collect::<Vec<_>>().join("/");
            if nfc(&r) == nfc(n) && !same.contains(&r) {
                same.push(r);
            }
        }
        if same.is_empty() { out.push(n.clone()) } else { out.append(&mut same) }
    }
    out
}
