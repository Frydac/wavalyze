//! The spectrogram lane: asks the worker for the image of the visible range and draws the last
//! one, shifted and stretched to the current range while a new one is computed. Beside it in the
//! sidebar: the Hz ruler and the color bar (dB).

use crate::{
    audio::spectrogram::{Band, FrequencyScale, Request, Settings, magma},
    model::{
        Action, Model,
        config::NavigationConfig,
        hover_info::HoverInfoE,
        spectrogram::BandChange,
        time_camera::time_to_sample_ix,
        track::{Track, TrackId, spectrogram::Key},
    },
    view::util::zoom_delta_to_scroll_delta,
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
    let settings = model.user_config.spectrogram;
    let band = band_of(model, track);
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
            settings,
            band,
        },
    };
    model.want_spectrogram(track_id, key);

    let Some(lane) = model.tracks.get_track(track_id).map(|t| &t.spectrogram) else {
        return Ok(());
    };
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if let Some(shown) = lane.shown() {
        // The image's sample range and band on the current axes.
        let shown_range = shown.key.request;
        let to_x =
            |ix: f64| rect.left() + ((ix - ix_start) / (ix_end - ix_start)) as f32 * rect.width();
        let scale = settings.frequency_scale;
        let to_y = |hz: f64| rect.top() + scale.y_of(hz, band) as f32 * rect.height();
        let dest = Rect::from_x_y_ranges(
            to_x(shown_range.ix_start)..=to_x(shown_range.ix_end),
            to_y(shown_range.band.high)..=to_y(shown_range.band.low),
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

/// The frequencies the spectrogram lane of `track` shows.
pub(super) fn band_of(model: &Model, track: &Track) -> Band {
    let scale = model.user_config.spectrogram.frequency_scale;
    track
        .spectrogram
        .band(scale, track.sample_rate as f64 / 2.0)
}

/// Under the pointer in a spectrogram lane: the frequency there and the level of the shown
/// image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Hovered {
    /// Pointer y on screen.
    pub y: f32,
    pub hz: f64,
    /// How many Hz one point covers there: how precise `hz` is.
    pub hz_per_point: f64,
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
    let band = band_of(model, track);
    Some(Hovered {
        y: pos.y,
        hz: scale.hz_at(y, band),
        hz_per_point: (scale.hz_at(y - 0.5 / canvas.height() as f64, band)
            - scale.hz_at(y + 0.5 / canvas.height() as f64, band))
        .abs(),
        db: track
            .spectrogram
            .shown()
            .and_then(|shown| shown.db_at(ix, y)),
    })
}

/// The Hz ruler beside the spectrogram lane, ticks on the right edge like the value rulers.
/// With the pointer in the lane: a label with the frequency and level there. Drag pans,
/// Shift+wheel pans, Ctrl+wheel zooms, double-click shows all frequencies.
pub(super) fn ui_frequency_ruler(ui: &egui::Ui, rect: Rect, ruler: FrequencyRuler<'_>) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect(
        rect,
        0.0,
        Color32::TRANSPARENT,
        ui.visuals().widgets.noninteractive.bg_stroke,
        egui::epaint::StrokeKind::Inside,
    );
    let band = ruler.band;
    let scale = ruler.settings.frequency_scale;
    let color = ui.visuals().text_color();
    let font = FontId::proportional(12.0);
    let y_of = |hz: f64| rect.top() + scale.y_of(hz, band) as f32 * rect.height();

    // The hover label first: tick labels under it are left out.
    let hover_label = ruler.hovered.map(|hovered| {
        let level = hovered
            .db
            .map(|db| format!("\n{db:.1} dB"))
            .unwrap_or_default();
        let text = format!("{}{level}", hz_readout(hovered.hz, hovered.hz_per_point));
        crate::view::value_ruler2::draw_hover_label(ui, rect, hovered.y, text, ruler.accent)
            .expand(2.0)
    });
    let mut last_label_y = f32::INFINITY;
    for tick in frequency_ticks(scale, band, rect.height()) {
        let y = y_of(tick.hz);
        let len = if tick.label.is_some() { 10.0 } else { 6.0 };
        painter.line_segment(
            [Pos2::new(rect.right() - len, y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0, color),
        );
        // Labels from the bottom up; skip one that would touch the previous.
        if let Some(label) = tick.label
            && last_label_y - y >= 14.0
        {
            let galley = painter.layout_no_wrap(label, font.clone(), color);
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

    let response = ui.interact(
        rect,
        ui.id().with("frequency_ruler"),
        egui::Sense::click_and_drag(),
    );
    let track_id = ruler.track_id;
    let mut change = |change: BandChange| {
        ruler
            .actions
            .push(Action::ChangeFrequencyBand { track_id, change });
    };
    if response.double_clicked() {
        change(BandChange::Reset);
    } else if response.dragged() && rect.height() > 0.0 {
        let by = ui.input(|i| i.pointer.delta().y) / rect.height();
        change(BandChange::Pan { by: by as f64 });
    }
    if let Some(pos) = response.hover_pos() {
        let scroll_zoom_speed = ui.ctx().options(|o| o.input_options.scroll_zoom_speed);
        let (scroll, zoom_scroll, modifiers) = ui.input(|i| {
            (
                i.smooth_scroll_delta,
                zoom_delta_to_scroll_delta(i.zoom_delta(), scroll_zoom_speed),
                i.modifiers,
            )
        });
        // Some systems emit horizontal scroll for Shift+wheel.
        let scroll_y = if scroll.y != 0.0 { scroll.y } else { scroll.x };
        let navigation = ruler.navigation;
        if modifiers.shift && !modifiers.ctrl && scroll_y != 0.0 {
            change(pan_change(scroll_y * navigation.pan_y_mult(), rect));
        } else if modifiers.ctrl
            && zoom_scroll != 0.0
            && let Some(zoom) = zoom_change(zoom_scroll * navigation.zoom_y_mult(), pos.y, rect)
        {
            change(zoom);
        }
    }
    let nyquist = ruler.sample_rate as f64 / 2.0;
    let shown = if band == Band::full(scale, nyquist) {
        String::new()
    } else {
        format!(
            "\nShowing {} to {}",
            hz_readout(band.low, 1.0),
            hz_readout(band.high, 1.0)
        )
    };
    response.on_hover_text(format!(
        "Frequency (Hz), {} scale, up to {} (half the sample rate){shown}\n\n\
         • Drag or Shift+wheel: pan\n\
         • Ctrl+wheel: zoom\n\
         • Double-click: all frequencies\n\
         In the lane: Alt+Shift+wheel pans, Alt+Ctrl+wheel zooms, Ctrl+drag zooms to a rectangle",
        scale.label().to_lowercase(),
        hz_label(nyquist)
    ));
}

/// What the Hz ruler draws and where its input goes.
pub(super) struct FrequencyRuler<'a> {
    pub track_id: TrackId,
    pub sample_rate: u32,
    pub settings: &'a Settings,
    pub band: Band,
    pub hovered: Option<Hovered>,
    pub accent: Color32,
    pub navigation: &'a NavigationConfig,
    pub actions: &'a mut Vec<Action>,
}

/// A frequency pan by `nr_pixels` (positive: the content moves down) in a lane `rect`.
pub(super) fn pan_change(nr_pixels: f32, rect: Rect) -> BandChange {
    BandChange::Pan {
        by: (nr_pixels / rect.height().max(1.0)) as f64,
    }
}

/// A frequency zoom by `nr_pixels` (positive: out) about `center_y` in a lane `rect`, the way
/// the waveform's value zoom takes them; `None` when it would turn the band over.
pub(super) fn zoom_change(nr_pixels: f32, center_y: f32, rect: Rect) -> Option<BandChange> {
    let height = rect.height() as f64;
    let factor = 1.0 + nr_pixels as f64 / height;
    (height > 0.0 && factor > 0.0).then(|| BandChange::Zoom {
        factor,
        center: ((center_y - rect.top()) as f64 / height).clamp(0.0, 1.0),
    })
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

#[derive(Debug, Clone, PartialEq)]
struct FrequencyTick {
    hz: f64,
    /// `None`: a short tick without a label.
    label: Option<String>,
}

/// Ticks from the bottom up. Log: 1, 2, 5 per decade labelled, the other digits as short ticks
/// when a decade is tall enough. Linear, or a log band too narrow for three such labels: a
/// 1-2-5 step about every 30 points.
fn frequency_ticks(scale: FrequencyScale, band: Band, height: f32) -> Vec<FrequencyTick> {
    let height = height as f64;
    let valid = band.high > band.low && height > 0.0;
    if !valid {
        return Vec::new();
    }
    if scale == FrequencyScale::Log {
        let ticks = log_ticks(band, height);
        if ticks.iter().filter(|t| t.label.is_some()).count() >= 3 {
            return ticks;
        }
    }
    let step = nice_step((band.high - band.low) * 30.0 / height);
    let mut i = (band.low / step).ceil();
    let mut ticks = Vec::new();
    while i * step <= band.high {
        let hz = i * step;
        ticks.push(FrequencyTick {
            hz,
            label: Some(hz_step_label(hz, step)),
        });
        i += 1.0;
    }
    ticks
}

fn log_ticks(band: Band, height: f64) -> Vec<FrequencyTick> {
    let decade_height = height * (10f64.ln() / (band.high / band.low).ln());
    let minor = decade_height >= 80.0;
    let mut decade = 10f64.powf(band.low.log10().floor());
    let mut ticks = Vec::new();
    while decade <= band.high {
        for digit in 1..10 {
            let hz = digit as f64 * decade;
            let labelled = matches!(digit, 1 | 2 | 5);
            if hz >= band.low && hz <= band.high && (labelled || minor) {
                ticks.push(FrequencyTick {
                    hz,
                    label: labelled.then(|| hz_label(hz)),
                });
            }
        }
        decade *= 10.0;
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

/// A tick label as precise as the ticks' `step`: "150", "1.05k", "100.5".
fn hz_step_label(hz: f64, step: f64) -> String {
    let (value, step, suffix) = if hz >= 1000.0 {
        (hz / 1000.0, step / 1000.0, "k")
    } else {
        (hz, step, "")
    };
    format!("{}{suffix}", fixed(value, step))
}

/// `value` with the decimals `precision` needs, without trailing zeros.
fn fixed(value: f64, precision: f64) -> String {
    let decimals = (-precision.log10()).ceil().clamp(0.0, 6.0) as usize;
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

/// The hovered frequency, as precise as a point (`hz_per_point`) but no more than three
/// significant digits zoomed out: "43.1 Hz", "997 Hz", "1.25 kHz", "1.050 kHz".
fn hz_readout(hz: f64, hz_per_point: f64) -> String {
    let (value, unit, scale) = if hz >= 1000.0 {
        (hz / 1000.0, "kHz", 1000.0)
    } else {
        (hz, "Hz", 1.0)
    };
    // Three significant digits, or finer when a point covers less.
    let digits = 10f64.powf(value.abs().max(1.0).log10().floor() - 2.0);
    let precision = (hz_per_point / scale).min(digits);
    // Rounded, not up: just under 1 Hz a point still reads in whole Hz.
    let decimals = (-precision.log10()).round().clamp(0.0, 6.0) as usize;
    format!("{value:.decimals$} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hz_readout_keeps_three_digits_or_a_point() {
        // Zoomed out (a point covers 100 Hz): three digits.
        assert_eq!(hz_readout(43.07, 100.0), "43.1 Hz");
        assert_eq!(hz_readout(997.2, 100.0), "997 Hz");
        assert_eq!(hz_readout(1250.0, 100.0), "1.25 kHz");
        assert_eq!(hz_readout(12_345.0, 100.0), "12.3 kHz");
        // Zoomed in: as fine as a point.
        assert_eq!(hz_readout(1050.23, 0.5), "1.050 kHz");
        assert_eq!(hz_readout(1050.23, 0.98), "1.050 kHz");
        assert_eq!(hz_readout(440.123, 0.05), "440.1 Hz");
    }

    #[test]
    fn step_labels_show_the_step() {
        assert_eq!(hz_step_label(15_000.0, 5_000.0), "15k");
        assert_eq!(hz_step_label(1_050.0, 50.0), "1.05k");
        assert_eq!(hz_step_label(100.5, 0.5), "100.5");
        assert_eq!(hz_step_label(0.0, 5_000.0), "0");
    }

    #[test]
    fn a_narrow_log_band_gets_round_steps() {
        let band = Band {
            low: 1_000.0,
            high: 1_100.0,
        };
        let ticks = frequency_ticks(FrequencyScale::Log, band, 300.0);
        // 100 Hz over 300 points, a tick every 30 points or more: 10 Hz.
        let labels: Vec<_> = ticks.iter().filter_map(|t| t.label.clone()).collect();
        assert_eq!(labels.first().map(String::as_str), Some("1k"));
        assert_eq!(labels.get(1).map(String::as_str), Some("1.01k"));
        assert_eq!(labels.len(), 11);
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
        let full = |scale| Band::full(scale, 24_000.0);
        let ticks = frequency_ticks(FrequencyScale::Log, full(FrequencyScale::Log), 100.0);
        let labelled: Vec<f64> = ticks
            .iter()
            .filter(|t| t.label.is_some())
            .map(|t| t.hz)
            .collect();
        assert_eq!(
            labelled,
            [20.0, 50.0, 100.0, 200.0, 500.0, 1e3, 2e3, 5e3, 1e4, 2e4]
        );
        // 100 points for three decades: no minor ticks; 400 points: minor ticks too.
        assert!(ticks.iter().all(|t| t.label.is_some()));
        let tall = frequency_ticks(FrequencyScale::Log, full(FrequencyScale::Log), 400.0);
        assert!(tall.iter().any(|t| t.hz == 3000.0 && t.label.is_none()));
    }

    #[test]
    fn linear_ticks_take_a_round_step() {
        let full = Band::full(FrequencyScale::Linear, 24_000.0);
        let ticks = frequency_ticks(FrequencyScale::Linear, full, 300.0);
        // 24 kHz over 300 points, a tick every 30 points or more: 2.4 kHz, rounded up to 5 kHz.
        let hz: Vec<f64> = ticks.iter().map(|t| t.hz).collect();
        assert_eq!(hz, [0.0, 5e3, 10e3, 15e3, 20e3]);
        assert_eq!(nice_step(2400.0), 5000.0);
        assert_eq!(nice_step(100.0), 100.0);
        assert_eq!(nice_step(101.0), 200.0);
    }
}
