//! ArchCommander : gestionnaire de fichiers à deux panneaux.

use i18n::{tr, tr_noop};
mod admin;
mod admin_ui;
mod app;
mod art;
mod archive;
mod card;
mod carets;
mod cmd;
mod code;
mod config;
mod desktop;
mod dialogs;
mod diff;
mod doc;
mod emoji;
mod find;
mod flair;
mod fuzzy;
mod grid;
mod group;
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
mod pick;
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
mod toolbar;
mod util;
mod viewer;
mod wheel;
mod xml;

const USAGE: &str = tr_noop!("archcommander [LEFT_FOLDER] [RIGHT_FOLDER]\n  --lang en|fr|es  interface language for this run\n  --bench PATH     measure how fast sizes are computed\n  --frames         report frames over 8.3 ms (120 Hz) and focus losses\n  --waste          count frames redrawn identically, and who asked for them\n  --delays         note in a file where a keystroke loses time (durations only)\n  --probe          measure startup time, then quit");

fn main() -> eframe::Result {
    let started = std::time::Instant::now();
    // La langue d'abord : tout le reste peut avoir quelque chose à dire.
    i18n::init(config::lang_dir(), &config::Config::load().0.langue);
    let (mut probe, mut watch, mut waste) = (false, false, false);
    let mut paths = vec![];
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--lang") => i18n::set_lang(&args.next().unwrap_or_default().to_string_lossy()),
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
            Some("--frames" | "--images") => watch = true,
            Some("--waste" | "--inutiles") => waste = true,
            Some("--delays" | "--retards") => {
                let f = config::state_file().with_file_name("retards.txt");
                let _ = f.parent().map(std::fs::create_dir_all);
                match std::fs::File::create(&f) {
                    Ok(o) => {
                        eprintln!("{}", tr!("Delays recorded in {}", f.display()));
                        eframe::delays::start(o);
                    }
                    Err(e) => eprintln!("{}", tr!("{}: {e}", f.display())),
                }
            }
            Some("--probe") => probe = true,
            Some("-h" | "--help") => {
                println!("{}", i18n::tr(USAGE));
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
    let done = eframe::run_native("archcommander", opts, Box::new(move |cc| {
        let mut a = app::App::new(cc, prep, paths, started, probe);
        a.watch = watch;
        a.waste = waste.then(Default::default);
        Ok(Box::new(a))
    }));
    if let Err(eframe::Error::NoGlutinConfigs(_, why)) = &done {
        eprintln!("{}", tr!("ArchCommander draws its window with OpenGL, which could not be started here: {why}.\nThe OpenGL libraries are probably missing from this computer. To install them:\n  Debian, Ubuntu   sudo apt install libegl1 libgl1 libgl1-mesa-dri\n  Fedora           sudo dnf install mesa-libEGL mesa-libGL mesa-dri-drivers\n  Arch             sudo pacman -S mesa\nNo graphics card is needed."));
        std::process::exit(1);
    }
    done
}
