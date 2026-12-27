use crate::model;
use egui;

/// The tabs of the Settings panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    Playback,
    Spectrogram,
    Shortcuts,
}

impl SettingsTab {
    pub const ALL: [Self; 4] = [
        Self::General,
        Self::Playback,
        Self::Spectrogram,
        Self::Shortcuts,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Playback => "Playback",
            Self::Spectrogram => "Spectrogram",
            Self::Shortcuts => "Shortcuts",
        }
    }
}

/// Tab bar plus "Reset all settings", with a confirmation.
pub fn show_tab_bar(ui: &mut egui::Ui, config: &mut model::Config, tab: &mut SettingsTab) {
    ui.horizontal(|ui| {
        for t in SettingsTab::ALL {
            ui.selectable_value(tab, t, t.label());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.menu_button("Reset all…", |ui| {
                ui.label("Reset every setting (all tabs) to its default?");
                if ui.button("Reset all settings").clicked() {
                    config.reset_to_default();
                    ui.close_menu();
                }
            });
        });
    });
    ui.separator();
}

/// A settings section: a full-width group with a title and a separator, so all sections line
/// up.
pub(crate) fn section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.group(|ui| {
        ui.set_width(ui.available_width());
        ui.strong(title);
        ui.separator();
        add(ui);
    });
}

/// A two- or three-column grid inside a section.
pub(crate) fn grid(id: &str, columns: usize) -> egui::Grid {
    egui::Grid::new(id).num_columns(columns).spacing([8.0, 4.0])
}

pub fn show_general(ui: &mut egui::Ui, config: &mut model::Config) {
    section(ui, "Opening files", |ui| {
        use crate::model::config::OpenMode;
        let opening = &mut config.opening;
        grid("opening_grid", 2).show(ui, |ui| {
            ui.label("Open files").on_hover_text(
                "What opening files does (file dialog, drop, command line) with the files \
                 already open. The command line options --add and --replace override it.",
            );
            let label = |mode: OpenMode| match mode {
                OpenMode::Add => "Add to the open files",
                OpenMode::Replace => "Replace the open files",
            };
            egui::ComboBox::from_id_salt("opening_mode")
                .selected_text(label(opening.mode))
                .show_ui(ui, |ui| {
                    for mode in [OpenMode::Add, OpenMode::Replace] {
                        ui.selectable_value(&mut opening.mode, mode, label(mode));
                    }
                });
            ui.end_row();

            ui.label("Command line");
            ui.checkbox(&mut opening.reuse_instance, "Open in the running wavalyze")
                .on_hover_text(
                    "Files given on the command line open in the wavalyze that is already \
                     running, if there is one, instead of a new window. The command line options \
                     --reuse and --new override it. Linux and macOS only.",
                );
            ui.end_row();

            ui.label("");
            ui.checkbox(&mut opening.play_command_line, "Play the files")
                .on_hover_text(
                    "Play the files given on the command line once loaded, when they form one \
                     group: one file, or one bed of mono files.",
                );
            ui.end_row();
        });
    });
    section(ui, "Navigation (scroll wheel)", |ui| {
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
        grid("navigation_grid", 3).show(ui, |ui| {
            for (label, factor, invert, what) in axes {
                ui.label(label).on_hover_text(what);
                ui.add(egui::DragValue::new(factor).speed(0.1).range(0.1..=10.0))
                    .on_hover_text(format!("Speed multiplier for {what}. Higher = faster."));
                ui.checkbox(invert, "Invert")
                    .on_hover_text(format!("Reverse the scroll direction for {what}."));
                ui.end_row();
            }
            ui.label("Zoom Y deadzone").on_hover_text(
                "Ruler height around sample value zero where Ctrl-scroll zoom stays anchored to \
                 zero. Set to 0 to disable.",
            );
            ui.add(
                egui::DragValue::new(&mut nav.zoom_y_zero_deadzone_height)
                    .speed(1.0)
                    .range(0.0..=200.0)
                    .suffix(" px"),
            );
            ui.end_row();
        });
        ui.label("Scroll-wheel pan and zoom on the waveform; mouse-drag panning is not affected.");
    });

    section(ui, "Timeline rulers", |ui| {
        super::ruler::visibility_controls(ui, config);
    });

    section(ui, "Tracks", |ui| {
        grid("tracks_grid", 2).show(ui, |ui| {
            ui.label("Min height");
            ui.add(
                egui::DragValue::new(&mut config.track.min_height)
                    .speed(0.1)
                    .range(10.0..=200.0)
                    .suffix(" px"),
            );
            ui.end_row();

            ui.label("Sample value readout").on_hover_text(
                "Show the hovered sample value in the rulers when the horizontal zoom is below \
                 this many samples per pixel. Higher values show it earlier; 0 disables it.",
            );
            ui.add(
                egui::DragValue::new(&mut config.sample_value_ruler_max_samples_per_pixel)
                    .speed(0.1)
                    .range(0.0..=10_000.0)
                    .suffix(" samples/px"),
            );
            ui.end_row();
        });
        ui.checkbox(
            &mut config.track.equal_height_layout_by_default,
            "Start with even track heights",
        );
        ui.checkbox(
            &mut config.use_file_colors_for_waveforms,
            "Use file colors for waveforms",
        )
        .on_hover_text(
            "Match waveforms to the color swatches in Files. Diff waveforms keep the theme color.",
        );
        // At least one ruler stays on: the rightmost one holds the Y zoom buttons.
        let only_one = config.show_amplitude_ruler != config.show_db_ruler;
        let last_on = "At least one ruler stays on: it holds the Y zoom buttons (r, a)";
        ui.add_enabled(
            !(only_one && config.show_amplitude_ruler),
            egui::Checkbox::new(&mut config.show_amplitude_ruler, "Show amplitude ruler"),
        )
        .on_disabled_hover_text(last_on);
        ui.add_enabled(
            !(only_one && config.show_db_ruler),
            egui::Checkbox::new(&mut config.show_db_ruler, "Show dB ruler"),
        )
        .on_disabled_hover_text(last_on);
        ui.checkbox(
            &mut config.round_minmax_waveform_to_pixel_center,
            "Round zoomed-out waveform columns",
        );
    });

    section(ui, "Display", |ui| {
        grid("display_grid", 2).show(ui, |ui| {
            ui.label("Value skew").on_hover_text(
                "Stretch the value axis around zero, so quiet parts of the waveform get more room.",
            );
            ui.add(
                egui::Slider::new(
                    &mut config.value_display_scale.skew_factor,
                    0.0..=model::ruler::ValueDisplayScale::MAX_SKEW_FACTOR,
                )
                .step_by(0.01)
                .show_value(true),
            );
            ui.end_row();
        });
    });

    section(ui, "Processing", |ui| {
        grid("processing_grid", 2).show(ui, |ui| {
            ui.label("Default block size");
            ui.add(
                egui::DragValue::new(&mut config.blocks.default_size)
                    .speed(1.0)
                    .range(1..=u64::MAX)
                    .suffix(" samples"),
            )
            .on_hover_text("Block size used when the app next starts");
            ui.end_row();

            ui.label("Block grid min spacing");
            ui.add(
                egui::DragValue::new(&mut config.blocks.grid_min_spacing_px)
                    .speed(1.0)
                    .range(1.0..=1000.0)
                    .suffix(" px"),
            );
            ui.end_row();
        });
    });

    section(ui, "Logging", |ui| {
        grid("logging_grid", 2).show(ui, |ui| {
            ui.label("Log level");
            log_level_combo(ui, &mut config.log_level);
            ui.end_row();
        });
    });
}

/// What the log level means and when to change it.
pub const LOG_LEVEL_HELP: &str =
    "Which messages are recorded, in the terminal and the Tracing window.

• Error, Warn: problems only (default Warn)
• Info: also what the app is doing
• Debug, Trace: very detailed, for tracking down bugs

The level buttons in the log only filter what was recorded.";

/// The log level setting, greyed out (saying why) when the command line or environment set the
/// level for this run. Used in the settings and in the Tracing window.
pub fn log_level_combo(ui: &mut egui::Ui, level: &mut crate::log::LogLevel) {
    use strum::IntoEnumIterator;
    let overridden = crate::log::level_override();
    ui.add_enabled_ui(overridden.is_none(), |ui| {
        egui::ComboBox::from_id_salt("log_level")
            .selected_text(level.label())
            .show_ui(ui, |ui| {
                for option in crate::log::LogLevel::iter() {
                    ui.selectable_value(level, option, option.label());
                }
            })
            .response
            .on_hover_text(LOG_LEVEL_HELP)
            .on_disabled_hover_text("Set for this run on the command line or environment.");
    });
    if let Some(source) = overridden {
        ui.weak(format!("(overridden by {source})"));
    }
}

pub fn show_playback(ui: &mut egui::Ui, config: &mut model::Config) {
    use crate::playback::{
        PlaybackConfig,
        downmix::{LfeDownmix, MonoTarget},
    };
    section(ui, "Playback", |ui| {
        use crate::model::shortcuts::ShortcutAction;
        let keys = |back, forward| {
            let hint = |action| super::util::shortcut_hint(ui.ctx(), &config.shortcuts, action);
            format!("{}{}", hint(back), hint(forward))
        };
        let seek_keys = keys(ShortcutAction::SeekBack, ShortcutAction::SeekForward);
        let other_seek_keys = keys(
            ShortcutAction::SeekBackOther,
            ShortcutAction::SeekForwardOther,
        );
        let playback = &mut config.playback;
        grid("playback_settings_grid", 2).show(ui, |ui| {
            ui.label("Fade").on_hover_text(
                "Fade in and out at start, stop, seek and loop points, to avoid clicks.",
            );
            ui.add(
                egui::DragValue::new(&mut playback.fade_ms)
                    .speed(0.5)
                    .range(0.0..=PlaybackConfig::MAX_FADE_MS)
                    .suffix(" ms"),
            )
            .on_hover_text("0 switches instantly (clicks). Applies from the next play.");
            ui.end_row();

            ui.label("Mono plays on")
                .on_hover_text("Tracks with the Mono role, and tracks without a role.");
            let label = |target: MonoTarget| match target {
                MonoTarget::LeftRight => "L and R",
                MonoTarget::CenterWhenAvailable => "C when the output has one",
            };
            egui::ComboBox::from_id_salt("playback_mono_target")
                .selected_text(label(playback.mono))
                .show_ui(ui, |ui| {
                    for target in [MonoTarget::LeftRight, MonoTarget::CenterWhenAvailable] {
                        ui.selectable_value(&mut playback.mono, target, label(target));
                    }
                });
            ui.end_row();

            ui.label("LFE in the downmix").on_hover_text(
                "LFE (and LFE2) channels in the downmix, when the output has no LFE.",
            );
            let label = |lfe: LfeDownmix| match lfe {
                LfeDownmix::MinusThreeDb => "-3 dB to L and R",
                LfeDownmix::LeftOut => "Left out",
            };
            egui::ComboBox::from_id_salt("playback_lfe")
                .selected_text(label(playback.lfe))
                .show_ui(ui, |ui| {
                    for lfe in [LfeDownmix::MinusThreeDb, LfeDownmix::LeftOut] {
                        ui.selectable_value(&mut playback.lfe, lfe, label(lfe));
                    }
                });
            ui.end_row();

            ui.label("View");
            ui.checkbox(&mut playback.follow_playhead, "Follow playhead")
                .on_hover_text("Page the view along when the playhead leaves it.");
            ui.end_row();

            ui.label("Click while playing");
            ui.checkbox(&mut playback.click_jumps, "Jumps there")
                .on_hover_text(
                    "On: a click on a waveform moves the playhead there and plays on. Off: it \
                     only sets the play cursor, where the next play starts.",
                );
            ui.end_row();

            ui.label("Pause");
            ui.checkbox(&mut playback.pause_moves_cursor, "Moves the play cursor")
                .on_hover_text(
                    "On: play resumes where it paused. Off: the cursor stays where play \
                         started, so play/pause/play repeats the same part.",
                );
            ui.end_row();

            ui.label("Seek step")
                .on_hover_text(format!("How far Seek Back / Forward move{seek_keys}."));
            seek_step_ui(ui, "seek_step", &mut playback.seek_step);
            ui.end_row();

            ui.label("Other seek step").on_hover_text(format!(
                "How far Seek Back / Forward, Other Step move{other_seek_keys}."
            ));
            seek_step_ui(ui, "seek_step_other", &mut playback.seek_step_other);
            ui.end_row();

            ui.label("Selection");
            ui.checkbox(&mut playback.stop_at_selection_end, "Stop at its end")
                .on_hover_text(
                    "With loop off, playback started inside the selection stops at its end. \
                     Off: it plays on to the end of the file.",
                );
            ui.end_row();
        });
    });
}

/// A seek step: an amount and its unit. Percent: of the length of all files; samples: at the
/// rate most visible tracks have.
fn seek_step_ui(ui: &mut egui::Ui, id: &str, step: &mut crate::playback::SeekStep) {
    use crate::playback::SeekUnit;
    ui.horizontal(|ui| {
        let (speed, decimals) = match step.unit {
            SeekUnit::Percent => (0.1, 1),
            SeekUnit::Seconds => (0.01, 3),
            SeekUnit::Samples => (1.0, 0),
        };
        ui.add(
            egui::DragValue::new(&mut step.amount)
                .speed(speed)
                .range(0.0..=f64::MAX)
                .fixed_decimals(decimals),
        );
        egui::ComboBox::from_id_salt(id)
            .selected_text(step.unit.label())
            .show_ui(ui, |ui| {
                for unit in SeekUnit::ALL {
                    ui.selectable_value(&mut step.unit, unit, unit.label());
                }
            });
    })
    .response
    .on_hover_text(
        "%: of the length of all files. samples: at the sample rate most visible tracks have.",
    );
}

pub fn show_spectrogram(ui: &mut egui::Ui, config: &mut model::Config) {
    use crate::audio::{
        spectrogram::{FrequencyScale, Settings},
        stft::{self, Window},
    };
    section(ui, "Spectrogram", |ui| {
        let settings = &mut config.spectrogram;
        grid("spectrogram_grid", 2).show(ui, |ui| {
            ui.label("FFT size")
                .on_hover_text("Samples per column. Larger: finer in frequency, coarser in time.");
            let sizes = std::iter::successors(Some(stft::MIN_SIZE), |size| Some(size * 2))
                .take_while(|&size| size <= stft::MAX_SIZE);
            let current = settings.fft_size();
            egui::ComboBox::from_id_salt("spectrogram_fft_size")
                .selected_text(current.to_string())
                .show_ui(ui, |ui| {
                    for size in sizes {
                        ui.selectable_value(&mut settings.fft_size, size, size.to_string());
                    }
                });
            ui.end_row();

            ui.label("Window")
                .on_hover_text("The window each column's samples are weighted with.");
            egui::ComboBox::from_id_salt("spectrogram_window")
                .selected_text(settings.window.label())
                .show_ui(ui, |ui| {
                    for window in Window::ALL {
                        ui.selectable_value(&mut settings.window, window, window.label());
                    }
                });
            ui.end_row();

            ui.label("Frequency scale").on_hover_text(
                "Log: 20 Hz at the bottom, every octave equally high. Linear: 0 Hz at the bottom.",
            );
            egui::ComboBox::from_id_salt("spectrogram_frequency_scale")
                .selected_text(settings.frequency_scale.label())
                .show_ui(ui, |ui| {
                    for scale in [FrequencyScale::Log, FrequencyScale::Linear] {
                        ui.selectable_value(&mut settings.frequency_scale, scale, scale.label());
                    }
                });
            ui.end_row();

            ui.label("dB floor")
                .on_hover_text("The level shown darkest; anything lower looks the same.");
            ui.add(
                egui::DragValue::new(&mut settings.db_floor)
                    .speed(0.5)
                    .range(stft::MIN_DB..=settings.db_ceiling - 1.0)
                    .suffix(" dBFS"),
            );
            ui.end_row();

            ui.label("dB ceiling")
                .on_hover_text("The level shown lightest; anything higher looks the same.");
            ui.add(
                egui::DragValue::new(&mut settings.db_ceiling)
                    .speed(0.5)
                    .range(settings.db_floor + 1.0..=MAX_DB_CEILING)
                    .suffix(" dBFS"),
            );
            ui.end_row();
        });
        if ui.button("Reset spectrogram settings").clicked() {
            *settings = Settings::default();
        }
    });
}

/// Highest dB ceiling: float files can go above full scale.
const MAX_DB_CEILING: f32 = 24.0;

pub fn show_shortcuts(ui: &mut egui::Ui, config: &mut model::Config) {
    section(ui, "Shortcuts", |ui| {
        grid("shortcuts_grid", 2).show(ui, |ui| {
            for binding in &config.shortcuts.bindings {
                ui.label(binding.action.label());
                ui.monospace(binding.formatted(ui.ctx()));
                ui.end_row();
            }
        });
    });
    if ui.button("Reset shortcuts").clicked() {
        config.reset_shortcuts_to_default();
    }
}
