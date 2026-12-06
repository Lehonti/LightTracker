use lighttracker_engine::{Effect, Extended, Module, f64_to_f32};

use crate::mtm_song::{MtmSong, mtm_instrument_of, mtm_song_of};
use crate::primitives::{round_i32, usize_to_f64};
use crate::song::{CellAt, Family, Measure, pattern_of};

const fn note(octave: u8, semitone: u8) -> u8 {
    octave * 12 + semitone + 1
}

const C4: u8 = note(4, 0);
const A: u8 = Effect::VolumeSlideWithFine.as_u8();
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SampleKind {
    Tone,
    Pluck,
}

fn song_of(
    cells: &[CellAt],
    pans: &[u8],
    last_row: u16,
    sample: SampleKind,
    eighths: i8,
) -> Result<Module, String> {
    let ch_count =
        u8::try_from(pans.len()).map_err(|_| String::from("MTM channel count exceeds u8"))?;
    let last_channel = ch_count
        .checked_sub(1)
        .ok_or_else(|| String::from("MTM song requires at least one channel"))?;
    let mut all = Vec::with_capacity(cells.len() + 1);
    all.extend_from_slice(cells);
    all.push((
        last_row,
        last_channel,
        0,
        0,
        0,
        Effect::PatternBreak.as_u8(),
        0,
    ));
    let inst = match sample {
        SampleKind::Tone => mtm_instrument_of("tone", &tone(), true, eighths)?,
        SampleKind::Pluck => mtm_instrument_of("pluck", &pluck(), false, eighths)?,
    };
    mtm_song_of(MtmSong {
        patterns: vec![pattern_of(64, ch_count, &all)?],
        orders: vec![0],
        instruments: vec![inst],
        pans: pans.to_vec(),
    })
}

const VOLUME_SLIDES: &[CellAt] = &[
    (0, 0, C4, 1, 0, A, 0x02),
    (1, 0, 0, 0, 0, A, 0x00),
    (2, 0, 0, 0, 0, A, 0x30),
    (3, 0, 0, 0, 0, A, 0x0f),
    (4, 0, 0, 0, 0, A, 0xf0),
    (5, 0, 0, 0, 0, A, 0x00),
    (6, 0, 0, 0, 0, Effect::SetVolume.as_u8(), 0x30),
    (8, 0, C4, 1, 0, Effect::PortaUpWithFine.as_u8(), 0x01),
    (9, 0, 0, 0, 0, A, 0x00),
    (10, 0, 0, 0, 0, A, 0x00),
];

const FINE_VOLUME_AND_CUT: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
    (1, 0, 0, 0, 0, E, ex(Extended::FineVolUp.as_u8(), 8)),
    (2, 0, 0, 0, 0, E, ex(Extended::FineVolUp.as_u8(), 0)),
    (3, 0, 0, 0, 0, E, ex(Extended::FineVolDown.as_u8(), 12)),
    (4, 0, 0, 0, 0, E, ex(Extended::Cut.as_u8(), 3)),
    (5, 0, 0, 0, 0, Effect::SetVolume.as_u8(), 0x28),
    (6, 0, 0, 0, 0, E, ex(Extended::Cut.as_u8(), 0)),
    (7, 0, 0, 0, 0, Effect::SetVolume.as_u8(), 0x40),
];

const PORTAMENTO: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::PortaUpWithFine.as_u8(), 0x04),
    (1, 0, 0, 0, 0, Effect::PortaUpWithFine.as_u8(), 0x00),
    (2, 0, 0, 0, 0, Effect::PortaDownWithFine.as_u8(), 0x00),
    (3, 0, 0, 0, 0, Effect::PortaDownWithFine.as_u8(), 0xf8),
    (4, 0, 0, 0, 0, Effect::PortaDownWithFine.as_u8(), 0xe8),
    (5, 0, 0, 0, 0, E, ex(Extended::FineUp.as_u8(), 6)),
    (6, 0, 0, 0, 0, E, ex(Extended::FineUp.as_u8(), 0)),
    (7, 0, 0, 0, 0, E, ex(Extended::FineDown.as_u8(), 3)),
    (8, 0, 0, 0, 0, Effect::PortaUpWithFine.as_u8(), 0x00),
];

const VIBRATO: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::VibratoHalfDepth.as_u8(), 0x48),
    (1, 0, 0, 0, 0, Effect::VibratoHalfDepth.as_u8(), 0x00),
    (2, 0, 0, 0, 0, Effect::VibratoHalfDepth.as_u8(), 0x6c),
    (
        3,
        0,
        note(4, 4),
        1,
        0,
        Effect::VibratoHalfDepth.as_u8(),
        0x00,
    ),
    (
        4,
        0,
        0,
        0,
        0,
        Effect::VibratoHalfDepthVolumeSlide.as_u8(),
        0x01,
    ),
    (
        5,
        0,
        0,
        0,
        0,
        Effect::VibratoHalfDepthVolumeSlide.as_u8(),
        0x00,
    ),
    (6, 0, 0, 0, 0, Effect::VibratoHalfDepth.as_u8(), 0x00),
];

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
        Effect::TonePortaVolumeSlideFromFirstTick.as_u8(),
        0x01,
    ),
    (
        8,
        0,
        0,
        0,
        0,
        Effect::TonePortaVolumeSlideFromFirstTick.as_u8(),
        0x00,
    ),
];

const COMBINED_SLIDES: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (
        1,
        0,
        note(4, 7),
        0,
        0,
        Effect::TonePortaVolumeSlideFromFirstTick.as_u8(),
        0xf8,
    ),
    (
        2,
        0,
        0,
        0,
        0,
        Effect::TonePortaVolumeSlideFromFirstTick.as_u8(),
        0x00,
    ),
    (
        3,
        0,
        0,
        0,
        0,
        Effect::TonePortaVolumeSlideFromFirstTick.as_u8(),
        0x00,
    ),
    (
        4,
        0,
        0,
        0,
        0,
        Effect::TonePortaVolumeSlideFromFirstTick.as_u8(),
        0x00,
    ),
    (5, 0, C4, 1, 0, Effect::VibratoHalfDepth.as_u8(), 0x24),
    (
        6,
        0,
        0,
        0,
        0,
        Effect::VibratoHalfDepthVolumeSlide.as_u8(),
        0xf6,
    ),
    (
        7,
        0,
        0,
        0,
        0,
        Effect::VibratoHalfDepthVolumeSlide.as_u8(),
        0x00,
    ),
    (
        8,
        0,
        0,
        0,
        0,
        Effect::VibratoHalfDepthVolumeSlide.as_u8(),
        0x00,
    ),
    (
        9,
        0,
        C4,
        1,
        0,
        Effect::VibratoHalfDepthVolumeSlide.as_u8(),
        0x0f,
    ),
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
    cells.push((8, 0, C4, 1, 0, Effect::Tremolo.as_u8(), 0x2c));
    for index in 0..6_u16 {
        cells.push((9 + index, 0, 0, 0, 0, Effect::Tremolo.as_u8(), 0x00));
    }
    cells
}

const RETRIGGER: &[CellAt] = &[
    (
        0,
        0,
        C4,
        1,
        0,
        Effect::RetrigOnce.as_u8(),
        ex(Extended::Retrig.as_u8(), 3),
    ),
    (
        1,
        0,
        0,
        0,
        0,
        Effect::RetrigOnce.as_u8(),
        ex(Extended::Retrig.as_u8(), 1),
    ),
    (2, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
    (
        3,
        0,
        0,
        0,
        0,
        Effect::RetrigOnce.as_u8(),
        ex(Extended::Retrig.as_u8(), 0),
    ),
    (
        4,
        0,
        note(4, 7),
        1,
        0,
        Effect::DelayAsRetrig.as_u8(),
        ex(Extended::Delay.as_u8(), 2),
    ),
    (
        5,
        0,
        0,
        0,
        0,
        Effect::DelayAsRetrig.as_u8(),
        ex(Extended::Delay.as_u8(), 4),
    ),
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
    (2, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x00),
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
    (2, 0, C4, 1, 0, Effect::SpeedTempo.as_u8(), 0x00),
    (3, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
    (4, 0, C4, 1, 0, Effect::SpeedTempo.as_u8(), 0x08),
    (5, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
];

const SPEED_AND_TEMPO: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SpeedTempoResetting.as_u8(), 0x96),
    (1, 0, C4, 1, 0, Effect::SpeedTempoResetting.as_u8(), 0x03),
    (2, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
    (3, 0, C4, 1, 0, Effect::SpeedTempoResetting.as_u8(), 0x50),
    (4, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
    (5, 0, C4, 1, 0, Effect::SpeedTempoResetting.as_u8(), 0x0a),
    (6, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
];

const DELAY_AND_BREAK: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (1, 0, C4, 1, 0, E, ex(Extended::PatternDelay.as_u8(), 2)),
    (2, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x20),
    (3, 0, C4, 1, 0, E, ex(Extended::PatternDelay.as_u8(), 1)),
    (4, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 0x30),
];

const PANNING: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (0, 1, note(5, 0), 1, 0, 0, 0),
    (2, 0, 0, 0, 0, E, ex(Extended::Pan.as_u8(), 15)),
    (2, 1, 0, 0, 0, E, ex(Extended::Pan.as_u8(), 0)),
    (4, 0, 0, 0, 0, E, ex(Extended::Pan.as_u8(), 7)),
    (4, 1, 0, 0, 0, E, ex(Extended::Pan.as_u8(), 11)),
];

const LIMITS: &[CellAt] = &[
    (
        0,
        0,
        note(6, 0),
        1,
        0,
        Effect::PortaUpWithFine.as_u8(),
        0x40,
    ),
    (1, 0, 0, 0, 0, Effect::PortaUpWithFine.as_u8(), 0x00),
    (2, 0, 0, 0, 0, Effect::PortaUpWithFine.as_u8(), 0x00),
    (3, 0, 0, 0, 0, Effect::PortaDownWithFine.as_u8(), 0x20),
    (
        4,
        0,
        note(2, 1),
        1,
        0,
        Effect::PortaDownWithFine.as_u8(),
        0xc0,
    ),
    (5, 0, 0, 0, 0, Effect::PortaDownWithFine.as_u8(), 0x00),
    (6, 0, 0, 0, 0, Effect::PortaUpWithFine.as_u8(), 0x10),
];

const FINETUNE: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (4, 0, note(4, 9), 1, 0, 0, 0),
    (8, 0, note(3, 2), 1, 0, 0, 0),
];

const LASTING_FINETUNE: &[CellAt] = &[
    (0, 0, C4, 1, 0, E, ex(Extended::Finetune.as_u8(), 8)),
    (2, 0, 0, 0, 0, E, ex(Extended::Finetune.as_u8(), 1)),
    (4, 0, note(4, 4), 0, 0, 0, 0),
    (6, 0, 0, 0, 0, E, ex(Extended::Cut.as_u8(), 0)),
    (6, 1, C4, 1, 0, 0, 0),
    (8, 1, C4, 1, 0, E, ex(Extended::Finetune.as_u8(), 4)),
    (
        10,
        1,
        0,
        0,
        0,
        Effect::RetrigOnce.as_u8(),
        ex(Extended::Retrig.as_u8(), 2),
    ),
];

fn family(name: &str, module: Module, measure: Measure) -> Family {
    Family {
        name: String::from(name),
        module,
        measure,
    }
}

/// Builds the 20 crafted MultiTracker (`MTM`) corpus families.
///
/// # Errors
/// Fails if building any family module fails.
pub fn mtm_families() -> Result<Vec<Family>, String> {
    Ok(vec![
        family(
            "volume slides and shared memory",
            song_of(VOLUME_SLIDES, &[3, 12], 12, SampleKind::Tone, 0)?,
            Measure::Envelope,
        ),
        family(
            "fine volume slides and the cut",
            song_of(FINE_VOLUME_AND_CUT, &[3, 12], 9, SampleKind::Tone, 0)?,
            Measure::Envelope,
        ),
        family(
            "portamento",
            song_of(PORTAMENTO, &[3], 10, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "vibrato",
            song_of(VIBRATO, &[3], 8, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "tone portamento",
            song_of(TONE_PORTAMENTO, &[3], 10, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "volume slides of 5xy and 6xy",
            song_of(COMBINED_SLIDES, &[3, 12], 11, SampleKind::Tone, 0)?,
            Measure::Envelope,
        ),
        family(
            "arpeggio",
            song_of(ARPEGGIO, &[3], 5, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "tremolo",
            song_of(&tremolo(), &[3, 12], 15, SampleKind::Tone, 0)?,
            Measure::Envelope,
        ),
        family(
            "retrigger and delay",
            song_of(RETRIGGER, &[3, 12], 7, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "notes without an instrument",
            song_of(NOTES_WITHOUT_INSTRUMENT, &[3, 12], 12, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "sample offset",
            song_of(OFFSET, &[3, 12], 10, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "sample offset past the loop",
            song_of(OFFSET_PAST_LOOP, &[3], 4, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "speed",
            song_of(SPEED, &[3, 12], 7, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "speed and tempo, MultiTracker's",
            song_of(SPEED_AND_TEMPO, &[3, 12], 8, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "pattern delay",
            song_of(DELAY_AND_BREAK, &[3, 12], 6, SampleKind::Pluck, 0)?,
            Measure::Envelope,
        ),
        family(
            "panning",
            song_of(PANNING, &[0, 15], 6, SampleKind::Tone, 0)?,
            Measure::Envelope,
        ),
        family(
            "period limits",
            song_of(LIMITS, &[3, 12], 8, SampleKind::Tone, 0)?,
            Measure::Pitch,
        ),
        family(
            "finetune",
            song_of(FINETUNE, &[3], 12, SampleKind::Tone, 3)?,
            Measure::Pitch,
        ),
        family(
            "finetune down",
            song_of(FINETUNE, &[3], 12, SampleKind::Tone, -7)?,
            Measure::Pitch,
        ),
        family(
            "lasting finetune of E5x",
            song_of(LASTING_FINETUNE, &[3, 12], 12, SampleKind::Tone, -7)?,
            Measure::Pitch,
        ),
    ])
}
