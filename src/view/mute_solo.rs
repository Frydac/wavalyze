//! Play-as-mono, mute and solo buttons (◎ M S), for a track and for all tracks of a group or file.

use crate::{
    model::{
        Action, Model,
        groups::GroupId,
        track::{FlagScope, TrackFlag, TrackId},
    },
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
