//! Pure WAV header and TPDF 16-bit PCM quantizer (`#![no_std]` with `alloc`).
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod pcm16;
mod wav;

pub use pcm16::{
    DITHER_SEED, QuantizeError, SeedError, Uint32Source, Xorshift32, interleave_little_endian,
    quantize, quantize_stereo, round_half_up,
};
pub use wav::{
    EXPORT_BLOCK_FRAMES, EXPORT_RATE, WAV_HEADER_BYTES, WAV_MAX_FRAMES, WAV_MAX_SAMPLE_RATE,
    WavError, WavStreamWriter, wav_byte_len,
};
