//! Spectra of a sample range, to compare tracks: the average of short windowed FFTs (Welch's
//! method, as audio analyzers do) with the highest level per bin over those frames, or one FFT
//! over the whole range (finest frequency steps, but noisy for noise-like signals).
//!
//! Levels are amplitudes in dBFS like the spectrogram's: a full-scale sine on a bin reads 0 dBFS.
//! The average is taken over power (amplitude squared).

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::audio::{
    buffer::BufferE,
    sample::Sample,
    stft::{Stft, Window, magnitude_db},
};

/// Most samples one FFT over the whole range takes (about 87 s at 48 kHz); a longer range uses
/// its first this many samples.
pub const MAX_WHOLE: usize = 1 << 22;

/// How a spectrum is computed and shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Method {
    /// The average of short FFTs over the range.
    #[default]
    Average,
    /// The average, and the highest level per bin over the same FFTs.
    AverageMax,
    /// One FFT over the whole range.
    Whole,
}

impl Method {
    pub const ALL: [Method; 3] = [Method::Average, Method::AverageMax, Method::Whole];

    pub fn label(self) -> &'static str {
        match self {
            Method::Average => "Average",
            Method::AverageMax => "Average + max",
            Method::Whole => "Whole range",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Method::Average => {
                "The average of short FFTs (the spectrogram's FFT size and window, half \
                 overlapping) over the range: a smooth curve that compares well."
            }
            Method::AverageMax => {
                "The average, plus a thinner curve with the highest level each frequency \
                 reached in any of those FFTs: shows how loud short events got."
            }
            Method::Whole => {
                "One FFT over the whole range: frequency steps as fine as 1 / its length \
                 (1 s: 1 Hz), but noise looks ragged and doesn't smooth out with a longer range."
            }
        }
    }

    /// Whether the spectrum is one FFT over the whole range.
    pub fn whole(self) -> bool {
        self == Method::Whole
    }
}

/// Spectrum settings, one global set; the FFT size and window come from the spectrogram's.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub method: Method,
}

/// What to compute: a range of a buffer's samples (local indices, end exclusive).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Request {
    pub start: usize,
    pub end: usize,
    pub sample_rate: u32,
    /// Samples per averaged FFT (a power of two).
    pub fft_size: usize,
    pub window: Window,
    /// One FFT over the whole range instead of averaged frames.
    pub whole: bool,
}

/// A computed spectrum, one level per bin from 0 Hz to Nyquist.
#[derive(Debug, Clone, PartialEq)]
pub struct Spectrum {
    /// Hz between bins.
    pub bin_hz: f64,
    /// Average level per bin (dBFS).
    pub average: Vec<f32>,
    /// Highest level per bin over the frames (dBFS); the same as `average` for one frame.
    pub max: Vec<f32>,
    pub frames: usize,
    /// Samples the spectrum is over: fewer than the range when it ran past the buffer or past
    /// [`MAX_WHOLE`].
    pub samples: usize,
}

/// The spectrum of `request`'s range of `buffer`. Samples outside the range count as zeros.
pub fn compute(buffer: &BufferE, request: &Request) -> Spectrum {
    match buffer {
        BufferE::F32(b) => compute_in(&b.data, b.bit_depth, request),
        BufferE::I32(b) => compute_in(&b.data, b.bit_depth, request),
        BufferE::I16(b) => compute_in(&b.data, b.bit_depth, request),
    }
}

fn compute_in<T: Sample + Sync>(data: &[T], bit_depth: u16, request: &Request) -> Spectrum {
    let end = request.end.min(data.len());
    let start = request.start.min(end);
    let range = &data[start..end];
    if request.whole {
        whole(range, bit_depth, request)
    } else {
        averaged(range, bit_depth, request)
    }
}

fn whole<T: Sample>(range: &[T], bit_depth: u16, request: &Request) -> Spectrum {
    let samples = range.len().min(MAX_WHOLE);
    // Even, at least 2: an odd count gets one zero.
    let size = samples.max(2).next_multiple_of(2);
    let mut stft = Stft::new(size, request.window);
    let mut amplitudes = vec![0.0; stft.nr_bins()];
    stft.amplitudes(
        &range[..samples],
        bit_depth,
        (size / 2) as i64,
        &mut amplitudes,
    );
    let levels: Vec<f32> = amplitudes.into_iter().map(magnitude_db).collect();
    Spectrum {
        bin_hz: request.sample_rate as f64 / size as f64,
        average: levels.clone(),
        max: levels,
        frames: 1,
        samples,
    }
}

fn averaged<T: Sample + Sync>(range: &[T], bit_depth: u16, request: &Request) -> Spectrum {
    let size = request.fft_size;
    let hop = size / 2;
    let nr_bins = size / 2 + 1;
    // Frames that fit in the range, half overlapping; a range shorter than a frame: one frame
    // over it, zeros around.
    let centers: Vec<i64> = if range.len() >= size {
        (0..=(range.len() - size) / hop)
            .map(|i| (i * hop + size / 2) as i64)
            .collect()
    } else {
        vec![(range.len() / 2) as i64]
    };
    let window = request.window;
    let (power, max) = centers
        .par_iter()
        .fold(
            || {
                let stft = Stft::new(size, window);
                (
                    stft,
                    vec![0.0f32; nr_bins],
                    vec![0.0f64; nr_bins],
                    vec![0.0f32; nr_bins],
                )
            },
            |(mut stft, mut amplitudes, mut power, mut max), &center| {
                stft.amplitudes(range, bit_depth, center, &mut amplitudes);
                for ((p, m), &a) in power.iter_mut().zip(max.iter_mut()).zip(&amplitudes) {
                    *p += f64::from(a) * f64::from(a);
                    *m = m.max(a);
                }
                (stft, amplitudes, power, max)
            },
        )
        .map(|(_, _, power, max)| (power, max))
        .reduce(
            || (vec![0.0; nr_bins], vec![0.0; nr_bins]),
            |(mut power, mut max), (other_power, other_max)| {
                for (p, o) in power.iter_mut().zip(other_power) {
                    *p += o;
                }
                for (m, o) in max.iter_mut().zip(other_max) {
                    *m = m.max(o);
                }
                (power, max)
            },
        );
    let frames = centers.len();
    Spectrum {
        bin_hz: request.sample_rate as f64 / size as f64,
        average: power
            .into_iter()
            .map(|p| magnitude_db((p / frames as f64).sqrt() as f32))
            .collect(),
        max: max.into_iter().map(magnitude_db).collect(),
        frames,
        samples: range.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::buffer::Buffer;

    const RATE: u32 = 48_000;

    fn buffer(samples: impl Iterator<Item = f64>) -> BufferE {
        let mut buffer = Buffer::new(RATE, 32);
        buffer.data = samples.map(|s| s as f32).collect();
        BufferE::F32(buffer)
    }

    fn sine(freq: f64, amplitude: f64, n: usize) -> f64 {
        amplitude * (std::f64::consts::TAU * freq * n as f64 / RATE as f64).sin()
    }

    fn request(start: usize, end: usize, whole: bool) -> Request {
        Request {
            start,
            end,
            sample_rate: RATE,
            fft_size: 2048,
            window: Window::Hann,
            whole,
        }
    }

    fn peak(levels: &[f32]) -> (usize, f32) {
        levels
            .iter()
            .copied()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
    }

    #[test]
    fn a_steady_sine_reads_its_amplitude_in_the_average_and_the_max() {
        // On bin 43 of a 2048 FFT at 48 kHz.
        let freq = 43.0 * RATE as f64 / 2048.0;
        let buffer = buffer((0..48_000).map(|n| sine(freq, 0.5, n)));
        let spectrum = compute(&buffer, &request(0, 48_000, false));
        assert_eq!(spectrum.frames, (48_000 - 2048) / 1024 + 1);
        assert_eq!(spectrum.average.len(), 1025);
        let (bin, level) = peak(&spectrum.average);
        assert_eq!(bin, 43);
        assert!((level + 6.02).abs() < 0.05, "{level}");
        assert!((spectrum.max[43] - level).abs() < 0.05);
    }

    #[test]
    fn max_shows_a_short_burst_the_average_dilutes() {
        // Silence with 2048 samples of a full-scale sine in the middle of one second.
        let freq = 100.0 * RATE as f64 / 2048.0;
        let buffer = buffer((0..48_000).map(|n| {
            let burst = (24_000..26_048).contains(&n);
            if burst { sine(freq, 1.0, n) } else { 0.0 }
        }));
        let spectrum = compute(&buffer, &request(0, 48_000, false));
        assert!(spectrum.max[100] > -1.0, "max {}", spectrum.max[100]);
        assert!(
            spectrum.average[100] < -10.0,
            "average {}",
            spectrum.average[100]
        );
        assert!(
            spectrum
                .max
                .iter()
                .zip(&spectrum.average)
                .all(|(max, average)| max >= average)
        );
    }

    #[test]
    fn samples_outside_the_range_are_left_out() {
        // Loud everywhere but in the range, which is shorter than a frame.
        let buffer = buffer((0..10_000).map(|n| {
            if (5_000..5_500).contains(&n) {
                0.0
            } else {
                sine(1000.0, 1.0, n)
            }
        }));
        for whole in [false, true] {
            let spectrum = compute(&buffer, &request(5_000, 5_500, whole));
            assert_eq!(spectrum.frames, 1);
            assert_eq!(spectrum.samples, 500);
            assert!(
                spectrum.average.iter().all(|&l| l <= -200.0),
                "whole {whole}"
            );
        }
    }

    #[test]
    fn whole_range_steps_by_one_over_its_length() {
        let buffer = buffer((0..48_000).map(|n| sine(1000.0, 0.5, n)));
        let spectrum = compute(&buffer, &request(0, 48_000, true));
        assert_eq!(spectrum.bin_hz, 1.0);
        assert_eq!(spectrum.average.len(), 24_001);
        let (bin, level) = peak(&spectrum.average);
        assert_eq!(bin, 1000);
        assert!((level + 6.02).abs() < 0.05, "{level}");
        assert_eq!(spectrum.average, spectrum.max);
    }

    #[test]
    fn a_range_past_the_buffer_stops_at_its_end() {
        let buffer = buffer((0..3_000).map(|n| sine(1000.0, 0.5, n)));
        let spectrum = compute(&buffer, &request(1_000, 50_000, false));
        assert_eq!(spectrum.samples, 2_000);
        assert_eq!(spectrum.frames, 1);
        let empty = compute(&buffer, &request(9_000, 9_500, true));
        assert_eq!(empty.samples, 0);
    }
}
