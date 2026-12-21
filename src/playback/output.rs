//! Native audio output through `cpal`.

use std::f32::consts::TAU;

use anyhow::{Context, Result};
use cpal::{
    FromSample, SampleFormat, SizedSample, Stream, StreamConfig, SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use super::engine::Callback;

/// Requested device buffer duration. Smaller buffers underrun constantly on ALSA through
/// PipeWire (measured 2026-12-21: 512 frames at 48 kHz and 1024 at 96 kHz drop about half the
/// samples or more); about 21 ms (1024 frames at 48 kHz, 2048 at 96 kHz) runs clean, which
/// matches PipeWire's usual 1024-frame period at 48 kHz. Configurable in the settings window later.
const BUFFER_SECONDS: f64 = 0.021;

/// [`BUFFER_SECONDS`] in frames at `sample_rate`, rounded up to a power of two.
fn buffer_frames(sample_rate: u32) -> u32 {
    ((f64::from(sample_rate) * BUFFER_SECONDS).ceil() as u32).next_power_of_two()
}

const TEST_TONE_HZ: f32 = 440.0;
/// -20 dBFS: audible without being loud.
const TEST_TONE_GAIN: f32 = 0.1;

/// A running sine on the default output device. Stops when dropped.
pub struct TestTone {
    _stream: Stream,
    description: String,
}

impl std::fmt::Debug for TestTone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestTone")
            .field("description", &self.description)
            .finish_non_exhaustive()
    }
}

impl TestTone {
    pub fn start() -> Result<Self> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .context("no default audio output device")?;
        let supported = device
            .default_output_config()
            .context("querying the default output config")?;
        let sample_format = supported.sample_format();
        let config = stream_config(&supported);
        let description = format!(
            "{:?}, {} ch, {} Hz, {sample_format}, buffer {:?}",
            host.id(),
            config.channels,
            config.sample_rate,
            config.buffer_size,
        );
        tracing::info!("Test tone on default output device: {description}");

        let stream = match sample_format {
            SampleFormat::I16 => build_sine::<i16>(&device, config)?,
            SampleFormat::I32 => build_sine::<i32>(&device, config)?,
            SampleFormat::U16 => build_sine::<u16>(&device, config)?,
            SampleFormat::F32 => build_sine::<f32>(&device, config)?,
            SampleFormat::F64 => build_sine::<f64>(&device, config)?,
            other => anyhow::bail!("unsupported output sample format {other}"),
        };
        stream.play().context("starting the output stream")?;
        Ok(Self {
            _stream: stream,
            description,
        })
    }
}

fn build_sine<T>(device: &cpal::Device, config: StreamConfig) -> Result<Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let phase_step = TEST_TONE_HZ / config.sample_rate as f32;
    let mut phase = 0.0_f32;
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                for frame in data.chunks_mut(channels) {
                    let value = T::from_sample(TEST_TONE_GAIN * (phase * TAU).sin());
                    frame.fill(value);
                    phase = (phase + phase_step).fract();
                }
            },
            |err| tracing::warn!("Audio output stream error: {err}"),
            None,
        )
        .context("building the output stream")?;
    Ok(stream)
}

/// An open output stream on the default device, driven by an engine [`Callback`].
pub struct OutputStream {
    _stream: Stream,
    // NOTE: read once resampling (plan step 6) and the settings window (step 10) exist.
    #[allow(dead_code)]
    pub sample_rate: u32,
    pub nr_outputs: usize,
    /// Whether the device runs at the requested rate. Until resampling exists, a different
    /// rate plays at the wrong speed.
    #[allow(dead_code)]
    pub exact_rate: bool,
    description: String,
}

impl std::fmt::Debug for OutputStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputStream")
            .field("description", &self.description)
            .finish_non_exhaustive()
    }
}

impl OutputStream {
    /// Open the default output device, preferably at `wanted_rate` with two f32 channels.
    /// `make_callback` gets the device's channel count.
    pub fn open(wanted_rate: u32, make_callback: impl FnOnce(usize) -> Callback) -> Result<Self> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .context("no default audio output device")?;
        let (supported, exact_rate) = choose_config(&device, wanted_rate)?;
        let sample_format = supported.sample_format();
        let config = stream_config(&supported);
        let nr_outputs = usize::from(config.channels);
        let sample_rate = config.sample_rate;
        let description = format!(
            "{:?}, {nr_outputs} ch, {sample_rate} Hz, {sample_format}, buffer {:?}",
            host.id(),
            config.buffer_size,
        );
        if exact_rate {
            tracing::info!("Playback on default output device: {description}");
        } else {
            tracing::warn!(
                "Playback on default output device: {description}; the device does not support \
                 {wanted_rate} Hz, so playback runs at the wrong speed (no resampling yet)"
            );
        }

        let callback = make_callback(nr_outputs);
        let stream = match sample_format {
            SampleFormat::F32 => build_engine_stream_f32(&device, config, callback)?,
            SampleFormat::I16 => build_engine_stream::<i16>(&device, config, callback)?,
            SampleFormat::I32 => build_engine_stream::<i32>(&device, config, callback)?,
            SampleFormat::U16 => build_engine_stream::<u16>(&device, config, callback)?,
            SampleFormat::F64 => build_engine_stream::<f64>(&device, config, callback)?,
            other => anyhow::bail!("unsupported output sample format {other}"),
        };
        stream.play().context("starting the output stream")?;
        Ok(Self {
            _stream: stream,
            sample_rate,
            nr_outputs,
            exact_rate,
            description,
        })
    }
}

/// The stream config with a fixed buffer of [`buffer_frames`], kept within the device's range.
fn stream_config(supported: &SupportedStreamConfig) -> StreamConfig {
    let mut config: StreamConfig = (*supported).into();
    config.buffer_size = match supported.buffer_size() {
        cpal::SupportedBufferSize::Range { min, max } => {
            cpal::BufferSize::Fixed(buffer_frames(config.sample_rate).clamp(*min, *max))
        }
        cpal::SupportedBufferSize::Unknown => cpal::BufferSize::Default,
    };
    config
}

/// Prefer, in order: stereo f32 at the wanted rate, stereo at the wanted rate, any channel count
/// at the wanted rate, the device default. Returns whether the rate matches.
fn choose_config(device: &cpal::Device, wanted_rate: u32) -> Result<(SupportedStreamConfig, bool)> {
    let ranges: Vec<_> = device
        .supported_output_configs()
        .context("querying the supported output configs")?
        .filter(|range| {
            range.min_sample_rate() <= wanted_rate && wanted_rate <= range.max_sample_rate()
        })
        .collect();
    let preferences: [&dyn Fn(&cpal::SupportedStreamConfigRange) -> bool; 3] = [
        &|r| r.channels() == 2 && r.sample_format() == SampleFormat::F32,
        &|r| r.channels() == 2,
        &|r| r.channels() >= 1,
    ];
    for preferred in preferences {
        if let Some(range) = ranges.iter().find(|r| preferred(r)) {
            return Ok((range.with_sample_rate(wanted_rate), true));
        }
    }
    let default = device
        .default_output_config()
        .context("querying the default output config")?;
    let exact = default.sample_rate() == wanted_rate;
    Ok((default, exact))
}

fn build_engine_stream_f32(
    device: &cpal::Device,
    config: StreamConfig,
    mut callback: Callback,
) -> Result<Stream> {
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| callback.process(data),
            |err| tracing::warn!("Audio output stream error: {err}"),
            None,
        )
        .context("building the output stream")?;
    Ok(stream)
}

fn build_engine_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut callback: Callback,
) -> Result<Stream>
where
    T: SizedSample + FromSample<f32>,
{
    // Non-f32 devices render into a scratch block first. It grows only when the device asks for a
    // larger block than before, which is rare after the first callbacks.
    let mut scratch: Vec<f32> = Vec::with_capacity(8192);
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                scratch.resize(data.len(), 0.0);
                callback.process(&mut scratch);
                for (out, value) in data.iter_mut().zip(&scratch) {
                    *out = T::from_sample(*value);
                }
            },
            |err| tracing::warn!("Audio output stream error: {err}"),
            None,
        )
        .context("building the output stream")?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_is_about_21_ms_in_a_power_of_two() {
        assert_eq!(buffer_frames(44_100), 1024);
        assert_eq!(buffer_frames(48_000), 1024);
        assert_eq!(buffer_frames(96_000), 2048);
        assert_eq!(buffer_frames(192_000), 4096);
    }

    /// Needs a real output device; run with `cargo test test_tone_starts -- --ignored`.
    #[test]
    #[ignore = "needs an audio output device"]
    fn test_tone_starts_on_default_device() {
        let tone = TestTone::start().expect("test tone starts");
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(tone);
    }
}
