use lighttracker_engine::{
    CELL_BYTES, CellField, Instrument, KEY_OFF_NOTE, Module, Pattern, Sample, Tuning,
};

use crate::commands::{STM_TRACKER_NAMES, letter_code, stm_letter_of, tempo_from_byte};
use crate::primitives::{
    ByteWriter, f64_to_usize_trunc, low_u8_usize, low_u16_usize, round_u8_wrap, trunc_i32,
};
use crate::song::verify_written_module;

pub const STM_TRACKER: &str = "Scream Tracker 2.21";

pub const STM_CHANNELS: u8 = 4;
pub const STM_PATTERN_ROWS: u16 = 64;
pub const STM_SAMPLE_SLOTS: usize = 31;
pub const STM_ORDER_SLOTS: usize = 128;
pub const STM_HEADER_BYTES: usize = 48;
pub const STM_SAMPLE_HEADER_BYTES: usize = 32;
pub const STM_SAMPLE_NAME_BYTES: usize = 12;
pub const STM_TITLE_BYTES: usize = 20;
pub const STM_PARAGRAPH: usize = 16;
pub const STM_FILE_TYPE: u8 = 2;
/// 1-byte shorthand: 4 zero bytes.
pub const STM_CELL_ZERO: u8 = 0xfb;
/// 1-byte shorthand: empty cell.
pub const STM_CELL_EMPTY: u8 = 0xfc;
/// 1-byte shorthand: note cut.
pub const STM_CELL_CUT: u8 = 0xfd;
pub const STM_NOTE_CUT: u8 = 0xfe;
pub const STM_NO_LOOP_END: u16 = 0xffff;
pub const STM_ORDER_ENDS: [u8; 2] = [END_OF_ORDERS, 255];

const VERSION_MAJOR: u8 = 2;
const VERSION_MINOR: u8 = 21;
// Engine note for ST2 C-0 (engine C-4 = 49 = ST2 C-2).
const NOTE_OF_OCTAVE_0: u8 = 25;
const NO_VOLUME: u8 = 65;
const END_OF_ORDERS: u8 = 99;

/// Serializes and round-trip verifies a Scream Tracker 2.21 file.
///
/// # Errors
/// Fails if `parse_module` rejects, warns on, or differs from `module`.
pub fn write_stm(module: &Module) -> Result<Vec<u8>, String> {
    let bytes = lay_out(module)?;
    verify_written_module("writeStm", "STM", &bytes, module, &[])?;
    Ok(bytes)
}

/// First tempo byte (`1..=255`) matching `(speed, tempo)`, or `0` (plays as `0x60`).
#[must_use]
pub fn tempo_byte_of(speed: u8, tempo: f64) -> u8 {
    for byte in 1_u8..=0xff {
        let (byte_speed, byte_tempo) = tempo_from_byte(byte);
        if byte_speed == speed && byte_tempo.to_bits() == tempo.to_bits() {
            return byte;
        }
    }
    0
}

fn lay_out(module: &Module) -> Result<Vec<u8>, String> {
    let patterns: Vec<Vec<u8>> = module.patterns().iter().map(pack_pattern).collect();
    let tables_end =
        STM_HEADER_BYTES + STM_SAMPLE_SLOTS * STM_SAMPLE_HEADER_BYTES + STM_ORDER_SLOTS;
    let mut at = patterns
        .iter()
        .map(Vec::len)
        .fold(tables_end, usize::saturating_add);
    let mut data_offsets = Vec::with_capacity(module.instruments().len());
    for instrument in module.instruments() {
        let offset = at.next_multiple_of(STM_PARAGRAPH);
        let sample_len = instrument.samples().first().map_or(0, |s| s.data().len());
        at = offset.saturating_add(sample_len);
        data_offsets.push(offset);
    }

    let mut writer = ByteWriter::cp437();
    let tracker_name = STM_TRACKER_NAMES.first().copied().unwrap_or("!Scream!");
    writer.text(module.title(), STM_TITLE_BYTES);
    writer.text(tracker_name, tracker_name.len());
    writer.u8(0x1a);
    writer.u8(STM_FILE_TYPE);
    writer.u8(VERSION_MAJOR);
    writer.u8(VERSION_MINOR);
    writer.u8(tempo_byte_of(
        module.default_speed().get(),
        module.default_tempo().get(),
    ));
    writer.u8(low_u8_usize(module.patterns().len()));
    writer.u8(module.global_volume().get());
    writer.zeros_to(STM_HEADER_BYTES)?;

    for slot in 0..STM_SAMPLE_SLOTS {
        write_sample_header(
            &mut writer,
            module.instruments().get(slot),
            data_offsets.get(slot).copied().unwrap_or(0),
        );
    }

    let mut orders = [END_OF_ORDERS; STM_ORDER_SLOTS];
    for (dst, &src) in orders.iter_mut().zip(module.orders().iter()) {
        *dst = src;
    }
    writer.bytes(&orders, STM_ORDER_SLOTS);

    for pattern in &patterns {
        writer.raw(pattern);
    }

    for (index, instrument) in module.instruments().iter().enumerate() {
        writer.zeros_to(data_offsets.get(index).copied().unwrap_or(0))?;
        if let Some(sample) = instrument.samples().first() {
            for &level in sample.data() {
                writer.u8(round_u8_wrap(f64::from(level) * 128.0));
            }
        }
    }

    Ok(writer.into_bytes())
}

fn write_sample_header(writer: &mut ByteWriter, instrument: Option<&Instrument>, data_at: usize) {
    let sample = instrument.and_then(|inst| inst.samples().first());
    let span = sample.and_then(|s| s.loop_().span());
    let (loop_start, loop_end) = match span {
        Some(bounds) => (
            u16::try_from(bounds.start() & 0xffff).unwrap_or(0),
            u16::try_from(bounds.end() & 0xffff).unwrap_or(0),
        ),
        None => (0, STM_NO_LOOP_END),
    };
    let volume = sample.map_or(0_u8, |s| {
        u8::try_from(trunc_i32(s.volume().get()).rem_euclid(256)).unwrap_or(0)
    });
    let rate = match sample.map(Sample::tuning) {
        Some(Tuning::MiddleC { rate }) => low_u16_usize(f64_to_usize_trunc(rate.get())),
        Some(Tuning::Relative { .. }) | None => 0,
    };

    let mut header = ByteWriter::cp437();
    header.text(
        instrument.map_or("", Instrument::name),
        STM_SAMPLE_NAME_BYTES,
    );
    header.u8(0);
    header.u8(0);
    header.u16_le(low_u16_usize(data_at / STM_PARAGRAPH));
    header.u16_le(low_u16_usize(sample.map_or(0, |s| s.data().len())));
    header.u16_le(loop_start);
    header.u16_le(loop_end);
    header.u8(volume);
    header.u8(0);
    header.u16_le(rate);
    writer.bytes(header.as_slice(), STM_SAMPLE_HEADER_BYTES);
}

fn pack_pattern(pattern: &Pattern) -> Vec<u8> {
    let mut writer = ByteWriter::cp437();
    let total_cells = usize::from(STM_PATTERN_ROWS) * usize::from(STM_CHANNELS);
    let cells = pattern.cells();
    for cell in 0..total_cells {
        let at = cell * CELL_BYTES;
        let note = cells
            .get(at + CellField::Note.offset())
            .copied()
            .unwrap_or(0);
        let instrument = cells
            .get(at + CellField::Instrument.offset())
            .copied()
            .unwrap_or(0);
        let volume_column = cells
            .get(at + CellField::Volume.offset())
            .copied()
            .unwrap_or(0);
        let effect = cells
            .get(at + CellField::Effect.offset())
            .copied()
            .unwrap_or(0);
        let parameter = cells
            .get(at + CellField::Parameter.offset())
            .copied()
            .unwrap_or(0);
        let letter = stm_letter_of(effect);
        let is_empty = instrument == 0 && volume_column == 0 && effect == 0 && parameter == 0;
        if is_empty && note == 0 {
            writer.u8(STM_CELL_EMPTY);
            continue;
        }
        if is_empty && note == KEY_OFF_NOTE {
            writer.u8(STM_CELL_CUT);
            continue;
        }
        let volume: i32 = if volume_column == 0 {
            i32::from(NO_VOLUME)
        } else {
            i32::from(volume_column) - 0x10
        };
        let note_byte: u8 = if note == 0 {
            0xff
        } else if note == KEY_OFF_NOTE {
            STM_NOTE_CUT
        } else {
            let rel = i32::from(note) - i32::from(NOTE_OF_OCTAVE_0);
            let oct = rel.div_euclid(12);
            let semi = rel % 12;
            u8::try_from(((oct << 4) | semi).rem_euclid(256)).unwrap_or(0)
        };
        let cmd_code = letter.map_or(0_u8, letter_code);
        let inst_vol = u8::try_from(((i32::from(instrument) << 3) | (volume & 7)).rem_euclid(256))
            .unwrap_or(0);
        let vol_cmd =
            u8::try_from((((volume >> 3) << 4) | i32::from(cmd_code)).rem_euclid(256)).unwrap_or(0);
        writer.u8(note_byte);
        writer.u8(inst_vol);
        writer.u8(vol_cmd);
        writer.u8(parameter);
    }
    writer.into_bytes()
}
