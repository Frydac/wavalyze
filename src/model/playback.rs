//! Model side of playback: which tracks to play.

use anyhow::Result;

use crate::{
    model::Model,
    playback::{PlayRequest, TrackInput},
};

impl Model {
    /// Pause when playing (the play cursor moves to where playback stopped, so play resumes),
    /// otherwise play all tracks from the play cursor at the sample rate of the last clicked track.
    pub fn toggle_playback(&mut self) -> Result<()> {
        self.playback.config = self.user_config.playback;
        if self.playback.is_playing() {
            if let Some(position) = self.playback.position_seconds() {
                self.tracks.play_cursor = position;
            }
            return self.playback.pause();
        }
        let Some(request) = self.play_request() else {
            tracing::info!("Nothing to play");
            return Ok(());
        };
        self.playback.play(request, self.tracks.play_cursor)
    }

    pub fn set_play_cursor(&mut self, seconds: f64) -> Result<()> {
        self.tracks.play_cursor = seconds;
        self.playback.seek_seconds(seconds)
    }

    /// Where the playhead is while playing, in timeline seconds.
    pub fn playhead(&self) -> Option<f64> {
        self.playback
            .is_playing()
            .then(|| self.playback.position_seconds())
            .flatten()
    }

    /// Call once per frame: while playing, page the view along when the playhead leaves it (if
    /// the setting is on). Returns whether playback is running, so the caller keeps repainting.
    pub fn follow_playhead(&mut self) -> bool {
        let Some(playhead) = self.playhead() else {
            return false;
        };
        if !self.user_config.playback.follow_playhead {
            return true;
        }
        let width = f64::from(self.tracks.ruler.screen_rect().width());
        if width > 0.0 && self.tracks.time_camera.seconds_per_pixel() > 0.0 {
            let visible = self.tracks.time_camera.time_range(width);
            if let Some(time_start) = page_start(visible, playhead) {
                self.tracks.time_camera.time_start = time_start;
                if let Err(e) = self.tracks.update_tracks_to_camera(&self.audio) {
                    tracing::warn!("Following the playhead: {e:#}");
                }
            }
        }
        true
    }

    /// All tracks, in track order. The last clicked track (or the first track when none was
    /// clicked) sets the rate to open the device at; tracks at other rates are resampled. Tracks
    /// of one file form one group; a track without a file (a diff track) is its own group.
    /// Channels marked as padding are left out.
    pub fn play_request(&self) -> Option<PlayRequest> {
        let reference_id = self
            .tracks
            .track_selection
            .anchor()
            .filter(|id| self.tracks.get_track(*id).is_some())
            .or_else(|| self.tracks.tracks_order.first().copied())?;
        let sample_rate = self.tracks.get_track(reference_id)?.sample_rate;

        let mut tracks = Vec::new();
        for (track_ix, &id) in self.tracks.tracks_order.iter().enumerate() {
            let Some(track) = self.tracks.get_track(id) else {
                continue;
            };
            let buffer_id = track.single.buffer_id;
            let Ok(buffer) = self.audio.buffer_arc(buffer_id) else {
                continue;
            };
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
        (!tracks.is_empty()).then_some(PlayRequest {
            sample_rate,
            tracks,
        })
    }
}

/// The new view start when `playhead` is outside `visible`: the playhead goes to the left edge, so a
/// page of audio follows. `None` when it is visible.
fn page_start(visible: std::ops::Range<f64>, playhead: f64) -> Option<f64> {
    (!visible.contains(&playhead)).then_some(playhead)
}

#[cfg(test)]
mod page_tests {
    use super::page_start;

    #[test]
    fn pages_only_when_the_playhead_leaves_the_view() {
        assert_eq!(page_start(1.0..2.0, 1.5), None);
        assert_eq!(page_start(1.0..2.0, 1.0), None);
        assert_eq!(page_start(1.0..2.0, 2.0), Some(2.0));
        assert_eq!(page_start(1.0..2.0, 0.5), Some(0.5));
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
    fn plays_all_files_with_roles_from_names() {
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
            vec![
                Some(Id::Left),
                Some(Id::HeightRightSurround),
                Some(Id::LFE),
                Some(Id::Center)
            ]
        );
        // One group per file.
        let mut groups: Vec<_> = request.tracks.iter().map(|t| t.group).collect();
        groups.dedup();
        assert_eq!(groups.len(), 4);
    }
}
