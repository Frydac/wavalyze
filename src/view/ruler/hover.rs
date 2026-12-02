use crate::model::ruler::timeline::{TIME_DECIMALS, TimelineContext, TimelineRulerKind};
use crate::model::{
    self, Action,
    hover_info::{HoverInfo, HoverInfoE},
};
use anyhow::Result;

use super::ticks::{self, TriangleType};

pub(crate) fn update_hover(ui: &egui::Ui, model: &mut model::Model) {
    let rect = ui.min_rect();
    if let Some(pos_in_rect) = ui
        .ctx()
        .pointer_hover_pos()
        .filter(|&pos| rect.contains(pos))
    {
        let sample_ix = model
            .tracks
            .screen_x_to_sample_ix(pos_in_rect.x)
            .unwrap_or(0.0);
        let sample_pos_x = model
            .tracks
            .sample_ix_to_screen_x(sample_ix.round())
            .map(|x| x.floor() as f64);
        let hover_info = HoverInfoE::IsHovered(HoverInfo {
            screen_pos: pos_in_rect.into(),
            sample_ix,
            sample_pos_x,
            track_id: None,
        });
        model.actions.push(Action::SetHoverInfo(hover_info));
    }
}

pub(crate) fn ui_hover_tick(
    ui: &mut egui::Ui,
    model: &model::Model,
    kind: TimelineRulerKind,
    context: TimelineContext,
) -> Result<Option<egui::Rect>> {
    let mut hover_text_rect = None;
    if let HoverInfoE::IsHovered(hover_info) = &model.tracks.hover_info {
        let accent = model.user_config.active_theme_colors(ui.visuals()).accent;
        hover_text_rect = ui_hover_tick_label(ui, hover_info, kind, context);
        ui_hover_tick_line_triangle(ui, hover_info, accent);
    }
    Ok(hover_text_rect)
}

fn ui_hover_tick_label(
    ui: &mut egui::Ui,
    hover_info: &HoverInfo,
    kind: TimelineRulerKind,
    context: TimelineContext,
) -> Option<egui::Rect> {
    let sample_ix = hover_info.sample_ix.round() as i64;
    ticks::ui_tick_label(
        ui,
        hover_info.screen_pos.x,
        if kind == TimelineRulerKind::Time {
            // Hover coordinates can originate in a track with a different sample rate.
            crate::model::ruler::timeline::format_time(
                context
                    .camera
                    .screen_x_to_time(hover_info.screen_pos.x, context.screen_rect),
                TIME_DECIMALS,
            )
        } else {
            let sample_ix = context.sample_rate.map_or(sample_ix, |rate| {
                (context
                    .camera
                    .screen_x_to_time(hover_info.screen_pos.x, context.screen_rect)
                    * rate as f64)
                    .round() as i64
            });
            context.sample_label(kind, sample_ix)
        },
        None,
        true,
    )
}

fn ui_hover_tick_line_triangle(ui: &mut egui::Ui, hover_info: &HoverInfo, color: egui::Color32) {
    let screen_x = hover_info.screen_pos.x;
    let rect_x_range = ui.min_rect().left()..ui.min_rect().right();
    if !rect_x_range.contains(&screen_x) {
        tracing::trace!("screen_x {} not in rect {:?}", screen_x, rect_x_range);
        return;
    }
    ticks::ui_tick_line(ui, screen_x, ticks::TICK_HEIGHT_LONG - 2.0, Some(color));
    ticks::ui_triangle(ui, screen_x, TriangleType::Full, color);
}
