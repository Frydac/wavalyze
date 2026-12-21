//! The play cursor (where playback starts) and the playhead (where it is) on a waveform.

use crate::{
    model::{Action, Model, selection_info::SelectionInfoE},
    view::util::rpc,
};

// NOTE: fixed for now; could move to the theme colors with the transport (plan step 9).
pub(crate) const PLAY_CURSOR_COLOR: egui::Color32 = egui::Color32::from_rgb(230, 160, 40);
pub(crate) const PLAYHEAD_COLOR: egui::Color32 = egui::Color32::from_rgb(60, 200, 90);

/// A plain click (no drag, no Shift or Ctrl) sets the play cursor at the nearest sample and
/// clears the selection.
pub fn handle_click(ui: &egui::Ui, model: &mut Model, response: &egui::Response) {
    if !response.clicked()
        || response.double_clicked()
        || ui.input(|i| i.modifiers.shift || i.modifiers.command)
    {
        return;
    }
    let Some(pos) = response.interact_pointer_pos() else {
        return;
    };
    let (Some(sample_ix), Some(rate)) = (
        model.tracks.screen_x_to_sample_ix(pos.x),
        model.tracks.reference_sample_rate(),
    ) else {
        return;
    };
    let seconds = sample_ix.round() / f64::from(rate);
    model
        .actions
        .push(Action::SetSelection(SelectionInfoE::NotSelected));
    model.actions.push(Action::SetPlayCursor(seconds));
}

pub fn draw(ui: &egui::Ui, model: &Model, rect: egui::Rect) {
    draw_line(
        ui,
        model,
        rect,
        model.tracks.play_cursor,
        1.0,
        PLAY_CURSOR_COLOR,
    );
    if let Some(playhead) = model.playhead() {
        draw_line(ui, model, rect, playhead, 1.5, PLAYHEAD_COLOR);
    }
}

fn draw_line(
    ui: &egui::Ui,
    model: &Model,
    rect: egui::Rect,
    seconds: f64,
    width: f32,
    color: egui::Color32,
) {
    let screen = *model.tracks.ruler.screen_rect();
    let x = model.tracks.time_camera.time_to_screen_x(seconds, screen);
    if !rect.x_range().contains(x) {
        return;
    }
    let top = rpc(ui, egui::pos2(x, rect.top()));
    let bottom = rpc(ui, egui::pos2(x, rect.bottom()));
    ui.painter()
        .line_segment([top, bottom], egui::Stroke::new(width, color));
}
