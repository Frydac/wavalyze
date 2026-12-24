//! WAV loading and integration on [`Model`]: synchronous loads, integrating a decoded
//! [`wav::read::LoadedFile`] into buffers/tracks/files, and spawning background load jobs.

use crate::audio::thumbnail::ThumbnailE;
use crate::model::{Model, jobs};
use crate::wav::{self, file::FileId};
use anyhow::Result;
use tracing::{info, trace};

impl Model {
    pub fn load_wav(&mut self, wav_read_config: &wav::ReadConfig) -> Result<()> {
        trace!("Loading wav file: {wav_read_config:?}");

        // Load buffers and associate with buffer id's in a File instance
        #[cfg(not(target_arch = "wasm32"))]
        self.files.watch_source(&wav_read_config.filepath);
        let file = self.audio.load_file(wav_read_config)?;
        info!("Loaded file: {file}");

        // Add tracks for the loaded buffers in the file
        if let Err(e) = self
            .tracks
            .add_tracks_from_file(&file, &self.user_config.track)
        {
            tracing::error!("Error adding tracks from file: {e}");
            return Err(e);
        }

        // Store the file instance itself
        self.files.insert(file);

        Ok(())
    }

    pub fn add_loaded_file(&mut self, loaded: wav::read::LoadedFile) -> Result<FileId> {
        let file_id = self.register_loaded_file(loaded)?;
        let file = self
            .files
            .get(file_id)
            .ok_or_else(|| anyhow::anyhow!("File {:?} not found", file_id))?
            .clone();
        self.tracks
            .add_tracks_from_file(&file, &self.user_config.track)?;
        Ok(file_id)
    }

    /// Insert a loaded file's buffers, thumbnails, and metadata into the model without creating any
    /// tracks. Callers that want the default one-track-per-channel layout use [`Self::add_loaded_file`];
    /// the diff path uses this to control track order itself.
    pub(crate) fn register_loaded_file(&mut self, loaded: wav::read::LoadedFile) -> Result<FileId> {
        let resolved = loaded.channel_interpretation.resolve_named(
            loaded.channel_mask,
            loaded.total_nr_channels,
            loaded.path.as_deref(),
        );
        let mut channels = std::collections::BTreeMap::new();
        let mut thumbnails = loaded.thumbnails;
        for (ch_ix, buffer) in loaded.channels {
            let thumbnail = thumbnails
                .remove(&ch_ix)
                .unwrap_or_else(|| ThumbnailE::from_buffer_e(&buffer, None));
            let buffer_id = self.audio.buffers.insert(std::sync::Arc::new(buffer));
            self.audio.thumbnails.insert(buffer_id, thumbnail);
            channels.insert(
                ch_ix,
                wav::file::Channel {
                    ch_ix,
                    buffer_id,
                    channel_id: resolved.channels[ch_ix].id,
                },
            );
        }

        let file = wav::file::File {
            channel_interpretation: loaded.channel_interpretation,
            channels,
            total_nr_channels: loaded.total_nr_channels,
            sample_type: loaded.sample_type,
            bit_depth: loaded.bit_depth,
            sample_rate: loaded.sample_rate,
            layout: loaded.layout,
            channel_mask: loaded.channel_mask,
            source: loaded.source,
            path: loaded.path,
            nr_samples: loaded.nr_samples,
            sample_ix_offset: loaded.sample_ix_offset,
        };

        Ok(self.files.insert(file))
    }

    /// A new open batch for `nr_files` files opened together; `None` for a single file.
    fn new_open_batch(&mut self, nr_files: usize) -> Option<u64> {
        (nr_files >= 2).then(|| {
            self.last_open_batch += 1;
            self.last_open_batch
        })
    }

    /// Load several WAV byte sources opened together (one picker choice or drop).
    pub fn open_files_bytes(&mut self, configs: Vec<wav::ReadConfigBytes>) {
        let batch = self.new_open_batch(configs.len());
        for config in configs {
            let job_id = self.start_load_wav_job(config);
            if let Some(batch) = batch {
                self.open_batch_jobs.insert(job_id, batch);
            }
        }
    }

    /// Load several WAV files opened together (one picker choice, drop or command line).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_file_paths(&mut self, configs: Vec<wav::ReadConfig>) {
        let batch = self.new_open_batch(configs.len());
        for config in configs {
            let job_id = self.start_load_wav_path_job(config);
            if let Some(batch) = batch {
                self.open_batch_jobs.insert(job_id, batch);
            }
        }
    }

    /// Integrate a file a load job finished, with the open batch its job was started in.
    pub fn integrate_loaded_file(&mut self, loaded: wav::read::LoadedFile) -> Result<FileId> {
        let batch = self.open_batch_jobs.remove(&loaded.load_id);
        let file_id = self.add_loaded_file(loaded)?;
        if let Some(batch) = batch {
            self.files.set_open_batch(file_id, batch);
        }
        Ok(file_id)
    }

    pub fn start_load_wav_job(&mut self, config: wav::ReadConfigBytes) -> jobs::JobId {
        let label = config.name.clone().unwrap_or_else(|| "file".to_string());
        let job_id = self.job_mgr.start_job(jobs::JobKind::LoadWav, label);
        let generation = self.generation();
        jobs::spawn_load_wav_job(
            job_id,
            generation,
            config,
            self.job_mgr.sender(),
            self.actions_tx.clone(),
        );
        job_id
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_load_wav_path_job(&mut self, mut config: wav::ReadConfig) -> jobs::JobId {
        config.filepath = self.files.watch_source(&config.filepath);
        let label = config
            .filepath
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file")
            .to_string();
        let job_id = self.job_mgr.start_job(jobs::JobKind::LoadWav, label);
        let generation = self.generation();
        jobs::spawn_load_wav_path_job(
            job_id,
            generation,
            config,
            self.job_mgr.sender(),
            self.actions_tx.clone(),
        );
        job_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio;
    use crate::model::Action;
    use crate::model::test_support::loaded_file_with_one_buffer;
    #[cfg(not(target_arch = "wasm32"))]
    use crate::model::test_support::write_test_wav;

    #[test]
    fn stale_loaded_file_integration_after_close_all_is_ignored() {
        let mut model = Model::new();
        let generation = model.generation();
        model.close_all();
        let buffer = audio::buffer::BufferE::F32(audio::buffer::Buffer::with_size(48_000, 32, 4));

        Action::IntegrateLoadedFile {
            generation,
            loaded: loaded_file_with_one_buffer(buffer, 0),
        }
        .process(&mut model)
        .unwrap();

        assert!(model.files.is_empty());
        assert!(model.tracks.tracks.is_empty());
        assert!(model.audio.buffers.is_empty());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn selective_load_preserves_total_channel_count() {
        let path = write_test_wav("selective_load_channel_count.wav", 4);
        let config = wav::ReadConfig::new(&path).with_ch_ixs([1, 3]);

        let loaded = wav::read::read_to_loaded_file(&config).unwrap();
        assert_eq!(loaded.total_nr_channels, 4);
        assert_eq!(loaded.channels.keys().copied().collect::<Vec<_>>(), [1, 3]);

        let mut model = Model::new();
        let file_id = model.add_loaded_file(loaded).unwrap();
        let file = model.files.get(file_id).unwrap();
        assert_eq!(file.total_nr_channels, 4);
        assert_eq!(file.channels.keys().copied().collect::<Vec<_>>(), [1, 3]);

        let bytes_config = wav::ReadConfigBytes {
            channel_interpretation: Default::default(),
            name: Some("selective.wav".to_string()),
            bytes: std::fs::read(path).unwrap(),
            ch_ixs: Some(vec![1, 3]),
            sample_range: Default::default(),
            sample_ix_offset: 0,
        };
        let loaded =
            wav::read::read_bytes_to_loaded_file_with_sink(&bytes_config, 0, None).unwrap();
        assert_eq!(loaded.total_nr_channels, 4);
        assert_eq!(loaded.channels.keys().copied().collect::<Vec<_>>(), [1, 3]);
    }
}
