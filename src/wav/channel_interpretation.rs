//! User-selected interpretation of WAV channel indices, independent of sample loading.
//!
//! Raw header metadata remains the caller's property. Resolving a preset only describes
//! roles and expected padding; it never inspects, reorders, or changes audio.

use std::path::Path;

use crate::audio::{Id, Layout};
use serde::{Deserialize, Serialize};
use strum::IntoEnumIterator;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelOrderPreset {
    #[default]
    Automatic,
    AuroIdOrder,
    Unassigned,
}

/// Retain this recipe across loads, rather than retaining a previously resolved mapping.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelInterpretation {
    pub preset: ChannelOrderPreset,
    /// Optional user-selected active layout for Auro ID order.
    #[serde(default, with = "layout_bits")]
    pub active_layout: Option<Layout>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterpretationSource {
    Wavex,
    /// A one-channel file without a WAVEX layout whose name ends in a channel short name,
    /// e.g. `Piece-HLb.wav`. See [`role_from_file_name`].
    FileName,
    /// A one-channel file with no WAVEX layout and no role in its name: plays as Mono.
    MonoAssumed,
    AuroIdOrder {
        assumed: bool,
    },
    Unassigned,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelRole {
    /// Potential speaker at this index, including indices marked as padding.
    pub id: Option<Id>,
    /// Expected padding according to a selected layout, not a measurement of silence.
    pub padding: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedChannelInterpretation {
    pub source: InterpretationSource,
    /// Indexed by the original WAV index, including channels not selected for loading.
    pub channels: Vec<ChannelRole>,
    /// Header-derived for WAVEX; user-selected for Auro ID order; otherwise unknown.
    pub active_layout: Option<Layout>,
    /// Distinct compatible catalog masks, with names/aliases available through `Layout::names`.
    pub candidate_layouts: Vec<Layout>,
}

impl ChannelInterpretation {
    /// Clear a selected layout that is no longer compatible with the header or preset.
    pub fn resolve_and_validate(
        &mut self,
        channel_mask: Option<u32>,
        total_nr_channels: usize,
    ) -> ResolvedChannelInterpretation {
        let resolved = self.resolve(channel_mask, total_nr_channels);
        self.active_layout = if matches!(resolved.source, InterpretationSource::AuroIdOrder { .. })
        {
            resolved.active_layout.clone()
        } else {
            None
        };
        resolved
    }

    /// Like [`Self::resolve_and_validate`], also using the file name for one-channel files.
    pub fn resolve_and_validate_named(
        &mut self,
        channel_mask: Option<u32>,
        total_nr_channels: usize,
        path: Option<&Path>,
    ) -> ResolvedChannelInterpretation {
        let resolved = self.resolve_named(channel_mask, total_nr_channels, path);
        self.active_layout = if matches!(resolved.source, InterpretationSource::AuroIdOrder { .. })
        {
            resolved.active_layout.clone()
        } else {
            None
        };
        resolved
    }

    /// Resolve against the total header channel count, not the number of loaded buffers.
    /// Incompatible explicit layouts are ignored; callers can clear them using this result.
    pub fn resolve(
        &self,
        channel_mask: Option<u32>,
        total_nr_channels: usize,
    ) -> ResolvedChannelInterpretation {
        self.resolve_named(channel_mask, total_nr_channels, None)
    }

    /// Like [`Self::resolve`]. With `Automatic`, a one-channel file takes its role from the file
    /// name when [`role_from_file_name`] finds one, even over a WAVEX mask: split mono files often
    /// carry a tool's default mask (e.g. front centre on every file), while a role suffix is
    /// deliberate. Without a name role and without a mask (or a zero mask) it is Mono.
    pub fn resolve_named(
        &self,
        channel_mask: Option<u32>,
        total_nr_channels: usize,
        path: Option<&Path>,
    ) -> ResolvedChannelInterpretation {
        let wavex_layout = super::channel_mask::layout(channel_mask, total_nr_channels);
        let name_role = path
            .filter(|_| total_nr_channels == 1)
            .and_then(role_from_file_name);
        let source = match self.preset {
            ChannelOrderPreset::Automatic if name_role.is_some() => InterpretationSource::FileName,
            ChannelOrderPreset::Automatic if wavex_layout.is_some() => InterpretationSource::Wavex,
            ChannelOrderPreset::Automatic
                if total_nr_channels == 1 && channel_mask.is_none_or(|mask| mask == 0) =>
            {
                InterpretationSource::MonoAssumed
            }
            ChannelOrderPreset::Automatic if channel_mask.is_none_or(|mask| mask == 0) => {
                InterpretationSource::AuroIdOrder { assumed: true }
            }
            ChannelOrderPreset::AuroIdOrder => InterpretationSource::AuroIdOrder { assumed: false },
            _ => InterpretationSource::Unassigned,
        };
        let candidate_layouts = if matches!(source, InterpretationSource::AuroIdOrder { .. }) {
            Layout::catalog()
                .iter()
                .filter(|layout| {
                    !layout.is_empty()
                        && (u64::BITS - layout.bits().leading_zeros()) as usize == total_nr_channels
                })
                .cloned()
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let active_layout = match source {
            InterpretationSource::Wavex => wavex_layout,
            InterpretationSource::AuroIdOrder { .. } => self
                .active_layout
                .as_ref()
                .filter(|layout| candidate_layouts.contains(layout))
                .cloned(),
            InterpretationSource::FileName
            | InterpretationSource::MonoAssumed
            | InterpretationSource::Unassigned => None,
        };
        let mut channels = vec![
            ChannelRole {
                id: None,
                padding: false,
            };
            total_nr_channels
        ];
        match source {
            InterpretationSource::Wavex => {
                for (index, channel) in channels.iter_mut().enumerate() {
                    channel.id =
                        super::channel_mask::channel_id(channel_mask, total_nr_channels, index);
                }
            }
            InterpretationSource::AuroIdOrder { .. } => {
                // Match explicit values rather than relying on enum or JSON iteration order.
                for id in Id::iter() {
                    if let Some(channel) = channels.get_mut(id as usize) {
                        channel.id = Some(id);
                    }
                }
                if let Some(layout) = &active_layout {
                    for (index, channel) in channels.iter_mut().enumerate() {
                        channel.padding = layout.bits() & (1u64 << index) == 0;
                    }
                }
            }
            InterpretationSource::FileName => channels[0].id = name_role,
            InterpretationSource::MonoAssumed => channels[0].id = Some(Id::Mono),
            InterpretationSource::Unassigned => {}
        }
        ResolvedChannelInterpretation {
            source,
            channels,
            active_layout,
            candidate_layouts,
        }
    }
}

/// The channel role a file name ends in: the last part of the file stem after `-`, `_` or a
/// space (or the whole stem), matched case-insensitively against the channel short names
/// (`Piece-HLb.wav` is HeightLeftBack), plus aliases such as `LFE1`.
pub fn role_from_file_name(path: &Path) -> Option<Id> {
    split_role_suffix(path).map(|(_, role)| role)
}

/// The file stem without its role suffix and separator, and the role:
/// `Piece-48k-HLb.wav` gives `("Piece-48k", HeightLeftBack)`. See [`role_from_file_name`].
pub fn split_role_suffix(path: &Path) -> Option<(&str, Id)> {
    let stem = path.file_stem()?.to_str()?;
    let suffix = stem.rsplit(['-', '_', ' ']).next()?;
    const ALIASES: [(&str, Id); 1] = [("LFE1", Id::LFE)];
    let role = ALIASES
        .iter()
        .find(|(alias, _)| alias.eq_ignore_ascii_case(suffix))
        .map(|(_, id)| *id)
        .or_else(|| Id::iter().find(|id| id.short_name().eq_ignore_ascii_case(suffix)))?;
    let base = stem[..stem.len() - suffix.len()].trim_end_matches(['-', '_', ' ']);
    Some((base, role))
}

// Serialize the selection as an internal layout mask, independently of bitflags formatting.
mod layout_bits {
    use super::*;

    pub fn serialize<S: serde::Serializer>(
        layout: &Option<Layout>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        layout.as_ref().map(Layout::bits).serialize(serializer)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Layout>, D::Error> {
        Ok(Option::<u64>::deserialize(deserializer)?.map(Layout::from_bits_retain))
    }
}

#[cfg(test)]
#[path = "channel_interpretation_tests.rs"]
mod tests;
