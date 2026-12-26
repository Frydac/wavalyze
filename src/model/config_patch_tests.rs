use super::*;
use crate::audio::Id;

fn path(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|k| (*k).to_owned()).collect()
}

#[test]
fn equal_configs_give_an_empty_patch() {
    let config = Config::default();
    assert!(ConfigPatch::diff(&config, &config).unwrap().is_empty());
}

#[test]
fn a_patch_holds_only_the_changed_settings_and_reads_as_dotted_paths() {
    let before = Config::default();
    let mut after = before.clone();
    after.playback.fade_ms = 10.0;
    after.view.show_right_panel = !before.view.show_right_panel;
    let patch = ConfigPatch::diff(&before, &after).unwrap();
    assert_eq!(patch.changes.len(), 2);
    assert_eq!(patch.apply(&before).unwrap(), after);
    let text = patch.to_string();
    assert!(text.contains("playback.fade_ms = 10.0"), "{text}");
    assert!(text.contains("view.show_right_panel = "), "{text}");
}

#[test]
fn patches_from_one_copy_both_apply() {
    // Two views edited copies of the same config in one frame.
    let config = Config::default();
    let mut first = config.clone();
    first.playback.fade_ms = 10.0;
    let mut second = config.clone();
    second.playback.all_mono = !config.playback.all_mono;
    let first = ConfigPatch::diff(&config, &first).unwrap();
    let second = ConfigPatch::diff(&config, &second).unwrap();
    let applied = second.apply(&first.apply(&config).unwrap()).unwrap();
    assert_eq!(applied.playback.fade_ms, 10.0);
    assert_eq!(applied.playback.all_mono, !config.playback.all_mono);
}

#[test]
fn map_entries_and_options_can_be_added_and_removed() {
    let before = Config::default();
    let mut after = before.clone();
    let outputs = [Id::Left, Id::Right];
    after
        .playback
        .downmix_overrides
        .set(&outputs, Id::Center, Id::Left, f32::NEG_INFINITY);
    after.playback.output.device = Some("Device 1.0".to_owned());
    let added = ConfigPatch::diff(&before, &after).unwrap();
    assert_eq!(added.apply(&before).unwrap(), after);
    let text = added.to_string();
    assert!(
        // A new table comes as a whole.
        text.contains(r#"playback.downmix_overrides."L R" = { "C>L" = -inf }"#),
        "{text}"
    );

    let removed = ConfigPatch::diff(&after, &before).unwrap();
    assert!(removed.changes.iter().all(|c| c.value.is_none()));
    assert_eq!(removed.apply(&after).unwrap(), before);
    assert_eq!(
        value_text(value_at(&after, &path(&["playback", "output", "device"])).as_ref()),
        r#""Device 1.0""#
    );
}

#[test]
fn the_action_changes_the_config_and_a_save_comes_later() {
    let mut model = Model::default();
    assert_eq!(model.save_config_if_due(), None);
    let mut edited = model.user_config.clone();
    edited.playback.fade_ms = 12.0;
    let patch = ConfigPatch::diff(&model.user_config, &edited).unwrap();
    model
        .actions
        .push(crate::model::Action::ChangeConfig(patch));
    model.process_actions().unwrap();
    assert_eq!(model.user_config.playback.fade_ms, 12.0);
    // Not saved yet (a test must not reach the real config file): due within the delay.
    assert!(
        model
            .save_config_if_due()
            .is_some_and(|wait| wait <= SAVE_DELAY)
    );
}
