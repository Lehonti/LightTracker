use lighttracker_engine::{Effect, KEY_OFF_NOTE, Module, f64_to_f32};

use crate::primitives::{round_i32, usize_to_f64};
use crate::song::{CellAt, Family, Measure, pattern_of};
use crate::stm_song::{StmSong, stm_instrument_of, stm_note, stm_song_of};

const fn volume_of(volume: u8) -> u8 {
    0x10 + volume
}

fn tone_wave() -> Vec<f32> {
    (0..32_usize)
        .map(|frame| {
            let f = usize_to_f64(frame);
            let level = round_i32(127.0 * ((2.0 * std::f64::consts::PI * f) / 32.0).sin());
            if level == 0 {
                0.0
            } else {
                f64_to_f32(f64::from(level) / 128.0)
            }
        })
        .collect()
}

fn pluck_wave() -> Vec<f32> {
    (0..6000_usize)
        .map(|frame| {
            let f = usize_to_f64(frame);
            let level = round_i32(
                127.0 * (-f / 1500.0).exp() * ((2.0 * std::f64::consts::PI * f) / 16.0).sin(),
            );
            if level == 0 {
                0.0
            } else {
                f64_to_f32(f64::from(level) / 128.0)
            }
        })
        .collect()
}

// ST2 C-2 = engine C-4.
const C2: u8 = stm_note(2, 0);
const D: u8 = Effect::VolumeSlideWithFine.as_u8();
const E: u8 = Effect::PortaDownWithFine.as_u8();
const F: u8 = Effect::PortaUpWithFine.as_u8();
const CHANNELS: u8 = 4;
// ST2 default: speed 6, fastest ticks.
const TEMPO: u8 = 0x60;

#[derive(Clone, Copy)]
enum SampleKind {
    Tone,
    Pluck,
}

struct Waves {
    tone: Vec<f32>,
    pluck: Vec<f32>,
}

fn song_of(
    cells: &[CellAt],
    last_row: u16,
    sample: SampleKind,
    tempo: u8,
    global_volume: u8,
    waves: &Waves,
) -> Result<Module, String> {
    let mut placed = cells.to_vec();
    placed.push((
        last_row,
        CHANNELS - 1,
        0,
        0,
        0,
        Effect::PatternBreak.as_u8(),
        0,
    ));
    let instrument = match sample {
        SampleKind::Tone => stm_instrument_of("tone", &waves.tone, true, 8363.0)?,
        SampleKind::Pluck => stm_instrument_of("pluck", &waves.pluck, false, 8363.0)?,
    };
    stm_song_of(StmSong {
        patterns: vec![pattern_of(64, CHANNELS, &placed)?],
        orders: vec![0],
        instruments: vec![instrument],
        tempo,
        global_volume,
    })
}

const VOLUME_SLIDES: &[CellAt] = &[
    (0, 0, C2, 1, volume_of(64), D, 0x02),
    (1, 0, 0, 0, 0, D, 0x02),
    (2, 0, 0, 0, 0, D, 0x30),
    (3, 0, 0, 0, 0, D, 0x0f),
    (4, 0, 0, 0, 0, D, 0xf0),
    (5, 0, 0, 0, 0, D, 0xf0),
    (6, 0, 0, 0, 0, D, 0x01),
    (8, 0, C2, 1, volume_of(48), E, 0x01),
    (9, 0, 0, 0, 0, D, 0x01),
    (10, 0, 0, 0, 0, D, 0x01),
];

const PORTAMENTO: &[CellAt] = &[
    (0, 0, C2, 1, 0, F, 0x04),
    (1, 0, 0, 0, 0, F, 0x02),
    (2, 0, 0, 0, 0, E, 0x03),
    (3, 0, 0, 0, 0, E, 0xf8),
    (4, 0, 0, 0, 0, E, 0xe8),
    (5, 0, 0, 0, 0, F, 0xf2),
    (6, 0, 0, 0, 0, F, 0x01),
];

const TONE_PORTAMENTO: &[CellAt] = &[
    (0, 0, C2, 1, 0, 0, 0),
    (1, 0, stm_note(2, 7), 0, 0, Effect::TonePorta.as_u8(), 0x08),
    (3, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0x08),
    (5, 0, stm_note(1, 9), 0, 0, Effect::TonePorta.as_u8(), 0x10),
    (7, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0x10),
];

const VIBRATO: &[CellAt] = &[
    (0, 0, C2, 1, 0, Effect::Vibrato.as_u8(), 0x48),
    (1, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x48),
    (2, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x6c),
    (3, 0, stm_note(2, 4), 1, 0, Effect::Vibrato.as_u8(), 0x24),
    (4, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x24),
];

const ARPEGGIO: &[CellAt] = &[
    (0, 0, C2, 1, 0, Effect::ArpeggioByNote.as_u8(), 0x47),
    (1, 0, 0, 0, 0, Effect::ArpeggioByNote.as_u8(), 0x37),
    (2, 0, 0, 0, 0, 0, 0),
    (3, 0, 0, 0, 0, Effect::ArpeggioByNote.as_u8(), 0x3c),
    (4, 0, 0, 0, 0, 0, 0),
    (5, 0, 0, 0, 0, F, 0x02),
    (
        6,
        0,
        stm_note(3, 0),
        1,
        0,
        Effect::ArpeggioByNote.as_u8(),
        0x05,
    ),
    (7, 0, 0, 0, 0, 0, 0),
];

const TREMOR: &[CellAt] = &[
    (0, 0, C2, 1, 0, Effect::Tremor.as_u8(), 0x12),
    (1, 0, 0, 0, 0, Effect::Tremor.as_u8(), 0x12),
    (2, 0, 0, 0, 0, Effect::Tremor.as_u8(), 0x31),
    (3, 0, 0, 0, 0, Effect::Tremor.as_u8(), 0x31),
];

const TEMPO_BYTES: &[CellAt] = &[
    (0, 0, C2, 1, 0, Effect::TempoByte.as_u8(), 0x30),
    (1, 0, C2, 1, volume_of(32), 0, 0),
    (2, 0, C2, 1, 0, Effect::TempoByte.as_u8(), 0x64),
    (3, 0, C2, 1, volume_of(32), 0, 0),
    (4, 0, C2, 1, 0, Effect::TempoByte.as_u8(), 0x6c),
    (5, 0, C2, 1, volume_of(32), 0, 0),
    (6, 0, C2, 1, 0, Effect::TempoByte.as_u8(), 0x9f),
    (7, 0, C2, 1, volume_of(32), 0, 0),
    (8, 0, C2, 1, 0, Effect::TempoByte.as_u8(), 0x40),
    (9, 0, C2, 1, volume_of(32), 0, 0),
];

const CUT_AND_VOLUME: &[CellAt] = &[
    (0, 0, C2, 1, volume_of(40), 0, 0),
    (1, 0, KEY_OFF_NOTE, 0, 0, 0, 0),
    (2, 0, 0, 0, volume_of(64), 0, 0),
    (3, 0, stm_note(2, 4), 1, volume_of(20), 0, 0),
    (4, 0, stm_note(2, 7), 0, 0, 0, 0),
    (5, 0, C2, 0, volume_of(56), 0, 0),
    (6, 0, KEY_OFF_NOTE, 1, volume_of(10), 0, 0),
    (7, 0, C2, 1, 0, 0, 0),
];

const LIMITS: &[CellAt] = &[
    (0, 0, stm_note(5, 0), 1, 0, F, 0x40),
    (1, 0, 0, 0, 0, F, 0x40),
    (2, 0, 0, 0, 0, F, 0x40),
    (3, 0, 0, 0, 0, E, 0x20),
    (4, 0, stm_note(0, 1), 1, 0, E, 0xc0),
    (5, 0, 0, 0, 0, E, 0xc0),
    (6, 0, 0, 0, 0, F, 0x10),
];

const CHANNEL_PANS: &[CellAt] = &[
    (0, 0, C2, 1, 0, 0, 0),
    (2, 1, stm_note(2, 7), 1, 0, 0, 0),
    (4, 2, stm_note(3, 0), 1, volume_of(24), 0, 0),
    (6, 3, stm_note(2, 4), 1, volume_of(48), 0, 0),
];

fn jumps(pluck: &[f32]) -> Result<Module, String> {
    let first = pattern_of(
        64,
        CHANNELS,
        &[
            (0, 0, C2, 1, 0, 0, 0),
            (2, 0, stm_note(2, 7), 1, volume_of(40), 0, 0),
            (4, 1, 0, 0, 0, Effect::JumpAtPatternEnd.as_u8(), 0x02),
            (4, 2, 0, 0, 0, Effect::PatternBreak.as_u8(), 0x00),
        ],
    )?;
    let skipped = pattern_of(
        64,
        CHANNELS,
        &[
            (0, 0, stm_note(3, 0), 1, 0, 0, 0),
            (0, 1, stm_note(3, 4), 1, 0, 0, 0),
            (4, 3, 0, 0, 0, Effect::PatternBreak.as_u8(), 0x00),
        ],
    )?;
    let last = pattern_of(
        64,
        CHANNELS,
        &[
            (0, 0, stm_note(2, 4), 1, 0, 0, 0),
            (1, 2, 0, 0, 0, Effect::JumpAtPatternEnd.as_u8(), 0x04),
            (3, 0, C2, 1, volume_of(32), 0, 0),
            (6, 3, 0, 0, 0, Effect::PatternBreak.as_u8(), 0x00),
        ],
    )?;
    stm_song_of(StmSong {
        patterns: vec![first, skipped, last],
        orders: vec![0, 1, 2, 1, 0],
        instruments: vec![stm_instrument_of("pluck", pluck, false, 8363.0)?],
        tempo: TEMPO,
        global_volume: 64,
    })
}

/// Builds all 12 crafted Scream Tracker 2 (`STM`) corpus families.
///
/// # Errors
/// Fails if building any family module fails.
pub fn stm_families() -> Result<Vec<Family>, String> {
    let waves = Waves {
        tone: tone_wave(),
        pluck: pluck_wave(),
    };
    Ok(vec![
        Family {
            name: String::from("volume slides"),
            module: song_of(VOLUME_SLIDES, 12, SampleKind::Tone, TEMPO, 64, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("portamento"),
            module: song_of(PORTAMENTO, 8, SampleKind::Tone, TEMPO, 64, &waves)?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("tone portamento"),
            module: song_of(TONE_PORTAMENTO, 10, SampleKind::Tone, TEMPO, 64, &waves)?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("vibrato"),
            module: song_of(VIBRATO, 6, SampleKind::Tone, TEMPO, 64, &waves)?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("arpeggio by note"),
            module: song_of(ARPEGGIO, 9, SampleKind::Tone, TEMPO, 64, &waves)?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("tremor"),
            module: song_of(TREMOR, 5, SampleKind::Tone, TEMPO, 64, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("tempo bytes"),
            module: song_of(TEMPO_BYTES, 11, SampleKind::Pluck, TEMPO, 64, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("the header's tempo and global volume"),
            module: song_of(CUT_AND_VOLUME, 9, SampleKind::Pluck, 0x48, 40, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("note cut and volume"),
            module: song_of(CUT_AND_VOLUME, 9, SampleKind::Pluck, TEMPO, 64, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("period limits"),
            module: song_of(LIMITS, 8, SampleKind::Tone, TEMPO, 64, &waves)?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("channel pans"),
            module: song_of(CHANNEL_PANS, 9, SampleKind::Pluck, TEMPO, 64, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("jumps at the pattern's end"),
            module: jumps(&waves.pluck)?,
            measure: Measure::Envelope,
        },
    ])
}
