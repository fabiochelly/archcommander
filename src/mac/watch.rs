//! Surveille les deux dossiers affichés et les réglages (FSEvents).

use crate::app::Msg;
use notify::{RecursiveMode, Watcher as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Dossier surveillé, son vrai chemin (`/tmp` est un lien), et ses panneaux.
type Seen = Arc<Mutex<Vec<(PathBuf, PathBuf, [bool; 2])>>>;

pub struct Watcher {
    w: notify::RecommendedWatcher,
    map: Seen,
}

fn real(d: &Path) -> PathBuf {
    d.canonicalize().unwrap_or_else(|_| d.into())
}

impl Watcher {
    pub fn start(tx: Sender<Msg>, ctx: egui::Context) -> Option<Watcher> {
        let (out, events) = std::sync::mpsc::channel();
        let mut w = notify::recommended_watcher(move |e| drop(out.send(e))).ok()?;
        let conf = crate::config::settings_file();
        let dir = conf.parent().unwrap_or(Path::new("/"));
        let _ = std::fs::create_dir_all(dir);
        let _ = w.watch(dir, RecursiveMode::NonRecursive);
        let conf = real(dir).join(conf.file_name()?);
        let map: Seen = Default::default();
        let m = map.clone();
        std::thread::Builder::new().name("surveillance".into()).spawn(move || {
            while let Ok(first) = events.recv() {
                // Regrouper les rafales.
                std::thread::sleep(Duration::from_millis(60));
                let (mut hit, mut set) = ([false; 2], false);
                for p in std::iter::once(first).chain(events.try_iter()).flatten().filter(|e| !e.kind.is_access()).flat_map(|e| e.paths) {
                    set |= p == conf;
                    for x in m.lock().unwrap().iter().filter(|x| p == x.1 || p.parent() == Some(&x.1)) {
                        hit = [hit[0] | x.2[0], hit[1] | x.2[1]];
                    }
                }
                if set {
                    let _ = tx.send(Msg::Settings);
                }
                if hit != [false; 2] {
                    let _ = tx.send(Msg::Changed(hit));
                }
                if set || hit != [false; 2] {
                    ctx.request_repaint();
                }
            }
        }).ok()?;
        Some(Watcher { w, map })
    }

    pub fn set(&mut self, dirs: &[PathBuf; 2]) {
        let conf = crate::config::settings_file();
        let mut m = self.map.lock().unwrap();
        m.retain(|x| {
            let keep = dirs.contains(&x.0);
            if !keep && conf.parent() != Some(&x.0) {
                let _ = self.w.unwatch(&x.0);
            }
            keep
        });
        for d in dirs {
            let on = [&dirs[0] == d, &dirs[1] == d];
            if let Some(x) = m.iter_mut().find(|x| x.0 == *d) {
                x.2 = on;
            } else if d.is_dir() && (conf.parent() == Some(d) || self.w.watch(d, RecursiveMode::NonRecursive).is_ok()) {
                m.push((d.clone(), real(d), on));
            }
        }
    }
}
