//! Live resampling of one file's tracks to the device rate, for playback only.
//!
//! A [`ResampledGroup`] owns one `rubato` FFT resampler for all tracks of a file at a rate other
//! than the device's. It reads the original buffers (never a resampled copy), converts a chunk
//! and keeps the output until the mixer has used it, so any device block size works. Built on
//! the UI thread; [`ResampledGroup::produce`] does not allocate.

use rubato::{
    Fft, FixedSync, Resampler, WindowFunction, audioadapter_buffers::direct::SequentialSlice,
};

use super::mixer::{Source, read_norm};
use crate::audio::sample::Ix;

/// Wanted output frames per FFT block, as `rubato::Fft::new` aims for (rounded, see `new`).
const TARGET_BLOCK_FRAMES: usize = 256;
/// Extra output frames read before a seek target, beyond the resampler's delay.
const LEAD_IN_MARGIN: usize = 64;

pub struct ResampledGroup {
    pub rate_in: u32,
    pub rate_out: u32,
    /// Indices into the mixer's sources.
    pub members: Vec<usize>,
    resampler: Fft<f32>,
    /// Input chunk, channel-major: member `m` at `m * input_stride`.
    input: Vec<f32>,
    input_stride: usize,
    /// Output chunk, channel-major: member `m` at `m * output_stride`.
    output: Vec<f32>,
    output_stride: usize,
    output_len: usize,
    output_read: usize,
    /// Next input index to read, before each source's offset, at `rate_in`.
    cursor: Ix,
    /// Output frames still to drop after a seek: the resampler's delay.
    skip: usize,
}

impl std::fmt::Debug for ResampledGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResampledGroup")
            .field("rate_in", &self.rate_in)
            .field("rate_out", &self.rate_out)
            .field("members", &self.members)
            .field("cursor", &self.cursor)
            .finish_non_exhaustive()
    }
}

impl ResampledGroup {
    pub fn new(rate_in: u32, rate_out: u32, members: Vec<usize>) -> anyhow::Result<Self> {
        let nr_channels = members.len().max(1);
        // The FFT sizes are `blocks * rate / gcd`. With an odd number of blocks the input FFT
        // size can be odd, and the filter delay (half of it) then is a fractional number of output
        // frames that `output_delay()` rounds: playback would be off by about a frame (measured
        // 1.09 frames at 44.1 -> 96 kHz). An even number of blocks keeps both delays whole.
        let step_out = (rate_out / gcd(rate_in, rate_out)) as usize;
        let blocks = TARGET_BLOCK_FRAMES
            .div_ceil(step_out)
            .max(1)
            .next_multiple_of(2);
        let resampler = Fft::<f32>::new_custom(
            rate_in as usize,
            rate_out as usize,
            blocks * step_out,
            1,
            nr_channels,
            WindowFunction::BlackmanHarris2,
            FixedSync::Output,
        )?;
        let input_stride = resampler.input_frames_max();
        let output_stride = resampler.output_frames_max();
        let mut group = Self {
            rate_in,
            rate_out,
            members,
            resampler,
            input: vec![0.0; nr_channels * input_stride],
            input_stride,
            output: vec![0.0; nr_channels * output_stride],
            output_stride,
            output_len: 0,
            output_read: 0,
            cursor: 0,
            skip: 0,
        };
        group.seek(0);
        Ok(group)
    }

    /// Input frames to output frames.
    pub fn to_output(&self, input: Ix) -> Ix {
        (input as i128 * self.rate_out as i128 / self.rate_in as i128) as Ix
    }

    /// Restart at output frame `position`. Input and output frames only line up exactly every
    /// `rate_in / gcd` input frames (`rate_out / gcd` output frames), so reading starts at the
    /// last such point at least a lead-in before `position`, and the output up to `position` is
    /// dropped, as is the resampler's delay. The lead-in fills the filter's history with real
    /// input, so the first frames after a seek are already exact. This keeps the timing
    /// sample-exact.
    pub fn seek(&mut self, position: Ix) {
        let gcd = gcd(self.rate_in, self.rate_out);
        let step_in = Ix::from(self.rate_in / gcd);
        let step_out = Ix::from(self.rate_out / gcd);
        let lead_in = (self.resampler.output_delay() + LEAD_IN_MARGIN) as Ix;
        let steps = (position - lead_in).div_euclid(step_out);
        self.resampler.reset();
        self.cursor = steps * step_in;
        self.output_len = 0;
        self.output_read = 0;
        self.skip = self.resampler.output_delay() + (position - steps * step_out) as usize;
    }

    /// Write the next `nr_frames` output frames of each member into `dest`, channel-major with
    /// `stride` (member `m` at `m * stride`). `dest` must hold `members.len() * stride` samples
    /// and `nr_frames <= stride`.
    pub fn produce(
        &mut self,
        sources: &[Source],
        nr_frames: usize,
        dest: &mut [f32],
        stride: usize,
    ) {
        let mut written = 0;
        while written < nr_frames {
            if self.output_read == self.output_len {
                self.refill(sources);
            }
            let available = self.output_len - self.output_read;
            if self.skip > 0 {
                let dropped = self.skip.min(available);
                self.skip -= dropped;
                self.output_read += dropped;
                continue;
            }
            let n = available.min(nr_frames - written);
            for m in 0..self.members.len() {
                let from = m * self.output_stride + self.output_read;
                let to = m * stride + written;
                dest[to..to + n].copy_from_slice(&self.output[from..from + n]);
            }
            self.output_read += n;
            written += n;
        }
    }

    fn refill(&mut self, sources: &[Source]) {
        let needed = self.resampler.input_frames_next();
        let nr_channels = self.members.len().max(1);
        for (m, &source_ix) in self.members.iter().enumerate() {
            let source = &sources[source_ix];
            let dest = &mut self.input[m * self.input_stride..m * self.input_stride + needed];
            read_norm(&source.buffer, self.cursor + source.offset, dest);
        }
        let input = SequentialSlice::new(&self.input, nr_channels, self.input_stride)
            .expect("input sized for the resampler");
        let mut output =
            SequentialSlice::new_mut(&mut self.output, nr_channels, self.output_stride)
                .expect("output sized for the resampler");
        match self
            .resampler
            .process_into_buffer(&input, &mut output, None)
        {
            Ok((_, produced)) => self.output_len = produced,
            Err(_) => {
                // Should not happen with buffers sized from the resampler; play silence.
                self.output[..].fill(0.0);
                self.output_len = self.resampler.output_frames_next();
            }
        }
        self.output_read = 0;
        self.cursor += needed as Ix;
    }
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

#[cfg(test)]
#[path = "resample_tests.rs"]
mod tests;
