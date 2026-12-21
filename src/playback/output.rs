//! Native audio output through `cpal`.

use std::f32::consts::TAU;

use anyhow::{Context, Result};
use cpal::{
    FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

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
        let config: StreamConfig = supported.into();
        let description = format!(
            "{:?}, {} ch, {} Hz, {sample_format}",
            host.id(),
            config.channels,
            config.sample_rate,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a real output device; run with `cargo test test_tone_starts -- --ignored`.
    #[test]
    #[ignore = "needs an audio output device"]
    fn test_tone_starts_on_default_device() {
        let tone = TestTone::start().expect("test tone starts");
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(tone);
    }
}
