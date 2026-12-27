//! Central-panel track rendering.
//!
//! Builds fixed geometry for one track, renders sidebar/header/waveform/resize components, then
//! registers track-wide drag/drop behavior. UI events enqueue model actions instead of mutating
//! track state directly.

use crate::{
    model::{
        Action, Model, TrackRouting,
        track::{self, TrackId},
        track_selection::TrackSelectionMode,
    },
    view::{db_ruler, grid::KeyValueGrid, value_ruler2},
};
use anyhow::Result;

mod block_grid;
mod canvas;
mod drag_drop;
mod hover;
pub(crate) mod playhead;
// The geometry types are introduced separately from their rendering integration.
#[allow(dead_code)]
pub(super) mod layout;
mod selection;
mod spectrogram;
mod value_overview;
mod waveform;

pub(crate) use hover::{TrackScrollAction, track_scroll_action};
use layout::TrackLayout;

/// Preformatted metadata for the track-header hover popup.
///
/// The header itself is width-constrained and intentionally terse, while the popup can show the
/// full file/channel context in a stable key/value layout.
#[derive(Debug, Clone)]
pub(crate) struct TrackHeaderHoverInfo {
    path: String,
    channel: String,
    nr_channels: String,
    sample_type: String,
    bit_depth: String,
    sample_rate: String,
    nr_samples: String,
    duration: String,
    layout: String,
    downmix: Option<TrackRouting>,
}

impl TrackHeaderHoverInfo {
    fn ui(&self, ui: &mut egui::Ui, track_id: TrackId) {
        ui.heading("Track source");
        ui.separator();

        // Use a per-track grid id so multiple track headers can coexist without sharing egui
        // interaction/layout state.
        let id: u64 = ui.id().with(("track_header_hover_grid", track_id)).value();
        let mut grid = KeyValueGrid::new(id).key_col_width(95.0);
        grid.row("path", self.path.clone());
        grid.row("channel ix", self.channel.clone());
        grid.row("channels", self.nr_channels.clone());
        grid.row("sample type", self.sample_type.clone());
        grid.row("bit depth", self.bit_depth.clone());
        grid.row("sample rate", self.sample_rate.clone());
        grid.row("samples", self.nr_samples.clone());
        grid.row("duration", self.duration.clone());
        grid.row("layout", self.layout.clone());
        grid.show(ui);
        downmix_ui(ui, self.downmix.as_ref(), track_id);
    }
}

/// The "Downmix" section of a track hover: the role the track plays as and its gain on each
/// output.
fn downmix_ui(ui: &mut egui::Ui, routing: Option<&TrackRouting>, track_id: TrackId) {
    let Some(routing) = routing else {
        return;
    };
    ui.add_space(6.0);
    ui.heading("Downmix");
    ui.separator();
    let id: u64 = ui.id().with(("track_downmix_grid", track_id)).value();
    let mut grid = KeyValueGrid::new(id).key_col_width(95.0);
    let plays_as = if routing.mono {
        format!("{} (as mono)", routing.role.short_name())
    } else {
        routing.role.short_name().to_owned()
    };
    grid.row("plays as", plays_as);
    if routing.outputs.is_empty() {
        grid.row("outputs", "none");
    }
    for &(output, role, gain) in &routing.outputs {
        let key = match role {
            Some(role) => format!("output {} {}", output + 1, role.short_name()),
            None => format!("output {}", output + 1),
        };
        let db = 20.0 * gain.log10();
        let value = if db.abs() < 0.05 {
            "0 dB".to_owned()
        } else {
            format!("{db:.1} dB")
        };
        grid.row(key, value);
    }
    grid.show(ui);
    if !routing.stream_open {
        ui.weak(format!(
            "Output not open: for the next play, on {} outputs.",
            routing.nr_outputs
        ));
    }
    if routing.fallback {
        ui.weak("No outputs are labelled L and R: the downmix plays on outputs 1 and 2.");
    }
}

/// One side of a diff track: the file/channel of a source buffer being compared.
#[derive(Debug, Clone)]
pub(crate) struct DiffSourceInfo {
    path: String,
    channel: String,
    sample_rate: String,
    duration: String,
}

impl DiffSourceInfo {
    fn rows(&self, ui: &mut egui::Ui, id: u64) {
        let mut grid = KeyValueGrid::new(id).key_col_width(95.0);
        grid.row("path", self.path.clone());
        grid.row("channel ix", self.channel.clone());
        grid.row("sample rate", self.sample_rate.clone());
        grid.row("duration", self.duration.clone());
        grid.show(ui);
    }
}

/// Hover popup for a diff track: describes both source channels being diffed (A − B).
#[derive(Debug, Clone)]
pub(crate) struct DiffHeaderHoverInfo {
    a: DiffSourceInfo,
    b: DiffSourceInfo,
    downmix: Option<TrackRouting>,
}

impl DiffHeaderHoverInfo {
    fn ui(&self, ui: &mut egui::Ui, track_id: TrackId) {
        ui.heading("Diff sources (A − B)");
        ui.separator();
        ui.strong("A");
        let id_a = ui.id().with(("diff_header_hover_a", track_id)).value();
        self.a.rows(ui, id_a);
        ui.add_space(6.0);
        ui.strong("B");
        let id_b = ui.id().with(("diff_header_hover_b", track_id)).value();
        self.b.rows(ui, id_b);
        downmix_ui(ui, self.downmix.as_ref(), track_id);
    }
}

/// Either kind of track-header hover popup.
pub(crate) enum HeaderHover {
    Single(TrackHeaderHoverInfo),
    Diff(DiffHeaderHoverInfo),
}

impl HeaderHover {
    pub(crate) fn show(&self, ui: &mut egui::Ui, track_id: TrackId) {
        match self {
            HeaderHover::Single(info) => info.ui(ui, track_id),
            HeaderHover::Diff(info) => info.ui(ui, track_id),
        }
    }
}

/// Build the track-header hover popup data for a track, or `None` if the track is neither a
/// known single channel nor a diff. Shared by the central-panel header and the left-panel
/// Tracks list so both show identical metadata.
pub(crate) fn header_hover_info(model: &Model, track_id: TrackId) -> Option<HeaderHover> {
    if let Some((file, channel)) = model.get_file_channel_for_track(track_id) {
        let path = file
            .path
            .as_ref()
            .and_then(|p| p.to_str())
            .unwrap_or("unknown");
        Some(HeaderHover::Single(TrackHeaderHoverInfo {
            path: path.to_string(),
            channel: channel.ch_ix.to_string(),
            nr_channels: file.channels.len().to_string(),
            sample_type: format!("{:?}", file.sample_type),
            bit_depth: file.bit_depth.to_string(),
            sample_rate: format!("{} Hz", file.sample_rate),
            nr_samples: file.nr_samples.to_string(),
            duration: if file.sample_rate == 0 {
                String::from("unknown")
            } else {
                format!("{:.3} s", file.nr_samples as f64 / file.sample_rate as f64)
            },
            layout: file
                .layout
                .as_ref()
                .map(|layout| format!("{layout:?}"))
                .unwrap_or_else(|| String::from("unknown")),
            downmix: model.track_routing(track_id),
        }))
    } else {
        let diff = model
            .tracks
            .get_track(track_id)
            .and_then(|track| track.diff.clone())?;
        Some(HeaderHover::Diff(DiffHeaderHoverInfo {
            a: diff_source_info(model, diff.buffer_id_a),
            b: diff_source_info(model, diff.buffer_id_b),
            downmix: model.track_routing(track_id),
        }))
    }
}

/// File accents in source order; diff tracks can have two source files.
pub(crate) fn accent_colors(model: &Model, track_id: TrackId) -> [Option<egui::Color32>; 2] {
    let Some(track) = model.tracks.get_track(track_id) else {
        return [None, None];
    };
    if let Some(diff) = &track.diff {
        [
            model.files.color_for_buffer(diff.buffer_id_a),
            model.files.color_for_buffer(diff.buffer_id_b),
        ]
    } else {
        [model.files.color_for_buffer(track.buffer_id()), None]
    }
}

/// One-line label for a track, matching the central-panel header text:
/// `"N ID <basename>"` for single tracks, `"Diff"` for diff tracks.
pub(crate) fn track_label(model: &Model, track_id: TrackId) -> String {
    if let Some((file, channel)) = model.get_file_channel_for_track(track_id) {
        let basename = file
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("Demo");
        let role = channel_role(file, channel);
        if role.is_empty() {
            format!("{} {basename}", channel.ch_ix)
        } else {
            format!("{} {role} {basename}", channel.ch_ix)
        }
    } else if model
        .tracks
        .get_track(track_id)
        .is_some_and(|track| track.diff.is_some())
    {
        String::from("Diff")
    } else {
        String::from("track")
    }
}

fn channel_role(file: &crate::wav::file::File, channel: &crate::wav::file::Channel) -> String {
    let short = channel.channel_id.map(|id| id.short_name()).unwrap_or("");
    let padding = file.resolved_channel_interpretation().channels[channel.ch_ix].padding;
    format!("{short}{}", if padding { "*" } else { "" })
}

/// Resolve a source buffer to a [`DiffSourceInfo`], falling back to "unknown" if the file/channel is
/// no longer present (e.g. the source file was closed).
fn diff_source_info(model: &Model, buffer_id: crate::audio::BufferId) -> DiffSourceInfo {
    match model.files.channel_for_buffer(buffer_id) {
        Some((file, channel)) => DiffSourceInfo {
            path: file
                .path
                .as_ref()
                .and_then(|p| p.to_str())
                .unwrap_or("unknown")
                .to_string(),
            channel: channel.ch_ix.to_string(),
            sample_rate: format!("{} Hz", file.sample_rate),
            duration: if file.sample_rate == 0 {
                String::from("unknown")
            } else {
                format!("{:.3} s", file.nr_samples as f64 / file.sample_rate as f64)
            },
        },
        None => DiffSourceInfo {
            path: String::from("unknown"),
            channel: String::from("unknown"),
            sample_rate: String::from("unknown"),
            duration: String::from("unknown"),
        },
    }
}

pub fn ui(ui: &mut egui::Ui, model: &mut Model, track_id: TrackId) -> Result<()> {
    let theme_colors = model.user_config.active_theme_colors(ui.visuals()).clone();
    let min_height = track::min_total_height(&model.user_config.track);
    let width = ui.available_width().max(0.0);
    let sidebar_width = model.user_config.effective_tracks_width_info();
    let height = model
        .tracks
        .get_track_height(track_id)
        .unwrap_or(min_height);
    let height = height.max(0.0);

    // reserves space in the parent ui, moves the parent cursor
    let (track_rect, _) =
        ui.allocate_exact_size(egui::Vec2::new(width, height), egui::Sense::hover());

    // crate::view::util::debug_rect_text(ui, track_rect, egui::Color32::RED, "track_rect");

    let (lanes, lane_split) = model.tracks.get_track(track_id).map_or(
        (track::Lanes::default(), track::Lanes::DEFAULT_SPLIT),
        |track| (track.lanes, track.lane_split),
    );
    let layout = TrackLayout::new(
        track_rect,
        sidebar_width,
        model.user_config.show_amplitude_ruler,
        model.user_config.show_db_ruler,
        lanes,
        lane_split,
    );

    // Components render into geometry derived from `track_rect`; their intrinsic sizes no longer
    // participate in positioning their siblings.
    let mut track_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("track", track_id))
            .max_rect(layout.track),
    );
    track_ui.set_clip_rect(ui.clip_rect().intersect(layout.track));

    let mut sidebar_ui = component_ui(
        &mut track_ui,
        track_id,
        "sidebar",
        layout.columns.sidebar,
        egui::Layout::top_down(egui::Align::Min),
    );
    ui_side(&mut sidebar_ui, model, track_id, &layout);

    let mut header_ui = component_ui(
        &mut track_ui,
        track_id,
        "waveform_header",
        layout.waveform_header,
        egui::Layout::top_down(egui::Align::Min),
    );
    let _ = ui_header(&mut header_ui, model, track_id, layout.waveform_header);

    for (lane, rect, component) in [
        (
            track::Lane::Waveform,
            layout.waveform_canvas,
            "waveform_canvas",
        ),
        (
            track::Lane::Spectrogram,
            layout.spectrogram_canvas,
            "spectrogram_canvas",
        ),
    ] {
        let Some(rect) = rect else {
            continue;
        };
        let mut lane_ui = component_ui(
            &mut track_ui,
            track_id,
            component,
            rect,
            egui::Layout::top_down(egui::Align::Min),
        );
        let top = rect.top() == layout.content_body.top();
        let _ = canvas::ui_lane(
            &mut lane_ui,
            model,
            track_id,
            lane,
            rect,
            top,
            &theme_colors,
        );
    }
    if let Some(divider) = layout.lane_divider {
        ui_lane_divider(&mut track_ui, model, track_id, divider, layout.content_body);
    }

    let mut resize_ui = component_ui(
        &mut track_ui,
        track_id,
        "resize_handle",
        layout.resize_handle,
        egui::Layout::top_down(egui::Align::Min),
    );
    let min_height = track::min_total_height(&model.user_config.track);
    let resize_id = resize_ui.id().with("interaction");
    let response = resize_handle(&mut resize_ui, resize_id, layout.resize_handle);
    if response.dragged() {
        let modifiers = resize_ui.input(|i| i.modifiers);
        let height = model
            .tracks
            .get_track(track_id)
            .ok_or_else(|| anyhow::anyhow!("Track {:?} not found", track_id))?
            .height;
        let new_height = (height + response.drag_delta().y).max(min_height);

        if !modifiers.ctrl && !modifiers.shift && !modifiers.alt {
            model.actions.push(Action::SetTrackHeight {
                track_id,
                height: new_height,
            });
        } else if modifiers.shift {
            model
                .actions
                .push(Action::SetTracksHeight { height: new_height });
        }
    }

    // Register last: drop feedback must be painted above every track component.
    drag_drop::handle_track_drop(&mut track_ui, model, track_id, track_rect);

    Ok(())
}

/// The line between the waveform and spectrogram lanes: drag it to share the height
/// differently, double-click for half and half. With Shift, all other tracks get this
/// track's waveform height.
fn ui_lane_divider(
    ui: &mut egui::Ui,
    model: &mut Model,
    track_id: TrackId,
    rect: egui::Rect,
    body: egui::Rect,
) {
    let response = ui
        .interact(
            rect,
            ui.id().with(("lane_divider", track_id)),
            egui::Sense::click_and_drag(),
        )
        .on_hover_cursor(egui::CursorIcon::ResizeVertical)
        .on_hover_text(
            "• Drag: waveform and spectrogram heights\n\
             • Double-click: half and half\n\
             • With Shift: all tracks get this waveform height",
        );
    let y = super::util::rpc(ui, rect.center()).y;
    let stroke = if response.hovered() || response.dragged() {
        ui.visuals().widgets.hovered.fg_stroke
    } else {
        ui.visuals().widgets.noninteractive.bg_stroke
    };
    ui.painter().hline(rect.x_range(), y, stroke);
    let all_tracks = ui.input(|i| i.modifiers.shift);
    if response.double_clicked() {
        model.actions.push(Action::SetTrackLaneSplit {
            track_id,
            split: track::Lanes::DEFAULT_SPLIT,
            all_tracks,
        });
    } else if response.dragged()
        && let Some(pointer) = response.interact_pointer_pos()
        && body.height() > 0.0
    {
        model.actions.push(Action::SetTrackLaneSplit {
            track_id,
            split: (pointer.y - body.top()) / body.height(),
            all_tracks,
        });
    }
}

fn component_ui(
    parent: &mut egui::Ui,
    track_id: TrackId,
    component: &'static str,
    rect: egui::Rect,
    layout: egui::Layout,
) -> egui::Ui {
    let clip_rect = parent.clip_rect().intersect(rect);
    let mut child = parent.new_child(
        egui::UiBuilder::new()
            .id_salt((component, track_id))
            .max_rect(rect)
            .layout(layout),
    );
    child.set_clip_rect(clip_rect);
    child
}

// UI part on the left side of each track
// contains:
// - track info
// - sample value ruler
fn ui_side(ui: &mut egui::Ui, model: &mut Model, track_id: TrackId, layout: &TrackLayout) {
    let info_rect = layout.columns.sidebar;
    let stroke = ui.style().visuals.widgets.noninteractive.bg_stroke;
    ui.painter().rect(
        info_rect,
        0.0,
        egui::Color32::TRANSPARENT,
        stroke,
        egui::epaint::StrokeKind::Inside,
    );

    ui_mute_solo(ui, model, track_id, layout.sidebar_header_controls);
    ui_offset_controls(ui, model, track_id, layout.offset_controls);

    if let Some(rect) = layout.y_zoom_controls {
        ui_y_zoom_controls(ui, model, track_id, rect);
    }

    ui_stats_viewport(ui, model, track_id, layout.stats_viewport);

    if let Some(rect) = layout.value_overview
        && let Some(track) = model.tracks.get_track(track_id)
    {
        let range = track.waveform.sample_rect().and_then(|rect| rect.val_rng());
        let accent = model.user_config.active_theme_colors(ui.visuals()).accent;
        value_overview::ui(
            ui,
            rect,
            range,
            accent,
            track_id,
            &mut model.actions,
            model.user_config.navigation.zoom_y_mult(),
        );
    }
    ui_rulers(ui, model, track_id, layout.db_ruler, layout.amplitude_ruler);

    let settings = model.user_config.spectrogram;
    let hovered = layout
        .spectrogram_canvas
        .and_then(|canvas| spectrogram::hovered(model, track_id, canvas));
    if let Some(rect) = layout.frequency_ruler
        && let Some(track) = model.tracks.get_track(track_id)
    {
        let ruler_ui = component_ui(
            ui,
            track_id,
            "frequency_ruler",
            rect,
            egui::Layout::top_down(egui::Align::Min),
        );
        let band = spectrogram::band_of(model, track);
        let sample_rate = track.sample_rate;
        let accent = model.user_config.active_theme_colors(ui.visuals()).accent;
        spectrogram::ui_frequency_ruler(
            &ruler_ui,
            rect,
            spectrogram::FrequencyRuler {
                track_id,
                sample_rate,
                settings: &settings,
                band,
                hovered,
                accent,
                navigation: &model.user_config.navigation,
                actions: &mut model.actions,
            },
        );
    }
    if let Some(rect) = layout.color_bar {
        let bar_ui = component_ui(
            ui,
            track_id,
            "color_bar",
            rect,
            egui::Layout::top_down(egui::Align::Min),
        );
        spectrogram::ui_color_bar(&bar_ui, rect, &settings, hovered.and_then(|h| h.db));
    }
}

fn ui_offset_controls(ui: &mut egui::Ui, model: &mut Model, track_id: TrackId, rect: egui::Rect) {
    let mut controls_ui = component_ui(
        ui,
        track_id,
        "sidebar_header_controls",
        rect,
        egui::Layout::left_to_right(egui::Align::Center),
    );
    controls_ui.spacing_mut().item_spacing = egui::Vec2::new(3.0, 3.0);

    let Some(track) = model.tracks.get_track(track_id) else {
        return;
    };
    let mut sample_ix_offset = track.sample_ix_offset();
    let mut use_file_offset = track.use_file_offset;
    let file_backed = model.get_file_channel_for_track(track_id).is_some();

    controls_ui.label("offset:");
    if file_backed
        && controls_ui
            .checkbox(&mut use_file_offset, "file")
            .on_hover_text("Use source file offset")
            .changed()
    {
        model.actions.push(Action::SetTrackUseFileOffset {
            track_id,
            use_file_offset,
        });
    }
    if controls_ui
        .add_enabled(
            !use_file_offset,
            egui::DragValue::new(&mut sample_ix_offset).speed(1.0),
        )
        .on_hover_text("Absolute sample offset")
        .changed()
    {
        model.actions.push(Action::SetTrackSampleIxOffset {
            track_id,
            sample_ix_offset,
        });
    }
    if controls_ui
        .add_enabled(!use_file_offset, egui::Button::new("≠").small())
        .on_hover_text("Align first non-zero sample to timeline sample zero")
        .clicked()
    {
        model.actions.push(Action::DetectTrackOffset {
            track_id,
            mode: crate::model::jobs::OffsetDetectionMode::FirstNonZero,
        });
    }
    if controls_ui
        .add_enabled(!use_file_offset, egui::Button::new("0").small())
        .on_hover_text("Align last leading zero before first non-zero to timeline sample zero")
        .clicked()
    {
        model.actions.push(Action::DetectTrackOffset {
            track_id,
            mode: crate::model::jobs::OffsetDetectionMode::LastLeadingZero,
        });
    }
}

/// Lanes tag, A/B tag and ◎ M S, right-aligned on the top line of the track panel.
fn ui_mute_solo(ui: &mut egui::Ui, model: &mut Model, track_id: TrackId, rect: egui::Rect) {
    let mut ui = component_ui(
        ui,
        track_id,
        "mute_solo",
        rect,
        egui::Layout::right_to_left(egui::Align::Center),
    );
    ui.spacing_mut().item_spacing = egui::Vec2::new(3.0, 3.0);
    super::mute_solo::buttons(&mut ui, model, super::mute_solo::Target::Track(track_id));
    super::mute_solo::ab_tag(&mut ui, model, super::mute_solo::Target::Track(track_id));
    super::mute_solo::lanes_tag(&mut ui, model, super::mute_solo::Target::Track(track_id));
}

fn ui_y_zoom_controls(ui: &mut egui::Ui, model: &mut Model, track_id: TrackId, rect: egui::Rect) {
    let mut controls_ui = component_ui(
        ui,
        track_id,
        "y_zoom_controls",
        rect,
        egui::Layout::left_to_right(egui::Align::Center),
    );
    controls_ui.spacing_mut().item_spacing.x = 2.0;

    if controls_ui
        .button("r")
        .on_hover_text("Reset Y-axis zoom and pan")
        .clicked()
    {
        model.actions.push(Action::RecenterY { track_id });
    }
    if controls_ui
        .button("a")
        .on_hover_text(
            "Auto-fit Y to the selection peak; uses the visible time range when there is no selection",
        )
        .clicked()
    {
        model.actions.push(Action::AutoFitY { track_id });
    }
}

fn ui_stats_viewport(ui: &mut egui::Ui, model: &mut Model, track_id: TrackId, rect: egui::Rect) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let Some(buffer_id) = model
        .tracks
        .get_track(track_id)
        .map(|track| track.buffer_id())
    else {
        return;
    };

    let mut stats_ui = component_ui(
        ui,
        track_id,
        "stats_viewport",
        rect,
        egui::Layout::top_down(egui::Align::Min),
    );
    stats_ui.spacing_mut().item_spacing = egui::Vec2::new(3.0, 2.0);
    egui::ScrollArea::vertical()
        .id_salt(("track_stats", track_id))
        .max_height(rect.height())
        // egui defaults this to 64 points. Compact tracks must scroll inside their fixed,
        // clipped viewport instead of increasing the track's height.
        .min_scrolled_height(0.0)
        .show(&mut stats_ui, |ui| {
            let stats = model.audio.stats.get(buffer_id).copied();
            let label = if stats.is_some() { "recalc" } else { "stats" };
            if ui
                .button(label)
                .on_hover_text("Gather stats (RMS, peak) over the selection, or the whole buffer when nothing is selected")
                .clicked()
            {
                model.actions.push(Action::ComputeBufferStats {
                    buffer_id,
                    track_id,
                    options: crate::model::stats::StatsOptions::default(),
                });
            }
            if let Some(stats) = stats
                && let Some(track) = model.tracks.get_track_mut(track_id)
            {
                ui_stats_grid(ui, track_id, stats, &mut track.show_peak_marker);
            }
        });
}

fn ui_rulers(
    ui: &mut egui::Ui,
    model: &mut Model,
    track_id: TrackId,
    db_rect: Option<egui::Rect>,
    amplitude_rect: Option<egui::Rect>,
) {
    let Some(track) = model.tracks.get_track(track_id) else {
        return;
    };
    let hover_info = model.tracks.hover_info;
    let theme_colors = model.user_config.active_theme_colors(ui.visuals());
    let pan_y_mult = model.user_config.navigation.pan_y_mult();
    let zoom_y_mult = model.user_config.navigation.zoom_y_mult();
    let zero_deadzone_height = model.user_config.navigation.zoom_y_zero_deadzone_height;
    let display_scale = model.user_config.value_display_scale;
    let sample_value_ruler_max_samples_per_pixel =
        model.user_config.sample_value_ruler_max_samples_per_pixel;

    if let Some(rect) = db_rect {
        let mut ruler_ui = component_ui(
            ui,
            track_id,
            "db_ruler",
            rect,
            egui::Layout::top_down(egui::Align::Min),
        );
        let mut ctx = db_ruler::DbRulerContext {
            actions: &mut model.actions,
            hover_info: &hover_info,
            audio: &model.audio,
            pan_y_mult,
            zoom_y_mult,
            zero_deadzone_height,
            display_scale,
            sample_value_ruler_max_samples_per_pixel,
        };
        db_ruler::ui(
            &mut ruler_ui,
            track,
            track_id,
            rect,
            db_ruler::DbRulerConfig {
                show_hover_tick: false,
            },
            theme_colors,
            &mut ctx,
        );
    }

    if let Some(rect) = amplitude_rect {
        let mut ruler_ui = component_ui(
            ui,
            track_id,
            "amplitude_ruler",
            rect,
            egui::Layout::top_down(egui::Align::Min),
        );
        let mut ctx = value_ruler2::ValueRulerContext {
            actions: &mut model.actions,
            hover_info: &hover_info,
            audio: &model.audio,
            pan_y_mult,
            zoom_y_mult,
            zero_deadzone_height,
            display_scale,
            sample_value_ruler_max_samples_per_pixel,
        };
        value_ruler2::ui(
            &mut ruler_ui,
            track,
            track_id,
            rect,
            value_ruler2::ValueRulerConfig {
                show_hover_tick: false,
            },
            theme_colors,
            &mut ctx,
        );
    }
}

fn ui_stats_grid(
    ui: &mut egui::Ui,
    track_id: TrackId,
    stats: crate::model::stats::BufferStats,
    show_peak_marker: &mut bool,
) {
    egui::Grid::new(ui.id().with(("stats_grid", track_id)))
        .num_columns(2)
        .spacing([6.0, 3.0])
        .striped(true)
        .show(ui, |ui| {
            ui.label("Range");
            ui.label(format!("{}..{}", stats.range.start, stats.range.end));
            ui.end_row();

            if let Some(rms_db) = stats.rms_db {
                ui.label("RMS");
                ui.label(format!("{rms_db:.2} dB"));
                ui.end_row();
            }

            if let Some(peak) = stats.peak {
                ui.label("Peak dB");
                ui.label(format!("{:.2} dB", peak.magnitude_db));
                ui.end_row();

                ui.label("Peak norm");
                ui.label(format!("{:.6}", peak.magnitude_norm));
                ui.end_row();

                ui.label("Peak raw");
                ui.label(peak.raw.to_string());
                ui.end_row();

                ui.label("Peak index");
                ui.horizontal(|ui| {
                    ui.checkbox(show_peak_marker, "").on_hover_text(
                        "Show a vertical guide at the peak sample index in this track",
                    );
                    ui.label(peak.global_ix.to_string());
                });
                ui.end_row();
            }
        });
}

pub fn ui_header(
    ui: &mut egui::Ui,
    model: &mut Model,
    track_id: TrackId,
    header_rect: egui::Rect,
) -> Result<()> {
    ui.set_clip_rect(ui.clip_rect().intersect(header_rect));
    let selected = model.tracks.track_selection.is_selected(track_id);
    let fill = if selected {
        ui.visuals().selection.bg_fill
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect(
        header_rect,
        0.0,
        fill,
        ui.style().visuals.window_stroke(),
        egui::epaint::StrokeKind::Inside,
    );
    if header_rect.width() <= 0.0 || header_rect.height() <= 0.0 {
        return Ok(());
    }

    let mut text = String::from("track header");
    let mut file_title = None;

    // Build the hover data once per frame, while we still have both the file and the specific
    // channel for this track. The popup renderer below only formats it.
    let hover_info = header_hover_info(model, track_id);

    if let Some((file, channel)) = model.get_file_channel_for_track(track_id) {
        let path = file
            .path
            .as_ref()
            .and_then(|p| p.to_str())
            .unwrap_or("unknown");
        file_title = Some((path.to_string(), channel.ch_ix, channel_role(file, channel)));
    } else if model
        .tracks
        .get_track(track_id)
        .is_some_and(|track| track.diff.is_some())
    {
        text = String::from("Diff");
    }

    let font_id = ui
        .style()
        .text_styles
        .get(&egui::TextStyle::Body)
        .cloned()
        .unwrap_or_else(|| egui::FontId::proportional(8.0));
    let color = if selected {
        ui.visuals().selection.stroke.color
    } else {
        ui.visuals().text_color()
    };
    let padding = ui.spacing().button_padding;
    let item_spacing = ui.spacing().item_spacing.x.max(2.0);
    let text_size = ui
        .painter()
        .layout_no_wrap("x".to_owned(), font_id.clone(), color)
        .size();
    let button_size = egui::vec2(
        (text_size.x + padding.x * 2.0).min(header_rect.width()),
        (text_size.y + padding.y * 2.0).min(header_rect.height()),
    );
    let right_margin = 10.0_f32.min((header_rect.width() - button_size.x).max(0.0));
    let button_right = header_rect.right() - right_margin;
    let button_rect = egui::Rect::from_min_size(
        egui::pos2(
            button_right - button_size.x,
            header_rect.center().y - button_size.y / 2.0,
        ),
        button_size,
    );

    if ui.put(button_rect, egui::Button::new("x")).clicked() {
        model.actions.push(Action::RemoveTrack(track_id));
    }

    let label_right = (button_rect.left() - item_spacing).max(header_rect.left());
    let mut label_left = header_rect.left();
    for accent in accent_colors(model, track_id).into_iter().flatten() {
        let marker = egui::Rect::from_center_size(
            egui::pos2(label_left + 7.0, header_rect.center().y),
            egui::vec2(4.0, (header_rect.height() - 6.0).clamp(0.0, 14.0)),
        );
        ui.painter().rect_filled(marker, 2.0, accent);
        label_left = (label_left + 12.0).min(label_right);
    }
    let label_rect = egui::Rect::from_min_max(
        egui::pos2(label_left, header_rect.top()),
        egui::pos2(label_right, header_rect.bottom()),
    );
    if let Some((path, index, role)) = file_title {
        paint_file_title(ui, label_rect, index, &role, &path, font_id, color);
    } else {
        let galley = ui.painter().layout_no_wrap(text, font_id, color);
        let text_pos = egui::pos2(
            label_rect.left() + 2.0,
            header_rect.center().y - galley.size().y / 2.0,
        );
        ui.painter()
            .with_clip_rect(ui.clip_rect().intersect(label_rect))
            .galley(text_pos, galley, color);
    }

    let response = ui.interact(
        label_rect,
        ui.id().with(("header_label", track_id)),
        egui::Sense::click_and_drag(),
    );
    select_track_on_click(ui, &response, &mut model.actions, track_id);
    drag_drop::handle_header_drag(ui, &response, model, track_id);
    if let Some(hover_info) = hover_info {
        response.on_hover_ui(move |ui| hover_info.show(ui, track_id));
    }

    Ok(())
}

/// Paint independent fixed-width fields, so long roles cannot shift the path.
fn paint_file_title(
    ui: &egui::Ui,
    rect: egui::Rect,
    index: usize,
    role: &str,
    path: &str,
    font: egui::FontId,
    color: egui::Color32,
) {
    let field_font = egui::FontId::monospace(font.size);
    let field_width = ui
        .painter()
        .layout_no_wrap("00000".into(), field_font.clone(), color)
        .size()
        .x;
    let gap = ui.spacing().item_spacing.x.max(2.0);
    let index_rect = egui::Rect::from_min_size(
        rect.left_top() + egui::vec2(2.0, 0.0),
        egui::vec2(field_width, rect.height()),
    );
    let role_rect = index_rect.translate(egui::vec2(field_width + gap, 0.0));
    let path_left = role_rect.right() + gap;
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
    painter
        .with_clip_rect(painter.clip_rect().intersect(index_rect))
        .text(
            index_rect.right_center(),
            egui::Align2::RIGHT_CENTER,
            index.to_string(),
            field_font.clone(),
            color,
        );
    painter
        .with_clip_rect(painter.clip_rect().intersect(role_rect))
        .text(
            role_rect.left_center(),
            egui::Align2::LEFT_CENTER,
            role,
            field_font,
            color,
        );
    let path_rect = egui::Rect::from_min_max(
        egui::pos2(path_left.min(rect.right()), rect.top()),
        rect.right_bottom(),
    );
    let text = super::util::truncate_path_keep_basename_to_width(ui, path, "", path_rect.width());
    let galley = painter.layout_no_wrap(text, font, color);
    let pos = egui::pos2(path_rect.left(), rect.center().y - galley.size().y / 2.0);
    painter
        .with_clip_rect(painter.clip_rect().intersect(path_rect))
        .galley(pos, galley, color);
}

pub(crate) fn select_track_on_click(
    ui: &egui::Ui,
    response: &egui::Response,
    actions: &mut Vec<Action>,
    track_id: TrackId,
) {
    if response.clicked() {
        let modifiers = ui.input(|input| input.modifiers);
        let mode = if modifiers.shift {
            TrackSelectionMode::Range
        } else if modifiers.command {
            TrackSelectionMode::Toggle
        } else {
            TrackSelectionMode::Replace
        };
        actions.push(Action::SelectTrack { track_id, mode });
    }
}

fn resize_handle(ui: &mut egui::Ui, id: egui::Id, rect: egui::Rect) -> egui::Response {
    let response = ui.interact(rect, id, egui::Sense::drag());
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    response
}

#[cfg(test)]
mod title_tests {
    use super::*;

    #[test]
    fn title_fields_align_paths_and_clip_without_changing_channel_labels() {
        for font_size in [13.0, 18.0] {
            let ctx = egui::Context::default();
            ctx.style_mut(|style| {
                style
                    .text_styles
                    .insert(egui::TextStyle::Body, egui::FontId::proportional(font_size));
            });
            for width in [140.0, 450.0] {
                let cases = [(0, "L"), (18, "LFE2"), (2, "L*"), (65534, "")];
                let path = format!("/home/emile/{}recording.wav", "long-directory/".repeat(12));
                let output = ctx.run(Default::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        for (row, (index, role)) in cases.iter().enumerate() {
                            paint_file_title(
                                ui,
                                egui::Rect::from_min_size(
                                    egui::pos2(10.0, 10.0 + row as f32 * 30.0),
                                    egui::vec2(width, 25.0),
                                ),
                                *index,
                                role,
                                &path,
                                egui::TextStyle::Body.resolve(ui.style()),
                                ui.visuals().text_color(),
                            );
                        }
                    });
                });
                let paths: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text().starts_with("...") => {
                            Some((shape, text))
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(paths.len(), cases.len());
                for (shape, text) in &paths {
                    assert!((text.pos.x - paths[0].1.pos.x).abs() < 0.1);
                    assert!(shape.clip_rect.right() <= 10.0 + width);
                    assert!(
                        text.galley.size().x <= shape.clip_rect.width() + 0.1
                            || text.galley.text() == "..."
                    );
                    if width == 450.0 {
                        assert!(text.galley.text().ends_with("recording.wav"));
                    }
                }
                for (index, role) in cases {
                    for label in [index.to_string(), role.to_string()] {
                        if label.is_empty() {
                            continue;
                        }
                        let shape = output.shapes.iter().find(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label))
                            .unwrap_or_else(|| panic!("missing {label}"));
                        assert!(shape.clip_rect.right() < paths[0].1.pos.x);
                    }
                }
            }
        }
    }
}
