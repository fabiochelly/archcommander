//! Fichiers ouverts depuis une archive : la copie et sa note restent sur le
//! disque. Modifiée après la fermeture d'ArchCommander, même après un
//! redémarrage, elle est encore proposée au lancement suivant.

use crate::app::{changed_at, Tracked};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Sans modification pendant ce temps, la copie est effacée.
const KEEP: Duration = Duration::from_secs(7 * 86400);

#[derive(Serialize, Deserialize)]
struct Note {
    /// Fenêtre qui surveille ce fichier.
    pid: u32,
    archive: PathBuf,
    member: Option<String>,
    file: PathBuf,
    /// Dossier à effacer avec la note.
    tmp: PathBuf,
    /// Dernier état dont l'utilisateur a décidé.
    seen: Option<SystemTime>,
    since: SystemTime,
}

pub fn dir() -> PathBuf {
    crate::config::state_file().with_file_name("ouverts")
}

fn write(at: &Path, n: &Note) -> std::io::Result<()> {
    let t = at.with_extension("tmp");
    fs::write(&t, serde_json::to_vec(n)?)?;
    fs::rename(&t, at)
}

/// Commence à suivre `file`, sorti dans `tmp`.
pub fn track(d: &Path, archive: PathBuf, member: Option<String>, file: PathBuf, tmp: PathBuf) -> Tracked {
    use std::os::unix::fs::DirBuilderExt;
    let seen = changed_at(&file);
    let at = d.join(tmp.file_name().unwrap_or_default()).with_extension("json");
    let n = Note { pid: std::process::id(), archive, member, file, tmp, seen, since: SystemTime::now() };
    let _ = fs::DirBuilder::new().recursive(true).mode(0o700).create(d);
    let note = write(&at, &n).is_ok().then_some(at);
    Tracked { archive: n.archive, member: n.member, file: n.file, seen, note }
}

/// L'utilisateur a décidé du sort de cette version : ne plus la proposer.
pub fn settled(note: &Path, seen: Option<SystemTime>) {
    if let Some(mut n) = fs::read(note).ok().and_then(|b| serde_json::from_slice::<Note>(&b).ok()) {
        (n.seen, n.since) = (seen, SystemTime::now());
        let _ = write(note, &n);
    }
}

/// Reprend les fichiers laissés par une fenêtre qui n'est plus là.
pub fn resume(d: &Path) -> Vec<Tracked> {
    #[cfg(target_os = "macos")]
    let name = |pid: u32| crate::mac::comm(pid as i32);
    #[cfg(not(target_os = "macos"))]
    let name = |pid: u32| fs::read_to_string(format!("/proc/{pid}/comm")).ok();
    let me = std::process::id();
    let mut v = vec![];
    for at in fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")) {
        let Some(mut n) = fs::read(&at).ok().and_then(|b| serde_json::from_slice::<Note>(&b).ok()) else { continue };
        if n.pid != me && name(n.pid).is_some_and(|c| Some(c) == name(me)) {
            continue;
        }
        let now = changed_at(&n.file);
        let old = now == n.seen && n.since.elapsed().is_ok_and(|t| t > KEEP);
        if now.is_none() || old {
            // Seulement un dossier que nous avons créé, et rien de non décidé.
            if n.file.starts_with(&n.tmp) && n.tmp.with_extension("json").file_name() == at.file_name() {
                let _ = fs::remove_dir_all(&n.tmp);
            }
            let _ = fs::remove_file(&at);
            continue;
        }
        n.pid = me;
        let _ = write(&at, &n);
        v.push(Tracked { archive: n.archive, member: n.member, file: n.file, seen: n.seen, note: Some(at) });
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modification_retrouvee() {
        let d = std::env::temp_dir().join(format!("ac-ouverts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let make = |n: &str| {
            let tmp = d.join(n);
            fs::create_dir_all(&tmp).unwrap();
            fs::write(tmp.join("a.txt"), "un").unwrap();
            track(&d, "/x/arc.zip".into(), Some("a.txt".into()), tmp.join("a.txt"), tmp)
        };
        let (edited, same) = (make("1-0"), make("1-1"));
        let later = |s| fs::File::open(&edited.file).unwrap().set_modified(SystemTime::now() + Duration::from_secs(s)).unwrap();
        // Une autre fenêtre, fermée depuis : numéro de processus impossible.
        let leave = |t: &Tracked, age: u64| {
            let at = t.note.as_ref().unwrap();
            let mut n: Note = serde_json::from_slice(&fs::read(at).unwrap()).unwrap();
            (n.pid, n.since) = (u32::MAX, SystemTime::now() - Duration::from_secs(age));
            write(at, &n).unwrap();
        };
        later(5);
        leave(&edited, 30 * 86400);
        leave(&same, 30 * 86400);
        let v = resume(&d);
        // Modifié : gardé, quel que soit son âge. Intact et ancien : effacé.
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].file.clone(), v[0].member.as_deref()), (edited.file.clone(), Some("a.txt")));
        assert_ne!(changed_at(&v[0].file), v[0].seen);
        assert!(edited.file.exists() && !same.file.exists() && !d.join("1-1.json").exists());
        // Une fois décidé, il n'est plus proposé.
        settled(v[0].note.as_ref().unwrap(), changed_at(&v[0].file));
        let v = resume(&d);
        assert_eq!(changed_at(&v[0].file), v[0].seen);
        fs::remove_dir_all(&d).unwrap();
        assert!(resume(&d).is_empty());
    }
}
