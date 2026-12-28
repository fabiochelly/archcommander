//! La fenêtre « Mémoire » n'existe pas sous macOS : `Cmd::here` la retire des
//! menus. Reste d'elle le petit bouton dont d'autres se servent.

use crate::app::App;
use crate::theme::{mix, Theme};
use egui::{Align2, Color32, Context, FontId, Rect, Sense, Stroke, StrokeKind, Ui};

pub struct Ram;

impl Ram {
    pub fn open(_: &Context) -> Ram {
        Ram
    }
}

impl App {
    pub fn ram_ui(&mut self, _: &Context, _: &Theme, _: &mut Ram) -> bool {
        false
    }
}

/// Bouton discret au bout d'une ligne.
pub fn pill(ui: &Ui, r: Rect, id: egui::Id, th: &Theme, text: &str, c: Color32) -> bool {
    let re = ui.interact(r, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let k = ui.ctx().animate_bool_with_time(id.with("survol"), re.hovered(), crate::flair::FAST);
    ui.painter().rect(r, r.height() / 2.0, mix(mix(th.bg, th.text, 0.08), c, 0.1 + 0.3 * k), Stroke::new(1.0, mix(mix(th.bg, th.text, 0.16), c, 0.35 + 0.65 * k)), StrokeKind::Inside);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), mix(th.text, th.bright, k));
    re.clicked()
}
