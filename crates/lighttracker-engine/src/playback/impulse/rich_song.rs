use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::formats::it::parse_it;
use crate::playback::Engine;
use crate::playback::impulse::crafted::{
    C5, Cell, ENVELOPE_CARRY, ENVELOPE_ON, ENVELOPE_SUSTAIN, HELD_SAMPLE, INSTRUMENTS, LINEAR,
    LOOPS, PAN_ENVELOPE_AT, PITCH_ENVELOPE_AT, SUSTAINS, SampleShape, VOLUME_ENVELOPE_AT, command,
    file_shaped, instrument, play, with_bytes, with_envelope, with_fadeout,
};
use crate::playback::measure::Song;

pub(super) const ACTIONS_AT: usize = 0x11;
const PITCH_PAN_AT: usize = 0x16;
const SWING_AT: usize = 0x1a;
pub(super) const FILTER_AT: usize = 0x3a;
pub(super) const SET: u8 = 0x80;
const ENVELOPE_LOOP: u8 = 0x02;
const FILTER_ENVELOPE: u8 = 0x80;
pub(super) const CONTINUE: u8 = 1;
pub(super) const FADE: u8 = 3;
// Frames per tick at 44.1 kHz, tempo 125.
pub(super) const TICK: usize = 882;

const OFF: Cell = Cell {
    note: Some(255),
    instrument: None,
    volume: None,
    effect: None,
};
// Any file note byte `120..=252` is note fade (`~~~`).
const FADE_NOTE: Cell = Cell {
    note: Some(250),
    instrument: None,
    volume: None,
    effect: None,
};
pub(super) const LONE: Cell = Cell {
    note: None,
    instrument: Some(1),
    volume: None,
    effect: None,
};

const fn second(note: u8) -> Cell {
    Cell {
        instrument: Some(2),
        ..play(note)
    }
}

fn continuing() -> Vec<u8> {
    let record = with_bytes(instrument(|key| (key, 1)), ACTIONS_AT, &[CONTINUE, 0, 0]);
    let record = with_fadeout(record, 32);
    let record = with_bytes(record, PITCH_PAN_AT, &[8, 60]);
    let record = with_bytes(record, SWING_AT, &[40, 24]);
    let record = with_bytes(record, FILTER_AT, &[SET | 100, SET | 40]);
    let record = with_envelope(
        record,
        VOLUME_ENVELOPE_AT,
        ENVELOPE_ON | ENVELOPE_LOOP | ENVELOPE_SUSTAIN,
        [1, 2, 1, 2],
        &[(64, 0), (40, 6), (56, 12), (20, 30), (0, 48)],
    );
    let record = with_envelope(
        record,
        PAN_ENVELOPE_AT,
        ENVELOPE_ON | ENVELOPE_CARRY | ENVELOPE_LOOP,
        [0, 3, 0, 0],
        &[(0, 0), (24, 8), (-24, 16), (0, 24)],
    );
    with_envelope(
        record,
        PITCH_ENVELOPE_AT,
        ENVELOPE_ON | FILTER_ENVELOPE | ENVELOPE_LOOP,
        [0, 2, 0, 0],
        &[(32, 0), (-16, 20), (16, 40)],
    )
}

fn fading() -> Vec<u8> {
    let record = with_bytes(instrument(|key| (key, 1)), ACTIONS_AT, &[FADE, 1, 1]);
    let record = with_fadeout(record, 128);
    let record = with_bytes(record, SWING_AT, &[100, 64]);
    let record = with_bytes(record, FILTER_AT, &[SET | 127, SET | 20]);
    with_envelope(
        record,
        PITCH_ENVELOPE_AT,
        ENVELOPE_ON | ENVELOPE_LOOP,
        [0, 3, 0, 0],
        &[(0, 0), (8, 10), (-8, 20), (0, 30)],
    )
}

const SHAPE: SampleShape = SampleShape {
    flags: HELD_SAMPLE | LOOPS | SUSTAINS,
    looped: None,
    sustain: (32, 160),
    vibrato: [16, 24, 64, 3],
    stereo: false,
};

fn opening() -> Vec<Vec<Cell>> {
    vec![
        vec![
            play(C5).with(b'Z', 0x50).volume(48),
            second(C5 + 7).with(b'H', 0x46),
        ],
        vec![Cell::default(), command(b'S', 0x33)],
        vec![play(C5 + 4), command(b'H', 0x00)],
        vec![command(b'S', 0xb0), command(b'Y', 0x86)],
        vec![play(C5 + 7).with(b'Z', 0x30), command(b'S', 0x53)],
        vec![command(b'D', 0x02), second(C5 + 12).with(b'Y', 0x48)],
        vec![OFF, Cell::default()],
        vec![command(b'S', 0xb2), command(b'J', 0x47)],
        vec![play(C5 + 2).with(b'W', 0x01), second(C5 + 3)],
        vec![command(b'S', 0x71), command(b'R', 0x44)],
        vec![play(C5 + 9).with(b'X', 0x40), command(b'S', 0x91)],
        vec![FADE_NOTE, second(C5 + 5).with(b'Q', 0x03)],
        vec![play(C5 + 11).with(b'Z', 0x7f), command(b'S', 0x90)],
        vec![command(b'S', 0x70), second(C5 + 5)],
    ]
}

fn crowd() -> Vec<Vec<Cell>> {
    let cycled =
        |row: u8, step: u16, span: u16| u8::try_from(u16::from(row) * step % span).unwrap_or(0);
    (0_u8..40)
        .map(|row| {
            let first = if row % 10 == 9 {
                command(b'S', 0x71)
            } else {
                play(C5 - 12 + cycled(row, 5, 36)).with(b'Z', cycled(row, 11, 128))
            };
            let other = if row % 2 == 0 {
                second(C5 + cycled(row, 7, 24))
            } else if row % 5 == 0 {
                command(b'S', 0x72)
            } else {
                Cell::default()
            };
            vec![first, other]
        })
        .collect()
}

pub(super) fn rich() -> Vec<u8> {
    file_shaped(
        INSTRUMENTS | LINEAR,
        4,
        &[0, 1, 255],
        &[opening(), crowd()],
        256,
        &[continuing(), fading()],
        SHAPE,
    )
}

pub(super) fn song_of(bytes: &[u8]) -> Result<Song, String> {
    Ok(Song::from_parsed(
        parse_it(bytes).map_err(|err| format!("{err:?}"))?,
    ))
}

pub(super) fn render_ticks(
    engine: &mut Engine,
    ticks: usize,
    out: &mut Vec<(f32, f32)>,
) -> Result<(), String> {
    let (mut left, mut right) = (vec![0.0_f32; 8_192], vec![0.0_f32; 8_192]);
    for _ in 0..ticks {
        if engine.ended() {
            break;
        }
        engine
            .render(&mut left, &mut right, 1, 0)
            .map_err(|err| format!("{err:?}"))?;
        let rest = engine.state().tick_frames_left;
        engine
            .render(&mut left, &mut right, rest, 1)
            .map_err(|err| format!("{err:?}"))?;
        out.extend(
            left.iter()
                .zip(&right)
                .take(rest + 1)
                .map(|(&l, &r)| (l, r)),
        );
    }
    Ok(())
}

pub(super) fn render_frames(engine: &mut Engine, frames: usize) -> Result<Vec<(f32, f32)>, String> {
    let (mut left, mut right) = (vec![0.0_f32; frames], vec![0.0_f32; frames]);
    engine
        .render(&mut left, &mut right, frames, 0)
        .map_err(|err| format!("{err:?}"))?;
    Ok(left.into_iter().zip(right).collect())
}

pub(super) fn parting(
    ours: &[(f32, f32)],
    theirs: &[(f32, f32)],
    within: f32,
) -> Option<(usize, f32)> {
    let mut first = None;
    let mut most = 0.0_f32;
    for (at, (a, b)) in ours.iter().zip(theirs).enumerate() {
        let apart = (a.0 - b.0).abs().max((a.1 - b.1).abs());
        let differ = if within > 0.0 {
            apart > within
        } else {
            a.0.to_bits() != b.0.to_bits() || a.1.to_bits() != b.1.to_bits()
        };
        if differ {
            first = first.or(Some(at));
            most = most.max(apart);
        }
    }
    first.map(|at| (at, most))
}

pub(super) fn pooled_active(engine: &Engine) -> usize {
    let pattern = usize::from(engine.state().module.channels().get());
    engine
        .state()
        .channels
        .iter()
        .skip(pattern)
        .filter(|channel| channel.active)
        .count()
}

pub(super) fn frame_of(at: u64) -> Result<f64, String> {
    Ok(f64::from(
        u32::try_from(at).map_err(|err| format!("{err}"))?,
    ))
}
