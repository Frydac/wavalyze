//! Speaker roles of a device's output channels, so routing by role works once a speaker setup
//! is labelled. Saved per device in the output settings.

use std::collections::BTreeMap;

use strum::IntoEnumIterator;

use crate::audio::channel::Id;

/// Role of each output channel, by index; `None` is unlabelled.
pub type OutputRoles = Vec<Option<Id>>;

/// The order a host gives the outputs of a 5.1 or 7.1 device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ChannelOrder {
    /// WAV (and most hosts): L R C LFE, then the surrounds.
    #[default]
    Wav,
    /// ALSA (and JACK, which shows the ALSA hardware order): L R, the rear pair, C LFE, then for
    /// 7.1 the sides. Checked through PipeWire's ALSA plugin: 6 channels are FL FR RL RR FC LFE.
    Alsa,
}

impl ChannelOrder {
    /// The order of the host with this name (as cpal names it).
    pub fn for_host(name: &str) -> Self {
        match name {
            "ALSA" | "JACK" => Self::Alsa,
            _ => Self::Wav,
        }
    }
}

/// The usual layout for `nr_outputs` channels in the host's `order`: stereo, 5.1 and 7.1; other
/// counts get L and R on the first two outputs and leave the rest unlabelled.
pub fn default_roles(nr_outputs: usize, order: ChannelOrder) -> OutputRoles {
    use Id::*;
    match (order, nr_outputs) {
        (ChannelOrder::Alsa, 6) => {
            return [Left, Right, LeftSurround, RightSurround, Center, LFE]
                .map(Some)
                .to_vec();
        }
        (ChannelOrder::Alsa, 8) => {
            return [
                Left,
                Right,
                LeftBack,
                RightBack,
                Center,
                LFE,
                LeftSurround,
                RightSurround,
            ]
            .map(Some)
            .to_vec();
        }
        _ => {}
    }
    let mask = match nr_outputs {
        2 => Some(0x3),
        6 => Some(0x60f),
        8 => Some(0x63f),
        _ => None,
    };
    (0..nr_outputs)
        .map(|index| match mask {
            Some(mask) => crate::wav::channel_mask::channel_id(Some(mask), nr_outputs, index),
            None => [Id::Left, Id::Right].get(index).copied(),
        })
        .collect()
}

/// Roles the downmix plays on: the labelled roles when some output is labelled L and some
/// output R, else L and R on the first two outputs (`true`: this fallback was used).
pub fn downmix_outputs(roles: &[Option<Id>]) -> (OutputRoles, bool) {
    let has = |role| roles.contains(&Some(role));
    if has(Id::Left) && has(Id::Right) {
        (roles.to_vec(), false)
    } else {
        let fallback = (0..roles.len())
            .map(|index| [Id::Left, Id::Right].get(index).copied())
            .collect();
        (fallback, true)
    }
}

/// Output labels per device (key: [`super::OutputConfig::device_key`]). A device without an
/// entry uses [`default_roles`]. Stored as short names (`""`: unlabelled), as TOML has no null.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
pub struct OutputLabels(BTreeMap<String, Vec<String>>);

impl OutputLabels {
    /// Roles of the `nr_outputs` outputs of `device`, and whether the user set them (`false`:
    /// the defaults). Extra outputs beyond the saved ones are unlabelled.
    pub fn roles(
        &self,
        device: &str,
        nr_outputs: usize,
        order: ChannelOrder,
    ) -> (OutputRoles, bool) {
        match self.0.get(device) {
            Some(names) => {
                let roles = (0..nr_outputs)
                    .map(|index| names.get(index).and_then(|name| role_from_short_name(name)))
                    .collect();
                (roles, true)
            }
            None => (default_roles(nr_outputs, order), false),
        }
    }

    /// Label output `index` of `device` (with `nr_outputs` outputs). A role is on one output
    /// only, so another output with this role loses it.
    pub fn set(
        &mut self,
        device: &str,
        nr_outputs: usize,
        index: usize,
        role: Option<Id>,
        order: ChannelOrder,
    ) {
        let (mut roles, _) = self.roles(device, nr_outputs.max(index + 1), order);
        if role.is_some() {
            for other in roles.iter_mut().filter(|r| **r == role) {
                *other = None;
            }
        }
        roles[index] = role;
        // Keep labels saved for outputs beyond the current count (another channel setting).
        let mut names: Vec<String> = self.0.get(device).cloned().unwrap_or_default();
        names.resize(names.len().max(roles.len()), String::new());
        for (name, role) in names.iter_mut().zip(&roles) {
            *name = role.map(|r| r.short_name().to_owned()).unwrap_or_default();
        }
        self.0.insert(device.to_owned(), names);
    }

    /// Back to the default labels for `device`.
    pub fn reset(&mut self, device: &str) {
        self.0.remove(device);
    }
}

pub(crate) fn role_from_short_name(name: &str) -> Option<Id> {
    Id::iter().find(|id| id.short_name() == name)
}

#[cfg(test)]
#[path = "output_labels_tests.rs"]
mod tests;
