use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::pcm16::{
    QuantizeError, SeedError, Xorshift32, interleave_little_endian, quantize_stereo,
};

/// Default export sample rate (Hz).
pub const EXPORT_RATE: u32 = 48_000;

pub const EXPORT_BLOCK_FRAMES: usize = 8_192;

const WAV_BYTES_PER_FRAME: u32 = 4;
const RIFF_OVERHEAD: u32 = 36;
const FMT_CHUNK_BYTES: u32 = 16;
const WAVE_FORMAT_PCM: u16 = 1;

pub const WAV_HEADER_BYTES: usize = 44;

/// Max stereo 16-bit frames fitting a 32-bit RIFF size (`floor((u32::MAX - 36) / 4)`).
pub const WAV_MAX_FRAMES: u64 = 1_073_741_814;

/// Max stereo 16-bit sample rate (Hz) whose byte rate fits `u32`.
pub const WAV_MAX_SAMPLE_RATE: u32 = 1_073_741_823;

const SEGMENT_FRAMES: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WavError {
    InvalidSampleRate(u32),
    InvalidSeed(SeedError),
    FrameLimitExceeded { frames: u64, max_frames: u64 },
    ChannelLengthMismatch { left: usize, right: usize },
    FrameCountMismatch { expected: u64, written: u64 },
    Quantize(QuantizeError),
}

impl fmt::Display for WavError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSampleRate(rate) => write!(
                f,
                "WAV sample rate {rate} must be an integer in 1..={WAV_MAX_SAMPLE_RATE}"
            ),
            Self::InvalidSeed(err) => fmt::Display::fmt(err, f),
            Self::FrameLimitExceeded { frames, max_frames } => write!(
                f,
                "WAV holds at most {max_frames} stereo 16-bit frames (got {frames})"
            ),
            Self::ChannelLengthMismatch { left, right } => {
                write!(f, "stereo channels differ in length: {left} and {right}")
            }
            Self::FrameCountMismatch { expected, written } => write!(
                f,
                "WAV stream frame count mismatch: header declared {expected} frames, wrote {written}"
            ),
            Self::Quantize(err) => fmt::Display::fmt(err, f),
        }
    }
}

impl core::error::Error for WavError {}

impl From<SeedError> for WavError {
    fn from(value: SeedError) -> Self {
        Self::InvalidSeed(value)
    }
}

impl From<QuantizeError> for WavError {
    fn from(value: QuantizeError) -> Self {
        Self::Quantize(value)
    }
}

/// Total stereo 16-bit WAV byte length (`44 + 4 * frames`).
///
/// # Errors
/// Returns [`WavError::FrameLimitExceeded`] when `frames > WAV_MAX_FRAMES`.
pub const fn wav_byte_len(frames: u64) -> Result<u64, WavError> {
    if frames > WAV_MAX_FRAMES {
        return Err(WavError::FrameLimitExceeded {
            frames,
            max_frames: WAV_MAX_FRAMES,
        });
    }
    Ok(44 + frames * 4)
}

fn write_at(head: &mut [u8; WAV_HEADER_BYTES], offset: usize, bytes: &[u8]) {
    let end = offset.saturating_add(bytes.len());
    if let Some(slot) = head.get_mut(offset..end) {
        slot.copy_from_slice(bytes);
    }
}

fn wav_head(sample_rate: u32, data_bytes: u32) -> [u8; WAV_HEADER_BYTES] {
    const CHANNELS: u16 = 2;
    const BITS_PER_SAMPLE: u16 = 16;
    const BLOCK_ALIGN: u16 = 4;
    let byte_rate = sample_rate.saturating_mul(WAV_BYTES_PER_FRAME);
    let riff_size = RIFF_OVERHEAD.saturating_add(data_bytes);

    let mut head = [0_u8; WAV_HEADER_BYTES];
    write_at(&mut head, 0, b"RIFF");
    write_at(&mut head, 4, &riff_size.to_le_bytes());
    write_at(&mut head, 8, b"WAVE");
    write_at(&mut head, 12, b"fmt ");
    write_at(&mut head, 16, &FMT_CHUNK_BYTES.to_le_bytes());
    write_at(&mut head, 20, &WAVE_FORMAT_PCM.to_le_bytes());
    write_at(&mut head, 22, &CHANNELS.to_le_bytes());
    write_at(&mut head, 24, &sample_rate.to_le_bytes());
    write_at(&mut head, 28, &byte_rate.to_le_bytes());
    write_at(&mut head, 32, &BLOCK_ALIGN.to_le_bytes());
    write_at(&mut head, 34, &BITS_PER_SAMPLE.to_le_bytes());
    write_at(&mut head, 36, b"data");
    write_at(&mut head, 40, &data_bytes.to_le_bytes());
    head
}

#[derive(Debug)]
pub struct WavStreamWriter {
    sample_rate: u32,
    random: Xorshift32,
    segment_left: Box<[i16]>,
    segment_right: Box<[i16]>,
    expected_frames: Option<u64>,
    upfront_header: Option<[u8; WAV_HEADER_BYTES]>,
    frames_written: u64,
}

impl WavStreamWriter {
    /// Pass `expected_frames = Some(n)` for header-first streaming (`finish` enforces exact count), or `None` for buffered length.
    ///
    /// # Errors
    /// Returns [`WavError::InvalidSampleRate`], [`WavError::InvalidSeed`], or [`WavError::FrameLimitExceeded`].
    pub fn new(
        sample_rate: u32,
        seed: u32,
        expected_frames: Option<u64>,
    ) -> Result<Self, WavError> {
        if sample_rate == 0 || sample_rate > WAV_MAX_SAMPLE_RATE {
            return Err(WavError::InvalidSampleRate(sample_rate));
        }
        let random = Xorshift32::new(seed)?;
        let upfront_header = match expected_frames {
            Some(expected) => {
                if expected > WAV_MAX_FRAMES {
                    return Err(WavError::FrameLimitExceeded {
                        frames: expected,
                        max_frames: WAV_MAX_FRAMES,
                    });
                }
                let data_bytes = frames_to_data_bytes(expected)?;
                Some(wav_head(sample_rate, data_bytes))
            }
            None => None,
        };
        Ok(Self {
            sample_rate,
            random,
            segment_left: vec![0_i16; SEGMENT_FRAMES].into_boxed_slice(),
            segment_right: vec![0_i16; SEGMENT_FRAMES].into_boxed_slice(),
            expected_frames,
            upfront_header,
            frames_written: 0,
        })
    }

    #[must_use]
    pub const fn expected_frames(&self) -> Option<u64> {
        self.expected_frames
    }

    /// Upfront 44-byte header if `expected_frames` was set, otherwise reflects frames written so far.
    ///
    /// # Errors
    /// Returns [`WavError::FrameLimitExceeded`] if frames exceed 32-bit RIFF bounds.
    pub fn header(&self) -> Result<[u8; WAV_HEADER_BYTES], WavError> {
        if let Some(head) = self.upfront_header {
            return Ok(head);
        }
        let data_bytes = frames_to_data_bytes(self.frames_written)?;
        Ok(wav_head(self.sample_rate, data_bytes))
    }

    /// Appends `4 * left.len()` little-endian PCM bytes to `out`; leaves `out` truncated back on error.
    ///
    /// # Errors
    /// Returns [`WavError::ChannelLengthMismatch`], [`WavError::FrameLimitExceeded`],
    /// [`WavError::FrameCountMismatch`], or [`WavError::Quantize`].
    pub fn write_block_into(
        &mut self,
        left: &[f32],
        right: &[f32],
        out: &mut Vec<u8>,
    ) -> Result<usize, WavError> {
        if left.len() != right.len() {
            return Err(WavError::ChannelLengthMismatch {
                left: left.len(),
                right: right.len(),
            });
        }
        let block_frames_u64 =
            u64::try_from(left.len()).map_err(|_| WavError::FrameLimitExceeded {
                frames: u64::MAX,
                max_frames: WAV_MAX_FRAMES,
            })?;
        let new_total = self.frames_written.checked_add(block_frames_u64).ok_or(
            WavError::FrameLimitExceeded {
                frames: u64::MAX,
                max_frames: WAV_MAX_FRAMES,
            },
        )?;
        if new_total > WAV_MAX_FRAMES {
            return Err(WavError::FrameLimitExceeded {
                frames: new_total,
                max_frames: WAV_MAX_FRAMES,
            });
        }
        if let Some(expected) = self.expected_frames
            && new_total > expected
        {
            return Err(WavError::FrameCountMismatch {
                expected,
                written: new_total,
            });
        }

        let added_bytes = left
            .len()
            .checked_mul(4)
            .ok_or(WavError::FrameLimitExceeded {
                frames: new_total,
                max_frames: WAV_MAX_FRAMES,
            })?;
        let base_len = out.len();
        let new_len = base_len
            .checked_add(added_bytes)
            .ok_or(WavError::FrameLimitExceeded {
                frames: new_total,
                max_frames: WAV_MAX_FRAMES,
            })?;
        out.resize(new_len, 0);

        let mut from = 0_usize;
        while from < left.len() {
            let count = SEGMENT_FRAMES.min(left.len().saturating_sub(from));
            if let Err(err) = quantize_stereo(
                left,
                right,
                from,
                count,
                &mut self.random,
                &mut self.segment_left,
                &mut self.segment_right,
                0,
            ) {
                out.truncate(base_len);
                return Err(WavError::Quantize(err));
            }
            let at = base_len.saturating_add(from.saturating_mul(4));
            if let Err(err) =
                interleave_little_endian(&self.segment_left, &self.segment_right, count, out, at)
            {
                out.truncate(base_len);
                return Err(WavError::Quantize(err));
            }
            from = from.saturating_add(count);
        }

        self.frames_written = new_total;
        Ok(added_bytes)
    }

    /// Verifies `expected_frames` (when set) and returns the final 44-byte header.
    ///
    /// # Errors
    /// Returns [`WavError::FrameCountMismatch`] or [`WavError::FrameLimitExceeded`].
    pub fn finish(self) -> Result<[u8; WAV_HEADER_BYTES], WavError> {
        if let Some(expected) = self.expected_frames
            && self.frames_written != expected
        {
            return Err(WavError::FrameCountMismatch {
                expected,
                written: self.frames_written,
            });
        }
        let data_bytes = frames_to_data_bytes(self.frames_written)?;
        Ok(wav_head(self.sample_rate, data_bytes))
    }
}

fn frames_to_data_bytes(frames: u64) -> Result<u32, WavError> {
    if frames > WAV_MAX_FRAMES {
        return Err(WavError::FrameLimitExceeded {
            frames,
            max_frames: WAV_MAX_FRAMES,
        });
    }
    let bytes_u64 =
        frames
            .checked_mul(u64::from(WAV_BYTES_PER_FRAME))
            .ok_or(WavError::FrameLimitExceeded {
                frames,
                max_frames: WAV_MAX_FRAMES,
            })?;
    u32::try_from(bytes_u64).map_err(|_| WavError::FrameLimitExceeded {
        frames,
        max_frames: WAV_MAX_FRAMES,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pcm16::DITHER_SEED;

    #[test]
    fn wav_head_encodes_canonical_44_byte_riff_header() {
        let head = wav_head(EXPORT_RATE, 400);
        assert_eq!(head.len(), 44);
        assert_eq!(head.get(0..4), Some(b"RIFF".as_slice()));
        assert_eq!(head.get(4..8), Some(&(436_u32).to_le_bytes()[..]));
        assert_eq!(head.get(8..12), Some(b"WAVE".as_slice()));
        assert_eq!(head.get(12..16), Some(b"fmt ".as_slice()));
        assert_eq!(head.get(16..20), Some(&(16_u32).to_le_bytes()[..]));
        assert_eq!(head.get(20..22), Some(&(1_u16).to_le_bytes()[..]));
        assert_eq!(head.get(22..24), Some(&(2_u16).to_le_bytes()[..]));
        assert_eq!(head.get(24..28), Some(&EXPORT_RATE.to_le_bytes()[..]));
        assert_eq!(head.get(28..32), Some(&(192_000_u32).to_le_bytes()[..]));
        assert_eq!(head.get(32..34), Some(&(4_u16).to_le_bytes()[..]));
        assert_eq!(head.get(34..36), Some(&(16_u16).to_le_bytes()[..]));
        assert_eq!(head.get(36..40), Some(b"data".as_slice()));
        assert_eq!(head.get(40..44), Some(&(400_u32).to_le_bytes()[..]));
    }

    #[test]
    fn header_first_streaming_matches_buffered_across_arbitrary_chunks() -> Result<(), WavError> {
        let total = 5_013_usize;
        let mut left = Vec::with_capacity(total);
        let mut right = Vec::with_capacity(total);
        for i in 0..total {
            let idx = u32::try_from(i).unwrap_or(0);
            let fl = f64::from(idx) / 5_013.0;
            let s_l = libm::sin(fl * 17.0);
            let s_r = libm::sin(fl * 29.0);
            #[expect(
                clippy::as_conversions,
                reason = "test fixture constructs bounded [-1, 1] f32 sine samples"
            )]
            let (sl, sr) = (s_l as f32, s_r as f32);
            left.push(sl);
            right.push(sr);
        }

        let total_u64 = u64::try_from(total).unwrap_or(0);
        let mut streaming = WavStreamWriter::new(EXPORT_RATE, DITHER_SEED, Some(total_u64))?;
        let mut streamed_bytes = Vec::new();
        streamed_bytes.extend_from_slice(&streaming.header()?);
        let chunks = [1_usize, 17, 513, 4096, 386];
        let mut offset = 0_usize;
        for chunk in chunks {
            let end = (offset + chunk).min(total);
            if let (Some(l), Some(r)) = (left.get(offset..end), right.get(offset..end)) {
                let _ = streaming.write_block_into(l, r, &mut streamed_bytes)?;
            }
            offset = end;
        }
        let final_head = streaming.finish()?;
        assert_eq!(streamed_bytes.get(..44), Some(final_head.as_slice()));

        let mut buffered = WavStreamWriter::new(EXPORT_RATE, DITHER_SEED, None)?;
        let mut pcm = Vec::new();
        let _ = buffered.write_block_into(&left, &right, &mut pcm)?;
        let head = buffered.finish()?;
        let mut buffered_bytes = Vec::with_capacity(44 + pcm.len());
        buffered_bytes.extend_from_slice(&head);
        buffered_bytes.extend_from_slice(&pcm);

        assert_eq!(streamed_bytes, buffered_bytes);
        Ok(())
    }

    #[test]
    fn refuses_frame_limit_overflow_and_bad_rate_and_mismatched_stream_len() {
        assert_eq!(
            WavStreamWriter::new(0, DITHER_SEED, None).err(),
            Some(WavError::InvalidSampleRate(0))
        );
        assert_eq!(
            WavStreamWriter::new(WAV_MAX_SAMPLE_RATE + 1, DITHER_SEED, None).err(),
            Some(WavError::InvalidSampleRate(WAV_MAX_SAMPLE_RATE + 1))
        );
        assert_eq!(
            WavStreamWriter::new(EXPORT_RATE, DITHER_SEED, Some(WAV_MAX_FRAMES + 1)).err(),
            Some(WavError::FrameLimitExceeded {
                frames: WAV_MAX_FRAMES + 1,
                max_frames: WAV_MAX_FRAMES,
            })
        );
        let writer = WavStreamWriter::new(EXPORT_RATE, DITHER_SEED, Some(10));
        assert!(writer.is_ok());
        if let Ok(w) = writer {
            assert_eq!(
                w.finish(),
                Err(WavError::FrameCountMismatch {
                    expected: 10,
                    written: 0,
                })
            );
        }
    }
}
