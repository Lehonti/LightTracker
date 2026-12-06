#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::num::NonZeroU8;

use lighttracker_engine::{
    CELL_BYTES, CellField, CommandsSet, Effect, FrequencyModel, LoopKind, Module, ModuleFormat,
    NonEmptyVec, Parsed, VolumeCommand, fast_tracker_rules, parse_ult, volume_command_of,
};
use lighttracker_fixtures::charsets::{Charset, printable};
use lighttracker_fixtures::primitives::{XorShift32, low_u8_usize, low_u16_usize, low_u32_usize};
use lighttracker_fixtures::song::{
    channel_pans_of, first_module_difference, pattern_of, with_module_parts,
};
use lighttracker_fixtures::ult_raw::{
    NO_COMMAND, RawUltFile, RawUltSample, UltChannelPatterns, UltEntry, UltEvent, UltStored,
    raw_ult,
};
use lighttracker_fixtures::ult_song::{UltSong, ult_instrument_of, ult_song_of};
use lighttracker_fixtures::ult_writer::{
    ULT_LAST_VERSION, ULT_PATTERN_ROWS, ULT_SAMPLE_FLAG_16BIT, ULT_SAMPLE_FLAG_LOOP,
    ULT_SAMPLE_FLAG_PINGPONG, write_ult,
};

const SEED: u32 = 20_261_114;
const RUNS: usize = 150;

fn gen_u8(rng: &mut XorShift32, limit: u32) -> u8 {
    u8::try_from(rng.next_bounded(limit)).unwrap_or(0)
}

fn gen_text(rng: &mut XorShift32, alphabet: &[char], max_len: usize) -> String {
    let len = rng.next_usize(max_len + 1);
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        let pick = rng.next_usize(alphabet.len());
        if let Some(&ch) = alphabet.get(pick) {
            out.push(ch);
        }
    }
    out.trim_end().to_owned()
}

fn read_of(file: &RawUltFile) -> Result<Parsed, String> {
    parse_ult(&raw_ult(file)).map_err(|err| format!("a generated file is refused: {err:?}"))
}

fn gen_sample(rng: &mut XorShift32, alphabet: &[char]) -> RawUltSample {
    let sixteen = rng.next_bool();
    let frames = rng.next_usize(41);
    let loop_kind = match rng.next_bounded(3) {
        0 => LoopKind::None,
        1 => LoopKind::Forward,
        _ => LoopKind::PingPong,
    };
    let last = if sixteen { frames / 2 } else { frames };
    let frame_bytes: u32 = if sixteen { 2 } else { 1 };
    let name = gen_text(rng, alphabet, 32);
    let (b0, b1) = if last < 1 {
        (0_u32, 0_u32)
    } else {
        let start = rng.next_usize(last);
        let end = start + 1 + rng.next_usize(last - start);
        (low_u32_usize(start), low_u32_usize(end))
    };
    let volume = gen_u8(rng, 256);
    let rate = low_u16_usize(1 + rng.next_usize(60_000));
    let finetune = low_u16_usize(rng.next_usize(65_536));
    let byte_len = frames * usize::try_from(frame_bytes).unwrap_or(1);
    let mut data = Vec::with_capacity(byte_len);
    for _ in 0..byte_len {
        data.push(gen_u8(rng, 256));
    }
    let looped = loop_kind != LoopKind::None && b1 > b0;
    let flags = (if sixteen { ULT_SAMPLE_FLAG_16BIT } else { 0 })
        | (if looped { ULT_SAMPLE_FLAG_LOOP } else { 0 })
        | (if looped && loop_kind == LoopKind::PingPong {
            ULT_SAMPLE_FLAG_PINGPONG
        } else {
            0
        });
    RawUltSample {
        name,
        loop_start: b0 * frame_bytes,
        loop_end: b1 * frame_bytes,
        frames: low_u32_usize(frames),
        volume,
        flags,
        rate,
        finetune,
        data,
    }
}

fn alone_in(event: UltEvent) -> RawUltFile {
    RawUltFile {
        version: ULT_LAST_VERSION,
        title: String::new(),
        message_lines: 0,
        samples: vec![RawUltSample {
            name: String::new(),
            loop_start: 0,
            loop_end: 0,
            frames: 2,
            volume: 255,
            flags: 0,
            rate: 8363,
            finetune: 0,
            data: vec![0, 64],
        }],
        orders: vec![0],
        channels: 1,
        patterns: 1,
        pans: vec![7],
        events: vec![vec![vec![UltEntry::Single(event)]]],
    }
}

fn gen_stored(rng: &mut XorShift32) -> UltStored {
    if rng.next_bounded(4) == 0 {
        return NO_COMMAND;
    }
    let nibble = gen_u8(rng, 16);
    let parameter = if nibble == 0xe && rng.next_bounded(16) == 0 {
        0xc0
    } else {
        gen_u8(rng, 256)
    };
    (nibble, parameter)
}

fn gen_event(rng: &mut XorShift32, instruments: usize) -> Result<UltEvent, String> {
    let inst_limit = u32::try_from(instruments.saturating_add(3)).unwrap_or(255);
    loop {
        let note = match rng.next_bounded(3) {
            0 => 0,
            1 => 1 + gen_u8(rng, 60),
            _ => 61 + gen_u8(rng, 195),
        };
        let instrument = gen_u8(rng, inst_limit);
        let (first, second) = match rng.next_bounded(20) {
            0 => ((0x9, gen_u8(rng, 0x40)), (0x5, 0x02)),
            1 => ((0x4, 0x00), (0xa, 1 + gen_u8(rng, 0x0f))),
            _ => (gen_stored(rng), gen_stored(rng)),
        };
        let event = (note, instrument, first, second);
        if read_of(&alone_in(event))?.warnings().is_empty() {
            return Ok(event);
        }
    }
}

fn gen_entries(rng: &mut XorShift32, instruments: usize) -> Result<Vec<UltEntry>, String> {
    let run_count = rng.next_usize(11);
    let mut entries = Vec::with_capacity(run_count);
    let mut rows = 0_usize;
    let pattern_rows = usize::from(ULT_PATTERN_ROWS);
    for _ in 0..run_count {
        let count = 1 + gen_u8(rng, 6);
        let counted = rng.next_bool();
        let event = gen_event(rng, instruments)?;
        if rows + usize::from(count) > pattern_rows {
            break;
        }
        if count == 1 && !counted {
            entries.push(UltEntry::Single(event));
        } else {
            entries.push(UltEntry::Repeat(count, event));
        }
        rows += usize::from(count);
    }
    Ok(entries)
}

fn gen_file(rng: &mut XorShift32, alphabet: &[char]) -> Result<RawUltFile, String> {
    let channels = 1 + rng.next_usize(6);
    let patterns = 1 + rng.next_usize(3);
    let sample_count = rng.next_usize(5);
    let samples: Vec<RawUltSample> = (0..sample_count)
        .map(|_| gen_sample(rng, alphabet))
        .collect();
    let title = gen_text(rng, alphabet, 32);
    let message_lines = gen_u8(rng, 3);
    let order_count = 1 + rng.next_usize(24);
    let orders: Vec<u8> = (0..order_count)
        .map(|_| low_u8_usize(rng.next_usize(patterns)))
        .collect();
    let pans: Vec<u8> = (0..channels).map(|_| gen_u8(rng, 16)).collect();
    let mut events: Vec<UltChannelPatterns> = Vec::with_capacity(channels);
    for _ in 0..channels {
        let mut ch_patterns = Vec::with_capacity(patterns);
        for _ in 0..patterns {
            ch_patterns.push(gen_entries(rng, samples.len())?);
        }
        events.push(ch_patterns);
    }
    Ok(RawUltFile {
        version: ULT_LAST_VERSION,
        title,
        message_lines,
        samples,
        orders,
        channels: low_u16_usize(channels),
        patterns: low_u16_usize(patterns),
        pans,
        events,
    })
}

fn count_case(cases: &mut HashMap<String, usize>, name: impl Into<String>) {
    *cases.entry(name.into()).or_insert(0) += 1;
}

fn census(generated: &RawUltFile, module: &Module, cases: &mut HashMap<String, usize>) {
    for ch_patterns in &generated.events {
        for pat_entries in ch_patterns {
            for &entry in pat_entries {
                if let UltEntry::Repeat(count, _) = entry
                    && count > 1
                {
                    count_case(cases, "a run of one cell");
                }
            }
        }
    }
    if generated.message_lines > 0 {
        count_case(cases, "a message");
    }
    for pattern in module.patterns() {
        for cell in pattern.cells().chunks_exact(CELL_BYTES) {
            let played = cell.get(CellField::Note.offset()).copied().unwrap_or(0);
            let instrument = cell
                .get(CellField::Instrument.offset())
                .copied()
                .unwrap_or(0);
            let volume = cell.get(CellField::Volume.offset()).copied().unwrap_or(0);
            let effect = cell.get(CellField::Effect.offset()).copied().unwrap_or(0);
            let parameter = cell
                .get(CellField::Parameter.offset())
                .copied()
                .unwrap_or(0);
            if played != 0 && instrument == 0 {
                count_case(cases, "a note without an instrument");
            }
            if usize::from(instrument) > generated.samples.len() {
                count_case(cases, "an instrument past the samples");
            }
            if effect != 0 || parameter != 0 {
                match Effect::from_byte(effect) {
                    Some(known) => count_case(cases, format!("effect {known:?}")),
                    None => count_case(cases, format!("effect {effect}")),
                }
            }
            let column = volume_command_of(volume, CommandsSet::Extended);
            if let Some(col) = column {
                count_case(cases, format!("volume column {col:?}"));
            }
            if effect == Effect::TonePorta.as_u8() && parameter == 0 && played == 0 {
                count_case(cases, "a tone portamento going on");
            }
            if column.is_some() && (effect != 0 || parameter != 0) {
                count_case(cases, "a cell of both columns");
            }
        }
    }
    for instrument in module.instruments() {
        for sample in instrument.samples() {
            let data = sample.data();
            if data.is_empty() {
                count_case(cases, "an empty sample");
            } else if data
                .iter()
                .any(|&frame| (f64::from(frame) * 128.0).fract().abs() > 0.0)
            {
                count_case(cases, "a sample of 16-bit frames");
            } else {
                count_case(cases, "a sample of 8-bit frames");
            }
            let loop_label = match sample.loop_().kind() {
                LoopKind::None => "a none loop",
                LoopKind::Forward => "a forward loop",
                LoopKind::PingPong => "a pingpong loop",
            };
            count_case(cases, loop_label);
        }
    }
}

fn base_module() -> Result<Module, String> {
    let song = ult_song_of(UltSong {
        patterns: vec![pattern_of(ULT_PATTERN_ROWS, 1, &[(0, 0, 49, 1, 0, 0, 0)])?],
        orders: vec![0],
        instruments: vec![ult_instrument_of(
            "square",
            &[0.5, 0.5, -0.5, -0.5],
            LoopKind::Forward,
            8363.0,
        )?],
        pans: vec![7],
    })?;
    with_module_parts(&song, |parts| {
        parts.title = Box::from("demo");
    })
}

fn with_cell(volume: u8, effect: u8, parameter: u8) -> Result<Module, String> {
    let base = base_module()?;
    let pat = pattern_of(
        ULT_PATTERN_ROWS,
        1,
        &[(0, 0, 49, 1, volume, effect, parameter)],
    )?;
    with_module_parts(&base, |parts| {
        parts.patterns = Box::new([pat]);
    })
}

fn assert_refused(module: &Module, named: &str) -> Result<(), String> {
    match write_ult(module) {
        Ok(_) => Err(format!("expected writeUlt refusal naming {named}")),
        Err(message) => {
            assert!(
                message.starts_with("writeUlt: ") && message.contains(named),
                "unexpected refusal message: {message}"
            );
            Ok(())
        }
    }
}

#[test]
fn write_ult_round_trips_every_generated_file() -> Result<(), String> {
    let alphabet = printable(Charset::Cp437);
    let mut rng = XorShift32::new(SEED);
    let mut cases: HashMap<String, usize> = HashMap::new();
    let mut accepted = 0_usize;
    let mut skipped = 0_usize;
    let max_attempts = RUNS * 20;

    for _ in 0..max_attempts {
        if accepted >= RUNS {
            break;
        }
        let generated = gen_file(&mut rng, &alphabet)?;
        let parsed = read_of(&generated)?;
        if !parsed.warnings().is_empty() {
            skipped += 1;
            continue;
        }
        accepted += 1;
        let module = parsed.module();
        census(&generated, module, &mut cases);
        let written = write_ult(module)?;
        let again = parse_ult(&written).map_err(|err| format!("refused: {err:?}"))?;
        assert!(
            again.warnings().is_empty(),
            "unexpected warnings: {:?}",
            again.warnings()
        );
        assert_eq!(first_module_difference(again.module(), module), None);
    }

    assert_eq!(
        accepted, RUNS,
        "generator did not reach {RUNS} accepted runs"
    );
    assert!(
        skipped <= RUNS / 10,
        "{skipped} generated files skipped for a warning, beside {RUNS} read with none"
    );

    let required_effects = [
        Effect::Arpeggio,
        Effect::PortaUpWithFine,
        Effect::PortaDownWithFine,
        Effect::TonePorta,
        Effect::VibratoLeading,
        Effect::VibratoLeadingVolumeSlide,
        Effect::ExitLoop,
        Effect::TremoloAcrossNotes,
        Effect::SampleOffset,
        Effect::SampleOffsetBy1024,
        Effect::ReverseSampleOffset,
        Effect::VolumeSlideWithFine,
        Effect::SetPan,
        Effect::SetVolumeOf256,
        Effect::PatternBreak,
        Effect::SetSpeed,
        Effect::SetTempo,
        Effect::RetrigFromNote,
        Effect::Extended,
        Effect::ExtendedSt3,
    ];
    let required_columns = [
        VolumeCommand::SetVolume,
        VolumeCommand::SlideUp,
        VolumeCommand::SlideDown,
        VolumeCommand::FineUp,
        VolumeCommand::FineDown,
        VolumeCommand::SetPan64,
        VolumeCommand::TonePorta,
    ];

    let mut required: Vec<String> = vec![
        String::from("a run of one cell"),
        String::from("a message"),
        String::from("a note without an instrument"),
        String::from("an instrument past the samples"),
    ];
    for eff in required_effects {
        required.push(format!("effect {eff:?}"));
    }
    for col in required_columns {
        required.push(format!("volume column {col:?}"));
    }
    required.extend([
        String::from("a tone portamento going on"),
        String::from("a cell of both columns"),
        String::from("an empty sample"),
        String::from("a sample of 8-bit frames"),
        String::from("a sample of 16-bit frames"),
        String::from("a none loop"),
        String::from("a forward loop"),
        String::from("a pingpong loop"),
    ]);

    for name in required {
        assert!(
            cases.get(&name).copied().unwrap_or(0) > 0,
            "the generated modules held {name}"
        );
    }
    Ok(())
}

#[test]
fn write_ult_round_trips_edge_cases_and_30_extra_seeds() -> Result<(), String> {
    let edge_events: [Vec<UltEntry>; 6] = [
        vec![
            UltEntry::Single((25, 1, (0x3, 0x08), NO_COMMAND)),
            UltEntry::Single((0, 0, (0xe, 0x80), NO_COMMAND)),
        ],
        vec![
            UltEntry::Single((25, 1, (0x3, 0x08), NO_COMMAND)),
            UltEntry::Single((0, 0, (0xb, 0x04), (0xe, 0x80))),
            UltEntry::Single((0, 0, NO_COMMAND, NO_COMMAND)),
        ],
        vec![
            UltEntry::Single((25, 1, (0x3, 0x08), NO_COMMAND)),
            UltEntry::Single((0, 0, (0xc, 0xff), (0xe, 0x80))),
            UltEntry::Single((0, 0, (0x3, 0x00), NO_COMMAND)),
        ],
        vec![UltEntry::Single((25, 1, (0x3, 0x10), (0xe, 0x80)))],
        vec![UltEntry::Single((25, 1, (0xc, 0xff), (0xe, 0x80)))],
        vec![UltEntry::Single((25, 1, (0x1, 0x08), (0x3, 0xf0)))],
    ];
    for entries in edge_events {
        let raw = RawUltFile {
            version: ULT_LAST_VERSION,
            title: String::new(),
            message_lines: 0,
            samples: vec![RawUltSample {
                name: String::new(),
                loop_start: 0,
                loop_end: 0,
                frames: 2,
                volume: 255,
                flags: 0,
                rate: 8363,
                finetune: 0,
                data: vec![0, 64],
            }],
            orders: vec![0],
            channels: 1,
            patterns: 1,
            pans: vec![7],
            events: vec![vec![entries]],
        };
        let parsed = read_of(&raw)?;
        assert!(parsed.warnings().is_empty());
        let again =
            parse_ult(&write_ult(parsed.module())?).map_err(|err| format!("refused: {err:?}"))?;
        assert!(again.warnings().is_empty());
        assert_eq!(
            first_module_difference(again.module(), parsed.module()),
            None
        );
    }

    let alphabet = printable(Charset::Cp437);
    for extra_seed in 1_u32..=30 {
        let mut rng = XorShift32::new(extra_seed);
        let mut accepted = 0_usize;
        for _ in 0..400_usize {
            if accepted >= 20 {
                break;
            }
            let generated = gen_file(&mut rng, &alphabet)?;
            let parsed = read_of(&generated)?;
            if !parsed.warnings().is_empty() {
                continue;
            }
            accepted += 1;
            let again = parse_ult(&write_ult(parsed.module())?)
                .map_err(|err| format!("seed {extra_seed} refused: {err:?}"))?;
            assert!(again.warnings().is_empty());
            assert_eq!(
                first_module_difference(again.module(), parsed.module()),
                None
            );
        }
        assert_eq!(accepted, 20, "seed {extra_seed} did not reach 20 runs");
    }
    Ok(())
}

#[test]
fn base_module_writes_cleanly_so_each_refusal_comes_from_its_one_change() -> Result<(), String> {
    let base = base_module()?;
    let bytes = write_ult(&base)?;
    let read = parse_ult(&bytes).map_err(|err| format!("refused: {err:?}"))?;
    assert_eq!(first_module_difference(read.module(), &base), None);
    Ok(())
}

#[test]
fn refuses_another_format() -> Result<(), String> {
    let module = with_module_parts(&base_module()?, |parts| {
        parts.format = ModuleFormat::S3m;
    })?;
    assert_refused(&module, "format")
}

#[test]
fn refuses_fast_tracker_2_rules() -> Result<(), String> {
    let module = with_module_parts(&base_module()?, |parts| {
        parts.rules = fast_tracker_rules(FrequencyModel::Linear);
    })?;
    assert_refused(&module, "rules")
}

#[test]
fn refuses_pan_between_ultratracker_sixteen_steps() -> Result<(), String> {
    let pans = channel_pans_of(&[100.0])?;
    let module = with_module_parts(&base_module()?, |parts| {
        parts.channel_pans = Some(pans);
    })?;
    assert_refused(&module, "channelPans")
}

#[test]
fn refuses_speed_of_its_own() -> Result<(), String> {
    let speed = NonZeroU8::new(3).ok_or_else(|| String::from("3 is non-zero"))?;
    let module = with_module_parts(&base_module()?, |parts| {
        parts.default_speed = speed;
    })?;
    assert_refused(&module, "defaultSpeed")
}

#[test]
fn refuses_end_code_between_two_orders() -> Result<(), String> {
    let orders = NonEmptyVec::try_from_vec(vec![0, 0]).map_err(|err| err.to_string())?;
    let module = with_module_parts(&base_module()?, |parts| {
        parts.orders = orders;
        parts.sequence_ends = Box::new([0]);
    })?;
    assert_refused(&module, "sequenceEnds")
}

#[test]
fn refuses_note_past_b6() -> Result<(), String> {
    let pat = pattern_of(ULT_PATTERN_ROWS, 1, &[(0, 0, 85, 1, 0, 0, 0)])?;
    let module = with_module_parts(&base_module()?, |parts| {
        parts.patterns = Box::new([pat]);
    })?;
    assert_refused(
        &module,
        &format!("patterns[0].cells[{}]", CellField::Note.offset()),
    )
}

#[test]
fn refuses_command_ultratracker_lacks() -> Result<(), String> {
    let module = with_cell(0, Effect::PortaUp.as_u8(), 1)?;
    assert_refused(
        &module,
        &format!("patterns[0].cells[{}]", CellField::Effect.offset()),
    )
}

#[test]
fn refuses_volume_column_pan_between_steps() -> Result<(), String> {
    let module = with_cell(0xb4, 0, 0)?;
    assert_refused(
        &module,
        &format!("patterns[0].cells[{}]", CellField::Volume.offset()),
    )
}

#[test]
fn refuses_volume_column_ultratracker_lacks() -> Result<(), String> {
    let module = with_cell(0xe5, 0, 0)?;
    assert_refused(
        &module,
        &format!("patterns[0].cells[{}]", CellField::Volume.offset()),
    )
}
