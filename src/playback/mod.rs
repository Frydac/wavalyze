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
mod output;
mod resample;

use std::sync::Arc;

use anyhow::Result;

use self::{
    downmix::{DownmixEngine, MonoTarget, STEREO_OUTPUTS, StereoDownmix, bind, resolve_roles},
    mixer::{Mixer, Source, output_gains_for_input},
};
use crate::audio::{Id, buffer::BufferE, sample::Ix};

/// User settings for playback, stored with the app config.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct PlaybackConfig {
    /// Fade at start, stop and seek, to avoid clicks. 0 switches instantly.
    pub fade_ms: f32,
    /// Where mono tracks (and tracks without a role) play.
    pub mono: MonoTarget,
    /// Page the view along when the playhead leaves it.
    pub follow_playhead: bool,
}

impl Default for PlaybackConfig {
    fn default() -> Self {
        Self {
            fade_ms: 5.0,
            mono: MonoTarget::default(),
            follow_playhead: true,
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
}

/// What to play: tracks of one or more sources. `sample_rate` is the rate to open the device
/// at (the clicked track's); tracks at other rates are resampled.
#[derive(Debug, Clone)]
pub struct PlayRequest {
    pub sample_rate: u32,
    pub tracks: Vec<TrackInput>,
}

/// Build the mixer for a request: default stereo downmix onto the first two of `nr_outputs`.
/// Tracks whose buffer rate differs from `device_rate` are resampled, one resampler per group.
pub fn build_mixer(
    request: &PlayRequest,
    nr_outputs: usize,
    mono: MonoTarget,
    device_rate: u32,
) -> Result<Mixer> {
    let mut roles = vec![Id::Mono; request.tracks.len()];
    let mut groups: Vec<usize> = request.tracks.iter().map(|t| t.group).collect();
    groups.sort_unstable();
    groups.dedup();
    for group in groups {
        let members: Vec<usize> = (0..request.tracks.len())
            .filter(|&i| request.tracks[i].group == group)
            .collect();
        let group_roles: Vec<Option<Id>> =
            members.iter().map(|&i| request.tracks[i].role).collect();
        for (&i, role) in members.iter().zip(resolve_roles(&group_roles)) {
            roles[i] = role;
        }
    }
    // NOTE: outputs beyond L/R get roles once devices can be labelled (plan step 11).
    let plan = StereoDownmix { mono }.plan(&roles, &STEREO_OUTPUTS);
    let wires = bind(&plan, &roles, &STEREO_OUTPUTS);
    let mut mixer = Mixer::new(nr_outputs);
    for (input, track) in request.tracks.iter().enumerate() {
        let mut source = Source::new(track.buffer.clone(), output_gains_for_input(&wires, input));
        source.offset = track.offset;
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

/// Nearest output frame for a timeline time; negative times start at 0.
#[cfg(not(target_arch = "wasm32"))]
fn seconds_to_frame(seconds: f64, sample_rate: u32) -> Ix {
    (seconds * f64::from(sample_rate)).round().max(0.0) as Ix
}

/// Owns the audio output streams. Dropping a stream stops it.
#[derive(Debug, Default)]
pub struct Playback {
    #[cfg(not(target_arch = "wasm32"))]
    test_tone: Option<output::TestTone>,
    #[cfg(not(target_arch = "wasm32"))]
    active: Option<Active>,
    /// Copied from the user config by the model before each play.
    pub config: PlaybackConfig,
    /// Repeat the region (or everything when there is none). Not saved.
    pub looping: bool,
}

/// An open stream and the engine driving it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct Active {
    stream: output::OutputStream,
    engine: engine::Engine,
    /// Sample rate the stream was opened for (the device may differ, see `exact_rate`).
    wanted_rate: u32,
    end: Ix,
    /// Region and loop flag last sent to the engine.
    region: (Option<engine::Region>, bool),
}

impl Playback {
    pub fn is_test_tone_playing(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.test_tone.is_some();
        #[cfg(target_arch = "wasm32")]
        return false;
    }

    /// Start or stop a quiet 440 Hz sine on the default output device.
    pub fn set_test_tone(&mut self, on: bool) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.test_tone = if on {
                Some(output::TestTone::start()?)
            } else {
                None
            };
            Ok(())
        }
        #[cfg(target_arch = "wasm32")]
        {
            anyhow::ensure!(!on, "playback is not supported in the web build yet");
            Ok(())
        }
    }

    pub fn is_playing(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.active.as_ref().is_some_and(|a| a.engine.is_playing());
        #[cfg(target_arch = "wasm32")]
        return false;
    }

    /// Playhead on the timeline, while a stream is open.
    pub fn position(&self) -> Option<Ix> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.active.as_ref().map(|a| a.engine.position());
        #[cfg(target_arch = "wasm32")]
        return None;
    }

    /// Playhead in seconds on the timeline, while a stream is open.
    pub fn position_seconds(&self) -> Option<f64> {
        #[cfg(not(target_arch = "wasm32"))]
        return self
            .active
            .as_ref()
            .map(|a| a.engine.position() as f64 / f64::from(a.stream.sample_rate));
        #[cfg(target_arch = "wasm32")]
        return None;
    }

    /// Move the playhead while playing (with a fade). Does nothing when not playing.
    pub fn seek_seconds(&mut self, seconds: f64) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &mut self.active
            && active.engine.is_playing()
        {
            let frame = seconds_to_frame(seconds, active.stream.sample_rate);
            if frame < active.end {
                active.engine.send(engine::Command::Seek(frame))?;
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = seconds;
        Ok(())
    }

    /// Update the region (timeline seconds) and loop flag of the running playback; sends only
    /// changes, so it can be called every frame.
    pub fn update_region(&mut self, region: Option<std::ops::Range<f64>>) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &mut self.active {
            let rate = active.stream.sample_rate;
            let region = region.map(|r| engine::Region {
                start: seconds_to_frame(r.start, rate),
                end: seconds_to_frame(r.end, rate),
            });
            if active.region != (region, self.looping) {
                active.region = (region, self.looping);
                active.engine.send(engine::Command::SetRegion {
                    region,
                    looping: self.looping,
                })?;
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = region;
        Ok(())
    }

    pub fn pause(&mut self) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = &mut self.active {
            active.engine.send(engine::Command::Pause)?;
        }
        Ok(())
    }

    /// Play the request from `start_seconds` on the timeline, or from 0 when that is past the end.
    /// With a region (timeline seconds), playback stops at its end, or loops it when
    /// [`Self::looping`] is on.
    pub fn play(
        &mut self,
        request: PlayRequest,
        start_seconds: f64,
        region: Option<std::ops::Range<f64>>,
    ) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self
                .active
                .as_ref()
                .is_none_or(|a| a.wanted_rate != request.sample_rate)
            {
                // Drop the old stream first: some devices allow only one.
                self.active = None;
                let (engine, stream) = {
                    let mut engine = None;
                    let stream = output::OutputStream::open(request.sample_rate, |nr_outputs| {
                        let (e, callback) = engine::new(nr_outputs);
                        engine = Some(e);
                        callback
                    })?;
                    (engine.expect("open calls make_callback"), stream)
                };
                self.active = Some(Active {
                    stream,
                    engine,
                    wanted_rate: request.sample_rate,
                    end: 0,
                    region: (None, false),
                });
            }
            let active = self.active.as_mut().expect("stream opened above");
            let mixer = build_mixer(
                &request,
                active.stream.nr_outputs,
                self.config.mono,
                active.stream.sample_rate,
            )?;
            let fade_frames = self.config.fade_frames(active.stream.sample_rate);
            active
                .engine
                .send(engine::Command::SetFadeFrames(fade_frames))?;
            let end = mixer.end();
            let rate = active.stream.sample_rate;
            let region = region.map(|r| engine::Region {
                start: seconds_to_frame(r.start, rate),
                end: seconds_to_frame(r.end, rate),
            });
            let start = seconds_to_frame(start_seconds, rate);
            let start = match region {
                Some(r) if !(r.start..r.end).contains(&start) => r.start,
                Some(_) => start,
                None if start < end => start,
                None => 0,
            };
            active
                .engine
                .send(engine::Command::SetMixer(Box::new(mixer)))?;
            active.region = (region, self.looping);
            active.engine.send(engine::Command::SetRegion {
                region,
                looping: self.looping,
            })?;
            active.engine.send(engine::Command::Seek(start))?;
            active.engine.send(engine::Command::Play)?;
            active.end = end;
            Ok(())
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = request;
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
