use lighttracker_engine::{Effect, Extended, speed_of_tempo_byte, tempo_of_tempo_byte};

pub const S3M_LETTERS: [char; 21] = [
    'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'O', 'Q', 'R', 'S', 'T', 'U', 'V',
    'W', 'X',
];

pub const STM_LETTERS: [char; 10] = ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J'];

pub const STM_PLAYS_WITHOUT_PARAMETER: [char; 3] = ['B', 'C', 'I'];

pub const STM_TRACKER_NAMES: [&str; 4] = ["!Scream!", "BMOD2STM", "WUZAMOD!", "SWavePro"];

pub const SIX69_LETTERS: [char; 8] = ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H'];

/// End lasting commands.
pub const SIX69_UNNAMED_LETTERS: [char; 8] = ['I', 'J', 'K', 'L', 'M', 'N', 'O', 'P'];

pub const SIX69_COMMAND_NONE: u8 = 0xff;

pub const FAR_DIGITS: [char; 14] = [
    '1', '2', '3', '4', '5', '6', '7', '8', '9', 'B', 'C', 'D', 'E', 'F',
];

pub const FAR_SLIDE_TO_VOLUME: u8 = 0x0a;

pub const MOD_SIGNATURES: [&str; 2] = ["M.K.", "M!K!"];

/// Amiga hard stereo (`L R R L`: 64/192 of 256 scaled to `0..=255`).
pub const MOD_CHANNEL_PANS: [f64; 4] = [
    (64.0 * 255.0) / 256.0,
    (192.0 * 255.0) / 256.0,
    (192.0 * 255.0) / 256.0,
    (64.0 * 255.0) / 256.0,
];

pub const MOD_AMPLIFICATION: f64 = 1.28;

pub const LED_FILTER_SUB_COMMAND: u8 = 0x0;

const FINETUNE_SIGN: u8 = 0x08;

pub mod protracker_cmd {
    pub const ARPEGGIO: u8 = 0x0;
    pub const PORTA_UP: u8 = 0x1;
    pub const PORTA_DOWN: u8 = 0x2;
    pub const TONE_PORTA: u8 = 0x3;
    pub const VIBRATO: u8 = 0x4;
    pub const TONE_PORTA_VOLUME_SLIDE: u8 = 0x5;
    pub const VIBRATO_VOLUME_SLIDE: u8 = 0x6;
    pub const TREMOLO: u8 = 0x7;
    pub const SET_PAN: u8 = 0x8;
    pub const SAMPLE_OFFSET: u8 = 0x9;
    pub const VOLUME_SLIDE: u8 = 0xa;
    pub const JUMP: u8 = 0xb;
    pub const SET_VOLUME: u8 = 0xc;
    pub const PATTERN_BREAK: u8 = 0xd;
    pub const EXTENDED: u8 = 0xe;
    pub const SPEED_TEMPO: u8 = 0xf;
}

pub mod ult_cmd {
    pub const ARPEGGIO: u8 = 0x0;
    pub const PORTA_UP: u8 = 0x1;
    pub const PORTA_DOWN: u8 = 0x2;
    pub const TONE_PORTA: u8 = 0x3;
    pub const VIBRATO: u8 = 0x4;
    pub const SPECIAL: u8 = 0x5;
    pub const TREMOLO: u8 = 0x7;
    pub const SAMPLE_OFFSET: u8 = 0x9;
    pub const VOLUME_SLIDE: u8 = 0xa;
    pub const PAN: u8 = 0xb;
    pub const SET_VOLUME: u8 = 0xc;
    pub const PATTERN_BREAK: u8 = 0xd;
    pub const EXTENDED: u8 = 0xe;
    pub const SPEED_TEMPO: u8 = 0xf;

    pub const EXT_FINE_PORTA_UP: u8 = 0x1;
    pub const EXT_FINE_PORTA_DOWN: u8 = 0x2;
    pub const EXT_TICK_DELAY: u8 = 0x8;
    pub const EXT_RETRIG: u8 = 0x9;
    pub const EXT_FINE_VOLUME_UP: u8 = 0xa;
    pub const EXT_FINE_VOLUME_DOWN: u8 = 0xb;
    pub const EXT_CUT: u8 = 0xc;
    pub const EXT_DELAY: u8 = 0xd;

    pub const SPECIAL_BACKWARD: u8 = 0x2;
    pub const SPECIAL_KEY_OFF: u8 = 0xc;
}

/// `'A'..='Z'` -> `1..=26`; non-uppercase returns `0`.
#[must_use]
pub fn letter_code(letter: char) -> u8 {
    u8::try_from(letter)
        .ok()
        .filter(u8::is_ascii_uppercase)
        .map_or(0, |byte| byte - b'A' + 1)
}

#[must_use]
pub const fn s3m_command_of_letter(letter: char) -> Option<Effect> {
    match letter {
        'A' => Some(Effect::SetSpeed),
        'B' => Some(Effect::Jump),
        'C' => Some(Effect::PatternBreak),
        'D' => Some(Effect::VolumeSlideWithFine),
        'E' => Some(Effect::PortaDownWithFine),
        'F' => Some(Effect::PortaUpWithFine),
        'G' => Some(Effect::TonePorta),
        'H' => Some(Effect::Vibrato),
        'I' => Some(Effect::Tremor),
        'J' => Some(Effect::ArpeggioWithMemory),
        'K' => Some(Effect::VibratoVolumeSlideWithFine),
        'L' => Some(Effect::TonePortaVolumeSlideWithFine),
        'O' => Some(Effect::SampleOffset),
        'Q' => Some(Effect::RetrigFromNote),
        'R' => Some(Effect::Tremolo),
        'S' => Some(Effect::ExtendedSt3),
        'T' => Some(Effect::SetTempo),
        'U' => Some(Effect::FineVibrato),
        'V' => Some(Effect::GlobalVolume),
        'W' => Some(Effect::GlobalVolumeSlideWithFine),
        'X' => Some(Effect::SetPanTo80),
        _ => None,
    }
}

/// 1-based (`1..=26`).
#[must_use]
pub fn s3m_command_of_code(code: u8) -> Option<Effect> {
    if (1..=26).contains(&code) {
        s3m_command_of_letter(char::from(b'A' + code - 1))
    } else {
        None
    }
}

#[must_use]
pub const fn s3m_letter_of(effect_byte: u8) -> Option<char> {
    match Effect::from_byte(effect_byte) {
        Some(Effect::SetSpeed) => Some('A'),
        Some(Effect::Jump) => Some('B'),
        Some(Effect::PatternBreak) => Some('C'),
        Some(Effect::VolumeSlideWithFine) => Some('D'),
        Some(Effect::PortaDownWithFine) => Some('E'),
        Some(Effect::PortaUpWithFine) => Some('F'),
        Some(Effect::TonePorta) => Some('G'),
        Some(Effect::Vibrato) => Some('H'),
        Some(Effect::Tremor) => Some('I'),
        Some(Effect::ArpeggioWithMemory) => Some('J'),
        Some(Effect::VibratoVolumeSlideWithFine) => Some('K'),
        Some(Effect::TonePortaVolumeSlideWithFine) => Some('L'),
        Some(Effect::SampleOffset) => Some('O'),
        Some(Effect::RetrigFromNote) => Some('Q'),
        Some(Effect::Tremolo) => Some('R'),
        Some(Effect::ExtendedSt3) => Some('S'),
        Some(Effect::SetTempo) => Some('T'),
        Some(Effect::FineVibrato) => Some('U'),
        Some(Effect::GlobalVolume) => Some('V'),
        Some(Effect::GlobalVolumeSlideWithFine) => Some('W'),
        Some(Effect::SetPanTo80) => Some('X'),
        _ => None,
    }
}

#[must_use]
pub const fn stm_command_of_letter(letter: char) -> Option<Effect> {
    match letter {
        'A' => Some(Effect::TempoByte),
        'B' => Some(Effect::JumpAtPatternEnd),
        'C' => Some(Effect::PatternBreak),
        'D' => Some(Effect::VolumeSlideWithFine),
        'E' => Some(Effect::PortaDownWithFine),
        'F' => Some(Effect::PortaUpWithFine),
        'G' => Some(Effect::TonePorta),
        'H' => Some(Effect::Vibrato),
        'I' => Some(Effect::Tremor),
        'J' => Some(Effect::ArpeggioByNote),
        _ => None,
    }
}

#[must_use]
pub const fn stm_letter_of(effect_byte: u8) -> Option<char> {
    match Effect::from_byte(effect_byte) {
        Some(Effect::TempoByte) => Some('A'),
        Some(Effect::JumpAtPatternEnd) => Some('B'),
        Some(Effect::PatternBreak) => Some('C'),
        Some(Effect::VolumeSlideWithFine) => Some('D'),
        Some(Effect::PortaDownWithFine) => Some('E'),
        Some(Effect::PortaUpWithFine) => Some('F'),
        Some(Effect::TonePorta) => Some('G'),
        Some(Effect::Vibrato) => Some('H'),
        Some(Effect::Tremor) => Some('I'),
        Some(Effect::ArpeggioByNote) => Some('J'),
        _ => None,
    }
}

/// 1-based (`1..=10` -> `'A'..='J'`).
#[must_use]
pub fn stm_letter_of_code(code: u8) -> Option<char> {
    if (1..=10).contains(&code) {
        Some(char::from(b'A' + code - 1))
    } else {
        None
    }
}

/// `0x00..=0xFE`; high nibble `>= 8` yields `(Effect::EndsLasting, byte)`.
#[must_use]
pub const fn six69_command_of_byte(byte: u8) -> (Effect, u8) {
    let param = byte & 0x0f;
    match byte >> 4 {
        0 => (Effect::FrequencySlideUp, param),
        1 => (Effect::FrequencySlideDown, param),
        2 => (Effect::FrequencyPorta, param),
        3 => (Effect::FrequencyAdjust, param),
        4 => (Effect::FrequencyVibrato, param),
        5 => (Effect::SetSpeed, param),
        6 => (Effect::BalanceSlide, param),
        7 => (Effect::SlotRetrig, param),
        _ => (Effect::EndsLasting, byte),
    }
}

#[must_use]
pub const fn six69_byte_of(effect_byte: u8, parameter: u8) -> Option<u8> {
    let high = match Effect::from_byte(effect_byte) {
        Some(Effect::FrequencySlideUp) => 0_u8,
        Some(Effect::FrequencySlideDown) => 1,
        Some(Effect::FrequencyPorta) => 2,
        Some(Effect::FrequencyAdjust) => 3,
        Some(Effect::FrequencyVibrato) => 4,
        Some(Effect::SetSpeed) => 5,
        Some(Effect::BalanceSlide) => 6,
        Some(Effect::SlotRetrig) => 7,
        Some(Effect::EndsLasting) => {
            return if parameter < SIX69_COMMAND_NONE && (parameter >> 4) >= 8 {
                Some(parameter)
            } else {
                None
            };
        }
        _ => return None,
    };
    if parameter <= 15 {
        Some((high << 4) | parameter)
    } else {
        None
    }
}

/// High nibble -> `'A'..='P'`.
#[must_use]
pub fn six69_letter_of(byte: u8) -> char {
    let hi = byte >> 4;
    if hi < 16 { char::from(b'A' + hi) } else { '?' }
}

/// Nibble `0..=15` -> `0..=64`.
#[must_use]
pub fn six69_volume_of(nibble: u8) -> u8 {
    u8::try_from((u16::from(nibble & 15) * 64 + 8) / 15).unwrap_or(64)
}

#[must_use]
pub const fn far_byte_of(effect_byte: u8, parameter: u8) -> Option<u8> {
    let hi = parameter >> 4;
    let lo = parameter & 0x0f;
    match Effect::from_byte(effect_byte) {
        Some(Effect::PortaUpWithFine) if hi == 0x0f => Some(0x10 | lo),
        Some(Effect::PortaDownWithFine) if hi == 0x0f => Some(0x20 | lo),
        Some(Effect::FarNotePort) if parameter <= 15 => Some(0x30 | lo),
        Some(Effect::FarRetrig) if parameter <= 15 => Some(0x40 | lo),
        Some(Effect::Vibrato) if parameter <= 15 => Some(0x50 | lo),
        Some(Effect::FarVibratoSpeed) if parameter <= 15 => Some(0x60 | lo),
        Some(Effect::FarVolumeSlideUp) if parameter <= 15 => Some(0x70 | lo),
        Some(Effect::VolumeSlideWithFine) if parameter <= 15 => Some(0x80 | lo),
        Some(Effect::FarSustainedVibrato) if parameter <= 15 => Some(0x90 | lo),
        Some(Effect::ExtendedSt3) if hi == 0x08 => Some(0xb0 | lo),
        Some(Effect::DelayAsRetrig) if hi == 0x0d => Some(0xc0 | lo),
        Some(Effect::FarFineTempo) if hi == 0x0d => Some(0xd0 | lo),
        Some(Effect::FarFineTempo) if hi == 0x0e => Some(0xe0 | lo),
        Some(Effect::SetSpeed) if parameter <= 15 => Some(0xf0 | lo),
        _ => None,
    }
}

/// Nibble `0..=15` -> `4..=64`.
#[must_use]
pub const fn far_slide_to_volume_of(x: u8) -> u8 {
    (x & 15) * 4 + 4
}

/// Stored `1..=16` (clamped) -> `0..=64`.
#[must_use]
pub fn far_volume_of(volume: u8) -> u8 {
    let clamped = volume.clamp(1, 16);
    u8::try_from((u16::from(clamped - 1) * 64) / 15).unwrap_or(64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModDecoded {
    Played { effect: Effect, parameter: u8 },
    None,
    NotPlayed,
}

const fn is_mod_extended_sub(sub: u8) -> bool {
    matches!(
        sub,
        0x0 | 0x1 | 0x2 | 0x3 | 0x4 | 0x5 | 0x6 | 0x7 | 0x9 | 0xa | 0xb | 0xc | 0xd | 0xe | 0xf
    )
}

#[must_use]
pub const fn mod_command_of(nibble: u8, parameter: u8) -> ModDecoded {
    if nibble >= 16 {
        return ModDecoded::NotPlayed;
    }
    if nibble == protracker_cmd::ARPEGGIO && parameter == 0 {
        return ModDecoded::None;
    }
    if parameter == 0 {
        match nibble {
            protracker_cmd::PORTA_UP
            | protracker_cmd::PORTA_DOWN
            | protracker_cmd::VOLUME_SLIDE => return ModDecoded::None,
            protracker_cmd::TONE_PORTA_VOLUME_SLIDE => {
                return ModDecoded::Played {
                    effect: Effect::TonePorta,
                    parameter: 0,
                };
            }
            protracker_cmd::VIBRATO_VOLUME_SLIDE => {
                return ModDecoded::Played {
                    effect: Effect::Vibrato,
                    parameter: 0,
                };
            }
            _ => {}
        }
    }
    if nibble != protracker_cmd::EXTENDED {
        let eff = match nibble {
            protracker_cmd::ARPEGGIO => Some(Effect::Arpeggio),
            protracker_cmd::PORTA_UP => Some(Effect::PortaUp),
            protracker_cmd::PORTA_DOWN => Some(Effect::PortaDown),
            protracker_cmd::TONE_PORTA => Some(Effect::TonePorta),
            protracker_cmd::VIBRATO => Some(Effect::Vibrato),
            protracker_cmd::TONE_PORTA_VOLUME_SLIDE => Some(Effect::TonePortaVolSlide),
            protracker_cmd::VIBRATO_VOLUME_SLIDE => Some(Effect::VibratoVolSlide),
            protracker_cmd::TREMOLO => Some(Effect::Tremolo),
            protracker_cmd::SET_PAN => Some(Effect::SetPan),
            protracker_cmd::SAMPLE_OFFSET => Some(Effect::SampleOffset),
            protracker_cmd::VOLUME_SLIDE => Some(Effect::VolSlide),
            protracker_cmd::JUMP => Some(Effect::Jump),
            protracker_cmd::SET_VOLUME => Some(Effect::SetVolume),
            protracker_cmd::PATTERN_BREAK => Some(Effect::PatternBreak),
            protracker_cmd::SPEED_TEMPO => Some(Effect::SpeedTempo),
            _ => None,
        };
        return match eff {
            Some(effect) => ModDecoded::Played { effect, parameter },
            None => ModDecoded::NotPlayed,
        };
    }
    let sub = parameter >> 4;
    if !is_mod_extended_sub(sub) {
        return ModDecoded::NotPlayed;
    }
    if (sub == Extended::FineUp.as_u8() || sub == Extended::FineDown.as_u8())
        && (parameter & 0x0f) == 0
    {
        return ModDecoded::None;
    }
    let stored_param = if sub == Extended::Finetune.as_u8() {
        parameter ^ FINETUNE_SIGN
    } else {
        parameter
    };
    ModDecoded::Played {
        effect: Effect::Extended,
        parameter: stored_param,
    }
}

#[must_use]
pub const fn mod_file_command_of(effect_byte: u8, parameter: u8) -> Option<(u8, u8)> {
    let eff = Effect::from_byte(effect_byte);
    if matches!(eff, Some(Effect::Extended)) {
        let sub = parameter >> 4;
        if !is_mod_extended_sub(sub) {
            return None;
        }
        let stored_param = if sub == Extended::Finetune.as_u8() {
            parameter ^ FINETUNE_SIGN
        } else {
            parameter
        };
        return Some((protracker_cmd::EXTENDED, stored_param));
    }
    let nibble = match eff {
        Some(Effect::Arpeggio) => protracker_cmd::ARPEGGIO,
        Some(Effect::PortaUp) => protracker_cmd::PORTA_UP,
        Some(Effect::PortaDown) => protracker_cmd::PORTA_DOWN,
        Some(Effect::TonePorta) => protracker_cmd::TONE_PORTA,
        Some(Effect::Vibrato) => protracker_cmd::VIBRATO,
        Some(Effect::TonePortaVolSlide) => protracker_cmd::TONE_PORTA_VOLUME_SLIDE,
        Some(Effect::VibratoVolSlide) => protracker_cmd::VIBRATO_VOLUME_SLIDE,
        Some(Effect::Tremolo) => protracker_cmd::TREMOLO,
        Some(Effect::SetPan) => protracker_cmd::SET_PAN,
        Some(Effect::SampleOffset) => protracker_cmd::SAMPLE_OFFSET,
        Some(Effect::VolSlide) => protracker_cmd::VOLUME_SLIDE,
        Some(Effect::Jump) => protracker_cmd::JUMP,
        Some(Effect::SetVolume) => protracker_cmd::SET_VOLUME,
        Some(Effect::PatternBreak) => protracker_cmd::PATTERN_BREAK,
        Some(Effect::SpeedTempo) => protracker_cmd::SPEED_TEMPO,
        _ => return None,
    };
    Some((nibble, parameter))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MtmSpeedTempo {
    ProTracker,
    MultiTracker,
}

#[must_use]
pub const fn mtm_command_of(
    nibble: u8,
    parameter: u8,
    speed_tempo: MtmSpeedTempo,
) -> Option<Effect> {
    if nibble == protracker_cmd::SPEED_TEMPO {
        return Some(match speed_tempo {
            MtmSpeedTempo::ProTracker => Effect::SpeedTempo,
            MtmSpeedTempo::MultiTracker => Effect::SpeedTempoResetting,
        });
    }
    if nibble != protracker_cmd::EXTENDED {
        return match nibble {
            protracker_cmd::ARPEGGIO => Some(Effect::Arpeggio),
            protracker_cmd::PORTA_UP => Some(Effect::PortaUpWithFine),
            protracker_cmd::PORTA_DOWN => Some(Effect::PortaDownWithFine),
            protracker_cmd::TONE_PORTA => Some(Effect::TonePorta),
            protracker_cmd::VIBRATO => Some(Effect::VibratoHalfDepth),
            protracker_cmd::TONE_PORTA_VOLUME_SLIDE => {
                Some(Effect::TonePortaVolumeSlideFromFirstTick)
            }
            protracker_cmd::VIBRATO_VOLUME_SLIDE => Some(Effect::VibratoHalfDepthVolumeSlide),
            protracker_cmd::TREMOLO => Some(Effect::Tremolo),
            protracker_cmd::SAMPLE_OFFSET => Some(Effect::SampleOffset),
            protracker_cmd::VOLUME_SLIDE => Some(Effect::VolumeSlideWithFine),
            protracker_cmd::JUMP => Some(Effect::Jump),
            protracker_cmd::SET_VOLUME => Some(Effect::SetVolume),
            protracker_cmd::PATTERN_BREAK => Some(Effect::PatternBreak),
            _ => None,
        };
    }
    match parameter >> 4 {
        0x9 => Some(Effect::RetrigOnce),
        0xd => Some(Effect::DelayAsRetrig),
        0x1 | 0x2 | 0x5 | 0x8 | 0xa | 0xb | 0xc | 0xe => Some(Effect::Extended),
        _ => None,
    }
}

#[must_use]
pub const fn mtm_nibble_of(effect_byte: u8) -> Option<u8> {
    match Effect::from_byte(effect_byte) {
        Some(Effect::Arpeggio) => Some(protracker_cmd::ARPEGGIO),
        Some(Effect::PortaUpWithFine) => Some(protracker_cmd::PORTA_UP),
        Some(Effect::PortaDownWithFine) => Some(protracker_cmd::PORTA_DOWN),
        Some(Effect::TonePorta) => Some(protracker_cmd::TONE_PORTA),
        Some(Effect::VibratoHalfDepth) => Some(protracker_cmd::VIBRATO),
        Some(Effect::TonePortaVolumeSlideFromFirstTick) => {
            Some(protracker_cmd::TONE_PORTA_VOLUME_SLIDE)
        }
        Some(Effect::VibratoHalfDepthVolumeSlide) => Some(protracker_cmd::VIBRATO_VOLUME_SLIDE),
        Some(Effect::Tremolo) => Some(protracker_cmd::TREMOLO),
        Some(Effect::SampleOffset) => Some(protracker_cmd::SAMPLE_OFFSET),
        Some(Effect::VolumeSlideWithFine) => Some(protracker_cmd::VOLUME_SLIDE),
        Some(Effect::Jump) => Some(protracker_cmd::JUMP),
        Some(Effect::SetVolume) => Some(protracker_cmd::SET_VOLUME),
        Some(Effect::PatternBreak) => Some(protracker_cmd::PATTERN_BREAK),
        Some(Effect::Extended | Effect::RetrigOnce | Effect::DelayAsRetrig) => {
            Some(protracker_cmd::EXTENDED)
        }
        Some(Effect::SpeedTempo | Effect::SpeedTempoResetting) => Some(protracker_cmd::SPEED_TEMPO),
        _ => None,
    }
}

#[must_use]
pub const fn ult_nibble_of(effect_byte: u8) -> Option<u8> {
    match Effect::from_byte(effect_byte) {
        Some(Effect::Arpeggio) => Some(ult_cmd::ARPEGGIO),
        Some(Effect::PortaUpWithFine) => Some(ult_cmd::PORTA_UP),
        Some(Effect::PortaDownWithFine) => Some(ult_cmd::PORTA_DOWN),
        Some(Effect::TonePorta) => Some(ult_cmd::TONE_PORTA),
        Some(Effect::VibratoLeading) => Some(ult_cmd::VIBRATO),
        Some(Effect::ExitLoop) => Some(ult_cmd::SPECIAL),
        Some(Effect::TremoloAcrossNotes) => Some(ult_cmd::TREMOLO),
        Some(Effect::SampleOffset | Effect::SampleOffsetBy1024 | Effect::ReverseSampleOffset) => {
            Some(ult_cmd::SAMPLE_OFFSET)
        }
        Some(Effect::VolumeSlideWithFine | Effect::VibratoLeadingVolumeSlide) => {
            Some(ult_cmd::VOLUME_SLIDE)
        }
        Some(Effect::SetPan) => Some(ult_cmd::PAN),
        Some(Effect::SetVolumeOf256) => Some(ult_cmd::SET_VOLUME),
        Some(Effect::PatternBreak) => Some(ult_cmd::PATTERN_BREAK),
        Some(Effect::RetrigFromNote | Effect::ExtendedSt3 | Effect::Extended) => {
            Some(ult_cmd::EXTENDED)
        }
        Some(Effect::SetSpeed | Effect::SetTempo) => Some(ult_cmd::SPEED_TEMPO),
        _ => None,
    }
}

/// 4-bit pan `0..=15` -> `0.0..=255.0`.
#[must_use]
pub fn pan_of_nibble(nibble: u8) -> f64 {
    let pos = f64::from(((nibble & 15) << 4) + 8);
    (pos * 255.0) / 256.0
}

/// Even -> 192, odd -> 64 (scaled to `0..=255`).
#[must_use]
pub fn pan_of_stm_channel(channel: usize) -> f64 {
    let pos = if (channel & 1) == 0 { 192.0 } else { 64.0 };
    (pos * 255.0) / 256.0
}

/// ULT v1/v2 alternating pan: even -> 64, odd -> 192 (scaled to `0..=255`).
#[must_use]
pub fn alternate_ult_pan_of(channel: usize) -> f64 {
    let pos = if (channel & 1) == 0 { 64.0 } else { 192.0 };
    (pos * 255.0) / 256.0
}

#[must_use]
pub fn tempo_from_byte(byte: u8) -> (u8, f64) {
    (speed_of_tempo_byte(byte).get(), tempo_of_tempo_byte(byte))
}
