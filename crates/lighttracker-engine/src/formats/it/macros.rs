use alloc::vec::Vec;

use crate::formats::it::header::{HEADER_BYTES, ItHeader, SPECIAL_MESSAGE};
use crate::model::impulse::{FilterMacro, ImpulseMacros};

// IT 2.14 introduced resonant filter and Zxx MIDI macros.
const FIRST_FILTER_VERSION: u16 = 0x0214;
const FLAG_MIDI_PITCH_CONTROLLER: u16 = 0x0040;
const FLAG_MIDI_CONFIGURATION: u16 = 0x0080;
const SPECIAL_EDIT_HISTORY: u16 = 0x0002;
const SPECIAL_MIDI_CONFIGURATION: u16 = 0x0008;
const HISTORY_ENTRY_BYTES: usize = 8;
const MACRO_BYTES: usize = 32;
const GLOBAL_MACROS: usize = 9;
const PARAMETERED_MACROS: usize = 16;
const FIXED_MACROS: usize = 128;
const CONFIGURATION_BYTES: usize =
    (GLOBAL_MACROS + PARAMETERED_MACROS + FIXED_MACROS) * MACRO_BYTES;
// Internal SFx/Zxx prefix: F0 F0 <code> <val>.
const INTERNAL: u8 = 0xf0;
const CUTOFF: u8 = 0x00;
const RESONANCE: u8 = 0x01;
const FILTER_MODE: u8 = 0x02;
const PLUGIN_DRY_WET: u8 = 0x03;
const FIRST_FIXED: u8 = 0x80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct UnplayedMacros {
    // Bit x for SFx.
    parametered: u16,
    // Bit x % 64 of word x / 64 for Z(0x80 + x).
    fixed: [u64; 2],
}

impl UnplayedMacros {
    const NONE: Self = Self {
        parametered: 0,
        fixed: [0; 2],
    };

    pub(super) fn reached_by(&self, parameter: u8, chosen: u16) -> bool {
        match parameter.checked_sub(FIRST_FIXED) {
            None => self.parametered & chosen != 0,
            Some(slot) => self
                .fixed
                .get(usize::from(slot / 64))
                .is_some_and(|word| (word >> (slot % 64)) & 1 != 0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileMacros {
    pub(super) macros: ImpulseMacros,
    pub(super) unplayed: UnplayedMacros,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plays {
    Nothing,
    Filter(FilterMacro),
    Unplayed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Byte {
    Value(u8),
    Parameter,
}

pub(super) fn read_macros(bytes: &[u8], header: &ItHeader) -> FileMacros {
    if header.created_with < FIRST_FILTER_VERSION {
        return FileMacros {
            macros: ImpulseMacros::NONE,
            unplayed: UnplayedMacros::NONE,
        };
    }
    let embedded = header.flags & FLAG_MIDI_CONFIGURATION != 0
        || header.special & SPECIAL_MIDI_CONFIGURATION != 0;
    match embedded.then(|| configuration(bytes, header)).flatten() {
        Some(configuration) => configured(configuration),
        None => FileMacros {
            macros: ImpulseMacros::default(),
            unplayed: UnplayedMacros::NONE,
        },
    }
}

// Skips edit history and UNMO3 leftovers to reach the 4896-byte macro block (libopenmpt Load_it.cpp).
fn configuration<'a>(bytes: &'a [u8], header: &ItHeader) -> Option<&'a [u8]> {
    let first_part = first_part(header);
    let mut at = HEADER_BYTES
        + header.orders.len()
        + 4 * (header.instruments.len() + header.samples.len() + header.patterns.len());
    let unmo3 = possibly_unmo3(header);
    // UNMO3 < 2.4.0.1 leaves zeroed instrument pointers in sample-only files.
    let reserved = 4 * header.samples.len();
    if unmo3
        && header.instruments.is_empty()
        && reserved > 0
        && at + reserved + 2 <= first_part
        && bytes
            .get(at..at + reserved)
            .is_some_and(|words| words.iter().all(|&byte| byte == 0))
    {
        at += reserved;
    }
    let count = bytes
        .get(at..at + 2)
        .and_then(|word| <[u8; 2]>::try_from(word).ok())
        .map(|word| usize::from(u16::from_le_bytes(word)));
    if header.special & SPECIAL_EDIT_HISTORY != 0 {
        // Some trackers set SPECIAL_EDIT_HISTORY without writing a history block.
        let end = at + 2 + count.unwrap_or(0) * HISTORY_ENTRY_BYTES;
        if count.is_some() && end <= bytes.len() && end <= first_part {
            at = end;
        }
    } else if unmo3 && header.special <= 1 && count == Some(0) {
        at += 2;
    }
    bytes.get(at..at + CONFIGURATION_BYTES)
}

fn first_part(header: &ItHeader) -> usize {
    let pointed = header
        .instruments
        .iter()
        .chain(&header.samples)
        .chain(&header.patterns)
        .copied()
        .filter(|&at| at > 0);
    let message = (header.special & SPECIAL_MESSAGE != 0).then_some(header.message_offset);
    pointed
        .chain(message)
        .min()
        .map_or(usize::MAX, |at| usize::try_from(at).unwrap_or(usize::MAX))
}

// libopenmpt UNMO3 heuristic.
fn possibly_unmo3(header: &ItHeader) -> bool {
    header.compatible_with == FIRST_FILTER_VERSION
        && matches!(header.created_with, FIRST_FILTER_VERSION | 0)
        && header.highlights == [0, 0]
        && header.pitch_wheel_depth == 0
        && header.reserved == 0
        && header.flags & (FLAG_MIDI_PITCH_CONTROLLER | FLAG_MIDI_CONFIGURATION) == 0
}

fn configured(configuration: &[u8]) -> FileMacros {
    let mut macros = ImpulseMacros::NONE;
    let mut unplayed = UnplayedMacros::NONE;
    let texts = configuration.chunks_exact(MACRO_BYTES).skip(GLOBAL_MACROS);
    for (slot, text) in texts.clone().take(PARAMETERED_MACROS).enumerate() {
        match plays(text, Byte::Parameter) {
            Plays::Nothing => {}
            Plays::Filter(found) => {
                if let Some(entry) = macros.parametered.get_mut(slot) {
                    *entry = Some(found);
                }
            }
            Plays::Unplayed => unplayed.parametered |= 1 << slot,
        }
    }
    for (slot, text) in texts
        .skip(PARAMETERED_MACROS)
        .take(FIXED_MACROS)
        .enumerate()
    {
        let parameter = u8::try_from(slot).map_or(u8::MAX, |slot| FIRST_FIXED | slot);
        match plays(text, Byte::Value(parameter)) {
            Plays::Nothing => {}
            Plays::Filter(found) => {
                if let Some(entry) = macros.fixed.get_mut(slot) {
                    *entry = Some(found);
                }
            }
            Plays::Unplayed => {
                if let Some(word) = unplayed.fixed.get_mut(slot / 64) {
                    *word |= 1 << (slot % 64);
                }
            }
        }
    }
    FileMacros { macros, unplayed }
}

// Mirrors libopenmpt ParseMIDIMacro / SendMIDIData (31-byte NUL-capped hex + z).
fn plays(text: &[u8], parameter: Byte) -> Plays {
    let length = text
        .iter()
        .take(MACRO_BYTES - 1)
        .position(|&byte| byte == 0)
        .unwrap_or(MACRO_BYTES - 1);
    let mut message = Vec::new();
    let mut half: Option<u8> = None;
    for &character in text.iter().take(length) {
        let digit = match character {
            b'0'..=b'9' => Some(character - b'0'),
            b'A'..=b'F' => Some(character - b'A' + 10),
            _ => None,
        };
        if let Some(digit) = digit {
            match half.take() {
                Some(high) => message.push(Byte::Value((high << 4) | digit)),
                None => half = Some(digit),
            }
            continue;
        }
        match character {
            b'z' => {
                if let Some(high) = half.take() {
                    message.push(Byte::Value(high));
                }
                message.push(parameter);
            }
            b'a' | b'b' | b'c' | b'h' | b'm' | b'n' | b'o' | b'p' | b's' | b'u' | b'v' | b'x'
            | b'y' => return Plays::Unplayed,
            _ => {}
        }
    }
    if let Some(high) = half {
        message.push(Byte::Value(high));
    }
    match message.as_slice() {
        [] => Plays::Nothing,
        [
            Byte::Value(INTERNAL),
            Byte::Value(INTERNAL),
            Byte::Value(code),
            value,
        ] => internal(*code, *value),
        // Truncated internal macro terminates with 0xF7 (ignored).
        [Byte::Value(INTERNAL), Byte::Value(INTERNAL), Byte::Value(_)] => Plays::Nothing,
        _ => Plays::Unplayed,
    }
}

fn internal(code: u8, value: Byte) -> Plays {
    match (code, value) {
        (CUTOFF, Byte::Parameter) => Plays::Filter(FilterMacro::Cutoff(None)),
        (RESONANCE, Byte::Parameter) => Plays::Filter(FilterMacro::Resonance(None)),
        (CUTOFF, Byte::Value(own @ 0..=0x7f)) => Plays::Filter(FilterMacro::Cutoff(Some(own))),
        (RESONANCE, Byte::Value(own @ 0..=0x7f)) => {
            Plays::Filter(FilterMacro::Resonance(Some(own)))
        }
        (FILTER_MODE, Byte::Parameter | Byte::Value(0x10..=0x1f))
        | (PLUGIN_DRY_WET | 0x80..=0xff, _) => Plays::Unplayed,
        _ => Plays::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> [u8; MACRO_BYTES] {
        let mut bytes = [0_u8; MACRO_BYTES];
        for (slot, &byte) in bytes.iter_mut().zip(text.as_bytes()) {
            *slot = byte;
        }
        bytes
    }

    #[test]
    fn a_macro_plays_a_filter_setting_from_z_or_its_own_value_and_nothing_else() {
        let z = Byte::Parameter;
        for (macro_text, expected) in [
            ("F0F000z", Plays::Filter(FilterMacro::Cutoff(None))),
            ("F0 F0 01 z", Plays::Filter(FilterMacro::Resonance(None))),
            (
                "F0F00140",
                Plays::Filter(FilterMacro::Resonance(Some(0x40))),
            ),
            ("F0F0007F", Plays::Filter(FilterMacro::Cutoff(Some(0x7f)))),
            ("F0F00080", Plays::Nothing),
            ("F0F0020z", Plays::Unplayed),
            ("F0F00210", Plays::Unplayed),
            ("F0F00200", Plays::Nothing),
            ("F0F003z", Plays::Unplayed),
            ("F0F080z", Plays::Unplayed),
            ("F0F104z", Plays::Unplayed),
            ("Bc z", Plays::Unplayed),
            ("9c n v", Plays::Unplayed),
            ("F0F000z F0F001z", Plays::Unplayed),
            ("F0F004z", Plays::Nothing),
            ("", Plays::Nothing),
            ("   ", Plays::Nothing),
        ] {
            assert_eq!(plays(&text(macro_text), z), expected, "{macro_text}");
        }
        // Fixed macro z >= 0x80 is out of filter range 0..=0x7f.
        assert_eq!(plays(&text("F0F000z"), Byte::Value(0x85)), Plays::Nothing);
        let mut cut = text("F0F000");
        for (slot, &byte) in cut.iter_mut().skip(7).zip(b"40") {
            *slot = byte;
        }
        assert_eq!(
            plays(&cut, z),
            Plays::Nothing,
            "the text ends at the NUL before 40"
        );
        let long = text("                         F0F000z");
        assert_eq!(
            plays(&long, z),
            Plays::Nothing,
            "the 32nd byte, z, is cut off"
        );
        assert_eq!(
            plays(&text("                        F0F000z"), z),
            Plays::Filter(FilterMacro::Cutoff(None))
        );
    }

    #[test]
    fn a_zxx_reaches_an_unplayed_fixed_macro_or_one_its_channel_may_have_chosen() {
        let mut unplayed = UnplayedMacros::NONE;
        unplayed.parametered = 1 << 2;
        unplayed.fixed = [1 << 5, 1 << 1];
        assert!(unplayed.reached_by(0x10, (1 << 2) | 1));
        assert!(!unplayed.reached_by(0x10, 1));
        assert!(unplayed.reached_by(0x85, 0));
        assert!(unplayed.reached_by(0xc1, 0));
        assert!(!unplayed.reached_by(0x86, 0xffff));
    }
}
