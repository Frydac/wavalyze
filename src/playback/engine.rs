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
        while let Ok(command) = self.commands.pop() {
            self.apply(command);
        }
        if self.playing {
            self.mixer.render(self.position, out);
            let nr_outputs = self.mixer.nr_outputs.max(1);
            self.position += (out.len() / nr_outputs) as Ix;
            if self.position >= self.end {
                self.playing = false;
            }
        } else {
            out.fill(0.0);
        }
        self.shared.position.store(self.position, Ordering::Relaxed);
        self.shared.playing.store(self.playing, Ordering::Relaxed);
    }

    fn apply(&mut self, command: Command) {
        match command {
            Command::Play => self.playing = self.position < self.end,
            Command::Pause => self.playing = false,
            Command::Seek(position) => self.position = position,
            Command::SetMixer(mut mixer) => {
                // Keep the output layout of the stream.
                mixer.nr_outputs = self.mixer.nr_outputs;
                self.end = mixer.end();
                let old = std::mem::replace(&mut self.mixer, mixer);
                // If the UI has not collected garbage for a while, free here as a last resort.
                let _ = self.garbage.push(old);
            }
        }
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
