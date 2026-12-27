//! Demande du mot de passe administrateur, puis reprise du geste refusé.

use i18n::{tr, trn};
use crate::admin::{self, Step};
use crate::app::{App, Msg, Nav, NavKind, Then};
use crate::dialogs::{modal, password, wipe, Dialog};
use crate::flair;
use crate::icons::Icon;
use crate::theme::Theme;
use crate::util::tilde;
use egui::{vec2, Align, Context, Key, Layout, RichText};
use std::io::ErrorKind::PermissionDenied;
use std::path::{Path, PathBuf};

/// Le geste à reprendre une fois les droits obtenus.
pub enum Want {
    Nav(usize, Nav),
    Step { step: Step, say: String, focus: Option<String> },
    Fetch(PathBuf, Then),
}

impl Want {
    fn about(&self) -> (&'static str, &Path) {
        match self {
            Want::Nav(_, n) => (tr!("This folder is reserved for the administrator"), &n.dir),
            Want::Fetch(p, _) => (tr!("This file is reserved for the administrator"), p),
            Want::Step { step, .. } => match step {
                Step::Create { dir, .. } | Step::Link { dir, .. } => (tr!("Creating an item here requires them"), dir),
                Step::Rename(v) => (tr!("Renaming here requires them"), v.first().map_or(Path::new("/"), |x| &x.0)),
                Step::Chmod(p, _) => (tr!("Changing this item's permissions requires them"), p),
                Step::Put { to, .. } => (tr!("Editing this file requires them"), to),
                Step::Fetch { from, .. } => (tr!("This file is reserved for the administrator"), from),
                Step::Erase(v) => (tr!("Deleting this requires them"), v.first().map_or(Path::new("/"), |p| p)),
            },
        }
    }
}

pub struct Ask {
    want: Option<Want>,
    refused: Option<String>,
    secret: String,
}

impl Drop for Ask {
    fn drop(&mut self) {
        wipe(&mut self.secret);
    }
}

/// Geste terminé, avec ou sans droits.
pub enum Did {
    Step { step: Step, say: String, focus: Option<String>, dir: PathBuf, slot: usize, res: std::io::Result<()> },
    Fetch { from: PathBuf, tmp: PathBuf, file: PathBuf, then: Then, res: std::io::Result<()> },
}

const FIELD: &str = "mot de passe administrateur";

impl App {
    /// Fait `want` en administrateur ; demande le mot de passe s'il le faut.
    pub fn admin(&mut self, want: Want) {
        if admin::live().is_some() {
            return self.admin_do(want);
        }
        self.admin_ask(want, None);
    }

    fn admin_ask(&mut self, want: Want, refused: Option<String>) {
        if self.dialog.is_some() {
            return self.warn(tr!("{}: permission denied", tilde(want.about().1)));
        }
        self.dialog = Some(Dialog::Admin(Box::new(Ask { want: Some(want), refused, secret: String::new() })));
        self.ctx.request_repaint();
    }

    pub fn admin_answer(&mut self, want: Want, r: Result<(), String>) {
        self.toast = None;
        match r {
            Ok(()) => self.admin_do(want),
            Err(e) => self.admin_ask(want, Some(e)),
        }
    }

    fn admin_do(&mut self, want: Want) {
        match want {
            Want::Nav(slot, nav) => self.load(slot, nav),
            Want::Fetch(p, then) => self.fetch_by(p, then, true),
            Want::Step { step, say, focus } => {
                let (slot, dir) = (self.focus, self.tab().dir.clone());
                let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    let res = run(&step);
                    let _ = tx.send(Msg::Did(Did::Step { step, say, focus, dir, slot, res }));
                    ctx.request_repaint();
                });
            }
        }
    }

    pub fn admin_did(&mut self, d: Did) {
        match d {
            Did::Step { step, say, focus, dir, slot, res } => {
                match res {
                    Ok(()) if !say.is_empty() => self.say(say),
                    Ok(()) => {}
                    Err(e) => return self.warn(tr!("{}: {}", tilde(Want::Step { step, say, focus }.about().1), crate::ops::explain(&e))),
                }
                if let Step::Rename(v) = step {
                    self.did_rename(v);
                }
                if focus.is_some() && self.panels[slot].tab().dir == dir {
                    self.load(slot, Nav { dir, want: focus, kind: NavKind::Reload });
                    self.panels[slot].tab_mut().reveal = true;
                } else {
                    self.reload_both();
                }
            }
            Did::Fetch { from, tmp, res: Err(e), .. } => {
                let _ = std::fs::remove_dir_all(tmp);
                self.warn(tr!("{}: {}", tilde(&from), crate::ops::explain(&e)));
            }
            Did::Fetch { tmp, file, then: Then::View, .. } => {
                let mut v = crate::viewer::Viewer::open(&file, "", &self.ctx);
                v.temp = Some(tmp);
                self.reel.halt();
                self.viewer = Some(v);
            }
            Did::Fetch { from, tmp, file, then, .. } => {
                self.tracked.push(crate::opened::track(&crate::opened::dir(), from, None, file.clone(), tmp));
                self.launch_as(then, file);
            }
        }
    }

    /// Ouvre une copie à soi d'un fichier protégé ; modifiée, elle pourra
    /// remplacer l'original.
    pub fn fetch(&mut self, p: PathBuf, then: Then) {
        if admin::hidden(&p) { self.admin(Want::Fetch(p, then)) } else { self.fetch_by(p, then, false) }
    }

    fn fetch_by(&mut self, from: PathBuf, then: Then, root: bool) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(crate::config::cache_dir);
        let tmp = base.join(format!("archcommander-{}-a{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let file = tmp.join(from.file_name().unwrap_or_default());
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
            let make = || std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file).map(drop);
            let s = Step::Fetch { from: from.clone(), to: file.clone() };
            let res = std::fs::DirBuilder::new().mode(0o700).create(&tmp).and_then(|_| make()).and_then(|_| if root { run(&s) } else { s.run() });
            let _ = tx.send(Msg::Did(Did::Fetch { from, tmp, file, then, res }));
            ctx.request_repaint();
        });
    }

    /// Renomme, ou demande d'abord les droits (`None`) et le fera ensuite.
    #[allow(clippy::type_complexity)]
    pub fn rename_plan(&mut self, plan: Vec<(PathBuf, PathBuf)>) -> Option<(Vec<(PathBuf, PathBuf)>, Option<String>)> {
        if plan.iter().any(|(a, b)| [a, b].iter().any(|p| p.parent().is_some_and(admin::locked))) {
            let say = trn!(plan.len(), "{} renamed", "{} renamed", plan.len());
            self.admin(Want::Step { step: Step::Rename(plan), say, focus: None });
            return None;
        }
        Some(crate::rename::apply(plan))
    }

    /// Essaie sans droits, puis avec.
    pub fn attempt(&mut self, step: Step, say: String) {
        match step.run() {
            Ok(()) => {
                self.say(say);
                self.reload_both();
            }
            Err(e) if e.kind() == PermissionDenied => self.admin(Want::Step { step, say, focus: None }),
            Err(e) => self.warn(crate::ops::explain(&e)),
        }
    }

    pub fn admin_ui(&mut self, ctx: &Context, th: &Theme, a: &mut Ask) -> bool {
        let (mut ok, mut no) = (false, false);
        let close = modal(ctx, th, 500.0, "#administrateur", |ui| {
            let Some(w) = &a.want else { return };
            let (why, p) = w.about();
            flair::hero(ui, th, Icon::Lock, th.yellow, tr!("Administrator rights required"), why);
            ui.add(egui::Label::new(RichText::new(tilde(p)).color(th.text)).truncate());
            ui.add_space(4.0);
            password(ui, th, FIELD, &mut a.secret, a.refused.as_deref(), "");
            ui.add_space(8.0);
            let ready = !a.secret.is_empty();
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                ok = flair::primary(ui, th, tr!("Continue"), th.accent, ready).clicked() || (ready && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, repeat: false, .. }))));
                no = flair::quiet(ui, th, tr!("Cancel")).clicked();
            });
        });
        if !(ok || no || close) {
            return true;
        }
        ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(egui::Id::unique(FIELD)));
        if ok && let Some(w) = a.want.take() {
            let mut s = std::mem::take(&mut a.secret);
            self.say(tr!("Checking the password…"));
            let (tx, ctx) = (self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let r = admin::open(&s).map(drop).map_err(|e| e.to_string());
                wipe(&mut s);
                let _ = tx.send(Msg::Admin(w, r));
                ctx.request_repaint();
            });
        } else if let Some(Want::Nav(slot, _)) = &a.want {
            // Un dossier qu'on ne peut plus relire ne reste pas affiché.
            if self.panels[*slot].tab().admin {
                self.go(*slot, crate::util::home(), None);
            }
        }
        false
    }
}

fn run(s: &Step) -> std::io::Result<()> {
    admin::live().ok_or_else(|| std::io::Error::other(tr!("administrator rights have expired, try again")))?.run(s)
}
