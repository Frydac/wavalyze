//! Model side of playback: which tracks to play.

use anyhow::Result;

use crate::{
    model::Model,
    playback::{PlayRequest, TrackInput},
};

impl Model {
    /// Pause when playing, otherwise play all tracks at the sample rate of the last clicked track.
    pub fn toggle_playback(&mut self) -> Result<()> {
        self.playback.config = self.user_config.playback;
        if self.playback.is_playing() {
            return self.playback.pause();
        }
        let Some(request) = self.play_request() else {
            tracing::info!("Nothing to play");
            return Ok(());
        };
        self.playback.play(request)
    }

    /// All tracks, in track order, whose sample rate matches the last clicked track (or the first
    /// track when none was clicked). Tracks at other rates are left out until playback can
    /// resample. Tracks of one file form one group; a track without a file (a diff track) is its
    /// own group. Channels marked as padding are left out.
    pub fn play_request(&self) -> Option<PlayRequest> {
        let reference_id = self
            .tracks
            .track_selection
            .anchor()
            .filter(|id| self.tracks.get_track(*id).is_some())
            .or_else(|| self.tracks.tracks_order.first().copied())?;
        let sample_rate = self.tracks.get_track(reference_id)?.sample_rate;

        let mut tracks = Vec::new();
        let mut skipped = 0usize;
        for (track_ix, &id) in self.tracks.tracks_order.iter().enumerate() {
            let Some(track) = self.tracks.get_track(id) else {
                continue;
            };
            let buffer_id = track.single.buffer_id;
            let Ok(buffer) = self.audio.buffer_arc(buffer_id) else {
                continue;
            };
            if buffer.sample_rate() != sample_rate {
                skipped += 1;
                continue;
            }
            let (role, group) = match self.files.channel_for_buffer(buffer_id) {
                Some((file, channel)) => {
                    let interpretation = file.resolved_channel_interpretation();
                    let role = match interpretation.channels.get(channel.ch_ix) {
                        Some(role) if role.padding => continue,
                        Some(role) => role.id,
                        None => None,
                    };
                    let group = self.files.order().iter().position(|f| {
                        self.files
                            .get(*f)
                            .is_some_and(|other| std::ptr::eq(other, file))
                    });
                    (role, group.unwrap_or(usize::MAX))
                }
                // Diff tracks: past the file groups, one group each.
                None => (None, self.files.len() + track_ix),
            };
            tracks.push(TrackInput {
                buffer,
                role,
                offset: track.single.sample_ix_offset.round() as i64,
                group,
            });
        }
        if skipped > 0 {
            tracing::warn!(
                "Playback leaves out {skipped} track(s) whose sample rate is not {sample_rate} Hz \
                 (no resampling yet)"
            );
        }
        (!tracks.is_empty()).then_some(PlayRequest {
            sample_rate,
            tracks,
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use crate::{audio::Id, model::Model, wav};

    fn write_mono_wav(name: &str, sample_rate: u32) -> std::path::PathBuf {
        let dir = std::path::PathBuf::from("target/test_output/playback");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        writer.write_sample(0i16).unwrap();
        writer.finalize().unwrap();
        path
    }

    #[test]
    fn plays_all_files_at_the_reference_rate_with_roles_from_names() {
        let mut model = Model::default();
        for (name, rate) in [
            ("Piece-22_2-96k-L.wav", 96_000),
            ("Piece-22_2-96k-HRs.wav", 96_000),
            ("Piece-22_2-96k-LFE1.wav", 96_000),
            ("Other-48k-C.wav", 48_000),
        ] {
            model
                .load_wav(&wav::ReadConfig::new(write_mono_wav(name, rate)))
                .unwrap();
        }
        // No click yet: the first track sets the rate.
        let request = model.play_request().unwrap();
        assert_eq!(request.sample_rate, 96_000);
        let roles: Vec<_> = request.tracks.iter().map(|t| t.role).collect();
        assert_eq!(
            roles,
            vec![Some(Id::Left), Some(Id::HeightRightSurround), Some(Id::LFE)]
        );
        // One group per file.
        let mut groups: Vec<_> = request.tracks.iter().map(|t| t.group).collect();
        groups.dedup();
        assert_eq!(groups.len(), 3);
    }
}
