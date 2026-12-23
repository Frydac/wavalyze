use super::*;
use crate::audio::Id::*;

const M3: f32 = MINUS_3_DB;
const FIVE_ONE: [crate::audio::Id; 6] = [Left, Right, Center, LFE, LeftSurround, RightSurround];

fn rw(from: crate::audio::Id, to: crate::audio::Id, gain: f32) -> RoleWire {
    RoleWire::new(from, to, gain)
}

fn w(input: usize, output: usize, gain: f32) -> Wire {
    Wire::new(input, output, gain)
}

fn stereo_plan(inputs: &[crate::audio::Id]) -> DownmixPlan {
    StereoDownmix::default().plan(inputs, &STEREO_OUTPUTS)
}

#[test]
fn minus_3_db_is_half_power() {
    assert!((MINUS_3_DB * MINUS_3_DB - 0.5).abs() < 1e-6);
}

#[test]
fn stereo_plan_passes_stereo_through() {
    assert_eq!(
        stereo_plan(&[Left, Right]).wires,
        vec![rw(Left, Left, 1.0), rw(Right, Right, 1.0)]
    );
}

#[test]
fn five_one_plan_uses_itu_gains_and_lfe_at_minus_3_db() {
    assert_eq!(
        stereo_plan(&FIVE_ONE).wires,
        vec![
            rw(Left, Left, 1.0),
            rw(Right, Right, 1.0),
            rw(Center, Left, M3),
            rw(Center, Right, M3),
            rw(LFE, Left, M3),
            rw(LFE, Right, M3),
            rw(LeftSurround, Left, M3),
            rw(RightSurround, Right, M3),
        ]
    );
}

#[test]
fn lfe_can_be_left_out_and_lfe2_takes_the_right_side() {
    let left_out = StereoDownmix {
        lfe: LfeDownmix::LeftOut,
        ..Default::default()
    };
    let plan = left_out.plan(&[LFE, LFE2], &STEREO_OUTPUTS);
    assert!(plan.wires.is_empty());
    assert_eq!(
        stereo_plan(&[LFE, LFE2]).wires,
        vec![rw(LFE, Left, M3), rw(LFE2, Right, M3)]
    );
    // LFE2 alone (no LFE): both sides.
    assert_eq!(
        stereo_plan(&[LFE2]).wires,
        vec![rw(LFE2, Left, M3), rw(LFE2, Right, M3)]
    );
}

#[test]
fn plan_prints_one_wire_per_line_in_db() {
    let text = stereo_plan(&[Center]).to_string();
    assert_eq!(text, "   C -> L    -3.0 dB\n   C -> R    -3.0 dB\n");
}

#[test]
fn seven_one_four_plan_folds_heights_into_their_side() {
    let roles = [
        Left,
        Right,
        Center,
        LFE,
        LeftBack,
        RightBack,
        LeftSurround,
        RightSurround,
        HeightLeft,
        HeightRight,
        HeightLeftBack,
        HeightRightBack,
    ];
    let plan = stereo_plan(&roles);
    assert_eq!(plan.wires_from(LFE).count(), 2);
    for (from, to) in [
        (LeftBack, Left),
        (RightBack, Right),
        (HeightLeft, Left),
        (HeightRight, Right),
        (HeightLeftBack, Left),
        (HeightRightBack, Right),
    ] {
        assert_eq!(
            plan.wires_from(from).copied().collect::<Vec<_>>(),
            vec![rw(from, to, M3)]
        );
    }
}

#[test]
fn mono_plays_on_left_and_right_by_default_even_with_a_centre_output() {
    let plan = StereoDownmix::default().plan(&[Mono], &FIVE_ONE);
    assert_eq!(plan.wires, vec![rw(Mono, Left, 1.0), rw(Mono, Right, 1.0)]);
}

#[test]
fn mono_plays_on_centre_when_configured_and_available() {
    let engine = StereoDownmix::from(MonoTarget::CenterWhenAvailable);
    assert_eq!(
        engine.plan(&[Mono], &FIVE_ONE).wires,
        vec![rw(Mono, Center, 1.0)]
    );
    assert_eq!(
        engine.plan(&[Mono], &STEREO_OUTPUTS).wires,
        vec![rw(Mono, Left, 1.0), rw(Mono, Right, 1.0)]
    );
}

#[test]
fn plan_has_one_set_of_wires_per_role() {
    // Two inputs with the same role (e.g. two mono files).
    assert_eq!(stereo_plan(&[Mono, Mono]).wires.len(), 2);
}

#[test]
fn resolve_roles_makes_two_unknown_tracks_stereo() {
    assert_eq!(resolve_roles(&[None, None]), vec![Left, Right]);
}

#[test]
fn resolve_roles_plays_other_unknown_tracks_as_mono() {
    assert_eq!(resolve_roles(&[None]), vec![Mono]);
    assert_eq!(resolve_roles(&[None, None, None]), vec![Mono, Mono, Mono]);
    assert_eq!(resolve_roles(&[Some(Center), None]), vec![Center, Mono]);
}

#[test]
fn bind_maps_roles_to_input_and_output_indices() {
    let inputs = FIVE_ONE;
    let plan = stereo_plan(&inputs);
    assert_eq!(
        bind(&plan, &inputs, &STEREO_OUTPUTS),
        vec![
            w(0, 0, 1.0),
            w(1, 1, 1.0),
            w(2, 0, M3),
            w(2, 1, M3),
            w(3, 0, M3),
            w(3, 1, M3),
            w(4, 0, M3),
            w(5, 1, M3),
        ]
    );
}

#[test]
fn bind_follows_the_output_order() {
    // An output labelled R, L (swapped cable) gets swapped wires.
    let plan = stereo_plan(&[Left, Right]);
    assert_eq!(
        bind(&plan, &[Left, Right], &[Right, Left]),
        vec![w(0, 1, 1.0), w(1, 0, 1.0)]
    );
}

#[test]
fn bind_wires_every_input_with_a_role() {
    let plan = stereo_plan(&[Mono]);
    assert_eq!(
        bind(&plan, &[Mono, Mono], &STEREO_OUTPUTS),
        vec![w(0, 0, 1.0), w(0, 1, 1.0), w(1, 0, 1.0), w(1, 1, 1.0)]
    );
}

#[test]
fn bind_drops_wires_to_missing_outputs() {
    let engine = StereoDownmix::from(MonoTarget::CenterWhenAvailable);
    let plan = engine.plan(&[Mono], &FIVE_ONE);
    assert_eq!(bind(&plan, &[Mono], &STEREO_OUTPUTS), vec![]);
}

#[test]
fn channel_pair_plays_two_inputs_unchanged() {
    assert_eq!(
        ChannelPair { left: 4, right: 5 }.wires(6),
        vec![w(4, 0, 1.0), w(5, 1, 1.0)]
    );
}

#[test]
fn channel_pair_can_play_one_input_on_both_sides() {
    assert_eq!(
        ChannelPair { left: 2, right: 2 }.wires(3),
        vec![w(2, 0, 1.0), w(2, 1, 1.0)]
    );
}

#[test]
fn channel_pair_ignores_missing_inputs() {
    assert_eq!(
        ChannelPair { left: 0, right: 5 }.wires(2),
        vec![w(0, 0, 1.0)]
    );
}
