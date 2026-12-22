//! Test signal: pink noise on one output, to check which speaker an output feeds.
//!
//! Device-free; `output` plays it.

use std::sync::{
    Arc,
    atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed},
};

/// Level of the test signal before the master gain: -20 dBFS RMS, audible without being loud.
pub const LEVEL_DB: f32 = -20.0;

/// Measured RMS of [`PinkNoise`] (see the tests), to scale it to [`LEVEL_DB`].
const PINK_RMS: f32 = 0.194;

/// Gain change per frame towards the target gain: about 10 ms from silence at 48 kHz, so start
/// and gain changes do not click.
const GAIN_STEP: f32 = 1.0 / 1000.0;

/// Pink noise (-3 dB per octave) from white noise, with Paul Kellet's filter.
#[derive(Debug, Clone)]
pub struct PinkNoise {
    seed: u32,
    b: [f32; 7],
}

impl Default for PinkNoise {
    fn default() -> Self {
        Self {
            seed: 0x1234_5678,
            b: [0.0; 7],
        }
    }
}

impl PinkNoise {
    /// White noise in -1..1 (xorshift).
    fn white(&mut self) -> f32 {
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    pub fn next_sample(&mut self) -> f32 {
        let white = self.white();
        let b = &mut self.b;
        b[0] = 0.99886 * b[0] + white * 0.055_517_9;
        b[1] = 0.99332 * b[1] + white * 0.075_075_9;
        b[2] = 0.96900 * b[2] + white * 0.153_852;
        b[3] = 0.86650 * b[3] + white * 0.310_485_6;
        b[4] = 0.55000 * b[4] + white * 0.532_952_2;
        b[5] = -0.7616 * b[5] - white * 0.016_898;
        let pink = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + white * 0.5362;
        b[6] = white * 0.115_926;
        pink * 0.11
    }
}

/// What the UI changes while the test signal plays: the output and the gain.
#[derive(Debug)]
pub struct Controls {
    output: AtomicUsize,
    /// Master gain (linear) as `f32` bits.
    master_gain: AtomicU32,
}

impl Controls {
    pub fn new(output: usize, master_gain: f32) -> Arc<Self> {
        Arc::new(Self {
            output: AtomicUsize::new(output),
            master_gain: AtomicU32::new(master_gain.to_bits()),
        })
    }

    pub fn output(&self) -> usize {
        self.output.load(Relaxed)
    }

    pub fn set_output(&self, output: usize) {
        self.output.store(output, Relaxed);
    }

    pub fn set_master_gain(&self, gain: f32) {
        self.master_gain.store(gain.to_bits(), Relaxed);
    }
}

/// Audio-thread side: renders the noise on one output, silence on the others.
#[derive(Debug)]
pub struct Render {
    noise: PinkNoise,
    nr_outputs: usize,
    controls: Arc<Controls>,
    gain: f32,
}

impl Render {
    pub fn new(nr_outputs: usize, controls: Arc<Controls>) -> Self {
        Self {
            noise: PinkNoise::default(),
            nr_outputs: nr_outputs.max(1),
            controls,
            gain: 0.0,
        }
    }

    /// Fill one block of interleaved output. Does not allocate or lock.
    pub fn process(&mut self, out: &mut [f32]) {
        let output = self.controls.output();
        let target = 10f32.powf(LEVEL_DB / 20.0) / PINK_RMS
            * f32::from_bits(self.controls.master_gain.load(Relaxed));
        for frame in out.chunks_mut(self.nr_outputs) {
            self.gain += (target - self.gain).clamp(-GAIN_STEP, GAIN_STEP);
            let value = (self.noise.next_sample() * self.gain).clamp(-1.0, 1.0);
            for (ix, sample) in frame.iter_mut().enumerate() {
                *sample = if ix == output { value } else { 0.0 };
            }
        }
    }
}

#[cfg(test)]
#[path = "test_signal_tests.rs"]
mod tests;
