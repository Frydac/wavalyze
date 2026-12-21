//! Mixes track buffers into interleaved output frames by applying index-level wires.
//!
//! Pure and device-free, so it is tested offline. The audio callback (step 4) will own a `Mixer`
//! and call [`Mixer::render`]; `render` does not allocate or lock.

use std::sync::Arc;

use crate::audio::{buffer::BufferE, sample::Ix, sample::Sample};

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
    /// Timeline index `n` reads buffer index `n + offset`, as `track::Single::sample_ix_offset`.
    pub offset: Ix,
    /// Output channels and gains, from the bound wires of this track.
    pub outputs: Vec<OutputGain>,
    /// Linear gain of this source, applied before the output gains.
    pub gain: f32,
    pub mute: bool,
    pub solo: bool,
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
        }
    }
}

/// Sums sources into `nr_outputs` interleaved channels.
///
/// All sources are read at the same timeline index, so they must have the same sample rate;
/// resampling to the device rate comes in a later step.
#[derive(Debug, Clone)]
pub struct Mixer {
    pub nr_outputs: usize,
    pub sources: Vec<Source>,
    /// Linear gain on every output. No clip protection.
    pub master_gain: f32,
}

impl Mixer {
    pub fn new(nr_outputs: usize) -> Self {
        Self {
            nr_outputs,
            sources: Vec::new(),
            master_gain: 1.0,
        }
    }

    /// Timeline index just past the last sample of any source; 0 without sources.
    pub fn end(&self) -> Ix {
        self.sources
            .iter()
            .map(|s| s.buffer.nr_samples() as Ix - s.offset)
            .max()
            .unwrap_or(0)
            .max(0)
    }

    /// A muted source is silent. When any unmuted source is soloed, only soloed sources play.
    pub fn is_audible(&self, source_ix: usize) -> bool {
        let source = &self.sources[source_ix];
        let any_solo = self.sources.iter().any(|s| s.solo && !s.mute);
        !source.mute && (!any_solo || source.solo)
    }

    /// Render `out.len() / nr_outputs` frames starting at timeline index `position`. `out` is
    /// overwritten. Outside a buffer, a source contributes silence. Output gains at or beyond
    /// `nr_outputs` are ignored.
    pub fn render(&self, position: Ix, out: &mut [f32]) {
        out.fill(0.0);
        if self.nr_outputs == 0 {
            return;
        }
        let nr_frames = out.len() / self.nr_outputs;
        for (source_ix, source) in self.sources.iter().enumerate() {
            if !self.is_audible(source_ix) {
                continue;
            }
            let gain = source.gain * self.master_gain;
            match source.buffer.as_ref() {
                BufferE::F32(b) => {
                    self.add_source(&b.data, b.bit_depth, source, gain, position, nr_frames, out)
                }
                BufferE::I32(b) => {
                    self.add_source(&b.data, b.bit_depth, source, gain, position, nr_frames, out)
                }
                BufferE::I16(b) => {
                    self.add_source(&b.data, b.bit_depth, source, gain, position, nr_frames, out)
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_source<T: Sample>(
        &self,
        data: &[T],
        bit_depth: u16,
        source: &Source,
        gain: f32,
        position: Ix,
        nr_frames: usize,
        out: &mut [f32],
    ) {
        // Frames of this block that fall inside the buffer.
        let first_local = position + source.offset;
        let frame_start = (-first_local).clamp(0, nr_frames as Ix) as usize;
        let frame_end = (data.len() as Ix - first_local).clamp(0, nr_frames as Ix) as usize;
        for frame in frame_start..frame_end {
            let local = (first_local + frame as Ix) as usize;
            let value = data[local].to_norm(bit_depth) as f32 * gain;
            let out_frame = &mut out[frame * self.nr_outputs..(frame + 1) * self.nr_outputs];
            for output in &source.outputs {
                if let Some(sample) = out_frame.get_mut(output.output) {
                    *sample += value * output.gain;
                }
            }
        }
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
