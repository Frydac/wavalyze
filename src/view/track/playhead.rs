//! The play cursor (where playback starts) and the playhead (where it is) on a waveform.

use crate::{
    model::{Action, Model, selection_info::SelectionInfoE},
    view::util::rpc,
};

// NOTE: fixed for now; could move to the theme colors with the transport (plan step 9).
pub(crate) const PLAY_CURSOR_COLOR: egui::Color32 = egui::Color32::from_rgb(230, 160, 40);
pub(crate) const PLAYHEAD_COLOR: egui::Color32 = egui::Color32::from_rgb(60, 200, 90);
pub(crate) const LOOP_COLOR: egui::Color32 = egui::Color32::from_rgb(70, 140, 235);
/// Height of the loop bar at the top of a waveform and the bottom of the overview.
pub(crate) const LOOP_BAR_HEIGHT: f32 = 3.0;

/// The loop color: full while loop is on, faint while off.
pub(crate) fn loop_color(looping: bool) -> egui::Color32 {
    if looping {
        LOOP_COLOR
    } else {
        LOOP_COLOR.gamma_multiply(0.35)
    }
}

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

/// The loop region, play cursor and playhead over one lane; `loop_bar`: also the loop region's
/// bar along its top (the track's top lane).
pub fn draw(ui: &egui::Ui, model: &Model, rect: egui::Rect, loop_bar: bool) {
    draw_loop(ui, model, rect, loop_bar);
    draw_line(
        ui,
        model,
        rect,
        model.transport.play_cursor,
        1.0,
        PLAY_CURSOR_COLOR,
    );
    if let Some(playhead) = model.playhead() {
        draw_line(ui, model, rect, playhead, 1.5, PLAYHEAD_COLOR);
    }
}

/// The loop region as a bar along the top of the lane (with `bar`), with lines at its edges.
fn draw_loop(ui: &egui::Ui, model: &Model, rect: egui::Rect, bar: bool) {
    let Some(region) = &model.transport.loop_region else {
        return;
    };
    let screen = *model.tracks.ruler.screen_rect();
    let camera = &model.tracks.time_camera;
    let left = camera.time_to_screen_x(region.start, screen);
    let right = camera.time_to_screen_x(region.end, screen);
    let color = loop_color(model.transport.looping);
    let bar_rect = egui::Rect::from_x_y_ranges(
        left.max(rect.left())..=right.min(rect.right()),
        rect.top()..=(rect.top() + LOOP_BAR_HEIGHT).min(rect.bottom()),
    );
    if bar && bar_rect.width() > 0.0 {
        ui.painter().rect_filled(bar_rect, 0.0, color);
    }
    for x in [left, right] {
        if rect.x_range().contains(x) {
            let top = rpc(ui, egui::pos2(x, rect.top()));
            let bottom = rpc(ui, egui::pos2(x, rect.bottom()));
            ui.painter()
                .line_segment([top, bottom], egui::Stroke::new(1.0, color));
        }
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
