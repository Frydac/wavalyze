//! Downmix: which input channel goes to which output channel, at what gain.
//!
//! Two layers:
//! - A [`DownmixPlan`] maps one layout to another in roles only: a list of [`RoleWire`]s
//!   ("C -> L at -3 dB"). It knows nothing about files, tracks or devices, and prints for checking.
//!   A [`DownmixEngine`] produces plans; [`StereoDownmix`] holds the default gains.
//! - [`bind`] resolves a plan onto concrete inputs (tracks, by position) and outputs (device
//!   channels, by index), giving the index-level [`Wire`]s the mixer applies. Manual overrides such
//!   as [`ChannelPair`] (and later the speaker grid) produce index wires directly.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::audio::{Id, db::gain_to_db};

/// -3 dB as a linear gain (1/√2).
pub const MINUS_3_DB: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Output roles of a stereo output, by output index.
pub const STEREO_OUTPUTS: [Id; 2] = [Id::Left, Id::Right];

/// One input role to one output role, with a linear gain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoleWire {
    pub from: Id,
    pub to: Id,
    pub gain: f32,
}

impl RoleWire {
    pub fn new(from: Id, to: Id, gain: f32) -> Self {
        Self { from, to, gain }
    }
}

impl fmt::Display for RoleWire {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:>4} -> {:<4} {:+.1} dB",
            self.from.short_name(),
            self.to.short_name(),
            gain_to_db(self.gain)
        )
    }
}

/// How one layout maps onto another, in roles. Input roles without a wire are dropped.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DownmixPlan {
    pub wires: Vec<RoleWire>,
}

impl DownmixPlan {
    pub fn wires_from(&self, from: Id) -> impl Iterator<Item = &RoleWire> {
        self.wires.iter().filter(move |w| w.from == from)
    }
}

impl fmt::Display for DownmixPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for wire in &self.wires {
            writeln!(f, "{wire}")?;
        }
        Ok(())
    }
}

/// Produces a plan from the input roles to the output roles.
pub trait DownmixEngine {
    fn plan(&self, inputs: &[Id], outputs: &[Id]) -> DownmixPlan;
}

/// Where mono plays: tracks with the Mono role, and tracks without a role.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MonoTarget {
    /// On L and R at 0 dB, also when the output has a centre channel.
    #[default]
    LeftRight,
    /// On C at 0 dB when the output has one, otherwise on L and R.
    CenterWhenAvailable,
}

/// What the stereo downmix does with LFE channels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LfeDownmix {
    /// -3 dB to L and R; with both LFE and LFE2, LFE to L and LFE2 to R.
    #[default]
    MinusThreeDb,
    /// Not heard.
    LeftOut,
}

/// Default downmix to L and R, with ITU-style gains:
/// - front left/right (L, R, LC, RC, Lw, Rw): 0 dB to their side;
/// - centre channels (C, Cs, and centred heights/bottoms): -3 dB to L and R;
/// - surrounds, backs, heights and bottoms: -3 dB to their side;
/// - LFE: see [`LfeDownmix`];
/// - Mono: see [`MonoTarget`].
///
/// Only the L, R (and for mono, C) outputs are used, whatever else the output has.
/// No clip protection: the master gain and a clip indicator handle that.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StereoDownmix {
    pub mono: MonoTarget,
    pub lfe: LfeDownmix,
}

impl From<MonoTarget> for StereoDownmix {
    fn from(mono: MonoTarget) -> Self {
        Self {
            mono,
            lfe: LfeDownmix::default(),
        }
    }
}

impl DownmixEngine for StereoDownmix {
    fn plan(&self, inputs: &[Id], outputs: &[Id]) -> DownmixPlan {
        let mono_on_center =
            self.mono == MonoTarget::CenterWhenAvailable && outputs.contains(&Id::Center);
        let lfe_pair = inputs.contains(&Id::LFE) && inputs.contains(&Id::LFE2);
        let mut wires = Vec::new();
        let mut seen = Vec::new();
        for &from in inputs {
            // One set of wires per role, also when several inputs share it.
            if seen.contains(&from) {
                continue;
            }
            seen.push(from);
            let target = match (stereo_target(from), self.lfe) {
                (StereoTarget::Lfe, LfeDownmix::LeftOut) => StereoTarget::Dropped,
                (StereoTarget::Lfe, LfeDownmix::MinusThreeDb) if lfe_pair => {
                    if from == Id::LFE {
                        StereoTarget::Left(MINUS_3_DB)
                    } else {
                        StereoTarget::Right(MINUS_3_DB)
                    }
                }
                (StereoTarget::Lfe, LfeDownmix::MinusThreeDb) => StereoTarget::Both(MINUS_3_DB),
                (target, _) => target,
            };
            match target {
                StereoTarget::Left(gain) => wires.push(RoleWire::new(from, Id::Left, gain)),
                StereoTarget::Right(gain) => wires.push(RoleWire::new(from, Id::Right, gain)),
                StereoTarget::Both(gain) => {
                    wires.push(RoleWire::new(from, Id::Left, gain));
                    wires.push(RoleWire::new(from, Id::Right, gain));
                }
                StereoTarget::Mono if mono_on_center => {
                    wires.push(RoleWire::new(from, Id::Center, 1.0));
                }
                StereoTarget::Mono => {
                    wires.push(RoleWire::new(from, Id::Left, 1.0));
                    wires.push(RoleWire::new(from, Id::Right, 1.0));
                }
                StereoTarget::Dropped | StereoTarget::Lfe => {}
            }
        }
        DownmixPlan { wires }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum StereoTarget {
    Left(f32),
    Right(f32),
    Both(f32),
    Mono,
    /// Depends on [`LfeDownmix`] and on whether LFE2 is present.
    Lfe,
    Dropped,
}

fn stereo_target(id: Id) -> StereoTarget {
    use StereoTarget::{Both, Left, Lfe, Mono, Right};
    // Exhaustive on purpose: a new channel id must get an explicit place in the downmix.
    match id {
        Id::Left | Id::LeftCenter | Id::LeftWide => Left(1.0),
        Id::Right | Id::RightCenter | Id::RightWide => Right(1.0),
        Id::LeftSurround
        | Id::LeftBack
        | Id::HeightLeft
        | Id::HeightLeftSurround
        | Id::HeightLeftBack
        | Id::BottomLeft
        | Id::BottomLeftSurround
        | Id::TopLeft => Left(MINUS_3_DB),
        Id::RightSurround
        | Id::RightBack
        | Id::HeightRight
        | Id::HeightRightSurround
        | Id::HeightRightBack
        | Id::BottomRight
        | Id::BottomRightSurround
        | Id::TopRight => Right(MINUS_3_DB),
        Id::Center
        | Id::CenterSurround
        | Id::HeightCenter
        | Id::Top
        | Id::HeightCenterSurround
        | Id::BottomCenter => Both(MINUS_3_DB),
        Id::Mono => Mono,
        Id::LFE | Id::LFE2 => Lfe,
    }
}

/// Roles for the tracks of one source (e.g. one file). Two tracks without any role become L/R;
/// otherwise a track without a role plays as Mono.
pub fn resolve_roles(roles: &[Option<Id>]) -> Vec<Id> {
    if roles.len() == 2 && roles.iter().all(Option::is_none) {
        return STEREO_OUTPUTS.to_vec();
    }
    roles.iter().map(|role| role.unwrap_or(Id::Mono)).collect()
}

/// One input (track position) to one output channel index, with a linear gain.
/// This is what the mixer applies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wire {
    pub input: usize,
    pub output: usize,
    pub gain: f32,
}

impl Wire {
    pub fn new(input: usize, output: usize, gain: f32) -> Self {
        Self {
            input,
            output,
            gain,
        }
    }
}

/// Resolve a plan onto concrete inputs and outputs: `inputs[i]` is the role of input `i`,
/// `outputs[o]` the role of output channel `o`. Wires to roles the output lacks are dropped.
pub fn bind(plan: &DownmixPlan, inputs: &[Id], outputs: &[Id]) -> Vec<Wire> {
    let mut wires = Vec::new();
    for (input, &from) in inputs.iter().enumerate() {
        for role_wire in plan.wires_from(from) {
            for (output, _) in outputs
                .iter()
                .enumerate()
                .filter(|(_, to)| **to == role_wire.to)
            {
                wires.push(Wire::new(input, output, role_wire.gain));
            }
        }
    }
    wires
}

/// Plays two chosen inputs unchanged on stereo outputs 0 and 1, e.g. to listen to one pair of a
/// multichannel file. Both may be the same input, to hear it on both sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelPair {
    pub left: usize,
    pub right: usize,
}

impl ChannelPair {
    /// Inputs at or beyond `nr_inputs` produce no wire.
    pub fn wires(&self, nr_inputs: usize) -> Vec<Wire> {
        [(self.left, 0), (self.right, 1)]
            .into_iter()
            .filter(|(input, _)| *input < nr_inputs)
            .map(|(input, output)| Wire::new(input, output, 1.0))
            .collect()
    }
}

#[cfg(test)]
#[path = "downmix_tests.rs"]
mod tests;
