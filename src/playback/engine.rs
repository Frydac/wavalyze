//! The link between the UI thread and the audio callback.
//!
//! The UI side ([`Engine`]) sends [`Command`]s through a lock-free queue; the audio side
//! ([`Callback`]) applies them at the start of each block, renders the [`Mixer`] and publishes the
//! playhead through atomics. A replaced mixer is sent back through a second queue so that it is
//! freed on the UI thread, not in the audio callback. Device-free, so tested offline.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI64, Ordering},
};

use super::mixer::Mixer;
use crate::audio::sample::Ix;

const COMMAND_CAPACITY: usize = 64;
const GARBAGE_CAPACITY: usize = 16;

#[derive(Debug)]
pub enum Command {
    Play,
    Pause,
    /// Move the playhead to a timeline index.
    Seek(Ix),
    /// Replace the mixer (tracks, wires, gains). Playback position is kept.
    SetMixer(Box<Mixer>),
    /// Fade length in frames for start, stop and seek; 0 switches instantly.
    SetFadeFrames(u32),
}

/// What happens when a fade-out reaches silence.
#[derive(Debug, Clone, Copy, PartialEq)]
enum AfterFadeOut {
    /// Stop, optionally at a new position (a seek that arrived during the fade-out).
    Pause { then_seek: Option<Ix> },
    /// Jump, then fade in again.
    Seek(Ix),
}

/// State the audio side publishes for the UI.
#[derive(Debug, Default)]
struct Shared {
    position: AtomicI64,
    playing: AtomicBool,
}

/// UI-thread handle of a running engine.
#[derive(Debug)]
pub struct Engine {
    commands: rtrb::Producer<Command>,
    garbage: rtrb::Consumer<Box<Mixer>>,
    shared: Arc<Shared>,
}

/// Audio-thread side: owned by the output stream's callback.
#[derive(Debug)]
pub struct Callback {
    mixer: Box<Mixer>,
    end: Ix,
    commands: rtrb::Consumer<Command>,
    garbage: rtrb::Producer<Box<Mixer>>,
    shared: Arc<Shared>,
    playing: bool,
    position: Ix,
    /// Current fade gain, 0..=1, applied to every output frame.
    fade_gain: f32,
    fade_frames: u32,
    /// Set while fading out; applied when `fade_gain` reaches 0.
    after_fade_out: Option<AfterFadeOut>,
    /// Jump target after a fade-out, applied at the start of the next block.
    seek_to: Option<Ix>,
}

/// A connected engine and callback, with an empty mixer of `nr_outputs` channels.
pub fn new(nr_outputs: usize) -> (Engine, Callback) {
    let (command_tx, command_rx) = rtrb::RingBuffer::new(COMMAND_CAPACITY);
    let (garbage_tx, garbage_rx) = rtrb::RingBuffer::new(GARBAGE_CAPACITY);
    let shared = Arc::new(Shared::default());
    let engine = Engine {
        commands: command_tx,
        garbage: garbage_rx,
        shared: shared.clone(),
    };
    let callback = Callback {
        mixer: Box::new(Mixer::new(nr_outputs)),
        end: 0,
        commands: command_rx,
        garbage: garbage_tx,
        shared,
        playing: false,
        position: 0,
        fade_gain: 0.0,
        fade_frames: 0,
        after_fade_out: None,
        seek_to: None,
    };
    (engine, callback)
}

impl Engine {
    pub fn send(&mut self, command: Command) -> anyhow::Result<()> {
        self.collect_garbage();
        self.commands
            .push(command)
            .map_err(|_| anyhow::anyhow!("playback command queue is full"))
    }

    /// Free mixers the audio side has replaced.
    pub fn collect_garbage(&mut self) {
        while self.garbage.pop().is_ok() {}
    }

    /// Playhead as last published by the audio side.
    pub fn position(&self) -> Ix {
        self.shared.position.load(Ordering::Relaxed)
    }

    /// Whether the audio side is playing, as last published. Commands still in the queue are
    /// not reflected yet.
    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }
}

impl Callback {
    pub fn nr_outputs(&self) -> usize {
        self.mixer.nr_outputs
    }

    /// Fill one block of interleaved output. Does not allocate or lock.
    pub fn process(&mut self, out: &mut [f32]) {
        if let Some(position) = self.seek_to.take() {
            self.position = position;
        }
        while let Ok(command) = self.commands.pop() {
            self.apply(command);
        }
        let nr_outputs = self.mixer.nr_outputs.max(1);
        let nr_frames = out.len() / nr_outputs;
        if self.playing {
            self.mixer.render(self.position, out);
            self.apply_fade(out, nr_outputs);
            self.position += nr_frames as Ix;
            let jumping = self.after_fade_out.is_some() || self.seek_to.is_some();
            if self.position >= self.end && !jumping {
                self.playing = false;
            }
        } else {
            out.fill(0.0);
        }
        self.shared.position.store(self.position, Ordering::Relaxed);
        self.shared.playing.store(self.playing, Ordering::Relaxed);
    }

    /// Ramp `fade_gain` linearly towards 1 (playing) or 0 (fading out), frame by frame. When a
    /// fade-out reaches 0 the rest of the block is silent and the pending action is applied.
    fn apply_fade(&mut self, out: &mut [f32], nr_outputs: usize) {
        let target = if self.after_fade_out.is_some() {
            0.0
        } else {
            1.0
        };
        if self.fade_gain == target {
            if target == 0.0 {
                out.fill(0.0);
                self.finish_fade_out();
            }
            return;
        }
        let step = if self.fade_frames == 0 {
            1.0
        } else {
            1.0 / self.fade_frames as f32
        };
        let mut finished_at = None;
        for (frame_ix, frame) in out.chunks_mut(nr_outputs).enumerate() {
            if finished_at.is_some() {
                frame.fill(0.0);
                continue;
            }
            if target > self.fade_gain {
                self.fade_gain = (self.fade_gain + step).min(1.0);
            } else if target < self.fade_gain {
                self.fade_gain = (self.fade_gain - step).max(0.0);
            }
            for sample in frame.iter_mut() {
                *sample *= self.fade_gain;
            }
            if target == 0.0 && self.fade_gain == 0.0 {
                finished_at = Some(frame_ix);
            }
        }
        if finished_at.is_some() {
            self.finish_fade_out();
        }
    }

    fn finish_fade_out(&mut self) {
        match self.after_fade_out.take() {
            Some(AfterFadeOut::Pause { then_seek }) => {
                self.playing = false;
                self.seek_to = then_seek;
            }
            // The jump happens at the next block; the rest of this block is silent.
            Some(AfterFadeOut::Seek(position)) => self.seek_to = Some(position),
            None => {}
        }
    }

    fn apply(&mut self, command: Command) {
        match command {
            Command::Play => {
                if self.position < self.end {
                    if !self.playing {
                        self.fade_gain = if self.fade_frames == 0 { 1.0 } else { 0.0 };
                    }
                    self.playing = true;
                    // Play during a fade-out cancels a pending pause (a seek stays pending).
                    if let Some(AfterFadeOut::Pause { then_seek }) = self.after_fade_out {
                        self.after_fade_out = then_seek.map(AfterFadeOut::Seek);
                    }
                }
            }
            Command::Pause => {
                if self.playing && self.fade_frames > 0 {
                    let then_seek = match self.after_fade_out {
                        Some(AfterFadeOut::Seek(position)) => Some(position),
                        _ => None,
                    };
                    self.after_fade_out = Some(AfterFadeOut::Pause { then_seek });
                } else {
                    self.playing = false;
                }
            }
            Command::Seek(position) => {
                if let Some(AfterFadeOut::Pause { then_seek }) = &mut self.after_fade_out {
                    *then_seek = Some(position);
                } else if self.playing && self.fade_frames > 0 {
                    self.after_fade_out = Some(AfterFadeOut::Seek(position));
                } else {
                    self.position = position;
                }
            }
            Command::SetMixer(mut mixer) => {
                // Keep the output layout of the stream.
                mixer.nr_outputs = self.mixer.nr_outputs;
                self.end = mixer.end();
                let old = std::mem::replace(&mut self.mixer, mixer);
                // If the UI has not collected garbage for a while, free here as a last resort.
                let _ = self.garbage.push(old);
            }
            Command::SetFadeFrames(frames) => self.fade_frames = frames,
        }
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
