#![forbid(unsafe_code)]

use std::collections::HashMap;

use lighttracker_engine::{
    CELL_BYTES, CellField, Effect, KEY_OFF_NOTE, LAST_NOTE, LoopKind, Module, ModuleFormat,
    NonEmptyVec, Parsed, Tempo, parse_stm,
};
use lighttracker_fixtures::charsets::{Charset, printable};
use lighttracker_fixtures::commands::{
    STM_LETTERS, letter_code, stm_command_of_letter, stm_letter_of,
};
use lighttracker_fixtures::primitives::{XorShift32, low_u8_usize, low_u16_usize};
use lighttracker_fixtures::song::{
    channel_pans_of, first_module_difference, pattern_of, with_module_parts,
};
use lighttracker_fixtures::stm_raw::{
    RawStmCell, RawStmFile, RawStmPattern, RawStmSample, raw_stm,
};
use lighttracker_fixtures::stm_song::{StmSong, stm_instrument_of, stm_note, stm_song_of};
use lighttracker_fixtures::stm_writer::{
    STM_CELL_CUT, STM_CELL_EMPTY, STM_CELL_ZERO, STM_NO_LOOP_END, STM_NOTE_CUT, STM_PATTERN_ROWS,
    write_stm,
};

const SEED: u32 = 20_261_114;
const RUNS: usize = 150;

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

fn gen_u8(rng: &mut XorShift32, limit: u32) -> u8 {
    u8::try_from(rng.next_bounded(limit)).unwrap_or(0)
}

fn gen_sample(rng: &mut XorShift32, alphabet: &[char]) -> RawStmSample {
    let length = rng.next_usize(49);
    let volume = if rng.next_bool() {
        0
    } else {
        1 + gen_u8(rng, 64)
    };
    let looped = rng.next_bool();
    let frames = if length < 2 || volume == 0 { 0 } else { length };
    let (loop_start, loop_end) = if looped && frames >= 2 {
        let start = rng.next_usize(frames);
        let end = start + 1 + rng.next_usize(frames - start);
        (low_u16_usize(start), low_u16_usize(end))
    } else {
        (0, STM_NO_LOOP_END)
    };
    let name = gen_text(rng, alphabet, 12);
    let zero = if rng.next_bool() { 0 } else { 46 };
    let rate = u16::try_from(1 + rng.next_bounded(0xffff)).unwrap_or(1);
    let mut data = Vec::with_capacity(length);
    for _ in 0..length {
        data.push(gen_u8(rng, 256));
    }
    RawStmSample {
        name,
        zero,
        length: low_u16_usize(length),
        loop_start,
        loop_end,
        volume,
        rate,
        data,
        paragraph: None,
    }
}

fn gen_note_byte(rng: &mut XorShift32) -> u8 {
    match rng.next_bounded(3) {
        0 => loop {
            let octave = gen_u8(rng, 6);
            let semitone = gen_u8(rng, 16);
            if stm_note(octave, semitone) <= LAST_NOTE {
                break (octave << 4) | semitone;
            }
        },
        1 => 0x60 + gen_u8(rng, u32::from(STM_CELL_ZERO - 0x60)),
        _ => {
            if rng.next_bool() {
                STM_NOTE_CUT
            } else {
                0xff
            }
        }
    }
}

fn gen_cell(rng: &mut XorShift32) -> RawStmCell {
    if rng.next_bounded(4) == 0 {
        let code = match rng.next_bounded(3) {
            0 => STM_CELL_EMPTY,
            1 => STM_CELL_CUT,
            _ => STM_CELL_ZERO,
        };
        return vec![code];
    }
    let note = gen_note_byte(rng);
    let instrument = gen_u8(rng, 32);
    let volume = match rng.next_bounded(3) {
        0 => gen_u8(rng, 65),
        1 => 65,
        _ => 66 + gen_u8(rng, 62),
    };
    let code = gen_u8(rng, 16);
    let parameter = if rng.next_bool() { 0 } else { gen_u8(rng, 256) };
    vec![
        note,
        (instrument << 3) | (volume & 7),
        ((volume >> 3) << 4) | code,
        parameter,
    ]
}

fn gen_pattern(rng: &mut XorShift32) -> RawStmPattern {
    let total_cells = usize::from(STM_PATTERN_ROWS) * 4;
    let mut cells: RawStmPattern = vec![vec![STM_CELL_EMPTY]; total_cells];
    let placed = rng.next_usize(41);
    for _ in 0..placed {
        let at = rng.next_usize(total_cells);
        let cell = gen_cell(rng);
        if let Some(slot) = cells.get_mut(at) {
            *slot = cell;
        }
    }
    cells
}

fn gen_file(rng: &mut XorShift32, alphabet: &[char]) -> RawStmFile {
    let pattern_count = 1 + rng.next_usize(3);
    let title = gen_text(rng, alphabet, 20);
    let tempo = if rng.next_bool() {
        0
    } else {
        0x10 + gen_u8(rng, 0xf0)
    };
    let global_volume = gen_u8(rng, 65);
    let sample_count = rng.next_usize(7);
    let samples = (0..sample_count)
        .map(|_| gen_sample(rng, alphabet))
        .collect();
    let order_count = 1 + rng.next_usize(24);
    let orders = (0..order_count)
        .map(|_| low_u8_usize(rng.next_usize(pattern_count)))
        .collect();
    let patterns = (0..pattern_count).map(|_| gen_pattern(rng)).collect();
    RawStmFile {
        title,
        tracker: String::from("!Scream!"),
        eof: 0x1a,
        file_type: 2,
        major: 2,
        minor: 21,
        tempo,
        global_volume,
        samples,
        orders,
        patterns,
    }
}

fn read_of(file: &RawStmFile) -> Result<Parsed, String> {
    parse_stm(&raw_stm(file)).map_err(|err| format!("a generated file is refused: {err:?}"))
}

fn count_case(cases: &mut HashMap<String, usize>, name: impl Into<String>) {
    *cases.entry(name.into()).or_insert(0) += 1;
}

fn census(generated: &RawStmFile, module: &Module, cases: &mut HashMap<String, usize>) {
    if generated.tempo == 0 {
        count_case(cases, "a tempo byte of 0");
    }
    for cells in &generated.patterns {
        for stored in cells {
            if stored.first().copied() == Some(STM_CELL_ZERO) {
                count_case(cases, "a zero cell");
            }
            if stored.len() == 4
                && stored
                    .first()
                    .copied()
                    .is_some_and(|byte| byte < 0x60 && (byte & 15) > 11)
            {
                count_case(cases, "a semitone past B");
            }
        }
    }
    for each in module.patterns() {
        for cell in each.cells().chunks_exact(CELL_BYTES) {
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
            if played == KEY_OFF_NOTE {
                count_case(cases, "a note cut");
            }
            if played != 0 && played != KEY_OFF_NOTE && instrument == 0 {
                count_case(cases, "a note without an instrument");
            }
            if volume != 0 {
                count_case(cases, "a volume");
            }
            if let Some(letter) = stm_letter_of(effect) {
                if effect != 0 || parameter != 0 {
                    count_case(cases, format!("letter {letter}"));
                }
                if parameter == 0 {
                    count_case(cases, format!("letter {letter} of 00"));
                }
            }
        }
    }
    for (index, instrument) in module.instruments().iter().enumerate() {
        for sample in instrument.samples() {
            if let Some(stated) = generated.samples.get(index)
                && stated.volume == 0
                && stated.length >= 2
            {
                count_case(cases, "a sample of volume 0, left unread");
            }
            if !sample.data().is_empty() {
                count_case(cases, "a sample of frames");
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
    let song = stm_song_of(StmSong {
        patterns: vec![pattern_of(
            STM_PATTERN_ROWS,
            4,
            &[(0, 0, stm_note(2, 0), 1, 0, 0, 0)],
        )?],
        orders: vec![0],
        instruments: vec![stm_instrument_of(
            "square",
            &[0.5, 0.5, -0.5, -0.5],
            true,
            8363.0,
        )?],
        tempo: 0x60,
        global_volume: 64,
    })?;
    with_module_parts(&song, |parts| {
        parts.title = Box::from("demo");
    })
}

fn with_cell(volume: u8, effect: u8, parameter: u8) -> Result<Module, String> {
    let base = base_module()?;
    let pat = pattern_of(
        STM_PATTERN_ROWS,
        4,
        &[(0, 0, stm_note(2, 0), 1, volume, effect, parameter)],
    )?;
    with_module_parts(&base, |parts| {
        parts.patterns = Box::new([pat]);
    })
}

fn assert_refused(module: &Module, named: &str) -> Result<(), String> {
    match write_stm(module) {
        Ok(_) => Err(format!("expected writeStm refusal naming {named}")),
        Err(message) => {
            assert!(
                message.starts_with("writeStm: ") && message.contains(named),
                "unexpected refusal message: {message}"
            );
            Ok(())
        }
    }
}

#[test]
fn write_stm_round_trips_every_generated_file() -> Result<(), String> {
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
        let generated = gen_file(&mut rng, &alphabet);
        let parsed = read_of(&generated)?;
        if !parsed.warnings().is_empty() {
            skipped += 1;
            continue;
        }
        accepted += 1;
        let module = parsed.module();
        census(&generated, module, &mut cases);
        let written = write_stm(module)?;
        let again = parse_stm(&written).map_err(|err| format!("refused: {err:?}"))?;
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

    let mut required: Vec<String> = vec![
        String::from("a tempo byte of 0"),
        String::from("a zero cell"),
        String::from("a semitone past B"),
        String::from("a note cut"),
        String::from("a note without an instrument"),
        String::from("a volume"),
    ];
    for letter in STM_LETTERS {
        required.push(format!("letter {letter}"));
    }
    for letter in ['B', 'C', 'I'] {
        required.push(format!("letter {letter} of 00"));
    }
    required.extend([
        String::from("a sample of volume 0, left unread"),
        String::from("a sample of frames"),
        String::from("a none loop"),
        String::from("a forward loop"),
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
fn base_module_writes_cleanly_so_each_refusal_comes_from_its_one_change() -> Result<(), String> {
    let base = base_module()?;
    let bytes = write_stm(&base)?;
    let read = parse_stm(&bytes).map_err(|err| format!("refused: {err:?}"))?;
    assert_eq!(first_module_difference(read.module(), &base), None);
    assert_eq!(
        letter_code('A'),
        1,
        "premise: the letters' codes count from A as 1"
    );
    Ok(())
}

#[test]
fn refuses_another_format() -> Result<(), String> {
    let module = with_module_parts(&base_module()?, |parts| {
        parts.format = ModuleFormat::Mtm;
    })?;
    assert_refused(&module, "format")
}

#[test]
fn refuses_speed_and_tempo_no_tempo_byte_plays() -> Result<(), String> {
    let tempo = Tempo::new(125.0).map_err(|err| err.to_string())?;
    let module = with_module_parts(&base_module()?, |parts| {
        parts.default_tempo = tempo;
    })?;
    assert_refused(&module, "defaultTempo")
}

#[test]
fn refuses_pans_of_its_own() -> Result<(), String> {
    let pans = channel_pans_of(&[0.0, 0.0, 0.0, 0.0])?;
    let module = with_module_parts(&base_module()?, |parts| {
        parts.channel_pans = Some(pans);
    })?;
    assert_refused(&module, "channelPans")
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
fn refuses_volume_column_slide() -> Result<(), String> {
    let module = with_cell(0x61, 0, 0)?;
    assert_refused(
        &module,
        &format!("patterns[0].cells[{}]", CellField::Volume.offset()),
    )
}

#[test]
fn refuses_command_scream_tracker_2_lacks() -> Result<(), String> {
    let module = with_cell(0, Effect::PortaUp.as_u8(), 1)?;
    assert_refused(
        &module,
        &format!("patterns[0].cells[{}]", CellField::Effect.offset()),
    )
}

#[test]
fn refuses_letter_of_00_that_plays_nothing() -> Result<(), String> {
    let cmd_e = stm_command_of_letter('E')
        .ok_or_else(|| String::from("STM letter E must map to an effect"))?;
    let module = with_cell(0, cmd_e.as_u8(), 0)?;
    assert_refused(
        &module,
        &format!("patterns[0].cells[{}]", CellField::Effect.offset()),
    )
}
