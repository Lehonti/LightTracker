#![cfg(feature = "test-api")]
#![forbid(unsafe_code)]

use std::error::Error;
use std::num::{NonZeroU8, NonZeroU32};
use std::sync::Arc;

use lighttracker_engine::{
    Amplification, CELL_BYTES, CellField, ChannelCount, Engine, FrequencyModel, GlobalVolume,
    Instrument, InstrumentParts, KEYMAP_NOTES, LoopSpan, MiddleCNotes, MiddleCRate, Module,
    ModuleFormat, ModuleParts, NonEmptyVec, Pattern, PatternRows, PlaybackMode, Sample, SampleLoop,
    SampleParts, SampleVolume, ScreamTrackerRuleOptions, Tempo, Tuning, VibratoType,
    math_call_counts, parse_module, scream_tracker_rules, set_math_call_counting,
};

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn math_call_counting_intercepts_pow_sin_tanh_and_log2() -> TestResult {
    set_math_call_counting(true);
    let [p0, s0, t0, l0] = math_call_counts();

    // Minimal ULT v1 with finetune = 12 to trigger math::pow during parse.
    let mut ult_bytes = vec![0_u8; 695];
    if let Some(dst) = ult_bytes.get_mut(0..15) {
        dst.copy_from_slice(b"MAS_UTrack_V001");
    }
    if let Some(slot) = ult_bytes.get_mut(48) {
        *slot = 1; // 1 sample
    }
    // size_end = 4, volume = 200, finetune = 12
    if let Some(dst) = ult_bytes.get_mut(105..109) {
        dst.copy_from_slice(&4_u32.to_le_bytes());
    }
    if let Some(slot) = ult_bytes.get_mut(109) {
        *slot = 200;
    }
    if let Some(dst) = ult_bytes.get_mut(111..113) {
        dst.copy_from_slice(&12_i16.to_le_bytes());
    }
    // orders = [0, 255]
    if let Some(slot) = ult_bytes.get_mut(113) {
        *slot = 0;
    }
    if let Some(slot) = ult_bytes.get_mut(114) {
        *slot = 255;
    }
    let parsed_ult = parse_module(&ult_bytes)?;
    assert_eq!(parsed_ult.module().format(), ModuleFormat::Ult);

    let nz64 = NonZeroU32::new(64).ok_or("nz64")?;
    let mc_sample = Sample::new(SampleParts {
        name: Box::from("mc"),
        data: vec![0.4_f32; 64].into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: SampleLoop::Forward(LoopSpan::new(0, nz64)?),
        volume: SampleVolume::new(64.0)?,
        panning: None,
        tuning: Tuning::MiddleC {
            rate: MiddleCRate::new(16_726.0)?,
        },
    })?;
    let vib_inst = Instrument::new(InstrumentParts {
        name: Box::from("vib"),
        samples: Box::from([mc_sample]),
        keymap: [0_u8; KEYMAP_NOTES],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 8,
        vibrato_rate: 16,
        fadeout: 0,
    })?;
    let chan1 = ChannelCount::new(1)?;
    let rows4 = PatternRows::new(4)?;
    let mut cells = vec![0_u8; 4 * CELL_BYTES];
    if let Some(c0) = cells.get_mut(0..CELL_BYTES) {
        if let Some(n) = c0.get_mut(CellField::Note.offset()) {
            *n = 49;
        }
        if let Some(i) = c0.get_mut(CellField::Instrument.offset()) {
            *i = 1;
        }
    }
    let pat = Pattern::new(rows4, chan1, cells.into_boxed_slice())?;

    for middle_c_notes in [MiddleCNotes::Model, MiddleCNotes::WholeHertz] {
        let [_, _, _, before_l] = math_call_counts();
        let mut rules = scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: false,
            swaps_sample: true,
        });
        rules.periods = FrequencyModel::Linear;
        rules.middle_c_notes = middle_c_notes;
        let module = Arc::new(Module::new(ModuleParts {
            format: ModuleFormat::S3m,
            rules,
            title: Box::from("lin-mc"),
            tracker: Box::from("test"),
            channels: chan1,
            channel_pans: None,
            orders: NonEmptyVec::from_head_and_tail(0, Vec::new()),
            sequence_ends: Box::new([]),
            jump_targets: None,
            extra_orders: None,
            message: None,
            restart_order: 0,
            patterns: Box::from([pat.clone()]),
            instruments: Box::from([vib_inst.clone()]),
            default_speed: NonZeroU8::new(3).ok_or("speed")?,
            default_tempo: Tempo::new(125.0)?,
            global_volume: GlobalVolume::new(64)?,
            amplification: Amplification::new(1.0)?,
        })?);
        let mut eng = Engine::new(module, 48_000.0, PlaybackMode::Pass, None);
        let mut left = [0.0_f32; 256];
        let mut right = [0.0_f32; 256];
        eng.render(&mut left, &mut right, 256, 0)?;
        let [_, _, _, after_l] = math_call_counts();
        assert!(
            after_l > before_l,
            "expected log2 calls for {middle_c_notes:?}"
        );
    }

    let [p1, s1, t1, l1] = math_call_counts();
    set_math_call_counting(false);
    assert!(p1 > p0, "expected pow calls");
    assert!(s1 > s0, "expected sin calls");
    assert!(t1 > t0, "expected tanh calls");
    assert!(l1 > l0, "expected log2 calls");
    Ok(())
}
