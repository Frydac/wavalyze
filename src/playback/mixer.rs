//! Mixes track buffers into interleaved output frames by applying index-level wires.
//!
//! Pure and device-free, so it is tested offline. The audio callback owns a `Mixer` and calls
//! [`Mixer::render`], which does not allocate or lock. Tracks at the device rate are read
//! directly; tracks of a file at another rate go through one [`ResampledGroup`] per file.

use std::sync::Arc;

use super::resample::ResampledGroup;
use crate::audio::{buffer::BufferE, sample::Ix, sample::Sample};

/// Largest block rendered in one go; longer device blocks are rendered in parts.
pub const MAX_BLOCK_FRAMES: usize = 4096;

/// One output channel of a source's wires.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputGain {
    pub output: usize,
    pub gain: f32,
}

/// One track's audio and where it goes.
#[derive(Debug, Clone)]
pub struct Source {
    pub buffer: Arc<BufferE>,
    /// Buffer index `n + offset` plays at position `n` of the buffer's own rate, as
    /// `track::Single::sample_ix_offset`.
    pub offset: Ix,
    /// Output channels and gains, from the bound wires of this track.
    pub outputs: Vec<OutputGain>,
    /// Linear gain of this source (the track's trim), applied before the output gains. Changes
    /// ramp towards `gain_target`, see [`Mixer::set_gain`].
    pub gain: f32,
    pub gain_target: f32,
    /// Gain change per frame while ramping.
    pub gain_step: f32,
    /// Whether this source should be heard (the model's mute, solo and visibility rule).
    /// Changes ramp `level`, see [`Mixer::set_audible`].
    pub audible: bool,
    /// Current audibility gain, 0..=1, moving towards `audible`.
    pub level: f32,
    /// Output channels and gains when playing as mono (0 dB on L and R, or C), see `mono`.
    pub mono_outputs: Vec<OutputGain>,
    /// Play through `mono_outputs` instead of `outputs`. Changes crossfade `mono_mix`.
    pub mono: bool,
    /// Current share of `mono_outputs`, 0..=1, moving towards `mono`.
    pub mono_mix: f32,
    /// New wires while a downmix change crossfades to them (see [`Mixer::set_wires`]);
    /// afterwards they swap with `outputs` and `mono_outputs`.
    pub next_outputs: Vec<OutputGain>,
    pub next_mono_outputs: Vec<OutputGain>,
    /// Whether a crossfade to the next wires runs, and its share of them, 0..=1.
    pub rewiring: bool,
    pub rewire_mix: f32,
    /// Set when a [`ResampledGroup`] reads this source; the direct path then skips it.
    pub resampled: bool,
}

impl Source {
    pub fn new(buffer: Arc<BufferE>, outputs: Vec<OutputGain>) -> Self {
        Self {
            buffer,
            offset: 0,
            outputs,
            gain: 1.0,
            gain_target: 1.0,
            gain_step: 0.0,
            audible: true,
            level: 1.0,
            mono_outputs: Vec::new(),
            mono: false,
            mono_mix: 0.0,
            next_outputs: Vec::new(),
            next_mono_outputs: Vec::new(),
            rewiring: false,
            rewire_mix: 0.0,
            resampled: false,
        }
    }

    /// End a crossfade to the next wires: they become the wires. The old ones stay in
    /// `next_*`, so nothing is freed here.
    fn finish_rewiring(&mut self) {
        if self.rewiring {
            std::mem::swap(&mut self.outputs, &mut self.next_outputs);
            std::mem::swap(&mut self.mono_outputs, &mut self.next_mono_outputs);
            self.rewiring = false;
            self.rewire_mix = 0.0;
        }
    }
}

/// New downmix wires for every source of a mixer, in source order, for [`Mixer::set_wires`].
#[derive(Debug, Default)]
pub struct Wires {
    pub outputs: Vec<Vec<OutputGain>>,
    pub mono_outputs: Vec<Vec<OutputGain>>,
}

/// Sums sources into `nr_outputs` interleaved channels. Positions are output (device) frames.
#[derive(Debug)]
pub struct Mixer {
    pub nr_outputs: usize,
    pub sources: Vec<Source>,
    /// Linear gain on every output. No clip protection.
    pub master_gain: f32,
    /// Change of a source's `level` per frame when its audibility changes; 1 switches at once.
    ramp_step: f32,
    groups: Vec<ResampledGroup>,
    /// Resampled frames of one group for one block part, channel-major.
    group_scratch: Vec<f32>,
    /// Position the next render is expected at; anything else is a seek.
    next_position: Option<Ix>,
}

impl Mixer {
    pub fn new(nr_outputs: usize) -> Self {
        Self {
            nr_outputs,
            sources: Vec::new(),
            master_gain: 1.0,
            ramp_step: 1.0,
            groups: Vec::new(),
            group_scratch: Vec::new(),
            next_position: None,
        }
    }

    /// Play `members` (indices into `sources`, of one file at `rate_in`) through a resampler to
    /// `rate_out`. Allocates; call while building the mixer, not from the audio callback.
    pub fn add_resampled_group(
        &mut self,
        rate_in: u32,
        rate_out: u32,
        members: Vec<usize>,
    ) -> anyhow::Result<()> {
        for &m in &members {
            self.sources[m].resampled = true;
        }
        let needed = members.len() * MAX_BLOCK_FRAMES;
        if self.group_scratch.len() < needed {
            self.group_scratch.resize(needed, 0.0);
        }
        self.groups
            .push(ResampledGroup::new(rate_in, rate_out, members)?);
        Ok(())
    }

    /// Position just past the last sample of any source, in output frames; 0 without sources.
    pub fn end(&self) -> Ix {
        let direct = self
            .sources
            .iter()
            .filter(|s| !s.resampled)
            .map(|s| s.buffer.nr_samples() as Ix - s.offset);
        let resampled = self.groups.iter().flat_map(|g| {
            g.members.iter().map(|&m| {
                let s = &self.sources[m];
                g.to_output(s.buffer.nr_samples() as Ix - s.offset)
            })
        });
        direct.chain(resampled).max().unwrap_or(0).max(0)
    }

    /// Ramp audibility changes over `frames` frames; 0 switches at once.
    pub fn set_ramp_frames(&mut self, frames: u32) {
        self.ramp_step = if frames == 0 {
            1.0
        } else {
            1.0 / frames as f32
        };
    }

    /// Make a source heard or silent, ramped (see [`Self::set_ramp_frames`]). Out of range
    /// indices are ignored.
    pub fn set_audible(&mut self, source_ix: usize, audible: bool) {
        if let Some(source) = self.sources.get_mut(source_ix) {
            source.audible = audible;
        }
    }

    /// Play a source as mono or through its downmix wires, crossfaded like
    /// [`Self::set_audible`]. Out of range indices are ignored.
    pub fn set_mono(&mut self, source_ix: usize, mono: bool) {
        if let Some(source) = self.sources.get_mut(source_ix) {
            source.mono = mono;
        }
    }

    /// Set a source's linear gain, ramped over the fade length (see
    /// [`Self::set_ramp_frames`]). Out of range indices are ignored.
    pub fn set_gain(&mut self, source_ix: usize, gain: f32) {
        if let Some(source) = self.sources.get_mut(source_ix) {
            source.gain_target = gain;
            source.gain_step = (gain - source.gain).abs() * self.ramp_step;
        }
    }

    /// Crossfade every source to new wires over the fade length (see
    /// [`Self::set_ramp_frames`]), so a downmix change plays on without a restart. A crossfade
    /// still running ends at once. Does not allocate: the vectors are swapped, and `wires`
    /// gets the old ones back, to be freed elsewhere. Sources without new wires keep theirs.
    pub fn set_wires(&mut self, wires: &mut Wires) {
        for (ix, source) in self.sources.iter_mut().enumerate() {
            let (Some(outputs), Some(mono_outputs)) =
                (wires.outputs.get_mut(ix), wires.mono_outputs.get_mut(ix))
            else {
                continue;
            };
            source.finish_rewiring();
            std::mem::swap(&mut source.next_outputs, outputs);
            std::mem::swap(&mut source.next_mono_outputs, mono_outputs);
            source.rewiring = true;
            source.rewire_mix = 0.0;
        }
    }

    /// Start every source at its audibility, mono state, gain and wires, without a ramp (for a
    /// new mixer).
    pub fn settle_levels(&mut self) {
        for source in &mut self.sources {
            source.finish_rewiring();
            source.gain = source.gain_target;
            source.level = if source.audible { 1.0 } else { 0.0 };
            source.mono_mix = if source.mono { 1.0 } else { 0.0 };
        }
    }

    /// Render `out.len() / nr_outputs` frames starting at output frame `position`. `out` is
    /// overwritten. Outside a buffer, a source contributes silence. Output gains at or beyond
    /// `nr_outputs` are ignored.
    pub fn render(&mut self, position: Ix, out: &mut [f32]) {
        out.fill(0.0);
        if self.nr_outputs == 0 {
            return;
        }
        if self.next_position != Some(position) {
            for group in &mut self.groups {
                group.seek(position);
            }
        }
        let nr_frames = out.len() / self.nr_outputs;
        let mut done = 0;
        while done < nr_frames {
            let part = (nr_frames - done).min(MAX_BLOCK_FRAMES);
            let out_part = &mut out[done * self.nr_outputs..(done + part) * self.nr_outputs];
            self.render_part(position + done as Ix, part, out_part);
            done += part;
        }
        self.next_position = Some(position + nr_frames as Ix);
    }

    fn render_part(&mut self, position: Ix, nr_frames: usize, out: &mut [f32]) {
        let nr_outputs = self.nr_outputs;
        let ramp_step = self.ramp_step;
        for source in &mut self.sources {
            if source.resampled || is_silent(source) {
                continue;
            }
            let first_local = position + source.offset;
            let mut levels = Levels::new(source, self.master_gain, ramp_step);
            match source.buffer.as_ref() {
                BufferE::F32(b) => add_direct(
                    &b.data,
                    b.bit_depth,
                    source,
                    &mut levels,
                    first_local,
                    nr_frames,
                    nr_outputs,
                    out,
                ),
                BufferE::I32(b) => add_direct(
                    &b.data,
                    b.bit_depth,
                    source,
                    &mut levels,
                    first_local,
                    nr_frames,
                    nr_outputs,
                    out,
                ),
                BufferE::I16(b) => add_direct(
                    &b.data,
                    b.bit_depth,
                    source,
                    &mut levels,
                    first_local,
                    nr_frames,
                    nr_outputs,
                    out,
                ),
            }
            levels.store(source);
        }

        for group_ix in 0..self.groups.len() {
            let stride = MAX_BLOCK_FRAMES;
            let group = &mut self.groups[group_ix];
            // Resamplers run for silent sources too, so making them heard again is seamless.
            group.produce(&self.sources, nr_frames, &mut self.group_scratch, stride);
            for (m, &source_ix) in self.groups[group_ix].members.iter().enumerate() {
                let source = &mut self.sources[source_ix];
                if is_silent(source) {
                    continue;
                }
                let mut levels = Levels::new(source, self.master_gain, ramp_step);
                let samples = &self.group_scratch[m * stride..m * stride + nr_frames];
                for (frame, value) in samples.iter().enumerate() {
                    let (gain, mix, rewire) = levels.next();
                    let out_frame = &mut out[frame * nr_outputs..(frame + 1) * nr_outputs];
                    add_frame(out_frame, value * gain, source, mix, rewire);
                }
                levels.store(source);
            }
        }
    }
}

/// Silent and staying silent: nothing to add.
fn is_silent(source: &Source) -> bool {
    !source.audible && source.level == 0.0
}

/// A source's gain, mono share and share of its next wires per frame, while they ramp towards
/// its audibility, mono state, gain and next wires.
struct Levels {
    level: f32,
    target: f32,
    mix: f32,
    mix_target: f32,
    rewire: f32,
    rewire_target: f32,
    step: f32,
    gain: f32,
    gain_target: f32,
    gain_step: f32,
    master_gain: f32,
}

impl Levels {
    fn new(source: &Source, master_gain: f32, step: f32) -> Self {
        Self {
            level: source.level,
            target: if source.audible { 1.0 } else { 0.0 },
            mix: source.mono_mix,
            mix_target: if source.mono { 1.0 } else { 0.0 },
            rewire: source.rewire_mix,
            rewire_target: if source.rewiring { 1.0 } else { 0.0 },
            step,
            gain: source.gain,
            gain_target: source.gain_target,
            gain_step: source.gain_step,
            master_gain,
        }
    }

    /// The gain, mono share and share of the next wires of the next frame.
    fn next(&mut self) -> (f32, f32, f32) {
        self.level = ramp(self.level, self.target, self.step);
        self.mix = ramp(self.mix, self.mix_target, self.step);
        self.rewire = ramp(self.rewire, self.rewire_target, self.step);
        if self.gain != self.gain_target {
            self.gain = ramp(self.gain, self.gain_target, self.gain_step);
        }
        (
            self.gain * self.master_gain * self.level,
            self.mix,
            self.rewire,
        )
    }

    fn store(&self, source: &mut Source) {
        source.gain = self.gain;
        source.level = self.level;
        source.mono_mix = self.mix;
        source.rewire_mix = self.rewire;
        if self.rewire >= 1.0 {
            source.finish_rewiring();
        }
    }
}

fn ramp(value: f32, target: f32, step: f32) -> f32 {
    if value < target {
        (value + step).min(target)
    } else {
        (value - step).max(target)
    }
}

/// Add one sample of a source to an output frame: through its downmix wires, its mono wires,
/// or a crossfade (`mix` is the mono share). While rewiring, `rewire` is the share of the next
/// wires.
fn add_frame(out_frame: &mut [f32], value: f32, source: &Source, mix: f32, rewire: f32) {
    let mut add = |outputs: &[OutputGain], value: f32| {
        for output in outputs {
            if let Some(sample) = out_frame.get_mut(output.output) {
                *sample += value * output.gain;
            }
        }
    };
    let (downmix, mono) = (value * (1.0 - mix), value * mix);
    let mut add_pair = |current: &[OutputGain], next: &[OutputGain], value: f32| {
        if rewire < 1.0 {
            add(current, value * (1.0 - rewire));
        }
        if rewire > 0.0 {
            add(next, value * rewire);
        }
    };
    if mix < 1.0 {
        add_pair(&source.outputs, &source.next_outputs, downmix);
    }
    if mix > 0.0 {
        add_pair(&source.mono_outputs, &source.next_mono_outputs, mono);
    }
}

#[allow(clippy::too_many_arguments)]
fn add_direct<T: Sample>(
    data: &[T],
    bit_depth: u16,
    source: &Source,
    levels: &mut Levels,
    first_local: Ix,
    nr_frames: usize,
    nr_outputs: usize,
    out: &mut [f32],
) {
    for frame in 0..nr_frames {
        // Every frame advances the ramps, also outside the buffer.
        let (gain, mix, rewire) = levels.next();
        let local = first_local + frame as Ix;
        if local < 0 || local >= data.len() as Ix {
            continue;
        }
        let value = data[local as usize].to_norm(bit_depth) as f32 * gain;
        let out_frame = &mut out[frame * nr_outputs..(frame + 1) * nr_outputs];
        add_frame(out_frame, value, source, mix, rewire);
    }
}

/// Copy `dest.len()` normalised samples of `buffer` from index `start`; silence outside it.
pub fn read_norm(buffer: &BufferE, start: Ix, dest: &mut [f32]) {
    fn copy<T: Sample>(data: &[T], bit_depth: u16, start: Ix, dest: &mut [f32]) {
        for (i, value) in dest.iter_mut().enumerate() {
            let ix = start + i as Ix;
            *value = if ix >= 0 && (ix as usize) < data.len() {
                data[ix as usize].to_norm(bit_depth) as f32
            } else {
                0.0
            };
        }
    }
    match buffer {
        BufferE::F32(b) => copy(&b.data, b.bit_depth, start, dest),
        BufferE::I32(b) => copy(&b.data, b.bit_depth, start, dest),
        BufferE::I16(b) => copy(&b.data, b.bit_depth, start, dest),
    }
}

/// The output gains of input `input` among bound wires.
pub fn output_gains_for_input(wires: &[super::downmix::Wire], input: usize) -> Vec<OutputGain> {
    wires
        .iter()
        .filter(|w| w.input == input)
        .map(|w| OutputGain {
            output: w.output,
            gain: w.gain,
        })
        .collect()
}

#[cfg(test)]
#[path = "mixer_tests.rs"]
mod tests;
