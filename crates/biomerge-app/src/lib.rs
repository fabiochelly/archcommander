//! BioMerge, copied from ~/Work/biomerge and shown inside ArchCommander's window: comparisons of
//! files and folders, three-way merges. The host creates an [`App`] for each comparison, shows it
//! with [`App::root`], and drops it when [`App::leaving`] says so.
#![allow(dead_code)]

mod app;
mod cli;
mod folder_view;
mod formats;
mod fonts;
mod git;
mod icons;
mod instance;
mod merge_view;
mod palette;
mod panes;
mod rules_editor;
mod scroll;
mod sync;
mod text_view;
mod theme;
mod widgets;

pub use app::{App, Leave};
pub use instance::Request;
pub use theme::{HostColors, set_host_colors};
