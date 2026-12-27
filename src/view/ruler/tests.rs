use super::*;
use crate::model::selection_info::{SelectionInfo, SelectionInfoE};

fn model() -> model::Model {
    let mut model = model::Model::new();
    model.user_config.timeline_rulers = model::config::TimelineRulerConfig::all_visible();
    #[cfg(not(target_arch = "wasm32"))]
    model.files.changes.disable_watcher();
    let buffer = crate::audio::buffer::BufferE::F32(crate::audio::buffer::Buffer::with_size(
        48_000, 32, 48_000,
    ));
    let id = model.audio.buffers.insert(std::sync::Arc::new(buffer));
    model
        .tracks
        .add_track_to_end(id, 48_000, &model.user_config.track)
        .unwrap();
    model
        .tracks
        .time_camera
        .set_seconds_per_pixel(1.0 / 48_000.0);
    model
}

fn frame(
    ctx: &egui::Context,
    model: &mut model::Model,
    width: f32,
    events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
) -> egui::FullOutput {
    model.actions.clear();
    ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 400.0),
            )),
            events,
            modifiers,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let rect = egui::Rect::from_min_size(
                    egui::pos2(20.0, 20.0),
                    egui::vec2(width, height(&model.user_config)),
                );
                super::ui(ui, model, rect).unwrap();
            });
        },
    )
}

#[test]
fn timeline_rows_collapse_without_changing_horizontal_navigation() {
    let mut model = model();
    for mask in 0_u32..8 {
        for (bit, kind) in TimelineRulerKind::ALL.into_iter().enumerate() {
            model
                .user_config
                .set_timeline_ruler_visible(kind, mask & (1 << bit) != 0);
        }
        let ctx = egui::Context::default();
        frame(&ctx, &mut model, 1000.0, vec![], Default::default());
        let screen = *model.tracks.ruler.screen_rect();
        assert_eq!(screen.width(), 1000.0);
        assert_eq!(screen.height(), mask.count_ones() as f32 * ROW_HEIGHT);
        assert_eq!(model.tracks.sample_ix_to_screen_x(200.0), Some(220.0));
        let layout = rows(&model.user_config, screen.into());
        assert_eq!(layout.len(), mask.count_ones() as usize);
        let camera = model.tracks.time_camera;
        model.tracks.zoom_x(1.0, 220.0);
        assert_ne!(
            camera.seconds_per_pixel(),
            model.tracks.time_camera.seconds_per_pixel()
        );
        model.tracks.time_camera = camera;
    }
}

#[test]
fn each_row_handles_hover_and_scroll_once() {
    for row in 0..3 {
        let mut model = model();
        let ctx = egui::Context::default();
        let pos = egui::pos2(
            220.0,
            20.0 + overview::HEIGHT + ROW_HEIGHT * (row as f32 + 0.5),
        );
        frame(
            &ctx,
            &mut model,
            1000.0,
            vec![egui::Event::PointerMoved(pos)],
            Default::default(),
        );
        frame(
            &ctx,
            &mut model,
            1000.0,
            vec![egui::Event::PointerMoved(pos)],
            Default::default(),
        );
        assert_eq!(
            model
                .actions
                .iter()
                .filter(|action| matches!(action, Action::SetHoverInfo(_)))
                .count(),
            1
        );
        let modifiers = egui::Modifiers {
            shift: true,
            ..Default::default()
        };
        frame(
            &ctx,
            &mut model,
            1000.0,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                phase: egui::TouchPhase::Move,
                delta: egui::vec2(10.0, 0.0),
                modifiers,
            }],
            modifiers,
        );
        assert_eq!(
            model
                .actions
                .iter()
                .filter(|action| matches!(action, Action::PanX { .. }))
                .count(),
            1
        );
        let modifiers = egui::Modifiers {
            ctrl: true,
            ..Default::default()
        };
        frame(
            &ctx,
            &mut model,
            1000.0,
            vec![egui::Event::Zoom(1.1)],
            modifiers,
        );
        assert_eq!(
            model
                .actions
                .iter()
                .filter(|action| matches!(action, Action::ZoomX { .. }))
                .count(),
            1
        );
    }
}

#[test]
fn narrow_rows_and_single_sample_selections_render_without_panicking() {
    let mut model = model();
    model.tracks.selection_info = SelectionInfoE::IsSelected(SelectionInfo {
        ix_rng: (200..201).into(),
        ..Default::default()
    });
    let ctx = egui::Context::default();
    let output = frame(&ctx, &mut model, 1000.0, vec![], Default::default());
    let labels = output
        .shapes
        .iter()
        .filter_map(|shape| {
            if let egui::Shape::Text(text) = &shape.shape {
                Some(text.galley.text())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert!(labels.contains(&"200"));
    assert!(labels.contains(&"0 + 200"));
    assert!(labels.contains(&"0.0042 s"));
    // Both visible selection labels can be wider than the entire row.
    model.tracks.time_camera.time_start = 200.0 / 48_000.0;
    model.tracks.selection_info = SelectionInfoE::IsSelected(SelectionInfo {
        ix_rng: (200..202).into(),
        ..Default::default()
    });
    for width in [1.0, 20.0, 100.0] {
        frame(&ctx, &mut model, width, vec![], Default::default());
    }
}

#[test]
fn dragging_ruler_handles_reorders_without_toggling_visibility() {
    for (source_index, target_index, after, expected) in [
        (
            2,
            0,
            false,
            [
                TimelineRulerKind::Time,
                TimelineRulerKind::Samples,
                TimelineRulerKind::Blocks,
            ],
        ),
        (
            0,
            2,
            true,
            [
                TimelineRulerKind::Blocks,
                TimelineRulerKind::Time,
                TimelineRulerKind::Samples,
            ],
        ),
    ] {
        let ctx = egui::Context::default();
        ctx.style_mut(|style| style.interaction.selectable_labels = true);
        let mut config = model::Config {
            timeline_rulers: model::config::TimelineRulerConfig::all_visible(),
            ..model::Config::default()
        };
        config.set_timeline_ruler_visible(TimelineRulerKind::Time, false);
        let mut changed = false;
        let mut frame = |config: &mut model::Config, events| {
            ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        changed = visibility_controls(ui, config);
                    });
                },
            )
        };
        let _ = frame(&mut config, vec![]);
        let output = frame(&mut config, vec![]);
        let handles = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "☰" => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(handles.len(), 3);
        let source = handles[source_index];
        let target = handles[target_index] + egui::vec2(0.0, if after { 5.0 } else { -5.0 });
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let output = frame(&mut config, vec![egui::Event::PointerMoved(source)]);
        assert_eq!(output.platform_output.cursor_icon, egui::CursorIcon::Grab);
        let _ = frame(
            &mut config,
            vec![egui::Event::PointerMoved(source), button(source, true)],
        );
        let output = frame(&mut config, vec![egui::Event::PointerMoved(target)]);
        assert_eq!(
            output.platform_output.cursor_icon,
            egui::CursorIcon::Grabbing
        );
        let output = frame(
            &mut config,
            vec![egui::Event::PointerMoved(target + egui::vec2(40.0, 0.0))],
        );
        assert_eq!(
            output.platform_output.cursor_icon,
            egui::CursorIcon::Grabbing
        );
        let _ = frame(&mut config, vec![egui::Event::PointerMoved(target)]);
        let output = frame(&mut config, vec![]);
        assert!(egui::DragAndDrop::payload::<TimelineRulerKind>(&ctx).is_some());
        assert_eq!(
            output.platform_output.cursor_icon,
            egui::CursorIcon::Grabbing
        );
        let _ = frame(&mut config, vec![button(target, false)]);
        assert_eq!(config.timeline_ruler_order(), expected);
        assert!(changed);
        assert!(config.timeline_ruler_visible(TimelineRulerKind::Samples));
        assert!(config.timeline_ruler_visible(TimelineRulerKind::Blocks));
        assert!(!config.timeline_ruler_visible(TimelineRulerKind::Time));
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, height(&config)));
        let rendered = rows(&config, rect)
            .into_iter()
            .map(|(kind, _)| kind)
            .collect::<Vec<_>>();
        assert_eq!(
            rendered,
            expected
                .into_iter()
                .filter(|&kind| kind != TimelineRulerKind::Time)
                .collect::<Vec<_>>()
        );
    }
}
