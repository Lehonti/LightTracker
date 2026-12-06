#![cfg(feature = "test-api")]

use std::collections::BTreeSet;
use std::sync::Arc;

use core::num::NonZeroU8;
use lighttracker_engine::{
    Amplification, ChannelCount, CommandsSet, Effect, EngineState, Extended, ExtraFine,
    FrequencyModel, GlissandoRule, GlobalVolume, MIDDLE_C_RATE, MiddleCRate, Module, ModuleFormat,
    ModuleParts, NonEmptyVec, OplTables, Pattern, PatternRows, PlaybackMode, Sample, SampleLoop,
    SampleParts, SampleVolume, ScreamTrackerRuleOptions, St3Extended, Tempo, Tuning, VolumeCommand,
    extended_of, extra_fine_of, fast_tracker_rules, instrument_of_sample, pattern_at, play_tick,
    scream_tracker_rules, st3_extended_of, volume_command_of,
};

fn single_cell_state(
    commands: CommandsSet,
    note: u8,
    inst: u8,
    vol: u8,
    eff: u8,
    param: u8,
) -> Option<EngineState> {
    let rate = MiddleCRate::new(f64::from(MIDDLE_C_RATE)).ok()?;
    let sample_vol = SampleVolume::new(64.0).ok()?;
    let sample = Sample::new(SampleParts {
        name: Box::from("s"),
        data: Box::from([0.25_f32; 16]),
        right_data: None,
        opl: None,
        loop_: SampleLoop::None,
        volume: sample_vol,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    })
    .ok()?;
    let instrument = instrument_of_sample("i", sample);
    let rows = PatternRows::new(2).ok()?;
    let channels = ChannelCount::new(1).ok()?;
    let cells: Box<[u8]> = Box::from([note, inst, vol, eff, param, 0, 0, 0, 0, 0]);
    let pattern = Pattern::new(rows, channels, cells).ok()?;
    let rules = match commands {
        CommandsSet::Extended => scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: false,
            swaps_sample: true,
        }),
        CommandsSet::Draft | CommandsSet::FastTracker => {
            let mut r = fast_tracker_rules(FrequencyModel::Linear);
            r.commands = commands;
            r
        }
    };
    let speed = NonZeroU8::new(2)?;
    let tempo = Tempo::new(125.0).ok()?;
    let gvol = GlobalVolume::new(64).ok()?;
    let amp = Amplification::new(1.0).ok()?;
    let module = Module::new(ModuleParts {
        format: ModuleFormat::Xm,
        rules,
        title: Box::from("t"),
        tracker: Box::from("tr"),
        channels,
        channel_pans: None,
        orders: NonEmptyVec::from_head_and_tail(0, Vec::new()),
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: Box::from([pattern]),
        instruments: Box::from([instrument]),
        default_speed: speed,
        default_tempo: tempo,
        global_volume: gvol,
        amplification: amp,
    })
    .ok()?;
    Some(EngineState::new(
        Arc::new(module),
        Arc::new(OplTables::new()),
        48_000.0,
        PlaybackMode::Pass,
    ))
}

fn step_at_phase(
    commands: CommandsSet,
    note: u8,
    inst: u8,
    vol: u8,
    eff: u8,
    param: u8,
    later_tick: bool,
) -> Result<u32, &'static str> {
    let mut st = single_cell_state(commands, note, inst, vol, eff, param).ok_or("state")?;
    if later_tick {
        st.restart_row = false;
        st.tick = 0;
        if (vol | eff | param) == 0
            && let Some(ch) = st.channels.first_mut()
        {
            ch.delay_tick = Some(1);
        }
    }
    Ok(play_tick(&mut st))
}

fn verify_totality_for_phase(later_tick: bool) -> Result<(), &'static str> {
    let mut executed_count = 0_usize;

    let mut empty_st =
        single_cell_state(CommandsSet::FastTracker, 49, 1, 0, 0, 0).ok_or("state")?;
    assert!(pattern_at(&empty_st, 0).is_some());
    assert!(pattern_at(&empty_st, 9).is_none());
    assert!(play_tick(&mut empty_st) >= 1);
    assert!(step_at_phase(CommandsSet::FastTracker, 49, 1, 0, 0, 0, later_tick)? >= 1);

    assert!(
        step_at_phase(
            CommandsSet::FastTracker,
            49,
            1,
            0,
            Effect::Arpeggio.as_u8(),
            0x00,
            later_tick,
        )? >= 1
    );
    assert!(
        step_at_phase(
            CommandsSet::FastTracker,
            49,
            1,
            0,
            Effect::Arpeggio.as_u8(),
            0x37,
            later_tick,
        )? >= 1
    );

    let mut defined_effects = 0_usize;
    let mut low_unrecognized_effects = 0_usize;
    for raw_eff in 0..=255_u8 {
        match Effect::from_byte(raw_eff) {
            None => {
                if raw_eff <= 79 {
                    low_unrecognized_effects += 1;
                }
                assert!(
                    step_at_phase(CommandsSet::Extended, 49, 1, 0, raw_eff, 0x33, later_tick)? >= 1
                );
                assert!(
                    step_at_phase(
                        CommandsSet::FastTracker,
                        49,
                        1,
                        0,
                        raw_eff,
                        0x33,
                        later_tick
                    )? >= 1
                );
            }
            Some(eff) => {
                defined_effects += 1;
                let param = if matches!(
                    eff,
                    Effect::Extended | Effect::ExtendedSt3 | Effect::ExtraFine
                ) {
                    0x00
                } else if eff == Effect::Arpeggio {
                    0x37
                } else {
                    0x12
                };
                let frames =
                    step_at_phase(CommandsSet::Extended, 49, 1, 0, raw_eff, param, later_tick)?;
                assert!(frames >= 1);
                executed_count += 1;
            }
        }
    }
    assert_eq!(defined_effects, 68);
    assert_eq!(low_unrecognized_effects, 12);
    assert_eq!(defined_effects + low_unrecognized_effects, 80);

    let mut defined_ext = 0_usize;
    let mut none_ext = 0_usize;
    for nibble in 0..16_u8 {
        let param = (nibble << 4) | 0x03;
        let frames = step_at_phase(
            CommandsSet::FastTracker,
            49,
            1,
            0,
            Effect::Extended.as_u8(),
            param,
            later_tick,
        )?;
        assert!(frames >= 1);
        match extended_of(nibble) {
            None => {
                none_ext += 1;
            }
            Some(ext) => {
                defined_ext += 1;
                assert!(matches!(
                    ext,
                    Extended::FineUp
                        | Extended::FineDown
                        | Extended::Glissando
                        | Extended::VibratoWave
                        | Extended::Finetune
                        | Extended::Loop
                        | Extended::TremoloWave
                        | Extended::Pan
                        | Extended::Retrig
                        | Extended::FineVolUp
                        | Extended::FineVolDown
                        | Extended::Cut
                        | Extended::Delay
                        | Extended::PatternDelay
                        | Extended::InvertLoop
                ));
                executed_count += 1;
            }
        }
    }
    assert_eq!(defined_ext, 15);
    assert_eq!(none_ext, 1);

    let mut defined_st3 = 0_usize;
    let mut none_st3 = 0_usize;
    for nibble in 0..16_u8 {
        let param = (nibble << 4) | 0x03;
        let frames = step_at_phase(
            CommandsSet::Extended,
            49,
            1,
            0,
            Effect::ExtendedSt3.as_u8(),
            param,
            later_tick,
        )?;
        assert!(frames >= 1);
        if later_tick {
            let mut recall_st = single_cell_state(
                CommandsSet::Extended,
                49,
                1,
                0,
                Effect::ExtendedSt3.as_u8(),
                0x00,
            )
            .ok_or("recall_st")?;
            recall_st.restart_row = false;
            recall_st.tick = 0;
            if let Some(ch) = recall_st.channels.first_mut() {
                ch.extended_memory = param;
            }
            assert_eq!(play_tick(&mut recall_st), frames);
        }
        match st3_extended_of(nibble) {
            None => {
                none_st3 += 1;
            }
            Some(s) => {
                defined_st3 += 1;
                assert!(matches!(
                    s,
                    St3Extended::Glissando
                        | St3Extended::Finetune
                        | St3Extended::VibratoWave
                        | St3Extended::TremoloWave
                        | St3Extended::TickDelay
                        | St3Extended::Pan
                        | St3Extended::SoundControl
                        | St3Extended::HighOffset
                        | St3Extended::Loop
                        | St3Extended::Cut
                        | St3Extended::Delay
                        | St3Extended::PatternDelay
                ));
                executed_count += 1;
            }
        }
    }
    assert_eq!(defined_st3, 12);
    assert_eq!(none_st3, 4);

    let mut defined_xf = 0_usize;
    let mut none_xf = 0_usize;
    for nibble in 0..16_u8 {
        let param = (nibble << 4) | 0x04;
        let frames = step_at_phase(
            CommandsSet::FastTracker,
            49,
            1,
            0,
            Effect::ExtraFine.as_u8(),
            param,
            later_tick,
        )?;
        assert!(frames >= 1);
        match extra_fine_of(nibble) {
            None => {
                none_xf += 1;
            }
            Some(xf) => {
                defined_xf += 1;
                assert!(matches!(xf, ExtraFine::Up | ExtraFine::Down));
                executed_count += 1;
            }
        }
    }
    assert_eq!(defined_xf, 2);
    assert_eq!(none_xf, 14);

    let mut seen_vol: BTreeSet<u8> = BTreeSet::new();
    for cmds in [CommandsSet::FastTracker, CommandsSet::Extended] {
        for byte in 0..=255_u8 {
            let frames = step_at_phase(cmds, 49, 1, byte, 0, 0, later_tick)?;
            assert!(frames >= 1);
            if let Some(vc) = volume_command_of(byte, cmds) {
                assert!(matches!(
                    vc,
                    VolumeCommand::SetVolume
                        | VolumeCommand::SlideDown
                        | VolumeCommand::SlideUp
                        | VolumeCommand::FineDown
                        | VolumeCommand::FineUp
                        | VolumeCommand::VibratoSpeed
                        | VolumeCommand::SetPan64
                        | VolumeCommand::VibratoDepth
                        | VolumeCommand::SetPan
                        | VolumeCommand::PanSlideLeft
                        | VolumeCommand::PanSlideRight
                        | VolumeCommand::TonePorta
                ));
                seen_vol.insert(vc.as_u8());
            }
        }
    }
    assert_eq!(seen_vol.len(), 12);
    executed_count += seen_vol.len();

    assert_eq!(executed_count, 109);
    Ok(())
}

#[test]
fn exhaustive_command_census_holds_on_row_start_and_row_continue() -> Result<(), &'static str> {
    verify_totality_for_phase(false)?;
    verify_totality_for_phase(true)?;

    let mut plain = single_cell_state(CommandsSet::FastTracker, 49, 1, 0, 0, 0).ok_or("plain")?;
    assert!(play_tick(&mut plain) >= 1);
    assert!(play_tick(&mut plain) >= 1);
    let plain_step = plain.channels.first().ok_or("ch0")?.step;

    let mut arp = single_cell_state(
        CommandsSet::FastTracker,
        49,
        1,
        0,
        Effect::Arpeggio.as_u8(),
        0x37,
    )
    .ok_or("arp")?;
    assert!(play_tick(&mut arp) >= 1);
    assert!(play_tick(&mut arp) >= 1);
    let arp_step = arp.channels.first().ok_or("ch0")?.step;
    assert_ne!(plain_step.to_bits(), arp_step.to_bits());

    Ok(())
}

#[test]
fn ignored_glissando_rule_skips_quantization_even_when_snapshot_restores_glissando_true()
-> Result<(), &'static str> {
    let mut st = single_cell_state(CommandsSet::FastTracker, 49, 1, 0, 0, 0).ok_or("state")?;
    st.rules.glissando = GlissandoRule::Ignored;
    assert!(play_tick(&mut st) >= 1);
    let ch = st.channels.first_mut().ok_or("ch0")?;
    ch.period = 4580.0;
    ch.glissando = true;
    ch.sliding = true;
    assert!(play_tick(&mut st) >= 1);
    let actual_step = st.channels.first().ok_or("ch0")?.step;

    let mut unglissed =
        single_cell_state(CommandsSet::FastTracker, 49, 1, 0, 0, 0).ok_or("state2")?;
    unglissed.rules.glissando = GlissandoRule::Ignored;
    assert!(play_tick(&mut unglissed) >= 1);
    let ch2 = unglissed.channels.first_mut().ok_or("ch0_2")?;
    ch2.period = 4580.0;
    ch2.glissando = false;
    ch2.sliding = true;
    assert!(play_tick(&mut unglissed) >= 1);
    let exp_step = unglissed.channels.first().ok_or("exp ch0")?.step;

    assert_eq!(actual_step.to_bits(), exp_step.to_bits());
    Ok(())
}
