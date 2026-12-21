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
    // The fade-out frames were played: the position includes them.
    assert_eq!(engine.position(), 14);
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
    // Fade out on the old position, silence for the rest of the block.
    assert_eq!(block(&mut callback, 3), vec![0.5, 0.0, 0.0]);
    // Next block starts at the new position and fades in.
    assert_eq!(block(&mut callback, 3), vec![1.0, 2.0, 2.0]);
    assert_eq!(engine.position(), 63);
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
