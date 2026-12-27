use crate::audio::sample::{self, Sample};
use crate::model::config::ThemeColors;
use crate::model::hover_info::HoverInfoE;
use crate::model::ruler::{
    TickType, ValueDisplayScale, ValueLattice, sample_value_to_screen_y, screen_y_to_sample_value,
};
use crate::model::track::Track;
use crate::model::{Action, track::TrackId};
use crate::view::util::{
    ruler_zero_deadzone, sample_value_readout_visible, zoom_delta_to_scroll_delta,
};
use egui::{Color32, FontId, Pos2, Rect, Stroke};

pub const NR_PIXELS_PER_VALUE_TICK: f32 = 50.0;

pub struct ValueRulerContext<'a> {
    pub actions: &'a mut Vec<Action>,
    pub hover_info: &'a HoverInfoE,
    pub audio: &'a crate::audio::manager::AudioManager,
    pub pan_y_mult: f32,
    pub zoom_y_mult: f32,
    pub zero_deadzone_height: f32,
    pub display_scale: ValueDisplayScale,
    pub sample_value_ruler_max_samples_per_pixel: f32,
}

pub struct ValueRulerConfig {
    pub show_hover_tick: bool,
}

#[derive(Clone, Copy)]
struct HoverValueStyle<'a> {
    theme_colors: &'a ThemeColors,
    display_scale: ValueDisplayScale,
    max_samples_per_pixel: f32,
}

impl Default for ValueRulerConfig {
    fn default() -> Self {
        Self {
            show_hover_tick: true,
        }
    }
}

/// Draw a value ruler for a track using its sample_rect and screen_rect mapping.
/// For now we only draw a zero tick centered via the current value range.
pub fn ui(
    ui: &mut egui::Ui,
    track: &Track,
    track_id: TrackId,
    rect: Rect,
    config: ValueRulerConfig,
    theme_colors: &ThemeColors,
    ctx: &mut ValueRulerContext<'_>,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }

    let Some(sample_rect) = track.waveform.sample_rect() else {
        return;
    };

    let Some(val_rng) = sample_rect.val_rng() else {
        return;
    };

    let mut lattice = ValueLattice::default();
    if lattice
        .compute_ticks(
            val_rng,
            rect.into(),
            NR_PIXELS_PER_VALUE_TICK,
            ctx.display_scale,
        )
        .is_err()
    {
        return;
    }

    let zero_y = sample_value_to_screen_y(0.0, val_rng, rect.into(), ctx.display_scale);
    let active_deadzone = zero_y
        .and_then(|zero_y| ruler_zero_deadzone(rect, zero_y, ctx.zero_deadzone_height))
        .filter(|deadzone| {
            ui.ctx().input(|i| {
                i.modifiers.ctrl
                    && i.pointer
                        .hover_pos()
                        .is_some_and(|pos| deadzone.contains(pos))
            })
        });

    let painter = ui.painter();
    if let Some(deadzone) = active_deadzone {
        painter.rect_filled(deadzone, 0.0, theme_colors.waveform_selection_fill);
    }
    let border_stroke = ui.style().visuals.widgets.noninteractive.bg_stroke;
    // Match the time ruler tick color exactly so both rulers read as the same UI element.
    let tick_color = ui.style().visuals.text_color();
    let tick_stroke = Stroke::new(1.0, tick_color);
    let zero_stroke = Stroke::new(1.0, tick_color);

    painter.rect(
        rect,
        0.0,
        Color32::TRANSPARENT,
        border_stroke,
        egui::epaint::StrokeKind::Inside,
    );

    const TICK_LEN_LONG: f32 = 10.0;
    const TICK_LEN_MID: f32 = 8.0;
    const TICK_LEN_SHORT: f32 = 6.0;

    for tick in &lattice.ticks {
        let tick_len = match tick.tick_type {
            TickType::Big => TICK_LEN_LONG,
            TickType::Mid => TICK_LEN_MID,
            TickType::Small => TICK_LEN_SHORT,
        };
        let tick_stroke = if tick.sample_value == 0.0 {
            zero_stroke
        } else {
            tick_stroke
        };
        let line = [
            Pos2::new(rect.right() - tick_len, tick.screen_y),
            Pos2::new(rect.right(), tick.screen_y),
        ];
        painter.line_segment(line, tick_stroke);
    }

    // Dragging the value ruler pans the value range of this track.
    let response = ui.interact(
        rect,
        ui.id().with(("value_ruler_drag", track_id)),
        egui::Sense::drag(),
    );
    if response.dragged() {
        let delta = ui.input(|i| i.pointer.delta());
        ctx.actions.push(Action::PanY {
            track_id,
            nr_pixels: delta.y,
        });
    }
    handle_value_ruler_scroll(ui, rect, track_id, active_deadzone.and(zero_y), ctx);

    let mut occupied: Vec<Rect> = Vec::new();
    let hover_style = HoverValueStyle {
        theme_colors,
        display_scale: ctx.display_scale,
        max_samples_per_pixel: ctx.sample_value_ruler_max_samples_per_pixel,
    };
    if config.show_hover_tick {
        draw_hover_value_from_y(
            ui,
            ctx.hover_info,
            ctx.audio,
            track,
            rect,
            &mut occupied,
            hover_style,
        );
    }
    draw_hover_value(
        ui,
        ctx.hover_info,
        ctx.audio,
        track,
        rect,
        &mut occupied,
        hover_style,
    );
    draw_lattice_labels(ui, rect, &lattice, &mut occupied);
}

fn handle_value_ruler_scroll(
    ui: &egui::Ui,
    rect: Rect,
    track_id: TrackId,
    zero_anchor_y: Option<f32>,
    ctx: &mut ValueRulerContext<'_>,
) {
    let hovered = ui
        .ctx()
        .pointer_hover_pos()
        .map(|pos| rect.contains(pos))
        .unwrap_or(false);
    if !hovered {
        return;
    }
    let scroll_zoom_speed = ui.ctx().options(|o| o.input_options.scroll_zoom_speed);
    let (scroll, zoom_scroll_delta, modifiers, hover_pos) = ui.ctx().input(|i| {
        (
            i.smooth_scroll_delta,
            zoom_delta_to_scroll_delta(i.zoom_delta(), scroll_zoom_speed),
            i.modifiers,
            i.pointer.hover_pos(),
        )
    });
    // Some systems emit horizontal scroll for shift-wheel; use whichever axis is non-zero.
    let scroll_y = if scroll.y != 0.0 { scroll.y } else { scroll.x };
    if modifiers.shift && !modifiers.ctrl && scroll_y != 0.0 {
        ctx.actions.push(Action::PanY {
            track_id,
            nr_pixels: scroll_y * ctx.pan_y_mult,
        });
    } else if modifiers.ctrl && zoom_scroll_delta != 0.0 {
        // Zoom around the mouse Y position for intuitive value scaling.
        ctx.actions.push(Action::ZoomY {
            track_id,
            nr_pixels: zoom_scroll_delta * ctx.zoom_y_mult,
            center_y: zero_anchor_y.unwrap_or_else(|| {
                hover_pos
                    .map(|p: egui::Pos2| p.y)
                    .unwrap_or(rect.center().y)
            }),
        });
    }
}

fn format_tick_label(value: f64, step: f64) -> String {
    // Precision follows the active lattice step, not the absolute value. Without that, zooming
    // around 0.5 would stay stuck at one decimal place even when nearby ticks differ by 0.01.
    let decimals = decimals_for_step(step);
    let mut text = format!("{value:.decimals$}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" {
        String::from("0")
    } else {
        text
    }
}

fn decimals_for_step(step: f64) -> usize {
    if step <= 0.0 {
        return 0;
    }

    let normalized_step = normalize_step(step);
    if normalized_step >= 1.0 {
        return 0;
    }

    // `0.5 -> 1`, `0.05 -> 2`, `0.005 -> 3`, etc.
    let decimals = (-normalized_step.log10()).ceil().max(0.0) as usize;
    decimals.min(6)
}

fn normalize_step(step: f64) -> f64 {
    if step.abs() < 1e-9 { 0.0 } else { step.abs() }
}

fn draw_value_label(ui: &egui::Ui, rect: Rect, y: f32, text: String) -> Rect {
    let (text_rect, galleys, color) = layout_value_label(ui, rect, y, &text);
    let mut cur_y = text_rect.top();
    for galley in galleys {
        ui.painter()
            .galley(Pos2::new(text_rect.left(), cur_y), galley.clone(), color);
        cur_y += galley.size().y;
    }
    text_rect
}

pub(crate) fn draw_hover_label(
    ui: &egui::Ui,
    rect: Rect,
    y: f32,
    text: String,
    tick_color: Color32,
) -> Rect {
    let tick_line = [
        Pos2::new(rect.right() - 10.0, y),
        Pos2::new(rect.right(), y),
    ];
    ui.painter()
        .line_segment(tick_line, Stroke::new(1.0, tick_color));
    let text_rect = draw_value_label(ui, rect, y, text);
    let text_rect_draw = text_rect.expand(2.0);
    let line_color = ui.style().visuals.text_color();
    ui.painter().rect_stroke(
        text_rect_draw,
        3.0,
        egui::Stroke::new(1.0, line_color),
        egui::epaint::StrokeKind::Inside,
    );

    text_rect
}

fn layout_value_label(
    ui: &egui::Ui,
    rect: Rect,
    y: f32,
    text: &str,
) -> (Rect, Vec<std::sync::Arc<egui::Galley>>, Color32) {
    let font_id = FontId::proportional(12.0);
    let color = ui.style().visuals.text_color();
    let lines: Vec<String> = text.lines().map(|line| line.to_string()).collect();
    let galleys: Vec<_> = lines
        .iter()
        .map(|line| {
            ui.painter()
                .layout_no_wrap(line.clone(), font_id.clone(), color)
        })
        .collect();
    let total_height: f32 = galleys.iter().map(|g| g.size().y).sum();
    let max_width: f32 = galleys
        .iter()
        .map(|g| g.size().x)
        .fold(0.0, |a, b| a.max(b));
    let mut text_pos = Pos2::new(rect.left() + 4.0, y - total_height / 2.0);
    if text_pos.y + total_height > rect.bottom() {
        text_pos.y = rect.bottom() - total_height - 2.0;
    } else if text_pos.y < rect.top() {
        text_pos.y = rect.top() + 2.0;
    }
    let text_rect = Rect::from_min_size(text_pos, egui::vec2(max_width, total_height));
    (text_rect, galleys, color)
}

fn draw_hover_value(
    ui: &egui::Ui,
    hover_info: &HoverInfoE,
    audio: &crate::audio::manager::AudioManager,
    track: &Track,
    rect: Rect,
    occupied: &mut Vec<Rect>,
    style: HoverValueStyle<'_>,
) {
    let HoverInfoE::IsHovered(hover_info) = hover_info else {
        return;
    };
    {
        let sample_view = match track.waveform.sample_view.as_ref() {
            Some(view) => view,
            None => {
                return;
            }
        };
        if !sample_value_readout_visible(sample_view.samples_per_pixel, style.max_samples_per_pixel)
        {
            return;
        }
    }
    let screen_rect = match track.screen_rect {
        Some(rect) => rect,
        None => {
            return;
        }
    };
    let sample_rect = match track.local_sample_rect() {
        Some(rect) => rect,
        None => {
            return;
        }
    };

    let global_sample_ix = hover_info.sample_ix.round() as i64;
    let sample_ix = global_sample_ix + track.sample_ix_offset() as i64;
    if sample_ix < 0 {
        return;
    }
    let sample_ix = sample_ix as usize;
    let buffer_id = track.buffer_id();
    let Ok(buffer) = audio.get_buffer(buffer_id) else {
        return;
    };
    let ruler_rect: crate::rect::Rect = rect.into();
    let Some(val_rng) = sample_rect.val_rng() else {
        return;
    };
    let (y, label) = match buffer {
        crate::audio::buffer::BufferE::F32(buffer) => {
            let Some(sample_value) = buffer.data.get(sample_ix) else {
                return;
            };
            let db = crate::audio::db::gain_to_db(sample_value.abs());
            (
                sample_value_to_screen_y(
                    (*sample_value).to_norm(buffer.bit_depth),
                    val_rng,
                    ruler_rect,
                    style.display_scale,
                ),
                format!("{sample_value:.3}\n{db:.3} dB"),
            )
        }
        crate::audio::buffer::BufferE::I16(buffer) => {
            let Some(sample_value) = buffer.data.get(sample_ix) else {
                return;
            };
            let scaled = crate::audio::sample::convert::pcm162flt(*sample_value) as f32;
            let db = crate::audio::db::gain_to_db(scaled.abs());
            (
                sample_value_to_screen_y(
                    (*sample_value).to_norm(buffer.bit_depth),
                    val_rng,
                    ruler_rect,
                    style.display_scale,
                ),
                format!("{sample_value}\n{scaled:.3}\n{db:.3} dB"),
            )
        }
        crate::audio::buffer::BufferE::I32(buffer) => {
            let Some(sample_value) = buffer.data.get(sample_ix) else {
                return;
            };
            let scaled = (*sample_value).to_norm(buffer.bit_depth) as f32;
            let db = crate::audio::db::gain_to_db(scaled.abs());
            (
                sample_value_to_screen_y(
                    (*sample_value).to_norm(buffer.bit_depth),
                    val_rng,
                    ruler_rect,
                    style.display_scale,
                ),
                format!("{sample_value}\n{scaled:.3}\n{db:.3} dB"),
            )
        }
    };
    let Some(y) = y else {
        return;
    };
    if y < rect.top() || y > rect.bottom() {
        return;
    }

    let label_rect = draw_hover_label(ui, rect, y, label, style.theme_colors.accent);
    occupied.push(label_rect);
}

fn draw_hover_value_from_y(
    ui: &egui::Ui,
    hover_info: &HoverInfoE,
    audio: &crate::audio::manager::AudioManager,
    track: &Track,
    rect: Rect,
    occupied: &mut Vec<Rect>,
    style: HoverValueStyle<'_>,
) {
    let HoverInfoE::IsHovered(hover_info) = hover_info else {
        return;
    };

    let screen_rect = match track.screen_rect {
        Some(rect) => rect,
        None => return,
    };
    let hover_pos = hover_info.screen_pos;
    if !screen_rect.contains(hover_pos) {
        return;
    }

    let sample_rect = match track.local_sample_rect() {
        Some(rect) => rect,
        None => return,
    };

    let Ok(buffer) = audio.get_buffer(track.buffer_id()) else {
        return;
    };

    let ruler_rect: crate::rect::Rect = rect.into();
    let Some(val_rng) = sample_rect.val_rng() else {
        return;
    };
    let hover_label = match buffer {
        crate::audio::buffer::BufferE::F32(_) => {
            let Some(sample_value) =
                screen_y_to_sample_value(hover_pos.y, val_rng, screen_rect, style.display_scale)
            else {
                return;
            };
            let Some(y_ruler) =
                sample_value_to_screen_y(sample_value, val_rng, ruler_rect, style.display_scale)
            else {
                return;
            };
            let db = crate::audio::db::gain_to_db(sample_value.abs() as f32);
            Some((y_ruler, format!("{sample_value:.3}\n{db:.3} dB")))
        }
        crate::audio::buffer::BufferE::I16(_) => {
            let Some(sample_value) =
                screen_y_to_sample_value(hover_pos.y, val_rng, screen_rect, style.display_scale)
            else {
                return;
            };
            let Some(y_ruler) =
                sample_value_to_screen_y(sample_value, val_rng, ruler_rect, style.display_scale)
            else {
                return;
            };
            let raw = (sample_value * sample::convert::float2pcm_factor(16) as f64).round() as i16;
            let db = crate::audio::db::gain_to_db(sample_value.abs() as f32);
            Some((y_ruler, format!("{raw}\n{sample_value:.3}\n{db:.3} dB")))
        }
        crate::audio::buffer::BufferE::I32(buffer_t) => {
            let Some(sample_value) =
                screen_y_to_sample_value(hover_pos.y, val_rng, screen_rect, style.display_scale)
            else {
                return;
            };
            let Some(y_ruler) =
                sample_value_to_screen_y(sample_value, val_rng, ruler_rect, style.display_scale)
            else {
                return;
            };
            let bit_depth = buffer_t.bit_depth.clamp(1, 32) as u32;
            let raw =
                (sample_value * sample::convert::float2pcm_factor(bit_depth) as f64).round() as i32;
            let db = crate::audio::db::gain_to_db(sample_value.abs() as f32);
            Some((y_ruler, format!("{raw}\n{sample_value:.3}\n{db:.3} dB")))
        }
    };

    let Some((y_ruler, label)) = hover_label else {
        return;
    };
    if y_ruler < rect.top() || y_ruler > rect.bottom() {
        return;
    }

    let label_rect = draw_hover_label(ui, rect, y_ruler, label, style.theme_colors.accent);
    occupied.push(label_rect);
}

fn draw_lattice_labels(
    ui: &egui::Ui,
    rect: Rect,
    lattice: &ValueLattice,
    occupied: &mut Vec<Rect>,
) {
    // Coarse-to-fine sweep over the tick-type hierarchy. Big ticks get first refusal on screen
    // space, then Mid, then Small fill remaining gaps. In linear mode the major cadence usually
    // saturates and the later passes silently collide; under skew, the blown-up central region
    // accepts them, giving more labels exactly where there's room.
    let passes: [(TickType, f64); 3] = [
        (TickType::Big, lattice.label_step),
        (
            TickType::Mid,
            lattice.mid_step.unwrap_or(lattice.label_step),
        ),
        (TickType::Small, lattice.minor_step),
    ];

    for (kind, step) in passes {
        for tick in lattice.ticks.iter().filter(|t| t.tick_type == kind) {
            let text = format_tick_label(tick.sample_value, step);
            let (label_rect, _galleys, _color) = layout_value_label(ui, rect, tick.screen_y, &text);
            if occupied.iter().any(|r| r.intersects(label_rect)) {
                continue;
            }
            draw_value_label(ui, rect, tick.screen_y, text);
            occupied.push(label_rect);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{decimals_for_step, format_tick_label};

    #[test]
    fn step_based_precision_allows_more_digits_away_from_zero() {
        assert_eq!(format_tick_label(0.5, 0.1), "0.5");
        assert_eq!(format_tick_label(0.5, 0.01), "0.5");
        assert_eq!(format_tick_label(0.51, 0.01), "0.51");
        assert_eq!(format_tick_label(0.55, 0.05), "0.55");
    }

    #[test]
    fn step_precision_scales_with_lattice_spacing() {
        assert_eq!(decimals_for_step(1.0), 0);
        assert_eq!(decimals_for_step(0.5), 1);
        assert_eq!(decimals_for_step(0.05), 2);
        assert_eq!(decimals_for_step(0.005), 3);
    }

    #[test]
    fn negative_zero_label_is_normalized() {
        assert_eq!(format_tick_label(-0.0, 0.01), "0");
    }
}
