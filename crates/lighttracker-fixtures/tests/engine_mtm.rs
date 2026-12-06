#![forbid(unsafe_code)]

use std::f64::consts::PI;
use std::num::{NonZeroU8, NonZeroU16};

use lighttracker_engine::{
    ArpeggioRule, CELL_BYTES, CellField, CommandsSet, Effect, EffectMemory, Extended, FilePart,
    FormatRefusal, InstrumentPart, InvalidSampleLoopLength, LoopKind, LoopName, Module,
    ModuleError, ModuleFormat, MtmError, MtmField, MtmRefusal, OutOfRangeOrderIndex,
    OutOfRangeSampleVolume, ParseWarning, Pattern, PatternCellCount, PatternPart, PeriodLimits,
    PlayAs, PlaybackRules, SampleIndex, SampleLoop, SamplePart, TrackPart, Tuning, f64_to_f32,
    parse_module, parse_module_with, parse_mtm,
};
use lighttracker_fixtures::commands::pan_of_nibble;
use lighttracker_fixtures::libopenmpt::{
    COMPARE_RATE, COMPARE_RATE_F64, Comparison, brief_tone_frequency, cents_above,
    cents_apart_by_tick, cents_by_tick, compare_with_libopenmpt, engine_render, held_pitches,
    peaks_after_the_end, render_tracker, short_square_wave,
};
use lighttracker_fixtures::mtm_families::mtm_families;
use lighttracker_fixtures::mtm_raw::{RawMtmCell, RawMtmFile, RawMtmSample, raw_mtm};
use lighttracker_fixtures::mtm_song::{MtmSong, mtm_instrument_of, mtm_song_of};
use lighttracker_fixtures::mtm_writer::write_mtm;
use lighttracker_fixtures::primitives::{low_u8_usize, low_u16_usize, round_i32, usize_to_f64};
use lighttracker_fixtures::s3m_song::note;
use lighttracker_fixtures::song::{
    CellAt, Family, Measure, pattern_of, sample_loop, with_module_parts,
};

const MOST_LEVEL_DB: f64 = 1.0;
const LEAST_CORRELATION: f64 = 0.99;
const LEAST_PITCH_AGREEMENT: f64 = 0.9;
const LEAST_SOUNDING_TICKS: usize = 20;

const MOST_CENTS: f64 = 0.05;
const TICK_FRAMES: usize = 960;
const ARPEGGIO_ROWS: usize = 16;

const HELD_C5_TONE: f64 = (2.0 * 8_363.0) / 8.0;
const MOST_TABLE_CENTS: f64 = 0.5;

const TABLE_ROWS_A_NOTE: usize = 8;
const TABLE_ROW_FRAMES: usize = 6 * 960;
const TABLE_SINE_CYCLE: usize = 16;

fn sample_part(inst: u8) -> Result<SamplePart, String> {
    let nz = NonZeroU8::new(inst).ok_or_else(|| String::from("instrument index must be >= 1"))?;
    Ok(SamplePart {
        instrument: InstrumentPart(nz),
        sample: SampleIndex::ONE,
    })
}

fn cell_of(module: &Module, pattern: usize, row: usize, channel: usize) -> Vec<u8> {
    let channels = usize::from(module.channels().get());
    let at = (row * channels + channel) * CELL_BYTES;
    module
        .patterns()
        .get(pattern)
        .and_then(|pat| pat.cells().get(at..at + CELL_BYTES))
        .map_or_else(Vec::new, <[u8]>::to_vec)
}

fn plain_sample() -> RawMtmSample {
    RawMtmSample {
        name: String::new(),
        length: 6,
        loop_start: 0,
        loop_end: 0,
        finetune: 0,
        volume: 64,
        attribute: 0,
        data: vec![0x80, 0xc0, 0x80, 0x40, 0x80, 0x80],
    }
}

fn raw_base() -> RawMtmFile {
    RawMtmFile {
        version: 0x10,
        title: String::new(),
        last_order: 0,
        orders: vec![0],
        rows: 64,
        channels: 2,
        pans: vec![3, 12],
        tracks: vec![vec![(0, 24, 1, 0, 0)], vec![(1, 0, 0, 0xa, 0x04)]],
        patterns: vec![vec![1, 2]],
        comment_bytes: 0,
        samples: vec![plain_sample()],
    }
}

fn family_by_name(name: &str) -> Result<Family, String> {
    mtm_families()?
        .into_iter()
        .find(|each| each.name == name)
        .ok_or_else(|| format!("no MTM family is named '{name}'"))
}

fn written_family(family: &Family) -> Result<(Vec<u8>, Module), String> {
    let bytes = write_mtm(&family.module)?;
    let parsed = parse_module(&bytes)
        .map_err(|err| format!("{}: the written song is refused: {err:?}", family.name))?;
    Ok((bytes, parsed.into_parts().0))
}

fn shortfalls(family: &Family, measured: &Comparison) -> Vec<String> {
    let mut found = Vec::new();
    let check_envelope = matches!(
        family.measure,
        Measure::Envelope | Measure::EnvelopeAndPitch
    );
    let check_pitch = matches!(family.measure, Measure::Pitch | Measure::EnvelopeAndPitch);
    for (side, measures) in [("left", measured.left), ("right", measured.right)] {
        if measures.level_db.is_nan() || measures.level_db.abs() > MOST_LEVEL_DB {
            found.push(format!(
                "{side} level {:.2} dB from libopenmpt's",
                measures.level_db
            ));
        }
        if check_envelope
            && (measures.correlation.is_nan() || measures.correlation < LEAST_CORRELATION)
        {
            found.push(format!(
                "{side} envelope correlation {:.4}",
                measures.correlation
            ));
        }
    }
    if check_pitch {
        let sounding = measured.pitch.sounding;
        let agreeing = measured.pitch.agreeing;
        if sounding < LEAST_SOUNDING_TICKS {
            found.push(format!("only {sounding} ticks sound"));
        } else if usize_to_f64(agreeing) / usize_to_f64(sounding) < LEAST_PITCH_AGREEMENT {
            found.push(format!("{agreeing} of {sounding} ticks agree in pitch"));
        }
    }
    found
}

fn replace_effect(module: &Module, from: Effect, to: Effect) -> Result<(Module, usize), String> {
    let from_byte = from.as_u8();
    let to_byte = to.as_u8();
    let mut cells_replaced = 0_usize;
    let mut patterns = Vec::with_capacity(module.patterns().len());
    for pattern in module.patterns() {
        let mut copy = pattern.cells().to_vec();
        for cell in copy.chunks_exact_mut(CELL_BYTES) {
            if let Some(slot) = cell.get_mut(CellField::Effect.offset())
                && *slot == from_byte
            {
                *slot = to_byte;
                cells_replaced += 1;
            }
        }
        patterns.push(
            Pattern::new(pattern.rows(), pattern.channels(), copy.into_boxed_slice())
                .map_err(|e| e.to_string())?,
        );
    }
    let updated = with_module_parts(module, |parts| {
        parts.patterns = patterns.into_boxed_slice();
    })?;
    Ok((updated, cells_replaced))
}

fn sine_wave_8(length: usize, cycle: usize) -> Vec<f32> {
    let cycle_f = usize_to_f64(cycle);
    (0..length)
        .map(|frame| {
            let q = round_i32(64.0 * ((2.0 * PI * usize_to_f64(frame)) / cycle_f).sin());
            if q == 0 {
                0.0_f32
            } else {
                f64_to_f32(f64::from(q) / 128.0)
            }
        })
        .collect()
}

fn arpeggio_song(eighths: i8, note_byte: u8, xy: u8) -> Result<Vec<u8>, String> {
    let mut cells: Vec<CellAt> = Vec::with_capacity(ARPEGGIO_ROWS + 1);
    for row in 0..ARPEGGIO_ROWS {
        cells.push((
            low_u16_usize(row),
            0,
            if row == 0 { note_byte } else { 0 },
            if row == 0 { 1 } else { 0 },
            0,
            Effect::Arpeggio.as_u8(),
            xy,
        ));
    }
    cells.push((
        low_u16_usize(ARPEGGIO_ROWS),
        0,
        0,
        0,
        0,
        Effect::PatternBreak.as_u8(),
        0,
    ));
    let module = mtm_song_of(MtmSong {
        patterns: vec![pattern_of(64, 1, &cells)?],
        orders: vec![0],
        instruments: vec![mtm_instrument_of(
            "",
            &sine_wave_8(3_200, 16),
            true,
            eighths,
        )?],
        pans: vec![7],
    })?;
    write_mtm(&module)
}

struct HeldTicks {
    ours: Vec<f64>,
    openmpt: Vec<f64>,
    theirs: Vec<f64>,
}

fn held_ticks(cells: &[CellAt], first_row: usize, last_row: usize) -> Result<HeldTicks, String> {
    let module = mtm_song_of(MtmSong {
        patterns: vec![pattern_of(64, 1, cells)?],
        orders: vec![0],
        instruments: vec![mtm_instrument_of("", &sine_wave_8(3_200, 8), true, 0)?],
        pans: vec![7],
    })?;
    let bytes = write_mtm(&module)?;
    let read = parse_module_with(&bytes, PlayAs::Tracker).map_err(|err| format!("{err:?}"))?;
    let openmpt_read =
        parse_module_with(&bytes, PlayAs::Openmpt).map_err(|err| format!("{err:?}"))?;
    assert!(read.warnings().is_empty());
    assert_eq!(
        openmpt_read.module().rules().arpeggio,
        ArpeggioRule::FromChannelNote
    );
    let ours = cents_by_tick(
        &engine_render(read.module(), COMPARE_RATE_F64)?.left,
        first_row * 6,
        last_row * 6,
        TICK_FRAMES,
        HELD_C5_TONE,
    )?;
    let openmpt = cents_by_tick(
        &engine_render(openmpt_read.module(), COMPARE_RATE_F64)?.left,
        first_row * 6,
        last_row * 6,
        TICK_FRAMES,
        HELD_C5_TONE,
    )?;
    let theirs = cents_by_tick(
        &render_tracker(&bytes, COMPARE_RATE)?.left,
        first_row * 6,
        last_row * 6,
        TICK_FRAMES,
        HELD_C5_TONE,
    )?;
    Ok(HeldTicks {
        ours,
        openmpt,
        theirs,
    })
}

fn told(ours: &[f64], theirs: &[f64]) -> String {
    ours.iter()
        .enumerate()
        .map(|(index, &each)| {
            let other = theirs.get(index).copied().unwrap_or(f64::NAN);
            format!("{each:.1}/{other:.1}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn table_notes() -> [u8; 14] {
    [
        note(4, 0),
        note(4, 1),
        note(4, 2),
        note(4, 3),
        note(4, 4),
        note(4, 5),
        note(4, 6),
        note(4, 7),
        note(4, 8),
        note(4, 9),
        note(4, 10),
        note(4, 11),
        26,
        88,
    ]
}

fn table_patterns_of(cells: &[CellAt]) -> Result<Vec<Pattern>, String> {
    let count = (cells.len() * TABLE_ROWS_A_NOTE).div_ceil(64);
    let mut patterns = Vec::with_capacity(count);
    for index in 0..count {
        let base = low_u16_usize(index * 64);
        let page: Vec<CellAt> = cells
            .iter()
            .copied()
            .filter(|&(row, ..)| usize::from(row) / 64 == index)
            .map(|(row, ch, n, inst, vol, eff, param)| (row - base, ch, n, inst, vol, eff, param))
            .collect();
        patterns.push(pattern_of(64, 1, &page)?);
    }
    Ok(patterns)
}

fn table_song_of(cells: &[CellAt], eighths: i8) -> Result<Vec<u8>, String> {
    let patterns = table_patterns_of(cells)?;
    let orders: Vec<u8> = (0..patterns.len()).map(low_u8_usize).collect();
    let module = mtm_song_of(MtmSong {
        patterns,
        orders,
        instruments: vec![mtm_instrument_of(
            "",
            &sine_wave_8(3_200, TABLE_SINE_CYCLE),
            true,
            eighths,
        )?],
        pans: vec![7],
    })?;
    write_mtm(&module)
}

fn table_pitches(bytes: &[u8], notes_count: usize) -> Result<(Vec<f64>, Vec<f64>), String> {
    let parsed = parse_module(bytes).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let ours = held_pitches(
        &engine_render(parsed.module(), COMPARE_RATE_F64)?.left,
        notes_count,
        TABLE_ROWS_A_NOTE,
        TABLE_ROW_FRAMES,
    )?;
    let theirs = held_pitches(
        &render_tracker(bytes, COMPARE_RATE)?.left,
        notes_count,
        TABLE_ROWS_A_NOTE,
        TABLE_ROW_FRAMES,
    )?;
    Ok((ours, theirs))
}

fn exact_frequency(note_byte: u8, eighths: i8) -> f64 {
    let semi = f64::from(i32::from(note_byte) - 49) + f64::from(eighths) / 8.0;
    (8_363.0 * 2.0_f64.powf(semi / 12.0)) / usize_to_f64(TABLE_SINE_CYCLE)
}

#[test]
fn parse_raw_file_reads_with_no_warning() -> Result<(), String> {
    let parsed = parse_mtm(&raw_mtm(&raw_base())).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let module = parsed.module();
    assert_eq!(module.format(), ModuleFormat::Mtm);
    assert_eq!(module.tracker(), "MultiTracker 1.0");
    assert_eq!(module.rules(), PlaybackRules::MULTITRACKER);
    assert_eq!(module.channels().get(), 2);
    let pans: Vec<u64> = module
        .channel_pans()
        .map_or_else(Vec::new, |s| s.iter().map(|p| p.to_bits()).collect());
    assert_eq!(
        pans,
        [(56.0 * 255.0) / 256.0, (200.0 * 255.0) / 256.0].map(f64::to_bits)
    );
    assert_eq!(module.default_speed().get(), 6);
    assert_eq!(module.default_tempo().to_bits(), 125.0_f64.to_bits());
    assert_eq!(module.global_volume().get(), 64);
    assert_eq!(module.amplification().to_bits(), 1.0_f64.to_bits());
    assert_eq!(cell_of(module, 0, 0, 0), [49, 1, 0, 0, 0]);
    assert_eq!(
        cell_of(module, 0, 1, 1),
        [0, 0, 0, Effect::VolumeSlideWithFine.as_u8(), 0x04]
    );
    let sample = module
        .instruments()
        .first()
        .and_then(|inst| inst.samples().first())
        .ok_or_else(|| String::from("missing sample 0"))?;
    let data_bits: Vec<u32> = sample.data().iter().copied().map(f32::to_bits).collect();
    assert_eq!(
        data_bits,
        [0.0_f32, 0.5, 0.0, -0.5, 0.0, 0.0].map(f32::to_bits)
    );
    assert_eq!(sample.loop_(), SampleLoop::None);
    assert_eq!(sample.volume().to_bits(), 64.0_f64.to_bits());
    assert!(sample.tuning().bit_eq(Tuning::Relative {
        relative_note: 0,
        finetune: 0,
    }));
    assert_eq!(
        pan_of_nibble(0).to_bits(),
        ((8.0_f64 * 255.0) / 256.0).to_bits()
    );
    Ok(())
}

#[test]
fn parse_refusing_no_signature() {
    assert_eq!(parse_mtm(&[0_u8; 200]).err(), Some(MtmError::NotMtm));
}

#[test]
fn parse_refusing_version_2_0() {
    let mut raw = raw_base();
    raw.version = 0x20;
    assert_eq!(
        parse_mtm(&raw_mtm(&raw)).err(),
        Some(MtmError::Refused(MtmRefusal::InvalidHeader {
            field: MtmField::Version,
        }))
    );
}

#[test]
fn parse_refusing_song_of_129_orders() {
    let mut raw = raw_base();
    raw.last_order = 128;
    assert_eq!(
        parse_mtm(&raw_mtm(&raw)).err(),
        Some(MtmError::Refused(MtmRefusal::InvalidHeader {
            field: MtmField::Orders,
        }))
    );
}

#[test]
fn parse_refusing_patterns_of_65_rows() {
    let mut raw = raw_base();
    raw.rows = 65;
    assert_eq!(
        parse_mtm(&raw_mtm(&raw)).err(),
        Some(MtmError::Refused(MtmRefusal::InvalidHeader {
            field: MtmField::Rows,
        }))
    );
}

#[test]
fn parse_refusing_no_channel() {
    let mut raw = raw_base();
    raw.channels = 0;
    assert_eq!(
        parse_mtm(&raw_mtm(&raw)).err(),
        Some(MtmError::Refused(MtmRefusal::InvalidHeader {
            field: MtmField::Channels,
        }))
    );
}

#[test]
fn parse_refusing_33_channels() {
    let mut raw = raw_base();
    raw.channels = 33;
    assert_eq!(
        parse_mtm(&raw_mtm(&raw)).err(),
        Some(MtmError::Refused(MtmRefusal::InvalidHeader {
            field: MtmField::Channels,
        }))
    );
}

#[test]
fn parse_refusing_cut_inside_header() -> Result<(), String> {
    let full = raw_mtm(&raw_base());
    let slice = full
        .get(..40)
        .ok_or_else(|| String::from("raw MTM shorter than 40 bytes"))?;
    assert_eq!(
        parse_mtm(slice).err(),
        Some(MtmError::Refused(MtmRefusal::Truncated {
            what: FilePart::Header,
        }))
    );
    Ok(())
}

#[test]
fn parse_refusing_cut_inside_sample_header() -> Result<(), String> {
    let full = raw_mtm(&raw_base());
    let slice = full
        .get(..80)
        .ok_or_else(|| String::from("raw MTM shorter than 80 bytes"))?;
    let inst_1 = NonZeroU8::new(1).ok_or_else(|| String::from("1 non-zero"))?;
    assert_eq!(
        parse_mtm(slice).err(),
        Some(MtmError::Refused(MtmRefusal::Truncated {
            what: FilePart::Instrument(InstrumentPart(inst_1)),
        }))
    );
    Ok(())
}

#[test]
fn parse_refusing_cut_inside_order_table() -> Result<(), String> {
    let full = raw_mtm(&raw_base());
    let slice = full
        .get(..150)
        .ok_or_else(|| String::from("raw MTM shorter than 150 bytes"))?;
    assert_eq!(
        parse_mtm(slice).err(),
        Some(MtmError::Refused(MtmRefusal::Truncated {
            what: FilePart::OrderTable,
        }))
    );
    Ok(())
}

#[test]
fn parse_refusing_cut_inside_track() -> Result<(), String> {
    let full = raw_mtm(&raw_base());
    let cut_len = 66 + 37 + 128 + 192 + 10;
    let slice = full
        .get(..cut_len)
        .ok_or_else(|| String::from("raw MTM too short for track cut"))?;
    let track_2 = NonZeroU16::new(2).ok_or_else(|| String::from("2 non-zero"))?;
    assert_eq!(
        parse_mtm(slice).err(),
        Some(MtmError::Refused(MtmRefusal::Truncated {
            what: FilePart::Track(TrackPart(track_2)),
        }))
    );
    Ok(())
}

#[test]
fn parse_refusing_cut_inside_pattern_table() -> Result<(), String> {
    let full = raw_mtm(&raw_base());
    let cut_len = 66 + 37 + 128 + 384 + 10;
    let slice = full
        .get(..cut_len)
        .ok_or_else(|| String::from("raw MTM too short for pattern cut"))?;
    assert_eq!(
        parse_mtm(slice).err(),
        Some(MtmError::Refused(MtmRefusal::Truncated {
            what: FilePart::Pattern(PatternPart(0)),
        }))
    );
    Ok(())
}

#[test]
fn parse_door_names_format_of_refused_mtm_and_reads_by_signature() -> Result<(), String> {
    let mut bad = raw_base();
    bad.rows = 65;
    assert_eq!(
        parse_module(&raw_mtm(&bad)).err(),
        Some(ModuleError::Refused(FormatRefusal::Mtm(
            MtmRefusal::InvalidHeader {
                field: MtmField::Rows,
            }
        )))
    );
    let parsed = parse_module(&raw_mtm(&raw_base())).map_err(|err| format!("{err:?}"))?;
    assert_eq!(parsed.module().format(), ModuleFormat::Mtm);
    Ok(())
}

#[test]
fn parse_tracks_are_shared() -> Result<(), String> {
    let mut raw = raw_base();
    raw.patterns = vec![vec![1, 1], vec![2, 1]];
    raw.orders = vec![0, 1];
    raw.last_order = 1;
    let parsed = parse_mtm(&raw_mtm(&raw)).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let module = parsed.module();
    assert_eq!(cell_of(module, 0, 0, 0), [49, 1, 0, 0, 0]);
    assert_eq!(cell_of(module, 0, 0, 1), [49, 1, 0, 0, 0]);
    assert_eq!(cell_of(module, 1, 0, 1), [49, 1, 0, 0, 0]);
    assert_eq!(
        cell_of(module, 1, 1, 0),
        [0, 0, 0, Effect::VolumeSlideWithFine.as_u8(), 0x04]
    );
    Ok(())
}

#[test]
fn parse_pattern_rows_and_empty_tracks() -> Result<(), String> {
    let mut raw = raw_base();
    raw.rows = 32;
    raw.patterns = vec![vec![0, 7]];
    let parsed = parse_mtm(&raw_mtm(&raw)).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let pat0 = parsed
        .module()
        .patterns()
        .first()
        .ok_or_else(|| String::from("missing pattern 0"))?;
    assert_eq!(pat0.rows().get(), 32);
    assert!(pat0.cells().iter().all(|&byte| byte == 0));

    let mut zero_rows = raw_base();
    zero_rows.rows = 0;
    let zero_parsed = parse_mtm(&raw_mtm(&zero_rows)).map_err(|err| format!("{err:?}"))?;
    let zero_pat = zero_parsed
        .module()
        .patterns()
        .first()
        .ok_or_else(|| String::from("missing pattern 0"))?;
    assert_eq!(zero_pat.rows().get(), 64);
    Ok(())
}

#[test]
fn parse_cells_pitch_instrument_axy_and_unplayed_commands() -> Result<(), String> {
    let track: Vec<RawMtmCell> = vec![
        (0, 63, 0x3f, 0x1, 0xf2),
        (1, 1, 0x21, 0xa, 0x1f),
        (2, 0, 0, 0x8, 0x80),
        (3, 0, 0, 0xe, 0x31),
        (4, 0, 0, 0xe, 0x53),
        (5, 0, 0, 0xe, 0x93),
        (6, 0, 0, 0xe, 0xd2),
        (7, 0, 0, 0x4, 0x48),
    ];
    let mut raw = raw_base();
    raw.tracks = vec![track];
    raw.patterns = vec![vec![1]];
    raw.samples = vec![plain_sample(); 63];
    let parsed = parse_mtm(&raw_mtm(&raw)).map_err(|err| format!("{err:?}"))?;
    let module = parsed.module();
    assert_eq!(
        cell_of(module, 0, 0, 0),
        [88, 63, 0, Effect::PortaUpWithFine.as_u8(), 0xf2]
    );
    assert_eq!(
        cell_of(module, 0, 1, 0),
        [26, 0x21, 0, Effect::VolumeSlideWithFine.as_u8(), 0x10]
    );
    for row in [2_usize, 3] {
        assert_eq!(cell_of(module, 0, row, 0), [0, 0, 0, 0, 0], "row {row}");
    }
    assert_eq!(
        cell_of(module, 0, 4, 0)
            .get(3..)
            .map_or_else(Vec::new, <[u8]>::to_vec),
        [Effect::Extended.as_u8(), 0x53]
    );
    assert_eq!(
        cell_of(module, 0, 5, 0)
            .get(3..)
            .map_or_else(Vec::new, <[u8]>::to_vec),
        [Effect::RetrigOnce.as_u8(), 0x93]
    );
    assert_eq!(
        cell_of(module, 0, 6, 0)
            .get(3..)
            .map_or_else(Vec::new, <[u8]>::to_vec),
        [Effect::DelayAsRetrig.as_u8(), 0xd2]
    );
    assert_eq!(
        cell_of(module, 0, 7, 0)
            .get(3..)
            .map_or_else(Vec::new, <[u8]>::to_vec),
        [Effect::VibratoHalfDepth.as_u8(), 0x48]
    );
    assert_eq!(
        parsed.warnings(),
        &[ParseWarning::EffectNotPlayed {
            what: PatternPart(0),
            cells: PatternCellCount::new(2).map_err(|e| e.to_string())?,
        }]
    );
    Ok(())
}

#[test]
fn parse_fxx_multitracker_vs_protracker() -> Result<(), String> {
    let fxx = |rows: &[(u8, u8)]| -> Result<Vec<u8>, String> {
        let mut track_a: Vec<RawMtmCell> = Vec::new();
        let mut track_b: Vec<RawMtmCell> = Vec::new();
        for (index, &(row, parameter)) in rows.iter().enumerate() {
            let cell = (row, 0, 0, 0xf, parameter);
            if index.is_multiple_of(2) {
                track_a.push(cell);
            } else {
                track_b.push(cell);
            }
        }
        let mut raw = raw_base();
        raw.tracks = vec![track_a, track_b];
        raw.patterns = vec![vec![1, 2]];
        let parsed = parse_mtm(&raw_mtm(&raw)).map_err(|err| format!("{err:?}"))?;
        let mut out = Vec::with_capacity(rows.len());
        for (index, &(row, _)) in rows.iter().enumerate() {
            let eff = cell_of(parsed.module(), 0, usize::from(row), index & 1)
                .get(3)
                .copied()
                .ok_or_else(|| String::from("missing cell effect"))?;
            out.push(eff);
        }
        Ok(out)
    };
    assert_eq!(
        fxx(&[(0, 0x06), (1, 0x7d)])?,
        [
            Effect::SpeedTempoResetting.as_u8(),
            Effect::SpeedTempoResetting.as_u8(),
        ]
    );
    assert_eq!(
        fxx(&[(0, 0x06), (0, 0x7d)])?,
        [Effect::SpeedTempo.as_u8(), Effect::SpeedTempo.as_u8()]
    );
    assert_eq!(
        fxx(&[(0, 0x06), (1, 0x03)])?,
        [Effect::SpeedTempo.as_u8(), Effect::SpeedTempo.as_u8()]
    );
    assert_eq!(
        fxx(&[(0, 0x00), (1, 0x7d)])?,
        [
            Effect::SpeedTempoResetting.as_u8(),
            Effect::SpeedTempoResetting.as_u8(),
        ]
    );
    Ok(())
}

#[test]
fn parse_samples_volume_and_loop_warnings() -> Result<(), String> {
    let mut s1 = plain_sample();
    s1.volume = 70;
    s1.loop_start = 0;
    s1.loop_end = 6;
    let mut s2 = plain_sample();
    s2.loop_start = 0;
    s2.loop_end = 20;
    let mut s3 = plain_sample();
    s3.loop_start = 1;
    s3.loop_end = 5;
    let mut raw = raw_base();
    raw.samples = vec![s1, s2, s3];
    let parsed = parse_mtm(&raw_mtm(&raw)).map_err(|err| format!("{err:?}"))?;
    let insts = parsed.module().instruments();
    let first = insts
        .first()
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing sample 1"))?;
    let second = insts
        .get(1)
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing sample 2"))?;
    let third = insts
        .get(2)
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing sample 3"))?;
    assert_eq!(first.volume().to_bits(), 64.0_f64.to_bits());
    assert_eq!(first.loop_(), sample_loop(LoopKind::Forward, 0, 5)?);
    assert_eq!(second.loop_(), sample_loop(LoopKind::Forward, 0, 6)?);
    assert_eq!(third.loop_(), SampleLoop::None);
    assert_eq!(
        parsed.warnings(),
        &[
            ParseWarning::SampleVolumeOutOfRange {
                what: sample_part(1)?,
                volume: OutOfRangeSampleVolume::new(70).map_err(|e| e.to_string())?,
            },
            ParseWarning::SampleLoopOutOfRange {
                what: sample_part(2)?,
                loop_name: LoopName::Loop,
                loop_start: 0,
                loop_length: InvalidSampleLoopLength::new(19).map_err(|e| e.to_string())?,
            },
            ParseWarning::SampleLoopOutOfRange {
                what: sample_part(3)?,
                loop_name: LoopName::Loop,
                loop_start: 1,
                loop_length: InvalidSampleLoopLength::new(3).map_err(|e| e.to_string())?,
            },
        ]
    );
    Ok(())
}

#[test]
fn parse_samples_16bit_finetune_and_tiny_two_byte_sample() -> Result<(), String> {
    let sixteen = RawMtmSample {
        name: String::new(),
        length: 8,
        loop_start: 2,
        loop_end: 9,
        finetune: -11,
        volume: 64,
        attribute: 1,
        data: vec![0x00, 0x80, 0x00, 0xc0, 0x00, 0x80, 0x00, 0x40],
    };
    let mut tiny = plain_sample();
    tiny.length = 2;
    tiny.data = Vec::new();
    let mut raw = raw_base();
    raw.samples = vec![sixteen, tiny, plain_sample()];
    let parsed = parse_mtm(&raw_mtm(&raw)).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let insts = parsed.module().instruments();
    let first = insts
        .first()
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing sample 1"))?;
    let second = insts
        .get(1)
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing sample 2"))?;
    let third = insts
        .get(2)
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing sample 3"))?;
    let first_bits: Vec<u32> = first.data().iter().copied().map(f32::to_bits).collect();
    assert_eq!(first_bits, [0.0_f32, 0.5, 0.0, -0.5].map(f32::to_bits));
    assert_eq!(first.loop_(), sample_loop(LoopKind::Forward, 1, 3)?);
    assert!(first.tuning().bit_eq(Tuning::Relative {
        relative_note: -2,
        finetune: 80,
    }));
    assert_eq!(second.data().len(), 0);
    assert_eq!(third.data().len(), 6);
    Ok(())
}

#[test]
fn parse_instrument_past_samples_and_order_past_patterns() -> Result<(), String> {
    let mut raw = raw_base();
    raw.tracks = vec![vec![(0, 24, 5, 0, 0)]];
    raw.patterns = vec![vec![1]];
    raw.orders = vec![0, 3];
    raw.last_order = 1;
    let parsed = parse_mtm(&raw_mtm(&raw)).map_err(|err| format!("{err:?}"))?;
    assert_eq!(parsed.module().instruments().len(), 5);
    let inst5_len = parsed
        .module()
        .instruments()
        .get(4)
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing instrument 5"))?
        .data()
        .len();
    assert_eq!(inst5_len, 0);
    assert_eq!(
        parsed.warnings(),
        &[ParseWarning::OrderOutOfRange {
            order: OutOfRangeOrderIndex::new(1).map_err(|e| e.to_string())?,
            pattern: 3,
        }]
    );
    Ok(())
}

#[test]
fn parse_truncated_sample_data_and_message_passed_over() -> Result<(), String> {
    let mut raw = raw_base();
    raw.comment_bytes = 40;
    let bytes = raw_mtm(&raw);
    let full_parsed = parse_mtm(&bytes).map_err(|err| format!("{err:?}"))?;
    assert!(full_parsed.warnings().is_empty());
    let cut = bytes
        .get(..bytes.len() - 2)
        .ok_or_else(|| String::from("MTM shorter than 2 bytes"))?;
    let parsed = parse_mtm(cut).map_err(|err| format!("{err:?}"))?;
    let bits: Vec<u32> = parsed
        .module()
        .instruments()
        .first()
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing sample 0"))?
        .data()
        .iter()
        .copied()
        .map(f32::to_bits)
        .collect();
    assert_eq!(bits, [0.0_f32, 0.5, 0.0, -0.5].map(f32::to_bits));
    assert_eq!(
        parsed.warnings(),
        &[ParseWarning::Truncated {
            what: FilePart::Sample(sample_part(1)?),
        }]
    );
    Ok(())
}

macro_rules! mtm_crafted_family_test {
    ($test_name:ident, $family_name:expr) => {
        #[test]
        fn $test_name() -> Result<(), String> {
            let fam = family_by_name($family_name)?;
            let (bytes, module) = written_family(&fam)?;
            let measured = compare_with_libopenmpt(&bytes, &module)?;
            assert_eq!(shortfalls(&fam, &measured), Vec::<String>::new());
            Ok(())
        }
    };
}

mtm_crafted_family_test!(
    crafted_family_volume_slides_and_shared_memory,
    "volume slides and shared memory"
);
mtm_crafted_family_test!(
    crafted_family_fine_volume_and_cut,
    "fine volume slides and the cut"
);
mtm_crafted_family_test!(crafted_family_portamento, "portamento");
mtm_crafted_family_test!(crafted_family_vibrato, "vibrato");
mtm_crafted_family_test!(crafted_family_tone_portamento, "tone portamento");
mtm_crafted_family_test!(
    crafted_family_combined_slides,
    "volume slides of 5xy and 6xy"
);
mtm_crafted_family_test!(crafted_family_arpeggio, "arpeggio");
mtm_crafted_family_test!(crafted_family_tremolo, "tremolo");
mtm_crafted_family_test!(crafted_family_retrigger_and_delay, "retrigger and delay");
mtm_crafted_family_test!(
    crafted_family_notes_without_instrument,
    "notes without an instrument"
);
mtm_crafted_family_test!(crafted_family_sample_offset, "sample offset");
mtm_crafted_family_test!(
    crafted_family_sample_offset_past_loop,
    "sample offset past the loop"
);
mtm_crafted_family_test!(crafted_family_speed, "speed");
mtm_crafted_family_test!(
    crafted_family_speed_and_tempo_multitrackers,
    "speed and tempo, MultiTracker's"
);
mtm_crafted_family_test!(crafted_family_pattern_delay, "pattern delay");
mtm_crafted_family_test!(crafted_family_panning, "panning");
mtm_crafted_family_test!(crafted_family_period_limits, "period limits");
mtm_crafted_family_test!(crafted_family_finetune, "finetune");
mtm_crafted_family_test!(crafted_family_finetune_down, "finetune down");
mtm_crafted_family_test!(
    crafted_family_lasting_finetune_e5x,
    "lasting finetune of E5x"
);

#[test]
fn crafted_mtm_family_census_covers_every_family() -> Result<(), String> {
    assert_eq!(mtm_families()?.len(), 20);
    Ok(())
}

#[test]
fn crafted_rule_witness_commands_lasting_finetune() -> Result<(), String> {
    let witness = family_by_name("lasting finetune of E5x")?;
    let (bytes, module) = written_family(&witness)?;
    assert_ne!(module.rules().commands, CommandsSet::FastTracker);
    let flipped = with_module_parts(&module, |p| p.rules.commands = CommandsSet::FastTracker)?;
    assert!(!shortfalls(&witness, &compare_with_libopenmpt(&bytes, &flipped)?).is_empty());
    Ok(())
}

#[test]
fn crafted_rule_witness_period_limits() -> Result<(), String> {
    let witness = family_by_name("period limits")?;
    let (bytes, module) = written_family(&witness)?;
    assert_ne!(module.rules().period_limits, PeriodLimits::ScreamTracker);
    let flipped = with_module_parts(&module, |p| {
        p.rules.period_limits = PeriodLimits::ScreamTracker
    })?;
    assert!(!shortfalls(&witness, &compare_with_libopenmpt(&bytes, &flipped)?).is_empty());
    Ok(())
}

#[test]
fn crafted_rule_witness_effect_memory_volume_slides() -> Result<(), String> {
    let witness = family_by_name("volume slides and shared memory")?;
    let (bytes, module) = written_family(&witness)?;
    assert_ne!(module.rules().effect_memory, EffectMemory::PerEffect);
    let flipped = with_module_parts(&module, |p| p.rules.effect_memory = EffectMemory::PerEffect)?;
    assert!(!shortfalls(&witness, &compare_with_libopenmpt(&bytes, &flipped)?).is_empty());
    Ok(())
}

#[test]
fn crafted_rule_witness_effect_memory_portamento() -> Result<(), String> {
    let witness = family_by_name("portamento")?;
    let (bytes, module) = written_family(&witness)?;
    assert_ne!(module.rules().effect_memory, EffectMemory::PerEffect);
    let flipped = with_module_parts(&module, |p| p.rules.effect_memory = EffectMemory::PerEffect)?;
    assert!(!shortfalls(&witness, &compare_with_libopenmpt(&bytes, &flipped)?).is_empty());
    Ok(())
}

macro_rules! mtm_command_witness_test {
    ($test_name:ident, $own:expr, $nearest:expr, $family_name:expr) => {
        #[test]
        fn $test_name() -> Result<(), String> {
            let witness = family_by_name($family_name)?;
            let (bytes, module) = written_family(&witness)?;
            let (flipped, cells) = replace_effect(&module, $own, $nearest)?;
            assert!(cells > 0, "premise: the family holds the command");
            assert!(
                !shortfalls(&witness, &compare_with_libopenmpt(&bytes, &flipped)?).is_empty(),
                "expected {:?} played as {:?} to part from libopenmpt on '{}'",
                $own,
                $nearest,
                $family_name
            );
            Ok(())
        }
    };
}

mtm_command_witness_test!(
    crafted_command_witness_vibrato_half_depth,
    Effect::VibratoHalfDepth,
    Effect::Vibrato,
    "vibrato"
);
mtm_command_witness_test!(
    crafted_command_witness_vibrato_half_depth_volume_slide,
    Effect::VibratoHalfDepthVolumeSlide,
    Effect::VibratoVolumeSlideWithFine,
    "volume slides of 5xy and 6xy"
);
mtm_command_witness_test!(
    crafted_command_witness_tone_porta_volume_slide_from_first_tick,
    Effect::TonePortaVolumeSlideFromFirstTick,
    Effect::TonePortaVolumeSlideWithFine,
    "volume slides of 5xy and 6xy"
);
mtm_command_witness_test!(
    crafted_command_witness_retrig_once,
    Effect::RetrigOnce,
    Effect::Extended,
    "retrigger and delay"
);
mtm_command_witness_test!(
    crafted_command_witness_delay_as_retrig,
    Effect::DelayAsRetrig,
    Effect::Extended,
    "retrigger and delay"
);
mtm_command_witness_test!(
    crafted_command_witness_speed_tempo_resetting,
    Effect::SpeedTempoResetting,
    Effect::SpeedTempo,
    "speed and tempo, MultiTracker's"
);

fn check_arpeggio_case(eighths: i8, note_byte: u8, xy: u8) -> Result<(), String> {
    let bytes = arpeggio_song(eighths, note_byte, xy)?;
    let parsed = parse_module(&bytes).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let ours = engine_render(parsed.module(), COMPARE_RATE_F64)?.left;
    let theirs = render_tracker(&bytes, COMPARE_RATE)?.left;
    let tick_at = |tick: usize| -> Result<f64, String> {
        brief_tone_frequency(
            &theirs,
            tick * TICK_FRAMES + 120,
            (tick + 1) * TICK_FRAMES - 120,
            COMPARE_RATE_F64,
        )
    };
    let first = tick_at(6)?;
    let part_x = cents_above(tick_at(7)?, first) - 100.0 * f64::from(xy >> 4);
    let part_y = cents_above(tick_at(8)?, first) - 100.0 * f64::from(xy & 15);
    assert!(
        part_x.abs() > MOST_CENTS || part_y.abs() > MOST_CENTS,
        "libopenmpt's steps part from the ratio by {part_x:.3} and {part_y:.3} cents"
    );
    let apart = cents_apart_by_tick(&ours, &theirs, 6, ARPEGGIO_ROWS * 6 - 1, TICK_FRAMES)?;
    let all_close = apart.iter().all(|&cents| cents.abs() < MOST_CENTS);
    assert!(
        all_close,
        "cents apart by tick: {}",
        apart
            .iter()
            .map(|c| format!("{c:.3}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(())
}

#[test]
fn arpeggio_37_on_cs6_finetune_0() -> Result<(), String> {
    check_arpeggio_case(0, note(6, 1), 0x37)
}

#[test]
fn arpeggio_5b_on_a5_finetune_neg5() -> Result<(), String> {
    check_arpeggio_case(-5, note(5, 9), 0x5b)
}

#[test]
fn arpeggio_3c_on_e5_finetune_pos3() -> Result<(), String> {
    check_arpeggio_case(3, note(5, 4), 0x3c)
}

#[test]
fn arpeggio_after_arrived_tone_porta_plays_table_chord() -> Result<(), String> {
    let cells: [CellAt; 7] = [
        (0, 0, note(5, 0), 1, 0, 0, 0),
        (1, 0, note(5, 7), 0, 0, Effect::TonePorta.as_u8(), 0xff),
        (2, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0),
        (3, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0),
        (4, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
        (5, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
        (6, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
    ];
    let HeldTicks { ours, theirs, .. } = held_ticks(&cells, 4, 6)?;
    let theirs_0 = theirs.first().copied().unwrap_or(f64::NAN);
    let theirs_1 = theirs.get(1).copied().unwrap_or(0.0);
    assert!(
        (theirs_0 - 700.0).abs() < 5.0 && theirs_1 > 1_050.0,
        "{}",
        told(&ours, &theirs)
    );
    for (index, &cents) in ours.iter().enumerate() {
        let their = theirs.get(index).copied().unwrap_or(f64::NAN);
        assert!(
            (cents - their).abs() < MOST_TABLE_CENTS,
            "engine/libopenmpt by tick: {}",
            told(&ours, &theirs)
        );
    }
    Ok(())
}

#[test]
fn arpeggio_after_pitch_slide_steps_400_and_700_cents_above_slid_pitch() -> Result<(), String> {
    let cells: [CellAt; 6] = [
        (0, 0, note(5, 0), 1, 0, 0, 0),
        (1, 0, 0, 0, 0, Effect::PortaDownWithFine.as_u8(), 0x10),
        (2, 0, 0, 0, 0, Effect::PortaDownWithFine.as_u8(), 0x10),
        (5, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
        (6, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
        (8, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
    ];
    let HeldTicks {
        ours,
        openmpt,
        theirs,
    } = held_ticks(&cells, 4, 8)?;
    let slid = ours.get(3).copied().unwrap_or(f64::NAN);
    let theirs_3 = theirs.get(3).copied().unwrap_or(f64::NAN);
    let ours_18 = ours.get(18).copied().unwrap_or(f64::NAN);
    let theirs_18 = theirs.get(18).copied().unwrap_or(f64::NAN);
    assert!(
        slid < -500.0 && (slid - theirs_3).abs() < 1.0 && (ours_18 - theirs_18).abs() < 1.0,
        "{}",
        told(&ours, &theirs)
    );
    let theirs_6 = theirs.get(6).copied().unwrap_or(f64::NAN);
    let theirs_7 = theirs.get(7).copied().unwrap_or(f64::NAN);
    assert!(
        theirs_6.abs() < 5.0 && (theirs_7 - 404.0).abs() < 5.0,
        "libopenmpt's arpeggio rows: {}",
        told(&ours, &theirs)
    );
    const STEPS: [f64; 3] = [0.0, 400.0, 700.0];
    let row = ours
        .get(6..18)
        .ok_or_else(|| String::from("ours shorter than 18 ticks"))?;
    for (index, &cents) in row.iter().enumerate() {
        let step = STEPS.get(index % 3).copied().unwrap_or(f64::NAN);
        assert!(
            (cents - slid - step).abs() < 1.0,
            "engine's arpeggio tick {index}: {cents:.1}, the slid pitch {slid:.1}: {}",
            told(&ours, &theirs)
        );
    }
    for (index, &cents) in openmpt.iter().enumerate() {
        let their = theirs.get(index).copied().unwrap_or(f64::NAN);
        assert!(
            (cents - their).abs() < 1.0,
            "openmpt tick {index}: {}",
            told(&openmpt, &theirs)
        );
    }
    Ok(())
}

#[test]
fn porta_stopped_mtm_note_beside_tone_porta_on_ended_sample_stays_silent() -> Result<(), String> {
    let cells: [CellAt; 3] = [
        (0, 0, note(4, 0), 1, 0, 0, 0),
        (8, 0, note(4, 2), 1, 0, Effect::TonePorta.as_u8(), 0x08),
        (15, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
    ];
    let module = mtm_song_of(MtmSong {
        patterns: vec![pattern_of(64, 1, &cells)?],
        orders: vec![0],
        instruments: vec![mtm_instrument_of("", &short_square_wave(), false, 0)?],
        pans: vec![7],
    })?;
    let bytes = write_mtm(&module)?;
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

fn check_table_finetune(eighths: i8) -> Result<(), String> {
    let notes = table_notes();
    let cells: Vec<CellAt> = notes
        .iter()
        .enumerate()
        .map(|(index, &each)| {
            (
                low_u16_usize(index * TABLE_ROWS_A_NOTE),
                0,
                each,
                1,
                0,
                0,
                0,
            )
        })
        .collect();
    let bytes = table_song_of(&cells, eighths)?;
    let (ours, theirs) = table_pitches(&bytes, notes.len())?;
    let parted = notes
        .iter()
        .enumerate()
        .filter(|&(index, &each)| {
            let their = theirs.get(index).copied().unwrap_or(0.0);
            cents_above(their, exact_frequency(each, eighths)).abs() > MOST_CENTS
        })
        .count();
    assert!(
        parted >= notes.len() / 2,
        "libopenmpt parts from the exact period on {parted} of {} notes",
        notes.len()
    );
    let apart: Vec<f64> = theirs
        .iter()
        .enumerate()
        .map(|(index, &pitch)| cents_above(pitch, ours.get(index).copied().unwrap_or(0.0)))
        .collect();
    assert!(
        apart.iter().all(|&cents| cents.abs() < MOST_CENTS),
        "cents apart: {}",
        apart
            .iter()
            .map(|c| format!("{c:.3}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(())
}

macro_rules! mtm_table_finetune_test {
    ($test_name:ident, $eighths:expr) => {
        #[test]
        fn $test_name() -> Result<(), String> {
            check_table_finetune($eighths)
        }
    };
}

mtm_table_finetune_test!(table_finetune_m8, -8);
mtm_table_finetune_test!(table_finetune_m7, -7);
mtm_table_finetune_test!(table_finetune_m6, -6);
mtm_table_finetune_test!(table_finetune_m5, -5);
mtm_table_finetune_test!(table_finetune_m4, -4);
mtm_table_finetune_test!(table_finetune_m3, -3);
mtm_table_finetune_test!(table_finetune_m2, -2);
mtm_table_finetune_test!(table_finetune_m1, -1);
mtm_table_finetune_test!(table_finetune_0, 0);
mtm_table_finetune_test!(table_finetune_p1, 1);
mtm_table_finetune_test!(table_finetune_p2, 2);
mtm_table_finetune_test!(table_finetune_p3, 3);
mtm_table_finetune_test!(table_finetune_p4, 4);
mtm_table_finetune_test!(table_finetune_p5, 5);
mtm_table_finetune_test!(table_finetune_p6, 6);
mtm_table_finetune_test!(table_finetune_p7, 7);

#[test]
fn table_past_end_b4_with_e58_and_e5f() -> Result<(), String> {
    let b4 = note(4, 11);
    let c5 = note(5, 0);
    let finetune_of = |x: u8| (Extended::Finetune.as_u8() << 4) | x;
    let cells: [CellAt; 4] = [
        (0, 0, b4, 1, 0, Effect::Extended.as_u8(), finetune_of(8)),
        (8, 0, b4, 1, 0, Effect::Extended.as_u8(), finetune_of(15)),
        (16, 0, c5, 1, 0, Effect::Extended.as_u8(), finetune_of(0)),
        (24, 0, c5, 1, 0, Effect::Extended.as_u8(), finetune_of(7)),
    ];
    let bytes = table_song_of(&cells, 0)?;
    let (ours, theirs) = table_pitches(&bytes, cells.len())?;
    let [b_of_8, b_of_15, c_of_0, c_of_7] =
        <[f64; 4]>::try_from(ours).map_err(|_| String::from("expected 4 pitches from engine"))?;
    let [their_b_of_8, their_b_of_15, their_c_of_0, their_c_of_7] = <[f64; 4]>::try_from(theirs)
        .map_err(|_| String::from("expected 4 pitches from libopenmpt"))?;

    assert!(
        cents_above(b_of_8, their_c_of_0).abs() < MOST_CENTS,
        "B-4 E58 is {:.3} cents from libopenmpt's C-5 E50",
        cents_above(b_of_8, their_c_of_0)
    );
    assert!(
        cents_above(b_of_15, their_c_of_7).abs() < MOST_CENTS,
        "B-4 E5F is {:.3} cents from libopenmpt's C-5 E57",
        cents_above(b_of_15, their_c_of_7)
    );
    assert!(
        cents_above(their_b_of_8, their_b_of_15).abs() < MOST_CENTS,
        "libopenmpt's two Bs are {:.3} cents apart",
        cents_above(their_b_of_15, their_b_of_8)
    );
    assert!(
        cents_above(b_of_8, their_b_of_8) > 1.0,
        "the engine's B-4 E58 is {:.3} cents above libopenmpt's",
        cents_above(b_of_8, their_b_of_8)
    );
    assert!(
        cents_above(c_of_0, their_c_of_0).abs() < MOST_CENTS
            && cents_above(c_of_7, their_c_of_7).abs() < MOST_CENTS
    );
    Ok(())
}
