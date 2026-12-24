//! Track groups: every track is in exactly one group, so a few clicks reach many tracks (mute,
//! solo and later A/B for a whole file). For now a group is a file's tracks, or "Other" for
//! tracks without a file (diff tracks). Groups are derived from the open files, so they never go
//! out of step with them.

use crate::{
    model::{Model, track::TrackId},
    wav::file::FileId,
};

/// A group of tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupId {
    /// The tracks of one file.
    File(FileId),
    /// Tracks in no other group, such as diff tracks. Listed last.
    Other,
}

impl Model {
    /// The group of a track: its file's, else Other.
    pub fn group_of(&self, track_id: TrackId) -> GroupId {
        self.tracks
            .get_track(track_id)
            .and_then(|track| self.files.file_id_for_buffer(track.single.buffer_id))
            .map_or(GroupId::Other, GroupId::File)
    }

    /// All groups, in the files' order, Other last; groups without tracks are left out.
    pub fn groups(&self) -> Vec<GroupId> {
        self.files
            .order()
            .iter()
            .map(|&file_id| GroupId::File(file_id))
            .chain([GroupId::Other])
            .filter(|&group| !self.group_track_ids(group).is_empty())
            .collect()
    }

    /// The tracks of a group, in track order.
    pub fn group_track_ids(&self, group: GroupId) -> Vec<TrackId> {
        self.tracks
            .tracks_order
            .iter()
            .copied()
            .filter(|&track_id| self.group_of(track_id) == group)
            .collect()
    }
}
