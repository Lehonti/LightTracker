use crate::primitives::low_u8_usize;

/// `(nibble, parameter)`.
pub type UltStored = (u8, u8);

pub const NO_COMMAND: UltStored = (0, 0);

/// `(note, instrument, first_command, second_command)`.
pub type UltEvent = (u8, u8, UltStored, UltStored);

/// Single event or RLE repeat (`0xfc, count, event`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UltEntry {
    Single(UltEvent),
    Repeat(u8, UltEvent),
}

/// Indexed by pattern.
pub type UltChannelPatterns = Vec<Vec<UltEntry>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawUltSample {
    pub name: String,
    pub loop_start: u32,
    pub loop_end: u32,
    /// Header frame span (`end_addr - start_addr`, independent of `data.len()`).
    pub frames: u32,
    pub volume: u8,
    pub flags: u8,
    pub rate: u16,
    pub finetune: u16,
    pub data: Vec<u8>,
}

impl Default for RawUltSample {
    fn default() -> Self {
        Self {
            name: String::new(),
            loop_start: 0,
            loop_end: 0,
            frames: 0,
            volume: 255,
            flags: 0,
            rate: 8363,
            finetune: 0,
            data: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawUltFile {
    pub version: u8,
    pub title: String,
    pub message_lines: u8,
    pub samples: Vec<RawUltSample>,
    pub orders: Vec<u8>,
    pub channels: u16,
    pub patterns: u16,
    pub pans: Vec<u8>,
    /// `events[channel][pattern]`; trailing rows up to 64 are RLE-padded empty.
    pub events: Vec<UltChannelPatterns>,
}

impl Default for RawUltFile {
    fn default() -> Self {
        Self {
            version: 0x34,
            title: String::new(),
            message_lines: 0,
            samples: Vec::new(),
            orders: vec![0],
            channels: 1,
            patterns: 1,
            pans: vec![7],
            events: Vec::new(),
        }
    }
}

fn push_u16_le(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32_le(out: &mut Vec<u8>, value: u32) {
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

fn write_event(out: &mut Vec<u8>, (note, instrument, first, second): UltEvent) {
    out.push(note);
    out.push(instrument);
    out.push(second.0.wrapping_shl(4) | first.0);
    out.push(first.1);
    out.push(second.1);
}

/// Writes fields verbatim without validation; layout follows `version` (pans from `0x33`, rate from `0x34`).
#[must_use]
pub fn raw_ult(file: &RawUltFile) -> Vec<u8> {
    raw_ult_with(file, |channel, pattern| {
        file.events
            .get(channel)
            .and_then(|patterns| patterns.get(pattern))
            .cloned()
            .unwrap_or_default()
    })
}

/// Like [`raw_ult`], querying `events(channel, pattern)` per channel and pattern.
#[must_use]
pub fn raw_ult_with(
    file: &RawUltFile,
    mut events: impl FnMut(usize, usize) -> Vec<UltEntry>,
) -> Vec<u8> {
    let mut out = Vec::new();
    push_latin1(&mut out, "MAS_UTrack_V00", 14);
    out.push(file.version);
    push_latin1(&mut out, &file.title, 32);
    out.push(file.message_lines);
    let message_bytes = usize::from(file.message_lines).saturating_mul(32);
    out.resize(out.len().saturating_add(message_bytes), 0x20);
    out.push(low_u8_usize(file.samples.len()));

    let mut address = 0_u32;
    for sample in &file.samples {
        push_latin1(&mut out, &sample.name, 32);
        out.extend_from_slice(&[0_u8; 12]); // DOS filename
        push_u32_le(&mut out, sample.loop_start);
        push_u32_le(&mut out, sample.loop_end);
        push_u32_le(&mut out, address);
        let next_address = address.wrapping_add(sample.frames);
        push_u32_le(&mut out, next_address);
        address = next_address;
        out.push(sample.volume);
        out.push(sample.flags);
        if file.version >= 0x34 {
            push_u16_le(&mut out, sample.rate);
        }
        push_u16_le(&mut out, sample.finetune);
    }

    for order in 0..256_usize {
        out.push(file.orders.get(order).copied().unwrap_or(0xff));
    }

    let channels = usize::from(file.channels);
    let patterns = usize::from(file.patterns);
    out.push(low_u8_usize(channels.wrapping_sub(1)));
    out.push(low_u8_usize(patterns.wrapping_sub(1)));
    if file.version >= 0x33 {
        for channel in 0..channels {
            out.push(file.pans.get(channel).copied().unwrap_or(0));
        }
    }

    for channel in 0..channels {
        for pattern in 0..patterns {
            let mut rows = 0_usize;
            for entry in events(channel, pattern) {
                match entry {
                    UltEntry::Repeat(count, event) => {
                        out.push(0xfc);
                        out.push(count);
                        write_event(&mut out, event);
                        rows = rows.saturating_add(usize::from(count));
                    }
                    UltEntry::Single(event) => {
                        write_event(&mut out, event);
                        rows = rows.saturating_add(1);
                    }
                }
            }
            if rows < 64 {
                out.push(0xfc);
                out.push(low_u8_usize(64 - rows));
                write_event(&mut out, (0, 0, NO_COMMAND, NO_COMMAND));
            }
        }
    }

    for sample in &file.samples {
        out.extend_from_slice(&sample.data);
    }
    out
}
