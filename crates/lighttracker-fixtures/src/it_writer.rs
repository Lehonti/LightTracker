use std::collections::BTreeMap;

use crate::charsets::{Charset, encode_text};
use crate::primitives::{ByteWriter, low_u8_usize, low_u16_usize, low_u32_usize, round_i32};

pub const IT_SIGNATURE: [u8; 4] = *b"IMPM";
pub const IT_HEADER_BYTES: usize = 192;
pub const IT_AT_ORDER_COUNT: usize = 32;
pub const IT_AT_INSTRUMENT_COUNT: usize = 34;
pub const IT_AT_SAMPLE_COUNT: usize = 36;
pub const IT_AT_PATTERN_COUNT: usize = 38;
pub const IT_ORDER_MARKER: u8 = 254;
pub const IT_ORDER_END: u8 = 255;
pub const IT_VERSION: u16 = 0x0214;
pub const IT_INSTRUMENT_BYTES: usize = 554;
pub const IT_SAMPLE_HEADER_BYTES: usize = 80;
pub const IT_ENVELOPE_AT_VOLUME: usize = 0x130;
pub const IT_ENVELOPE_AT_PAN: usize = 0x182;
pub const IT_ENVELOPE_AT_PITCH: usize = 0x1d4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItBits {
    Eight,
    Sixteen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ItCell {
    /// `0..=119` (`C-0..=B-9`), `254` cut, `255` off, `120..=253` fade.
    pub note: Option<u8>,
    pub instrument: Option<u8>,
    /// Raw IT volume byte (`0..=64` vol, `128..=192` pan, plus IT slide ranges).
    pub volume: Option<u8>,
    /// `('A'..='Z', param)`.
    pub command: Option<(char, u8)>,
}

/// Loop span in frames `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItLoop {
    pub start: u32,
    pub end: u32,
    pub ping_pong: bool,
}

/// `wave`: `0` sine, `1` ramp down, `2` square, `3` random.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItVibrato {
    pub speed: u8,
    pub depth: u8,
    pub rate: u8,
    pub wave: u8,
}

#[derive(Debug, Clone)]
pub struct ItSample {
    pub name: Option<String>,
    /// `[-1, 1)` quantized to 8- or 16-bit signed PCM.
    pub frames: Vec<f32>,
    pub bits: ItBits,
    pub c5_speed: u32,
    /// `0..=64`.
    pub volume: u8,
    /// `0..=64` (default `64`).
    pub global_volume: Option<u8>,
    /// `0..=64`, or `100` for surround.
    pub pan: Option<u8>,
    pub loop_: Option<ItLoop>,
    pub sustain: Option<ItLoop>,
    pub vibrato: Option<ItVibrato>,
    pub compressed: bool,
}

impl Default for ItSample {
    fn default() -> Self {
        Self {
            name: None,
            frames: Vec::new(),
            bits: ItBits::Eight,
            c5_speed: 8_363,
            volume: 64,
            global_volume: None,
            pan: None,
            loop_: None,
            sustain: None,
            vibrato: None,
            compressed: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItEnvelope {
    /// Up to 25 `(value, tick)` nodes: `0..=64` vol, `-32..=32` pan/pitch.
    pub nodes: Vec<(i8, u16)>,
    pub loop_: Option<(u8, u8)>,
    pub sustain: Option<(u8, u8)>,
    pub carry: bool,
    /// Pitch envelope becomes filter envelope when `true`.
    pub filter: bool,
    /// `false` stores a disabled envelope that `S78` can enable.
    pub enabled: bool,
}

impl Default for ItEnvelope {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            loop_: None,
            sustain: None,
            carry: false,
            filter: false,
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItInstrument {
    pub name: Option<String>,
    /// `0` cut, `1` continue, `2` note off, `3` note fade.
    pub new_note_action: u8,
    /// `0` off, `1` note, `2` sample, `3` instrument.
    pub duplicate_check: u8,
    /// `0` cut, `1` note off, `2` note fade.
    pub duplicate_action: u8,
    pub fadeout: u16,
    pub pitch_pan_separation: i8,
    pub pitch_pan_center: u8,
    pub global_volume: u8,
    pub pan: Option<u8>,
    pub random_volume: u8,
    pub random_pan: u8,
    pub filter_cutoff: Option<u8>,
    pub filter_resonance: Option<u8>,
    /// 120 `(note, sample)` pairs (`sample` 1-based, `0` = none); defaults to identity on sample 1.
    pub keyboard: Option<Box<[(u8, u8); 120]>>,
    pub volume_envelope: Option<ItEnvelope>,
    pub pan_envelope: Option<ItEnvelope>,
    pub pitch_envelope: Option<ItEnvelope>,
}

impl Default for ItInstrument {
    fn default() -> Self {
        Self {
            name: None,
            new_note_action: 0,
            duplicate_check: 0,
            duplicate_action: 0,
            fadeout: 0,
            pitch_pan_separation: 0,
            pitch_pan_center: 60,
            global_volume: 128,
            pan: None,
            random_volume: 0,
            random_pan: 0,
            filter_cutoff: None,
            filter_resonance: None,
            keyboard: None,
            volume_envelope: None,
            pan_envelope: None,
            pitch_envelope: None,
        }
    }
}

#[must_use]
pub fn it_keyboard(mut map: impl FnMut(u8) -> (u8, u8)) -> Box<[(u8, u8); 120]> {
    Box::new(std::array::from_fn(|key| map(low_u8_usize(key))))
}

/// Defaults: `stereo = true`, `linear_slides = true`, others `false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItFlags {
    pub stereo: bool,
    pub instruments: bool,
    pub linear_slides: bool,
    pub old_effects: bool,
    pub compatible_gxx: bool,
}

impl Default for ItFlags {
    fn default() -> Self {
        Self {
            stereo: true,
            instruments: false,
            linear_slides: true,
            old_effects: false,
            compatible_gxx: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItPattern {
    pub rows: u16,
    /// `cells[row][channel]`.
    pub cells: Vec<Vec<Option<ItCell>>>,
}

#[derive(Debug, Clone)]
pub struct ItSong {
    pub title: Option<String>,
    pub flags: ItFlags,
    pub global_volume: u8,
    pub mix_volume: u8,
    pub speed: u8,
    pub tempo: u8,
    pub separation: u8,
    /// `0..=64` or `100` surround; omitted channels default to `32`.
    pub channel_pans: Vec<u8>,
    /// `0..=64`; omitted channels default to `64`.
    pub channel_volumes: Vec<u8>,
    pub orders: Vec<u8>,
    pub patterns: Vec<ItPattern>,
    pub samples: Vec<ItSample>,
    pub instruments: Vec<ItInstrument>,
    pub message: Option<Vec<String>>,
}

impl Default for ItSong {
    fn default() -> Self {
        Self {
            title: None,
            flags: ItFlags::default(),
            global_volume: 128,
            mix_volume: 48,
            speed: 6,
            tempo: 125,
            separation: 128,
            channel_pans: Vec::new(),
            channel_volumes: Vec::new(),
            orders: Vec::new(),
            patterns: Vec::new(),
            samples: Vec::new(),
            instruments: Vec::new(),
            message: None,
        }
    }
}

/// `'A'..='Z'` -> `1..=26`.
#[must_use]
pub fn command_of(letter: char) -> u8 {
    u8::try_from(u32::from(letter).saturating_sub(64)).unwrap_or(0)
}

fn integer(level: f32, bits: ItBits) -> i32 {
    let scale = match bits {
        ItBits::Eight => 128_i32,
        ItBits::Sixteen => 32_768_i32,
    };
    round_i32(f64::from(level) * f64::from(scale)).clamp(-scale, scale - 1)
}

/// Valid IT214 blocks (`0x8000` 8-bit / `0x4000` 16-bit frames) using fixed max-width deltas (9/17 bits).
#[must_use]
pub fn compress_it214(frames: &[f32], bits: ItBits) -> Vec<u8> {
    let (block, width, mask) = match bits {
        ItBits::Eight => (0x8000_usize, 9_u32, 0xff_i32),
        ItBits::Sixteen => (0x4000_usize, 17_u32, 0xffff_i32),
    };
    let mut out = ByteWriter::cp437();
    for chunk in frames.chunks(block) {
        let mut stream = Vec::new();
        let mut accumulator = 0_u32;
        let mut filled = 0_u32;
        let mut previous = 0_i32;
        for &level in chunk {
            let value = integer(level, bits);
            let delta = u32::try_from((value - previous) & mask).unwrap_or(0);
            previous = value;
            accumulator |= delta << filled;
            filled += width;
            while filled >= 8 {
                stream.push(u8::try_from(accumulator & 0xff).unwrap_or(0));
                accumulator >>= 8;
                filled -= 8;
            }
        }
        if filled > 0 {
            stream.push(u8::try_from(accumulator & 0xff).unwrap_or(0));
        }
        out.u16_le(low_u16_usize(stream.len()));
        out.raw(&stream);
    }
    out.into_bytes()
}

fn sample_data(sample: &ItSample) -> Vec<u8> {
    if sample.compressed {
        return compress_it214(&sample.frames, sample.bits);
    }
    let mut out = ByteWriter::cp437();
    match sample.bits {
        ItBits::Eight => {
            for &level in &sample.frames {
                out.u8(u8::try_from(integer(level, ItBits::Eight) & 0xff).unwrap_or(0));
            }
        }
        ItBits::Sixteen => {
            for &level in &sample.frames {
                out.u16_le(u16::try_from(integer(level, ItBits::Sixteen) & 0xffff).unwrap_or(0));
            }
        }
    }
    out.into_bytes()
}

fn loop_flags(loop_: Option<ItLoop>, on: u8, ping_pong: u8) -> u8 {
    loop_.map_or(0, |l| on | if l.ping_pong { ping_pong } else { 0 })
}

fn sample_header(sample: &ItSample, data_at: u32) -> Vec<u8> {
    let mut out = ByteWriter::cp437();
    out.text("IMPS", 4);
    out.text("", 12);
    out.u8(0);
    out.u8(sample.global_volume.unwrap_or(64));
    let flags = (if sample.frames.is_empty() { 0 } else { 0x01 })
        | match sample.bits {
            ItBits::Eight => 0,
            ItBits::Sixteen => 0x02,
        }
        | (if sample.compressed { 0x08 } else { 0 })
        | loop_flags(sample.loop_, 0x10, 0x40)
        | loop_flags(sample.sustain, 0x20, 0x80);
    out.u8(flags);
    out.u8(sample.volume);
    out.text(sample.name.as_deref().unwrap_or(""), 26);
    out.u8(0x01); // Cvt: signed
    out.u8(sample.pan.map_or(0, |p| 0x80 | p));
    out.u32_le(low_u32_usize(sample.frames.len()));
    out.u32_le(sample.loop_.map_or(0, |l| l.start));
    out.u32_le(sample.loop_.map_or(0, |l| l.end));
    out.u32_le(sample.c5_speed);
    out.u32_le(sample.sustain.map_or(0, |l| l.start));
    out.u32_le(sample.sustain.map_or(0, |l| l.end));
    out.u32_le(data_at);
    let vib = sample.vibrato.unwrap_or(ItVibrato {
        speed: 0,
        depth: 0,
        rate: 0,
        wave: 0,
    });
    out.raw(&[vib.speed, vib.depth, vib.rate, vib.wave]);
    out.into_bytes()
}

fn put(buf: &mut [u8], at: usize, values: &[u8]) {
    if let Some(slot) = buf.get_mut(at..at.saturating_add(values.len())) {
        slot.copy_from_slice(values);
    }
}

fn envelope_bytes(envelope: Option<&ItEnvelope>) -> [u8; 82] {
    let mut bytes = [0_u8; 82];
    let Some(env) = envelope else {
        return bytes;
    };
    let flags = (if env.enabled { 0x01 } else { 0 })
        | (if env.loop_.is_some() { 0x02 } else { 0 })
        | (if env.sustain.is_some() { 0x04 } else { 0 })
        | (if env.carry { 0x08 } else { 0 })
        | (if env.filter { 0x80 } else { 0 });
    put(
        &mut bytes,
        0,
        &[
            flags,
            low_u8_usize(env.nodes.len()),
            env.loop_.map_or(0, |(first, _)| first),
            env.loop_.map_or(0, |(_, last)| last),
            env.sustain.map_or(0, |(first, _)| first),
            env.sustain.map_or(0, |(_, last)| last),
        ],
    );
    for (node, &(value, tick)) in env.nodes.iter().enumerate() {
        let [tick_lo, tick_hi] = tick.to_le_bytes();
        put(
            &mut bytes,
            6 + node * 3,
            &[u8::from_le_bytes(value.to_le_bytes()), tick_lo, tick_hi],
        );
    }
    bytes
}

fn instrument_record(instrument: &ItInstrument) -> [u8; IT_INSTRUMENT_BYTES] {
    let mut bytes = [0_u8; IT_INSTRUMENT_BYTES];
    put(&mut bytes, 0, b"IMPI");
    put(
        &mut bytes,
        0x11,
        &[
            instrument.new_note_action,
            instrument.duplicate_check,
            instrument.duplicate_action,
        ],
    );
    let [fade_lo, fade_hi] = instrument.fadeout.to_le_bytes();
    put(
        &mut bytes,
        0x14,
        &[
            fade_lo,
            fade_hi,
            u8::from_le_bytes(instrument.pitch_pan_separation.to_le_bytes()),
            instrument.pitch_pan_center,
        ],
    );
    put(
        &mut bytes,
        0x18,
        &[instrument.global_volume, instrument.pan.unwrap_or(0x80)],
    );
    put(
        &mut bytes,
        0x1a,
        &[instrument.random_volume, instrument.random_pan],
    );
    let encoded_name = encode_text(instrument.name.as_deref().unwrap_or(""), 26, Charset::Cp437);
    put(&mut bytes, 0x20, &encoded_name);
    put(
        &mut bytes,
        0x3a,
        &[
            instrument.filter_cutoff.map_or(0, |v| 0x80 | v),
            instrument.filter_resonance.map_or(0, |v| 0x80 | v),
        ],
    );
    for key in 0_usize..120 {
        let (note, sample) = instrument
            .keyboard
            .as_deref()
            .and_then(|kb| kb.get(key).copied())
            .unwrap_or((low_u8_usize(key), 1));
        put(&mut bytes, 0x40 + key * 2, &[note, sample]);
    }
    put(
        &mut bytes,
        IT_ENVELOPE_AT_VOLUME,
        &envelope_bytes(instrument.volume_envelope.as_ref()),
    );
    put(
        &mut bytes,
        IT_ENVELOPE_AT_PAN,
        &envelope_bytes(instrument.pan_envelope.as_ref()),
    );
    put(
        &mut bytes,
        IT_ENVELOPE_AT_PITCH,
        &envelope_bytes(instrument.pitch_envelope.as_ref()),
    );
    bytes
}

#[derive(Clone, Copy, Default)]
struct LastFields {
    note: Option<u8>,
    instrument: Option<u8>,
    volume: Option<u8>,
    command: Option<(u8, u8)>,
}

#[must_use]
pub fn pack_pattern(pattern: &ItPattern) -> Vec<u8> {
    let mut out = ByteWriter::cp437();
    let mut last_mask: BTreeMap<usize, u8> = BTreeMap::new();
    let mut last: BTreeMap<usize, LastFields> = BTreeMap::new();
    for at in 0..usize::from(pattern.rows) {
        let row = pattern.cells.get(at).map(Vec::as_slice).unwrap_or_default();
        for (channel, cell_opt) in row.iter().enumerate() {
            let Some(cell) = cell_opt else {
                continue;
            };
            let before = last.get(&channel).copied().unwrap_or_default();
            let cmd = cell
                .command
                .map(|(letter, param)| (command_of(letter), param));
            let mut mask = 0_u8;
            if let Some(note) = cell.note {
                mask |= if before.note == Some(note) {
                    0x10
                } else {
                    0x01
                };
            }
            if let Some(instrument) = cell.instrument {
                mask |= if before.instrument == Some(instrument) {
                    0x20
                } else {
                    0x02
                };
            }
            if let Some(volume) = cell.volume {
                mask |= if before.volume == Some(volume) {
                    0x40
                } else {
                    0x04
                };
            }
            if let Some(c) = cmd {
                mask |= if before.command == Some(c) {
                    0x80
                } else {
                    0x08
                };
            }
            if mask == 0 {
                continue;
            }
            let fresh = last_mask.get(&channel).copied() != Some(mask);
            out.u8(low_u8_usize(channel + 1) | if fresh { 0x80 } else { 0 });
            if fresh {
                out.u8(mask);
            }
            last_mask.insert(channel, mask);
            if (mask & 0x01) != 0 {
                out.u8(cell.note.unwrap_or(0));
            }
            if (mask & 0x02) != 0 {
                out.u8(cell.instrument.unwrap_or(0));
            }
            if (mask & 0x04) != 0 {
                out.u8(cell.volume.unwrap_or(0));
            }
            if (mask & 0x08) != 0
                && let Some((code, param)) = cmd
            {
                out.u8(code);
                out.u8(param);
            }
            last.insert(
                channel,
                LastFields {
                    note: cell.note.or(before.note),
                    instrument: cell.instrument.or(before.instrument),
                    volume: cell.volume.or(before.volume),
                    command: cmd.or(before.command),
                },
            );
        }
        out.u8(0);
    }
    out.into_bytes()
}

/// Impulse Tracker 2.14 (`IMPM`) bytes.
#[must_use]
pub fn write_it(song: &ItSong) -> Vec<u8> {
    let mut out = ByteWriter::cp437();
    out.text("IMPM", 4);
    out.text(song.title.as_deref().unwrap_or(""), 26);
    out.u16_le(0);
    out.u16_le(low_u16_usize(song.orders.len()));
    out.u16_le(low_u16_usize(song.instruments.len()));
    out.u16_le(low_u16_usize(song.samples.len()));
    out.u16_le(low_u16_usize(song.patterns.len()));
    out.u16_le(IT_VERSION);
    out.u16_le(IT_VERSION);
    let flags_word = (if song.flags.stereo { 0x0001_u16 } else { 0 })
        | (if song.flags.instruments { 0x0004 } else { 0 })
        | (if song.flags.linear_slides { 0x0008 } else { 0 })
        | (if song.flags.old_effects { 0x0010 } else { 0 })
        | (if song.flags.compatible_gxx { 0x0020 } else { 0 });
    out.u16_le(flags_word);

    let message: Option<String> = song.message.as_ref().map(|lines| {
        let mut joined = lines.join("\r");
        joined.push('\0');
        joined
    });
    let message_len = message.as_ref().map_or(0, |m| m.chars().count());
    out.u16_le(if message.is_some() { 0x0001 } else { 0 });
    out.raw(&[
        song.global_volume,
        song.mix_volume,
        song.speed,
        song.tempo,
        song.separation,
        0,
    ]);
    out.u16_le(low_u16_usize(message_len));
    let message_at = out.len();
    out.u32_le(0);
    out.u32_le(0);
    for channel in 0..64 {
        out.u8(song.channel_pans.get(channel).copied().unwrap_or(32));
    }
    for channel in 0..64 {
        out.u8(song.channel_volumes.get(channel).copied().unwrap_or(64));
    }
    out.raw(&song.orders);

    let pointers = out.len();
    let pointer_slots = song.instruments.len() + song.samples.len() + song.patterns.len();
    out.zeros(pointer_slots * 4);
    let mut slot = pointers;

    if let Some(msg) = &message {
        let _ = out.patch_u32_le(message_at, low_u32_usize(out.len()));
        out.text(msg, message_len);
    }

    for instrument in &song.instruments {
        let _ = out.patch_u32_le(slot, low_u32_usize(out.len()));
        slot += 4;
        out.raw(&instrument_record(instrument));
    }

    let data: Vec<Vec<u8>> = song.samples.iter().map(sample_data).collect();
    let mut data_at = out.len() + song.samples.len() * IT_SAMPLE_HEADER_BYTES;
    for (sample, bytes) in song.samples.iter().zip(&data) {
        let _ = out.patch_u32_le(slot, low_u32_usize(out.len()));
        slot += 4;
        out.raw(&sample_header(sample, low_u32_usize(data_at)));
        data_at += bytes.len();
    }
    for bytes in &data {
        out.raw(bytes);
    }

    for pattern in &song.patterns {
        let _ = out.patch_u32_le(slot, low_u32_usize(out.len()));
        slot += 4;
        let packed = pack_pattern(pattern);
        out.u16_le(low_u16_usize(packed.len()));
        out.u16_le(pattern.rows);
        out.u32_le(0);
        out.raw(&packed);
    }

    out.into_bytes()
}
