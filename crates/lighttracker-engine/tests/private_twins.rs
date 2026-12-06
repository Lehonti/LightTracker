#![cfg(feature = "test-api")]

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::num::{NonZeroU8, NonZeroU32};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lighttracker_engine::{
    Amplification, CELL_BYTES, CellField, Channel, ChannelCount, CommandsSet, Effect, Engine,
    EngineView, FrequencyModel, GlobalVolume, Instrument, InstrumentParts, KEYMAP_NOTES, LoopSpan,
    MIDDLE_C_RATE, MiddleCNotes, MiddleCRate, Module, ModuleFormat, ModuleParts, NonEmptyVec,
    NoteRules, OplTables, PAN64_FIRST, PAN64_LAST, Pattern, PatternRows, PeriodLimits,
    PlaybackMode, RelativeNotes, SCREAM_TRACKER_CODES, Sample, SampleFinetune, SampleLoop,
    SampleParts, SampleVolume, ScreamTrackerRuleOptions, St3Extended, Tempo, Tuning,
    UNPLAYED_LETTER_BASE, VibratoShare, VibratoType, VolumeCommand, arpeggio_period,
    clamp_held_period, clamp_played_period, create_opl_voice, effect_of, finetune_rate,
    list_with_song, middle_c_period, note_period, period_frequency, pow, ruled_period,
    scream_tracker_rules, slid_period, slide_cuts, slide_step, song_of, st3_extended_of,
    step_opl_frame, trigger_opl_patch, vibrato_period, volume_command_of,
};

type TestResult = Result<(), Box<dyn Error>>;

fn by_model(periods: FrequencyModel) -> NoteRules {
    NoteRules {
        periods,
        middle_c_notes: MiddleCNotes::Model,
        relative_notes: RelativeNotes::Exact,
        sample_finetune: SampleFinetune::AllBits,
    }
}

fn rel_err(actual: f64, expected: f64) -> f64 {
    (actual / expected - 1.0).abs()
}

fn next_u64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) -> TestResult {
    for entry_res in fs::read_dir(dir)? {
        let entry = entry_res?;
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
    Ok(())
}

#[test]
fn periods_laws_match_hand_worked_anchors_and_models() -> TestResult {
    let c4 = 48_i32;

    assert_eq!(
        note_period(FrequencyModel::Linear, c4, 0).to_bits(),
        4608.0_f64.to_bits()
    );
    assert_eq!(
        period_frequency(FrequencyModel::Linear, 4608.0).to_bits(),
        8363.0_f64.to_bits()
    );
    assert_eq!(
        note_period(FrequencyModel::Period, c4, 0).to_bits(),
        1712.0_f64.to_bits()
    );
    assert_eq!(
        period_frequency(FrequencyModel::Period, 1712.0).to_bits(),
        8363.0_f64.to_bits()
    );

    for note in 0_i32..120 {
        let diff = note_period(FrequencyModel::Linear, note, 0)
            - note_period(FrequencyModel::Linear, note, 127);
        assert_eq!(diff.to_bits(), 63.5_f64.to_bits(), "note {note}");
    }

    for model in [FrequencyModel::Linear, FrequencyModel::Period] {
        for note in 0_i32..108 {
            for finetune in -128_i32..=127 {
                let ratio = period_frequency(model, note_period(model, note + 12, finetune))
                    / period_frequency(model, note_period(model, note, finetune));
                assert!(
                    rel_err(ratio, 2.0) <= 1e-12,
                    "{model:?} note {note} ft {finetune}: {ratio}"
                );
            }
            let p = note_period(model, note, 0);
            let arp_ratio =
                period_frequency(model, arpeggio_period(model, p, 12)) / period_frequency(model, p);
            assert!(rel_err(arp_ratio, 2.0) <= 1e-12);
            assert_eq!(arpeggio_period(model, p, 0).to_bits(), p.to_bits());
        }
    }

    assert_eq!(
        middle_c_period(FrequencyModel::Period, c4, 8363.0).to_bits(),
        1712.0_f64.to_bits()
    );
    assert_eq!(
        middle_c_period(FrequencyModel::Period, c4 + 11, 8363.0).to_bits(),
        907.0_f64.to_bits()
    );
    assert_eq!(
        middle_c_period(FrequencyModel::Period, c4 + 12, 8363.0).to_bits(),
        856.0_f64.to_bits()
    );
    assert_eq!(
        middle_c_period(FrequencyModel::Period, c4 - 12, 8363.0).to_bits(),
        3424.0_f64.to_bits()
    );
    assert_eq!(
        middle_c_period(FrequencyModel::Period, 0, 8363.0).to_bits(),
        27_392.0_f64.to_bits()
    );
    assert_eq!(
        middle_c_period(FrequencyModel::Period, c4, 16_726.0).to_bits(),
        856.0_f64.to_bits()
    );
    assert_eq!(
        middle_c_period(FrequencyModel::Period, c4, 44_444.0).to_bits(),
        322.0_f64.to_bits()
    );
    assert_eq!(
        middle_c_period(FrequencyModel::Linear, c4, 8363.0).to_bits(),
        4608.0_f64.to_bits()
    );
    assert_eq!(
        middle_c_period(FrequencyModel::Linear, c4, 16_726.0).to_bits(),
        3840.0_f64.to_bits()
    );
    assert_eq!(
        middle_c_period(FrequencyModel::Linear, c4 + 12, 8363.0).to_bits(),
        3840.0_f64.to_bits()
    );

    for rate in [1024.0_f64, 8363.0, 22_050.0, 44_444.0, 65_535.0] {
        assert!(
            rel_err(
                period_frequency(
                    FrequencyModel::Linear,
                    middle_c_period(FrequencyModel::Linear, c4, rate)
                ),
                rate
            ) < 1e-12
        );
        let p = middle_c_period(FrequencyModel::Period, c4, rate);
        assert!(rel_err(period_frequency(FrequencyModel::Period, p), rate) < 1.0 / p);
    }

    let rel_tuning = Tuning::Relative {
        relative_note: 12,
        finetune: 16,
    };
    assert_eq!(
        ruled_period(by_model(FrequencyModel::Linear), rel_tuning, c4, None, None).to_bits(),
        note_period(FrequencyModel::Linear, c4 + 12, 16).to_bits()
    );
    assert_eq!(
        ruled_period(
            by_model(FrequencyModel::Linear),
            rel_tuning,
            c4,
            Some(-64),
            Some(9000.0)
        )
        .to_bits(),
        note_period(FrequencyModel::Linear, c4 + 12, -64).to_bits()
    );
    let mc_tuning = Tuning::MiddleC {
        rate: MiddleCRate::new(8363.0)?,
    };
    assert_eq!(
        ruled_period(
            by_model(FrequencyModel::Period),
            mc_tuning,
            c4,
            Some(127),
            None
        )
        .to_bits(),
        1712.0_f64.to_bits()
    );
    assert_eq!(
        ruled_period(
            by_model(FrequencyModel::Period),
            mc_tuning,
            c4,
            None,
            Some(16_726.0)
        )
        .to_bits(),
        856.0_f64.to_bits()
    );

    assert_eq!(
        [finetune_rate(0), finetune_rate(8), finetune_rate(15)],
        [7895, 8363, 8757]
    );
    for x in 1_u8..16 {
        assert!(finetune_rate(x) > finetune_rate(x - 1));
    }

    assert_eq!(
        [
            clamp_held_period(FrequencyModel::Linear, PeriodLimits::FastTracker, -100.0).to_bits(),
            clamp_held_period(FrequencyModel::Linear, PeriodLimits::FastTracker, 100_000.0)
                .to_bits()
        ],
        [0.0_f64.to_bits(), 9212.0_f64.to_bits()]
    );
    assert_eq!(
        [
            clamp_held_period(FrequencyModel::Period, PeriodLimits::ModRange, -100.0).to_bits(),
            clamp_held_period(FrequencyModel::Period, PeriodLimits::ModRange, 100_000.0).to_bits()
        ],
        [452.0_f64.to_bits(), 3424.0_f64.to_bits()]
    );
    assert_eq!(
        clamp_held_period(FrequencyModel::Period, PeriodLimits::ScreamTracker, 30.0).to_bits(),
        30.0_f64.to_bits()
    );
    assert_eq!(
        clamp_played_period(FrequencyModel::Period, PeriodLimits::ScreamTracker, 30.0).to_bits(),
        64.0_f64.to_bits()
    );

    assert_eq!(
        middle_c_period(FrequencyModel::Hertz, c4 + 3, 8363.0).to_bits(),
        9945.0_f64.to_bits()
    );
    assert_eq!(
        slide_step(FrequencyModel::Hertz, 4.0).to_bits(),
        141.0_f64.to_bits()
    );
    assert_eq!(
        slide_step(FrequencyModel::Hertz, 16.0).to_bits(),
        567.0_f64.to_bits()
    );
    assert_eq!(
        slid_period(FrequencyModel::Hertz, 8363.0, -8.0).to_bits(),
        (8363.0_f64 + 283.0).to_bits()
    );
    assert_eq!(
        slid_period(FrequencyModel::Hertz, 8363.0, 8.0).to_bits(),
        (8363.0_f64 - 283.0).to_bits()
    );
    assert_eq!(
        vibrato_period(
            FrequencyModel::Hertz,
            8363.0,
            0,
            4,
            4,
            VibratoShare::Full,
            CommandsSet::Extended
        )
        .to_bits(),
        (8363.0_f64 - 106.0).to_bits()
    );
    assert!(!slide_cuts(FrequencyModel::Hertz, -5.0));
    assert!(slide_cuts(FrequencyModel::Linear, 0.5));
    assert!(!slide_cuts(FrequencyModel::Linear, 1.0));
    Ok(())
}

#[test]
fn untouched_channel_view_reset_muted_and_degenerate_opl_and_sample_rate_guards_hold() -> TestResult
{
    let chan1 = ChannelCount::new(1)?;
    let rows2 = PatternRows::new(2)?;
    let mut cells = vec![0_u8; 2 * CELL_BYTES];
    if let Some(row1) = cells.get_mut(CELL_BYTES..2 * CELL_BYTES) {
        if let Some(n) = row1.get_mut(CellField::Note.offset()) {
            *n = 49;
        }
        if let Some(i) = row1.get_mut(CellField::Instrument.offset()) {
            *i = 1;
        }
    }
    let pat = Pattern::new(rows2, chan1, cells.into_boxed_slice())?;
    let nz64 = NonZeroU32::new(64).ok_or("nz64")?;
    let sample = Sample::new(SampleParts {
        name: Box::from("s"),
        data: vec![0.5_f32; 64].into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: SampleLoop::Forward(LoopSpan::new(0, nz64)?),
        volume: SampleVolume::new(64.0)?,
        panning: None,
        tuning: Tuning::MiddleC {
            rate: MiddleCRate::new(f64::from(MIDDLE_C_RATE))?,
        },
    })?;
    let inst = Instrument::new(InstrumentParts {
        name: Box::from("i"),
        samples: Box::from([sample]),
        keymap: [0_u8; KEYMAP_NOTES],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    })?;
    let rules = scream_tracker_rules(ScreamTrackerRuleOptions {
        mod_range_limits: false,
        fast_slides: false,
        shared_memory: true,
        swaps_sample: false,
    });
    let module = Arc::new(Module::new(ModuleParts {
        format: ModuleFormat::S3m,
        rules,
        title: Box::from("crafted-priv"),
        tracker: Box::from("test"),
        channels: chan1,
        channel_pans: None,
        orders: NonEmptyVec::from_head_and_tail(0, Vec::new()),
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: Box::from([pat]),
        instruments: Box::from([inst]),
        default_speed: NonZeroU8::new(6).ok_or("speed")?,
        default_tempo: Tempo::new(125.0)?,
        global_volume: GlobalVolume::new(64)?,
        amplification: Amplification::new(1.0)?,
    })?);

    let mut engine = Engine::new(Arc::clone(&module), 48_000.0, PlaybackMode::Pass, None);
    let mut view = EngineView::empty(chan1);
    engine.view_into(&mut view);
    let init_ch = view.channels().first().ok_or("ch0")?;
    assert_eq!(
        (
            init_ch.instrument,
            init_ch.sample_index,
            init_ch.note,
            init_ch.triggered_at
        ),
        (None, None, None, None)
    );
    for _ in 0..7 {
        let _ = engine.advance_tick();
    }
    engine.view_into(&mut view);
    let trig_ch = view.channels().first().ok_or("ch0")?;
    assert_eq!(
        (
            trig_ch.instrument.map(NonZeroU8::get),
            trig_ch.sample_index,
            trig_ch.note.map(NonZeroU8::get),
            trig_ch.triggered_at
        ),
        (Some(1), Some(0), Some(49), Some(0))
    );

    let mut reused = Channel::new(64.0);
    reused.muted = true;
    reused.active = true;
    reused.instrument_number = NonZeroU8::new(2);
    reused.sample_instrument = NonZeroU8::new(1);
    reused.sample_index = Some(0);
    reused.note = NonZeroU8::new(49);
    reused.position = 12.0;
    reused.retrig_counter = 3;
    reused.tremor_muted = true;
    reused.triggered_at = Some(960);
    reused.reset(192.0);
    let mut fresh = Channel::new(192.0);
    fresh.muted = true;
    assert_eq!(reused, fresh);

    let tables = OplTables::new();
    let patch: [u8; 11] = [
        0x21, 0x21, 0x10, 0x00, 0xff, 0xff, 0x07, 0x07, 0x00, 0x00, 0x00,
    ];
    let mut voice = create_opl_voice();
    trigger_opl_patch(&mut voice, &patch);
    assert_eq!(
        step_opl_frame(&mut voice, &tables, 440.0, 64.0, f64::NAN).to_bits(),
        0.0_f64.to_bits()
    );
    assert_eq!(
        step_opl_frame(&mut voice, &tables, 440.0, 64.0, 1e-12).to_bits(),
        0.0_f64.to_bits()
    );
    assert_eq!(
        step_opl_frame(&mut voice, &tables, f64::INFINITY, 64.0, 48_000.0).to_bits(),
        0.0_f64.to_bits()
    );
    assert_eq!(
        step_opl_frame(&mut voice, &tables, 440.0, f64::NAN, 48_000.0).to_bits(),
        0.0_f64.to_bits()
    );
    let recovered = step_opl_frame(&mut voice, &tables, 440.0, 64.0, 48_000.0);
    assert!(
        recovered.is_finite() && recovered.abs() > 0.0,
        "resample_phase must not be poisoned"
    );

    assert!(MiddleCRate::new(-1.0).is_err());
    assert!(MiddleCRate::new(0.0).is_err());
    assert!(MiddleCRate::new(f64::NAN).is_err());
    for bad_rate in [48_000.0, 0.0, -48_000.0, f64::NAN, f64::INFINITY] {
        let mut eng = Engine::new(Arc::clone(&module), bad_rate, PlaybackMode::Pass, None);
        let mut left = [0.0_f32; 16];
        let mut right = [0.0_f32; 16];
        eng.render(&mut left, &mut right, 16, 0)?;
        assert!(
            left.iter().all(|v| v.is_finite()) && right.iter().all(|v| v.is_finite()),
            "finite output at sample_rate={bad_rate}"
        );
    }
    Ok(())
}

#[derive(Debug)]
struct SecondReading {
    orders: Vec<u8>,
    sequence_ends: Vec<u16>,
    jump_targets: Vec<u16>,
    jumps_deep: usize,
}

fn second_reading(entries: &[u8], jumps_of: &[Vec<(u8, u8)>; 4]) -> SecondReading {
    const END: u8 = 255;
    const MARKER: u8 = 254;
    let is_end = |e: Option<u8>| e == Some(END);
    let names_pat = |e: Option<u8>| matches!(e, Some(b) if b != END && b != MARKER);

    let mut reached: BTreeMap<usize, usize> = BTreeMap::new();
    if let Some(first_idx) = entries.iter().position(|&b| b != END && b != MARKER) {
        let _ = reached.insert(first_idx, 0);
    }
    let mut grew = true;
    while grew {
        grew = false;
        let current: Vec<(usize, usize)> = reached.iter().map(|(&k, &v)| (k, v)).collect();
        for (place, jumps_taken) in current {
            let entry = entries.get(place).copied();
            let mut next_places: Vec<(usize, usize)> = Vec::new();
            if !is_end(entry) {
                next_places.push((place + 1, jumps_taken));
            }
            if names_pat(entry)
                && let Some(pat_jumps) = jumps_of.get(usize::from(entry.unwrap_or(0)))
            {
                for &(_, to_u8) in pat_jumps {
                    next_places.push((usize::from(to_u8), jumps_taken + 1));
                }
            }
            for (to, taken) in next_places {
                if to < entries.len() && taken < reached.get(&to).copied().unwrap_or(usize::MAX) {
                    let _ = reached.insert(to, taken);
                    grew = true;
                }
            }
        }
    }

    let kept: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter_map(|(at, &b)| (reached.contains_key(&at) && b != END && b != MARKER).then_some(at))
        .collect();
    let jumps_deep = kept
        .iter()
        .filter_map(|at| reached.get(at).copied())
        .max()
        .unwrap_or(0);
    let orders: Vec<u8> = kept
        .iter()
        .map(|&at| entries.get(at).copied().unwrap_or(0))
        .collect();
    let mut sequence_ends: Vec<u16> = Vec::new();
    for (ord_idx, &at) in kept.iter().enumerate() {
        if let Some(&next_at) = kept.get(ord_idx + 1)
            && entries.get(at + 1..next_at).unwrap_or(&[]).contains(&END)
        {
            sequence_ends.push(u16::try_from(ord_idx).unwrap_or(0));
        }
    }
    let orders_len_u16 = u16::try_from(orders.len()).unwrap_or(0);
    let mut jump_targets: Vec<u16> = Vec::with_capacity(entries.len());
    for at in 0..entries.len() {
        let tail = entries.get(at..).unwrap_or(&[]);
        if let Some(first_rel) = tail.iter().position(|&b| b != MARKER)
            && let Some(ord_pos) = kept.iter().position(|&k| k == at + first_rel)
        {
            jump_targets.push(u16::try_from(ord_pos).unwrap_or(orders_len_u16));
        } else {
            jump_targets.push(orders_len_u16);
        }
    }

    SecondReading {
        orders,
        sequence_ends,
        jump_targets,
        jumps_deep,
    }
}

fn gen_entry(rng: &mut u64) -> u8 {
    const END: u8 = 255;
    const MARKER: u8 = 254;
    if (next_u64(rng) & 1) == 0 {
        u8::try_from(next_u64(rng) % 4).unwrap_or(0)
    } else {
        match next_u64(rng) % 3 {
            0 => 9,
            1 => END,
            _ => MARKER,
        }
    }
}

fn gen_jump_cells(rng: &mut u64) -> [Vec<(u8, u8)>; 4] {
    std::array::from_fn(|_| {
        let len = usize::try_from(next_u64(rng) % 3).unwrap_or(0);
        let mut v = Vec::with_capacity(len);
        for _ in 0..len {
            let eff = if (next_u64(rng) & 1) == 0 {
                Effect::Jump.as_u8()
            } else {
                Effect::JumpAtPatternEnd.as_u8()
            };
            let to = u8::try_from(next_u64(rng) % 12).unwrap_or(0);
            v.push((eff, to));
        }
        v
    })
}

#[test]
fn order_roads_reader_matches_fixed_point_second_reading_over_5000_generated_lists() -> TestResult {
    const END: u8 = 255;
    const MARKER: u8 = 254;
    let chan1 = ChannelCount::new(1)?;
    let rows64 = PatternRows::new(64)?;

    let mut rng = 20_261_118_u64;
    let mut lists = 0_usize;
    let mut end_inside = 0_usize;
    let mut two_levels = 0_usize;
    let mut onto_end = 0_usize;
    let mut onto_marker = 0_usize;
    let mut past_list = 0_usize;
    let mut leading = 0_usize;

    for _ in 0..5_000_usize {
        let mut jumps = gen_jump_cells(&mut rng);
        let entries: Vec<u8> = if (next_u64(&mut rng) & 1) == 0 {
            let len = 1 + usize::try_from(next_u64(&mut rng) % 9).unwrap_or(1);
            (0..len).map(|_| gen_entry(&mut rng)).collect()
        } else {
            let first = u8::try_from(next_u64(&mut rng) & 1).unwrap_or(0);
            let second = 2 + u8::try_from(next_u64(&mut rng) & 1).unwrap_or(0);
            let n0 = gen_entry(&mut rng);
            let n1 = gen_entry(&mut rng);
            let n2 = gen_entry(&mut rng);
            if let Some(j_first) = jumps.get_mut(usize::from(first)) {
                j_first.push((Effect::Jump.as_u8(), 3));
            }
            if let Some(j_second) = jumps.get_mut(usize::from(second)) {
                j_second.push((Effect::Jump.as_u8(), 6));
            }
            vec![first, n0, END, second, n1, END, 1 - first, n2]
        };

        let Some(list) = list_with_song(&entries, SCREAM_TRACKER_CODES) else {
            continue;
        };
        lists += 1;

        let mut patterns = Vec::with_capacity(4);
        for pat_jumps in &jumps {
            let mut cells = vec![0_u8; 64 * CELL_BYTES];
            for (row, &(eff, target_entry)) in pat_jumps.iter().enumerate() {
                let base = row * CELL_BYTES;
                if let Some(slot) = cells.get_mut(base + CellField::Effect.offset()) {
                    *slot = eff;
                }
                if let Some(slot) = cells.get_mut(base + CellField::Parameter.offset()) {
                    *slot = target_entry;
                }
            }
            patterns.push(Pattern::new(rows64, chan1, cells.into_boxed_slice())?);
        }

        let song = song_of(&list, &patterns);
        let expected = second_reading(&entries, &jumps);
        assert_eq!(song.orders.as_slice(), expected.orders.as_slice());
        assert_eq!(
            song.sequence_ends.as_ref(),
            expected.sequence_ends.as_slice()
        );

        let orders_len_u16 = u16::try_from(song.orders.as_slice().len()).unwrap_or(0);
        for (at, &exp_target) in expected.jump_targets.iter().enumerate() {
            let actual_target = song.jump_targets.as_ref().map_or_else(
                || u16::try_from(at).unwrap_or(orders_len_u16),
                |jt| jt.get(at).copied().unwrap_or(orders_len_u16),
            );
            assert_eq!(
                actual_target.min(orders_len_u16),
                exp_target.min(orders_len_u16),
                "entry {at}"
            );
        }

        if !song.sequence_ends.is_empty() {
            end_inside += 1;
        }
        if matches!(entries.first().copied(), Some(END | MARKER)) {
            leading += 1;
        }
        let all_named: Vec<usize> = jumps
            .iter()
            .flat_map(|v| v.iter().map(|&(_, e)| usize::from(e)))
            .collect();
        if all_named
            .iter()
            .any(|&e| entries.get(e).copied() == Some(END))
        {
            onto_end += 1;
        }
        if all_named
            .iter()
            .any(|&e| entries.get(e).copied() == Some(MARKER))
        {
            onto_marker += 1;
        }
        if all_named.iter().any(|&e| e >= entries.len()) {
            past_list += 1;
        }
        if expected.jumps_deep >= 2 {
            two_levels += 1;
        }
    }

    for (name, count) in [
        ("lists", lists),
        ("end_inside", end_inside),
        ("two_levels", two_levels),
        ("onto_end", onto_end),
        ("onto_marker", onto_marker),
        ("past_list", past_list),
        ("leading", leading),
    ] {
        assert!(count > 50, "only {count} lists for {name}");
    }
    Ok(())
}

fn is_ident_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn strip_comments_and_strings(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut i = 0_usize;
    while i < bytes.len() {
        let b0 = bytes.get(i).copied();
        let b1 = bytes.get(i + 1).copied();
        if b0 == Some(b'/') && b1 == Some(b'/') {
            i += 2;
            while i < bytes.len() && bytes.get(i).copied() != Some(b'\n') {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        if b0 == Some(b'/') && b1 == Some(b'*') {
            i += 2;
            let mut depth = 1_usize;
            while i < bytes.len() && depth > 0 {
                let c0 = bytes.get(i).copied();
                let c1 = bytes.get(i + 1).copied();
                if c0 == Some(b'/') && c1 == Some(b'*') {
                    depth += 1;
                    i += 2;
                } else if c0 == Some(b'*') && c1 == Some(b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push(' ');
            continue;
        }
        let prev = i.checked_sub(1).and_then(|p| bytes.get(p).copied());
        let prev2 = i.checked_sub(2).and_then(|p| bytes.get(p).copied());
        let raw_prefix_ok = match prev {
            None => true,
            Some(b'b' | b'c') => !prev2.is_some_and(is_ident_continue),
            Some(p) => !is_ident_continue(p),
        };
        if b0 == Some(b'r') && raw_prefix_ok {
            let mut j = i + 1;
            let mut hashes = 0_usize;
            while bytes.get(j).copied() == Some(b'#') {
                hashes += 1;
                j += 1;
            }
            if bytes.get(j).copied() == Some(b'"') {
                j += 1;
                while j < bytes.len() {
                    if bytes.get(j).copied() == Some(b'"') {
                        let mut matched = 0_usize;
                        while matched < hashes && bytes.get(j + 1 + matched).copied() == Some(b'#')
                        {
                            matched += 1;
                        }
                        if matched == hashes {
                            j += 1 + hashes;
                            break;
                        }
                    }
                    j += 1;
                }
                i = j;
                out.push(' ');
                continue;
            }
        }
        if b0 == Some(b'"') {
            i += 1;
            while i < bytes.len() {
                match bytes.get(i).copied() {
                    Some(b'\\') => i = (i + 2).min(bytes.len()),
                    Some(b'"') => {
                        i += 1;
                        break;
                    }
                    Some(_) => i += 1,
                    None => break,
                }
            }
            out.push(' ');
            continue;
        }
        if b0 == Some(b'\'') {
            if b1 == Some(b'\\') {
                i = (i + 3).min(bytes.len());
                while i < bytes.len() && bytes.get(i).copied() != Some(b'\'') {
                    i += 1;
                }
                if bytes.get(i).copied() == Some(b'\'') {
                    i += 1;
                }
                out.push(' ');
                continue;
            }
            if let Some(rest) = source.get(i + 1..) {
                let mut chars = rest.chars();
                if let Some(ch) = chars.next()
                    && ch != '\''
                    && ch != '\n'
                    && chars.next() == Some('\'')
                {
                    i += 1 + ch.len_utf8() + 1;
                    out.push(' ');
                    continue;
                }
            }
        }
        if let Some(ch) = source.get(i..).and_then(|s| s.chars().next()) {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

#[test]
fn math_single_home_source_census_opl_table_and_command_tables_hold() -> TestResult {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let engine_src = manifest_dir.join("src");
    let wasm_src = manifest_dir.join("../lighttracker-wasm/src");
    let mut engine_files = Vec::new();
    collect_rs_files(&engine_src, &mut engine_files)?;
    assert!(engine_files.len() >= 25);

    let inexact_tokens = [
        "libm::pow",
        "libm::sin",
        "libm::tanh",
        "libm::log2",
        ".powf(",
        ".powi(",
        ".sin(",
        ".tanh(",
        ".log2(",
    ];
    let mut math_rs_hits = 0_usize;
    for file in &engine_files {
        let rel = file
            .strip_prefix(&engine_src)?
            .to_string_lossy()
            .replace('\\', "/");
        let text = strip_comments_and_strings(&fs::read_to_string(file)?);
        for tok in inexact_tokens {
            if text.contains(tok) {
                assert_eq!(
                    rel, "math.rs",
                    "inexact math token '{tok}' found outside math.rs in crates/lighttracker-engine/src/{rel}"
                );
                math_rs_hits += 1;
            }
        }
    }
    assert!(
        math_rs_hits >= 4,
        "math.rs must hold at least the 4 libm inexact calls, found {math_rs_hits}"
    );

    let mut wasm_files = Vec::new();
    collect_rs_files(&wasm_src, &mut wasm_files)?;
    for file in &wasm_files {
        let text = strip_comments_and_strings(&fs::read_to_string(file)?);
        for tok in inexact_tokens {
            assert!(
                !text.contains(tok),
                "inexact math token '{tok}' found in crates/lighttracker-wasm: {}",
                file.display()
            );
        }
    }

    let opl_tables = OplTables::new();
    for (a, &v) in opl_tables.exp2_table().iter().enumerate() {
        let exp = pow(2.0, -f64::from(u16::try_from(a).unwrap_or(0)) / 32.0);
        assert_eq!(v.to_bits(), exp.to_bits());
    }

    for code in 0_u8..=255_u8 {
        let ext = effect_of(code, CommandsSet::Extended);
        let ft = effect_of(code, CommandsSet::FastTracker);
        let dr = effect_of(code, CommandsSet::Draft);
        assert_eq!(ft, if code <= 35 { ext } else { None });
        assert_eq!(dr, ft);
        if code >= 36 {
            // Unplayed S3M letters A..Z map to Effect::ParameterOnly.
            let unplayed_letter =
                (UNPLAYED_LETTER_BASE + 1..=UNPLAYED_LETTER_BASE + 26).contains(&code);
            let in_ext = (36..=Effect::ExitLoop.as_u8()).contains(&code)
                || (Effect::FrequencySlideUp.as_u8()..=Effect::FarFineTempo.as_u8())
                    .contains(&code)
                || unplayed_letter;
            assert_eq!(ext.is_some(), in_ext, "code {code}");
            if unplayed_letter {
                assert_eq!(ext, Some(Effect::ParameterOnly), "code {code}");
            }
        }
    }
    let st3_valid = [
        (0x1_u8, Some(St3Extended::Glissando)),
        (0x2, Some(St3Extended::Finetune)),
        (0x3, Some(St3Extended::VibratoWave)),
        (0x4, Some(St3Extended::TremoloWave)),
        (0x5, None),
        (0x6, Some(St3Extended::TickDelay)),
        (0x7, None),
        (0x8, Some(St3Extended::Pan)),
        (0x9, Some(St3Extended::SoundControl)),
        (0xa, Some(St3Extended::HighOffset)),
        (0xb, Some(St3Extended::Loop)),
        (0xc, Some(St3Extended::Cut)),
        (0xd, Some(St3Extended::Delay)),
        (0xe, Some(St3Extended::PatternDelay)),
        (0x0, None),
        (0xf, None),
    ];
    for (nibble, expected) in st3_valid {
        assert_eq!(st3_extended_of(nibble), expected);
    }
    for byte in PAN64_FIRST..=PAN64_LAST {
        assert_eq!(
            volume_command_of(byte, CommandsSet::Extended),
            Some(VolumeCommand::SetPan64)
        );
    }
    for byte in (PAN64_LAST + 1)..0xf0 {
        assert_eq!(volume_command_of(byte, CommandsSet::Extended), None);
    }
    assert_eq!(
        volume_command_of(0xa4, CommandsSet::FastTracker),
        Some(VolumeCommand::VibratoSpeed)
    );
    assert_eq!(
        volume_command_of(0xc8, CommandsSet::FastTracker),
        Some(VolumeCommand::SetPan)
    );
    assert_eq!(
        volume_command_of(0xe4, CommandsSet::Draft),
        Some(VolumeCommand::PanSlideRight)
    );
    Ok(())
}
