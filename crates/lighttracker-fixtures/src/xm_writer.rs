use lighttracker_engine::{
    CELL_BYTES, CellField, Envelope, EnvelopeSettings, FrequencyModel, Instrument, LAST_NOTE,
    MAX_ENVELOPE_POINTS, Module, Pattern, Sample, SampleLoop, Tuning, XM_MAGIC,
};

use crate::charsets::Charset;
use crate::primitives::{
    ByteWriter, fits_signed_8_bit, low_u8_usize, low_u16_usize, low_u32_usize, round_i32, trunc_i32,
};
use crate::song::verify_written_module;

const SONG_TEXT_BYTES: usize = 20;
const NAME_BYTES: usize = 22;
const MIN_VERSION: u16 = 0x0104;
const HEADER_FIELD_BYTES: u32 = 20;
const ORDER_TABLE_BYTES: usize = 256;
const ORDER_TABLE_BYTES_U32: u32 = 256;
const PATTERN_HEADER_BYTES: u32 = 9;
const SAMPLELESS_INSTRUMENT_BYTES: u32 = 29;
const INSTRUMENT_FIELD_BYTES: u32 = 241;
const FT2_INSTRUMENT_HEADER_BYTES: u32 = 263;
const SAMPLE_HEADER_BYTES: u32 = 40;
const LINEAR_FREQUENCIES: u16 = 1;
const ENVELOPE_ON: u8 = 1;
const ENVELOPE_SUSTAIN: u8 = 2;
const ENVELOPE_LOOP: u8 = 4;
const LOOP_NONE: u8 = 0;
const LOOP_FORWARD: u8 = 1;
const LOOP_PINGPONG: u8 = 2;
const SAMPLE_16_BIT: u8 = 16;
const PACKED_CELL: u8 = 0x80;

// 0x1a byte between title and tracker name; parse_xm skips it.
const TITLE_END: u8 = 0x1a;

// Sampleless FT2 instrument includes the unused 4-byte sample header size.
const FT2_SAMPLELESS_INSTRUMENT_BYTES: u32 = SAMPLELESS_INSTRUMENT_BYTES + 4;

pub const STEPS_8: i32 = 128;

pub const STEPS_16: i32 = 32_768;

/// Serializes and round-trip verifies an XM `0x0104` file.
///
/// # Errors
/// Fails if `parse_module` rejects, warns on, or differs from `module`.
pub fn write_xm(module: &Module) -> Result<Vec<u8>, String> {
    let bytes = lay_out_xm(module);
    verify_written_module("writeXm", "XM", &bytes, module, &[])?;
    Ok(bytes)
}

/// Serializes XM `0x0104` bytes without round-trip verification.
#[must_use]
pub fn lay_out_xm(module: &Module) -> Vec<u8> {
    let mut writer = ByteWriter::new(charset_of(module.tracker()));
    writer.text(XM_MAGIC, XM_MAGIC.len());
    writer.text(module.title(), SONG_TEXT_BYTES);
    writer.u8(TITLE_END);
    writer.text(module.tracker(), SONG_TEXT_BYTES);
    writer.u16_le(MIN_VERSION);
    // Header size includes this u32 field + order table.
    writer.u32_le(HEADER_FIELD_BYTES + ORDER_TABLE_BYTES_U32);
    writer.u16_le(low_u16_usize(module.orders().len()));
    writer.u16_le(module.restart_order());
    writer.u16_le(u16::from(module.channels().get()));
    writer.u16_le(low_u16_usize(module.patterns().len()));
    writer.u16_le(low_u16_usize(module.instruments().len()));
    writer.u16_le(if module.rules().periods == FrequencyModel::Linear {
        LINEAR_FREQUENCIES
    } else {
        0
    });
    writer.u16_le(u16::from(module.default_speed().get()));
    writer.u16_le(trunc_u16_wrap(module.default_tempo().get()));
    writer.bytes(module.orders(), ORDER_TABLE_BYTES);
    for pattern in module.patterns() {
        write_pattern(&mut writer, pattern, module.channels().get());
    }
    for instrument in module.instruments() {
        write_instrument(&mut writer, instrument);
    }
    writer.into_bytes()
}

fn charset_of(tracker: &str) -> Charset {
    if tracker.starts_with("OpenMPT ") || tracker.starts_with("MadTracker") {
        Charset::Windows1252
    } else {
        Charset::Cp437
    }
}

fn trunc_u8_wrap(value: f64) -> u8 {
    u8::try_from(trunc_i32(value).rem_euclid(256)).unwrap_or(0)
}

fn trunc_u16_wrap(value: f64) -> u16 {
    u16::try_from(trunc_i32(value).rem_euclid(65_536)).unwrap_or(0)
}

// Empty patterns store 0 packed bytes.
fn write_pattern(writer: &mut ByteWriter, pattern: &Pattern, channels: u8) {
    let cell_count = usize::from(pattern.rows().get()).saturating_mul(usize::from(channels));
    let packed = pack_cells(pattern.cells(), cell_count);
    writer.u32_le(PATTERN_HEADER_BYTES);
    writer.u8(0); // packing type
    writer.u16_le(pattern.rows().get());
    writer.u16_le(low_u16_usize(packed.len()));
    writer.raw(&packed);
}

// A note with bit 7 (PACKED_CELL) set cannot start an unpacked 5-byte cell.
fn pack_cells(cells: &[u8], cell_count: usize) -> Vec<u8> {
    if cells.iter().all(|&byte| byte == 0) {
        return Vec::new();
    }
    let mut writer = ByteWriter::cp437();
    for cell in 0..cell_count {
        let start = cell.saturating_mul(CELL_BYTES);
        let end = start.saturating_add(CELL_BYTES).min(cells.len());
        let fields = cells.get(start..end).unwrap_or(&[]);
        let note = fields.get(CellField::Note.offset()).copied().unwrap_or(0);
        let inst = fields
            .get(CellField::Instrument.offset())
            .copied()
            .unwrap_or(0);
        let vol = fields.get(CellField::Volume.offset()).copied().unwrap_or(0);
        let eff = fields.get(CellField::Effect.offset()).copied().unwrap_or(0);
        let is_whole = fields.len() == CELL_BYTES
            && (note & PACKED_CELL) == 0
            && note != 0
            && inst != 0
            && vol != 0
            && eff != 0;
        if is_whole {
            writer.bytes(fields, CELL_BYTES);
            continue;
        }
        let mut mask = PACKED_CELL;
        for (field, &byte) in fields.iter().enumerate() {
            if byte != 0 {
                mask |= 1_u8 << field;
            }
        }
        writer.u8(mask);
        for &byte in fields {
            if byte != 0 {
                writer.u8(byte);
            }
        }
    }
    writer.into_bytes()
}

fn write_instrument(writer: &mut ByteWriter, instrument: &Instrument) {
    let samples = instrument.samples();
    writer.u32_le(if samples.is_empty() {
        FT2_SAMPLELESS_INSTRUMENT_BYTES
    } else {
        FT2_INSTRUMENT_HEADER_BYTES
    });
    writer.text(instrument.name(), NAME_BYTES);
    writer.u8(0); // instrument type
    writer.u16_le(low_u16_usize(samples.len()));
    writer.u32_le(SAMPLE_HEADER_BYTES);
    // Sampleless instruments stop here; parse_xm ignores other fields.
    if samples.is_empty() {
        return;
    }
    writer.bytes(instrument.keymap(), usize::from(LAST_NOTE));
    let volume = envelope_fields(instrument.volume_envelope());
    let panning = envelope_fields(instrument.panning_envelope());
    for &(tick, value) in volume.points.iter().chain(panning.points.iter()) {
        writer.u16_le(tick);
        writer.u16_le(value);
    }
    writer.u8(volume.settings.point_count);
    writer.u8(panning.settings.point_count);
    writer.u8(volume.settings.sustain_point);
    writer.u8(volume.settings.loop_start);
    writer.u8(volume.settings.loop_end);
    writer.u8(panning.settings.sustain_point);
    writer.u8(panning.settings.loop_start);
    writer.u8(panning.settings.loop_end);
    writer.u8(volume.settings.flags);
    writer.u8(panning.settings.flags);
    writer.u8(instrument.vibrato_type().as_u8());
    writer.u8(instrument.vibrato_sweep());
    writer.u8(instrument.vibrato_depth());
    writer.u8(instrument.vibrato_rate());
    writer.u16_le(instrument.fadeout());
    writer
        .zeros(usize::try_from(FT2_INSTRUMENT_HEADER_BYTES - INSTRUMENT_FIELD_BYTES).unwrap_or(0));
    let stored: Vec<(&Sample, Depth)> = samples.iter().map(|s| (s, depth_of(s))).collect();
    for &(sample, depth) in &stored {
        write_sample_header(writer, sample, depth);
    }
    for &(sample, depth) in &stored {
        write_sample_data(writer, sample.data(), depth);
    }
}

struct EnvelopeFields {
    points: [(u16, u16); MAX_ENVELOPE_POINTS],
    settings: EnvelopeSettings,
}

fn envelope_fields(envelope: Option<&Envelope>) -> EnvelopeFields {
    let mut points = [(0_u16, 0_u16); MAX_ENVELOPE_POINTS];
    let Some(env) = envelope else {
        return EnvelopeFields {
            points,
            settings: EnvelopeSettings {
                point_count: 0,
                sustain_point: 0,
                loop_start: 0,
                loop_end: 0,
                flags: 0,
            },
        };
    };
    for (slot, point) in points.iter_mut().zip(env.points().iter()) {
        *slot = (point.tick, u16::from(point.value.get()));
    }
    let sustain = env.sustain_point();
    let (loop_start, loop_end, loop_flag) = match env.loop_range() {
        Some(range) => (range.start(), range.end(), ENVELOPE_LOOP),
        None => (0, 0, 0),
    };
    let flags = ENVELOPE_ON
        | if sustain.is_some() {
            ENVELOPE_SUSTAIN
        } else {
            0
        }
        | loop_flag;
    EnvelopeFields {
        points,
        settings: EnvelopeSettings {
            point_count: low_u8_usize(env.points().len()),
            sustain_point: sustain.unwrap_or(0),
            loop_start,
            loop_end,
            flags,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Depth {
    Bits8,
    Bits16,
}

// 8-bit if all frames fit signed 8-bit (no -0), else 16-bit.
fn depth_of(sample: &Sample) -> Depth {
    if sample.data().iter().copied().all(fits_signed_8_bit) {
        Depth::Bits8
    } else {
        Depth::Bits16
    }
}

// Lengths and loops are in bytes (not frames).
fn write_sample_header(writer: &mut ByteWriter, sample: &Sample, depth: Depth) {
    let bytes_per_frame: u32 = match depth {
        Depth::Bits8 => 1,
        Depth::Bits16 => 2,
    };
    let (relative_note, finetune) = match sample.tuning() {
        Tuning::Relative {
            relative_note,
            finetune,
        } => (relative_note, finetune),
        Tuning::MiddleC { .. } => (0, 0),
    };
    let (loop_type_bits, loop_start, loop_length) = match sample.loop_() {
        SampleLoop::None => (LOOP_NONE, 0_u32, 0_u32),
        SampleLoop::Forward(span) => (LOOP_FORWARD, span.start(), span.length().get()),
        SampleLoop::PingPong(span) => (LOOP_PINGPONG, span.start(), span.length().get()),
    };
    writer.u32_le(low_u32_usize(sample.data().len()).wrapping_mul(bytes_per_frame));
    writer.u32_le(loop_start.wrapping_mul(bytes_per_frame));
    writer.u32_le(loop_length.wrapping_mul(bytes_per_frame));
    writer.u8(trunc_u8_wrap(sample.volume().get()));
    writer.i8(finetune);
    let bit_16 = match depth {
        Depth::Bits8 => 0,
        Depth::Bits16 => SAMPLE_16_BIT,
    };
    writer.u8(loop_type_bits | bit_16);
    writer.u8(sample.panning().unwrap_or(0));
    writer.i8(relative_note);
    writer.u8(0); // reserved
    writer.text(sample.name(), NAME_BYTES);
}

// Delta-encoded wrapping PCM.
fn write_sample_data(writer: &mut ByteWriter, data: &[f32], depth: Depth) {
    let steps = match depth {
        Depth::Bits8 => f64::from(STEPS_8),
        Depth::Bits16 => f64::from(STEPS_16),
    };
    let mut previous: i32 = 0;
    for &frame in data {
        let level = round_i32(f64::from(frame) * steps);
        let delta = level.wrapping_sub(previous);
        match depth {
            Depth::Bits8 => {
                let byte = u8::try_from(delta.rem_euclid(256)).unwrap_or(0);
                writer.u8(byte);
            }
            Depth::Bits16 => {
                let word = u16::try_from(delta.rem_euclid(65_536)).unwrap_or(0);
                writer.u16_le(word);
            }
        }
        previous = level;
    }
}
