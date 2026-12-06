#![forbid(unsafe_code)]

use std::f64::consts::PI;
use std::num::{NonZeroU8, NonZeroU32};
use std::sync::Arc;

use lighttracker_engine::{
    CELL_BYTES, Effect, FarError, FarField, FarRefusal, FilePart, FirstTickWaves, FormatRefusal,
    FrequencyModel, InstrumentPart, InvalidSampleLoopLength, LoopName, MISSING_PATTERN_ROWS,
    Module, ModuleError, ModuleFormat, OutOfRangeOrderIndex, OutOfRangeSampleVolume,
    OutOfRangeSpeed, ParseWarning, Parsed, PatternCellCount, PatternPart, PeriodLimits, PlayAs,
    PlaybackRules, RetriggerRule, SampleIndex, SampleLoop, SamplePart, Song, Tuning, format_of,
    parse_far, parse_module, parse_module_with,
};
use lighttracker_fixtures::far_families::{FarFamily, far_families};
use lighttracker_fixtures::far_writer::{
    FAR_AT_HEADER_LENGTH, FAR_AT_TITLE_END, FAR_CHANNELS, FAR_HEADER_BYTES,
    FAR_ORDER_AT_PATTERN_SIZES, FAR_ORDER_END, FAR_ORDER_HEADER_BYTES, FAR_ORDER_MARKER,
    FAR_PATTERN_HEAD_BYTES, FAR_ROW_BYTES, FarCell, FarFile, FarFrames, FarLoop, FarPattern,
    FarSample, effect, effect_cell, lay_out_far, note_cell,
};
use lighttracker_fixtures::libopenmpt::{
    COMPARE_RATE, COMPARE_RATE_F64, Comparison, PITCH_CENTS, PitchAgreement, StereoPcm,
    brief_tone_frequency, cents_above, cents_by_tick, compare_with_libopenmpt, engine_render,
    level_db, peak, render_tracker, rendered_frames_at, short_square_wave,
};
use lighttracker_fixtures::primitives::{
    f64_to_usize_trunc, low_u8_usize, round_i32, usize_to_f64,
};
use lighttracker_fixtures::rules::{BASELINE_DRAFT_RULES, rules_beyond_baseline};
use lighttracker_fixtures::song::{Measure, with_module_parts};

const C4: u8 = 25;
const C5: u8 = 37;
const D4: u8 = 27;
const C4_TONE: f64 = 16_726.0 / 32.0;
const FAR_TICK_FRAMES: usize = 1_500;
const FADE_FRAMES: usize = 4_800;

fn sine_32_i8() -> Vec<i8> {
    (0..32_usize)
        .map(|frame| {
            let v = round_i32(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            i8::try_from(v.clamp(i32::from(i8::MIN), i32::from(i8::MAX))).unwrap_or(0)
        })
        .collect()
}

fn pluck_6000_i8() -> Vec<i8> {
    (0..6_000_usize)
        .map(|frame| {
            let f = usize_to_f64(frame);
            let v = round_i32(120.0 * (-f / 1400.0).exp() * ((2.0 * PI * f) / 16.0).sin());
            i8::try_from(v.clamp(i32::from(i8::MIN), i32::from(i8::MAX))).unwrap_or(0)
        })
        .collect()
}

fn order_out_of_range(order: u16, pattern: u8) -> Result<ParseWarning, String> {
    Ok(ParseWarning::OrderOutOfRange {
        order: OutOfRangeOrderIndex::new(order).map_err(|e| e.to_string())?,
        pattern,
    })
}

fn pass_frames_at(module: &Module, sample_rate: f64) -> Result<usize, String> {
    let frames = Song::from_module(Arc::new(module.clone()))
        .measure_pass(sample_rate)
        .frames();
    usize::try_from(frames).map_err(|e| e.to_string())
}

const BLANK_RATE: f64 = 48_000.0;
const BLANK_SPEED: u8 = 4;
const BLANK_TICK_SECONDS: f64 = 2.5 / 80.0;
const BLANK_STORED_ROWS: u16 = 16;
const BLANK_UNWRITTEN: u8 = 9;

fn blank_lasting(rows: u16) -> f64 {
    f64::from(rows) * f64::from(BLANK_SPEED) * BLANK_TICK_SECONDS
}

fn blank_plain() -> FarPattern {
    FarPattern {
        rows: BLANK_STORED_ROWS,
        cells: Vec::new(),
        break_row: 0,
    }
}

fn blank_file_of(patterns: Vec<FarPattern>, orders: Vec<u8>, restart: u8) -> FarFile {
    let square: Vec<i8> = (0..64_usize)
        .map(|frame| if frame % 16 < 8 { 64 } else { -64 })
        .collect();
    FarFile {
        title: String::new(),
        speed: BLANK_SPEED,
        pans: vec![8; FAR_CHANNELS],
        channels_on: vec![true; FAR_CHANNELS],
        patterns,
        orders,
        restart,
        samples: vec![Some(FarSample {
            name: String::from("square"),
            frames: FarFrames::I8(square),
            volume: 16,
            loop_: Some(FarLoop { start: 0, end: 64 }),
        })],
    }
}

fn blank_seconds(parsed: &Parsed) -> f64 {
    Song::from_module(Arc::new(parsed.module().clone()))
        .measure_pass(BLANK_RATE)
        .seconds()
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let pair: [u8; 2] = bytes
        .get(offset..offset + 2)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| format!("u16 offset {offset} out of bounds"))?;
    Ok(u16::from_le_bytes(pair))
}

fn with_stated_size(file: &FarFile, pattern: usize, size: u16) -> Result<Vec<u8>, String> {
    let bytes = lay_out_far(file);
    let size_at = |index: usize| FAR_HEADER_BYTES + FAR_ORDER_AT_PATTERN_SIZES + 2 * index;
    let mut prefix_sum = 0_usize;
    for index in 0..pattern {
        prefix_sum += usize::from(read_u16_le(&bytes, size_at(index))?);
    }
    let at = FAR_HEADER_BYTES + FAR_ORDER_HEADER_BYTES + prefix_sum;
    let laid = usize::from(read_u16_le(&bytes, size_at(pattern))?);
    let head = bytes
        .get(..at)
        .ok_or_else(|| String::from("pattern prefix out of bounds"))?;
    let tail = bytes
        .get(at + laid..)
        .ok_or_else(|| String::from("pattern suffix out of bounds"))?;
    let mut changed = Vec::with_capacity(head.len() + usize::from(size) + tail.len());
    changed.extend_from_slice(head);
    changed.resize(head.len() + usize::from(size), 0);
    changed.extend_from_slice(tail);
    let off = size_at(pattern);
    let slot = changed
        .get_mut(off..off + 2)
        .ok_or_else(|| String::from("pattern size slot out of bounds"))?;
    slot.copy_from_slice(&size.to_le_bytes());
    Ok(changed)
}

#[test]
fn far_blank_pattern_past_stored_plays_64_blank_rows_at_end_and_mid_song() -> Result<(), String> {
    assert_eq!(MISSING_PATTERN_ROWS, 64, "the lengths count 64 blank rows");
    let stored_secs = blank_lasting(BLANK_STORED_ROWS);
    let blank_secs = blank_lasting(MISSING_PATTERN_ROWS);
    assert_eq!(stored_secs.to_bits(), 2.0_f64.to_bits());
    assert_eq!(blank_secs.to_bits(), 8.0_f64.to_bits());

    let at_end = parse_far(&lay_out_far(&blank_file_of(
        vec![blank_plain(), blank_plain()],
        vec![0, 1, BLANK_UNWRITTEN],
        0,
    )))
    .map_err(|e| format!("refused: {e:?}"))?;
    assert_eq!(at_end.module().orders(), &[0, 1, BLANK_UNWRITTEN]);
    assert_eq!(
        at_end.warnings(),
        &[order_out_of_range(2, BLANK_UNWRITTEN)?]
    );
    assert_eq!(
        blank_seconds(&at_end).to_bits(),
        (2.0 * stored_secs + blank_secs).to_bits()
    );

    let mid_song = parse_far(&lay_out_far(&blank_file_of(
        vec![blank_plain(), blank_plain()],
        vec![0, BLANK_UNWRITTEN, 1],
        0,
    )))
    .map_err(|e| format!("refused: {e:?}"))?;
    assert_eq!(mid_song.module().orders(), &[0, BLANK_UNWRITTEN, 1]);
    assert_eq!(
        mid_song.warnings(),
        &[order_out_of_range(1, BLANK_UNWRITTEN)?]
    );
    assert_eq!(
        blank_seconds(&mid_song).to_bits(),
        (2.0 * stored_secs + blank_secs).to_bits()
    );
    Ok(())
}

#[test]
fn far_blank_pattern_with_no_size_or_too_small_for_row_plays_64_blank_rows() -> Result<(), String> {
    let stored_secs = blank_lasting(BLANK_STORED_ROWS);
    let blank_secs = blank_lasting(MISSING_PATTERN_ROWS);
    let expected_secs = 2.0 * stored_secs + blank_secs;

    let file = blank_file_of(
        vec![
            blank_plain(),
            FarPattern {
                rows: 0,
                cells: Vec::new(),
                break_row: 0,
            },
            blank_plain(),
        ],
        vec![0, 1, 2],
        0,
    );
    let bytes = with_stated_size(&file, 1, 0)?;
    assert_eq!(
        bytes.len(),
        lay_out_far(&file).len() - 2,
        "the pattern's two bytes are gone"
    );
    let size_zero = parse_far(&bytes).map_err(|e| format!("refused: {e:?}"))?;
    let rows_zero: Vec<u16> = size_zero
        .module()
        .patterns()
        .iter()
        .map(|p| p.rows().get())
        .collect();
    assert_eq!(
        rows_zero,
        [BLANK_STORED_ROWS, MISSING_PATTERN_ROWS, BLANK_STORED_ROWS]
    );
    assert_eq!(size_zero.module().orders(), &[0, 1, 2]);
    assert_eq!(size_zero.warnings(), &[order_out_of_range(1, 1)?]);
    assert_eq!(blank_seconds(&size_zero).to_bits(), expected_secs.to_bits());

    let no_row = parse_far(&lay_out_far(&file)).map_err(|e| format!("refused: {e:?}"))?;
    assert_eq!(no_row.module().orders(), &[0, 1, 2]);
    assert_eq!(no_row.warnings(), &[order_out_of_range(1, 1)?]);
    assert_eq!(blank_seconds(&no_row).to_bits(), expected_secs.to_bits());

    let short_bytes = with_stated_size(&file, 1, 40)?;
    let stated_short = usize::from(read_u16_le(
        &short_bytes,
        FAR_HEADER_BYTES + FAR_ORDER_AT_PATTERN_SIZES + 2,
    )?);
    assert!(
        (FAR_PATTERN_HEAD_BYTES + 1..FAR_PATTERN_HEAD_BYTES + FAR_ROW_BYTES)
            .contains(&stated_short)
    );
    let short = parse_far(&short_bytes).map_err(|e| format!("refused: {e:?}"))?;
    let rows_short: Vec<u16> = short
        .module()
        .patterns()
        .iter()
        .map(|p| p.rows().get())
        .collect();
    assert_eq!(
        rows_short,
        [BLANK_STORED_ROWS, MISSING_PATTERN_ROWS, BLANK_STORED_ROWS]
    );
    assert_eq!(short.module().orders(), &[0, 1, 2]);
    assert_eq!(short.warnings(), &[order_out_of_range(1, 1)?]);
    assert_eq!(blank_seconds(&short).to_bits(), expected_secs.to_bits());
    Ok(())
}

#[test]
fn far_blank_pattern_plays_at_speed_in_force_not_header_speed() -> Result<(), String> {
    let sets_two = FarPattern {
        rows: BLANK_STORED_ROWS,
        cells: vec![effect_cell(0, 0, 0, effect('F', 2))],
        break_row: 0,
    };
    let bytes = with_stated_size(
        &blank_file_of(
            vec![
                sets_two,
                FarPattern {
                    rows: 0,
                    cells: Vec::new(),
                    break_row: 0,
                },
                blank_plain(),
            ],
            vec![0, 1, 2],
            0,
        ),
        1,
        0,
    )?;
    let read = parse_far(&bytes).map_err(|e| format!("refused: {e:?}"))?;
    let rows: Vec<u16> = read
        .module()
        .patterns()
        .iter()
        .map(|p| p.rows().get())
        .collect();
    assert_eq!(
        rows,
        [BLANK_STORED_ROWS, MISSING_PATTERN_ROWS, BLANK_STORED_ROWS]
    );
    let expected = f64::from(BLANK_STORED_ROWS + MISSING_PATTERN_ROWS + BLANK_STORED_ROWS)
        * 2.0
        * BLANK_TICK_SECONDS;
    assert_eq!(blank_seconds(&read).to_bits(), expected.to_bits());
    assert_eq!(blank_seconds(&read).to_bits(), 6.0_f64.to_bits());
    Ok(())
}

#[test]
fn far_restart_order_names_entry_when_unstored_pattern_precedes_it() -> Result<(), String> {
    let before = parse_far(&lay_out_far(&blank_file_of(
        vec![blank_plain(), blank_plain()],
        vec![0, BLANK_UNWRITTEN, 1, 0],
        2,
    )))
    .map_err(|e| format!("refused: {e:?}"))?;
    assert_eq!(before.module().orders(), &[0, BLANK_UNWRITTEN, 1, 0]);
    assert_eq!(before.module().restart_order(), 2);
    assert_eq!(
        before
            .module()
            .orders()
            .get(usize::from(before.module().restart_order())),
        Some(&1)
    );

    let on_it = parse_far(&lay_out_far(&blank_file_of(
        vec![blank_plain(), blank_plain()],
        vec![0, BLANK_UNWRITTEN, 1, 0],
        1,
    )))
    .map_err(|e| format!("refused: {e:?}"))?;
    assert_eq!(on_it.module().restart_order(), 1);
    assert_eq!(on_it.warnings(), &[order_out_of_range(1, BLANK_UNWRITTEN)?]);

    let marked = parse_far(&lay_out_far(&blank_file_of(
        vec![blank_plain(), blank_plain()],
        vec![0, FAR_ORDER_MARKER, BLANK_UNWRITTEN, 1, 0],
        4,
    )))
    .map_err(|e| format!("refused: {e:?}"))?;
    assert_eq!(marked.module().orders(), &[0, BLANK_UNWRITTEN, 1, 0]);
    assert_eq!(marked.module().restart_order(), 3);
    Ok(())
}

#[test]
fn far_note_on_last_stored_row_rings_into_blank_pattern() -> Result<(), String> {
    let ringing = FarPattern {
        rows: BLANK_STORED_ROWS,
        cells: vec![note_cell(BLANK_STORED_ROWS - 1, 0, C4, 1, 16, 0)],
        break_row: 0,
    };
    let read = parse_far(&lay_out_far(&blank_file_of(
        vec![blank_plain(), ringing],
        vec![0, 1, BLANK_UNWRITTEN],
        0,
    )))
    .map_err(|e| format!("refused: {e:?}"))?;
    let render = engine_render(read.module(), COMPARE_RATE_F64)?;
    let compare_rate_usize = usize::try_from(COMPARE_RATE).map_err(|e| e.to_string())?;
    let blank_starts = usize::try_from(round_i32(
        2.0 * blank_lasting(BLANK_STORED_ROWS) * COMPARE_RATE_F64,
    ))
    .map_err(|e| e.to_string())?;
    assert!(
        render.left.len() > blank_starts + compare_rate_usize,
        "the song plays past its second pattern: {} frames",
        render.left.len()
    );
    let first_second = render
        .left
        .get(blank_starts..blank_starts + compare_rate_usize)
        .ok_or_else(|| String::from("blank window out of bounds"))?;
    let peak_val = first_second
        .iter()
        .fold(0.0_f32, |most, &sample| most.max(sample.abs()));
    assert!(
        f64::from(peak_val) > 0.01,
        "the note rings into the blank pattern: peak {peak_val}"
    );
    Ok(())
}

const MOST_LEVEL_DB: f64 = 1.0;
const LEAST_CORRELATION: f64 = 0.99;
const LEAST_PITCH_AGREEMENT: f64 = 0.9;
const LEAST_SOUNDING_TICKS: usize = 20;

fn written_family(family: &FarFamily) -> Result<(Vec<u8>, Module), String> {
    let bytes = lay_out_far(&family.file);
    let parsed = parse_module(&bytes)
        .map_err(|err| format!("{}: the written song is refused: {err:?}", family.name))?;
    Ok((bytes, parsed.module().clone()))
}

fn shortfalls(family: &FarFamily, measured: Comparison) -> Vec<String> {
    let mut found = Vec::new();
    for (side, measures) in [("left", measured.left), ("right", measured.right)] {
        let abs_db = measures.level_db.abs();
        if abs_db.is_nan() || abs_db > MOST_LEVEL_DB {
            found.push(format!(
                "{side} level {:.2} dB from libopenmpt's",
                measures.level_db
            ));
        }
        if family.measure == Some(Measure::Envelope)
            && (measures.correlation.is_nan() || measures.correlation < LEAST_CORRELATION)
        {
            found.push(format!(
                "{side} envelope correlation {:.4}",
                measures.correlation
            ));
        }
    }
    if family.measure == Some(Measure::Pitch) {
        let PitchAgreement { sounding, agreeing } = measured.pitch;
        if sounding < LEAST_SOUNDING_TICKS {
            found.push(format!("only {sounding} ticks sound"));
        } else if usize_to_f64(agreeing) / usize_to_f64(sounding) < LEAST_PITCH_AGREEMENT {
            found.push(format!("{agreeing} of {sounding} ticks agree in pitch"));
        }
    }
    if measured.frames.libopenmpt.checked_sub(measured.frames.ours) != Some(FADE_FRAMES) {
        found.push(format!(
            "{} frames, libopenmpt's {} with its fade",
            measured.frames.ours, measured.frames.libopenmpt
        ));
    }
    found
}

fn find_family(name: &str) -> Result<FarFamily, String> {
    far_families()
        .into_iter()
        .find(|each| each.name == name)
        .ok_or_else(|| format!("no family is named {name}"))
}

fn assert_crafted_family(name: &str) -> Result<(), String> {
    let family = find_family(name)?;
    assert!(!family.is_decision(), "{name} is a decision family");
    let (bytes, module) = written_family(&family)?;
    let issues = shortfalls(&family, compare_with_libopenmpt(&bytes, &module)?);
    assert!(issues.is_empty(), "{name}: {issues:?}");
    Ok(())
}

fn assert_rule_witness(
    rule_name: &str,
    family_name: &str,
    flip: impl FnOnce(&mut PlaybackRules),
) -> Result<(), String> {
    let witness = find_family(family_name)?;
    let (bytes, module) = written_family(&witness)?;
    let mut flipped_rules = module.rules();
    flip(&mut flipped_rules);
    assert_ne!(
        module.rules(),
        flipped_rules,
        "premise: '{family_name}' plays the FAR value of {rule_name}"
    );
    let flipped = with_module_parts(&module, |parts| {
        parts.rules = flipped_rules;
    })?;
    let issues = shortfalls(&witness, compare_with_libopenmpt(&bytes, &flipped)?);
    assert!(
        !issues.is_empty(),
        "flipping {rule_name} on '{family_name}' should diverge from libopenmpt"
    );
    Ok(())
}

#[test]
fn far_crafted_pitch_adjust() -> Result<(), String> {
    assert_crafted_family("pitch adjust")
}

#[test]
fn far_crafted_vibrato() -> Result<(), String> {
    assert_crafted_family("vibrato")
}

#[test]
fn far_crafted_volume_slides() -> Result<(), String> {
    assert_crafted_family("volume slides")
}

#[test]
fn far_crafted_slide_to_volume_and_balance() -> Result<(), String> {
    assert_crafted_family("slide to volume and balance")
}

#[test]
fn far_crafted_tempo_breaks_and_channels_turned_off() -> Result<(), String> {
    assert_crafted_family("tempo, breaks and channels turned off")
}

#[test]
fn far_crafted_floor_of_16_hz() -> Result<(), String> {
    assert_crafted_family("the floor of 16 Hz")
}

#[test]
fn far_every_rule_beyond_baseline_has_a_witness() {
    let families = far_families();
    assert_eq!(families.len(), 10);
    assert_eq!(families.iter().filter(|f| !f.is_decision()).count(), 6);
    assert_eq!(families.iter().filter(|f| f.is_decision()).count(), 4);

    let mut witnessed = [
        "commands",
        "periods",
        "periodLimits",
        "firstTickWaves",
        "panLaw",
        "gainRamp",
        "retrigger",
        "tickFrames",
        "tonePortaOnStopped",
    ];
    witnessed.sort_unstable();
    let mut beyond = rules_beyond_baseline(PlaybackRules::FARANDOLE);
    beyond.sort_unstable();
    assert_eq!(witnessed.as_slice(), beyond.as_slice());
}

#[test]
fn far_witness_commands_rule() -> Result<(), String> {
    assert_rule_witness("commands", "pitch adjust", |rules| {
        rules.commands = BASELINE_DRAFT_RULES.commands;
    })
}

#[test]
fn far_witness_periods_rule() -> Result<(), String> {
    assert_rule_witness("periods", "pitch adjust", |rules| {
        rules.periods = BASELINE_DRAFT_RULES.periods;
    })
}

#[test]
fn far_witness_period_limits_rule() -> Result<(), String> {
    assert_rule_witness("periodLimits", "the floor of 16 Hz", |rules| {
        rules.period_limits = BASELINE_DRAFT_RULES.period_limits;
    })
}

#[test]
fn far_witness_first_tick_waves_rule() -> Result<(), String> {
    assert_rule_witness("firstTickWaves", "vibrato", |rules| {
        rules.first_tick_waves = BASELINE_DRAFT_RULES.first_tick_waves;
    })
}

#[test]
fn far_witness_pan_law_rule() -> Result<(), String> {
    assert_rule_witness("panLaw", "slide to volume and balance", |rules| {
        rules.pan_law = BASELINE_DRAFT_RULES.pan_law;
    })
}

#[test]
fn far_witness_gain_ramp_rule() -> Result<(), String> {
    assert_rule_witness(
        "gainRamp",
        "tempo, breaks and channels turned off",
        |rules| {
            rules.gain_ramp = BASELINE_DRAFT_RULES.gain_ramp;
        },
    )
}

#[test]
fn far_witness_tick_frames_at_44100_hz() -> Result<(), String> {
    let (bytes, module) = written_family(&find_family("tempo, breaks and channels turned off")?)?;
    let rate = 44_100_u32;
    let fade_frames = 4_410_usize;
    let theirs = rendered_frames_at(&bytes, rate)?
        .checked_sub(fade_frames)
        .ok_or_else(|| String::from("libopenmpt render shorter than fade"))?;
    assert_eq!(pass_frames_at(&module, f64::from(rate))?, theirs);
    let flipped = with_module_parts(&module, |parts| {
        parts.rules.tick_frames = BASELINE_DRAFT_RULES.tick_frames;
    })?;
    assert_ne!(pass_frames_at(&flipped, f64::from(rate))?, theirs);
    Ok(())
}

const DECISION_MOST_CENTS: f64 = 0.5;

#[derive(Debug, Clone, Copy)]
enum DecisionSample {
    Tone,
    Pluck,
}

fn decision_song_of(cells: Vec<FarCell>, rows: u16, sample: DecisionSample) -> Vec<u8> {
    let built = match sample {
        DecisionSample::Tone => {
            let frames = sine_32_i8();
            let end = u32::try_from(frames.len()).unwrap_or(32);
            FarSample {
                name: String::new(),
                frames: FarFrames::I8(frames),
                volume: 16,
                loop_: Some(FarLoop { start: 0, end }),
            }
        }
        DecisionSample::Pluck => FarSample {
            name: String::new(),
            frames: FarFrames::I8(pluck_6000_i8()),
            volume: 16,
            loop_: None,
        },
    };
    lay_out_far(&FarFile {
        title: String::new(),
        speed: 4,
        pans: vec![8; FAR_CHANNELS],
        channels_on: vec![true; FAR_CHANNELS],
        patterns: vec![FarPattern {
            rows,
            cells,
            break_row: 0,
        }],
        orders: vec![0],
        restart: 0,
        samples: vec![Some(built)],
    })
}

fn module_with_play_as(bytes: &[u8], play_as: PlayAs) -> Result<Module, String> {
    let parsed = parse_module_with(bytes, play_as).map_err(|e| format!("refused: {e:?}"))?;
    assert!(
        parsed.warnings().is_empty(),
        "unexpected warnings: {:?}",
        parsed.warnings()
    );
    Ok(parsed.module().clone())
}

fn told_cents(cents: &[f64]) -> String {
    cents
        .iter()
        .map(|v| format!("{v:.2}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[test]
fn far_decision_note_port_reaches_note_in_x_eighths_of_second() -> Result<(), String> {
    let bytes = decision_song_of(
        vec![
            note_cell(0, 0, C4, 1, 16, 0),
            note_cell(2, 0, C5, 1, 0, effect('3', 4)),
        ],
        10,
        DecisionSample::Tone,
    );
    let ours_pcm = engine_render(
        &module_with_play_as(&bytes, PlayAs::Tracker)?,
        COMPARE_RATE_F64,
    )?;
    let ours = cents_by_tick(&ours_pcm.left, 8, 32, FAR_TICK_FRAMES, C4_TONE)?;
    for (tick, &each) in ours.iter().enumerate() {
        let step = 1200.0 * (1.0 + (usize_to_f64(tick + 1) / 16.0).min(1.0)).log2();
        assert!(
            (each - step).abs() < DECISION_MOST_CENTS,
            "by tick: {}",
            told_cents(&ours)
        );
    }

    let theirs_pcm = render_tracker(&bytes, COMPARE_RATE)?;
    let theirs = cents_by_tick(&theirs_pcm.left, 8, 32, FAR_TICK_FRAMES, C4_TONE)?;
    let t0 = theirs
        .first()
        .copied()
        .ok_or_else(|| String::from("missing tick 0"))?;
    let t3 = theirs
        .get(3)
        .copied()
        .ok_or_else(|| String::from("missing tick 3"))?;
    assert!(
        t0.abs() < 1.0,
        "libopenmpt by tick: {}",
        told_cents(&theirs)
    );
    let tail = theirs
        .get(4..)
        .ok_or_else(|| String::from("missing ticks 4.."))?;
    assert!(
        tail.iter()
            .all(|&each| (each - t3).abs() < 0.1 && each < 1000.0),
        "libopenmpt by tick: {}",
        told_cents(&theirs)
    );

    let openmpt_pcm = engine_render(
        &module_with_play_as(&bytes, PlayAs::Openmpt)?,
        COMPARE_RATE_F64,
    )?;
    let openmpt = cents_by_tick(&openmpt_pcm.left, 8, 32, FAR_TICK_FRAMES, C4_TONE)?;
    for (tick, (&each, &their)) in openmpt.iter().zip(theirs.iter()).enumerate() {
        assert!(
            (each - their).abs() < DECISION_MOST_CENTS,
            "openmpt tick {tick}: {}",
            told_cents(&openmpt)
        );
    }
    Ok(())
}

fn assert_stop_ends_note_port(stop: FarCell, held: f64) -> Result<(), String> {
    let bytes = decision_song_of(
        vec![
            note_cell(0, 0, C4, 1, 16, 0),
            note_cell(2, 0, C5, 1, 0, effect('3', 15)),
            stop,
        ],
        10,
        DecisionSample::Tone,
    );
    let ours_pcm = engine_render(
        &module_with_play_as(&bytes, PlayAs::Tracker)?,
        COMPARE_RATE_F64,
    )?;
    let ours = cents_by_tick(&ours_pcm.left, 16, 40, FAR_TICK_FRAMES, C4_TONE)?;
    assert!(
        ours.iter()
            .all(|&each| (each - held).abs() < DECISION_MOST_CENTS),
        "by tick from row 4: {}",
        told_cents(&ours)
    );
    Ok(())
}

#[test]
fn far_decision_pitch_adjust_ends_note_port() -> Result<(), String> {
    assert_stop_ends_note_port(effect_cell(4, 0, 0, effect('1', 1)), 229.52)
}

#[test]
fn far_decision_note_ends_note_port() -> Result<(), String> {
    assert_stop_ends_note_port(note_cell(4, 0, D4, 1, 0, 0), 199.97)
}

#[test]
fn far_decision_fine_tempo_scales_ticks_and_coarse_tempo_keeps_it() -> Result<(), String> {
    let bytes = decision_song_of(
        vec![
            note_cell(0, 0, C4, 1, 16, effect('E', 8)),
            effect_cell(4, 0, 0, effect('F', 2)),
            effect_cell(8, 0, 0, effect('D', 0)),
        ],
        16,
        DecisionSample::Pluck,
    );
    assert_eq!(
        pass_frames_at(
            &module_with_play_as(&bytes, PlayAs::Tracker)?,
            COMPARE_RATE_F64
        )?,
        4 * 4 * 1200 + 4 * 2 * 1333 + 8 * 2 * 1500
    );
    let coarse_only = 4 * 4 * 1500 + 12 * 2 * 1500;
    assert_eq!(
        rendered_frames_at(&bytes, COMPARE_RATE)?
            .checked_sub(FADE_FRAMES)
            .ok_or_else(|| String::from("short render"))?,
        coarse_only
    );
    assert_eq!(
        pass_frames_at(
            &module_with_play_as(&bytes, PlayAs::Openmpt)?,
            COMPARE_RATE_F64
        )?,
        coarse_only
    );
    Ok(())
}

#[test]
fn far_decision_fine_tempo_keeps_farandole_bounds() -> Result<(), String> {
    let mut cells = vec![
        note_cell(0, 0, C4, 1, 16, effect('D', 15)),
        effect_cell(1, 0, 0, effect('D', 15)),
        effect_cell(2, 0, 0, effect('D', 15)),
    ];
    for row in 3_u16..=7 {
        cells.push(effect_cell(row, 0, 0, effect('E', 15)));
    }
    let bytes = decision_song_of(cells, 10, DecisionSample::Pluck);
    let tempos = [
        42.5_f64, 5.0, 80.0, 117.5, 155.0, 192.5, 230.0, 330.0, 330.0, 330.0,
    ];
    let expected: usize = tempos
        .iter()
        .map(|&tempo| 4 * f64_to_usize_trunc((COMPARE_RATE_F64 * 2.5) / tempo))
        .sum();
    assert_eq!(
        pass_frames_at(
            &module_with_play_as(&bytes, PlayAs::Tracker)?,
            COMPARE_RATE_F64
        )?,
        expected
    );
    assert_eq!(
        rendered_frames_at(&bytes, COMPARE_RATE)?
            .checked_sub(FADE_FRAMES)
            .ok_or_else(|| String::from("short render"))?,
        10 * 4 * 1500
    );
    assert_eq!(
        pass_frames_at(
            &module_with_play_as(&bytes, PlayAs::Openmpt)?,
            COMPARE_RATE_F64
        )?,
        10 * 4 * 1500
    );
    Ok(())
}

#[test]
fn far_decision_note_offset_plays_note_and_again_on_tick_x() -> Result<(), String> {
    let bytes = decision_song_of(
        vec![
            note_cell(0, 0, C4, 1, 16, effect('C', 3)),
            effect_cell(2, 0, 0, effect('C', 3)),
            note_cell(4, 0, C4, 1, 16, effect('C', 0)),
        ],
        8,
        DecisionSample::Pluck,
    );
    let ours = engine_render(
        &module_with_play_as(&bytes, PlayAs::Tracker)?,
        COMPARE_RATE_F64,
    )?;
    let openmpt = engine_render(
        &module_with_play_as(&bytes, PlayAs::Openmpt)?,
        COMPARE_RATE_F64,
    )?;
    let theirs = render_tracker(&bytes, COMPARE_RATE)?;

    let rise = |pcm: &StereoPcm, row: usize| -> f64 {
        let at = row * 4 * FAR_TICK_FRAMES + 3 * FAR_TICK_FRAMES;
        peak(pcm, at + 50, at + 600) / peak(pcm, at - 600, at - 50)
    };
    assert!(
        rise(&ours, 0) > 2.0,
        "the engine's row 0 at tick 3: {}",
        rise(&ours, 0)
    );
    assert!(
        rise(&ours, 2) < 1.0,
        "the engine's row 2 at tick 3: {}",
        rise(&ours, 2)
    );
    assert!(
        rise(&ours, 4) < 1.0,
        "the engine's row 4 at tick 3: {}",
        rise(&ours, 4)
    );
    assert!(
        rise(&theirs, 0) < 1.0,
        "libopenmpt's row 0 at tick 3: {}",
        rise(&theirs, 0)
    );
    assert!(
        rise(&openmpt, 0) < 1.0,
        "openmpt's row 0 at tick 3: {}",
        rise(&openmpt, 0)
    );
    Ok(())
}

#[test]
fn far_decision_retrigger_4x_repeats_note_x_times_within_row() -> Result<(), String> {
    let bytes = decision_song_of(
        vec![
            note_cell(0, 0, C4, 1, 16, effect('4', 2)),
            note_cell(2, 0, C4, 1, 16, effect('4', 3)),
            note_cell(4, 0, C4, 1, 16, effect('4', 4)),
            note_cell(6, 0, C4, 1, 16, effect('4', 1)),
            note_cell(8, 0, C4, 1, 16, effect('4', 0)),
            effect_cell(9, 0, 0, effect('4', 4)),
        ],
        11,
        DecisionSample::Pluck,
    );
    let ours = engine_render(
        &module_with_play_as(&bytes, PlayAs::Tracker)?,
        COMPARE_RATE_F64,
    )?;
    let fired_ticks = |row: usize| -> Vec<usize> {
        [1_usize, 2, 3]
            .into_iter()
            .filter(|&tick| {
                let at = (row * 4 + tick) * FAR_TICK_FRAMES;
                peak(&ours, at + 50, at + 500) / peak(&ours, at - 500, at - 50) > 1.25
            })
            .collect()
    };
    assert_eq!(fired_ticks(0), [2]);
    assert_eq!(fired_ticks(2), [1, 2]);
    assert_eq!(fired_ticks(4), [1, 2, 3]);
    assert!(fired_ticks(6).is_empty());
    assert!(fired_ticks(8).is_empty());
    assert!(fired_ticks(9).is_empty());
    Ok(())
}

#[test]
fn far_decision_coarse_tempo_2_retrigger_44_fires_at_tick_1() -> Result<(), String> {
    let bytes = lay_out_far(&FarFile {
        title: String::new(),
        speed: 2,
        pans: vec![8; FAR_CHANNELS],
        channels_on: vec![true; FAR_CHANNELS],
        patterns: vec![FarPattern {
            rows: 4,
            cells: vec![note_cell(0, 0, C4, 1, 16, effect('4', 4))],
            break_row: 0,
        }],
        orders: vec![0],
        restart: 0,
        samples: vec![Some(FarSample {
            name: String::new(),
            frames: FarFrames::I8(pluck_6000_i8()),
            volume: 16,
            loop_: None,
        })],
    });
    let ours = engine_render(
        &module_with_play_as(&bytes, PlayAs::Tracker)?,
        COMPARE_RATE_F64,
    )?;
    let openmpt = engine_render(
        &module_with_play_as(&bytes, PlayAs::Openmpt)?,
        COMPARE_RATE_F64,
    )?;
    let theirs = render_tracker(&bytes, COMPARE_RATE)?;

    let rise = |pcm: &StereoPcm| -> f64 {
        peak(pcm, FAR_TICK_FRAMES + 50, FAR_TICK_FRAMES + 500)
            / peak(pcm, FAR_TICK_FRAMES - 500, FAR_TICK_FRAMES - 50)
    };
    assert!(rise(&ours) > 1.25, "the engine at tick 1: {}", rise(&ours));
    assert!(
        rise(&theirs) < 1.0,
        "libopenmpt at tick 1: {}",
        rise(&theirs)
    );
    assert!(
        rise(&openmpt) < 1.0,
        "openmpt at tick 1: {}",
        rise(&openmpt)
    );
    Ok(())
}

#[test]
fn far_decision_openmpt_mode_retrigger_and_global_functions_03_04() -> Result<(), String> {
    let family = find_family("retrigger")?;
    let bytes = lay_out_far(&family.file);
    let module = module_with_play_as(&bytes, PlayAs::Tracker)?;
    assert_eq!(module.rules().retrigger, RetriggerRule::Farandole);
    let as_far = compare_with_libopenmpt(&bytes, &module)?;
    assert!(
        as_far.left.correlation.min(as_far.right.correlation) < 0.99,
        "default farandole matched libopenmpt: {}",
        as_far.left.correlation
    );

    let openmpt_mod = module_with_play_as(&bytes, PlayAs::Openmpt)?;
    assert_eq!(openmpt_mod.rules().retrigger, RetriggerRule::LaterTicks);
    let as_libopenmpt = compare_with_libopenmpt(&bytes, &openmpt_mod)?;
    assert!(
        as_libopenmpt
            .left
            .correlation
            .min(as_libopenmpt.right.correlation)
            >= 0.99,
        "openmpt correlation: {}",
        as_libopenmpt.left.correlation
    );
    assert!(
        as_libopenmpt
            .left
            .level_db
            .abs()
            .max(as_libopenmpt.right.level_db.abs())
            <= 1.0
    );

    let global_bytes = decision_song_of(
        vec![note_cell(0, 0, C4, 1, 16, 0x03), effect_cell(1, 0, 0, 0x04)],
        4,
        DecisionSample::Tone,
    );
    let tracker_read =
        parse_module_with(&global_bytes, PlayAs::Tracker).map_err(|e| format!("{e:?}"))?;
    let openmpt_read =
        parse_module_with(&global_bytes, PlayAs::Openmpt).map_err(|e| format!("{e:?}"))?;
    assert!(
        tracker_read
            .warnings()
            .iter()
            .any(|w| matches!(w, ParseWarning::EffectNotPlayed { .. }))
    );
    assert!(
        openmpt_read.warnings().is_empty(),
        "unexpected warnings: {:?}",
        openmpt_read.warnings()
    );
    Ok(())
}

#[test]
fn far_decision_crafted_families_diverge_in_tracker_mode_and_match_in_openmpt_mode()
-> Result<(), String> {
    let decision_families: Vec<FarFamily> = far_families()
        .into_iter()
        .filter(FarFamily::is_decision)
        .collect();
    assert_eq!(decision_families.len(), 4);

    for family in decision_families {
        let bytes = lay_out_far(&family.file);
        let measured =
            compare_with_libopenmpt(&bytes, &module_with_play_as(&bytes, PlayAs::Tracker)?)?;
        let pitch_agrees = measured.pitch.sounding > 0
            && usize_to_f64(measured.pitch.agreeing) / usize_to_f64(measured.pitch.sounding) >= 0.9;
        let envelope_agrees =
            measured.left.correlation >= 0.99 && measured.right.correlation >= 0.99;
        let length_agrees =
            measured.frames.libopenmpt.checked_sub(measured.frames.ours) == Some(FADE_FRAMES);
        assert!(
            !(pitch_agrees && envelope_agrees && length_agrees),
            "{}: {} of {} ticks agree, corr {:.4}/{:.4}, {} frames against {}",
            family.name,
            measured.pitch.agreeing,
            measured.pitch.sounding,
            measured.left.correlation,
            measured.right.correlation,
            measured.frames.ours,
            measured.frames.libopenmpt
        );

        let as_openmpt =
            compare_with_libopenmpt(&bytes, &module_with_play_as(&bytes, PlayAs::Openmpt)?)?;
        assert_eq!(
            as_openmpt
                .frames
                .libopenmpt
                .checked_sub(as_openmpt.frames.ours),
            Some(FADE_FRAMES),
            "openmpt length for {}",
            family.name
        );
        assert!(
            as_openmpt.left.correlation >= 0.99 && as_openmpt.right.correlation >= 0.99,
            "openmpt corr for {}: {}/{}",
            family.name,
            as_openmpt.left.correlation,
            as_openmpt.right.correlation
        );
        assert!(
            as_openmpt.left.level_db.abs() <= 1.0 && as_openmpt.right.level_db.abs() <= 1.0,
            "openmpt level for {}: {}/{}",
            family.name,
            as_openmpt.left.level_db,
            as_openmpt.right.level_db
        );
    }
    Ok(())
}

const PARSE_EIGHT_BIT: [i8; 6] = [0, 64, 127, -64, -128, 0];

fn parse_file_of(cells: Vec<FarCell>, rows: u16, break_row: u8) -> FarFile {
    FarFile {
        title: String::from("song"),
        speed: 5,
        pans: vec![0, 15, 7, 8],
        channels_on: vec![true; FAR_CHANNELS],
        patterns: vec![FarPattern {
            rows,
            cells,
            break_row,
        }],
        orders: vec![0],
        restart: 0,
        samples: vec![Some(FarSample {
            name: String::from("one"),
            frames: FarFrames::I8(PARSE_EIGHT_BIT.to_vec()),
            volume: 12,
            loop_: Some(FarLoop { start: 1, end: 5 }),
        })],
    }
}

fn must_parse_far(bytes: &[u8]) -> Result<Parsed, String> {
    parse_far(bytes).map_err(|e| format!("refused: {e:?}"))
}

fn cell_of(module: &Module, row: usize, channel: usize) -> Vec<u8> {
    let channels = usize::from(module.channels().get());
    let at = (row * channels + channel) * CELL_BYTES;
    module
        .patterns()
        .first()
        .and_then(|pat| pat.cells().get(at..at + CELL_BYTES))
        .unwrap_or(&[])
        .to_vec()
}

#[test]
fn far_parse_reads_into_model() -> Result<(), String> {
    let read = must_parse_far(&lay_out_far(&parse_file_of(Vec::new(), 4, 0)))?;
    let module = read.module();
    assert!(
        read.warnings().is_empty(),
        "unexpected warnings: {:?}",
        read.warnings()
    );
    assert_eq!(module.format(), ModuleFormat::Far);
    assert_eq!(module.title(), "song");
    assert_eq!(module.tracker(), "Farandole Composer");
    assert_eq!(module.channels().get(), 16);
    let actual_pans: Vec<u64> = module
        .channel_pans()
        .and_then(|pans| pans.get(..5))
        .ok_or_else(|| String::from("expected 5 channel pans"))?
        .iter()
        .map(|p| p.to_bits())
        .collect();
    let expected_pans: Vec<u64> = [
        (8.0 * 255.0) / 256.0,
        (248.0 * 255.0) / 256.0,
        (120.0 * 255.0) / 256.0,
        (136.0 * 255.0) / 256.0,
        (8.0 * 255.0) / 256.0,
    ]
    .into_iter()
    .map(f64::to_bits)
    .collect();
    assert_eq!(actual_pans, expected_pans);
    assert_eq!(module.default_speed().get(), 5);
    assert_eq!(module.default_tempo().get().to_bits(), 80.0_f64.to_bits());
    assert_eq!(module.global_volume().get(), 64);
    assert_eq!(
        module.amplification().get().to_bits(),
        (32.0_f64 / 48.0_f64).to_bits()
    );
    assert_eq!(module.rules(), PlaybackRules::FARANDOLE);
    assert_eq!(module.rules().periods, FrequencyModel::Hertz);
    assert_eq!(module.rules().period_limits, PeriodLimits::Farandole);
    assert_eq!(module.rules().first_tick_waves, FirstTickWaves::Hold);

    let mut zero_speed = parse_file_of(Vec::new(), 4, 0);
    zero_speed.speed = 0;
    let zero = must_parse_far(&lay_out_far(&zero_speed))?;
    assert_eq!(
        zero.module().default_speed().get(),
        6,
        "a speed of 0 plays as 6"
    );
    assert_eq!(
        zero.warnings(),
        &[ParseWarning::SpeedOutOfRange {
            speed: OutOfRangeSpeed::new(0).map_err(|e| e.to_string())?,
        }]
    );
    Ok(())
}

#[test]
fn far_parse_sample_8_and_16_bit_volume_and_loop() -> Result<(), String> {
    let mut file = parse_file_of(Vec::new(), 4, 0);
    file.samples = vec![
        Some(FarSample {
            name: String::from("one"),
            frames: FarFrames::I8(PARSE_EIGHT_BIT.to_vec()),
            volume: 12,
            loop_: Some(FarLoop { start: 1, end: 5 }),
        }),
        None,
        Some(FarSample {
            name: String::from("three"),
            frames: FarFrames::I16(vec![0, 16_384, -32_768, 32_767]),
            volume: 16,
            loop_: None,
        }),
    ];
    let read = must_parse_far(&lay_out_far(&file))?;
    assert!(
        read.warnings().is_empty(),
        "unexpected warnings: {:?}",
        read.warnings()
    );
    let instruments = read.module().instruments();
    let one = instruments
        .first()
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing sample 0"))?;
    let two = instruments
        .get(1)
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing sample 1"))?;
    let three = instruments
        .get(2)
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing sample 2"))?;

    let one_bits: Vec<u32> = one.data().iter().copied().map(f32::to_bits).collect();
    let expected_one: Vec<u32> = [0.0_f32, 0.5, 127.0 / 128.0, -0.5, -1.0, 0.0]
        .into_iter()
        .map(f32::to_bits)
        .collect();
    assert_eq!(one_bits, expected_one);
    let fwd_1_4 =
        SampleLoop::forward(1, NonZeroU32::new(4).ok_or("nz")?).map_err(|e| e.to_string())?;
    assert_eq!(one.loop_(), fwd_1_4);
    assert_eq!(one.volume().get().to_bits(), 48.0_f64.to_bits());
    assert!(matches!(
        one.tuning(),
        Tuning::MiddleC { rate } if rate.get().to_bits() == 16_726.0_f64.to_bits()
    ));

    assert!(two.data().is_empty());
    assert_eq!(two.volume().get().to_bits(), 0.0_f64.to_bits());
    assert_eq!(
        instruments
            .get(1)
            .map(lighttracker_engine::Instrument::name),
        Some(""),
        "a place the map skips is a silent instrument"
    );

    let three_bits: Vec<u32> = three.data().iter().copied().map(f32::to_bits).collect();
    let expected_three: Vec<u32> = [0.0_f32, 0.5, -1.0, 32_767.0 / 32_768.0]
        .into_iter()
        .map(f32::to_bits)
        .collect();
    assert_eq!(three_bits, expected_three);
    assert_eq!(three.loop_(), SampleLoop::None);
    assert_eq!(three.volume().get().to_bits(), 64.0_f64.to_bits());
    assert_eq!(
        instruments
            .get(2)
            .map(lighttracker_engine::Instrument::name),
        Some("three")
    );

    let mut loud_file = file;
    loud_file.samples = vec![Some(FarSample {
        name: String::new(),
        frames: FarFrames::I8(PARSE_EIGHT_BIT.to_vec()),
        volume: 20,
        loop_: None,
    })];
    let loud = must_parse_far(&lay_out_far(&loud_file))?;
    let loud_vol = loud
        .module()
        .instruments()
        .first()
        .and_then(|i| i.samples().first())
        .map(|s| s.volume().get().to_bits());
    assert_eq!(loud_vol, Some(64.0_f64.to_bits()));
    assert_eq!(
        loud.warnings(),
        &[ParseWarning::SampleVolumeOutOfRange {
            what: SamplePart {
                instrument: InstrumentPart(NonZeroU8::MIN),
                sample: SampleIndex::ONE,
            },
            volume: OutOfRangeSampleVolume::new(20).map_err(|e| e.to_string())?,
        }]
    );
    Ok(())
}

#[test]
fn far_parse_cells_and_volumes() -> Result<(), String> {
    let read = must_parse_far(&lay_out_far(&parse_file_of(
        vec![
            note_cell(0, 0, 25, 1, 16, effect('1', 3)),
            note_cell(1, 1, 1, 64, 1, effect('2', 0)),
            note_cell(2, 2, 72, 2, 9, effect('3', 5)),
            effect_cell(3, 0, 0, effect('4', 2)),
            effect_cell(4, 1, 0, effect('5', 7)),
            effect_cell(5, 2, 0, effect('6', 3)),
            effect_cell(6, 3, 0, effect('7', 9)),
            effect_cell(7, 0, 0, effect('8', 15)),
            effect_cell(8, 1, 0, effect('9', 1)),
            effect_cell(9, 2, 4, effect('A', 6)),
            effect_cell(10, 3, 0, effect('B', 11)),
            effect_cell(11, 0, 0, effect('F', 0)),
            note_cell(12, 1, 25, 1, 16, effect('C', 3)),
            effect_cell(13, 2, 0, effect('D', 4)),
            effect_cell(14, 3, 0, effect('E', 0)),
            effect_cell(15, 0, 0, effect('C', 2)),
        ],
        16,
        0,
    )))?;
    assert!(
        read.warnings().is_empty(),
        "unexpected warnings: {:?}",
        read.warnings()
    );
    let m = read.module();
    assert_eq!(
        cell_of(m, 0, 0),
        [49, 1, 0x10 + 64, Effect::PortaUpWithFine.as_u8(), 0xf3]
    );
    assert_eq!(
        cell_of(m, 1, 1),
        [25, 64, 0x10, Effect::PortaDownWithFine.as_u8(), 0xf0]
    );
    assert_eq!(
        cell_of(m, 2, 2),
        [96, 2, 0x10 + 34, Effect::FarNotePort.as_u8(), 5]
    );
    assert_eq!(cell_of(m, 3, 0), [0, 0, 0, Effect::FarRetrig.as_u8(), 2]);
    assert_eq!(cell_of(m, 4, 1), [0, 0, 0, Effect::Vibrato.as_u8(), 7]);
    assert_eq!(
        cell_of(m, 5, 2),
        [0, 0, 0, Effect::FarVibratoSpeed.as_u8(), 3]
    );
    assert_eq!(
        cell_of(m, 6, 3),
        [0, 0, 0, Effect::FarVolumeSlideUp.as_u8(), 9]
    );
    assert_eq!(
        cell_of(m, 7, 0),
        [0, 0, 0, Effect::VolumeSlideWithFine.as_u8(), 15]
    );
    assert_eq!(
        cell_of(m, 8, 1),
        [0, 0, 0, Effect::FarSustainedVibrato.as_u8(), 1]
    );
    assert_eq!(
        cell_of(m, 9, 2),
        [0, 0, 0x10 + 28, 0, 0],
        "slide to volume: 4 * 6 + 4 in place of the cell's own"
    );
    assert_eq!(
        cell_of(m, 10, 3),
        [0, 0, 0, Effect::ExtendedSt3.as_u8(), 0x8b]
    );
    assert_eq!(cell_of(m, 11, 0), [0, 0, 0, Effect::SetSpeed.as_u8(), 0]);
    assert_eq!(
        cell_of(m, 12, 1),
        [49, 1, 0x10 + 64, Effect::DelayAsRetrig.as_u8(), 0xd3],
        "the note offset: the note, and again on tick 3"
    );
    assert_eq!(
        cell_of(m, 13, 2),
        [0, 0, 0, Effect::FarFineTempo.as_u8(), 0xd4]
    );
    assert_eq!(
        cell_of(m, 14, 3),
        [0, 0, 0, Effect::FarFineTempo.as_u8(), 0xe0]
    );
    assert_eq!(
        cell_of(m, 15, 0),
        [0, 0, 0, 0, 0],
        "a note offset without a note plays nothing"
    );

    let mut volumes = Vec::with_capacity(16);
    for volume in 1_u8..=16 {
        let parsed = must_parse_far(&lay_out_far(&parse_file_of(
            vec![effect_cell(0, 0, volume, 0)],
            1,
            0,
        )))?;
        let byte = cell_of(parsed.module(), 0, 0).get(2).copied().unwrap_or(0);
        volumes.push(byte.wrapping_sub(0x10));
    }
    assert_eq!(
        volumes,
        [0, 4, 8, 12, 17, 21, 25, 29, 34, 38, 42, 46, 51, 55, 59, 64]
    );
    Ok(())
}

#[test]
fn far_parse_unplayed_items_left_out_and_warned() -> Result<(), String> {
    let read = must_parse_far(&lay_out_far(&parse_file_of(
        vec![
            note_cell(0, 0, 73, 1, 17, effect('C', 1)),
            effect_cell(1, 0, 0, 0x03),
            effect_cell(2, 0, 0, 0x04),
        ],
        3,
        0,
    )))?;
    let all_zero = read
        .module()
        .patterns()
        .first()
        .is_some_and(|p| p.cells().iter().all(|&b| b == 0));
    assert!(all_zero);
    assert_eq!(
        read.warnings(),
        &[
            ParseWarning::NoteOutOfRange {
                what: PatternPart(0),
                cells: PatternCellCount::new(1).map_err(|e| e.to_string())?,
            },
            ParseWarning::VolumeNotPlayed {
                what: PatternPart(0),
                cells: PatternCellCount::new(1).map_err(|e| e.to_string())?,
            },
            ParseWarning::EffectNotPlayed {
                what: PatternPart(0),
                cells: PatternCellCount::new(2).map_err(|e| e.to_string())?,
            },
        ]
    );

    let unheard_cells: Vec<FarCell> = [0x01_u8, 0x02, 0x05, 0x06, 0x0f]
        .into_iter()
        .enumerate()
        .map(|(row, byte)| effect_cell(u16::try_from(row).unwrap_or(0), 0, 0, byte))
        .collect();
    let unheard = must_parse_far(&lay_out_far(&parse_file_of(unheard_cells, 5, 0)))?;
    assert!(
        unheard.warnings().is_empty(),
        "unexpected warnings: {:?}",
        unheard.warnings()
    );
    assert!(
        unheard
            .module()
            .patterns()
            .first()
            .is_some_and(|p| p.cells().iter().all(|&b| b == 0))
    );
    Ok(())
}

#[test]
fn far_parse_break_row_placement() -> Result<(), String> {
    let all_on = vec![true; FAR_CHANNELS];
    let rows_of = |cells: Vec<FarCell>,
                   rows: u16,
                   break_row: u8,
                   channels_on: &[bool]|
     -> Result<u16, String> {
        let mut file = parse_file_of(cells, rows, break_row);
        file.channels_on = channels_on.to_vec();
        let parsed = must_parse_far(&lay_out_far(&file))?;
        Ok(parsed
            .module()
            .patterns()
            .first()
            .map_or(0, |p| p.rows().get()))
    };
    assert_eq!(rows_of(Vec::new(), 64, 0, &all_on)?, 64, "no break");
    assert_eq!(rows_of(Vec::new(), 64, 1, &all_on)?, 3);
    assert_eq!(rows_of(Vec::new(), 64, 61, &all_on)?, 63);
    assert_eq!(
        rows_of(Vec::new(), 64, 62, &all_on)?,
        64,
        "b = rows - 2: no break"
    );
    let full: Vec<FarCell> = (0..FAR_CHANNELS)
        .map(|ch| effect_cell(6, low_u8_usize(ch), 0, effect('F', 0)))
        .collect();
    assert_eq!(
        rows_of(full, 64, 5, &all_on)?,
        8,
        "a row of commands throughout pushes the break to the next"
    );
    let mut off = all_on;
    if let Some(first) = off.first_mut() {
        *first = false;
    }
    assert_eq!(
        rows_of(Vec::new(), 64, 5, &off)?,
        64,
        "the break falls to channel 0, which is off, and is lost"
    );
    assert_eq!(
        rows_of(vec![effect_cell(6, 0, 0, effect('F', 0))], 64, 5, &off)?,
        7,
        "channel 0's command, off as it is, pushes it on to channel 1"
    );
    Ok(())
}

#[test]
fn far_parse_channel_turned_off_plays_nothing() -> Result<(), String> {
    let mut file = parse_file_of(
        vec![
            note_cell(0, 0, 25, 1, 16, effect('F', 2)),
            note_cell(0, 1, 25, 1, 16, 0),
        ],
        4,
        0,
    );
    if let Some(first) = file.channels_on.first_mut() {
        *first = false;
    }
    let read = must_parse_far(&lay_out_far(&file))?;
    assert_eq!(cell_of(read.module(), 0, 0), [0, 0, 0, 0, 0]);
    assert_eq!(cell_of(read.module(), 0, 1), [49, 1, 0x10 + 64, 0, 0]);
    Ok(())
}

#[test]
fn far_parse_order_list_markers_missing_and_restart_past_end() -> Result<(), String> {
    let mut file = parse_file_of(Vec::new(), 4, 0);
    file.patterns = vec![
        FarPattern {
            rows: 4,
            cells: Vec::new(),
            break_row: 0,
        },
        FarPattern {
            rows: 2,
            cells: Vec::new(),
            break_row: 0,
        },
    ];
    file.orders = vec![1, FAR_ORDER_MARKER, 0, 5, 1, FAR_ORDER_END, 0];
    file.restart = 4;

    let read = must_parse_far(&lay_out_far(&file))?;
    assert_eq!(read.module().orders(), &[1, 0, 5, 1]);
    assert_eq!(
        read.module().restart_order(),
        3,
        "the header's restart order 4, numbered as the song is"
    );
    assert_eq!(read.warnings(), &[order_out_of_range(2, 5)?]);

    let mut after_end_file = file.clone();
    after_end_file.restart = 6;
    let after_end = must_parse_far(&lay_out_far(&after_end_file))?;
    assert_eq!(
        after_end.module().orders(),
        &[1, 0, 5, 1, 0],
        "a restart past the end code joins its orders to the song"
    );
    assert_eq!(after_end.module().sequence_ends(), &[3]);
    assert_eq!(after_end.module().restart_order(), 4);
    assert_eq!(after_end.warnings(), &[order_out_of_range(2, 5)?]);

    let mut past_file = file.clone();
    past_file.restart = 7;
    let past = must_parse_far(&lay_out_far(&past_file))?;
    assert_eq!(
        past.module().restart_order(),
        0,
        "a restart past the stated count plays from the start"
    );
    assert_eq!(
        past.warnings().last().copied(),
        Some(ParseWarning::RestartOutOfRange { restart_order: 7 })
    );

    let mut marker_only = file.clone();
    marker_only.orders = vec![FAR_ORDER_MARKER];
    assert_eq!(
        parse_far(&lay_out_far(&marker_only)).err(),
        Some(FarError::Refused(FarRefusal::InvalidHeader {
            field: FarField::Orders,
        }))
    );

    let mut missing_only = file;
    missing_only.orders = vec![FAR_ORDER_MARKER, 7];
    assert_eq!(
        must_parse_far(&lay_out_far(&missing_only))?
            .module()
            .orders(),
        &[7],
        "an order of a missing pattern alone is a song of blank rows"
    );
    Ok(())
}

#[test]
fn far_parse_recognition_and_bad_header_refusals() -> Result<(), String> {
    let bytes = lay_out_far(&parse_file_of(Vec::new(), 4, 0));
    assert_eq!(format_of(&bytes), Some(ModuleFormat::Far));

    let with_byte = |offset: usize, value: u8| -> Result<Vec<u8>, String> {
        let mut changed = bytes.clone();
        let slot = changed
            .get_mut(offset)
            .ok_or_else(|| format!("offset {offset} out of bounds"))?;
        *slot = value;
        Ok(changed)
    };
    assert_eq!(format_of(&with_byte(3, 0xfd)?), None);
    assert_eq!(
        parse_module(&with_byte(FAR_AT_TITLE_END + 2, 0)?).err(),
        Some(ModuleError::Refused(FormatRefusal::Far(
            FarRefusal::InvalidHeader {
                field: FarField::FileType,
            }
        )))
    );

    let mut short = bytes.clone();
    let len_slot = short
        .get_mut(FAR_AT_HEADER_LENGTH..FAR_AT_HEADER_LENGTH + 2)
        .ok_or_else(|| String::from("header length slot"))?;
    let bad_len = u16::try_from(FAR_HEADER_BYTES - 1).map_err(|e| e.to_string())?;
    len_slot.copy_from_slice(&bad_len.to_le_bytes());
    assert_eq!(
        parse_module(&short).err(),
        Some(ModuleError::Refused(FormatRefusal::Far(
            FarRefusal::InvalidHeader {
                field: FarField::HeaderLength,
            }
        )))
    );

    let cut_hdr = bytes
        .get(..FAR_HEADER_BYTES - 1)
        .ok_or_else(|| String::from("cut header"))?;
    assert_eq!(
        parse_module(cut_hdr).err(),
        Some(ModuleError::Refused(FormatRefusal::Far(
            FarRefusal::Truncated {
                what: FilePart::Header,
            }
        )))
    );
    let cut_order_hdr = bytes
        .get(..FAR_HEADER_BYTES + FAR_ORDER_HEADER_BYTES - 1)
        .ok_or_else(|| String::from("cut order header"))?;
    assert_eq!(
        parse_module(cut_order_hdr).err(),
        Some(ModuleError::Refused(FormatRefusal::Far(
            FarRefusal::Truncated {
                what: FilePart::Header,
            }
        )))
    );
    Ok(())
}

#[test]
fn far_parse_truncated_pattern_and_sample_keep_held_data_warned() -> Result<(), String> {
    let bytes = lay_out_far(&parse_file_of(vec![note_cell(0, 0, 25, 1, 16, 0)], 4, 0));
    let in_sample = must_parse_far(
        bytes
            .get(..bytes.len() - 2)
            .ok_or_else(|| String::from("truncated sample slice"))?,
    )?;
    let sample_len = in_sample
        .module()
        .instruments()
        .first()
        .and_then(|i| i.samples().first())
        .map(|s| s.data().len());
    assert_eq!(sample_len, Some(4));
    let sample_part = SamplePart {
        instrument: InstrumentPart(NonZeroU8::MIN),
        sample: SampleIndex::ONE,
    };
    assert_eq!(
        in_sample.warnings(),
        &[
            ParseWarning::Truncated {
                what: FilePart::Sample(sample_part),
            },
            ParseWarning::SampleLoopOutOfRange {
                what: sample_part,
                loop_name: LoopName::Loop,
                loop_start: 1,
                loop_length: InvalidSampleLoopLength::new(4).map_err(|e| e.to_string())?,
            },
        ]
    );

    let in_pattern = must_parse_far(
        bytes
            .get(..FAR_HEADER_BYTES + FAR_ORDER_HEADER_BYTES + 2 + 64 + 3)
            .ok_or_else(|| String::from("truncated pattern slice"))?,
    )?;
    assert_eq!(cell_of(in_pattern.module(), 0, 0), [49, 1, 0x10 + 64, 0, 0]);
    assert!(in_pattern.module().instruments().is_empty());
    assert_eq!(
        in_pattern.warnings(),
        &[ParseWarning::Truncated {
            what: FilePart::Pattern(PatternPart(0)),
        }]
    );
    Ok(())
}

const RESTART_ROW_FRAMES: usize = 6_000;
const RESTART_MOST_DB: f64 = 1.0;

fn loud_then_quiet_i8() -> Vec<i8> {
    (0..48_000_usize)
        .map(|frame| {
            let amp = if frame < 12_000 { 100.0 } else { 25.0 };
            let v = round_i32(amp * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            i8::try_from(v.clamp(i32::from(i8::MIN), i32::from(i8::MAX))).unwrap_or(0)
        })
        .collect()
}

fn one_shot_9600_i8() -> Vec<i8> {
    (0..9_600_usize)
        .map(|frame| {
            let v = round_i32(100.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            i8::try_from(v.clamp(i32::from(i8::MIN), i32::from(i8::MAX))).unwrap_or(0)
        })
        .collect()
}

fn restart_levels(
    cells: Vec<FarCell>,
    frames: Vec<i8>,
    rows: &[(usize, usize)],
) -> Result<(Vec<f64>, Vec<f64>), String> {
    let bytes = lay_out_far(&FarFile {
        title: String::new(),
        speed: 4,
        pans: vec![8; FAR_CHANNELS],
        channels_on: vec![true; FAR_CHANNELS],
        patterns: vec![FarPattern {
            rows: 16,
            cells,
            break_row: 0,
        }],
        orders: vec![0],
        restart: 0,
        samples: vec![Some(FarSample {
            name: String::new(),
            frames: FarFrames::I8(frames),
            volume: 16,
            loop_: None,
        })],
    });
    let parsed = parse_module(&bytes).map_err(|e| format!("refused: {e:?}"))?;
    assert!(
        parsed.warnings().is_empty(),
        "unexpected warnings: {:?}",
        parsed.warnings()
    );
    let ours_pcm = engine_render(parsed.module(), COMPARE_RATE_F64)?;
    let theirs_pcm = render_tracker(&bytes, COMPARE_RATE)?;
    let measure = |pcm: &StereoPcm| -> Result<Vec<f64>, String> {
        rows.iter()
            .map(|&(first, last)| {
                let slice = pcm
                    .left
                    .get(first * RESTART_ROW_FRAMES + 200..last * RESTART_ROW_FRAMES - 200)
                    .ok_or_else(|| format!("row range {first}..{last} out of bounds"))?;
                Ok(level_db(slice))
            })
            .collect()
    };
    Ok((measure(&ours_pcm)?, measure(&theirs_pcm)?))
}

fn told_levels(ours: &[f64], theirs: &[f64]) -> String {
    ours.iter()
        .zip(theirs.iter())
        .map(|(&o, &t)| format!("{o:.2}/{t:.2} dB"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn assert_one_shot_does_not_restart(extra_cells: &[FarCell]) -> Result<(), String> {
    let mut cells = vec![note_cell(0, 0, C4, 1, 16, 0)];
    cells.extend_from_slice(extra_cells);
    cells.push(note_cell(8, 0, C4, 1, 16, effect('3', 1)));
    let (ours, theirs) = restart_levels(cells, loud_then_quiet_i8(), &[(0, 2), (8, 9)])?;
    let start = theirs.first().copied().ok_or("missing start level")?;
    let row = theirs.get(1).copied().ok_or("missing row level")?;
    assert!(
        start - row > 9.0,
        "libopenmpt by rows: {}",
        told_levels(&ours, &theirs)
    );
    for (&o, &t) in ours.iter().zip(theirs.iter()) {
        assert!(
            (o - t).abs() < RESTART_MOST_DB,
            "engine/libopenmpt by rows: {}",
            told_levels(&ours, &theirs)
        );
    }
    Ok(())
}

#[test]
fn far_porta_on_one_shot_silenced_by_volume_alone_does_not_restart() -> Result<(), String> {
    assert_one_shot_does_not_restart(&[effect_cell(4, 0, 1, 0)])
}

#[test]
fn far_porta_on_one_shot_sounding_at_full_volume_does_not_restart() -> Result<(), String> {
    assert_one_shot_does_not_restart(&[])
}

#[test]
fn far_porta_on_stopped_voice_restarts_at_sample_volume_above_quiet_note() -> Result<(), String> {
    let (ours, theirs) = restart_levels(
        vec![
            note_cell(0, 0, C4, 1, 4, 0),
            note_cell(8, 0, C4 + 12, 1, 0, effect('3', 1)),
        ],
        one_shot_9600_i8(),
        &[(0, 1), (8, 9)],
    )?;
    let before = theirs.first().copied().ok_or("missing before level")?;
    let after = theirs.get(1).copied().ok_or("missing after level")?;
    assert!(
        after - before > 6.0,
        "libopenmpt by rows: {}",
        told_levels(&ours, &theirs)
    );
    for (&o, &t) in ours.iter().zip(theirs.iter()) {
        assert!(
            (o - t).abs() < RESTART_MOST_DB,
            "engine/libopenmpt by rows: {}",
            told_levels(&ours, &theirs)
        );
    }
    Ok(())
}

const STOPPED_WINDOWS: [(usize, usize); 4] = [
    (200, 1_400),
    (1_700, 2_900),
    (4_700, 5_900),
    (10_700, 11_900),
];
const STOPPED_WINDOW_TICKS: [usize; 4] = [0, 1, 3, 7];
const TICKS_AN_EIGHTH: usize = 4;

#[derive(Debug, Clone, Copy)]
struct WindowSample {
    cents: f64,
    peak: f64,
}

#[derive(Debug)]
struct StoppedWindows {
    ours: Vec<WindowSample>,
    theirs: Vec<WindowSample>,
}

fn other_sample_9600_i8() -> Vec<i8> {
    (0..9_600_usize)
        .map(|frame| {
            let v = round_i32(50.0 * ((2.0 * PI * usize_to_f64(frame)) / 16.0).sin());
            i8::try_from(v.clamp(i32::from(i8::MIN), i32::from(i8::MAX))).unwrap_or(0)
        })
        .collect()
}

fn stopped_windows_of(porta: FarCell) -> Result<StoppedWindows, String> {
    let bytes = lay_out_far(&FarFile {
        title: String::new(),
        speed: 4,
        pans: vec![8; FAR_CHANNELS],
        channels_on: vec![true; FAR_CHANNELS],
        patterns: vec![FarPattern {
            rows: 24,
            cells: vec![note_cell(0, 0, C4, 1, 16, 0), porta],
            break_row: 0,
        }],
        orders: vec![0],
        restart: 0,
        samples: vec![
            Some(FarSample {
                name: String::new(),
                frames: FarFrames::I8(one_shot_9600_i8()),
                volume: 16,
                loop_: None,
            }),
            Some(FarSample {
                name: String::new(),
                frames: FarFrames::I8(other_sample_9600_i8()),
                volume: 16,
                loop_: None,
            }),
        ],
    });
    let parsed = parse_module(&bytes).map_err(|e| format!("refused: {e:?}"))?;
    assert!(
        parsed.warnings().is_empty(),
        "unexpected warnings: {:?}",
        parsed.warnings()
    );
    let at = 8 * RESTART_ROW_FRAMES;
    let measure = |pcm: &StereoPcm| -> Result<Vec<WindowSample>, String> {
        assert!(
            peak(pcm, at - 2_000, at) < 0.001,
            "the first note has ended"
        );
        STOPPED_WINDOWS
            .iter()
            .map(|&(start, end)| {
                let hz = brief_tone_frequency(&pcm.left, at + start, at + end, COMPARE_RATE_F64)?;
                Ok(WindowSample {
                    cents: cents_above(hz, C4_TONE),
                    peak: peak(pcm, at + start, at + end),
                })
            })
            .collect()
    };
    Ok(StoppedWindows {
        ours: measure(&engine_render(parsed.module(), COMPARE_RATE_F64)?)?,
        theirs: measure(&render_tracker(&bytes, COMPARE_RATE)?)?,
    })
}

fn told_windows(windows: &StoppedWindows) -> String {
    windows
        .ours
        .iter()
        .zip(windows.theirs.iter())
        .map(|(o, t)| format!("{:.1}/{:.1}", o.cents, t.cents))
        .collect::<Vec<_>>()
        .join(", ")
}

fn note_port_cents(eighths: usize, above: f64) -> [f64; 4] {
    STOPPED_WINDOW_TICKS.map(|tick| {
        above
            + 1200.0
                * (1.0
                    + (usize_to_f64(tick + 1) / usize_to_f64(eighths * TICKS_AN_EIGHTH)).min(1.0))
                .log2()
    })
}

fn assert_stopped_windows(windows: &StoppedWindows, expected: &[f64; 4]) -> Result<(), String> {
    for (index, ((o, t), &exp)) in windows
        .ours
        .iter()
        .zip(windows.theirs.iter())
        .zip(expected.iter())
        .enumerate()
    {
        assert!(
            (o.cents - exp).abs() < DECISION_MOST_CENTS,
            "cents (engine/libopenmpt) by window: {}; expected {:?}",
            told_windows(windows),
            expected
        );
        assert!(
            (20.0 * (o.peak / t.peak).log10()).abs() < RESTART_MOST_DB,
            "window {index}: peak {} against {}",
            o.peak,
            t.peak
        );
    }
    Ok(())
}

#[test]
fn far_porta_beside_note_on_stopped_voice_starts_note() -> Result<(), String> {
    let short: Vec<i8> = short_square_wave()
        .into_iter()
        .map(|level| {
            let scaled =
                round_i32(f64::from(level) * 128.0).clamp(i32::from(i8::MIN), i32::from(i8::MAX));
            i8::try_from(scaled).unwrap_or(0)
        })
        .collect();
    let bytes = lay_out_far(&FarFile {
        title: String::new(),
        speed: 4,
        pans: vec![8; FAR_CHANNELS],
        channels_on: vec![true; FAR_CHANNELS],
        patterns: vec![FarPattern {
            rows: 16,
            cells: vec![
                note_cell(0, 0, C4, 1, 16, 0),
                note_cell(8, 0, D4, 1, 16, effect('3', 2)),
            ],
            break_row: 0,
        }],
        orders: vec![0],
        restart: 0,
        samples: vec![Some(FarSample {
            name: String::new(),
            frames: FarFrames::I8(short),
            volume: 15,
            loop_: None,
        })],
    });
    let parsed = parse_module(&bytes).map_err(|e| format!("refused: {e:?}"))?;
    let ours = engine_render(parsed.module(), COMPARE_RATE_F64)?;
    let theirs = render_tracker(&bytes, COMPARE_RATE)?;
    let half = ours.left.len() / 2;
    assert!(peak(&ours, 0, 2_000) > 0.05 && peak(&theirs, 0, 2_000) > 0.05);
    assert_eq!(peak(&ours, half - 2_000, half).to_bits(), 0.0_f64.to_bits());
    assert!(peak(&theirs, half - 2_000, half) < 0.001);
    assert!(peak(&theirs, half, half + 2_000) > 0.05);
    let our_after = peak(&ours, half, half + 2_000);
    assert!(
        our_after > 0.05,
        "the engine's peak after the note: {our_after}"
    );
    Ok(())
}

#[test]
fn far_porta_slow_31_on_stopped_voice_starts_at_held_pitch_and_reaches_note() -> Result<(), String>
{
    let windows = stopped_windows_of(note_cell(8, 0, C5, 1, 16, effect('3', 1)))?;
    let first = windows.theirs.first().copied().ok_or("missing window 0")?;
    let third = windows.theirs.get(2).copied().ok_or("missing window 2")?;
    assert!(
        first.cents.abs() < 1.0 && third.cents > 100.0 && third.cents < 1100.0,
        "{}",
        told_windows(&windows)
    );
    assert_stopped_windows(&windows, &note_port_cents(1, 0.0))
}

#[test]
fn far_porta_fast_3f_on_stopped_voice_starts_at_held_pitch_and_slides() -> Result<(), String> {
    let windows = stopped_windows_of(note_cell(8, 0, C5, 1, 16, effect('3', 15)))?;
    let first = windows.ours.first().copied().ok_or("missing window 0")?;
    assert!(
        first.cents > 0.0 && first.cents < 50.0,
        "the engine starts a step above C-4: {}",
        told_windows(&windows)
    );
    assert_stopped_windows(&windows, &note_port_cents(15, 0.0))
}

#[test]
fn far_porta_other_sample_on_stopped_voice_starts_at_held_period() -> Result<(), String> {
    let windows = stopped_windows_of(note_cell(8, 0, C5, 2, 16, effect('3', 1)))?;
    let first = windows.theirs.first().copied().ok_or("missing window 0")?;
    assert!(
        (first.cents - 1200.0).abs() < 1.0 && first.peak < 0.07,
        "libopenmpt: {}, peak {}",
        told_windows(&windows),
        first.peak
    );
    assert_stopped_windows(&windows, &note_port_cents(1, 1200.0))
}

#[test]
fn far_porta_with_volume_on_stopped_voice_starts_at_that_volume() -> Result<(), String> {
    let windows = stopped_windows_of(note_cell(8, 0, C5, 1, 8, effect('3', 1)))?;
    let first = windows.theirs.first().copied().ok_or("missing window 0")?;
    assert!(first.peak < 0.06, "libopenmpt's peak: {}", first.peak);
    assert_stopped_windows(&windows, &note_port_cents(1, 0.0))
}

const VOICES_ROW_FRAMES: usize = 12_000;
const MOST_STEP_CENTS: f64 = 0.5;

fn voices_first_tick_cents(cells: Vec<FarCell>) -> Result<(f64, f64), String> {
    let tone = sine_32_i8();
    let end = u32::try_from(tone.len()).unwrap_or(32);
    let bytes = lay_out_far(&FarFile {
        title: String::new(),
        speed: 8,
        pans: vec![8; FAR_CHANNELS],
        channels_on: vec![true; FAR_CHANNELS],
        patterns: vec![FarPattern {
            rows: 16,
            cells,
            break_row: 0,
        }],
        orders: vec![0],
        restart: 0,
        samples: vec![Some(FarSample {
            name: String::new(),
            frames: FarFrames::I8(tone),
            volume: 16,
            loop_: Some(FarLoop { start: 0, end }),
        })],
    });
    let parsed = parse_module(&bytes).map_err(|e| format!("refused: {e:?}"))?;
    assert!(
        parsed.warnings().is_empty(),
        "unexpected warnings: {:?}",
        parsed.warnings()
    );
    let tick = |samples: &[f32]| -> Result<f64, String> {
        let hz = brief_tone_frequency(
            samples,
            8 * VOICES_ROW_FRAMES + 200,
            8 * VOICES_ROW_FRAMES + 1_300,
            COMPARE_RATE_F64,
        )?;
        Ok(cents_above(hz, C4_TONE))
    };
    let ours = tick(&engine_render(parsed.module(), COMPARE_RATE_F64)?.left)?;
    let theirs = tick(&render_tracker(&bytes, COMPARE_RATE)?.left)?;
    Ok((ours, theirs))
}

#[test]
fn far_porta_slides_looping_voice_that_sounds() -> Result<(), String> {
    let first_step_cents = 1200.0 * 1.25_f64.log2();
    let (ours, theirs) = voices_first_tick_cents(vec![
        note_cell(0, 0, C4, 1, 16, 0),
        note_cell(8, 0, C5, 1, 16, effect('3', 1)),
    ])?;
    assert!(
        theirs.abs() < PITCH_CENTS,
        "libopenmpt's first tick is {theirs:.1} cents above C-4"
    );
    assert!(
        (ours - first_step_cents).abs() < MOST_STEP_CENTS,
        "the engine's first tick is {ours:.1} cents above C-4, the note-port's first step {first_step_cents:.1}"
    );
    Ok(())
}

#[test]
fn far_porta_slides_looping_voice_silenced_by_volume_zero() -> Result<(), String> {
    let first_step_cents = 1200.0 * 1.25_f64.log2();
    let (ours, theirs) = voices_first_tick_cents(vec![
        note_cell(0, 0, C4, 1, 16, 0),
        effect_cell(4, 0, 1, 0),
        note_cell(8, 0, C5, 1, 16, effect('3', 1)),
    ])?;
    assert!(
        theirs.abs() < PITCH_CENTS,
        "libopenmpt's first tick is {theirs:.1} cents above C-4"
    );
    assert!(
        (ours - first_step_cents).abs() < MOST_STEP_CENTS,
        "the engine's first tick is {ours:.1} cents above C-4, the note-port's first step {first_step_cents:.1}"
    );
    Ok(())
}

#[test]
fn far_porta_on_untouched_channel_starts_note() -> Result<(), String> {
    let (ours, theirs) = voices_first_tick_cents(vec![note_cell(8, 0, C5, 1, 16, effect('3', 1))])?;
    assert!(
        (theirs - 1200.0).abs() < PITCH_CENTS,
        "libopenmpt's first tick is {theirs:.1} cents above C-4"
    );
    assert!(
        (ours - 1200.0).abs() < PITCH_CENTS,
        "the engine's first tick is {ours:.1} cents above C-4"
    );
    Ok(())
}
