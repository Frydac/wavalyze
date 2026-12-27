//! One lane of a track (waveform or spectrogram): its background, the interactions along the
//! time axis (play cursor, selection, pan, zoom), and the overlays drawn over every lane (block
//! grid, hover line, selection, loop region, play cursor and playhead). Along y, pan and zoom
//! move the values in the waveform lane and the frequencies in the spectrogram lane.

use crate::{
    model::{
        Action, Model,
        config::ThemeColors,
        spectrogram::BandChange,
        track::{Lane, TrackId},
    },
    view::track::{hover, playhead, selection, spectrogram, waveform},
};
use anyhow::Result;

#[derive(Clone, Copy, Default)]
struct RectangleZoomState {
    origin: egui::Pos2,
    current: egui::Pos2,
    dragged: bool,
    cancelled: bool,
}

/// Draw one lane in `rect` and handle its input. `top`: the top lane of the track, which
/// carries the loop region's bar.
pub(super) fn ui_lane(
    ui: &mut egui::Ui,
    model: &mut Model,
    track_id: TrackId,
    lane: Lane,
    rect: egui::Rect,
    top: bool,
    theme_colors: &ThemeColors,
) -> Result<()> {
    let bg_color = ui.visuals().extreme_bg_color;
    let stroke = ui.visuals().window_stroke();
    ui.painter().rect(
        rect,
        0.0,
        bg_color,
        stroke,
        egui::epaint::StrokeKind::Inside,
    );
    let response = ui.interact(
        rect,
        ui.id().with(("lane_interaction", track_id, lane)),
        egui::Sense::click_and_drag(),
    );
    let (rectangle_zoom_owns_pointer, rectangle_zoom_rect) =
        handle_rectangle_zoom(ui, model, track_id, lane, rect, &response);
    if !rectangle_zoom_owns_pointer {
        handle_pan_drag(ui, model, track_id, lane, &response);
    }
    // The block grid goes under the waveform but over the (opaque) spectrogram image.
    match lane {
        Lane::Waveform => {
            super::block_grid::draw(ui, model, rect);
            waveform::ui_waveform(ui, model, track_id, rect, theme_colors)?;
        }
        Lane::Spectrogram => {
            spectrogram::ui_spectrogram(ui, model, track_id, rect)?;
            super::block_grid::draw(ui, model, rect);
        }
    }
    hover::ui_hover(ui, model, track_id, lane, rect, theme_colors);
    selection::ui_selection(
        ui,
        model,
        track_id,
        rect,
        &response,
        rectangle_zoom_owns_pointer,
        theme_colors,
    );
    if !rectangle_zoom_owns_pointer {
        playhead::handle_click(ui, model, &response);
    }
    playhead::draw(ui, model, rect, top);
    if let Some(zoom_rect) = rectangle_zoom_rect {
        ui.painter().rect(
            zoom_rect,
            0.0,
            theme_colors.waveform_selection_fill,
            egui::Stroke::new(1.0, theme_colors.accent),
            egui::epaint::StrokeKind::Inside,
        );
    }

    Ok(())
}

fn handle_rectangle_zoom(
    ui: &egui::Ui,
    model: &mut Model,
    track_id: TrackId,
    lane: Lane,
    canvas: egui::Rect,
    response: &egui::Response,
) -> (bool, Option<egui::Rect>) {
    let state_id = response.id.with("rectangle_zoom_state");
    let (
        modifiers,
        primary_pressed,
        primary_down,
        primary_released,
        secondary_pressed,
        pointer_pos,
    ) = ui.input(|i| {
        (
            i.modifiers,
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.pointer.secondary_pressed(),
            i.pointer.latest_pos(),
        )
    });
    let mut state = ui.data(|data| data.get_temp::<RectangleZoomState>(state_id));

    if state.is_none() && primary_pressed && modifiers.ctrl {
        state = ui
            .input(|i| i.pointer.press_origin())
            .filter(|origin| canvas.contains(*origin))
            .map(|origin| RectangleZoomState {
                origin,
                current: origin,
                dragged: false,
                cancelled: false,
            });
    }

    let Some(mut state) = state else {
        return (false, None);
    };

    if let Some(pointer_pos) = pointer_pos {
        state.current = canvas.clamp(pointer_pos);
    }
    state.dragged |= response.dragged_by(egui::PointerButton::Primary);
    state.cancelled |= secondary_pressed;

    if primary_released || !primary_down {
        ui.data_mut(|data| {
            data.remove_temp::<RectangleZoomState>(state_id);
        });
        if primary_released
            && state.dragged
            && !state.cancelled
            && let Some(actions) =
                rectangle_zoom_actions(track_id, lane, canvas, state.origin, state.current)
        {
            model.actions.extend(actions);
        }
        return (true, None);
    }

    ui.data_mut(|data| data.insert_temp(state_id, state));
    let zoom_rect = (state.dragged && !state.cancelled)
        .then(|| egui::Rect::from_two_pos(state.origin, state.current));
    (true, zoom_rect)
}

/// The zoom of a Ctrl+drag rectangle: along x, and along the lane's y (values or frequencies).
fn rectangle_zoom_actions(
    track_id: TrackId,
    lane: Lane,
    canvas: egui::Rect,
    origin: egui::Pos2,
    current: egui::Pos2,
) -> Option<Vec<Action>> {
    let zoom_rect = egui::Rect::from_two_pos(origin, current);
    let zoom_x = Action::ZoomX {
        nr_pixels: zoom_rect.width() - canvas.width(),
        center_x: zoom_rect.center().x,
    };
    let zoom_y = match lane {
        Lane::Waveform => Action::ZoomY {
            track_id,
            nr_pixels: zoom_rect.height() - canvas.height(),
            center_y: zoom_rect.center().y,
        },
        Lane::Spectrogram => {
            let fraction = |y: f32| ((y - canvas.top()) / canvas.height()) as f64;
            Action::ChangeFrequencyBand {
                track_id,
                change: BandChange::Part {
                    top: fraction(zoom_rect.top()),
                    bottom: fraction(zoom_rect.bottom()),
                },
            }
        }
    };
    zoom_rect.is_positive().then(|| vec![zoom_x, zoom_y])
}

fn handle_pan_drag(
    ui: &mut egui::Ui,
    model: &mut Model,
    track_id: TrackId,
    lane: Lane,
    response: &egui::Response,
) {
    if !response.dragged_by(egui::PointerButton::Secondary) {
        return;
    }
    let (delta, modifiers) = ui.input(|i| (i.pointer.delta(), i.modifiers));
    let pan_y = modifiers.ctrl || modifiers.shift;
    let pan_x = !modifiers.shift || modifiers.ctrl;
    if pan_x {
        model.actions.push(Action::PanX {
            nr_pixels: -delta.x,
        });
    }
    if pan_y {
        model.actions.push(match lane {
            Lane::Waveform => Action::PanY {
                track_id,
                nr_pixels: delta.y,
            },
            Lane::Spectrogram => Action::ChangeFrequencyBand {
                track_id,
                change: spectrogram::pan_change(delta.y, response.rect),
            },
        });
    }
}

#[cfg(test)]
mod tests {
    use super::rectangle_zoom_actions;
    use crate::model::{
        Action,
        spectrogram::BandChange,
        track::{Lane, TrackId},
    };

    #[test]
    fn rectangle_zoom_actions_normalize_reverse_drag_geometry() {
        let canvas = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 600.0));
        let track_id = TrackId::default();
        let actions = rectangle_zoom_actions(
            track_id,
            Lane::Waveform,
            canvas,
            egui::pos2(800.0, 400.0),
            egui::pos2(600.0, 200.0),
        )
        .unwrap();

        let [
            Action::ZoomX {
                nr_pixels: x_pixels,
                center_x,
            },
            Action::ZoomY {
                track_id: zoom_track_id,
                nr_pixels: y_pixels,
                center_y,
            },
        ] = actions.as_slice()
        else {
            panic!("unexpected rectangle zoom actions");
        };
        assert_eq!(*x_pixels, -800.0);
        assert_eq!(*center_x, 700.0);
        assert_eq!(*y_pixels, -400.0);
        assert_eq!(*center_y, 300.0);
        assert_eq!(*zoom_track_id, track_id);
    }

    #[test]
    fn rectangle_zoom_actions_reject_zero_size_rectangles() {
        let canvas = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 600.0));
        let track_id = TrackId::default();

        assert!(
            rectangle_zoom_actions(
                track_id,
                Lane::Waveform,
                canvas,
                egui::pos2(100.0, 100.0),
                egui::pos2(100.0, 200.0),
            )
            .is_none()
        );
        assert!(
            rectangle_zoom_actions(
                track_id,
                Lane::Spectrogram,
                canvas,
                egui::pos2(100.0, 100.0),
                egui::pos2(200.0, 100.0),
            )
            .is_none()
        );
    }

    #[test]
    fn rectangle_zoom_in_the_spectrogram_lane_takes_its_frequencies() {
        let canvas = egui::Rect::from_min_size(egui::pos2(0.0, 100.0), egui::vec2(1000.0, 600.0));
        let actions = rectangle_zoom_actions(
            TrackId::default(),
            Lane::Spectrogram,
            canvas,
            egui::pos2(100.0, 400.0),
            egui::pos2(300.0, 250.0),
        )
        .unwrap();
        assert!(matches!(
            actions.as_slice(),
            [
                Action::ZoomX { nr_pixels, center_x },
                Action::ChangeFrequencyBand {
                    change: BandChange::Part { top, bottom },
                    ..
                },
            ] if *nr_pixels == -800.0 && *center_x == 200.0 && *top == 0.25 && *bottom == 0.5
        ));
    }
}
