//! Downmix: which input channel goes to which output channel, at what gain.
//!
//! Two layers:
//! - A [`DownmixPlan`] maps one layout to another in roles only: a list of [`RoleWire`]s
//!   ("C -> L at -3 dB"). It knows nothing about files, tracks or devices, and prints for checking.
//!   A [`DownmixEngine`] produces plans; [`DefaultDownmix`] makes the defaults for any output layout.
//! - [`bind`] resolves a plan onto concrete inputs (tracks, by position) and outputs (device
//!   channels, by index), giving the index-level [`Wire`]s the mixer applies. Manual overrides such
//!   as [`ChannelPair`] (and later the speaker grid) produce index wires directly.

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};

use crate::{
    audio::{
        Id,
        db::{db_to_gain, gain_to_db},
    },
    playback::output_labels::role_from_short_name,
};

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

/// What the downmix does with LFE channels when the output has no LFE.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LfeDownmix {
    /// -3 dB to L and R; with both LFE and LFE2, LFE to L and LFE2 to R.
    #[default]
    MinusThreeDb,
    /// Not heard.
    LeftOut,
}

/// -6 dB as a linear gain.
pub const MINUS_6_DB: f32 = 0.5;

/// The default downmix from any input layout to any output layout. A role the output has plays
/// there at 0 dB. The others fold step by step, layer by layer (bottom, top, height, then the
/// middle layer's backs and surrounds, then its front), each step to roles closer to the output;
/// a step's gain multiplies along the chain, and gains of chains ending on one output add up:
/// - bottom: BLs to Ls (to BL when the output has bottom fronts but no surrounds), BC to C (to
///   BL and BR at -3 dB when it has bottom fronts), BL to L; all others 0 dB;
/// - top: TL to T, else to HL (and HLs at -3 dB each when the output has height surrounds), else
///   to L (and Ls at -3 dB each); T to TL and TR at -3 dB, else to HL, HR, HLs and HRs at -6 dB
///   (to HC when the output has no height surrounds), else to L, R, Ls and Rs at -6 dB (to C when
///   it has no surrounds);
/// - height: heights fold down (HL to L, HLs to Ls, HLb to Lb, HC to C, HCs to Cs, all 0 dB),
///   except when the output has no middle-layer surrounds, backs or Cs: then HLs and HLb fold to
///   the front heights. HC splits over HL and HR at -3 dB when the output has them; HLb goes to
///   HLs when it has those;
/// - middle: Cs to Lb and Rb at -3 dB when the output has backs, surrounds or front heights,
///   else to L and R at -6 dB; Lb to Ls at 0 dB (also to Cs, at -3 dB each, when the output has
///   Cs and surrounds), else to L at -3 dB; Ls to Cs at 0 dB, else to L at -3 dB;
/// - front: Lw to L at 0 dB; LC to L and C at -3 dB each when the output has C, else to L at
///   0 dB; C to L and R at -3 dB.
///
/// So HLs on a stereo output plays on L at -3 dB (HLs to Ls at 0 dB, Ls to L at -3 dB). LFE
/// plays on an LFE output (LFE2 on LFE when there is no LFE2, and the other way round), else see
/// [`LfeDownmix`]. Mono plays on an M output, else see [`MonoTarget`].
///
/// No clip protection: the master gain and a clip indicator handle that.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DefaultDownmix {
    pub mono: MonoTarget,
    pub lfe: LfeDownmix,
}

impl From<MonoTarget> for DefaultDownmix {
    fn from(mono: MonoTarget) -> Self {
        Self {
            mono,
            lfe: LfeDownmix::default(),
        }
    }
}

impl DownmixEngine for DefaultDownmix {
    fn plan(&self, inputs: &[Id], outputs: &[Id]) -> DownmixPlan {
        let mut wires = Vec::new();
        let mut seen = Vec::new();
        for &from in inputs {
            // One set of wires per role, also when several inputs share it.
            if seen.contains(&from) {
                continue;
            }
            seen.push(from);
            let targets = if outputs.contains(&from) {
                vec![(from, 1.0)]
            } else {
                match from {
                    Id::Mono => self.mono_targets(outputs),
                    Id::LFE | Id::LFE2 => self.lfe_targets(from, inputs, outputs),
                    _ => fold(from, outputs),
                }
            };
            wires.extend(
                targets
                    .into_iter()
                    .map(|(to, gain)| RoleWire::new(from, to, gain)),
            );
        }
        DownmixPlan { wires }
    }
}

impl DefaultDownmix {
    fn mono_targets(&self, outputs: &[Id]) -> Vec<(Id, f32)> {
        if self.mono == MonoTarget::CenterWhenAvailable && outputs.contains(&Id::Center) {
            vec![(Id::Center, 1.0)]
        } else {
            vec![(Id::Left, 1.0), (Id::Right, 1.0)]
        }
    }

    fn lfe_targets(&self, from: Id, inputs: &[Id], outputs: &[Id]) -> Vec<(Id, f32)> {
        let other = if from == Id::LFE { Id::LFE2 } else { Id::LFE };
        if outputs.contains(&other) {
            return vec![(other, 1.0)];
        }
        match self.lfe {
            LfeDownmix::LeftOut => vec![],
            LfeDownmix::MinusThreeDb if inputs.contains(&other) => {
                let side = if from == Id::LFE { Id::Left } else { Id::Right };
                vec![(side, MINUS_3_DB)]
            }
            LfeDownmix::MinusThreeDb => vec![(Id::Left, MINUS_3_DB), (Id::Right, MINUS_3_DB)],
        }
    }
}

/// Where `from`, a speaker role the output lacks, plays: the output roles and their gains.
fn fold(from: Id, outputs: &[Id]) -> Vec<(Id, f32)> {
    let steps = Cascade::new(from, outputs).steps;
    // Follow the steps in order, as each moves a role to roles closer to the output.
    let mut gains: Vec<(Id, f32)> = vec![(from, 1.0)];
    for (src, dst, gain) in steps {
        let Some(at_src) = gains.iter().find(|(id, _)| *id == src).map(|(_, g)| *g) else {
            continue;
        };
        match gains.iter_mut().find(|(id, _)| *id == dst) {
            Some((_, g)) => *g += at_src * gain,
            None => gains.push((dst, at_src * gain)),
        }
    }
    gains.retain(|(id, gain)| outputs.contains(id) && *gain != 0.0);
    gains
}

/// The fold steps for one role: (from, to, gain), in the order they apply.
struct Cascade<'a> {
    outputs: &'a [Id],
    /// Roles still to place: the input role, then the roles it was moved to.
    current: Vec<Id>,
    steps: Vec<(Id, Id, f32)>,
}

impl<'a> Cascade<'a> {
    fn new(from: Id, outputs: &'a [Id]) -> Self {
        let mut cascade = Self {
            outputs,
            current: vec![from],
            steps: Vec::new(),
        };
        cascade.bottom();
        cascade.top();
        cascade.height();
        cascade.middle();
        cascade.front();
        cascade
    }

    fn out(&self, id: Id) -> bool {
        self.outputs.contains(&id)
    }

    fn out_pair(&self, a: Id, b: Id) -> bool {
        self.out(a) && self.out(b)
    }

    /// `id` is to be placed: present, and not an output role.
    fn todo(&self, id: Id) -> bool {
        self.current.contains(&id) && !self.out(id)
    }

    fn step(&mut self, src: Id, dsts: &[(Id, f32)]) {
        self.current.retain(|&id| id != src);
        for &(dst, gain) in dsts {
            self.steps.push((src, dst, gain));
            if !self.current.contains(&dst) {
                self.current.push(dst);
            }
        }
    }

    fn bottom(&mut self) {
        use Id::*;
        for (bs, b, s) in [
            (BottomLeftSurround, BottomLeft, LeftSurround),
            (BottomRightSurround, BottomRight, RightSurround),
        ] {
            if self.todo(bs) {
                let to = if self.out_pair(BottomLeft, BottomRight)
                    && !self.out_pair(LeftSurround, RightSurround)
                {
                    b
                } else {
                    s
                };
                self.step(bs, &[(to, 1.0)]);
            }
        }
        if self.todo(BottomCenter) {
            if self.out_pair(BottomLeft, BottomRight) {
                self.step(
                    BottomCenter,
                    &[(BottomLeft, MINUS_3_DB), (BottomRight, MINUS_3_DB)],
                );
            } else {
                self.step(BottomCenter, &[(Center, 1.0)]);
            }
        }
        for (b, x) in [(BottomLeft, Left), (BottomRight, Right)] {
            if self.todo(b) {
                self.step(b, &[(x, 1.0)]);
            }
        }
    }

    fn top(&mut self) {
        use Id::*;
        let height_fronts = self.out_pair(HeightLeft, HeightRight);
        let height_surrounds = self.out_pair(HeightLeftSurround, HeightRightSurround);
        let surrounds = self.out_pair(LeftSurround, RightSurround);
        for (t, h, hs, x, xs) in [
            (TopLeft, HeightLeft, HeightLeftSurround, Left, LeftSurround),
            (
                TopRight,
                HeightRight,
                HeightRightSurround,
                Right,
                RightSurround,
            ),
        ] {
            if !self.todo(t) {
                continue;
            }
            if self.out(Top) {
                self.step(t, &[(Top, 1.0)]);
            } else if height_fronts && height_surrounds {
                self.step(t, &[(h, MINUS_3_DB), (hs, MINUS_3_DB)]);
            } else if height_fronts {
                self.step(t, &[(h, 1.0)]);
            } else if surrounds {
                self.step(t, &[(x, MINUS_3_DB), (xs, MINUS_3_DB)]);
            } else {
                self.step(t, &[(x, 1.0)]);
            }
        }
        if self.todo(Top) {
            if self.out_pair(TopLeft, TopRight) {
                self.step(Top, &[(TopLeft, MINUS_3_DB), (TopRight, MINUS_3_DB)]);
            } else if height_fronts || self.out(HeightCenter) {
                if height_surrounds && height_fronts {
                    self.step(
                        Top,
                        &[
                            (HeightLeft, MINUS_6_DB),
                            (HeightRight, MINUS_6_DB),
                            (HeightLeftSurround, MINUS_6_DB),
                            (HeightRightSurround, MINUS_6_DB),
                        ],
                    );
                } else {
                    // Without height surrounds; with them but without front heights, root's
                    // "trio" (HC and the height surrounds) is not a default.
                    self.step(Top, &[(HeightCenter, 1.0)]);
                }
            } else if surrounds {
                self.step(
                    Top,
                    &[
                        (Left, MINUS_6_DB),
                        (Right, MINUS_6_DB),
                        (LeftSurround, MINUS_6_DB),
                        (RightSurround, MINUS_6_DB),
                    ],
                );
            } else {
                self.step(Top, &[(Center, 1.0)]);
            }
        }
    }

    fn height(&mut self) {
        use Id::*;
        let height_fronts = self.out_pair(HeightLeft, HeightRight);
        let height_surrounds = self.out_pair(HeightLeftSurround, HeightRightSurround);
        let height_backs = self.out_pair(HeightLeftBack, HeightRightBack);
        // Height surrounds and backs fold to the front heights only when the middle layer has no
        // rear to take them.
        let to_fronts = !(self.out_pair(LeftSurround, RightSurround)
            || self.out(CenterSurround)
            || self.out_pair(LeftBack, RightBack));
        if self.todo(HeightCenterSurround) {
            if height_backs || height_surrounds || (height_fronts && to_fronts) {
                self.step(
                    HeightCenterSurround,
                    &[(HeightLeftBack, MINUS_3_DB), (HeightRightBack, MINUS_3_DB)],
                );
            } else {
                self.step(HeightCenterSurround, &[(CenterSurround, 1.0)]);
            }
        }
        for (hb, hs, b) in [
            (HeightLeftBack, HeightLeftSurround, LeftBack),
            (HeightRightBack, HeightRightSurround, RightBack),
        ] {
            if !self.todo(hb) {
                continue;
            }
            if self.out(HeightCenterSurround) && height_surrounds {
                self.step(hb, &[(HeightCenterSurround, MINUS_3_DB), (hs, MINUS_3_DB)]);
            } else if height_surrounds || (height_fronts && to_fronts) {
                self.step(hb, &[(hs, 1.0)]);
            } else {
                self.step(hb, &[(b, 1.0)]);
            }
        }
        for (hs, h, s) in [
            (HeightLeftSurround, HeightLeft, LeftSurround),
            (HeightRightSurround, HeightRight, RightSurround),
        ] {
            if self.todo(hs) {
                let to = if height_fronts && to_fronts { h } else { s };
                self.step(hs, &[(to, 1.0)]);
            }
        }
        if self.todo(HeightCenter) {
            if height_fronts {
                self.step(
                    HeightCenter,
                    &[(HeightLeft, MINUS_3_DB), (HeightRight, MINUS_3_DB)],
                );
            } else {
                self.step(HeightCenter, &[(Center, 1.0)]);
            }
        }
        for (h, x) in [(HeightLeft, Left), (HeightRight, Right)] {
            if self.todo(h) {
                self.step(h, &[(x, 1.0)]);
            }
        }
    }

    fn middle(&mut self) {
        use Id::*;
        let surrounds = self.out_pair(LeftSurround, RightSurround);
        let backs = self.out_pair(LeftBack, RightBack);
        let height_fronts = self.out_pair(HeightLeft, HeightRight);
        if self.todo(CenterSurround) {
            if backs || surrounds || height_fronts {
                self.step(
                    CenterSurround,
                    &[(LeftBack, MINUS_3_DB), (RightBack, MINUS_3_DB)],
                );
            } else {
                self.step(CenterSurround, &[(Left, MINUS_6_DB), (Right, MINUS_6_DB)]);
            }
        }
        for (b, s, x) in [
            (LeftBack, LeftSurround, Left),
            (RightBack, RightSurround, Right),
        ] {
            if !self.todo(b) {
                continue;
            }
            if self.out(CenterSurround) && surrounds {
                self.step(b, &[(CenterSurround, MINUS_3_DB), (s, MINUS_3_DB)]);
            } else if self.out(CenterSurround) || surrounds || height_fronts {
                self.step(b, &[(s, 1.0)]);
            } else {
                self.step(b, &[(x, MINUS_3_DB)]);
            }
        }
        for (s, x) in [(LeftSurround, Left), (RightSurround, Right)] {
            if !self.todo(s) {
                continue;
            }
            if self.out(CenterSurround) {
                self.step(s, &[(CenterSurround, 1.0)]);
            } else {
                self.step(s, &[(x, MINUS_3_DB)]);
            }
        }
    }

    fn front(&mut self) {
        use Id::*;
        for (w, x) in [(LeftWide, Left), (RightWide, Right)] {
            if self.todo(w) {
                self.step(w, &[(x, 1.0)]);
            }
        }
        let centre_and_fronts = self.out(Center) && self.out_pair(Left, Right);
        for (c, x) in [(LeftCenter, Left), (RightCenter, Right)] {
            if !self.todo(c) {
                continue;
            }
            if centre_and_fronts {
                self.step(c, &[(Center, MINUS_3_DB), (x, MINUS_3_DB)]);
            } else {
                self.step(c, &[(x, 1.0)]);
            }
        }
        if self.todo(Center) {
            self.step(Center, &[(Left, MINUS_3_DB), (Right, MINUS_3_DB)]);
        }
    }
}

/// The user's changes to the default downmix, per output layout (the set of output roles, so
/// devices labelled alike share them). Only changed cells are kept: a gain in dB, `-inf` for not
/// connected. Stored as `"layout" = { "C>L" = -3.0 }`, layout roles in channel id order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DownmixOverrides(BTreeMap<String, BTreeMap<String, f32>>);

impl DownmixOverrides {
    /// Key of an output layout: its roles in channel id order, by short name.
    pub fn layout_key(outputs: &[Id]) -> String {
        let mut roles = outputs.to_vec();
        roles.sort_by_key(|&id| id as u32);
        roles.dedup();
        roles
            .iter()
            .map(Id::short_name)
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn cell_key(from: Id, to: Id) -> String {
        format!("{}>{}", from.short_name(), to.short_name())
    }

    /// The changed cells for the layout `outputs`: (from, to, linear gain; 0: not connected).
    pub fn cells(&self, outputs: &[Id]) -> Vec<(Id, Id, f32)> {
        let Some(cells) = self.0.get(&Self::layout_key(outputs)) else {
            return vec![];
        };
        cells
            .iter()
            .filter_map(|(key, &db)| {
                let (from, to) = key.split_once('>')?;
                let from = role_from_short_name(from)?;
                let to = role_from_short_name(to)?;
                Some((from, to, db_to_gain(db)))
            })
            .collect()
    }

    /// The changed gain from `from` to `to` in dB (`-inf`: not connected), if any.
    pub fn get(&self, outputs: &[Id], from: Id, to: Id) -> Option<f32> {
        self.0
            .get(&Self::layout_key(outputs))?
            .get(&Self::cell_key(from, to))
            .copied()
    }

    /// Change one cell: a gain in dB, `-inf` for not connected.
    pub fn set(&mut self, outputs: &[Id], from: Id, to: Id, db: f32) {
        self.0
            .entry(Self::layout_key(outputs))
            .or_default()
            .insert(Self::cell_key(from, to), db);
    }

    /// Back to the default for one cell.
    pub fn reset(&mut self, outputs: &[Id], from: Id, to: Id) {
        let key = Self::layout_key(outputs);
        if let Some(cells) = self.0.get_mut(&key) {
            cells.remove(&Self::cell_key(from, to));
            if cells.is_empty() {
                self.0.remove(&key);
            }
        }
    }

    /// Back to the defaults for the whole layout.
    pub fn reset_layout(&mut self, outputs: &[Id]) {
        self.0.remove(&Self::layout_key(outputs));
    }
}

/// The downmix as played: the defaults with the user's changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Downmix {
    pub defaults: DefaultDownmix,
    pub overrides: DownmixOverrides,
}

impl From<DefaultDownmix> for Downmix {
    fn from(defaults: DefaultDownmix) -> Self {
        Self {
            defaults,
            overrides: DownmixOverrides::default(),
        }
    }
}

impl From<MonoTarget> for Downmix {
    fn from(mono: MonoTarget) -> Self {
        DefaultDownmix::from(mono).into()
    }
}

impl DownmixEngine for Downmix {
    fn plan(&self, inputs: &[Id], outputs: &[Id]) -> DownmixPlan {
        let mut plan = self.defaults.plan(inputs, outputs);
        for (from, to, gain) in self.overrides.cells(outputs) {
            if !inputs.contains(&from) || !outputs.contains(&to) {
                continue;
            }
            let existing = plan.wires.iter().position(|w| w.from == from && w.to == to);
            match (existing, gain > 0.0) {
                (Some(i), true) => plan.wires[i].gain = gain,
                (Some(i), false) => {
                    plan.wires.remove(i);
                }
                (None, true) => {
                    // After the role's other wires, to keep the plan grouped by role.
                    let at = plan
                        .wires
                        .iter()
                        .rposition(|w| w.from == from)
                        .map_or(plan.wires.len(), |i| i + 1);
                    plan.wires.insert(at, RoleWire::new(from, to, gain));
                }
                (None, false) => {}
            }
        }
        plan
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
