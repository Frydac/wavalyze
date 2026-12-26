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
    DefaultDownmix::default().plan(inputs, &STEREO_OUTPUTS)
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
fn lfe_can_be_left_out_and_lfe2_does_not_change_where_lfe_plays() {
    let left_out = DefaultDownmix {
        lfe: LfeDownmix::LeftOut,
        ..Default::default()
    };
    let plan = left_out.plan(&[LFE, LFE2], &STEREO_OUTPUTS);
    assert!(plan.wires.is_empty());
    // A default depends only on the output layout, as the overrides do.
    assert_eq!(
        stereo_plan(&[LFE, LFE2]).wires,
        vec![
            rw(LFE, Left, M3),
            rw(LFE, Right, M3),
            rw(LFE2, Left, M3),
            rw(LFE2, Right, M3)
        ]
    );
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
fn seven_one_four_plan_folds_heights_down_at_0_db() {
    let plan = stereo_plan(&SEVEN_ONE_FOUR);
    assert_eq!(plan.wires_from(LFE).count(), 2);
    // Heights fold down at 0 dB; only the rear-to-front step costs -3 dB.
    for (from, to, gain) in [
        (LeftBack, Left, M3),
        (RightBack, Right, M3),
        (HeightLeft, Left, 1.0),
        (HeightRight, Right, 1.0),
        (HeightLeftBack, Left, M3),
        (HeightRightBack, Right, M3),
    ] {
        assert_eq!(
            plan.wires_from(from).copied().collect::<Vec<_>>(),
            vec![rw(from, to, gain)]
        );
    }
}

const SEVEN_ONE_FOUR: [crate::audio::Id; 12] = [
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

const AURO_TEN_ONE: [crate::audio::Id; 11] = [
    Left,
    Right,
    Center,
    LFE,
    LeftSurround,
    RightSurround,
    HeightLeft,
    HeightRight,
    HeightLeftSurround,
    HeightRightSurround,
    Top,
];

const FIVE_ONE_TWO: [crate::audio::Id; 8] = [
    Left,
    Right,
    Center,
    LFE,
    LeftSurround,
    RightSurround,
    HeightLeft,
    HeightRight,
];

fn printed(inputs: &[crate::audio::Id], outputs: &[crate::audio::Id]) -> String {
    DefaultDownmix::default().plan(inputs, outputs).to_string()
}

#[test]
fn a_role_the_output_has_plays_there_unchanged() {
    assert_eq!(
        printed(&SEVEN_ONE_FOUR, &SEVEN_ONE_FOUR),
        "   L -> L    +0.0 dB\n   R -> R    +0.0 dB\n   C -> C    +0.0 dB\n LFE -> LFE  +0.0 dB\n  \
         Lb -> Lb   +0.0 dB\n  Rb -> Rb   +0.0 dB\n  Ls -> Ls   +0.0 dB\n  Rs -> Rs   +0.0 dB\n  \
         HL -> HL   +0.0 dB\n  HR -> HR   +0.0 dB\n HLb -> HLb  +0.0 dB\n HRb -> HRb  +0.0 dB\n"
    );
}

#[test]
fn seven_one_four_on_five_one() {
    assert_eq!(
        printed(&SEVEN_ONE_FOUR, &FIVE_ONE),
        "   L -> L    +0.0 dB\n   R -> R    +0.0 dB\n   C -> C    +0.0 dB\n LFE -> LFE  +0.0 dB\n  \
         Lb -> Ls   +0.0 dB\n  Rb -> Rs   +0.0 dB\n  Ls -> Ls   +0.0 dB\n  Rs -> Rs   +0.0 dB\n  \
         HL -> L    +0.0 dB\n  HR -> R    +0.0 dB\n HLb -> Ls   +0.0 dB\n HRb -> Rs   +0.0 dB\n"
    );
}

#[test]
fn auro_ten_one_on_five_one_and_on_stereo() {
    // Top spreads over the four corners at -6 dB; on stereo it goes through C.
    assert_eq!(
        printed(&AURO_TEN_ONE, &FIVE_ONE),
        "   L -> L    +0.0 dB\n   R -> R    +0.0 dB\n   C -> C    +0.0 dB\n LFE -> LFE  +0.0 dB\n  \
         Ls -> Ls   +0.0 dB\n  Rs -> Rs   +0.0 dB\n  HL -> L    +0.0 dB\n  HR -> R    +0.0 dB\n \
         HLs -> Ls   +0.0 dB\n HRs -> Rs   +0.0 dB\n   T -> L    -6.0 dB\n   T -> R    -6.0 dB\n   \
         T -> Ls   -6.0 dB\n   T -> Rs   -6.0 dB\n"
    );
    assert_eq!(
        printed(&AURO_TEN_ONE, &STEREO_OUTPUTS),
        "   L -> L    +0.0 dB\n   R -> R    +0.0 dB\n   C -> L    -3.0 dB\n   C -> R    -3.0 dB\n \
         LFE -> L    -3.0 dB\n LFE -> R    -3.0 dB\n  Ls -> L    -3.0 dB\n  Rs -> R    -3.0 dB\n  \
         HL -> L    +0.0 dB\n  HR -> R    +0.0 dB\n HLs -> L    -3.0 dB\n HRs -> R    -3.0 dB\n   \
         T -> L    -3.0 dB\n   T -> R    -3.0 dB\n"
    );
}

#[test]
fn height_surrounds_fold_down_and_centre_heights_split_over_the_front_heights() {
    assert_eq!(
        printed(&[HeightLeftSurround, Top, HeightCenter], &FIVE_ONE_TWO),
        " HLs -> Ls   +0.0 dB\n   T -> HL   -3.0 dB\n   T -> HR   -3.0 dB\n  \
         HC -> HL   -3.0 dB\n  HC -> HR   -3.0 dB\n"
    );
}

#[test]
fn height_surrounds_fold_to_the_front_heights_without_a_rear_below() {
    assert_eq!(
        printed(
            &[HeightLeftBack, HeightRightSurround],
            &[Left, Right, HeightLeft, HeightRight]
        ),
        " HLb -> HL   +0.0 dB\n HRs -> HR   +0.0 dB\n"
    );
}

#[test]
fn backs_fold_into_surrounds_and_surrounds_to_the_front() {
    assert_eq!(
        printed(&[LeftBack, RightBack], &FIVE_ONE),
        "  Lb -> Ls   +0.0 dB\n  Rb -> Rs   +0.0 dB\n"
    );
    assert_eq!(
        printed(&[LeftSurround], &[Left, Right, LeftBack, RightBack]),
        "  Ls -> L    -3.0 dB\n"
    );
}

#[test]
fn centre_surround_goes_to_the_rear_pair_or_to_l_and_r_at_minus_6_db() {
    assert_eq!(
        printed(&[CenterSurround], &FIVE_ONE),
        "  Cs -> Ls   -3.0 dB\n  Cs -> Rs   -3.0 dB\n"
    );
    assert_eq!(
        printed(&[CenterSurround], &STEREO_OUTPUTS),
        "  Cs -> L    -6.0 dB\n  Cs -> R    -6.0 dB\n"
    );
}

#[test]
fn left_and_right_centre_split_with_the_centre_when_there_is_one() {
    assert_eq!(
        printed(&[LeftCenter, LeftWide], &FIVE_ONE),
        "  LC -> C    -3.0 dB\n  LC -> L    -3.0 dB\n  Lw -> L    +0.0 dB\n"
    );
    assert_eq!(
        printed(&[LeftCenter, LeftWide], &STEREO_OUTPUTS),
        "  LC -> L    +0.0 dB\n  Lw -> L    +0.0 dB\n"
    );
}

#[test]
fn lfe_plays_on_an_lfe_output_whatever_the_lfe_setting() {
    let left_out = DefaultDownmix {
        lfe: LfeDownmix::LeftOut,
        ..Default::default()
    };
    assert_eq!(
        left_out.plan(&[LFE, LFE2], &FIVE_ONE).wires,
        vec![rw(LFE, LFE, 1.0), rw(LFE2, LFE, 1.0)]
    );
}

#[test]
fn bottoms_fold_into_the_middle_layer_at_0_db() {
    assert_eq!(
        printed(&[BottomLeft, BottomCenter, BottomRightSurround], &FIVE_ONE),
        "  BL -> L    +0.0 dB\n  BC -> C    +0.0 dB\n BRs -> Rs   +0.0 dB\n"
    );
}

#[test]
fn mono_plays_on_left_and_right_by_default_even_with_a_centre_output() {
    let plan = DefaultDownmix::default().plan(&[Mono], &FIVE_ONE);
    assert_eq!(plan.wires, vec![rw(Mono, Left, 1.0), rw(Mono, Right, 1.0)]);
}

#[test]
fn mono_plays_on_centre_when_configured_and_available() {
    let engine = DefaultDownmix::from(MonoTarget::CenterWhenAvailable);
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
    let engine = DefaultDownmix::from(MonoTarget::CenterWhenAvailable);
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

#[test]
fn layout_keys_ignore_the_output_order() {
    assert_eq!(
        DownmixOverrides::layout_key(&[Right, LFE, Left, Center]),
        "L R C LFE"
    );
    assert_eq!(
        DownmixOverrides::layout_key(&STEREO_OUTPUTS),
        DownmixOverrides::layout_key(&[Right, Left])
    );
}

#[test]
fn overrides_change_add_and_remove_wires_of_their_layout_only() {
    let mut downmix = Downmix::default();
    downmix.overrides.set(&STEREO_OUTPUTS, Center, Left, -6.0);
    downmix
        .overrides
        .set(&[Right, Left], Center, Right, f32::NEG_INFINITY);
    downmix
        .overrides
        .set(&STEREO_OUTPUTS, LeftSurround, Right, 0.0);
    let plan = downmix.plan(&[Center, LeftSurround], &STEREO_OUTPUTS);
    assert_eq!(
        plan.to_string(),
        "   C -> L    -6.0 dB\n  Ls -> L    -3.0 dB\n  Ls -> R    +0.0 dB\n"
    );
    // Another layout keeps its defaults.
    assert_eq!(
        downmix.plan(&[Center], &FIVE_ONE).wires,
        vec![rw(Center, Center, 1.0)]
    );
    // A cell for an input role that is not playing adds nothing.
    assert_eq!(downmix.plan(&[Left], &STEREO_OUTPUTS).wires.len(), 1);
}

#[test]
fn overrides_reset_per_cell_and_per_layout() {
    let mut overrides = DownmixOverrides::default();
    overrides.set(&STEREO_OUTPUTS, Center, Left, -6.0);
    overrides.set(&STEREO_OUTPUTS, Center, Right, -6.0);
    assert_eq!(overrides.get(&STEREO_OUTPUTS, Center, Left), Some(-6.0));
    overrides.reset(&STEREO_OUTPUTS, Center, Left);
    assert_eq!(overrides.get(&STEREO_OUTPUTS, Center, Left), None);
    assert_eq!(overrides.cells(&STEREO_OUTPUTS).len(), 1);
    overrides.reset_layout(&STEREO_OUTPUTS);
    assert_eq!(
        overrides,
        DownmixOverrides::default(),
        "no empty layout left"
    );
}

#[test]
fn overrides_round_trip_in_toml_with_not_connected_as_minus_inf() {
    #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Wrapper {
        overrides: DownmixOverrides,
    }
    let mut overrides = DownmixOverrides::default();
    overrides.set(&FIVE_ONE, HeightLeft, Left, -3.0);
    overrides.set(&FIVE_ONE, Top, Center, f32::NEG_INFINITY);
    let text = toml::to_string(&Wrapper { overrides }).unwrap();
    assert_eq!(
        text,
        "[overrides.\"L R C LFE Ls Rs\"]\n\"HL>L\" = -3.0\n\"T>C\" = -inf\n"
    );
    let back: Wrapper = toml::from_str(&text).unwrap();
    assert_eq!(
        back.overrides.get(&FIVE_ONE, Top, Center),
        Some(f32::NEG_INFINITY)
    );
    assert_eq!(back.overrides.cells(&FIVE_ONE).len(), 2);
}
