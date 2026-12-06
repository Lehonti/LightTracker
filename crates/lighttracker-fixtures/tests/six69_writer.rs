#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use lighttracker_engine::{CELL_BYTES, CellField, Effect, Module, Pattern, Tempo, parse_six69};
use lighttracker_fixtures::charsets::{Charset, printable};
use lighttracker_fixtures::commands::{SIX69_COMMAND_NONE, SIX69_LETTERS, six69_command_of_byte};
use lighttracker_fixtures::primitives::{XorShift32, low_u8_usize};
use lighttracker_fixtures::six69_writer::{
    SIX69_CHANNELS, SIX69_ORDER_MARKER, SIX69_PATTERN_ROWS, SIX69_SAMPLE_NAME_BYTES,
    SIX69_TITLE_BYTES, Six69Cell, Six69File, Six69Magic, Six69Pattern, Six69Sample, command,
    command_cell, lay_out_six69, note_cell, volume_cell, write_six69,
};
use lighttracker_fixtures::song::{first_module_difference, with_module_parts};

const SEED: u32 = 2026_1114;
const RUNS: usize = 200;

fn make_text(rng: &mut XorShift32, alphabet: &[char], max_len: usize) -> String {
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

fn make_sample(rng: &mut XorShift32, alphabet: &[char]) -> Six69Sample {
    let length = rng.next_usize(41);
    let name = make_text(rng, alphabet, SIX69_SAMPLE_NAME_BYTES);
    let mut frames = Vec::with_capacity(length);
    for _ in 0..length {
        frames.push(low_u8_usize(rng.next_usize(256)));
    }
    let (loop_start, loop_end) = if length == 0 || rng.next_bool() {
        (0_u32, 0_u32)
    } else {
        let start = rng.next_usize(length);
        let end = start + 1 + rng.next_usize(length - start);
        (
            u32::try_from(start).unwrap_or(0),
            u32::try_from(end).unwrap_or(0),
        )
    };
    Six69Sample {
        name,
        frames,
        loop_start,
        loop_end,
    }
}

fn make_command_byte(rng: &mut XorShift32) -> u8 {
    let idx = rng.next_usize(SIX69_LETTERS.len());
    let letter = SIX69_LETTERS.get(idx).copied().unwrap_or('A');
    let x = if letter == 'G' {
        low_u8_usize(rng.next_usize(2))
    } else {
        low_u8_usize(rng.next_usize(16))
    };
    command(letter, x)
}

fn make_cell(rng: &mut XorShift32) -> Six69Cell {
    let at = rng.next_usize(SIX69_PATTERN_ROWS * SIX69_CHANNELS);
    let row = low_u8_usize(at / SIX69_CHANNELS);
    let channel = low_u8_usize(at % SIX69_CHANNELS);
    let kind = rng.next_bounded(3);
    let cmd = if rng.next_bool() {
        SIX69_COMMAND_NONE
    } else {
        make_command_byte(rng)
    };
    if kind == 0 {
        let (note, sample) = loop {
            let n = low_u8_usize(rng.next_usize(64));
            let s = 1 + low_u8_usize(rng.next_usize(64));
            if ((n << 2) | ((s - 1) >> 4)) < 0xfe {
                break (n, s);
            }
        };
        let volume = low_u8_usize(rng.next_usize(16));
        note_cell(row, channel, note, sample, volume, cmd)
    } else if kind == 1 {
        let volume = low_u8_usize(rng.next_usize(16));
        volume_cell(row, channel, volume, cmd)
    } else {
        let eff = if cmd == SIX69_COMMAND_NONE {
            command('A', 1)
        } else {
            cmd
        };
        command_cell(row, channel, eff)
    }
}

fn make_file(rng: &mut XorShift32, alphabet: &[char], taken_row: &[Six69Cell]) -> Six69File {
    let pattern_count = 1 + rng.next_usize(3);
    let magic = if rng.next_bool() {
        Six69Magic::Composer
    } else {
        Six69Magic::Unis
    };
    let title = make_text(rng, alphabet, SIX69_TITLE_BYTES);
    let sample_count = rng.next_usize(5);
    let mut samples = Vec::with_capacity(sample_count);
    for _ in 0..sample_count {
        samples.push(make_sample(rng, alphabet));
    }

    let mut patterns = Vec::with_capacity(pattern_count);
    for _ in 0..pattern_count {
        let cells = if rng.next_bool() {
            let count = rng.next_usize(41);
            let mut list = Vec::with_capacity(count);
            for _ in 0..count {
                list.push(make_cell(rng));
            }
            list
        } else {
            let count = rng.next_usize(11);
            let mut list = taken_row.to_vec();
            for _ in 0..count {
                let c = make_cell(rng);
                if c.row != 0 {
                    list.push(c);
                }
            }
            list
        };
        let speed = 1 + low_u8_usize(rng.next_usize(15));
        let break_row = if rng.next_bool() {
            63
        } else {
            low_u8_usize(rng.next_usize(64))
        };
        patterns.push(Six69Pattern {
            cells,
            speed,
            break_row,
        });
    }

    let order_len = 1 + rng.next_usize(40);
    let mut orders = Vec::with_capacity(order_len);
    orders.push(low_u8_usize(rng.next_usize(pattern_count)));
    for _ in 1..order_len {
        if rng.next_bool() {
            orders.push(SIX69_ORDER_MARKER);
        } else {
            orders.push(low_u8_usize(rng.next_usize(pattern_count)));
        }
    }

    Six69File {
        magic,
        title,
        samples,
        patterns,
        orders,
        restart: 0,
    }
}

fn bump(cases: &mut BTreeMap<String, usize>, name: impl Into<String>) {
    *cases.entry(name.into()).or_insert(0) += 1;
}

fn census(source: &Six69File, module: &Module, cases: &mut BTreeMap<String, usize>) {
    bump(cases, module.tracker());
    for sample in &source.samples {
        bump(
            cases,
            if sample.loop_end == 0 {
                "a sample played once"
            } else {
                "a looping sample"
            },
        );
    }
    if source.orders.contains(&SIX69_ORDER_MARKER) {
        bump(cases, "a marker in the order list");
    }
    for pattern in module.patterns() {
        if usize::from(pattern.rows().get()) < SIX69_PATTERN_ROWS {
            bump(cases, "a break");
        }
        for (cell_idx, chunk) in pattern.cells().chunks_exact(CELL_BYTES).enumerate() {
            let at = cell_idx * CELL_BYTES;
            let [note, _, volume, effect, _] = *chunk else {
                continue;
            };
            if note != 0 {
                bump(cases, "a note");
            }
            if note == 0 && volume != 0 {
                bump(cases, "a volume alone");
            }
            if effect == Effect::SetSpeed.as_u8() && at >= SIX69_CHANNELS * CELL_BYTES {
                bump(cases, "a speed past the first row");
            }
            if let Some(&letter) = SIX69_LETTERS
                .iter()
                .find(|&&ch| six69_command_of_byte(command(ch, 0)).0.as_u8() == effect)
            {
                bump(cases, format!("command {letter}"));
            }
        }
    }
}

#[test]
fn generated_669_reads_without_warning_and_round_trips_through_write_six69() -> Result<(), String> {
    let alphabet = printable(Charset::Cp437);
    let taken_row: Vec<Six69Cell> = (0..SIX69_CHANNELS)
        .map(|channel| command_cell(0, low_u8_usize(channel), command('D', 0)))
        .collect();
    let mut rng = XorShift32::new(SEED);
    let mut cases = BTreeMap::new();

    for run in 0..RUNS {
        let generated = make_file(&mut rng, &alphabet, &taken_row);
        let read = parse_six69(&lay_out_six69(&generated))
            .map_err(|err| format!("run {run} refused: {err:?}"))?;
        assert!(
            read.warnings().is_empty(),
            "run {run} produced warnings: {:?}",
            read.warnings()
        );
        census(&generated, read.module(), &mut cases);
        let written = write_six69(read.module())?;
        let again = parse_six69(&written)
            .map_err(|err| format!("run {run} written file refused: {err:?}"))?;
        assert_eq!(
            first_module_difference(again.module(), read.module()),
            None,
            "run {run} round-trip mismatch"
        );
    }

    let mut required: Vec<String> = [
        "Composer 669",
        "UNIS 669",
        "a sample played once",
        "a looping sample",
        "a marker in the order list",
        "a break",
        "a note",
        "a volume alone",
        "a speed past the first row",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    for letter in SIX69_LETTERS {
        required.push(format!("command {letter}"));
    }
    for name in required {
        assert!(
            cases.get(&name).copied().unwrap_or(0) > 0,
            "the generator never produced {name}"
        );
    }
    Ok(())
}

#[test]
fn module_no_669_holds_is_refused_naming_first_differing_field() -> Result<(), String> {
    let base_bytes = lay_out_six69(&Six69File {
        magic: Six69Magic::Composer,
        title: String::new(),
        samples: Vec::new(),
        patterns: vec![Six69Pattern {
            cells: vec![note_cell(1, 0, 24, 1, 15, SIX69_COMMAND_NONE)],
            speed: 4,
            break_row: 63,
        }],
        orders: vec![0],
        restart: 0,
    });
    let read = parse_six69(&base_bytes).map_err(|err| format!("base module refused: {err:?}"))?;
    let module = read.module().clone();
    let _ = write_six69(&module).map_err(|err| format!("premise: base module writes: {err}"))?;
    let pattern = module
        .patterns()
        .first()
        .ok_or_else(|| String::from("the base module has a pattern"))?;

    let with_cell = |field: CellField, value: u8| -> Result<Module, String> {
        let mut cells = pattern.cells().to_vec();
        let idx = SIX69_CHANNELS * CELL_BYTES + field.offset();
        let slot = cells
            .get_mut(idx)
            .ok_or_else(|| format!("cell offset {idx} out of bounds"))?;
        *slot = value;
        let edited = Pattern::new(pattern.rows(), pattern.channels(), cells.into_boxed_slice())
            .map_err(|e| e.to_string())?;
        with_module_parts(&module, |parts| {
            parts.patterns = Box::new([edited]);
        })
    };

    let tempo_125 = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let other_tempo = with_module_parts(&module, |parts| {
        parts.default_tempo = tempo_125;
    })?;
    let between_volume = with_cell(CellField::Volume, 0x10 + 5)?;
    let st3_command = with_cell(CellField::Effect, Effect::VolumeSlideWithFine.as_u8())?;
    let no_speed = {
        let cells: Vec<u8> = pattern
            .cells()
            .iter()
            .enumerate()
            .map(|(index, &byte)| {
                if index == CellField::Effect.offset() || index == CellField::Parameter.offset() {
                    0
                } else {
                    byte
                }
            })
            .collect();
        let edited = Pattern::new(pattern.rows(), pattern.channels(), cells.into_boxed_slice())
            .map_err(|e| e.to_string())?;
        with_module_parts(&module, |parts| {
            parts.patterns = Box::new([edited]);
        })?
    };

    let vol_field = format!(
        "patterns[0].cells[{}]",
        SIX69_CHANNELS * CELL_BYTES + CellField::Volume.offset()
    );
    let eff_field = format!(
        "patterns[0].cells[{}]",
        SIX69_CHANNELS * CELL_BYTES + CellField::Effect.offset()
    );
    let cases = [
        ("another tempo", other_tempo, String::from("defaultTempo")),
        ("a volume between the levels", between_volume, vol_field),
        (
            "a command of Scream Tracker 3 alone",
            st3_command,
            eff_field,
        ),
        (
            "a pattern of no speed where its first row has room",
            no_speed,
            String::from("patterns[0].cells"),
        ),
    ];

    for (name, refused, field) in cases {
        let Err(err) = write_six69(&refused) else {
            return Err(format!("{name}: expected write_six69 to refuse"));
        };
        assert!(
            err.contains(&field),
            "{name}: expected error naming '{field}', got '{err}'"
        );
    }
    Ok(())
}
