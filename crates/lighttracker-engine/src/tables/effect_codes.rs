use crate::math::{floor, trunc};
use crate::model::rule_axes::CommandsSet;
use core::num::NonZeroU8;

const LAST_FAST_TRACKER_CODE: u8 = 35;
pub const PAN64_FIRST: u8 = 0xa0;
pub const PAN64_LAST: u8 = 0xe0;
pub(crate) const COMPOSER_669_SLIDE_HERTZ: u32 = 80;
pub(crate) const COMPOSER_669_VIBRATO_HERTZ: u32 = 668;
pub const COMPOSER_669_BALANCE_STEP: f64 = 1.0 / 16.0;

const ST2_TEMPO_FACTORS: [u8; 16] = [140, 50, 25, 15, 10, 7, 6, 4, 3, 3, 2, 2, 2, 2, 1, 1];
const ST2_MIXING_RATE: i32 = 23_863;
const TEMPO_STEPS: u16 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Effect {
    Arpeggio = 0,
    PortaUp = 1,
    PortaDown = 2,
    TonePorta = 3,
    Vibrato = 4,
    TonePortaVolSlide = 5,
    VibratoVolSlide = 6,
    Tremolo = 7,
    SetPan = 8,
    SampleOffset = 9,
    VolSlide = 10,
    Jump = 11,
    SetVolume = 12,
    PatternBreak = 13,
    Extended = 14,
    SpeedTempo = 15,
    GlobalVolume = 16,
    GlobalVolSlide = 17,
    KeyOff = 20,
    EnvelopePosition = 21,
    PanSlide = 25,
    MultiRetrig = 27,
    Tremor = 29,
    ExtraFine = 33,
    SetSpeed = 36,
    SetTempo = 37,
    VolumeSlideWithFine = 38,
    PortaDownWithFine = 39,
    PortaUpWithFine = 40,
    ArpeggioWithMemory = 41,
    VibratoVolumeSlideWithFine = 42,
    TonePortaVolumeSlideWithFine = 43,
    RetrigFromNote = 44,
    FineVibrato = 45,
    GlobalVolumeSlideWithFine = 46,
    SetPanTo80 = 47,
    ExtendedSt3 = 48,
    VibratoHalfDepth = 49,
    TonePortaVolumeSlideFromFirstTick = 50,
    VibratoHalfDepthVolumeSlide = 51,
    RetrigOnce = 52,
    DelayAsRetrig = 53,
    SpeedTempoResetting = 54,
    TempoByte = 55,
    JumpAtPatternEnd = 56,
    ArpeggioByNote = 57,
    VibratoLeading = 58,
    VibratoLeadingVolumeSlide = 59,
    TremoloAcrossNotes = 60,
    SetVolumeOf256 = 61,
    SampleOffsetBy1024 = 62,
    ExitLoop = 63,
    FrequencySlideUp = 64,
    FrequencySlideDown = 65,
    FrequencyPorta = 66,
    FrequencyAdjust = 67,
    FrequencyVibrato = 68,
    BalanceSlide = 69,
    SlotRetrig = 70,
    EndsLasting = 71,
    FarRetrig = 72,
    FarVibratoSpeed = 73,
    FarVolumeSlideUp = 74,
    FarSustainedVibrato = 75,
    ReverseSampleOffset = 76,
    /// Parameter without command; no-op except updating shared effect memory.
    ParameterOnly = 77,
    /// FAR `3x`: slides to target note in `x` eighths of a second (`0` = 1) across rows.
    FarNotePort = 78,
    /// FAR fine tempo (`Dx` slower, `Ex` faster by `x` ticks/sec; `D0`/`E0` reset); parameter is raw effect byte.
    FarFineTempo = 79,
}

impl Effect {
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Arpeggio => 0,
            Self::PortaUp => 1,
            Self::PortaDown => 2,
            Self::TonePorta => 3,
            Self::Vibrato => 4,
            Self::TonePortaVolSlide => 5,
            Self::VibratoVolSlide => 6,
            Self::Tremolo => 7,
            Self::SetPan => 8,
            Self::SampleOffset => 9,
            Self::VolSlide => 10,
            Self::Jump => 11,
            Self::SetVolume => 12,
            Self::PatternBreak => 13,
            Self::Extended => 14,
            Self::SpeedTempo => 15,
            Self::GlobalVolume => 16,
            Self::GlobalVolSlide => 17,
            Self::KeyOff => 20,
            Self::EnvelopePosition => 21,
            Self::PanSlide => 25,
            Self::MultiRetrig => 27,
            Self::Tremor => 29,
            Self::ExtraFine => 33,
            Self::SetSpeed => 36,
            Self::SetTempo => 37,
            Self::VolumeSlideWithFine => 38,
            Self::PortaDownWithFine => 39,
            Self::PortaUpWithFine => 40,
            Self::ArpeggioWithMemory => 41,
            Self::VibratoVolumeSlideWithFine => 42,
            Self::TonePortaVolumeSlideWithFine => 43,
            Self::RetrigFromNote => 44,
            Self::FineVibrato => 45,
            Self::GlobalVolumeSlideWithFine => 46,
            Self::SetPanTo80 => 47,
            Self::ExtendedSt3 => 48,
            Self::VibratoHalfDepth => 49,
            Self::TonePortaVolumeSlideFromFirstTick => 50,
            Self::VibratoHalfDepthVolumeSlide => 51,
            Self::RetrigOnce => 52,
            Self::DelayAsRetrig => 53,
            Self::SpeedTempoResetting => 54,
            Self::TempoByte => 55,
            Self::JumpAtPatternEnd => 56,
            Self::ArpeggioByNote => 57,
            Self::VibratoLeading => 58,
            Self::VibratoLeadingVolumeSlide => 59,
            Self::TremoloAcrossNotes => 60,
            Self::SetVolumeOf256 => 61,
            Self::SampleOffsetBy1024 => 62,
            Self::ExitLoop => 63,
            Self::FrequencySlideUp => 64,
            Self::FrequencySlideDown => 65,
            Self::FrequencyPorta => 66,
            Self::FrequencyAdjust => 67,
            Self::FrequencyVibrato => 68,
            Self::BalanceSlide => 69,
            Self::SlotRetrig => 70,
            Self::EndsLasting => 71,
            Self::FarRetrig => 72,
            Self::FarVibratoSpeed => 73,
            Self::FarVolumeSlideUp => 74,
            Self::FarSustainedVibrato => 75,
            Self::ReverseSampleOffset => 76,
            Self::ParameterOnly => 77,
            Self::FarNotePort => 78,
            Self::FarFineTempo => 79,
        }
    }

    #[must_use]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Arpeggio),
            1 => Some(Self::PortaUp),
            2 => Some(Self::PortaDown),
            3 => Some(Self::TonePorta),
            4 => Some(Self::Vibrato),
            5 => Some(Self::TonePortaVolSlide),
            6 => Some(Self::VibratoVolSlide),
            7 => Some(Self::Tremolo),
            8 => Some(Self::SetPan),
            9 => Some(Self::SampleOffset),
            10 => Some(Self::VolSlide),
            11 => Some(Self::Jump),
            12 => Some(Self::SetVolume),
            13 => Some(Self::PatternBreak),
            14 => Some(Self::Extended),
            15 => Some(Self::SpeedTempo),
            16 => Some(Self::GlobalVolume),
            17 => Some(Self::GlobalVolSlide),
            20 => Some(Self::KeyOff),
            21 => Some(Self::EnvelopePosition),
            25 => Some(Self::PanSlide),
            27 => Some(Self::MultiRetrig),
            29 => Some(Self::Tremor),
            33 => Some(Self::ExtraFine),
            36 => Some(Self::SetSpeed),
            37 => Some(Self::SetTempo),
            38 => Some(Self::VolumeSlideWithFine),
            39 => Some(Self::PortaDownWithFine),
            40 => Some(Self::PortaUpWithFine),
            41 => Some(Self::ArpeggioWithMemory),
            42 => Some(Self::VibratoVolumeSlideWithFine),
            43 => Some(Self::TonePortaVolumeSlideWithFine),
            44 => Some(Self::RetrigFromNote),
            45 => Some(Self::FineVibrato),
            46 => Some(Self::GlobalVolumeSlideWithFine),
            47 => Some(Self::SetPanTo80),
            48 => Some(Self::ExtendedSt3),
            49 => Some(Self::VibratoHalfDepth),
            50 => Some(Self::TonePortaVolumeSlideFromFirstTick),
            51 => Some(Self::VibratoHalfDepthVolumeSlide),
            52 => Some(Self::RetrigOnce),
            53 => Some(Self::DelayAsRetrig),
            54 => Some(Self::SpeedTempoResetting),
            55 => Some(Self::TempoByte),
            56 => Some(Self::JumpAtPatternEnd),
            57 => Some(Self::ArpeggioByNote),
            58 => Some(Self::VibratoLeading),
            59 => Some(Self::VibratoLeadingVolumeSlide),
            60 => Some(Self::TremoloAcrossNotes),
            61 => Some(Self::SetVolumeOf256),
            62 => Some(Self::SampleOffsetBy1024),
            63 => Some(Self::ExitLoop),
            64 => Some(Self::FrequencySlideUp),
            65 => Some(Self::FrequencySlideDown),
            66 => Some(Self::FrequencyPorta),
            67 => Some(Self::FrequencyAdjust),
            68 => Some(Self::FrequencyVibrato),
            69 => Some(Self::BalanceSlide),
            70 => Some(Self::SlotRetrig),
            71 => Some(Self::EndsLasting),
            72 => Some(Self::FarRetrig),
            73 => Some(Self::FarVibratoSpeed),
            74 => Some(Self::FarVolumeSlideUp),
            75 => Some(Self::FarSustainedVibrato),
            76 => Some(Self::ReverseSampleOffset),
            77 => Some(Self::ParameterOnly),
            78 => Some(Self::FarNotePort),
            79 => Some(Self::FarFineTempo),
            _ => None,
        }
    }
}

/// Base for unplayed S3M letters (`0x80 + 1..=26` for `A`..`Z`); kept for notation, plays as [`Effect::ParameterOnly`].
pub const UNPLAYED_LETTER_BASE: u8 = 0x80;

#[must_use]
pub(crate) const fn unplayed_letter_code(byte: u8) -> Option<u8> {
    match byte.checked_sub(UNPLAYED_LETTER_BASE) {
        Some(code @ 1..=26) => Some(code),
        Some(_) | None => None,
    }
}

#[must_use]
pub const fn effect_of(byte: u8, commands: CommandsSet) -> Option<Effect> {
    match commands {
        CommandsSet::Draft | CommandsSet::FastTracker => {
            if byte <= LAST_FAST_TRACKER_CODE {
                Effect::from_byte(byte)
            } else {
                None
            }
        }
        CommandsSet::Extended => match unplayed_letter_code(byte) {
            Some(_) => Some(Effect::ParameterOnly),
            None => Effect::from_byte(byte),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Extended {
    FineUp = 1,
    FineDown = 2,
    Glissando = 3,
    VibratoWave = 4,
    Finetune = 5,
    Loop = 6,
    TremoloWave = 7,
    Pan = 8,
    Retrig = 9,
    FineVolUp = 10,
    FineVolDown = 11,
    Cut = 12,
    Delay = 13,
    PatternDelay = 14,
    /// ProTracker `EFx`.
    InvertLoop = 15,
}

impl Extended {
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::FineUp => 1,
            Self::FineDown => 2,
            Self::Glissando => 3,
            Self::VibratoWave => 4,
            Self::Finetune => 5,
            Self::Loop => 6,
            Self::TremoloWave => 7,
            Self::Pan => 8,
            Self::Retrig => 9,
            Self::FineVolUp => 10,
            Self::FineVolDown => 11,
            Self::Cut => 12,
            Self::Delay => 13,
            Self::PatternDelay => 14,
            Self::InvertLoop => 15,
        }
    }
}

#[must_use]
pub const fn extended_of(nibble: u8) -> Option<Extended> {
    match nibble {
        1 => Some(Extended::FineUp),
        2 => Some(Extended::FineDown),
        3 => Some(Extended::Glissando),
        4 => Some(Extended::VibratoWave),
        5 => Some(Extended::Finetune),
        6 => Some(Extended::Loop),
        7 => Some(Extended::TremoloWave),
        8 => Some(Extended::Pan),
        9 => Some(Extended::Retrig),
        10 => Some(Extended::FineVolUp),
        11 => Some(Extended::FineVolDown),
        12 => Some(Extended::Cut),
        13 => Some(Extended::Delay),
        14 => Some(Extended::PatternDelay),
        15 => Some(Extended::InvertLoop),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum St3Extended {
    Glissando = 0x1,
    Finetune = 0x2,
    VibratoWave = 0x3,
    TremoloWave = 0x4,
    TickDelay = 0x6,
    Pan = 0x8,
    SoundControl = 0x9,
    HighOffset = 0xa,
    Loop = 0xb,
    Cut = 0xc,
    Delay = 0xd,
    PatternDelay = 0xe,
}

impl St3Extended {
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Glissando => 0x1,
            Self::Finetune => 0x2,
            Self::VibratoWave => 0x3,
            Self::TremoloWave => 0x4,
            Self::TickDelay => 0x6,
            Self::Pan => 0x8,
            Self::SoundControl => 0x9,
            Self::HighOffset => 0xa,
            Self::Loop => 0xb,
            Self::Cut => 0xc,
            Self::Delay => 0xd,
            Self::PatternDelay => 0xe,
        }
    }
}

#[must_use]
pub const fn st3_extended_of(nibble: u8) -> Option<St3Extended> {
    match nibble {
        0x1 => Some(St3Extended::Glissando),
        0x2 => Some(St3Extended::Finetune),
        0x3 => Some(St3Extended::VibratoWave),
        0x4 => Some(St3Extended::TremoloWave),
        0x6 => Some(St3Extended::TickDelay),
        0x8 => Some(St3Extended::Pan),
        0x9 => Some(St3Extended::SoundControl),
        0xa => Some(St3Extended::HighOffset),
        0xb => Some(St3Extended::Loop),
        0xc => Some(St3Extended::Cut),
        0xd => Some(St3Extended::Delay),
        0xe => Some(St3Extended::PatternDelay),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ExtraFine {
    Up = 1,
    Down = 2,
}

#[must_use]
pub const fn extra_fine_of(nibble: u8) -> Option<ExtraFine> {
    match nibble {
        1 => Some(ExtraFine::Up),
        2 => Some(ExtraFine::Down),
        _ => None,
    }
}

/// Volume-column codes, numbered by range-start byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum VolumeCommand {
    SetVolume = 0x10,
    SlideDown = 0x60,
    SlideUp = 0x70,
    FineDown = 0x80,
    FineUp = 0x90,
    VibratoSpeed = 0xa0,
    SetPan64 = 0xa8,
    VibratoDepth = 0xb0,
    SetPan = 0xc0,
    PanSlideLeft = 0xd0,
    PanSlideRight = 0xe0,
    TonePorta = 0xf0,
}

impl VolumeCommand {
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::SetVolume => 0x10,
            Self::SlideDown => 0x60,
            Self::SlideUp => 0x70,
            Self::FineDown => 0x80,
            Self::FineUp => 0x90,
            Self::VibratoSpeed => 0xa0,
            Self::SetPan64 => 0xa8,
            Self::VibratoDepth => 0xb0,
            Self::SetPan => 0xc0,
            Self::PanSlideLeft => 0xd0,
            Self::PanSlideRight => 0xe0,
            Self::TonePorta => 0xf0,
        }
    }
}

const fn volume_nibble_command(high_byte: u8) -> Option<VolumeCommand> {
    match high_byte {
        0x60 => Some(VolumeCommand::SlideDown),
        0x70 => Some(VolumeCommand::SlideUp),
        0x80 => Some(VolumeCommand::FineDown),
        0x90 => Some(VolumeCommand::FineUp),
        0xa0 => Some(VolumeCommand::VibratoSpeed),
        0xb0 => Some(VolumeCommand::VibratoDepth),
        0xc0 => Some(VolumeCommand::SetPan),
        0xd0 => Some(VolumeCommand::PanSlideLeft),
        0xe0 => Some(VolumeCommand::PanSlideRight),
        0xf0 => Some(VolumeCommand::TonePorta),
        _ => None,
    }
}

#[must_use]
pub const fn volume_command_of(byte: u8, commands: CommandsSet) -> Option<VolumeCommand> {
    if byte < 0x10 {
        return None;
    }
    if byte <= 0x50 {
        return Some(VolumeCommand::SetVolume);
    }
    match commands {
        CommandsSet::Draft => volume_nibble_command(byte & 0xf0),
        CommandsSet::FastTracker => volume_nibble_command(byte & 0xf0),
        CommandsSet::Extended => {
            if byte >= PAN64_FIRST && byte <= PAN64_LAST {
                return Some(VolumeCommand::SetPan64);
            }
            if byte > PAN64_LAST && byte < 0xf0 {
                return None;
            }
            volume_nibble_command(byte & 0xf0)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RetrigVolume {
    None = 0,
    Down1 = 1,
    Down2 = 2,
    Down4 = 3,
    Down8 = 4,
    Down16 = 5,
    TwoThirds = 6,
    Half = 7,
    Unchanged = 8,
    Up1 = 9,
    Up2 = 10,
    Up4 = 11,
    Up8 = 12,
    Up16 = 13,
    ThreeHalves = 14,
    Double = 15,
}

impl RetrigVolume {
    #[must_use]
    pub(crate) const fn from_nibble(nibble: u8) -> Option<Self> {
        match nibble {
            0 => Some(Self::None),
            1 => Some(Self::Down1),
            2 => Some(Self::Down2),
            3 => Some(Self::Down4),
            4 => Some(Self::Down8),
            5 => Some(Self::Down16),
            6 => Some(Self::TwoThirds),
            7 => Some(Self::Half),
            8 => Some(Self::Unchanged),
            9 => Some(Self::Up1),
            10 => Some(Self::Up2),
            11 => Some(Self::Up4),
            12 => Some(Self::Up8),
            13 => Some(Self::Up16),
            14 => Some(Self::ThreeHalves),
            15 => Some(Self::Double),
            _ => None,
        }
    }
}

#[must_use]
pub const fn speed_of_tempo_byte(byte: u8) -> NonZeroU8 {
    let raw = (byte >> 4) & 0x0f;
    match NonZeroU8::new(raw) {
        Some(nz) => nz,
        None => NonZeroU8::MIN,
    }
}

#[must_use]
pub fn tempo_of_tempo_byte(byte: u8) -> f64 {
    let high = usize::from((byte >> 4) & 0x0f);
    let factor = ST2_TEMPO_FACTORS.get(high).copied().unwrap_or(140);
    let divisor = 50_i32 - ((i32::from(factor) * i32::from(byte & 0x0f)) >> 4);
    let length = trunc(f64::from(ST2_MIXING_RATE) / f64::from(divisor));
    let frames_per_tick = if length > 0.0 {
        length
    } else {
        length + 65_536.0
    };
    let steps = f64::from(TEMPO_STEPS);
    floor((f64::from(ST2_MIXING_RATE) * 5.0 * steps + frames_per_tick) / (2.0 * frames_per_tick))
        / steps
}
