//! Track groups: every track is in exactly one group, so a few clicks reach many tracks (mute,
//! solo, A/B, trim for a whole file or bed). A group is a file's tracks; a *bed* of mono files
//! opened together; or "Other" for tracks without a file (diff tracks). Groups are derived from
//! the open files each time, so they never go out of step with them.

use std::collections::HashMap;

use crate::{
    audio::Id,
    model::{Model, track::TrackId},
    wav::{channel_interpretation::split_role_suffix, file::FileId},
};

/// A group of tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupId {
    /// The tracks of one file.
    File(FileId),
    /// A bed: one-channel files opened together whose names differ only in their role suffix
    /// (`Song-48k-L.wav`, `Song-48k-R.wav`, ...), with the same rate and distinct roles. Named
    /// by its first file in the file order.
    Bed(FileId),
    /// Tracks in no other group, such as diff tracks. Listed last.
    Other,
}

/// What files must share to form a bed: open batch, name without role suffix, sample rate.
type BedKey<'a> = (u64, &'a str, u32);

/// Which group each file is in, and the groups in order.
struct GroupIndex {
    by_file: HashMap<FileId, GroupId>,
    /// Every file's group once, in the files' order, then Other.
    order: Vec<GroupId>,
}

impl Model {
    fn group_index(&self) -> GroupIndex {
        // Bed candidates by open batch, name without role suffix and rate, in file order.
        let mut candidates: Vec<(BedKey<'_>, Vec<(FileId, Id)>)> = Vec::new();
        for &file_id in self.files.order() {
            let Some(file) = self.files.get(file_id) else {
                continue;
            };
            let Some(batch) = self.files.open_batch(file_id) else {
                continue;
            };
            let Some((base, role)) = file
                .path
                .as_deref()
                .filter(|_| file.total_nr_channels == 1)
                .and_then(split_role_suffix)
            else {
                continue;
            };
            let key = (batch, base, file.sample_rate);
            match candidates.iter_mut().find(|(k, _)| *k == key) {
                Some((_, members)) => members.push((file_id, role)),
                None => candidates.push((key, vec![(file_id, role)])),
            }
        }

        let mut by_file = HashMap::new();
        for (_, members) in candidates {
            let distinct_roles = members
                .iter()
                .enumerate()
                .all(|(i, (_, role))| members[..i].iter().all(|(_, other)| other != role));
            if members.len() >= 2 && distinct_roles {
                let bed = GroupId::Bed(members[0].0);
                by_file.extend(members.iter().map(|&(file_id, _)| (file_id, bed)));
            }
        }

        let mut order = Vec::new();
        for &file_id in self.files.order() {
            let group = by_file
                .get(&file_id)
                .copied()
                .unwrap_or(GroupId::File(file_id));
            if !order.contains(&group) {
                order.push(group);
            }
        }
        order.push(GroupId::Other);
        GroupIndex { by_file, order }
    }

    fn group_of_in(&self, index: &GroupIndex, track_id: TrackId) -> GroupId {
        let file_id = self
            .tracks
            .get_track(track_id)
            .and_then(|track| self.files.file_id_for_buffer(track.single.buffer_id));
        match file_id {
            Some(file_id) => index
                .by_file
                .get(&file_id)
                .copied()
                .unwrap_or(GroupId::File(file_id)),
            None => GroupId::Other,
        }
    }

    /// The group of a track: its bed's, else its file's, else Other.
    pub fn group_of(&self, track_id: TrackId) -> GroupId {
        self.group_of_in(&self.group_index(), track_id)
    }

    /// All groups, in the files' order, Other last; groups without tracks are left out.
    pub fn groups(&self) -> Vec<GroupId> {
        let index = self.group_index();
        let mut with_tracks: Vec<GroupId> = self
            .tracks
            .tracks_order
            .iter()
            .map(|&track_id| self.group_of_in(&index, track_id))
            .collect();
        with_tracks.dedup();
        index
            .order
            .into_iter()
            .filter(|group| with_tracks.contains(group))
            .collect()
    }

    /// The tracks of a group, in track order.
    pub fn group_track_ids(&self, group: GroupId) -> Vec<TrackId> {
        let index = self.group_index();
        self.tracks
            .tracks_order
            .iter()
            .copied()
            .filter(|&track_id| self.group_of_in(&index, track_id) == group)
            .collect()
    }

    /// The files of a bed (or the one file of a file group), in file order.
    pub fn group_file_ids(&self, group: GroupId) -> Vec<FileId> {
        let index = self.group_index();
        self.files
            .order()
            .iter()
            .copied()
            .filter(|file_id| {
                index
                    .by_file
                    .get(file_id)
                    .copied()
                    .unwrap_or(GroupId::File(*file_id))
                    == group
            })
            .collect()
    }

    /// A bed's name: its files' shared name without the role suffix, e.g.
    /// `AlainClark_LetSomeAirIn-Auro10_1-48k`; the folder name when the files are named after
    /// their roles only.
    pub fn bed_name(&self, first_file: FileId) -> String {
        let path = self.files.get(first_file).and_then(|f| f.path.as_deref());
        let base = path.and_then(split_role_suffix).map(|(base, _)| base);
        match base {
            Some(base) if !base.is_empty() => base.to_owned(),
            _ => path
                .and_then(|p| p.parent())
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("Bed")
                .to_owned(),
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::GroupId;
    use crate::{model::Model, wav};

    /// Write a short WAV with `channels` channels at `rate` into `dir` (under the test output).
    fn write_wav(dir: &str, name: &str, channels: u16, rate: u32) -> std::path::PathBuf {
        let dir = std::path::PathBuf::from("target/test_output/groups").join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for _ in 0..channels {
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
        path
    }

    /// Load files as if opened together in `batch` (`None`: one by one).
    fn open(model: &mut Model, paths: &[std::path::PathBuf], batch: Option<u64>) {
        for path in paths {
            model.load_wav(&wav::ReadConfig::new(path.clone())).unwrap();
            if let Some(batch) = batch {
                let file_id = *model.files.order().last().unwrap();
                model.files.set_open_batch(file_id, batch);
            }
        }
    }

    #[test]
    fn mono_files_opened_together_form_a_bed() {
        let dir = "bed";
        let mono: Vec<_> = ["L", "R", "C"]
            .iter()
            .map(|role| write_wav(dir, &format!("Song-48k-{role}.wav"), 1, 48_000))
            .collect();
        let multi = write_wav(dir, "Song-48k.wav", 2, 48_000);
        let mut model = Model::default();
        open(&mut model, &mono, Some(1));
        open(&mut model, &[multi], Some(1));

        let files = model.files.order().to_vec();
        let bed = GroupId::Bed(files[0]);
        assert_eq!(model.groups(), [bed, GroupId::File(files[3])]);
        assert_eq!(model.group_track_ids(bed).len(), 3);
        assert_eq!(model.group_file_ids(bed), files[..3]);
        assert_eq!(model.bed_name(files[0]), "Song-48k");
    }

    #[test]
    fn no_bed_for_separate_opens_other_rates_or_duplicate_roles() {
        let dir = "no_bed";
        let l = write_wav(dir, "Song-L.wav", 1, 48_000);
        let r = write_wav(dir, "Song-R.wav", 1, 48_000);
        let r44 = write_wav("no_bed_44", "Song-R.wav", 1, 44_100);
        let r_other_dir = write_wav("no_bed_2", "Song-L.wav", 1, 48_000);

        // Opened one by one.
        let mut model = Model::default();
        open(&mut model, &[l.clone(), r.clone()], None);
        assert!(model.groups().iter().all(|g| matches!(g, GroupId::File(_))));

        // Two batches.
        let mut model = Model::default();
        open(&mut model, std::slice::from_ref(&l), Some(1));
        open(&mut model, std::slice::from_ref(&r), Some(2));
        assert!(model.groups().iter().all(|g| matches!(g, GroupId::File(_))));

        // Another sample rate: no bed.
        let mut model = Model::default();
        open(&mut model, &[l.clone(), r44], Some(1));
        assert!(model.groups().iter().all(|g| matches!(g, GroupId::File(_))));

        // L twice: no bed.
        let mut model = Model::default();
        open(&mut model, &[l, r_other_dir], Some(1));
        assert!(model.groups().iter().all(|g| matches!(g, GroupId::File(_))));
    }
}
