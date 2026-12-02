use crate::{
    audio::sample,
    model::{
        TimeCamera,
        ruler::{sample_ix_to_screen_x, screen_x_to_sample_ix},
    },
    rect,
};

/// Shared timeline viewport geometry, used by every horizontal ruler and waveform.
/// The camera and hover state live on `Tracks`; unit-specific tick generation lives in
/// `timeline`, so hiding a ruler never changes navigation state.
#[derive(Debug, Clone, Default)]
pub struct Time {
    // An empty rect means the viewport has not been laid out yet.
    screen_rect: rect::Rect,
}

impl Time {
    // NOTE: we don't adjust the zoom level or ix_start intentionally
    pub fn set_screen_rect(&mut self, screen_rect: rect::Rect) {
        self.screen_rect = screen_rect;
    }

    pub fn screen_rect(&self) -> &rect::Rect {
        &self.screen_rect
    }

    /// True once the ruler has a non-empty screen rect *and* the supplied camera has a
    /// meaningful zoom level. Callers that want to gate ruler rendering use this.
    pub fn valid_with(&self, camera: &TimeCamera) -> bool {
        self.screen_rect.width() > 0.0 && camera.seconds_per_pixel() > 0.0
    }

    /// Translate a single sample-ix to a screen-x using the explicit camera + sample rate.
    /// Picks the stable bin-based mapping when spp > 2 so adjacent indices group identically
    /// across frames; otherwise falls back to plain lerp.
    pub fn sample_ix_to_screen_x_with(&self, sample_ix: f64, ix_range: sample::FracIxRange) -> f32 {
        sample_ix_to_screen_x(sample_ix, ix_range, self.screen_rect)
    }

    pub fn screen_x_to_sample_ix_with(&self, screen_x: f32, ix_range: sample::FracIxRange) -> f64 {
        screen_x_to_sample_ix(screen_x, ix_range, self.screen_rect)
    }
}
