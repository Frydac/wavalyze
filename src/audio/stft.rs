//! Short-time Fourier transform for the spectrogram: one column is the spectrum of `size` samples
//! centred on a sample index, windowed, as levels in dBFS per frequency bin.
//!
//! Levels are compensated for the window's gain, so a full-scale sine whose frequency lies on a
//! bin reads 0 dBFS for every window (between bins it reads a bit lower: the window's scalloping
//! loss). Integer samples are scaled to +-1 first. Samples outside the buffer count as zeros.

use std::sync::Arc;

use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex};
use serde::{Deserialize, Serialize};

use crate::audio::{
    buffer::{Buffer, BufferE},
    sample::Sample,
};

/// Level for bins without energy, instead of minus infinity.
pub const MIN_DB: f32 = -240.0;
pub const DEFAULT_SIZE: usize = 2048;
pub const MIN_SIZE: usize = 256;
pub const MAX_SIZE: usize = 32768;

/// Window applied to each frame before the FFT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Window {
    #[default]
    Hann,
    Hamming,
    /// 4-term Blackman-Harris: low leakage (side lobes about -92 dB), wider peaks.
    BlackmanHarris,
    /// No window: the sharpest peaks, the most leakage.
    Rectangular,
}

impl Window {
    pub const ALL: [Window; 4] = [
        Window::Hann,
        Window::Hamming,
        Window::BlackmanHarris,
        Window::Rectangular,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Window::Hann => "Hann",
            Window::Hamming => "Hamming",
            Window::BlackmanHarris => "Blackman-Harris",
            Window::Rectangular => "Rectangular",
        }
    }

    /// The `size` coefficients, in the periodic form used for spectral analysis: the peak is at
    /// index `size / 2`, the frame's centre.
    pub fn coefficients(self, size: usize) -> Vec<f32> {
        let cosine_sum = |a: &[f64]| -> Vec<f32> {
            (0..size)
                .map(|n| {
                    let phase = std::f64::consts::TAU * n as f64 / size as f64;
                    let sum: f64 = a
                        .iter()
                        .enumerate()
                        .map(|(k, &a_k)| {
                            let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
                            sign * a_k * (k as f64 * phase).cos()
                        })
                        .sum();
                    sum as f32
                })
                .collect()
        };
        match self {
            Window::Hann => cosine_sum(&[0.5, 0.5]),
            Window::Hamming => cosine_sum(&[0.54, 0.46]),
            Window::BlackmanHarris => cosine_sum(&[0.35875, 0.48829, 0.14128, 0.01168]),
            Window::Rectangular => vec![1.0; size],
        }
    }
}

/// A planned FFT with its window and work buffers; reuse it for every column of one size and
/// window. Not shared between threads: make one per worker.
pub struct Stft {
    size: usize,
    window: Window,
    coefficients: Vec<f32>,
    /// Sum of the window coefficients: a full-scale sine on a bin gives `gain / 2`.
    gain: f32,
    fft: Arc<dyn RealToComplex<f32>>,
    frame: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
}

impl std::fmt::Debug for Stft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stft")
            .field("size", &self.size)
            .field("window", &self.window)
            .finish_non_exhaustive()
    }
}

impl Stft {
    /// `size`: samples per frame, even and at least 2.
    pub fn new(size: usize, window: Window) -> Self {
        assert!(
            size >= 2 && size.is_multiple_of(2),
            "FFT size must be even and at least 2, got {size}"
        );
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(size);
        let coefficients = window.coefficients(size);
        let gain = coefficients.iter().sum();
        Self {
            size,
            window,
            coefficients,
            gain,
            frame: fft.make_input_vec(),
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
        }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn window(&self) -> Window {
        self.window
    }

    /// Frequency bins from 0 Hz to Nyquist: `size / 2 + 1`.
    pub fn nr_bins(&self) -> usize {
        self.size / 2 + 1
    }

    /// Centre frequency of `bin`.
    pub fn bin_hz(&self, bin: usize, sample_rate: u32) -> f64 {
        bin as f64 * sample_rate as f64 / self.size as f64
    }

    /// Levels (dBFS) of the frame centred on `center`, from a buffer of any sample type.
    pub fn column_db_e(&mut self, buffer: &BufferE, center: i64, out: &mut [f32]) {
        match buffer {
            BufferE::F32(b) => self.column_db(b, center, out),
            BufferE::I32(b) => self.column_db(b, center, out),
            BufferE::I16(b) => self.column_db(b, center, out),
        }
    }

    /// Levels (dBFS) of the frame of `size` samples starting at `center - size / 2`, one per
    /// bin into `out` (`nr_bins()` long). Samples outside the buffer count as zeros.
    pub fn column_db<T: Sample>(&mut self, buffer: &Buffer<T>, center: i64, out: &mut [f32]) {
        self.amplitudes(&buffer.data, buffer.bit_depth, center, out);
        for level in out.iter_mut() {
            *level = magnitude_db(*level);
        }
    }

    /// Amplitudes (1.0: a full-scale sine) of the frame of `size` samples starting at
    /// `center - size / 2` in `data`, one per bin into `out` (`nr_bins()` long). Samples outside
    /// `data` count as zeros, so a slice keeps the frame inside it.
    pub fn amplitudes<T: Sample>(
        &mut self,
        data: &[T],
        bit_depth: u16,
        center: i64,
        out: &mut [f32],
    ) {
        assert_eq!(out.len(), self.nr_bins(), "out must hold one level per bin");
        self.fill_frame(data, bit_depth, center);
        self.fft
            .process_with_scratch(&mut self.frame, &mut self.spectrum, &mut self.scratch)
            .expect("buffers are made by the plan");

        // A sine of amplitude A on bin k gives |X[k]| = A * gain / 2; a constant A gives
        // |X[0]| = A * gain, and the Nyquist bin likewise.
        let last = self.spectrum.len() - 1;
        for (bin, (value, out)) in self.spectrum.iter().zip(out.iter_mut()).enumerate() {
            let scale = if bin == 0 || bin == last {
                1.0 / self.gain
            } else {
                2.0 / self.gain
            };
            *out = value.norm() * scale;
        }
    }

    /// Copy the frame's samples (zeros outside the data), scaled to +-1 and windowed.
    fn fill_frame<T: Sample>(&mut self, data: &[T], bit_depth: u16, center: i64) {
        let start = center - (self.size / 2) as i64;
        for (i, (frame, &w)) in self
            .frame
            .iter_mut()
            .zip(self.coefficients.iter())
            .enumerate()
        {
            let ix = start + i as i64;
            *frame = usize::try_from(ix)
                .ok()
                .and_then(|ix| data.get(ix))
                .map_or(0.0, |s| s.to_norm(bit_depth) as f32 * w);
        }
    }
}

/// Amplitude (1.0 = full scale) to dBFS, at least `MIN_DB`.
pub fn magnitude_db(magnitude: f32) -> f32 {
    if magnitude > 0.0 {
        (20.0 * magnitude.log10()).max(MIN_DB)
    } else {
        MIN_DB
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const SIZE: usize = 2048;

    fn sine(freq: f64, amplitude: f64, len: usize) -> Buffer<f32> {
        let mut buffer = Buffer::new(RATE, 32);
        buffer.data = (0..len)
            .map(|n| {
                (amplitude * (std::f64::consts::TAU * freq * n as f64 / RATE as f64).sin()) as f32
            })
            .collect();
        buffer
    }

    fn column(stft: &mut Stft, buffer: &Buffer<f32>, center: i64) -> Vec<f32> {
        let mut out = vec![0.0; stft.nr_bins()];
        stft.column_db(buffer, center, &mut out);
        out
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
    fn full_scale_sine_on_a_bin_reads_0_dbfs_for_every_window() {
        let bin = 40;
        let freq = bin as f64 * RATE as f64 / SIZE as f64; // 937.5 Hz
        let buffer = sine(freq, 1.0, 4 * SIZE);
        for window in Window::ALL {
            let mut stft = Stft::new(SIZE, window);
            let (peak_bin, level) = peak(&column(&mut stft, &buffer, 2 * SIZE as i64));
            assert_eq!(peak_bin, bin, "{window:?}");
            assert!(level.abs() < 0.01, "{window:?}: {level} dBFS");
        }
    }

    #[test]
    fn full_scale_1khz_sine_peaks_near_its_bin_within_the_scalloping_loss() {
        // 1 kHz lies between bins 42 and 43 (23.4 Hz apart); the worst-case scalloping loss is
        // 3.9 dB for no window, 1.4 dB for Hann and less for the others.
        let buffer = sine(1000.0, 1.0, 4 * SIZE);
        for (window, max_loss) in [
            (Window::Hann, 1.5),
            (Window::Hamming, 1.8),
            (Window::BlackmanHarris, 0.9),
            (Window::Rectangular, 4.0),
        ] {
            let mut stft = Stft::new(SIZE, window);
            let levels = column(&mut stft, &buffer, 2 * SIZE as i64);
            let (peak_bin, level) = peak(&levels);
            let peak_hz = stft.bin_hz(peak_bin, RATE);
            assert!((peak_hz - 1000.0).abs() < 23.5, "{window:?}: {peak_hz} Hz");
            assert!(
                level <= 0.01 && level > -max_loss,
                "{window:?}: {level} dBFS"
            );
        }
    }

    #[test]
    fn half_scale_sine_reads_minus_6_dbfs() {
        let buffer = sine(937.5, 0.5, 4 * SIZE);
        let mut stft = Stft::new(SIZE, Window::Hann);
        let (_, level) = peak(&column(&mut stft, &buffer, 2 * SIZE as i64));
        assert!((level + 6.02).abs() < 0.01, "{level} dBFS");
    }

    #[test]
    fn blackman_harris_keeps_leakage_below_90_db_away_from_the_peak() {
        let buffer = sine(1000.0, 1.0, 4 * SIZE);
        let mut stft = Stft::new(SIZE, Window::BlackmanHarris);
        let levels = column(&mut stft, &buffer, 2 * SIZE as i64);
        let (peak_bin, _) = peak(&levels);
        for (bin, &level) in levels.iter().enumerate() {
            if bin.abs_diff(peak_bin) > 6 {
                assert!(level < -90.0, "bin {bin}: {level} dBFS");
            }
        }
    }

    #[test]
    fn silence_and_frames_outside_the_buffer_are_at_the_floor() {
        let mut stft = Stft::new(SIZE, Window::Hann);
        let mut silence = Buffer::new(RATE, 32);
        silence.data = vec![0.0f32; 4 * SIZE];
        assert!(
            column(&mut stft, &silence, 2 * SIZE as i64)
                .iter()
                .all(|&l| l == MIN_DB)
        );

        let buffer = sine(937.5, 1.0, SIZE);
        for center in [-(SIZE as i64), 2 * SIZE as i64] {
            let levels = column(&mut stft, &buffer, center);
            assert!(levels.iter().all(|&l| l == MIN_DB), "center {center}");
        }
    }

    #[test]
    fn frames_at_the_file_edges_see_zeros_outside() {
        // A full-scale constant: the DC bin reads 0 dBFS inside the file. A frame centred on the
        // start or the end of the file has half its window outside: half the amplitude, -6 dB.
        let mut buffer = Buffer::new(RATE, 32);
        buffer.data = vec![1.0f32; 4 * SIZE];
        let mut stft = Stft::new(SIZE, Window::Hann);
        let dc = |stft: &mut Stft, center| column(stft, &buffer, center)[0];
        assert!(dc(&mut stft, 2 * SIZE as i64).abs() < 0.01);
        for center in [0, 4 * SIZE as i64] {
            let level = dc(&mut stft, center);
            assert!((level + 6.02).abs() < 0.05, "center {center}: {level} dBFS");
        }
    }

    #[test]
    fn integer_samples_are_scaled_to_full_scale() {
        let float = sine(937.5, 1.0, 4 * SIZE);
        let mut int16 = Buffer::new(RATE, 16);
        int16.data = float
            .data
            .iter()
            .map(|&s| (s * i16::MAX as f32).round() as i16)
            .collect();
        let mut stft = Stft::new(SIZE, Window::Hann);
        let mut out = vec![0.0; stft.nr_bins()];
        stft.column_db_e(&BufferE::I16(int16), 2 * SIZE as i64, &mut out);
        let (bin, level) = peak(&out);
        assert_eq!(bin, 40);
        assert!(level.abs() < 0.01, "{level} dBFS");
    }

    #[test]
    fn hann_peaks_at_the_frame_centre() {
        let w = Window::Hann.coefficients(8);
        assert_eq!(w[0], 0.0);
        assert!((w[4] - 1.0).abs() < 1e-6);
        assert!((w[2] - w[6]).abs() < 1e-6);
    }

    #[test]
    fn bins_and_their_frequencies() {
        let stft = Stft::new(SIZE, Window::Hann);
        assert_eq!(stft.nr_bins(), SIZE / 2 + 1);
        assert_eq!(stft.bin_hz(0, RATE), 0.0);
        assert_eq!(stft.bin_hz(SIZE / 2, RATE), RATE as f64 / 2.0);
    }
}
