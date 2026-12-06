use std::f64::consts::PI;

use crate::primitives::{low_u8_usize, round_i32, usize_to_f64};
use crate::six69_writer::{
    Six69Cell, Six69File, Six69Magic, Six69Pattern, Six69Sample, command, command_cell, note_cell,
    volume_cell,
};
use crate::song::Measure;

#[derive(Debug, Clone)]
pub struct Six69Family {
    pub name: String,
    pub file: Six69File,
    pub measure: Measure,
}

const NONE: u8 = 0xff;
// 669 C-4 (8363 Hz).
const C4: u8 = 24;

#[derive(Clone, Copy)]
enum SampleKind {
    Tone,
    Pluck,
}

fn tone_frames() -> Vec<u8> {
    (0..32)
        .map(|frame| {
            let level = 128 + round_i32(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            u8::try_from(level.clamp(0, 255)).unwrap_or(128)
        })
        .collect()
}

fn pluck_frames() -> Vec<u8> {
    (0..3_000)
        .map(|frame| {
            let f = usize_to_f64(frame);
            let level = 128 + round_i32(120.0 * (-f / 700.0).exp() * ((2.0 * PI * f) / 16.0).sin());
            u8::try_from(level.clamp(0, 255)).unwrap_or(128)
        })
        .collect()
}

fn song_of(patterns: Vec<Six69Pattern>, sample: SampleKind, magic: Six69Magic) -> Six69File {
    let built_sample = match sample {
        SampleKind::Tone => {
            let frames = tone_frames();
            let loop_end = u32::try_from(frames.len()).unwrap_or(32);
            Six69Sample {
                name: String::from("tone"),
                frames,
                loop_start: 0,
                loop_end,
            }
        }
        SampleKind::Pluck => Six69Sample {
            name: String::from("pluck"),
            frames: pluck_frames(),
            loop_start: 0,
            loop_end: 0,
        },
    };
    let orders = (0..patterns.len()).map(low_u8_usize).collect();
    Six69File {
        magic,
        title: String::from("crafted"),
        samples: vec![built_sample],
        patterns,
        orders,
        restart: 0,
    }
}

fn one_pattern(cells: Vec<Six69Cell>, speed: u8, last_row: u8, sample: SampleKind) -> Six69File {
    song_of(
        vec![Six69Pattern {
            cells,
            speed,
            break_row: last_row,
        }],
        sample,
        Six69Magic::Composer,
    )
}

fn slides() -> Vec<Six69Cell> {
    vec![
        note_cell(0, 0, C4, 1, 15, command('A', 2)),
        command_cell(3, 0, command('A', 0)),
        note_cell(5, 0, C4, 1, 15, command('B', 3)),
        volume_cell(7, 0, 11, NONE),
        note_cell(9, 0, 30, 1, 15, NONE),
        command_cell(10, 0, command('A', 4)),
        command_cell(12, 0, command('F', 4)),
    ]
}

fn porta() -> Vec<Six69Cell> {
    vec![
        note_cell(0, 0, C4, 1, 15, command('C', 2)),
        note_cell(1, 0, 36, 1, 15, command('C', 3)),
        command_cell(4, 0, command('C', 0)),
        note_cell(5, 0, 12, 1, 15, command('C', 0)),
        note_cell(6, 0, 30, 1, 15, command('C', 5)),
        command_cell(7, 0, command('D', 0)),
        command_cell(8, 0, command('C', 1)),
    ]
}

fn adjust() -> Vec<Six69Cell> {
    vec![
        note_cell(0, 0, C4, 1, 15, NONE),
        command_cell(1, 0, command('D', 2)),
        command_cell(3, 0, command('D', 5)),
        command_cell(4, 0, command('D', 0)),
        command_cell(5, 0, command('D', 7)),
        note_cell(6, 0, 36, 1, 15, NONE),
        note_cell(7, 0, 30, 1, 15, command('D', 1)),
    ]
}

fn vibrato() -> Vec<Six69Cell> {
    vec![
        note_cell(0, 0, C4, 1, 15, command('E', 1)),
        command_cell(3, 0, command('E', 3)),
        command_cell(5, 0, command('E', 0)),
        note_cell(6, 0, 36, 1, 15, command('E', 2)),
        note_cell(8, 0, 30, 1, 15, NONE),
    ]
}

fn across_patterns() -> Vec<Six69Pattern> {
    vec![
        Six69Pattern {
            cells: vec![
                note_cell(0, 0, C4, 1, 15, command('B', 1)),
                command_cell(2, 0, command('I', 5)),
                note_cell(4, 1, 30, 1, 15, command('A', 1)),
            ],
            speed: 4,
            break_row: 6,
        },
        Six69Pattern {
            cells: vec![volume_cell(2, 1, 10, NONE)],
            speed: 4,
            break_row: 4,
        },
    ]
}

fn balance() -> Vec<Six69Cell> {
    vec![
        note_cell(0, 0, C4, 1, 15, command('G', 1)),
        volume_cell(3, 0, 13, NONE),
        note_cell(5, 0, C4, 1, 15, NONE),
        note_cell(0, 1, 36, 1, 15, command('G', 0)),
        command_cell(4, 1, command('G', 1)),
        command_cell(7, 1, command('G', 2)),
    ]
}

fn retrigger() -> Vec<Six69Cell> {
    vec![
        note_cell(0, 0, C4, 1, 15, command('H', 3)),
        note_cell(3, 0, C4, 1, 11, command('H', 2)),
        note_cell(5, 0, C4, 1, 15, command('H', 0)),
        command_cell(6, 0, command('H', 5)),
    ]
}

fn speeds_and_breaks() -> Vec<Six69Pattern> {
    let mut full_first_row = Vec::with_capacity(10);
    full_first_row.push(note_cell(0, 0, C4, 1, 15, command('D', 0)));
    for index in 0_u8..7 {
        full_first_row.push(command_cell(0, index + 1, command('D', 0)));
    }
    full_first_row.push(note_cell(1, 0, 30, 1, 15, NONE));
    full_first_row.push(note_cell(3, 0, C4, 1, 11, NONE));

    vec![
        Six69Pattern {
            cells: vec![
                note_cell(0, 0, C4, 1, 15, NONE),
                note_cell(2, 0, 30, 1, 10, NONE),
            ],
            speed: 2,
            break_row: 3,
        },
        Six69Pattern {
            cells: vec![note_cell(0, 0, C4, 1, 12, NONE)],
            speed: 5,
            break_row: 0,
        },
        Six69Pattern {
            cells: vec![
                note_cell(0, 0, C4, 1, 15, NONE),
                note_cell(1, 0, 30, 1, 15, NONE),
                note_cell(4, 0, C4, 1, 9, NONE),
            ],
            speed: 1,
            break_row: 7,
        },
        Six69Pattern {
            cells: vec![
                note_cell(0, 0, C4, 1, 15, NONE),
                command_cell(0, 3, command('F', 2)),
                note_cell(2, 0, 30, 1, 12, NONE),
            ],
            speed: 6,
            break_row: 3,
        },
        Six69Pattern {
            cells: full_first_row,
            speed: 3,
            break_row: 4,
        },
    ]
}

fn volumes() -> Vec<Six69Cell> {
    let mut cells = Vec::with_capacity(16);
    cells.push(note_cell(0, 0, C4, 1, 15, NONE));
    for index in 0_u8..15 {
        cells.push(volume_cell(index + 1, 0, 14 - index, NONE));
    }
    cells
}

fn floor() -> Vec<Six69Cell> {
    vec![
        note_cell(0, 0, 12, 1, 15, command('B', 6)),
        command_cell(4, 0, command('B', 0)),
        command_cell(6, 0, command('A', 15)),
    ]
}

/// Builds all 10 crafted 669 corpus families.
#[must_use]
pub fn six69_families() -> Vec<Six69Family> {
    vec![
        Six69Family {
            name: String::from("slides, lasting on later rows"),
            file: one_pattern(slides(), 4, 13, SampleKind::Tone),
            measure: Measure::Pitch,
        },
        Six69Family {
            name: String::from("frequency portamento"),
            file: one_pattern(porta(), 4, 10, SampleKind::Tone),
            measure: Measure::Pitch,
        },
        Six69Family {
            name: String::from("frequency adjust"),
            file: one_pattern(adjust(), 4, 9, SampleKind::Tone),
            measure: Measure::Pitch,
        },
        Six69Family {
            name: String::from("frequency vibrato"),
            file: one_pattern(vibrato(), 5, 9, SampleKind::Tone),
            measure: Measure::Pitch,
        },
        Six69Family {
            name: String::from("lasting within a pattern"),
            file: song_of(across_patterns(), SampleKind::Tone, Six69Magic::Composer),
            measure: Measure::Pitch,
        },
        Six69Family {
            name: String::from("balance slides"),
            file: song_of(
                vec![Six69Pattern {
                    cells: balance(),
                    speed: 2,
                    break_row: 9,
                }],
                SampleKind::Tone,
                Six69Magic::Unis,
            ),
            measure: Measure::Envelope,
        },
        Six69Family {
            name: String::from("slot retrigger"),
            file: song_of(
                vec![Six69Pattern {
                    cells: retrigger(),
                    speed: 8,
                    break_row: 8,
                }],
                SampleKind::Pluck,
                Six69Magic::Unis,
            ),
            measure: Measure::Envelope,
        },
        Six69Family {
            name: String::from("speeds and breaks"),
            file: song_of(speeds_and_breaks(), SampleKind::Pluck, Six69Magic::Composer),
            measure: Measure::Envelope,
        },
        Six69Family {
            name: String::from("volumes"),
            file: one_pattern(volumes(), 2, 16, SampleKind::Tone),
            measure: Measure::Envelope,
        },
        Six69Family {
            name: String::from("the floor of 112 Hz"),
            file: one_pattern(floor(), 6, 12, SampleKind::Tone),
            measure: Measure::Envelope,
        },
    ]
}
