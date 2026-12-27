//! Compose the application panels and coordinate each egui frame.
//!
//! This module receives picker results and background notifications, draws the workspace,
//! and dispatches queued model actions after drawing. Individual panels live in submodules;
//! platform-specific input handling stays here so the native and browser views share a model.

mod audio_settings;
pub mod channel_interpretation;
pub mod config;
pub mod db_ruler;
pub mod diff_pairing;
mod downmix;
pub mod drop_choice;
pub mod file;
mod file_loader;
pub mod fps;
mod frequency_axis;
pub mod grid;
pub mod groups;
pub mod jobs;
mod mute_solo;
mod overview;
pub mod perf;
pub mod ruler;
pub mod selection_info;
mod spectrum;
pub mod track;
pub mod track_sidebar_header;
pub mod tracks_panel;
mod transport;
pub mod util;
pub mod value_ruler2;

use crate::model::{
    Action,
    hover_info::HoverInfoE,
    shortcuts::{self, ShortcutAction},
};
use crate::{log::TracingCollector, model, wav};
use anyhow::Result;
use egui;
use std::sync::mpsc::{Receiver, Sender};

const TOP_TOOL_BAR_HEIGHT: f32 = 50.0;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const GIT_HASH: &str = env!("WAVALYZE_GIT_HASH");
const BUILD_DATE: &str = env!("WAVALYZE_BUILD_DATE");

/// Which tab the left side panel currently shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum LeftPanelTab {
    #[default]
    Files,
    Tracks,
    Groups,
}

/// Which tab the right side panel currently shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RightPanelTab {
    #[default]
    Settings,
    Info,
    Profile,
}

/// UI coordinator owning the workspace model and presentation-only state such as active tabs.
/// It bridges platform input and background messages into the shared frame/action lifecycle.
#[derive(Debug)]
pub struct View {
    model: model::Model,
    fps: fps::Fps,
    perf_capture: perf::PerfCapture,
    picker_tx: Sender<file_loader::PickerMessage>,
    picker_rx: Receiver<file_loader::PickerMessage>,
    picker_pending: usize,
    show_tracing_window: bool,
    tracing_collector: TracingCollector,
    left_panel_tab: LeftPanelTab,
    right_panel_tab: RightPanelTab,
    settings_tab: config::SettingsTab,
    audio_devices: Option<audio_settings::DeviceCache>,
    downmix_window: downmix::DownmixWindow,
    spectrum_window: spectrum::SpectrumWindow,
}

impl View {
    pub fn new(model: model::Model, tracing_collector: TracingCollector) -> Self {
        let (picker_tx, picker_rx) = std::sync::mpsc::channel();
        Self {
            model,
            fps: fps::Fps::new(100),
            perf_capture: perf::PerfCapture::default(),
            picker_tx,
            picker_rx,
            picker_pending: 0,
            show_tracing_window: false,
            tracing_collector,
            left_panel_tab: LeftPanelTab::default(),
            right_panel_tab: RightPanelTab::default(),
            settings_tab: config::SettingsTab::default(),
            audio_devices: None,
            downmix_window: downmix::DownmixWindow::default(),
            spectrum_window: spectrum::SpectrumWindow::default(),
        }
    }

    /// Draw ui, and measure frame time
    pub fn ui_measured(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.fps.start_frame();
        self.ui(ctx, frame);
        self.fps.end_frame();
    }

    /// Draw ui and handle interactions
    pub fn ui(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(not(target_arch = "wasm32"))]
        self.model.files.poll_changes(
            ctx,
            self.model.job_mgr.pending() > 0 || !self.model.actions.is_empty(),
        );
        self.drain_picker_results(ctx);
        if self.picker_pending > 0 {
            ctx.request_repaint();
        }

        if self.model.drain_job_events() {
            ctx.request_repaint();
        }
        if self.model.drain_action_messages() {
            ctx.request_repaint();
        }
        // Finished spectrogram images; the worker wakes the UI when one is done.
        self.model.drain_spectrograms(ctx);
        self.model.drain_spectra(ctx);
        self.model.playback.collect_garbage();
        crate::log::set_level(self.model.user_config.log_level);
        if let Some(wait) = self.model.save_config_if_due() {
            ctx.request_repaint_after(wait);
        }
        self.model.sync_output();
        if self.model.follow_playhead() {
            ctx.request_repaint();
        }
        if self.model.job_mgr.pending() > 0 {
            ctx.request_repaint();
        }

        // Clear hover by default; hover interactions in this frame can override it.
        // TODO: move to ruler + tracks
        self.model
            .actions
            .push(Action::SetHoverInfo(HoverInfoE::NotHovered));
        if shortcuts::dispatch_shortcuts(
            ctx,
            &self.model.transport,
            &self.model.user_config.shortcuts,
            &mut self.model.actions,
        ) {
            self.start_file_picker();
        }

        // NOTE: order of panels is important
        self.ui_top_panel_menu_bar(ctx);
        if self.model.user_config.view.show_right_panel {
            self.ui_right_side_panel(ctx);
        }
        self.ui_left_side_panel(ctx);
        self.ui_bottom_panel(ctx);

        // central_panel should always come last
        if let Err(e) = self.ui_central_panel(ctx) {
            tracing::error!("Error drawing central panel");
            tracing::error!("{:#?}", e);
            tracing::error!("{}", e.backtrace());
        }

        // Render globally: pending diff may come from either sidebar or central-panel drops.
        tracks_panel::show_diff_menu(ctx, &mut self.model);

        self.ui_loading_modal(ctx);
        diff_pairing::ui_modal(ctx, &mut self.model);
        drop_choice::ui_modal(ctx, &mut self.model);
        self.downmix_window.ui(ctx, &mut self.model);
        self.spectrum_window.ui(ctx, &mut self.model);
        self.ui_tracing_window(ctx);

        let had_dropped_files = self.handle_drag_and_drop_into_app(ctx);

        // Process all actions created by the UI (and background jobs).
        // We don't stop the program when something fails, like opening a wav file.
        // They change the model after drawing: draw once more to show the result.
        if !self.model.actions.is_empty() {
            ctx.request_repaint();
        }
        if let Err(e) = self.model.process_actions() {
            tracing::error!("Error processing actions");
            tracing::error!("{:#?}", e);
            tracing::error!("{}", e.backtrace());
        }
        if self.model.job_mgr.pending() > 0 {
            ctx.request_repaint();
        }
    }

    fn ui_bottom_panel(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("bottom_panel")
            .resizable(false)
            .min_height(0.0)
            .show(ctx, |ui| {
                let mut config = self.model.user_config.clone();
                ui.horizontal(|ui| {
                    selection_info::ui_selection_info_toolbar(
                        ui,
                        &mut config,
                        self.model.tracks.selection_info,
                        self.model.block_size,
                        &mut self.model.actions,
                        |sample_ix| self.model.tracks.sample_ix_to_screen_x(sample_ix),
                        &mut self.spectrum_window.open,
                    );
                    ui.group(|ui| {
                        let mut blocks_enabled = config.blocks.enabled;
                        if ui.checkbox(&mut blocks_enabled, "Block size").changed() {
                            config.set_blocks_enabled(blocks_enabled);
                        }
                        let mut block_size = self.model.block_size;
                        if ui
                            .add_enabled(
                                config.blocks.enabled,
                                egui::DragValue::new(&mut block_size)
                                    .speed(1.0)
                                    .range(1..=u64::MAX)
                                    .suffix(" samples"),
                            )
                            .changed()
                        {
                            self.model.actions.push(Action::SetBlockSize(block_size));
                        }
                        if config.blocks.enabled {
                            ui.checkbox(&mut config.blocks.show_grid, "Block grid");
                        }
                    });
                });
                push_config_change(&mut self.model, &config);
            });
    }

    fn ui_right_side_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("right_panel")
            .resizable(true)
            .default_width(150.0)
            .width_range(80.0..=ctx.available_rect().width() / 1.5)
            .show(ctx, |ui| {
                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.right_panel_tab,
                        RightPanelTab::Settings,
                        "Settings",
                    );
                    ui.selectable_value(&mut self.right_panel_tab, RightPanelTab::Info, "Info");
                    ui.selectable_value(
                        &mut self.right_panel_tab,
                        RightPanelTab::Profile,
                        "Profile",
                    );
                });
                ui.separator();
                if self.right_panel_tab == RightPanelTab::Settings {
                    let mut config = self.model.user_config.clone();
                    config::show_tab_bar(ui, &mut config, &mut self.settings_tab);
                    push_config_change(&mut self.model, &config);
                }
                // Both directions: long content (e.g. device names) scrolls instead of widening
                // the panel.
                egui::ScrollArea::both().show(ui, |ui| match self.right_panel_tab {
                    RightPanelTab::Settings => {
                        let mut config = self.model.user_config.clone();
                        match self.settings_tab {
                            config::SettingsTab::General => config::show_general(ui, &mut config),
                            config::SettingsTab::Playback => {
                                config::show_playback(ui, &mut config);
                                if ui
                                    .button("Downmix matrix…")
                                    .on_hover_text(
                                        "Gains from each input role to each output, for the \
                                         current output layout.",
                                    )
                                    .clicked()
                                {
                                    self.downmix_window.open = true;
                                }
                                if audio_settings::ui(
                                    ui,
                                    &mut self.model,
                                    &mut config,
                                    &mut self.audio_devices,
                                ) {
                                    self.downmix_window.open = true;
                                }
                            }
                            config::SettingsTab::Spectrogram => {
                                config::show_spectrogram(ui, &mut config)
                            }
                            config::SettingsTab::Shortcuts => {
                                config::show_shortcuts(ui, &mut config)
                            }
                        }
                        push_config_change(&mut self.model, &config);
                    }
                    RightPanelTab::Info => {
                        self.fps.ui(ui);
                        ui.add_space(5.0);
                        jobs::ui_panel(ui, &mut self.model);
                        ui.add_space(5.0);
                        ruler::ui_ruler_info_panel(ui, &self.model.tracks);
                        ui.add_space(5.0);
                        ruler::ui_hover_info_panel2(ui, &self.model.tracks.hover_info);
                        selection_info::ui_selection_info_side_panel(
                            ui,
                            &mut self.model.tracks.selection_info,
                        );
                    }
                    RightPanelTab::Profile => self.perf_capture.ui(ui),
                });
            });
    }

    fn ui_left_side_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("left_panel")
            .resizable(true)
            .default_width(250.0)
            .width_range(100.0..=ctx.available_rect().width() * 0.8)
            // .width_range(100.0..=500.0)
            .show(ctx, |ui| {
                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.left_panel_tab, LeftPanelTab::Files, "Files");
                    ui.selectable_value(&mut self.left_panel_tab, LeftPanelTab::Tracks, "Tracks");
                    ui.selectable_value(&mut self.left_panel_tab, LeftPanelTab::Groups, "Groups");
                });
                ui.separator();
                match self.left_panel_tab {
                    LeftPanelTab::Files => file::ui(ui, &mut self.model),
                    LeftPanelTab::Tracks => tracks_panel::ui(ui, &mut self.model),
                    LeftPanelTab::Groups => groups::ui(ui, &mut self.model),
                }
            });
    }

    /// Handle drag-and-drop wav files
    /// TODO: use actions
    fn handle_drag_and_drop_into_app(&mut self, ctx: &egui::Context) -> bool {
        let target = file::take_external_drop_target(ctx);
        let mut had_dropped_files = false;
        let mut dropped_bytes = Vec::new();
        #[cfg(not(target_arch = "wasm32"))]
        let mut dropped_paths = Vec::new();
        ctx.input(|i| {
            for file in &i.raw.dropped_files {
                had_dropped_files = true;
                if cfg!(target_arch = "wasm32") || file.path.is_none() {
                    if let Some(bytes) = &file.bytes {
                        let name = if file.name.is_empty() {
                            None
                        } else {
                            Some(file.name.clone())
                        };
                        let is_wav_by_name = name
                            .as_deref()
                            .map(|name| name.to_lowercase().ends_with(".wav"))
                            .unwrap_or(false);
                        let is_wav_by_header = bytes.len() >= 12
                            && &bytes[0..4] == b"RIFF"
                            && &bytes[8..12] == b"WAVE";
                        if is_wav_by_name || is_wav_by_header {
                            let label = name.clone().or_else(|| Some("dropped.wav".to_string()));
                            dropped_bytes.push(wav::ReadConfigBytes::new(label, bytes.to_vec()));
                        }
                    }
                } else if let Some(path) = &file.path
                    && path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
                {
                    #[cfg(not(target_arch = "wasm32"))]
                    dropped_paths.push(path.clone());
                }
            }
        });
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(target) = target
            && dropped_paths.len() == 1
            && dropped_bytes.is_empty()
        {
            self.model.actions.push(Action::OpenDroppedFileForDiff {
                target,
                input: model::jobs::load_wav::WavLoadInput::Path(wav::ReadConfig::new(
                    dropped_paths.remove(0),
                )),
            });
            ctx.request_repaint();
            return had_dropped_files;
        }
        if let Some(target) = target
            && dropped_bytes.len() == 1
        {
            #[cfg(not(target_arch = "wasm32"))]
            let no_paths = dropped_paths.is_empty();
            #[cfg(target_arch = "wasm32")]
            let no_paths = true;
            if no_paths {
                self.model.actions.push(Action::OpenDroppedFileForDiff {
                    target,
                    input: model::jobs::load_wav::WavLoadInput::Bytes(dropped_bytes.remove(0)),
                });
                ctx.request_repaint();
                return had_dropped_files;
            }
        }
        if !dropped_bytes.is_empty() {
            self.model
                .actions
                .push(Action::OpenFilesBytes(dropped_bytes));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let [path_a, path_b] = dropped_paths.as_slice() {
            // Exactly two files dropped: ask whether to diff them or load both (diff is native-only).
            self.model.pending_drop_choice = Some(crate::model::pending_drop::PendingDropChoice {
                path_a: path_a.clone(),
                path_b: path_b.clone(),
            });
            ctx.request_repaint();
        } else if !dropped_paths.is_empty() {
            self.picker_pending = self.picker_pending.saturating_add(1);
            file_loader::load_paths(dropped_paths, self.picker_tx.clone());
            ctx.request_repaint();
        }
        had_dropped_files
    }

    fn ui_top_panel_menu_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top_panel_menu_bar").show(ctx, |ui| {
            // The top panel is often a good place for a menu bar:

            egui::menu::bar(ui, |ui| {
                let is_web = cfg!(target_arch = "wasm32");
                ui.menu_button("File", |ui| {
                    let open_shortcut = self
                        .model
                        .user_config
                        .shortcuts
                        .binding_for(shortcuts::ShortcutAction::OpenWavFiles)
                        .map(|binding| binding.formatted(ctx))
                        .unwrap_or_default();
                    if ui
                        .add(
                            egui::Button::new("Open wav files...")
                                .shortcut_text(open_shortcut),
                        )
                        .clicked()
                    {
                        self.start_file_picker();
                    }
                    let close_all_shortcut = self
                        .model
                        .user_config
                        .shortcuts
                        .binding_for(shortcuts::ShortcutAction::CloseAll)
                        .map(|binding| binding.formatted(ctx))
                        .unwrap_or_default();
                    if ui
                        .add(egui::Button::new("Close All").shortcut_text(close_all_shortcut))
                        .clicked()
                    {
                        self.model.actions.push(Action::CloseAll);
                        ui.close_menu();
                    }
                    if !is_web {
                        // egui handles quitting itself; show its active bindings so the
                        // label follows the platform and any future egui configuration.
                        let quit_shortcuts = ctx.options(|options| options.quit_shortcuts.clone());
                        let quit_shortcut_text = quit_shortcuts
                            .iter()
                            .map(|shortcut| ctx.format_shortcut(shortcut))
                            .collect::<Vec<_>>()
                            .join(" / ");
                        if ui
                            .add(egui::Button::new("Quit").shortcut_text(quit_shortcut_text))
                            .clicked()
                        {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                });
                ui.add_space(16.0);

                ui.menu_button("View", |ui| {
                    let mut config = self.model.user_config.clone();
                    if ui
                        .checkbox(&mut config.view.show_right_panel, "Right panel")
                        .clicked()
                    {
                        push_config_change(&mut self.model, &config);
                        ui.close_menu();
                    }
                    if ui.button("Downmix matrix…").clicked() {
                        self.downmix_window.open = true;
                        ui.close_menu();
                    }
                    if ui
                        .checkbox(&mut self.spectrum_window.open, "Spectrum")
                        .on_hover_text(SPECTRUM_HELP)
                        .clicked()
                    {
                        ui.close_menu();
                    }
                    ui.menu_button("Theme", egui::widgets::global_theme_preference_buttons);
                });
                ui.add_space(16.0);

                ui.menu_button("Track", |ui| {
                    let selected: Vec<_> = self
                        .model
                        .tracks
                        .tracks_order
                        .iter()
                        .copied()
                        .filter(|track_id| {
                            self.model.tracks.track_selection.is_selected(*track_id)
                        })
                        .collect();
                    if let [track_a, track_b] = selected.as_slice()
                        && ui
                            .button("Diff selected...")
                            .on_hover_text(
                                "Diff selected tracks. You can also drag one track onto another to diff them.",
                            )
                            .clicked()
                    {
                        self.model.actions.push(Action::DiffTracks {
                            dragged: *track_a,
                            dropped_on: *track_b,
                        });
                        ui.close_menu();
                    }
                });
                ui.add_space(16.0);

                ui.menu_button("Help", |ui| {
                    ui.heading("Wavalyze");
                    ui.label(format!("Version {APP_VERSION}"));
                    ui.label(format!("Commit {GIT_HASH}"));
                    ui.label(format!("Build date {BUILD_DATE} (UTC)"));
                    ui.separator();
                    ui.menu_button("Debug", |ui| {
                        if ui
                            .checkbox(&mut self.show_tracing_window, "Tracing")
                            .clicked()
                        {
                            ui.close_menu();
                        }
                    });
                });
                ui.add_space(16.0);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let show = self.model.user_config.view.show_right_panel;
                    let label = if show { ">" } else { "<" };
                    if ui
                        .button(label)
                        .on_hover_text(if show {
                            "Hide right panel"
                        } else {
                            "Show right panel"
                        })
                        .clicked()
                    {
                        let mut config = self.model.user_config.clone();
                        config.view.show_right_panel = !show;
                        push_config_change(&mut self.model, &config);
                    }
                });
            });
        });
    }

    fn ui_tracing_window(&mut self, ctx: &egui::Context) {
        if !self.show_tracing_window {
            return;
        }

        ctx.request_repaint();

        egui::Window::new("Tracing")
            .default_size([880.0, 420.0])
            .open(&mut self.show_tracing_window)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Log level");
                    let mut config = self.model.user_config.clone();
                    config::log_level_combo(ui, &mut config.log_level);
                    push_config_change(&mut self.model, &config);
                    ui.label("ℹ").on_hover_text(config::LOG_LEVEL_HELP);
                });
                ui.separator();
                ui.add(egui_tracing::Logs::new(self.tracing_collector.clone()));
            });
    }

    fn ui_top_panel_tool_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            let keys = |action| util::shortcut_hint(ctx, &self.model.user_config.shortcuts, action);
            if ui
                .button("show full x")
                .on_hover_text(format!(
                    "Zoom time out so the longest track fills the width{}",
                    keys(ShortcutAction::ZoomToFull)
                ))
                .clicked()
            {
                self.model.actions.push(Action::ZoomToFull);
            }
            if ui
                .button("reset all y")
                .on_hover_text(format!(
                    "Reset the sample value range of all tracks to full scale, the value skew \
                     to 0, and the spectrograms to all frequencies{}",
                    keys(ShortcutAction::RecenterYAll)
                ))
                .clicked()
            {
                self.model.actions.push(Action::RecenterYAll);
            }
            {
                let mut equal_height_layout = self.model.tracks.equal_height_layout;
                if ui
                    .checkbox(&mut equal_height_layout, "even track heights")
                    .on_hover_text(format!(
                        "Visible tracks share the height equally and keep filling it when the \
                         window resizes. Off: each track keeps its own height. The key turns it \
                         on{}",
                        keys(ShortcutAction::FillScreenHeight)
                    ))
                    .changed()
                {
                    self.model
                        .actions
                        .push(Action::SetEqualHeightLayout(equal_height_layout));
                }
            }
            if cfg!(target_arch = "wasm32")
                && ui
                    .button("load demo")
                    .on_hover_text("Load a demo WAV file")
                    .clicked()
            {
                self.model.actions.push(Action::LoadDemo);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.style_mut().spacing.window_margin = egui::Margin::same(4);
                if ui
                    .button("close all x")
                    .on_hover_text(format!(
                        "Close all files and tracks{}",
                        util::shortcut_hint(
                            ctx,
                            &self.model.user_config.shortcuts,
                            ShortcutAction::CloseAll
                        )
                    ))
                    .clicked()
                {
                    // × ✖ ❌ 🗑️
                    // if ui.button("✖").clicked() {
                    self.model.actions.push(Action::CloseAll);
                    // model.actions.push(Action::RemoveTrack(track_id));
                }
            });
        });
    }

    fn ui_tracks(&mut self, ui: &mut egui::Ui) -> Result<()> {
        let model = &mut self.model;

        // render view tracks in specified order
        {
            for track_ix in 0..model.tracks.tracks_order.len() {
                let track_id = model.tracks.tracks_order[track_ix];
                if model
                    .tracks
                    .get_track(track_id)
                    .is_none_or(|track| !track.visible)
                {
                    continue;
                }
                ui.style_mut().spacing.item_spacing = egui::vec2(0.0, 0.0);
                crate::view::track::ui(ui, model, track_id)?;
            }
        }
        Ok(())
    }

    fn ui_central_panel(&mut self, ctx: &egui::Context) -> Result<()> {
        egui::CentralPanel::default().show(ctx, |ui| {
            let top_width = ui.available_width().max(0.0);
            ui.allocate_ui([top_width, TOP_TOOL_BAR_HEIGHT].into(), |ui| {
                ui.horizontal(|ui| transport::ui(ui, &mut self.model));
            });
            ui.separator();
            ui.allocate_ui([top_width, TOP_TOOL_BAR_HEIGHT].into(), |ui| {
                self.ui_top_panel_tool_bar(ui, ctx);
                // ui.painter().rect(ui.min_rect().shrink(1.0), 0.0, egui::Color32::TRANSPARENT, egui::Stroke::new(1.0, egui::Color32::LIGHT_BLUE));
                // ui.separator();
            });

            let ruler_row_width = ui.available_width().max(0.0);
            ui.allocate_ui(
                [ruler_row_width, ruler::height(&self.model.user_config)].into(),
                |ui| {
                    let size = ui.available_size();
                    let size = egui::vec2(size.x.max(0.0), size.y.max(0.0));
                    ui.set_min_size(size);

                    // Split this row at the same boundary used by every track: shared track controls
                    // on the left, and the overview/time ruler over the waveform area on the right.
                    let row_rect = ui.min_rect();
                    let columns = track::layout::TrackColumns::new(
                        row_rect,
                        self.model.user_config.effective_tracks_width_info(),
                    );

                    track_sidebar_header::ui(ui, &mut self.model, columns.sidebar);
                    let _ = ruler::ui(ui, &mut self.model, columns.content);
                },
            );
            // self.ui_top_panel_tool_bar(ui, ctx);

            // ruler::ui(ui, &self.model);
            // let _ = ruler::ui(ui, &mut self.model);
            egui::ScrollArea::vertical().show(ui, |ui| {
                let size = ui.available_size();
                let size = egui::vec2(size.x.max(0.0), (size.y - 1.0).max(0.0));
                self.model.tracks.available_height = size.y;
                if self.model.tracks.equal_height_layout {
                    let min_height = self.model.user_config.track.min_height;
                    if let Err(error) = self.model.tracks.fill_screen_height(min_height) {
                        tracing::warn!(?error, "failed to update equal track heights");
                    }
                }
                ui.allocate_ui(size, |ui| {
                    ui.set_min_width(size.x.max(0.0));

                    // let resp = ui.allocate_exact_size(egui::vec2(ui.available_width(), ui.available_height() - 20.0), egui::Sense::hover());
                    let _ = self.ui_tracks(ui);

                    // util::debug_rect_text(ui, ui.min_rect().shrink(1.0), egui::Color32::LIGHT_GREEN, "tracks");
                });
            });
        });

        Ok(())
    }

    /// Modal-as-policy: view-layer decision to surface active LoadWav jobs as a foreground modal.
    /// The data layer (`JobProgress`) is generic — if/when this UX is replaced (e.g., with a
    /// status-bar indicator), this whole function can be deleted without touching `jobs/`.
    fn ui_loading_modal(&mut self, ctx: &egui::Context) {
        let Some(job) = self
            .model
            .job_mgr
            .jobs()
            .find(|job| job.kind == model::jobs::JobKind::LoadWav)
        else {
            return;
        };
        let p = &job.progress;
        let stage_value = if p.stage_total > 0 {
            (p.stage_current as f32 / p.stage_total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let overall_value = p.overall_fraction.clamp(0.0, 1.0);
        egui::Window::new("Loading")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(format!("Loading {}…", job.label));
                ui.label(format!("Stage: {}", p.stage_name));
                ui.add(egui::ProgressBar::new(stage_value).show_percentage());
                ui.add(egui::ProgressBar::new(overall_value).text("overall"));
            });
    }

    pub fn model(&self) -> &model::Model {
        &self.model
    }

    pub fn model_mut(&mut self) -> &mut model::Model {
        &mut self.model
    }

    fn drain_picker_results(&mut self, ctx: &egui::Context) {
        let mut had_results = false;
        loop {
            match self.picker_rx.try_recv() {
                #[cfg(target_arch = "wasm32")]
                Ok(file_loader::PickerMessage::Files(files)) => {
                    had_results = true;
                    self.picker_pending = self.picker_pending.saturating_sub(1);
                    self.model.actions.push(Action::OpenFilesBytes(files));
                }
                #[cfg(not(target_arch = "wasm32"))]
                Ok(file_loader::PickerMessage::Paths(paths)) => {
                    had_results = true;
                    self.picker_pending = self.picker_pending.saturating_sub(1);
                    self.model.actions.push(Action::OpenFilePaths(
                        paths.into_iter().map(crate::wav::ReadConfig::new).collect(),
                    ));
                }
                Ok(file_loader::PickerMessage::Cancelled) => {
                    had_results = true;
                    self.picker_pending = self.picker_pending.saturating_sub(1);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    tracing::error!("File picker channel disconnected");
                    break;
                }
            }
        }

        if had_results {
            ctx.request_repaint();
        }
    }

    fn start_file_picker(&mut self) {
        self.picker_pending = self.picker_pending.saturating_add(1);
        file_loader::pick_wav_files(self.picker_tx.clone());
    }

    pub fn enqueue_actions<I>(&mut self, actions: I)
    where
        I: IntoIterator<Item = Action>,
    {
        self.model.actions.extend(actions);
    }
}

#[cfg(test)]
#[path = "file_drop_tests.rs"]
mod file_drop_tests;

/// What the Spectrum window shows, for the buttons that open it.
const SPECTRUM_HELP: &str = "Level against frequency, a curve per track (the selected tracks, or \
     else the visible ones) over the selection, or else the visible range.";

/// Send what differs between `edited`, a copy of the model's config that a view changed, and
/// the model's config, as [`Action::ChangeConfig`]. Nothing when they are equal.
pub(crate) fn push_config_change(model: &mut model::Model, edited: &model::Config) {
    if *edited == model.user_config {
        return;
    }
    match model::config_patch::ConfigPatch::diff(&model.user_config, edited) {
        Ok(patch) if !patch.is_empty() => model.actions.push(Action::ChangeConfig(patch)),
        Ok(_) => {}
        Err(e) => tracing::warn!("Settings change not sent: {e:#}"),
    }
}
