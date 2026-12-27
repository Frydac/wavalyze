//! Zoom and pan of the Spectrum plot: the frequencies along x and the levels along y.

use super::scroll_bar::Span;
use crate::audio::{
    spectrogram::{Band, FrequencyScale, MIN_BAND, Settings},
    stft::MIN_DB,
};

/// Levels the plot can be zoomed out or panned to; float files go above full scale.
const DB_LIMITS: DbRange = DbRange {
    floor: MIN_DB,
    ceiling: 24.0,
};
/// Fewest dB over the plot's height.
const MIN_DB_SPAN: f32 = 1.0;

/// The levels over the plot's height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct DbRange {
    pub floor: f32,
    pub ceiling: f32,
}

impl DbRange {
    pub fn span(self) -> f32 {
        self.ceiling - self.floor
    }

    /// Position of `db` as a fraction of the height from the top; outside 0 to 1 when the range
    /// doesn't hold it.
    pub fn y_of(self, db: f32) -> f32 {
        (self.ceiling - db) / self.span()
    }

    /// What is between `top` and `bottom` (fractions of the height from the top), kept inside
    /// [`DB_LIMITS`] by shifting it.
    fn part(self, top: f32, bottom: f32) -> Self {
        let span = ((bottom - top) * self.span()).clamp(MIN_DB_SPAN, DB_LIMITS.span());
        let center = self.ceiling - (top + bottom) / 2.0 * self.span();
        let floor = (center - span / 2.0)
            .min(DB_LIMITS.ceiling - span)
            .max(DB_LIMITS.floor);
        Self {
            floor,
            ceiling: floor + span,
        }
    }
}

/// The plot's axes as shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Axes {
    pub scale: FrequencyScale,
    /// All frequencies there are, the limit for zooming out.
    full: Band,
    pub band: Band,
    /// The dB range of the settings, shown when not zoomed.
    full_db: DbRange,
    pub db: DbRange,
}

impl Axes {
    /// Position of `hz` as a fraction of the width from the left.
    pub fn x_of(&self, hz: f64) -> f32 {
        (1.0 - self.scale.y_of(hz, self.band)) as f32
    }

    /// Frequency at `x`, a fraction of the width from the left.
    pub fn hz_at(&self, x: f64) -> f64 {
        self.scale.hz_at(1.0 - x, self.band)
    }

    /// For the scroll bar: all frequencies, the shown ones (as fractions of all, from the left)
    /// and the least to show.
    pub fn x_spans(&self) -> (Span, Span, f64) {
        let x_of = |hz: f64| 1.0 - self.scale.y_of(hz, self.full);
        let all = Span {
            start: 0.0,
            end: 1.0,
        };
        let shown = Span {
            start: x_of(self.band.low),
            end: x_of(self.band.high),
        };
        (all, shown, MIN_BAND)
    }

    /// For the scroll bar: all levels, the shown ones (in dB down, so negated) and the least to
    /// show. All: the settings' range, and what is shown outside it.
    pub fn y_spans(&self) -> (Span, Span, f64) {
        let span = |ceiling: f32, floor: f32| Span {
            start: f64::from(-ceiling),
            end: f64::from(-floor),
        };
        let all = span(
            self.full_db.ceiling.max(self.db.ceiling),
            self.full_db.floor.min(self.db.floor),
        );
        (
            all,
            span(self.db.ceiling, self.db.floor),
            f64::from(MIN_DB_SPAN),
        )
    }
}

/// The user's zoom; `None` for an axis: all frequencies, or the dB range of the settings.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Zoom {
    band: Option<Band>,
    db: Option<DbRange>,
}

impl Zoom {
    pub fn is_zoomed(&self) -> bool {
        *self != Self::default()
    }

    pub fn axes(&self, settings: &Settings, nyquist: f64) -> Axes {
        let scale = settings.frequency_scale;
        let full = Band::full(scale, nyquist);
        let db = DbRange {
            floor: settings.db_floor,
            ceiling: settings.db_ceiling.max(settings.db_floor + MIN_DB_SPAN),
        };
        Axes {
            scale,
            full,
            band: self.band.map_or(full, |band| band.fit(scale, full)),
            full_db: db,
            db: self.db.unwrap_or(db),
        }
    }

    pub fn reset_x(&mut self) {
        self.band = None;
    }

    pub fn reset_y(&mut self) {
        self.db = None;
    }

    /// Show the frequencies between `left` and `right`, fractions of the width of `axes`.
    pub fn x_part(&mut self, axes: &Axes, left: f64, right: f64) {
        self.set_band(axes, axes.band, left, right);
    }

    /// Show `span` of all frequencies, see [`Axes::x_spans`].
    pub fn x_span(&mut self, axes: &Axes, span: Span) {
        self.set_band(axes, axes.full, span.start, span.end);
    }

    /// Show the part of `of` between `left` and `right`; no zoom when that is everything.
    fn set_band(&mut self, axes: &Axes, of: Band, left: f64, right: f64) {
        let full = axes.full;
        let band = of.part(axes.scale, full, 1.0 - right, 1.0 - left);
        let tolerance = full.high * 1e-9;
        let is_full =
            (band.low - full.low).abs() <= tolerance && (band.high - full.high).abs() <= tolerance;
        self.band = (!is_full).then_some(band);
    }

    /// Show the levels between `top` and `bottom`, fractions of the height of `axes`.
    pub fn y_part(&mut self, axes: &Axes, top: f32, bottom: f32) {
        self.set_db(axes, axes.db.part(top, bottom));
    }

    /// Show `span` of the levels, see [`Axes::y_spans`].
    pub fn y_span(&mut self, axes: &Axes, span: Span) {
        let db = DbRange {
            floor: -span.end as f32,
            ceiling: -span.start as f32,
        };
        self.set_db(axes, db);
    }

    /// No zoom when it is the settings' range.
    fn set_db(&mut self, axes: &Axes, db: DbRange) {
        let is_full = (db.floor - axes.full_db.floor).abs() < 1e-3
            && (db.ceiling - axes.full_db.ceiling).abs() < 1e-3;
        self.db = (!is_full).then_some(db);
    }
}

/// The part of an axis to show after a zoom by `nr_pixels` (positive: out) about `center`, a
/// fraction of its `length`, which stays where it is. `None` when it would turn over.
pub(super) fn zoomed_part(nr_pixels: f32, center: f32, length: f32) -> Option<(f32, f32)> {
    let factor = 1.0 + nr_pixels / length;
    (length > 0.0 && factor > 0.0)
        .then_some((center - center * factor, center + (1.0 - center) * factor))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linear() -> Settings {
        Settings {
            frequency_scale: FrequencyScale::Linear,
            ..Settings::default()
        }
    }

    #[test]
    fn x_zooms_from_the_left_and_out_to_no_zoom() {
        let mut zoom = Zoom::default();
        let axes = zoom.axes(&linear(), 20_000.0);
        zoom.x_part(&axes, 0.1, 0.3);
        let zoomed = zoom.axes(&linear(), 20_000.0);
        assert!((zoomed.band.low - 2_000.0).abs() < 1e-6);
        assert!((zoomed.band.high - 6_000.0).abs() < 1e-6);
        assert!((zoomed.hz_at(0.5) - 4_000.0).abs() < 1e-6);
        assert!((zoomed.x_of(3_000.0) - 0.25).abs() < 1e-6);
        // Levels are left alone.
        assert_eq!(zoomed.db, axes.db);

        zoom.x_part(&zoomed, -10.0, 11.0);
        assert!(!zoom.is_zoomed());
    }

    #[test]
    fn y_zooms_and_stays_within_the_limits() {
        let mut zoom = Zoom::default();
        let axes = zoom.axes(&linear(), 20_000.0);
        // -120 to 0 dB: the second quarter from the top.
        zoom.y_part(&axes, 0.25, 0.5);
        let zoomed = zoom.axes(&linear(), 20_000.0);
        assert_eq!((zoomed.db.floor, zoomed.db.ceiling), (-60.0, -30.0));
        assert_eq!(zoomed.db.y_of(-45.0), 0.5);
        // Panned far past the top: as high as it goes, the same height.
        zoom.y_part(&zoomed, -100.0, -99.0);
        let top = zoom.axes(&linear(), 20_000.0).db;
        assert_eq!((top.floor, top.ceiling), (-6.0, 24.0));
        // No narrower than the least span, no wider than the limits.
        zoom.y_part(&axes, 0.5, 0.5);
        assert_eq!(zoom.axes(&linear(), 20_000.0).db.span(), MIN_DB_SPAN);
        zoom.y_part(&axes, -50.0, 50.0);
        assert_eq!(zoom.axes(&linear(), 20_000.0).db, DB_LIMITS);
    }

    #[test]
    fn scroll_bar_spans_go_there_and_back() {
        let settings = Settings::default();
        let mut zoom = Zoom::default();
        let axes = zoom.axes(&settings, 20_000.0);
        let (all, shown, _) = axes.x_spans();
        assert!((shown.start - all.start).abs() < 1e-9 && (shown.end - all.end).abs() < 1e-9);
        let (all, shown, _) = axes.y_spans();
        assert_eq!(all, shown);

        let part = Span {
            start: 0.25,
            end: 0.5,
        };
        zoom.x_span(&axes, part);
        // Part of it below the settings' floor: the bar reaches down to it.
        let levels = Span {
            start: 60.0,
            end: 150.0,
        };
        zoom.y_span(&axes, levels);
        let axes = zoom.axes(&settings, 20_000.0);
        let (_, shown, _) = axes.x_spans();
        assert!((shown.start - 0.25).abs() < 1e-9 && (shown.end - 0.5).abs() < 1e-9);
        let (all, shown, _) = axes.y_spans();
        assert_eq!(shown, levels);
        assert_eq!((all.start, all.end), (0.0, 150.0));

        // Dragged back to everything: not zoomed.
        zoom.x_span(
            &axes,
            Span {
                start: 0.0,
                end: 1.0,
            },
        );
        zoom.y_span(
            &axes,
            Span {
                start: 0.0,
                end: 120.0,
            },
        );
        assert!(!zoom.is_zoomed());
    }

    #[test]
    fn zooming_keeps_the_center_in_place() {
        // Half the length left, about a quarter in.
        assert_eq!(zoomed_part(-50.0, 0.25, 100.0), Some((0.125, 0.625)));
        assert_eq!(zoomed_part(-100.0, 0.25, 100.0), None);
    }
}
