use std::sync::Arc;

use super::*;
use crate::{
    audio::{Id, buffer::Buffer, buffer::BufferE},
    playback::downmix::{DefaultDownmix, DownmixEngine, STEREO_OUTPUTS, bind},
};

fn f32_buffer(data: &[f32]) -> Arc<BufferE> {
    let mut buffer = Buffer::<f32>::new(48_000, 32);
    buffer.data = data.to_vec();
    Arc::new(BufferE::F32(buffer))
}

fn out_gain(output: usize, gain: f32) -> OutputGain {
    OutputGain { output, gain }
}

fn render(mixer: &mut Mixer, position: Ix, nr_frames: usize) -> Vec<f32> {
    let mut out = vec![f32::NAN; nr_frames * mixer.nr_outputs];
    mixer.render(position, &mut out);
    out
}

#[test]
fn one_source_to_both_outputs() {
    let mut mixer = Mixer::new(2);
    mixer.sources.push(Source::new(
        f32_buffer(&[0.1, 0.2, 0.3]),
        vec![out_gain(0, 1.0), out_gain(1, 0.5)],
    ));
    assert_eq!(
        render(&mut mixer, 0, 3),
        vec![0.1, 0.05, 0.2, 0.1, 0.3, 0.15]
    );
}

#[test]
fn sources_are_summed() {
    let mut mixer = Mixer::new(1);
    mixer.sources.push(Source::new(
        f32_buffer(&[0.25, 0.25]),
        vec![out_gain(0, 1.0)],
    ));
    mixer.sources.push(Source::new(
        f32_buffer(&[0.5, -0.5]),
        vec![out_gain(0, 1.0)],
    ));
    assert_eq!(render(&mut mixer, 0, 2), vec![0.75, -0.25]);
}

#[test]
fn silence_outside_the_buffer() {
    let mut mixer = Mixer::new(1);
    mixer
        .sources
        .push(Source::new(f32_buffer(&[1.0, 2.0]), vec![out_gain(0, 1.0)]));
    assert_eq!(
        render(&mut mixer, -2, 6),
        vec![0.0, 0.0, 1.0, 2.0, 0.0, 0.0]
    );
    assert_eq!(render(&mut mixer, 10, 2), vec![0.0, 0.0]);
}

#[test]
fn offset_follows_the_track_convention() {
    // Timeline index n reads buffer index n + offset.
    let mut mixer = Mixer::new(1);
    let mut source = Source::new(f32_buffer(&[1.0, 2.0, 3.0]), vec![out_gain(0, 1.0)]);
    source.offset = 1;
    mixer.sources.push(source);
    assert_eq!(render(&mut mixer, 0, 3), vec![2.0, 3.0, 0.0]);
}

#[test]
fn integer_buffers_are_normalised() {
    let mut buffer = Buffer::<i16>::new(48_000, 16);
    buffer.data = vec![i16::MIN, 0, 16_384];
    let mut mixer = Mixer::new(1);
    mixer.sources.push(Source::new(
        Arc::new(BufferE::I16(buffer)),
        vec![out_gain(0, 1.0)],
    ));
    assert_eq!(render(&mut mixer, 0, 3), vec![-1.0, 0.0, 0.5]);
}

#[test]
fn source_and_master_gain_multiply() {
    let mut mixer = Mixer::new(1);
    let mut source = Source::new(f32_buffer(&[1.0]), vec![out_gain(0, 0.5)]);
    source.gain = 0.5;
    source.gain_target = 0.5;
    mixer.sources.push(source);
    mixer.master_gain = 2.0;
    assert_eq!(render(&mut mixer, 0, 1), vec![0.5]);
}

#[test]
fn gain_changes_ramp_over_the_fade_length() {
    let mut mixer = Mixer::new(1);
    mixer
        .sources
        .push(Source::new(f32_buffer(&[1.0; 8]), vec![out_gain(0, 1.0)]));
    mixer.set_ramp_frames(4);
    mixer.set_gain(0, 0.0);
    assert_eq!(
        render(&mut mixer, 0, 6),
        vec![0.75, 0.5, 0.25, 0.0, 0.0, 0.0]
    );
    // A new mixer starts at its gain without a ramp.
    mixer.set_gain(0, 0.5);
    mixer.settle_levels();
    assert_eq!(render(&mut mixer, 6, 2), vec![0.5, 0.5]);
}

#[test]
fn inaudible_sources_are_silent_at_once_without_a_ramp() {
    let mut mixer = Mixer::new(1);
    for value in [1.0, 2.0, 4.0] {
        mixer
            .sources
            .push(Source::new(f32_buffer(&[value]), vec![out_gain(0, 1.0)]));
    }
    assert_eq!(render(&mut mixer, 0, 1), vec![7.0]);
    mixer.set_audible(0, false);
    assert_eq!(render(&mut mixer, 0, 1), vec![6.0]);
    mixer.set_audible(0, true);
    mixer.set_audible(2, false);
    assert_eq!(render(&mut mixer, 0, 1), vec![3.0]);
}

#[test]
fn audibility_changes_ramp() {
    let mut mixer = Mixer::new(1);
    mixer
        .sources
        .push(Source::new(f32_buffer(&[1.0; 8]), vec![out_gain(0, 1.0)]));
    mixer.set_ramp_frames(4);
    mixer.set_audible(0, false);
    assert_eq!(
        render(&mut mixer, 0, 6),
        vec![0.75, 0.5, 0.25, 0.0, 0.0, 0.0]
    );
    mixer.set_audible(0, true);
    assert_eq!(render(&mut mixer, 6, 2), vec![0.25, 0.5]);
    // A new mixer starts at its audibility.
    mixer.set_audible(0, false);
    mixer.settle_levels();
    assert_eq!(render(&mut mixer, 0, 1), vec![0.0]);
}

#[test]
fn mono_crossfades_between_the_downmix_and_the_mono_wires() {
    let mut mixer = Mixer::new(2);
    let mut source = Source::new(f32_buffer(&[1.0; 8]), vec![out_gain(0, 0.5)]);
    source.mono_outputs = vec![out_gain(0, 1.0), out_gain(1, 1.0)];
    mixer.sources.push(source);
    mixer.set_ramp_frames(2);
    assert_eq!(render(&mut mixer, 0, 1), vec![0.5, 0.0]);
    mixer.set_mono(0, true);
    assert_eq!(
        render(&mut mixer, 1, 3),
        vec![0.75, 0.5, 1.0, 1.0, 1.0, 1.0]
    );
    // A new mixer starts in its mono state.
    mixer.set_mono(0, false);
    mixer.settle_levels();
    assert_eq!(render(&mut mixer, 0, 1), vec![0.5, 0.0]);
}

fn new_wires(outputs: Vec<OutputGain>, mono_outputs: Vec<OutputGain>) -> Wires {
    Wires {
        outputs: vec![outputs],
        mono_outputs: vec![mono_outputs],
    }
}

#[test]
fn new_wires_crossfade_and_return_the_old_ones() {
    let mut mixer = Mixer::new(2);
    mixer
        .sources
        .push(Source::new(f32_buffer(&[1.0; 8]), vec![out_gain(0, 1.0)]));
    mixer.set_ramp_frames(2);
    assert_eq!(render(&mut mixer, 0, 1), vec![1.0, 0.0]);
    // A wire changes gain, another one is added.
    let mut wires = new_wires(vec![out_gain(0, 0.5), out_gain(1, 1.0)], Vec::new());
    mixer.set_wires(&mut wires);
    assert_eq!(
        render(&mut mixer, 1, 3),
        vec![0.75, 0.5, 0.5, 1.0, 0.5, 1.0]
    );
    let source = &mixer.sources[0];
    assert!(!source.rewiring);
    assert_eq!(source.outputs, vec![out_gain(0, 0.5), out_gain(1, 1.0)]);
    // The caller got empty vectors back; the old wires stay in the source until the next change.
    assert_eq!(wires.outputs, vec![Vec::new()]);
    assert_eq!(source.next_outputs, vec![out_gain(0, 1.0)]);
}

#[test]
fn new_wires_during_a_crossfade_end_it_and_reach_the_mono_wires() {
    let mut mixer = Mixer::new(2);
    let mut source = Source::new(f32_buffer(&[1.0; 8]), vec![out_gain(0, 1.0)]);
    source.mono_outputs = vec![out_gain(0, 1.0)];
    source.mono = true;
    mixer.sources.push(source);
    mixer.set_ramp_frames(4);
    mixer.settle_levels();
    mixer.set_wires(&mut new_wires(
        vec![out_gain(0, 0.5)],
        vec![out_gain(1, 1.0)],
    ));
    assert_eq!(render(&mut mixer, 0, 1), vec![0.75, 0.25]);
    // The running crossfade ends: the second change starts from the first one's wires.
    mixer.set_wires(&mut new_wires(
        vec![out_gain(0, 0.5)],
        vec![out_gain(1, 0.5)],
    ));
    assert_eq!(render(&mut mixer, 1, 1), vec![0.0, 0.875]);
    // A new mixer starts on its wires.
    mixer.settle_levels();
    assert_eq!(mixer.sources[0].mono_outputs, vec![out_gain(1, 0.5)]);
}

#[test]
fn outputs_beyond_the_mixer_are_ignored() {
    let mut mixer = Mixer::new(1);
    mixer.sources.push(Source::new(
        f32_buffer(&[1.0]),
        vec![out_gain(0, 1.0), out_gain(3, 1.0)],
    ));
    assert_eq!(render(&mut mixer, 0, 1), vec![1.0]);
}

#[test]
fn five_one_downmix_end_to_end() {
    // One sample per channel: L R C LFE Ls Rs.
    let roles = [
        Id::Left,
        Id::Right,
        Id::Center,
        Id::LFE,
        Id::LeftSurround,
        Id::RightSurround,
    ];
    let values = [0.1, 0.2, 0.3, 0.9, 0.4, 0.5];
    let plan = DefaultDownmix::default().plan(&roles, &STEREO_OUTPUTS);
    let wires = bind(&plan, &roles, &STEREO_OUTPUTS);
    let mut mixer = Mixer::new(2);
    for (input, value) in values.into_iter().enumerate() {
        mixer.sources.push(Source::new(
            f32_buffer(&[value]),
            output_gains_for_input(&wires, input),
        ));
    }
    let out = render(&mut mixer, 0, 1);
    let m3 = crate::playback::downmix::MINUS_3_DB;
    let expected = [0.1 + m3 * (0.3 + 0.9 + 0.4), 0.2 + m3 * (0.3 + 0.9 + 0.5)];
    for (got, want) in out.iter().zip(expected) {
        assert!((got - want).abs() < 1e-6, "{out:?} vs {expected:?}");
    }
}
