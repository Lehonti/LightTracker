use lighttracker_engine::{
    CELL_BYTES, CellField, Effect, MIDDLE_C_RATE, Module, Pattern, Sample, parse_six69,
};

use crate::charsets::{Charset, encode_text};
use crate::commands::{SIX69_COMMAND_NONE, six69_byte_of, six69_volume_of};
use crate::primitives::{low_u8_usize, low_u32_usize, round_u8_wrap};
use crate::song::verify_written_module;

pub const SIX69_MAGIC_COMPOSER: [u8; 2] = *b"if";
pub const SIX69_MAGIC_UNIS: [u8; 2] = *b"JN";
pub const SIX69_HEADER_BYTES: usize = 497;
/// 108-byte message; first 36 bytes are the title.
pub const SIX69_AT_MESSAGE: usize = 2;
pub const SIX69_AT_SAMPLES: usize = 110;
pub const SIX69_AT_PATTERNS: usize = 111;
pub const SIX69_AT_RESTART: usize = 112;
pub const SIX69_AT_ORDERS: usize = 113;
pub const SIX69_AT_TEMPOS: usize = 241;
pub const SIX69_AT_BREAKS: usize = 369;
pub const SIX69_MESSAGE_BYTES: usize = 108;
pub const SIX69_TITLE_BYTES: usize = 36;
pub const SIX69_LIST_ENTRIES: usize = 128;
pub const SIX69_MOST_SAMPLES: usize = 64;
pub const SIX69_MOST_PATTERNS: usize = 128;
pub const SIX69_ORDER_END: u8 = 0xff;
pub const SIX69_ORDER_MARKER: u8 = 0xfe;
pub const SIX69_SAMPLE_HEADER_BYTES: usize = 25;
pub const SIX69_SAMPLE_NAME_BYTES: usize = 13;
pub const SIX69_SAMPLE_AT_LENGTH: usize = 13;
pub const SIX69_SAMPLE_AT_LOOP_START: usize = 17;
pub const SIX69_SAMPLE_AT_LOOP_END: usize = 21;
pub const SIX69_CHANNELS: usize = 8;
pub const SIX69_PATTERN_ROWS: usize = 64;
pub const SIX69_FILE_CELL_BYTES: usize = 3;
pub const SIX69_PATTERN_BYTES: usize = SIX69_PATTERN_ROWS * SIX69_CHANNELS * SIX69_FILE_CELL_BYTES;
pub const SIX69_VOLUME_ONLY: u8 = 0xfe;
pub const SIX69_NOTE_NONE: u8 = 0xff;
/// Added to 669 note (`0..=63`) -> engine note (`25..=88`).
pub const SIX69_NOTE_OFFSET: u8 = 25;
/// Full 64-row pattern.
pub const SIX69_NO_BREAK: u8 = 63;
pub const SIX69_MOST_SPEED: u8 = 15;
pub const SIX69_MIDDLE_C_RATE: u32 = MIDDLE_C_RATE;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Six69Magic {
    Composer,
    Unis,
}

impl Six69Magic {
    #[must_use]
    pub const fn as_bytes(self) -> [u8; 2] {
        match self {
            Self::Composer => SIX69_MAGIC_COMPOSER,
            Self::Unis => SIX69_MAGIC_UNIS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Six69Cell {
    pub row: u8,
    pub channel: u8,
    pub bytes: [u8; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Six69Pattern {
    pub cells: Vec<Six69Cell>,
    pub speed: u8,
    pub break_row: u8,
}

/// Unsigned 8-bit PCM frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Six69Sample {
    pub name: String,
    pub frames: Vec<u8>,
    pub loop_start: u32,
    pub loop_end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Six69File {
    pub magic: Six69Magic,
    pub title: String,
    pub samples: Vec<Six69Sample>,
    pub patterns: Vec<Six69Pattern>,
    pub orders: Vec<u8>,
    pub restart: u8,
}

/// `letter` in `'A'..='P'`, `x` in `0..=15`.
#[must_use]
pub fn command(letter: char, x: u8) -> u8 {
    let index = match letter {
        'A'..='P' => u8::try_from(u32::from(letter) - u32::from('A')).unwrap_or(0),
        _ => 0,
    };
    (index << 4) | (x & 0x0f)
}

/// `note` in `0..=63` (24 = C-4), 1-based `sample` (`1..=64`), `volume` in `0..=15`.
#[must_use]
pub const fn note_cell(
    row: u8,
    channel: u8,
    note: u8,
    sample: u8,
    volume: u8,
    command_byte: u8,
) -> Six69Cell {
    let s = sample.wrapping_sub(1);
    Six69Cell {
        row,
        channel,
        bytes: [
            (note << 2) | (s >> 4),
            ((s & 15) << 4) | volume,
            command_byte,
        ],
    }
}

/// `volume` in `0..=15`.
#[must_use]
pub const fn volume_cell(row: u8, channel: u8, volume: u8, command_byte: u8) -> Six69Cell {
    Six69Cell {
        row,
        channel,
        bytes: [SIX69_VOLUME_ONLY, volume, command_byte],
    }
}

#[must_use]
pub const fn command_cell(row: u8, channel: u8, command_byte: u8) -> Six69Cell {
    Six69Cell {
        row,
        channel,
        bytes: [SIX69_NOTE_NONE, 0, command_byte],
    }
}

#[must_use]
pub fn lay_out_six69(file: &Six69File) -> Vec<u8> {
    let sample_bytes: usize = file.samples.iter().map(|sample| sample.frames.len()).sum();
    let total = SIX69_HEADER_BYTES
        + file.samples.len() * SIX69_SAMPLE_HEADER_BYTES
        + file.patterns.len() * SIX69_PATTERN_BYTES
        + sample_bytes;
    let mut bytes = vec![0_u8; total];

    if let Some(slot) = bytes.get_mut(0..2) {
        slot.copy_from_slice(&file.magic.as_bytes());
    }
    let encoded_title = encode_text(&file.title, SIX69_TITLE_BYTES, Charset::Cp437);
    if let Some(slot) = bytes.get_mut(SIX69_AT_MESSAGE..SIX69_AT_MESSAGE + SIX69_TITLE_BYTES) {
        slot.copy_from_slice(&encoded_title);
    }
    if let Some(slot) =
        bytes.get_mut(SIX69_AT_MESSAGE + SIX69_TITLE_BYTES..SIX69_AT_MESSAGE + SIX69_MESSAGE_BYTES)
    {
        slot.fill(0x20);
    }
    if let Some(slot) = bytes.get_mut(SIX69_AT_SAMPLES) {
        *slot = low_u8_usize(file.samples.len());
    }
    if let Some(slot) = bytes.get_mut(SIX69_AT_PATTERNS) {
        *slot = low_u8_usize(file.patterns.len());
    }
    if let Some(slot) = bytes.get_mut(SIX69_AT_RESTART) {
        *slot = file.restart;
    }
    if let Some(slot) = bytes.get_mut(SIX69_AT_ORDERS..SIX69_AT_ORDERS + SIX69_LIST_ENTRIES) {
        slot.fill(SIX69_ORDER_END);
        let take = file.orders.len().min(SIX69_LIST_ENTRIES);
        if let (Some(dst), Some(src)) = (slot.get_mut(..take), file.orders.get(..take)) {
            dst.copy_from_slice(src);
        }
    }
    // Every table slot needs speed 1..=15 and break <= 63 for libopenmpt.
    if let Some(slot) = bytes.get_mut(SIX69_AT_TEMPOS..SIX69_AT_TEMPOS + SIX69_LIST_ENTRIES) {
        slot.fill(1);
    }
    if let Some(slot) = bytes.get_mut(SIX69_AT_BREAKS..SIX69_AT_BREAKS + SIX69_LIST_ENTRIES) {
        slot.fill(SIX69_NO_BREAK);
    }
    for (index, pattern) in file.patterns.iter().enumerate().take(SIX69_LIST_ENTRIES) {
        if let Some(slot) = bytes.get_mut(SIX69_AT_TEMPOS + index) {
            *slot = pattern.speed;
        }
        if let Some(slot) = bytes.get_mut(SIX69_AT_BREAKS + index) {
            *slot = pattern.break_row;
        }
    }

    let mut at = SIX69_HEADER_BYTES;
    for sample in &file.samples {
        let name = encode_text(&sample.name, SIX69_SAMPLE_NAME_BYTES, Charset::Cp437);
        if let Some(slot) = bytes.get_mut(at..at + SIX69_SAMPLE_NAME_BYTES) {
            slot.copy_from_slice(&name);
        }
        if let Some(slot) =
            bytes.get_mut(at + SIX69_SAMPLE_AT_LENGTH..at + SIX69_SAMPLE_AT_LENGTH + 4)
        {
            slot.copy_from_slice(&low_u32_usize(sample.frames.len()).to_le_bytes());
        }
        if let Some(slot) =
            bytes.get_mut(at + SIX69_SAMPLE_AT_LOOP_START..at + SIX69_SAMPLE_AT_LOOP_START + 4)
        {
            slot.copy_from_slice(&sample.loop_start.to_le_bytes());
        }
        if let Some(slot) =
            bytes.get_mut(at + SIX69_SAMPLE_AT_LOOP_END..at + SIX69_SAMPLE_AT_LOOP_END + 4)
        {
            slot.copy_from_slice(&sample.loop_end.to_le_bytes());
        }
        at += SIX69_SAMPLE_HEADER_BYTES;
    }

    for pattern in &file.patterns {
        for cell in 0..(SIX69_PATTERN_ROWS * SIX69_CHANNELS) {
            let off = at + cell * SIX69_FILE_CELL_BYTES;
            if let Some(slot) = bytes.get_mut(off..off + SIX69_FILE_CELL_BYTES) {
                slot.copy_from_slice(&[SIX69_NOTE_NONE, 0, SIX69_COMMAND_NONE]);
            }
        }
        for cell in &pattern.cells {
            let off = at
                + (usize::from(cell.row) * SIX69_CHANNELS + usize::from(cell.channel))
                    * SIX69_FILE_CELL_BYTES;
            if let Some(slot) = bytes.get_mut(off..off + SIX69_FILE_CELL_BYTES) {
                slot.copy_from_slice(&cell.bytes);
            }
        }
        at += SIX69_PATTERN_BYTES;
    }

    for sample in &file.samples {
        let len = sample.frames.len();
        if let Some(slot) = bytes.get_mut(at..at + len) {
            slot.copy_from_slice(&sample.frames);
        }
        at += len;
    }

    bytes
}

/// Serializes and round-trip verifies a 669 file.
///
/// # Errors
/// Fails if `parse_module` rejects, warns on, or differs from `module`.
pub fn write_six69(module: &Module) -> Result<Vec<u8>, String> {
    let samples = module
        .instruments()
        .iter()
        .map(|instrument| {
            let sample = instrument.samples().first();
            let frames: Vec<u8> = sample
                .map(Sample::data)
                .unwrap_or_default()
                .iter()
                .map(|&level| round_u8_wrap(f64::from(level) * 128.0 + 128.0))
                .collect();
            let (loop_start, loop_end) = sample
                .and_then(|s| s.loop_().span())
                .map_or((0, 0), |span| (span.start(), span.end()));
            Six69Sample {
                name: instrument.name().to_owned(),
                frames,
                loop_start,
                loop_end,
            }
        })
        .collect();
    let patterns = module.patterns().iter().map(stored_pattern).collect();
    let file = Six69File {
        magic: if module.tracker() == "UNIS 669" {
            Six69Magic::Unis
        } else {
            Six69Magic::Composer
        },
        title: module.title().to_owned(),
        samples,
        patterns,
        orders: module.orders().to_vec(),
        restart: low_u8_usize(usize::from(module.restart_order())),
    };
    let bytes = lay_out_six69(&file);
    verify_written_module("writeSix69", "669", &bytes, module, &[])?;
    Ok(bytes)
}

// Picks header speed by trial-parsing candidates (speed 1, or hoisting any F1..F15 cell).
fn stored_pattern(pattern: &Pattern) -> Six69Pattern {
    const SPEED_NIBBLE: u8 = 5; // 'F'
    let cells = stored_cells(pattern);
    let rows = usize::from(pattern.rows().get());
    let break_row = if rows < SIX69_PATTERN_ROWS {
        low_u8_usize(rows.saturating_sub(1))
    } else {
        SIX69_NO_BREAK
    };

    let speed_indices: Vec<(usize, u8)> = cells
        .iter()
        .enumerate()
        .filter_map(|(idx, cell)| {
            let [_, _, cmd] = cell.bytes;
            ((cmd >> 4) == SPEED_NIBBLE && (cmd & 15) != 0).then_some((idx, cmd & 15))
        })
        .collect();

    let mut candidates = Vec::with_capacity(1 + speed_indices.len());
    candidates.push(Six69Pattern {
        cells: cells.clone(),
        speed: 1,
        break_row,
    });
    for (speed_idx, speed) in speed_indices {
        let stripped = cells
            .iter()
            .enumerate()
            .map(|(idx, cell)| {
                if idx == speed_idx {
                    let [first, second, _] = cell.bytes;
                    Six69Cell {
                        row: cell.row,
                        channel: cell.channel,
                        bytes: [first, second, SIX69_COMMAND_NONE],
                    }
                } else {
                    *cell
                }
            })
            .collect();
        candidates.push(Six69Pattern {
            cells: stripped,
            speed,
            break_row,
        });
    }

    if let Some(fits) = candidates
        .iter()
        .find(|candidate| read_pattern(candidate).as_ref() == Some(pattern))
    {
        return fits.clone();
    }
    candidates.pop().unwrap_or(Six69Pattern {
        cells,
        speed: 1,
        break_row,
    })
}

fn read_pattern(stored: &Six69Pattern) -> Option<Pattern> {
    let bytes = lay_out_six69(&Six69File {
        magic: Six69Magic::Composer,
        title: String::new(),
        samples: Vec::new(),
        patterns: vec![stored.clone()],
        orders: vec![0],
        restart: 0,
    });
    let parsed = parse_six69(&bytes).ok()?;
    parsed.module().patterns().first().cloned()
}

fn stored_cells(pattern: &Pattern) -> Vec<Six69Cell> {
    let mut cells = Vec::new();
    let total = usize::from(pattern.rows().get()) * SIX69_CHANNELS;
    let raw = pattern.cells();
    for at in 0..total {
        let base = at * CELL_BYTES;
        let note = raw
            .get(base + CellField::Note.offset())
            .copied()
            .unwrap_or(0);
        let instrument = raw
            .get(base + CellField::Instrument.offset())
            .copied()
            .unwrap_or(0);
        let volume = raw
            .get(base + CellField::Volume.offset())
            .copied()
            .unwrap_or(0);
        let effect = raw
            .get(base + CellField::Effect.offset())
            .copied()
            .unwrap_or(0);
        let parameter = raw
            .get(base + CellField::Parameter.offset())
            .copied()
            .unwrap_or(0);

        let nibble = (0_u8..16)
            .find(|&level| 0x10 + six69_volume_of(level) == volume)
            .unwrap_or(0);
        let command_byte = if effect == 0 && parameter == 0 {
            SIX69_COMMAND_NONE
        } else if effect == Effect::EndsLasting.as_u8() {
            parameter
        } else {
            six69_byte_of(effect, parameter).unwrap_or(SIX69_COMMAND_NONE)
        };

        let (first, second) = if note != 0 {
            let inst_m1 = i32::from(instrument) - 1;
            let raw_first =
                ((i32::from(note) - i32::from(SIX69_NOTE_OFFSET)) << 2) | (inst_m1 >> 4);
            let raw_second = ((inst_m1 & 15) << 4) | i32::from(nibble);
            (
                u8::try_from(raw_first & 0xff).unwrap_or(0),
                u8::try_from(raw_second & 0xff).unwrap_or(0),
            )
        } else if volume != 0 {
            (SIX69_VOLUME_ONLY, nibble)
        } else {
            (SIX69_NOTE_NONE, nibble)
        };

        if first == SIX69_NOTE_NONE && command_byte == SIX69_COMMAND_NONE {
            continue;
        }
        cells.push(Six69Cell {
            row: low_u8_usize(at / SIX69_CHANNELS),
            channel: low_u8_usize(at % SIX69_CHANNELS),
            bytes: [first, second, command_byte],
        });
    }
    cells
}
