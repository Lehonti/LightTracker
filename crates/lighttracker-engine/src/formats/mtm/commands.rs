use crate::tables::effect_codes::{Effect, Extended, extended_of};

// MultiTracker has no 0x8 command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum MtmCommand {
    Arpeggio = 0x0,
    PortaUp = 0x1,
    PortaDown = 0x2,
    TonePorta = 0x3,
    Vibrato = 0x4,
    TonePortaVolumeSlide = 0x5,
    VibratoVolumeSlide = 0x6,
    Tremolo = 0x7,
    SampleOffset = 0x9,
    VolumeSlide = 0xa,
    Jump = 0xb,
    SetVolume = 0xc,
    PatternBreak = 0xd,
    Extended = 0xe,
    SpeedTempo = 0xf,
}

impl MtmCommand {
    #[must_use]
    pub(crate) const fn as_u8(self) -> u8 {
        match self {
            Self::Arpeggio => 0x0,
            Self::PortaUp => 0x1,
            Self::PortaDown => 0x2,
            Self::TonePorta => 0x3,
            Self::Vibrato => 0x4,
            Self::TonePortaVolumeSlide => 0x5,
            Self::VibratoVolumeSlide => 0x6,
            Self::Tremolo => 0x7,
            Self::SampleOffset => 0x9,
            Self::VolumeSlide => 0xa,
            Self::Jump => 0xb,
            Self::SetVolume => 0xc,
            Self::PatternBreak => 0xd,
            Self::Extended => 0xe,
            Self::SpeedTempo => 0xf,
        }
    }

    #[must_use]
    const fn from_nibble(nibble: u8) -> Option<Self> {
        match nibble {
            0x0 => Some(Self::Arpeggio),
            0x1 => Some(Self::PortaUp),
            0x2 => Some(Self::PortaDown),
            0x3 => Some(Self::TonePorta),
            0x4 => Some(Self::Vibrato),
            0x5 => Some(Self::TonePortaVolumeSlide),
            0x6 => Some(Self::VibratoVolumeSlide),
            0x7 => Some(Self::Tremolo),
            0x9 => Some(Self::SampleOffset),
            0xa => Some(Self::VolumeSlide),
            0xb => Some(Self::Jump),
            0xc => Some(Self::SetVolume),
            0xd => Some(Self::PatternBreak),
            0xe => Some(Self::Extended),
            0xf => Some(Self::SpeedTempo),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum MtmSpeedTempo {
    ProTracker,
    MultiTracker,
}

const PLAIN_COMMANDS: [(MtmCommand, Effect); 13] = [
    (MtmCommand::Arpeggio, Effect::Arpeggio),
    (MtmCommand::PortaUp, Effect::PortaUpWithFine),
    (MtmCommand::PortaDown, Effect::PortaDownWithFine),
    (MtmCommand::TonePorta, Effect::TonePorta),
    (MtmCommand::Vibrato, Effect::VibratoHalfDepth),
    (
        MtmCommand::TonePortaVolumeSlide,
        Effect::TonePortaVolumeSlideFromFirstTick,
    ),
    (
        MtmCommand::VibratoVolumeSlide,
        Effect::VibratoHalfDepthVolumeSlide,
    ),
    (MtmCommand::Tremolo, Effect::Tremolo),
    (MtmCommand::SampleOffset, Effect::SampleOffset),
    (MtmCommand::VolumeSlide, Effect::VolumeSlideWithFine),
    (MtmCommand::Jump, Effect::Jump),
    (MtmCommand::SetVolume, Effect::SetVolume),
    (MtmCommand::PatternBreak, Effect::PatternBreak),
];

const fn is_mtm_extended_sub(sub: Extended) -> bool {
    matches!(
        sub,
        Extended::FineUp
            | Extended::FineDown
            | Extended::Finetune
            | Extended::Pan
            | Extended::FineVolUp
            | Extended::FineVolDown
            | Extended::Cut
            | Extended::PatternDelay
    )
}

#[must_use]
pub(super) const fn mtm_command_of(
    nibble: u8,
    parameter: u8,
    speed_tempo: MtmSpeedTempo,
) -> Option<Effect> {
    let Some(cmd) = MtmCommand::from_nibble(nibble) else {
        return None;
    };
    match cmd {
        MtmCommand::SpeedTempo => Some(match speed_tempo {
            MtmSpeedTempo::ProTracker => Effect::SpeedTempo,
            MtmSpeedTempo::MultiTracker => Effect::SpeedTempoResetting,
        }),
        MtmCommand::Extended => match extended_of(parameter >> 4) {
            Some(Extended::Retrig) => Some(Effect::RetrigOnce),
            Some(Extended::Delay) => Some(Effect::DelayAsRetrig),
            Some(sub) if is_mtm_extended_sub(sub) => Some(Effect::Extended),
            Some(_) | None => None,
        },
        MtmCommand::Arpeggio
        | MtmCommand::PortaUp
        | MtmCommand::PortaDown
        | MtmCommand::TonePorta
        | MtmCommand::Vibrato
        | MtmCommand::TonePortaVolumeSlide
        | MtmCommand::VibratoVolumeSlide
        | MtmCommand::Tremolo
        | MtmCommand::SampleOffset
        | MtmCommand::VolumeSlide
        | MtmCommand::Jump
        | MtmCommand::SetVolume
        | MtmCommand::PatternBreak => {
            let mut rest: &[(MtmCommand, Effect)] = &PLAIN_COMMANDS;
            while let Some((&(entry_cmd, effect), tail)) = rest.split_first() {
                if entry_cmd.as_u8() == nibble {
                    return Some(effect);
                }
                rest = tail;
            }
            None
        }
    }
}

#[must_use]
pub(crate) const fn mtm_nibble_of(command: u8) -> Option<MtmCommand> {
    if command == Effect::Extended.as_u8()
        || command == Effect::RetrigOnce.as_u8()
        || command == Effect::DelayAsRetrig.as_u8()
    {
        return Some(MtmCommand::Extended);
    }
    if command == Effect::SpeedTempo.as_u8() || command == Effect::SpeedTempoResetting.as_u8() {
        return Some(MtmCommand::SpeedTempo);
    }
    let mut rest: &[(MtmCommand, Effect)] = &PLAIN_COMMANDS;
    while let Some((&(nibble, effect), tail)) = rest.split_first() {
        if effect.as_u8() == command {
            return Some(nibble);
        }
        rest = tail;
    }
    None
}
