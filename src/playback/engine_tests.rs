use std::sync::Arc;

use super::*;
use crate::{
    audio::{buffer::Buffer, buffer::BufferE},
    playback::mixer::{OutputGain, Source},
};

fn mono_mixer(data: &[f32]) -> Box<Mixer> {
    let mut buffer = Buffer::<f32>::new(48_000, 32);
    buffer.data = data.to_vec();
    let mut mixer = Mixer::new(1);
    mixer.sources.push(Source::new(
        Arc::new(BufferE::F32(buffer)),
        vec![OutputGain {
            output: 0,
            gain: 1.0,
        }],
    ));
    Box::new(mixer)
}

fn block(callback: &mut Callback, nr_frames: usize) -> Vec<f32> {
    let mut out = vec![f32::NAN; nr_frames * callback.nr_outputs()];
    callback.process(&mut out);
    out
}

#[test]
fn silent_until_play() {
    let (mut engine, mut callback) = new(1);
    engine
        .send(Command::SetMixer(mono_mixer(&[1.0, 2.0])))
        .unwrap();
    assert_eq!(block(&mut callback, 2), vec![0.0, 0.0]);
    assert!(!engine.is_playing());
    assert_eq!(engine.position(), 0);
}

#[test]
fn plays_advances_and_publishes_the_position() {
    let (mut engine, mut callback) = new(1);
    engine
        .send(Command::SetMixer(mono_mixer(&[1.0, 2.0, 3.0, 4.0])))
        .unwrap();
    engine.send(Command::Play).unwrap();
    assert_eq!(block(&mut callback, 2), vec![1.0, 2.0]);
    assert!(engine.is_playing());
    assert_eq!(engine.position(), 2);
    assert_eq!(block(&mut callback, 2), vec![3.0, 4.0]);
}

#[test]
fn stops_at_the_end() {
    let (mut engine, mut callback) = new(1);
    engine
        .send(Command::SetMixer(mono_mixer(&[1.0, 2.0, 3.0])))
        .unwrap();
    engine.send(Command::Play).unwrap();
    assert_eq!(block(&mut callback, 4), vec![1.0, 2.0, 3.0, 0.0]);
    assert!(!engine.is_playing());
    assert_eq!(block(&mut callback, 2), vec![0.0, 0.0]);
    // Play at the end does nothing until a seek.
    engine.send(Command::Play).unwrap();
    block(&mut callback, 1);
    assert!(!engine.is_playing());
}

#[test]
fn pause_keeps_the_position_and_seek_moves_it() {
    let (mut engine, mut callback) = new(1);
    engine
        .send(Command::SetMixer(mono_mixer(&[1.0, 2.0, 3.0, 4.0])))
        .unwrap();
    engine.send(Command::Play).unwrap();
    block(&mut callback, 1);
    engine.send(Command::Pause).unwrap();
    assert_eq!(block(&mut callback, 2), vec![0.0, 0.0]);
    assert_eq!(engine.position(), 1);
    engine.send(Command::Seek(3)).unwrap();
    engine.send(Command::Play).unwrap();
    assert_eq!(block(&mut callback, 1), vec![4.0]);
}

#[test]
fn replaced_mixers_are_returned_for_freeing() {
    let (mut engine, mut callback) = new(1);
    engine.send(Command::SetMixer(mono_mixer(&[1.0]))).unwrap();
    engine.send(Command::SetMixer(mono_mixer(&[2.0]))).unwrap();
    block(&mut callback, 1);
    // The initial empty mixer and the first one came back.
    assert_eq!(engine.garbage.slots(), 2);
    engine.collect_garbage();
    assert_eq!(engine.garbage.slots(), 0);
    // So do the wires a downmix change replaces.
    engine
        .send(Command::SetWires(Box::new(Wires {
            outputs: vec![Vec::new()],
            mono_outputs: vec![Vec::new()],
        })))
        .unwrap();
    block(&mut callback, 1);
    assert!(matches!(engine.garbage.pop(), Ok(Garbage::Wires(_))));
}

#[test]
fn set_mixer_keeps_the_stream_output_count() {
    let (mut engine, mut callback) = new(2);
    engine.send(Command::SetMixer(mono_mixer(&[1.0]))).unwrap();
    engine.send(Command::Play).unwrap();
    assert_eq!(block(&mut callback, 1), vec![1.0, 0.0]);
}

fn ones(nr_frames: usize) -> Box<Mixer> {
    mono_mixer(&vec![1.0; nr_frames])
}

fn faded(fade_frames: u32, data_frames: usize) -> (Engine, Callback) {
    let (mut engine, callback) = new(1);
    engine.send(Command::SetFadeFrames(fade_frames)).unwrap();
    engine.send(Command::SetMixer(ones(data_frames))).unwrap();
    (engine, callback)
}

#[test]
fn play_fades_in() {
    let (mut engine, mut callback) = faded(4, 100);
    engine.send(Command::Play).unwrap();
    assert_eq!(
        block(&mut callback, 6),
        vec![0.25, 0.5, 0.75, 1.0, 1.0, 1.0]
    );
}

#[test]
fn pause_fades_out_then_stops() {
    let (mut engine, mut callback) = faded(4, 100);
    engine.send(Command::Play).unwrap();
    block(&mut callback, 8);
    engine.send(Command::Pause).unwrap();
    assert_eq!(
        block(&mut callback, 6),
        vec![0.75, 0.5, 0.25, 0.0, 0.0, 0.0]
    );
    assert!(!engine.is_playing());
    // The position is where the fade-out ended.
    assert_eq!(engine.position(), 12);
    assert_eq!(block(&mut callback, 2), vec![0.0, 0.0]);
}

#[test]
fn fade_out_can_span_blocks() {
    let (mut engine, mut callback) = faded(4, 100);
    engine.send(Command::Play).unwrap();
    block(&mut callback, 8);
    engine.send(Command::Pause).unwrap();
    assert_eq!(block(&mut callback, 2), vec![0.75, 0.5]);
    assert!(engine.is_playing());
    assert_eq!(block(&mut callback, 3), vec![0.25, 0.0, 0.0]);
    assert!(!engine.is_playing());
}

#[test]
fn seek_while_playing_fades_out_jumps_and_fades_in() {
    let mut buffer: Vec<f32> = vec![1.0; 50];
    buffer.extend(vec![2.0; 50]);
    let (mut engine, mut callback) = new(1);
    engine.send(Command::SetFadeFrames(2)).unwrap();
    engine.send(Command::SetMixer(mono_mixer(&buffer))).unwrap();
    engine.send(Command::Play).unwrap();
    block(&mut callback, 4);
    engine.send(Command::Seek(60)).unwrap();
    // Fade out on the old position, then the same block goes on at the new one, fading in.
    assert_eq!(block(&mut callback, 3), vec![0.5, 0.0, 1.0]);
    assert_eq!(block(&mut callback, 3), vec![2.0, 2.0, 2.0]);
    assert_eq!(engine.position(), 64);
}

#[test]
fn seek_during_a_pause_fade_stays_paused_at_the_new_position() {
    let (mut engine, mut callback) = faded(4, 100);
    engine.send(Command::Play).unwrap();
    block(&mut callback, 8);
    engine.send(Command::Pause).unwrap();
    engine.send(Command::Seek(50)).unwrap();
    block(&mut callback, 6);
    assert!(!engine.is_playing());
    block(&mut callback, 1);
    assert_eq!(engine.position(), 50);
    engine.send(Command::Play).unwrap();
    assert_eq!(block(&mut callback, 2), vec![0.25, 0.5]);
}

#[test]
fn play_during_a_pause_fade_fades_back_in() {
    let (mut engine, mut callback) = faded(4, 100);
    engine.send(Command::Play).unwrap();
    block(&mut callback, 8);
    engine.send(Command::Pause).unwrap();
    assert_eq!(block(&mut callback, 2), vec![0.75, 0.5]);
    engine.send(Command::Play).unwrap();
    assert_eq!(block(&mut callback, 3), vec![0.75, 1.0, 1.0]);
    assert!(engine.is_playing());
}

fn ramp(nr_frames: usize) -> Box<Mixer> {
    mono_mixer(&(0..nr_frames).map(|n| n as f32).collect::<Vec<_>>())
}

fn region(start: Ix, end: Ix) -> Option<Region> {
    Some(Region { start, end })
}

#[test]
fn a_region_stops_at_its_end() {
    let (mut engine, mut callback) = new(1);
    engine.send(Command::SetMixer(ramp(100))).unwrap();
    engine
        .send(Command::SetRegion {
            region: region(10, 13),
            looping: false,
        })
        .unwrap();
    engine.send(Command::Seek(10)).unwrap();
    engine.send(Command::Play).unwrap();
    assert_eq!(block(&mut callback, 5), vec![10.0, 11.0, 12.0, 0.0, 0.0]);
    assert!(!engine.is_playing());
    assert_eq!(engine.position(), 13);
}

#[test]
fn a_loop_repeats_without_a_gap() {
    let (mut engine, mut callback) = new(1);
    engine.send(Command::SetMixer(ramp(100))).unwrap();
    engine
        .send(Command::SetRegion {
            region: region(10, 13),
            looping: true,
        })
        .unwrap();
    engine.send(Command::Seek(11)).unwrap();
    engine.send(Command::Play).unwrap();
    assert_eq!(
        block(&mut callback, 7),
        vec![11.0, 12.0, 10.0, 11.0, 12.0, 10.0, 11.0]
    );
    assert!(engine.is_playing());
    assert_eq!(engine.position(), 12);
}

#[test]
fn a_loop_fades_out_to_its_end_and_in_from_its_start() {
    let (mut engine, mut callback) = faded(2, 100);
    engine
        .send(Command::SetRegion {
            region: region(0, 6),
            looping: true,
        })
        .unwrap();
    engine.send(Command::Play).unwrap();
    // In over 2 frames, out over the last 2 frames before the end, then in again.
    assert_eq!(
        block(&mut callback, 8),
        vec![0.5, 1.0, 1.0, 1.0, 0.5, 0.0, 0.5, 1.0]
    );
    assert_eq!(engine.position(), 2);
}

#[test]
fn looping_without_a_region_repeats_everything() {
    let (mut engine, mut callback) = new(1);
    engine.send(Command::SetMixer(ramp(3))).unwrap();
    engine
        .send(Command::SetRegion {
            region: None,
            looping: true,
        })
        .unwrap();
    engine.send(Command::Play).unwrap();
    assert_eq!(
        block(&mut callback, 7),
        vec![0.0, 1.0, 2.0, 0.0, 1.0, 2.0, 0.0]
    );
}

#[test]
fn a_one_frame_loop_with_fades_still_advances() {
    let (mut engine, mut callback) = faded(64, 100);
    engine
        .send(Command::SetRegion {
            region: region(5, 6),
            looping: true,
        })
        .unwrap();
    engine.send(Command::Seek(5)).unwrap();
    engine.send(Command::Play).unwrap();
    let out = block(&mut callback, 8);
    assert!(out.iter().all(|s| s.is_finite()), "{out:?}");
    assert!(engine.is_playing());
}

#[test]
fn turning_the_loop_off_while_playing_stops_at_the_region_end() {
    let (mut engine, mut callback) = new(1);
    engine.send(Command::SetMixer(ramp(100))).unwrap();
    engine
        .send(Command::SetRegion {
            region: region(0, 4),
            looping: true,
        })
        .unwrap();
    engine.send(Command::Play).unwrap();
    assert_eq!(block(&mut callback, 6), vec![0.0, 1.0, 2.0, 3.0, 0.0, 1.0]);
    engine
        .send(Command::SetRegion {
            region: region(0, 4),
            looping: false,
        })
        .unwrap();
    assert_eq!(block(&mut callback, 4), vec![2.0, 3.0, 0.0, 0.0]);
    assert!(!engine.is_playing());
}

#[test]
fn master_gain_ramps_while_playing_and_jumps_when_stopped() {
    let (mut engine, mut callback) = new(1);
    engine.send(Command::SetMixer(ones(10_000))).unwrap();
    engine.send(Command::SetMasterGain(0.5)).unwrap();
    engine.send(Command::Play).unwrap();
    assert_eq!(block(&mut callback, 2), vec![0.5, 0.5]);
    engine.send(Command::SetMasterGain(1.0)).unwrap();
    let out = block(&mut callback, GAIN_RAMP_FRAMES as usize + 2);
    assert!(out[0] > 0.5 && out[0] < 0.51, "{}", out[0]);
    assert!(out.windows(2).all(|w| w[1] >= w[0]));
    assert_eq!(out[out.len() - 1], 1.0);
}

#[test]
fn the_peak_is_held_until_reset() {
    let (mut engine, mut callback) = new(1);
    engine
        .send(Command::SetMixer(mono_mixer(&[0.5, -1.5, 0.5, 2.0])))
        .unwrap();
    engine.send(Command::Play).unwrap();
    block(&mut callback, 1);
    assert_eq!(engine.peak(), 0.5);
    block(&mut callback, 1);
    assert_eq!(engine.peak(), 1.5);
    block(&mut callback, 1);
    assert_eq!(engine.peak(), 1.5, "held");
    engine.reset_peak();
    assert_eq!(engine.peak(), 0.0);
    block(&mut callback, 1);
    assert_eq!(engine.peak(), 2.0);
}

#[test]
fn a_region_set_behind_the_playhead_stops_or_loops_without_a_glitch() {
    for looping in [false, true] {
        let data: Vec<f32> = (0..32).map(|_| 1.0).collect();
        let (mut engine, mut callback) = new(1);
        engine.send(Command::SetFadeFrames(4)).unwrap();
        engine.send(Command::SetMixer(mono_mixer(&data))).unwrap();
        engine.send(Command::Play).unwrap();
        block(&mut callback, 20);
        engine
            .send(Command::SetRegion {
                region: Some(Region { start: 2, end: 8 }),
                looping,
            })
            .unwrap();
        let out = block(&mut callback, 8);
        assert!(
            out.iter().all(|s| s.is_finite()),
            "looping {looping}: {out:?}"
        );
        if looping {
            assert!(engine.is_playing());
            assert!((2..8).contains(&engine.position()), "{}", engine.position());
        } else {
            assert!(!engine.is_playing(), "stops");
        }
    }
}

#[test]
fn the_heard_position_trails_by_the_latency_and_waits_for_the_start() {
    let (mut engine, mut callback) = new(1);
    engine
        .send(Command::SetMixer(mono_mixer(&[0.5; 32])))
        .unwrap();
    callback.set_latency(4);
    block(&mut callback, 2);
    assert_eq!(engine.heard_position(), 0);
    engine.send(Command::Seek(10)).unwrap();
    engine.send(Command::Play).unwrap();
    // Silence before the play is still being heard: the playhead waits at the start.
    let mut heard = Vec::new();
    for _ in 0..4 {
        block(&mut callback, 2);
        heard.push(engine.heard_position());
    }
    assert_eq!(heard, [10, 10, 10, 12]);
    assert_eq!(engine.position(), 18, "rendering is ahead by the latency");
}
