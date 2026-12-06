use crate::primitives::{low_u8_usize, low_u16_usize};

/// 4-byte cell or 1-byte shorthand (`0xfb`/`0xfc`/`0xfd`).
pub type RawStmCell = Vec<u8>;

/// Normally 256 cells (64 rows × 4 channels).
pub type RawStmPattern = Vec<RawStmCell>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawStmSample {
    pub name: String,
    pub zero: u8,
    pub length: u16,
    pub loop_start: u16,
    pub loop_end: u16,
    pub volume: u8,
    pub rate: u16,
    pub data: Vec<u8>,
    /// Data offset in paragraphs; `None` packs after patterns.
    pub paragraph: Option<u16>,
}

impl Default for RawStmSample {
    fn default() -> Self {
        Self {
            name: String::new(),
            zero: 0,
            length: 0,
            loop_start: 0,
            loop_end: 0xffff,
            volume: 0,
            rate: 8363,
            data: Vec::new(),
            paragraph: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawStmFile {
    pub title: String,
    pub tracker: String,
    pub eof: u8,
    pub file_type: u8,
    pub major: u8,
    pub minor: u8,
    pub tempo: u8,
    pub global_volume: u8,
    pub samples: Vec<RawStmSample>,
    pub orders: Vec<u8>,
    pub patterns: Vec<RawStmPattern>,
}

impl Default for RawStmFile {
    fn default() -> Self {
        Self {
            title: String::new(),
            tracker: String::from("!Scream!"),
            eof: 0x1a,
            file_type: 2,
            major: 2,
            minor: 21,
            tempo: 0x60,
            global_volume: 64,
            samples: Vec::new(),
            orders: Vec::new(),
            patterns: Vec::new(),
        }
    }
}

fn push_u16_le(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_latin1(out: &mut Vec<u8>, value: &str, length: usize) {
    let mut chars = value.chars();
    for _ in 0..length {
        let byte = chars
            .next()
            .map_or(0_u8, |ch| u8::try_from(u32::from(ch) & 0xff).unwrap_or(0));
        out.push(byte);
    }
}

/// Writes fields verbatim without validation (little-endian, Latin-1 NUL-padded).
#[must_use]
pub fn raw_stm(file: &RawStmFile) -> Vec<u8> {
    let mut out = Vec::new();
    push_latin1(&mut out, &file.title, 20);
    push_latin1(&mut out, &file.tracker, file.tracker.chars().count());
    out.push(file.eof);
    out.push(file.file_type);
    out.push(file.major);
    out.push(file.minor);
    out.push(file.tempo);
    out.push(low_u8_usize(file.patterns.len()));
    out.push(file.global_volume);
    if out.len() < 48 {
        out.resize(48, 0);
    }
    let order_slots: usize = if file.minor == 0 { 64 } else { 128 };
    let pattern_bytes: usize = file
        .patterns
        .iter()
        .map(|cells| cells.iter().map(Vec::len).sum::<usize>())
        .sum();
    let mut at = 48_usize
        .saturating_add(31 * 32)
        .saturating_add(order_slots)
        .saturating_add(pattern_bytes);
    let mut paragraphs = Vec::with_capacity(file.samples.len());
    for sample in &file.samples {
        if let Some(paragraph) = sample.paragraph {
            paragraphs.push(usize::from(paragraph));
        } else {
            let paragraph = at.div_ceil(16);
            at = paragraph
                .saturating_mul(16)
                .saturating_add(sample.data.len());
            paragraphs.push(paragraph);
        }
    }
    for slot in 0..31_usize {
        let sample = file.samples.get(slot);
        push_latin1(&mut out, sample.map_or("", |s| s.name.as_str()), 12);
        out.push(sample.map_or(0, |s| s.zero));
        out.push(0);
        push_u16_le(
            &mut out,
            low_u16_usize(paragraphs.get(slot).copied().unwrap_or(0)),
        );
        push_u16_le(&mut out, sample.map_or(0, |s| s.length));
        push_u16_le(&mut out, sample.map_or(0, |s| s.loop_start));
        push_u16_le(&mut out, sample.map_or(0xffff, |s| s.loop_end));
        out.push(sample.map_or(0, |s| s.volume));
        out.push(0);
        push_u16_le(&mut out, sample.map_or(8363, |s| s.rate));
        out.extend_from_slice(&[0_u8; 6]);
    }
    for order in 0..order_slots {
        out.push(file.orders.get(order).copied().unwrap_or(99));
    }
    for cells in &file.patterns {
        for cell in cells {
            out.extend_from_slice(cell);
        }
    }
    for (index, sample) in file.samples.iter().enumerate() {
        let target = paragraphs
            .get(index)
            .copied()
            .unwrap_or(0)
            .saturating_mul(16);
        if out.len() < target {
            out.resize(target, 0);
        }
        out.extend_from_slice(&sample.data);
    }
    out
}
