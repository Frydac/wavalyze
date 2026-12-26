//! Model side of playback: which tracks to play.

use std::sync::Arc;

use anyhow::Result;

use slotmap::{Key, KeyData};

use crate::{
    audio::{Id, buffer::BufferE},
    model::{
        Model,
        groups::GroupId,
        selection_info::SelectionInfoE,
        track::{FlagScope, Track, TrackFlag, TrackId},
    },
    playback::{AbSide, PlayRequest, Playback, SourceState, TrackInput, start_position},
};

/// Whether a track is heard. Hidden tracks never are. When any visible track is soloed, the
/// soloed ones are, also when muted (solo wins, as in Bitwig); otherwise the unmuted ones.
pub fn is_heard(visible: bool, mute: bool, solo: bool, any_visible_solo: bool) -> bool {
    visible && if any_visible_solo { solo } else { !mute }
}

/// Who is heard: the A/B side and whether a solo counts. A/B on: only tracks on the heard side
/// can be heard, and only their solos count; the other tracks keep their ◎ M S, without effect.
#[derive(Debug, Clone, Copy)]
struct Audibility {
    ab: Option<AbSide>,
    any_solo: bool,
}

impl Audibility {
    fn on_heard_side(ab: Option<AbSide>, track: &Track) -> bool {
        ab.is_none_or(|side| track.ab == Some(side))
    }

    fn heard(self, track: &Track) -> bool {
        Self::on_heard_side(self.ab, track)
            && is_heard(track.visible, track.mute, track.solo, self.any_solo)
    }
}

/// The playback key of a track, see `TrackInput::key`.
fn track_key(id: TrackId) -> u64 {
    id.data().as_ffi()
}

fn key_track(key: u64) -> TrackId {
    KeyData::from_ffi(key).into()
}

impl Model {
    fn audibility(&self) -> Audibility {
        let ab = self.transport.ab;
        let any_solo = self
            .tracks
            .tracks
            .values()
            .any(|track| track.visible && track.solo && Audibility::on_heard_side(ab, track));
        Audibility { ab, any_solo }
    }

    /// Whether the track is heard when playing: [`is_heard`], and on the heard A/B side.
    pub fn is_track_audible(&self, track_id: TrackId) -> bool {
        let audibility = self.audibility();
        self.tracks
            .get_track(track_id)
            .is_some_and(|t| audibility.heard(t))
    }

    /// The tracks of a file's channels (channels not loaded have none).
    pub fn file_track_ids(&self, file_id: crate::wav::file::FileId) -> Vec<TrackId> {
        self.files
            .get(file_id)
            .map(|file| self.tracks_of(file))
            .unwrap_or_default()
    }

    fn tracks_of(&self, file: &crate::wav::file::File) -> Vec<TrackId> {
        file.channels
            .values()
            .filter_map(|channel| self.find_track_id_for_buffer(channel.buffer_id))
            .collect()
    }

    /// The tracks `scope` reaches from `track_id` (a track without a file: its group).
    fn flag_targets(&self, track_id: TrackId, scope: FlagScope) -> Vec<TrackId> {
        let file = || {
            self.get_file_channel_for_track(track_id)
                .map(|(file, _)| file)
        };
        match scope {
            FlagScope::Track => vec![track_id],
            FlagScope::Group => self.group_track_ids(self.group_of(track_id)),
            FlagScope::File => match file() {
                Some(file) => self.tracks_of(file),
                None => self.group_track_ids(self.group_of(track_id)),
            },
        }
    }

    /// Toggle a flag (◎ M S) of the tracks `scope` reaches from `track_id`, to the opposite of
    /// this track's state. `exclusive`: set it on these tracks only (off on all others), or off
    /// when these already were the only ones with it.
    pub fn toggle_flag(
        &mut self,
        flag: TrackFlag,
        track_id: TrackId,
        scope: FlagScope,
        exclusive: bool,
    ) {
        let Some(this) = self.tracks.get_track(track_id).map(|t| flag.get(t)) else {
            return;
        };
        let targets = self.flag_targets(track_id, scope);
        let on = if exclusive {
            let only_these = self
                .tracks
                .tracks
                .iter()
                .all(|(id, track)| flag.get(track) == targets.contains(&id));
            for track in self.tracks.tracks.values_mut() {
                *flag.get_mut(track) = false;
            }
            !only_these
        } else {
            !this
        };
        for id in targets {
            if let Some(track) = self.tracks.get_track_mut(id) {
                *flag.get_mut(track) = on;
            }
        }
    }

    /// Toggle a flag of the selected tracks, else of the last clicked one: on for all when any
    /// is off, else off for all.
    pub fn toggle_selected(&mut self, flag: TrackFlag) {
        let mut ids: Vec<TrackId> = self.tracks.track_selection.selected_ids().collect();
        if ids.is_empty() {
            ids.extend(self.tracks.track_selection.anchor());
        }
        let on = ids
            .iter()
            .filter_map(|&id| self.tracks.get_track(id))
            .any(|track| !flag.get(track));
        for id in ids {
            if let Some(track) = self.tracks.get_track_mut(id) {
                *flag.get_mut(track) = on;
            }
        }
    }

    /// Set the heard A/B side, or switch A/B off with `None`. Switching on while no track is
    /// assigned puts the first group on A and the second on B (never Other), so two files compare
    /// right away.
    pub fn set_ab(&mut self, side: Option<AbSide>) {
        if side.is_some() && self.tracks.tracks.values().all(|t| t.ab.is_none()) {
            let groups = self
                .groups()
                .into_iter()
                .filter(|&group| group != GroupId::Other);
            for (group, side) in groups.zip([AbSide::A, AbSide::B]) {
                for id in self.group_track_ids(group) {
                    if let Some(track) = self.tracks.get_track_mut(id) {
                        track.ab = Some(side);
                    }
                }
            }
        }
        self.transport.ab = side;
    }

    /// A/B off: switch on at A; on: switch to the other side.
    pub fn toggle_ab(&mut self) {
        self.set_ab(Some(self.transport.ab.map_or(AbSide::A, AbSide::other)));
    }

    /// Put the tracks `scope` reaches from `track_id` on an A/B side, or on none.
    pub fn set_track_ab(&mut self, track_id: TrackId, scope: FlagScope, side: Option<AbSide>) {
        for id in self.flag_targets(track_id, scope) {
            if let Some(track) = self.tracks.get_track_mut(id) {
                track.ab = side;
            }
        }
    }

    /// Set the trim (dB) of the tracks `scope` reaches from `track_id`.
    pub fn set_track_gain(&mut self, track_id: TrackId, scope: FlagScope, gain_db: f32) {
        let gain_db = gain_db.clamp(Playback::MIN_GAIN_DB, Playback::MAX_GAIN_DB);
        for id in self.flag_targets(track_id, scope) {
            if let Some(track) = self.tracks.get_track_mut(id) {
                track.gain_db = gain_db;
            }
        }
    }

    /// Whether the track plays as mono: its own switch, or the global one.
    pub fn is_track_mono(&self, track_id: TrackId) -> bool {
        self.user_config.playback.all_mono
            || self.tracks.get_track(track_id).is_some_and(|t| t.mono)
    }

    /// Send the playing tracks' state (heard, mono) to the playback; it sends only changes.
    fn sync_source_states(&mut self) {
        let audibility = self.audibility();
        let all_mono = self.user_config.playback.all_mono;
        let tracks = &self.tracks;
        let result = self.playback.set_source_states(|key| {
            let track = tracks.get_track(key_track(key));
            SourceState {
                audible: track.is_some_and(|t| audibility.heard(t)),
                mono: all_mono || track.is_some_and(|t| t.mono),
                gain_db: track.map_or(0.0, |t| t.gain_db),
            }
        });
        if let Err(e) = result {
            tracing::warn!("Playback: {e:#}");
        }
    }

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
    pub(crate) fn play_from(&mut self, wanted: f64) -> Result<Option<f64>> {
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
        self.sync_source_states();
        if let Err(e) = self
            .playback
            .set_stop_at_selection_end(self.user_config.playback.stop_at_selection_end)
        {
            tracing::warn!("Playback: {e:#}");
        }
        if self.playback.close_if_stopped() {
            return;
        }
        if !self
            .playback
            .output_differs(&self.user_config.playback.output)
        {
            // The downmix settings changed: the sources crossfade to the new wires.
            let downmix = self.user_config.playback.downmix();
            if self.playback.downmix_differs(&downmix) {
                tracing::info!("Downmix settings changed: playing on with {downmix:?}");
                if let Err(e) = self.playback.set_downmix(downmix) {
                    tracing::warn!("Playback with the new downmix: {e:#}");
                }
            }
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
            self.transport.play_cursor = region.start.max(0.0);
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

    /// Set where the next play starts (not before 0, where playback starts anyway). While
    /// playing, playback goes on, or with the "click jumps" setting jumps there (with loop on, by
    /// the start rule of [`Self::play_from`]).
    pub fn set_play_cursor(&mut self, seconds: f64) {
        let seconds = seconds.max(0.0);
        self.transport.play_cursor = seconds;
        if self.user_config.playback.click_jumps && self.playback.is_playing() {
            tracing::info!("Playback jumps to {seconds:.3} s (click)");
            match self.play_from(seconds) {
                Ok(Some(start)) => self.transport.play_cursor = start,
                Ok(None) => {}
                Err(e) => tracing::warn!("Playback: {e:#}"),
            }
        }
    }

    /// Move the play cursor (from the playhead while playing) back or forward by a seek step,
    /// within 0 and the end of all files; while playing, playback jumps there.
    pub fn seek(&mut self, forward: bool, other_step: bool) {
        let Some(end) = self.play_request().map(|request| request.end_seconds()) else {
            return;
        };
        let config = &self.user_config.playback;
        let step = if other_step {
            config.seek_step_other
        } else {
            config.seek_step
        };
        let rate = self.tracks.reference_sample_rate().unwrap_or(48_000);
        let delta = step.seconds(end, rate);
        let from = self.playhead().unwrap_or(self.transport.play_cursor);
        let to = if forward { from + delta } else { from - delta };
        let to = to.clamp(0.0, end);
        self.transport.play_cursor = to;
        if self.playback.is_playing() {
            match self.play_from(to) {
                Ok(Some(start)) => self.transport.play_cursor = start,
                Ok(None) => {}
                Err(e) => tracing::warn!("Playback: {e:#}"),
            }
        }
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

        let audibility = self.audibility();
        let mut tracks = Vec::new();
        for (id, buffer, role, group) in self.playing_tracks() {
            let Some(track) = self.tracks.get_track(id) else {
                continue;
            };
            tracks.push(TrackInput {
                buffer,
                role,
                offset: track.single.sample_ix_offset.round() as i64,
                group,
                key: track_key(id),
                audible: audibility.heard(track),
                mono: self.user_config.playback.all_mono || track.mono,
                gain_db: track.gain_db,
            });
        }
        (!tracks.is_empty()).then_some(PlayRequest {
            sample_rate,
            tracks,
        })
    }
}

impl Model {
    /// The tracks that play, in track order, with their buffer, role and group (see
    /// [`TrackInput::group`]). Padding channels are left out.
    fn playing_tracks(&self) -> Vec<(TrackId, Arc<BufferE>, Option<Id>, usize)> {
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
            tracks.push((id, buffer, role, group));
        }
        tracks
    }

    /// Where a track plays with the current settings: on the open stream's outputs, else on the
    /// outputs the next play opens (the chosen channel count, or stereo). `None` when the track
    /// does not play (e.g. a padding channel).
    pub fn track_routing(&self, track_id: TrackId) -> Option<TrackRouting> {
        let tracks = self.playing_tracks();
        let input = tracks.iter().position(|(id, ..)| *id == track_id)?;
        let config = &self.user_config.playback;
        let stream_outputs = self.playback.stream_nr_outputs();
        let nr_outputs =
            stream_outputs.unwrap_or_else(|| config.output.channels.map_or(2, usize::from));
        let (output_roles, _) = config.output.output_roles(nr_outputs);
        let roles: Vec<(Option<Id>, usize)> = tracks
            .iter()
            .map(|&(_, _, role, group)| (role, group))
            .collect();
        let routing = crate::playback::routing(&roles, &output_roles, &config.downmix());
        let mono = self.is_track_mono(track_id);
        let wires = if mono {
            &routing.mono_wires
        } else {
            &routing.wires
        };
        Some(TrackRouting {
            role: routing.roles[input],
            mono,
            outputs: wires
                .iter()
                .filter(|wire| wire.input == input)
                .map(|wire| (wire.output, routing.output_roles[wire.output], wire.gain))
                .collect(),
            nr_outputs,
            stream_open: stream_outputs.is_some(),
            fallback: routing.fallback,
        })
    }
}

impl Model {
    /// Output count the downmix is for: the open stream's, else what the next play opens (the
    /// chosen channel count, or stereo); and whether a stream is open.
    fn downmix_nr_outputs(&self) -> (usize, bool) {
        let config = &self.user_config.playback;
        match self.playback.stream_nr_outputs() {
            Some(nr_outputs) => (nr_outputs, true),
            None => (config.output.channels.map_or(2, usize::from), false),
        }
    }

    /// The downmix matrix for the current output layout, as the editor shows it. Rows: the roles
    /// the open tracks play as, plus M (any track can play as mono); with `all_roles` every role.
    pub fn downmix_matrix(&self, all_roles: bool) -> DownmixMatrix {
        use strum::IntoEnumIterator;

        use crate::playback::downmix::DownmixEngine;
        let config = &self.user_config.playback;
        let (nr_outputs, stream_open) = self.downmix_nr_outputs();
        let (output_roles, _) = config.output.output_roles(nr_outputs);
        let (routed, fallback) = crate::playback::output_labels::downmix_outputs(&output_roles);
        let outputs: Vec<(usize, Id)> = routed
            .iter()
            .enumerate()
            .filter_map(|(index, role)| Some((index, (*role)?)))
            .collect();
        let output_ids: Vec<Id> = outputs.iter().map(|&(_, role)| role).collect();
        let rows: Vec<Id> = if all_roles {
            Id::iter().collect()
        } else {
            let tracks: Vec<(Option<Id>, usize)> = self
                .playing_tracks()
                .iter()
                .map(|&(_, _, role, group)| (role, group))
                .collect();
            let routing = crate::playback::routing(&tracks, &output_roles, &config.downmix());
            let mut rows = routing.roles;
            rows.push(Id::Mono);
            rows.sort_by_key(|&id| id as u32);
            rows.dedup();
            rows
        };
        let downmix = config.downmix();
        let defaults = downmix.defaults.plan(&rows, &output_ids);
        let current = downmix.plan(&rows, &output_ids);
        let gain = |plan: &crate::playback::downmix::DownmixPlan, from: Id, to: Id| {
            plan.wires
                .iter()
                .find(|w| w.from == from && w.to == to)
                .map(|w| w.gain)
        };
        let cells = rows
            .iter()
            .map(|&from| {
                output_ids
                    .iter()
                    .map(|&to| DownmixCell {
                        default: gain(&defaults, from, to),
                        gain: gain(&current, from, to),
                        overridden: downmix.overrides.get(&output_ids, from, to).is_some(),
                    })
                    .collect()
            })
            .collect();
        DownmixMatrix {
            outputs,
            rows,
            cells,
            nr_outputs,
            stream_open,
            fallback,
        }
    }

    /// Change how input role `from_role` plays on output role `to_role` in the current layout's
    /// downmix: a gain in dB, `None` for not connected. A value equal to the default removes
    /// the change, so only real changes are kept.
    pub fn set_downmix_cell(&mut self, from_role: Id, to_role: Id, db: Option<f32>) {
        use crate::playback::downmix::DownmixEngine;
        let outputs = self.downmix_matrix(false).output_ids();
        // A default depends only on its role and the output layout.
        let default = self
            .user_config
            .playback
            .downmix()
            .defaults
            .plan(&[from_role], &outputs)
            .wires
            .iter()
            .find(|w| w.to == to_role)
            .map(|w| w.gain);
        let overrides = &mut self.user_config.playback.downmix_overrides;
        let same = match (db, default) {
            (None, None) => true,
            (Some(db), Some(gain)) => {
                (db - crate::audio::db::gain_to_db(gain)).abs() < DOWNMIX_DB_STEP / 2.0
            }
            _ => false,
        };
        if same {
            overrides.reset(&outputs, from_role, to_role);
        } else {
            overrides.set(
                &outputs,
                from_role,
                to_role,
                db.unwrap_or(f32::NEG_INFINITY),
            );
        }
    }

    /// Back to the default for how input role `from_role` plays on output role `to_role` in
    /// the current layout.
    pub fn reset_downmix_cell(&mut self, from_role: Id, to_role: Id) {
        let outputs = self.downmix_matrix(false).output_ids();
        self.user_config
            .playback
            .downmix_overrides
            .reset(&outputs, from_role, to_role);
    }

    /// Back to the defaults for the whole current layout.
    pub fn reset_downmix_layout(&mut self) {
        let outputs = self.downmix_matrix(false).output_ids();
        self.user_config
            .playback
            .downmix_overrides
            .reset_layout(&outputs);
    }
}

/// Resolution of downmix gains in the editor, in dB.
pub const DOWNMIX_DB_STEP: f32 = 0.1;

/// The downmix matrix for one output layout, see [`Model::downmix_matrix`].
#[derive(Debug, Clone, PartialEq)]
pub struct DownmixMatrix {
    /// Columns: device output index and its role, in output order.
    pub outputs: Vec<(usize, Id)>,
    /// Input roles, in channel id order.
    pub rows: Vec<Id>,
    /// `cells[row][column]`.
    pub cells: Vec<Vec<DownmixCell>>,
    pub nr_outputs: usize,
    /// `false`: no stream is open; the layout is that of the outputs the next play opens.
    pub stream_open: bool,
    /// No outputs are labelled L and R: the downmix plays on the first two.
    pub fallback: bool,
}

impl DownmixMatrix {
    /// The output roles, the layout the changes are kept for.
    pub fn output_ids(&self) -> Vec<Id> {
        self.outputs.iter().map(|&(_, role)| role).collect()
    }
}

/// One cell of the downmix matrix: linear gains, `None` for not connected.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DownmixCell {
    pub default: Option<f32>,
    pub gain: Option<f32>,
    /// The user changed this cell.
    pub overridden: bool,
}

/// Where one track plays, see [`Model::track_routing`].
#[derive(Debug, Clone, PartialEq)]
pub struct TrackRouting {
    /// The role it plays as (a track without a role resolved, e.g. to L or Mono).
    pub role: Id,
    /// Played as mono (its ◎ or the transport's Mono): `outputs` are the mono wires.
    pub mono: bool,
    /// Device output index, the role it plays there, and the linear gain.
    pub outputs: Vec<(usize, Option<Id>, f32)>,
    pub nr_outputs: usize,
    /// `false`: no stream is open; `outputs` are for the outputs the next play opens.
    pub stream_open: bool,
    /// No outputs are labelled L and R: the downmix plays on the first two.
    pub fallback: bool,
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
    use crate::{
        audio::Id,
        model::{
            Model,
            groups::GroupId,
            track::{FlagScope, TrackFlag},
        },
        wav,
    };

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

    fn write_wav(name: &str, channels: u16) -> std::path::PathBuf {
        write_wav_frames(name, channels, 1)
    }

    fn write_wav_frames(name: &str, channels: u16, frames: usize) -> std::path::PathBuf {
        let dir = std::path::PathBuf::from("target/test_output/playback");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let spec = hound::WavSpec {
            channels,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for _ in 0..channels as usize * frames {
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
        path
    }

    /// A model with a stereo file (tracks 0, 1) and a mono file (track 2).
    /// Files are named after `test`, so tests running in parallel do not share them.
    fn three_tracks(test: &str) -> (Model, Vec<crate::model::track::TrackId>) {
        let mut model = Model::default();
        model
            .load_wav(&wav::ReadConfig::new(write_wav(
                &format!("{test}-stereo.wav"),
                2,
            )))
            .unwrap();
        model
            .load_wav(&wav::ReadConfig::new(write_wav(
                &format!("{test}-mono.wav"),
                1,
            )))
            .unwrap();
        let ids = model.tracks.tracks_order.clone();
        assert_eq!(ids.len(), 3);
        (model, ids)
    }

    fn heard(model: &Model, ids: &[crate::model::track::TrackId]) -> Vec<bool> {
        ids.iter().map(|&id| model.is_track_audible(id)).collect()
    }

    #[test]
    fn seek_moves_the_play_cursor_within_the_files() {
        use crate::playback::{SeekStep, SeekUnit};
        let mut model = Model::default();
        model
            .load_wav(&wav::ReadConfig::new(write_wav_frames(
                "seek_moves_the_play_cursor_within_the_files.wav",
                1,
                100,
            )))
            .unwrap();
        let rate = f64::from(model.tracks.reference_sample_rate().unwrap());
        let end = model.play_request().unwrap().end_seconds();
        model.user_config.playback.seek_step = SeekStep {
            amount: 10.0,
            unit: SeekUnit::Samples,
        };
        model.user_config.playback.seek_step_other = SeekStep {
            amount: 100.0,
            unit: SeekUnit::Percent,
        };
        model.seek(true, false);
        assert_eq!(model.transport.play_cursor, 10.0 / rate);
        model.seek(false, false);
        model.seek(false, false);
        assert_eq!(model.transport.play_cursor, 0.0, "not before 0");
        model.seek(true, true);
        assert_eq!(model.transport.play_cursor, end, "not past the end");
        // A click before 0 puts the play cursor at 0.
        model.set_play_cursor(-1.0);
        assert_eq!(model.transport.play_cursor, 0.0);
    }

    #[test]
    fn track_routing_shows_the_downmix_of_each_track() {
        use crate::audio::Id;
        let (mut model, ids) = three_tracks("track_routing_shows_the_downmix_of_each_track");
        // Two tracks of a file without roles play as L and R; a mono file on both outputs.
        let left = model.track_routing(ids[0]).unwrap();
        assert_eq!(left.role, Id::Left);
        assert_eq!(left.outputs, [(0, Some(Id::Left), 1.0)]);
        assert_eq!(
            (left.nr_outputs, left.stream_open, left.fallback),
            (2, false, false)
        );
        assert_eq!(
            model.track_routing(ids[1]).unwrap().outputs,
            [(1, Some(Id::Right), 1.0)]
        );
        let mono = model.track_routing(ids[2]).unwrap();
        assert_eq!(mono.role, Id::Mono);
        assert_eq!(
            mono.outputs,
            [(0, Some(Id::Left), 1.0), (1, Some(Id::Right), 1.0)]
        );
        // Played as mono: the mono wires.
        model.toggle_flag(TrackFlag::Mono, ids[0], FlagScope::Track, false);
        let left = model.track_routing(ids[0]).unwrap();
        assert!(left.mono);
        assert_eq!(left.outputs.len(), 2);
    }

    #[test]
    fn downmix_matrix_shows_the_playing_roles_and_keeps_only_real_changes() {
        use crate::audio::Id;
        let (mut model, ids) =
            three_tracks("downmix_matrix_shows_the_playing_roles_and_keeps_only_real_changes");
        let matrix = model.downmix_matrix(false);
        assert_eq!(matrix.rows, [Id::Left, Id::Right, Id::Mono]);
        assert_eq!(matrix.outputs, [(0, Id::Left), (1, Id::Right)]);
        assert_eq!(
            matrix.cells[0][0],
            super::DownmixCell {
                default: Some(1.0),
                gain: Some(1.0),
                overridden: false
            }
        );
        assert_eq!(matrix.cells[0][1].gain, None, "L does not play on R");
        assert_eq!(model.downmix_matrix(true).rows.len(), 31, "every role");

        // The default value keeps nothing; a change shows and routes.
        model.set_downmix_cell(Id::Left, Id::Left, Some(0.0));
        model.set_downmix_cell(Id::Left, Id::Right, None);
        assert_eq!(
            model.user_config.playback.downmix_overrides,
            Default::default()
        );
        model.set_downmix_cell(Id::Left, Id::Right, Some(-6.0));
        let cell = model.downmix_matrix(false).cells[0][1];
        assert!(cell.overridden);
        assert!((cell.gain.unwrap() - 0.501).abs() < 1e-3);
        assert_eq!(model.track_routing(ids[0]).unwrap().outputs.len(), 2);

        model.reset_downmix_cell(Id::Left, Id::Right);
        assert!(!model.downmix_matrix(false).cells[0][1].overridden);
        model.set_downmix_cell(Id::Mono, Id::Left, None);
        model.reset_downmix_layout();
        assert_eq!(
            model.user_config.playback.downmix_overrides,
            Default::default()
        );
    }

    #[test]
    fn solo_wins_over_mute_and_hidden_tracks_are_silent() {
        let (mut model, ids) = three_tracks("solo_wins_over_mute_and_hidden_tracks_are_silent");
        assert_eq!(heard(&model, &ids), [true, true, true]);
        model.toggle_flag(TrackFlag::Mute, ids[0], FlagScope::Track, false);
        assert_eq!(heard(&model, &ids), [false, true, true]);
        model.toggle_flag(TrackFlag::Solo, ids[0], FlagScope::Track, false);
        assert_eq!(heard(&model, &ids), [true, false, false], "solo wins");
        // A hidden solo does not count, and hidden tracks are silent.
        model.tracks.set_track_visibility(ids[0], false);
        assert_eq!(heard(&model, &ids), [false, true, true]);
        model.tracks.set_track_visibility(ids[2], false);
        assert_eq!(heard(&model, &ids), [false, true, false]);
        // Ctrl on M: mute only this one.
        model.toggle_flag(TrackFlag::Mute, ids[1], FlagScope::Track, true);
        let mutes: Vec<bool> = ids
            .iter()
            .map(|&id| model.tracks.get_track(id).unwrap().mute)
            .collect();
        assert_eq!(mutes, [false, true, false]);
        model.toggle_flag(TrackFlag::Mute, ids[1], FlagScope::Track, true);
        assert!(model.tracks.tracks.values().all(|t| !t.mute), "again: off");
    }

    #[test]
    fn shift_applies_to_the_group_and_ctrl_solo_is_exclusive() {
        let (mut model, ids) =
            three_tracks("shift_applies_to_the_group_and_ctrl_solo_is_exclusive");
        model.toggle_flag(TrackFlag::Mute, ids[1], FlagScope::Group, false);
        assert_eq!(heard(&model, &ids), [false, false, true]);
        model.toggle_flag(TrackFlag::Mute, ids[0], FlagScope::Group, false);
        assert_eq!(heard(&model, &ids), [true, true, true]);
        model.toggle_flag(TrackFlag::Solo, ids[2], FlagScope::Track, false);
        model.toggle_flag(TrackFlag::Solo, ids[0], FlagScope::Group, true);
        let solos: Vec<bool> = ids
            .iter()
            .map(|&id| model.tracks.get_track(id).unwrap().solo)
            .collect();
        assert_eq!(solos, [true, true, false], "exclusive: only the file");
        model.toggle_flag(TrackFlag::Solo, ids[0], FlagScope::Group, true);
        assert!(model.tracks.tracks.values().all(|t| !t.solo), "again: off");
        // The play request carries audibility.
        model.toggle_flag(TrackFlag::Mute, ids[2], FlagScope::Track, false);
        let request = model.play_request().unwrap();
        let audible: Vec<bool> = request.tracks.iter().map(|t| t.audible).collect();
        assert_eq!(audible, [true, true, false]);
    }

    #[test]
    fn every_track_is_in_one_group_and_fileless_tracks_are_in_other() {
        let (mut model, ids) =
            three_tracks("every_track_is_in_one_group_and_fileless_tracks_are_in_other");
        let files = model.files.order().to_vec();
        assert_eq!(
            model.groups(),
            [GroupId::File(files[0]), GroupId::File(files[1])],
            "Other is left out while empty"
        );
        assert_eq!(model.group_track_ids(GroupId::File(files[0])), ids[..2]);

        // A track without a file, as a diff track is.
        let buffer = crate::model::test_support::add_buffer(&mut model);
        let config = model.user_config.track.clone();
        let other = model
            .tracks
            .add_track_to_end(buffer, 48_000, &config)
            .unwrap();
        assert_eq!(model.group_of(other), GroupId::Other);
        assert_eq!(model.groups().last(), Some(&GroupId::Other));

        // File scope on a fileless track falls back to its group.
        model.toggle_flag(TrackFlag::Mute, other, FlagScope::File, false);
        assert!(model.tracks.get_track(other).unwrap().mute);
        model.toggle_flag(TrackFlag::Mute, ids[0], FlagScope::File, false);
        assert_eq!(heard(&model, &ids), [false, false, true]);
    }

    #[test]
    fn ab_hears_one_side_and_only_its_solos_count() {
        use crate::playback::AbSide;
        let (mut model, ids) = three_tracks("ab_hears_one_side_and_only_its_solos_count");
        // Off: A/B changes nothing.
        assert_eq!(heard(&model, &ids), [true, true, true]);

        // First switch on: the stereo file goes on A, the mono file on B.
        model.toggle_ab();
        assert_eq!(model.transport.ab, Some(AbSide::A));
        let sides: Vec<_> = ids
            .iter()
            .map(|&id| model.tracks.get_track(id).unwrap().ab)
            .collect();
        assert_eq!(sides, [Some(AbSide::A), Some(AbSide::A), Some(AbSide::B)]);
        assert_eq!(heard(&model, &ids), [true, true, false]);
        model.toggle_ab();
        assert_eq!(heard(&model, &ids), [false, false, true]);

        // A solo on A has no effect while B plays, and works again on A.
        model.toggle_flag(TrackFlag::Solo, ids[0], FlagScope::Track, false);
        assert_eq!(heard(&model, &ids), [false, false, true]);
        model.toggle_ab();
        assert_eq!(heard(&model, &ids), [true, false, false]);

        // A track on neither side is silent while A/B is on, and heard again when it is off.
        model.toggle_flag(TrackFlag::Solo, ids[0], FlagScope::Track, false);
        model.set_track_ab(ids[1], FlagScope::Track, None);
        assert_eq!(heard(&model, &ids), [true, false, false]);
        model.set_ab(None);
        assert_eq!(heard(&model, &ids), [true, true, true]);

        // Switching on again keeps the assignments.
        model.set_ab(Some(AbSide::B));
        assert_eq!(model.tracks.get_track(ids[1]).unwrap().ab, None);
        assert_eq!(heard(&model, &ids), [false, false, true]);
    }

    #[test]
    fn trim_applies_to_the_scope_and_reaches_the_play_request() {
        let (mut model, ids) =
            three_tracks("trim_applies_to_the_scope_and_reaches_the_play_request");
        model.set_track_gain(ids[0], FlagScope::File, -6.0);
        model.set_track_gain(ids[2], FlagScope::Track, 100.0);
        let request = model.play_request().unwrap();
        let gains: Vec<f32> = request.tracks.iter().map(|t| t.gain_db).collect();
        assert_eq!(gains, [-6.0, -6.0, crate::playback::Playback::MAX_GAIN_DB]);
    }

    #[test]
    fn shortcuts_toggle_the_selected_tracks_else_the_last_clicked() {
        use crate::model::track_selection::TrackSelectionMode;
        let (mut model, ids) =
            three_tracks("shortcuts_toggle_the_selected_tracks_else_the_last_clicked");
        let order = model.tracks.tracks_order.clone();
        model
            .tracks
            .track_selection
            .apply(ids[0], TrackSelectionMode::Replace, &order);
        model
            .tracks
            .track_selection
            .apply(ids[2], TrackSelectionMode::Toggle, &order);
        model.tracks.get_track_mut(ids[0]).unwrap().mute = true;
        // One of them is unmuted: mute both.
        model.toggle_selected(TrackFlag::Mute);
        assert_eq!(heard(&model, &ids), [false, true, false]);
        model.toggle_selected(TrackFlag::Mute);
        assert_eq!(heard(&model, &ids), [true, true, true]);
    }

    #[test]
    fn mono_per_track_per_file_all_and_globally() {
        let (mut model, ids) = three_tracks("mono_per_track_per_file_all_and_globally");
        let mono = |model: &Model| -> Vec<bool> {
            ids.iter().map(|&id| model.is_track_mono(id)).collect()
        };
        model.toggle_flag(TrackFlag::Mono, ids[2], FlagScope::Track, false);
        assert_eq!(mono(&model), [false, false, true]);
        model.toggle_flag(TrackFlag::Mono, ids[0], FlagScope::Group, false);
        assert_eq!(mono(&model), [true, true, true]);
        model.toggle_flag(TrackFlag::Mono, ids[0], FlagScope::Track, true);
        assert_eq!(mono(&model), [true, false, false], "Ctrl: only this");
        model.user_config.playback.all_mono = true;
        assert_eq!(mono(&model), [true, true, true]);
        let request = model.play_request().unwrap();
        assert!(request.tracks.iter().all(|t| t.mono));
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
