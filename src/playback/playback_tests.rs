use std::sync::Arc;

use super::*;
use crate::audio::buffer::Buffer;

fn track(data: &[f32], role: Option<Id>) -> TrackInput {
    let mut buffer = Buffer::<f32>::new(48_000, 32);
    buffer.data = data.to_vec();
    TrackInput {
        buffer: Arc::new(BufferE::F32(buffer)),
        role,
        offset: 0,
        group: 0,
        key: 0,
        audible: true,
        mono: false,
        gain_db: 0.0,
    }
}

fn render(mixer: &mut Mixer, nr_frames: usize) -> Vec<f32> {
    let mut out = vec![f32::NAN; nr_frames * mixer.nr_outputs];
    mixer.render(0, &mut out);
    out
}

#[test]
fn stereo_file_without_roles_plays_left_right() {
    let request = PlayRequest {
        sample_rate: 48_000,
        tracks: vec![track(&[0.1], None), track(&[0.2], None)],
    };
    let mut mixer = build_mixer(
        &request,
        &output_labels::default_roles(2, output_labels::ChannelOrder::Wav),
        MonoTarget::LeftRight,
        48_000,
    )
    .unwrap();
    assert_eq!(render(&mut mixer, 1), vec![0.1, 0.2]);
}

#[test]
fn single_track_plays_on_both_sides() {
    let request = PlayRequest {
        sample_rate: 48_000,
        tracks: vec![track(&[0.5], None)],
    };
    let mut mixer = build_mixer(
        &request,
        &output_labels::default_roles(2, output_labels::ChannelOrder::Wav),
        MonoTarget::LeftRight,
        48_000,
    )
    .unwrap();
    assert_eq!(render(&mut mixer, 1), vec![0.5, 0.5]);
}

#[test]
fn extra_device_outputs_stay_silent() {
    let request = PlayRequest {
        sample_rate: 48_000,
        tracks: vec![
            track(&[0.1], Some(Id::Left)),
            track(&[0.2], Some(Id::Right)),
        ],
    };
    let mut mixer = build_mixer(
        &request,
        &output_labels::default_roles(4, output_labels::ChannelOrder::Wav),
        MonoTarget::LeftRight,
        48_000,
    )
    .unwrap();
    assert_eq!(render(&mut mixer, 1), vec![0.1, 0.2, 0.0, 0.0]);
}

#[test]
fn the_downmix_plays_on_the_outputs_labelled_l_and_r_and_c_for_mono() {
    let request = PlayRequest {
        sample_rate: 48_000,
        tracks: vec![
            track(&[0.1], Some(Id::Left)),
            track(&[0.2], Some(Id::Right)),
            track(&[0.3], Some(Id::Mono)),
        ],
    };
    let roles = [None, Some(Id::Center), Some(Id::Left), Some(Id::Right)];
    let mut mixer = build_mixer(&request, &roles, MonoTarget::LeftRight, 48_000).unwrap();
    assert_eq!(render(&mut mixer, 1), vec![0.0, 0.0, 0.4, 0.5]);
    let mut mixer = build_mixer(&request, &roles, MonoTarget::CenterWhenAvailable, 48_000).unwrap();
    assert_eq!(render(&mut mixer, 1), vec![0.0, 0.3, 0.1, 0.2]);
    // Without L and R labels: the first two outputs.
    let roles = [Some(Id::Center), None, None];
    let mut mixer = build_mixer(&request, &roles, MonoTarget::LeftRight, 48_000).unwrap();
    assert_eq!(render(&mut mixer, 1), vec![0.4, 0.5, 0.0]);
}

#[test]
fn tracks_played_as_mono_ignore_their_role() {
    let mut tracks = vec![
        track(&[0.125], Some(Id::Left)),
        track(&[0.25], Some(Id::LFE)),
        track(&[0.5], Some(Id::Center)),
    ];
    tracks[1].mono = true;
    tracks[2].mono = true;
    let request = PlayRequest {
        sample_rate: 48_000,
        tracks,
    };
    let roles = [Some(Id::Left), Some(Id::Right), Some(Id::Center)];
    // LFE and C at 0 dB on L and R, L on its side.
    let mut mixer = build_mixer(&request, &roles, MonoTarget::LeftRight, 48_000).unwrap();
    assert_eq!(render(&mut mixer, 1), vec![0.875, 0.75, 0.0]);
    let mut mixer = build_mixer(&request, &roles, MonoTarget::CenterWhenAvailable, 48_000).unwrap();
    assert_eq!(render(&mut mixer, 1), vec![0.125, 0.0, 0.75]);
}

#[test]
fn roles_are_resolved_per_group() {
    // Two role-less stereo files: each plays L/R. One group of four would play as mono.
    let mut tracks = vec![
        track(&[0.1], None),
        track(&[0.2], None),
        track(&[0.3], None),
        track(&[0.4], None),
    ];
    tracks[2].group = 1;
    tracks[3].group = 1;
    let request = PlayRequest {
        sample_rate: 48_000,
        tracks,
    };
    let mut mixer = build_mixer(
        &request,
        &output_labels::default_roles(2, output_labels::ChannelOrder::Wav),
        MonoTarget::LeftRight,
        48_000,
    )
    .unwrap();
    let out = render(&mut mixer, 1);
    assert!(
        (out[0] - 0.4).abs() < 1e-6 && (out[1] - 0.6).abs() < 1e-6,
        "{out:?}"
    );
}

#[test]
fn fade_frames_follow_the_sample_rate() {
    let config = PlaybackConfig::default();
    assert_eq!(config.fade_ms, 5.0);
    assert_eq!(config.fade_frames(48_000), 240);
    assert_eq!(config.fade_frames(96_000), 480);
    let off = PlaybackConfig {
        fade_ms: 0.0,
        ..config
    };
    assert_eq!(off.fade_frames(48_000), 0);
}

#[test]
fn tracks_at_other_rates_are_resampled_per_group() {
    let mut buffer = crate::audio::buffer::Buffer::<f32>::new(44_100, 32);
    buffer.data = vec![0.0; 441];
    let slow = TrackInput {
        buffer: Arc::new(BufferE::F32(buffer)),
        role: None,
        offset: 0,
        group: 1,
        key: 1,
        audible: true,
        mono: false,
        gain_db: 0.0,
    };
    let request = PlayRequest {
        sample_rate: 48_000,
        tracks: vec![track(&[0.0; 480], None), slow.clone(), slow],
    };
    let mixer = build_mixer(
        &request,
        &output_labels::default_roles(2, output_labels::ChannelOrder::Wav),
        MonoTarget::LeftRight,
        48_000,
    )
    .unwrap();
    let resampled: Vec<bool> = mixer.sources.iter().map(|s| s.resampled).collect();
    assert_eq!(resampled, vec![false, true, true]);
    // 441 frames at 44.1 kHz last 480 frames at 48 kHz.
    assert_eq!(mixer.end(), 480);
}

#[test]
fn track_offset_is_kept() {
    let mut input = track(&[1.0, 2.0], None);
    input.offset = 1;
    let request = PlayRequest {
        sample_rate: 48_000,
        tracks: vec![input],
    };
    let mixer = build_mixer(
        &request,
        &output_labels::default_roles(1, output_labels::ChannelOrder::Wav),
        MonoTarget::LeftRight,
        48_000,
    )
    .unwrap();
    assert_eq!(mixer.sources[0].offset, 1);
}

/// Needs a real output device; run with `cargo test plays_on_the_device -- --ignored`.
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "needs an audio output device"]
fn plays_on_the_device_and_moves_the_playhead() {
    let rate = 48_000;
    let sine: Vec<f32> = (0..rate / 2)
        .map(|n| 0.1 * (n as f32 * 660.0 * std::f32::consts::TAU / rate as f32).sin())
        .collect();
    let mut playback = Playback::default();
    playback
        .play(
            &PlaybackConfig::default(),
            PlayRequest {
                sample_rate: rate,
                tracks: vec![track(&sine, None)],
            },
            0.0,
            None,
            &Transport::default(),
        )
        .expect("playback starts");
    std::thread::sleep(std::time::Duration::from_millis(250));
    let position = playback.position_seconds().expect("stream is open");
    assert!(position > 0.0, "playhead did not move");
    assert!(playback.is_playing());
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(
        !playback.is_playing(),
        "stops at the end, position {:?}",
        playback.position_seconds()
    );
}

/// Needs a real output device; run with `cargo test test_signal_on_the_device -- --ignored`.
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "needs an audio output device"]
fn test_signal_on_the_device_moves_between_outputs_and_stops_for_playback() {
    let config = PlaybackConfig::default();
    let mut playback = Playback::default();
    playback
        .set_test_output(Some(0), &config.output)
        .expect("test signal starts");
    assert_eq!(playback.test_output(), Some(0));
    std::thread::sleep(std::time::Duration::from_millis(300));
    playback.set_test_output(Some(1), &config.output).unwrap();
    assert_eq!(playback.test_output(), Some(1));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(playback.set_test_output(Some(99), &config.output).is_err());
    assert!(playback.problem().is_some());
    let sine = vec![0.0; 4800];
    playback
        .play(
            &config,
            PlayRequest {
                sample_rate: 48_000,
                tracks: vec![track(&sine, None)],
            },
            0.0,
            None,
            &Transport::default(),
        )
        .expect("playback starts");
    assert_eq!(
        playback.test_output(),
        None,
        "playback stops the test signal"
    );
}

#[test]
fn only_label_changes_keep_the_test_signal_stream() {
    let a = OutputConfig::default();
    let mut b = a.clone();
    b.set_label(2, 0, Some(Id::Right));
    assert!(a.same_stream(&b));
    b.channels = Some(6);
    assert!(!a.same_stream(&b));
}

#[test]
fn output_config_round_trips_in_toml_and_old_configs_load() {
    let config = PlaybackConfig {
        output: OutputConfig {
            host: Some("ALSA".into()),
            device: Some("alsa:pipewire".into()),
            sample_rate: OutputRate::Fixed(48_000),
            channels: Some(6),
            buffer_frames: Some(512),
            labels: {
                let mut labels = output_labels::OutputLabels::default();
                labels.set(
                    "ALSA | alsa:pipewire",
                    6,
                    4,
                    Some(Id::Top),
                    output_labels::ChannelOrder::Alsa,
                );
                labels
            },
        },
        ..Default::default()
    };
    let text = toml::to_string(&config).unwrap();
    assert_eq!(toml::from_str::<PlaybackConfig>(&text).unwrap(), config);
    // A config saved before the output settings existed.
    let old: PlaybackConfig = toml::from_str("fade_ms = 5.0\nmono = \"LeftRight\"\n").unwrap();
    assert_eq!(old.output, OutputConfig::default());
    assert_eq!(OutputRate::FollowFile.for_file(44_100), 44_100);
    assert_eq!(OutputRate::Fixed(48_000).for_file(44_100), 48_000);
}

#[test]
fn play_starts_at_the_cursor_inside_the_playing_region_else_at_its_start() {
    let region = 1.0..2.0;
    assert_eq!(start_position(1.5, Some(&region), 10.0), 1.5);
    assert_eq!(start_position(1.0, Some(&region), 10.0), 1.0);
    assert_eq!(start_position(0.5, Some(&region), 10.0), 1.0);
    assert_eq!(
        start_position(2.0, Some(&region), 10.0),
        1.0,
        "end is outside"
    );
    assert_eq!(start_position(5.0, None, 10.0), 5.0);
    assert_eq!(
        start_position(10.0, None, 10.0),
        0.0,
        "past the end starts over"
    );
}

#[test]
fn the_loop_region_plays_when_looping_else_the_selection() {
    let (selection, loop_region) = (Some(1), Some(2));
    assert_eq!(playing_region(true, selection, loop_region), Some(2));
    assert_eq!(playing_region(false, selection, loop_region), Some(1));
    assert_eq!(
        playing_region(true, selection, None),
        None,
        "loop everything"
    );
}

#[test]
fn a_missing_chosen_device_is_an_error_not_another_device() {
    let rate = 48_000;
    let silence = vec![0.0f32; rate as usize / 10];
    let config = PlaybackConfig {
        output: OutputConfig {
            device: Some("alsa:no-such-device".to_owned()),
            ..OutputConfig::default()
        },
        ..PlaybackConfig::default()
    };
    let mut playback = Playback::default();
    let result = playback.play(
        &config,
        PlayRequest {
            sample_rate: rate,
            tracks: vec![track(&silence, None)],
        },
        0.0,
        None,
        &Transport::default(),
    );
    assert!(result.is_err());
    assert!(playback.stream_description().is_none(), "nothing opened");
    assert!(playback.problem().is_some(), "the transport says why");
    assert!(!playback.close_if_stopped());
}

#[test]
fn routing_applies_the_overrides_of_the_labelled_layout() {
    // A device labelled R, L (swapped): the override for C to L lands on output 1.
    let mut downmix = Downmix::default();
    downmix
        .overrides
        .set(&[Id::Left, Id::Right], Id::Center, Id::Left, 0.0);
    downmix.overrides.set(
        &[Id::Left, Id::Right],
        Id::Center,
        Id::Right,
        f32::NEG_INFINITY,
    );
    let routing = routing(
        &[(Some(Id::Center), 0)],
        &[Some(Id::Right), Some(Id::Left)],
        &downmix,
    );
    assert_eq!(routing.wires, vec![downmix::Wire::new(0, 1, 1.0)]);
}
