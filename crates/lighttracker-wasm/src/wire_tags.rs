pub(crate) const MAGIC_PARSED: [u8; 5] = *b"LTWP\x01";
pub(crate) const MAGIC_ERROR: [u8; 5] = *b"LTWE\x01";
pub(crate) const MAGIC_CELL_WORDS: [u8; 5] = *b"LTWS\x01";
pub(crate) const MAGIC_PASS: [u8; 5] = *b"LTWT\x01";

pub(crate) const OPT_NONE: u8 = 0;
pub(crate) const OPT_SOME: u8 = 1;

pub(crate) const LOOP_NONE: u8 = 0;
pub(crate) const LOOP_FORWARD: u8 = 1;
pub(crate) const LOOP_PINGPONG: u8 = 2;

pub(crate) const TUNING_RELATIVE: u8 = 0;
pub(crate) const TUNING_MIDDLE_C: u8 = 1;

// Exact for values within 2^53 - 1 without `as` casts.
#[must_use]
pub(crate) fn u64_to_f64(value: u64) -> f64 {
    let hi = u32::try_from(value >> 32).unwrap_or(u32::MAX);
    let lo = u32::try_from(value & 0xFFFF_FFFF).unwrap_or(u32::MAX);
    f64::from(hi) * 4_294_967_296.0 + f64::from(lo)
}

#[must_use]
pub(crate) fn i64_to_f64(value: i64) -> f64 {
    let magnitude = u64_to_f64(value.unsigned_abs());
    if value < 0 { -magnitude } else { magnitude }
}

#[must_use]
pub(crate) fn usize_to_f64(value: usize) -> f64 {
    u64_to_f64(u64::try_from(value).unwrap_or(u64::MAX))
}

#[derive(Debug, Default)]
pub(crate) struct WireWriter {
    buf: Vec<u8>,
}

impl WireWriter {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self { buf: Vec::new() }
    }

    #[must_use]
    pub(crate) fn into_vec(self) -> Vec<u8> {
        self.buf
    }

    pub(crate) fn put_bytes(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    pub(crate) fn put_u8(&mut self, value: u8) {
        self.buf.push(value);
    }

    pub(crate) fn put_u16(&mut self, value: u16) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn put_f32_slice(&mut self, frames: &[f32]) {
        self.put_usize_as_u32(frames.len());
        let start = self.buf.len();
        let byte_len = frames.len().saturating_mul(4);
        self.buf.resize(start.saturating_add(byte_len), 0);
        if let Some(target) = self.buf.get_mut(start..) {
            for (chunk, &frame) in target.chunks_exact_mut(4).zip(frames) {
                chunk.copy_from_slice(&frame.to_bits().to_le_bytes());
            }
        }
    }

    pub(crate) fn put_f64_bits(&mut self, value: f64) {
        self.put_bytes(&value.to_bits().to_le_bytes());
    }

    pub(crate) fn put_f64_slice_from<T: Copy + Into<f64>>(&mut self, items: &[T]) {
        self.put_usize_as_u32(items.len());
        for &item in items {
            self.put_f64_bits(item.into());
        }
    }

    pub(crate) fn put_usize_as_u32(&mut self, len: usize) {
        self.put_bytes(&u32::try_from(len).unwrap_or(u32::MAX).to_le_bytes());
    }

    pub(crate) fn put_str(&mut self, text: &str) {
        self.put_usize_as_u32(text.len());
        self.put_bytes(text.as_bytes());
    }
}
