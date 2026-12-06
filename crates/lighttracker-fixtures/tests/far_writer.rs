#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use lighttracker_engine::{
    CELL_BYTES, CellField, ChannelPan, Effect, Module, Pattern, Tempo, parse_far,
};
use lighttracker_fixtures::charsets::{Charset, printable};
use lighttracker_fixtures::commands::{FAR_DIGITS, far_byte_of};
use lighttracker_fixtures::far_writer::{
    FAR_CHANNELS, FAR_ORDER_MARKER, FAR_SAMPLE_NAME_BYTES, FAR_TITLE_BYTES, FarCell, FarFile,
    FarFrames, FarLoop, FarPattern, FarSample, effect, effect_cell, lay_out_far, note_cell,
    write_far,
};
use lighttracker_fixtures::primitives::{XorShift32, low_u8_usize, low_u16_usize, low_u32_usize};
use lighttracker_fixtures::song::{first_module_difference, with_module_parts};

const SEED: u32 = 2026_1114;
const RUNS: usize = 200;

const ALL_EFFECT_DIGITS: [char; 15] = [
    '1', '2', '3', '4', '5', '6', '7', '8', '9', 'A', 'B', 'C', 'D', 'E', 'F',
];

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

fn make_sample(rng: &mut XorShift32, alphabet: &[char]) -> Option<FarSample> {
    if rng.next_bool() {
        return None;
    }
    let is_16_bit = rng.next_bool();
    let length = rng.next_usize(41);
    let name = make_text(rng, alphabet, FAR_SAMPLE_NAME_BYTES);
    let frames = if is_16_bit {
        let mut levels = Vec::with_capacity(length);
        for _ in 0..length {
            let raw = low_u16_usize(rng.next_usize(65_536));
            levels.push(i16::from_le_bytes(raw.to_le_bytes()));
        }
        FarFrames::I16(levels)
    } else {
        let mut levels = Vec::with_capacity(length);
        for _ in 0..length {
            let raw = low_u8_usize(rng.next_usize(256));
            levels.push(i8::from_le_bytes([raw]));
        }
        FarFrames::I8(levels)
    };
    let volume = low_u8_usize(rng.next_usize(17));
    let loop_ = if length == 0 || rng.next_bool() {
        None
    } else {
        let start = rng.next_usize(length);
        let end = start + 1 + rng.next_usize(length - start);
        Some(FarLoop {
            start: low_u32_usize(start),
            end: low_u32_usize(end),
        })
    };
    Some(FarSample {
        name,
        frames,
        volume,
        loop_,
    })
}

fn make_effect_byte(rng: &mut XorShift32) -> u8 {
    if rng.next_bool() {
        return 0;
    }
    let idx = rng.next_usize(ALL_EFFECT_DIGITS.len());
    let digit = ALL_EFFECT_DIGITS.get(idx).copied().unwrap_or('1');
    let x = low_u8_usize(rng.next_usize(16));
    effect(digit, x)
}

fn make_cell_in(rng: &mut XorShift32, rows: u16) -> FarCell {
    let at = rng.next_usize(usize::from(rows) * FAR_CHANNELS);
    let row = low_u16_usize(at / FAR_CHANNELS);
    let channel = low_u8_usize(at % FAR_CHANNELS);
    let note = if rng.next_bool() {
        0
    } else {
        1 + low_u8_usize(rng.next_usize(72))
    };
    let sample = 1 + low_u8_usize(rng.next_usize(64));
    let volume = low_u8_usize(rng.next_usize(17));
    let eff = make_effect_byte(rng);
    if note == 0 {
        effect_cell(row, channel, volume, eff)
    } else {
        note_cell(row, channel, note, sample, volume, eff)
    }
}

fn make_file(rng: &mut XorShift32, alphabet: &[char]) -> FarFile {
    let pattern_count = 1 + rng.next_usize(3);
    let title = make_text(rng, alphabet, FAR_TITLE_BYTES);
    let speed = 1 + low_u8_usize(rng.next_usize(255));
    let mut pans = Vec::with_capacity(FAR_CHANNELS);
    for _ in 0..FAR_CHANNELS {
        pans.push(low_u8_usize(rng.next_usize(16)));
    }
    let channels_on = if rng.next_bool() {
        vec![true; FAR_CHANNELS]
    } else {
        let mut flags = Vec::with_capacity(FAR_CHANNELS);
        for _ in 0..FAR_CHANNELS {
            flags.push(rng.next_bool());
        }
        flags
    };

    let mut patterns = Vec::with_capacity(pattern_count);
    for _ in 0..pattern_count {
        let rows = 1 + low_u16_usize(rng.next_usize(64));
        let cell_count = rng.next_usize(41);
        let mut cells = Vec::with_capacity(cell_count);
        for _ in 0..cell_count {
            cells.push(make_cell_in(rng, rows));
        }
        let break_row = if rng.next_bool() {
            0
        } else {
            low_u8_usize(rng.next_usize(65))
        };
        patterns.push(FarPattern {
            rows,
            cells,
            break_row,
        });
    }

    let order_len = 1 + rng.next_usize(40);
    let mut orders = Vec::with_capacity(order_len);
    orders.push(low_u8_usize(rng.next_usize(pattern_count)));
    for _ in 1..order_len {
        if rng.next_bool() {
            orders.push(FAR_ORDER_MARKER);
        } else {
            orders.push(low_u8_usize(rng.next_usize(pattern_count)));
        }
    }

    let sample_count = rng.next_usize(5);
    let mut samples = Vec::with_capacity(sample_count);
    for _ in 0..sample_count {
        samples.push(make_sample(rng, alphabet));
    }

    FarFile {
        title,
        speed,
        pans,
        channels_on,
        patterns,
        orders,
        restart: 0,
        samples,
    }
}

fn bump(cases: &mut BTreeMap<String, usize>, name: impl Into<String>) {
    *cases.entry(name.into()).or_insert(0) += 1;
}

fn census(source: &FarFile, module: &Module, cases: &mut BTreeMap<String, usize>) {
    if source.channels_on.contains(&false) {
        bump(cases, "a channel turned off");
    }
    if source.orders.contains(&FAR_ORDER_MARKER) {
        bump(cases, "a marker in the order list");
    }
    for sample_opt in &source.samples {
        match sample_opt {
            None => bump(cases, "a place the sample map skips"),
            Some(sample) => {
                bump(
                    cases,
                    if sample.frames.is_16_bit() {
                        "a 16-bit sample"
                    } else {
                        "an 8-bit sample"
                    },
                );
                if sample.loop_.is_some() {
                    bump(cases, "a looping sample");
                }
            }
        }
    }
    for (index, pattern) in module.patterns().iter().enumerate() {
        let source_rows = source.patterns.get(index).map_or(0, |p| p.rows);
        if pattern.rows().get() < source_rows {
            bump(cases, "a break");
        }
        for chunk in pattern.cells().chunks_exact(CELL_BYTES) {
            let [note, _, volume, command, parameter] = *chunk else {
                continue;
            };
            if note != 0 {
                bump(cases, "a note");
            }
            if volume != 0 {
                bump(cases, "a volume");
            }
            if let Some(byte) = far_byte_of(command, parameter)
                && let Some(digit) =
                    char::from_digit(u32::from(byte >> 4), 16).map(|c| c.to_ascii_uppercase())
                && FAR_DIGITS.contains(&digit)
            {
                bump(cases, format!("effect {digit}"));
            }
        }
    }
    for pattern in &source.patterns {
        for cell in &pattern.cells {
            let [_, _, _, eff] = cell.bytes;
            if (eff >> 4) == 0xa {
                bump(cases, "effect A");
            }
        }
    }
}

#[test]
fn generated_far_reads_without_warning_and_round_trips_through_write_far() -> Result<(), String> {
    let alphabet = printable(Charset::Cp437);
    let mut rng = XorShift32::new(SEED);
    let mut cases = BTreeMap::new();

    for run in 0..RUNS {
        let generated = make_file(&mut rng, &alphabet);
        let read = parse_far(&lay_out_far(&generated))
            .map_err(|err| format!("run {run} refused: {err:?}"))?;
        assert!(
            read.warnings().is_empty(),
            "run {run} produced warnings: {:?}",
            read.warnings()
        );
        census(&generated, read.module(), &mut cases);
        let written = write_far(read.module())?;
        let again = parse_far(&written)
            .map_err(|err| format!("run {run} written file refused: {err:?}"))?;
        assert_eq!(
            first_module_difference(again.module(), read.module()),
            None,
            "run {run} round-trip mismatch"
        );
    }

    let mut required: Vec<String> = [
        "a channel turned off",
        "a marker in the order list",
        "a place the sample map skips",
        "a 16-bit sample",
        "an 8-bit sample",
        "a looping sample",
        "a break",
        "a note",
        "a volume",
        "effect A",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    for digit in FAR_DIGITS {
        required.push(format!("effect {digit}"));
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
fn module_no_far_holds_is_refused_naming_first_differing_field() -> Result<(), String> {
    let base_bytes = lay_out_far(&FarFile {
        title: String::new(),
        speed: 4,
        pans: Vec::new(),
        channels_on: Vec::new(),
        patterns: vec![FarPattern {
            rows: 2,
            cells: vec![note_cell(1, 0, 25, 1, 16, 0)],
            break_row: 0,
        }],
        orders: vec![0],
        restart: 0,
        samples: Vec::new(),
    });
    let read = parse_far(&base_bytes).map_err(|err| format!("base module refused: {err:?}"))?;
    let module = read.module().clone();
    let _ = write_far(&module).map_err(|err| format!("premise: base module writes: {err}"))?;
    let pattern = module
        .patterns()
        .first()
        .ok_or_else(|| String::from("the base module has a pattern"))?;

    let with_cell = |field: CellField, value: u8| -> Result<Module, String> {
        let mut cells = pattern.cells().to_vec();
        let idx = FAR_CHANNELS * CELL_BYTES + field.offset();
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

    let pan_100 = ChannelPan::new(100.0).map_err(|e| e.to_string())?;
    let bad_pans: Vec<ChannelPan> = module
        .channel_pans()
        .unwrap_or(&[])
        .iter()
        .enumerate()
        .map(|(ch, &pan)| if ch == 3 { pan_100 } else { pan })
        .collect();
    let bad_pan_module = with_module_parts(&module, |parts| {
        parts.channel_pans = Some(bad_pans.into_boxed_slice());
    })?;

    let tempo_125 = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let other_tempo = with_module_parts(&module, |parts| {
        parts.default_tempo = tempo_125;
    })?;
    let bad_volume = with_cell(CellField::Volume, 0x10 + 5)?;
    let st3_command = with_cell(CellField::Effect, Effect::Tremor.as_u8())?;

    let vol_field = format!(
        "patterns[0].cells[{}]",
        FAR_CHANNELS * CELL_BYTES + CellField::Volume.offset()
    );
    let eff_field = format!(
        "patterns[0].cells[{}]",
        FAR_CHANNELS * CELL_BYTES + CellField::Effect.offset()
    );
    let cases = [
        (
            "a pan between the sixteenths",
            bad_pan_module,
            String::from("channelPans"),
        ),
        ("another tempo", other_tempo, String::from("defaultTempo")),
        ("a volume no FAR level or slide sets", bad_volume, vol_field),
        (
            "a command of Scream Tracker 3 alone",
            st3_command,
            eff_field,
        ),
    ];

    for (name, refused, field) in cases {
        let Err(err) = write_far(&refused) else {
            return Err(format!("{name}: expected write_far to refuse"));
        };
        assert!(
            err.contains(&field),
            "{name}: expected error naming '{field}', got '{err}'"
        );
    }
    Ok(())
}
