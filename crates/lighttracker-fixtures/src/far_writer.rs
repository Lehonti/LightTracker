use lighttracker_engine::{CELL_BYTES, CellField, Module, Pattern, Sample};

use crate::charsets::{Charset, encode_text};
use crate::commands::{far_byte_of, far_slide_to_volume_of, far_volume_of, pan_of_nibble};
use crate::primitives::{
    f64_to_usize_trunc, fits_signed_8_bit, low_u8_usize, low_u16_usize, low_u32_usize,
    round_u8_wrap, round_u16_wrap,
};
use crate::song::verify_written_module;

pub const FAR_SIGNATURE: [u8; 4] = *b"FAR\xfe";
pub const FAR_TITLE_END: [u8; 3] = *b"\r\n\x1a";
pub const FAR_HEADER_BYTES: usize = 98;
pub const FAR_TITLE_BYTES: usize = 40;
pub const FAR_AT_TITLE: usize = 4;
pub const FAR_AT_TITLE_END: usize = 44;
pub const FAR_AT_HEADER_LENGTH: usize = 47;
pub const FAR_AT_VERSION: usize = 49;
pub const FAR_AT_CHANNELS_ON: usize = 50;
pub const FAR_AT_SPEED: usize = 75;
pub const FAR_AT_PANS: usize = 76;
pub const FAR_AT_MESSAGE_LENGTH: usize = 96;
pub const FAR_ORDER_HEADER_BYTES: usize = 771;
pub const FAR_ORDER_AT_ORDERS: usize = 0;
pub const FAR_ORDER_AT_PATTERN_COUNT: usize = 256;
pub const FAR_ORDER_AT_ORDER_COUNT: usize = 257;
pub const FAR_ORDER_AT_RESTART: usize = 258;
pub const FAR_ORDER_AT_PATTERN_SIZES: usize = 259;
pub const FAR_ORDER_SLOTS: usize = 256;
pub const FAR_ORDER_END: u8 = 0xff;
pub const FAR_ORDER_MARKER: u8 = 0xfe;
pub const FAR_CHANNELS: usize = 16;
pub const FAR_PATTERN_HEAD_BYTES: usize = 2;
pub const FAR_FILE_CELL_BYTES: usize = 4;
pub const FAR_ROW_BYTES: usize = FAR_CHANNELS * FAR_FILE_CELL_BYTES;
pub const FAR_SAMPLE_MAP_BYTES: usize = 8;
pub const FAR_MOST_SAMPLES: usize = 64;
pub const FAR_SAMPLE_HEADER_BYTES: usize = 48;
pub const FAR_SAMPLE_NAME_BYTES: usize = 32;
pub const FAR_SAMPLE_AT_LENGTH: usize = 32;
pub const FAR_SAMPLE_AT_FINETUNE: usize = 36;
pub const FAR_SAMPLE_AT_VOLUME: usize = 37;
pub const FAR_SAMPLE_AT_LOOP_START: usize = 38;
pub const FAR_SAMPLE_AT_LOOP_END: usize = 42;
pub const FAR_SAMPLE_AT_TYPE: usize = 46;
pub const FAR_SAMPLE_AT_LOOP: usize = 47;
pub const FAR_SAMPLE_16_BIT: u8 = 0x01;
pub const FAR_SAMPLE_LOOP: u8 = 0x08;
/// Added to FAR note (`1..=72`) -> engine note (`25..=96`).
pub const FAR_NOTE_OFFSET: u8 = 24;
pub const FAR_LAST_NOTE: u8 = 72;
pub const FAR_LAST_VOLUME: u8 = 16;
pub const FAR_MIDDLE_C_RATE: u32 = 16_726;
pub const FAR_SAMPLE_VOLUME_STEP: u8 = 4;

/// `bytes` is `[note, sample_zero_based, volume, effect]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FarCell {
    pub row: u16,
    pub channel: u8,
    pub bytes: [u8; 4],
}

/// `break_row == 0` means no break.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FarPattern {
    pub rows: u16,
    pub cells: Vec<FarCell>,
    pub break_row: u8,
}

/// Loop span in frames `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FarLoop {
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FarFrames {
    I8(Vec<i8>),
    I16(Vec<i16>),
}

impl FarFrames {
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::I8(v) => v.len(),
            Self::I16(v) => v.len(),
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[must_use]
    pub const fn is_16_bit(&self) -> bool {
        matches!(self, Self::I16(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FarSample {
    pub name: String,
    pub frames: FarFrames,
    pub volume: u8,
    pub loop_: Option<FarLoop>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FarFile {
    pub title: String,
    pub speed: u8,
    pub pans: Vec<u8>,
    pub channels_on: Vec<bool>,
    pub patterns: Vec<FarPattern>,
    pub orders: Vec<u8>,
    pub restart: u8,
    pub samples: Vec<Option<FarSample>>,
}

/// Hex `digit` (`'0'..='F'`) and parameter `x` (`0..=15`).
#[must_use]
pub fn effect(digit: char, x: u8) -> u8 {
    let hi = u8::try_from(digit.to_digit(16).unwrap_or(0)).unwrap_or(0);
    (hi << 4) | (x & 0x0f)
}

/// `note` in `1..=72` (25 = C-4), 1-based `sample` (`1..=64`), `volume` in `1..=16` (`0` = none).
#[must_use]
pub const fn note_cell(
    row: u16,
    channel: u8,
    note: u8,
    sample: u8,
    volume: u8,
    effect_byte: u8,
) -> FarCell {
    FarCell {
        row,
        channel,
        bytes: [note, sample.wrapping_sub(1), volume, effect_byte],
    }
}

/// `volume` in `1..=16` (`0` = none).
#[must_use]
pub const fn effect_cell(row: u16, channel: u8, volume: u8, effect_byte: u8) -> FarCell {
    FarCell {
        row,
        channel,
        bytes: [0, 0, volume, effect_byte],
    }
}

#[must_use]
pub fn lay_out_far(file: &FarFile) -> Vec<u8> {
    let mut header = [0_u8; FAR_HEADER_BYTES];
    if let Some(slot) = header.get_mut(0..4) {
        slot.copy_from_slice(&FAR_SIGNATURE);
    }
    let encoded_title = encode_text(&file.title, FAR_TITLE_BYTES, Charset::Cp437);
    if let Some(slot) = header.get_mut(FAR_AT_TITLE..FAR_AT_TITLE + FAR_TITLE_BYTES) {
        slot.copy_from_slice(&encoded_title);
    }
    if let Some(slot) = header.get_mut(FAR_AT_TITLE_END..FAR_AT_TITLE_END + 3) {
        slot.copy_from_slice(&FAR_TITLE_END);
    }
    if let Some(slot) = header.get_mut(FAR_AT_HEADER_LENGTH..FAR_AT_HEADER_LENGTH + 2) {
        let total_header = low_u16_usize(FAR_HEADER_BYTES + FAR_ORDER_HEADER_BYTES);
        slot.copy_from_slice(&total_header.to_le_bytes());
    }
    for channel in 0..FAR_CHANNELS {
        let on = if file.channels_on.get(channel).copied() == Some(false) {
            0_u8
        } else {
            1_u8
        };
        if let Some(slot) = header.get_mut(FAR_AT_CHANNELS_ON + channel) {
            *slot = on;
        }
        let pan = file.pans.get(channel).copied().unwrap_or(0);
        if let Some(slot) = header.get_mut(FAR_AT_PANS + channel) {
            *slot = pan;
        }
    }
    if let Some(slot) = header.get_mut(FAR_AT_SPEED) {
        *slot = file.speed;
    }

    let mut orders = [0_u8; FAR_ORDER_HEADER_BYTES];
    if let Some(slot) = orders.get_mut(FAR_ORDER_AT_ORDERS..FAR_ORDER_AT_ORDERS + FAR_ORDER_SLOTS) {
        slot.fill(FAR_ORDER_END);
        let take = file.orders.len().min(FAR_ORDER_SLOTS);
        if let (Some(dst), Some(src)) = (slot.get_mut(..take), file.orders.get(..take)) {
            dst.copy_from_slice(src);
        }
    }
    if let Some(slot) = orders.get_mut(FAR_ORDER_AT_PATTERN_COUNT) {
        *slot = low_u8_usize(file.patterns.len());
    }
    if let Some(slot) = orders.get_mut(FAR_ORDER_AT_ORDER_COUNT) {
        *slot = low_u8_usize(file.orders.len());
    }
    if let Some(slot) = orders.get_mut(FAR_ORDER_AT_RESTART) {
        *slot = file.restart;
    }

    let patterns: Vec<Vec<u8>> = file
        .patterns
        .iter()
        .map(|pattern| {
            let mut buf =
                vec![0_u8; FAR_PATTERN_HEAD_BYTES + usize::from(pattern.rows) * FAR_ROW_BYTES];
            if let Some(first) = buf.first_mut() {
                *first = pattern.break_row;
            }
            for cell in &pattern.cells {
                let off = FAR_PATTERN_HEAD_BYTES
                    + usize::from(cell.row) * FAR_ROW_BYTES
                    + usize::from(cell.channel) * FAR_FILE_CELL_BYTES;
                if let Some(slot) = buf.get_mut(off..off + FAR_FILE_CELL_BYTES) {
                    slot.copy_from_slice(&cell.bytes);
                }
            }
            buf
        })
        .collect();

    for (index, pattern) in patterns.iter().enumerate().take(FAR_ORDER_SLOTS) {
        let off = FAR_ORDER_AT_PATTERN_SIZES + 2 * index;
        if let Some(slot) = orders.get_mut(off..off + 2) {
            slot.copy_from_slice(&low_u16_usize(pattern.len()).to_le_bytes());
        }
    }

    let mut map = [0_u8; FAR_SAMPLE_MAP_BYTES];
    for (index, sample) in file.samples.iter().enumerate() {
        if sample.is_some()
            && let Some(slot) = map.get_mut(index >> 3)
        {
            *slot |= 1_u8 << (index & 7);
        }
    }

    let pattern_total: usize = patterns.iter().map(Vec::len).sum();
    let sample_total: usize = file
        .samples
        .iter()
        .flatten()
        .map(|s| {
            FAR_SAMPLE_HEADER_BYTES + s.frames.len() * if s.frames.is_16_bit() { 2 } else { 1 }
        })
        .sum();
    let mut out = Vec::with_capacity(
        FAR_HEADER_BYTES
            + FAR_ORDER_HEADER_BYTES
            + pattern_total
            + FAR_SAMPLE_MAP_BYTES
            + sample_total,
    );
    out.extend_from_slice(&header);
    out.extend_from_slice(&orders);
    for pattern in &patterns {
        out.extend_from_slice(pattern);
    }
    out.extend_from_slice(&map);

    for sample in file.samples.iter().flatten() {
        let frame_bytes: u32 = if sample.frames.is_16_bit() { 2 } else { 1 };
        let mut sample_header = [0_u8; FAR_SAMPLE_HEADER_BYTES];
        let encoded_name = encode_text(&sample.name, FAR_SAMPLE_NAME_BYTES, Charset::Cp437);
        if let Some(slot) = sample_header.get_mut(0..FAR_SAMPLE_NAME_BYTES) {
            slot.copy_from_slice(&encoded_name);
        }
        let byte_len = low_u32_usize(sample.frames.len()).wrapping_mul(frame_bytes);
        if let Some(slot) = sample_header.get_mut(FAR_SAMPLE_AT_LENGTH..FAR_SAMPLE_AT_LENGTH + 4) {
            slot.copy_from_slice(&byte_len.to_le_bytes());
        }
        if let Some(slot) = sample_header.get_mut(FAR_SAMPLE_AT_VOLUME) {
            *slot = sample.volume;
        }
        let loop_start = sample
            .loop_
            .map_or(0, |l| l.start)
            .wrapping_mul(frame_bytes);
        let loop_end = sample.loop_.map_or(0, |l| l.end).wrapping_mul(frame_bytes);
        if let Some(slot) =
            sample_header.get_mut(FAR_SAMPLE_AT_LOOP_START..FAR_SAMPLE_AT_LOOP_START + 4)
        {
            slot.copy_from_slice(&loop_start.to_le_bytes());
        }
        if let Some(slot) =
            sample_header.get_mut(FAR_SAMPLE_AT_LOOP_END..FAR_SAMPLE_AT_LOOP_END + 4)
        {
            slot.copy_from_slice(&loop_end.to_le_bytes());
        }
        if let Some(slot) = sample_header.get_mut(FAR_SAMPLE_AT_TYPE) {
            *slot = if sample.frames.is_16_bit() {
                FAR_SAMPLE_16_BIT
            } else {
                0
            };
        }
        if let Some(slot) = sample_header.get_mut(FAR_SAMPLE_AT_LOOP) {
            *slot = if sample.loop_.is_some() {
                FAR_SAMPLE_LOOP
            } else {
                0
            };
        }
        out.extend_from_slice(&sample_header);
        match &sample.frames {
            FarFrames::I8(levels) => {
                for &level in levels {
                    out.push(u8::from_le_bytes(level.to_le_bytes()));
                }
            }
            FarFrames::I16(levels) => {
                for &level in levels {
                    out.extend_from_slice(&level.to_le_bytes());
                }
            }
        }
    }

    out
}

/// Serializes and round-trip verifies a FAR file.
///
/// # Errors
/// Fails if `parse_module` rejects, warns on, or differs from `module`.
pub fn write_far(module: &Module) -> Result<Vec<u8>, String> {
    let pans: Vec<u8> = module
        .channel_pans()
        .unwrap_or(&[])
        .iter()
        .map(|pan| {
            (0_u8..16)
                .find(|&nibble| pan_of_nibble(nibble).to_bits() == pan.to_bits())
                .unwrap_or(0)
        })
        .collect();
    let samples = module
        .instruments()
        .iter()
        .map(|instrument| {
            let sample = instrument.samples().first();
            let levels = sample.map(Sample::data).unwrap_or_default();
            let fits_8 = levels.iter().copied().all(fits_signed_8_bit);
            let frames = if fits_8 {
                FarFrames::I8(
                    levels
                        .iter()
                        .map(|&level| i8::from_le_bytes([round_u8_wrap(f64::from(level) * 128.0)]))
                        .collect(),
                )
            } else {
                FarFrames::I16(
                    levels
                        .iter()
                        .map(|&level| {
                            i16::from_le_bytes(
                                round_u16_wrap(f64::from(level) * 32_768.0).to_le_bytes(),
                            )
                        })
                        .collect(),
                )
            };
            let loop_ = sample.and_then(|s| s.loop_().span()).map(|span| FarLoop {
                start: span.start(),
                end: span.end(),
            });
            let vol = sample.map_or(0.0, |s| s.volume().get()) / f64::from(FAR_SAMPLE_VOLUME_STEP);
            Some(FarSample {
                name: instrument.name().to_owned(),
                frames,
                volume: low_u8_usize(f64_to_usize_trunc(vol)),
                loop_,
            })
        })
        .collect();
    let bytes = lay_out_far(&FarFile {
        title: module.title().to_owned(),
        speed: module.default_speed().get(),
        pans,
        channels_on: vec![true; FAR_CHANNELS],
        patterns: module.patterns().iter().map(stored_pattern).collect(),
        orders: module.orders().to_vec(),
        restart: low_u8_usize(usize::from(module.restart_order())),
        samples,
    });
    verify_written_module("writeFar", "FAR", &bytes, module, &[])?;
    Ok(bytes)
}

fn stored_pattern(pattern: &Pattern) -> FarPattern {
    let rows = pattern.rows().get();
    let total = usize::from(rows) * FAR_CHANNELS;
    let raw = pattern.cells();
    let mut cells = Vec::new();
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
        let command = raw
            .get(base + CellField::Effect.offset())
            .copied()
            .unwrap_or(0);
        let parameter = raw
            .get(base + CellField::Parameter.offset())
            .copied()
            .unwrap_or(0);

        let level = if volume == 0 {
            0
        } else {
            (1_u8..=16)
                .find(|&each| 0x10 + far_volume_of(each) == volume)
                .unwrap_or(0)
        };
        let slide = if volume != 0 && level == 0 {
            (0_u8..16).find(|&x| 0x10 + far_slide_to_volume_of(x) == volume)
        } else {
            None
        };
        let stated = if command == 0 && parameter == 0 {
            0
        } else {
            far_byte_of(command, parameter).unwrap_or(0)
        };
        let effect_byte = if stated == 0 {
            slide.map_or(0, |x| effect('A', x))
        } else {
            stated
        };
        let bytes = [
            if note == 0 {
                0
            } else {
                note.wrapping_sub(FAR_NOTE_OFFSET)
            },
            if note == 0 {
                0
            } else {
                instrument.wrapping_sub(1)
            },
            level,
            effect_byte,
        ];
        if bytes.iter().any(|&b| b != 0) {
            cells.push(FarCell {
                row: low_u16_usize(at / FAR_CHANNELS),
                channel: low_u8_usize(at % FAR_CHANNELS),
                bytes,
            });
        }
    }
    FarPattern {
        rows,
        cells,
        break_row: 0,
    }
}
