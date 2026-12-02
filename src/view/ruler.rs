use crate::model::{
    self, Action,
    hover_info::HoverInfoE,
    ruler::timeline::{TimelineContext, TimelineRulerKind},
};
use anyhow::Result;
use thousands::Separable;

use crate::view::util::zoom_delta_to_scroll_delta;

mod hover;
mod overview;
mod selection;
mod ticks;

#[cfg(test)]
mod tests;

pub(crate) const ROW_HEIGHT: f32 = 36.0;
pub(crate) const OVERVIEW_HEIGHT: f32 = overview::HEIGHT;

/// The same controls serve the overview popup and the Settings panel.
pub(crate) fn visibility_controls(ui: &mut egui::Ui, config: &mut model::Config) -> bool {
    let mut changed = false;
    let mut reorder = None;
    for kind in config.timeline_ruler_order() {
        let row = ui
            .push_id(kind.name(), |ui| {
                ui.horizontal(|ui| {
                    let handle = ui
                        .add(
                            egui::Label::new("☰")
                                .selectable(false)
                                .sense(egui::Sense::drag()),
                        )
                        .on_hover_cursor(egui::CursorIcon::Grab)
                        .on_hover_text("Drag to reorder");
                    handle.dnd_set_drag_payload(kind);
                    let mut visible = config.timeline_ruler_visible(kind);
                    if ui.checkbox(&mut visible, kind.name()).changed() {
                        config.set_timeline_ruler_visible(kind, visible);
                        changed = true;
                    }
                })
                .response
            })
            .inner;
        let target = ui.interact(
            row.rect,
            ui.id().with(("ruler_drop", kind.name())),
            egui::Sense::hover(),
        );
        let after = ui
            .input(|input| input.pointer.hover_pos())
            .is_some_and(|pos| pos.y >= row.rect.center().y);
        if let Some(dragged) = target.dnd_hover_payload::<TimelineRulerKind>()
            && *dragged != kind
        {
            ui.painter().hline(
                row.rect.x_range(),
                if after {
                    row.rect.bottom()
                } else {
                    row.rect.top()
                },
                ui.visuals().selection.stroke,
            );
        }
        if let Some(dragged) = target.dnd_release_payload::<TimelineRulerKind>() {
            reorder = Some((*dragged, kind, after));
        }
    }
    if let Some((dragged, target, after)) = reorder {
        changed |= config.reorder_timeline_ruler(dragged, target, after);
    }
    // Apply after every row so hovered controls cannot replace the drag cursor.
    if egui::DragAndDrop::has_payload_of_type::<TimelineRulerKind>(ui.ctx()) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    changed
}

pub(crate) fn height(config: &model::Config) -> f32 {
    overview::HEIGHT + ROW_HEIGHT * config.visible_timeline_rulers().count() as f32
}

/// Shared row geometry also drives the aligned sidebar labels.
pub(crate) fn rows(
    config: &model::Config,
    rect: egui::Rect,
) -> Vec<(TimelineRulerKind, egui::Rect)> {
    config
        .visible_timeline_rulers()
        .enumerate()
        .map(|(index, kind)| {
            let min = egui::pos2(
                rect.left(),
                rect.top() + overview::HEIGHT + index as f32 * ROW_HEIGHT,
            );
            (
                kind,
                egui::Rect::from_min_size(min, egui::vec2(rect.width(), ROW_HEIGHT)),
            )
        })
        .collect()
}

pub fn ui(ui: &mut egui::Ui, model: &mut model::Model, content_rect: egui::Rect) -> Result<()> {
    let overview_rect = egui::Rect::from_min_size(
        content_rect.min,
        egui::vec2(
            content_rect.width(),
            overview::HEIGHT.min(content_rect.height()),
        ),
    );
    let ruler_rect = egui::Rect::from_min_max(
        egui::pos2(content_rect.left(), overview_rect.bottom()),
        content_rect.right_bottom(),
    );
    // Width belongs to the shared timeline, even with no visible rows. Waveforms and the
    // overview use it for navigation independently of ruler visibility.
    model.tracks.ruler.set_screen_rect(ruler_rect.into());
    overview::ui(ui, model, overview_rect, ruler_rect);

    let context = TimelineContext {
        camera: model.tracks.time_camera,
        screen_rect: ruler_rect.into(),
        sample_rate: model.tracks.reference_sample_rate(),
        block_size: model.block_size,
    };
    for (kind, row_rect) in rows(&model.user_config, content_rect) {
        let response = ui.interact(
            row_rect,
            ui.id().with(("timeline_ruler", kind.name())),
            egui::Sense::click_and_drag(),
        );
        let mut row_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(row_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        row_ui.set_min_size(row_rect.size());
        row_ui.set_clip_rect(ui.clip_rect().intersect(row_rect));
        let stroke = ui.style().visuals.widgets.noninteractive.bg_stroke;
        row_ui.painter().rect(
            row_rect,
            3.0,
            egui::Color32::TRANSPARENT,
            stroke,
            egui::epaint::StrokeKind::Inside,
        );
        handle_drag_interaction(&mut row_ui, &response, &mut model.actions);
        // Use the response's hover test so adjacent row edges cannot handle input twice.
        if response.hovered() {
            handle_scroll_interaction(
                &mut row_ui,
                &mut model.actions,
                &model.user_config.navigation,
            );
            hover::update_hover(&row_ui, model);
        }
        let hover_rect = hover::ui_hover_tick(&mut row_ui, model, kind, context)?;
        let mut labels = hover_rect.into_iter().collect::<Vec<_>>();
        let selection_labels = selection::ui_selection_interaction_and_tics(
            &mut row_ui,
            model,
            kind,
            context,
            &mut labels,
        )?;
        labels.extend(selection_labels);
        let lattice = context.ticks(kind, ticks::NR_PIXELS_PER_TICK);
        ticks::ui_lattice(&mut row_ui, &lattice, &mut labels);
    }
    Ok(())
}

pub fn handle_drag_interaction(
    ui: &mut egui::Ui,
    response: &egui::Response,
    actions: &mut Vec<Action>,
) {
    if response.dragged() {
        let delta = ui.input(|i| i.pointer.delta());
        actions.push(model::action::Action::PanX {
            nr_pixels: -delta.x,
        });
    }
}

pub fn handle_scroll_interaction(
    ui: &mut egui::Ui,
    actions: &mut Vec<Action>,
    navigation: &model::config::NavigationConfig,
) {
    let rect = ui.min_rect();
    let pos_in_rect = ui
        .ctx()
        .pointer_hover_pos()
        .filter(|&pos| rect.contains(pos));
    if let Some(pos) = pos_in_rect {
        let scroll_zoom_speed = ui.ctx().options(|o| o.input_options.scroll_zoom_speed);
        ui.ctx().input(|i| {
            if i.modifiers.shift && !i.modifiers.ctrl {
                let scroll = i.smooth_scroll_delta;
                if scroll.x != 0.0 {
                    actions.push(model::action::Action::PanX {
                        nr_pixels: scroll.x * navigation.pan_x_mult(),
                    });
                }
            } else if i.modifiers.ctrl && !i.modifiers.shift {
                let zoom_scroll_delta =
                    zoom_delta_to_scroll_delta(i.zoom_delta(), scroll_zoom_speed);
                if zoom_scroll_delta != 0.0 {
                    actions.push(model::action::Action::ZoomX {
                        nr_pixels: zoom_scroll_delta * navigation.zoom_x_mult(),
                        center_x: pos.x,
                    });
                }
            }
        });
    }
}

////////////////////////////////////////////////////////////////////////////////
// InfoPanel
////////////////////////////////////////////////////////////////////////////////

pub fn ui_ruler_info_panel(ui: &mut egui::Ui, tracks: &model::tracks::Tracks) {
    let ruler = &tracks.ruler;
    ui.group(|ui| {
        ui.vertical(|ui| {
            ui.heading("Ruler Info");
            ui.separator();

            let mut grid = crate::view::grid::KeyValueGrid::new(12345);
            {
                let rect = ruler.screen_rect();
                grid.row(
                    "screen rect:",
                    format!(
                        "[{:.1}, {:.1}, {:.1}, {:.1}]",
                        rect.min.x, rect.min.y, rect.max.x, rect.max.y
                    ),
                );
            }
            grid.row(
                "seconds per pixel:",
                format!("{:.6}", tracks.time_camera.seconds_per_pixel()),
            );
            if let Some(spp) = tracks.samples_per_pixel() {
                grid.row("samples per pixel:", format!("{spp:.3}"));
            }
            if let Some(ix_range) = tracks.ix_range() {
                let ix_range_start = format!("{:.1}", ix_range.start).separate_with_commas();
                let ix_range_end = format!("{:.1}", ix_range.end).separate_with_commas();
                grid.row("ix range:", format!("[{ix_range_start}, {ix_range_end}]"));
            }
            grid.show(ui);
        });
    });
}

pub fn ui_hover_info_panel2(ui: &mut egui::Ui, hover_info: &HoverInfoE) {
    ui.group(|ui| {
        ui.vertical(|ui| {
            ui.heading("Hover Info");
            ui.separator();
            match hover_info {
                HoverInfoE::NotHovered => {
                    ui.label("No hover info");
                }
                HoverInfoE::IsHovered(hover_info) => {
                    let id: u64 = ui.id().with("hover_info_panel2").value();
                    let mut grid = crate::view::grid::KeyValueGrid::new(id);
                    grid.row(
                        "pos x:",
                        format!("{:.1}", hover_info.screen_pos.x).separate_with_commas(),
                    );
                    grid.row(
                        "sample ix:",
                        (hover_info.sample_ix.round() as i64).separate_with_commas(),
                    );
                    grid.show(ui);
                }
            }
        });
    });
}
