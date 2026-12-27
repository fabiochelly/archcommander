//! Recherche de fichiers (nom et contenu), avec le moteur de ripgrep.

use i18n::tr;
use crate::listing::Mask;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{sinks::Lossy, BinaryDetection, SearcherBuilder};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct Query {
    pub root: String,
    pub name: String,
    pub text: String,
    pub case: bool,
    pub regex: bool,
    pub word: bool,
    pub hidden: bool,
    pub gitignore: bool,
}

pub struct Hit {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: i64,
    pub line: Option<(u64, String)>,
}

#[derive(Default)]
pub struct Search {
    pub hits: Mutex<Vec<Hit>>,
    pub scanned: AtomicU64,
    pub cancel: AtomicBool,
    pub done: AtomicBool,
}

pub const MAX_HITS: usize = 200_000;

impl Search {
    pub fn start(q: &Query, wake: impl Fn() + Send + Sync + 'static) -> Result<Arc<Search>, String> {
        let root = crate::util::expand_tilde(q.root.trim());
        if !root.is_dir() {
            return Err(tr!("starting folder not found").into());
        }
        let mask = Arc::new(Mask::new(&q.name));
        let matcher = if q.text.is_empty() {
            None
        } else {
            let m = RegexMatcherBuilder::new()
                .fixed_strings(!q.regex)
                .case_insensitive(!q.case)
                .word(q.word)
                .line_terminator(Some(b'\n'))
                .build(&q.text)
                .map_err(|_| tr!("invalid regular expression").to_string())?;
            Some(m)
        };
        let n = crate::util::cores();
        let base = root.clone();
        let walk = ignore::WalkBuilder::new(&root)
            .standard_filters(false)
            .hidden(!q.hidden)
            .git_ignore(q.gitignore)
            .git_exclude(q.gitignore)
            .require_git(false)
            .parents(q.gitignore)
            .threads(n)
            .filter_entry(move |e| {
                let p = e.path();
                p == base || !["/proc", "/sys", "/dev", "/run"].iter().any(|x| p == std::path::Path::new(x))
            })
            .build_parallel();
        let s = Arc::new(Search::default());
        let out = s.clone();
        std::thread::spawn(move || {
            // Les fils du parcours en héritent : l'affichage passe avant eux.
            crate::index::low_priority(5, false);
            walk.run(|| {
                let (s, mask, matcher, wake) = (s.clone(), mask.clone(), matcher.clone(), &wake);
                let mut searcher = SearcherBuilder::new().binary_detection(BinaryDetection::quit(0)).line_number(true).build();
                Box::new(move |e| {
                    if s.cancel.load(Relaxed) {
                        return ignore::WalkState::Quit;
                    }
                    let Ok(e) = e else { return ignore::WalkState::Continue };
                    if e.depth() == 0 {
                        return ignore::WalkState::Continue;
                    }
                    s.scanned.fetch_add(1, Relaxed);
                    let is_dir = e.file_type().is_some_and(|t| t.is_dir());
                    if !mask.matches(&e.file_name().to_string_lossy()) {
                        return ignore::WalkState::Continue;
                    }
                    let mut line = None;
                    if let Some(m) = &matcher {
                        if !e.file_type().is_some_and(|t| t.is_file()) {
                            return ignore::WalkState::Continue;
                        }
                        let _ = searcher.search_path(
                            m,
                            e.path(),
                            Lossy(|n, l| {
                                line = Some((n, l.trim().chars().take(300).collect()));
                                Ok(false) // la première occurrence suffit
                            }),
                        );
                        if line.is_none() {
                            return ignore::WalkState::Continue;
                        }
                    }
                    let md = e.metadata().ok();
                    let mut h = s.hits.lock().unwrap();
                    if h.len() >= MAX_HITS {
                        return ignore::WalkState::Quit;
                    }
                    h.push(Hit {
                        is_dir,
                        size: md.as_ref().map_or(0, |m| m.len()),
                        mtime: md.as_ref().map_or(0, |m| m.mtime()),
                        path: e.into_path(),
                        line,
                    });
                    let first = h.len() < 40;
                    drop(h);
                    if first {
                        wake();
                    }
                    ignore::WalkState::Continue
                })
            });
            s.done.store(true, Relaxed);
            wake();
        });
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nom_et_contenu() {
        let d = std::env::temp_dir().join(format!("ac-find-{}", std::process::id()));
        std::fs::create_dir_all(d.join("s/.cache")).unwrap();
        std::fs::write(d.join("s/a.rs"), "rien\nfn Été() {}\n").unwrap();
        std::fs::write(d.join("s/b.txt"), "fn été").unwrap();
        std::fs::write(d.join("s/.cache/c.rs"), "fn été").unwrap();
        let run = |f: &dyn Fn(&mut Query)| {
            let mut q = Query { root: d.display().to_string(), ..Default::default() };
            f(&mut q);
            let s = Search::start(&q, || ()).unwrap();
            while !s.done.load(Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let mut v: Vec<_> = s.hits.lock().unwrap().iter().map(|h| (h.path.file_name().unwrap().to_string_lossy().into_owned(), h.line.as_ref().map_or(0, |l| l.0))).collect();
            v.sort();
            v
        };
        assert_eq!(run(&|q| (q.name, q.text) = ("*.rs".into(), "fn été".into())), [("a.rs".into(), 2)]);
        assert_eq!(run(&|q| (q.name, q.hidden) = ("*.rs".into(), true)).len(), 2);
        assert_eq!(run(&|q| (q.text, q.case) = ("fn été".into(), true)), [("b.txt".into(), 1)]);
        assert_eq!(run(&|q| (q.text, q.regex) = (r"^fn \w+\(".into(), true)), [("a.rs".into(), 2)]);
        std::fs::remove_dir_all(d).unwrap();
    }
}
