//! Notifications du bureau : une tâche finie, ratée ou qui attend une réponse
//! pendant que la fenêtre n'est pas celle où l'on travaille.
//!
//! Un fil par tâche, et non l'affichage : sur un autre espace de travail, la
//! fenêtre n'est plus redessinée et ne saurait rien.

use i18n::tr;
use crate::ops::Job;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::Duration;

/// En dessous, on n'a pas eu le temps de partir faire autre chose.
const LONG: Duration = Duration::from_secs(5);

pub fn watch(j: Arc<Job>) {
    let _ = std::thread::Builder::new().name("avis".into()).spawn(move || {
        let mut told = false;
        loop {
            std::thread::sleep(Duration::from_millis(200));
            let away = !eframe::focused();
            if j.finished.load(Relaxed) {
                if let Some((t, b)) = away.then(|| ended(&j)).flatten() {
                    send(t, &b);
                }
                return;
            }
            let asks = j.question.lock().unwrap().is_some() || j.short.lock().unwrap().is_some() || j.root.lock().unwrap().is_some();
            if asks && away && !told {
                send(tr!("An answer is needed"), &j.title);
            }
            told = asks && (told || away);
        }
    });
}

fn ended(j: &Job) -> Option<(&'static str, String)> {
    let e = j.errors.lock().unwrap();
    match &e[..] {
        [one] => Some((tr!("Failed"), format!("{}\n{one}", j.title))),
        [_, ..] => Some((tr!("Failed"), tr!("{}\n{} errors", j.title, e.len()))),
        [] => (!j.cancel.load(Relaxed) && j.started.elapsed() >= LONG).then(|| (tr!("Done"), j.title.clone())),
    }
}

fn send(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    crate::mac::notify(title, body);
    #[cfg(not(target_os = "macos"))]
    {
    // Le corps accepte du balisage : un nom de fichier n'en est pas.
    let b = body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let _ = Command::new("notify-send").args(["--app-name=ArchCommander", "--icon=archcommander", "--", title, &b]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ce_qui_merite_un_avis() {
        let j = Job::blank(true);
        assert_eq!(ended(&j), None);
        j.errors.lock().unwrap().push("a : disque plein".into());
        assert_eq!(ended(&j).unwrap().0, "Échec");
        let mut j = Job::blank(true);
        j.started = std::time::Instant::now() - LONG;
        assert_eq!(ended(&j).unwrap().0, "Terminé");
        j.cancel.store(true, Relaxed);
        assert_eq!(ended(&j), None);
    }
}
