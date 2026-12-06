use core::mem;

use crate::formats::shared::put;
use crate::formats::ult::commands::{UltCommand, UltExtended, UltSpecial};
use crate::model::song::CellField;
use crate::tables::effect_codes::{
    Effect, PAN64_FIRST, St3Extended, VolumeCommand, st3_extended_of,
};

const VERSION_ARPEGGIO: u8 = 0x33;
const VERSION_KEY_OFF: u8 = 0x33;
const VERSION_TREMOLO: u8 = 0x34;
const VERSION_TICK_DELAY: u8 = 0x34;
const MAX_CHANNELS_USIZE: usize = 32;
const LAST_NOTE_BYTE: u8 = 60;
const NOTE_OF_BYTE: u8 = 24;
const LAST_SPEED: u8 = 0x2f;
const DEFAULT_SPEED: u8 = 6;
const DEFAULT_TEMPO: u8 = 125;
const TONE_PORTA_SPEEDS: [u8; 10] = [0x00, 0x01, 0x04, 0x08, 0x10, 0x20, 0x40, 0x60, 0x80, 0xff];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Kind {
    None,
    Arpeggio,
    PortaUp,
    PortaDown,
    TonePorta,
    Vibrato,
    VibratoVolumeSlide,
    Tremolo,
    SampleOffset,
    ReverseOffset,
    VolumeSlide,
    Pan,
    SetVolume,
    PatternBreak,
    Speed,
    Tempo,
    Retrig,
    KeyOff,
    ExtendedSt3,
}

impl Kind {
    const fn weight(self) -> u8 {
        match self {
            Self::None => 0,
            Self::KeyOff => 4,
            Self::Tremolo => 5,
            Self::Vibrato => 7,
            Self::ExtendedSt3 => 12,
            Self::Pan => 18,
            Self::PortaUp => 23,
            Self::PortaDown => 24,
            Self::VolumeSlide => 25,
            Self::VibratoVolumeSlide => 26,
            Self::SetVolume => 28,
            Self::ReverseOffset => 30,
            Self::SampleOffset => 32,
            Self::Retrig => 34,
            Self::Arpeggio => 35,
            Self::TonePorta => 36,
            Self::Tempo => 43,
            Self::Speed => 44,
            Self::PatternBreak => 46,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Command {
    kind: Kind,
    parameter: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum VolKind {
    None,
    Volume,
    Pan,
    SlideUp,
    SlideDown,
    FineUp,
    FineDown,
    PortaUp,
    PortaDown,
    TonePorta,
    VibratoDepth,
    Offset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VolCmd {
    kind: VolKind,
    value: u8,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ReadCell {
    note: u8,
    instrument: u8,
    effect: Command,
    volume: VolCmd,
    dropped: u8,
}

const fn cmd(kind: Kind, parameter: u8) -> Command {
    Command { kind, parameter }
}

const fn vol(kind: VolKind, value: u8) -> VolCmd {
    VolCmd { kind, value }
}

const CMD_NONE: Command = cmd(Kind::None, 0);
const NO_VOL: VolCmd = vol(VolKind::None, 0);
pub(super) const EMPTY_CELL: ReadCell = ReadCell {
    note: 0,
    instrument: 0,
    effect: CMD_NONE,
    volume: NO_VOL,
    dropped: 0,
};

const fn extended_of(parameter: u8, version: u8) -> Command {
    let val = parameter & 0x0f;
    match parameter >> 4 {
        UltExtended::FINE_PORTA_UP => cmd(Kind::PortaUp, 0xf0 | val),
        UltExtended::FINE_PORTA_DOWN => cmd(Kind::PortaDown, 0xf0 | val),
        UltExtended::TICK_DELAY if version >= VERSION_TICK_DELAY => {
            cmd(Kind::ExtendedSt3, 0x60 | val)
        }
        UltExtended::RETRIG => cmd(Kind::Retrig, val),
        UltExtended::FINE_VOLUME_UP => cmd(Kind::VolumeSlide, (val << 4) | 0x0f),
        UltExtended::FINE_VOLUME_DOWN => cmd(Kind::VolumeSlide, 0xf0 | val),
        UltExtended::CUT | UltExtended::DELAY => cmd(Kind::ExtendedSt3, parameter),
        _ => CMD_NONE,
    }
}

fn command_of(nibble: u8, p: u8, version: u8) -> Command {
    let Some(ult_cmd) = UltCommand::from_nibble(nibble) else {
        return CMD_NONE;
    };
    match ult_cmd {
        UltCommand::Arpeggio if p != 0 && version >= VERSION_ARPEGGIO => cmd(Kind::Arpeggio, p),
        UltCommand::Arpeggio => CMD_NONE,
        UltCommand::PortaUp => cmd(Kind::PortaUp, p),
        UltCommand::PortaDown => cmd(Kind::PortaDown, p),
        UltCommand::TonePorta => cmd(Kind::TonePorta, p),
        UltCommand::Vibrato => cmd(Kind::Vibrato, p),
        UltCommand::Special => {
            let names = |v: u8| (p & 0x0f) == v || (p >> 4) == v;
            if names(UltSpecial::KEY_OFF) && version >= VERSION_KEY_OFF {
                cmd(Kind::KeyOff, 0)
            } else if names(UltSpecial::BACKWARD) {
                cmd(Kind::ExtendedSt3, 0x9f)
            } else {
                CMD_NONE
            }
        }
        UltCommand::Tremolo if version >= VERSION_TREMOLO => cmd(Kind::Tremolo, p),
        UltCommand::Tremolo => CMD_NONE,
        UltCommand::SampleOffset => cmd(Kind::SampleOffset, p),
        UltCommand::VolumeSlide => cmd(
            Kind::VolumeSlide,
            if (p & 0xf0) != 0 { p & 0xf0 } else { p },
        ),
        UltCommand::Pan => cmd(Kind::Pan, (p & 0x0f) * 0x11),
        UltCommand::SetVolume => cmd(Kind::SetVolume, p),
        UltCommand::PatternBreak => cmd(Kind::PatternBreak, p),
        UltCommand::Extended => extended_of(p, version),
        UltCommand::SpeedTempo => cmd(
            if p > LAST_SPEED {
                Kind::Tempo
            } else {
                Kind::Speed
            },
            p,
        ),
    }
}

fn as_volume(command: Command, force: bool) -> VolCmd {
    let p = command.parameter;
    match command.kind {
        Kind::SetVolume if force || (p & 3) == 0 => vol(
            VolKind::Volume,
            u8::try_from((u16::from(p) + 3) >> 2).unwrap_or(64),
        ),
        Kind::PortaUp if force || ((p & 3) == 0 && p < 0xe0) => vol(VolKind::PortaUp, p >> 2),
        Kind::PortaDown if force || ((p & 3) == 0 && p < 0xe0) => vol(VolKind::PortaDown, p >> 2),
        Kind::TonePorta if p >= 0xf0 => vol(VolKind::TonePorta, 9),
        Kind::TonePorta => TONE_PORTA_SPEEDS
            .iter()
            .position(|&spd| if force { p <= spd } else { p == spd })
            .map_or(NO_VOL, |i| {
                vol(VolKind::TonePorta, u8::try_from(i).unwrap_or(0))
            }),
        Kind::Vibrato if force => vol(VolKind::VibratoDepth, (p & 0x0f).min(9)),
        Kind::Vibrato if (p & 0x0f) <= 9 && (p & 0xf0) == 0 => vol(VolKind::VibratoDepth, p & 0x0f),
        Kind::Pan => vol(VolKind::Pan, if p == 0xff { 64 } else { p >> 2 }),
        Kind::VolumeSlide if p == 0 => NO_VOL,
        Kind::VolumeSlide if (p & 0x0f) == 0 => vol(VolKind::SlideUp, p >> 4),
        Kind::VolumeSlide if (p & 0xf0) == 0 => vol(VolKind::SlideDown, p),
        Kind::VolumeSlide if (p & 0x0f) == 0x0f => vol(VolKind::FineUp, p >> 4),
        Kind::VolumeSlide if (p & 0xf0) == 0xf0 => vol(VolKind::FineDown, p & 0x0f),
        Kind::ExtendedSt3 if (p >> 4) == 8 => vol(VolKind::Pan, ((p & 0x0f) << 2) + 2),
        Kind::None
        | Kind::SetVolume
        | Kind::PortaUp
        | Kind::PortaDown
        | Kind::Vibrato
        | Kind::VolumeSlide
        | Kind::ExtendedSt3
        | Kind::Arpeggio
        | Kind::VibratoVolumeSlide
        | Kind::Tremolo
        | Kind::SampleOffset
        | Kind::ReverseOffset
        | Kind::PatternBreak
        | Kind::Speed
        | Kind::Tempo
        | Kind::Retrig
        | Kind::KeyOff => NO_VOL,
    }
}

struct Folded(Command, VolCmd, u8);

const fn is_backward(c: Command) -> bool {
    matches!(c.kind, Kind::ExtendedSt3) && c.parameter == 0x9f
}

const fn combined(two: Command, one: Command) -> (Command, Command) {
    if matches!(two.kind, Kind::VolumeSlide)
        && matches!(one.kind, Kind::Vibrato)
        && one.parameter == 0
    {
        return (CMD_NONE, cmd(Kind::VibratoVolumeSlide, two.parameter));
    }
    if matches!(one.kind, Kind::VolumeSlide)
        && matches!(two.kind, Kind::Vibrato)
        && two.parameter == 0
    {
        return (CMD_NONE, cmd(Kind::VibratoVolumeSlide, one.parameter));
    }
    if matches!(two.kind, Kind::SampleOffset) && is_backward(one) {
        return (CMD_NONE, cmd(Kind::ReverseOffset, two.parameter));
    }
    if is_backward(two) && matches!(one.kind, Kind::SampleOffset) {
        return (CMD_NONE, cmd(Kind::ReverseOffset, one.parameter));
    }
    (one, two)
}

fn filled(one: Command, two: Command) -> Folded {
    let (mut first, mut second) = (one, two);
    for attempt in 0..4_u8 {
        let v = as_volume(first, attempt > 1);
        if first.kind == Kind::None || v.kind != VolKind::None {
            return Folded(second, v, 0);
        }
        mem::swap(&mut first, &mut second);
    }
    let kept = if first.kind.weight() > second.kind.weight() {
        first
    } else {
        second
    };
    Folded(kept, NO_VOL, 1)
}

fn fold(first: Command, second: Command) -> Folded {
    if first.kind == Kind::SampleOffset && second.kind == Kind::SampleOffset {
        let steps = ((u16::from(second.parameter) << 8) | u16::from(first.parameter)) >> 6;
        let lo = u8::try_from(steps & 0xff).unwrap_or(0);
        let hi = u8::try_from(steps >> 8).unwrap_or(0);
        let v = if steps > 0xff {
            vol(VolKind::Offset, hi)
        } else {
            NO_VOL
        };
        return Folded(cmd(Kind::SampleOffset, lo), v, 0);
    }
    let (mut one, mut two) = (first, second);
    for (offset, other, swap) in [(first, second, false), (second, first, true)] {
        if offset.kind != Kind::SampleOffset {
            continue;
        }
        let steps = u16::from(offset.parameter) * 4;
        if steps > 0xff && other.kind.weight() < Kind::SampleOffset.weight() {
            let lo = u8::try_from(steps & 0xff).unwrap_or(0);
            let hi = u8::try_from(steps >> 8).unwrap_or(0);
            return Folded(
                cmd(Kind::SampleOffset, lo),
                vol(VolKind::Offset, hi),
                u8::from(other.kind != Kind::None),
            );
        }
        let sat = cmd(
            Kind::SampleOffset,
            u8::try_from(steps.min(0xff)).unwrap_or(0xff),
        );
        if swap {
            two = sat
        } else {
            one = sat
        }
        break;
    }
    let twice = one.kind != Kind::SampleOffset
        && two.kind != Kind::SampleOffset
        && one.kind == two.kind
        && two.kind != Kind::None;
    if twice {
        two = CMD_NONE;
    }
    if two.kind == Kind::None {
        mem::swap(&mut one, &mut two);
    }
    (one, two) = combined(two, one);
    let Folded(eff, v, dr) = filled(one, two);
    Folded(eff, v, dr + u8::from(twice))
}

pub(super) fn decode_cell(raw: [u8; 5], version: u8) -> ReadCell {
    let [first, instrument, nibbles, p1, p2] = raw;
    let Folded(effect, volume, dropped) = fold(
        command_of(nibbles & 0x0f, p1, version),
        command_of(nibbles >> 4, p2, version),
    );
    let note = if first > 0 && first <= LAST_NOTE_BYTE {
        first + NOTE_OF_BYTE
    } else {
        0
    };
    ReadCell {
        note,
        instrument,
        effect,
        volume,
        dropped,
    }
}

pub(super) fn post_fix(flat: &mut [ReadCell], channels: usize) {
    let mut running = [false; MAX_CHANNELS_USIZE];
    let mut tempo_due = false;
    for (idx, cell) in flat.iter_mut().enumerate() {
        let ch = idx % channels;
        if cell.effect.kind == Kind::TonePorta && cell.effect.parameter == 0 {
            if let Some(r) = running.get_mut(ch) {
                *r = false;
            }
            cell.effect = CMD_NONE;
        }
        if cell.volume.kind == VolKind::TonePorta && cell.volume.value == 0 {
            if let Some(r) = running.get_mut(ch) {
                *r = false;
            }
            cell.volume = NO_VOL;
        }
        let is_running = running.get(ch).copied().unwrap_or(false);
        if cell.note == 0 && is_running {
            if cell.effect.kind == Kind::None && cell.volume.kind != VolKind::TonePorta {
                cell.effect = cmd(Kind::TonePorta, 0);
            } else if cell.volume.kind == VolKind::None && cell.effect.kind != Kind::TonePorta {
                cell.volume = vol(VolKind::TonePorta, 0);
            }
        } else if let Some(r) = running.get_mut(ch) {
            *r = cell.effect.kind == Kind::TonePorta || cell.volume.kind == VolKind::TonePorta;
        }
        if tempo_due && cell.effect.kind == Kind::None {
            cell.effect = cmd(Kind::Tempo, DEFAULT_TEMPO);
        }
        if cell.effect.kind == Kind::Speed && cell.effect.parameter == 0 {
            cell.effect = cmd(Kind::Speed, DEFAULT_SPEED);
            tempo_due = true;
        }
        if cell.effect.kind == Kind::Tempo {
            tempo_due = false;
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Placement(Option<(Effect, u8)>, Option<u8>);

impl Placement {
    const fn none() -> Self {
        Self(None, None)
    }
    const fn vol(v: u8) -> Self {
        Self(None, Some(v))
    }
    const fn eff(e: Effect, p: u8) -> Self {
        Self(Some((e, p)), None)
    }
    const fn both(v: Option<u8>, e: Effect, p: u8) -> Self {
        Self(Some((e, p)), v)
    }
}

fn vol_byte(vc: VolumeCommand, value: u8) -> u8 {
    if vc == VolumeCommand::SetVolume {
        vc.as_u8() + value
    } else {
        vc.as_u8() | value
    }
}

fn place_volume(v: VolCmd) -> Option<Placement> {
    let val = v.value;
    match v.kind {
        VolKind::None | VolKind::Offset => Some(Placement::none()),
        VolKind::Volume => Some(Placement::vol(vol_byte(VolumeCommand::SetVolume, val))),
        VolKind::Pan => {
            let p = u8::try_from((u16::from(val) * 4).min(255)).unwrap_or(255);
            Some(Placement::both(Some(PAN64_FIRST + val), Effect::SetPan, p))
        }
        VolKind::SlideUp => {
            let vb = (val < 15).then(|| vol_byte(VolumeCommand::SlideUp, val));
            Some(Placement::both(vb, Effect::VolumeSlideWithFine, val << 4))
        }
        VolKind::SlideDown => {
            let vb = (val < 15).then(|| vol_byte(VolumeCommand::SlideDown, val));
            Some(Placement::both(vb, Effect::VolumeSlideWithFine, val))
        }
        VolKind::FineUp => Some(Placement::both(
            Some(vol_byte(VolumeCommand::FineUp, val)),
            Effect::VolumeSlideWithFine,
            (val << 4) | 0x0f,
        )),
        VolKind::FineDown => Some(Placement::both(
            Some(vol_byte(VolumeCommand::FineDown, val)),
            Effect::VolumeSlideWithFine,
            0xf0 | val,
        )),
        VolKind::PortaUp => {
            (u16::from(val) * 4 < 0xe0).then(|| Placement::eff(Effect::PortaUpWithFine, val * 4))
        }
        VolKind::PortaDown => {
            (u16::from(val) * 4 < 0xe0).then(|| Placement::eff(Effect::PortaDownWithFine, val * 4))
        }
        VolKind::TonePorta => {
            let spd = TONE_PORTA_SPEEDS
                .get(usize::from(val))
                .copied()
                .unwrap_or(0);
            let vb = spd
                .is_multiple_of(16)
                .then(|| vol_byte(VolumeCommand::TonePorta, spd >> 4));
            Some(Placement::both(vb, Effect::TonePorta, spd))
        }
        VolKind::VibratoDepth => Some(Placement::eff(Effect::VibratoLeading, val)),
    }
}

const fn place_st3_extended(p: u8) -> Option<Placement> {
    let val = p & 0x0f;
    match st3_extended_of(p >> 4) {
        Some(St3Extended::TickDelay | St3Extended::Delay) => Some(if val == 0 {
            Placement::none()
        } else {
            Placement::eff(Effect::ExtendedSt3, p)
        }),
        Some(St3Extended::SoundControl) if p == 0x9f => {
            Some(Placement::eff(Effect::ExtendedSt3, p))
        }
        Some(St3Extended::Cut) => Some(if val == 0 {
            Placement::eff(Effect::Extended, 0xc0)
        } else {
            Placement::eff(Effect::ExtendedSt3, p)
        }),
        Some(_) | None => None,
    }
}

fn place_effect(e: Command, offset_high: u8) -> Option<Placement> {
    let p = e.parameter;
    match e.kind {
        Kind::None => Some(Placement::none()),
        Kind::Arpeggio => Some(Placement::eff(Effect::Arpeggio, p)),
        Kind::PortaUp => Some(Placement::eff(Effect::PortaUpWithFine, p)),
        Kind::PortaDown => Some(Placement::eff(Effect::PortaDownWithFine, p)),
        Kind::TonePorta => {
            let vb = p
                .is_multiple_of(16)
                .then(|| vol_byte(VolumeCommand::TonePorta, p >> 4));
            Some(Placement::both(vb, Effect::TonePorta, p))
        }
        Kind::Vibrato => Some(Placement::eff(Effect::VibratoLeading, p)),
        Kind::VibratoVolumeSlide => Some(Placement::eff(Effect::VibratoLeadingVolumeSlide, p)),
        Kind::Tremolo => Some(Placement::eff(Effect::TremoloAcrossNotes, p)),
        Kind::SampleOffset => {
            let steps = u32::from(p) + u32::from(offset_high) * 0x100;
            if steps.is_multiple_of(4) && steps / 4 <= 0xff {
                Some(Placement::eff(
                    Effect::SampleOffsetBy1024,
                    u8::try_from(steps / 4).unwrap_or(0),
                ))
            } else if steps <= 0xff {
                Some(Placement::eff(
                    Effect::SampleOffset,
                    u8::try_from(steps).unwrap_or(0),
                ))
            } else {
                None
            }
        }
        Kind::VolumeSlide => {
            let in_col = place_volume(as_volume(e, false)).and_then(|pl| pl.1);
            Some(Placement::both(in_col, Effect::VolumeSlideWithFine, p))
        }
        Kind::Pan => {
            let v = PAN64_FIRST + if p == 0xff { 64 } else { p >> 2 };
            Some(Placement::both(Some(v), Effect::SetPan, p))
        }
        Kind::SetVolume => {
            let vb = ((p & 3) == 0).then(|| vol_byte(VolumeCommand::SetVolume, p >> 2));
            Some(Placement::both(vb, Effect::SetVolumeOf256, p))
        }
        Kind::PatternBreak => Some(Placement::eff(Effect::PatternBreak, p)),
        Kind::Speed => Some(Placement::eff(Effect::SetSpeed, p)),
        Kind::Tempo => Some(Placement::eff(Effect::SetTempo, p)),
        Kind::Retrig => Some(Placement::eff(Effect::RetrigFromNote, p)),
        Kind::ExtendedSt3 => place_st3_extended(p),
        Kind::KeyOff => Some(Placement::eff(Effect::ExitLoop, 0)),
        Kind::ReverseOffset => Some(Placement::eff(Effect::ReverseSampleOffset, p / 4)),
    }
}

const fn alone(pl: Placement, left: u32) -> (Option<u8>, Option<(Effect, u8)>, u32) {
    if pl.0.is_none() {
        (pl.1, None, left)
    } else {
        (None, pl.0, left)
    }
}

const fn placed2(v: Placement, e: Placement) -> (Option<u8>, Option<(Effect, u8)>, u32) {
    let has_v = v.1.is_some() || v.0.is_some();
    let has_e = e.1.is_some() || e.0.is_some();
    if !has_v {
        return alone(e, 0);
    }
    if !has_e {
        return if v.1.is_none() {
            alone(v, 0)
        } else {
            (v.1, None, 0)
        };
    }
    if v.1.is_some() && e.0.is_some() {
        return (v.1, e.0, 0);
    }
    if e.1.is_some() && v.0.is_some() {
        return (e.1, v.0, 0);
    }
    alone(e, 1)
}

pub(super) fn write_placed_cell(out: &mut [u8], base: usize, cell: ReadCell) -> u32 {
    put(out, base, CellField::Note, cell.note);
    put(out, base, CellField::Instrument, cell.instrument);
    let off_hi = if cell.volume.kind == VolKind::Offset {
        cell.volume.value
    } else {
        0
    };
    let v_pl = place_volume(cell.volume);
    let e_pl = place_effect(cell.effect, off_hi);
    let (vol_out, eff_out, left) = placed2(v_pl.unwrap_or_default(), e_pl.unwrap_or_default());
    if let Some(vb) = vol_out {
        put(out, base, CellField::Volume, vb);
    }
    if let Some((eff, param)) = eff_out {
        put(out, base, CellField::Effect, eff.as_u8());
        put(out, base, CellField::Parameter, param);
    }
    u32::from(cell.dropped) + u32::from(v_pl.is_none()) + u32::from(e_pl.is_none()) + left
}
