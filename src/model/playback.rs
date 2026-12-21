//! Model side of playback: which tracks to play.

use anyhow::Result;

use crate::{
    model::{Model, track::TrackId},
    playback::{PlayRequest, TrackInput},
};

impl Model {
    /// Pause when playing, otherwise play the tracks of the file of the last clicked track
    /// (or of the first track when none was clicked).
    pub fn toggle_playback(&mut self) -> Result<()> {
        if self.playback.is_playing() {
            return self.playback.pause();
        }
        let Some(request) = self.play_request() else {
            tracing::info!("Nothing to play");
            return Ok(());
        };
        self.playback.play(request)
    }

    /// The tracks of the file of the last clicked track, in track order. A track without a file
    /// (a diff track) plays alone. Channels marked as padding are left out.
    pub fn play_request(&self) -> Option<PlayRequest> {
        let track_id = self
            .tracks
            .track_selection
            .anchor()
            .filter(|id| self.tracks.get_track(*id).is_some())
            .or_else(|| self.tracks.tracks_order.first().copied())?;
        let track_ids: Vec<TrackId> = match self.get_file_channel_for_track(track_id) {
            Some((file, _)) => self
                .tracks
                .tracks_order
                .iter()
                .copied()
                .filter(|id| {
                    self.tracks
                        .get_track(*id)
                        .is_some_and(|t| file.get_channel(t.single.buffer_id).is_some())
                })
                .collect(),
            None => vec![track_id],
        };

        let mut tracks = Vec::new();
        let mut sample_rate = None;
        for id in track_ids {
            let track = self.tracks.get_track(id)?;
            let buffer_id = track.single.buffer_id;
            let role = match self.files.channel_for_buffer(buffer_id) {
                Some((file, channel)) => {
                    let interpretation = file.resolved_channel_interpretation();
                    match interpretation.channels.get(channel.ch_ix) {
                        Some(role) if role.padding => continue,
                        Some(role) => role.id,
                        None => None,
                    }
                }
                None => None,
            };
            let buffer = self.audio.buffer_arc(buffer_id).ok()?;
            sample_rate.get_or_insert(buffer.sample_rate());
            tracks.push(TrackInput {
                buffer,
                role,
                offset: track.single.sample_ix_offset.round() as i64,
            });
        }
        Some(PlayRequest {
            sample_rate: sample_rate?,
            tracks,
        })
    }
}
