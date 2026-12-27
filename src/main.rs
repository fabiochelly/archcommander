//! ArchCommander : gestionnaire de fichiers à deux panneaux.

mod admin;
mod admin_ui;
mod app;
mod archive;
mod card;
mod carets;
mod cmd;
mod code;
mod config;
mod dialogs;
mod diff;
mod emoji;
mod find;
mod flair;
mod fuzzy;
mod hover;
mod icons;
mod index;
mod keeper;
mod listing;
mod map;
mod meta;
mod net;
mod net_ui;
mod notice;
mod opened;
mod openers;
mod ops;
mod palette;
mod photo;
mod places;
mod panel;
mod prefs;
mod ram;
mod ram_ui;
mod rename;
mod rename_ui;
mod rings;
mod rotate;
mod sheet;
mod special;
mod ssh;
mod ssh_ui;
mod term;
mod theme;
mod util;
mod viewer;
mod wheel;

const USAGE: &str = "archcommander [DOSSIER_GAUCHE] [DOSSIER_DROIT]
  --bench CHEMIN   mesure la vitesse de calcul des tailles
  --images         signale les images de plus de 8,3 ms (120 Hz) et les pertes de focus
  --inutiles       compte les images redessinées à l'identique, et qui les a demandées
  --retards        note dans un fichier où une frappe perd du temps (durées seulement)
  --probe          mesure le temps de démarrage, puis quitte";

fn main() -> eframe::Result {
    let started = std::time::Instant::now();
    let (mut probe, mut watch, mut waste) = (false, false, false);
    let mut paths = vec![];
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--bench") => {
                index::bench(&args.next().unwrap_or(".".into()));
                return Ok(());
            }
            Some("--gardien") => {
                keeper::main();
                return Ok(());
            }
            Some("--admin") => {
                admin::main();
                return Ok(());
            }
            Some("--images") => watch = true,
            Some("--inutiles") => waste = true,
            Some("--retards") => {
                let f = config::state_file().with_file_name("retards.txt");
                let _ = f.parent().map(std::fs::create_dir_all);
                match std::fs::File::create(&f) {
                    Ok(o) => {
                        eprintln!("Retards notés dans {}", f.display());
                        eframe::delays::start(o);
                    }
                    Err(e) => eprintln!("{} : {e}", f.display()),
                }
            }
            Some("--probe") => probe = true,
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return Ok(());
            }
            Some("-V" | "--version") => {
                println!("archcommander {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            _ => paths.push(std::path::PathBuf::from(a)),
        }
    }
    // Les gros blocs sont rendus au système dès qu'ils sont libérés.
    // SAFETY : réglage de l'allocateur, avant tout autre thread.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 1 << 20);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 4 << 20);
    }
    let st = config::State::load();
    let size = st.size;
    // Pendant que la fenêtre s'ouvre : tout ce qui n'a pas besoin d'elle.
    let prep = app::Prep::start(st);
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_app_id("archcommander").with_title("ArchCommander").with_inner_size(size).with_min_inner_size([560.0, 320.0]).with_transparent(true).with_icon(egui::IconData::default()),
        ..Default::default()
    };
    eframe::run_native("archcommander", opts, Box::new(move |cc| {
        let mut a = app::App::new(cc, prep, paths, started, probe);
        a.watch = watch;
        a.waste = waste.then(Default::default);
        Ok(Box::new(a))
    }))
}
