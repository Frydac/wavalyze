//! The spectrogram lane of a track: the last computed image (uploaded as a texture) and what it
//! shows, plus the request the worker is busy with. At most one request per lane is in flight;
//! the view asks again each frame, so the newest wins once the worker is free.

use crate::audio::{
    manager::BufferId,
    spectrogram::{Band, FrequencyScale, Request, Settings, colors},
};

/// What a lane shows: a request on a buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    pub buffer_id: BufferId,
    pub request: Request,
}

/// A finished image: the texture and the levels behind it.
#[derive(Clone, PartialEq)]
pub struct Shown {
    pub key: Key,
    pub texture: egui::TextureHandle,
    pub columns: usize,
    pub rows: usize,
    /// Level (dBFS) per texel, row-major from the top-left.
    pub db: Vec<f32>,
}

impl Shown {
    /// The level at local sample index `ix` and `y`, the fraction of the lane's height from the
    /// top; `None` outside the image.
    pub fn db_at(&self, ix: f64, y: f64) -> Option<f32> {
        let request = &self.key.request;
        let span = request.ix_end - request.ix_start;
        let x = (ix - request.ix_start) / span;
        let inside = span > 0.0 && (0.0..1.0).contains(&x) && (0.0..1.0).contains(&y);
        if !inside {
            return None;
        }
        let column = ((x * self.columns as f64) as usize).min(self.columns - 1);
        let row = ((y * self.rows as f64) as usize).min(self.rows - 1);
        self.db.get(row * self.columns + column).copied()
    }
}

impl std::fmt::Debug for Shown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shown")
            .field("key", &self.key)
            .field("columns", &self.columns)
            .field("rows", &self.rows)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Spectrogram {
    shown: Option<Shown>,
    in_flight: Option<Key>,
    /// The frequency zoom; `None`: all frequencies.
    zoom: Option<Band>,
}

impl Spectrogram {
    /// The frequencies the lane shows, on `scale` for a buffer with this Nyquist frequency.
    pub fn band(&self, scale: FrequencyScale, nyquist: f64) -> Band {
        let full = Band::full(scale, nyquist);
        self.zoom.map_or(full, |band| band.fit(scale, full))
    }

    /// Show all frequencies.
    pub(crate) fn reset_band(&mut self) {
        self.zoom = None;
    }

    /// Show `band`; `None` or the full band: all frequencies.
    pub(crate) fn set_band(&mut self, band: Option<Band>, full: Band) {
        let tolerance = full.high * 1e-9;
        let is_full = |band: &Band| {
            (band.low - full.low).abs() <= tolerance && (band.high - full.high).abs() <= tolerance
        };
        self.zoom = band.filter(|band| !is_full(band));
    }

    pub fn shown(&self) -> Option<&Shown> {
        self.shown.as_ref()
    }

    pub fn is_computing(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Whether to send `key` to the worker now: it isn't shown yet and the worker is free for
    /// this lane.
    pub(crate) fn should_send(&self, key: &Key) -> bool {
        self.in_flight.is_none() && self.shown.as_ref().is_none_or(|shown| shown.key != *key)
    }

    pub(crate) fn mark_sent(&mut self, key: Key) {
        self.in_flight = Some(key);
    }

    /// Recolor the shown image for `settings` when they differ from its own only in the dB
    /// floor and ceiling: the levels are kept, so no new FFT is needed. Returns whether it did.
    pub(crate) fn recolor(&mut self, settings: &Settings) -> bool {
        let Some(shown) = &mut self.shown else {
            return false;
        };
        let own = &mut shown.key.request.settings;
        if own == settings || !own.same_levels(settings) {
            return false;
        }
        *own = *settings;
        shown.texture.set(
            egui::ColorImage::new([shown.columns, shown.rows], colors(&shown.db, settings)),
            egui::TextureOptions::LINEAR,
        );
        true
    }

    /// The worker finished `key`; keep `shown` unless it was for another buffer by now.
    pub(crate) fn receive(&mut self, shown: Shown, buffer_id: BufferId) {
        self.in_flight = None;
        if shown.key.buffer_id == buffer_id {
            self.shown = Some(shown);
        }
    }

    /// Drop the image (the track shows another buffer now).
    pub(super) fn clear(&mut self) {
        self.shown = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{Key, Shown};
    use crate::audio::{
        manager::BufferId,
        spectrogram::{Band, FrequencyScale, Request, Settings},
    };

    #[test]
    fn db_at_finds_the_texel_under_a_sample_index_and_height() {
        let (columns, rows) = (4, 2);
        let request = Request {
            ix_start: 100.0,
            ix_end: 500.0,
            width: columns,
            height: rows,
            sample_rate: 48_000,
            settings: Settings::default(),
            band: Band::full(FrequencyScale::Log, 24_000.0),
        };
        let texture = egui::Context::default().load_texture(
            "test",
            egui::ColorImage::new([columns, rows], vec![egui::Color32::BLACK; columns * rows]),
            egui::TextureOptions::LINEAR,
        );
        let shown = Shown {
            key: Key {
                buffer_id: BufferId::default(),
                request,
            },
            texture,
            columns,
            rows,
            db: (0..8).map(|i| i as f32).collect(),
        };
        assert_eq!(shown.db_at(100.0, 0.0), Some(0.0));
        assert_eq!(shown.db_at(350.0, 0.25), Some(2.0));
        assert_eq!(shown.db_at(499.0, 0.99), Some(7.0));
        assert_eq!(shown.db_at(99.0, 0.5), None);
        assert_eq!(shown.db_at(500.0, 0.5), None);
        assert_eq!(shown.db_at(200.0, 1.0), None);
    }
}
