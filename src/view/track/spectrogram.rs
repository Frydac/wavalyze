//! The spectrogram lane: asks the worker for the image of the visible range and draws the last
//! one, shifted and stretched to the current range while a new one is computed. Beside it in the
//! sidebar: the Hz ruler and the color bar (dB).

use crate::{
    audio::spectrogram::{Band, Request, Settings, magma},
    model::{
        Action, Model,
        config::NavigationConfig,
        hover_info::HoverInfoE,
        spectrogram::BandChange,
        time_camera::time_to_sample_ix,
        track::{Track, TrackId, spectrogram::Key},
    },
    view::{
        frequency_axis::{frequency_ticks, hz_label, hz_readout},
        util::zoom_delta_to_scroll_delta,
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
