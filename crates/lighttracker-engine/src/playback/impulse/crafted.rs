use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use crate::formats::it::parse_it;
use crate::playback::impulse::frequency::{Slid, slide};
use crate::playback::impulse::state::ImpulseVoice;
use crate::playback::opl_tables::OplTables;
use crate::playback::state::EngineState;
use crate::playback::tick::play_tick;
use crate::playback::types::PlaybackMode;

pub(super) const RATE: f64 = 44_100.0;
pub(super) const LINEAR: u16 = 0x08;
pub(super) const OLD_EFFECTS: u16 = 0x10;
pub(super) const COMPATIBLE_GXX: u16 = 0x20;
pub(super) const INSTRUMENTS: u16 = 0x04;
// File note byte (cell word is +1).
pub(super) const C5: u8 = 60;
pub(super) const C5_SPEED: i64 = 8_363;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Cell {
    pub(super) note: Option<u8>,
    pub(super) instrument: Option<u8>,
    pub(super) volume: Option<u8>,
    pub(super) effect: Option<(u8, u8)>,
}

pub(super) const fn play(note: u8) -> Cell {
    Cell {
        note: Some(note),
        instrument: Some(1),
        volume: None,
        effect: None,
    }
}

pub(super) const fn command(letter: u8, parameter: u8) -> Cell {
    Cell {
        note: None,
        instrument: None,
        volume: None,
        effect: Some((letter, parameter)),
    }
}

impl Cell {
    pub(super) const fn with(self, letter: u8, parameter: u8) -> Self {
        Self {
            effect: Some((letter, parameter)),
            ..self
        }
    }

    pub(super) const fn volume(self, byte: u8) -> Self {
        Self {
            volume: Some(byte),
            ..self
        }
    }
}

fn packed(rows: &[Vec<Cell>]) -> Vec<u8> {
    let mut out = Vec::new();
    for row in rows {
        for (channel, cell) in (1_u8..).zip(row) {
            let mask = u8::from(cell.note.is_some())
                | u8::from(cell.instrument.is_some()) << 1
                | u8::from(cell.volume.is_some()) << 2
                | u8::from(cell.effect.is_some()) << 3;
            if mask == 0 {
                continue;
            }
            out.extend([0x80 | channel, mask]);
            out.extend(
                cell.note
                    .into_iter()
                    .chain(cell.instrument)
                    .chain(cell.volume),
            );
            if let Some((letter, parameter)) = cell.effect {
                out.extend([letter - b'A' + 1, parameter]);
            }
        }
        out.push(0);
    }
    out
}

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    for (slot, &byte) in bytes.iter_mut().skip(at).zip(value) {
        *slot = byte;
    }
}

fn word(value: usize) -> [u8; 4] {
    u32::try_from(value).unwrap_or(0).to_le_bytes()
}

pub(super) fn file(
    flags: u16,
    speed: u8,
    orders: &[u8],
    patterns: &[Vec<Vec<Cell>>],
    frames: usize,
) -> Vec<u8> {
    file_with(flags, speed, orders, patterns, frames, &[])
}

// `looped`: `None` loops the whole sample; `stereo` appends an inverted right channel.
#[derive(Debug, Clone, Copy)]
pub(super) struct SampleShape {
    pub(super) flags: u8,
    pub(super) looped: Option<(u32, u32)>,
    pub(super) sustain: (u32, u32),
    pub(super) vibrato: [u8; 4],
    pub(super) stereo: bool,
}

pub(super) const HELD_SAMPLE: u8 = 0x01;
pub(super) const LOOPS: u8 = 0x10;
pub(super) const SUSTAINS: u8 = 0x20;
pub(super) const PING_PONG: u8 = 0x40;
pub(super) const PING_PONG_SUSTAIN: u8 = 0x80;

impl SampleShape {
    pub(super) const LOOPING: Self = Self {
        flags: HELD_SAMPLE | LOOPS,
        looped: None,
        sustain: (0, 0),
        vibrato: [0; 4],
        stereo: false,
    };
}

pub(super) fn file_with(
    flags: u16,
    speed: u8,
    orders: &[u8],
    patterns: &[Vec<Vec<Cell>>],
    frames: usize,
    instruments: &[Vec<u8>],
) -> Vec<u8> {
    file_shaped(
        flags,
        speed,
        orders,
        patterns,
        frames,
        instruments,
        SampleShape::LOOPING,
    )
}

pub(super) fn file_shaped(
    flags: u16,
    speed: u8,
    orders: &[u8],
    patterns: &[Vec<Vec<Cell>>],
    frames: usize,
    instruments: &[Vec<u8>],
    shape: SampleShape,
) -> Vec<u8> {
    let count = |items: usize| u16::try_from(items).unwrap_or(0).to_le_bytes();
    let mut bytes = vec![0_u8; 192];
    put(&mut bytes, 0, b"IMPM");
    put(&mut bytes, 0x20, &count(orders.len()));
    put(&mut bytes, 0x22, &count(instruments.len()));
    put(&mut bytes, 0x24, &[1]);
    put(&mut bytes, 0x26, &count(patterns.len()));
    put(&mut bytes, 0x28, &[0x14, 0x02, 0x14, 0x02]);
    put(&mut bytes, 0x2c, &(flags | 1).to_le_bytes());
    put(&mut bytes, 0x30, &[128, 128, speed, 125, 128]);
    put(&mut bytes, 0x40, &[32; 64]);
    put(&mut bytes, 0x80, &[64; 64]);
    bytes.extend_from_slice(orders);
    let pointers = bytes.len();
    bytes.resize(pointers + 4 * (instruments.len() + 1 + patterns.len()), 0);
    let mut slots = (pointers..).step_by(4);
    for (record, slot) in instruments.iter().zip(slots.by_ref()) {
        let at = bytes.len();
        put(&mut bytes, slot, &word(at));
        bytes.extend_from_slice(record);
    }
    let sample = bytes.len();
    if let Some(slot) = slots.next() {
        put(&mut bytes, slot, &word(sample));
    }
    bytes.resize(sample + 80, 0);
    put(&mut bytes, sample, b"IMPS");
    let stereo = if shape.stereo { 0x04 } else { 0 };
    put(&mut bytes, sample + 0x11, &[64, shape.flags | stereo, 64]);
    put(&mut bytes, sample + 0x2e, &[0x01]);
    let (loop_start, loop_end) = shape.looped.map_or((0, frames), |(start, end)| {
        (
            usize::try_from(start).unwrap_or(0),
            usize::try_from(end).unwrap_or(frames),
        )
    });
    for (at, value) in [
        (0x30, frames),
        (0x34, loop_start),
        (0x38, loop_end),
        (0x3c, 8_363),
        (0x40, usize::try_from(shape.sustain.0).unwrap_or(0)),
        (0x44, usize::try_from(shape.sustain.1).unwrap_or(0)),
        (0x48, sample + 80),
    ] {
        put(&mut bytes, sample + at, &word(value));
    }
    put(&mut bytes, sample + 0x4c, &shape.vibrato);
    let square = |frame: usize| if frame % 32 < 16 { 0x40 } else { 0xc0 };
    bytes.extend((0..frames).map(square));
    if shape.stereo {
        bytes.extend((0..frames).map(|frame| 0_u8.wrapping_sub(square(frame))));
    }
    for (slot, rows) in slots.zip(patterns) {
        let at = bytes.len();
        put(&mut bytes, slot, &word(at));
        let data = packed(rows);
        bytes.extend(u16::try_from(data.len()).unwrap_or(0).to_le_bytes());
        bytes.extend(u16::try_from(rows.len()).unwrap_or(0).to_le_bytes());
        bytes.extend([0; 4]);
        bytes.extend(data);
    }
    bytes
}

// New-format IMPI (gvol 128, no default pan/envelopes); `key(note)` returns `(mapped_note, 1-based sample)`.
pub(super) fn instrument(key: impl Fn(u8) -> (u8, u8)) -> Vec<u8> {
    let mut record = vec![0_u8; 554];
    put(&mut record, 0, b"IMPI");
    put(&mut record, 0x18, &[128, 0x80]);
    for (at, note) in (0x40..).step_by(2).zip(0..120) {
        let (plays, sample) = key(note);
        put(&mut record, at, &[plays, sample]);
    }
    record
}

pub(super) const VOLUME_ENVELOPE_AT: usize = 0x130;
pub(super) const PAN_ENVELOPE_AT: usize = 0x182;
pub(super) const PITCH_ENVELOPE_AT: usize = 0x1d4;
pub(super) const ENVELOPE_ON: u8 = 0x01;
pub(super) const ENVELOPE_SUSTAIN: u8 = 0x04;
pub(super) const ENVELOPE_CARRY: u8 = 0x08;

pub(super) fn with_envelope(
    mut record: Vec<u8>,
    at: usize,
    flags: u8,
    loops: [u8; 4],
    nodes: &[(i8, u16)],
) -> Vec<u8> {
    put(
        &mut record,
        at,
        &[flags, u8::try_from(nodes.len()).unwrap_or(0)],
    );
    put(&mut record, at + 2, &loops);
    for (offset, &(value, tick)) in (at + 6..).step_by(3).zip(nodes) {
        let [low, high] = tick.to_le_bytes();
        put(&mut record, offset, &[value.to_le_bytes()[0], low, high]);
    }
    record
}

pub(super) fn with_bytes(mut record: Vec<u8>, at: usize, bytes: &[u8]) -> Vec<u8> {
    put(&mut record, at, bytes);
    record
}

pub(super) fn with_fadeout(record: Vec<u8>, fadeout: u16) -> Vec<u8> {
    with_bytes(record, 0x14, &fadeout.to_le_bytes())
}

// 4896-byte IT MIDI config: 9 global + 16 `SFx` (`0..16`) + 128 `Z80..ZFF` (`0..128`) macros.
pub(super) fn configuration(parametered: &[(usize, &str)], fixed: &[(usize, &str)]) -> Vec<u8> {
    let mut bytes = vec![0_u8; (9 + 16 + 128) * 32];
    let global = [
        (0, "FF"),
        (1, "FC"),
        (3, "9c n v"),
        (4, "9c n 0"),
        (8, "Cc p"),
    ];
    for (first, macros) in [(0, &global[..]), (9, parametered), (9 + 16, fixed)] {
        for &(slot, text) in macros {
            put(&mut bytes, (first + slot) * 32, text.as_bytes());
        }
    }
    bytes
}

// Inserts `inserted` after offset tables, shifting record/sample pointers and ORing header `flags`/`special`.
pub(super) fn embedded(mut bytes: Vec<u8>, inserted: &[u8], flags: u16, special: u16) -> Vec<u8> {
    let half = |bytes: &[u8], at: usize| {
        bytes
            .get(at..at + 2)
            .and_then(|two| <[u8; 2]>::try_from(two).ok())
            .map_or(0, |two| usize::from(u16::from_le_bytes(two)))
    };
    let pointer = |bytes: &[u8], at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|four| <[u8; 4]>::try_from(four).ok())
            .map_or(0, |four| {
                usize::try_from(u32::from_le_bytes(four)).unwrap_or(0)
            })
    };
    let move_on = |bytes: &mut Vec<u8>, slot: usize| {
        let at = pointer(bytes, slot);
        if at > 0 {
            put(bytes, slot, &word(at + inserted.len()));
        }
    };
    let tables = 192 + half(&bytes, 0x20);
    let samples = tables + 4 * half(&bytes, 0x22);
    let end = tables + 4 * (half(&bytes, 0x22) + half(&bytes, 0x24) + half(&bytes, 0x26));
    for slot in (samples..samples + 4 * half(&bytes, 0x24)).step_by(4) {
        let data = pointer(&bytes, slot) + 0x48;
        move_on(&mut bytes, data);
    }
    for slot in (tables..end).step_by(4) {
        move_on(&mut bytes, slot);
    }
    bytes.splice(end..end, inserted.iter().copied());
    let flags = u16::try_from(half(&bytes, 0x2c)).unwrap_or(0) | flags;
    let special = u16::try_from(half(&bytes, 0x2e)).unwrap_or(0) | special;
    put(&mut bytes, 0x2c, &flags.to_le_bytes());
    put(&mut bytes, 0x2e, &special.to_le_bytes());
    bytes
}

pub(super) fn song(flags: u16, speed: u8, rows: Vec<Vec<Cell>>) -> Vec<u8> {
    file(flags, speed, &[0, 255], &[rows], 256)
}

pub(super) fn engine(bytes: &[u8]) -> Result<EngineState, String> {
    let (module, _) = parse_it(bytes)
        .map_err(|err| format!("{err:?}"))?
        .into_parts();
    Ok(EngineState::new(
        Arc::new(module),
        Arc::new(OplTables::new()),
        RATE,
        PlaybackMode::Pass,
    ))
}

pub(super) fn voice(state: &EngineState, channel: usize) -> Result<ImpulseVoice, String> {
    state
        .impulse
        .as_deref()
        .and_then(|impulse| impulse.voices.get(channel).copied())
        .ok_or_else(|| String::from("no Impulse Tracker voice"))
}

pub(super) fn step(state: &EngineState, channel: usize) -> Result<f64, String> {
    state
        .channels
        .get(channel)
        .map(|channel| channel.step)
        .ok_or_else(|| String::from("no engine channel"))
}

pub(super) fn ticks<T>(
    bytes: &[u8],
    count: usize,
    mut read: impl FnMut(&EngineState) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    let mut state = engine(bytes)?;
    (0..count)
        .map(|_| {
            let _ = play_tick(&mut state);
            read(&state)
        })
        .collect()
}

pub(super) fn slid(frequency: i64, amount: i32) -> i64 {
    match slide(frequency, amount, true) {
        Slid::To(slid) => slid,
        Slid::PastTop => 0,
    }
}

pub(super) fn same(left: f64, right: f64) -> bool {
    left.to_bits() == right.to_bits()
}
