//! Model side of playback: which tracks to play.

use anyhow::Result;

use crate::{
    model::{Model, selection_info::SelectionInfoE},
    playback::{PlayRequest, TrackInput, start_position},
};

impl Model {
    /// Pause when playing (the play cursor stays where play started, unless the setting moves it to
    /// where playback stopped); otherwise play all tracks at the sample rate of the last clicked
    /// track, from the play cursor (see [`Self::play_from`] for loops and the selection).
    pub fn toggle_playback(&mut self) -> Result<()> {
        if self.playback.is_playing() {
            if self.user_config.playback.pause_moves_cursor
                && let Some(position) = self.playback.position_seconds()
            {
                self.transport.play_cursor = position;
            }
            return self.playback.pause();
        }
        // Play from the marker; it moves to where play really starts (e.g. the loop start when
        // it is outside the loop), so marker and playback never disagree.
        if let Some(start) = self.play_from(self.transport.play_cursor)? {
            self.transport.play_cursor = start;
        }
        Ok(())
    }

    /// Play from `wanted` (timeline seconds). Loop on: a start outside the loop region moves to
    /// its start ([`start_position`]). Loop off: play starts at `wanted` (0 past the end), and the
    /// selection only stops playback at its end when `wanted` is inside it. Returns the start
    /// used, or `None` when there is nothing to play.
    fn play_from(&mut self, wanted: f64) -> Result<Option<f64>> {
        let Some(request) = self.play_request() else {
            tracing::info!("Nothing to play");
            return Ok(None);
        };
        let end = request.end_seconds();
        let start = if self.transport.looping {
            start_position(wanted, self.transport.loop_region.as_ref(), end)
        } else {
            start_position(wanted, None, end)
        };
        // The selection the play starts in; whether playback stops at its end is the setting,
        // applied live (see `sync_output`).
        let selection = self.selection_seconds().filter(|s| s.contains(&start));
        self.playback.play(
            &self.user_config.playback,
            request,
            start,
            selection,
            &self.transport,
        )?;
        Ok(Some(start))
    }

    /// Call once per frame. A stream that stopped by itself (device gone or changed) is closed
    /// and the transport shows why; the play cursor stays and nothing restarts on its own. When
    /// the user changed the output settings, close the stream; if it was playing, play on from
    /// the same position on the new output.
    pub fn sync_output(&mut self) {
        self.playback.log_stops();
        if let Err(e) = self
            .playback
            .set_stop_at_selection_end(self.user_config.playback.stop_at_selection_end)
        {
            tracing::warn!("Playback: {e:#}");
        }
        if self.playback.close_if_stopped()
            || !self
                .playback
                .output_differs(&self.user_config.playback.output)
        {
            return;
        }
        let resume_at = self
            .playback
            .is_playing()
            .then(|| self.playback.position_seconds())
            .flatten();
        tracing::info!(
            "Output settings changed: closing the stream{}",
            if resume_at.is_some() {
                " and playing on with the new settings"
            } else {
                ""
            }
        );
        self.playback.close();
        if let Some(position) = resume_at {
            // Resuming is not a new start: the marker stays.
            if let Err(e) = self.play_from(position) {
                tracing::warn!("Playback on the new output: {e:#}");
            }
        }
    }

    /// Set the selection. When not playing, the play cursor moves to its start when the start
    /// changed or the cursor is outside it, so play starts there; otherwise (e.g. a pause inside
    /// the selection, then dragging its end) the cursor stays. While playing it never moves.
    pub fn set_selection(&mut self, selection: SelectionInfoE) {
        let old_start = self.selection_seconds().map(|r| r.start);
        self.tracks.selection_info = selection;
        if !self.playback.is_playing()
            && let Some(region) = self.selection_seconds()
            && (old_start != Some(region.start) || !region.contains(&self.transport.play_cursor))
        {
            self.transport.play_cursor = region.start;
        }
    }

    pub fn toggle_loop(&mut self) -> Result<()> {
        self.transport.looping = !self.transport.looping;
        self.send_loop()
    }

    /// Give the running playback the current loop flag and region.
    fn send_loop(&mut self) -> Result<()> {
        self.playback
            .set_loop(self.transport.looping, self.transport.loop_region.clone())
    }

    /// Make the selection the loop region; does nothing without a selection.
    pub fn set_loop_to_selection(&mut self) -> Result<()> {
        let Some(region) = self.selection_seconds() else {
            return Ok(());
        };
        self.transport.loop_region = Some(region);
        self.send_loop()
    }

    /// Loop everything again.
    pub fn clear_loop(&mut self) -> Result<()> {
        self.transport.loop_region = None;
        self.send_loop()
    }

    /// The selection in timeline seconds, when it is longer than one sample (a click makes a
    /// one-sample selection).
    pub fn selection_seconds(&self) -> Option<std::ops::Range<f64>> {
        let SelectionInfoE::IsSelected(selection) = self.tracks.selection_info else {
            return None;
        };
        let range = selection.ix_rng;
        if range.end - range.start < 2 {
            return None;
        }
        let rate = f64::from(self.tracks.reference_sample_rate()?);
        Some(range.start as f64 / rate..range.end as f64 / rate)
    }

    /// Set where the next play starts; playback that is running goes on.
    pub fn set_play_cursor(&mut self, seconds: f64) {
        self.transport.play_cursor = seconds;
    }

    /// Where the playhead is while playing, in timeline seconds.
    pub fn playhead(&self) -> Option<f64> {
        self.playback
            .is_playing()
            .then(|| self.playback.position_seconds())
            .flatten()
    }

    /// Call once per frame: while playing, page the view along when the playhead leaves it (if the setting is on). Returns
    /// whether playback is running, so the caller keeps repainting.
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
mod selection_tests {
    use crate::model::{
        Model,
        selection_info::{SelectionInfo, SelectionInfoE},
    };

    fn selection(start: i64, end: i64) -> SelectionInfoE {
        SelectionInfoE::IsSelected(SelectionInfo {
            ix_rng: (start..end).into(),
            ..Default::default()
        })
    }

    #[test]
    fn a_new_selection_moves_the_play_cursor_to_its_start() {
        let mut model = Model::default();
        let buffer = crate::audio::buffer::BufferE::F32(crate::audio::buffer::Buffer::with_size(
            1000, 32, 4000,
        ));
        let buffer_id = model.audio.buffers.insert(std::sync::Arc::new(buffer));
        model
            .tracks
            .add_track_to_end(buffer_id, 1000, &Default::default())
            .unwrap();
        model.transport.play_cursor = 3.0;
        model.set_selection(selection(500, 1500));
        assert_eq!(model.transport.play_cursor, 0.5);
        // A pause inside the selection moves the cursor; the same selection keeps it.
        model.transport.play_cursor = 1.2;
        model.set_selection(selection(500, 1500));
        assert_eq!(model.transport.play_cursor, 1.2);
        // Moving only the end keeps it; moving the start resets it.
        model.set_selection(selection(500, 2000));
        assert_eq!(model.transport.play_cursor, 1.2);
        model.set_selection(selection(600, 2000));
        assert_eq!(model.transport.play_cursor, 0.6);
        model.transport.play_cursor = 1.2;
        // A click (one sample) does not.
        model.set_selection(selection(3000, 3001));
        assert_eq!(model.transport.play_cursor, 1.2);
    }
}

#[cfg(test)]
mod loop_tests {
    use crate::model::{
        Model,
        selection_info::{SelectionInfo, SelectionInfoE},
    };

    #[test]
    fn the_loop_region_is_set_from_the_selection_only_on_request() {
        let mut model = Model::default();
        let buffer = crate::audio::buffer::BufferE::F32(crate::audio::buffer::Buffer::with_size(
            1000, 32, 4000,
        ));
        let buffer_id = model.audio.buffers.insert(std::sync::Arc::new(buffer));
        model
            .tracks
            .add_track_to_end(buffer_id, 1000, &Default::default())
            .unwrap();
        let select = |model: &mut Model, start: i64, end: i64| {
            model.set_selection(SelectionInfoE::IsSelected(SelectionInfo {
                ix_rng: (start..end).into(),
                ..Default::default()
            }));
        };
        select(&mut model, 500, 1500);
        assert_eq!(
            model.transport.loop_region, None,
            "selecting alone does not loop"
        );
        model.set_loop_to_selection().unwrap();
        assert_eq!(model.transport.loop_region, Some(0.5..1.5));
        select(&mut model, 2000, 3000);
        assert_eq!(model.transport.loop_region, Some(0.5..1.5), "kept");
        model.toggle_loop().unwrap();
        assert!(model.transport.looping);
        assert_eq!(model.transport.loop_region, Some(0.5..1.5));
        model.clear_loop().unwrap();
        assert_eq!(model.transport.loop_region, None);
        assert!(model.transport.looping, "loop stays on, now for everything");
    }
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
