use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lighttracker_engine::{f64_to_f32, round_half_up};

use crate::charsets::{Charset, encode_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XorShift32 {
    state: u32,
}

impl XorShift32 {
    /// Seed `0` maps to `0x6d2b_79f5`.
    #[must_use]
    pub const fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0x6d2b_79f5 } else { seed },
        }
    }

    pub const fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        x
    }

    /// Range `0..limit`, or `0` when `limit <= 1`.
    pub const fn next_bounded(&mut self, limit: u32) -> u32 {
        if limit <= 1 {
            return 0;
        }
        self.next_u32() % limit
    }

    /// Range `0..limit`, or `0` when `limit <= 1`.
    pub fn next_usize(&mut self, limit: usize) -> usize {
        if limit <= 1 {
            return 0;
        }
        let lim = u32::try_from(limit).unwrap_or(u32::MAX);
        usize::try_from(self.next_bounded(lim)).unwrap_or(0)
    }

    pub const fn next_bool(&mut self) -> bool {
        (self.next_u32() & 1) == 1
    }
}

pub fn latin1_label(rng: &mut XorShift32, max_len: usize) -> String {
    let len = rng.next_usize(max_len.saturating_add(1));
    if len == 0 {
        return String::new();
    }
    const ALPHABET: [u8; 16] = [
        0x41, 0x42, 0x43, 0x61, 0x62, 0x63, 0x30, 0x31, 0x2d, 0x5f, 0xa0, 0xc4, 0xd6, 0xe9, 0xfc,
        0xff,
    ];
    let mut codes = Vec::with_capacity(len);
    for i in 0..len {
        if i + 1 < len && rng.next_bounded(6) == 0 {
            codes.push(0x20_u8);
        } else {
            let pick = rng.next_usize(ALPHABET.len());
            codes.push(ALPHABET.get(pick).copied().unwrap_or(0x41));
        }
    }
    if let Some(last) = codes.last_mut()
        && (*last == 0x20 || *last == 0xa0)
    {
        *last = 0xe9;
    }
    codes.into_iter().map(char::from).collect()
}

/// Exact 8-bit or 16-bit signed PCM levels in `[-1.0, 1.0)`.
pub fn build_pcm_levels(rng: &mut XorShift32, frame_count: usize, force_16_bit: bool) -> Vec<f32> {
    let mut data = Vec::with_capacity(frame_count);
    if force_16_bit {
        for _ in 0..frame_count {
            let mag = i32::try_from(rng.next_bounded(32_768)).unwrap_or(0) * 2 + 1;
            let signed = if rng.next_bool() { mag } else { -mag }.clamp(-32_768, 32_767);
            data.push(f64_to_f32(f64::from(signed) / 32_768.0));
        }
    } else {
        for _ in 0..frame_count {
            let level = i32::try_from(rng.next_bounded(256)).unwrap_or(0) - 128;
            data.push(if level == 0 {
                0.0
            } else {
                f64_to_f32(f64::from(level) / 128.0)
            });
        }
    }
    data
}

/// True for exact `k / 128.0` (`k` in `-128..=127`), rejecting `-0.0`.
#[must_use]
pub fn fits_signed_8_bit(frame: f32) -> bool {
    if frame.to_bits() == (-0.0_f32).to_bits() {
        return false;
    }
    let scaled = f64::from(frame) * 128.0;
    scaled.is_finite()
        && scaled.fract().to_bits() == 0.0_f64.to_bits()
        && (-128.0..128.0).contains(&scaled)
}

/// Half-up (`floor(x + 0.5)`), saturating to `i32`; non-finite maps to `0`.
#[must_use]
#[expect(
    clippy::as_conversions,
    reason = "clamped finite rounded f64 converts losslessly to i32"
)]
pub fn round_i32(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    let rounded = round_half_up(value);
    rounded.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

/// Saturating toward zero; non-finite maps to `0`.
#[must_use]
#[expect(
    clippy::as_conversions,
    reason = "clamped finite f64 converts losslessly to i32"
)]
pub fn trunc_i32(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    value
        .trunc()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

#[must_use]
#[expect(
    clippy::as_conversions,
    reason = "fixture indices and sample counts are far below 2^53"
)]
pub const fn usize_to_f64(v: usize) -> f64 {
    v as f64
}

#[must_use]
#[expect(
    clippy::as_conversions,
    reason = "fixture frame counts are far below 2^53"
)]
pub const fn u64_to_f64(v: u64) -> f64 {
    v as f64
}

/// Clamped to `0..=u32::MAX`; negative or non-finite maps to `0`.
#[must_use]
#[expect(
    clippy::as_conversions,
    reason = "clamped non-negative finite f64 converts safely to usize"
)]
pub fn f64_to_usize_trunc(v: f64) -> usize {
    if !v.is_finite() || v <= 0.0 {
        return 0;
    }
    v.trunc().min(4_294_967_295.0) as usize
}

/// Half-up rounded, wrapped to low 8 bits.
#[must_use]
pub fn round_u8_wrap(value: f64) -> u8 {
    let n = round_i32(value);
    u8::try_from(n.rem_euclid(256)).unwrap_or(0)
}

/// Half-up rounded, wrapped to low 16 bits.
#[must_use]
pub fn round_u16_wrap(value: f64) -> u16 {
    let n = round_i32(value);
    u16::try_from(n.rem_euclid(65_536)).unwrap_or(0)
}

#[must_use]
pub fn low_u8_usize(value: usize) -> u8 {
    u8::try_from(value & 0xff).unwrap_or(0)
}

#[must_use]
pub fn low_u16_usize(value: usize) -> u16 {
    u16::try_from(value & 0xffff).unwrap_or(0)
}

#[must_use]
pub fn low_u32_usize(value: usize) -> u32 {
    u32::try_from(value & 0xffff_ffff).unwrap_or(0)
}

#[derive(Debug, Clone)]
pub struct ByteWriter {
    charset: Charset,
    bytes: Vec<u8>,
}

impl ByteWriter {
    #[must_use]
    pub fn new(charset: Charset) -> Self {
        Self {
            charset,
            bytes: Vec::with_capacity(4096),
        }
    }

    #[must_use]
    pub fn cp437() -> Self {
        Self::new(Charset::Cp437)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    pub fn i8(&mut self, value: i8) {
        self.bytes.push(value.to_ne_bytes()[0]);
    }

    pub fn u16_le(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn i16_le(&mut self, value: i16) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn u16_be(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_be_bytes());
    }

    pub fn u32_le(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn raw(&mut self, source: &[u8]) {
        self.bytes.extend_from_slice(source);
    }

    /// Writes `length` bytes, zero-padding or truncating `source`.
    pub fn bytes(&mut self, source: &[u8], length: usize) {
        let take = source.len().min(length);
        if let Some(head) = source.get(..take) {
            self.bytes.extend_from_slice(head);
        }
        if length > take {
            self.zeros(length - take);
        }
    }

    pub fn zeros(&mut self, length: usize) {
        self.bytes
            .resize(self.bytes.len().saturating_add(length), 0);
    }

    /// # Errors
    /// Fails if current length exceeds `offset`.
    pub fn zeros_to(&mut self, offset: usize) -> Result<(), String> {
        if offset < self.bytes.len() {
            return Err(format!(
                "the writer is at {}, past {offset}",
                self.bytes.len()
            ));
        }
        self.zeros(offset - self.bytes.len());
        Ok(())
    }

    /// Encodes `text` into `length` bytes, NUL-padded or truncated.
    pub fn text(&mut self, text: &str, length: usize) {
        let encoded = encode_text(text, length, self.charset);
        self.bytes.extend_from_slice(&encoded);
    }

    /// # Errors
    /// Fails if `offset + 4` overflows or exceeds the buffer length.
    pub fn patch_u32_le(&mut self, offset: usize, value: u32) -> Result<(), String> {
        let end = offset
            .checked_add(4)
            .ok_or_else(|| String::from("patch_u32_le offset overflow"))?;
        let slot = self
            .bytes
            .get_mut(offset..end)
            .ok_or_else(|| format!("patch_u32_le offset {offset} out of bounds"))?;
        slot.copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }
}

/// Temporary directory removed on drop.
#[derive(Debug)]
pub struct TempDir {
    path: PathBuf,
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

impl TempDir {
    /// Creates a unique directory under `std::env::temp_dir()`.
    ///
    /// # Errors
    /// Fails if creation fails or 64 candidate names collide.
    pub fn new(prefix: &str) -> Result<Self, String> {
        let pid = std::process::id();
        let base = std::env::temp_dir();
        for _ in 0..64 {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = base.join(format!("{prefix}{pid}-{seq}"));
            match fs::create_dir(&candidate) {
                Ok(()) => return Ok(Self { path: candidate }),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(format!(
                        "failed to create temp dir '{}': {err}",
                        candidate.display()
                    ));
                }
            }
        }
        Err(format!("exhausted temp dir candidates for '{prefix}'"))
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
