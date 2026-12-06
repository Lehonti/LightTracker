use alloc::vec::Vec;
use core::fmt;

use lighttracker_wav::QuantizeError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeError {
    ChannelLengthMismatch {
        left: usize,
        right: usize,
    },
    FrameLimitExceeded {
        frames: u64,
        max_frames: u64,
    },
    Quantize(QuantizeError),
    InvalidSampleRate(u32),
    InvalidSeed(u32),
    AlreadyFinished,
    /// Input exceeds the format's coarsest quantization step (not audio in `[-1, 1]`).
    BeyondFormat,
    Codec(&'static str),
    /// Format disabled in this build (Ogg Vorbis requires the `vorbis` feature).
    Unavailable,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::ChannelLengthMismatch { left, right } => {
                write!(f, "channels differ in length: {left} and {right}")
            }
            Self::FrameLimitExceeded { frames, max_frames } => {
                write!(f, "{frames} frames exceed the format's {max_frames}")
            }
            Self::Quantize(error) => write!(f, "{error}"),
            Self::InvalidSampleRate(rate) => write!(f, "the format cannot carry {rate} Hz"),
            Self::InvalidSeed(seed) => {
                write!(f, "the dither seed {seed} is not a non-zero 32-bit value")
            }
            Self::AlreadyFinished => f.write_str("the encoder was written after it finished"),
            Self::BeyondFormat => {
                f.write_str("the frames are beyond what the format can code: not audio in [-1, 1]")
            }
            Self::Codec(what) => f.write_str(what),
            Self::Unavailable => f.write_str("this build does not encode the format"),
        }
    }
}

impl core::error::Error for EncodeError {}

impl From<QuantizeError> for EncodeError {
    fn from(error: QuantizeError) -> Self {
        Self::Quantize(error)
    }
}

pub(crate) fn check_write_chunk(
    finished: bool,
    left: &[f32],
    right: &[f32],
    check_finite: bool,
) -> Result<(), EncodeError> {
    if finished {
        return Err(EncodeError::AlreadyFinished);
    }
    if left.len() != right.len() {
        return Err(EncodeError::ChannelLengthMismatch {
            left: left.len(),
            right: right.len(),
        });
    }
    if check_finite
        && let Some(&sample) = left.iter().chain(right).find(|sample| !sample.is_finite())
    {
        return Err(EncodeError::Quantize(QuantizeError::NonFiniteSample {
            bits: sample.to_bits(),
        }));
    }
    Ok(())
}

/// Output file layout: `head` (from `finish_into`), then all `write_into` bytes, then `finish_into`'s tail.
pub trait StreamEncoder {
    /// Constant byte length of the head before first write and after finish, for reserving space.
    fn head_len(&self) -> usize;

    /// Head when known upfront (sized WAV, headerless Ogg), for non-seekable sinks; `None` if finalized at end.
    fn head_before_body(&self) -> Option<Vec<u8>> {
        None
    }

    /// Encodes stereo frames in `[-1, 1]`, appending completed bytes to `out`.
    ///
    /// # Errors
    /// Returns [`EncodeError`] on unequal channel lengths, non-finite samples, frame-limit overflow, or a finished stream.
    fn write_into(
        &mut self,
        left: &[f32],
        right: &[f32],
        out: &mut Vec<u8>,
    ) -> Result<(), EncodeError>;

    /// Flushes final bytes to `out` and returns the head (`head_len` bytes). Call once.
    ///
    /// # Errors
    /// Returns [`EncodeError::AlreadyFinished`] if called more than once.
    fn finish_into(&mut self, out: &mut Vec<u8>) -> Result<Vec<u8>, EncodeError>;
}
