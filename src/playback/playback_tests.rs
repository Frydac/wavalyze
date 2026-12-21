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
    let mut mixer = build_mixer(&request, 2, MonoTarget::LeftRight, 48_000).unwrap();
    assert_eq!(render(&mut mixer, 1), vec![0.1, 0.2]);
}

#[test]
fn single_track_plays_on_both_sides() {
    let request = PlayRequest {
        sample_rate: 48_000,
        tracks: vec![track(&[0.5], None)],
    };
    let mut mixer = build_mixer(&request, 2, MonoTarget::LeftRight, 48_000).unwrap();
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
    let mut mixer = build_mixer(&request, 4, MonoTarget::LeftRight, 48_000).unwrap();
    assert_eq!(render(&mut mixer, 1), vec![0.1, 0.2, 0.0, 0.0]);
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
    let mut mixer = build_mixer(&request, 2, MonoTarget::LeftRight, 48_000).unwrap();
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
    };
    let request = PlayRequest {
        sample_rate: 48_000,
        tracks: vec![track(&[0.0; 480], None), slow.clone(), slow],
    };
    let mixer = build_mixer(&request, 2, MonoTarget::LeftRight, 48_000).unwrap();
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
    let mixer = build_mixer(&request, 1, MonoTarget::LeftRight, 48_000).unwrap();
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
            PlayRequest {
                sample_rate: rate,
                tracks: vec![track(&sine, None)],
            },
            0.0,
            None,
            None,
        )
        .expect("playback starts");
    std::thread::sleep(std::time::Duration::from_millis(250));
    let position = playback.position().expect("stream is open");
    assert!(position > 0, "playhead did not move");
    assert!(playback.is_playing());
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(
        !playback.is_playing(),
        "stops at the end, position {:?}",
        playback.position()
    );
}
