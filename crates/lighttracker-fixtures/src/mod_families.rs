use lighttracker_engine::{Effect, Extended, Instrument, Module, f64_to_f32};

use crate::commands::LED_FILTER_SUB_COMMAND;
use crate::mod_song::{ModSong, mod_instrument_of, mod_song_of};
use crate::primitives::{round_i32, usize_to_f64};
use crate::song::{CellAt, Family, Measure, pattern_of};

const fn note(octave: u8, semitone: u8) -> u8 {
    octave * 12 + semitone + 1
}

const C4: u8 = note(4, 0);
const A: u8 = Effect::VolSlide.as_u8();
const E: u8 = Effect::Extended.as_u8();

const fn ex(sub: u8, value: u8) -> u8 {
    (sub << 4) | value
}

fn level_8(value: f64) -> f32 {
    let q = round_i32(value);
    if q == 0 {
        0.0
    } else {
        f64_to_f32(f64::from(q) / 128.0)
    }
}

fn tone() -> Vec<f32> {
    (0..32_usize)
        .map(|frame| {
            level_8(127.0 * ((2.0 * std::f64::consts::PI * usize_to_f64(frame)) / 32.0).sin())
        })
        .collect()
}

fn pluck() -> Vec<f32> {
    (0..6000_usize)
        .map(|frame| {
            let f = usize_to_f64(frame);
            level_8(127.0 * (-f / 1500.0).exp() * ((2.0 * std::f64::consts::PI * f) / 16.0).sin())
        })
        .collect()
}

// 64 frames so EFx invert-loop has room to walk.
fn two_cycles() -> Vec<f32> {
    (0..64_usize)
        .map(|frame| {
            level_8(127.0 * ((2.0 * std::f64::consts::PI * usize_to_f64(frame)) / 32.0).sin())
        })
        .collect()
}

fn octave_up() -> Vec<f32> {
    (0..32_usize)
        .map(|frame| {
            level_8(127.0 * ((2.0 * std::f64::consts::PI * usize_to_f64(frame)) / 16.0).sin())
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SampleKind {
    Tone,
    Pluck,
}

fn song_of(
    cells: &[CellAt],
    last_row: u16,
    sample: SampleKind,
    eighths: i8,
) -> Result<Module, String> {
    let inst = match sample {
        SampleKind::Tone => mod_instrument_of("tone", &tone(), true, eighths)?,
        SampleKind::Pluck => mod_instrument_of("pluck", &pluck(), false, eighths)?,
    };
    song_of_instruments(cells, last_row, vec![inst])
}

fn song_of_instruments(
    cells: &[CellAt],
    last_row: u16,
    instruments: Vec<Instrument>,
) -> Result<Module, String> {
    let mut all = Vec::with_capacity(cells.len() + 1);
    all.extend_from_slice(cells);
    all.push((last_row, 3, 0, 0, 0, Effect::PatternBreak.as_u8(), 0));
    mod_song_of(ModSong {
        patterns: vec![pattern_of(64, 4, &all)?],
        orders: vec![0],
        instruments,
    })
}

const VOLUME_SLIDES: &[CellAt] = &[
    (0, 0, C4, 1, 0, A, 0x02),
    (1, 0, 0, 0, 0, A, 0x04),
    (2, 0, 0, 0, 0, A, 0x30),
    (3, 0, 0, 0, 0, A, 0x0f),
    (4, 0, 0, 0, 0, A, 0xf0),
    (5, 0, 0, 0, 0, A, 0x2f),
    (6, 0, 0, 0, 0, Effect::SetVolume.as_u8(), 0x30),
    (7, 0, 0, 0, 0, A, 0x01),
    (8, 1, note(5, 0), 1, 0, A, 0x03),
    (9, 1, 0, 0, 0, A, 0x10),
    (10, 1, 0, 0, 0, A, 0x08),
];

const FINE_VOLUME_AND_CUT: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
    (1, 0, 0, 0, 0, E, ex(Extended::FineVolUp.as_u8(), 8)),
    (2, 0, 0, 0, 0, E, ex(Extended::FineVolUp.as_u8(), 4)),
    (3, 0, 0, 0, 0, E, ex(Extended::FineVolDown.as_u8(), 12)),
    (4, 0, 0, 0, 0, E, ex(Extended::Cut.as_u8(), 3)),
    (5, 0, 0, 0, 0, Effect::SetVolume.as_u8(), 0x28),
    (6, 0, 0, 0, 0, E, ex(Extended::Cut.as_u8(), 0)),
    (7, 0, 0, 0, 0, Effect::SetVolume.as_u8(), 0x40),
];

const PORTAMENTO: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::PortaUp.as_u8(), 0x04),
    (1, 0, 0, 0, 0, Effect::PortaUp.as_u8(), 0x02),
    (2, 0, 0, 0, 0, Effect::PortaDown.as_u8(), 0x08),
    (3, 0, 0, 0, 0, Effect::PortaDown.as_u8(), 0x03),
    (5, 0, 0, 0, 0, E, ex(Extended::FineUp.as_u8(), 6)),
    (6, 0, 0, 0, 0, E, ex(Extended::FineUp.as_u8(), 2)),
    (7, 0, 0, 0, 0, E, ex(Extended::FineDown.as_u8(), 3)),
    (8, 0, 0, 0, 0, Effect::PortaUp.as_u8(), 0x01),
];

const VIBRATO: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::Vibrato.as_u8(), 0x48),
    (1, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00),
    (2, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x6c),
    (3, 0, note(4, 4), 1, 0, Effect::Vibrato.as_u8(), 0x00),
    (4, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x03),
    (5, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x80),
    (6, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00),
];

const VIBRATO_WAVES: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (3, 0, 0, 0, 0, E, ex(Extended::VibratoWave.as_u8(), 2)),
    (4, 0, C4, 1, 0, Effect::Vibrato.as_u8(), 0x46),
    (5, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00),
    (6, 0, 0, 0, 0, E, ex(Extended::VibratoWave.as_u8(), 0)),
    (7, 0, C4, 1, 0, Effect::Vibrato.as_u8(), 0x46),
];

fn ramp_vibrato() -> Vec<CellAt> {
    let mut cells = vec![
        (0, 0, C4, 1, 0, E, ex(Extended::VibratoWave.as_u8(), 1)),
        (1, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x48),
    ];
    for row in 2..=6 {
        cells.push((row, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00));
    }
    cells.push((7, 0, C4, 1, 0, Effect::Vibrato.as_u8(), 0x00));
    for row in 8..=10 {
        cells.push((row, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00));
    }
    cells
}

// E71 ramp uses both tremolo and vibrato positions in libopenmpt/FT2.
fn ramp_tremolo() -> Vec<CellAt> {
    let mut cells = vec![
        (0, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
        (1, 0, 0, 0, 0, E, ex(Extended::TremoloWave.as_u8(), 1)),
        (2, 0, 0, 0, 0, Effect::Tremolo.as_u8(), 0x48),
    ];
    for row in 3..=7 {
        cells.push((row, 0, 0, 0, 0, Effect::Tremolo.as_u8(), 0x00));
    }
    cells.push((8, 0, C4, 0, 0, Effect::Vibrato.as_u8(), 0x81));
    for row in 9..=13 {
        cells.push((row, 0, 0, 0, 0, Effect::Tremolo.as_u8(), 0x00));
    }
    cells
}

const TONE_PORTAMENTO: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (1, 0, note(4, 7), 0, 0, Effect::TonePorta.as_u8(), 0x08),
    (3, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0x00),
    (5, 0, note(3, 9), 0, 0, Effect::TonePorta.as_u8(), 0x10),
    (
        7,
        0,
        note(5, 0),
        0,
        0,
        Effect::TonePortaVolSlide.as_u8(),
        0x01,
    ),
    (8, 0, 0, 0, 0, Effect::TonePortaVolSlide.as_u8(), 0x20),
];

const COMBINED_SLIDES: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (1, 0, note(4, 7), 0, 0, Effect::TonePorta.as_u8(), 0x04),
    (2, 0, 0, 0, 0, Effect::TonePortaVolSlide.as_u8(), 0x04),
    (3, 0, 0, 0, 0, Effect::TonePortaVolSlide.as_u8(), 0x20),
    (4, 0, 0, 0, 0, Effect::TonePortaVolSlide.as_u8(), 0x08),
    (5, 0, C4, 1, 0, Effect::Vibrato.as_u8(), 0x24),
    (6, 0, 0, 0, 0, Effect::VibratoVolSlide.as_u8(), 0x06),
    (7, 0, 0, 0, 0, Effect::VibratoVolSlide.as_u8(), 0x30),
    (8, 1, C4, 1, 0, Effect::VibratoVolSlide.as_u8(), 0x0f),
];

const ARPEGGIO: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::Arpeggio.as_u8(), 0x47),
    (1, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x37),
    (2, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x3c),
    (3, 0, note(5, 0), 1, 0, Effect::Arpeggio.as_u8(), 0x05),
];

fn tremolo() -> Vec<CellAt> {
    let mut cells = vec![(0, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x10)];
    for index in 0..7_u16 {
        cells.push((
            1 + index,
            0,
            0,
            0,
            0,
            Effect::Tremolo.as_u8(),
            if index == 0 { 0x48 } else { 0x00 },
        ));
    }
    cells.push((8, 0, C4, 1, 0, E, ex(Extended::TremoloWave.as_u8(), 2)));
    for index in 0..6_u16 {
        cells.push((
            9 + index,
            0,
            0,
            0,
            0,
            Effect::Tremolo.as_u8(),
            if index == 0 { 0x2c } else { 0x00 },
        ));
    }
    cells
}

const RETRIGGER: &[CellAt] = &[
    (0, 0, C4, 1, 0, E, ex(Extended::Retrig.as_u8(), 3)),
    (1, 0, 0, 0, 0, E, ex(Extended::Retrig.as_u8(), 2)),
    (2, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
    (3, 0, 0, 0, 0, E, ex(Extended::Retrig.as_u8(), 4)),
    (4, 0, note(4, 7), 1, 0, E, ex(Extended::Delay.as_u8(), 2)),
    (5, 1, C4, 1, 0, E, ex(Extended::Delay.as_u8(), 4)),
    (7, 0, C4, 1, 0, E, ex(Extended::Retrig.as_u8(), 3)),
    (7, 1, 0, 0, 0, E, ex(Extended::PatternDelay.as_u8(), 2)),
    (8, 0, 0, 0, 0, E, ex(Extended::Retrig.as_u8(), 6)),
    (8, 1, 0, 0, 0, E, ex(Extended::PatternDelay.as_u8(), 2)),
];

const DELAYED_SAMPLE: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x08),
    (2, 0, note(4, 7), 1, 0, E, ex(Extended::Delay.as_u8(), 5)),
    (3, 0, 0, 0, 0, Effect::SetVolume.as_u8(), 0x08),
    (4, 0, C4, 1, 0, E, ex(Extended::Delay.as_u8(), 5)),
    (5, 0, 0, 0, 0, Effect::SetVolume.as_u8(), 0x08),
    (6, 0, note(4, 4), 1, 0, E, ex(Extended::Delay.as_u8(), 4)),
];

const NOTES_WITHOUT_INSTRUMENT: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x10),
    (2, 0, note(4, 4), 0, 0, 0, 0),
    (4, 0, note(4, 7), 0, 0, 0, 0),
    (6, 0, C4, 1, 0, 0, 0),
    (8, 0, note(4, 4), 0, 0, Effect::SetVolume.as_u8(), 0x20),
    (10, 0, note(4, 7), 0, 0, 0, 0),
];

const OFFSET: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x08),
    (2, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x04),
    (4, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x10),
    (6, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x40),
    (8, 0, C4, 1, 0, 0, 0),
];

const OFFSET_PAST_LOOP: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x01),
    (2, 0, note(5, 0), 1, 0, Effect::SampleOffset.as_u8(), 0x02),
];

const SPEED: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SpeedTempo.as_u8(), 0x03),
    (1, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
    (2, 0, C4, 1, 0, Effect::SpeedTempo.as_u8(), 0x08),
    (3, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
    (4, 0, C4, 1, 0, Effect::SpeedTempo.as_u8(), 0x01),
    (5, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
    (8, 0, C4, 1, 0, Effect::SpeedTempo.as_u8(), 0x06),
];

// F7A yields fractional frames/tick at 48 kHz.
fn tempo() -> Vec<CellAt> {
    let mut cells = vec![
        (0, 0, C4, 1, 0, Effect::SpeedTempo.as_u8(), 0x96),
        (1, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
        (2, 0, C4, 1, 0, Effect::SpeedTempo.as_u8(), 0x50),
        (3, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
        (4, 0, C4, 1, 0, Effect::SpeedTempo.as_u8(), 0x04),
        (5, 0, C4, 1, 0, Effect::SpeedTempo.as_u8(), 0x20),
        (6, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
        (7, 0, C4, 1, 0, Effect::SpeedTempo.as_u8(), 0x7a),
    ];
    for index in 0..16_u16 {
        cells.push((8 + index, 0, C4, 1, 0, Effect::SpeedTempo.as_u8(), 0x01));
    }
    cells
}

const PATTERN_DELAY: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (1, 0, C4, 1, 0, E, ex(Extended::PatternDelay.as_u8(), 2)),
    (2, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
    (3, 0, C4, 1, 0, E, ex(Extended::PatternDelay.as_u8(), 1)),
    (4, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x30),
];

const PATTERN_LOOP: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (1, 0, C4, 1, 0, E, ex(Extended::Loop.as_u8(), 0)),
    (2, 0, 0, 0, 0, Effect::SetVolume.as_u8(), 0x20),
    (3, 0, C4, 1, 0, E, ex(Extended::Loop.as_u8(), 2)),
    (4, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x30),
];

const LIMITS: &[CellAt] = &[
    (0, 0, note(5, 9), 1, 0, Effect::PortaUp.as_u8(), 0x20),
    (1, 0, 0, 0, 0, Effect::PortaUp.as_u8(), 0x20),
    (2, 0, 0, 0, 0, Effect::PortaUp.as_u8(), 0x20),
    (3, 0, 0, 0, 0, Effect::PortaDown.as_u8(), 0x08),
    (4, 0, note(3, 2), 1, 0, Effect::PortaDown.as_u8(), 0x30),
    (5, 0, 0, 0, 0, Effect::PortaDown.as_u8(), 0x30),
    (6, 0, 0, 0, 0, Effect::PortaUp.as_u8(), 0x10),
];

const OCTAVES: &[CellAt] = &[
    (0, 0, note(3, 0), 1, 0, 0, 0),
    (2, 0, note(3, 5), 1, 0, 0, 0),
    (4, 0, note(3, 11), 1, 0, 0, 0),
    (6, 0, note(4, 3), 1, 0, 0, 0),
    (8, 0, note(4, 9), 1, 0, 0, 0),
    (10, 0, note(5, 1), 1, 0, 0, 0),
    (12, 0, note(5, 6), 1, 0, 0, 0),
    (14, 0, note(5, 11), 1, 0, 0, 0),
];

const FINETUNE_COMMAND: &[CellAt] = &[
    (0, 0, C4, 1, 0, E, ex(Extended::Finetune.as_u8(), 7)),
    (3, 0, C4, 1, 0, E, ex(Extended::Finetune.as_u8(), 0x9)),
    (6, 0, C4, 1, 0, 0, 0),
    (
        9,
        0,
        note(4, 7),
        1,
        0,
        E,
        ex(Extended::Finetune.as_u8(), 0xc),
    ),
];

const LED_FILTER: &[CellAt] = &[
    (0, 0, C4, 1, 0, E, ex(LED_FILTER_SUB_COMMAND, 0)),
    (2, 0, 0, 0, 0, Effect::SetVolume.as_u8(), 0x20),
    (3, 0, 0, 0, 0, E, ex(LED_FILTER_SUB_COMMAND, 1)),
    (5, 0, C4, 1, 0, E, ex(LED_FILTER_SUB_COMMAND, 0)),
    (7, 0, 0, 0, 0, Effect::SetVolume.as_u8(), 0x30),
    (8, 0, 0, 0, 0, E, ex(LED_FILTER_SUB_COMMAND, 1)),
];

fn push_sliding(cells: &mut Vec<CellAt>, rows: &[u16]) {
    for &row in rows {
        cells.push((row, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0x00));
    }
}

fn glissando() -> Vec<CellAt> {
    let mut cells = vec![
        (0, 0, C4, 1, 0, E, ex(Extended::Glissando.as_u8(), 1)),
        (2, 0, note(4, 7), 0, 0, Effect::TonePorta.as_u8(), 0x03),
    ];
    push_sliding(&mut cells, &[3, 4, 5, 6]);
    cells.push((8, 0, C4, 0, 0, Effect::TonePorta.as_u8(), 0x02));
    push_sliding(&mut cells, &[9, 10, 11, 12, 13]);
    cells.push((14, 0, 0, 0, 0, E, ex(Extended::Glissando.as_u8(), 0)));
    cells.push((15, 0, note(4, 7), 0, 0, Effect::TonePorta.as_u8(), 0x03));
    cells.push((16, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0x00));
    cells
}

const STACKED_OFFSET: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x04),
    (2, 0, C4, 0, 0, 0, 0),
    (4, 0, C4, 0, 0, Effect::SampleOffset.as_u8(), 0x04),
    (6, 0, C4, 0, 0, Effect::SampleOffset.as_u8(), 0x04),
    (8, 0, C4, 0, 0, 0, 0),
    (10, 0, C4, 1, 0, 0, 0),
    (12, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x08),
    (14, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x08),
];

fn glissando_after_finetune() -> Vec<CellAt> {
    let mut cells = vec![
        (0, 0, C4, 1, 0, E, ex(Extended::Finetune.as_u8(), 4)),
        (1, 0, 0, 0, 0, E, ex(Extended::Glissando.as_u8(), 1)),
        (2, 0, note(4, 7), 0, 0, Effect::TonePorta.as_u8(), 0x03),
    ];
    push_sliding(&mut cells, &[3, 4, 5, 6, 7]);
    cells.push((8, 0, C4, 0, 0, Effect::TonePorta.as_u8(), 0x02));
    push_sliding(&mut cells, &[9, 10, 11, 12, 13]);
    cells
}

fn glissando_at_speed_3() -> Vec<CellAt> {
    let mut cells = vec![
        (0, 0, C4, 1, 0, E, ex(Extended::Glissando.as_u8(), 1)),
        (0, 1, 0, 0, 0, Effect::SpeedTempo.as_u8(), 0x03),
        (2, 0, note(4, 7), 0, 0, Effect::TonePorta.as_u8(), 0x03),
    ];
    push_sliding(&mut cells, &[3, 4, 5, 6, 7, 8, 9, 10]);
    cells.push((12, 0, C4, 0, 0, Effect::TonePorta.as_u8(), 0x02));
    push_sliding(&mut cells, &[13, 14, 15, 16, 17, 18, 19, 20]);
    cells
}

fn glissando_reaching() -> Vec<CellAt> {
    let mut cells = vec![
        (0, 0, C4, 1, 0, E, ex(Extended::Glissando.as_u8(), 1)),
        (1, 0, note(4, 2), 0, 0, Effect::TonePorta.as_u8(), 0x10),
    ];
    push_sliding(&mut cells, &[2, 3, 4]);
    cells.push((5, 0, C4, 0, 0, Effect::TonePortaVolSlide.as_u8(), 0x01));
    cells.push((6, 0, 0, 0, 0, Effect::TonePortaVolSlide.as_u8(), 0x01));
    cells.push((7, 0, 0, 0, 0, Effect::TonePortaVolSlide.as_u8(), 0x01));
    cells.push((8, 0, note(4, 9), 0, 0, Effect::TonePorta.as_u8(), 0x20));
    push_sliding(&mut cells, &[9, 10, 11]);
    cells
}

fn glissando_then_note() -> Vec<CellAt> {
    let mut cells = vec![
        (0, 0, C4, 1, 0, E, ex(Extended::Glissando.as_u8(), 1)),
        (1, 0, note(4, 7), 0, 0, Effect::TonePorta.as_u8(), 0x03),
    ];
    push_sliding(&mut cells, &[2, 3]);
    cells.push((5, 0, note(4, 4), 1, 0, 0, 0));
    for row in 6..=8 {
        cells.push((row, 0, 0, 0, 0, Effect::PortaUp.as_u8(), 0x01));
    }
    cells.push((10, 0, note(4, 7), 0, 0, Effect::TonePorta.as_u8(), 0x03));
    push_sliding(&mut cells, &[11, 12]);
    cells.push((14, 0, note(4, 4), 0, 0, 0, 0));
    for row in 15..=17 {
        cells.push((row, 0, 0, 0, 0, Effect::PortaDown.as_u8(), 0x01));
    }
    cells
}

const LONE_SAMPLE_NUMBERS: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (3, 0, 0, 2, 0, 0, 0),
    (6, 0, 0, 1, 0, 0, 0),
    (9, 0, C4, 2, 0, 0, 0),
    (11, 0, 0, 1, 0, Effect::SetVolume.as_u8(), 0x20),
];

const INVERT_LOOP: &[CellAt] = &[
    (0, 0, C4, 1, 0, E, ex(Extended::InvertLoop.as_u8(), 8)),
    (4, 0, 0, 0, 0, E, ex(Extended::InvertLoop.as_u8(), 0xf)),
    (8, 0, C4, 1, 0, 0, 0),
    (10, 0, 0, 0, 0, E, ex(Extended::InvertLoop.as_u8(), 0)),
];

// 0xf encodes as E57 on disk (sign-bit XOR).
const NOTES_AFTER_FINETUNE: &[CellAt] = &[
    (0, 0, C4, 1, 0, E, ex(Extended::Finetune.as_u8(), 0xf)),
    (2, 0, note(4, 1), 0, 0, 0, 0),
    (4, 0, note(4, 2), 0, 0, Effect::Arpeggio.as_u8(), 0x37),
    (6, 0, C4, 1, 0, 0, 0),
    (8, 0, note(4, 1), 0, 0, 0, 0),
];

const OFFSET_WITHOUT_NOTE: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x04),
    (2, 0, 0, 0, 0, Effect::SampleOffset.as_u8(), 0x04),
    (4, 0, C4, 0, 0, 0, 0),
    (6, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x02),
    (8, 0, C4, 0, 0, Effect::SampleOffset.as_u8(), 0x00),
    (10, 0, C4, 0, 0, 0, 0),
];

fn family(name: &str, module: Module, measure: Measure) -> Family {
    Family {
        name: String::from(name),
        module,
        measure,
    }
}

/// Builds the 35 crafted ProTracker (`MOD`) corpus families.
///
/// # Errors
/// Fails if building any family module fails.
pub fn mod_families() -> Result<Vec<Family>, String> {
    let gliss = glissando();
    Ok(vec![
        family(
            "volume slides",
            song_of(VOLUME_SLIDES, 12, SampleKind::Tone, 0)?,
            Measure::Envelope,
        ),
        family(
            "fine volume slides and the cut",
            song_of(FINE_VOLUME_AND_CUT, 9, SampleKind::Tone, 0)?,
            Measure::Envelope,
        ),
        family(
            "portamento",
            song_of(PORTAMENTO, 10, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "vibrato",
            song_of(VIBRATO, 8, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "vibrato waves",
            song_of(VIBRATO_WAVES, 9, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "tone portamento",
            song_of(TONE_PORTAMENTO, 10, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "volume slides of 5xy and 6xy",
            song_of(COMBINED_SLIDES, 11, SampleKind::Tone, 0)?,
            Measure::Envelope,
        ),
        family(
            "arpeggio",
            song_of(ARPEGGIO, 5, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "tremolo",
            song_of(&tremolo(), 15, SampleKind::Tone, 0)?,
            Measure::Envelope,
        ),
        family(
            "retrigger and delay",
            song_of(RETRIGGER, 10, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "a delayed note's sample number",
            song_of(DELAYED_SAMPLE, 8, SampleKind::Tone, 0)?,
            Measure::Envelope,
        ),
        family(
            "notes without an instrument",
            song_of(NOTES_WITHOUT_INSTRUMENT, 12, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "sample offset",
            song_of(OFFSET, 10, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "sample offset past the loop",
            song_of(OFFSET_PAST_LOOP, 4, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "speed",
            song_of(SPEED, 10, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "tempo",
            song_of(&tempo(), 24, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "pattern delay",
            song_of(PATTERN_DELAY, 6, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "pattern loop",
            song_of(PATTERN_LOOP, 6, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "period limits",
            song_of(LIMITS, 8, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "three octaves",
            song_of(OCTAVES, 16, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "finetune up",
            song_of(OCTAVES, 16, SampleKind::Tone, 3)?,
            Measure::Pitch,
        ),
        family(
            "finetune down",
            song_of(OCTAVES, 16, SampleKind::Tone, -5)?,
            Measure::Pitch,
        ),
        family(
            "finetune of E5x",
            song_of(FINETUNE_COMMAND, 12, SampleKind::Tone, -2)?,
            Measure::Pitch,
        ),
        family(
            "ramp vibrato",
            song_of(&ramp_vibrato(), 11, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "ramp tremolo",
            song_of(&ramp_tremolo(), 14, SampleKind::Tone, 0)?,
            Measure::Envelope,
        ),
        family(
            "the MOD filter",
            song_of(LED_FILTER, 10, SampleKind::Tone, 0)?,
            Measure::Envelope,
        ),
        family(
            "glissando",
            song_of(&gliss, 18, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "stacked sample offset",
            song_of(STACKED_OFFSET, 16, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "glissando after E5x",
            song_of(&glissando_after_finetune(), 15, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "glissando at speed 3",
            song_of(&glissando_at_speed_3(), 22, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "glissando reaching its notes",
            song_of(&glissando_reaching(), 13, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "glissando, finetune up",
            song_of(&gliss, 18, SampleKind::Tone, 5)?,
            Measure::Pitch,
        ),
        family(
            "glissando, finetune down",
            song_of(&gliss, 18, SampleKind::Tone, -3)?,
            Measure::Pitch,
        ),
        family(
            "a sample offset without a note",
            song_of(OFFSET_WITHOUT_NOTE, 12, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        // Its break on row 34 keeps the crafted MOD allocation windows stable.
        family(
            "glissando, then a note and portamento",
            song_of(&glissando_then_note(), 34, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
    ])
}

/// Extra ProTracker families excluded from the canonical corpus census.
///
/// # Errors
/// Fails if building any family module fails.
pub fn mod_families_outside_corpus() -> Result<Vec<Family>, String> {
    Ok(vec![
        family(
            "lone sample numbers",
            song_of_instruments(
                LONE_SAMPLE_NUMBERS,
                14,
                vec![
                    mod_instrument_of("tone", &tone(), true, 0)?,
                    mod_instrument_of("octave up", &octave_up(), true, 0)?,
                ],
            )?,
            Measure::Pitch,
        ),
        family(
            "invert loop",
            song_of_instruments(
                INVERT_LOOP,
                14,
                vec![mod_instrument_of("two cycles", &two_cycles(), true, 0)?],
            )?,
            Measure::Pitch,
        ),
        family(
            "notes after E5x",
            song_of(NOTES_AFTER_FINETUNE, 10, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
    ])
}
