use crate::model::rule_axes::PlayAs;
use crate::tables::effect_codes::Effect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum FarDigit {
    D1,
    D2,
    D3,
    D4,
    D5,
    D6,
    D7,
    D8,
    D9,
    B,
    C,
    D,
    E,
    F,
}

impl FarDigit {
    #[must_use]
    pub const fn nibble(self) -> u8 {
        match self {
            Self::D1 => 0x1,
            Self::D2 => 0x2,
            Self::D3 => 0x3,
            Self::D4 => 0x4,
            Self::D5 => 0x5,
            Self::D6 => 0x6,
            Self::D7 => 0x7,
            Self::D8 => 0x8,
            Self::D9 => 0x9,
            Self::B => 0xb,
            Self::C => 0xc,
            Self::D => 0xd,
            Self::E => 0xe,
            Self::F => 0xf,
        }
    }

    #[must_use]
    pub const fn from_nibble(nibble: u8) -> Option<Self> {
        match nibble {
            0x1 => Some(Self::D1),
            0x2 => Some(Self::D2),
            0x3 => Some(Self::D3),
            0x4 => Some(Self::D4),
            0x5 => Some(Self::D5),
            0x6 => Some(Self::D6),
            0x7 => Some(Self::D7),
            0x8 => Some(Self::D8),
            0x9 => Some(Self::D9),
            0xb => Some(Self::B),
            0xc => Some(Self::C),
            0xd => Some(Self::D),
            0xe => Some(Self::E),
            0xf => Some(Self::F),
            _ => None,
        }
    }

    #[must_use]
    pub const fn effect(self) -> Effect {
        match self {
            Self::D1 => Effect::PortaUpWithFine,
            Self::D2 => Effect::PortaDownWithFine,
            Self::D3 => Effect::FarNotePort,
            Self::D4 => Effect::FarRetrig,
            Self::D5 => Effect::Vibrato,
            Self::D6 => Effect::FarVibratoSpeed,
            Self::D7 => Effect::FarVolumeSlideUp,
            Self::D8 => Effect::VolumeSlideWithFine,
            Self::D9 => Effect::FarSustainedVibrato,
            Self::B => Effect::ExtendedSt3,
            Self::C => Effect::DelayAsRetrig,
            Self::D | Self::E => Effect::FarFineTempo,
            Self::F => Effect::SetSpeed,
        }
    }

    // Cx -> EDx note-offset/delay; Dx/Ex fine tempo keeps the raw effect byte.
    #[must_use]
    pub const fn parameter(self, x: u8) -> u8 {
        let low = x & 0x0f;
        match self {
            Self::D1 | Self::D2 => 0xf0 | low,
            Self::B => 0x80 | low,
            Self::C | Self::D => 0xd0 | low,
            Self::E => 0xe0 | low,
            Self::D3
            | Self::D4
            | Self::D5
            | Self::D6
            | Self::D7
            | Self::D8
            | Self::D9
            | Self::F => low,
        }
    }
}

const FAR_DIGITS: [FarDigit; 14] = [
    FarDigit::D1,
    FarDigit::D2,
    FarDigit::D3,
    FarDigit::D4,
    FarDigit::D5,
    FarDigit::D6,
    FarDigit::D7,
    FarDigit::D8,
    FarDigit::D9,
    FarDigit::B,
    FarDigit::C,
    FarDigit::D,
    FarDigit::E,
    FarDigit::F,
];

const SLIDE_TO_VOLUME: u8 = 0xa;

#[must_use]
pub(crate) const fn slide_to_volume_of(x: u8) -> u8 {
    (x & 0x0f) * 4 + 4
}

#[must_use]
pub(crate) fn far_volume_of(volume: u8) -> u8 {
    let scaled = (u16::from(volume.saturating_sub(1)) * 64) / 15;
    u8::try_from(scaled).unwrap_or(64).min(64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FarEffect {
    Command { effect: Effect, parameter: u8 },
    Volume(u8),
    None,
    NotPlayed,
}

// Unplayed FAR global functions (0x03 fulfill loop, 0x04 old tempo mode).
const FULFILL_LOOP: u8 = 0x03;
const OLD_TEMPO: u8 = 0x04;

// OpenMPT Load_far.cpp ignores nibble 0 and Cx..=Ex unwarned, and maps 3x to TonePorta(4x).
#[must_use]
pub(super) const fn far_effect_of_with(byte: u8, play_as: PlayAs) -> FarEffect {
    let high = byte >> 4;
    let x = byte & 0x0f;
    if matches!(play_as, PlayAs::Openmpt) {
        if high == 0 || matches!(high, 0xc..=0xe) {
            return FarEffect::None;
        }
        if high == 0x3 {
            return FarEffect::Command {
                effect: Effect::TonePorta,
                parameter: x << 2,
            };
        }
    } else if high == 0 {
        return match byte {
            FULFILL_LOOP | OLD_TEMPO => FarEffect::NotPlayed,
            _ => FarEffect::None,
        };
    }
    if high == SLIDE_TO_VOLUME {
        return FarEffect::Volume(slide_to_volume_of(x));
    }
    match FarDigit::from_nibble(high) {
        Some(digit) => FarEffect::Command {
            effect: digit.effect(),
            parameter: digit.parameter(x),
        },
        None => FarEffect::NotPlayed,
    }
}

#[must_use]
pub(crate) const fn far_byte_of(effect: u8, parameter: u8) -> Option<u8> {
    let mut rest: &[FarDigit] = &FAR_DIGITS;
    while let Some((&digit, tail)) = rest.split_first() {
        if digit.effect().as_u8() == effect {
            let mut x = 0_u8;
            while x < 16 {
                if digit.parameter(x) == parameter {
                    return Some((digit.nibble() << 4) | x);
                }
                x += 1;
            }
        }
        rest = tail;
    }
    None
}
