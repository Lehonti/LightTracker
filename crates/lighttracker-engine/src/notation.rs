use alloc::boxed::Box;
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

use crate::formats::far::commands::{far_byte_of, far_volume_of, slide_to_volume_of};
use crate::formats::mtm::commands::mtm_nibble_of;
use crate::formats::protracker::commands::mod_file_command_of;
use crate::formats::s3m::commands::letter_of;
use crate::formats::six69::commands::{six69_byte_of, six69_letter_of, six69_volume_of};
use crate::formats::stm::commands::stm_letter_of;
use crate::formats::ult::commands::{UltCommand, UltExtended, UltSpecial, ult_nibble_of};
use crate::model::formats::ModuleFormat;
use crate::model::rule_axes::CommandsSet;
use crate::model::song::{CELL_BYTES, CellField, KEY_OFF_NOTE, Module, NOTE_NAMES};
#[cfg(any(test, feature = "test-api"))]
use crate::model::song_views::FormatCellWords;
use crate::model::song_views::{BYTE_WORD_TABLE_LEN, CellWords, EFFECT_WORD_TABLE_LEN};
use crate::tables::effect_codes::{
    Effect, St3Extended, VolumeCommand, unplayed_letter_code, volume_command_of,
};

const VOLUME_COMMAND_CHARS: [char; 16] = [
    '\0', '\0', '\0', '\0', '\0', '\0', '-', '+', 'd', 'u', 's', 'v', 'p', 'l', 'r', 'm',
];
const FILE_OCTAVES_BELOW: u8 = 2;

#[must_use]
fn note_name(note: u8) -> Box<str> {
    if note == 0 {
        return Box::from("...");
    }
    if note == KEY_OFF_NOTE {
        return Box::from("==.");
    }
    let semitones = note - 1;
    let name = NOTE_NAMES
        .get(usize::from(semitones % 12))
        .copied()
        .unwrap_or("??");
    let octave = semitones / 12;
    format!("{name}{octave}").into_boxed_str()
}

fn note_in_file_octaves(note: u8) -> Box<str> {
    if note == 0 || note >= KEY_OFF_NOTE {
        return note_name(note);
    }
    let semitones = note - 1;
    let raw_octave = semitones / 12;
    if raw_octave < FILE_OCTAVES_BELOW {
        return note_name(note);
    }
    let name = NOTE_NAMES
        .get(usize::from(semitones % 12))
        .copied()
        .unwrap_or("??");
    let octave = raw_octave - FILE_OCTAVES_BELOW;
    format!("{name}{octave}").into_boxed_str()
}

fn hex2(value: u8) -> Box<str> {
    format!("{value:02X}").into_boxed_str()
}

// IT special notes: 0xFD = fade, 0xFE = cut, 0xFF = off.
fn impulse_note(byte: u8) -> Box<str> {
    match byte {
        0 => Box::from("..."),
        1..=120 => {
            let semitones = byte - 1;
            let name = NOTE_NAMES
                .get(usize::from(semitones % 12))
                .copied()
                .unwrap_or("??");
            format!("{name}{}", semitones / 12).into_boxed_str()
        }
        0xfd => Box::from("~~~"),
        0xfe => Box::from("^^^"),
        0xff => Box::from("==="),
        _ => Box::from("???"),
    }
}

// Stored as raw IT volume byte + 1 (0 = empty).
fn impulse_volume(byte: u8) -> Box<str> {
    let Some(raw) = byte.checked_sub(1) else {
        return Box::from("...");
    };
    let (letter, base) = match raw {
        0..=64 => ('v', 0),
        65..=74 => ('a', 65),
        75..=84 => ('b', 75),
        85..=94 => ('c', 85),
        95..=104 => ('d', 95),
        105..=114 => ('e', 105),
        115..=124 => ('f', 115),
        128..=192 => ('p', 128),
        193..=202 => ('g', 193),
        203..=212 => ('h', 203),
        _ => return Box::from("???"),
    };
    format!("{letter}{:02}", raw - base).into_boxed_str()
}

fn impulse_effect(effect: u8, parameter: u8) -> Box<str> {
    match effect {
        0 if parameter == 0 => Box::from("..."),
        0 => format!(".{parameter:02X}").into_boxed_str(),
        1..=26 => format!("{}{parameter:02X}", char::from(b'A' + effect - 1)).into_boxed_str(),
        _ => format!("?{parameter:02X}").into_boxed_str(),
    }
}

fn scream_tracker_instrument(byte: u8) -> Box<str> {
    if byte <= 99 {
        format!("{byte:02}").into_boxed_str()
    } else {
        let lead = char::from(b'A' + (byte / 10 - 10));
        let rem = byte % 10;
        format!("{lead}{rem}").into_boxed_str()
    }
}

fn scream_tracker_volume(byte: u8) -> Box<str> {
    if volume_command_of(byte, CommandsSet::Extended) == Some(VolumeCommand::SetVolume) {
        let level = byte - VolumeCommand::SetVolume.as_u8();
        format!("{level:02}").into_boxed_str()
    } else {
        volume_text(byte)
    }
}

#[must_use]
fn volume_text(value: u8) -> Box<str> {
    if value == 0 {
        return Box::from("..");
    }
    if value < 96 {
        return hex2(value);
    }
    let prefix = VOLUME_COMMAND_CHARS
        .get(usize::from(value >> 4))
        .copied()
        .unwrap_or('?');
    format!("{prefix}{:X}", value & 15).into_boxed_str()
}

#[must_use]
fn effect_text(effect: u8, parameter: u8) -> Box<str> {
    if effect == 0 && parameter == 0 {
        return Box::from("...");
    }
    if effect == Effect::ParameterOnly.as_u8() {
        return format!(".{parameter:02X}").into_boxed_str();
    }
    if effect < 16 {
        format!("{effect:X}{parameter:02X}").into_boxed_str()
    } else {
        let ch = char::from_u32(55 + u32::from(effect)).unwrap_or('?');
        format!("{ch}{parameter:02X}").into_boxed_str()
    }
}

fn level_of_16(volume: u8, volume_of_level: fn(u8) -> u8) -> Option<u8> {
    if volume_command_of(volume, CommandsSet::Extended) != Some(VolumeCommand::SetVolume) {
        return None;
    }
    let target = volume - VolumeCommand::SetVolume.as_u8();
    (0_u8..16_u8).find(|&each| volume_of_level(each) == target)
}

fn far_volume_word(volume: u8) -> Box<str> {
    if let Some(level) = level_of_16(volume, |each| far_volume_of(each + 1)) {
        return format!("{level:02}").into_boxed_str();
    }
    if let Some(slide) =
        (0_u8..16_u8).find(|&x| volume == VolumeCommand::SetVolume.as_u8() + slide_to_volume_of(x))
    {
        return format!("A{slide:X}").into_boxed_str();
    }
    volume_text(volume)
}

fn ult_effect_word(effect: u8, parameter: u8) -> Box<str> {
    if effect == Effect::ExitLoop.as_u8() {
        return format!(
            "{:X}{:02X}",
            UltCommand::Special.as_u8(),
            UltSpecial::KEY_OFF
        )
        .into_boxed_str();
    }
    if effect == Effect::ExtendedSt3.as_u8() && parameter == 0x9f {
        return format!(
            "{:X}{:02X}",
            UltCommand::Special.as_u8(),
            UltSpecial::BACKWARD
        )
        .into_boxed_str();
    }
    if effect == Effect::ExtendedSt3.as_u8() && (parameter >> 4) == St3Extended::TickDelay.as_u8() {
        let p = (UltExtended::TICK_DELAY << 4) | (parameter & 0x0f);
        return format!("{:X}{p:02X}", UltCommand::Extended.as_u8()).into_boxed_str();
    }
    let nibble = if effect == 0 && parameter == 0 {
        None
    } else {
        ult_nibble_of(effect)
    };
    let Some(cmd) = nibble else {
        return effect_text(effect, parameter);
    };
    let shown = if effect == Effect::RetrigFromNote.as_u8() {
        (UltExtended::RETRIG << 4) | (parameter & 0x0f)
    } else {
        parameter
    };
    format!("{:X}{shown:02X}", cmd.as_u8()).into_boxed_str()
}

fn note_word(format: ModuleFormat, byte: u8) -> Box<str> {
    match format {
        ModuleFormat::Xm | ModuleFormat::Mtm | ModuleFormat::Ult => note_name(byte),
        ModuleFormat::S3m => {
            if byte == KEY_OFF_NOTE {
                Box::from("^^.")
            } else {
                note_name(byte)
            }
        }
        ModuleFormat::Stm => {
            if byte == KEY_OFF_NOTE {
                Box::from("^^.")
            } else {
                note_in_file_octaves(byte)
            }
        }
        ModuleFormat::Six69 | ModuleFormat::Far | ModuleFormat::Mod => note_in_file_octaves(byte),
        ModuleFormat::It => impulse_note(byte),
    }
}

fn instrument_word(format: ModuleFormat, byte: u8) -> Box<str> {
    match format {
        ModuleFormat::Xm | ModuleFormat::Mtm | ModuleFormat::Ult | ModuleFormat::Mod => hex2(byte),
        ModuleFormat::S3m
        | ModuleFormat::Stm
        | ModuleFormat::Six69
        | ModuleFormat::Far
        | ModuleFormat::It => scream_tracker_instrument(byte),
    }
}

fn volume_word(format: ModuleFormat, byte: u8) -> Box<str> {
    match format {
        ModuleFormat::Xm | ModuleFormat::Mtm | ModuleFormat::Ult | ModuleFormat::Mod => {
            volume_text(byte)
        }
        ModuleFormat::S3m | ModuleFormat::Stm => scream_tracker_volume(byte),
        ModuleFormat::Six69 => match level_of_16(byte, six69_volume_of) {
            Some(level) => format!("{level:02}").into_boxed_str(),
            None => volume_text(byte),
        },
        ModuleFormat::Far => far_volume_word(byte),
        ModuleFormat::It => impulse_volume(byte),
    }
}

fn effect_word(format: ModuleFormat, effect: u8, parameter: u8) -> Box<str> {
    match format {
        ModuleFormat::Xm => effect_text(effect, parameter),
        ModuleFormat::S3m => match (letter_of(effect), unplayed_letter_code(effect)) {
            (Some(letter), _) => format!("{}{parameter:02X}", letter.as_char()).into_boxed_str(),
            (None, Some(code)) => {
                format!("{}{parameter:02X}", char::from(b'@' + code)).into_boxed_str()
            }
            (None, None) => effect_text(effect, parameter),
        },
        ModuleFormat::Mtm => {
            let nibble = if effect == 0 && parameter == 0 {
                None
            } else {
                mtm_nibble_of(effect)
            };
            match nibble {
                Some(cmd) => format!("{:X}{parameter:02X}", cmd.as_u8()).into_boxed_str(),
                None => effect_text(effect, parameter),
            }
        }
        ModuleFormat::Stm => match stm_letter_of(effect) {
            Some(letter) => format!("{}{parameter:02X}", letter.as_char()).into_boxed_str(),
            None => effect_text(effect, parameter),
        },
        ModuleFormat::Ult => ult_effect_word(effect, parameter),
        ModuleFormat::Six69 => {
            let cmd_byte = if effect == Effect::EndsLasting.as_u8() {
                Some(parameter)
            } else {
                six69_byte_of(effect, parameter)
            };
            match cmd_byte {
                Some(b) => format!("{}{:02X}", six69_letter_of(b), b & 15).into_boxed_str(),
                None => effect_text(effect, parameter),
            }
        }
        ModuleFormat::Far => match far_byte_of(effect, parameter) {
            Some(b) => format!("{:X}{:02X}", b >> 4, b & 15).into_boxed_str(),
            None => effect_text(effect, parameter),
        },
        ModuleFormat::Mod => {
            let stored = if effect == 0 && parameter == 0 {
                None
            } else {
                mod_file_command_of(effect, parameter)
            };
            match stored {
                Some(fc) => format!("{:X}{:02X}", fc.nibble.as_u8(), fc.parameter).into_boxed_str(),
                None => effect_text(effect, parameter),
            }
        }
        ModuleFormat::It => impulse_effect(effect, parameter),
    }
}

struct ByteColumns {
    notes: Box<[Box<str>]>,
    instruments: Box<[Box<str>]>,
    volumes: Box<[Box<str>]>,
}

fn build_byte_columns(style: ModuleFormat) -> ByteColumns {
    let mut notes = Vec::with_capacity(BYTE_WORD_TABLE_LEN);
    let mut instruments = Vec::with_capacity(BYTE_WORD_TABLE_LEN);
    let mut volumes = Vec::with_capacity(BYTE_WORD_TABLE_LEN);
    for byte in 0..=u8::MAX {
        notes.push(note_word(style, byte));
        instruments.push(instrument_word(style, byte));
        volumes.push(volume_word(style, byte));
    }
    ByteColumns {
        notes: notes.into_boxed_slice(),
        instruments: instruments.into_boxed_slice(),
        volumes: volumes.into_boxed_slice(),
    }
}

/// Builds [`CellWords`] for all 256 byte columns and the `(effect, parameter)` pairs used in `module`.
///
/// # Panics
/// Never panics (invariants of [`CellWords::new`] are satisfied by construction).
#[expect(
    clippy::panic,
    reason = "256-entry byte columns and ascending effect_keys starting with 0 satisfy CellWords::new"
)]
#[must_use]
pub fn cell_words(module: &Module) -> CellWords {
    let style = module.format();
    let cols = build_byte_columns(style);
    let mut seen = vec![false; EFFECT_WORD_TABLE_LEN];
    if let Some(zero) = seen.first_mut() {
        *zero = true;
    }
    let mut count = 1_usize;
    for pattern in module.patterns() {
        for cell in pattern.cells().chunks_exact(CELL_BYTES) {
            let eff = cell.get(CellField::Effect.offset()).copied().unwrap_or(0);
            let param = cell
                .get(CellField::Parameter.offset())
                .copied()
                .unwrap_or(0);
            let key = usize::from((u16::from(eff) << 8) | u16::from(param));
            if let Some(slot) = seen.get_mut(key)
                && !*slot
            {
                *slot = true;
                count = count.saturating_add(1);
            }
        }
    }

    let mut effect_keys = Vec::with_capacity(count);
    let mut effect_words = Vec::with_capacity(count);
    for key_u16 in 0..=u16::MAX {
        if seen.get(usize::from(key_u16)).copied().unwrap_or(false) {
            let eff = u8::try_from(key_u16 >> 8).unwrap_or(0);
            let param = u8::try_from(key_u16 & 0xff).unwrap_or(0);
            effect_keys.push(key_u16);
            effect_words.push(effect_word(style, eff, param));
        }
    }

    let Ok(words) = CellWords::new(
        cols.notes,
        cols.instruments,
        cols.volumes,
        effect_keys.into_boxed_slice(),
        effect_words.into_boxed_slice(),
    ) else {
        panic!("constructed CellWords satisfies invariants");
    };
    words
}

/// Builds full 256-entry and 65,536-entry [`FormatCellWords`] tables for `format`.
///
/// # Panics
/// Never panics (table lengths satisfy [`FormatCellWords::new`]).
#[cfg(any(test, feature = "test-api"))]
#[expect(
    clippy::panic,
    reason = "heap Vecs of exact lengths 256 and 65,536 satisfy FormatCellWords::new"
)]
#[must_use]
pub fn format_cell_words(format: ModuleFormat) -> FormatCellWords {
    let style = format;
    let cols = build_byte_columns(style);
    let mut effects = Vec::with_capacity(EFFECT_WORD_TABLE_LEN);
    for key_u16 in 0..=u16::MAX {
        let eff = u8::try_from(key_u16 >> 8).unwrap_or(0);
        let param = u8::try_from(key_u16 & 0xff).unwrap_or(0);
        effects.push(effect_word(style, eff, param));
    }
    let Ok(words) = FormatCellWords::new(
        cols.notes,
        cols.instruments,
        cols.volumes,
        effects.into_boxed_slice(),
    ) else {
        panic!("heap-allocated 256 and 65,536 slices satisfy FormatCellWords::new");
    };
    words
}
