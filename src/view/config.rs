use crate::model::{self, shortcuts::ShortcutScope};
use egui;

pub fn show_config(ui: &mut egui::Ui, config: &mut model::Config) {
    ui.group(|ui| {
        ui.heading("Settings");
        ui.separator();
        ui.group(|ui| {
            ui.label("Navigation (scroll wheel)").on_hover_text(
                "Sensitivity and direction of scroll-wheel pan/zoom on the waveform. \
                     Does not affect mouse-drag panning.",
            );
            ui.separator();
            let nav = &mut config.navigation;
            // label, factor, invert, what the axis controls (used for both column tooltips)
            let axes: [(&str, &mut f32, &mut bool, &str); 4] = [
                (
                    "Pan X",
                    &mut nav.pan_x_factor,
                    &mut nav.invert_pan_x,
                    "panning left/right in time",
                ),
                (
                    "Pan Y",
                    &mut nav.pan_y_factor,
                    &mut nav.invert_pan_y,
                    "panning up/down in sample value",
                ),
                (
                    "Zoom X",
                    &mut nav.zoom_x_factor,
                    &mut nav.invert_zoom_x,
                    "zooming in/out in time",
                ),
                (
                    "Zoom Y",
                    &mut nav.zoom_y_factor,
                    &mut nav.invert_zoom_y,
                    "zooming in/out in sample value",
                ),
            ];
            egui::Grid::new(ui.id().with("navigation_grid"))
                .num_columns(3)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    for (label, factor, invert, what) in axes {
                        ui.label(label).on_hover_text(what);
                        ui.add(
                            egui::DragValue::new(factor)
                                .speed(0.1)
                                .range(0.1..=10.0)
                                .prefix(""),
                        )
                        .on_hover_text(format!("Speed multiplier for {what}. Higher = faster."));
                        ui.checkbox(invert, "Invert")
                            .on_hover_text(format!("Reverse the scroll direction for {what}."));
                        ui.end_row();
                    }
                });
            ui.horizontal(|ui| {
                ui.label("Zoom Y zero deadzone").on_hover_text(
                    "Ruler height around sample value zero where Ctrl-scroll zoom stays anchored to zero. Set to 0 to disable.",
                );
                ui.add(
                    egui::DragValue::new(&mut nav.zoom_y_zero_deadzone_height)
                        .speed(1.0)
                        .range(0.0..=200.0)
                        .suffix(" px"),
                );
            });
        });
        ui.group(|ui| {
            ui.label("Timeline rulers");
            if super::ruler::visibility_controls(ui, config) {
                config.save_to_storage();
            }
        });
        ui.group(|ui| {
            ui.label("Playback");
            ui.separator();
            let playback = &mut config.playback;
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.label("Fade")
                    .on_hover_text("Fade in and out at start, stop and seek, to avoid clicks.");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut playback.fade_ms)
                            .speed(0.5)
                            .range(0.0..=crate::playback::PlaybackConfig::MAX_FADE_MS)
                            .suffix(" ms"),
                    )
                    .on_hover_text("0 switches instantly (clicks). Applies from the next play.")
                    .changed();
            });
            ui.horizontal(|ui| {
                use crate::playback::downmix::MonoTarget;
                ui.label("Mono plays on").on_hover_text(
                    "Tracks with the Mono role, and tracks without a role.",
                );
                let label = |target: MonoTarget| match target {
                    MonoTarget::LeftRight => "L and R",
                    MonoTarget::CenterWhenAvailable => "C when the output has one",
                };
                egui::ComboBox::from_id_salt("playback_mono_target")
                    .selected_text(label(playback.mono))
                    .show_ui(ui, |ui| {
                        for target in [MonoTarget::LeftRight, MonoTarget::CenterWhenAvailable] {
                            changed |= ui
                                .selectable_value(&mut playback.mono, target, label(target))
                                .changed();
                        }
                    });
            });
            changed |= ui
                .checkbox(&mut playback.follow_playhead, "Follow playhead")
                .on_hover_text("Page the view along when the playhead leaves it.")
                .changed();
            changed |= ui
                .checkbox(&mut playback.pause_moves_cursor, "Pause moves the play cursor")
                .on_hover_text(
                    "On: play resumes where it paused. Off: the cursor stays where play started, \
                     so play/pause/play repeats the same part.",
                )
                .changed();
            if changed {
                config.save_to_storage();
            }
        });
        ui.group(|ui| {
            ui.label("Processing");
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Default block size");
                ui.add(
                    egui::DragValue::new(&mut config.blocks.default_size)
                        .speed(1.0)
                        .range(1..=u64::MAX)
                        .suffix(" samples"),
                )
                .on_hover_text("Block size used when the app next starts");
            });
            ui.horizontal(|ui| {
                ui.label("Block grid minimum spacing");
                if ui.add(
                    egui::DragValue::new(&mut config.blocks.grid_min_spacing_px)
                        .speed(1.0)
                        .range(1.0..=1000.0)
                        .suffix(" px"),
                ).changed() {
                    config.save_to_storage();
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label("Value Skew: ");
            ui.add(
                egui::Slider::new(
                    &mut config.value_display_scale.skew_factor,
                    0.0..=model::ruler::ValueDisplayScale::MAX_SKEW_FACTOR,
                )
                .step_by(0.01)
                .show_value(true),
            );
        });
        ui.checkbox(&mut config.show_hover_info, "Show floating hover info");
        ui.group(|ui| {
            ui.label("Shortcuts");
            ui.separator();
            for scope in ShortcutScope::ALL {
                ui.label(scope.label());
                egui::Grid::new(ui.id().with(("shortcuts_grid", scope)))
                    .num_columns(2)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        for binding in &config.shortcuts.bindings {
                            if binding.scope != scope {
                                continue;
                            }
                            ui.label(binding.action.label());
                            ui.monospace(binding.formatted(ui.ctx()));
                            ui.end_row();
                        }
                    });
                ui.add_space(4.0);
            }
            if ui.button("Reset shortcuts").clicked() {
                config.reset_shortcuts_to_default();
                config.save_to_storage();
            }
        });
        {
            ui.group(|ui| {
                ui.label("Tracks");
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Min Height: ");
                    ui.add(
                        egui::DragValue::new(&mut config.track.min_height)
                            .speed(0.1)
                            .range(10.0..=200.0)
                            .prefix(""),
                    );
                });
                ui.checkbox(
                    &mut config.track.equal_height_layout_by_default,
                    "Start with even track heights",
                );
                if ui.checkbox(
                    &mut config.use_file_colors_for_waveforms,
                    "Use file colors for waveforms",
                ).on_hover_text("Match waveforms to the color swatches in Files. Diff waveforms keep the theme color.").changed() {
                    config.save_to_storage();
                }
                ui.checkbox(&mut config.show_amplitude_ruler, "Show amplitude ruler");
                ui.checkbox(&mut config.show_db_ruler, "Show dB ruler");
                ui.horizontal(|ui| {
                    ui.label("Sample value readout cutoff").on_hover_text(
                        "Show the hovered sample value in the rulers when the horizontal zoom is below this many samples per pixel. Higher values show it earlier; 0 disables it.",
                    );
                    ui.add(
                        egui::DragValue::new(
                            &mut config.sample_value_ruler_max_samples_per_pixel,
                        )
                        .speed(0.1)
                        .range(0.0..=10_000.0)
                        .suffix(" samples/px"),
                    );
                });
                ui.checkbox(
                    &mut config.round_minmax_waveform_to_pixel_center,
                    "Round zoomed-out waveform columns",
                );
            });
        }
        ui.separator();
        if ui.button("Reset all settings").clicked() {
            config.reset_to_default();
            config.save_to_storage();
        }
    });
}
