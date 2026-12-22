use super::*;
use Id::*;

#[test]
fn defaults_follow_the_wav_layouts() {
    assert_eq!(default_roles(2), vec![Some(Left), Some(Right)]);
    assert_eq!(
        default_roles(6),
        [Left, Right, Center, LFE, LeftSurround, RightSurround].map(Some)
    );
    assert_eq!(default_roles(8).len(), 8);
    assert!(default_roles(8).iter().all(Option::is_some));
    assert_eq!(default_roles(4), vec![Some(Left), Some(Right), None, None]);
    assert_eq!(default_roles(1), vec![Some(Left)]);
}

#[test]
fn labels_are_per_device_and_a_role_is_on_one_output() {
    let mut labels = OutputLabels::default();
    labels.set("dev", 4, 2, Some(Left));
    let (roles, custom) = labels.roles("dev", 4);
    assert!(custom);
    assert_eq!(roles, vec![None, Some(Right), Some(Left), None], "L moved");
    assert_eq!(labels.roles("other", 2), (default_roles(2), false));
    labels.reset("dev");
    assert_eq!(labels.roles("dev", 4), (default_roles(4), false));
}

#[test]
fn labels_survive_a_smaller_channel_count_and_round_trip_in_toml() {
    let mut labels = OutputLabels::default();
    labels.set("alsa:hw:1", 6, 5, Some(Top));
    labels.set("alsa:hw:1", 2, 0, Some(Right));
    let (roles, _) = labels.roles("alsa:hw:1", 6);
    assert_eq!(roles[0], Some(Right));
    assert_eq!(roles[1], None, "R moved to output 0");
    assert_eq!(roles[5], Some(Top), "kept beyond the 2 channels");

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Wrapper {
        labels: OutputLabels,
    }
    let text = toml::to_string(&Wrapper {
        labels: labels.clone(),
    })
    .unwrap();
    let back: Wrapper = toml::from_str(&text).unwrap();
    assert_eq!(back.labels, labels, "{text}");
}

#[test]
fn stereo_plays_on_the_labelled_outputs_else_on_the_first_two() {
    let labelled = vec![None, Some(Right), Some(Left)];
    assert_eq!(stereo_routing(&labelled), (labelled.clone(), false));
    let (roles, fallback) = stereo_routing(&[Some(Center), Some(Left), None]);
    assert!(fallback);
    assert_eq!(roles, vec![Some(Left), Some(Right), None]);
}
