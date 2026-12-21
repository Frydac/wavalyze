use std::{f64::consts::TAU, sync::Arc};

use crate::{
    audio::{buffer::Buffer, buffer::BufferE, sample::Ix},
    playback::mixer::{Mixer, OutputGain, Source},
};

const FREQ: f64 = 1000.0;
const AMP: f64 = 0.5;

fn sine_buffer(rate: u32, seconds: f64) -> Arc<BufferE> {
    let mut buffer = Buffer::<f32>::new(rate, 32);
    let n = (f64::from(rate) * seconds) as usize;
    buffer.data = (0..n)
        .map(|i| (AMP * (TAU * FREQ * i as f64 / f64::from(rate)).sin()) as f32)
        .collect();
    Arc::new(BufferE::F32(buffer))
}

/// A mono mixer playing a 1 kHz sine at `rate_in` resampled to `rate_out`.
fn resampled_sine(rate_in: u32, rate_out: u32) -> Mixer {
    let mut mixer = Mixer::new(1);
    mixer.sources.push(Source::new(
        sine_buffer(rate_in, 1.0),
        vec![OutputGain {
            output: 0,
            gain: 1.0,
        }],
    ));
    mixer
        .add_resampled_group(rate_in, rate_out, vec![0])
        .unwrap();
    mixer
}

fn expected(position: Ix, rate_out: u32) -> f32 {
    (AMP * (TAU * FREQ * position as f64 / f64::from(rate_out)).sin()) as f32
}

fn max_error(out: &[f32], start: Ix, rate_out: u32) -> f32 {
    out.iter()
        .enumerate()
        .map(|(i, v)| (v - expected(start + i as Ix, rate_out)).abs())
        .fold(0.0, f32::max)
}

#[test]
fn resampled_sine_keeps_its_pitch_and_timing() {
    for (rate_in, rate_out) in [
        (44_100, 48_000),
        (48_000, 44_100),
        (96_000, 48_000),
        (48_000, 96_000),
        (44_100, 96_000),
        (22_050, 48_000),
        (32_000, 44_100),
        (44_100, 192_000),
    ] {
        let mut mixer = resampled_sine(rate_in, rate_out);
        let mut out = vec![0.0; 4000];
        mixer.render(2000, &mut out);
        let error = max_error(&out, 2000, rate_out);
        assert!(error < 1e-3, "{rate_in} -> {rate_out}: max error {error}");
    }
}

#[test]
fn output_does_not_depend_on_block_size() {
    let mut whole = resampled_sine(44_100, 48_000);
    let mut expected_out = vec![0.0; 3000];
    whole.render(1000, &mut expected_out);

    let mut parts = resampled_sine(44_100, 48_000);
    let mut got = Vec::new();
    let mut position = 1000;
    for size in [7, 100, 1, 1500, 1392] {
        let mut out = vec![0.0; size];
        parts.render(position, &mut out);
        position += size as Ix;
        got.extend(out);
    }
    let error = got
        .iter()
        .zip(&expected_out)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(error < 1e-6, "max difference {error}");
}

#[test]
fn a_jump_in_position_is_a_seek() {
    let mut mixer = resampled_sine(44_100, 48_000);
    let mut out = vec![0.0; 500];
    mixer.render(0, &mut out);
    mixer.render(30_000, &mut out);
    let error = max_error(&out, 30_000, 48_000);
    assert!(error < 1e-3, "max error after seek {error}");
}

#[test]
fn blocks_longer_than_the_maximum_are_rendered_in_parts() {
    let mut mixer = resampled_sine(44_100, 48_000);
    let mut out = vec![0.0; crate::playback::mixer::MAX_BLOCK_FRAMES * 2 + 10];
    mixer.render(1000, &mut out);
    assert!(max_error(&out, 1000, 48_000) < 1e-3);
}

#[test]
fn end_is_in_output_frames() {
    let mixer = resampled_sine(44_100, 48_000);
    assert_eq!(mixer.end(), 48_000);
}
