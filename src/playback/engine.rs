//! The link between the UI thread and the audio callback.
//!
//! The UI side ([`Engine`]) sends [`Command`]s through a lock-free queue; the audio side
//! ([`Callback`]) applies them at the start of each block, renders the [`Mixer`] and publishes the
//! playhead through atomics. A replaced mixer or replaced wires are sent back through a second
//! queue so that they are freed on the UI thread, not in the audio callback. Device-free, so tested offline.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering},
};

use super::mixer::{Mixer, Wires};
use crate::audio::sample::Ix;

const COMMAND_CAPACITY: usize = 256;
const GARBAGE_CAPACITY: usize = 16;
/// Master gain changes ramp over this many frames, to avoid zipper noise.
const GAIN_RAMP_FRAMES: u32 = 512;

#[derive(Debug)]
pub enum Command {
    Play,
    Pause,
    /// Move the playhead to a timeline index.
    Seek(Ix),
    /// Replace the mixer (tracks, wires, gains). Playback position is kept.
    SetMixer(Box<Mixer>),
    /// Crossfade the mixer's sources to new downmix wires over the fade length, see
    /// [`Mixer::set_wires`].
    SetWires(Box<Wires>),
    /// Fade length in frames for start, stop and seek; 0 switches instantly.
    SetFadeFrames(u32),
    /// Play only `region` (stop at its end, or jump back to its start when looping). With no
    /// region, looping repeats everything.
    SetRegion {
        region: Option<Region>,
        looping: bool,
    },
    /// Linear gain on all outputs, ramped.
    SetMasterGain(f32),
    /// Make a mixer source heard or silent, ramped over the fade length.
    SetAudible {
        source: usize,
        audible: bool,
    },
    /// Play a mixer source as mono or through its downmix, crossfaded over the fade length.
    SetMono {
        source: usize,
        mono: bool,
    },
    /// Linear gain of a mixer source (the track's trim), ramped over the fade length.
    SetGain {
        source: usize,
        gain: f32,
    },
}

/// A part of the timeline, `start..end` in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub start: Ix,
    pub end: Ix,
}

/// What the audio side hands back to be freed on the UI thread.
#[derive(Debug)]
pub enum Garbage {
    Mixer(#[allow(dead_code)] Box<Mixer>),
    Wires(#[allow(dead_code)] Box<Wires>),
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
    /// The position the device plays now: [`Self::position`] less the output latency, see
    /// [`Callback::set_latency`].
    heard: AtomicI64,
    playing: AtomicBool,
    /// Highest absolute output sample since the UI last reset it, as `f32` bits. For
    /// non-negative floats the bits sort like the values, so `fetch_max` works on them.
    peak: AtomicU32,
}

/// UI-thread handle of a running engine.
#[derive(Debug)]
pub struct Engine {
    commands: rtrb::Producer<Command>,
    garbage: rtrb::Consumer<Garbage>,
    shared: Arc<Shared>,
}

/// Audio-thread side: owned by the output stream's callback.
#[derive(Debug)]
pub struct Callback {
    /// Frames rendered since the stream started, silence included.
    rendered: u64,
    /// Frames between the first frame of a block and the device playing it.
    latency: u64,
    /// The last [`HISTORY`] stretches of rendered output, for the heard position: what plays
    /// `latency` frames after it was rendered.
    history: [Stretch; HISTORY],
    history_len: usize,
    history_next: usize,
    mixer: Box<Mixer>,
    end: Ix,
    commands: rtrb::Consumer<Command>,
    garbage: rtrb::Producer<Garbage>,
    shared: Arc<Shared>,
    playing: bool,
    position: Ix,
    /// Current fade gain, 0..=1, applied to every output frame.
    fade_gain: f32,
    fade_frames: u32,
    /// Set while fading out; applied when the fade-out reaches 0.
    after_fade_out: Option<AfterFadeOut>,
    /// Frames until a running fade-out reaches 0, so it can end on an exact frame.
    fade_out_left: u32,
    region: Option<Region>,
    looping: bool,
    master_gain: f32,
    master_gain_target: f32,
    master_gain_step: f32,
}

/// Stretches of output kept for [`Callback`]'s heard position: more than the jumps (seek, loop)
/// that fit in an output latency.
const HISTORY: usize = 32;

/// Rendered output from frame `rendered` on: from timeline `position`, advancing while
/// `playing`, else silence at `position`.
#[derive(Debug, Clone, Copy, Default)]
struct Stretch {
    rendered: u64,
    position: Ix,
    playing: bool,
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
        rendered: 0,
        latency: 0,
        history: [Stretch::default(); HISTORY],
        history_len: 0,
        history_next: 0,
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
        fade_out_left: 0,
        region: None,
        looping: false,
        master_gain: 1.0,
        master_gain_target: 1.0,
        master_gain_step: 0.0,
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

    /// Free mixers and wires the audio side has replaced.
    pub fn collect_garbage(&mut self) {
        while self.garbage.pop().is_ok() {}
    }

    /// Playhead as last published by the audio side: where rendering is.
    pub fn position(&self) -> Ix {
        self.shared.position.load(Ordering::Relaxed)
    }

    /// Where the device plays now, as last published: [`Self::position`] less the output
    /// latency. At the start it stays at the start until the device plays.
    pub fn heard_position(&self) -> Ix {
        self.shared.heard.load(Ordering::Relaxed)
    }

    /// Highest absolute output sample since the last [`Self::reset_peak`]; above 1 it clipped.
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.shared.peak.load(Ordering::Relaxed))
    }

    pub fn reset_peak(&self) {
        self.shared.peak.store(0f32.to_bits(), Ordering::Relaxed);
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

    /// The device's latency for the next block: frames between its first frame and the device
    /// playing it (cpal's playback minus callback time).
    pub fn set_latency(&mut self, frames: u64) {
        self.latency = frames;
    }

    /// Note that `nr_frames` output frames were rendered from the current position (or silence
    /// when not playing).
    fn record(&mut self, nr_frames: usize) {
        let continues = self.history_len > 0 && {
            let last = self.history[(self.history_next + HISTORY - 1) % HISTORY];
            last.playing == self.playing
                && if self.playing {
                    last.position + (self.rendered - last.rendered) as Ix == self.position
                } else {
                    last.position == self.position
                }
        };
        if !continues {
            self.history[self.history_next] = Stretch {
                rendered: self.rendered,
                position: self.position,
                playing: self.playing,
            };
            self.history_next = (self.history_next + 1) % HISTORY;
            self.history_len = (self.history_len + 1).min(HISTORY);
        }
        self.rendered += nr_frames as u64;
    }

    /// The position of output frame `rendered`: in the newest stretch that starts at or before
    /// it; before all stretches (the device still filling up), the oldest one's start. In
    /// silence followed by playing (play pressed, not heard yet), the start of what follows.
    fn position_at(&self, rendered: u64) -> Ix {
        let mut newer: Option<Stretch> = None;
        for back in 1..=self.history_len {
            let stretch = self.history[(self.history_next + HISTORY - back) % HISTORY];
            if stretch.rendered <= rendered {
                return match (stretch.playing, newer) {
                    (true, _) => stretch.position + (rendered - stretch.rendered) as Ix,
                    (false, Some(next)) => next.position,
                    (false, None) => stretch.position,
                };
            }
            newer = Some(stretch);
        }
        newer.map_or(self.position, |oldest| oldest.position)
    }

    /// Fill one block of interleaved output. Does not allocate or lock.
    ///
    /// The block is rendered in parts, so that a region end, a loop jump or the end of a fade-out
    /// lands on its exact frame and playing goes on in the same block.
    pub fn process(&mut self, out: &mut [f32]) {
        while let Ok(command) = self.commands.pop() {
            self.apply(command);
        }
        let nr_outputs = self.mixer.nr_outputs.max(1);
        let nr_frames = out.len() / nr_outputs;
        let block_start = self.rendered;
        let mut done = 0;
        while done < nr_frames {
            let rest = &mut out[done * nr_outputs..];
            if !self.playing {
                rest.fill(0.0);
                self.record(nr_frames - done);
                break;
            }
            if self.after_fade_out.is_some() && self.fade_out_left == 0 {
                self.finish_fade_out();
                continue;
            }
            let mut nr_part = nr_frames - done;
            if self.after_fade_out.is_none() {
                match self.loop_region() {
                    Some(region) => {
                        // Fade out so that the fade ends on the region end.
                        let fade = Ix::from(self.fade_frames).min((region.end - region.start) / 2);
                        let fade_start = region.end - fade;
                        if self.position >= fade_start {
                            self.after_fade_out = Some(if self.looping {
                                AfterFadeOut::Seek(region.start)
                            } else {
                                AfterFadeOut::Pause { then_seek: None }
                            });
                            self.fade_out_left = (region.end - self.position).max(0) as u32;
                            continue;
                        }
                        nr_part = nr_part.min((fade_start - self.position) as usize);
                    }
                    None => {
                        if self.position >= self.end {
                            self.playing = false;
                            continue;
                        }
                        nr_part = nr_part.min((self.end - self.position) as usize);
                    }
                }
            }
            let part = &mut rest[..nr_part * nr_outputs];
            self.mixer.render(self.position, part);
            self.apply_master_gain(part, nr_outputs);
            match self.apply_fade(part, nr_outputs) {
                Some(nr_used) => {
                    // The fade-out ended: stop or jump. Frames after it are rendered again.
                    self.record(nr_used);
                    self.position += nr_used as Ix;
                    done += nr_used;
                    self.finish_fade_out();
                }
                None => {
                    self.record(nr_part);
                    self.position += nr_part as Ix;
                    done += nr_part;
                }
            }
        }
        let peak = out
            .iter()
            .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        if peak > 0.0 {
            self.shared
                .peak
                .fetch_max(peak.to_bits(), Ordering::Relaxed);
        }
        self.shared.position.store(self.position, Ordering::Relaxed);
        // The device plays the block's first frame `latency` frames from now.
        let heard = self.position_at(block_start.saturating_sub(self.latency));
        self.shared.heard.store(heard, Ordering::Relaxed);
        self.shared.playing.store(self.playing, Ordering::Relaxed);
    }

    /// Multiply by the master gain, ramping it towards its target frame by frame.
    fn apply_master_gain(&mut self, out: &mut [f32], nr_outputs: usize) {
        if self.master_gain == self.master_gain_target {
            if self.master_gain != 1.0 {
                out.iter_mut()
                    .for_each(|sample| *sample *= self.master_gain);
            }
            return;
        }
        for frame in out.chunks_mut(nr_outputs) {
            if self.master_gain != self.master_gain_target {
                self.master_gain += self.master_gain_step;
                let passed = (self.master_gain_step > 0.0
                    && self.master_gain > self.master_gain_target)
                    || (self.master_gain_step < 0.0 && self.master_gain < self.master_gain_target);
                if passed {
                    self.master_gain = self.master_gain_target;
                }
            }
            frame
                .iter_mut()
                .for_each(|sample| *sample *= self.master_gain);
        }
    }

    /// The region that stops or loops playback: the set region, or everything when looping.
    fn loop_region(&self) -> Option<Region> {
        self.region.or_else(|| {
            (self.looping && self.end > 0).then_some(Region {
                start: 0,
                end: self.end,
            })
        })
    }

    /// Fade the rendered frames: down to 0 over `fade_out_left` frames while fading out,
    /// otherwise up towards 1. Returns the number of frames up to and including the one where a
    /// fade-out reached 0, if it did.
    fn apply_fade(&mut self, out: &mut [f32], nr_outputs: usize) -> Option<usize> {
        if self.after_fade_out.is_some() {
            for (frame_ix, frame) in out.chunks_mut(nr_outputs).enumerate() {
                self.fade_gain -= self.fade_gain / self.fade_out_left as f32;
                self.fade_out_left -= 1;
                for sample in frame.iter_mut() {
                    *sample *= self.fade_gain;
                }
                if self.fade_out_left == 0 {
                    return Some(frame_ix + 1);
                }
            }
            return None;
        }
        if self.fade_gain < 1.0 {
            let step = if self.fade_frames == 0 {
                1.0
            } else {
                1.0 / self.fade_frames as f32
            };
            for frame in out.chunks_mut(nr_outputs) {
                self.fade_gain = (self.fade_gain + step).min(1.0);
                for sample in frame.iter_mut() {
                    *sample *= self.fade_gain;
                }
            }
        }
        None
    }

    /// Frames a fade-out from the current gain takes.
    fn fade_out_frames(&self) -> u32 {
        (self.fade_gain * self.fade_frames as f32).ceil() as u32
    }

    fn finish_fade_out(&mut self) {
        self.fade_gain = 0.0;
        match self.after_fade_out.take() {
            Some(AfterFadeOut::Pause { then_seek }) => {
                self.playing = false;
                if let Some(position) = then_seek {
                    self.position = position;
                }
            }
            Some(AfterFadeOut::Seek(position)) => self.position = position,
            None => {}
        }
    }

    fn apply(&mut self, command: Command) {
        match command {
            Command::Play => {
                let stop = self.loop_region().map_or(self.end, |region| region.end);
                if self.position < stop {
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
                    if self.after_fade_out.is_none() {
                        self.fade_out_left = self.fade_out_frames();
                    }
                    self.after_fade_out = Some(AfterFadeOut::Pause { then_seek });
                } else {
                    self.playing = false;
                }
            }
            Command::Seek(position) => {
                if let Some(AfterFadeOut::Pause { then_seek }) = &mut self.after_fade_out {
                    *then_seek = Some(position);
                } else if self.playing && self.fade_frames > 0 {
                    if self.after_fade_out.is_none() {
                        self.fade_out_left = self.fade_out_frames();
                    }
                    self.after_fade_out = Some(AfterFadeOut::Seek(position));
                } else {
                    self.position = position;
                }
            }
            Command::SetMixer(mut mixer) => {
                // Keep the output layout of the stream.
                mixer.nr_outputs = self.mixer.nr_outputs;
                mixer.set_ramp_frames(self.fade_frames);
                mixer.settle_levels();
                self.end = mixer.end();
                let old = std::mem::replace(&mut self.mixer, mixer);
                // If the UI has not collected garbage for a while, free here as a last resort.
                let _ = self.garbage.push(Garbage::Mixer(old));
            }
            Command::SetWires(mut wires) => {
                self.mixer.set_wires(&mut wires);
                // As for a mixer: if the queue is full, the old wires are freed here.
                let _ = self.garbage.push(Garbage::Wires(wires));
            }
            Command::SetFadeFrames(frames) => {
                self.fade_frames = frames;
                self.mixer.set_ramp_frames(frames);
            }
            Command::SetAudible { source, audible } => self.mixer.set_audible(source, audible),
            Command::SetMono { source, mono } => self.mixer.set_mono(source, mono),
            Command::SetGain { source, gain } => self.mixer.set_gain(source, gain),
            Command::SetMasterGain(gain) => {
                self.master_gain_target = gain;
                if self.playing {
                    self.master_gain_step = (gain - self.master_gain) / GAIN_RAMP_FRAMES as f32;
                } else {
                    self.master_gain = gain;
                }
            }
            Command::SetRegion { region, looping } => {
                self.region = region.filter(|r| r.end > r.start);
                self.looping = looping;
            }
        }
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
