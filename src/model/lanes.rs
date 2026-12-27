//! Which lanes (waveform, spectrogram) tracks show, and how they split the height.

use crate::model::{
    Model,
    track::{FlagScope, Lanes, TrackId, lanes_height},
};

impl Model {
    /// Show `lanes` on the tracks `scope` reaches from `track_id`. `exclusive`: all other tracks
    /// go back to the waveform only.
    pub fn set_track_lanes(
        &mut self,
        track_id: TrackId,
        scope: FlagScope,
        lanes: Lanes,
        exclusive: bool,
    ) {
        if self.tracks.get_track(track_id).is_none() {
            return;
        }
        if exclusive {
            for track in self.tracks.tracks.values_mut() {
                track.lanes = Lanes::Waveform;
            }
        }
        for id in self.flag_targets(track_id, scope) {
            if let Some(track) = self.tracks.get_track_mut(id) {
                track.lanes = lanes;
            }
        }
    }

    /// Set the waveform's share of a track's lane height (clamped). `all_tracks`: all other
    /// tracks get the waveform height in pixels this gives, as far as their split limits allow.
    pub fn set_track_lane_split(&mut self, track_id: TrackId, split: f32, all_tracks: bool) {
        let Some(track) = self.tracks.get_track_mut(track_id) else {
            return;
        };
        track.lane_split = Lanes::clamp_split(split);
        if !all_tracks {
            return;
        }
        let waveform_height = track.lane_split * lanes_height(track.height);
        for (id, other) in &mut self.tracks.tracks {
            let height = lanes_height(other.height);
            if id != track_id && height > 0.0 {
                other.lane_split = Lanes::clamp_split(waveform_height / height);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{test_support::write_test_wav, track::HEADER_HEIGHT},
        wav,
    };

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

    fn lanes(model: &Model, ids: &[TrackId]) -> Vec<Lanes> {
        ids.iter()
            .map(|&id| model.tracks.get_track(id).unwrap().lanes)
            .collect()
    }

    #[test]
    fn lanes_cycle_through_all_three() {
        assert_eq!(Lanes::Waveform.next(), Lanes::Both);
        assert_eq!(Lanes::Both.next(), Lanes::Spectrogram);
        assert_eq!(Lanes::Spectrogram.next(), Lanes::Waveform);
    }

    #[test]
    fn lanes_reach_a_track_its_file_or_only_these() {
        use Lanes::*;
        let (mut model, ids) = three_tracks("lanes_reach_a_track_its_file_or_only_these");
        assert_eq!(lanes(&model, &ids), [Waveform, Waveform, Waveform]);

        model.set_track_lanes(ids[0], FlagScope::Track, Both, false);
        assert_eq!(lanes(&model, &ids), [Both, Waveform, Waveform]);
        model.set_track_lanes(ids[1], FlagScope::File, Spectrogram, false);
        assert_eq!(lanes(&model, &ids), [Spectrogram, Spectrogram, Waveform]);
        model.set_track_lanes(ids[2], FlagScope::Track, Both, false);
        assert_eq!(lanes(&model, &ids), [Spectrogram, Spectrogram, Both]);

        // Ctrl: only these; all others back to the waveform.
        model.set_track_lanes(ids[2], FlagScope::Track, Spectrogram, true);
        assert_eq!(lanes(&model, &ids), [Waveform, Waveform, Spectrogram]);
    }

    #[test]
    fn split_is_clamped_when_set() {
        let (mut model, ids) = three_tracks("split_is_clamped_when_set");
        model.set_track_lane_split(ids[0], 0.95, false);
        assert_eq!(
            model.tracks.get_track(ids[0]).unwrap().lane_split,
            1.0 - Lanes::MIN_SPLIT
        );
    }

    #[test]
    fn split_for_all_tracks_keeps_the_waveform_height_in_pixels() {
        let (mut model, ids) =
            three_tracks("split_for_all_tracks_keeps_the_waveform_height_in_pixels");
        let lanes = [100.0, 200.0, 50.0];
        for (&id, lanes) in ids.iter().zip(lanes) {
            model.tracks.get_track_mut(id).unwrap().height = lanes + HEADER_HEIGHT;
        }
        model.set_track_lane_split(ids[1], 0.2, true);
        let splits: Vec<f32> = ids
            .iter()
            .map(|&id| model.tracks.get_track(id).unwrap().lane_split)
            .collect();
        // 40 px of waveform: 0.4 of 100 px, 0.2 of 200 px; 0.8 of 50 px is within the limit.
        assert_eq!(splits, [0.4, 0.2, 0.8]);

        model.set_track_lane_split(ids[1], 0.4, true);
        let split = model.tracks.get_track(ids[2]).unwrap().lane_split;
        assert_eq!(split, 1.0 - Lanes::MIN_SPLIT, "80 px does not fit in 50 px");
    }

    #[test]
    fn lanes_height_is_below_the_header() {
        assert_eq!(lanes_height(HEADER_HEIGHT + 30.0), 30.0);
        assert_eq!(lanes_height(HEADER_HEIGHT / 2.0), 0.0);
        assert_eq!(lanes_height(-1.0), 0.0);
    }

    #[test]
    fn split_stays_inside_the_limits() {
        assert_eq!(Lanes::clamp_split(0.0), Lanes::MIN_SPLIT);
        assert_eq!(Lanes::clamp_split(1.0), 1.0 - Lanes::MIN_SPLIT);
        assert_eq!(Lanes::clamp_split(0.3), 0.3);
        assert_eq!(Lanes::clamp_split(f32::NAN), Lanes::DEFAULT_SPLIT);
    }
}
