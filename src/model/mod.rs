//! Application state and the boundary between background work and workspace mutations.
//!
//! `Files` owns file records, display order, and native monitoring/reload state; `Tracks` owns
//! track presentation and diff dependencies; the audio manager owns buffers and cached data.
//! Background computation lives under `jobs` and returns results through the action queue.
//!
//! `Model` coordinates changes spanning those owners, such as committing a reload or closing
//! the workspace. This module keeps construction and workspace lifecycle rules together.

pub mod action;
pub mod config;
pub mod config_patch;
pub mod demo;
pub mod diff_pairing;
pub mod groups;
pub mod hover_info;
pub mod jobs;
mod lanes;
pub mod pending_drop;
pub mod pending_track_diff;
mod playback;
pub mod ruler;
pub mod selection_info;
pub mod shortcuts;
pub mod spectrogram;
pub mod spectrum;
pub mod stats;
pub mod time_camera;
pub mod track;
pub mod track_selection;
pub mod tracks;
pub mod types;
mod ui_waker;
pub mod view_buffer;
mod visibility;

// Domain modules own their state; cross-collection operations remain small Model coordinators.
// See test_support for fixtures shared by collection and coordination tests.
mod diff;
pub(crate) mod file_diff;
pub mod files;
#[cfg(test)]
pub(crate) mod test_support;

pub use self::config::Config;
pub use self::jobs::JobManager;
pub use self::time_camera::TimeCamera;
pub use self::types::{BitDepth, PixelCoord, SampleRate};
pub use self::view_buffer::ViewBufferE;
pub use files::{FileVisibilityState, Files};
pub use jobs::FinishedJob;
// pub use self::hover_info::HoverInfo;
use crate::audio;
pub use action::Action;
pub use playback::{DownmixCell, DownmixMatrix, TrackRouting};

use anyhow::Result;
use std::sync::mpsc::{Receiver, Sender};

/// Live workspace and its asynchronous work queues.
/// Workers prepare data independently; actions integrate it here while preserving the identities
/// used by file rows, track selections, and diff dependencies.
#[derive(Debug)]
pub struct Model {
    pub user_config: Config,
    /// Global 'processing' block size for block-coordinate display.
    pub block_size: u64,
    /// File records, sidebar order, and native disk monitoring/update state.
    pub files: Files,
    /// Audio buffers
    pub audio: audio::manager::AudioManager,
    /// Data and operations for GUI tracks
    pub tracks: tracks::Tracks,
    /// Actions to be processed by the UI in between drawing frames
    pub actions: Vec<Action>,

    /// Sender cloned to background workers so they can push follow-up actions back into the
    /// model's action queue. Drained into `actions` each frame via `drain_action_messages`.
    pub actions_tx: Sender<Action>,
    actions_rx: Receiver<Action>,
    pub job_mgr: JobManager,

    /// Monotonic token for async job results. Close All increments this so load/diff workers that
    /// were already running can finish without repopulating a cleared model; their integration
    /// actions are ignored when tagged with an older generation.
    generation: u64,
    /// Diff request awaiting channel-pair selection; the view shows a matrix dialog while `Some`.
    pub pending_diff_pairing: Option<diff_pairing::PendingDiffPairing>,
    /// Two dropped files awaiting a Diff/Load decision; the view shows a chooser dialog while
    /// `Some`. Only ever set on native (diff is native-only).
    pub pending_drop_choice: Option<pending_drop::PendingDropChoice>,
    /// A track dropped onto another, awaiting confirmation; the view shows a
    /// context menu while `Some` so reorder drags don't trigger accidental diffs.
    pub pending_track_diff: Option<pending_track_diff::PendingTrackDiff>,
    /// Audio output.
    pub playback: crate::playback::Playback,
    /// Start marker, loop region and loop flag (the one copy).
    pub transport: crate::playback::Transport,
    /// Open batch of each running load job, handed to the file when it is integrated (a loaded
    /// file's `load_id` is its job id). See `Files::open_batch`.
    open_batch_jobs: std::collections::HashMap<jobs::JobId, u64>,
    /// Load jobs to play once done, see [`Self::autoplay_when_loaded`].
    autoplay_jobs: Option<Vec<jobs::JobId>>,
    last_open_batch: u64,
    /// The config as last saved, and when the next save is due, see
    /// [`Self::save_config_if_due`].
    config_saving: config_patch::ConfigSaving,
    /// Renders spectrogram lane images in the background.
    pub spectrograms: spectrogram::SpectrogramWorker,
    /// Computes the Spectrum window's curves in the background.
    pub spectra: spectrum::SpectrumWorker,
}

impl Default for Model {
    fn default() -> Self {
        let (actions_tx, actions_rx) = std::sync::mpsc::channel();
        let user_config = Config::default();
        let block_size = user_config.blocks.default_size.max(1);
        Self {
            user_config,
            block_size,
            files: Files::default(),
            audio: audio::manager::AudioManager::default(),
            tracks: tracks::Tracks::default(),
            actions: Vec::new(),
            actions_tx,
            actions_rx,
            job_mgr: JobManager::default(),
            generation: 0,
            pending_diff_pairing: None,
            pending_drop_choice: None,
            pending_track_diff: None,
            playback: crate::playback::Playback::default(),
            transport: crate::playback::Transport::default(),
            open_batch_jobs: Default::default(),
            autoplay_jobs: None,
            last_open_batch: 0,
            config_saving: config_patch::ConfigSaving::new(Config::default()),
            spectrograms: spectrogram::SpectrogramWorker::default(),
            spectra: spectrum::SpectrumWorker::default(),
        }
    }
}

impl Model {
    pub fn new() -> Self {
        Self::with_user_config(Config::default())
    }

    pub fn with_user_config(user_config: Config) -> Self {
        let mut res = Self::default();
        res.tracks.width_info = user_config.tracks_width_info;
        res.tracks.equal_height_layout = user_config.track.equal_height_layout_by_default;
        res.block_size = user_config.blocks.default_size.max(1);
        res.config_saving = config_patch::ConfigSaving::new(user_config.clone());
        res.user_config = user_config;
        res
    }

    pub fn set_block_size(&mut self, block_size: u64) {
        self.block_size = block_size.max(1);
    }

    pub fn close_all(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.tracks.remove_all_tracks();
        self.tracks.hover_info = Default::default();
        self.tracks.selection_info = Default::default();
        self.files.clear();
        self.audio.clear();
        self.open_batch_jobs.clear();
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_current_generation(&self, generation: u64) -> bool {
        self.generation == generation
    }

    pub fn load_demo_waveform(&mut self) -> Result<()> {
        demo::load_demo_waveform(self)
    }

    pub fn zoom_to_full(&mut self) -> Result<()> {
        self.tracks.zoom_to_full(&self.audio)
    }

    pub fn drain_job_events(&mut self) -> bool {
        self.job_mgr.drain_events()
    }

    /// Drain actions queued by background workers into the synchronous action queue. Run each
    /// frame before `process_actions` so worker side-effects land on the next dispatch pass.
    pub fn drain_action_messages(&mut self) -> bool {
        let mut had_messages = false;
        while let Ok(action) = self.actions_rx.try_recv() {
            had_messages = true;
            self.actions.push(action);
        }
        had_messages
    }

    pub fn start_demo_job(&mut self, config: jobs::DemoTimedConfig) -> jobs::JobId {
        let label_ix = self.job_mgr.pending() + 1;
        let job_id = self
            .job_mgr
            .start_job(jobs::JobKind::DemoTimed, format!("Demo job #{label_ix}"));
        jobs::spawn_demo_timed_job(
            job_id,
            config,
            self.job_mgr.sender(),
            self.actions_tx.clone(),
        );
        job_id
    }

    pub fn start_detect_peak_job(
        &mut self,
        track_id: track::TrackId,
        buffer_id: audio::BufferId,
        local_range: audio::sample::IxRange,
    ) -> Result<jobs::JobId> {
        let buffer = self.audio.buffer_arc(buffer_id)?;
        let job_id = self
            .job_mgr
            .start_job(jobs::JobKind::DetectPeak, format!("peak {buffer_id:?}"));
        jobs::spawn_detect_peak_job(
            job_id,
            track_id,
            buffer_id,
            buffer,
            local_range,
            self.job_mgr.sender(),
            self.actions_tx.clone(),
        );
        Ok(job_id)
    }

    pub fn start_detect_offset_job(
        &mut self,
        target: jobs::OffsetDetectionTarget,
        mode: jobs::OffsetDetectionMode,
        buffer_ids: impl IntoIterator<Item = audio::BufferId>,
    ) -> Result<jobs::JobId> {
        let buffers = buffer_ids
            .into_iter()
            .map(|buffer_id| self.audio.buffer_arc(buffer_id))
            .collect::<Result<Vec<_>>>()?;
        let job_id = self
            .job_mgr
            .start_job(jobs::JobKind::DetectOffset, "detect offset");
        jobs::spawn_detect_offset_job(
            job_id,
            target,
            mode,
            buffers,
            self.job_mgr.sender(),
            self.actions_tx.clone(),
        );
        Ok(job_id)
    }

    pub fn start_compute_stats_job(
        &mut self,
        buffer_id: audio::BufferId,
        global_range: audio::sample::IxRange,
        offset: audio::sample::Ix,
        options: stats::StatsOptions,
    ) -> Result<jobs::JobId> {
        let buffer = self.audio.buffer_arc(buffer_id)?;
        let job_id = self
            .job_mgr
            .start_job(jobs::JobKind::ComputeStats, format!("stats {buffer_id:?}"));
        jobs::spawn_compute_stats_job(
            job_id,
            buffer_id,
            buffer,
            global_range,
            offset,
            options,
            self.job_mgr.sender(),
            self.actions_tx.clone(),
        );
        Ok(job_id)
    }
}

impl Model {
    /// Process actions we want to happen in between interacting with and drawing the UI
    pub fn process_actions(&mut self) -> Result<()> {
        let actions: Vec<_> = self.actions.drain(..).collect();
        for action in actions {
            action.process(self)?;
        }
        self.autoplay_when_loaded();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::config;
    use super::{Action, Model};
    use crate::audio::thumbnail::ThumbnailE;
    use crate::model::test_support::{add_buffer, make_file};

    #[test]
    fn equal_height_layout_uses_configured_startup_default() {
        let mut config = crate::model::Config::default();
        config.track.equal_height_layout_by_default = false;

        let model = Model::with_user_config(config);

        assert!(!model.tracks.equal_height_layout);
    }

    #[test]
    fn block_size_uses_validated_configured_startup_default() {
        let config = crate::model::Config {
            blocks: config::BlockConfig {
                default_size: 2048,
                ..config::BlockConfig::default()
            },
            ..crate::model::Config::default()
        };
        assert_eq!(Model::with_user_config(config).block_size, 2048);

        let config = crate::model::Config {
            blocks: config::BlockConfig {
                default_size: 0,
                ..config::BlockConfig::default()
            },
            ..crate::model::Config::default()
        };
        assert_eq!(Model::with_user_config(config).block_size, 1);
    }

    #[test]
    fn set_block_size_action_clamps_zero() {
        let mut model = Model::new();

        model.actions.push(Action::SetBlockSize(0));
        model.process_actions().unwrap();
        assert_eq!(model.block_size, 1);

        model.actions.push(Action::SetBlockSize(4096));
        model.process_actions().unwrap();
        assert_eq!(model.block_size, 4096);
    }

    #[test]
    fn close_all_clears_files_tracks_and_audio() {
        let mut model = Model::new();
        let buffers = [add_buffer(&mut model), add_buffer(&mut model)];
        let thumbnail =
            ThumbnailE::from_buffer_e(model.audio.get_buffer(buffers[0]).unwrap(), None);
        model.audio.thumbnails.insert(buffers[0], thumbnail);
        model.audio.stats.insert(
            buffers[1],
            crate::model::stats::BufferStats {
                range: Default::default(),
                rms_db: Some(-12.0),
                peak: None,
            },
        );
        model.tracks.hover_info =
            crate::model::hover_info::HoverInfoE::IsHovered(Default::default());
        model.tracks.selection_info =
            crate::model::selection_info::SelectionInfoE::IsSelected(Default::default());
        let file = make_file(&buffers);
        model
            .tracks
            .add_tracks_from_file(&file, &model.user_config.track)
            .unwrap();
        model.files.insert(file);

        model.close_all();

        assert!(model.files.is_empty());
        assert!(model.files.order().is_empty());
        assert!(model.tracks.tracks.is_empty());
        assert!(model.tracks.tracks_order.is_empty());
        assert_eq!(
            model.tracks.hover_info,
            crate::model::hover_info::HoverInfoE::NotHovered
        );
        assert_eq!(
            model.tracks.selection_info,
            crate::model::selection_info::SelectionInfoE::NotSelected
        );
        assert!(model.audio.buffers.is_empty());
        assert!(model.audio.thumbnails.is_empty());
        assert!(model.audio.stats.is_empty());
    }
}
