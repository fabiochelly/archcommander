//! Ctrl+Z : chaque tâche note ce qu'elle a fait, pour pouvoir le défaire.
//!
//! Défaire ne détruit rien : ce qui a été créé va à la corbeille, ce qui a été
//! déplacé revient si sa place est libre. Sur un partage, sans corbeille, seule
//! une copie encore identique à son original est supprimée.

use i18n::tr;
use super::*;
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Trace {
    Moved { from: PathBuf, to: PathBuf },
    /// Créé ici ; `of` : l'original, si c'est une copie.
    Made { at: PathBuf, of: Option<PathBuf> },
    /// À la corbeille, reconnu ensuite à son numéro.
    Trashed { at: PathBuf, ino: u64 },
    /// L'ancienne version a été remplacée : elle ne peut pas revenir.
    Replaced(PathBuf),
}

/// Une action annulable.
pub struct Deed {
    pub title: String,
    pub what: What,
    /// Une partie, ou tout, ne peut pas être défait.
    pub fixed: bool,
}

pub enum What {
    Names(Vec<(PathBuf, PathBuf)>),
    Traces(Vec<Trace>),
}

impl Deed {
    pub fn names(v: Vec<(PathBuf, PathBuf)>) -> Deed {
        let title = match &v[..] {
            [(a, _)] => tr!("Rename of “{}”", crate::panel::name_of(a)),
            _ => tr!("Rename of {} items", v.len()),
        };
        Deed { title, what: What::Names(v), fixed: false }
    }

    /// `rel` a été créé dans `dir` : le premier niveau neuf emporte le reste.
    pub fn made(v: Vec<PathBuf>) -> Deed {
        let title = match &v[..] {
            [a] => tr!("Creation of “{}”", crate::panel::name_of(a)),
            _ => tr!("Creation of {} items", v.len()),
        };
        Deed { title, what: What::Traces(v.into_iter().map(|at| Trace::Made { at, of: None }).collect()), fixed: false }
    }

    /// Ce qu'une tâche finie laisse à annuler, s'il y a de quoi.
    pub fn of(j: &Job) -> Option<Deed> {
        let v = std::mem::take(&mut *j.log.lock().unwrap());
        let fixed = j.fixed.load(Relaxed);
        (!v.is_empty() || fixed).then(|| Deed { title: j.title.clone(), what: What::Traces(v), fixed })
    }
}

/// Le plus haut élément que créer `rel` dans `dir` va ajouter.
pub fn first_new(dir: &Path, rel: &str) -> Option<PathBuf> {
    let p = dir.join(rel.trim_end_matches('/'));
    p.ancestors().take_while(|a| *a != dir && fs::symlink_metadata(a).is_err()).last().map(Into::into)
}

/// Même contenu : la date suffit, sinon on relit.
fn same_file(a: &Path, b: &Path) -> Res<bool> {
    let (x, y) = (fs::symlink_metadata(a)?, fs::symlink_metadata(b)?);
    if x.file_type() != y.file_type() || x.len() != y.len() {
        return Ok(false);
    }
    if x.is_symlink() {
        return Ok(fs::read_link(a)? == fs::read_link(b)?);
    }
    if x.mtime() == y.mtime() {
        return Ok(true);
    }
    let (mut f, mut g) = (io::BufReader::with_capacity(1 << 20, File::open(a)?), io::BufReader::with_capacity(1 << 20, File::open(b)?));
    loop {
        use io::BufRead;
        let (s, t) = (f.fill_buf()?, g.fill_buf()?);
        let n = s.len().min(t.len());
        if n == 0 {
            return Ok(s.len() == t.len());
        }
        if s[..n] != t[..n] {
            return Ok(false);
        }
        f.consume(n);
        g.consume(n);
    }
}

/// Là où il n'y a pas de corbeille : ne supprime que ce qui existe encore,
/// identique, ailleurs ; ou ce qui est resté vide.
fn unmake_far(at: &Path, of: Option<&Path>) -> Res {
    let kept = || other(tr!("modified since, and no trash here: kept"));
    let m = fs::symlink_metadata(at)?;
    if m.is_dir() {
        for e in fs::read_dir(at)?.collect::<Res<Vec<_>>>()? {
            unmake_far(&e.path(), of.map(|o| o.join(e.file_name())).as_deref())?;
        }
        return fs::remove_dir(at);
    }
    let ok = match of {
        Some(o) => same_file(at, o).unwrap_or(false),
        None => m.is_file() && m.len() == 0,
    };
    if ok { fs::remove_file(at) } else { Err(kept()) }
}

#[cfg(not(target_os = "macos"))]
/// Corbeilles où ce chemin a pu aller : celle du compte, et celles des volumes.
fn bins(at: &Path) -> Vec<PathBuf> {
    let me = rustix::process::getuid().as_raw();
    let home = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| crate::util::home().join(".local/share"));
    let tops = at.ancestors().skip(1).flat_map(|a| [a.join(format!(".Trash-{me}")), a.join(format!(".Trash/{me}"))]);
    std::iter::once(home.join("Trash")).chain(tops).map(|b| b.join("files")).filter(|b| b.is_dir()).collect()
}

/// L'élément de la corbeille qui était en `at`.
fn in_trash(at: &Path, ino: u64) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    return crate::mac::in_trash(at, ino);
    #[cfg(not(target_os = "macos"))]
    {
    use std::os::unix::fs::DirEntryExt;
    bins(at).iter().flat_map(|b| fs::read_dir(b).into_iter().flatten().flatten()).filter(|e| e.ino() == ino).map(|e| e.path()).find(|p| crate::special::origin(p).is_ok_and(|o| o == at))
    }
}

impl Runner<'_> {
    pub(super) fn note(&self, t: Trace) {
        if !self.quiet {
            self.j.log.lock().unwrap().push(t);
        }
    }

    /// Mis en place en `d` : déplacé, copié, ou sorti d'une archive.
    pub(super) fn placed(&self, s: &Path, d: &Path, mv: bool, replaced: bool) {
        self.note(match mv {
            true if !self.fitting => Trace::Moved { from: s.into(), to: d.into() },
            _ if replaced => return self.note(Trace::Replaced(d.into())),
            _ => Trace::Made { at: d.into(), of: (!self.fitting).then(|| s.into()) },
        });
        if replaced {
            self.note(Trace::Replaced(d.into()));
        }
    }

    /// Défait dans l'ordre inverse. Interrompu, il rend le reste à annuler.
    pub(super) fn undo(&mut self, what: Vec<Trace>) {
        // Ce qui est dans un dossier créé partira avec lui.
        let made: FxHashSet<PathBuf> = what.iter().filter_map(|t| if let Trace::Made { at, .. } = t { Some(at.clone()) } else { None }).collect();
        let inside = |t: &Trace| matches!(t, Trace::Made { at, .. } if at.ancestors().skip(1).any(|a| made.contains(a)));
        let mut left: Vec<Trace> = what.into_iter().filter(|t| !inside(t)).collect();
        self.quiet = true;
        self.j.total.store(left.len() as u64, Relaxed);
        while self.check().is_ok() && let Some(t) = left.last().cloned() {
            let (Trace::Moved { to: p, .. } | Trace::Made { at: p, .. } | Trace::Trashed { at: p, .. } | Trace::Replaced(p)) = &t;
            self.label(p);
            let r = self.revert(&t);
            if self.j.cancel.load(Relaxed) {
                break;
            }
            left.pop();
            if let Err(e) = r {
                self.fail(p, &e);
            }
            self.j.done.fetch_add(1, Relaxed);
        }
        *self.j.log.lock().unwrap() = left;
        self.j.fixed.store(false, Relaxed);
    }

    fn revert(&mut self, t: &Trace) -> Res {
        match t {
            Trace::Moved { from, to } => {
                fs::symlink_metadata(to)?;
                if let Some(d) = from.parent() {
                    fs::create_dir_all(d)?;
                }
                let bad = self.j.errors.lock().unwrap().len();
                // Rien n'est remplacé : une place reprise entre-temps reste à qui l'a prise.
                self.sticky = Some(Answer::Skip);
                self.run(Kind::Copy { src: vec![to.clone()], dest: from.clone(), exact: true, mv: true, clobber: false });
                self.sticky = None;
                if fs::symlink_metadata(to).is_ok() && self.j.errors.lock().unwrap().len() == bad {
                    return Err(other(tr!("left there, because {} exists again", crate::util::tilde(from))));
                }
                Ok(())
            }
            Trace::Made { at, of } => {
                let m = fs::symlink_metadata(at)?;
                if crate::net::split(at).is_some() {
                    return unmake_far(at, of.as_deref());
                }
                no_mount(at, &mounts()?)?;
                // Resté vide : rien à garder.
                if m.is_dir() && fs::remove_dir(at).is_ok() || m.is_file() && m.len() == 0 && fs::remove_file(at).is_ok() {
                    return Ok(());
                }
                crate::special::throw(at).map_err(other)
            }
            Trace::Trashed { at, ino } => {
                let p = in_trash(at, *ino).ok_or_else(|| other(tr!("no longer in the trash")))?;
                self.run(Kind::Restore(vec![p]));
                Ok(())
            }
            Trace::Replaced(_) => Err(other(tr!("the old version, replaced, cannot come back"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{run, tmp, txt};
    use super::*;

    fn wait(j: &Arc<Job>) {
        let t = Instant::now();
        while !j.finished.load(Relaxed) {
            assert!(t.elapsed().as_secs() < 10, "tâche bloquée");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn back(j: &Arc<Job>) -> Vec<String> {
        let Some(Deed { title, what: What::Traces(what), .. }) = Deed::of(j) else { panic!("rien à annuler") };
        let u = Job::start(Kind::Undo { title, what }, || ());
        wait(&u);
        u.errors.lock().unwrap().clone()
    }

    #[test]
    fn deplacements_annules() {
        let t = tmp("defaire");
        let (src, dst) = (t.0.join("src"), t.0.join("dst"));
        // Simple renommage.
        let j = run(&[src.join("a.txt")], &dst, false, true, None);
        assert!(!src.join("a.txt").exists());
        assert_eq!(back(&j), Vec::<String>::new());
        assert_eq!(txt(src.join("a.txt")), "neuf");
        // Fusion : chacun revient, et l'ajout d'un autre ne bouge pas.
        fs::create_dir_all(dst.join("src/sub")).unwrap();
        fs::write(dst.join("src/sub/deja"), "là").unwrap();
        let j = run(&[src.clone()], &dst, false, true, None);
        assert!(!src.join("sub/b.txt").exists());
        assert_eq!(back(&j), Vec::<String>::new());
        assert_eq!((txt(src.join("a.txt")), txt(src.join("sub/b.txt")), txt(dst.join("src/sub/deja"))), ("neuf".into(), "b".into(), "là".into()));
        assert_eq!(fs::read_dir(dst.join("src")).unwrap().count(), 1);
        // La place a été reprise : rien n'est écrasé.
        let j = run(&[src.join("a.txt")], &dst, false, true, None);
        fs::write(src.join("a.txt"), "autre").unwrap();
        let e = back(&j);
        assert!(e.len() == 1 && e[0].contains("existe de nouveau"), "{e:?}");
        assert_eq!((txt(src.join("a.txt")), txt(dst.join("a.txt"))), ("autre".into(), "neuf".into()));
    }

    #[test]
    fn premier_niveau_cree() {
        let t = tmp("premier");
        assert_eq!(first_new(&t.0, "src/x/y/"), Some(t.0.join("src/x")));
        assert_eq!(first_new(&t.0, "z.txt"), Some(t.0.join("z.txt")));
        assert_eq!(first_new(&t.0, "src"), None);
    }

    /// Sans corbeille : supprimé seulement si l'original est toujours là, identique.
    #[test]
    fn copies_lointaines() {
        let t = tmp("loin");
        let (src, dst) = (t.0.join("src"), t.0.join("dst"));
        let _ = fs::remove_file(src.join("lien"));
        run(&[src.clone()], &dst, false, false, None);
        let c = dst.join("src");
        fs::write(c.join("sub/b.txt"), "B").unwrap();
        File::options().write(true).open(c.join("sub/b.txt")).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        assert!(unmake_far(&c, Some(&src)).is_err());
        assert_eq!(txt(c.join("sub/b.txt")), "B");
        fs::write(c.join("sub/b.txt"), "b").unwrap();
        unmake_far(&c.join("sub"), Some(&src.join("sub"))).unwrap();
        assert!(!c.join("sub").exists() && src.join("sub/b.txt").exists());
        assert!(unmake_far(&src.join("a.txt"), None).is_err());
    }

    /// Avec la vraie corbeille, dans un dossier à part : lancé par `corbeille_annulee`.
    #[test]
    #[ignore]
    fn corbeille_a_part() {
        let t = tmp("corbeille-z");
        let (src, dst) = (t.0.join("src"), t.0.join("dst"));
        let j = Job::start(Kind::Trash(vec![src.join("a.txt"), src.join("sub")]), || ());
        wait(&j);
        assert!(!src.join("a.txt").exists() && !src.join("sub").exists());
        assert_eq!(back(&j), Vec::<String>::new());
        assert_eq!((txt(src.join("a.txt")), txt(src.join("sub/b.txt"))), ("neuf".into(), "b".into()));
        // Une copie part à la corbeille, même modifiée ; l'original reste.
        let j = run(&[src.clone()], &dst, false, false, None);
        fs::write(dst.join("src/a.txt"), "retouché").unwrap();
        assert_eq!(back(&j), Vec::<String>::new());
        assert!(!dst.join("src").exists() && src.join("a.txt").exists());
        #[cfg(target_os = "macos")]
        let bins = |_: &Path| vec![crate::app::home_trash()];
        let kept = bins(&t.0).iter().any(|b| fs::read_to_string(b.join("src/a.txt")).is_ok_and(|s| s == "retouché"));
        assert!(kept, "la copie modifiée est récupérable");
        // Remplacer ne s'annule pas, et se dit.
        fs::write(dst.join("a.txt"), "ancien").unwrap();
        let j = run(&[src.join("a.txt")], &dst, false, false, Some(Answer::Overwrite));
        let e = back(&j);
        assert!(e.len() == 1 && e[0].contains("remplacée"), "{e:?}");
        assert_eq!(txt(dst.join("a.txt")), "neuf");
        // Archive : les originaux reviennent, l'archive part.
        let j = Job::start(Kind::Pack { base: src.clone(), list: vec![(vec!["a.txt".into()], src.join("x.tar"))], level: 1, trash: true }, || ());
        wait(&j);
        assert!(src.join("x.tar").exists() && !src.join("a.txt").exists(), "{:?}", j.errors.lock().unwrap());
        assert_eq!(back(&j), Vec::<String>::new());
        assert!(!src.join("x.tar").exists() && src.join("a.txt").exists());
        // Suppression définitive : annoncée comme telle.
        let j = Job::start(Kind::Delete(vec![src.join("a.txt")]), || ());
        wait(&j);
        assert!(matches!(Deed::of(&j), Some(Deed { fixed: true, what: What::Traces(v), .. }) if v.is_empty()));
    }

    #[test]
    fn corbeille_annulee() {
        let t = tmp("corbeille-a");
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--ignored", "--exact", "ops::undo::tests::corbeille_a_part"]).env("XDG_DATA_HOME", t.0.join("data"));
        // La corbeille du Finder ne suit pas HOME.
        #[cfg(not(target_os = "macos"))]
        c.env("HOME", &t.0);
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
        assert!(String::from_utf8_lossy(&o.stdout).contains("1 passed"));
    }
}
