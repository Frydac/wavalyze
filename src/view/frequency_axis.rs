//! The frequency axis of spectrogram lanes and the Spectrum window: tick positions and labels in
//! Hz, on a log or linear scale, and the hovered frequency as text.

use crate::audio::spectrogram::{Band, FrequencyScale};

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FrequencyTick {
    pub hz: f64,
    /// `None`: a short tick without a label.
    pub label: Option<String>,
}

/// Ticks from the bottom up. Log: 1, 2, 5 per decade labelled, the other digits as short ticks
/// when a decade is tall enough. Linear, or a log band too narrow for three such labels: a
/// 1-2-5 step about every 30 points.
pub(crate) fn frequency_ticks(
    scale: FrequencyScale,
    band: Band,
    height: f32,
) -> Vec<FrequencyTick> {
    let height = height as f64;
    let valid = band.high > band.low && height > 0.0;
    if !valid {
        return Vec::new();
    }
    if scale == FrequencyScale::Log {
        let ticks = log_ticks(band, height);
        if ticks.iter().filter(|t| t.label.is_some()).count() >= 3 {
            return ticks;
        }
    }
    let step = nice_step((band.high - band.low) * 30.0 / height);
    let mut i = (band.low / step).ceil();
    let mut ticks = Vec::new();
    while i * step <= band.high {
        let hz = i * step;
        ticks.push(FrequencyTick {
            hz,
            label: Some(hz_step_label(hz, step)),
        });
        i += 1.0;
    }
    ticks
}

pub(crate) fn log_ticks(band: Band, height: f64) -> Vec<FrequencyTick> {
    let decade_height = height * (10f64.ln() / (band.high / band.low).ln());
    let minor = decade_height >= 80.0;
    let mut decade = 10f64.powf(band.low.log10().floor());
    let mut ticks = Vec::new();
    while decade <= band.high {
        for digit in 1..10 {
            let hz = digit as f64 * decade;
            let labelled = matches!(digit, 1 | 2 | 5);
            if hz >= band.low && hz <= band.high && (labelled || minor) {
                ticks.push(FrequencyTick {
                    hz,
                    label: labelled.then(|| hz_label(hz)),
                });
            }
        }
        decade *= 10.0;
    }
    ticks
}

/// The smallest of 1, 2, 5 times a power of ten that is at least `min`.
pub(crate) fn nice_step(min: f64) -> f64 {
    let decade = 10f64.powf(min.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|m| m * decade)
        .find(|&step| step >= min)
        .unwrap_or(10.0 * decade)
}

/// "500", "1k", "2.5k", "22.05k".
pub(crate) fn hz_label(hz: f64) -> String {
    if hz < 1000.0 {
        format!("{}", hz.round())
    } else {
        let khz = format!("{:.2}", hz / 1000.0);
        format!("{}k", khz.trim_end_matches('0').trim_end_matches('.'))
    }
}

/// A tick label as precise as the ticks' `step`: "150", "1.05k", "100.5".
pub(crate) fn hz_step_label(hz: f64, step: f64) -> String {
    let (value, step, suffix) = if hz >= 1000.0 {
        (hz / 1000.0, step / 1000.0, "k")
    } else {
        (hz, step, "")
    };
    format!("{}{suffix}", fixed(value, step))
}

/// `value` with the decimals `precision` needs, without trailing zeros.
pub(crate) fn fixed(value: f64, precision: f64) -> String {
    let decimals = (-precision.log10()).ceil().clamp(0.0, 6.0) as usize;
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

/// The hovered frequency, as precise as a point (`hz_per_point`) but no more than three
/// significant digits zoomed out: "43.1 Hz", "997 Hz", "1.25 kHz", "1.050 kHz".
pub(crate) fn hz_readout(hz: f64, hz_per_point: f64) -> String {
    let (value, unit, scale) = if hz >= 1000.0 {
        (hz / 1000.0, "kHz", 1000.0)
    } else {
        (hz, "Hz", 1.0)
    };
    // Three significant digits, or finer when a point covers less.
    let digits = 10f64.powf(value.abs().max(1.0).log10().floor() - 2.0);
    let precision = (hz_per_point / scale).min(digits);
    // Rounded, not up: just under 1 Hz a point still reads in whole Hz.
    let decimals = (-precision.log10()).round().clamp(0.0, 6.0) as usize;
    format!("{value:.decimals$} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hz_readout_keeps_three_digits_or_a_point() {
        // Zoomed out (a point covers 100 Hz): three digits.
        assert_eq!(hz_readout(43.07, 100.0), "43.1 Hz");
        assert_eq!(hz_readout(997.2, 100.0), "997 Hz");
        assert_eq!(hz_readout(1250.0, 100.0), "1.25 kHz");
        assert_eq!(hz_readout(12_345.0, 100.0), "12.3 kHz");
        // Zoomed in: as fine as a point.
        assert_eq!(hz_readout(1050.23, 0.5), "1.050 kHz");
        assert_eq!(hz_readout(1050.23, 0.98), "1.050 kHz");
        assert_eq!(hz_readout(440.123, 0.05), "440.1 Hz");
    }

    #[test]
    fn step_labels_show_the_step() {
        assert_eq!(hz_step_label(15_000.0, 5_000.0), "15k");
        assert_eq!(hz_step_label(1_050.0, 50.0), "1.05k");
        assert_eq!(hz_step_label(100.5, 0.5), "100.5");
        assert_eq!(hz_step_label(0.0, 5_000.0), "0");
    }

    #[test]
    fn a_narrow_log_band_gets_round_steps() {
        let band = Band {
            low: 1_000.0,
            high: 1_100.0,
        };
        let ticks = frequency_ticks(FrequencyScale::Log, band, 300.0);
        // 100 Hz over 300 points, a tick every 30 points or more: 10 Hz.
        let labels: Vec<_> = ticks.iter().filter_map(|t| t.label.clone()).collect();
        assert_eq!(labels.first().map(String::as_str), Some("1k"));
        assert_eq!(labels.get(1).map(String::as_str), Some("1.01k"));
        assert_eq!(labels.len(), 11);
    }

    #[test]
    fn hz_labels_are_short() {
        assert_eq!(hz_label(20.0), "20");
        assert_eq!(hz_label(500.0), "500");
        assert_eq!(hz_label(1000.0), "1k");
        assert_eq!(hz_label(2500.0), "2.5k");
        assert_eq!(hz_label(22050.0), "22.05k");
    }

    #[test]
    fn log_ticks_label_1_2_5_per_decade_within_the_range() {
        let full = |scale| Band::full(scale, 24_000.0);
        let ticks = frequency_ticks(FrequencyScale::Log, full(FrequencyScale::Log), 100.0);
        let labelled: Vec<f64> = ticks
            .iter()
            .filter(|t| t.label.is_some())
            .map(|t| t.hz)
            .collect();
        assert_eq!(
            labelled,
            [20.0, 50.0, 100.0, 200.0, 500.0, 1e3, 2e3, 5e3, 1e4, 2e4]
        );
        // 100 points for three decades: no minor ticks; 400 points: minor ticks too.
        assert!(ticks.iter().all(|t| t.label.is_some()));
        let tall = frequency_ticks(FrequencyScale::Log, full(FrequencyScale::Log), 400.0);
        assert!(tall.iter().any(|t| t.hz == 3000.0 && t.label.is_none()));
    }

    #[test]
    fn linear_ticks_take_a_round_step() {
        let full = Band::full(FrequencyScale::Linear, 24_000.0);
        let ticks = frequency_ticks(FrequencyScale::Linear, full, 300.0);
        // 24 kHz over 300 points, a tick every 30 points or more: 2.4 kHz, rounded up to 5 kHz.
        let hz: Vec<f64> = ticks.iter().map(|t| t.hz).collect();
        assert_eq!(hz, [0.0, 5e3, 10e3, 15e3, 20e3]);
        assert_eq!(nice_step(2400.0), 5000.0);
        assert_eq!(nice_step(100.0), 100.0);
        assert_eq!(nice_step(101.0), 200.0);
    }
}
