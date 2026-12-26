//! Audio playback.
//!
//! Native only for now, through `cpal`. Layers, from the model down:
//! - [`Playback`] (here): what the model calls; turns a [`PlayRequest`] into a mixer and controls
//!   the output stream.
//! - [`downmix`]: which input goes to which output (role-level plans, bound to index wires).
//! - [`mixer`]: applies the wires to track buffers, device-free.
//! - [`engine`]: lock-free link between the UI thread and the audio callback.
//! - `output` (native): the `cpal` streams.

pub mod downmix;
pub mod engine;
pub mod mixer;
#[cfg(not(target_arch = "wasm32"))]
pub mod output;
pub mod output_labels;
mod resample;
pub mod test_signal;

use std::{ops::Range, sync::Arc};

use anyhow::Result;

use self::{
    downmix::{
        DefaultDownmix, Downmix, DownmixEngine, DownmixOverrides, LfeDownmix, MonoTarget, bind,
        resolve_roles,
    },
    mixer::{Mixer, Source, output_gains_for_input},
};
use crate::audio::{Id, buffer::BufferE, sample::Ix};

/// User settings for playback, stored with the app config.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct PlaybackConfig {
    /// Fade at start, stop and seek, to avoid clicks. 0 switches instantly.
    pub fade_ms: f32,
    /// Where mono tracks (and tracks without a role) play.
    pub mono: MonoTarget,
    /// What the downmix does with LFE when the output has no LFE.
    pub lfe: LfeDownmix,
    /// The user's changes to the default downmix, per output layout.
    pub downmix_overrides: DownmixOverrides,
    /// Page the view along when the playhead leaves it.
    pub follow_playhead: bool,
    /// Pause moves the play cursor to where playback stopped, so play resumes there. Off (the
    /// default): the cursor stays where play started, so play/pause/play repeats the same part.
    pub pause_moves_cursor: bool,
    /// With loop off, playback started inside the selection stops at its end. Off: it plays on.
    pub stop_at_selection_end: bool,
    /// Play every track as mono (0 dB on L and R, or C), on top of the per-track switches.
    pub all_mono: bool,
    /// A click on a waveform while playing also moves the playhead there (playback goes on).
    /// Off: it only sets the play cursor, where the next play starts.
    pub click_jumps: bool,
    /// How far the seek keys move (Left / Right).
    pub seek_step: SeekStep,
    /// How far the seek keys with the other step move (Shift + Left / Right).
    pub seek_step_other: SeekStep,
    /// Which device to play on, and how.
    pub output: OutputConfig,
}

/// How far a seek key moves the play cursor (or the playhead while playing).
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct SeekStep {
    pub amount: f64,
    pub unit: SeekUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum SeekUnit {
    /// Percent of the length of all files (the timeline end).
    Percent,
    Seconds,
    /// Samples at the reference rate (the rate most visible tracks have).
    Samples,
}

impl SeekUnit {
    pub const ALL: [Self; 3] = [Self::Percent, Self::Seconds, Self::Samples];

    pub fn label(self) -> &'static str {
        match self {
            Self::Percent => "%",
            Self::Seconds => "s",
            Self::Samples => "samples",
        }
    }
}

impl SeekStep {
    /// The step in seconds, for a timeline ending at `end` with tracks at `sample_rate`.
    pub fn seconds(self, end: f64, sample_rate: u32) -> f64 {
        match self.unit {
            SeekUnit::Percent => self.amount / 100.0 * end,
            SeekUnit::Seconds => self.amount,
            SeekUnit::Samples => self.amount / f64::from(sample_rate.max(1)),
        }
    }
}

/// The output device and stream settings. `None` fields mean automatic.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct OutputConfig {
    /// Audio host (e.g. ALSA, CoreAudio, WASAPI); the system default when `None`.
    pub host: Option<String>,
    /// Device id as cpal writes it (e.g. `alsa:default`); the host default when `None`.
    pub device: Option<String>,
    pub sample_rate: OutputRate,
    /// Output channels to open; stereo when the device has it, when `None`.
    pub channels: Option<u16>,
    /// Device buffer in frames; the default when `None` (see `output::buffer_frames`).
    pub buffer_frames: Option<u32>,
    /// Speaker role of each output, per device (all devices, not only the chosen one).
    pub labels: output_labels::OutputLabels,
}

impl OutputConfig {
    /// Key of the chosen device in [`Self::labels`]: host and device as chosen, so "Default"
    /// is its own key.
    pub fn device_key(&self) -> String {
        format!(
            "{} | {}",
            self.host.as_deref().unwrap_or("default host"),
            self.device.as_deref().unwrap_or("default device")
        )
    }

    /// Whether `other` opens the same stream: everything but the labels.
    pub fn same_stream(&self, other: &Self) -> bool {
        Self {
            labels: Default::default(),
            ..self.clone()
        } == Self {
            labels: Default::default(),
            ..other.clone()
        }
    }

    /// Roles of the chosen device's `nr_outputs` outputs, and whether the user set them.
    pub fn output_roles(&self, nr_outputs: usize) -> (output_labels::OutputRoles, bool) {
        self.labels
            .roles(&self.device_key(), nr_outputs, self.channel_order())
    }

    /// Label output `index` of the chosen device (see [`output_labels::OutputLabels::set`]).
    pub fn set_label(&mut self, nr_outputs: usize, index: usize, role: Option<Id>) {
        let (key, order) = (self.device_key(), self.channel_order());
        self.labels.set(&key, nr_outputs, index, role, order);
    }

    /// The output order of the chosen host.
    pub fn channel_order(&self) -> output_labels::ChannelOrder {
        match &self.host {
            Some(host) => output_labels::ChannelOrder::for_host(host),
            #[cfg(not(target_arch = "wasm32"))]
            None => output_labels::ChannelOrder::for_host(output::default_host_name()),
            #[cfg(target_arch = "wasm32")]
            None => output_labels::ChannelOrder::Wav,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum OutputRate {
    /// The rate of the clicked track's file; files at other rates are resampled.
    #[default]
    FollowFile,
    /// Always this rate; files at other rates are resampled.
    Fixed(u32),
}

impl OutputRate {
    /// The rate to open the device at for a file at `file_rate`.
    pub fn for_file(self, file_rate: u32) -> u32 {
        match self {
            Self::FollowFile => file_rate,
            Self::Fixed(rate) => rate,
        }
    }
}

impl PlaybackConfig {
    /// The downmix these settings ask for: the defaults with the user's changes.
    pub fn downmix(&self) -> Downmix {
        Downmix {
            defaults: DefaultDownmix {
                mono: self.mono,
                lfe: self.lfe,
            },
            overrides: self.downmix_overrides.clone(),
        }
    }
}

impl Default for PlaybackConfig {
    fn default() -> Self {
        Self {
            fade_ms: 5.0,
            mono: MonoTarget::default(),
            follow_playhead: true,
            pause_moves_cursor: false,
            stop_at_selection_end: true,
            all_mono: false,
            click_jumps: false,
            seek_step: SeekStep {
                amount: 1.0,
                unit: SeekUnit::Seconds,
            },
            seek_step_other: SeekStep {
                amount: 10.0,
                unit: SeekUnit::Percent,
            },
            lfe: LfeDownmix::default(),
            output: OutputConfig::default(),
            downmix_overrides: DownmixOverrides::default(),
        }
    }
}

impl PlaybackConfig {
    pub const MAX_FADE_MS: f32 = 100.0;

    /// The fade length in frames at `sample_rate`.
    pub fn fade_frames(&self, sample_rate: u32) -> u32 {
        let ms = self.fade_ms.clamp(0.0, Self::MAX_FADE_MS);
        (f64::from(ms) * f64::from(sample_rate) / 1000.0).round() as u32
    }
}

/// One track to play.
#[derive(Debug, Clone)]
pub struct TrackInput {
    pub buffer: Arc<BufferE>,
    /// `None` when unknown, e.g. diff tracks.
    pub role: Option<Id>,
    /// Timeline index `n` reads buffer index `n + offset`.
    pub offset: Ix,
    /// Tracks with the same group come from one source (e.g. one file); roles are resolved per
    /// group, so two tracks of one file without roles play as L/R.
    pub group: usize,
    /// The caller's key for this track, to change its audibility while playing
    /// ([`Playback::set_audible`]).
    pub key: u64,
    /// Whether the track is heard (the model's mute, solo and visibility rule).
    pub audible: bool,
    /// Play as mono (0 dB on L and R, or C) whatever the role, instead of the downmix.
    pub mono: bool,
    /// The track's trim in dB; [`Playback::MIN_GAIN_DB`] is silent.
    pub gain_db: f32,
}

/// What to play: tracks of one or more sources. `sample_rate` is the rate to open the device
/// at (the clicked track's); tracks at other rates are resampled.
#[derive(Debug, Clone)]
pub struct PlayRequest {
    pub sample_rate: u32,
    pub tracks: Vec<TrackInput>,
}

impl PlayRequest {
    /// Timeline seconds where the last track ends.
    pub fn end_seconds(&self) -> f64 {
        self.tracks
            .iter()
            .map(|t| {
                (t.buffer.nr_samples() as f64 - t.offset as f64) / f64::from(t.buffer.sample_rate())
            })
            .fold(0.0, f64::max)
    }
}

/// Where the tracks of a request play: their resolved roles, their downmix wires and their wires
/// when played as mono, onto device output indices. Built by [`routing`].
#[derive(Debug, Clone, PartialEq)]
pub struct Routing {
    /// The role each track plays as (tracks without a role resolved, see [`resolve_roles`]).
    pub roles: Vec<Id>,
    pub wires: Vec<downmix::Wire>,
    pub mono_wires: Vec<downmix::Wire>,
    /// The role each device output plays in the downmix
    /// ([`output_labels::downmix_outputs`]).
    pub output_roles: output_labels::OutputRoles,
    /// `true`: L and R on the first two outputs, as no outputs are labelled L and R.
    pub fallback: bool,
}

/// The downmix ([`Downmix`]) of tracks given as (role, group) onto the labelled device
/// outputs (L and R on the first two when none are labelled L and R). Tracks of one group come from one source; roles are resolved per group.
/// `output_roles` has one entry per device output.
pub fn routing(
    tracks: &[(Option<Id>, usize)],
    output_roles: &[Option<Id>],
    downmix: &Downmix,
) -> Routing {
    let mut roles = vec![Id::Mono; tracks.len()];
    let mut groups: Vec<usize> = tracks.iter().map(|&(_, group)| group).collect();
    groups.sort_unstable();
    groups.dedup();
    for group in groups {
        let members: Vec<usize> = (0..tracks.len())
            .filter(|&i| tracks[i].1 == group)
            .collect();
        let group_roles: Vec<Option<Id>> = members.iter().map(|&i| tracks[i].0).collect();
        for (&i, role) in members.iter().zip(resolve_roles(&group_roles)) {
            roles[i] = role;
        }
    }
    // Bind onto the labelled outputs, then map back to device output indices.
    let (routed, fallback) = output_labels::downmix_outputs(output_roles);
    let labelled: Vec<(usize, Id)> = routed
        .iter()
        .enumerate()
        .filter_map(|(output, role)| Some((output, (*role)?)))
        .collect();
    let labelled_roles: Vec<Id> = labelled.iter().map(|(_, role)| *role).collect();
    let plan = downmix.plan(&roles, &labelled_roles);
    let mut wires = bind(&plan, &roles, &labelled_roles);
    // Every track also gets the wires of a mono track, for playing as mono.
    let mono_roles = vec![Id::Mono; tracks.len()];
    let mono_plan = downmix.plan(&mono_roles, &labelled_roles);
    let mut mono_wires = bind(&mono_plan, &mono_roles, &labelled_roles);
    for wire in wires.iter_mut().chain(&mut mono_wires) {
        wire.output = labelled[wire.output].0;
    }
    Routing {
        roles,
        wires,
        mono_wires,
        output_roles: routed,
        fallback,
    }
}

/// Build the mixer for a request, wired by [`routing`]. Tracks whose buffer rate differs from
/// `device_rate` are resampled, one resampler per group.
pub fn build_mixer(
    request: &PlayRequest,
    output_roles: &[Option<Id>],
    downmix: impl Into<Downmix>,
    device_rate: u32,
) -> Result<Mixer> {
    let nr_outputs = output_roles.len();
    let tracks: Vec<(Option<Id>, usize)> =
        request.tracks.iter().map(|t| (t.role, t.group)).collect();
    let Routing {
        wires, mono_wires, ..
    } = routing(&tracks, output_roles, &downmix.into());
    let mut mixer = Mixer::new(nr_outputs);
    for (input, track) in request.tracks.iter().enumerate() {
        let mut source = Source::new(track.buffer.clone(), output_gains_for_input(&wires, input));
        source.offset = track.offset;
        source.audible = track.audible;
        source.mono_outputs = output_gains_for_input(&mono_wires, input);
        source.mono = track.mono;
        source.gain = db_to_gain(track.gain_db);
        source.gain_target = source.gain;
        mixer.sources.push(source);
    }
    // One resampler per group and rate (a group normally has one rate: one file).
    let mut resampled: Vec<(usize, u32, Vec<usize>)> = Vec::new();
    for (ix, track) in request.tracks.iter().enumerate() {
        let rate = track.buffer.sample_rate();
        if rate == device_rate {
            continue;
        }
        match resampled
            .iter_mut()
            .find(|(group, r, _)| *group == track.group && *r == rate)
        {
            Some((_, _, members)) => members.push(ix),
            None => resampled.push((track.group, rate, vec![ix])),
        }
    }
    for (_, rate, members) in resampled {
        mixer.add_resampled_group(rate, device_rate, members)?;
    }
    Ok(mixer)
}

/// dB to linear gain; at [`Playback::MIN_GAIN_DB`] it is silent.
fn db_to_gain(db: f32) -> f32 {
    if db <= Playback::MIN_GAIN_DB {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg(not(target_arch = "wasm32"))]
fn to_region(seconds: Range<f64>, sample_rate: u32) -> engine::Region {
    engine::Region {
        start: seconds_to_frame(seconds.start, sample_rate),
        end: seconds_to_frame(seconds.end, sample_rate),
    }
}

/// Nearest output frame for a timeline time; negative times start at 0.
#[cfg(not(target_arch = "wasm32"))]
fn seconds_to_frame(seconds: f64, sample_rate: u32) -> Ix {
    (seconds * f64::from(sample_rate)).round().max(0.0) as Ix
}

/// The region that plays: the loop region when looping (`None`: everything), else the selection
/// (`None`: to the end). The one place this rule lives; generic so it serves seconds and frames.
pub fn playing_region<R>(looping: bool, selection: Option<R>, loop_region: Option<R>) -> Option<R> {
    if looping { loop_region } else { selection }
}

/// Where play starts, given the play cursor: inside the region that plays it is the cursor, else
/// the region start; without a region the cursor, or 0 when it is past the end (`end` in
/// seconds). The model moves the play cursor to the result, so marker and playback agree.
pub fn start_position(cursor: f64, region: Option<&Range<f64>>, end: f64) -> f64 {
    match region {
        Some(region) if region.contains(&cursor) => cursor,
        Some(region) => region.start,
        None if cursor < end => cursor,
        None => 0.0,
    }
}

/// How a playing track sounds, see [`Playback::set_source_states`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourceState {
    pub audible: bool,
    pub mono: bool,
    /// Trim in dB.
    pub gain_db: f32,
}

/// Where and what to play: the transport state, owned by the model (one copy; the engine gets
/// what it needs per play). Times in timeline seconds. Not saved.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transport {
    /// The start marker: where play starts.
    pub play_cursor: f64,
    /// What loop repeats, set from the selection on purpose; `None` loops everything.
    pub loop_region: Option<Range<f64>>,
    pub looping: bool,
    /// A/B comparison: which side is heard; `None`: off, A/B changes nothing.
    pub ab: Option<AbSide>,
}

/// A side of an A/B comparison. Tracks are assigned to one side or to none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbSide {
    A,
    B,
}

impl AbSide {
    pub fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }

    /// The next assignment when clicking a track's tag: none -> A -> B -> none.
    pub fn cycle(side: Option<Self>) -> Option<Self> {
        match side {
            None => Some(Self::A),
            Some(Self::A) => Some(Self::B),
            Some(Self::B) => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
        }
    }
}

/// Owns the audio output streams. Dropping a stream stops it.
#[derive(Debug, Default)]
pub struct Playback {
    /// The test signal, when one plays; never at the same time as playback.
    #[cfg(not(target_arch = "wasm32"))]
    test_signal: Option<TestSignal>,
    #[cfg(not(target_arch = "wasm32"))]
    active: Option<Active>,
    /// Gain on all outputs in dB. Not saved. Set with [`Self::set_master_gain_db`].
    master_gain_db: f32,
    /// What went wrong with the output, for the UI: a failed play, or a stream that stopped
    /// (device gone or changed). Cleared by the next successful play.
    problem: Option<String>,
}

/// Pink noise on one output of the configured device, see [`Playback::set_test_output`].
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct TestSignal {
    stream: output::OutputStream,
    controls: Arc<test_signal::Controls>,
}

/// An open stream and the engine driving it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct Active {
    stream: output::OutputStream,
    engine: engine::Engine,
    /// Sample rate the stream was opened for (the device may differ, see `exact_rate`).
    wanted_rate: u32,
    /// What the engine's region is made of (regions in frames), kept so the loop and the
    /// selection setting can change while playing: the selection the play started in, the loop
    /// region, the loop flag and the "stop at selection end" setting.
    selection: Option<engine::Region>,
    loop_region: Option<engine::Region>,
    looping: bool,
    stop_at_selection_end: bool,
    /// For logging why playback stopped: whether the engine played last frame, and whether a
    /// stop is expected (the user paused).
    was_playing: bool,
    stop_expected: bool,
    /// Key and state of each mixer source, as sent to the engine.
    sources: Vec<(u64, SourceState)>,
    /// The downmix the mixer plays with, and what it routes: each source's (role, group) and
    /// each device output's role, so [`Playback::set_downmix`] can rewire the sources.
    downmix: Downmix,
    tracks: Vec<(Option<Id>, usize)>,
    output_roles: output_labels::OutputRoles,
}

#[cfg(not(target_arch = "wasm32"))]
impl Active {
    /// Send the region that plays: the loop region when looping, else the selection (when
    /// playback stops at its end).
    fn send_region(&mut self) -> Result<()> {
        let selection = self.selection.filter(|_| self.stop_at_selection_end);
        let region = playing_region(self.looping, selection, self.loop_region);
        self.engine.send(engine::Command::SetRegion {
            region,
            looping: self.looping,
        })
    }
}

impl Playback {
    pub const MIN_GAIN_DB: f32 = -60.0;
    pub const MAX_GAIN_DB: f32 = 12.0;

    /// The output (0-based) the test signal plays on, if it plays.
    pub fn test_output(&self) -> Option<usize> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.test_signal.as_ref().map(|t| t.controls.output());
        #[cfg(target_arch = "wasm32")]
        return None;
    }

    /// Play the test signal (pink noise at [`test_signal::LEVEL_DB`] times the master gain) on
    /// one output of the configured device, or stop it with `None`. Stops playback first: some
    /// devices allow only one stream.
    pub fn set_test_output(&mut self, output: Option<usize>, config: &OutputConfig) -> Result<()> {
        let result = self.set_test_output_inner(output, config);
        self.problem = result.as_ref().err().map(|e| format!("{e:#}"));
        result
    }

    fn set_test_output_inner(
        &mut self,
        output: Option<usize>,
        config: &OutputConfig,
    ) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(output) = output else {
                if self.test_signal.take().is_some() {
                    tracing::info!("Test signal stopped by the user");
                }
                return Ok(());
            };
            if let Some(active) = self.active.take()
                && active.engine.is_playing()
            {
                tracing::info!("Playback stopped: test signal started");
            }
            if let Some(test) = &self.test_signal
                && !test.stream.output.same_stream(config)
            {
                self.test_signal = None;
            }
            let gain = db_to_gain(self.master_gain_db);
            let test = match self.test_signal.take() {
                Some(test) => test,
                None => {
                    let controls = test_signal::Controls::new(output, gain);
                    let c = controls.clone();
                    let stream = output::OutputStream::open(
                        config,
                        config.sample_rate.for_file(48_000),
                        move |nr_outputs| test_signal::Render::new(nr_outputs, c),
                    )?;
                    TestSignal { stream, controls }
                }
            };
            let nr_outputs = test.stream.nr_outputs;
            anyhow::ensure!(
                output < nr_outputs,
                "Output {} is not open: the stream has {nr_outputs}",
                output + 1
            );
            test.controls.set_output(output);
            tracing::info!(
                "Test signal (pink noise, {} dBFS) on output {} of {}",
                test_signal::LEVEL_DB,
                output + 1,
                test.stream.description
            );
            self.test_signal = Some(test);
            Ok(())
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = config;
            anyhow::ensure!(
                output.is_none(),
                "playback is not supported in the web build yet"
            );
            Ok(())
        }
    }

    pub fn is_playing(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.active.as_ref().is_some_and(|a| a.engine.is_playing());
        #[cfg(target_arch = "wasm32")]
        return false;
    }

    /// Playhead in seconds on the timeline, while a stream is open.
    pub fn position_seconds(&self) -> Option<f64> {
        #[cfg(not(target_arch = "wasm32"))]
        return self
            .active
            .as_ref()
            .map(|a| a.engine.heard_position() as f64 / f64::from(a.stream.sample_rate));
        #[cfg(target_arch = "wasm32")]
        return None;
    }

    /// Give the running playback a new loop flag and loop region (timeline seconds; `None`
    /// loops everything). With loop off it goes back to the selection it started in.
    pub fn set_loop(&mut self, looping: bool, loop_region: Option<Range<f64>>) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &mut self.active {
            active.loop_region = loop_region.map(|r| to_region(r, active.stream.sample_rate));
            active.looping = looping;
            active.send_region()?;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (looping, loop_region);
        Ok(())
    }

    /// Set the playing tracks' state (heard or silent, mono or downmix, trim; ramped) by their key,
    /// see [`TrackInput::key`]. Sends only changes; call once per frame.
    pub fn set_source_states(&mut self, state: impl Fn(u64) -> SourceState) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &mut self.active {
            for (source, (key, sent)) in active.sources.iter_mut().enumerate() {
                let now = state(*key);
                // Marked sent only once queued: a full queue retries next frame.
                if now.audible != sent.audible {
                    active.engine.send(engine::Command::SetAudible {
                        source,
                        audible: now.audible,
                    })?;
                    sent.audible = now.audible;
                }
                if now.mono != sent.mono {
                    active.engine.send(engine::Command::SetMono {
                        source,
                        mono: now.mono,
                    })?;
                    sent.mono = now.mono;
                }
                if now.gain_db != sent.gain_db {
                    active.engine.send(engine::Command::SetGain {
                        source,
                        gain: db_to_gain(now.gain_db),
                    })?;
                    sent.gain_db = now.gain_db;
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = state;
        Ok(())
    }

    /// Apply the "stop at selection end" setting to the running playback, when it changed.
    /// Call once per frame.
    pub fn set_stop_at_selection_end(&mut self, on: bool) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &mut self.active
            && active.stop_at_selection_end != on
        {
            active.stop_at_selection_end = on;
            active.send_region()?;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = on;
        Ok(())
    }

    /// What the open stream plays on (device, channels, rate, buffer), if one is open.
    pub fn stream_description(&self) -> Option<&str> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.active.as_ref().map(|a| a.stream.description.as_str());
        #[cfg(target_arch = "wasm32")]
        return None;
    }

    /// Dropouts (buffer underruns) since the stream opened.
    pub fn xruns(&self) -> Option<u32> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.active.as_ref().map(|a| {
            a.stream
                .health
                .xruns
                .load(std::sync::atomic::Ordering::Relaxed)
        });
        #[cfg(target_arch = "wasm32")]
        return None;
    }

    /// Output channels of the open stream (playback or test signal).
    pub fn stream_nr_outputs(&self) -> Option<usize> {
        #[cfg(not(target_arch = "wasm32"))]
        return self
            .active
            .as_ref()
            .map(|a| a.stream.nr_outputs)
            .or_else(|| self.test_signal.as_ref().map(|t| t.stream.nr_outputs));
        #[cfg(target_arch = "wasm32")]
        return None;
    }

    /// Sample rate of the open stream.
    pub fn stream_sample_rate(&self) -> Option<u32> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.active.as_ref().map(|a| a.stream.sample_rate);
        #[cfg(target_arch = "wasm32")]
        return None;
    }

    /// Play on with `downmix`: the sources crossfade to its wires over the fade length, without
    /// a new mixer or a seek. Nothing happens without a stream.
    pub fn set_downmix(&mut self, downmix: Downmix) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &mut self.active {
            let Routing {
                wires, mono_wires, ..
            } = routing(&active.tracks, &active.output_roles, &downmix);
            let inputs = 0..active.tracks.len();
            let new_wires = mixer::Wires {
                outputs: inputs
                    .clone()
                    .map(|input| output_gains_for_input(&wires, input))
                    .collect(),
                mono_outputs: inputs
                    .map(|input| output_gains_for_input(&mono_wires, input))
                    .collect(),
            };
            active
                .engine
                .send(engine::Command::SetWires(Box::new(new_wires)))?;
            active.downmix = downmix;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = downmix;
        Ok(())
    }

    /// Whether a stream plays with another downmix than `downmix`.
    pub fn downmix_differs(&self, downmix: &Downmix) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.active.as_ref().is_some_and(|a| a.downmix != *downmix);
        #[cfg(target_arch = "wasm32")]
        {
            let _ = downmix;
            false
        }
    }

    /// Whether a stream is open with other output settings than `output`. Labels only matter
    /// for playback (they route it), not for the test signal.
    pub fn output_differs(&self, output: &OutputConfig) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self
            .active
            .as_ref()
            .is_some_and(|a| a.stream.output != *output)
            || self
                .test_signal
                .as_ref()
                .is_some_and(|t| !t.stream.output.same_stream(output));
        #[cfg(target_arch = "wasm32")]
        {
            let _ = output;
            false
        }
    }

    /// When the open stream stopped by itself (device gone or changed; the audio callback is
    /// already silent), close it and say why. Never reopens: the user presses play again.
    /// Returns whether it stopped. Call once per frame.
    pub fn close_if_stopped(&mut self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &self.active
            && let Some(reason) = active.stream.health.stopped()
        {
            let problem = format!("{reason} ({}); playback stopped", active.stream.device_name);
            tracing::warn!("{problem}; press play to start again");
            self.problem = Some(problem);
            self.active = None;
            return true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(test) = &self.test_signal
            && let Some(reason) = test.stream.health.stopped()
        {
            let problem = format!(
                "{reason} ({}); test signal stopped",
                test.stream.device_name
            );
            tracing::warn!("{problem}");
            self.problem = Some(problem);
            self.test_signal = None;
            return true;
        }
        false
    }

    /// What went wrong with the output, if anything; see the `problem` field.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Close the output streams (playback and test signal); the next play opens it again.
    pub fn close(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.active = None;
            if self.test_signal.take().is_some() {
                tracing::info!("Test signal stopped: output closed");
            }
        }
    }

    pub fn master_gain_db(&self) -> f32 {
        self.master_gain_db
    }

    /// Set the gain on all outputs; applies right away while playing (ramped).
    pub fn set_master_gain_db(&mut self, db: f32) -> Result<()> {
        self.master_gain_db = db.clamp(Self::MIN_GAIN_DB, Self::MAX_GAIN_DB);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(test) = &self.test_signal {
            test.controls
                .set_master_gain(db_to_gain(self.master_gain_db));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &mut self.active {
            active
                .engine
                .send(engine::Command::SetMasterGain(db_to_gain(
                    self.master_gain_db,
                )))?;
        }
        Ok(())
    }

    /// Highest output level in dBFS since the last [`Self::reset_peak`]; above 0 it clipped.
    /// `None` before any sound.
    pub fn peak_db(&self) -> Option<f32> {
        #[cfg(not(target_arch = "wasm32"))]
        return self
            .active
            .as_ref()
            .map(|a| a.engine.peak())
            .filter(|&peak| peak > 0.0)
            .map(|peak| 20.0 * peak.log10());
        #[cfg(target_arch = "wasm32")]
        return None;
    }

    pub fn reset_peak(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &self.active {
            active.engine.reset_peak();
        }
    }

    pub fn pause(&mut self) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &mut self.active {
            active.stop_expected = true;
            tracing::info!(
                "Playback paused by the user at {:.3} s",
                active.engine.position() as f64 / f64::from(active.stream.sample_rate)
            );
            active.engine.send(engine::Command::Pause)?;
        }
        Ok(())
    }

    /// Log when the engine stopped by itself (end of the selection or of the content), so every
    /// stop is traceable. Call once per frame.
    pub fn log_stops(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &mut self.active {
            let playing = active.engine.is_playing();
            if active.was_playing && !playing && !active.stop_expected {
                let at = active.engine.position() as f64 / f64::from(active.stream.sample_rate);
                let what = if !active.looping
                    && active.stop_at_selection_end
                    && active.selection.is_some()
                {
                    "end of the selection"
                } else {
                    "end of the content"
                };
                tracing::info!("Playback stopped at {at:.3} s: {what}");
            }
            active.was_playing = playing;
        }
    }

    /// Play the request from exactly `start_seconds` on the timeline (all times in seconds; the
    /// model chooses it with [`start_position`]). With loop off and a `selection`, playback stops
    /// at the selection end; with `looping` it repeats `loop_region`, or everything without one.
    pub fn play(
        &mut self,
        config: &PlaybackConfig,
        request: PlayRequest,
        start_seconds: f64,
        selection: Option<Range<f64>>,
        transport: &Transport,
    ) -> Result<()> {
        let result = self.play_inner(config, request, start_seconds, selection, transport);
        self.problem = match &result {
            Err(e) => Some(format!("{e:#}")),
            Ok(()) => None,
        };
        result
    }

    fn play_inner(
        &mut self,
        config: &PlaybackConfig,
        request: PlayRequest,
        start_seconds: f64,
        selection: Option<Range<f64>>,
        transport: &Transport,
    ) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.test_signal.take().is_some() {
                tracing::info!("Test signal stopped: playback started");
            }
            let looping = transport.looping;
            let wanted_rate = config.output.sample_rate.for_file(request.sample_rate);
            if self
                .active
                .as_ref()
                .is_none_or(|a| a.wanted_rate != wanted_rate || a.stream.output != config.output)
            {
                // Drop the old stream first: some devices allow only one.
                self.active = None;
                let (engine, stream) = {
                    let mut engine = None;
                    let stream =
                        output::OutputStream::open(&config.output, wanted_rate, |nr_outputs| {
                            let (e, callback) = engine::new(nr_outputs);
                            engine = Some(e);
                            callback
                        })?;
                    (engine.expect("open calls make_callback"), stream)
                };
                self.active = Some(Active {
                    stream,
                    engine,
                    wanted_rate,
                    selection: None,
                    loop_region: None,
                    looping,
                    stop_at_selection_end: config.stop_at_selection_end,
                    was_playing: false,
                    stop_expected: false,
                    sources: Vec::new(),
                    downmix: Downmix::default(),
                    tracks: Vec::new(),
                    output_roles: Vec::new(),
                });
            }
            let active = self.active.as_mut().expect("stream opened above");
            active
                .engine
                .send(engine::Command::SetMasterGain(db_to_gain(
                    self.master_gain_db,
                )))?;
            let (output_roles, _) = config.output.output_roles(active.stream.nr_outputs);
            active.downmix = config.downmix();
            active.tracks = request.tracks.iter().map(|t| (t.role, t.group)).collect();
            active.output_roles = output_roles.clone();
            let mixer = build_mixer(
                &request,
                &output_roles,
                active.downmix.clone(),
                active.stream.sample_rate,
            )?;
            let fade_frames = config.fade_frames(active.stream.sample_rate);
            active
                .engine
                .send(engine::Command::SetFadeFrames(fade_frames))?;
            let rate = active.stream.sample_rate;
            active.selection = selection.map(|r| to_region(r, rate));
            active.loop_region = transport.loop_region.clone().map(|r| to_region(r, rate));
            active.looping = looping;
            active.stop_at_selection_end = config.stop_at_selection_end;
            active.stop_expected = false;
            tracing::info!(
                "Playback started at {start_seconds:.3} s on {}",
                active.stream.description
            );
            // The model chose the start (see `start_position`); play exactly there.
            let start = seconds_to_frame(start_seconds, rate);
            active.sources = request
                .tracks
                .iter()
                .map(|t| {
                    let state = SourceState {
                        audible: t.audible,
                        mono: t.mono,
                        gain_db: t.gain_db,
                    };
                    (t.key, state)
                })
                .collect();
            active
                .engine
                .send(engine::Command::SetMixer(Box::new(mixer)))?;
            active.send_region()?;
            active.engine.send(engine::Command::Seek(start))?;
            active.engine.send(engine::Command::Play)?;
            Ok(())
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (config, request, start_seconds, selection, transport);
            anyhow::bail!("playback is not supported in the web build yet")
        }
    }

    /// Free mixers the audio thread has replaced. Call once per frame.
    pub fn collect_garbage(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &mut self.active {
            active.engine.collect_garbage();
        }
    }
}

#[cfg(test)]
#[path = "playback_tests.rs"]
mod tests;
