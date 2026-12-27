use crate::{
    audio::{
        self,
        manager::{AudioManager, BufferId},
        sample,
        sample_rect2::SampleRect,
    },
    model::ruler::ValueDisplayScale,
    rect::Rect,
};
use anyhow::Result;

/// The waveform lane of a track: a time-domain view on the track's buffer. The buffer and the
/// sample offset belong to the track (see [`super::Track`]), which passes them in.
#[derive(Debug, PartialEq, Clone)]
pub struct Waveform {
    screen_rect: Option<Rect>,

    /// Rectangular view over the buffer's samples, on the absolute timeline (without the
    /// track's sample offset).
    sample_rect: Option<SampleRect>,

    /// The data to display
    pub sample_view: Option<sample::View>,

    /// Display scale that was used to compute `sample_view`.
    sample_view_scale: ValueDisplayScale,

    /// Set by any input setter when its value actually changes. Cleared by
    /// [`Self::update`] after recomputing the sample view.
    dirty: bool,
}

impl Default for Waveform {
    fn default() -> Self {
        Self::new()
    }
}

impl Waveform {
    pub fn new() -> Self {
        Self {
            screen_rect: None,
            sample_rect: None,
            sample_view: None,
            sample_view_scale: ValueDisplayScale::default(),
            dirty: false,
        }
    }

    /// The sample rect on the absolute timeline, without the track's offset. For the
    /// track-local rect use [`super::Track::local_sample_rect`].
    pub fn sample_rect(&self) -> Option<SampleRect> {
        self.sample_rect
    }

    pub fn screen_rect(&self) -> Option<Rect> {
        self.screen_rect
    }

    pub fn set_screen_rect(&mut self, screen_rect: Rect) {
        if self.screen_rect != Some(screen_rect) {
            self.screen_rect = Some(screen_rect);
            self.dirty = true;
        }
    }

    pub fn set_sample_rect(&mut self, sample_rect: SampleRect) {
        if self.sample_rect != Some(sample_rect) {
            self.sample_rect = Some(sample_rect);
            self.dirty = true;
        }
    }

    /// Create or update the sample rect to the given index range. A new rect takes its value
    /// range from the buffer.
    pub(super) fn set_ix_range(
        &mut self,
        ix_range: sample::FracIxRange,
        buffer_id: BufferId,
        audio: &AudioManager,
    ) -> Result<()> {
        let mut new_sample_rect = match self.sample_rect {
            Some(rect) => rect,
            None => {
                let buffer = audio.get_buffer(buffer_id)?;
                audio::SampleRect::from_buffere(buffer)
            }
        };
        new_sample_rect.set_ix_rng(ix_range);
        self.set_sample_rect(new_sample_rect);
        Ok(())
    }

    pub fn set_display_scale(&mut self, scale: ValueDisplayScale) {
        if self.sample_view_scale != scale {
            self.sample_view_scale = scale;
            self.dirty = true;
        }
    }

    /// Flag the sample view as needing a recompute on the next [`Self::update`], e.g. after the
    /// track's buffer or offset changed.
    pub(super) fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Drop the sample view (it shows another buffer now) and recompute it on the next update.
    pub(super) fn clear_view(&mut self) {
        self.sample_view = None;
        self.dirty = true;
    }

    /// Recompute [`Self::sample_view`] if any input has changed since the last
    /// call. Cheap no-op when nothing changed.
    pub(super) fn update(
        &mut self,
        audio: &mut AudioManager,
        buffer_id: BufferId,
        sample_ix_offset: f64,
    ) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let screen_rect = self
            .screen_rect
            .ok_or_else(|| anyhow::anyhow!("screen_rect is missing"))?;
        let mut sample_rect = self
            .sample_rect
            .ok_or_else(|| anyhow::anyhow!("sample_rect is missing"))?;
        sample_rect.shift_ix_rng(sample_ix_offset);
        self.sample_view = Some(audio.get_sample_view(
            buffer_id,
            sample_rect,
            screen_rect,
            self.sample_view_scale,
        )?);
        self.dirty = false;
        Ok(())
    }

    pub fn get_sample_view(&self) -> Result<&sample::View> {
        self.sample_view
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("sample_view is missing"))
    }
}
