use crate::primitives::{low_u8_usize, low_u16_usize};

/// `(row, pitch, instrument, command_nibble, parameter)`.
pub type RawMtmCell = (u8, u8, u8, u8, u8);

#[derive(Debug, Clone, Default)]
pub struct RawMtmSample {
    pub name: String,
    pub length: u32,
    pub loop_start: u32,
    pub loop_end: u32,
    pub finetune: i8,
    pub volume: u8,
    pub attribute: u8,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct RawMtmFile {
    pub version: u8,
    pub title: String,
    pub last_order: u8,
    pub orders: Vec<u8>,
    pub rows: u8,
    pub channels: u8,
    pub pans: Vec<u8>,
    pub tracks: Vec<Vec<RawMtmCell>>,
    /// Track numbers per channel (padded to 32 channels with 0).
    pub patterns: Vec<Vec<u16>>,
    pub comment_bytes: u16,
    pub samples: Vec<RawMtmSample>,
}

const TRACK_BYTES: usize = 192;

fn write_latin1(out: &mut Vec<u8>, value: &str, length: usize) {
    let mut units = value.encode_utf16();
    for _ in 0..length {
        let byte = units
            .next()
            .map_or(0_u8, |unit| u8::try_from(unit & 0xff).unwrap_or(0));
        out.push(byte);
    }
}

/// Writes fields verbatim without validation (little-endian, Latin-1 NUL-padded).
#[must_use]
pub fn raw_mtm(file: &RawMtmFile) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        66 + file.samples.len() * 37
            + 128
            + file.tracks.len() * TRACK_BYTES
            + file.patterns.len() * 64
            + usize::from(file.comment_bytes),
    );

    write_latin1(&mut out, "MTM", 3);
    out.push(file.version);
    write_latin1(&mut out, &file.title, 20);
    out.extend_from_slice(&low_u16_usize(file.tracks.len()).to_le_bytes());
    out.push(low_u8_usize(file.patterns.len().wrapping_sub(1)));
    out.push(file.last_order);
    out.extend_from_slice(&file.comment_bytes.to_le_bytes());
    out.push(low_u8_usize(file.samples.len()));
    out.push(0);
    out.push(file.rows);
    out.push(file.channels);
    for channel in 0..32 {
        out.push(file.pans.get(channel).copied().unwrap_or(0));
    }

    for sample in &file.samples {
        write_latin1(&mut out, &sample.name, 22);
        out.extend_from_slice(&sample.length.to_le_bytes());
        out.extend_from_slice(&sample.loop_start.to_le_bytes());
        out.extend_from_slice(&sample.loop_end.to_le_bytes());
        out.push(u8::from_le_bytes(sample.finetune.to_le_bytes()));
        out.push(sample.volume);
        out.push(sample.attribute);
    }

    for order in 0..128 {
        out.push(file.orders.get(order).copied().unwrap_or(0));
    }

    for cells in &file.tracks {
        let mut track = [0_u8; TRACK_BYTES];
        for &(row, pitch, instrument, nibble, parameter) in cells {
            let base = usize::from(row) * 3;
            if let Some(slot) = track.get_mut(base..base + 3) {
                slot.copy_from_slice(&[
                    (pitch << 2) | (instrument >> 4),
                    ((instrument & 15) << 4) | nibble,
                    parameter,
                ]);
            }
        }
        out.extend_from_slice(&track);
    }

    for numbers in &file.patterns {
        for channel in 0..32 {
            let num = numbers.get(channel).copied().unwrap_or(0);
            out.extend_from_slice(&num.to_le_bytes());
        }
    }

    out.resize(
        out.len().saturating_add(usize::from(file.comment_bytes)),
        0x20,
    );

    for sample in &file.samples {
        out.extend_from_slice(&sample.data);
    }

    out
}
