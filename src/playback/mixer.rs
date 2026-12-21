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
    /// Linear gain of this source, applied before the output gains.
    pub gain: f32,
    pub mute: bool,
    pub solo: bool,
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
            mute: false,
            solo: false,
            resampled: false,
        }
    }
}

/// Sums sources into `nr_outputs` interleaved channels. Positions are output (device) frames.
#[derive(Debug)]
pub struct Mixer {
    pub nr_outputs: usize,
    pub sources: Vec<Source>,
    /// Linear gain on every output. No clip protection.
    pub master_gain: f32,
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

    /// A muted source is silent. When any unmuted source is soloed, only soloed sources play.
    pub fn is_audible(&self, source_ix: usize) -> bool {
        let source = &self.sources[source_ix];
        let any_solo = self.sources.iter().any(|s| s.solo && !s.mute);
        !source.mute && (!any_solo || source.solo)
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
        for source_ix in 0..self.sources.len() {
            let source = &self.sources[source_ix];
            if source.resampled || !self.is_audible(source_ix) {
                continue;
            }
            let gain = source.gain * self.master_gain;
            let first_local = position + source.offset;
            match source.buffer.as_ref() {
                BufferE::F32(b) => add_direct(
                    &b.data,
                    b.bit_depth,
                    source,
                    gain,
                    first_local,
                    nr_frames,
                    self.nr_outputs,
                    out,
                ),
                BufferE::I32(b) => add_direct(
                    &b.data,
                    b.bit_depth,
                    source,
                    gain,
                    first_local,
                    nr_frames,
                    self.nr_outputs,
                    out,
                ),
                BufferE::I16(b) => add_direct(
                    &b.data,
                    b.bit_depth,
                    source,
                    gain,
                    first_local,
                    nr_frames,
                    self.nr_outputs,
                    out,
                ),
            }
        }

        for group_ix in 0..self.groups.len() {
            let stride = MAX_BLOCK_FRAMES;
            let group = &mut self.groups[group_ix];
            group.produce(&self.sources, nr_frames, &mut self.group_scratch, stride);
            for (m, &source_ix) in self.groups[group_ix].members.iter().enumerate() {
                if !self.is_audible(source_ix) {
                    continue;
                }
                let source = &self.sources[source_ix];
                let gain = source.gain * self.master_gain;
                let samples = &self.group_scratch[m * stride..m * stride + nr_frames];
                for (frame, value) in samples.iter().enumerate() {
                    let value = value * gain;
                    let out_frame =
                        &mut out[frame * self.nr_outputs..(frame + 1) * self.nr_outputs];
                    for output in &source.outputs {
                        if let Some(sample) = out_frame.get_mut(output.output) {
                            *sample += value * output.gain;
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn add_direct<T: Sample>(
    data: &[T],
    bit_depth: u16,
    source: &Source,
    gain: f32,
    first_local: Ix,
    nr_frames: usize,
    nr_outputs: usize,
    out: &mut [f32],
) {
    // Frames of this part that fall inside the buffer.
    let frame_start = (-first_local).clamp(0, nr_frames as Ix) as usize;
    let frame_end = (data.len() as Ix - first_local).clamp(0, nr_frames as Ix) as usize;
    for frame in frame_start..frame_end {
        let local = (first_local + frame as Ix) as usize;
        let value = data[local].to_norm(bit_depth) as f32 * gain;
        let out_frame = &mut out[frame * nr_outputs..(frame + 1) * nr_outputs];
        for output in &source.outputs {
            if let Some(sample) = out_frame.get_mut(output.output) {
                *sample += value * output.gain;
            }
        }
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
