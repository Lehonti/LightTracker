use std::f64::consts::PI;
use std::num::NonZeroU8;

use lighttracker_engine::{
    Amplification, CELL_BYTES, CellField, ChannelCount, Effect, Envelope, FrequencyModel,
    GlobalVolume, Instrument, InstrumentParts, KEY_OFF_NOTE, KEYMAP_NOTES, LoopKind, MIDDLE_C_RATE,
    Module, ModuleFormat, ModuleParts, NOTE_NAMES, NonEmptyVec, Pattern, PatternRows, Sample,
    SampleParts, SampleVolume, Tempo, Tuning, VibratoType, f64_to_f32, fast_tracker_rules,
};

use crate::primitives::{low_u8_usize, low_u16_usize, round_i32, usize_to_f64};
use crate::song::{empty_xm_instrument, envelope_of, sample_loop};
use crate::xm_writer::{STEPS_8, STEPS_16, write_xm};

const PRODUCT_NAME: &str = "LightTracker";
const TITLE: &str = "LightTracker demo";
const CREDIT_NAME: &str = "by LightTracker";
const SPEED: u8 = 6;
const TEMPO: f64 = 120.0;
const ROWS_PER_BAR: usize = 16;

pub const CHANNEL_LEAD: usize = 0;
pub const CHANNEL_ARPEGGIO: usize = 1;
pub const CHANNEL_BASS: usize = 2;
pub const CHANNEL_KICK: usize = 3;
pub const CHANNEL_SNARE: usize = 4;
pub const CHANNEL_HAT: usize = 5;
pub const CHANNEL_PAD: usize = 6;
pub const CHANNEL_ECHO: usize = 7;

const CHANNELS: usize = 8;
const CHANNELS_U8: u8 = 8;

const INST_KICK: u8 = 1;
const INST_SNARE: u8 = 2;
const INST_HAT: u8 = 3;
const INST_BASS: u8 = 4;
const INST_ARPEGGIO: u8 = 5;
const INST_PAD: u8 = 6;
const INST_LEAD: u8 = 7;
const INST_ECHO: u8 = 8;

const OCTAVE: u8 = 12;
const MELODY_FROM_BAR: usize = 2;
const ECHO_FROM_BAR: usize = 6;
const ECHO_ROWS: usize = 3;
const VIBRATO_FROM_ROWS: usize = 6;
const VIBRATO_AFTER_ROWS: usize = 3;
const VIBRATO: u8 = 0x62;
const SLIDE: u8 = 0x20;
const BASS_SLIDE: u8 = 0x0c;
const CYCLE_FINETUNE: i8 = 0;

const PATTERN_BARS: [usize; 6] = [2, 4, 4, 4, 4, 2];

/// Returns draws in `[0.0, 1.0)`, matching `web/src/lib/playlist/random.ts`.
pub fn split_mix32(seed: u32) -> impl FnMut() -> f64 {
    const TWO_TO_THE_32: f64 = 4_294_967_296.0;
    let mut state = seed;
    move || {
        state = state.wrapping_add(0x9e37_79b9);
        let mut mixed = state ^ (state >> 15);
        mixed = mixed.wrapping_mul(0x85eb_ca6b);
        mixed ^= mixed >> 13;
        mixed = mixed.wrapping_mul(0xc2b2_ae35);
        mixed ^= mixed >> 16;
        f64::from(mixed) / TWO_TO_THE_32
    }
}

fn note_byte(name: &str) -> Result<u8, String> {
    let bytes = name.as_bytes();
    if bytes.len() != 3 {
        return Err(format!("invalid note name '{name}'"));
    }
    let prefix = name
        .get(..2)
        .ok_or_else(|| format!("invalid note prefix '{name}'"))?;
    let octave_byte = bytes
        .get(2)
        .copied()
        .ok_or_else(|| format!("invalid note octave '{name}'"))?;
    if !octave_byte.is_ascii_digit() {
        return Err(format!("invalid note octave '{name}'"));
    }
    let octave = octave_byte - b'0';
    let pitch = NOTE_NAMES
        .iter()
        .position(|&candidate| candidate == prefix)
        .ok_or_else(|| format!("unknown pitch '{prefix}' in '{name}'"))?;
    let pitch_u8 = u8::try_from(pitch).map_err(|_| String::from("pitch index exceeds u8"))?;
    Ok(12 * octave + pitch_u8 + 1)
}

const fn set_volume(volume: u8) -> u8 {
    0x10 + volume
}

const fn set_pan(step: u8) -> u8 {
    0xc0 + step
}

#[derive(Default, Clone, Copy)]
struct CellPatch {
    note: Option<u8>,
    instrument: Option<u8>,
    volume: Option<u8>,
    effect: Option<u8>,
    parameter: Option<u8>,
}

impl CellPatch {
    const fn is_empty(self) -> bool {
        self.note.is_none()
            && self.instrument.is_none()
            && self.volume.is_none()
            && self.effect.is_none()
            && self.parameter.is_none()
    }
}

struct Score {
    rows: usize,
    cells: Vec<u8>,
}

impl Score {
    fn new(rows: usize) -> Self {
        Self {
            rows,
            cells: vec![0_u8; rows * CHANNELS * CELL_BYTES],
        }
    }

    fn put_field(
        &mut self,
        row: usize,
        channel: usize,
        field: CellField,
        value: u8,
    ) -> Result<(), String> {
        let index = (row * CHANNELS + channel) * CELL_BYTES + field.offset();
        let slot = self
            .cells
            .get_mut(index)
            .ok_or_else(|| format!("row {row} lies outside the song"))?;
        if *slot != 0 {
            return Err(format!(
                "row {row}, channel {channel}: {field:?} is written twice"
            ));
        }
        *slot = value;
        Ok(())
    }

    fn put(&mut self, row: usize, channel: usize, patch: CellPatch) -> Result<(), String> {
        if row >= self.rows {
            return Err(format!("row {row} lies outside the song"));
        }
        if let Some(note) = patch.note {
            self.put_field(row, channel, CellField::Note, note)?;
        }
        if let Some(instrument) = patch.instrument {
            self.put_field(row, channel, CellField::Instrument, instrument)?;
        }
        if let Some(volume) = patch.volume {
            self.put_field(row, channel, CellField::Volume, volume)?;
        }
        if let Some(effect) = patch.effect {
            self.put_field(row, channel, CellField::Effect, effect)?;
        }
        if let Some(parameter) = patch.parameter {
            self.put_field(row, channel, CellField::Parameter, parameter)?;
        }
        Ok(())
    }

    fn cell(&self, row: usize, channel: usize) -> Result<[u8; CELL_BYTES], String> {
        let at = (row * CHANNELS + channel) * CELL_BYTES;
        let slice = self
            .cells
            .get(at..at + CELL_BYTES)
            .ok_or_else(|| format!("row {row} lies outside the song"))?;
        let mut out = [0_u8; CELL_BYTES];
        out.copy_from_slice(slice);
        Ok(out)
    }

    fn patterns(&self, bars: &[usize]) -> Result<Vec<Pattern>, String> {
        let cc = ChannelCount::new(CHANNELS_U8).map_err(|e| e.to_string())?;
        let mut patterns = Vec::with_capacity(bars.len());
        let mut row = 0_usize;
        for &count in bars {
            let rows = count * ROWS_PER_BAR;
            let start = row * CHANNELS * CELL_BYTES;
            let end = (row + rows) * CHANNELS * CELL_BYTES;
            let slice = self
                .cells
                .get(start..end)
                .ok_or_else(|| format!("pattern slice {start}..{end} out of bounds"))?;
            let pr = PatternRows::new(low_u16_usize(rows)).map_err(|e| e.to_string())?;
            patterns.push(
                Pattern::new(pr, cc, slice.to_vec().into_boxed_slice())
                    .map_err(|e| e.to_string())?,
            );
            row += rows;
        }
        if row != self.rows {
            return Err(format!(
                "the patterns hold {row} rows of a song of {}",
                self.rows
            ));
        }
        Ok(patterns)
    }
}

#[derive(Clone, Copy)]
struct Chord {
    bass: &'static str,
    pad: &'static str,
    arpeggio: &'static str,
    steps: u8,
}

#[derive(Clone, Copy)]
enum ChordName {
    Am,
    F,
    C,
    G,
}

const fn chord_of(name: ChordName) -> Chord {
    match name {
        ChordName::Am => Chord {
            bass: "A-1",
            pad: "A-3",
            arpeggio: "A-4",
            steps: 0x37,
        },
        ChordName::F => Chord {
            bass: "F-1",
            pad: "F-3",
            arpeggio: "A-4",
            steps: 0x38,
        },
        ChordName::C => Chord {
            bass: "C-2",
            pad: "C-4",
            arpeggio: "G-4",
            steps: 0x59,
        },
        ChordName::G => Chord {
            bass: "G-1",
            pad: "G-3",
            arpeggio: "G-4",
            steps: 0x47,
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Drums {
    None,
    Roll,
    Light,
    Driving,
    Full,
    Fill,
    Last,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bass {
    None,
    Pickup,
    Slide,
    Sparse,
    Eighths,
    Octaves,
    Last,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Arpeggio {
    None,
    Whisper,
    Rising,
    Quarters,
    Eighths,
    Last,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pad {
    None,
    Soft,
    Full,
    Last,
}

#[derive(Clone, Copy)]
struct Bar {
    chord: ChordName,
    drums: Drums,
    bass: Bass,
    arpeggio: Arpeggio,
    pad: Pad,
}

const fn bar(chord: ChordName, drums: Drums, bass: Bass, arpeggio: Arpeggio, pad: Pad) -> Bar {
    Bar {
        chord,
        drums,
        bass,
        arpeggio,
        pad,
    }
}

const ARRANGEMENT: [Bar; 20] = [
    bar(
        ChordName::Am,
        Drums::None,
        Bass::None,
        Arpeggio::Whisper,
        Pad::Soft,
    ),
    bar(
        ChordName::G,
        Drums::Roll,
        Bass::Pickup,
        Arpeggio::Rising,
        Pad::Soft,
    ),
    bar(
        ChordName::Am,
        Drums::Light,
        Bass::Slide,
        Arpeggio::Quarters,
        Pad::Soft,
    ),
    bar(
        ChordName::F,
        Drums::Light,
        Bass::Sparse,
        Arpeggio::Quarters,
        Pad::Soft,
    ),
    bar(
        ChordName::C,
        Drums::Light,
        Bass::Sparse,
        Arpeggio::Quarters,
        Pad::Soft,
    ),
    bar(
        ChordName::G,
        Drums::Light,
        Bass::Sparse,
        Arpeggio::Quarters,
        Pad::Soft,
    ),
    bar(
        ChordName::Am,
        Drums::Driving,
        Bass::Eighths,
        Arpeggio::Eighths,
        Pad::Soft,
    ),
    bar(
        ChordName::F,
        Drums::Driving,
        Bass::Eighths,
        Arpeggio::Eighths,
        Pad::Soft,
    ),
    bar(
        ChordName::C,
        Drums::Driving,
        Bass::Eighths,
        Arpeggio::Eighths,
        Pad::Soft,
    ),
    bar(
        ChordName::G,
        Drums::Driving,
        Bass::Eighths,
        Arpeggio::Eighths,
        Pad::Soft,
    ),
    bar(
        ChordName::Am,
        Drums::Full,
        Bass::Octaves,
        Arpeggio::Eighths,
        Pad::Full,
    ),
    bar(
        ChordName::F,
        Drums::Full,
        Bass::Octaves,
        Arpeggio::Eighths,
        Pad::Full,
    ),
    bar(
        ChordName::C,
        Drums::Full,
        Bass::Octaves,
        Arpeggio::Eighths,
        Pad::Full,
    ),
    bar(
        ChordName::G,
        Drums::Full,
        Bass::Octaves,
        Arpeggio::Eighths,
        Pad::Full,
    ),
    bar(
        ChordName::Am,
        Drums::Full,
        Bass::Octaves,
        Arpeggio::Eighths,
        Pad::Full,
    ),
    bar(
        ChordName::F,
        Drums::Full,
        Bass::Octaves,
        Arpeggio::Eighths,
        Pad::Full,
    ),
    bar(
        ChordName::C,
        Drums::Full,
        Bass::Octaves,
        Arpeggio::Eighths,
        Pad::Full,
    ),
    bar(
        ChordName::G,
        Drums::Fill,
        Bass::Octaves,
        Arpeggio::Eighths,
        Pad::Full,
    ),
    bar(
        ChordName::Am,
        Drums::Last,
        Bass::Last,
        Arpeggio::Last,
        Pad::Last,
    ),
    bar(
        ChordName::Am,
        Drums::None,
        Bass::None,
        Arpeggio::None,
        Pad::None,
    ),
];

#[derive(Clone, Copy)]
enum Step {
    Note(&'static str, usize),
    Slide(&'static str, usize),
    Rest(usize),
}

const MELODY: [&[Step]; 17] = [
    &[
        Step::Note("E-5", 3),
        Step::Note("D-5", 3),
        Step::Note("C-5", 2),
        Step::Note("A-4", 8),
    ],
    &[
        Step::Note("F-5", 3),
        Step::Note("E-5", 3),
        Step::Note("C-5", 2),
        Step::Note("A-4", 6),
        Step::Rest(2),
    ],
    &[
        Step::Note("E-5", 3),
        Step::Note("D-5", 3),
        Step::Note("E-5", 2),
        Step::Note("G-5", 8),
    ],
    &[
        Step::Note("D-5", 6),
        Step::Note("C-5", 2),
        Step::Note("B-4", 6),
        Step::Rest(2),
    ],
    &[
        Step::Note("E-5", 3),
        Step::Note("D-5", 3),
        Step::Note("C-5", 2),
        Step::Note("A-4", 8),
    ],
    &[
        Step::Note("F-5", 3),
        Step::Note("E-5", 3),
        Step::Note("C-5", 2),
        Step::Slide("A-5", 8),
    ],
    &[
        Step::Note("G-5", 3),
        Step::Note("E-5", 3),
        Step::Note("C-5", 2),
        Step::Note("E-5", 6),
        Step::Rest(2),
    ],
    &[
        Step::Note("D-5", 6),
        Step::Note("B-4", 2),
        Step::Note("D-5", 4),
        Step::Note("E-5", 4),
    ],
    &[
        Step::Note("A-5", 6),
        Step::Note("G-5", 2),
        Step::Note("E-5", 8),
    ],
    &[
        Step::Note("F-5", 6),
        Step::Note("E-5", 2),
        Step::Note("C-5", 8),
    ],
    &[
        Step::Note("G-5", 6),
        Step::Note("E-5", 2),
        Step::Note("C-5", 6),
        Step::Rest(2),
    ],
    &[
        Step::Note("B-4", 6),
        Step::Note("D-5", 2),
        Step::Note("G-5", 8),
    ],
    &[
        Step::Note("A-5", 6),
        Step::Note("G-5", 2),
        Step::Note("A-5", 4),
        Step::Note("C-6", 4),
    ],
    &[
        Step::Note("C-6", 6),
        Step::Note("A-5", 2),
        Step::Note("F-5", 8),
    ],
    &[
        Step::Note("G-5", 6),
        Step::Note("E-5", 2),
        Step::Note("C-5", 4),
        Step::Note("E-5", 4),
    ],
    &[
        Step::Note("D-5", 6),
        Step::Note("C-5", 2),
        Step::Note("B-4", 4),
        Step::Note("G-4", 4),
    ],
    &[Step::Note("A-4", 12), Step::Rest(4)],
];

fn write_drums(score: &mut Score, at: usize, drums: Drums) -> Result<(), String> {
    let c4 = note_byte("C-4")?;
    let put_drum = |score: &mut Score, row: usize, channel: usize, inst: u8, vol: u8| {
        score.put(
            at + row,
            channel,
            CellPatch {
                note: Some(c4),
                instrument: Some(inst),
                volume: Some(set_volume(vol)),
                ..CellPatch::default()
            },
        )
    };
    match drums {
        Drums::None => Ok(()),
        Drums::Roll => {
            for step in 0_usize..8 {
                let vol = low_u8_usize(20 + 4 * step);
                put_drum(score, 2 * step, CHANNEL_HAT, INST_HAT, vol)?;
            }
            for step in 0_usize..4 {
                let vol = low_u8_usize(24 + 8 * step);
                put_drum(score, 12 + step, CHANNEL_SNARE, INST_SNARE, vol)?;
            }
            Ok(())
        }
        Drums::Light => {
            put_drum(score, 0, CHANNEL_KICK, INST_KICK, 64)?;
            put_drum(score, 8, CHANNEL_KICK, INST_KICK, 56)?;
            put_drum(score, 4, CHANNEL_SNARE, INST_SNARE, 52)?;
            put_drum(score, 12, CHANNEL_SNARE, INST_SNARE, 52)?;
            for row in [2, 6, 10, 14] {
                put_drum(score, row, CHANNEL_HAT, INST_HAT, 48)?;
            }
            Ok(())
        }
        Drums::Driving => {
            put_drum(score, 0, CHANNEL_KICK, INST_KICK, 64)?;
            put_drum(score, 8, CHANNEL_KICK, INST_KICK, 56)?;
            put_drum(score, 10, CHANNEL_KICK, INST_KICK, 44)?;
            put_drum(score, 4, CHANNEL_SNARE, INST_SNARE, 56)?;
            put_drum(score, 12, CHANNEL_SNARE, INST_SNARE, 56)?;
            for row in (0..ROWS_PER_BAR).step_by(2) {
                let vol = if row % 4 == 0 { 32 } else { 52 };
                put_drum(score, row, CHANNEL_HAT, INST_HAT, vol)?;
            }
            Ok(())
        }
        Drums::Full | Drums::Fill => {
            put_drum(score, 0, CHANNEL_KICK, INST_KICK, 64)?;
            put_drum(score, 8, CHANNEL_KICK, INST_KICK, 56)?;
            if drums == Drums::Full {
                put_drum(score, 10, CHANNEL_KICK, INST_KICK, 48)?;
            }
            put_drum(score, 4, CHANNEL_SNARE, INST_SNARE, 58)?;
            put_drum(score, 12, CHANNEL_SNARE, INST_SNARE, 58)?;
            if drums == Drums::Fill {
                for step in 1_usize..4 {
                    let vol = low_u8_usize(34 + 8 * step);
                    put_drum(score, 12 + step, CHANNEL_SNARE, INST_SNARE, vol)?;
                }
            }
            let hat_limit = if drums == Drums::Fill {
                12
            } else {
                ROWS_PER_BAR
            };
            for row in 0..hat_limit {
                let vol = if row % 4 == 2 {
                    56
                } else if row % 2 == 0 {
                    40
                } else {
                    28
                };
                put_drum(score, row, CHANNEL_HAT, INST_HAT, vol)?;
            }
            Ok(())
        }
        Drums::Last => put_drum(score, 0, CHANNEL_KICK, INST_KICK, 64),
    }
}

fn write_bass(score: &mut Score, at: usize, chord: Chord, bass: Bass) -> Result<(), String> {
    let root = note_byte(chord.bass)?;
    let play = |score: &mut Score, row: usize, note: u8, vol: u8| {
        score.put(
            at + row,
            CHANNEL_BASS,
            CellPatch {
                note: Some(note),
                instrument: Some(INST_BASS),
                volume: Some(set_volume(vol)),
                ..CellPatch::default()
            },
        )
    };
    let release = |score: &mut Score, row: usize| {
        score.put(
            at + row,
            CHANNEL_BASS,
            CellPatch {
                note: Some(KEY_OFF_NOTE),
                ..CellPatch::default()
            },
        )
    };
    match bass {
        Bass::None => Ok(()),
        Bass::Pickup => play(score, 12, note_byte("E-2")?, 30),
        Bass::Slide | Bass::Sparse => {
            if bass == Bass::Slide {
                score.put(
                    at,
                    CHANNEL_BASS,
                    CellPatch {
                        note: Some(root),
                        effect: Some(Effect::TonePorta.as_u8()),
                        parameter: Some(BASS_SLIDE),
                        ..CellPatch::default()
                    },
                )?;
                score.put(
                    at + 1,
                    CHANNEL_BASS,
                    CellPatch {
                        effect: Some(Effect::TonePorta.as_u8()),
                        ..CellPatch::default()
                    },
                )?;
            } else {
                play(score, 0, root, 30)?;
            }
            play(score, 6, root, 26)?;
            play(score, 8, root, 30)?;
            release(score, 12)?;
            play(score, 14, root + OCTAVE, 26)
        }
        Bass::Eighths => {
            for row in (0..ROWS_PER_BAR).step_by(2) {
                let note = if row % 8 == 4 { root + OCTAVE } else { root };
                let vol = if row % 4 == 0 { 30 } else { 26 };
                play(score, row, note, vol)?;
            }
            Ok(())
        }
        Bass::Octaves => {
            for row in (0..ROWS_PER_BAR).step_by(2) {
                let note = if row % 4 == 2 { root + OCTAVE } else { root };
                let vol = if row % 4 == 0 { 36 } else { 30 };
                play(score, row, note, vol)?;
            }
            Ok(())
        }
        Bass::Last => {
            play(score, 0, root, 34)?;
            release(score, 8)
        }
    }
}

fn write_arpeggio(
    score: &mut Score,
    at: usize,
    chord: Chord,
    arpeggio: Arpeggio,
) -> Result<(), String> {
    let note = note_byte(chord.arpeggio)?;
    let strike = |score: &mut Score, row: usize, vol: u8| {
        score.put(
            at + row,
            CHANNEL_ARPEGGIO,
            CellPatch {
                note: Some(note),
                instrument: Some(INST_ARPEGGIO),
                volume: Some(set_volume(vol)),
                ..CellPatch::default()
            },
        )
    };
    let cycle = |score: &mut Score, rows: usize| -> Result<(), String> {
        for row in 0..rows {
            score.put(
                at + row,
                CHANNEL_ARPEGGIO,
                CellPatch {
                    parameter: Some(chord.steps),
                    ..CellPatch::default()
                },
            )?;
        }
        Ok(())
    };
    match arpeggio {
        Arpeggio::None => Ok(()),
        Arpeggio::Whisper | Arpeggio::Rising => {
            let base: usize = if arpeggio == Arpeggio::Whisper { 8 } else { 22 };
            for step in 0_usize..8 {
                strike(score, 2 * step, low_u8_usize(base + 2 * step))?;
            }
            cycle(score, ROWS_PER_BAR)
        }
        Arpeggio::Quarters => {
            for row in (0..ROWS_PER_BAR).step_by(4) {
                strike(score, row, 34)?;
            }
            cycle(score, ROWS_PER_BAR)
        }
        Arpeggio::Eighths => {
            for row in (0..ROWS_PER_BAR).step_by(2) {
                let vol = if row % 4 == 0 { 34 } else { 24 };
                strike(score, row, vol)?;
            }
            cycle(score, ROWS_PER_BAR)
        }
        Arpeggio::Last => {
            strike(score, 0, 34)?;
            cycle(score, 12)
        }
    }
}

fn write_pad(score: &mut Score, at: usize, chord: Chord, pad: Pad) -> Result<(), String> {
    let note = note_byte(chord.pad)?;
    let play = |score: &mut Score, vol: u8| {
        score.put(
            at,
            CHANNEL_PAD,
            CellPatch {
                note: Some(note),
                instrument: Some(INST_PAD),
                volume: Some(set_volume(vol)),
                ..CellPatch::default()
            },
        )
    };
    let release = |score: &mut Score, row: usize| {
        score.put(
            at + row,
            CHANNEL_PAD,
            CellPatch {
                note: Some(KEY_OFF_NOTE),
                ..CellPatch::default()
            },
        )
    };
    match pad {
        Pad::None => Ok(()),
        Pad::Soft | Pad::Full => {
            play(score, if pad == Pad::Soft { 26 } else { 34 })?;
            release(score, 14)
        }
        Pad::Last => {
            play(score, 30)?;
            release(score, 6)
        }
    }
}

fn write_melody(score: &mut Score, from: usize) -> Result<(), String> {
    let mut row = from;
    let mut sounding = false;
    for (index, steps) in MELODY.iter().enumerate() {
        let start = row;
        for &step in *steps {
            match step {
                Step::Rest(rows) => {
                    if sounding {
                        score.put(
                            row,
                            CHANNEL_LEAD,
                            CellPatch {
                                note: Some(KEY_OFF_NOTE),
                                ..CellPatch::default()
                            },
                        )?;
                    }
                    sounding = false;
                    row += rows;
                }
                Step::Note(name, rows) | Step::Slide(name, rows) => {
                    let is_slide = match step {
                        Step::Slide(_, _) => true,
                        Step::Note(_, _) | Step::Rest(_) => false,
                    };
                    let patch = if is_slide {
                        CellPatch {
                            note: Some(note_byte(name)?),
                            effect: Some(Effect::TonePorta.as_u8()),
                            parameter: Some(SLIDE),
                            ..CellPatch::default()
                        }
                    } else {
                        CellPatch {
                            note: Some(note_byte(name)?),
                            instrument: Some(INST_LEAD),
                            ..CellPatch::default()
                        }
                    };
                    score.put(row, CHANNEL_LEAD, patch)?;
                    if rows >= VIBRATO_FROM_ROWS {
                        for offset in VIBRATO_AFTER_ROWS..rows {
                            score.put(
                                row + offset,
                                CHANNEL_LEAD,
                                CellPatch {
                                    effect: Some(Effect::Vibrato.as_u8()),
                                    parameter: Some(if offset == VIBRATO_AFTER_ROWS {
                                        VIBRATO
                                    } else {
                                        0
                                    }),
                                    ..CellPatch::default()
                                },
                            )?;
                        }
                    }
                    sounding = true;
                    row += rows;
                }
            }
        }
        if row - start != ROWS_PER_BAR {
            return Err(format!(
                "bar {} of the melody holds {} rows",
                MELODY_FROM_BAR + index,
                row - start
            ));
        }
    }
    Ok(())
}

fn write_echo(score: &mut Score, from: usize) -> Result<(), String> {
    let mut right = false;
    for row in from..score.rows.saturating_sub(ECHO_ROWS) {
        let [note, instrument, _volume, effect, parameter] = score.cell(row, CHANNEL_LEAD)?;
        let mut echoed = CellPatch::default();
        if note != 0 {
            echoed.note = Some(note);
        }
        if instrument != 0 {
            echoed.instrument = Some(INST_ECHO);
        }
        if note != 0 && note != KEY_OFF_NOTE {
            echoed.volume = Some(set_pan(if right { 11 } else { 4 }));
            right = !right;
        }
        if effect != 0 || parameter != 0 {
            echoed.effect = Some(effect);
            echoed.parameter = Some(parameter);
        }
        if !echoed.is_empty() {
            score.put(row + ECHO_ROWS, CHANNEL_ECHO, echoed)?;
        }
    }
    Ok(())
}

// Quantize to 8/16-bit PCM levels (no -0) for exact XM round-trip.
fn quantized(frames: &[f64], steps: i32) -> Vec<f32> {
    let steps_f = f64::from(steps);
    frames
        .iter()
        .map(|&frame| {
            let level = round_i32(frame * steps_f).clamp(-steps, steps - 1);
            if level == 0 {
                0.0_f32
            } else {
                f64_to_f32(f64::from(level) / steps_f)
            }
        })
        .collect()
}

fn normalized(frames: &[f64], peak: f64) -> Vec<f64> {
    let largest = frames
        .iter()
        .fold(0.0_f64, |most, &frame| most.max(frame.abs()));
    frames
        .iter()
        .map(|&frame| (frame * peak) / largest)
        .collect()
}

fn additive(length: usize, partials: &[(u32, f64, f64)], highest: u32) -> Vec<f64> {
    let len_f = usize_to_f64(length);
    let denom = f64::from(highest + 1);
    (0..length)
        .map(|frame| {
            let frame_f = usize_to_f64(frame);
            partials
                .iter()
                .fold(0.0_f64, |sum, &(harmonic, amplitude, phase)| {
                    let h = f64::from(harmonic);
                    let x = (PI * h) / denom;
                    let sigma = x.sin() / x;
                    sum + amplitude * sigma * (2.0 * PI * ((h * frame_f) / len_f + phase)).cos()
                })
        })
        .collect()
}

fn pulse(length: usize, duty: f64) -> Vec<f64> {
    let highest = u32::try_from(length / 2 - 1).unwrap_or(15);
    let partials: Vec<(u32, f64, f64)> = (1..=highest)
        .map(|harmonic| {
            let h = f64::from(harmonic);
            (
                harmonic,
                (2.0 / (PI * h)) * (PI * h * duty).sin(),
                -(h * duty) / 2.0,
            )
        })
        .collect();
    additive(length, &partials, highest)
}

fn rounded_saw(length: usize) -> Vec<f64> {
    const HIGHEST: u32 = 20;
    let partials: Vec<(u32, f64, f64)> = (1..=HIGHEST)
        .map(|harmonic| (harmonic, 1.0 / f64::from(harmonic).powf(1.15), 0.25))
        .collect();
    additive(length, &partials, HIGHEST)
}

fn open_fifth() -> Vec<f64> {
    let mut partials = Vec::with_capacity(12);
    for &(cycles, level, phase) in &[(2_u32, 1.0_f64, 0.0_f64), (3, 0.62, 0.31), (4, 0.45, 0.67)] {
        for harmonic in [1_u32, 3, 5, 7] {
            let h = f64::from(harmonic);
            partials.push((cycles * harmonic, level / (h * h), phase * h));
        }
    }
    additive(64, &partials, 31)
}

fn noise(seed: u32, length: usize) -> Vec<f64> {
    let mut draw = split_mix32(seed);
    (0..length).map(|_| draw() * 2.0 - 1.0).collect()
}

fn falling_sine(length: usize, rate: f64, from: f64, to: f64, tau: f64) -> Vec<f64> {
    let mut frames = Vec::with_capacity(length);
    let mut phase = 0.0_f64;
    for frame in 0..length {
        let freq = to + (from - to) * ((-usize_to_f64(frame) / rate) / tau).exp();
        phase += (2.0 * PI * freq) / rate;
        frames.push(phase.sin());
    }
    frames
}

fn high_passed(frames: &[f64], rate: f64, cutoff: f64) -> Vec<f64> {
    let keep = 1.0 / (1.0 + (2.0 * PI * cutoff) / rate);
    let mut filtered = Vec::with_capacity(frames.len());
    let mut previous_in = 0.0_f64;
    let mut previous_out = 0.0_f64;
    for &frame in frames {
        previous_out = keep * (previous_out + frame - previous_in);
        previous_in = frame;
        filtered.push(previous_out);
    }
    filtered
}

fn decaying(frames: &[f64], rate: f64, tau: f64) -> Vec<f64> {
    frames
        .iter()
        .enumerate()
        .map(|(index, &frame)| frame * ((-usize_to_f64(index) / rate) / tau).exp())
        .collect()
}

fn mixed(signals: &[(&[f64], f64)]) -> Result<Vec<f64>, String> {
    let length = signals.first().map_or(0, |(frames, _)| frames.len());
    if signals.iter().any(|(frames, _)| frames.len() != length) {
        return Err(String::from("signals of different lengths are mixed"));
    }
    let mut out = Vec::with_capacity(length);
    for index in 0..length {
        let sum = signals.iter().fold(0.0_f64, |acc, &(frames, level)| {
            acc + level * frames.get(index).copied().unwrap_or(0.0)
        });
        out.push(sum);
    }
    Ok(out)
}

fn tail_faded(frames: &[f64], rate: f64, seconds: f64) -> Vec<f64> {
    let fade = f64::from(round_i32(seconds * rate));
    let len = frames.len();
    frames
        .iter()
        .enumerate()
        .map(|(index, &frame)| {
            let rem = usize_to_f64(len.saturating_sub(1).saturating_sub(index));
            frame * (rem / fade).min(1.0)
        })
        .collect()
}

fn kick(rate: f64) -> Result<Vec<f64>, String> {
    let length = usize::try_from(round_i32(0.24 * rate)).unwrap_or(0);
    let attack = 0.0015 * rate;
    let body: Vec<f64> = decaying(&falling_sine(length, rate, 150.0, 45.0, 0.032), rate, 0.075)
        .into_iter()
        .enumerate()
        .map(|(index, frame)| frame * (usize_to_f64(index) / attack).min(1.0))
        .collect();
    let click = decaying(&noise(0x6b69_636b, length), rate, 0.0012);
    let sum = mixed(&[(&body, 1.0), (&click, 0.35)])?;
    Ok(normalized(&tail_faded(&sum, rate, 0.02), 0.94))
}

fn snare(rate: f64) -> Result<Vec<f64>, String> {
    let length = usize::try_from(round_i32(0.22 * rate)).unwrap_or(0);
    let body = decaying(&falling_sine(length, rate, 225.0, 175.0, 0.02), rate, 0.045);
    let hiss = decaying(
        &high_passed(&noise(0x736e_6172, length), rate, 1200.0),
        rate,
        0.085,
    );
    let sum = mixed(&[(&body, 0.55), (&hiss, 0.75)])?;
    Ok(normalized(&tail_faded(&sum, rate, 0.015), 0.92))
}

fn hat(rate: f64) -> Vec<f64> {
    let length = usize::try_from(round_i32(0.05 * rate)).unwrap_or(0);
    let hiss = high_passed(
        &high_passed(&noise(0x6861_7421, length), rate, 7000.0),
        rate,
        7000.0,
    );
    normalized(
        &tail_faded(&decaying(&hiss, rate, 0.018), rate, 0.008),
        0.85,
    )
}

fn demo_sample(
    data: Vec<f32>,
    loops: bool,
    volume: f64,
    panning: u8,
    relative_note: i8,
    finetune: i8,
) -> Result<Sample, String> {
    let loop_ = if loops {
        let len = u32::try_from(data.len())
            .map_err(|_| String::from("demo sample length exceeds u32"))?;
        sample_loop(LoopKind::Forward, 0, len)?
    } else {
        sample_loop(LoopKind::None, 0, 0)?
    };
    let vol = SampleVolume::new(volume).map_err(|e| e.to_string())?;
    Sample::new(SampleParts {
        name: Box::from(""),
        data: data.into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_,
        volume: vol,
        panning: Some(panning),
        tuning: Tuning::Relative {
            relative_note,
            finetune,
        },
    })
    .map_err(|e| e.to_string())
}

fn demo_instrument(
    name: &str,
    sample: Sample,
    volume_envelope: Option<Envelope>,
) -> Result<Instrument, String> {
    Instrument::new(InstrumentParts {
        name: Box::from(name),
        samples: vec![sample].into_boxed_slice(),
        keymap: [0; KEYMAP_NOTES],
        volume_envelope,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    })
    .map_err(|e| e.to_string())
}

fn build_instruments() -> Result<Vec<Instrument>, String> {
    let c4_rate = f64::from(MIDDLE_C_RATE);
    let octave_i8 = i8::try_from(OCTAVE).unwrap_or(12);
    let pulse_wave = quantized(&normalized(&pulse(32, 0.25), 0.7), STEPS_8);
    let lead_envelope = envelope_of(
        &[(0, 40), (2, 64), (8, 52), (20, 46), (32, 0)],
        Some(3),
        None,
    )?;

    let kick_inst = demo_instrument(
        "kick",
        demo_sample(quantized(&kick(c4_rate)?, STEPS_16), false, 64.0, 128, 0, 0)?,
        None,
    )?;
    let snare_inst = demo_instrument(
        "snare",
        demo_sample(
            quantized(&snare(2.0 * c4_rate)?, STEPS_8),
            false,
            60.0,
            136,
            octave_i8,
            0,
        )?,
        None,
    )?;
    let hat_inst = demo_instrument(
        "hat",
        demo_sample(
            quantized(&hat(4.0 * c4_rate), STEPS_8),
            false,
            40.0,
            168,
            2 * octave_i8,
            0,
        )?,
        None,
    )?;
    let bass_inst = demo_instrument(
        "bass",
        demo_sample(
            quantized(&normalized(&rounded_saw(64), 0.9), STEPS_16),
            true,
            30.0,
            128,
            octave_i8,
            CYCLE_FINETUNE,
        )?,
        Some(envelope_of(
            &[(0, 64), (4, 56), (16, 48), (24, 0)],
            Some(2),
            None,
        )?),
    )?;
    let arp_inst = demo_instrument(
        "arpeggio",
        demo_sample(
            quantized(&normalized(&pulse(32, 0.5), 0.6), STEPS_8),
            true,
            64.0,
            160,
            0,
            CYCLE_FINETUNE,
        )?,
        Some(envelope_of(
            &[(0, 64), (6, 44), (18, 24), (42, 0)],
            None,
            None,
        )?),
    )?;
    let pad_inst = demo_instrument(
        "pad",
        demo_sample(
            quantized(&normalized(&open_fifth(), 0.9), STEPS_16),
            true,
            28.0,
            100,
            0,
            CYCLE_FINETUNE,
        )?,
        Some(envelope_of(
            &[(0, 12), (20, 56), (48, 48), (100, 0)],
            Some(2),
            None,
        )?),
    )?;
    let lead_inst = demo_instrument(
        "lead",
        demo_sample(pulse_wave.clone(), true, 64.0, 128, 0, CYCLE_FINETUNE)?,
        Some(lead_envelope.clone()),
    )?;
    let echo_inst = demo_instrument(
        "echo",
        demo_sample(pulse_wave, true, 28.0, 128, 0, CYCLE_FINETUNE)?,
        Some(lead_envelope),
    )?;
    let credit_inst = empty_xm_instrument(CREDIT_NAME)?;

    Ok(vec![
        kick_inst,
        snare_inst,
        hat_inst,
        bass_inst,
        arp_inst,
        pad_inst,
        lead_inst,
        echo_inst,
        credit_inst,
    ])
}

/// # Errors
/// Fails if score assembly or [`Module::new`] validation fails.
pub fn demo_song() -> Result<Module, String> {
    let mut score = Score::new(ARRANGEMENT.len() * ROWS_PER_BAR);
    for (index, bar_spec) in ARRANGEMENT.iter().enumerate() {
        let at = index * ROWS_PER_BAR;
        let voicing = chord_of(bar_spec.chord);
        write_drums(&mut score, at, bar_spec.drums)?;
        write_bass(&mut score, at, voicing, bar_spec.bass)?;
        write_arpeggio(&mut score, at, voicing, bar_spec.arpeggio)?;
        write_pad(&mut score, at, voicing, bar_spec.pad)?;
    }
    write_melody(&mut score, MELODY_FROM_BAR * ROWS_PER_BAR)?;
    write_echo(&mut score, ECHO_FROM_BAR * ROWS_PER_BAR)?;

    let patterns = score.patterns(&PATTERN_BARS)?;
    let instruments = build_instruments()?;
    let order_vec: Vec<u8> = (0..patterns.len()).map(low_u8_usize).collect();
    let orders = NonEmptyVec::try_from_vec(order_vec).map_err(|e| e.to_string())?;
    let channels = ChannelCount::new(CHANNELS_U8).map_err(|e| e.to_string())?;
    let default_speed =
        NonZeroU8::new(SPEED).ok_or_else(|| String::from("demo speed must be non-zero"))?;
    let default_tempo = Tempo::new(TEMPO).map_err(|e| e.to_string())?;
    let global_volume = GlobalVolume::new(64).map_err(|e| e.to_string())?;
    let amplification = Amplification::new(1.0).map_err(|e| e.to_string())?;

    Module::new(ModuleParts {
        format: ModuleFormat::Xm,
        rules: fast_tracker_rules(FrequencyModel::Linear),
        title: Box::from(TITLE),
        tracker: Box::from(PRODUCT_NAME),
        channels,
        channel_pans: None,
        orders,
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: patterns.into_boxed_slice(),
        instruments: instruments.into_boxed_slice(),
        default_speed,
        default_tempo,
        global_volume,
        amplification,
    })
    .map_err(|e| e.to_string())
}

/// Verified XM `0x0104` bytes matching `web/public/demo.xm`.
///
/// # Errors
/// Fails if building or round-trip verifying the XM fails.
pub fn demo_xm_bytes() -> Result<Vec<u8>, String> {
    write_xm(&demo_song()?)
}
