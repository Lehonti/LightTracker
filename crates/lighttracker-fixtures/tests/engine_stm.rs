#![forbid(unsafe_code)]

use std::f64::consts::PI;
use std::num::{NonZeroU8, NonZeroU32};

use lighttracker_engine::{
    CELL_BYTES, CellField, Effect, EffectMemory, EngineView, FilePart, FormatRefusal,
    InstrumentPart, InvalidSampleLoopLength, KEY_OFF_NOTE, LoopName, MiddleCRate, Module,
    ModuleError, ModuleFormat, OutOfRangeGlobalVolume, OutOfRangeOrderIndex, OutOfRangeSampleRate,
    OutOfRangeSampleVolume, OutOfRangeSpeed, ParseWarning, Parsed, Pattern, PatternCellCount,
    PatternPart, PeriodLimits, PlayAs, PlaybackMode, PlaybackRules, SampleEndDecay, SampleIndex,
    SampleLoop, SamplePart, Song, StmError, StmField, StmRefusal, Tuning, f64_to_f32, parse_module,
    parse_module_with, parse_stm, tempo_of_tempo_byte,
};
use lighttracker_fixtures::libopenmpt::{
    AfterTheEnd, COMPARE_RATE, COMPARE_RATE_F64, Comparison, PitchAgreement, TICK_FRAMES,
    compare_with_libopenmpt, engine_render, peak, peaks_after_the_end, render_tracker,
    short_square_wave,
};
use lighttracker_fixtures::primitives::{round_i32, round_u8_wrap, usize_to_f64};
use lighttracker_fixtures::s3m_song::note;
use lighttracker_fixtures::song::{
    Family, Measure, first_module_difference, pattern_of, with_module_parts,
};
use lighttracker_fixtures::stm_families::stm_families;
use lighttracker_fixtures::stm_raw::{
    RawStmCell, RawStmFile, RawStmPattern, RawStmSample, raw_stm,
};
use lighttracker_fixtures::stm_song::{StmSong, stm_instrument_of, stm_note, stm_song_of};
use lighttracker_fixtures::stm_writer::write_stm;

const MOST_LEVEL_DB: f64 = 1.0;
const LEAST_CORRELATION: f64 = 0.99;
const LEAST_PITCH_AGREEMENT: f64 = 0.9;
const LEAST_SOUNDING_TICKS: usize = 20;

const NO_NOTE: u8 = 0xff;
const C2_NOTE: u8 = 0x20;
const NO_VOLUME: u8 = 65;
const BREAK_CMD: u8 = 3;
const SLIDE_CMD: u8 = 4;
const TREMOR_CMD: u8 = 9;

fn family_by_name(name: &str) -> Result<Family, String> {
    stm_families()?
        .into_iter()
        .find(|family| family.name == name)
        .ok_or_else(|| format!("no family is named {name}"))
}

fn written(family: &Family) -> Result<(Vec<u8>, Module), String> {
    let bytes = write_stm(&family.module)?;
    let parsed = parse_module(&bytes)
        .map_err(|err| format!("{}: the written song is refused: {err:?}", family.name))?;
    Ok((bytes, parsed.into_parts().0))
}

fn shortfalls(family: &Family, measured: Comparison) -> Vec<String> {
    let mut found = Vec::new();
    for (side, measures) in [("left", measured.left), ("right", measured.right)] {
        if measures.level_db.abs() > MOST_LEVEL_DB || measures.level_db.is_nan() {
            found.push(format!(
                "{side} level {:.2} dB from libopenmpt's",
                measures.level_db
            ));
        }
        if family.measure == Measure::Envelope
            && (measures.correlation < LEAST_CORRELATION || measures.correlation.is_nan())
        {
            found.push(format!(
                "{side} envelope correlation {:.4}",
                measures.correlation
            ));
        }
    }
    if family.measure == Measure::Pitch {
        let PitchAgreement { sounding, agreeing } = measured.pitch;
        if sounding < LEAST_SOUNDING_TICKS {
            found.push(format!("only {sounding} ticks sound"));
        } else if usize_to_f64(agreeing) / usize_to_f64(sounding) < LEAST_PITCH_AGREEMENT {
            found.push(format!("{agreeing} of {sounding} ticks agree in pitch"));
        }
    }
    found
}

fn assert_crafted_family(name: &str) -> Result<(), String> {
    let family = family_by_name(name)?;
    let (bytes, module) = written(&family)?;
    let issues = shortfalls(&family, compare_with_libopenmpt(&bytes, &module)?);
    assert!(
        issues.is_empty(),
        "{name}: shortfalls against libopenmpt: {issues:?}"
    );
    Ok(())
}

fn replaced(module: &Module, from: Effect, to: Effect) -> Result<(Module, usize), String> {
    let from_byte = from.as_u8();
    let to_byte = to.as_u8();
    let mut count = 0_usize;
    let mut patterns = Vec::with_capacity(module.patterns().len());
    for pattern in module.patterns() {
        let mut copy = pattern.cells().to_vec();
        for cell in copy.chunks_exact_mut(CELL_BYTES) {
            if let Some(slot) = cell.get_mut(CellField::Effect.offset())
                && *slot == from_byte
            {
                *slot = to_byte;
                count += 1;
            }
        }
        patterns.push(
            Pattern::new(pattern.rows(), pattern.channels(), copy.into_boxed_slice())
                .map_err(|err| err.to_string())?,
        );
    }
    let updated = with_module_parts(module, |parts| {
        parts.patterns = patterns.into_boxed_slice();
    })?;
    Ok((updated, count))
}

fn raw_tone() -> RawStmSample {
    let data = (0..32_usize)
        .map(|frame| round_u8_wrap(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin()))
        .collect();
    RawStmSample {
        name: String::new(),
        zero: 0,
        length: 32,
        loop_start: 0,
        loop_end: 32,
        volume: 64,
        rate: 8363,
        data,
        paragraph: None,
    }
}

fn stored_cell(note: u8, instrument: u8, volume: u8, command: u8, parameter: u8) -> RawStmCell {
    vec![
        note,
        (instrument << 3) | (volume & 7),
        ((volume >> 3) << 4) | command,
        parameter,
    ]
}

fn raw_song(rows: &[Option<RawStmCell>]) -> Vec<u8> {
    let cells: RawStmPattern = (0..256_usize)
        .map(|index| {
            if index.is_multiple_of(4) {
                rows.get(index / 4)
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| vec![0xfc])
            } else {
                vec![0xfc]
            }
        })
        .collect();
    raw_stm(&RawStmFile {
        title: String::new(),
        tracker: String::from("!Scream!"),
        eof: 0x1a,
        file_type: 2,
        major: 2,
        minor: 21,
        tempo: 0x60,
        global_volume: 64,
        samples: vec![raw_tone()],
        orders: vec![0],
        patterns: vec![cells],
    })
}

fn read_module(bytes: &[u8]) -> Result<Module, String> {
    parse_module(bytes)
        .map(|parsed| parsed.into_parts().0)
        .map_err(|err| format!("the written song is refused: {err:?}"))
}

#[test]
fn crafted_stm_volume_slides() -> Result<(), String> {
    assert_crafted_family("volume slides")
}

#[test]
fn crafted_stm_portamento() -> Result<(), String> {
    assert_crafted_family("portamento")
}

#[test]
fn crafted_stm_tone_portamento() -> Result<(), String> {
    assert_crafted_family("tone portamento")
}

#[test]
fn crafted_stm_vibrato() -> Result<(), String> {
    assert_crafted_family("vibrato")
}

#[test]
fn crafted_stm_arpeggio_by_note() -> Result<(), String> {
    assert_crafted_family("arpeggio by note")
}

#[test]
fn crafted_stm_tremor() -> Result<(), String> {
    assert_crafted_family("tremor")
}

#[test]
fn crafted_stm_tempo_bytes() -> Result<(), String> {
    assert_crafted_family("tempo bytes")
}

#[test]
fn crafted_stm_header_tempo_and_global_volume() -> Result<(), String> {
    assert_crafted_family("the header's tempo and global volume")
}

#[test]
fn crafted_stm_note_cut_and_volume() -> Result<(), String> {
    assert_crafted_family("note cut and volume")
}

#[test]
fn crafted_stm_period_limits() -> Result<(), String> {
    assert_crafted_family("period limits")
}

#[test]
fn crafted_stm_channel_pans() -> Result<(), String> {
    assert_crafted_family("channel pans")
}

#[test]
fn crafted_stm_jumps_at_pattern_end() -> Result<(), String> {
    assert_crafted_family("jumps at the pattern's end")
}

#[test]
fn stm_rule_witness_period_limits() -> Result<(), String> {
    let witness = family_by_name("period limits")?;
    let (bytes, module) = written(&witness)?;
    assert_ne!(
        module.rules().period_limits,
        PeriodLimits::ScreamTracker,
        "premise: the family plays another value of the rule"
    );
    let flipped = with_module_parts(&module, |parts| {
        parts.rules.period_limits = PeriodLimits::ScreamTracker;
    })?;
    assert!(
        !shortfalls(&witness, compare_with_libopenmpt(&bytes, &flipped)?).is_empty(),
        "period_limits witness must diverge from libopenmpt under PeriodLimits::ScreamTracker"
    );
    Ok(())
}

fn assert_command_witness(own: Effect, nearest: Effect, name: &str) -> Result<(), String> {
    let witness = family_by_name(name)?;
    let (bytes, module) = written(&witness)?;
    let (flipped, cells) = replaced(&module, own, nearest)?;
    assert!(cells > 0, "premise: the family holds the command");
    assert!(
        !shortfalls(&witness, compare_with_libopenmpt(&bytes, &flipped)?).is_empty(),
        "command {own:?} played as {nearest:?} in '{name}' must diverge from libopenmpt"
    );
    Ok(())
}

#[test]
fn stm_command_witness_tempo_byte() -> Result<(), String> {
    assert_command_witness(Effect::TempoByte, Effect::SetSpeed, "tempo bytes")
}

#[test]
fn stm_command_witness_jump_at_pattern_end() -> Result<(), String> {
    assert_command_witness(
        Effect::JumpAtPatternEnd,
        Effect::Jump,
        "jumps at the pattern's end",
    )
}

#[test]
fn stm_command_witness_arpeggio_by_note() -> Result<(), String> {
    assert_command_witness(
        Effect::ArpeggioByNote,
        Effect::ArpeggioWithMemory,
        "arpeggio by note",
    )
}

#[test]
fn stm_c12_breaks_to_row_12_of_next_pattern_as_decimal() -> Result<(), String> {
    let tone: Vec<f32> = (0..32_usize)
        .map(|frame| {
            let level = round_i32(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            if level == 0 {
                0.0
            } else {
                f64_to_f32(f64::from(level) / 128.0)
            }
        })
        .collect();
    let song_module = stm_song_of(StmSong {
        patterns: vec![
            pattern_of(
                64,
                4,
                &[(0, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0x12)],
            )?,
            pattern_of(
                64,
                4,
                &[
                    (12, 0, stm_note(2, 0), 1, 0, 0, 0),
                    (14, 3, 0, 0, 0, Effect::PatternBreak.as_u8(), 0x00),
                ],
            )?,
        ],
        orders: vec![0, 1],
        instruments: vec![stm_instrument_of("tone", &tone, true, 8363.0)?],
        tempo: 0x60,
        global_volume: 64,
    })?;
    let bytes = write_stm(&song_module)?;
    let song = Song::open(&bytes).map_err(|err| format!("the written song is refused: {err:?}"))?;
    let mut engine = song.engine(COMPARE_RATE_F64, PlaybackMode::Pass, None);
    for _ in 0..7 {
        let _ = engine.advance_tick();
    }
    let mut view = EngineView::empty(song.module().channels());
    engine.view_into(&mut view);
    assert_eq!((view.order, view.row), (1, 12));

    let rendered = engine_render(song.module(), COMPARE_RATE_F64)?;
    let onset = rendered
        .left
        .iter()
        .position(|&sample| sample.abs() > 0.0)
        .ok_or_else(|| String::from("expected non-zero onset sample"))?;
    assert_eq!(
        round_i32(usize_to_f64(onset) / usize_to_f64(6 * TICK_FRAMES)),
        1
    );
    Ok(())
}

#[test]
fn stm_d00_and_parameter_only_do_nothing_where_libopenmpt_recalls_0a() -> Result<(), String> {
    let build_rows = |with_zeros: bool| -> Vec<u8> {
        raw_song(&[
            Some(stored_cell(C2_NOTE, 1, 64, SLIDE_CMD, 0x04)),
            with_zeros.then(|| stored_cell(NO_NOTE, 0, NO_VOLUME, 0, 0x0a)),
            with_zeros.then(|| stored_cell(NO_NOTE, 0, NO_VOLUME, SLIDE_CMD, 0x00)),
            with_zeros.then(|| stored_cell(NO_NOTE, 0, NO_VOLUME, SLIDE_CMD, 0x00)),
            Some(stored_cell(NO_NOTE, 0, NO_VOLUME, BREAK_CMD, 0x00)),
        ])
    };
    let with_zeros = build_rows(true);
    let without_zeros = build_rows(false);

    let module = read_module(&with_zeros)?;
    let module_without = read_module(&without_zeros)?;
    assert_eq!(
        first_module_difference(&module, &module_without),
        None,
        "the cells read as nothing at all"
    );

    let measured = Family {
        name: String::from("D00"),
        module: module.clone(),
        measure: Measure::Envelope,
    };
    assert!(
        shortfalls(&measured, compare_with_libopenmpt(&without_zeros, &module)?).is_empty(),
        "premise: libopenmpt plays the rows without them as the engine does"
    );
    assert!(
        !shortfalls(&measured, compare_with_libopenmpt(&with_zeros, &module)?).is_empty(),
        "libopenmpt recalls 0A"
    );

    let openmpt_parsed =
        parse_module_with(&with_zeros, PlayAs::Openmpt).map_err(|err| format!("{err:?}"))?;
    let openmpt_mod = openmpt_parsed.module();
    assert_eq!(openmpt_mod.rules().effect_memory, EffectMemory::Shared);
    assert!(
        shortfalls(
            &measured,
            compare_with_libopenmpt(&with_zeros, openmpt_mod)?
        )
        .is_empty()
    );
    Ok(())
}

#[test]
fn stm_i00_alternates_sound_and_silence_where_libopenmpt_recalls_i24() -> Result<(), String> {
    let bytes = raw_song(&[
        Some(stored_cell(C2_NOTE, 1, 64, TREMOR_CMD, 0x24)),
        Some(stored_cell(NO_NOTE, 0, NO_VOLUME, TREMOR_CMD, 0x00)),
        Some(stored_cell(NO_NOTE, 0, NO_VOLUME, BREAK_CMD, 0x00)),
    ]);
    let module = read_module(&bytes)?;
    let rendered = engine_render(&module, COMPARE_RATE_F64)?;
    let sounds = |tick: usize| -> bool {
        let start = tick * TICK_FRAMES + TICK_FRAMES / 4;
        let end = tick * TICK_FRAMES + (3 * TICK_FRAMES) / 4;
        let sum: f64 = rendered
            .left
            .get(start..end)
            .unwrap_or(&[])
            .iter()
            .map(|&sample| {
                let v = f64::from(sample);
                v * v
            })
            .sum();
        (sum / usize_to_f64(TICK_FRAMES / 2)).sqrt() > 0.05
    };
    let observed: Vec<bool> = (0..12_usize).map(sounds).collect();
    assert_eq!(
        observed,
        [
            true, true, true, false, false, false, true, false, true, false, true, false
        ]
    );

    let measured = Family {
        name: String::from("I00"),
        module: module.clone(),
        measure: Measure::Envelope,
    };
    assert!(
        !shortfalls(&measured, compare_with_libopenmpt(&bytes, &module)?).is_empty(),
        "libopenmpt recalls I24"
    );

    let openmpt_parsed =
        parse_module_with(&bytes, PlayAs::Openmpt).map_err(|err| format!("{err:?}"))?;
    let openmpt_mod = openmpt_parsed.module();
    assert_eq!(openmpt_mod.rules().effect_memory, EffectMemory::Shared);
    assert!(shortfalls(&measured, compare_with_libopenmpt(&bytes, openmpt_mod)?).is_empty());
    Ok(())
}

fn cell_of(module: &Module, pattern: usize, row: usize, channel: usize) -> Vec<u8> {
    let at = (row * usize::from(module.channels().get()) + channel) * CELL_BYTES;
    module
        .patterns()
        .get(pattern)
        .and_then(|pat| pat.cells().get(at..at + CELL_BYTES))
        .map_or_else(Vec::new, <[u8]>::to_vec)
}

fn plain_sample() -> RawStmSample {
    RawStmSample {
        name: String::new(),
        zero: 0,
        length: 4,
        loop_start: 0,
        loop_end: 0xffff,
        volume: 64,
        rate: 8363,
        data: vec![0, 64, 0, 0xc0],
        paragraph: None,
    }
}

fn c2_cell() -> RawStmCell {
    vec![0x20, (1 << 3) | 1, 0x80, 0x00]
}

fn raw_pattern(cells: &[RawStmCell]) -> RawStmPattern {
    (0..256_usize)
        .map(|index| cells.get(index).cloned().unwrap_or_else(|| vec![0xfc]))
        .collect()
}

fn base_raw() -> RawStmFile {
    RawStmFile {
        title: String::new(),
        tracker: String::from("!Scream!"),
        eof: 0x1a,
        file_type: 2,
        major: 2,
        minor: 21,
        tempo: 0x60,
        global_volume: 64,
        samples: vec![plain_sample()],
        orders: vec![0],
        patterns: vec![raw_pattern(&[c2_cell()])],
    }
}

fn read_stm_bytes(bytes: &[u8]) -> Result<Parsed, String> {
    parse_stm(bytes).map_err(|err| format!("refused: {err:?}"))
}

fn read_raw(file: &RawStmFile) -> Result<Parsed, String> {
    read_stm_bytes(&raw_stm(file))
}

fn sample_part(instrument: u8, sample: u8) -> Result<SamplePart, String> {
    let inst = NonZeroU8::new(instrument)
        .ok_or_else(|| String::from("instrument index must be non-zero"))?;
    let smp = SampleIndex::new(sample).map_err(|err| err.to_string())?;
    Ok(SamplePart {
        instrument: InstrumentPart(inst),
        sample: smp,
    })
}

fn assert_f32_bits_eq(actual: &[f32], expected: &[f32]) {
    let actual_bits: Vec<u32> = actual.iter().map(|&v| v.to_bits()).collect();
    let expected_bits: Vec<u32> = expected.iter().map(|&v| v.to_bits()).collect();
    assert_eq!(actual_bits, expected_bits);
}

#[test]
fn parse_raw_stm_reads_with_no_warning() -> Result<(), String> {
    let parsed = read_raw(&base_raw())?;
    assert!(parsed.warnings().is_empty());
    let module = parsed.module();
    assert_eq!(module.format(), ModuleFormat::Stm);
    assert_eq!(module.tracker(), "Scream Tracker 2.21");
    assert_eq!(module.rules(), PlaybackRules::SCREAM_TRACKER_2);
    assert_eq!(module.channels().get(), 4);

    let pans = module
        .channel_pans()
        .ok_or_else(|| String::from("expected STM channel pans"))?;
    let actual_pan_bits: Vec<u64> = pans.iter().map(|p| p.to_bits()).collect();
    let expected_pan_bits: Vec<u64> = [
        (192.0 * 255.0) / 256.0,
        (64.0 * 255.0) / 256.0,
        (192.0 * 255.0) / 256.0,
        (64.0 * 255.0) / 256.0,
    ]
    .iter()
    .map(|v: &f64| v.to_bits())
    .collect();
    assert_eq!(actual_pan_bits, expected_pan_bits);

    assert_eq!(module.default_speed().get(), 6);
    assert_eq!(module.default_tempo().to_bits(), 125.0681_f64.to_bits());
    assert_eq!(module.global_volume().get(), 64);
    assert_eq!(module.instruments().len(), 31);
    assert_eq!(
        cell_of(module, 0, 0, 0),
        [49, 1, 0, 0, 0],
        "octave 2, C: the model's C-4"
    );

    let sample = module
        .instruments()
        .first()
        .and_then(|inst| inst.samples().first())
        .ok_or_else(|| String::from("missing sample 0"))?;
    assert_f32_bits_eq(sample.data(), &[0.0, 0.5, 0.0, -0.5]);
    assert_eq!(sample.loop_(), SampleLoop::None);
    let expected_rate = MiddleCRate::new(8363.0).map_err(|err| err.to_string())?;
    assert!(sample.tuning().bit_eq(Tuning::MiddleC {
        rate: expected_rate
    }));
    Ok(())
}

#[test]
fn parse_refuses_unknown_tracker_name() {
    let bytes = raw_stm(&RawStmFile {
        tracker: String::from("!SCREAM!"),
        ..base_raw()
    });
    assert_eq!(parse_stm(&bytes).err(), Some(StmError::NotStm));
}

#[test]
fn parse_refuses_song_file_type_1() {
    let bytes = raw_stm(&RawStmFile {
        file_type: 1,
        ..base_raw()
    });
    assert_eq!(parse_stm(&bytes).err(), Some(StmError::NotStm));
}

#[test]
fn parse_refuses_version_3_21() {
    let bytes = raw_stm(&RawStmFile {
        major: 3,
        ..base_raw()
    });
    assert_eq!(
        parse_stm(&bytes).err(),
        Some(StmError::Refused(StmRefusal::InvalidHeader {
            field: StmField::Version
        }))
    );
}

#[test]
fn parse_refuses_version_2_15() {
    let bytes = raw_stm(&RawStmFile {
        minor: 15,
        ..base_raw()
    });
    assert_eq!(
        parse_stm(&bytes).err(),
        Some(StmError::Refused(StmRefusal::InvalidHeader {
            field: StmField::Version
        }))
    );
}

#[test]
fn parse_refuses_missing_eof_mark() {
    let bytes = raw_stm(&RawStmFile {
        eof: 0x1b,
        ..base_raw()
    });
    assert_eq!(
        parse_stm(&bytes).err(),
        Some(StmError::Refused(StmRefusal::InvalidHeader {
            field: StmField::Version
        }))
    );
}

#[test]
fn parse_refuses_65_patterns() {
    let bytes = raw_stm(&RawStmFile {
        patterns: vec![raw_pattern(&[]); 65],
        ..base_raw()
    });
    assert_eq!(
        parse_stm(&bytes).err(),
        Some(StmError::Refused(StmRefusal::InvalidHeader {
            field: StmField::Patterns
        }))
    );
}

#[test]
fn parse_refuses_global_volume_65() {
    let bytes = raw_stm(&RawStmFile {
        global_volume: 65,
        ..base_raw()
    });
    assert_eq!(
        parse_stm(&bytes).err(),
        Some(StmError::Refused(StmRefusal::InvalidHeader {
            field: StmField::GlobalVolume
        }))
    );
}

#[test]
fn parse_refuses_sample_zero_byte_of_5() {
    let bytes = raw_stm(&RawStmFile {
        samples: vec![RawStmSample {
            zero: 5,
            ..plain_sample()
        }],
        ..base_raw()
    });
    assert_eq!(
        parse_stm(&bytes).err(),
        Some(StmError::Refused(StmRefusal::InvalidHeader {
            field: StmField::Instruments
        }))
    );
}

#[test]
fn parse_refuses_order_naming_pattern_64() {
    let bytes = raw_stm(&RawStmFile {
        orders: vec![0, 64],
        ..base_raw()
    });
    assert_eq!(
        parse_stm(&bytes).err(),
        Some(StmError::Refused(StmRefusal::InvalidHeader {
            field: StmField::Orders
        }))
    );
}

#[test]
fn parse_refuses_file_cut_inside_header() -> Result<(), String> {
    let full = raw_stm(&base_raw());
    let cut = full
        .get(..40)
        .ok_or_else(|| String::from("raw STM shorter than 40 bytes"))?;
    assert_eq!(
        parse_stm(cut).err(),
        Some(StmError::Refused(StmRefusal::Truncated {
            what: FilePart::Header
        }))
    );
    Ok(())
}

#[test]
fn parse_refuses_file_cut_inside_sample_header() -> Result<(), String> {
    let full = raw_stm(&base_raw());
    let cut = full
        .get(..100)
        .ok_or_else(|| String::from("raw STM shorter than 100 bytes"))?;
    let inst2 = NonZeroU8::new(2).ok_or_else(|| String::from("2 is non-zero"))?;
    assert_eq!(
        parse_stm(cut).err(),
        Some(StmError::Refused(StmRefusal::Truncated {
            what: FilePart::Instrument(InstrumentPart(inst2))
        }))
    );
    Ok(())
}

#[test]
fn parse_refuses_file_cut_inside_order_table() -> Result<(), String> {
    let full = raw_stm(&base_raw());
    let cut = full
        .get(..1100)
        .ok_or_else(|| String::from("raw STM shorter than 1100 bytes"))?;
    assert_eq!(
        parse_stm(cut).err(),
        Some(StmError::Refused(StmRefusal::Truncated {
            what: FilePart::OrderTable
        }))
    );
    Ok(())
}

#[test]
fn parse_signature_family_and_module_door_refusal() -> Result<(), String> {
    for tracker in ["!Scream!", "BMOD2STM", "WUZAMOD!", "SWavePro"] {
        let bytes = raw_stm(&RawStmFile {
            tracker: String::from(tracker),
            ..base_raw()
        });
        let parsed = parse_module(&bytes).map_err(|err| format!("{tracker}: {err:?}"))?;
        assert_eq!(parsed.module().format(), ModuleFormat::Stm, "{tracker}");
    }
    let bad = raw_stm(&RawStmFile {
        major: 3,
        ..base_raw()
    });
    assert_eq!(
        parse_module(&bad).err(),
        Some(ModuleError::Refused(FormatRefusal::Stm(
            StmRefusal::InvalidHeader {
                field: StmField::Version
            }
        )))
    );
    Ok(())
}

#[test]
fn parse_tempo_bytes_nibbles_decimal_zero_and_speed_zero_warning() -> Result<(), String> {
    let tempo_of = |minor: u8, tempo: u8| -> Result<(u8, u64), String> {
        let parsed = read_raw(&RawStmFile {
            minor,
            tempo,
            ..base_raw()
        })?;
        Ok((
            parsed.module().default_speed().get(),
            parsed.module().default_tempo().to_bits(),
        ))
    };
    assert_eq!(
        tempo_of(21, 0x84)?,
        (8, tempo_of_tempo_byte(0x84).to_bits())
    );
    assert_eq!(
        tempo_of(10, 84)?,
        (8, tempo_of_tempo_byte(0x84).to_bits()),
        "84 in decimal"
    );
    assert_eq!(tempo_of(21, 0)?, (6, tempo_of_tempo_byte(0x60).to_bits()));

    let slow = read_raw(&RawStmFile {
        tempo: 0x05,
        ..base_raw()
    })?;
    assert_eq!(slow.module().default_speed().get(), 1);
    let speed_warn = OutOfRangeSpeed::new(0).map_err(|err| err.to_string())?;
    assert_eq!(
        slow.warnings(),
        &[ParseWarning::SpeedOutOfRange { speed: speed_warn }]
    );
    Ok(())
}

#[test]
fn parse_global_volume_stated_placeholder_and_before_2_20() -> Result<(), String> {
    assert_eq!(
        read_raw(&RawStmFile {
            global_volume: 40,
            ..base_raw()
        })?
        .module()
        .global_volume()
        .get(),
        40
    );
    assert_eq!(
        read_raw(&RawStmFile {
            minor: 10,
            global_volume: 40,
            ..base_raw()
        })?
        .module()
        .global_volume()
        .get(),
        64
    );
    let placeholder = read_raw(&RawStmFile {
        global_volume: 0x58,
        ..base_raw()
    })?;
    assert_eq!(placeholder.module().global_volume().get(), 64);
    let gv_warn = OutOfRangeGlobalVolume::new(0x58).map_err(|err| err.to_string())?;
    assert_eq!(
        placeholder.warnings(),
        &[ParseWarning::GlobalVolumeOutOfRange {
            global_volume: gv_warn
        }]
    );
    Ok(())
}

#[test]
fn parse_cells_one_byte_codes_volumes_d_nibble_and_zero_commands() -> Result<(), String> {
    let cells: Vec<RawStmCell> = vec![
        vec![0xfb],
        vec![0xfd],
        vec![0xfe, (2 << 3) | 2, (4 << 4) | 4, 0x21],
        vec![0x60, 1, 0x80 | 0x1, 0x00],
        vec![0xff, 1, 0x80 | 0x5, 0x00],
        vec![0xff, 1, 0x80 | 0x9, 0x00],
        vec![0xff, 1, 0x80 | 0x2, 0x00],
        vec![0xff, 1, 0x80 | 0xb, 0x12],
        vec![0x5c, (1 << 3) | 1, 0x80 | 0xa, 0x37],
        vec![0xff, 1, 0x80 | 0x4, 0x00],
    ];
    let parsed = read_raw(&RawStmFile {
        samples: vec![plain_sample(), plain_sample()],
        patterns: vec![raw_pattern(&cells)],
        ..base_raw()
    })?;
    let module = parsed.module();
    let at = |cell: usize| cell_of(module, 0, cell / 4, cell % 4);
    assert_eq!(at(0), [25, 0, 0x10, 0, 0]);
    assert_eq!(at(1), [KEY_OFF_NOTE, 0, 0, 0, 0]);
    assert_eq!(
        at(2),
        [
            KEY_OFF_NOTE,
            2,
            0x10 + 34,
            Effect::VolumeSlideWithFine.as_u8(),
            0x01
        ]
    );
    assert_eq!(at(3), [0, 0, 0, 0, 0]);
    assert_eq!(at(4), [0, 0, 0, 0, 0]);
    assert_eq!(at(5), [0, 0, 0, Effect::Tremor.as_u8(), 0]);
    assert_eq!(at(6), [0, 0, 0, Effect::JumpAtPatternEnd.as_u8(), 0]);
    assert_eq!(at(7), [0, 0, 0, 0, 0]);
    assert_eq!(at(8), [0, 1, 0, Effect::ArpeggioByNote.as_u8(), 0x37]);
    assert_eq!(at(9), [0, 0, 0, 0, 0]);
    let count_one = PatternCellCount::new(1).map_err(|err| err.to_string())?;
    assert_eq!(
        parsed.warnings(),
        &[ParseWarning::NoteOutOfRange {
            what: PatternPart(0),
            cells: count_one
        }]
    );
    Ok(())
}

#[test]
fn parse_axx_before_2_21_is_decimal() -> Result<(), String> {
    let parsed = read_raw(&RawStmFile {
        minor: 20,
        patterns: vec![raw_pattern(&[vec![0xff, 0, 0x80 | 0x1, 84]])],
        ..base_raw()
    })?;
    let cell = cell_of(parsed.module(), 0, 0, 0);
    assert_eq!(
        cell.get(3..5),
        Some([Effect::TempoByte.as_u8(), 0x84].as_slice())
    );
    Ok(())
}

#[test]
fn parse_samples_clamped_volume_loop_rate_and_silent_unread() -> Result<(), String> {
    let samples = vec![
        RawStmSample {
            volume: 70,
            loop_start: 1,
            loop_end: 9,
            ..plain_sample()
        },
        RawStmSample {
            rate: 0,
            ..plain_sample()
        },
        RawStmSample {
            volume: 0,
            ..plain_sample()
        },
        RawStmSample {
            paragraph: Some(2),
            ..plain_sample()
        },
        RawStmSample {
            length: 1,
            ..plain_sample()
        },
    ];
    let parsed = read_raw(&RawStmFile {
        samples,
        ..base_raw()
    })?;
    let module = parsed.module();
    let sample_at = |idx: usize| -> Result<&lighttracker_engine::Sample, String> {
        module
            .instruments()
            .get(idx)
            .and_then(|inst| inst.samples().first())
            .ok_or_else(|| format!("missing sample at slot {idx}"))
    };
    let loud = sample_at(0)?;
    let unrated = sample_at(1)?;
    let silent = sample_at(2)?;
    let in_header = sample_at(3)?;
    let single = sample_at(4)?;

    assert_eq!(loud.volume().to_bits(), 64.0_f64.to_bits());
    let len3 = NonZeroU32::new(3).ok_or_else(|| String::from("3 is non-zero"))?;
    assert_eq!(
        loud.loop_(),
        SampleLoop::forward(1, len3).map_err(|err| err.to_string())?
    );
    let default_rate = MiddleCRate::new(8363.0).map_err(|err| err.to_string())?;
    assert!(
        unrated
            .tuning()
            .bit_eq(Tuning::MiddleC { rate: default_rate })
    );
    assert!(silent.data().is_empty());
    assert!(in_header.data().is_empty());
    assert!(single.data().is_empty());

    let smp1 = sample_part(1, 1)?;
    let smp2 = sample_part(2, 1)?;
    assert_eq!(
        parsed.warnings(),
        &[
            ParseWarning::SampleVolumeOutOfRange {
                what: smp1,
                volume: OutOfRangeSampleVolume::new(70).map_err(|err| err.to_string())?,
            },
            ParseWarning::SampleLoopOutOfRange {
                what: smp1,
                loop_name: LoopName::Loop,
                loop_start: 1,
                loop_length: InvalidSampleLoopLength::new(8).map_err(|err| err.to_string())?,
            },
            ParseWarning::SampleRateOutOfRange {
                what: smp2,
                rate: OutOfRangeSampleRate::new(0).map_err(|err| err.to_string())?,
            },
        ]
    );
    Ok(())
}

#[test]
fn parse_orders_end_codes_v200_and_out_of_range() -> Result<(), String> {
    assert_eq!(
        read_raw(&RawStmFile {
            orders: vec![0, 0, 99, 0],
            ..base_raw()
        })?
        .module()
        .orders(),
        &[0, 0]
    );
    assert_eq!(
        read_raw(&RawStmFile {
            orders: vec![0, 255, 0],
            ..base_raw()
        })?
        .module()
        .orders(),
        &[0]
    );
    assert_eq!(
        read_raw(&RawStmFile {
            minor: 0,
            orders: vec![0, 0],
            ..base_raw()
        })?
        .module()
        .orders(),
        &[0, 0]
    );
    let oob = read_raw(&RawStmFile {
        orders: vec![0, 3],
        ..base_raw()
    })?;
    assert_eq!(
        oob.warnings(),
        &[ParseWarning::OrderOutOfRange {
            order: OutOfRangeOrderIndex::new(1).map_err(|err| err.to_string())?,
            pattern: 3,
        }]
    );
    Ok(())
}

#[test]
fn parse_truncated_pattern_and_sample_keep_data_before_cut() -> Result<(), String> {
    let bytes = raw_stm(&RawStmFile {
        samples: Vec::new(),
        ..base_raw()
    });
    let cut_slice = bytes
        .get(..bytes.len().saturating_sub(100))
        .ok_or_else(|| String::from("slice out of bounds"))?;
    let cut = read_stm_bytes(cut_slice)?;
    assert_eq!(cell_of(cut.module(), 0, 0, 0), [49, 1, 0, 0, 0]);
    assert_eq!(
        cut.warnings(),
        &[ParseWarning::Truncated {
            what: FilePart::Pattern(PatternPart(0))
        }]
    );

    let whole = raw_stm(&base_raw());
    let short_slice = whole
        .get(..whole.len().saturating_sub(1))
        .ok_or_else(|| String::from("slice out of bounds"))?;
    let short = read_stm_bytes(short_slice)?;
    let data = short
        .module()
        .instruments()
        .first()
        .and_then(|inst| inst.samples().first())
        .map(lighttracker_engine::Sample::data)
        .unwrap_or(&[]);
    assert_f32_bits_eq(data, &[0.0, 0.5, 0.0]);
    assert_eq!(
        short.warnings(),
        &[ParseWarning::Truncated {
            what: FilePart::Sample(sample_part(1, 1)?)
        }]
    );
    Ok(())
}

#[test]
fn stm_tone_portamento_on_stopped_voice_stays_silent_where_libopenmpt_starts_it()
-> Result<(), String> {
    let cells = [
        (0, 0, stm_note(2, 0), 1, 0, 0, 0),
        (8, 0, stm_note(2, 2), 1, 0, Effect::TonePorta.as_u8(), 0x08),
        (15, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
    ];
    let bytes = write_stm(&stm_song_of(StmSong {
        patterns: vec![pattern_of(64, 4, &cells)?],
        orders: vec![0],
        instruments: vec![stm_instrument_of("", &short_square_wave(), false, 8363.0)?],
        tempo: 0x60,
        global_volume: 64,
    })?)?;
    let AfterTheEnd {
        ours,
        openmpt,
        theirs,
    } = peaks_after_the_end(&bytes)?;
    assert_eq!(
        ours.to_bits(),
        0.0_f64.to_bits(),
        "the engine sounds after the note, at a peak of {ours}"
    );
    assert!(openmpt > 0.05, "openmpt's peak after the note: {openmpt}");
    assert!(theirs > 0.05, "libopenmpt's peak after the note: {theirs}");
    Ok(())
}

#[test]
fn stm_sample_ending_above_silence_stops_in_tracker_mode_and_decays_in_openmpt_mode()
-> Result<(), String> {
    let ends_loud: Vec<f32> = (0..256_usize)
        .map(|frame| {
            let level = round_i32((96.0 * usize_to_f64(frame)) / 255.0);
            f64_to_f32(f64::from(level) / 128.0)
        })
        .collect();
    let rate = 8363_usize;
    let end = (256 * usize::try_from(COMPARE_RATE).unwrap_or(48_000)) / rate;
    let decay_frames = 256_usize;

    let bytes = write_stm(&stm_song_of(StmSong {
        patterns: vec![pattern_of(64, 4, &[(0, 0, note(4, 0), 1, 0, 0, 0)])?],
        orders: vec![0],
        instruments: vec![stm_instrument_of(
            "",
            &ends_loud,
            false,
            usize_to_f64(rate),
        )?],
        tempo: 0x60,
        global_volume: 64,
    })?)?;

    let parsed = parse_module(&bytes).map_err(|err| format!("{err:?}"))?;
    let ours = engine_render(parsed.module(), COMPARE_RATE_F64)?;
    let theirs = render_tracker(&bytes, COMPARE_RATE)?;

    let at_end = peak(&theirs, end - 100, end);
    assert!(peak(&ours, end - 100, end) > 0.1 && at_end > 0.1);
    assert_eq!(
        peak(&ours, end + 10, end + 4 * decay_frames).to_bits(),
        0.0_f64.to_bits()
    );

    let one_on = peak(&theirs, end + decay_frames, end + decay_frames + 20) / at_end;
    let four_on = peak(&theirs, end + 4 * decay_frames, end + 4 * decay_frames + 20) / at_end;
    assert!(
        one_on > 0.25 && one_on < 0.45,
        "one time constant on: {one_on}"
    );
    assert!(
        four_on > 0.005 && four_on < 0.04,
        "four time constants on: {four_on}"
    );

    let openmpt_parsed =
        parse_module_with(&bytes, PlayAs::Openmpt).map_err(|err| format!("{err:?}"))?;
    let openmpt_mod = openmpt_parsed.module();
    assert_eq!(
        openmpt_mod.rules().sample_end_decay,
        SampleEndDecay::OffsetDecay
    );
    let openmpt_pcm = engine_render(openmpt_mod, COMPARE_RATE_F64)?;
    let openmpt_end = peak(&openmpt_pcm, end - 100, end);
    let openmpt_one_on =
        peak(&openmpt_pcm, end + decay_frames, end + decay_frames + 20) / openmpt_end;
    let openmpt_four_on = peak(
        &openmpt_pcm,
        end + 4 * decay_frames,
        end + 4 * decay_frames + 20,
    ) / openmpt_end;
    assert!(
        openmpt_one_on > 0.25 && openmpt_one_on < 0.45,
        "openmpt one time constant on: {openmpt_one_on}"
    );
    assert!(
        openmpt_four_on > 0.005 && openmpt_four_on < 0.04,
        "openmpt four time constants on: {openmpt_four_on}"
    );
    Ok(())
}
