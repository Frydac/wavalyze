//! Decode WAV paths or uploaded bytes into channel buffers, before assigning model IDs.
//!
//! Both inputs share channel selection, sample-range handling, and progress reporting. The
//! returned `LoadedFile` can be consumed by ordinary loading, diff creation, or an atomic
//! reload; retaining the disk read recipe lets reload reproduce the original selection.

use crate::audio::buffer::{Buffer, BufferE};
use crate::audio::manager::Buffers;
use crate::audio::sample;
use crate::audio::thumbnail::ThumbnailE;
// use crate::audio::{BufferPool, SampleBuffer};
use crate::audio::SampleType;
use crate::wav::channel_interpretation::ChannelInterpretation;
use crate::wav::file::{Channel, File};
use anyhow::{Context, Result, ensure};
use hound;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use thousands::Separable;

pub type ChIx = usize; // Channel index

/// Disk source and read selection, retained as the recipe for subsequent native reloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadConfig {
    pub channel_interpretation: ChannelInterpretation,
    /// Path to wav file to read
    pub filepath: PathBuf,

    /// Indices of channels to read from file, default: all
    pub ch_ixs: Option<Vec<ChIx>>,

    /// Range of samples indices per channel to read, default: all
    // pub sample_range: Option<sample::IxRange>,
    pub sample_range: sample::OptIxRange,

    /// Signed sample offset applied when this buffer is used on an absolute sample timeline.
    /// Positive values mean absolute sample `n` reads local buffer sample `n + offset`.
    pub sample_ix_offset: sample::Ix,
}

/// Uploaded or otherwise supplied WAV bytes and their read selection.
/// The optional name is a display label, not a reloadable filesystem path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadConfigBytes {
    #[serde(default)]
    pub channel_interpretation: ChannelInterpretation,
    // Optional filename for UI labels; bytes hold the entire file content.
    pub name: Option<String>,
    pub bytes: Vec<u8>,
    pub ch_ixs: Option<Vec<ChIx>>,
    pub sample_range: sample::OptIxRange,
    /// Same timeline semantics as [`ReadConfig::sample_ix_offset`].
    pub sample_ix_offset: sample::Ix,
}

/// Shared subset of read options for both file and byte sources.
#[derive(Debug, Clone)]
struct ReadOptions {
    channel_interpretation: ChannelInterpretation,
    ch_ixs: Option<Vec<ChIx>>,
    sample_range: sample::OptIxRange,
    sample_ix_offset: sample::Ix,
}

/// Decoder output before channels receive model buffer IDs.
/// Owns the samples, metadata, and optional worker-built thumbnails so a load or reload can
/// finish successfully before committing anything to the live workspace.
#[derive(Debug)]
pub struct LoadedFile {
    pub channel_interpretation: ChannelInterpretation,
    /// Real filesystem origin and read selection; byte-source names are only labels.
    pub source: Option<Box<ReadConfig>>,
    pub load_id: LoadId,
    pub channels: BTreeMap<ChIx, BufferE>,
    /// Total channel count from the WAV header, including channels excluded by `ch_ixs`.
    pub total_nr_channels: usize,
    /// Per-channel thumbnails built by the loader's worker. May be empty if a caller skips the
    /// worker path; `Model::add_loaded_file` falls back to on-thread building per missing channel.
    pub thumbnails: BTreeMap<ChIx, ThumbnailE>,
    pub sample_type: SampleType,
    pub bit_depth: u16,
    pub sample_rate: u32,
    pub layout: Option<crate::audio::Layout>,
    /// Raw WAVEFORMATEXTENSIBLE mask; zero specifies no speaker assignment.
    pub channel_mask: Option<u32>,
    pub path: Option<PathBuf>,
    /// Number of samples per channel
    pub nr_samples: u64,
    pub sample_ix_offset: sample::Ix,
}

// Equality by load_id only: each LoadedFile is tagged with a unique LoadId at construction, so the
// id uniquely identifies the instance. Deep-comparing the channel buffers would be expensive and
// is not the semantics callers want.
impl PartialEq for LoadedFile {
    fn eq(&self, other: &Self) -> bool {
        self.load_id == other.load_id
    }
}

pub type LoadId = u64;

/// Stages used by the progress UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoadStage {
    Start,
    ReadingSamples,
    Deinterleaving,
    Converting,
    Thumbnail,
    Finalizing,
    Done,
}

pub trait LoadProgressSink {
    fn set_stage(&self, stage: LoadStage, total: u64);
    fn set_current(&self, current: u64);
}

impl ReadConfig {
    pub fn new(filepath: impl Into<PathBuf>) -> Self {
        Self {
            filepath: filepath.into(),
            ch_ixs: None,
            sample_range: sample::OptIxRange::default(),
            sample_ix_offset: 0,
            channel_interpretation: Default::default(),
        }
    }

    pub fn with_channel_interpretation(
        self,
        channel_interpretation: ChannelInterpretation,
    ) -> Self {
        Self {
            channel_interpretation,
            ..self
        }
    }

    pub fn with_ch_ixs(self, ch_ixs: impl Into<Vec<ChIx>>) -> Self {
        Self {
            ch_ixs: Some(ch_ixs.into()),
            ..self
        }
    }

    pub fn with_sample_range(self, sample_range: sample::OptIxRange) -> Self {
        Self {
            sample_range,
            ..self
        }
    }

    pub fn with_sample_ix_offset(self, sample_ix_offset: sample::Ix) -> Self {
        Self {
            sample_ix_offset,
            ..self
        }
    }
}

impl ReadConfigBytes {
    pub fn new(name: Option<String>, bytes: Vec<u8>) -> Self {
        Self {
            name,
            bytes,
            ch_ixs: None,
            sample_range: sample::OptIxRange::default(),
            sample_ix_offset: 0,
            channel_interpretation: Default::default(),
        }
    }

    pub fn with_channel_interpretation(
        self,
        channel_interpretation: ChannelInterpretation,
    ) -> Self {
        Self {
            channel_interpretation,
            ..self
        }
    }

    pub fn with_ch_ixs(self, ch_ixs: impl Into<Vec<ChIx>>) -> Self {
        Self {
            ch_ixs: Some(ch_ixs.into()),
            ..self
        }
    }

    pub fn with_sample_range(self, sample_range: sample::OptIxRange) -> Self {
        Self {
            sample_range,
            ..self
        }
    }

    pub fn with_sample_ix_offset(self, sample_ix_offset: sample::Ix) -> Self {
        Self {
            sample_ix_offset,
            ..self
        }
    }
}

/// Raw channel metadata used to interpret indices before sample loading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavChannelMetadata {
    pub total_nr_channels: usize,
    pub channel_mask: Option<u32>,
}

/// Inspect channel count and the raw WAVEX mask without decoding audio samples.
#[cfg(not(target_arch = "wasm32"))]
pub fn peek_channel_metadata(filepath: &std::path::Path) -> Result<WavChannelMetadata> {
    let mut input = std::io::BufReader::new(
        std::fs::File::open(filepath)
            .with_context(|| format!("failed to open wav file '{}'", filepath.display()))?,
    );
    let channel_mask = super::channel_mask::read_channel_mask(&mut input)
        .with_context(|| format!("failed to read wav header '{}'", filepath.display()))?;
    let reader = hound::WavReader::new(input)
        .with_context(|| format!("failed to read wav header '{}'", filepath.display()))?;
    Ok(WavChannelMetadata {
        total_nr_channels: reader.spec().channels as usize,
        channel_mask,
    })
}

/// Read the number of channels from a WAV header without loading any samples.
#[cfg(not(target_arch = "wasm32"))]
pub fn peek_nr_channels(filepath: &std::path::Path) -> Result<usize> {
    use anyhow::Context;
    let reader = hound::WavReader::open(filepath)
        .with_context(|| format!("failed to open wav file '{}'", filepath.display()))?;
    Ok(reader.spec().channels as usize)
}

impl From<&ReadConfig> for ReadOptions {
    fn from(value: &ReadConfig) -> Self {
        Self {
            ch_ixs: value.ch_ixs.clone(),
            sample_range: value.sample_range,
            sample_ix_offset: value.sample_ix_offset,
            channel_interpretation: value.channel_interpretation.clone(),
        }
    }
}

impl From<&ReadConfigBytes> for ReadOptions {
    fn from(value: &ReadConfigBytes) -> Self {
        Self {
            ch_ixs: value.ch_ixs.clone(),
            sample_range: value.sample_range,
            sample_ix_offset: value.sample_ix_offset,
            channel_interpretation: value.channel_interpretation.clone(),
        }
    }
}

// TODO: think of better name :)
pub fn read_to_file(config: &ReadConfig, buffers: &mut Buffers) -> Result<File> {
    let loaded = read_to_loaded_file(config)?;
    Ok(loaded.into_file(buffers))
}

pub fn read_to_loaded_file(config: &ReadConfig) -> Result<LoadedFile> {
    read_path_to_loaded_file_with_sink(config, 0, None)
}

pub fn read_path_to_loaded_file_with_sink(
    config: &ReadConfig,
    load_id: LoadId,
    progress: Option<&dyn LoadProgressSink>,
) -> Result<LoadedFile> {
    let Some(filepath) = config.filepath.to_str() else {
        return Err(anyhow::anyhow!("Invalid filepath"));
    };
    let options = ReadOptions::from(config);
    let mut input = std::io::BufReader::new(
        std::fs::File::open(&config.filepath)
            .with_context(|| format!("Failed to open wav file '{filepath}'"))?,
    );
    let channel_mask = super::channel_mask::read_channel_mask(&mut input)
        .with_context(|| format!("Failed to read wav header '{filepath}'"))?;
    let reader = hound::WavReader::new(input)
        .map_err(|err| anyhow::anyhow!("Failed to open wav file '{}': {}", filepath, err))?;
    read_to_loaded_file_from_reader(
        reader,
        channel_mask,
        &options,
        load_id,
        progress,
        filepath,
        Some(PathBuf::from(&config.filepath)),
    )
    .map(|mut loaded| {
        let mut source = config.clone();
        source.channel_interpretation = loaded.channel_interpretation.clone();
        loaded.source = Some(Box::new(source));
        loaded
    })
}

// Same pipeline as file-based reading, but from an in-memory cursor.
pub fn read_bytes_to_loaded_file_with_sink(
    config: &ReadConfigBytes,
    load_id: LoadId,
    progress: Option<&dyn LoadProgressSink>,
) -> Result<LoadedFile> {
    let options = ReadOptions::from(config);
    let label = config.name.as_deref().unwrap_or("bytes");
    let mut input = std::io::Cursor::new(&config.bytes);
    let channel_mask = super::channel_mask::read_channel_mask(&mut input)
        .with_context(|| format!("Failed to read wav header '{label}'"))?;
    let reader = hound::WavReader::new(input)
        .map_err(|err| anyhow::anyhow!("Failed to open wav bytes '{}': {}", label, err))?;
    read_to_loaded_file_from_reader(
        reader,
        channel_mask,
        &options,
        load_id,
        progress,
        label,
        config.name.as_deref().map(PathBuf::from),
    )
}

// Shared implementation for file paths and byte buffers.
fn read_to_loaded_file_from_reader<R: std::io::Read + std::io::Seek>(
    mut reader: hound::WavReader<R>,
    channel_mask: Option<u32>,
    options: &ReadOptions,
    load_id: LoadId,
    progress: Option<&dyn LoadProgressSink>,
    source_label: &str,
    path: Option<PathBuf>,
) -> Result<LoadedFile> {
    if let Some(progress) = progress {
        progress.set_stage(LoadStage::Start, 0);
    }

    tracing::trace!("Start reading wav file '{}'", source_label);
    #[cfg(not(target_arch = "wasm32"))]
    let start = std::time::Instant::now();

    let spec = reader.spec();
    tracing::trace!("{spec:?}");
    tracing::trace!(
        "Wav duration: {}s ({} samples/ch)",
        format!("{:.1}", reader.duration() as f64 / spec.sample_rate as f64).separate_with_commas(),
        reader.duration().separate_with_commas()
    );

    // read samples into appropriate type and associate with channel index
    let chix_buffers: BTreeMap<ChIx, BufferE> = match spec.sample_format {
        hound::SampleFormat::Float => match spec.bits_per_sample {
            bit_depth if bit_depth <= 32 => convert_samples(
                read_to_buffers::<f32, _>(&mut reader, options, progress)?,
                BufferE::F32,
            ),
            _ => {
                return Err(anyhow::anyhow!(
                    "Unsupported bit depth for float: {}",
                    spec.bits_per_sample
                ));
            }
        },
        hound::SampleFormat::Int => match spec.bits_per_sample {
            bit_depth if bit_depth <= 16 => convert_samples(
                read_to_buffers::<i16, _>(&mut reader, options, progress)?,
                BufferE::I16,
            ),
            bit_depth if bit_depth <= 32 => convert_samples(
                read_to_buffers::<i32, _>(&mut reader, options, progress)?,
                BufferE::I32,
            ),
            _ => {
                return Err(anyhow::anyhow!(
                    "Unsupported bit depth for int: {}",
                    spec.bits_per_sample
                ));
            }
        },
    };

    if let Some(progress) = progress {
        progress.set_stage(LoadStage::Finalizing, 1);
        progress.set_current(1);
    }

    let mut channel_interpretation = options.channel_interpretation.clone();
    let resolved = channel_interpretation.resolve_and_validate_named(
        channel_mask,
        spec.channels as usize,
        path.as_deref(),
    );
    let file = LoadedFile {
        channel_interpretation,
        source: None,
        load_id,
        channels: chix_buffers,
        total_nr_channels: spec.channels as usize,
        thumbnails: BTreeMap::new(),
        layout: resolved.active_layout,
        channel_mask,
        sample_rate: spec.sample_rate,
        bit_depth: spec.bits_per_sample,
        sample_type: spec.sample_format.into(),
        path,
        nr_samples: reader.duration() as u64,
        sample_ix_offset: options.sample_ix_offset,
    };

    #[cfg(not(target_arch = "wasm32"))]
    tracing::trace!("Read wav data in {:?}: {}", start.elapsed(), file);
    #[cfg(target_arch = "wasm32")]
    tracing::trace!("Read wav data: {}", file);

    Ok(file)
}

// TODO: maybe use Vec<(ChIx, Vec<T>)> instead of HashMap<ChIx, Vec<T>>?
fn convert_samples<T>(
    samples: BTreeMap<ChIx, T>,
    converter: impl Fn(T) -> BufferE,
) -> BTreeMap<ChIx, BufferE> {
    samples
        .into_iter()
        .map(|(index, sample)| (index, converter(sample)))
        .collect()
}

/// Reads interleaved samples into buffers, honoring channel/range filters.
fn read_to_buffers<S, R>(
    reader: &mut hound::WavReader<R>,
    options: &ReadOptions,
    progress: Option<&dyn LoadProgressSink>,
) -> Result<BTreeMap<ChIx, Buffer<S>>>
where
    R: std::io::Read + std::io::Seek,
    S: crate::audio::sample::Sample + hound::Sample,
{
    let nr_channels = reader.spec().channels as usize;
    let reader_duration = reader.duration() as i64;
    let sample_range = options.sample_range.to_ix_range(0, reader_duration);
    anyhow::ensure!(
        sample_range.end <= reader_duration,
        "sample range end {} is larger than file duration {}",
        sample_range.end,
        reader.duration()
    );

    // Seek to the start position
    if sample_range.start > 0 {
        reader.seek(sample_range.start as u32)?;
    }

    // Read the desired number of interleaved samples
    if let Some(progress) = progress {
        let total = sample_range.len() as u64 * nr_channels as u64;
        progress.set_stage(LoadStage::ReadingSamples, total);
    }
    // Read in one pass, updating progress in coarse steps to reduce overhead.
    let mut interleaved_samples = Vec::with_capacity(sample_range.len() as usize * nr_channels);
    let mut read_count: u64 = 0;
    const READ_UPDATE_STEP: u64 = 1 << 18;
    for sample in reader
        .samples::<S>()
        .take(sample_range.len() as usize * nr_channels)
    {
        interleaved_samples.push(sample?);
        read_count += 1;
        if read_count.is_multiple_of(READ_UPDATE_STEP)
            && let Some(progress) = progress
        {
            progress.set_current(read_count);
        }
    }
    if let Some(progress) = progress {
        progress.set_current(read_count);
    }

    // channel indices we want to deinterleave
    // NOTE: this gets a refernce in to the Option if it has a value, otherwise it gets an owned
    // value for all channels
    let ch_ixs: Cow<'_, [ChIx]> = match options.ch_ixs.as_deref() {
        Some(v) => Cow::Borrowed(v),
        None => Cow::Owned((0..nr_channels).collect()),
    };

    if let Some(progress) = progress {
        progress.set_stage(LoadStage::Deinterleaving, interleaved_samples.len() as u64);
    }
    let channels = deinterleave(&interleaved_samples, nr_channels, &ch_ixs, progress)?;

    // associate spec with buffers
    let spec = reader.spec();
    if let Some(progress) = progress {
        progress.set_stage(LoadStage::Converting, channels.len() as u64);
    }
    let mut converted_count: u64 = 0;
    let buffers = channels
        .into_iter()
        .map(|(ch_ix, samples)| {
            let mut buffer = Buffer::new(spec.sample_rate, spec.bits_per_sample);
            buffer.data = samples;
            converted_count += 1;
            if let Some(progress) = progress {
                progress.set_current(converted_count);
            }
            (ch_ix, buffer)
        })
        .collect();

    Ok(buffers)
}

// Split interleaved/deinterleave samples into per-channel buffers.
// TODO: make version that doesn't allocate new buffers, we might want to reuse the same buffers
// when deinterleaving a large file in batches
fn deinterleave<S>(
    interleaved_samples: &[S],
    nr_channels: usize,
    channel_indices: &[ChIx],
    progress: Option<&dyn LoadProgressSink>,
) -> Result<HashMap<ChIx, Vec<S>>>
where
    S: Copy,
{
    let nr_samples_per_ch = interleaved_samples.len() / nr_channels;
    ensure!(
        nr_samples_per_ch > 0,
        format!("{:?} {:?}", interleaved_samples.len(), nr_channels)
    );

    let nr_channels_to_deinterleave = channel_indices.len();
    ensure!(nr_channels_to_deinterleave > 0);
    ensure!(nr_channels_to_deinterleave <= nr_channels);

    let mut result = HashMap::new();

    // pre-allocate output
    for ch_ix in channel_indices.iter() {
        let ch_ix = *ch_ix;
        ensure!(
            ch_ix < nr_channels,
            format!("{:?} {:?}", ch_ix, nr_channels)
        );
        result.insert(ch_ix, Vec::with_capacity(nr_samples_per_ch));
    }

    // deinterleave
    // PERF: looping over each channel and 'striding' through the deinterleaved buffer, probably faster.
    let mut deinterleave_count: u64 = 0;
    const DEINTERLEAVE_UPDATE_STEP: u64 = 1 << 19;
    for ch_ix in channel_indices.iter() {
        let ch_ix = *ch_ix;
        ensure!(
            ch_ix < nr_channels,
            format!("{:?} {:?}", ch_ix, nr_channels)
        );
        let buffer = &mut result.get_mut(&ch_ix).unwrap();
        for sample_ix in 0..nr_samples_per_ch {
            buffer.push(interleaved_samples[sample_ix * nr_channels + ch_ix]);
            deinterleave_count += 1;
            if deinterleave_count.is_multiple_of(DEINTERLEAVE_UPDATE_STEP)
                && let Some(progress) = progress
            {
                progress.set_current(deinterleave_count);
            }
        }
    }
    if let Some(progress) = progress {
        progress.set_current(deinterleave_count);
    }

    Ok(result)
}

impl std::fmt::Display for LoadedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LoadedFile:")?;
        write!(f, " path: {:?}", self.path)?;
        write!(
            f,
            ", nr_channels: {}/{}",
            self.channels.len(),
            self.total_nr_channels
        )?;
        write!(f, ", sample_type: {:?}", self.sample_type)?;
        write!(f, ", bit_depth: {}", self.bit_depth)?;
        write!(f, ", sample_rate: {}", self.sample_rate)?;
        if let Some(layout) = &self.layout {
            write!(f, ", layout: {:?}", layout)?;
        }
        write!(f, ", nr_samples: {}", self.nr_samples)?;
        Ok(())
    }
}

impl LoadedFile {
    pub fn into_file(self, buffers: &mut Buffers) -> File {
        let resolved = self.channel_interpretation.resolve_named(
            self.channel_mask,
            self.total_nr_channels,
            self.path.as_deref(),
        );
        File {
            channel_interpretation: self.channel_interpretation,
            source: self.source, // move buffers to storage and store it's id in file
            total_nr_channels: self.total_nr_channels,
            channels: self
                .channels
                .into_iter()
                .map(|(ch_ix, buffer)| {
                    (
                        ch_ix,
                        Channel {
                            ch_ix,
                            buffer_id: buffers.insert(std::sync::Arc::new(buffer)),
                            channel_id: resolved.channels[ch_ix].id,
                        },
                    )
                })
                .collect(),
            layout: self.layout,
            channel_mask: self.channel_mask,
            sample_rate: self.sample_rate,
            bit_depth: self.bit_depth,
            sample_type: self.sample_type,
            path: self.path,
            nr_samples: self.nr_samples,
            sample_ix_offset: self.sample_ix_offset,
        }
    }
}

impl LoadStage {
    pub fn label(self) -> &'static str {
        match self {
            LoadStage::Start => "starting",
            LoadStage::ReadingSamples => "reading samples",
            LoadStage::Deinterleaving => "deinterleaving",
            LoadStage::Converting => "converting",
            LoadStage::Thumbnail => "thumbnails",
            LoadStage::Finalizing => "finalizing",
            LoadStage::Done => "done",
        }
    }

    pub fn overall_fraction(self, current: u64, total: u64) -> f32 {
        let value = if total > 0 {
            (current as f32 / total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        match self {
            LoadStage::Start => 0.0,
            LoadStage::ReadingSamples => value * 0.55,
            LoadStage::Deinterleaving => 0.55 + value * 0.15,
            LoadStage::Converting => 0.70 + value * 0.05,
            LoadStage::Thumbnail => 0.75 + value * 0.20,
            LoadStage::Finalizing => 0.95 + value * 0.05,
            LoadStage::Done => 1.0,
        }
    }
}

// fn deinterleave_samples<S>(interleaved_samples: &[S], nr_channels: usize) -> Result<Vec<Vec<S>>>
// where
//     S: Copy,
// {
//     let nr_samples_per_ch = interleaved_samples.len() / nr_channels;
//     ensure!(nr_samples_per_ch > 0, format!("{:?} {:?}", interleaved_samples.len(), nr_channels));

//     // pre-allocate
//     let mut result = Vec::with_capacity(nr_channels);
//     for _ in 0..nr_channels {
//         result.push(Vec::with_capacity(nr_samples_per_ch));
//     }

//     // deinterleave
//     // PERF: looping over each channel and 'striding' through the deinterleaved buffer.
//     for ch_ix in 0..nr_channels {
//         let buffer = &mut result[ch_ix];
//         for sample_ix in 0..nr_samples_per_ch {
//             buffer.push(interleaved_samples[sample_ix * nr_channels + ch_ix]);
//         }
//     }
//     Ok(result)
// }

// fn deinterleave_samples_for_channels<S>(interleaved_samples: &[S], nr_channels: usize, channels: &[usize]) -> Result<HashMap<usize, Vec<S>>>
// where
//     S: Copy,
// {
//     let nr_samples_per_ch = interleaved_samples.len() / nr_channels;
//     ensure!(nr_samples_per_ch > 0, format!("{:?} {:?}", interleaved_samples.len(), nr_channels));

//     let nr_channels_to_deinterleave = channels.len();
//     ensure!(nr_channels_to_deinterleave > 0);
//     ensure!(nr_channels_to_deinterleave <= nr_channels);

//     let mut result = HashMap::new();

//     // pre-allocate output
//     for ch_ix in channels.iter() {
//         let ch_ix = *ch_ix;
//         ensure!(ch_ix < nr_channels, format!("{:?} {:?}", ch_ix, nr_channels));
//         result.insert(ch_ix, Vec::with_capacity(nr_samples_per_ch));
//     }

//     // deinterleave
//     // PERF: looping over each channel and 'striding' through the deinterleaved buffer, probably faster.
//     for ch_ix in channels.iter() {
//         let ch_ix = *ch_ix;
//         ensure!(ch_ix < nr_channels, format!("{:?} {:?}", ch_ix, nr_channels));
//         let buffer = &mut result.get_mut(&ch_ix).unwrap();
//         for sample_ix in 0..nr_samples_per_ch {
//             buffer.push(interleaved_samples[sample_ix * nr_channels + ch_ix]);
//         }
//     }

//     Ok(result)
// }

// fn deinterleave_samples_in_buffers<S>(
//     interleaved_samples: &[S],
//     nr_channels: usize,
//     sample_rate: u32,
//     bit_depth: u16,
// ) -> Result<Vec<Buffer<S>>>
// where
//     S: crate::audio::buffer::Sample,
// {
//     let nr_samples = interleaved_samples.len() / nr_channels;
//     ensure!(
//         nr_samples > 0,
//         format!(
//             "Number of samples is zero, cannot deinterleave {} samples to {} channels",
//             interleaved_samples.len(),
//             nr_channels
//         )
//     );

//     // pre-allocate buffers
//     let mut buffers: Vec<Buffer<S>> = (0..nr_channels)
//         .map(|_| Buffer::with_size(sample_rate, bit_depth, nr_samples))
//         .collect();

//     // deinterleave into buffers
//     // NOTE: looping over each channel and 'striding' through the deinterleaved buffer, probably faster.
//     for ch_ix in 0..nr_channels {
//         let buffer = &mut buffers[ch_ix];
//         for sample_ix in 0..nr_samples {
//             buffer[sample_ix] = interleaved_samples[sample_ix * nr_channels + ch_ix];
//         }
//     }
//     Ok(buffers)
// }

// deinterleave samples for specific channel indices
// fn deinterleave_samples_for_channels_into_buffers<S>(
//     interleaved_samples: &[S],
//     nr_channels: usize,
//     sample_rate: u32,
//     bit_depth: u16,
//     channels: &[usize],
// ) -> Result<HashMap<usize, Buffer<S>>>
// where
//     S: crate::audio::buffer::Sample,
// {
//     let nr_samples_per_ch = interleaved_samples.len() / nr_channels;
//     ensure!(nr_samples_per_ch > 0, format!("{:?} {:?}", interleaved_samples.len(), nr_channels));

//     let nr_channels_to_deinterleave = channels.len();
//     ensure!(nr_channels_to_deinterleave > 0);
//     ensure!(nr_channels_to_deinterleave <= nr_channels);

//     let mut result = HashMap::new();

//     // pre-allocate buffers
//     for ch_ix in channels.iter() {
//         let ch_ix = *ch_ix;
//         ensure!(ch_ix < nr_channels, format!("{:?} {:?}", ch_ix, nr_channels));
//         let buffer = Buffer::with_size(sample_rate, bit_depth, nr_samples_per_ch);
//         result.insert(ch_ix, buffer);
//     }

//     // deinterleave into buffers
//     // NOTE: looping over each channel and 'striding' through the deinterleaved buffer, probably faster.
//     for ch_ix in 0..nr_channels {
//         if !channels.contains(&ch_ix) {
//             continue;
//         }

//         let buffer = &mut result.get_mut(&ch_ix).unwrap();
//         for sample_ix in 0..nr_samples_per_ch {
//             buffer[sample_ix] = interleaved_samples[sample_ix * nr_channels + ch_ix];
//         }
//     }
//     Ok(result)
// }

// fn read_and_deinterleave_samples<S>(reader: &mut hound::WavReader<std::io::BufReader<std::fs::File>>) -> Result<Vec<Buffer<S>>>
// where
//     S: hound::Sample + crate::audio::buffer::Sample,
// {
//     // read samples into interleaved vector
//     let spec = reader.spec();
//     let interleaved_samples: Vec<S> = reader.samples::<S>().map(|s| s.unwrap()).collect();
//     let nr_samples = interleaved_samples.len() / spec.channels as usize;
//     let nr_channels = spec.channels as usize;

//     let vectors = deinterleave_samples(&interleaved_samples, nr_channels)?;

//     let mut result = Vec::with_capacity(nr_channels);
//     for (ch_ix, vector) in vectors.into_iter().enumerate() {
//         let mut buffer = Buffer::<S>::new(spec.sample_rate, spec.bits_per_sample);
//         buffer.data = vector;
//         result.push(buffer);
//     }
//     Ok(result)
// }

// fn read_and_deinterleave_samples_for_channels<S>(
//     reader: &mut hound::WavReader<std::io::BufReader<std::fs::File>>,
//     channels: &[usize],
// ) -> Result<HashMap<usize, Buffer<S>>>
// where
//     S: hound::Sample + crate::audio::buffer::Sample,
// {
//     let nr_channels_to_deinterleave = channels.len();
//     ensure!(nr_channels_to_deinterleave > 0);
//     ensure!(nr_channels_to_deinterleave <= reader.spec().channels as usize);

//     let spec = reader.spec();
//     let interleaved_samples: Vec<S> = reader.samples::<S>().map(|s| s.unwrap()).collect();
//     let nr_samples = interleaved_samples.len() / spec.channels as usize;
//     let nr_channels = spec.channels as usize;

//     let vectors = deinterleave_samples_for_channels(&interleaved_samples, nr_channels, channels)?;

//     let mut result = HashMap::new();
//     for (ix, vector) in vectors.into_iter() {
//         let mut buffer = Buffer::<S>::new(spec.sample_rate, spec.bits_per_sample);
//         let wav_ch_ix = &channels[ix];
//         buffer.data = vector;
//         result.insert(*wav_ch_ix, buffer);
//     }

//     Ok(result)
// }

// TODO: read part of file into File
// pub fn read_wav_file_to_buffers(path: &str, buffer_pool: &mut BufferPool) -> Result<File> {
//     // open wav file with hound
//     let mut reader = hound::WavReader::open(path).map_err(|err| anyhow::anyhow!("Failed to open wav file '{}': {}", path, err))?;
//     let spec = reader.spec();
//     dbg!(spec);

//     let buffers: Vec<SampleBuffer> = match spec.sample_format {
//         hound::SampleFormat::Float => read_and_deinterleave_samples::<f32>(&mut reader)?
//             .into_iter()
//             .map(SampleBuffer::F32)
//             .collect(),
//         hound::SampleFormat::Int => match spec.bits_per_sample {
//             bps if bps <= 16 => read_and_deinterleave_samples::<i16>(&mut reader)?
//                 .into_iter()
//                 .map(SampleBuffer::I16)
//                 .collect(),
//             bps if bps <= 32 => read_and_deinterleave_samples::<i32>(&mut reader)?
//                 .into_iter()
//                 .map(SampleBuffer::I32)
//                 .collect(),
//             _ => {
//                 return Err(anyhow::anyhow!(
//                     "Unsupported bit depth for integer format: {}",
//                     spec.bits_per_sample
//                 ));
//             }
//         },
//     };

//     let mut new_file = File {
//         channels: Vec::<Channel>::with_capacity(buffers.len()),
//         layout: None,
//         sample_rate: spec.sample_rate,
//         bit_depth: spec.bits_per_sample,
//         sample_type: spec.sample_format.into(),
//     };

//     // move buffers to pool and store id in new_file
//     for (i, buffer) in buffers.into_iter().enumerate() {
//         new_file.channels.push(Channel {
//             ch_ix: i,
//             buffer: buffer_pool.add_buffer(buffer),
//             channel_id: None,
//         });
//     }
//     return Ok(new_file);
// }

// pub fn read_wav_file_to_float(path: &str) -> Result<audio::Buffer<f32>> {
//     // open wav file with hound
//     let mut reader = hound::WavReader::open(path).map_err(|err| anyhow::anyhow!("Failed to open wav file '{}': {}", path, err))?;
//     let spec = reader.spec();
//     dbg!(spec);

//     // let debug_take = Some(100);
//     let debug_take = usize::MAX;
//     // let debug_take = None;

//     // read float or int samples into float interleaved vector
//     let interleaved_samples: Vec<f32> = match spec.sample_format {
//         hound::SampleFormat::Float => {
//             let iter = reader.samples::<f32>();
//             let iter = iter.take(debug_take);
//             iter.map(|s| s.unwrap()).collect()
//         }
//         hound::SampleFormat::Int => {
//             ensure!(
//                 spec.bits_per_sample <= 24,
//                 "integer PCM with bitdepth {} cannot be represented exactly as float, loss of precision may occur",
//                 spec.bits_per_sample
//             );
//             let iter = reader.samples::<i32>();
//             let iter = iter.take(debug_take);
//             iter.map(|s| s.unwrap() as f32).collect()
//         }
//     };

//     // deinterleaved storage
//     let mut buffer = audio::BufferBuilder::new()
//         .nr_channels(spec.channels.into())
//         // .nr_samples(reader.duration() as usize)
//         .nr_samples(interleaved_samples.len() / spec.channels as usize)
//         .sample_rate(spec.sample_rate)
//         .bit_depth(spec.bits_per_sample.into())
//         .sample_type(spec.sample_format.into())
//         .build::<f32>()?;

//     // deinterleave
//     // NOTE: looping over each channel and 'striding' through the deinterleaved buffer, probably faster
//     // than loopin over the interleaved buffer and jumping between channels?
//     // Maybe it is better to use the iterator of the file and do everyting in one go?
//     for (ch_ix, ch) in buffer.channels_mut().enumerate() {
//         for (sample_ix, sample) in ch.samples_mut().enumerate() {
//             *sample = interleaved_samples[sample_ix * spec.channels as usize + ch_ix];
//         }
//     }

//     Ok(buffer)
// }

mod tests {

    #[allow(unused_imports)]
    use super::*;

    #[allow(unused_imports)]
    use crate::util;

    // #[test]
    // fn test_read_wav_file_to_float() {
    //     #[allow(dead_code)]
    //     let buf = read_wav_file_to_float("/home/emile/repos/rust/wavalyze/data/sine_16_signed_48000_1.wav").unwrap();
    //     // println!("{:?}", buf);
    // }

    // #[test]
    // fn test_read_wav_file_to_buffers() {
    //     let mut pool = BufferPool::new();

    //     // Test with signed 16-bit integer file
    //     let file_i16 = read_wav_file_to_buffers("/home/emile/repos/rust/wavalyze/data/sine_16_signed_48000_1.wav", &mut pool).unwrap();

    //     assert_eq!(file_i16.sample_rate, 48000);
    //     assert_eq!(file_i16.bit_depth, 16);
    //     assert_eq!(file_i16.channels.len(), 1);
    //     let buffer_id_i16 = file_i16.channels[0].buffer;
    //     let sample_buffer_i16 = pool.get_buffer(buffer_id_i16).unwrap();
    //     assert!(matches!(sample_buffer_i16, SampleBuffer::I16(_)));

    //     // Test with 32-bit float file
    //     let file_f32 = read_wav_file_to_buffers(
    //         "/home/emile/repos/rust/wavalyze/data/sine_32_float_48000_1.wav", // Assuming this file exists
    //         &mut pool,
    //     )
    //     .unwrap();

    //     assert_eq!(file_f32.sample_rate, 48000);
    //     assert_eq!(file_f32.bit_depth, 32);
    //     assert_eq!(file_f32.channels.len(), 1);
    //     let buffer_id_f32 = file_f32.channels[0].buffer;
    //     let sample_buffer_f32 = pool.get_buffer(buffer_id_f32).unwrap();
    //     assert!(matches!(sample_buffer_f32, SampleBuffer::F32(_)));
    // }
}

#[cfg(test)]
#[path = "read_interpretation_tests.rs"]
mod interpretation_tests;
