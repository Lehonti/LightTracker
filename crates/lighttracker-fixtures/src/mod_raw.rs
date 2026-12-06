/// `(row, channel, period, instrument, command_nibble, parameter)`.
pub type RawModCell = (u8, u8, u16, u8, u8, u8);

/// Sample lengths and loops are in 16-bit words (as stored).
#[derive(Debug, Clone, Default)]
pub struct RawModSample {
    pub name: String,
    pub length: u16,
    pub finetune: u8,
    pub volume: u8,
    pub loop_start: u16,
    pub loop_length: u16,
    /// Signed 8-bit PCM; omitted when `RawModFile::pattern_bytes` is `Some`.
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct RawModFile {
    pub title: String,
    /// Up to 31 slots; remaining slots are zeroed.
    pub samples: Vec<RawModSample>,
    pub song_length: u8,
    pub restart: u8,
    /// Padded/truncated to 128 bytes.
    pub orders: Vec<u8>,
    pub signature: String,
    pub patterns: Vec<Vec<RawModCell>>,
    /// Truncates the pattern section to this many bytes and omits sample data.
    pub pattern_bytes: Option<usize>,
}

const CHANNELS: usize = 4;
const PATTERN_BYTES: usize = 64 * CHANNELS * 4;

fn write_latin1(out: &mut Vec<u8>, value: &str, length: usize) {
    let mut units = value.encode_utf16();
    for _ in 0..length {
        let byte = units
            .next()
            .map_or(0_u8, |unit| u8::try_from(unit & 0xff).unwrap_or(0));
        out.push(byte);
    }
}

/// Writes fields verbatim without validation (big-endian, Latin-1 NUL-padded).
#[must_use]
pub fn raw_mod(file: &RawModFile) -> Vec<u8> {
    let mut out = Vec::with_capacity(1084 + file.patterns.len() * PATTERN_BYTES);

    write_latin1(&mut out, &file.title, 20);
    for slot in 0..31 {
        if let Some(sample) = file.samples.get(slot) {
            write_latin1(&mut out, &sample.name, 22);
            out.extend_from_slice(&sample.length.to_be_bytes());
            out.push(sample.finetune);
            out.push(sample.volume);
            out.extend_from_slice(&sample.loop_start.to_be_bytes());
            out.extend_from_slice(&sample.loop_length.to_be_bytes());
        } else {
            out.resize(out.len().saturating_add(30), 0);
        }
    }
    out.push(file.song_length);
    out.push(file.restart);
    for order in 0..128 {
        out.push(file.orders.get(order).copied().unwrap_or(0));
    }
    write_latin1(&mut out, &file.signature, 4);

    let mut patterns = Vec::with_capacity(file.patterns.len() * PATTERN_BYTES);
    for cells in &file.patterns {
        let mut pattern = vec![0_u8; PATTERN_BYTES];
        for &(row, channel, period, instrument, nibble, parameter) in cells {
            let at = (usize::from(row) * CHANNELS + usize::from(channel)) * 4;
            if let Some(slot) = pattern.get_mut(at..at + 4) {
                let hi_period = u8::try_from((period >> 8) & 0x0f).unwrap_or(0);
                let lo_period = u8::try_from(period & 0xff).unwrap_or(0);
                slot.copy_from_slice(&[
                    (instrument & 0x10) | hi_period,
                    lo_period,
                    ((instrument & 0x0f) << 4) | (nibble & 0x0f),
                    parameter,
                ]);
            }
        }
        patterns.extend_from_slice(&pattern);
    }

    let keep = file
        .pattern_bytes
        .map_or(patterns.len(), |n| n.min(patterns.len()));
    if let Some(slice) = patterns.get(..keep) {
        out.extend_from_slice(slice);
    }
    if file.pattern_bytes.is_none() {
        for sample in &file.samples {
            out.extend_from_slice(&sample.data);
        }
    }
    out
}
