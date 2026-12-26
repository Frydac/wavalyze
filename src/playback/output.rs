//! Audio output through `cpal`: the system's audio hosts natively, an AudioWorklet in the
//! browser (see [`default_host`]).

use anyhow::{Context, Result};
use cpal::{
    FromSample, SampleFormat, SizedSample, Stream, StreamConfig, SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use super::{OutputConfig, engine::Callback};

/// What the stream's error callback saw. Shared with the audio callback, which goes silent at
/// once when the stream stopped, so sound never moves to another device by itself.
#[derive(Debug, Default)]
pub struct StreamHealth {
    /// Buffer underruns (dropouts) since the stream opened.
    pub xruns: std::sync::atomic::AtomicU32,
    /// Why the stream stopped, see [`StreamHealth::stopped`]; 0 while it runs.
    stop: std::sync::atomic::AtomicU8,
}

impl StreamHealth {
    const DEVICE_GONE: u8 = 1;
    const DEVICE_CHANGED: u8 = 2;
    const INVALIDATED: u8 = 3;
    const FAILED: u8 = 4;

    /// Why the stream stopped: the device went away, the system moved it to another device
    /// (the default changed), or it must be rebuilt (which could land on another device).
    pub fn stopped(&self) -> Option<&'static str> {
        match self.stop.load(std::sync::atomic::Ordering::Relaxed) {
            0 => None,
            Self::DEVICE_GONE => Some("Output device gone"),
            Self::DEVICE_CHANGED => Some("Output device changed"),
            Self::INVALIDATED => Some("Output stream invalidated"),
            _ => Some("Output stream failed to start (see the log)"),
        }
    }

    fn on_error(&self, err: &cpal::Error) {
        use std::sync::atomic::Ordering::Relaxed;
        let stop = |reason: u8| {
            // Keep the first reason.
            let _ = self.stop.compare_exchange(0, reason, Relaxed, Relaxed);
            tracing::warn!("Audio output stopped: {err}");
        };
        match err.kind() {
            // Counted, not logged: small buffers can drop out on every callback.
            cpal::ErrorKind::Xrun => {
                self.xruns.fetch_add(1, Relaxed);
            }
            cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::HostUnavailable => {
                stop(Self::DEVICE_GONE);
            }
            cpal::ErrorKind::DeviceChanged => stop(Self::DEVICE_CHANGED),
            cpal::ErrorKind::StreamInvalidated => stop(Self::INVALIDATED),
            // In the browser a stream starts after it is built: a worklet that fails to load
            // reports here.
            cpal::ErrorKind::UnsupportedOperation | cpal::ErrorKind::UnsupportedConfig => {
                stop(Self::FAILED);
            }
            _ => tracing::warn!("Audio output stream error: {err}"),
        }
    }
}

/// Default device buffer duration. Smaller buffers underrun constantly on ALSA through PipeWire.
/// Measured 2026-12-21 (dropouts in 1.5 s, PipeWire graph at 48 kHz): 512 frames fail at every
/// rate; about 21 ms runs clean at 48 kHz (1024) and 96 kHz (2048), matching PipeWire's usual
/// 1024-frame period at 48 kHz. Settings > Playback > Audio output can override it.
const BUFFER_SECONDS: f64 = 0.021;

/// The default buffer in frames at `sample_rate`: [`BUFFER_SECONDS`] rounded up to a power of
/// two, doubled for rates that are not a multiple of 48 kHz. Those are resampled by PipeWire and
/// need the headroom: measured 2026-12-21, 1024 frames at 44.1 kHz and 2048 at 88.2 kHz (both
/// 23.2 ms) dropped out about 12 times a second; 2048 and 4096 ran clean.
pub fn buffer_frames(sample_rate: u32) -> u32 {
    let frames = ((f64::from(sample_rate) * BUFFER_SECONDS).ceil() as u32).next_power_of_two();
    if sample_rate.is_multiple_of(48_000) {
        frames
    } else {
        frames * 2
    }
}

/// What an output stream plays: fills interleaved f32 blocks on the audio thread.
pub trait Render: Send + 'static {
    fn process(&mut self, out: &mut [f32]);

    /// Frames between the next block's first frame and the device playing it.
    fn set_latency(&mut self, _frames: u64) {}
}

impl Render for Callback {
    fn process(&mut self, out: &mut [f32]) {
        Callback::process(self, out);
    }

    fn set_latency(&mut self, frames: u64) {
        Callback::set_latency(self, frames);
    }
}

/// Frames from the callback to the device playing the block's first frame, by cpal's timestamps.
fn latency_frames(info: &cpal::OutputCallbackInfo, sample_rate: u32) -> u64 {
    let timestamp = info.timestamp();
    let latency = timestamp.playback.duration_since(timestamp.callback);
    (latency.as_secs_f64() * f64::from(sample_rate)).round() as u64
}

impl Render for super::test_signal::Render {
    fn process(&mut self, out: &mut [f32]) {
        super::test_signal::Render::process(self, out);
    }
}

/// Sample rates offered in the settings, when the device supports them.
pub const COMMON_RATES: [u32; 8] = [
    22_050, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000,
];

/// An output device as the settings list it.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceInfo {
    /// cpal's device id, as stored in [`OutputConfig::device`].
    pub id: String,
    pub name: String,
    pub max_channels: u16,
    /// [`COMMON_RATES`] the device supports.
    pub rates: Vec<u32>,
    /// Smallest and largest buffer in frames, when the device says.
    pub buffer_range: Option<(u32, u32)>,
}

/// Output devices of a host, plus the id of its default device.
#[derive(Debug, Clone, Default)]
pub struct DeviceList {
    pub devices: Vec<DeviceInfo>,
    pub default_id: Option<String>,
}

/// The host used when none is chosen: the system's default. In the browser the AudioWorklet
/// host, which runs the audio callback on the browser's audio thread (cpal's default there,
/// Web Audio, runs it on the main thread, where drawing and loading make it drop out); Web Audio
/// only when no AudioWorklet is available.
fn default_host() -> cpal::Host {
    #[cfg(target_arch = "wasm32")]
    {
        super::worklet_shim::install_worklet_shim();
        if let Ok(host) = cpal::host_from_id(cpal::HostId::AudioWorklet) {
            return host;
        }
    }
    cpal::default_host()
}

/// Name of the system's default audio host.
pub fn default_host_name() -> &'static str {
    default_host().id().name()
}

/// Names of the audio hosts available on this system; the default host first.
pub fn host_names() -> Vec<&'static str> {
    let default = default_host().id();
    let mut names = vec![default.name()];
    names.extend(
        cpal::available_hosts()
            .into_iter()
            .filter(|id| *id != default)
            .map(|id| id.name()),
    );
    names
}

fn find_host(name: Option<&str>) -> Result<cpal::Host> {
    let Some(name) = name else {
        return Ok(default_host());
    };
    let id = cpal::available_hosts()
        .into_iter()
        .find(|id| id.name() == name)
        .with_context(|| format!("audio host {name} is not available"))?;
    cpal::host_from_id(id).with_context(|| format!("opening audio host {name}"))
}

fn find_device(host: &cpal::Host, id: Option<&str>) -> Result<cpal::Device> {
    match id {
        None => host
            .default_output_device()
            .context("no default audio output device"),
        Some(id) => {
            let parsed: cpal::DeviceId = id
                .parse()
                .map_err(|e| anyhow::anyhow!("bad device id {id}: {e:?}"))?;
            host.device_by_id(&parsed)
                .with_context(|| format!("audio output device {id} not found"))
        }
    }
}

/// The output devices of `host` (the default host when `None`) that offer at least one config.
/// Slow on some systems (ALSA probes every plugin): call on demand, not every frame.
pub fn list_devices(host: Option<&str>) -> Result<DeviceList> {
    let host = find_host(host)?;
    let default_id = host
        .default_output_device()
        .and_then(|d| d.id().ok())
        .map(|id| id.to_string());
    let mut devices = Vec::new();
    for device in host
        .output_devices()
        .context("listing audio output devices")?
    {
        let Ok(id) = device.id() else {
            continue;
        };
        let Ok(configs) = device.supported_output_configs() else {
            continue;
        };
        let ranges: Vec<_> = configs.collect();
        if ranges.is_empty() {
            continue;
        }
        let name = device
            .description()
            .map(|d| d.name().to_owned())
            .unwrap_or_else(|_| id.to_string());
        let max_channels = ranges.iter().map(|r| r.channels()).max().unwrap_or(0);
        // The browser's hosts claim any count up to 32; the output knows the real one.
        #[cfg(target_arch = "wasm32")]
        let max_channels = browser_max_channels().map_or(max_channels, |n| n.min(max_channels));
        let rates = COMMON_RATES
            .into_iter()
            .filter(|rate| {
                ranges
                    .iter()
                    .any(|r| r.min_sample_rate() <= *rate && *rate <= r.max_sample_rate())
            })
            .collect();
        let buffer_range = ranges.iter().find_map(|r| match r.buffer_size() {
            cpal::SupportedBufferSize::Range { min, max } => Some((*min, *max)),
            cpal::SupportedBufferSize::Unknown => None,
        });
        devices.push(DeviceInfo {
            id: id.to_string(),
            name,
            max_channels,
            rates,
            buffer_range,
        });
    }
    Ok(DeviceList {
        devices,
        default_id,
    })
}

/// The channel count of the browser's audio output (`destination.maxChannelCount`), through a
/// short-lived AudioContext. `None` when it cannot be read.
#[cfg(target_arch = "wasm32")]
fn browser_max_channels() -> Option<u16> {
    let context = web_sys::AudioContext::new().ok()?;
    let max = context.destination().max_channel_count();
    let _ = context.close();
    u16::try_from(max).ok().filter(|&n| n > 0)
}

/// An open output stream, driven by a [`Render`] (the engine's [`Callback`] or the test signal).
pub struct OutputStream {
    _stream: Stream,
    pub sample_rate: u32,
    pub nr_outputs: usize,
    /// Whether the device runs at the requested rate; otherwise everything is resampled.
    #[allow(dead_code)]
    pub exact_rate: bool,
    /// The config this stream was opened for, to tell when it must reopen.
    pub output: OutputConfig,
    pub health: std::sync::Arc<StreamHealth>,
    pub description: String,
    pub device_name: String,
}

impl std::fmt::Debug for OutputStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputStream")
            .field("description", &self.description)
            .finish_non_exhaustive()
    }
}

impl OutputStream {
    /// Open the configured output device, preferably at `wanted_rate` with f32 samples and the
    /// configured (else two) channels. `make_render` gets the stream's channel count.
    pub fn open<R: Render>(
        output: &OutputConfig,
        wanted_rate: u32,
        make_render: impl FnOnce(usize) -> R,
    ) -> Result<Self> {
        let host = find_host(output.host.as_deref())?;
        // A chosen device that is missing is an error: never fall back to another device, which
        // may be much louder.
        let device = find_device(&host, output.device.as_deref())?;
        let device_name = device
            .description()
            .map(|d| d.name().to_owned())
            .unwrap_or_else(|_| "?".to_owned());
        let (supported, exact_rate) = choose_config(&device, wanted_rate, output.channels)?;
        let sample_format = supported.sample_format();
        let config = stream_config(&supported, output.buffer_frames);
        let nr_outputs = usize::from(config.channels);
        let sample_rate = config.sample_rate;
        let buffer = match config.buffer_size {
            cpal::BufferSize::Fixed(frames) => format!(
                "buffer {frames} ({:.1} ms)",
                f64::from(frames) * 1000.0 / f64::from(sample_rate)
            ),
            cpal::BufferSize::Default => "default buffer".to_owned(),
        };
        let description = format!(
            "{device_name} ({}), {nr_outputs} ch, {sample_rate} Hz, {sample_format}, {buffer}",
            host.id().name(),
        );
        if exact_rate {
            tracing::info!("Output stream on {description}");
        } else {
            tracing::info!(
                "Output stream on {description}; the device does not support {wanted_rate} Hz, so \
                 all tracks are resampled to {sample_rate} Hz"
            );
        }

        let callback = make_render(nr_outputs);
        let health = std::sync::Arc::new(StreamHealth::default());
        let h = health.clone();
        let on_error = move |err: cpal::Error| h.on_error(&err);
        let hs = health.clone();
        let stream = match sample_format {
            SampleFormat::F32 => build_engine_stream_f32(&device, config, callback, hs, on_error)?,
            SampleFormat::I16 => {
                build_engine_stream::<i16>(&device, config, callback, hs, on_error)?
            }
            SampleFormat::I32 => {
                build_engine_stream::<i32>(&device, config, callback, hs, on_error)?
            }
            SampleFormat::U16 => {
                build_engine_stream::<u16>(&device, config, callback, hs, on_error)?
            }
            SampleFormat::F64 => {
                build_engine_stream::<f64>(&device, config, callback, hs, on_error)?
            }
            other => anyhow::bail!("unsupported output sample format {other}"),
        };
        stream.play().context("starting the output stream")?;
        Ok(Self {
            _stream: stream,
            sample_rate,
            nr_outputs,
            exact_rate,
            output: output.clone(),
            health,
            description,
            device_name,
        })
    }
}

/// The stream config with a fixed buffer of `frames` (else [`buffer_frames`]), kept within the
/// device's range.
fn stream_config(supported: &SupportedStreamConfig, frames: Option<u32>) -> StreamConfig {
    let mut config: StreamConfig = (*supported).into();
    config.buffer_size = match supported.buffer_size() {
        cpal::SupportedBufferSize::Range { min, max } => cpal::BufferSize::Fixed(
            frames
                .unwrap_or_else(|| buffer_frames(config.sample_rate))
                .clamp(*min, *max),
        ),
        cpal::SupportedBufferSize::Unknown => cpal::BufferSize::Default,
    };
    config
}

/// Prefer, in order: the wanted channel count (else stereo) in f32 at the wanted rate, that
/// channel count in another format, any channel count at the wanted rate, the device default.
/// Returns whether the rate matches.
fn choose_config(
    device: &cpal::Device,
    wanted_rate: u32,
    channels: Option<u16>,
) -> Result<(SupportedStreamConfig, bool)> {
    let channels = channels.unwrap_or(2);
    let ranges: Vec<_> = device
        .supported_output_configs()
        .context("querying the supported output configs")?
        .filter(|range| {
            range.min_sample_rate() <= wanted_rate && wanted_rate <= range.max_sample_rate()
        })
        .collect();
    let preferences: [&dyn Fn(&cpal::SupportedStreamConfigRange) -> bool; 3] = [
        &|r| r.channels() == channels && r.sample_format() == SampleFormat::F32,
        &|r| r.channels() == channels,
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
    mut callback: impl Render,
    health: std::sync::Arc<StreamHealth>,
    on_error: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<Stream> {
    let sample_rate = config.sample_rate;
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
                if health.stopped().is_some() {
                    data.fill(0.0);
                } else {
                    callback.set_latency(latency_frames(info, sample_rate));
                    callback.process(data);
                }
            },
            on_error,
            None,
        )
        .context("building the output stream")?;
    Ok(stream)
}

fn build_engine_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut callback: impl Render,
    health: std::sync::Arc<StreamHealth>,
    on_error: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<Stream>
where
    T: SizedSample + FromSample<f32>,
{
    // Non-f32 devices render into a scratch block first. It grows only when the device asks for a
    // larger block than before, which is rare after the first callbacks.
    let mut scratch: Vec<f32> = Vec::with_capacity(8192);
    let sample_rate = config.sample_rate;
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
                if health.stopped().is_some() {
                    data.fill(T::EQUILIBRIUM);
                    return;
                }
                callback.set_latency(latency_frames(info, sample_rate));
                scratch.resize(data.len(), 0.0);
                callback.process(&mut scratch);
                for (out, value) in data.iter_mut().zip(&scratch) {
                    *out = T::from_sample(*value);
                }
            },
            on_error,
            None,
        )
        .context("building the output stream")?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_is_about_21_ms_in_a_power_of_two_doubled_off_48k() {
        assert_eq!(buffer_frames(48_000), 1024);
        assert_eq!(buffer_frames(96_000), 2048);
        assert_eq!(buffer_frames(192_000), 4096);
        assert_eq!(buffer_frames(44_100), 2048);
        assert_eq!(buffer_frames(88_200), 4096);
    }
}
