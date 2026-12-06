use alloc::vec::Vec;
use core::num::NonZeroU32;

use crate::formats::reader::ByteReader;
use crate::model::diagnostics::{InvalidSampleLoopLength, LoopName, ParseWarning, SamplePart};
use crate::model::instrument::SampleLoop;

// Densest IT2.14 stream is 1 bit/frame (8 frames/byte).
const FRAMES_PER_FILE_BYTE: usize = 8;
// ~256 MiB as f32; keeps 64 MiB inputs from expanding to 2 GiB.
const MAX_DECODED_FRAMES: usize = 64 * 1024 * 1024;

pub(super) fn sample_frame_budget(file_bytes: usize) -> usize {
    file_bytes
        .saturating_mul(FRAMES_PER_FILE_BYTE)
        .min(MAX_DECODED_FRAMES)
}

pub(super) fn levels_8(bytes: &[u8], signed: bool) -> Vec<f32> {
    let center = if signed { 0 } else { 0x80 };
    bytes
        .iter()
        .map(|&byte| f32::from(i8::from_le_bytes([byte ^ center])) / 128.0_f32)
        .collect()
}

pub(super) fn levels_16(bytes: &[u8], signed: bool) -> Vec<f32> {
    let center = if signed { 0 } else { 0x80 };
    bytes
        .chunks_exact(2)
        .map(|pair| {
            let low = pair.first().copied().unwrap_or(0);
            let high = pair.get(1).copied().unwrap_or(0);
            f32::from(i16::from_le_bytes([low, high ^ center])) / 32_768.0_f32
        })
        .collect()
}

// 16-byte signed delta table followed by 4-bit step indices (low nibble first).
pub(super) fn adpcm_levels(reader: &mut ByteReader<'_>, frames: usize) -> Vec<f32> {
    let table = reader.take_up_to(16);
    let packed = reader.take_up_to(frames.div_ceil(2));
    let actual = frames.min(packed.len().saturating_mul(2));
    let mut level = 0_u8;
    let mut out = Vec::with_capacity(actual);
    for index in packed
        .iter()
        .flat_map(|&byte| [byte & 0x0f, byte >> 4])
        .take(actual)
    {
        level = level.wrapping_add(table.get(usize::from(index)).copied().unwrap_or(0));
        out.push(f32::from(i8::from_le_bytes([level])) / 128.0_f32);
    }
    out
}

pub(super) fn loop_within(start: u32, end: u32, frames: u32, ping_pong: bool) -> SampleLoop {
    let Some(span) = end.min(frames).checked_sub(start).and_then(NonZeroU32::new) else {
        return SampleLoop::None;
    };
    let made = if ping_pong {
        SampleLoop::ping_pong(start, span)
    } else {
        SampleLoop::forward(start, span)
    };
    made.unwrap_or(SampleLoop::None)
}

pub(super) fn loop_cut(
    name: LoopName,
    (start, end): (u32, u32),
    frames: u32,
    ping_pong: bool,
    what: SamplePart,
    warnings: &mut Vec<ParseWarning>,
) -> SampleLoop {
    if !(start < end && end <= frames)
        && let Ok(loop_length) = InvalidSampleLoopLength::new(i64::from(end) - i64::from(start))
    {
        warnings.push(ParseWarning::SampleLoopOutOfRange {
            what,
            loop_name: name,
            loop_start: start,
            loop_length,
        });
    }
    loop_within(start, end, frames, ping_pong)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adpcm_levels_bounds_allocation_to_available_packed_bytes() {
        let mut empty = ByteReader::new(&[0_u8; 16]);
        let max_frames = usize::try_from(u32::MAX).unwrap_or(usize::MAX / 4);
        let out = adpcm_levels(&mut empty, max_frames);
        assert!(out.is_empty());
        assert_eq!(out.capacity(), 0);

        let mut short = ByteReader::new(&[0_u8; 18]);
        let partial = adpcm_levels(&mut short, 1_000_000);
        assert_eq!(partial.len(), 4);
        assert!(partial.capacity() <= 4);
    }

    #[test]
    fn sample_frame_budget_caps_at_module_ceiling_for_64_mib_files() {
        assert_eq!(sample_frame_budget(4_096), 4_096 * FRAMES_PER_FILE_BYTE);
        assert_eq!(sample_frame_budget(64 * 1024 * 1024), MAX_DECODED_FRAMES);
    }
}
