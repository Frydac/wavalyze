//! Transport bar above the tool bar: play/pause, loop, mono, A/B, time, master gain and clip
//! light. Icons come from egui's built-in emoji fonts. Hovers show the user's key bindings.

use crate::{
    model::{Action, Model, shortcuts::ShortcutAction},
    playback::{AbSide, Playback},
};

const CLIP_COLOR: egui::Color32 = egui::Color32::from_rgb(220, 40, 40);

/// The keys bound to `action`, for a hover text.
fn keys(ui: &egui::Ui, model: &Model, action: ShortcutAction) -> String {
    super::util::shortcut_hint(ui.ctx(), &model.user_config.shortcuts, action)
}

pub fn ui(ui: &mut egui::Ui, model: &mut Model) {
    let playing = model.playback.is_playing();
    let play_keys = keys(ui, model, ShortcutAction::PlayPause);
    let loop_keys = keys(ui, model, ShortcutAction::ToggleLoop);
    let set_loop_keys = keys(ui, model, ShortcutAction::SetLoopToSelection);
    let clear_loop_keys = keys(ui, model, ShortcutAction::ClearLoop);
    let mono_keys = keys(ui, model, ShortcutAction::ToggleAllMono);
    if ui
        .button(if playing { "⏸" } else { "⏵" })
        .on_hover_text(if playing {
            format!("Pause{play_keys}")
        } else {
            format!("Play{play_keys}")
        })
        .clicked()
    {
        model.actions.push(Action::TogglePlayback);
    }
    if ui
        .selectable_label(model.transport.looping, "🔁")
        .on_hover_text(format!(
            "Loop the loop region, or everything without one{loop_keys}"
        ))
        .clicked()
    {
        model.actions.push(Action::ToggleLoop);
    }
    if ui
        .add_enabled(model.selection_seconds().is_some(), egui::Button::new("⬌"))
        .on_hover_text(format!(
            "Set the loop region to the selection{set_loop_keys}"
        ))
        .on_disabled_hover_text(format!(
            "Set the loop region to the selection{set_loop_keys}: select first"
        ))
        .clicked()
    {
        model.actions.push(Action::SetLoopToSelection);
    }
    if ui
        .add_enabled(
            model.transport.loop_region.is_some(),
            egui::Button::new("🗙"),
        )
        .on_hover_text(format!(
            "Clear the loop region; loop then repeats everything{clear_loop_keys}"
        ))
        .clicked()
    {
        model.actions.push(Action::ClearLoop);
    }
    ui.separator();
    if ui
        .selectable_label(model.user_config.playback.all_mono, "Mono")
        .on_hover_text(format!(
            "Play every track as mono: 0 dB on L and R (or C), ignoring channel roles{mono_keys}. \
             Off: each track's own ◎ switch decides."
        ))
        .clicked()
    {
        model.actions.push(Action::ToggleAllMono);
    }
    ui.separator();
    ab_switch(ui, model);

    let (seconds, what) = match model.playhead() {
        Some(playhead) => (playhead, "Playhead"),
        None => (
            model.transport.play_cursor,
            "Play cursor (where play starts)",
        ),
    };
    ui.separator();
    ui.monospace(format_time(seconds)).on_hover_text(what);

    ui.separator();
    ui.label("🔊").on_hover_text("Master gain");
    let mut gain_db = model.playback.master_gain_db();
    let response = ui
        .add(
            egui::DragValue::new(&mut gain_db)
                .speed(0.1)
                .range(Playback::MIN_GAIN_DB..=Playback::MAX_GAIN_DB)
                .fixed_decimals(1)
                .custom_formatter(|db, _| {
                    if db <= f64::from(Playback::MIN_GAIN_DB) {
                        "-inf dB".to_owned()
                    } else {
                        format!("{db:+.1} dB")
                    }
                }),
        )
        .on_hover_text(
            "Master gain on all outputs. Drag or scroll (Shift: finer); double-click to type; \
         right-click for 0 dB.",
        );
    if response.changed() {
        model.actions.push(Action::SetMasterGain(gain_db));
    }
    if let Some(db) = super::util::wheel_db(
        ui,
        &response,
        gain_db,
        Playback::MIN_GAIN_DB..=Playback::MAX_GAIN_DB,
    ) {
        model.actions.push(Action::SetMasterGain(db));
    }
    if response.secondary_clicked() {
        model.actions.push(Action::SetMasterGain(0.0));
    }

    let peak_db = model.playback.peak_db();
    let over = peak_db.filter(|&db| db > 0.0);
    let text = match over {
        // At least 0.1, so a clip never reads as +0.0.
        Some(db) => format!("CLIP +{:.1} dB", db.max(0.1)),
        None => "CLIP".to_owned(),
    };
    let text = egui::RichText::new(text).small().strong();
    let text = if over.is_some() {
        text.color(egui::Color32::WHITE)
            .background_color(CLIP_COLOR)
    } else {
        text.weak()
    };
    let peak_text = match peak_db {
        Some(db) => format!("Peak {db:+.1} dBFS since the last reset."),
        None => "No sound since the last reset.".to_owned(),
    };
    if ui
        .add(egui::Label::new(text).sense(egui::Sense::click()))
        .on_hover_text(format!(
            "Lights when the output goes past full scale, showing how far. {peak_text} \
             Click to reset."
        ))
        .clicked()
    {
        model.actions.push(Action::ResetPeak);
    }

    if let Some(problem) = model.playback.problem() {
        ui.separator();
        let text = egui::RichText::new(format!("⚠ {problem}")).color(ui.visuals().warn_fg_color);
        ui.add(egui::Label::new(text).truncate())
            .on_hover_text(format!("{problem}\nPlay again to retry."));
    }
}

/// `m:ss.mmm`, with a minus sign before the timeline start.
/// A/B: Off | A | B. Off: A/B changes nothing; A or B: only tracks on that side are heard.
fn ab_switch(ui: &mut egui::Ui, model: &mut Model) {
    let current = model.transport.ab;
    let off_keys = keys(ui, model, ShortcutAction::AbOff);
    let switch_keys = keys(ui, model, ShortcutAction::ToggleAb);
    let side_hover = |side: &str| {
        format!(
            "Hear only tracks on {side}. Switch sides{switch_keys}. The first time, with no track \
             on a side yet, the first group goes on A and the second on B."
        )
    };
    let options = [
        (
            None,
            "Off",
            format!("A/B off: the A/B tags change nothing{off_keys}"),
        ),
        (Some(AbSide::A), "A", side_hover("A")),
        (Some(AbSide::B), "B", side_hover("B")),
    ];
    for (side, text, hover) in options {
        let selected = current == side;
        let mut text = egui::RichText::new(text);
        if selected && let Some(side) = side {
            text = text
                .color(egui::Color32::BLACK)
                .background_color(super::mute_solo::side_color(side));
        }
        if ui
            .selectable_label(selected, text)
            .on_hover_text(hover)
            .clicked()
            && !selected
        {
            model.actions.push(Action::SetAb(side));
        }
    }
}

fn format_time(seconds: f64) -> String {
    let sign = if seconds < 0.0 { "-" } else { "" };
    let total_ms = (seconds.abs() * 1000.0).round() as u64;
    let (minutes, ms) = (total_ms / 60_000, total_ms % 60_000);
    format!("{sign}{minutes}:{:02}.{:03}", ms / 1000, ms % 1000)
}

#[cfg(test)]
mod tests {
    use super::format_time;

    #[test]
    fn formats_minutes_seconds_and_milliseconds() {
        assert_eq!(format_time(0.0), "0:00.000");
        assert_eq!(format_time(61.5), "1:01.500");
        assert_eq!(format_time(59.9996), "1:00.000");
        assert_eq!(format_time(-0.25), "-0:00.250");
        assert_eq!(format_time(3600.0), "60:00.000");
    }
}
