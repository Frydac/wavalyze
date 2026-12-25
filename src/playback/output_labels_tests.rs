use super::*;
use Id::*;

const W: ChannelOrder = ChannelOrder::Wav;

#[test]
fn defaults_follow_the_wav_layouts() {
    assert_eq!(default_roles(2, W), vec![Some(Left), Some(Right)]);
    assert_eq!(
        default_roles(6, W),
        [Left, Right, Center, LFE, LeftSurround, RightSurround].map(Some)
    );
    assert_eq!(default_roles(8, W).len(), 8);
    assert!(default_roles(8, W).iter().all(Option::is_some));
    assert_eq!(
        default_roles(4, W),
        vec![Some(Left), Some(Right), None, None]
    );
    assert_eq!(default_roles(1, W), vec![Some(Left)]);
}

#[test]
fn alsa_defaults_follow_the_alsa_order() {
    let alsa = ChannelOrder::Alsa;
    assert_eq!(
        default_roles(6, alsa),
        [Left, Right, LeftSurround, RightSurround, Center, LFE].map(Some)
    );
    assert_eq!(
        default_roles(8, alsa),
        [
            Left,
            Right,
            LeftBack,
            RightBack,
            Center,
            LFE,
            LeftSurround,
            RightSurround
        ]
        .map(Some)
    );
    assert_eq!(default_roles(2, alsa), default_roles(2, W));
    assert_eq!(ChannelOrder::for_host("ALSA"), alsa);
    assert_eq!(ChannelOrder::for_host("CoreAudio"), W);
}

#[test]
fn labels_are_per_device_and_a_role_is_on_one_output() {
    let mut labels = OutputLabels::default();
    labels.set("dev", 4, 2, Some(Left), W);
    let (roles, custom) = labels.roles("dev", 4, W);
    assert!(custom);
    assert_eq!(roles, vec![None, Some(Right), Some(Left), None], "L moved");
    assert_eq!(labels.roles("other", 2, W), (default_roles(2, W), false));
    labels.reset("dev");
    assert_eq!(labels.roles("dev", 4, W), (default_roles(4, W), false));
}

#[test]
fn labels_survive_a_smaller_channel_count_and_round_trip_in_toml() {
    let mut labels = OutputLabels::default();
    labels.set("alsa:hw:1", 6, 5, Some(Top), W);
    labels.set("alsa:hw:1", 2, 0, Some(Right), W);
    let (roles, _) = labels.roles("alsa:hw:1", 6, W);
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
    assert_eq!(downmix_outputs(&labelled), (labelled.clone(), false));
    let (roles, fallback) = downmix_outputs(&[Some(Center), Some(Left), None]);
    assert!(fallback);
    assert_eq!(roles, vec![Some(Left), Some(Right), None]);
}
