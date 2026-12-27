//! Spectrogram images: STFT columns over a sample range, mapped to pixel rows on a log or linear
//! frequency axis and colored with magma. Pure functions; the worker that runs them lives in
//! `model::spectrogram`.

pub mod magma;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::audio::{
    buffer::BufferE,
    stft::{self, Stft, Window},
};

/// Lowest frequency on the log scale.
pub const LOG_MIN_HZ: f64 = 20.0;

/// Spectrogram settings, one global set.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Samples per FFT frame, a power of two from `stft::MIN_SIZE` to `stft::MAX_SIZE`.
    pub fft_size: usize,
    pub window: Window,
    /// dBFS shown as the darkest color; lower is clamped to it.
    pub db_floor: f32,
    /// dBFS shown as the lightest color.
    pub db_ceiling: f32,
    pub frequency_scale: FrequencyScale,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fft_size: stft::DEFAULT_SIZE,
            window: Window::default(),
            db_floor: -120.0,
            db_ceiling: 0.0,
            frequency_scale: FrequencyScale::default(),
        }
    }
}

impl Settings {
    /// FFT size as used: a power of two within the limits.
    pub fn fft_size(&self) -> usize {
        self.fft_size
            .clamp(stft::MIN_SIZE, stft::MAX_SIZE)
            .next_power_of_two()
    }

    /// Whether `self` and `other` differ at most in the dB floor and ceiling, so an image made
    /// with one can be recolored for the other without computing it again.
    pub fn same_levels(&self, other: &Settings) -> bool {
        let colorless = |s: &Settings| Settings {
            db_floor: 0.0,
            db_ceiling: 0.0,
            ..*s
        };
        colorless(self) == colorless(other)
    }

    /// Position of `db` between floor (0) and ceiling (1), clamped.
    pub fn db_fraction(&self, db: f32) -> f32 {
        let span = self.db_ceiling - self.db_floor;
        if span > 0.0 {
            ((db - self.db_floor) / span).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// How frequencies spread over the lane's height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FrequencyScale {
    /// `LOG_MIN_HZ` at the bottom to Nyquist at the top, octaves equally high.
    #[default]
    Log,
    /// 0 Hz at the bottom to Nyquist at the top.
    Linear,
}

impl FrequencyScale {
    pub fn label(self) -> &'static str {
        match self {
            FrequencyScale::Log => "Log",
            FrequencyScale::Linear => "Linear",
        }
    }

    /// Lowest frequency shown (at the bottom edge).
    pub fn min_hz(self, nyquist: f64) -> f64 {
        match self {
            FrequencyScale::Log if nyquist > LOG_MIN_HZ * 2.0 => LOG_MIN_HZ,
            FrequencyScale::Log => nyquist / 1024.0,
            FrequencyScale::Linear => 0.0,
        }
    }

    /// Frequency at `y`, the fraction of the height from the top (0: Nyquist, 1: the bottom).
    pub fn hz_at(self, y: f64, nyquist: f64) -> f64 {
        let low = self.min_hz(nyquist);
        let up = 1.0 - y;
        match self {
            FrequencyScale::Log => low * (nyquist / low).powf(up),
            FrequencyScale::Linear => low + (nyquist - low) * up,
        }
    }

    /// Inverse of [`Self::hz_at`]: the fraction of the height from the top where `hz` sits.
    pub fn y_of(self, hz: f64, nyquist: f64) -> f64 {
        let low = self.min_hz(nyquist);
        let up = match self {
            FrequencyScale::Log => (hz / low).ln() / (nyquist / low).ln(),
            FrequencyScale::Linear => (hz - low) / (nyquist - low),
        };
        1.0 - up
    }
}

/// What to compute: a range of the buffer's samples (local indices, end exclusive) at a size in
/// pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Request {
    pub ix_start: f64,
    pub ix_end: f64,
    pub width: usize,
    pub height: usize,
    pub sample_rate: u32,
    pub settings: Settings,
}

/// A computed spectrogram: `columns` by `rows`, row-major from the top-left.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub columns: usize,
    pub rows: usize,
    pub pixels: Vec<egui::Color32>,
    /// Level (dBFS) per pixel, for reading values back (hover).
    pub db: Vec<f32>,
}

impl Request {
    /// Number of FFT columns: one per pixel, but no closer than an eighth of the FFT size
    /// (zoomed in, the columns are stretched).
    pub fn columns(&self) -> usize {
        let hop = (self.settings.fft_size() / 8).max(1) as f64;
        let len = (self.ix_end - self.ix_start).max(0.0);
        ((len / hop).ceil() as usize).clamp(1, self.width.max(1))
    }

    /// Sample index each column's frame is centred on.
    pub fn column_center(&self, column: usize, columns: usize) -> i64 {
        let len = self.ix_end - self.ix_start;
        (self.ix_start + (column as f64 + 0.5) * len / columns as f64).floor() as i64
    }
}

/// Where a pixel row takes its level from.
#[derive(Debug, Clone, Copy, PartialEq)]
enum RowSource {
    /// The highest level of these bins (the row spans one or more whole bins).
    Max { first: usize, last: usize },
    /// Between two neighbouring bins (the row is narrower than a bin).
    Lerp { bin: usize, frac: f32 },
}

fn row_sources(request: &Request, nr_bins: usize, fft_size: usize) -> Vec<RowSource> {
    let nyquist = request.sample_rate as f64 / 2.0;
    let bin_hz = request.sample_rate as f64 / fft_size as f64;
    let rows = request.height;
    let scale = request.settings.frequency_scale;
    let last_bin = nr_bins - 1;
    (0..rows)
        .map(|row| {
            let top = scale.hz_at(row as f64 / rows as f64, nyquist) / bin_hz;
            let bottom = scale.hz_at((row + 1) as f64 / rows as f64, nyquist) / bin_hz;
            let first = bottom.ceil();
            let last = top.floor();
            if first <= last {
                Max {
                    first: (first as usize).min(last_bin),
                    last: (last as usize).min(last_bin),
                }
            } else {
                let center = scale.hz_at((row as f64 + 0.5) / rows as f64, nyquist) / bin_hz;
                let bin = (center.floor() as usize).min(last_bin.saturating_sub(1));
                Lerp {
                    bin,
                    frac: (center - bin as f64).clamp(0.0, 1.0) as f32,
                }
            }
        })
        .collect()
}
use RowSource::{Lerp, Max};

/// Compute the spectrogram image for `request` from `buffer`, columns in parallel.
pub fn render(buffer: &BufferE, request: &Request) -> Image {
    let fft_size = request.settings.fft_size();
    let window = request.settings.window;
    let columns = request.columns();
    let rows = request.height;
    let nr_bins = fft_size / 2 + 1;
    let sources = row_sources(request, nr_bins, fft_size);

    let column_levels: Vec<Vec<f32>> = (0..columns)
        .into_par_iter()
        .map_init(
            || (Stft::new(fft_size, window), vec![0.0; nr_bins]),
            |(stft, bins), column| {
                stft.column_db_e(buffer, request.column_center(column, columns), bins);
                sources
                    .iter()
                    .map(|source| match *source {
                        Max { first, last } => bins[first..=last]
                            .iter()
                            .copied()
                            .fold(f32::NEG_INFINITY, f32::max),
                        Lerp { bin, frac } => bins[bin] + (bins[bin + 1] - bins[bin]) * frac,
                    })
                    .collect()
            },
        )
        .collect();

    let mut db = vec![0.0; columns * rows];
    for (column, levels) in column_levels.iter().enumerate() {
        for (row, &level) in levels.iter().enumerate() {
            db[row * columns + column] = level;
        }
    }
    let pixels = colors(&db, &request.settings);
    Image {
        columns,
        rows,
        pixels,
        db,
    }
}

/// The colors of `db` levels between the settings' floor and ceiling.
pub fn colors(db: &[f32], settings: &Settings) -> Vec<egui::Color32> {
    db.iter()
        .map(|&level| magma::color(settings.db_fraction(level)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::buffer::Buffer;

    const RATE: u32 = 48_000;

    fn request(ix_end: f64, width: usize, height: usize, scale: FrequencyScale) -> Request {
        Request {
            ix_start: 0.0,
            ix_end,
            width,
            height,
            sample_rate: RATE,
            settings: Settings {
                frequency_scale: scale,
                ..Settings::default()
            },
        }
    }

    fn sine(freq: f64, len: usize) -> BufferE {
        let mut buffer = Buffer::new(RATE, 32);
        buffer.data = (0..len)
            .map(|n| (std::f64::consts::TAU * freq * n as f64 / RATE as f64).sin() as f32)
            .collect();
        BufferE::F32(buffer)
    }

    #[test]
    fn frequency_scales_run_from_the_top_down_and_invert() {
        let nyquist = RATE as f64 / 2.0;
        for scale in [FrequencyScale::Log, FrequencyScale::Linear] {
            assert!((scale.hz_at(0.0, nyquist) - nyquist).abs() < 1e-6);
            assert!((scale.hz_at(1.0, nyquist) - scale.min_hz(nyquist)).abs() < 1e-6);
            for hz in [50.0, 1000.0, 15000.0] {
                let y = scale.y_of(hz, nyquist);
                assert!(
                    (scale.hz_at(y, nyquist) - hz).abs() < 1e-6,
                    "{scale:?} {hz}"
                );
            }
        }
        // Log: every octave equally high.
        let log = FrequencyScale::Log;
        let octave = |hz: f64| log.y_of(hz, nyquist) - log.y_of(2.0 * hz, nyquist);
        assert!((octave(100.0) - octave(5000.0)).abs() < 1e-9);
        assert_eq!(log.min_hz(nyquist), LOG_MIN_HZ);
    }

    #[test]
    fn columns_one_per_pixel_but_not_closer_than_an_eighth_frame() {
        // Zoomed out: far more samples than pixels.
        assert_eq!(request(1e6, 800, 10, FrequencyScale::Log).columns(), 800);
        // Zoomed in: 4096 samples, hop 2048 / 8 = 256: 16 columns stretched over 800 pixels.
        assert_eq!(request(4096.0, 800, 10, FrequencyScale::Log).columns(), 16);
        assert_eq!(request(10.0, 800, 10, FrequencyScale::Log).columns(), 1);
        let r = request(800.0, 4, 10, FrequencyScale::Log);
        let centers: Vec<_> = (0..4).map(|c| r.column_center(c, 4)).collect();
        assert_eq!(centers, [100, 300, 500, 700]);
    }

    #[test]
    fn rows_take_the_peak_of_wide_bands_and_interpolate_narrow_ones() {
        let r = request(1e6, 100, 100, FrequencyScale::Linear);
        let sources = row_sources(&r, 1025, 2048);
        // Linear, 1024 bins over 100 rows: each row spans whole bins; the top row reaches Nyquist.
        assert!(matches!(sources[0], Max { last: 1024, .. }));
        assert!(sources.iter().all(|s| matches!(s, Max { .. })));
        // Log: the bottom rows (20 Hz, bins 23 Hz apart) fall between bins.
        let r = request(1e6, 100, 400, FrequencyScale::Log);
        let sources = row_sources(&r, 1025, 2048);
        assert!(matches!(sources[399], Lerp { bin: 0, .. }));
        assert!(matches!(sources[0], Max { .. }));
    }

    #[test]
    fn a_sine_is_brightest_in_the_row_of_its_frequency() {
        let buffer = sine(1000.0, 48_000);
        for scale in [FrequencyScale::Log, FrequencyScale::Linear] {
            let r = request(48_000.0, 50, 200, scale);
            let image = render(&buffer, &r);
            assert_eq!((image.columns, image.rows), (50, 200));
            assert_eq!(image.pixels.len(), 50 * 200);
            let column = 25;
            let (row, level) = (0..image.rows)
                .map(|row| (row, image.db[row * image.columns + column]))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            let nyquist = RATE as f64 / 2.0;
            let top = scale.hz_at(row as f64 / 200.0, nyquist);
            let bottom = scale.hz_at((row + 1) as f64 / 200.0, nyquist);
            // Within the row, give or take the peak's half width (one bin with Hann, 23 Hz).
            assert!(
                bottom - 24.0 <= 1000.0 && 1000.0 <= top + 24.0,
                "{scale:?}: row {row}"
            );
            assert!(level > -1.5, "{scale:?}: {level} dBFS");
            assert_eq!(
                image.pixels[row * 50 + column],
                magma::color(r.settings.db_fraction(level))
            );
        }
    }

    #[test]
    fn silence_is_the_darkest_color() {
        let mut buffer = Buffer::new(RATE, 32);
        buffer.data = vec![0.0f32; 10_000];
        let image = render(
            &BufferE::F32(buffer),
            &request(10_000.0, 20, 20, FrequencyScale::Log),
        );
        assert!(image.pixels.iter().all(|&p| p == magma::color(0.0)));
    }

    #[test]
    fn fft_size_is_kept_to_a_power_of_two_within_the_limits() {
        let size = |fft_size| {
            Settings {
                fft_size,
                ..Settings::default()
            }
            .fft_size()
        };
        assert_eq!(size(2048), 2048);
        assert_eq!(size(3000), 4096);
        assert_eq!(size(1), stft::MIN_SIZE);
        assert_eq!(size(1 << 20), stft::MAX_SIZE);
    }
}
