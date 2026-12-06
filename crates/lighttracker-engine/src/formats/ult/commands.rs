use crate::tables::effect_codes::Effect;

// 0x6 and 0x8 play nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum UltCommand {
    Arpeggio = 0x0,
    PortaUp = 0x1,
    PortaDown = 0x2,
    TonePorta = 0x3,
    Vibrato = 0x4,
    Special = 0x5,
    Tremolo = 0x7,
    SampleOffset = 0x9,
    VolumeSlide = 0xa,
    Pan = 0xb,
    SetVolume = 0xc,
    PatternBreak = 0xd,
    Extended = 0xe,
    SpeedTempo = 0xf,
}

impl UltCommand {
    #[must_use]
    pub(crate) const fn as_u8(self) -> u8 {
        match self {
            Self::Arpeggio => 0x0,
            Self::PortaUp => 0x1,
            Self::PortaDown => 0x2,
            Self::TonePorta => 0x3,
            Self::Vibrato => 0x4,
            Self::Special => 0x5,
            Self::Tremolo => 0x7,
            Self::SampleOffset => 0x9,
            Self::VolumeSlide => 0xa,
            Self::Pan => 0xb,
            Self::SetVolume => 0xc,
            Self::PatternBreak => 0xd,
            Self::Extended => 0xe,
            Self::SpeedTempo => 0xf,
        }
    }

    #[must_use]
    pub(super) const fn from_nibble(nibble: u8) -> Option<Self> {
        match nibble {
            0x0 => Some(Self::Arpeggio),
            0x1 => Some(Self::PortaUp),
            0x2 => Some(Self::PortaDown),
            0x3 => Some(Self::TonePorta),
            0x4 => Some(Self::Vibrato),
            0x5 => Some(Self::Special),
            0x7 => Some(Self::Tremolo),
            0x9 => Some(Self::SampleOffset),
            0xa => Some(Self::VolumeSlide),
            0xb => Some(Self::Pan),
            0xc => Some(Self::SetVolume),
            0xd => Some(Self::PatternBreak),
            0xe => Some(Self::Extended),
            0xf => Some(Self::SpeedTempo),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UltExtended;

impl UltExtended {
    pub(super) const FINE_PORTA_UP: u8 = 0x1;
    pub(super) const FINE_PORTA_DOWN: u8 = 0x2;
    pub(crate) const TICK_DELAY: u8 = 0x8;
    pub(crate) const RETRIG: u8 = 0x9;
    pub(super) const FINE_VOLUME_UP: u8 = 0xa;
    pub(super) const FINE_VOLUME_DOWN: u8 = 0xb;
    pub(super) const CUT: u8 = 0xc;
    pub(super) const DELAY: u8 = 0xd;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UltSpecial;

impl UltSpecial {
    pub(crate) const BACKWARD: u8 = 0x2;
    pub(crate) const KEY_OFF: u8 = 0xc;
}

const COMMAND_NIBBLES: [(u8, UltCommand); 19] = [
    (Effect::Arpeggio.as_u8(), UltCommand::Arpeggio),
    (Effect::PortaUpWithFine.as_u8(), UltCommand::PortaUp),
    (Effect::PortaDownWithFine.as_u8(), UltCommand::PortaDown),
    (Effect::TonePorta.as_u8(), UltCommand::TonePorta),
    (Effect::VibratoLeading.as_u8(), UltCommand::Vibrato),
    (Effect::ExitLoop.as_u8(), UltCommand::Special),
    (Effect::TremoloAcrossNotes.as_u8(), UltCommand::Tremolo),
    (Effect::SampleOffset.as_u8(), UltCommand::SampleOffset),
    (Effect::SampleOffsetBy1024.as_u8(), UltCommand::SampleOffset),
    (
        Effect::ReverseSampleOffset.as_u8(),
        UltCommand::SampleOffset,
    ),
    (Effect::VolumeSlideWithFine.as_u8(), UltCommand::VolumeSlide),
    (
        Effect::VibratoLeadingVolumeSlide.as_u8(),
        UltCommand::VolumeSlide,
    ),
    (Effect::SetPan.as_u8(), UltCommand::Pan),
    (Effect::SetVolumeOf256.as_u8(), UltCommand::SetVolume),
    (Effect::PatternBreak.as_u8(), UltCommand::PatternBreak),
    (Effect::RetrigFromNote.as_u8(), UltCommand::Extended),
    (Effect::ExtendedSt3.as_u8(), UltCommand::Extended),
    (Effect::Extended.as_u8(), UltCommand::Extended),
    (Effect::SetSpeed.as_u8(), UltCommand::SpeedTempo),
];

#[must_use]
pub(crate) const fn ult_nibble_of(command: u8) -> Option<UltCommand> {
    if command == Effect::SetTempo.as_u8() {
        return Some(UltCommand::SpeedTempo);
    }
    let mut rest: &[(u8, UltCommand)] = &COMMAND_NIBBLES;
    while let Some((&(code, nibble), tail)) = rest.split_first() {
        if code == command {
            return Some(nibble);
        }
        rest = tail;
    }
    None
}
