//! Audio export encoders alongside WAV: FLAC, MP3, and Ogg Vorbis (behind the default `vorbis` feature),
//! writing bit-identical files across CLI, desktop, and web (`#![no_std]` with `alloc`).
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod bit_writer;
mod convert;
mod encoder;
mod flac;
mod flac_rice;
mod flac_subframe;
mod format;
mod md5;
mod mp3;
mod mp3_filterbank;
mod mp3_huffman;
mod mp3_mdct;
mod mp3_quantize;
mod mp3_tables;
mod powers;
mod trig;
#[cfg(feature = "vorbis")]
mod vorbis;

pub use encoder::{EncodeError, StreamEncoder};
pub use format::ExportFormat;
