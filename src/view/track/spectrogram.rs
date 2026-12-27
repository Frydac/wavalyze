//! The spectrogram lane: asks the worker for the image of the visible range and draws the last
//! one, shifted and stretched to the current range while a new one is computed. Beside it in the
//! sidebar: the Hz ruler and the color bar (dB).

use crate::{
    audio::spectrogram::{FrequencyScale, Request, Settings, magma},
    model::{
        Model,
        hover_info::HoverInfoE,
        time_camera::time_to_sample_ix,
        track::{Track, TrackId, spectrogram::Key},
    },
};
use anyhow::Result;
use egui::{Color32, FontId, Pos2, Rect, Stroke};

/// Draw the spectrogram of `track_id` in `rect`.
pub(super) fn ui_spectrogram(
    ui: &egui::Ui,
    model: &mut Model,
    track_id: TrackId,
    rect: Rect,
) -> Result<()> {
    let audible = model.is_track_audible(track_id);
    let pixels_per_point = ui.ctx().pixels_per_point();
    let track = model
        .tracks
        .get_track(track_id)
        .ok_or_else(|| anyhow::anyhow!("Track {:?} not found", track_id))?;
    let (ix_start, ix_end) = visible_ix_range(model, track)
        .ok_or_else(|| anyhow::anyhow!("Ruler screen rect width is zero"))?;
    let visible = ix_end > ix_start && rect.width() >= 1.0 && rect.height() >= 1.0;
    if !visible {
        return Ok(());
    }
    // In physical pixels, so the image is sharp on high-DPI screens.
    let size = |points: f32| ((points * pixels_per_point).round() as usize).max(1);
    let key = Key {
        buffer_id: track.buffer_id(),
        request: Request {
            ix_start,
            ix_end,
            width: size(rect.width()),
            height: size(rect.height()),
            sample_rate: track.sample_rate,
            settings: model.user_config.spectrogram,
        },
    };
    model.want_spectrogram(track_id, key);

    let Some(lane) = model.tracks.get_track(track_id).map(|t| &t.spectrogram) else {
        return Ok(());
    };
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if let Some(shown) = lane.shown() {
        // The image's sample range on the current time axis.
        let shown_range = shown.key.request;
        let to_x =
            |ix: f64| rect.left() + ((ix - ix_start) / (ix_end - ix_start)) as f32 * rect.width();
        let dest = Rect::from_x_y_ranges(
            to_x(shown_range.ix_start)..=to_x(shown_range.ix_end),
            rect.y_range(),
        );
        // Dimmed like the waveform when the track is not heard.
        let tint = if audible {
            Color32::WHITE
        } else {
            Color32::from_gray(120)
        };
        painter.image(
            shown.texture.id(),
            dest,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            tint,
        );
    }
    if lane.is_computing() && lane.shown().is_none_or(|shown| shown.key != key) {
        painter.text(
            rect.left_top() + egui::vec2(4.0, 2.0),
            egui::Align2::LEFT_TOP,
            "computing…",
            FontId::proportional(11.0),
            ui.visuals().weak_text_color(),
        );
    }
    Ok(())
}

/// The local sample index range (end exclusive) the lanes of `track` show across their width.
fn visible_ix_range(model: &Model, track: &Track) -> Option<(f64, f64)> {
    let screen_width = model.tracks.ruler.screen_rect().width() as f64;
    if screen_width <= 0.0 {
        return None;
    }
    let time_range = model.tracks.time_camera.time_range(screen_width);
    let offset = track.sample_ix_offset();
    Some((
        time_to_sample_ix(time_range.start, track.sample_rate) + offset,
        time_to_sample_ix(time_range.end, track.sample_rate) + offset,
    ))
}

/// Under the pointer in a spectrogram lane: the frequency there and the level of the shown
/// image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Hovered {
    /// Pointer y on screen.
    pub y: f32,
    pub hz: f64,
    /// `None` while no image covers the pointer.
    pub db: Option<f32>,
}

/// What the pointer is over in the spectrogram lane of `track_id`, drawn in `canvas`.
pub(super) fn hovered(model: &Model, track_id: TrackId, canvas: Rect) -> Option<Hovered> {
    let HoverInfoE::IsHovered(hover) = &model.tracks.hover_info else {
        return None;
    };
    let pos: Pos2 = (&hover.screen_pos).into();
    let over = hover.track_id == Some(track_id) && canvas.contains(pos) && canvas.height() > 0.0;
    if !over {
        return None;
    }
    let track = model.tracks.get_track(track_id)?;
    let (ix_start, ix_end) = visible_ix_range(model, track)?;
    let x = ((pos.x - canvas.left()) / canvas.width()) as f64;
    let ix = ix_start + x * (ix_end - ix_start);
    let y = ((pos.y - canvas.top()) / canvas.height()) as f64;
    let scale = model.user_config.spectrogram.frequency_scale;
    Some(Hovered {
        y: pos.y,
        hz: scale.hz_at(y, track.sample_rate as f64 / 2.0),
        db: track
            .spectrogram
            .shown()
            .and_then(|shown| shown.db_at(ix, y)),
    })
}

/// The Hz ruler beside the spectrogram lane, ticks on the right edge like the value rulers.
/// With the pointer in the lane: a label with the frequency and level there.
pub(super) fn ui_frequency_ruler(
    ui: &egui::Ui,
    rect: Rect,
    sample_rate: u32,
    settings: &Settings,
    hovered: Option<Hovered>,
    accent: Color32,
) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect(
        rect,
        0.0,
        Color32::TRANSPARENT,
        ui.visuals().widgets.noninteractive.bg_stroke,
        egui::epaint::StrokeKind::Inside,
    );
    let nyquist = sample_rate as f64 / 2.0;
    let scale = settings.frequency_scale;
    let color = ui.visuals().text_color();
    let font = FontId::proportional(12.0);
    let y_of = |hz: f64| rect.top() + scale.y_of(hz, nyquist) as f32 * rect.height();

    // The hover label first: tick labels under it are left out.
    let hover_label = hovered.map(|hovered| {
        let level = hovered
            .db
            .map(|db| format!("\n{db:.1} dB"))
            .unwrap_or_default();
        let text = format!("{}{level}", hz_readout(hovered.hz));
        crate::view::value_ruler2::draw_hover_label(ui, rect, hovered.y, text, accent).expand(2.0)
    });
    let mut last_label_y = f32::INFINITY;
    for tick in frequency_ticks(scale, nyquist, rect.height()) {
        let y = y_of(tick.hz);
        let len = if tick.labelled { 10.0 } else { 6.0 };
        painter.line_segment(
            [Pos2::new(rect.right() - len, y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0, color),
        );
        // Labels from the bottom up; skip one that would touch the previous.
        if tick.labelled && last_label_y - y >= 14.0 {
            let galley = painter.layout_no_wrap(hz_label(tick.hz), font.clone(), color);
            let half = galley.size().y / 2.0;
            let top = (y - half).clamp(rect.top() + 1.0, rect.bottom() - 2.0 * half - 1.0);
            let pos = Pos2::new(rect.left() + 4.0, top);
            let under_hover = hover_label
                .is_some_and(|label| label.intersects(Rect::from_min_size(pos, galley.size())));
            if !under_hover {
                painter.galley(pos, galley, color);
                last_label_y = y;
            }
        }
    }
    ui.interact(rect, ui.id().with("frequency_ruler"), egui::Sense::hover())
        .on_hover_text(format!(
            "Frequency (Hz), {} scale, up to {} (half the sample rate)",
            scale.label().to_lowercase(),
            hz_label(nyquist)
        ));
}

/// The color bar beside the spectrogram lane: the colors from the dB ceiling (top) to the floor,
/// with a mark at `hovered_db`, the level under the pointer in the lane.
pub(super) fn ui_color_bar(
    ui: &egui::Ui,
    rect: Rect,
    settings: &Settings,
    hovered_db: Option<f32>,
) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let rows = rect.height().ceil().max(1.0) as usize;
    for row in 0..rows {
        let top = rect.top() + row as f32;
        let t = 1.0 - (row as f32 + 0.5) / rect.height();
        painter.rect_filled(
            Rect::from_x_y_ranges(rect.x_range(), top..=(top + 1.0).min(rect.bottom())),
            0.0,
            magma::color(t),
        );
    }
    if let Some(db) = hovered_db {
        let y = rect.bottom() - settings.db_fraction(db) * rect.height();
        let y = y.clamp(rect.top() + 1.0, rect.bottom() - 1.0);
        let line = [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)];
        painter.line_segment(line, Stroke::new(3.0, Color32::BLACK));
        painter.line_segment(line, Stroke::new(1.0, Color32::WHITE));
    }
    let response = ui.interact(rect, ui.id().with("color_bar"), egui::Sense::hover());
    let here = response.hover_pos().map(|pos| {
        let t = 1.0 - (pos.y - rect.top()) / rect.height();
        let db = settings.db_floor + t * (settings.db_ceiling - settings.db_floor);
        format!("\nHere: {db:.0} dBFS")
    });
    response.on_hover_text(format!(
        "Level colors: {:.0} dBFS (top) to {:.0} dBFS (bottom){}",
        settings.db_ceiling,
        settings.db_floor,
        here.unwrap_or_default()
    ));
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct FrequencyTick {
    hz: f64,
    labelled: bool,
}

/// Ticks from the bottom up. Log: 1, 2, 5 per decade labelled, the other digits as short ticks
/// when a decade is tall enough. Linear: a 1-2-5 step about every 30 points.
fn frequency_ticks(scale: FrequencyScale, nyquist: f64, height: f32) -> Vec<FrequencyTick> {
    let height = height as f64;
    let valid = nyquist > 0.0 && height > 0.0;
    if !valid {
        return Vec::new();
    }
    let low = scale.min_hz(nyquist);
    let mut ticks = Vec::new();
    match scale {
        FrequencyScale::Log => {
            let decade_height = height * (10f64.ln() / (nyquist / low).ln());
            let minor = decade_height >= 80.0;
            let mut decade = 10f64.powf(low.log10().floor());
            while decade <= nyquist {
                for digit in 1..10 {
                    let hz = digit as f64 * decade;
                    let labelled = matches!(digit, 1 | 2 | 5);
                    if hz >= low && hz <= nyquist && (labelled || minor) {
                        ticks.push(FrequencyTick { hz, labelled });
                    }
                }
                decade *= 10.0;
            }
        }
        FrequencyScale::Linear => {
            let step = nice_step(nyquist * 30.0 / height);
            let mut i = 0.0;
            while i * step <= nyquist {
                ticks.push(FrequencyTick {
                    hz: i * step,
                    labelled: true,
                });
                i += 1.0;
            }
        }
    }
    ticks
}

/// The smallest of 1, 2, 5 times a power of ten that is at least `min`.
fn nice_step(min: f64) -> f64 {
    let decade = 10f64.powf(min.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|m| m * decade)
        .find(|&step| step >= min)
        .unwrap_or(10.0 * decade)
}

/// "500", "1k", "2.5k", "22.05k".
fn hz_label(hz: f64) -> String {
    if hz < 1000.0 {
        format!("{}", hz.round())
    } else {
        let khz = format!("{:.2}", hz / 1000.0);
        format!("{}k", khz.trim_end_matches('0').trim_end_matches('.'))
    }
}

/// The hovered frequency: "43.1 Hz", "997 Hz", "1.25 kHz", "12.3 kHz".
fn hz_readout(hz: f64) -> String {
    if hz < 100.0 {
        format!("{hz:.1} Hz")
    } else if hz < 1000.0 {
        format!("{hz:.0} Hz")
    } else if hz < 10_000.0 {
        format!("{:.2} kHz", hz / 1000.0)
    } else {
        format!("{:.1} kHz", hz / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hz_readout_keeps_three_digits() {
        assert_eq!(hz_readout(43.07), "43.1 Hz");
        assert_eq!(hz_readout(997.2), "997 Hz");
        assert_eq!(hz_readout(1250.0), "1.25 kHz");
        assert_eq!(hz_readout(12_345.0), "12.3 kHz");
    }

    #[test]
    fn hz_labels_are_short() {
        assert_eq!(hz_label(20.0), "20");
        assert_eq!(hz_label(500.0), "500");
        assert_eq!(hz_label(1000.0), "1k");
        assert_eq!(hz_label(2500.0), "2.5k");
        assert_eq!(hz_label(22050.0), "22.05k");
    }

    #[test]
    fn log_ticks_label_1_2_5_per_decade_within_the_range() {
        let ticks = frequency_ticks(FrequencyScale::Log, 24_000.0, 100.0);
        let labelled: Vec<f64> = ticks.iter().filter(|t| t.labelled).map(|t| t.hz).collect();
        assert_eq!(
            labelled,
            [20.0, 50.0, 100.0, 200.0, 500.0, 1e3, 2e3, 5e3, 1e4, 2e4]
        );
        // 100 points for three decades: no minor ticks; 400 points: minor ticks too.
        assert!(ticks.iter().all(|t| t.labelled));
        let tall = frequency_ticks(FrequencyScale::Log, 24_000.0, 400.0);
        assert!(tall.iter().any(|t| t.hz == 3000.0 && !t.labelled));
    }

    #[test]
    fn linear_ticks_take_a_round_step() {
        let ticks = frequency_ticks(FrequencyScale::Linear, 24_000.0, 300.0);
        // 24 kHz over 300 points, a tick every 30 points or more: 2.4 kHz, rounded up to 5 kHz.
        let hz: Vec<f64> = ticks.iter().map(|t| t.hz).collect();
        assert_eq!(hz, [0.0, 5e3, 10e3, 15e3, 20e3]);
        assert_eq!(nice_step(2400.0), 5000.0);
        assert_eq!(nice_step(100.0), 100.0);
        assert_eq!(nice_step(101.0), 200.0);
    }
}
