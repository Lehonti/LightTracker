use alloc::vec::Vec;

use crate::formats::it::decompress::{Compression, decompress_channel_into};
use crate::formats::reader::ByteReader;
use crate::formats::sample_data::adpcm_levels;

const ADPCM_TABLE_BYTES: usize = 16;

#[derive(Clone, Copy)]
pub(super) struct Pcm {
    pub(super) sixteen_bit: bool,
    pub(super) signed: bool,
    pub(super) big_endian: bool,
    pub(super) delta: bool,
    pub(super) byte_delta: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Encoding {
    Compressed(Compression),
    Adpcm,
    Pcm(Pcm),
}

fn level_8(value: i8) -> f32 {
    f32::from(value) / 128.0_f32
}

fn level_16(value: i16) -> f32 {
    f32::from(value) / 32_768.0_f32
}

fn pcm_channel(reader: &mut ByteReader<'_>, frames: usize, pcm: Pcm) -> Vec<f32> {
    let Pcm {
        sixteen_bit,
        signed,
        big_endian,
        delta,
        byte_delta,
    } = pcm;
    let width = if sixteen_bit { 2 } else { 1 };
    let raw = reader.take_up_to(frames.saturating_mul(width));
    if !sixteen_bit {
        let mut sum = 0_u8;
        return raw
            .iter()
            .map(|&byte| {
                let value = if delta {
                    sum = sum.wrapping_add(byte);
                    sum
                } else if signed {
                    byte
                } else {
                    byte ^ 0x80
                };
                level_8(i8::from_le_bytes([value]))
            })
            .collect();
    }
    let mut sum = 0_u16;
    let mut byte_sum = 0_u8;
    raw.chunks_exact(2)
        .map(|pair| {
            let [first, second] = [
                pair.first().copied().unwrap_or(0),
                pair.get(1).copied().unwrap_or(0),
            ];
            let word = if byte_delta {
                byte_sum = byte_sum.wrapping_add(first);
                let low = byte_sum;
                byte_sum = byte_sum.wrapping_add(second);
                u16::from_le_bytes([low, byte_sum])
            } else if big_endian {
                u16::from_be_bytes([first, second])
            } else {
                u16::from_le_bytes([first, second])
            };
            let value = if byte_delta {
                word
            } else if delta {
                sum = sum.wrapping_add(word);
                sum
            } else if signed {
                word
            } else {
                word ^ 0x8000
            };
            level_16(i16::from_le_bytes(value.to_le_bytes()))
        })
        .collect()
}

// Uncompressed stereo stores the full left channel before right; compressed channels share bytes.
pub(super) fn frames_held(left: usize, encoding: Encoding, channels: usize) -> usize {
    match encoding {
        Encoding::Compressed(_) => left.saturating_mul(8) / channels,
        Encoding::Adpcm => left.saturating_sub(ADPCM_TABLE_BYTES).saturating_mul(2),
        Encoding::Pcm(pcm) => left / if pcm.sixteen_bit { 2 } else { 1 },
    }
}

// Uncompressed stereo right channel starts after claimed left frames; compressed/ADPCM follow sequentially.
pub(super) fn right_channel_at(
    encoding: Encoding,
    data_at: usize,
    claimed: usize,
) -> Option<usize> {
    match encoding {
        Encoding::Pcm(pcm) => Some(
            data_at.saturating_add(claimed.saturating_mul(if pcm.sixteen_bit { 2 } else { 1 })),
        ),
        Encoding::Compressed(_) | Encoding::Adpcm => None,
    }
}

pub(super) fn channel(
    reader: &mut ByteReader<'_>,
    frames: usize,
    encoding: Encoding,
) -> (Vec<f32>, bool) {
    let mut levels = match encoding {
        Encoding::Compressed(compression) => {
            let mut levels = Vec::new();
            let written = decompress_channel_into(reader, frames, compression, |value| {
                let sample = if compression.sixteen_bit {
                    level_16(value)
                } else {
                    level_8(i8::try_from(value).unwrap_or(0))
                };
                levels.push(sample);
            });
            levels.resize(frames, 0.0);
            return (levels, written == frames);
        }
        Encoding::Adpcm => adpcm_levels(reader, frames),
        Encoding::Pcm(pcm) => pcm_channel(reader, frames, pcm),
    };
    let whole = levels.len() == frames;
    levels.resize(frames, 0.0);
    (levels, whole)
}
