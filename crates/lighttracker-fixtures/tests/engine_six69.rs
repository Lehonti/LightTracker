#![forbid(unsafe_code)]

use std::num::{NonZeroU8, NonZeroU32};
use std::sync::Arc;

use lighttracker_engine::{
    CELL_BYTES, COMPOSER_669_BALANCE_STEP, Effect, EngineView, FilePart, FormatRefusal,
    FrequencyModel, InstrumentPart, InvalidSampleLoopLength, LoopName, MISSING_PATTERN_ROWS,
    Module, ModuleError, ModuleFormat, OutOfRangeOrderIndex, ParseWarning, Parsed,
    PatternCellCount, PatternPart, PeriodLimits, PlaybackMode, PlaybackRules, SampleIndex,
    SampleLoop, SamplePart, Six69Error, Six69Field, Six69Refusal, Song, TickFrames, Tuning,
    format_of, parse_module, parse_six69,
};
use lighttracker_fixtures::commands::SIX69_COMMAND_NONE;
use lighttracker_fixtures::libopenmpt::{
    COMPARE_RATE, COMPARE_RATE_F64, Comparison, PitchAgreement, compare_with_libopenmpt,
    engine_render, peaks_after_the_end,
};
use lighttracker_fixtures::primitives::{f64_to_usize_trunc, low_u8_usize, usize_to_f64};
use lighttracker_fixtures::rules::{BASELINE_DRAFT_RULES, rules_beyond_baseline};
use lighttracker_fixtures::six69_families::{Six69Family, six69_families};
use lighttracker_fixtures::six69_writer::{
    SIX69_AT_BREAKS, SIX69_AT_MESSAGE, SIX69_AT_ORDERS, SIX69_AT_PATTERNS, SIX69_AT_RESTART,
    SIX69_AT_SAMPLES, SIX69_AT_TEMPOS, SIX69_CHANNELS, SIX69_HEADER_BYTES, SIX69_ORDER_END,
    SIX69_ORDER_MARKER, SIX69_PATTERN_BYTES, SIX69_SAMPLE_HEADER_BYTES, Six69Cell, Six69File,
    Six69Magic, Six69Pattern, Six69Sample, command, command_cell, lay_out_six69, note_cell,
    volume_cell,
};
use lighttracker_fixtures::song::{Measure, with_module_parts};

const BLANK_RATE: f64 = 48_000.0;
const BLANK_STORED_ROWS: u16 = 16;
const BLANK_UNWRITTEN: u8 = 9;

fn blank_tick_frames() -> usize {
    f64_to_usize_trunc((BLANK_RATE * 2.5) / 78.0)
}

fn blank_seconds(ticks: usize) -> f64 {
    usize_to_f64(ticks * blank_tick_frames()) / BLANK_RATE
}

fn blank_plain(speed: u8) -> Six69Pattern {
    Six69Pattern {
        cells: Vec::new(),
        speed,
        break_row: low_u8_usize(usize::from(BLANK_STORED_ROWS - 1)),
    }
}

fn blank_file_of(patterns: Vec<Six69Pattern>, orders: Vec<u8>, restart: u8) -> Six69File {
    let square: Vec<u8> = (0..64_usize)
        .map(|frame| if frame % 16 < 8 { 192 } else { 64 })
        .collect();
    Six69File {
        magic: Six69Magic::Composer,
        title: String::new(),
        samples: vec![Six69Sample {
            name: String::from("square"),
            frames: square,
            loop_start: 0,
            loop_end: 64,
        }],
        patterns,
        orders,
        restart,
    }
}

fn blank_with_lists_for(file: &Six69File) -> Result<Vec<u8>, String> {
    let mut bytes = lay_out_six69(file);
    let tempo_slot = bytes
        .get_mut(SIX69_AT_TEMPOS + usize::from(BLANK_UNWRITTEN))
        .ok_or_else(|| String::from("tempos slot out of bounds"))?;
    *tempo_slot = 7;
    let break_slot = bytes
        .get_mut(SIX69_AT_BREAKS + usize::from(BLANK_UNWRITTEN))
        .ok_or_else(|| String::from("breaks slot out of bounds"))?;
    *break_slot = 15;
    Ok(bytes)
}

fn measured_seconds(parsed: &Parsed) -> f64 {
    Song::from_module(Arc::new(parsed.module().clone()))
        .measure_pass(BLANK_RATE)
        .seconds()
}

fn order_out_of_range(order: u16, pattern: u8) -> Result<ParseWarning, String> {
    Ok(ParseWarning::OrderOutOfRange {
        order: OutOfRangeOrderIndex::new(order).map_err(|e| e.to_string())?,
        pattern,
    })
}

#[test]
fn six69_blank_pattern_at_list_end_plays_64_blank_rows_at_speed_in_force() -> Result<(), String> {
    assert_eq!(MISSING_PATTERN_ROWS, 64, "the lengths count 64 blank rows");
    assert_eq!(blank_tick_frames(), 1538);
    let bytes = blank_with_lists_for(&blank_file_of(
        vec![blank_plain(2), blank_plain(3)],
        vec![0, 1, BLANK_UNWRITTEN],
        0,
    ))?;
    let read = parse_six69(&bytes).map_err(|e| format!("refused: {e:?}"))?;
    assert_eq!(read.module().orders(), &[0, 1, BLANK_UNWRITTEN]);
    assert_eq!(read.warnings(), &[order_out_of_range(2, BLANK_UNWRITTEN)?]);
    let expected = blank_seconds(
        usize::from(BLANK_STORED_ROWS) * 2
            + usize::from(BLANK_STORED_ROWS) * 3
            + usize::from(MISSING_PATTERN_ROWS) * 3,
    );
    assert_eq!(measured_seconds(&read).to_bits(), expected.to_bits());
    Ok(())
}

#[test]
fn six69_blank_pattern_in_mid_song_plays_64_blank_rows_at_speed_in_force() -> Result<(), String> {
    let slow_bytes = blank_with_lists_for(&blank_file_of(
        vec![blank_plain(2), blank_plain(3)],
        vec![1, BLANK_UNWRITTEN, 0],
        0,
    ))?;
    let slow_first = parse_six69(&slow_bytes).map_err(|e| format!("refused: {e:?}"))?;
    assert_eq!(slow_first.module().orders(), &[1, BLANK_UNWRITTEN, 0]);
    assert_eq!(
        slow_first.warnings(),
        &[order_out_of_range(1, BLANK_UNWRITTEN)?]
    );
    let slow_expected = blank_seconds(
        usize::from(BLANK_STORED_ROWS) * 3
            + usize::from(MISSING_PATTERN_ROWS) * 3
            + usize::from(BLANK_STORED_ROWS) * 2,
    );
    assert_eq!(
        measured_seconds(&slow_first).to_bits(),
        slow_expected.to_bits()
    );

    let fast_bytes = blank_with_lists_for(&blank_file_of(
        vec![blank_plain(2), blank_plain(3)],
        vec![0, BLANK_UNWRITTEN, 1],
        0,
    ))?;
    let fast_first = parse_six69(&fast_bytes).map_err(|e| format!("refused: {e:?}"))?;
    let fast_expected = blank_seconds(
        usize::from(BLANK_STORED_ROWS) * 2
            + usize::from(MISSING_PATTERN_ROWS) * 2
            + usize::from(BLANK_STORED_ROWS) * 3,
    );
    assert_eq!(
        measured_seconds(&fast_first).to_bits(),
        fast_expected.to_bits()
    );
    Ok(())
}

#[test]
fn six69_restart_order_names_entry_when_unstored_pattern_precedes_it() -> Result<(), String> {
    let before = parse_six69(&lay_out_six69(&blank_file_of(
        vec![blank_plain(2), blank_plain(3)],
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

    let on_it = parse_six69(&lay_out_six69(&blank_file_of(
        vec![blank_plain(2), blank_plain(3)],
        vec![0, BLANK_UNWRITTEN, 1, 0],
        1,
    )))
    .map_err(|e| format!("refused: {e:?}"))?;
    assert_eq!(on_it.module().restart_order(), 1);
    assert_eq!(on_it.warnings(), &[order_out_of_range(1, BLANK_UNWRITTEN)?]);

    let marked = parse_six69(&lay_out_six69(&blank_file_of(
        vec![blank_plain(2), blank_plain(3)],
        vec![0, SIX69_ORDER_MARKER, BLANK_UNWRITTEN, 1, 0],
        4,
    )))
    .map_err(|e| format!("refused: {e:?}"))?;
    assert_eq!(marked.module().orders(), &[0, BLANK_UNWRITTEN, 1, 0]);
    assert_eq!(marked.module().restart_order(), 3);
    Ok(())
}

#[test]
fn six69_note_on_last_stored_row_rings_into_blank_pattern() -> Result<(), String> {
    let ringing = Six69Pattern {
        cells: vec![note_cell(
            low_u8_usize(usize::from(BLANK_STORED_ROWS - 1)),
            0,
            24,
            1,
            15,
            SIX69_COMMAND_NONE,
        )],
        speed: 3,
        break_row: low_u8_usize(usize::from(BLANK_STORED_ROWS - 1)),
    };
    let read = parse_six69(&lay_out_six69(&blank_file_of(
        vec![blank_plain(2), ringing],
        vec![0, 1, BLANK_UNWRITTEN],
        0,
    )))
    .map_err(|e| format!("refused: {e:?}"))?;
    let render = engine_render(read.module(), COMPARE_RATE_F64)?;
    let compare_rate_usize = usize::try_from(COMPARE_RATE).map_err(|e| e.to_string())?;
    let blank_starts = (usize::from(BLANK_STORED_ROWS) * 2 + usize::from(BLANK_STORED_ROWS) * 3)
        * blank_tick_frames();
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
const FADE_FRAMES: usize = 4_800;

fn written_family(family: &Six69Family) -> Result<(Vec<u8>, Module), String> {
    let bytes = lay_out_six69(&family.file);
    let parsed = parse_module(&bytes)
        .map_err(|err| format!("{}: the written song is refused: {err:?}", family.name))?;
    Ok((bytes, parsed.module().clone()))
}

fn shortfalls(family: &Six69Family, measured: Comparison) -> Vec<String> {
    let mut found = Vec::new();
    for (side, measures) in [("left", measured.left), ("right", measured.right)] {
        let abs_db = measures.level_db.abs();
        if abs_db.is_nan() || abs_db > MOST_LEVEL_DB {
            found.push(format!(
                "{side} level {:.2} dB from libopenmpt's",
                measures.level_db
            ));
        }
        if family.measure == Measure::Envelope
            && (measures.correlation.is_nan() || measures.correlation < LEAST_CORRELATION)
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
    if measured.frames.libopenmpt.checked_sub(measured.frames.ours) != Some(FADE_FRAMES) {
        found.push(format!(
            "{} frames, libopenmpt's {} with its fade",
            measured.frames.ours, measured.frames.libopenmpt
        ));
    }
    found
}

fn find_family(name: &str) -> Result<Six69Family, String> {
    six69_families()
        .into_iter()
        .find(|each| each.name == name)
        .ok_or_else(|| format!("no family is named {name}"))
}

fn assert_crafted_family(name: &str) -> Result<(), String> {
    let family = find_family(name)?;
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
        "premise: '{family_name}' plays the 669 value of {rule_name}"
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
fn six69_crafted_slides_lasting_on_later_rows() -> Result<(), String> {
    assert_crafted_family("slides, lasting on later rows")
}

#[test]
fn six69_crafted_frequency_portamento() -> Result<(), String> {
    assert_crafted_family("frequency portamento")
}

#[test]
fn six69_crafted_frequency_adjust() -> Result<(), String> {
    assert_crafted_family("frequency adjust")
}

#[test]
fn six69_crafted_frequency_vibrato() -> Result<(), String> {
    assert_crafted_family("frequency vibrato")
}

#[test]
fn six69_crafted_lasting_within_a_pattern() -> Result<(), String> {
    assert_crafted_family("lasting within a pattern")
}

#[test]
fn six69_crafted_balance_slides() -> Result<(), String> {
    assert_crafted_family("balance slides")
}

#[test]
fn six69_crafted_slot_retrigger() -> Result<(), String> {
    assert_crafted_family("slot retrigger")
}

#[test]
fn six69_crafted_speeds_and_breaks() -> Result<(), String> {
    assert_crafted_family("speeds and breaks")
}

#[test]
fn six69_crafted_volumes() -> Result<(), String> {
    assert_crafted_family("volumes")
}

#[test]
fn six69_crafted_floor_of_112_hz() -> Result<(), String> {
    assert_crafted_family("the floor of 112 Hz")
}

#[test]
fn six69_every_rule_beyond_baseline_has_a_witness() {
    assert_eq!(six69_families().len(), 10);
    let mut witnessed = [
        "commands",
        "periods",
        "periodLimits",
        "panLaw",
        "tickFrames",
        "gainRamp",
    ];
    witnessed.sort_unstable();
    let mut beyond = rules_beyond_baseline(PlaybackRules::COMPOSER_669);
    beyond.sort_unstable();
    assert_eq!(witnessed.as_slice(), beyond.as_slice());
}

#[test]
fn six69_witness_commands_rule() -> Result<(), String> {
    assert_rule_witness("commands", "slides, lasting on later rows", |rules| {
        rules.commands = BASELINE_DRAFT_RULES.commands;
    })
}

#[test]
fn six69_witness_periods_rule() -> Result<(), String> {
    assert_rule_witness("periods", "slides, lasting on later rows", |rules| {
        rules.periods = BASELINE_DRAFT_RULES.periods;
    })
}

#[test]
fn six69_witness_period_limits_rule() -> Result<(), String> {
    assert_rule_witness("periodLimits", "the floor of 112 Hz", |rules| {
        rules.period_limits = BASELINE_DRAFT_RULES.period_limits;
    })
}

#[test]
fn six69_witness_pan_law_rule() -> Result<(), String> {
    assert_rule_witness("panLaw", "slides, lasting on later rows", |rules| {
        rules.pan_law = BASELINE_DRAFT_RULES.pan_law;
    })
}

#[test]
fn six69_witness_tick_frames_rule() -> Result<(), String> {
    assert_rule_witness("tickFrames", "speeds and breaks", |rules| {
        rules.tick_frames = BASELINE_DRAFT_RULES.tick_frames;
    })
}

#[test]
fn six69_witness_gain_ramp_rule() -> Result<(), String> {
    assert_rule_witness("gainRamp", "speeds and breaks", |rules| {
        rules.gain_ramp = BASELINE_DRAFT_RULES.gain_ramp;
    })
}

#[test]
fn six69_engine_seek_replays_lasting_commands_across_rows() -> Result<(), String> {
    let bytes = lay_out_six69(&Six69File {
        magic: Six69Magic::Unis,
        title: String::from("seek-lasting"),
        samples: vec![Six69Sample {
            name: String::from("tone"),
            frames: vec![128, 255, 128, 0],
            loop_start: 0,
            loop_end: 4,
        }],
        patterns: vec![
            Six69Pattern {
                speed: 4,
                break_row: 8,
                cells: vec![
                    command_cell(0, 0, command('G', 1)),
                    volume_cell(2, 0, 12, SIX69_COMMAND_NONE),
                    note_cell(4, 0, 24, 1, 15, SIX69_COMMAND_NONE),
                    command_cell(5, 0, command('G', 1)),
                    command_cell(6, 0, command('I', 0)),
                    command_cell(7, 0, command('G', 1)),
                ],
            },
            Six69Pattern {
                speed: 4,
                break_row: 3,
                cells: vec![note_cell(0, 1, 24, 1, 15, SIX69_COMMAND_NONE)],
            },
        ],
        orders: vec![0, 1],
        restart: 0,
    });
    let song = Song::open(&bytes).map_err(|e| format!("refused: {e:?}"))?;
    let step_pan = 255.0 * COMPOSER_669_BALANCE_STEP;
    let mut engine = song.engine(COMPARE_RATE_F64, PlaybackMode::Pass, None);
    let mut view = EngineView::empty(song.module().channels());

    let mut pan_delta_at_seek = |order: usize, row: usize| -> f64 {
        engine.view_into(&mut view);
        let before = view.channels().first().map_or(0.0, |ch| ch.pan);
        engine.seek(order, row);
        engine.advance_tick();
        engine.view_into(&mut view);
        let after = view.channels().first().map_or(0.0, |ch| ch.pan);
        after - before
    };

    assert_eq!(
        pan_delta_at_seek(0, 1).to_bits(),
        step_pan.to_bits(),
        "row 1 inherits row 0 lasting G1"
    );
    assert_eq!(
        pan_delta_at_seek(0, 3).to_bits(),
        step_pan.to_bits(),
        "row 3 keeps G1 across row 2 volume-only cell"
    );
    assert_eq!(
        pan_delta_at_seek(0, 4).to_bits(),
        0.0_f64.to_bits(),
        "row 4 note without command clears lasting G1"
    );
    assert_eq!(
        pan_delta_at_seek(0, 6).to_bits(),
        0.0_f64.to_bits(),
        "row 6 I0 clears row 5 lasting G1"
    );
    assert_eq!(
        pan_delta_at_seek(0, 7).to_bits(),
        step_pan.to_bits(),
        "row 7 starts G1 again"
    );
    assert_eq!(
        pan_delta_at_seek(0, 8).to_bits(),
        step_pan.to_bits(),
        "row 8 inherits unended G1 from row 7"
    );
    assert_eq!(
        pan_delta_at_seek(1, 2).to_bits(),
        0.0_f64.to_bits(),
        "seeking from active G1 into order 1 clears lasting and replays only order 1"
    );
    Ok(())
}

const PARSE_FRAMES: [u8; 6] = [128, 192, 255, 64, 0, 128];

fn parse_file_of(cells: Vec<Six69Cell>, speed: u8, break_row: u8) -> Six69File {
    Six69File {
        magic: Six69Magic::Composer,
        title: String::from("song"),
        samples: vec![Six69Sample {
            name: String::from("one"),
            frames: PARSE_FRAMES.to_vec(),
            loop_start: 2,
            loop_end: 5,
        }],
        patterns: vec![Six69Pattern {
            cells,
            speed,
            break_row,
        }],
        orders: vec![0],
        restart: 0,
    }
}

fn cell_of(module: &Module, pattern: usize, row: usize, channel: usize) -> Vec<u8> {
    let channels = usize::from(module.channels().get());
    let at = (row * channels + channel) * CELL_BYTES;
    module
        .patterns()
        .get(pattern)
        .and_then(|pat| pat.cells().get(at..at + CELL_BYTES))
        .unwrap_or(&[])
        .to_vec()
}

fn must_parse_six69(bytes: &[u8]) -> Result<Parsed, String> {
    parse_six69(bytes).map_err(|e| format!("refused: {e:?}"))
}

#[test]
fn six69_parse_reads_into_model() -> Result<(), String> {
    let mut file = parse_file_of(Vec::new(), 3, 63);
    file.magic = Six69Magic::Unis;
    file.title = String::from("The first line of the message");
    let read = must_parse_six69(&lay_out_six69(&file))?;
    let module = read.module();
    assert!(
        read.warnings().is_empty(),
        "unexpected warnings: {:?}",
        read.warnings()
    );
    assert_eq!(module.format(), ModuleFormat::Six69);
    assert_eq!(module.title(), "The first line of the message");
    assert_eq!(module.tracker(), "UNIS 669");
    assert_eq!(
        must_parse_six69(&lay_out_six69(&parse_file_of(Vec::new(), 3, 63)))?
            .module()
            .tracker(),
        "Composer 669"
    );
    assert_eq!(module.channels().get(), 8);
    let expected_pans: Vec<u64> = [
        47.8125_f64,
        207.1875,
        47.8125,
        207.1875,
        47.8125,
        207.1875,
        47.8125,
        207.1875,
    ]
    .into_iter()
    .map(f64::to_bits)
    .collect();
    let actual_pans: Vec<u64> = module
        .channel_pans()
        .ok_or_else(|| String::from("expected channel pans"))?
        .iter()
        .map(|p| p.to_bits())
        .collect();
    assert_eq!(actual_pans, expected_pans);
    assert_eq!(module.default_speed().get(), 4);
    assert_eq!(module.default_tempo().get().to_bits(), 78.0_f64.to_bits());
    assert_eq!(module.global_volume().get(), 64);
    assert_eq!(module.amplification().get().to_bits(), 1.0_f64.to_bits());
    assert_eq!(module.rules(), PlaybackRules::COMPOSER_669);
    assert_eq!(module.rules().periods, FrequencyModel::Hertz);
    assert_eq!(module.rules().period_limits, PeriodLimits::Composer669);
    assert_eq!(module.rules().tick_frames, TickFrames::Truncated);
    Ok(())
}

#[test]
fn six69_parse_sample_and_loops() -> Result<(), String> {
    let read = must_parse_six69(&lay_out_six69(&parse_file_of(Vec::new(), 1, 63)))?;
    let inst = read
        .module()
        .instruments()
        .first()
        .ok_or_else(|| String::from("missing instrument 0"))?;
    let sample = inst
        .samples()
        .first()
        .ok_or_else(|| String::from("missing sample 0"))?;
    assert_eq!(inst.name(), "one");
    let expected_data: Vec<u32> = [0.0_f32, 0.5, 127.0 / 128.0, -0.5, -1.0, 0.0]
        .into_iter()
        .map(f32::to_bits)
        .collect();
    let actual_data: Vec<u32> = sample.data().iter().copied().map(f32::to_bits).collect();
    assert_eq!(actual_data, expected_data);
    let forward_2_3 =
        SampleLoop::forward(2, NonZeroU32::new(3).ok_or("nz")?).map_err(|e| e.to_string())?;
    assert_eq!(sample.loop_(), forward_2_3);
    assert_eq!(sample.volume().get().to_bits(), 64.0_f64.to_bits());
    assert_eq!(sample.panning(), None);
    assert!(matches!(
        sample.tuning(),
        Tuning::MiddleC { rate } if rate.get().to_bits() == 8_363.0_f64.to_bits()
    ));

    let loop_of = |loop_start: u32, loop_end: u32| -> Result<(SampleLoop, usize), String> {
        let mut file = parse_file_of(Vec::new(), 1, 63);
        file.samples = vec![Six69Sample {
            name: String::new(),
            frames: PARSE_FRAMES.to_vec(),
            loop_start,
            loop_end,
        }];
        let parsed = must_parse_six69(&lay_out_six69(&file))?;
        let smp = parsed
            .module()
            .instruments()
            .first()
            .and_then(|i| i.samples().first())
            .ok_or_else(|| String::from("missing sample"))?;
        Ok((smp.loop_(), parsed.warnings().len()))
    };
    let forward_0_6 =
        SampleLoop::forward(0, NonZeroU32::new(6).ok_or("nz")?).map_err(|e| e.to_string())?;
    let forward_3_3 =
        SampleLoop::forward(3, NonZeroU32::new(3).ok_or("nz")?).map_err(|e| e.to_string())?;
    assert_eq!(
        loop_of(0, 0)?,
        (SampleLoop::None, 0),
        "an end of 0 states none"
    );
    assert_eq!(
        loop_of(0, 0x000f_ffff)?,
        (SampleLoop::None, 0),
        "an end past the data from 0 states none, the usual way"
    );
    assert_eq!(
        loop_of(0, 6)?,
        (forward_0_6, 0),
        "a loop of the whole sample"
    );
    assert_eq!(
        loop_of(3, 9)?,
        (forward_3_3, 1),
        "an end past the data from past 0: cut to it, and warned"
    );
    assert_eq!(
        loop_of(5, 3)?,
        (SampleLoop::None, 1),
        "a loop running backward plays none, warned"
    );
    Ok(())
}

#[test]
fn six69_parse_cells_and_volumes() -> Result<(), String> {
    let read = must_parse_six69(&lay_out_six69(&parse_file_of(
        vec![
            note_cell(0, 0, 24, 1, 15, command('A', 2)),
            note_cell(1, 1, 0, 33, 7, command('E', 15)),
            note_cell(2, 2, 63, 32, 0, SIX69_COMMAND_NONE),
            volume_cell(3, 3, 8, command('D', 0)),
            command_cell(4, 4, command('H', 3)),
            command_cell(5, 5, command('F', 2)),
            command_cell(6, 6, command('G', 1)),
            command_cell(7, 7, command('C', 0)),
            command_cell(8, 0, command('B', 9)),
        ],
        1,
        63,
    )))?;
    assert!(
        read.warnings().is_empty(),
        "unexpected warnings: {:?}",
        read.warnings()
    );
    let module = read.module();
    assert_eq!(
        cell_of(module, 0, 0, 0),
        [49, 1, 0x10 + 64, Effect::FrequencySlideUp.as_u8(), 2]
    );
    assert_eq!(
        cell_of(module, 0, 0, 1),
        [0, 0, 0, Effect::SetSpeed.as_u8(), 1]
    );
    assert_eq!(
        cell_of(module, 0, 1, 1),
        [25, 33, 0x10 + 30, Effect::FrequencyVibrato.as_u8(), 15]
    );
    assert_eq!(cell_of(module, 0, 2, 2), [88, 32, 0x10, 0, 0]);
    assert_eq!(
        cell_of(module, 0, 3, 3),
        [0, 0, 0x10 + 34, Effect::FrequencyAdjust.as_u8(), 0]
    );
    assert_eq!(
        cell_of(module, 0, 4, 4),
        [0, 0, 0, Effect::SlotRetrig.as_u8(), 3]
    );
    assert_eq!(
        cell_of(module, 0, 5, 5),
        [0, 0, 0, Effect::SetSpeed.as_u8(), 2]
    );
    assert_eq!(
        cell_of(module, 0, 6, 6),
        [0, 0, 0, Effect::BalanceSlide.as_u8(), 1]
    );
    assert_eq!(
        cell_of(module, 0, 7, 7),
        [0, 0, 0, Effect::FrequencyPorta.as_u8(), 0]
    );
    assert_eq!(
        cell_of(module, 0, 8, 0),
        [0, 0, 0, Effect::FrequencySlideDown.as_u8(), 9]
    );

    let mut volumes = Vec::with_capacity(16);
    for volume in 0_u8..16 {
        let parsed = must_parse_six69(&lay_out_six69(&parse_file_of(
            vec![volume_cell(1, 0, volume, SIX69_COMMAND_NONE)],
            1,
            63,
        )))?;
        let byte = cell_of(parsed.module(), 0, 1, 0)
            .get(2)
            .copied()
            .unwrap_or(0);
        volumes.push(byte.wrapping_sub(0x10));
    }
    assert_eq!(
        volumes,
        [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 56, 60, 64]
    );
    Ok(())
}

#[test]
fn six69_parse_command_past_h_and_g2_to_gf_warned() -> Result<(), String> {
    let read = must_parse_six69(&lay_out_six69(&parse_file_of(
        vec![
            command_cell(1, 0, command('I', 5)),
            command_cell(2, 0, command('P', 0)),
            command_cell(3, 0, command('G', 2)),
        ],
        1,
        63,
    )))?;
    assert_eq!(
        cell_of(read.module(), 0, 1, 0).get(3..),
        Some([Effect::EndsLasting.as_u8(), 0x85].as_slice())
    );
    assert_eq!(
        cell_of(read.module(), 0, 2, 0).get(3..),
        Some([Effect::EndsLasting.as_u8(), 0xf0].as_slice())
    );
    assert_eq!(
        cell_of(read.module(), 0, 3, 0).get(3..),
        Some([Effect::BalanceSlide.as_u8(), 2].as_slice())
    );
    assert_eq!(
        read.warnings(),
        &[ParseWarning::EffectNotPlayed {
            what: PatternPart(0),
            cells: PatternCellCount::new(3).map_err(|e| e.to_string())?,
        }]
    );
    Ok(())
}

#[test]
fn six69_parse_header_speed_placement() -> Result<(), String> {
    let speed_at = |cells: Vec<Six69Cell>| -> Result<Vec<(usize, usize)>, String> {
        let read = must_parse_six69(&lay_out_six69(&parse_file_of(cells, 5, 63)))?;
        let mut found = Vec::new();
        for at in 0..(8 * 8) {
            let row = at / 8;
            let ch = at % 8;
            if cell_of(read.module(), 0, row, ch).get(3).copied() == Some(Effect::SetSpeed.as_u8())
            {
                found.push((row, ch));
            }
        }
        Ok(found)
    };
    assert_eq!(speed_at(Vec::new())?, [(0, 0)]);
    assert_eq!(
        speed_at(vec![
            command_cell(0, 0, command('D', 0)),
            command_cell(0, 1, command('A', 0)),
        ])?,
        [(0, 1)]
    );
    let full: Vec<Six69Cell> = (0_u8..8)
        .map(|ch| command_cell(0, ch, command('D', 0)))
        .collect();
    assert_eq!(speed_at(full.clone())?, [(1, 0)]);
    let mut lasting_row = full.get(1..).unwrap_or(&[]).to_vec();
    lasting_row.push(command_cell(0, 0, command('A', 1)));
    assert_eq!(speed_at(lasting_row)?, [(1, 1)]);
    assert_eq!(
        speed_at(vec![command_cell(0, 4, command('F', 3))])?,
        [(0, 4)]
    );
    let own_speed = must_parse_six69(&lay_out_six69(&parse_file_of(
        vec![command_cell(0, 4, command('F', 3))],
        5,
        63,
    )))?;
    assert_eq!(
        cell_of(own_speed.module(), 0, 0, 4).get(4).copied(),
        Some(3)
    );
    Ok(())
}

#[test]
fn six69_parse_f0_plays_nothing_and_frees_cell_for_header_speed() -> Result<(), String> {
    let read = must_parse_six69(&lay_out_six69(&parse_file_of(
        vec![
            command_cell(0, 0, command('F', 0)),
            command_cell(0, 1, command('D', 0)),
        ],
        5,
        63,
    )))?;
    assert_eq!(
        cell_of(read.module(), 0, 0, 0),
        [0, 0, 0, Effect::SetSpeed.as_u8(), 5]
    );
    assert_eq!(
        cell_of(read.module(), 0, 0, 1),
        [0, 0, 0, Effect::FrequencyAdjust.as_u8(), 0]
    );
    Ok(())
}

#[test]
fn six69_parse_break_row_placement() -> Result<(), String> {
    let rows_of = |cells: Vec<Six69Cell>, break_row: u8| -> Result<u16, String> {
        let read = must_parse_six69(&lay_out_six69(&parse_file_of(cells, 1, break_row)))?;
        Ok(read
            .module()
            .patterns()
            .first()
            .map_or(0, |p| p.rows().get()))
    };
    assert_eq!(rows_of(Vec::new(), 63)?, 64, "the header's 63: no break");
    assert_eq!(rows_of(Vec::new(), 0)?, 1);
    assert_eq!(rows_of(Vec::new(), 31)?, 32);
    let full_row = |row: u8| -> Vec<Six69Cell> {
        (0_u8..8)
            .map(|ch| command_cell(row, ch, command('D', 0)))
            .collect()
    };
    assert_eq!(
        rows_of(full_row(10), 10)?,
        12,
        "a full row pushes the break on"
    );
    let mut two_full = full_row(10);
    two_full.extend(full_row(11));
    assert_eq!(rows_of(two_full, 10)?, 13);
    let trimmed = must_parse_six69(&lay_out_six69(&parse_file_of(
        vec![note_cell(0, 0, 24, 1, 15, SIX69_COMMAND_NONE)],
        1,
        2,
    )))?;
    assert_eq!(
        trimmed.module().patterns().first().map(|p| p.cells().len()),
        Some(3 * SIX69_CHANNELS * CELL_BYTES),
        "the rows after the break are left out"
    );
    Ok(())
}

#[test]
fn six69_parse_order_list_markers_missing_and_restart_past_end() -> Result<(), String> {
    let mut file = parse_file_of(Vec::new(), 1, 63);
    file.patterns = vec![
        Six69Pattern {
            cells: Vec::new(),
            speed: 1,
            break_row: 63,
        },
        Six69Pattern {
            cells: Vec::new(),
            speed: 2,
            break_row: 63,
        },
    ];
    file.orders = vec![1, SIX69_ORDER_MARKER, 0, 7, 1, SIX69_ORDER_END, 0];
    file.restart = 4;

    let read = must_parse_six69(&lay_out_six69(&file))?;
    assert_eq!(read.module().orders(), &[1, 0, 7, 1]);
    assert_eq!(
        read.module().restart_order(),
        3,
        "the header's restart order 4, numbered as the song is"
    );
    assert_eq!(read.warnings(), &[order_out_of_range(2, 7)?]);

    let mut on_marker_file = file.clone();
    on_marker_file.restart = 1;
    let on_marker = must_parse_six69(&lay_out_six69(&on_marker_file))?;
    assert_eq!(
        on_marker.module().restart_order(),
        0,
        "a restart on a marker plays from the start"
    );
    assert_eq!(
        on_marker.warnings().last().copied(),
        Some(ParseWarning::RestartOutOfRange { restart_order: 1 })
    );

    let mut after_end_file = file.clone();
    after_end_file.restart = 6;
    let after_end = must_parse_six69(&lay_out_six69(&after_end_file))?;
    assert_eq!(
        after_end.module().orders(),
        &[1, 0, 7, 1, 0],
        "a restart past the end code joins its orders to the song"
    );
    assert_eq!(after_end.module().sequence_ends(), &[3]);
    assert_eq!(after_end.module().restart_order(), 4);
    assert_eq!(after_end.warnings(), &[order_out_of_range(2, 7)?]);

    let mut marker_only = file.clone();
    marker_only.orders = vec![SIX69_ORDER_MARKER];
    assert_eq!(
        parse_six69(&lay_out_six69(&marker_only)).err(),
        Some(Six69Error::Refused(Six69Refusal::InvalidHeader {
            field: Six69Field::Orders
        }))
    );

    let mut missing_only = file;
    missing_only.orders = vec![SIX69_ORDER_MARKER, 9];
    assert_eq!(
        must_parse_six69(&lay_out_six69(&missing_only))?
            .module()
            .orders(),
        &[9],
        "an order of a missing pattern alone is a song of blank rows"
    );
    Ok(())
}

#[test]
fn six69_parse_recognition_by_signature_and_valid_header() -> Result<(), String> {
    let bytes = lay_out_six69(&parse_file_of(Vec::new(), 1, 63));
    assert_eq!(format_of(&bytes), Some(ModuleFormat::Six69));

    let with_byte = |offset: usize, value: u8| -> Result<Vec<u8>, String> {
        let mut changed = bytes.clone();
        let slot = changed
            .get_mut(offset)
            .ok_or_else(|| format!("offset {offset} out of bounds"))?;
        *slot = value;
        Ok(changed)
    };

    assert_eq!(format_of(&with_byte(0, 0x49)?), None, "'If'");
    let mut unis = parse_file_of(Vec::new(), 1, 63);
    unis.magic = Six69Magic::Unis;
    assert_eq!(format_of(&lay_out_six69(&unis)), Some(ModuleFormat::Six69));
    assert_eq!(
        format_of(&with_byte(SIX69_AT_SAMPLES, 65)?),
        None,
        "more than 64 samples"
    );
    assert_eq!(
        format_of(&with_byte(SIX69_AT_PATTERNS, 129)?),
        None,
        "more than 128 patterns"
    );
    assert_eq!(
        format_of(&with_byte(SIX69_AT_RESTART, 128)?),
        None,
        "a restart past the orders"
    );
    assert_eq!(
        format_of(&with_byte(SIX69_AT_ORDERS + 5, 0x80)?),
        None,
        "an order of no pattern and no code"
    );
    assert_eq!(
        format_of(&with_byte(SIX69_AT_TEMPOS, 0)?),
        None,
        "no speed for an order naming a pattern"
    );
    assert_eq!(
        format_of(&with_byte(SIX69_AT_TEMPOS + 9, 16)?),
        None,
        "a speed past 15"
    );
    assert_eq!(
        format_of(&with_byte(SIX69_AT_BREAKS + 9, 64)?),
        None,
        "a break past the pattern"
    );

    let mut noisy = bytes.clone();
    if let Some(slot) = noisy.get_mut(SIX69_AT_MESSAGE..SIX69_AT_MESSAGE + 41) {
        slot.fill(7);
    }
    assert_eq!(format_of(&noisy), None, "41 control codes in the message");
    if let Some(slot) = noisy.get_mut(SIX69_AT_MESSAGE + 40) {
        *slot = 0x20;
    }
    assert_eq!(
        format_of(&noisy),
        Some(ModuleFormat::Six69),
        "40 control codes"
    );
    let short_header = bytes
        .get(..SIX69_HEADER_BYTES - 1)
        .ok_or_else(|| String::from("short header slice"))?;
    assert_eq!(format_of(short_header), None, "a header cut short");
    assert!(parse_module(&bytes).is_ok());
    Ok(())
}

#[test]
fn six69_parse_refuses_truncated_headers_patterns_and_oversized_sample() -> Result<(), String> {
    let bytes = lay_out_six69(&parse_file_of(Vec::new(), 1, 63));
    let cut_sample_hdr = bytes
        .get(..SIX69_HEADER_BYTES + 10)
        .ok_or_else(|| String::from("slice cut_sample_hdr"))?;
    assert_eq!(
        parse_module(cut_sample_hdr).err(),
        Some(ModuleError::Refused(FormatRefusal::Six69(
            Six69Refusal::Truncated {
                what: FilePart::Instrument(InstrumentPart(NonZeroU8::MIN)),
            }
        )))
    );
    let cut_pattern = bytes
        .get(..SIX69_HEADER_BYTES + SIX69_SAMPLE_HEADER_BYTES + SIX69_PATTERN_BYTES - 1)
        .ok_or_else(|| String::from("slice cut_pattern"))?;
    assert_eq!(
        parse_module(cut_pattern).err(),
        Some(ModuleError::Refused(FormatRefusal::Six69(
            Six69Refusal::Truncated {
                what: FilePart::Pattern(PatternPart(0)),
            }
        )))
    );

    let mut long = bytes;
    let len_slot = long
        .get_mut(SIX69_HEADER_BYTES + 13..SIX69_HEADER_BYTES + 17)
        .ok_or_else(|| String::from("sample length offset out of bounds"))?;
    len_slot.copy_from_slice(&0x0400_0000_u32.to_le_bytes());
    assert_eq!(
        parse_module(&long).err(),
        Some(ModuleError::Refused(FormatRefusal::Six69(
            Six69Refusal::InvalidHeader {
                field: Six69Field::SampleLength,
            }
        )))
    );
    Ok(())
}

#[test]
fn six69_parse_truncated_sample_data_keeps_frames_warned() -> Result<(), String> {
    let bytes = lay_out_six69(&parse_file_of(Vec::new(), 1, 63));
    let truncated = bytes
        .get(..bytes.len() - 2)
        .ok_or_else(|| String::from("truncated slice"))?;
    let read = must_parse_six69(truncated)?;
    let data_len = read
        .module()
        .instruments()
        .first()
        .and_then(|i| i.samples().first())
        .map(|s| s.data().len());
    assert_eq!(data_len, Some(4));
    let sample_part = SamplePart {
        instrument: InstrumentPart(NonZeroU8::MIN),
        sample: SampleIndex::ONE,
    };
    assert_eq!(
        read.warnings(),
        &[
            ParseWarning::Truncated {
                what: FilePart::Sample(sample_part),
            },
            ParseWarning::SampleLoopOutOfRange {
                what: sample_part,
                loop_name: LoopName::Loop,
                loop_start: 2,
                loop_length: InvalidSampleLoopLength::new(3).map_err(|e| e.to_string())?,
            },
        ]
    );
    Ok(())
}

#[test]
fn six69_note_beside_frequency_portamento_on_stopped_channel_stays_silent() -> Result<(), String> {
    let short: Vec<u8> = (0..400_usize)
        .map(|frame| if frame % 20 < 10 { 208 } else { 48 })
        .collect();
    let c4: u8 = 24;
    let bytes = lay_out_six69(&Six69File {
        magic: Six69Magic::Composer,
        title: String::new(),
        samples: vec![Six69Sample {
            name: String::new(),
            frames: short,
            loop_start: 0,
            loop_end: 0,
        }],
        patterns: vec![Six69Pattern {
            cells: vec![
                note_cell(0, 0, c4, 1, 15, SIX69_COMMAND_NONE),
                note_cell(8, 0, c4 + 2, 1, 15, command('C', 2)),
            ],
            speed: 6,
            break_row: 15,
        }],
        orders: vec![0],
        restart: 0,
    });
    let after = peaks_after_the_end(&bytes)?;
    assert_eq!(
        after.ours.to_bits(),
        0.0_f64.to_bits(),
        "the engine sounds after the note, at a peak of {}",
        after.ours
    );
    assert!(
        after.openmpt > 0.05,
        "openmpt's peak after the note: {}",
        after.openmpt
    );
    assert!(
        after.theirs > 0.05,
        "libopenmpt's peak after the note: {}",
        after.theirs
    );
    Ok(())
}
