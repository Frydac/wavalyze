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
