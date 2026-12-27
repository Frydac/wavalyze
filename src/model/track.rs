use crate::{model::config::TrackConfig, wav};
use anyhow::Result;
use slotmap::new_key_type;

#[path = "track/diff.rs"]
pub mod diff;
#[path = "track/spectrogram.rs"]
pub mod spectrogram;
#[path = "track/waveform.rs"]
pub mod waveform;

use crate::{
    audio::{
        manager::{AudioManager, BufferId},
        sample,
        sample_rect2::SampleRect,
    },
    rect::Rect,
};
use diff::Diff;
use spectrogram::Spectrogram;
use waveform::Waveform;

new_key_type! { pub struct TrackId; }
pub const HEADER_HEIGHT: f32 = 22.0;

pub fn min_total_height(track_config: &TrackConfig) -> f32 {
    track_config.min_height + HEADER_HEIGHT
}

/// Height of the lanes (below the header) of a track `track_height` high.
pub fn lanes_height(track_height: f32) -> f32 {
    let track_height = track_height.max(0.0);
    track_height - HEADER_HEIGHT.min(track_height)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackMetaData {
    File(wav::file::File, wav::ChIx),
    None,
}

#[derive(Debug, PartialEq, Clone)]
pub struct Track {
    /// The pixel rectangle in absolute screen coordinates for the track
    /// Is updated by/for the view when displayed
    pub screen_rect: Option<Rect>,

    /// The buffer with this track's samples (for a diff track: the diff buffer).
    buffer_id: BufferId,

    /// Signed sample offset mapping absolute sample indices to this buffer's local indices: a
    /// sample at absolute index `n` reads local index `n + sample_ix_offset`. Shared by all lanes.
    sample_ix_offset: f64,

    /// The waveform lane.
    pub waveform: Waveform,

    /// The spectrogram lane: its last image and the request being computed.
    pub spectrogram: Spectrogram,

    /// Present for tracks created by a diff action. The track's buffer is the diff buffer; future
    /// diff render modes can use this metadata to draw/overlay the source buffers.
    pub diff: Option<Diff>,

    /// Sample rate of the underlying buffer. Needed to convert between the shared
    /// time-axis camera (seconds) and this track's sample indices.
    pub sample_rate: u32,

    /// Whether this file-backed track follows its source file's sample offset.
    /// [`Self::sample_ix_offset`] remains the effective absolute offset used for rendering.
    pub use_file_offset: bool,

    track_md: TrackMetaData,

    // track height in gui
    pub height: f32,
    // track visibility in gui
    pub visible: bool,
    /// Mute and solo for playback; see `Model::is_track_audible` for how they combine. Not saved.
    pub mute: bool,
    pub solo: bool,
    /// Play as mono (0 dB on L and R, or C) whatever the channel role. Not saved.
    pub mono: bool,
    /// A/B side this track is on; `None`: on neither, silent while A/B is on. Not saved.
    pub ab: Option<crate::playback::AbSide>,
    /// Trim in dB for playback, e.g. to match levels for A/B. Not saved.
    pub gain_db: f32,
    /// Draw a vertical guide at the peak index from the most recently computed statistics.
    pub show_peak_marker: bool,
    /// Which lanes show under the header. Not saved.
    pub lanes: Lanes,
    /// With both lanes: the waveform's share of the height below the header, see
    /// [`Lanes::clamp_split`]. Not saved.
    pub lane_split: f32,
}

/// Which lanes a track shows under its header; with both, the waveform is on top. Both lanes
/// share the time axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Lanes {
    #[default]
    Waveform,
    Both,
    Spectrogram,
}

/// One lane of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lane {
    Waveform,
    Spectrogram,
}

impl Lanes {
    pub const DEFAULT_SPLIT: f32 = 0.5;
    /// The smallest share either lane keeps with both shown.
    pub const MIN_SPLIT: f32 = 0.1;

    /// The tag's cycle: Waveform -> Both -> Spectrogram -> Waveform.
    pub fn next(self) -> Self {
        match self {
            Self::Waveform => Self::Both,
            Self::Both => Self::Spectrogram,
            Self::Spectrogram => Self::Waveform,
        }
    }

    pub fn shows(self, lane: Lane) -> bool {
        match lane {
            Lane::Waveform => self != Self::Spectrogram,
            Lane::Spectrogram => self != Self::Waveform,
        }
    }

    pub fn clamp_split(split: f32) -> f32 {
        if split.is_nan() {
            Self::DEFAULT_SPLIT
        } else {
            split.clamp(Self::MIN_SPLIT, 1.0 - Self::MIN_SPLIT)
        }
    }
}

/// A per-track playback switch, toggled by the ◎ M S buttons and shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackFlag {
    Mono,
    Mute,
    Solo,
}

/// Which tracks a ◎ M S click changes: the clicked track, all tracks of its group, or of its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagScope {
    Track,
    Group,
    File,
}

impl TrackFlag {
    pub fn get(self, track: &Track) -> bool {
        match self {
            Self::Mono => track.mono,
            Self::Mute => track.mute,
            Self::Solo => track.solo,
        }
    }

    pub fn get_mut(self, track: &mut Track) -> &mut bool {
        match self {
            Self::Mono => &mut track.mono,
            Self::Mute => &mut track.mute,
            Self::Solo => &mut track.solo,
        }
    }
}

impl Track {
    pub fn new2(buffer_id: BufferId, sample_rate: u32, track_config: &TrackConfig) -> Result<Self> {
        Ok(Self {
            screen_rect: None,
            buffer_id,
            sample_ix_offset: 0.0,
            waveform: Waveform::new(),
            spectrogram: Spectrogram::default(),
            diff: None,
            sample_rate,
            use_file_offset: false,
            track_md: TrackMetaData::None,
            height: min_total_height(track_config),
            visible: true,
            mute: false,
            solo: false,
            mono: false,
            ab: None,
            gain_db: 0.0,
            show_peak_marker: false,
            lanes: Lanes::default(),
            lane_split: Lanes::DEFAULT_SPLIT,
        })
    }

    pub fn new_diff(diff: Diff, sample_rate: u32, track_config: &TrackConfig) -> Result<Self> {
        let mut track = Self::new2(diff.buffer_id_diff, sample_rate, track_config)?;
        // The generated diff buffer is a normal waveform buffer, but it may start before/after
        // absolute sample zero depending on the source offsets.
        track.sample_ix_offset = diff.sample_ix_offset_diff as f64;
        track.diff = Some(diff);
        Ok(track)
    }
}

impl Track {
    pub fn buffer_id(&self) -> BufferId {
        self.buffer_id
    }

    /// Show another buffer (e.g. after a reload); the lanes recompute from it.
    pub fn set_buffer_id(&mut self, buffer_id: BufferId) {
        self.buffer_id = buffer_id;
        self.waveform.clear_view();
        self.spectrogram.clear();
    }

    pub fn sample_ix_offset(&self) -> f64 {
        self.sample_ix_offset
    }

    /// Set the absolute sample offset; returns whether it changed. The lanes recompute.
    pub fn set_sample_ix_offset(&mut self, sample_ix_offset: f64) -> bool {
        if self.sample_ix_offset == sample_ix_offset {
            return false;
        }
        self.sample_ix_offset = sample_ix_offset;
        self.waveform.mark_dirty();
        true
    }

    /// The waveform's sample rect in this buffer's local indices (with
    /// [`Self::sample_ix_offset`] applied).
    pub fn local_sample_rect(&self) -> Option<SampleRect> {
        self.waveform.sample_rect().map(|mut sample_rect| {
            sample_rect.shift_ix_rng(self.sample_ix_offset);
            sample_rect
        })
    }

    /// Show the given absolute index range in the lanes.
    pub fn set_ix_range(
        &mut self,
        ix_range: sample::FracIxRange,
        audio: &AudioManager,
    ) -> Result<()> {
        self.waveform.set_ix_range(ix_range, self.buffer_id, audio)
    }

    pub fn set_screen_rect(&mut self, screen_rect: Rect) {
        if self.screen_rect != Some(screen_rect) {
            self.screen_rect = Some(screen_rect);
        }
        self.waveform.set_screen_rect(screen_rect);
    }

    /// Bring the lanes' view buffers up to date for this frame.
    /// Each lane internally decides whether anything actually needs recomputing.
    pub fn update(&mut self, audio: &mut AudioManager) -> Result<()> {
        self.waveform
            .update(audio, self.buffer_id, self.sample_ix_offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{
        self,
        buffer::{Buffer, BufferE},
        sample::view::ViewData,
    };
    use crate::model::{config::TrackConfig, ruler::ValueDisplayScale};

    fn insert_buffer(audio: &mut AudioManager, nr_samples: usize) -> BufferId {
        let mut buffer = Buffer::new(48_000, 32);
        buffer.data = (0..nr_samples)
            .map(|i| i as f32 / nr_samples as f32)
            .collect();
        let buffere = BufferE::F32(buffer);
        let buffer_id = audio.buffers.insert(std::sync::Arc::new(buffere.clone()));
        audio.thumbnails.insert(
            buffer_id,
            audio::thumbnail::ThumbnailE::from_buffer_e(&buffere, None),
        );
        buffer_id
    }

    #[test]
    fn set_screen_rect_keeps_track_and_waveform_geometry_in_sync() {
        let mut audio = AudioManager::default();
        let buffer_id = insert_buffer(&mut audio, 32);
        let mut track = Track::new2(buffer_id, 48_000, &TrackConfig::default()).unwrap();
        let waveform_rect = Rect::new(12.0, 34.0, 212.0, 134.0);

        track.set_screen_rect(waveform_rect);

        assert_eq!(track.screen_rect, Some(waveform_rect));
        assert_eq!(track.waveform.screen_rect(), Some(waveform_rect));
    }

    #[test]
    fn update_sample_view_replaces_stale_waveform_with_empty_view() {
        let mut audio = AudioManager::default();
        let buffer_id = insert_buffer(&mut audio, 32);
        let mut track = Track::new2(buffer_id, 48_000, &TrackConfig::default()).unwrap();
        track.set_screen_rect(Rect::new(0.0, 0.0, 16.0, 40.0));
        track
            .waveform
            .set_display_scale(ValueDisplayScale::default());

        track.set_ix_range((0.0..16.0).into(), &audio).unwrap();
        track.update(&mut audio).unwrap();

        let initial_view = track.waveform.get_sample_view().unwrap();
        assert!(
            matches!(initial_view.data, ViewData::Single(ref data) if !data.samples.is_empty())
        );

        track.set_ix_range((64.0..96.0).into(), &audio).unwrap();
        track.update(&mut audio).unwrap();

        let updated_view = track.waveform.get_sample_view().unwrap();
        assert_eq!(updated_view.data, ViewData::MinMax(vec![]));
    }
}
