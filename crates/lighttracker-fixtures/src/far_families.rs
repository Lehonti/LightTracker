use std::f64::consts::PI;

use crate::far_writer::{
    FAR_CHANNELS, FarCell, FarFile, FarFrames, FarLoop, FarPattern, FarSample, effect, effect_cell,
    note_cell,
};
use crate::primitives::{low_u8_usize, round_i32, usize_to_f64};
use crate::song::Measure;

/// `measure == None` marks the four FAR decision families judged separately from `libopenmpt`.
#[derive(Debug, Clone)]
pub struct FarFamily {
    pub name: String,
    pub file: FarFile,
    pub measure: Option<Measure>,
}

impl FarFamily {
    #[must_use]
    pub const fn is_decision(&self) -> bool {
        self.measure.is_none()
    }
}

// FAR notes: 25 = C-4 (16726 Hz), 13 = C-3.
const C4: u8 = 25;
const C3: u8 = 13;

#[derive(Clone, Copy)]
enum SampleKind {
    Tone,
    Pluck,
}

fn tone_frames() -> Vec<i8> {
    (0..32)
        .map(|frame| {
            let level = round_i32(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            i8::try_from(level.clamp(i32::from(i8::MIN), i32::from(i8::MAX))).unwrap_or(0)
        })
        .collect()
}

fn pluck_frames() -> Vec<i8> {
    (0..6_000)
        .map(|frame| {
            let f = usize_to_f64(frame);
            let level = round_i32(120.0 * (-f / 1400.0).exp() * ((2.0 * PI * f) / 16.0).sin());
            i8::try_from(level.clamp(i32::from(i8::MIN), i32::from(i8::MAX))).unwrap_or(0)
        })
        .collect()
}

fn song_of(
    patterns: Vec<FarPattern>,
    sample: SampleKind,
    speed: u8,
    channels_on: Vec<bool>,
) -> FarFile {
    let built_sample = match sample {
        SampleKind::Tone => {
            let frames = tone_frames();
            let end = u32::try_from(frames.len()).unwrap_or(32);
            FarSample {
                name: String::from("tone"),
                frames: FarFrames::I8(frames),
                volume: 16,
                loop_: Some(FarLoop { start: 0, end }),
            }
        }
        SampleKind::Pluck => FarSample {
            name: String::from("pluck"),
            frames: FarFrames::I8(pluck_frames()),
            volume: 14,
            loop_: None,
        },
    };
    let orders = (0..patterns.len()).map(low_u8_usize).collect();
    FarFile {
        title: String::from("crafted"),
        speed,
        pans: vec![3, 12, 7, 15],
        channels_on,
        patterns,
        orders,
        restart: 0,
        samples: vec![Some(built_sample)],
    }
}

fn one_pattern(cells: Vec<FarCell>, rows: u16, sample: SampleKind, speed: u8) -> FarFile {
    song_of(
        vec![FarPattern {
            rows,
            cells,
            break_row: 0,
        }],
        sample,
        speed,
        vec![true; FAR_CHANNELS],
    )
}

fn pitch_adjust() -> Vec<FarCell> {
    vec![
        note_cell(0, 0, C3, 1, 16, effect('1', 1)),
        effect_cell(1, 0, 0, effect('1', 4)),
        effect_cell(2, 0, 0, effect('2', 2)),
        effect_cell(3, 0, 0, effect('1', 0)),
        note_cell(4, 0, C4 + 12, 1, 16, effect('1', 3)),
        effect_cell(5, 0, 0, effect('2', 7)),
    ]
}

fn porta() -> Vec<FarCell> {
    vec![
        note_cell(0, 0, C3, 1, 16, 0),
        note_cell(1, 0, C4, 1, 0, effect('3', 1)),
        note_cell(3, 0, C3, 1, 0, effect('3', 2)),
        note_cell(5, 0, C4 + 5, 1, 0, effect('3', 0)),
        effect_cell(6, 0, 0, effect('3', 0)),
        note_cell(7, 0, C3 + 3, 1, 0, effect('3', 9)),
    ]
}

fn vibrato() -> Vec<FarCell> {
    vec![
        note_cell(0, 0, C3, 1, 16, effect('5', 4)),
        effect_cell(1, 0, 0, effect('6', 4)),
        effect_cell(2, 0, 0, effect('6', 0)),
        effect_cell(3, 0, 0, effect('9', 2)),
        effect_cell(4, 0, 0, effect('6', 3)),
        note_cell(5, 0, C3, 1, 16, effect('5', 0)),
        effect_cell(6, 0, 0, effect('5', 9)),
    ]
}

fn retrigger() -> Vec<FarCell> {
    vec![
        note_cell(0, 0, C4, 1, 16, effect('4', 2)),
        effect_cell(1, 0, 0, effect('4', 2)),
        note_cell(2, 0, C4, 1, 11, effect('4', 1)),
        effect_cell(3, 0, 0, effect('4', 6)),
        note_cell(4, 0, C4, 1, 16, effect('4', 0)),
    ]
}

fn volume_slides() -> Vec<FarCell> {
    vec![
        note_cell(0, 0, C4, 1, 8, effect('7', 2)),
        effect_cell(1, 0, 0, effect('7', 0)),
        effect_cell(2, 0, 0, effect('7', 1)),
        effect_cell(3, 0, 0, effect('8', 3)),
        effect_cell(4, 0, 0, effect('8', 0)),
        effect_cell(5, 0, 16, effect('8', 15)),
        effect_cell(6, 0, 12, effect('7', 6)),
    ]
}

fn volume_and_balance() -> Vec<FarCell> {
    vec![
        note_cell(0, 0, C4, 1, 16, effect('A', 3)),
        note_cell(0, 1, C4 + 7, 1, 16, effect('B', 0)),
        effect_cell(2, 0, 12, effect('A', 15)),
        effect_cell(2, 1, 0, effect('B', 15)),
        effect_cell(4, 0, 0, effect('B', 9)),
        effect_cell(4, 1, 5, effect('B', 6)),
        effect_cell(6, 0, 0, effect('A', 0)),
    ]
}

fn tempo_and_breaks() -> Vec<FarPattern> {
    vec![
        FarPattern {
            rows: 12,
            cells: vec![
                note_cell(0, 1, C4, 1, 16, 0),
                note_cell(1, 0, C4 + 5, 1, 16, effect('F', 6)),
                note_cell(2, 1, C4 + 3, 1, 12, effect('F', 2)),
                note_cell(4, 1, C4, 1, 16, effect('F', 0)),
            ],
            break_row: 5,
        },
        FarPattern {
            rows: 8,
            cells: vec![
                note_cell(0, 1, C4, 1, 16, effect('F', 4)),
                note_cell(1, 2, C4 + 5, 1, 16, 0),
                note_cell(2, 1, C4, 1, 9, 0),
            ],
            break_row: 0,
        },
        FarPattern {
            rows: 10,
            cells: vec![
                note_cell(0, 1, C4, 1, 16, 0),
                effect_cell(3, 0, 0, effect('F', 2)),
                note_cell(3, 1, C4 + 7, 1, 12, 0),
            ],
            break_row: 2,
        },
        FarPattern {
            rows: 9,
            cells: vec![
                note_cell(0, 1, C4, 1, 16, effect('F', 3)),
                note_cell(2, 2, C4 + 2, 1, 16, 0),
            ],
            break_row: 6,
        },
    ]
}

fn note_offset_and_fine_tempo() -> Vec<FarCell> {
    vec![
        note_cell(0, 0, C4, 1, 16, effect('C', 3)),
        note_cell(2, 0, C4 + 4, 1, 12, effect('D', 5)),
        note_cell(4, 0, C4, 1, 16, effect('E', 2)),
        note_cell(6, 0, C4 + 7, 1, 10, effect('C', 0)),
    ]
}

fn floor() -> Vec<FarCell> {
    let mut cells = Vec::with_capacity(9);
    cells.push(note_cell(0, 0, C3, 1, 16, effect('2', 15)));
    for row in 1_u16..=4 {
        cells.push(effect_cell(row, 0, 0, effect('2', 15)));
    }
    for row in 6_u16..=9 {
        cells.push(effect_cell(row, 0, 0, effect('1', 15)));
    }
    cells
}

fn untouched_porta() -> Vec<FarCell> {
    vec![
        note_cell(0, 0, C3, 1, 16, effect('3', 2)),
        note_cell(2, 0, C4, 1, 0, effect('3', 0)),
        effect_cell(3, 0, 0, effect('3', 0)),
        note_cell(5, 0, C3 + 7, 1, 0, effect('3', 4)),
    ]
}

/// Builds all 10 crafted FAR corpus families.
#[must_use]
pub fn far_families() -> Vec<FarFamily> {
    let mut channel_zero_off = vec![true; FAR_CHANNELS];
    if let Some(first) = channel_zero_off.first_mut() {
        *first = false;
    }

    vec![
        FarFamily {
            name: String::from("pitch adjust"),
            file: one_pattern(pitch_adjust(), 7, SampleKind::Tone, 4),
            measure: Some(Measure::Pitch),
        },
        FarFamily {
            name: String::from("porta to note"),
            file: one_pattern(porta(), 9, SampleKind::Tone, 4),
            measure: None,
        },
        FarFamily {
            name: String::from("porta on an untouched channel"),
            file: one_pattern(untouched_porta(), 8, SampleKind::Tone, 4),
            measure: None,
        },
        FarFamily {
            name: String::from("vibrato"),
            file: one_pattern(vibrato(), 8, SampleKind::Tone, 6),
            measure: Some(Measure::Pitch),
        },
        FarFamily {
            name: String::from("retrigger"),
            file: one_pattern(retrigger(), 6, SampleKind::Pluck, 8),
            measure: None,
        },
        FarFamily {
            name: String::from("volume slides"),
            file: one_pattern(volume_slides(), 8, SampleKind::Tone, 4),
            measure: Some(Measure::Envelope),
        },
        FarFamily {
            name: String::from("slide to volume and balance"),
            file: one_pattern(volume_and_balance(), 8, SampleKind::Tone, 3),
            measure: Some(Measure::Envelope),
        },
        FarFamily {
            name: String::from("tempo, breaks and channels turned off"),
            file: song_of(tempo_and_breaks(), SampleKind::Pluck, 4, channel_zero_off),
            measure: Some(Measure::Envelope),
        },
        FarFamily {
            name: String::from("note offset and fine tempo"),
            file: one_pattern(note_offset_and_fine_tempo(), 8, SampleKind::Pluck, 4),
            measure: None,
        },
        FarFamily {
            name: String::from("the floor of 16 Hz"),
            file: one_pattern(floor(), 11, SampleKind::Tone, 2),
            measure: Some(Measure::Envelope),
        },
    ]
}
