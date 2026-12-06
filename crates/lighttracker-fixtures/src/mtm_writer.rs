use std::collections::HashMap;

use lighttracker_engine::{
    CELL_BYTES, CellField, Instrument, Module, Pattern, Sample, SampleLoop, Tuning,
};

use crate::commands::mtm_nibble_of;
use crate::primitives::{
    ByteWriter, fits_signed_8_bit, low_u8_usize, low_u16_usize, low_u32_usize, round_i32,
    round_u8_wrap, round_u16_wrap, trunc_i32,
};
use crate::song::verify_written_module;

pub const MTM_TRACKER: &str = "MultiTracker 1.0";

const CHANNEL_SLOTS: usize = 32;
const HEADER_BYTES: usize = 66;
const ORDER_SLOTS: usize = 128;
const PITCH_OF_C4: u8 = 24;
const PITCH_SHIFT: u8 = 2;
const SAMPLE_16_BIT: u8 = 1;
const SAMPLE_HEADER_BYTES: usize = 37;
const SAMPLE_NAME_BYTES: usize = 22;
const SIGNATURE: &str = "MTM";
const TITLE_BYTES: usize = 20;
const TRACK_CELL_BYTES: usize = 3;
const TRACK_ROWS: usize = 64;
const TRACK_BYTES: usize = TRACK_ROWS * TRACK_CELL_BYTES;

const VERSION: u8 = 0x10;
// Engine note offset for MTM pitch 0 (C-4 = 49, MTM C-4 = 24).
const NOTE_OF_PITCH: u8 = 49 - PITCH_OF_C4;
const STEPS_8: f64 = 128.0;
const STEPS_16: f64 = 32_768.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Depth {
    Bits8,
    Bits16,
}

struct EncodedSample {
    bytes: Vec<u8>,
    depth: Depth,
}

/// Serializes and round-trip verifies a MultiTracker 1.0 file with deduplicated 64-row tracks.
///
/// # Errors
/// Fails if `parse_module` rejects, warns on, or differs from `module`.
pub fn write_mtm(module: &Module) -> Result<Vec<u8>, String> {
    let bytes = lay_out(module)?;
    verify_written_module("writeMtm", "MTM", &bytes, module, &[])?;
    Ok(bytes)
}

fn lay_out(module: &Module) -> Result<Vec<u8>, String> {
    let mut tracks: Vec<[u8; TRACK_BYTES]> = Vec::new();
    let mut track_numbers: HashMap<[u8; TRACK_BYTES], u16> = HashMap::new();
    let mut pattern_tracks: Vec<[u16; CHANNEL_SLOTS]> = Vec::with_capacity(module.patterns().len());
    let mod_channels = usize::from(module.channels().get());

    for pattern in module.patterns() {
        let mut slots = [0_u16; CHANNEL_SLOTS];
        for (channel, slot) in slots.iter_mut().enumerate() {
            if channel >= mod_channels {
                *slot = 0;
                continue;
            }
            let track = track_of(pattern, mod_channels, channel);
            if track.iter().all(|&byte| byte == 0) {
                *slot = 0;
                continue;
            }
            let number = if let Some(&existing) = track_numbers.get(&track) {
                existing
            } else {
                tracks.push(track);
                let next = low_u16_usize(tracks.len());
                track_numbers.insert(track, next);
                next
            };
            *slot = number;
        }
        pattern_tracks.push(slots);
    }

    let samples: Vec<EncodedSample> = module.instruments().iter().map(sample_data).collect();
    let mut writer = ByteWriter::cp437();
    writer.text(SIGNATURE, SIGNATURE.len());
    writer.u8(VERSION);
    writer.text(module.title(), TITLE_BYTES);
    writer.u16_le(low_u16_usize(tracks.len()));
    writer.u8(low_u8_usize(module.patterns().len().wrapping_sub(1)));
    writer.u8(low_u8_usize(module.orders().len().wrapping_sub(1)));
    writer.u16_le(0); // comment_bytes
    writer.u8(low_u8_usize(module.instruments().len()));
    writer.u8(0);
    let first_rows = module
        .patterns()
        .first()
        .map_or(TRACK_ROWS, |p| usize::from(p.rows().get()));
    writer.u8(low_u8_usize(first_rows));
    writer.u8(module.channels().get());
    for channel in 0..CHANNEL_SLOTS {
        let pan = module
            .channel_pans()
            .and_then(|pans| pans.get(channel))
            .map_or(128.0, |p| p.get());
        writer.u8(pan_nibble(pan));
    }
    writer.zeros_to(HEADER_BYTES)?;

    for (instrument, data) in module.instruments().iter().zip(samples.iter()) {
        write_sample_header(&mut writer, instrument, data.depth);
    }
    writer.bytes(module.orders(), ORDER_SLOTS);
    for track in &tracks {
        writer.raw(track);
    }
    for numbers in &pattern_tracks {
        for &number in numbers {
            writer.u16_le(number);
        }
    }
    for data in &samples {
        writer.raw(&data.bytes);
    }
    Ok(writer.into_bytes())
}

// Inverse of (16*x + 8) * 255 / 256.
fn pan_nibble(pan: f64) -> u8 {
    let rounded = round_i32(((pan * 256.0) / 255.0 - 8.0) / 16.0);
    u8::try_from(rounded.clamp(0, 15)).unwrap_or(0)
}

fn track_of(pattern: &Pattern, channels: usize, channel: usize) -> [u8; TRACK_BYTES] {
    let mut track = [0_u8; TRACK_BYTES];
    let rows = usize::from(pattern.rows().get()).min(TRACK_ROWS);
    let cells = pattern.cells();
    for row in 0..rows {
        let at = (row * channels + channel) * CELL_BYTES;
        let note = cells
            .get(at + CellField::Note.offset())
            .copied()
            .unwrap_or(0);
        let instrument = cells
            .get(at + CellField::Instrument.offset())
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

        let pitch = if note == 0 {
            0_u8
        } else {
            note.wrapping_sub(NOTE_OF_PITCH)
        };
        let nibble = if effect == 0 && parameter == 0 {
            0_u8
        } else {
            mtm_nibble_of(effect).unwrap_or(0)
        };
        let cell = row * TRACK_CELL_BYTES;
        if let Some(slot) = track.get_mut(cell..cell + TRACK_CELL_BYTES) {
            slot.copy_from_slice(&[
                (pitch << PITCH_SHIFT) | (instrument >> 4),
                ((instrument & 15) << 4) | nibble,
                parameter,
            ]);
        }
    }
    track
}

// Unsigned PCM: 8-bit if all frames fit signed 8-bit (no -0), else 16-bit.
fn sample_data(instrument: &Instrument) -> EncodedSample {
    let data: &[f32] = instrument.samples().first().map_or(&[], Sample::data);
    let fits_8 = data.iter().copied().all(fits_signed_8_bit);
    let depth = if fits_8 { Depth::Bits8 } else { Depth::Bits16 };
    let mut bytes = Vec::with_capacity(
        data.len()
            * match depth {
                Depth::Bits8 => 1,
                Depth::Bits16 => 2,
            },
    );
    match depth {
        Depth::Bits8 => {
            for &level in data {
                bytes.push(round_u8_wrap(f64::from(level) * STEPS_8 + STEPS_8));
            }
        }
        Depth::Bits16 => {
            for &level in data {
                let stored = round_u16_wrap(f64::from(level) * STEPS_16 + STEPS_16);
                bytes.extend_from_slice(&stored.to_le_bytes());
            }
        }
    }
    EncodedSample { bytes, depth }
}

// Loop end is stored 1 byte past the last loop byte (MTM convention).
fn write_sample_header(writer: &mut ByteWriter, instrument: &Instrument, depth: Depth) {
    let sample = instrument.samples().first();
    let frame_bytes_u32: u32 = match depth {
        Depth::Bits8 => 1,
        Depth::Bits16 => 2,
    };
    let frame_bytes_usize: usize = match depth {
        Depth::Bits8 => 1,
        Depth::Bits16 => 2,
    };
    let (loop_start, loop_end) = match sample.map(Sample::loop_) {
        Some(SampleLoop::Forward(span) | SampleLoop::PingPong(span)) => (
            span.start().wrapping_mul(frame_bytes_u32),
            span.end().wrapping_mul(frame_bytes_u32).wrapping_add(1),
        ),
        Some(SampleLoop::None) | None => (0, 0),
    };
    let eighths = match sample.map(Sample::tuning) {
        Some(Tuning::Relative {
            relative_note,
            finetune,
        }) => trunc_i32(f64::from(relative_note) * 8.0 + f64::from(finetune) / 16.0),
        Some(Tuning::MiddleC { .. }) | None => 0,
    };
    let volume = sample.map_or(0_u8, |s| {
        u8::try_from(trunc_i32(s.volume().get()).rem_euclid(256)).unwrap_or(0)
    });

    let mut header = ByteWriter::cp437();
    header.text(instrument.name(), SAMPLE_NAME_BYTES);
    header.u32_le(low_u32_usize(
        sample
            .map_or(0, |s| s.data().len())
            .wrapping_mul(frame_bytes_usize),
    ));
    header.u32_le(loop_start);
    header.u32_le(loop_end);
    header.u8(u8::try_from(eighths.rem_euclid(256)).unwrap_or(0));
    header.u8(volume);
    header.u8(match depth {
        Depth::Bits8 => 0,
        Depth::Bits16 => SAMPLE_16_BIT,
    });
    writer.bytes(header.as_slice(), SAMPLE_HEADER_BYTES);
}
