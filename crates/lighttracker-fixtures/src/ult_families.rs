use lighttracker_engine::{Effect, LoopKind, Module, PAN64_FIRST, f64_to_f32};

use crate::primitives::{round_i32, usize_to_f64};
use crate::song::{CellAt, Family, Measure, pattern_of};
use crate::ult_song::{UltSong, ult_instrument_of, ult_instrument_of_loop, ult_song_of};

const fn volume_of(volume: u8) -> u8 {
    0x10 + volume
}

const fn note(octave: u8, semitone: u8) -> u8 {
    octave * 12 + semitone + 1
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

// 64-frame half-sine + 64 tail frames: libopenmpt caps 16-bit ULT loop end at half length.
fn rise_wave() -> Vec<f32> {
    (0..128_usize)
        .map(|frame| {
            let clamped = usize_to_f64(frame.min(63));
            let level =
                round_i32(32_000.0 * ((std::f64::consts::PI * (clamped - 31.5)) / 64.0).sin());
            if level == 0 {
                0.0
            } else {
                f64_to_f32(f64::from(level) / 32_768.0)
            }
        })
        .collect()
}

const C4: u8 = note(4, 0);
const SLIDE: u8 = Effect::VolumeSlideWithFine.as_u8();
const VOLUME: u8 = Effect::SetVolumeOf256.as_u8();

#[derive(Clone, Copy)]
enum SampleKind {
    Tone,
    Pluck,
    Rise,
}

struct Waves {
    tone: Vec<f32>,
    pluck: Vec<f32>,
    rise: Vec<f32>,
}

fn song_of(
    cells: &[CellAt],
    pans: &[u8],
    last_row: u16,
    sample: SampleKind,
    waves: &Waves,
) -> Result<Module, String> {
    let channels = u8::try_from(pans.len()).map_err(|_| String::from("too many channels"))?;
    let last_channel = channels
        .checked_sub(1)
        .ok_or_else(|| String::from("pans cannot be empty"))?;
    let mut placed = cells.to_vec();
    placed.push((
        last_row,
        last_channel,
        0,
        0,
        0,
        Effect::PatternBreak.as_u8(),
        0,
    ));
    let instrument = match sample {
        SampleKind::Tone => ult_instrument_of("tone", &waves.tone, LoopKind::Forward, 8363.0)?,
        SampleKind::Pluck => ult_instrument_of("pluck", &waves.pluck, LoopKind::None, 8363.0)?,
        SampleKind::Rise => {
            ult_instrument_of_loop("rise", &waves.rise, LoopKind::PingPong, 8363.0, 64, 0)?
        }
    };
    ult_song_of(UltSong {
        patterns: vec![pattern_of(64, channels, &placed)?],
        orders: vec![0],
        instruments: vec![instrument],
        pans: pans.to_vec(),
    })
}

const VOLUME_AND_SLIDES: &[CellAt] = &[
    (0, 0, C4, 1, 0, VOLUME, 0x81),
    (1, 0, 0, 0, 0, SLIDE, 0x20),
    (2, 0, 0, 0, 0, SLIDE, 0x00),
    (3, 0, 0, 0, 0, SLIDE, 0x03),
    (4, 0, 0, 0, 0, SLIDE, 0x5f),
    (5, 0, 0, 0, 0, SLIDE, 0xf6),
    (6, 0, 0, 0, 0, VOLUME, 0xfe),
    (7, 0, 0, 0, 0, SLIDE, 0x0f),
    (8, 0, C4, 1, 0, 0, 0),
    (9, 0, 0, 0, 0, VOLUME, 0x22),
];

const PORTAMENTO: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::PortaUpWithFine.as_u8(), 0x04),
    (1, 0, 0, 0, 0, Effect::PortaUpWithFine.as_u8(), 0x00),
    (2, 0, 0, 0, 0, Effect::PortaDownWithFine.as_u8(), 0x00),
    (3, 0, 0, 0, 0, Effect::PortaDownWithFine.as_u8(), 0xf8),
    (4, 0, 0, 0, 0, Effect::PortaDownWithFine.as_u8(), 0x0c),
    (5, 0, 0, 0, 0, Effect::PortaUpWithFine.as_u8(), 0xf2),
    (6, 0, 0, 0, 0, Effect::PortaUpWithFine.as_u8(), 0x01),
];

// Blank rows 7 and 12 let ult_writer emit 300 stop.
const TONE_PORTAMENTO: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (1, 0, note(4, 7), 0, 0, Effect::TonePorta.as_u8(), 0x04),
    (2, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0x00),
    (3, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0x00),
    (4, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0x00),
    (5, 0, note(3, 9), 0, 0, Effect::TonePorta.as_u8(), 0x10),
    (6, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0x00),
    (9, 0, note(4, 2), 0, 0, Effect::TonePorta.as_u8(), 0x08),
    (10, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0x00),
    (11, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0x00),
];

const VIBRATO: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::VibratoLeading.as_u8(), 0x48),
    (1, 0, 0, 0, 0, Effect::VibratoLeading.as_u8(), 0x00),
    (2, 0, 0, 0, 0, Effect::VibratoLeading.as_u8(), 0x6c),
    (3, 0, note(4, 4), 1, 0, Effect::VibratoLeading.as_u8(), 0x00),
    (4, 0, 0, 0, 0, Effect::VibratoLeading.as_u8(), 0x24),
];

const VIBRATO_AND_SLIDE: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::VibratoLeading.as_u8(), 0x46),
    (
        1,
        0,
        0,
        0,
        0,
        Effect::VibratoLeadingVolumeSlide.as_u8(),
        0x02,
    ),
    (
        2,
        0,
        0,
        0,
        0,
        Effect::VibratoLeadingVolumeSlide.as_u8(),
        0x00,
    ),
    (
        3,
        0,
        0,
        0,
        0,
        Effect::VibratoLeadingVolumeSlide.as_u8(),
        0x30,
    ),
    (
        4,
        0,
        0,
        0,
        0,
        Effect::VibratoLeadingVolumeSlide.as_u8(),
        0xf8,
    ),
];

const TREMOLO: &[CellAt] = &[
    (0, 0, C4, 1, 0, VOLUME, 0x40),
    (1, 0, 0, 0, 0, Effect::TremoloAcrossNotes.as_u8(), 0x48),
    (2, 0, 0, 0, 0, Effect::TremoloAcrossNotes.as_u8(), 0x00),
    (
        3,
        0,
        C4,
        1,
        volume_of(16),
        Effect::TremoloAcrossNotes.as_u8(),
        0x00,
    ),
    (4, 0, 0, 0, 0, Effect::TremoloAcrossNotes.as_u8(), 0x2c),
    (
        5,
        0,
        C4,
        1,
        volume_of(16),
        Effect::TremoloAcrossNotes.as_u8(),
        0x00,
    ),
    (6, 0, 0, 0, 0, Effect::TremoloAcrossNotes.as_u8(), 0x00),
];

const ARPEGGIO: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::Arpeggio.as_u8(), 0x47),
    (1, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x37),
    (2, 0, 0, 0, 0, Effect::PortaUpWithFine.as_u8(), 0x08),
    (3, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x3c),
    (4, 0, note(5, 0), 1, 0, Effect::Arpeggio.as_u8(), 0x05),
];

const RETRIGGER: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::RetrigFromNote.as_u8(), 0x03),
    (1, 0, 0, 0, 0, Effect::RetrigFromNote.as_u8(), 0x02),
    (
        2,
        0,
        C4,
        1,
        volume_of(32),
        Effect::RetrigFromNote.as_u8(),
        0x04,
    ),
    (3, 0, 0, 0, 0, Effect::RetrigFromNote.as_u8(), 0x04),
];

const CUT_AND_DELAY: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::ExtendedSt3.as_u8(), 0xc3),
    (
        1,
        0,
        C4,
        1,
        volume_of(32),
        Effect::ExtendedSt3.as_u8(),
        0xd2,
    ),
    (2, 0, C4, 1, 0, Effect::ExtendedSt3.as_u8(), 0xd4),
    (3, 0, C4, 1, 0, Effect::Extended.as_u8(), 0xc0),
    (4, 0, note(4, 4), 1, 0, VOLUME, 0xc0),
];

const OFFSET: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SampleOffsetBy1024.as_u8(), 0x02),
    (2, 0, C4, 1, 0, Effect::SampleOffsetBy1024.as_u8(), 0x00),
    (4, 0, C4, 1, 0, Effect::SampleOffsetBy1024.as_u8(), 0x04),
    (6, 0, C4, 1, 0, Effect::SampleOffsetBy1024.as_u8(), 0x10),
    (8, 0, C4, 1, 0, 0, 0),
];

const OFFSET_PAST_LOOP: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SampleOffsetBy1024.as_u8(), 0x02),
    (3, 0, C4, 1, 0, Effect::SampleOffsetBy1024.as_u8(), 0x01),
    (6, 0, C4, 1, 0, Effect::SampleOffsetBy1024.as_u8(), 0x04),
];

const PANNING: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (0, 1, note(5, 0), 1, 0, 0, 0),
    (2, 0, 0, 0, 0, Effect::SetPan.as_u8(), 0xff),
    (2, 1, 0, 0, 0, Effect::SetPan.as_u8(), 0x00),
    (4, 0, 0, 0, volume_of(40), Effect::SetPan.as_u8(), 0x55),
    (4, 1, 0, 0, volume_of(24), Effect::SetPan.as_u8(), 0xbb),
];

const SPEED_AND_TEMPO: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::SetSpeed.as_u8(), 0x03),
    (1, 0, C4, 1, 0, Effect::SetTempo.as_u8(), 0x96),
    (2, 0, C4, 1, 0, VOLUME, 0x80),
    (3, 0, C4, 1, 0, Effect::SetSpeed.as_u8(), 0x08),
    (4, 0, C4, 1, 0, Effect::SetSpeed.as_u8(), 0x06),
    (4, 1, 0, 0, 0, Effect::SetTempo.as_u8(), 0x7d),
    (5, 0, C4, 1, 0, VOLUME, 0x80),
];

const TWO_COMMANDS: &[CellAt] = &[
    (
        0,
        0,
        C4,
        1,
        volume_of(48),
        Effect::PortaUpWithFine.as_u8(),
        0x08,
    ),
    (1, 0, 0, 0, 0x93, Effect::PortaDownWithFine.as_u8(), 0x04),
    (2, 0, 0, 0, 0x74, Effect::VibratoLeading.as_u8(), 0x46),
    (
        3,
        0,
        0,
        0,
        PAN64_FIRST + 17,
        Effect::VibratoLeading.as_u8(),
        0x00,
    ),
    (4, 0, C4, 1, volume_of(20), Effect::Arpeggio.as_u8(), 0x37),
    (5, 0, 0, 0, 0x62, Effect::TremoloAcrossNotes.as_u8(), 0x34),
];

const PINGPONG: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (4, 0, note(5, 0), 1, 0, 0, 0),
    (8, 0, note(5, 7), 1, 0, 0, 0),
];

const LOOP_EXIT: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (3, 0, 0, 0, 0, Effect::ExitLoop.as_u8(), 0),
    (7, 0, C4, 1, 0, 0, 0),
];

const REVERSE_PLAYBACK: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::ExtendedSt3.as_u8(), 0x9f),
    (2, 0, C4, 1, 0, Effect::ReverseSampleOffset.as_u8(), 0x00),
    (5, 0, C4, 2, 0, Effect::ReverseSampleOffset.as_u8(), 0x01),
    (7, 0, C4, 2, 0, 0, 0),
    (8, 0, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0x9f),
    (10, 0, C4, 2, 0, Effect::ReverseSampleOffset.as_u8(), 0x08),
];

const TICK_DELAY: &[CellAt] = &[
    (0, 0, C4, 1, 0, Effect::ExtendedSt3.as_u8(), 0x65),
    (
        1,
        0,
        C4,
        1,
        volume_of(32),
        Effect::ExtendedSt3.as_u8(),
        0x63,
    ),
    (
        2,
        0,
        note(4, 4),
        1,
        0,
        Effect::PortaUpWithFine.as_u8(),
        0xf4,
    ),
    (3, 0, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0x64),
    (4, 0, C4, 1, 0, 0, 0),
];

const INSTRUMENT_SWAP: &[CellAt] = &[
    (0, 0, C4, 1, 0, 0, 0),
    (2, 0, 0, 2, 0, 0, 0),
    (5, 0, note(4, 7), 1, 0, 0, 0),
    (7, 0, 0, 2, 0, 0, 0),
];

fn with_break(cells: &[CellAt], last_row: u16, channel: u8) -> Vec<CellAt> {
    let mut out = cells.to_vec();
    out.push((last_row, channel, 0, 0, 0, Effect::PatternBreak.as_u8(), 0));
    out
}

/// Builds all 19 crafted UltraTracker (`ULT`) corpus families.
///
/// # Errors
/// Fails if building any family module fails.
pub fn ult_families() -> Result<Vec<Family>, String> {
    let waves = Waves {
        tone: tone_wave(),
        pluck: pluck_wave(),
        rise: rise_wave(),
    };
    let looped_pluck_data = waves
        .pluck
        .get(..3000)
        .ok_or_else(|| String::from("pluck wave shorter than 3000 frames"))?;
    let looped_pluck = ult_instrument_of_loop(
        "looped pluck",
        looped_pluck_data,
        LoopKind::Forward,
        8363.0,
        600,
        1000,
    )?;

    Ok(vec![
        Family {
            name: String::from("volumes and slides"),
            module: song_of(VOLUME_AND_SLIDES, &[3, 12], 11, SampleKind::Tone, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("portamento"),
            module: song_of(PORTAMENTO, &[3], 8, SampleKind::Tone, &waves)?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("tone portamento"),
            module: song_of(TONE_PORTAMENTO, &[3], 13, SampleKind::Tone, &waves)?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("vibrato"),
            module: song_of(VIBRATO, &[3], 6, SampleKind::Tone, &waves)?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("vibrato with a volume slide"),
            module: song_of(VIBRATO_AND_SLIDE, &[3, 12], 6, SampleKind::Tone, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("tremolo across notes"),
            module: song_of(TREMOLO, &[3, 12], 8, SampleKind::Tone, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("arpeggio"),
            module: song_of(ARPEGGIO, &[3], 6, SampleKind::Tone, &waves)?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("retrigger"),
            module: song_of(RETRIGGER, &[3, 12], 5, SampleKind::Pluck, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("note cut and delay"),
            module: song_of(CUT_AND_DELAY, &[3, 12], 6, SampleKind::Pluck, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("sample offset"),
            module: song_of(OFFSET, &[3, 12], 10, SampleKind::Pluck, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("sample offset past the loop"),
            module: ult_song_of(UltSong {
                patterns: vec![pattern_of(64, 2, &with_break(OFFSET_PAST_LOOP, 9, 1))?],
                orders: vec![0],
                instruments: vec![looped_pluck.clone()],
                pans: vec![3, 12],
            })?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("panning"),
            module: song_of(PANNING, &[0, 15], 6, SampleKind::Tone, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("speed and tempo"),
            module: song_of(SPEED_AND_TEMPO, &[3, 12], 7, SampleKind::Pluck, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("two commands in a cell"),
            module: song_of(TWO_COMMANDS, &[3, 12], 7, SampleKind::Tone, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("a 16-bit ping-pong loop"),
            module: song_of(PINGPONG, &[3], 12, SampleKind::Rise, &waves)?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("loop exit of 5xC"),
            module: ult_song_of(UltSong {
                patterns: vec![pattern_of(64, 2, &with_break(LOOP_EXIT, 10, 1))?],
                orders: vec![0],
                instruments: vec![looped_pluck.clone()],
                pans: vec![3, 12],
            })?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("reverse playback and offset of 5x2 and 9xx"),
            module: ult_song_of(UltSong {
                patterns: vec![pattern_of(64, 2, &with_break(REVERSE_PLAYBACK, 11, 1))?],
                orders: vec![0],
                instruments: vec![
                    looped_pluck,
                    ult_instrument_of("pluck", &waves.pluck, LoopKind::None, 8363.0)?,
                ],
                pans: vec![3, 12],
            })?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("tick delay of E8x"),
            module: song_of(TICK_DELAY, &[3, 12], 6, SampleKind::Pluck, &waves)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("instrument swap without a note"),
            module: ult_song_of(UltSong {
                patterns: vec![pattern_of(64, 2, &with_break(INSTRUMENT_SWAP, 10, 1))?],
                orders: vec![0],
                instruments: vec![
                    ult_instrument_of("tone", &waves.tone, LoopKind::Forward, 8363.0)?,
                    ult_instrument_of("quiet", &[0.0_f32; 32], LoopKind::Forward, 8363.0)?,
                ],
                pans: vec![3, 12],
            })?,
            measure: Measure::Envelope,
        },
    ])
}
