//! The spectrogram lane of a track: the last computed image (uploaded as a texture) and what it
//! shows, plus the request the worker is busy with. At most one request per lane is in flight;
//! the view asks again each frame, so the newest wins once the worker is free.

use crate::audio::{
    manager::BufferId,
    spectrogram::{Request, Settings, colors},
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
}

impl Spectrogram {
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
