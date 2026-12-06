use std::f64::consts::PI;

use lighttracker_engine::f64_to_f32;

use crate::it_writer::{
    ItBits, ItCell, ItEnvelope, ItFlags, ItInstrument, ItLoop, ItPattern, ItSample, ItSong,
    ItVibrato, it_keyboard,
};
use crate::primitives::{low_u8_usize, round_i32, usize_to_f64};
use crate::song::Measure;

#[derive(Debug, Clone)]
pub struct ItFamily {
    pub name: String,
    pub song: ItSong,
    pub measure: Measure,
}

#[derive(Debug, Clone)]
pub struct ItCorpusSong {
    pub name: String,
    pub song: ItSong,
}

pub const C5: u8 = 60;
const OFF: u8 = 255;
const CUT: u8 = 254;
const FADE: u8 = 130;

type Row = Vec<Option<ItCell>>;

fn sine_frames() -> Vec<f32> {
    (0..32)
        .map(|frame| {
            let v = round_i32(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            f64_to_f32(f64::from(v) / 128.0)
        })
        .collect()
}

fn pluck_frames() -> Vec<f32> {
    (0..8_192)
        .map(|frame| {
            let f = usize_to_f64(frame);
            let v = round_i32(127.0 * (-f / 2500.0).exp() * ((2.0 * PI * f) / 32.0).sin());
            f64_to_f32(f64::from(v) / 128.0)
        })
        .collect()
}

/// Looped 32-frame 8-bit sine at 8363 Hz.
#[must_use]
pub fn tone_sample() -> ItSample {
    ItSample {
        name: Some(String::from("tone")),
        frames: sine_frames(),
        bits: ItBits::Eight,
        c5_speed: 8_363,
        volume: 64,
        loop_: Some(ItLoop {
            start: 0,
            end: 32,
            ping_pong: false,
        }),
        ..ItSample::default()
    }
}

/// Unlooped 8192-frame decaying 8-bit sine at 8363 Hz.
#[must_use]
pub fn plucked_sample() -> ItSample {
    ItSample {
        name: Some(String::from("pluck")),
        frames: pluck_frames(),
        bits: ItBits::Eight,
        c5_speed: 8_363,
        volume: 64,
        ..ItSample::default()
    }
}

fn long_pluck_sample() -> ItSample {
    let frames = (0..48_000)
        .map(|frame| {
            let f = usize_to_f64(frame);
            let v = round_i32(127.0 * (-f / 12_000.0).exp() * ((2.0 * PI * f) / 32.0).sin());
            f64_to_f32(f64::from(v) / 128.0)
        })
        .collect();
    ItSample {
        name: Some(String::from("long pluck")),
        frames,
        bits: ItBits::Eight,
        c5_speed: 8_363,
        volume: 64,
        ..ItSample::default()
    }
}

fn empty_sample() -> ItSample {
    ItSample {
        name: Some(String::from("empty")),
        frames: Vec::new(),
        bits: ItBits::Eight,
        c5_speed: 8_363,
        volume: 64,
        ..ItSample::default()
    }
}

const fn with_cmd(mut cell: ItCell, letter: char, parameter: u8) -> ItCell {
    cell.command = Some((letter, parameter));
    cell
}

const fn note(value: u8) -> ItCell {
    ItCell {
        note: Some(value),
        instrument: Some(1),
        volume: None,
        command: None,
    }
}

const fn note_inst(value: u8, instrument: u8) -> ItCell {
    ItCell {
        note: Some(value),
        instrument: Some(instrument),
        volume: None,
        command: None,
    }
}

const fn bare_note(value: u8) -> ItCell {
    ItCell {
        note: Some(value),
        instrument: None,
        volume: None,
        command: None,
    }
}

const fn command(letter: char, parameter: u8) -> ItCell {
    ItCell {
        note: None,
        instrument: None,
        volume: None,
        command: Some((letter, parameter)),
    }
}

const fn volume(byte: u8) -> ItCell {
    ItCell {
        note: None,
        instrument: None,
        volume: Some(byte),
        command: None,
    }
}

fn row1(cell: ItCell) -> Row {
    vec![Some(cell)]
}

fn row2(first: Option<ItCell>, second: Option<ItCell>) -> Row {
    vec![first, second]
}

fn empty_row() -> Row {
    Vec::new()
}

fn song_of(
    rows: Vec<Row>,
    length: u16,
    samples: Vec<ItSample>,
    flags: ItFlags,
    instruments: Vec<ItInstrument>,
) -> ItSong {
    ItSong {
        speed: 6,
        tempo: 125,
        flags,
        orders: vec![0, 255],
        patterns: vec![ItPattern {
            rows: length,
            cells: rows,
        }],
        samples,
        instruments,
        ..ItSong::default()
    }
}

fn sample_song(rows: Vec<Row>, length: u16, samples: Vec<ItSample>) -> ItSong {
    song_of(rows, length, samples, ItFlags::default(), Vec::new())
}

fn sample_song_flags(
    rows: Vec<Row>,
    length: u16,
    samples: Vec<ItSample>,
    flags: ItFlags,
) -> ItSong {
    song_of(rows, length, samples, flags, Vec::new())
}

fn inst_song(
    rows: Vec<Row>,
    length: u16,
    samples: Vec<ItSample>,
    instruments: Vec<ItInstrument>,
) -> ItSong {
    song_of(
        rows,
        length,
        samples,
        ItFlags {
            instruments: true,
            ..ItFlags::default()
        },
        instruments,
    )
}

fn volume_slides() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'D', 0x04)),
        row1(command('D', 0x00)),
        row1(command('D', 0x30)),
        row1(command('D', 0x2f)),
        row1(command('D', 0xf3)),
        row1(command('D', 0x00)),
        row1(command('D', 0x08)),
        row1(command('D', 0x00)),
    ]
}

fn portamento() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'E', 0x01)),
        row1(command('F', 0x02)),
        row1(command('E', 0x00)),
        row1(command('F', 0xf4)),
        row1(command('E', 0xe8)),
        row1(command('F', 0x00)),
        empty_row(),
        row1(command('E', 0x03)),
    ]
}

fn tone_portamento() -> Vec<Row> {
    vec![
        row1(note(C5)),
        row1(with_cmd(note(C5 + 2), 'G', 0x08)),
        row1(command('G', 0x00)),
        row1(with_cmd(note(C5 - 3), 'G', 0x10)),
        row1(command('G', 0x00)),
        row1(command('G', 0x00)),
        row1(with_cmd(note(C5), 'G', 0x20)),
        row1(command('G', 0x00)),
    ]
}

fn shared_portamento() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'E', 0x02)),
        row1(with_cmd(note(C5 + 4), 'G', 0x00)),
        row1(command('G', 0x00)),
        row1(command('F', 0x03)),
        row1(with_cmd(note(C5 - 2), 'G', 0x00)),
        row1(command('G', 0x00)),
        row1(with_cmd(note(C5 + 3), 'G', 0x06)),
        row1(command('E', 0x00)),
    ]
}

fn vibrato() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'H', 0x48)),
        row1(command('H', 0x00)),
        row1(command('H', 0x84)),
        row1(command('U', 0x8f)),
        row1(command('S', 0x31)),
        row1(command('H', 0x44)),
        row1(command('S', 0x32)),
        row1(command('H', 0x22)),
    ]
}

fn arpeggio() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'J', 0x47)),
        row1(command('J', 0x00)),
        row1(command('J', 0x37)),
        row1(command('J', 0x00)),
        row1(command('J', 0x0c)),
        empty_row(),
        row1(command('J', 0x00)),
    ]
}

fn tremor() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'I', 0x12)),
        row1(command('I', 0x00)),
        row1(command('I', 0x31)),
        row1(command('I', 0x00)),
    ]
}

fn slides_beside() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'H', 0x46)),
        row1(command('K', 0x02)),
        row1(command('K', 0x00)),
        row1(command('K', 0x20)),
        row1(with_cmd(note(C5 + 5), 'G', 0x02)),
        row1(command('L', 0x03)),
        row1(command('L', 0x00)),
        row1(command('L', 0x30)),
    ]
}

fn channel_volume() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'M', 0x30)),
        row1(command('N', 0x02)),
        row1(command('N', 0x00)),
        row1(command('N', 0x30)),
        row1(command('M', 0x40)),
        row1(command('N', 0xf4)),
        row1(command('N', 0x4f)),
        empty_row(),
    ]
}

fn sample_offset() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'O', 0x08)),
        empty_row(),
        empty_row(),
        row1(with_cmd(note(C5), 'O', 0x10)),
        empty_row(),
        empty_row(),
        row1(with_cmd(note(C5), 'O', 0x00)),
        empty_row(),
        empty_row(),
        row1(note(C5)),
        empty_row(),
        empty_row(),
    ]
}

fn panning() -> Vec<Row> {
    vec![
        row2(
            Some(with_cmd(note(C5), 'X', 0x00)),
            Some(with_cmd(note(C5 + 7), 'X', 0xff)),
        ),
        empty_row(),
        row2(Some(command('S', 0x8c)), Some(command('S', 0x83))),
        empty_row(),
        row2(Some(command('P', 0x02)), Some(command('P', 0x20))),
        row2(Some(command('P', 0x00)), Some(command('P', 0x00))),
        row2(Some(volume(160)), Some(volume(140))),
        empty_row(),
    ]
}

fn retrigger() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'Q', 0x03)),
        row1(command('Q', 0x00)),
        row1(command('Q', 0x84)),
        row1(command('Q', 0x00)),
        row1(command('Q', 0xa2)),
        row1(command('Q', 0x00)),
    ]
}

fn tremolo() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'R', 0x48)),
        row1(command('R', 0x00)),
        row1(command('R', 0x84)),
        row1(command('S', 0x41)),
        row1(command('R', 0x44)),
        row1(command('S', 0x42)),
        row1(command('R', 0x22)),
        empty_row(),
    ]
}

fn tempo_and_speed() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'A', 0x03)),
        row1(note(C5)),
        row1(with_cmd(note(C5), 'T', 0x50)),
        row1(note(C5)),
        row1(with_cmd(note(C5), 'T', 0x14)),
        row1(with_cmd(note(C5), 'T', 0x03)),
        row1(with_cmd(note(C5), 'A', 0x08)),
        row1(note(C5)),
    ]
}

fn global_volume() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'V', 0x40)),
        row1(command('W', 0x02)),
        row1(command('W', 0x00)),
        row1(command('W', 0x30)),
        row1(command('V', 0x80)),
        row1(command('W', 0xf8)),
        row1(command('W', 0x8f)),
        empty_row(),
    ]
}

fn row_commands() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'S', 0xd3)),
        empty_row(),
        row1(with_cmd(note(C5), 'S', 0xc2)),
        empty_row(),
        row1(with_cmd(note(C5), 'S', 0xe2)),
        row1(with_cmd(note(C5), 'S', 0xb0)),
        row1(with_cmd(note(C5), 'S', 0x60)),
        row1(with_cmd(note(C5), 'S', 0xb2)),
        empty_row(),
    ]
}

fn volume_column() -> Vec<Row> {
    vec![
        row1(ItCell {
            volume: Some(40),
            ..note(C5)
        }),
        row1(volume(65 + 4)),
        row1(volume(75 + 6)),
        row1(volume(85 + 3)),
        row1(volume(95 + 5)),
        row1(volume(140)),
        row1(volume(180)),
        row1(volume(64)),
    ]
}

fn volume_column_pitch() -> Vec<Row> {
    vec![
        row1(ItCell {
            volume: Some(105 + 4),
            ..note(C5)
        }),
        row1(volume(105)),
        row1(volume(115 + 6)),
        row1(ItCell {
            volume: Some(193 + 3),
            ..note(C5 + 4)
        }),
        row1(volume(193)),
        row1(ItCell {
            volume: Some(203 + 6),
            command: Some(('H', 0x40)),
            ..ItCell::default()
        }),
        row1(volume(203)),
        empty_row(),
    ]
}

fn enveloped_instrument() -> ItInstrument {
    ItInstrument {
        fadeout: 256,
        volume_envelope: Some(ItEnvelope {
            nodes: vec![(64, 0), (24, 30), (48, 60), (0, 120)],
            sustain: Some((1, 2)),
            ..ItEnvelope::default()
        }),
        ..ItInstrument::default()
    }
}

fn envelopes() -> Vec<Row> {
    vec![
        row1(note(C5)),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        row1(bare_note(OFF)),
        empty_row(),
        empty_row(),
        empty_row(),
        row1(note(C5)),
        empty_row(),
        empty_row(),
        empty_row(),
        row1(bare_note(FADE)),
        empty_row(),
        empty_row(),
        empty_row(),
    ]
}

fn panned_instrument() -> ItInstrument {
    ItInstrument {
        pitch_pan_separation: 16,
        pitch_pan_center: C5,
        pan_envelope: Some(ItEnvelope {
            nodes: vec![(-32, 0), (32, 40), (-32, 80)],
            loop_: Some((0, 2)),
            ..ItEnvelope::default()
        }),
        ..ItInstrument::default()
    }
}

fn pan_envelope() -> Vec<Row> {
    vec![
        row1(note(C5 - 12)),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        row1(note(C5 + 12)),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
    ]
}

fn pitched_instrument() -> ItInstrument {
    ItInstrument {
        pitch_envelope: Some(ItEnvelope {
            nodes: vec![(0, 0), (16, 24), (-16, 48), (0, 72)],
            ..ItEnvelope::default()
        }),
        ..ItInstrument::default()
    }
}

fn held_single() -> Vec<Row> {
    let mut rows = Vec::with_capacity(12);
    rows.push(row1(note(C5)));
    rows.extend(std::iter::repeat_n(empty_row(), 11));
    rows
}

fn note_action_instruments() -> Vec<ItInstrument> {
    vec![
        ItInstrument {
            new_note_action: 1,
            volume_envelope: Some(ItEnvelope {
                nodes: vec![(64, 0), (0, 80)],
                ..ItEnvelope::default()
            }),
            ..ItInstrument::default()
        },
        ItInstrument {
            new_note_action: 2,
            fadeout: 128,
            volume_envelope: Some(ItEnvelope {
                nodes: vec![(64, 0), (32, 10), (32, 20), (0, 60)],
                sustain: Some((1, 2)),
                ..ItEnvelope::default()
            }),
            ..ItInstrument::default()
        },
        ItInstrument {
            new_note_action: 3,
            fadeout: 512,
            ..ItInstrument::default()
        },
        ItInstrument {
            new_note_action: 1,
            duplicate_check: 1,
            duplicate_action: 0,
            ..ItInstrument::default()
        },
    ]
}

fn new_note_actions() -> Vec<Row> {
    vec![
        row1(note_inst(C5, 1)),
        empty_row(),
        row1(note_inst(C5 + 4, 1)),
        empty_row(),
        row1(note_inst(C5, 2)),
        empty_row(),
        row1(note_inst(C5 + 7, 2)),
        empty_row(),
        row1(note_inst(C5, 3)),
        empty_row(),
        row1(with_cmd(note_inst(C5 + 3, 3), 'S', 0x71)),
        empty_row(),
        row1(note_inst(C5, 4)),
        empty_row(),
        row1(note_inst(C5, 4)),
        row1(command('S', 0x73)),
    ]
}

fn filtered_instrument() -> ItInstrument {
    ItInstrument {
        filter_cutoff: Some(50),
        filter_resonance: Some(40),
        ..ItInstrument::default()
    }
}

fn filter_rows() -> Vec<Row> {
    vec![
        row1(note(C5)),
        empty_row(),
        row1(command('Z', 0x60)),
        empty_row(),
        row1(command('Z', 0x20)),
        empty_row(),
        row1(command('Z', 0x84)),
        empty_row(),
        row1(command('Z', 0x40)),
        empty_row(),
        row1(command('Z', 0x8f)),
        empty_row(),
    ]
}

fn filter_enveloped_instrument() -> ItInstrument {
    ItInstrument {
        pitch_envelope: Some(ItEnvelope {
            nodes: vec![(32, 0), (-24, 40), (32, 80)],
            filter: true,
            ..ItEnvelope::default()
        }),
        ..ItInstrument::default()
    }
}

fn two_held() -> Vec<Row> {
    vec![
        row1(note_inst(C5, 1)),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        row1(note_inst(C5, 2)),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
    ]
}

fn sustain_loop_rows() -> Vec<Row> {
    vec![
        row1(note(C5)),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        row1(bare_note(OFF)),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
    ]
}

fn compressed_samples() -> Vec<ItSample> {
    let plucked = plucked_sample();
    let frames_16 = plucked
        .frames
        .iter()
        .map(|&level| f64_to_f32(f64::from(round_i32(f64::from(level) * 32_767.0)) / 32_768.0))
        .collect();
    vec![
        ItSample {
            compressed: true,
            ..plucked.clone()
        },
        ItSample {
            bits: ItBits::Sixteen,
            frames: frames_16,
            compressed: true,
            ..plucked
        },
    ]
}

fn compressed_rows() -> Vec<Row> {
    vec![
        row1(note_inst(C5, 1)),
        empty_row(),
        empty_row(),
        empty_row(),
        row1(note_inst(C5 + 5, 2)),
        empty_row(),
        empty_row(),
        empty_row(),
    ]
}

fn panbrello() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'Y', 0x48)),
        row1(command('Y', 0x00)),
        row1(command('Y', 0x84)),
        row1(command('S', 0x51)),
        row1(command('Y', 0x44)),
        empty_row(),
    ]
}

fn surround() -> Vec<Row> {
    vec![
        row2(
            Some(with_cmd(note(C5), 'S', 0x91)),
            Some(with_cmd(note(C5 + 7), 'X', 0x40)),
        ),
        empty_row(),
        empty_row(),
        row2(Some(command('S', 0x90)), None),
        empty_row(),
        empty_row(),
    ]
}

fn sixty_four_channels() -> Vec<Row> {
    (0_usize..16)
        .map(|row| {
            (0_usize..64)
                .map(|channel| {
                    if channel % 16 == row {
                        Some(ItCell {
                            note: Some(C5 - 12 + low_u8_usize(channel % 24)),
                            instrument: Some(1),
                            volume: Some(6),
                            command: None,
                        })
                    } else {
                        None
                    }
                })
                .collect()
        })
        .collect()
}

fn carried_instrument() -> ItInstrument {
    ItInstrument {
        volume_envelope: Some(ItEnvelope {
            nodes: vec![(64, 0), (0, 40), (64, 80)],
            loop_: Some((0, 2)),
            carry: true,
            ..ItEnvelope::default()
        }),
        ..ItInstrument::default()
    }
}

fn carried_notes() -> Vec<Row> {
    vec![
        row1(note(C5)),
        empty_row(),
        row1(note(C5 + 3)),
        empty_row(),
        row1(note(C5 + 5)),
        empty_row(),
        row1(bare_note(C5)),
        empty_row(),
        row1(note(C5 + 7)),
        empty_row(),
        empty_row(),
    ]
}

fn carried_held_instrument() -> ItInstrument {
    ItInstrument {
        volume_envelope: Some(ItEnvelope {
            nodes: vec![(64, 0), (8, 12), (8, 400)],
            carry: true,
            ..ItEnvelope::default()
        }),
        ..ItInstrument::default()
    }
}

fn note_after_cut() -> Vec<Row> {
    vec![
        row1(note(C5)),
        empty_row(),
        row1(bare_note(CUT)),
        row1(bare_note(C5)),
        empty_row(),
        empty_row(),
        empty_row(),
    ]
}

fn ending_instrument() -> ItInstrument {
    ItInstrument {
        volume_envelope: Some(ItEnvelope {
            nodes: vec![(64, 0), (0, 12)],
            ..ItEnvelope::default()
        }),
        ..ItInstrument::default()
    }
}

fn lone_after_end() -> Vec<Row> {
    vec![
        row1(note(C5)),
        empty_row(),
        empty_row(),
        empty_row(),
        row1(ItCell {
            instrument: Some(1),
            ..ItCell::default()
        }),
        empty_row(),
        empty_row(),
        empty_row(),
    ]
}

fn fading_instrument() -> ItInstrument {
    ItInstrument {
        fadeout: 1024,
        ..ItInstrument::default()
    }
}

fn portamento_after_fade() -> Vec<Row> {
    vec![
        row1(note(C5)),
        row1(bare_note(FADE)),
        empty_row(),
        empty_row(),
        row1(with_cmd(note(C5 + 4), 'G', 0x02)),
        row1(command('G', 0x00)),
        empty_row(),
        empty_row(),
    ]
}

fn ending_and_fading_instrument() -> ItInstrument {
    ItInstrument {
        fadeout: 128,
        volume_envelope: Some(ItEnvelope {
            nodes: vec![(64, 0), (32, 6)],
            ..ItEnvelope::default()
        }),
        ..ItInstrument::default()
    }
}

fn retrigger_after_fade() -> Vec<Row> {
    vec![
        row1(note(C5)),
        empty_row(),
        empty_row(),
        empty_row(),
        row1(command('Q', 0x04)),
        row1(command('Q', 0x04)),
        empty_row(),
        empty_row(),
    ]
}

fn retrigger_slid() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'F', 0x08)),
        row1(command('Q', 0x03)),
        row1(command('Q', 0x03)),
        row1(command('Q', 0x03)),
        empty_row(),
    ]
}

fn decaying_instrument() -> ItInstrument {
    ItInstrument {
        volume_envelope: Some(ItEnvelope {
            nodes: vec![(64, 0), (0, 48)],
            ..ItEnvelope::default()
        }),
        ..ItInstrument::default()
    }
}

fn retrigger_decaying() -> Vec<Row> {
    let mut rows = Vec::with_capacity(8);
    rows.push(row1(with_cmd(note(C5), 'Q', 0x03)));
    rows.extend(std::iter::repeat_n(row1(command('Q', 0x03)), 7));
    rows
}

fn retrigger_released() -> Vec<Row> {
    vec![
        row1(note(C5)),
        row1(ItCell {
            note: Some(OFF),
            command: Some(('Q', 0x03)),
            ..ItCell::default()
        }),
        row1(command('Q', 0x03)),
        row1(command('Q', 0x03)),
        row1(command('Q', 0x03)),
        empty_row(),
    ]
}

fn keyed_to(sample: u8) -> ItInstrument {
    ItInstrument {
        keyboard: Some(it_keyboard(|key| {
            (key, if key == C5 + 2 { sample } else { 1 })
        })),
        ..ItInstrument::default()
    }
}

fn offset_on_empty_key() -> Vec<Row> {
    vec![
        row1(note(C5)),
        empty_row(),
        empty_row(),
        empty_row(),
        row1(with_cmd(note(C5 + 2), 'O', 0x80)),
        empty_row(),
        empty_row(),
        empty_row(),
    ]
}

fn note_after_empty_sample() -> Vec<Row> {
    vec![
        row1(note(C5 + 2)),
        empty_row(),
        row1(bare_note(C5)),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
    ]
}

fn note_on_missing_sample() -> Vec<Row> {
    vec![
        row1(note(C5)),
        empty_row(),
        empty_row(),
        empty_row(),
        row1(note(C5 + 2)),
        empty_row(),
        empty_row(),
        empty_row(),
    ]
}

fn switched_on_instrument() -> ItInstrument {
    ItInstrument {
        fadeout: 256,
        volume_envelope: Some(ItEnvelope {
            nodes: vec![(64, 0), (64, 300)],
            sustain: Some((0, 1)),
            enabled: false,
            ..ItEnvelope::default()
        }),
        ..ItInstrument::default()
    }
}

fn off_after_s78() -> Vec<Row> {
    vec![
        row1(with_cmd(note(C5), 'S', 0x78)),
        empty_row(),
        row1(bare_note(OFF)),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
    ]
}

fn portamento_to_itself() -> Vec<Row> {
    vec![
        row1(note(C5)),
        row1(ItCell {
            note: Some(C5),
            volume: Some(117),
            command: Some(('G', 0x01)),
            ..ItCell::default()
        }),
        row1(ItCell {
            volume: Some(117),
            command: Some(('G', 0x00)),
            ..ItCell::default()
        }),
        empty_row(),
        empty_row(),
    ]
}

fn off_with_other_instruments() -> Vec<ItInstrument> {
    vec![
        ItInstrument {
            fadeout: 64,
            volume_envelope: Some(ItEnvelope {
                nodes: vec![(64, 0), (40, 12), (40, 24), (10, 60)],
                sustain: Some((1, 2)),
                ..ItEnvelope::default()
            }),
            ..ItInstrument::default()
        },
        ItInstrument {
            fadeout: 64,
            volume_envelope: Some(ItEnvelope {
                nodes: vec![(30, 0), (30, 10)],
                sustain: Some((0, 1)),
                ..ItEnvelope::default()
            }),
            keyboard: Some(it_keyboard(|key| (key, 2))),
            ..ItInstrument::default()
        },
    ]
}

fn off_with_other_rows() -> Vec<Row> {
    vec![
        row1(note_inst(C5, 1)),
        empty_row(),
        row1(note_inst(OFF, 2)),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
        empty_row(),
    ]
}

/// Builds all 47 crafted IT corpus families.
#[must_use]
pub fn it_families() -> Vec<ItFamily> {
    let tone = tone_sample();
    let plucked = plucked_sample();

    // Rate 255 reaches full depth in 1 tick so bend exceeds the 5-cent pitch tolerance.
    let auto_vibrato_tone = ItSample {
        vibrato: Some(ItVibrato {
            speed: 12,
            depth: 24,
            rate: 255,
            wave: 0,
        }),
        ..tone.clone()
    };
    let auto_vibrato_waves = vec![
        ItSample {
            vibrato: Some(ItVibrato {
                speed: 10,
                depth: 32,
                rate: 255,
                wave: 2,
            }),
            ..tone.clone()
        },
        ItSample {
            vibrato: Some(ItVibrato {
                speed: 6,
                depth: 20,
                rate: 255,
                wave: 1,
            }),
            ..tone.clone()
        },
    ];
    let sustained = ItSample {
        sustain: Some(ItLoop {
            start: 0,
            end: 32,
            ping_pong: false,
        }),
        ..plucked.clone()
    };
    let held_tone = ItSample {
        name: Some(String::from("held")),
        volume: 48,
        sustain: Some(ItLoop {
            start: 0,
            end: 32,
            ping_pong: false,
        }),
        ..tone.clone()
    };
    let plucked_panned = ItSample {
        pan: Some(10),
        ..plucked.clone()
    };

    vec![
        ItFamily {
            name: String::from("volume slides"),
            song: sample_song(volume_slides(), 10, vec![tone.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("portamento"),
            song: sample_song(portamento(), 10, vec![tone.clone()]),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("portamento, Amiga slides"),
            song: sample_song_flags(
                portamento(),
                10,
                vec![tone.clone()],
                ItFlags {
                    linear_slides: false,
                    ..ItFlags::default()
                },
            ),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("tone portamento"),
            song: sample_song(tone_portamento(), 10, vec![tone.clone()]),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("tone portamento, compatible Gxx"),
            song: sample_song_flags(
                shared_portamento(),
                10,
                vec![tone.clone()],
                ItFlags {
                    compatible_gxx: true,
                    ..ItFlags::default()
                },
            ),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("vibrato"),
            song: sample_song(vibrato(), 10, vec![tone.clone()]),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("vibrato, old effects"),
            song: sample_song_flags(
                vibrato(),
                10,
                vec![tone.clone()],
                ItFlags {
                    old_effects: true,
                    ..ItFlags::default()
                },
            ),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("arpeggio"),
            song: sample_song(arpeggio(), 9, vec![tone.clone()]),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("tremor"),
            song: sample_song(tremor(), 6, vec![tone.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("vibrato and tone portamento beside volume slides"),
            song: sample_song(slides_beside(), 10, vec![tone.clone()]),
            measure: Measure::EnvelopeAndPitch,
        },
        ItFamily {
            name: String::from("channel volume"),
            song: sample_song(channel_volume(), 10, vec![tone.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("sample offset"),
            song: sample_song(sample_offset(), 12, vec![plucked.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("panning"),
            song: sample_song(panning(), 10, vec![tone.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("retrigger"),
            song: sample_song(retrigger(), 8, vec![plucked.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("tremolo"),
            song: sample_song(tremolo(), 10, vec![tone.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("tempo and speed"),
            song: sample_song(tempo_and_speed(), 10, vec![plucked.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("global volume"),
            song: sample_song(global_volume(), 10, vec![tone.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("note delay, cut, pattern delay and loop"),
            song: sample_song(row_commands(), 10, vec![plucked.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("volume column"),
            song: sample_song(volume_column(), 10, vec![tone.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("volume column pitch slides, portamento and vibrato"),
            song: sample_song(volume_column_pitch(), 10, vec![tone.clone()]),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("volume envelope, sustain, note off and fade"),
            song: inst_song(
                envelopes(),
                24,
                vec![tone.clone()],
                vec![enveloped_instrument()],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("pan envelope and pitch-pan separation"),
            song: inst_song(
                pan_envelope(),
                14,
                vec![tone.clone()],
                vec![panned_instrument()],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("pitch envelope"),
            song: inst_song(
                held_single(),
                14,
                vec![tone.clone()],
                vec![pitched_instrument()],
            ),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("new note actions, duplicate checks and S7x"),
            song: inst_song(
                new_note_actions(),
                20,
                vec![plucked.clone()],
                note_action_instruments(),
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("filter: cutoff, resonance and Zxx"),
            song: inst_song(
                filter_rows(),
                14,
                vec![tone.clone()],
                vec![filtered_instrument()],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("filter envelope"),
            song: inst_song(
                held_single(),
                14,
                vec![tone.clone()],
                vec![filter_enveloped_instrument()],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("auto-vibrato"),
            song: sample_song(held_single(), 14, vec![auto_vibrato_tone]),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("auto-vibrato, square and ramp waves"),
            song: sample_song(two_held(), 14, auto_vibrato_waves),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("panbrello"),
            song: sample_song(panbrello(), 8, vec![tone.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("sustain loop"),
            song: sample_song(sustain_loop_rows(), 14, vec![sustained]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("compressed samples"),
            song: sample_song(compressed_rows(), 10, compressed_samples()),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("surround"),
            song: sample_song(surround(), 8, vec![tone.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("64 channels"),
            song: sample_song(sixty_four_channels(), 18, vec![tone.clone()]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("envelope carry through notes that send the voice to the pool"),
            song: inst_song(
                carried_notes(),
                11,
                vec![tone.clone()],
                vec![carried_instrument()],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("envelope carry, a note after a note cut"),
            song: inst_song(
                note_after_cut(),
                7,
                vec![tone.clone()],
                vec![carried_held_instrument()],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("a lone instrument after the envelope ended on 0"),
            song: inst_song(
                lone_after_end(),
                8,
                vec![tone.clone()],
                vec![ending_instrument()],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("tone portamento after the note faded out"),
            song: inst_song(
                portamento_after_fade(),
                8,
                vec![tone.clone()],
                vec![fading_instrument()],
            ),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("retrigger after the note faded out"),
            song: inst_song(
                retrigger_after_fade(),
                8,
                vec![tone.clone()],
                vec![ending_and_fading_instrument()],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("retrigger keeps a slid pitch"),
            song: sample_song(retrigger_slid(), 5, vec![tone.clone()]),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("retrigger keeps the envelope going"),
            song: inst_song(
                retrigger_decaying(),
                8,
                vec![tone.clone()],
                vec![decaying_instrument()],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("retrigger after a note off"),
            song: sample_song(retrigger_released(), 6, vec![plucked]),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("sample offset beside a note on an empty key"),
            song: inst_song(
                offset_on_empty_key(),
                8,
                vec![long_pluck_sample()],
                vec![keyed_to(0)],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("a note after a key on a sample without frames"),
            song: inst_song(
                note_after_empty_sample(),
                8,
                vec![tone.clone(), empty_sample()],
                vec![keyed_to(2)],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("a key past the samples the file holds"),
            song: inst_song(
                note_on_missing_sample(),
                8,
                vec![tone.clone()],
                vec![keyed_to(5)],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from(
                "a note off after S78 turned on an envelope the instrument leaves off",
            ),
            song: inst_song(
                off_after_s78(),
                8,
                vec![tone.clone()],
                vec![switched_on_instrument()],
            ),
            measure: Measure::Envelope,
        },
        ItFamily {
            name: String::from("tone portamento to the sounding note beside a pitch slide"),
            song: sample_song(portamento_to_itself(), 5, vec![tone]),
            measure: Measure::Pitch,
        },
        ItFamily {
            name: String::from("a note off with another instrument, old effects"),
            song: song_of(
                off_with_other_rows(),
                8,
                vec![held_tone, plucked_panned],
                ItFlags {
                    instruments: true,
                    old_effects: true,
                    ..ItFlags::default()
                },
                off_with_other_instruments(),
            ),
            measure: Measure::Envelope,
        },
    ]
}

/// Non-measured IT corpus songs (song message and multi-subsong orders).
#[must_use]
pub fn it_corpus_songs() -> Vec<ItCorpusSong> {
    let patterns = [0_u8, 4, 7]
        .into_iter()
        .map(|step| ItPattern {
            rows: 16,
            cells: vec![row1(ItCell {
                note: Some(C5 + step),
                instrument: Some(1),
                volume: Some(48),
                command: None,
            })],
        })
        .collect();
    vec![ItCorpusSong {
        name: String::from("song message and three songs"),
        song: ItSong {
            message: Some(vec![
                String::from("Impulse Tracker"),
                String::from("three songs in one file"),
            ]),
            orders: vec![0, 255, 1, 255, 2, 255],
            patterns,
            samples: vec![tone_sample()],
            ..ItSong::default()
        },
    }]
}
