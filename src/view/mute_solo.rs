//! Per-track controls: play-as-mono, mute and solo buttons (◎ M S), the A/B tag, the trim, the
//! lanes tag (waveform, spectrogram, both) and the show/hide checkbox, for a track or all tracks
//! of a group or file.

use crate::{
    model::{
        Action, Model,
        groups::GroupId,
        track::{FlagScope, Lanes, TrackFlag, TrackId},
    },
    playback::{AbSide, Playback},
    wav::file::FileId,
};

const MONO_COLOR: egui::Color32 = egui::Color32::from_rgb(0x60, 0xa0, 0xe0);
const MUTE_COLOR: egui::Color32 = egui::Color32::from_rgb(0xe0, 0xa0, 0x30);
const SOLO_COLOR: egui::Color32 = egui::Color32::from_rgb(0x60, 0xc0, 0x60);

/// A flag over one or more tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagState {
    Off,
    /// Some of the tracks have it.
    Mixed,
    On,
}

impl FlagState {
    fn of(flags: impl IntoIterator<Item = bool>) -> Self {
        let (mut any_on, mut any_off) = (false, false);
        for flag in flags {
            any_on |= flag;
            any_off |= !flag;
        }
        match (any_on, any_off) {
            (true, false) => Self::On,
            (true, true) => Self::Mixed,
            _ => Self::Off,
        }
    }
}

const SHIFT_NOTE: &str = "\n• Shift+click: all tracks of its group (its file, or Other)";

/// What the buttons act on.
#[derive(Debug, Clone, Copy)]
pub enum Target {
    Track(TrackId),
    /// All tracks of a group.
    Group(GroupId),
    /// All tracks of a file.
    File(FileId),
}

/// Add ◎ M S, in that order. Call in a right-to-left layout: they are added S first.
///
/// All three work alike. Click: toggle (a group or file: all its tracks).
/// Shift+click on a track: all tracks of its group. Ctrl+click: only these (off on all other
/// tracks), or off again when they already were the only ones.
pub fn buttons(ui: &mut egui::Ui, model: &mut Model, target: Target) {
    let tracks = match target {
        Target::Track(id) => vec![id],
        Target::Group(group) => model.group_track_ids(group),
        Target::File(file_id) => model.file_track_ids(file_id),
    };
    if tracks
        .iter()
        .all(|&id| model.tracks.get_track(id).is_none())
    {
        return;
    }
    let modifiers = ui.input(|i| i.modifiers);
    let (scope, what, shift_note) = match target {
        Target::Track(_) if modifiers.shift => (FlagScope::Group, "this track", SHIFT_NOTE),
        Target::Track(_) => (FlagScope::Track, "this track", SHIFT_NOTE),
        Target::Group(_) => (FlagScope::Group, "all tracks of this group", ""),
        Target::File(_) => (FlagScope::File, "all tracks of this file", ""),
    };
    let mut notes = String::new();
    if let Target::Track(id) = target
        && !model.is_track_audible(id)
    {
        notes.push_str("\n\nNot heard now.");
    }
    if model.user_config.playback.all_mono {
        notes.push_str("\n\nAll tracks play as mono now (Mono in the transport bar).");
    }

    for (flag, text, color, does) in [
        (
            TrackFlag::Solo,
            "S",
            SOLO_COLOR,
            "Solo: only soloed tracks play (also when muted)",
        ),
        (TrackFlag::Mute, "M", MUTE_COLOR, "Mute"),
        (
            TrackFlag::Mono,
            "◎",
            MONO_COLOR,
            "Play as mono: 0 dB on L and R (or C), ignoring the channel role; LFE is heard too",
        ),
    ] {
        let flags: Vec<(TrackId, bool)> = tracks
            .iter()
            .filter_map(|&id| model.tracks.get_track(id).map(|t| (id, flag.get(t))))
            .collect();
        let state = FlagState::of(flags.iter().map(|(_, on)| *on));
        let hover = format!(
            "{does}\n• Click: {what}{shift_note}\n• Ctrl+click: only {what} (off on all other \
             tracks){notes}"
        );
        if flag_button(ui, state, text, color, &hover).clicked() {
            // The track whose new state the click sets: one that is off, so a mixed state turns
            // on.
            let track_id = flags.iter().find(|(_, on)| !on).unwrap_or(&flags[0]).0;
            model.actions.push(Action::ToggleTrackFlag {
                flag,
                track_id,
                scope,
                exclusive: modifiers.command,
            });
        }
    }
}

const A_COLOR: egui::Color32 = egui::Color32::from_rgb(0xc0, 0x80, 0xe0);
const B_COLOR: egui::Color32 = egui::Color32::from_rgb(0x40, 0xc0, 0xc0);

/// The A/B tag: A, B, or a faint – (on neither side); "AB" when a group's tracks differ. Click
/// cycles – -> A -> B -> –; Shift+click on a track: all tracks of its group. While A/B is off
/// the tag looks like a plain button with a faintly tinted letter: it has no effect yet. Call after [`buttons`] in the
/// same right-to-left layout, so it sits left of ◎ M S.
pub fn ab_tag(ui: &mut egui::Ui, model: &mut Model, target: Target) {
    let tracks = match target {
        Target::Track(id) => vec![id],
        Target::Group(group) => model.group_track_ids(group),
        Target::File(file_id) => model.file_track_ids(file_id),
    };
    let sides: Vec<Option<AbSide>> = tracks
        .iter()
        .filter_map(|&id| model.tracks.get_track(id).map(|t| t.ab))
        .collect();
    let Some(&first) = sides.first() else {
        return;
    };
    let common = sides.iter().all(|&side| side == first).then_some(first);
    let shift = ui.input(|i| i.modifiers.shift);
    let scope = match target {
        Target::Track(_) if shift => FlagScope::Group,
        Target::Track(_) => FlagScope::Track,
        Target::Group(_) => FlagScope::Group,
        Target::File(_) => FlagScope::File,
    };
    let ab_on = model.transport.ab.is_some();

    let (text, color) = match common {
        Some(Some(side)) => (side.label(), side_color(side)),
        Some(None) => ("–", ui.visuals().weak_text_color()),
        None => ("AB", ui.visuals().weak_text_color()),
    };
    let mut rich = egui::RichText::new(text);
    let mut button = match common {
        Some(Some(_)) if ab_on => {
            rich = rich.color(egui::Color32::BLACK);
            egui::Button::new(rich).fill(color)
        }
        // A/B off: like a plain button, the letter only faintly tinted, as it has no effect.
        Some(Some(_)) => {
            let faint = ui.visuals().text_color().lerp_to_gamma(color, 0.3);
            egui::Button::new(rich.color(faint))
        }
        _ => egui::Button::new(rich.color(color)),
    };
    button = button.small();

    let what = match target {
        Target::Track(_) => "this track\n• Shift+click: all tracks of its group",
        Target::Group(_) => "all tracks of this group",
        Target::File(_) => "all tracks of this file",
    };
    let state = if ab_on {
        ""
    } else {
        "\n\nA/B is off (transport): no effect until it is on."
    };
    let hover = format!(
        "A/B side: with A on, only tracks on A are heard; with B on, only those on B.\n\
         • Click: – › A › B › –, {what}{state}"
    );
    if ui.add(button).on_hover_text(hover).clicked() {
        let next = match common {
            Some(side) => AbSide::cycle(side),
            None => Some(AbSide::A),
        };
        model.actions.push(Action::SetTrackAb {
            track_id: tracks[0],
            scope,
            side: next,
        });
    }
}

/// The lanes tag: a small wave (waveform), a small grid (spectrogram), or the wave above the
/// grid (both), like the lanes themselves. Faint when a group's or file's tracks differ. Click
/// cycles waveform -> both -> spectrogram; Shift+click on a track: all tracks of its group;
/// Ctrl+click: only these (all other tracks back to the waveform). Call after [`ab_tag`] in the
/// same right-to-left layout, so it sits left of the A/B tag.
pub fn lanes_tag(ui: &mut egui::Ui, model: &mut Model, target: Target) {
    let tracks = match target {
        Target::Track(id) => vec![id],
        Target::Group(group) => model.group_track_ids(group),
        Target::File(file_id) => model.file_track_ids(file_id),
    };
    let all: Vec<Lanes> = tracks
        .iter()
        .filter_map(|&id| model.tracks.get_track(id).map(|t| t.lanes))
        .collect();
    let Some(&first) = all.first() else {
        return;
    };
    let common = all.iter().all(|&lanes| lanes == first).then_some(first);
    let modifiers = ui.input(|i| i.modifiers);
    let (scope, what) = match target {
        Target::Track(_) if modifiers.shift => (FlagScope::Group, "this track"),
        Target::Track(_) => (FlagScope::Track, "this track"),
        Target::Group(_) => (FlagScope::Group, "all tracks of this group"),
        Target::File(_) => (FlagScope::File, "all tracks of this file"),
    };

    let height = ui.text_style_height(&egui::TextStyle::Body);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(height * 1.4, height), egui::Sense::click());
    let visuals = ui.style().interact(&response);
    ui.painter().rect(
        rect,
        visuals.corner_radius,
        visuals.weak_bg_fill,
        visuals.bg_stroke,
        egui::epaint::StrokeKind::Inside,
    );
    let color = match common {
        Some(_) => visuals.text_color(),
        None => ui.visuals().weak_text_color(),
    };
    let icon = rect.shrink2(egui::vec2(3.0, 2.0));
    match common.unwrap_or(Lanes::Both) {
        Lanes::Waveform => paint_wave(ui, icon, color),
        Lanes::Spectrogram => paint_grid(ui, icon, color),
        Lanes::Both => {
            let (top, bottom) = icon.split_top_bottom_at_fraction(0.5);
            paint_wave(ui, top.shrink2(egui::vec2(0.0, 0.5)), color);
            paint_grid(ui, bottom.shrink2(egui::vec2(0.0, 0.5)), color);
        }
    }

    let shown = match common {
        Some(Lanes::Waveform) => "Shows the waveform.",
        Some(Lanes::Both) => "Shows the waveform and the spectrogram below it.",
        Some(Lanes::Spectrogram) => "Shows the spectrogram.",
        None => "The tracks show different lanes.",
    };
    let shift_note = match target {
        Target::Track(_) => SHIFT_NOTE,
        _ => "",
    };
    let hover = format!(
        "{shown}\n• Click: waveform › both › spectrogram › waveform, {what}{shift_note}\n\
         • Ctrl+click: only {what} (all other tracks: waveform)"
    );
    if response.on_hover_text(hover).clicked() {
        let next = common.map_or(Lanes::Both, Lanes::next);
        model.actions.push(Action::SetTrackLanes {
            track_id: tracks[0],
            scope,
            lanes: next,
            exclusive: modifiers.command,
        });
    }
}

/// One and a half periods of a sine across `rect`.
fn paint_wave(ui: &egui::Ui, rect: egui::Rect, color: egui::Color32) {
    const POINTS: usize = 17;
    let points = (0..POINTS)
        .map(|i| {
            let t = i as f32 / (POINTS - 1) as f32;
            let y = (t * 3.0 * std::f32::consts::PI).sin();
            egui::pos2(
                rect.lerp_inside(egui::vec2(t, 0.0)).x,
                rect.center().y - y * rect.height() / 2.0,
            )
        })
        .collect();
    ui.painter()
        .add(egui::Shape::line(points, egui::Stroke::new(1.2, color)));
}

/// A small heat map: cells of `color` at varying strength, like a spectrogram.
fn paint_grid(ui: &egui::Ui, rect: egui::Rect, color: egui::Color32) {
    const ROWS: usize = 3;
    const COLUMNS: usize = 5;
    const STRENGTH: [[f32; COLUMNS]; ROWS] = [
        [0.25, 0.5, 0.3, 0.6, 0.35],
        [0.6, 0.9, 0.5, 1.0, 0.55],
        [1.0, 0.7, 0.9, 0.8, 1.0],
    ];
    let rows = if rect.height() < 5.0 { 2 } else { ROWS };
    let cell = egui::vec2(rect.width() / COLUMNS as f32, rect.height() / rows as f32);
    for (row, strengths) in STRENGTH[ROWS - rows..].iter().enumerate() {
        for (column, &strength) in strengths.iter().enumerate() {
            let min = rect.min + egui::vec2(column as f32 * cell.x, row as f32 * cell.y);
            let cell_rect = egui::Rect::from_min_size(min, cell).shrink(0.3);
            ui.painter()
                .rect_filled(cell_rect, 0.0, color.gamma_multiply(strength));
        }
    }
}

/// The show/hide checkbox; checked with all tracks shown, a dash when only some are. Click:
/// show or hide; Shift+click on a track: all tracks of its group. Ctrl+click: show only these
/// (hide all other tracks), or all tracks again when these already were the only ones shown.
pub fn visible_checkbox(ui: &mut egui::Ui, model: &mut Model, target: Target) {
    let tracks: Vec<TrackId> = match target {
        Target::Track(id) => vec![id],
        Target::Group(group) => model.group_track_ids(group),
        Target::File(file_id) => model.file_track_ids(file_id),
    }
    .into_iter()
    .filter(|&id| model.tracks.get_track(id).is_some())
    .collect();
    let Some(&track_id) = tracks.first() else {
        return;
    };
    let state = FlagState::of(
        tracks
            .iter()
            .filter_map(|&id| model.tracks.get_track(id).map(|t| t.visible)),
    );
    let modifiers = ui.input(|i| i.modifiers);
    let (scope, what, only, shift_note) = match target {
        Target::Track(_) if modifiers.shift => {
            (FlagScope::Group, "this track", "this track", SHIFT_NOTE)
        }
        Target::Track(_) => (FlagScope::Track, "this track", "this track", SHIFT_NOTE),
        Target::Group(_) => (
            FlagScope::Group,
            "all tracks of this group",
            "this group's tracks",
            "",
        ),
        Target::File(_) => (
            FlagScope::File,
            "all tracks of this file",
            "this file's tracks",
            "",
        ),
    };
    let mut checked = state == FlagState::On;
    let hover = format!(
        "• Click: show or hide {what}{shift_note}\n\
         • Ctrl+click: show only {only} (hide all other tracks); again: show all tracks"
    );
    let response = ui
        .add(egui::Checkbox::without_text(&mut checked).indeterminate(state == FlagState::Mixed))
        .on_hover_text(hover);
    if response.clicked() {
        model.actions.push(Action::SetTracksVisible {
            track_id,
            scope,
            // Some shown: show all.
            visible: state != FlagState::On,
            exclusive: modifiers.command,
        });
    }
}

/// The trim in dB of a track, or of all tracks of a group or file: their value when they all
/// share one, else "mixed". Dragging or typing sets all of them; right-click: 0 dB.
pub fn gain_drag(ui: &mut egui::Ui, model: &mut Model, target: Target) {
    let tracks = match target {
        Target::Track(id) => vec![id],
        Target::Group(group) => model.group_track_ids(group),
        Target::File(file_id) => model.file_track_ids(file_id),
    };
    let gains: Vec<f32> = tracks
        .iter()
        .filter_map(|&id| model.tracks.get_track(id).map(|t| t.gain_db))
        .collect();
    let Some(&first) = gains.first() else {
        return;
    };
    let (scope, what) = match target {
        Target::Track(_) => (FlagScope::Track, "this track"),
        Target::Group(_) => (FlagScope::Group, "all tracks of this group"),
        Target::File(_) => (FlagScope::File, "all tracks of this file"),
    };
    // Tracks with different trims show "mixed"; a drag then starts from 0 dB, and any change
    // sets them all.
    let mixed = gains.iter().any(|&gain| gain != first);
    let mut gain_db = if mixed { 0.0 } else { first };
    let differ = if mixed {
        "\n\nThe tracks have different trims; a change sets them all."
    } else {
        ""
    };
    let response = ui
        .add(
            egui::DragValue::new(&mut gain_db)
                .speed(0.1)
                .range(Playback::MIN_GAIN_DB..=Playback::MAX_GAIN_DB)
                .fixed_decimals(1)
                .custom_formatter(move |db, _| {
                    if mixed {
                        "mixed".to_owned()
                    } else if db <= f64::from(Playback::MIN_GAIN_DB) {
                        "-inf dB".to_owned()
                    } else {
                        format!("{db:+.1} dB")
                    }
                }),
        )
        .on_hover_text(format!(
            "Trim of {what} for playback, e.g. to match levels for A/B. Not saved. \
             Drag or scroll (Shift: finer); double-click to type; right-click for 0 dB.{differ}"
        ));
    let wheel = super::util::wheel_db(
        ui,
        &response,
        gain_db,
        Playback::MIN_GAIN_DB..=Playback::MAX_GAIN_DB,
    );
    let new = if response.secondary_clicked() {
        Some(0.0)
    } else {
        wheel.or_else(|| response.changed().then_some(gain_db))
    };
    if let Some(gain_db) = new {
        model.actions.push(Action::SetTrackGain {
            track_id: tracks[0],
            scope,
            gain_db,
        });
    }
}

pub fn side_color(side: AbSide) -> egui::Color32 {
    match side {
        AbSide::A => A_COLOR,
        AbSide::B => B_COLOR,
    }
}

/// A small toggle: filled with `color` when on, outlined in it when mixed.
fn flag_button(
    ui: &mut egui::Ui,
    state: FlagState,
    text: &str,
    color: egui::Color32,
    hover: &str,
) -> egui::Response {
    let mut text = egui::RichText::new(text);
    if state == FlagState::On {
        text = text.color(egui::Color32::BLACK);
    }
    let mut button = egui::Button::new(text).small();
    match state {
        FlagState::On => button = button.fill(color),
        FlagState::Mixed => button = button.stroke(egui::Stroke::new(1.5, color)),
        FlagState::Off => {}
    }
    ui.add(button).on_hover_text(hover)
}

#[cfg(test)]
mod tests {
    use super::FlagState;

    #[test]
    fn flag_state_over_tracks() {
        assert_eq!(FlagState::of([true, true]), FlagState::On);
        assert_eq!(FlagState::of([true, false]), FlagState::Mixed);
        assert_eq!(FlagState::of([false]), FlagState::Off);
        assert_eq!(FlagState::of([]), FlagState::Off);
    }
}
