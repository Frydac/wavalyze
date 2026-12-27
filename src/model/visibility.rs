//! Showing and hiding tracks, for a track, its group or its file, or only these.

use crate::model::{
    Model,
    track::{FlagScope, TrackId},
};

impl Model {
    /// Show or hide the tracks `scope` reaches from `track_id`. `exclusive`: show only these
    /// (hide all others), or show all tracks again when these already were the only ones shown.
    pub fn set_tracks_visible(
        &mut self,
        track_id: TrackId,
        scope: FlagScope,
        visible: bool,
        exclusive: bool,
    ) {
        if self.tracks.get_track(track_id).is_none() {
            return;
        }
        let targets = self.flag_targets(track_id, scope);
        if exclusive {
            let only_these = self
                .tracks
                .tracks
                .iter()
                .all(|(id, track)| track.visible == targets.contains(&id));
            for (id, track) in &mut self.tracks.tracks {
                track.visible = only_these || targets.contains(&id);
            }
        } else {
            for id in targets {
                if let Some(track) = self.tracks.get_track_mut(id) {
                    track.visible = visible;
                }
            }
        }
    }

    pub fn set_all_tracks_visible(&mut self, visible: bool) {
        for track in self.tracks.tracks.values_mut() {
            track.visible = visible;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::test_support::write_test_wav, wav};

    /// A stereo file and a mono file: three tracks, the first two in one file.
    fn three_tracks(test: &str) -> (Model, Vec<TrackId>) {
        let mut model = Model::default();
        for (name, channels) in [("stereo", 2), ("mono", 1)] {
            let path = write_test_wav(&format!("{test}-{name}.wav"), channels);
            model.load_wav(&wav::ReadConfig::new(path)).unwrap();
        }
        let ids = model.tracks.tracks_order.clone();
        assert_eq!(ids.len(), 3);
        (model, ids)
    }

    fn visible(model: &Model, ids: &[TrackId]) -> Vec<bool> {
        ids.iter()
            .map(|&id| model.tracks.get_track(id).unwrap().visible)
            .collect()
    }

    #[test]
    fn a_track_or_its_file_is_shown_or_hidden() {
        let (mut model, ids) = three_tracks("a_track_or_its_file_is_shown_or_hidden");
        model.set_tracks_visible(ids[0], FlagScope::Track, false, false);
        assert_eq!(visible(&model, &ids), [false, true, true]);
        model.set_tracks_visible(ids[1], FlagScope::File, false, false);
        assert_eq!(visible(&model, &ids), [false, false, true]);
        model.set_tracks_visible(ids[0], FlagScope::Group, true, false);
        assert_eq!(visible(&model, &ids), [true, true, true]);
    }

    #[test]
    fn only_these_then_all_again() {
        let (mut model, ids) = three_tracks("only_these_then_all_again");
        model.set_tracks_visible(ids[2], FlagScope::Track, true, true);
        assert_eq!(visible(&model, &ids), [false, false, true]);
        // Already the only one shown: all come back.
        model.set_tracks_visible(ids[2], FlagScope::Track, true, true);
        assert_eq!(visible(&model, &ids), [true, true, true]);

        // A file: only its tracks, whatever was hidden before.
        model.set_tracks_visible(ids[0], FlagScope::Track, false, false);
        model.set_tracks_visible(ids[0], FlagScope::File, true, true);
        assert_eq!(visible(&model, &ids), [true, true, false]);
        model.set_tracks_visible(ids[1], FlagScope::File, true, true);
        assert_eq!(visible(&model, &ids), [true, true, true]);
    }

    #[test]
    fn all_tracks_at_once() {
        let (mut model, ids) = three_tracks("all_tracks_at_once");
        model.set_all_tracks_visible(false);
        assert_eq!(visible(&model, &ids), [false, false, false]);
        model.set_all_tracks_visible(true);
        assert_eq!(visible(&model, &ids), [true, true, true]);
    }
}
