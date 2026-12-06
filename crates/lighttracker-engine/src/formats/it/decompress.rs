use alloc::vec;
#[cfg(test)]
use alloc::vec::Vec;

use crate::formats::reader::ByteReader;
use crate::model::diagnostics::FilePart;

// IT2.14 integrates deltas once; IT2.15 integrates twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Compression {
    pub(super) sixteen_bit: bool,
    pub(super) it215: bool,
}

struct Depth {
    // Initial block bit-width and max width for method C.
    widest: u32,
    // Method A width-selector bit count.
    selector_bits: u32,
    // Method B escape band: top + band_low ..= top + band_high.
    band_low: i64,
    band_high: i64,
    frames_per_block: usize,
    mask: u32,
}

const EIGHT_BIT: Depth = Depth {
    widest: 9,
    selector_bits: 3,
    band_low: -4,
    band_high: 3,
    frames_per_block: 32_768,
    mask: 0xff,
};

const SIXTEEN_BIT: Depth = Depth {
    widest: 17,
    selector_bits: 4,
    band_low: -8,
    band_high: 7,
    frames_per_block: 16_384,
    mask: 0xffff,
};

// LSB-first bitstream.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn read(&mut self, count: u32) -> Option<u32> {
        let mut value = 0_u32;
        for index in 0..count {
            let byte = *self.bytes.get(self.at / 8)?;
            value |= u32::from((byte >> (self.at % 8)) & 1) << index;
            self.at = self.at.saturating_add(1);
        }
        Some(value)
    }
}

// Escape widths skip the current width (chosen >= width maps to chosen + 1).
const fn changed(chosen: u32, width: u32) -> u32 {
    if chosen >= width { chosen + 1 } else { chosen }
}

const fn sign_extended(raw: u32, width: u32) -> u32 {
    let top = 1_u32 << (width - 1);
    if raw & top == 0 {
        raw
    } else {
        raw.wrapping_sub(top << 1)
    }
}

fn signed(value: u32, sixteen_bit: bool) -> i16 {
    let [low, high, ..] = value.to_le_bytes();
    if sixteen_bit {
        i16::from_le_bytes([low, high])
    } else {
        i16::from(i8::from_le_bytes([low]))
    }
}

// Short/corrupt blocks keep decoded frames so far (libopenmpt).
fn decode_block(block: &[u8], out: &mut [i16], depth: &Depth, compression: Compression) -> usize {
    let mut bits = Bits {
        bytes: block,
        at: 0,
    };
    let (mut once, mut twice) = (0_u32, 0_u32);
    let mut width = depth.widest;
    let mut written = 0_usize;
    while let Some(slot) = out.get_mut(written) {
        if width == 0 || width > depth.widest {
            break;
        }
        let Some(raw) = bits.read(width) else { break };
        let top = 1_u32 << (width - 1);
        let delta = if width <= 6 {
            if raw == top {
                let Some(chosen) = bits.read(depth.selector_bits) else {
                    break;
                };
                width = changed(chosen + 1, width);
                continue;
            }
            sign_extended(raw, width)
        } else if width < depth.widest {
            let band = i64::from(raw) - i64::from(top);
            if (depth.band_low..=depth.band_high).contains(&band) {
                let chosen = u32::try_from(band - depth.band_low + 1).unwrap_or(u32::MAX);
                width = changed(chosen, width);
                continue;
            }
            sign_extended(raw, width)
        } else {
            if raw & top != 0 {
                width = (raw & (top - 1)) + 1;
                continue;
            }
            raw
        };
        once = once.wrapping_add(delta) & depth.mask;
        twice = twice.wrapping_add(once) & depth.mask;
        *slot = signed(
            if compression.it215 { twice } else { once },
            compression.sixteen_bit,
        );
        written += 1;
    }
    written
}

// Reuses one <=64 KiB block buffer so inflated header frame counts do not pre-allocate.
pub(super) fn decompress_channel_into(
    reader: &mut ByteReader<'_>,
    frames: usize,
    compression: Compression,
    mut emit: impl FnMut(i16),
) -> usize {
    let depth = if compression.sixteen_bit {
        &SIXTEEN_BIT
    } else {
        &EIGHT_BIT
    };
    let mut block_buf = vec![0_i16; frames.min(depth.frames_per_block)];
    let mut written = 0_usize;
    while written < frames && reader.left() >= 2 {
        let Ok(size) = reader.u16(FilePart::Header) else {
            break;
        };
        if size == 0 {
            continue;
        }
        let block = reader.take_up_to(usize::from(size));
        let wanted = (frames - written).min(depth.frames_per_block);
        let Some(window) = block_buf.get_mut(..wanted) else {
            break;
        };
        let decoded = decode_block(block, window, depth, compression);
        for &sample in window.get(..decoded).unwrap_or_default() {
            emit(sample);
        }
        written += decoded;
    }
    written
}

#[cfg(test)]
fn decompress_channel(
    reader: &mut ByteReader<'_>,
    frames: usize,
    compression: Compression,
) -> (Vec<i16>, usize) {
    let mut out = Vec::new();
    let written = decompress_channel_into(reader, frames, compression, |sample| out.push(sample));
    out.resize(frames, 0);
    (out, written)
}

#[cfg(test)]
pub(super) mod streams {
    use alloc::vec::Vec;

    pub(crate) fn packed(values: &[(u32, u32)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut at = 0_usize;
        for &(value, width) in values {
            for bit in 0..width {
                if at.is_multiple_of(8) {
                    bytes.push(0);
                }
                if let Some(byte) = bytes.last_mut() {
                    *byte |= u8::try_from((value >> bit) & 1).unwrap_or(0) << (at % 8);
                }
                at += 1;
            }
        }
        bytes
    }

    pub(crate) fn blocks(streams: &[Vec<u8>]) -> Vec<u8> {
        let mut file = Vec::new();
        for stream in streams {
            file.extend_from_slice(&u16::try_from(stream.len()).unwrap_or(0).to_le_bytes());
            file.extend_from_slice(stream);
        }
        file
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::streams::{blocks, packed};
    use super::*;

    const IT214_8: Compression = Compression {
        sixteen_bit: false,
        it215: false,
    };

    #[test]
    fn method_c_deltas_integrate_once_for_it214_and_twice_for_it215() {
        // Width 9 (method C): +5, +5, -3 (253).
        let stream = packed(&[(5, 9), (5, 9), (253, 9)]);
        let file = blocks(&[stream]);
        let once = decompress_channel(&mut ByteReader::new(&file), 3, IT214_8);
        assert_eq!(once, (vec![5, 10, 7], 3));
        let twice = decompress_channel(
            &mut ByteReader::new(&file),
            3,
            Compression {
                sixteen_bit: false,
                it215: true,
            },
        );
        assert_eq!(twice, (vec![5, 15, 22], 3));
    }

    #[test]
    fn escapes_change_the_width_by_method_a_b_and_c() {
        let stream = packed(&[
            (0x100 | 2, 9), // method C: top bit set, width 2 + 1 = 3
            (1, 3),         // +1
            (7, 3),         // -1
            (7, 3),         // -1
            (4, 3),         // method A: raw == top, then a 3-bit selector
            (5, 3),         // 5 + 1 = 6, at or past width 3: width 7
            (50, 7),        // +50
            (64, 7),        // method B: band 0 = 64 - top, width 0 + 4 + 1 = 5, below 7: width 5
            (30, 5),        // -2
        ]);
        let out = decompress_channel(&mut ByteReader::new(&blocks(&[stream])), 5, IT214_8);
        assert_eq!(out, (vec![1, 0, -1, 49, 47], 5));
    }

    #[test]
    fn a_short_block_keeps_its_frames_and_the_next_block_follows_them() {
        let short = packed(&[(5, 9)]);
        let next = packed(&[(1, 9), (1, 9)]);
        let file = blocks(&[Vec::new(), short, next]);
        let out = decompress_channel(&mut ByteReader::new(&file), 4, IT214_8);
        assert_eq!(out, (vec![5, 1, 2, 0], 3));
        let sixteen = packed(&[(0x7fff, 17), (0x10000 | 3, 17), (1, 4)]);
        let out = decompress_channel(
            &mut ByteReader::new(&blocks(&[sixteen])),
            2,
            Compression {
                sixteen_bit: true,
                it215: false,
            },
        );
        assert_eq!(out, (vec![32_767, -32_768], 2));
    }

    #[test]
    fn empty_blocks_emit_zero_samples_without_preallocating_claimed_frames() {
        let zeros = [0_u8; 64];
        let mut emitted = Vec::new();
        let written =
            decompress_channel_into(&mut ByteReader::new(&zeros), 1_000_000, IT214_8, |sample| {
                emitted.push(sample)
            });
        assert_eq!(written, 0);
        assert!(emitted.is_empty());
        assert_eq!(emitted.capacity(), 0);
    }
}
