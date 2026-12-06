use crate::tables::effect_codes::{Effect, Extended, extended_of};

// 0x8 panning is enabled per-module (ProTracker ignores it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum ModCommand {
    Arpeggio = 0x0,
    PortaUp = 0x1,
    PortaDown = 0x2,
    TonePorta = 0x3,
    Vibrato = 0x4,
    TonePortaVolumeSlide = 0x5,
    VibratoVolumeSlide = 0x6,
    Tremolo = 0x7,
    SetPan = 0x8,
    SampleOffset = 0x9,
    VolumeSlide = 0xa,
    Jump = 0xb,
    SetVolume = 0xc,
    PatternBreak = 0xd,
    Extended = 0xe,
    SpeedTempo = 0xf,
}

impl ModCommand {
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
            Self::SetPan => 0x8,
            Self::SampleOffset => 0x9,
            Self::VolumeSlide => 0xa,
            Self::Jump => 0xb,
            Self::SetVolume => 0xc,
            Self::PatternBreak => 0xd,
            Self::Extended => 0xe,
            Self::SpeedTempo => 0xf,
        }
    }
}

// E0x Amiga LED filter sub-command (kept in pattern, not played).
pub(crate) const LED_FILTER_SUB_COMMAND: u8 = 0x0;

// Flips bit 3 between ProTracker two's-complement E5x and FT2 offset-binary.
const FINETUNE_SIGN: u8 = 0x08;

const PLAIN_COMMANDS: [(ModCommand, Effect); 15] = [
    (ModCommand::Arpeggio, Effect::Arpeggio),
    (ModCommand::PortaUp, Effect::PortaUp),
    (ModCommand::PortaDown, Effect::PortaDown),
    (ModCommand::TonePorta, Effect::TonePorta),
    (ModCommand::Vibrato, Effect::Vibrato),
    (ModCommand::TonePortaVolumeSlide, Effect::TonePortaVolSlide),
    (ModCommand::VibratoVolumeSlide, Effect::VibratoVolSlide),
    (ModCommand::Tremolo, Effect::Tremolo),
    (ModCommand::SetPan, Effect::SetPan),
    (ModCommand::SampleOffset, Effect::SampleOffset),
    (ModCommand::VolumeSlide, Effect::VolSlide),
    (ModCommand::Jump, Effect::Jump),
    (ModCommand::SetVolume, Effect::SetVolume),
    (ModCommand::PatternBreak, Effect::PatternBreak),
    (ModCommand::SpeedTempo, Effect::SpeedTempo),
];

const fn is_mod_extended_sub(sub: u8) -> bool {
    if sub == LED_FILTER_SUB_COMMAND {
        return true;
    }
    matches!(extended_of(sub), Some(ext) if !matches!(ext, Extended::Pan))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ModCommandOutcome {
    None,
    NotPlayed,
    Played { effect: Effect, parameter: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ModFileCommand {
    pub(crate) nibble: ModCommand,
    pub(crate) parameter: u8,
}

#[must_use]
pub(super) const fn mod_command_of_with(
    nibble: u8,
    parameter: u8,
    allow_e8x: bool,
) -> ModCommandOutcome {
    if nibble == ModCommand::Arpeggio.as_u8() && parameter == 0 {
        return ModCommandOutcome::None;
    }
    if parameter == 0 {
        match nibble {
            0x1 | 0x2 | 0xa => return ModCommandOutcome::None,
            0x5 => {
                return ModCommandOutcome::Played {
                    effect: Effect::TonePorta,
                    parameter: 0,
                };
            }
            0x6 => {
                return ModCommandOutcome::Played {
                    effect: Effect::Vibrato,
                    parameter: 0,
                };
            }
            _ => {}
        }
    }
    if nibble != ModCommand::Extended.as_u8() {
        let mut rest: &[(ModCommand, Effect)] = &PLAIN_COMMANDS;
        while let Some((&(cmd, effect), tail)) = rest.split_first() {
            if cmd.as_u8() == nibble {
                return ModCommandOutcome::Played { effect, parameter };
            }
            rest = tail;
        }
        return ModCommandOutcome::NotPlayed;
    }
    let sub = parameter >> 4;
    if !(is_mod_extended_sub(sub) || (allow_e8x && matches!(extended_of(sub), Some(Extended::Pan))))
    {
        return ModCommandOutcome::NotPlayed;
    }
    if matches!(
        extended_of(sub),
        Some(Extended::FineUp | Extended::FineDown)
    ) && (parameter & 0x0f) == 0
    {
        return ModCommandOutcome::None;
    }
    let played = if matches!(extended_of(sub), Some(Extended::Finetune)) {
        parameter ^ FINETUNE_SIGN
    } else {
        parameter
    };
    ModCommandOutcome::Played {
        effect: Effect::Extended,
        parameter: played,
    }
}

#[must_use]
pub(crate) const fn mod_file_command_of(effect: u8, parameter: u8) -> Option<ModFileCommand> {
    if effect == Effect::Extended.as_u8() {
        let sub = parameter >> 4;
        if !is_mod_extended_sub(sub) {
            return None;
        }
        let stored = if matches!(extended_of(sub), Some(Extended::Finetune)) {
            parameter ^ FINETUNE_SIGN
        } else {
            parameter
        };
        return Some(ModFileCommand {
            nibble: ModCommand::Extended,
            parameter: stored,
        });
    }
    let mut rest: &[(ModCommand, Effect)] = &PLAIN_COMMANDS;
    while let Some((&(nibble, cmd_eff), tail)) = rest.split_first() {
        if cmd_eff.as_u8() == effect {
            return Some(ModFileCommand { nibble, parameter });
        }
        rest = tail;
    }
    None
}

pub(super) struct ModCellCensus {
    pub(super) past_mod_range: bool,
    pub(super) most_pan: Option<u8>,
    pub(super) most_pan_with_e8x: u8,
    pub(super) left_panning: bool,
    pub(super) extended_panning: bool,
    pub(super) led_transitions: u32,
    pub(super) has_four_swaps: bool,
}

pub(super) fn census_of(
    raw_patterns: &[&[u8]],
    is_past_mod_range: fn(u16) -> bool,
) -> ModCellCensus {
    let mut c = ModCellCensus {
        past_mod_range: false,
        most_pan: None,
        most_pan_with_e8x: 0,
        left_panning: false,
        extended_panning: false,
        led_transitions: 0,
        has_four_swaps: false,
    };
    let mut led_on = false;
    for raw in raw_patterns {
        let mut last_inst = [0_u8; 4];
        let mut swaps = [0_u8; 4];
        for (idx, chunk) in raw.chunks_exact(4).enumerate() {
            let &[b0, b1, b2, b3] = chunk else { continue };
            let period = (u16::from(b0 & 0x0f) << 8) | u16::from(b1);
            let inst = (b0 & 0x10) | (b2 >> 4);
            let nibble = b2 & 0x0f;
            let ch = idx & 3;
            c.past_mod_range |= is_past_mod_range(period);
            if nibble == ModCommand::SetPan.as_u8() {
                c.most_pan = Some(c.most_pan.map_or(b3, |m| m.max(b3)));
                c.most_pan_with_e8x = c.most_pan_with_e8x.max(b3);
                c.left_panning |= b3 <= 0x80;
                c.extended_panning |= b3 > 0x8f && b3 != 0xa4;
            } else if nibble == ModCommand::Extended.as_u8() && (b3 & 0xf0) == 0x80 {
                c.most_pan_with_e8x = c.most_pan_with_e8x.max((b3 & 0x0f) << 4);
            } else if nibble == ModCommand::Extended.as_u8() && (b3 >> 4) == 0 {
                let next = (b3 & 1) == 0;
                if next != led_on {
                    led_on = next;
                    c.led_transitions = c.led_transitions.saturating_add(1);
                }
            }
            if let (Some(prev), Some(cnt)) = (last_inst.get_mut(ch), swaps.get_mut(ch)) {
                if period == 0 && inst > 0 {
                    if *prev > 0 && *prev != inst {
                        *cnt = cnt.saturating_add(1);
                        c.has_four_swaps |= *cnt >= 4;
                    }
                } else if period != 0 {
                    *cnt = 0;
                }
                if inst != 0 {
                    *prev = inst;
                }
            }
        }
    }
    c
}
