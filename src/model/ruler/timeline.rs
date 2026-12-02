//! Unit policies for the shared horizontal rulers. Navigation remains on `TimeCamera`.
use crate::{audio::sample, model::TimeCamera, rect::Rect};
use thousands::Separable;

use super::{IxLattice, TickType, sample_ix_to_screen_x};

/// Finest elapsed-time resolution: one tenth of a millisecond.
pub const TIME_DECIMALS: usize = 4;
const TIME_UNITS_PER_SECOND: f64 = 10_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum TimelineRulerKind {
    Samples,
    Blocks,
    Time,
}

impl TimelineRulerKind {
    pub const ALL: [Self; 3] = [Self::Samples, Self::Blocks, Self::Time];

    pub fn name(self) -> &'static str {
        match self {
            Self::Samples => "Samples",
            Self::Blocks => "Blocks",
            Self::Time => "Time",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TimelineTick {
    pub screen_x: f32,
    pub tick_type: TickType,
    pub label: String,
}

#[derive(Debug, Clone, Copy)]
pub struct TimelineContext {
    pub camera: TimeCamera,
    pub screen_rect: Rect,
    pub sample_rate: Option<u32>,
    pub block_size: u64,
}

impl TimelineContext {
    /// Exact readout for hover and selection. Sample coordinates use the view's reference rate.
    pub fn sample_label(self, kind: TimelineRulerKind, sample_ix: i64) -> String {
        match kind {
            TimelineRulerKind::Samples => sample_ix.separate_with_commas(),
            TimelineRulerKind::Blocks => block_label(sample_ix, self.block_size),
            TimelineRulerKind::Time => self.sample_rate.filter(|&rate| rate > 0).map_or_else(
                || "—".into(),
                |rate| format_time(sample_ix as f64 / rate as f64, TIME_DECIMALS),
            ),
        }
    }

    pub fn ticks(self, kind: TimelineRulerKind, spacing: f32) -> Vec<TimelineTick> {
        let seconds_per_pixel = self.camera.seconds_per_pixel();
        if self.screen_rect.width() <= 0.0
            || !seconds_per_pixel.is_finite()
            || seconds_per_pixel <= 0.0
            || !self.camera.time_start.is_finite()
            || !spacing.is_finite()
            || spacing <= 0.0
        {
            return Vec::new();
        }
        if kind == TimelineRulerKind::Time {
            return self.time_ticks(spacing);
        }
        let Some(rate) = self.sample_rate.filter(|&rate| rate > 0) else {
            return Vec::new();
        };
        let time_range = self.camera.time_range(self.screen_rect.width() as f64);
        let sample_range = sample::FracIxRange {
            start: time_range.start * rate as f64,
            end: time_range.end * rate as f64,
        };
        let block_size = self.block_size.max(1);
        let block_pixels = block_size as f64 / (seconds_per_pixel * rate as f64);
        if kind == TimelineRulerKind::Blocks && block_pixels > 2.0 * spacing as f64 {
            return self.block_offset_ticks(sample_range, spacing);
        }
        let whole_blocks = kind == TimelineRulerKind::Blocks;
        let scale = if whole_blocks { block_size as f64 } else { 1.0 };
        let unit_range = sample::FracIxRange {
            start: sample_range.start / scale,
            end: sample_range.end / scale,
        };
        let mut lattice = IxLattice::default();
        if lattice
            .compute_ticks(unit_range, self.screen_rect, spacing)
            .is_err()
        {
            return Vec::new();
        }
        lattice
            .ticks
            .into_iter()
            .filter_map(|tick| {
                let sample_ix = if whole_blocks {
                    i64::try_from(i128::from(tick.sample_ix) * i128::from(block_size)).ok()?
                } else {
                    tick.sample_ix
                };
                let screen_x =
                    sample_ix_to_screen_x(sample_ix as f64, sample_range, self.screen_rect);
                self.screen_rect.contains_x(screen_x).then(|| TimelineTick {
                    screen_x,
                    tick_type: tick.tick_type,
                    label: match kind {
                        TimelineRulerKind::Samples => format_compact(sample_ix),
                        _ => block_label(sample_ix, block_size),
                    },
                })
            })
            .collect()
    }

    fn block_offset_ticks(
        self,
        sample_range: sample::FracIxRange,
        spacing: f32,
    ) -> Vec<TimelineTick> {
        let size = i128::from(self.block_size.max(1));
        let first = (sample_range.start.floor() as i64 as i128).div_euclid(size);
        let last = (sample_range.end.ceil() as i64 as i128).div_euclid(size);
        let mut result = Vec::new();
        // This path is used only when a block spans more than two label intervals, so the
        // number of visible blocks is bounded by the viewport width. Reuse the sample lattice
        // relative to each block start, then project through the waveform's global mapping.
        for block in first..=last {
            let base = block * size;
            let local_range = sample::FracIxRange {
                start: sample_range.start - base as f64,
                end: sample_range.end - base as f64,
            };
            // Very large blocks can have offsets exceeding i64 (e.g. before the origin).
            // Anchor those ticks at the block's end instead, keeping the local lattice signed.
            let anchor = if local_range.start > i64::MAX as f64 {
                base + size
            } else {
                base
            };
            let range = sample::FracIxRange {
                start: sample_range.start - anchor as f64,
                end: sample_range.end - anchor as f64,
            };
            let mut lattice = IxLattice::default();
            if lattice
                .compute_ticks(range, self.screen_rect, spacing)
                .is_err()
            {
                continue;
            }
            for tick in lattice.ticks {
                let sample = anchor + i128::from(tick.sample_ix);
                if sample < base || sample >= base + size {
                    continue;
                }
                let Ok(sample_ix) = i64::try_from(sample) else {
                    continue;
                };
                let screen_x =
                    sample_ix_to_screen_x(sample_ix as f64, sample_range, self.screen_rect);
                if self.screen_rect.contains_x(screen_x) {
                    result.push(TimelineTick {
                        screen_x,
                        tick_type: if sample == base {
                            TickType::Big
                        } else if tick.tick_type == TickType::Small {
                            TickType::Small
                        } else {
                            TickType::Mid
                        },
                        label: block_label(sample_ix, self.block_size),
                    });
                }
            }
        }
        result
    }

    fn time_ticks(self, spacing: f32) -> Vec<TimelineTick> {
        // Integer tenths of milliseconds and integer step indices avoid accumulated floating-point drift.
        let major_units = time_step_units(
            self.camera.seconds_per_pixel() * spacing as f64 * TIME_UNITS_PER_SECOND,
        );
        let minor_units = (major_units / 10).max(1);
        let mid_units = (major_units / 2).max(1);
        let decimals = if mid_units % 10_000 == 0 {
            0
        } else if mid_units % 1000 == 0 {
            1
        } else if mid_units % 100 == 0 {
            2
        } else if mid_units % 10 == 0 {
            3
        } else {
            TIME_DECIMALS
        };
        let range = self.camera.time_range(self.screen_rect.width() as f64);
        let start = (range.start * TIME_UNITS_PER_SECOND / minor_units as f64).ceil() as i64;
        let end = (range.end * TIME_UNITS_PER_SECOND / minor_units as f64).floor() as i64;
        // At most ten minor ticks per requested label interval, plus boundary rounding.
        let limit = (self.screen_rect.width() / spacing).ceil() as usize * 10 + 12;
        (start..=end)
            .take(limit)
            .filter_map(|index| {
                let units = i128::from(index) * i128::from(minor_units);
                let screen_x = self
                    .camera
                    .time_to_screen_x(units as f64 / TIME_UNITS_PER_SECOND, self.screen_rect);
                self.screen_rect.contains_x(screen_x).then(|| TimelineTick {
                    screen_x,
                    tick_type: if units % i128::from(major_units) == 0 {
                        TickType::Big
                    } else if major_units % 2 == 0 && units % i128::from(mid_units) == 0 {
                        TickType::Mid
                    } else {
                        TickType::Small
                    },
                    label: format_time(units as f64 / TIME_UNITS_PER_SECOND, decimals),
                })
            })
            .collect()
    }
}

fn time_step_units(min_units: f64) -> i64 {
    const STEPS: [i64; 30] = [
        1,
        2,
        5,
        10,
        20,
        50,
        100,
        200,
        500,
        1_000,
        2_000,
        5_000,
        10_000,
        20_000,
        50_000,
        100_000,
        150_000,
        300_000,
        600_000,
        1_200_000,
        3_000_000,
        6_000_000,
        9_000_000,
        18_000_000,
        36_000_000,
        72_000_000,
        180_000_000,
        360_000_000,
        720_000_000,
        1_800_000_000,
    ];
    if let Some(step) = STEPS.into_iter().find(|&step| step as f64 >= min_units) {
        return step;
    }
    let hours = min_units / 36_000_000.0;
    let base = 10.0_f64.powf(hours.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|factor| factor * base)
        .find(|&candidate| candidate >= hours)
        .unwrap_or(base * 10.0);
    (step * 36_000_000.0) as i64
}

pub fn block_coordinates(sample_ix: i64, block_size: u64) -> (i128, i128) {
    let sample_ix = i128::from(sample_ix);
    let block_size = i128::from(block_size.max(1));
    (
        sample_ix.div_euclid(block_size),
        sample_ix.rem_euclid(block_size),
    )
}

fn block_label(sample_ix: i64, block_size: u64) -> String {
    let (block, offset) = block_coordinates(sample_ix, block_size);
    format!(
        "{} + {}",
        block.separate_with_commas(),
        offset.separate_with_commas()
    )
}

pub fn format_time(seconds: f64, decimals: usize) -> String {
    if !seconds.is_finite() {
        return "—".into();
    }
    let decimals = decimals.min(TIME_DECIMALS);
    let scale = 10_i128.pow(decimals as u32);
    let units = (seconds.abs() * scale as f64).round() as i128;
    let sign = if seconds < 0.0 && units != 0 { "-" } else { "" };
    let whole = units / scale;
    let fraction = if decimals == 0 {
        String::new()
    } else {
        format!(".{:0decimals$}", units % scale)
    };
    if whole >= 3600 {
        format!(
            "{sign}{}:{:02}:{:02}{fraction}",
            whole / 3600,
            whole / 60 % 60,
            whole % 60
        )
    } else if whole >= 60 {
        format!("{sign}{}:{:02}{fraction}", whole / 60, whole % 60)
    } else {
        format!("{sign}{whole}{fraction} s")
    }
}

fn format_compact(n: i64) -> String {
    format_compact_exact(n, 2)
}

fn format_compact_exact(n: i64, max_decimals: usize) -> String {
    const BASE: i64 = 1000;
    const SUFFIXES: [&str; 7] = ["", "k", "M", "G", "T", "P", "E"];

    let abs_n = n.unsigned_abs();

    for exp in (1..SUFFIXES.len()).rev() {
        let scale = BASE.pow(exp as u32);
        if abs_n < scale as u64 {
            continue;
        }

        let q = n / scale;
        let r = n % scale;

        if r == 0 {
            return format!("{}{}", q.separate_with_commas(), SUFFIXES[exp]);
        }

        let mut rem = r.abs();
        let mut frac_digits = Vec::new();

        for _ in 0..max_decimals {
            rem *= 10;
            let digit = rem / scale;
            rem %= scale;

            let digit_char = (b'0' + digit as u8) as char;
            frac_digits.push(digit_char);

            if rem == 0 {
                let frac: String = frac_digits.iter().collect();
                return format!("{}.{}{}", q.separate_with_commas(), frac, SUFFIXES[exp]);
            }
        }
    }

    n.separate_with_commas()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(start: f64, seconds_per_pixel: f64) -> TimelineContext {
        let mut camera = TimeCamera::default();
        camera.time_start = start;
        camera.set_seconds_per_pixel(seconds_per_pixel);
        TimelineContext {
            camera,
            screen_rect: Rect::new(20.0, 0.0, 1020.0, 36.0),
            sample_rate: Some(48_000),
            block_size: 1024,
        }
    }

    #[test]
    fn exact_labels_use_separate_units_and_euclidean_blocks() {
        let ctx = context(0.0, 0.001);
        assert_eq!(ctx.sample_label(TimelineRulerKind::Samples, 2049), "2,049");
        assert_eq!(ctx.sample_label(TimelineRulerKind::Blocks, 2049), "2 + 1");
        assert_eq!(
            ctx.sample_label(TimelineRulerKind::Blocks, -1),
            "-1 + 1,023"
        );
        assert_eq!(
            ctx.sample_label(TimelineRulerKind::Time, 48_000),
            "1.0000 s"
        );
        assert_eq!(block_coordinates(0, 1024), (0, 0));
        assert_eq!(block_coordinates(2048, 1024), (2, 0));
        assert_eq!(block_coordinates(-1, 1), (-1, 0));
        assert_eq!(
            block_coordinates(-1, u64::MAX),
            (-1, i128::from(u64::MAX) - 1)
        );
    }

    #[test]
    fn elapsed_time_rounds_before_splitting_fields() {
        for (time, expected) in [
            (12.345, "12.345 s"),
            (72.345, "1:12.345"),
            (3732.345, "1:02:12.345"),
            (59.9996, "1:00.000"),
            (3599.9996, "1:00:00.000"),
            (-59.9996, "-1:00.000"),
            (-0.0004, "0.000 s"),
            (360_000.0, "100:00:00.000"),
        ] {
            assert_eq!(format_time(time, 3), expected);
        }
        assert_eq!(format_time(59.9, 0), "1:00");
        assert_eq!(format_time(f64::NAN, 3), "—");
        for (time, expected) in [
            (0.0001, "0.0001 s"),
            (0.0041666667, "0.0042 s"),
            (59.99996, "1:00.0000"),
            (3599.99996, "1:00:00.0000"),
            (-0.0001, "-0.0001 s"),
            (-0.00004, "0.0000 s"),
        ] {
            assert_eq!(format_time(time, TIME_DECIMALS), expected);
        }
        let ticks = context(0.0, 0.000001).ticks(TimelineRulerKind::Time, 50.0);
        assert!(ticks.iter().any(|tick| tick.label == "0.0001 s"));
    }

    #[test]
    fn sample_ticks_preserve_lattice_positions_and_compact_labels() {
        let ctx = context(-0.1, 0.001);
        let range = sample::FracIxRange {
            start: -4800.0,
            end: 43200.0,
        };
        let mut lattice = IxLattice::default();
        lattice.compute_ticks(range, ctx.screen_rect, 50.0).unwrap();
        let ticks = ctx.ticks(TimelineRulerKind::Samples, 50.0);
        assert_eq!(ticks.len(), lattice.ticks.len());
        for (tick, original) in ticks.iter().zip(lattice.ticks) {
            assert_eq!(tick.screen_x, original.screen_x);
            assert_eq!(tick.tick_type, original.tick_type);
        }
        assert!(ticks.iter().any(|tick| tick.label == "10k"));
        assert_eq!(format_compact(-12_500), "-12.5k");
        assert_eq!(format_compact(12_345), "12,345");
        assert_eq!(format_compact(i64::MIN), "-9,223,372,036,854,775,808");
    }

    #[test]
    fn block_ticks_are_boundaries_when_coarse_and_offsets_when_fine() {
        for block_size in [1, 1000, 1024] {
            let mut ctx = context(-1.0, 0.01);
            ctx.block_size = block_size;
            let ticks = ctx.ticks(TimelineRulerKind::Blocks, 50.0);
            assert!(!ticks.is_empty());
            assert!(ticks.iter().all(|tick| tick.label.ends_with(" + 0")));
            let ctx = TimelineContext {
                camera: context(0.0, 0.00001).camera,
                ..ctx
            };
            let ticks = ctx.ticks(TimelineRulerKind::Blocks, 50.0);
            if block_size > 1 {
                assert!(ticks.iter().any(|tick| !tick.label.ends_with(" + 0")));
            }
        }
    }

    #[test]
    fn block_subdivisions_restart_at_each_boundary() {
        let ctx = context(-1024.0 / 48_000.0, 4.0 / 48_000.0);
        let ticks = ctx.ticks(TimelineRulerKind::Blocks, 50.0);
        for (sample_ix, label) in [
            (-1024, "-1 + 0"),
            (0, "0 + 0"),
            (1024, "1 + 0"),
            (2048, "2 + 0"),
        ] {
            let tick = ticks.iter().find(|tick| tick.label == label).unwrap();
            assert_eq!(tick.tick_type, TickType::Big);
            assert!((tick.screen_x - (20.0 + (sample_ix + 1024) as f32 / 4.0)).abs() < 1.0);
        }
        assert!(ticks.iter().any(|tick| tick.label == "0 + 500"));
        assert!(ticks.iter().any(|tick| tick.label == "1 + 500"));
        // At roughly 80 pixels per block, label boundaries without offset subdivisions.
        let ctx = context(0.0, 13.0 / 48_000.0);
        let ticks = ctx.ticks(TimelineRulerKind::Blocks, 50.0);
        assert!(ticks.iter().all(|tick| tick.label.ends_with(" + 0")));
    }

    #[test]
    fn time_ticks_are_rate_independent_stable_and_never_below_tenth_millisecond() {
        for scale in [0.0000001, 0.00001, 0.001, 0.2, 2.0, 100.0, 10_000.0] {
            let ctx = context(-scale * 100.0, scale);
            let ticks = ctx.ticks(TimelineRulerKind::Time, 50.0);
            assert!(ticks.len() <= 220);
            for pair in ticks.windows(2) {
                let first = ctx
                    .camera
                    .screen_x_to_time(pair[0].screen_x, ctx.screen_rect);
                let second = ctx
                    .camera
                    .screen_x_to_time(pair[1].screen_x, ctx.screen_rect);
                assert!(second - first >= 0.0000999);
                assert_ne!(pair[0].label, pair[1].label);
            }
            let other_rate = TimelineContext {
                sample_rate: Some(44_100),
                ..ctx
            };
            let other_ticks = other_rate.ticks(TimelineRulerKind::Time, 50.0);
            assert_eq!(
                ticks
                    .iter()
                    .map(|t| (&t.label, t.screen_x))
                    .collect::<Vec<_>>(),
                other_ticks
                    .iter()
                    .map(|t| (&t.label, t.screen_x))
                    .collect::<Vec<_>>()
            );
        }
        assert_eq!(time_step_units(110_000.0), 150_000);
        assert_eq!(time_step_units(310_000.0), 600_000);
        assert_eq!(time_step_units(30_000_000.0), 36_000_000);
        let ctx = context(0.123, 0.0001);
        let panned = TimelineContext {
            camera: context(0.124, 0.0001).camera,
            ..ctx
        };
        let ticks = ctx.ticks(TimelineRulerKind::Time, 50.0);
        let panned_ticks = panned.ticks(TimelineRulerKind::Time, 50.0);
        let original = ticks.iter().find(|tick| tick.label == "0.1500 s").unwrap();
        let moved = panned_ticks
            .iter()
            .find(|tick| tick.label == "0.1500 s")
            .unwrap();
        assert!((original.screen_x - moved.screen_x - 10.0).abs() < 0.001);
    }

    #[test]
    fn uninitialized_geometry_and_missing_rate_are_handled() {
        for kind in TimelineRulerKind::ALL {
            assert!(context(0.0, 0.0).ticks(kind, 50.0).is_empty());
            assert!(context(0.0, f64::NAN).ticks(kind, 50.0).is_empty());
            let ctx = TimelineContext {
                screen_rect: Rect::default(),
                ..context(0.0, 0.01)
            };
            assert!(ctx.ticks(kind, 50.0).is_empty());
        }
        let ctx = TimelineContext {
            sample_rate: None,
            ..context(0.0, 0.01)
        };
        assert!(ctx.ticks(TimelineRulerKind::Samples, 50.0).is_empty());
        assert!(ctx.ticks(TimelineRulerKind::Blocks, 50.0).is_empty());
        assert!(!ctx.ticks(TimelineRulerKind::Time, 50.0).is_empty());
    }
}
