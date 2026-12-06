use alloc::boxed::Box;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::formats::charset::Charset;
use crate::formats::it::header::{FLAG_INSTRUMENTS, ItHeader};
use crate::formats::it::ranges::ranged;
use crate::formats::message::line_of;
use crate::model::diagnostics::{
    ClampedEnvelopePoints, EnvelopeName, ExcessEnvelopePoints, FilePart, InstrumentPart, LoopName,
    ParseWarning,
};
use crate::model::impulse::{
    DuplicateAction, DuplicateCheck, IMPULSE_NOTES, IMPULSE_PAN_MAX, IMPULSE_SURROUND,
    ImpulseEnvelope, ImpulseEnvelopeParts, ImpulseField, ImpulseInstrument, ImpulseInstrumentParts,
    ImpulsePan, KeyboardEntry, MAX_IMPULSE_ENVELOPE_NODES, NewNoteAction, PitchEnvelopeTarget,
};
use crate::model::instrument::{ENVELOPE_MAX, EnvelopePoint, EnvelopeValue, NonEmptyVec};
use crate::model::rule_axes::PlayAs;

const INSTRUMENT_BYTES: usize = 554;
const INSTRUMENT_SIGNATURE: &[u8; 4] = b"IMPI";
const NAME_AT: usize = 0x20;
const NAME_BYTES: usize = 26;
const KEYBOARD_AT: usize = 0x40;
// OpenMPT XTPM/MPTX mark at record end signals 120 trailing high sample bytes.
const KEYBOARD_HIGH_MARK_AT: usize = 0x226;
const KEYBOARD_HIGH_MARKS: [&[u8]; 2] = [b"XTPM", b"MPTX"];
const ENVELOPE_AT: [usize; 3] = [0x130, 0x182, 0x1d4];
const ENVELOPE_BYTES: usize = 82;
const OLD_NODES_AT: usize = 0x1f8;
const OLD_END_TICK: u8 = 0xff;
const OLD_FORMAT_BEFORE: u16 = 0x0200;
const ENVELOPE_ON: u8 = 0x01;
const ENVELOPE_LOOP: u8 = 0x02;
const ENVELOPE_SUSTAIN: u8 = 0x04;
const ENVELOPE_CARRY: u8 = 0x08;
const ENVELOPE_FILTER: u8 = 0x80;
const PAN_UNUSED: u8 = 0x80;
const FILTER_SET: u8 = 0x80;
const FULL_GLOBAL_VOLUME: u8 = 128;
const MIDDLE_C: u8 = 60;
const CENTER: u8 = 32;
const DEFAULT_FADEOUT: u16 = 8;

// libopenmpt defaults for missing/non-IMPI instrument slots.
fn default_parts() -> ImpulseInstrumentParts {
    ImpulseInstrumentParts {
        name: Box::from(""),
        new_note_action: NewNoteAction::Cut,
        duplicate_check: DuplicateCheck::Off,
        duplicate_action: DuplicateAction::Cut,
        fadeout: DEFAULT_FADEOUT,
        pitch_pan_separation: 0,
        pitch_pan_center: MIDDLE_C,
        global_volume: FULL_GLOBAL_VOLUME,
        pan: None,
        volume_swing: 0,
        pan_swing: 0,
        filter_cutoff: None,
        filter_resonance: None,
        keyboard: heard(keyboard_of(&[], &[])),
        volume_envelope: None,
        pan_envelope: None,
        pitch_envelope: None,
        pitch_envelope_target: PitchEnvelopeTarget::Pitch,
    }
}

fn keyboard_of(pairs: &[u8], high: &[u8]) -> [(u8, u16); IMPULSE_NOTES] {
    let mut keyboard = [(0, 0); IMPULSE_NOTES];
    for (key, (entry, own)) in keyboard.iter_mut().zip(0_u8..).enumerate() {
        let pair = pairs.get(key.saturating_mul(2)..key.saturating_mul(2).saturating_add(2));
        let high = high.get(key).copied().unwrap_or(0);
        *entry = match pair {
            Some(&[note, sample]) => (note, u16::from_le_bytes([sample, high])),
            _ => (own, 0),
        };
    }
    keyboard
}

fn heard(keyboard: [(u8, u16); IMPULSE_NOTES]) -> [KeyboardEntry; IMPULSE_NOTES] {
    keyboard.map(|(note, sample)| KeyboardEntry {
        note,
        sample: u8::try_from(sample).unwrap_or(0),
    })
}

fn keyboard_high<'a>(bytes: &'a [u8], at: usize, record: &[u8]) -> &'a [u8] {
    let marked = record
        .get(KEYBOARD_HIGH_MARK_AT..)
        .is_some_and(|mark| KEYBOARD_HIGH_MARKS.contains(&mark));
    if !marked {
        return &[];
    }
    bytes
        .get(at.saturating_add(INSTRUMENT_BYTES)..)
        .map_or(&[], |after| after.get(..IMPULSE_NOTES).unwrap_or(after))
}

// Bit 7 disables pan; 100 is surround in Tracker mode, center in OpenMPT.
fn pan_of(byte: u8, play_as: PlayAs) -> Option<ImpulsePan> {
    if byte & PAN_UNUSED != 0 {
        return None;
    }
    let pan = match (byte, play_as) {
        (IMPULSE_SURROUND, PlayAs::Tracker) => IMPULSE_SURROUND,
        (IMPULSE_SURROUND, PlayAs::Openmpt) => CENTER,
        (pan, _) if pan > IMPULSE_PAN_MAX => CENTER,
        (pan, _) => pan,
    };
    ImpulsePan::new(pan).ok()
}

const fn filter_of(byte: u8) -> Option<u8> {
    if byte & FILTER_SET == 0 {
        None
    } else {
        Some(byte & !FILTER_SET)
    }
}

fn rising(nodes: Vec<(u16, u8)>) -> Vec<(u16, u8)> {
    let mut floor = None;
    nodes
        .into_iter()
        .map(|(tick, value)| {
            let tick = floor.map_or(0, |floor| tick.max(floor));
            floor = Some(tick);
            (tick, value)
        })
        .collect()
}

// MPT 1.07 saved XI envelopes without tick high bytes; reconstruct from previous tick (libopenmpt).
fn repaired(nodes: Vec<(u16, u8)>) -> Vec<(u16, u8)> {
    let mut before = None;
    let fixed = nodes
        .into_iter()
        .map(|(tick, value)| {
            let mut tick = tick;
            if let Some(before) = before
                && tick < before
                && tick < 0x100
            {
                tick |= before & 0xff00;
                if tick < before {
                    tick = tick.wrapping_add(0x100);
                }
            }
            before = Some(tick);
            (tick, value)
        })
        .collect();
    rising(fixed)
}

fn nodes_within(start: u8, end: u8, count: usize) -> ((u8, u8), bool) {
    let last = u8::try_from(count.saturating_sub(1)).unwrap_or(u8::MAX);
    let first = start.min(last);
    let within = (first, end.clamp(first, last));
    (within, within != (start, end))
}

fn envelope_of(
    (what, envelope): (InstrumentPart, EnvelopeName),
    flags: u8,
    (loop_nodes, sustain_nodes): ((u8, u8), (u8, u8)),
    (nodes, clamped): (&[(u16, u8)], u8),
    warnings: &mut Vec<ParseWarning>,
) -> Option<ImpulseEnvelope> {
    let points: Vec<EnvelopePoint> = nodes
        .iter()
        .filter_map(|&(tick, value)| {
            let value = EnvelopeValue::new(value.min(ENVELOPE_MAX)).ok()?;
            Some(EnvelopePoint { tick, value })
        })
        .collect();
    let count = points.len();
    let nodes = NonEmptyVec::try_from_vec(points).ok()?;
    if let Ok(points) = ClampedEnvelopePoints::new(clamped) {
        warnings.push(ParseWarning::EnvelopeValueOutOfRange {
            what,
            envelope,
            points,
        });
    }
    let mut within = |set: u8, (start, end): (u8, u8), loop_name: LoopName| {
        (flags & set != 0).then(|| {
            let (kept, cut) = nodes_within(start, end, count);
            if cut {
                warnings.push(ParseWarning::EnvelopeLoopCut {
                    what,
                    envelope,
                    loop_name,
                });
            }
            kept
        })
    };
    let loop_nodes = within(ENVELOPE_LOOP, loop_nodes, LoopName::Loop);
    let sustain_nodes = within(ENVELOPE_SUSTAIN, sustain_nodes, LoopName::Sustain);
    ImpulseEnvelope::new(ImpulseEnvelopeParts {
        nodes,
        enabled: flags & ENVELOPE_ON != 0,
        loop_nodes,
        sustain_nodes,
        carry: flags & ENVELOPE_CARRY != 0,
    })
    .ok()
}

// Pan/pitch i8 values >= +96 wrap negative on wrapping_add(32) then clamp to 0 (libopenmpt).
fn new_envelope(
    block: &[u8],
    centered: bool,
    name: (InstrumentPart, EnvelopeName),
    warnings: &mut Vec<ParseWarning>,
) -> (Option<ImpulseEnvelope>, u8) {
    let byte = |offset: usize| block.get(offset).copied().unwrap_or(0);
    let flags = byte(0);
    let stated = byte(1);
    let most = u8::try_from(MAX_IMPULSE_ENVELOPE_NODES).unwrap_or(u8::MAX);
    if let Ok(points) = ExcessEnvelopePoints::new(stated, most) {
        let (what, envelope) = name;
        warnings.push(ParseWarning::EnvelopePointsOutOfRange {
            what,
            envelope,
            points,
        });
    }
    let mut clamped = 0_u8;
    let nodes: Vec<(u16, u8)> = (0..usize::from(stated.min(most)))
        .map(|node| {
            let at = 6 + node * 3;
            let value = i8::from_le_bytes([byte(at)]);
            let tick = u16::from_le_bytes([byte(at + 1), byte(at + 2)]);
            let level = if centered {
                value.wrapping_add(32)
            } else {
                value
            };
            let within = level.clamp(0, 64);
            if within != level {
                clamped = clamped.saturating_add(1);
            }
            (tick, u8::try_from(within).unwrap_or(0))
        })
        .collect();
    let envelope = envelope_of(
        name,
        flags,
        ((byte(2), byte(3)), (byte(4), byte(5))),
        (&repaired(nodes), clamped),
        warnings,
    );
    (envelope, flags)
}

fn new_format(
    record: &[u8],
    keyboard_high: &[u8],
    what: InstrumentPart,
    (charset, play_as): (Charset, PlayAs),
    warnings: &mut Vec<ParseWarning>,
) -> ImpulseInstrumentParts {
    let byte = |offset: usize| record.get(offset).copied().unwrap_or(0);
    let part = FilePart::Instrument(what);
    let fadeout = ranged(
        ImpulseField::Fadeout,
        u16::from_le_bytes([byte(0x14), byte(0x15)]),
        part,
        warnings,
    );
    let pitch_pan_separation = ranged(
        ImpulseField::PitchPanSeparation,
        i8::from_le_bytes([byte(0x16)]),
        part,
        warnings,
    );
    let pitch_pan_center = ranged(ImpulseField::PitchPanCenter, byte(0x17), part, warnings);
    let global_volume = ranged(
        ImpulseField::InstrumentGlobalVolume,
        byte(0x18),
        part,
        warnings,
    );
    let volume_swing = ranged(ImpulseField::VolumeSwing, byte(0x1a), part, warnings);
    let pan_swing = ranged(ImpulseField::PanSwing, byte(0x1b), part, warnings);
    let block = |index: usize| {
        let at = ENVELOPE_AT.get(index).copied().unwrap_or(0);
        record.get(at..at + ENVELOPE_BYTES).unwrap_or(&[])
    };
    let (volume_envelope, _) =
        new_envelope(block(0), false, (what, EnvelopeName::Volume), warnings);
    let (pan_envelope, _) = new_envelope(block(1), true, (what, EnvelopeName::Panning), warnings);
    let (pitch_envelope, pitch_flags) =
        new_envelope(block(2), true, (what, EnvelopeName::Pitch), warnings);
    ImpulseInstrumentParts {
        name: line_of(
            record.get(NAME_AT..NAME_AT + NAME_BYTES).unwrap_or(&[]),
            charset,
        ),
        new_note_action: NewNoteAction::ORDER
            .get(usize::from(byte(0x11)))
            .copied()
            .unwrap_or(NewNoteAction::Cut),
        duplicate_check: DuplicateCheck::ORDER
            .get(usize::from(byte(0x12)))
            .copied()
            .unwrap_or(DuplicateCheck::Off),
        duplicate_action: DuplicateAction::ORDER
            .get(usize::from(byte(0x13)))
            .copied()
            .unwrap_or(DuplicateAction::Cut),
        fadeout,
        pitch_pan_separation,
        pitch_pan_center,
        global_volume,
        pan: pan_of(byte(0x19), play_as),
        volume_swing,
        pan_swing,
        filter_cutoff: filter_of(byte(0x3a)),
        filter_resonance: filter_of(byte(0x3b)),
        keyboard: heard(keyboard_of(
            record.get(KEYBOARD_AT..).unwrap_or(&[]),
            keyboard_high,
        )),
        volume_envelope,
        pan_envelope,
        pitch_envelope,
        pitch_envelope_target: if pitch_flags & ENVELOPE_FILTER == 0 {
            PitchEnvelopeTarget::Pitch
        } else {
            PitchEnvelopeTarget::FilterCutoff
        },
    }
}

// Old IT format (Cmwt < 0x200): volume envelope only (u8 tick/value to 0xFF), fadeout*2; invalid loops dropped (libopenmpt).
fn old_format(
    record: &[u8],
    what: InstrumentPart,
    charset: Charset,
    warnings: &mut Vec<ParseWarning>,
) -> ImpulseInstrumentParts {
    let byte = |offset: usize| record.get(offset).copied().unwrap_or(0);
    let fadeout = ranged(
        ImpulseField::Fadeout,
        u16::from_le_bytes([byte(0x18), byte(0x19)]).saturating_mul(2),
        FilePart::Instrument(what),
        warnings,
    );
    let stated = rising(
        record
            .get(OLD_NODES_AT..)
            .unwrap_or(&[])
            .chunks_exact(2)
            .take(MAX_IMPULSE_ENVELOPE_NODES)
            .map_while(|pair| match *pair {
                [OLD_END_TICK, _] => None,
                [tick, value] => Some((u16::from(tick), value)),
                _ => None,
            })
            .collect(),
    );
    let clamped = stated
        .iter()
        .filter(|&&(_, value)| value > ENVELOPE_MAX)
        .count();
    let nodes: Vec<(u16, u8)> = stated
        .into_iter()
        .map(|(tick, value)| (tick, value.min(ENVELOPE_MAX)))
        .collect();
    let count = nodes.len();
    let flags = byte(0x11);
    let loops = ((byte(0x12), byte(0x13)), (byte(0x14), byte(0x15)));
    let mut kept = flags & ENVELOPE_ON;
    for (set, (start, end), loop_name) in [
        (ENVELOPE_LOOP, loops.0, LoopName::Loop),
        (ENVELOPE_SUSTAIN, loops.1, LoopName::Sustain),
    ] {
        if flags & set == 0 {
            continue;
        }
        if usize::from(start.max(end)) < count {
            kept |= set;
        } else if count > 0 {
            warnings.push(ParseWarning::EnvelopeLoopOutOfRange {
                what,
                envelope: EnvelopeName::Volume,
                loop_name,
                loop_start: start,
                loop_end: end,
            });
        }
    }
    ImpulseInstrumentParts {
        name: line_of(
            record.get(NAME_AT..NAME_AT + NAME_BYTES).unwrap_or(&[]),
            charset,
        ),
        new_note_action: NewNoteAction::ORDER
            .get(usize::from(byte(0x1a)))
            .copied()
            .unwrap_or(NewNoteAction::Cut),
        duplicate_check: DuplicateCheck::ORDER
            .get(usize::from(byte(0x1b)))
            .copied()
            .unwrap_or(DuplicateCheck::Off),
        fadeout,
        keyboard: heard(keyboard_of(record.get(KEYBOARD_AT..).unwrap_or(&[]), &[])),
        volume_envelope: envelope_of(
            (what, EnvelopeName::Volume),
            kept,
            loops,
            (&nodes, u8::try_from(clamped).unwrap_or(u8::MAX)),
            warnings,
        ),
        ..default_parts()
    }
}

// 0 pointer or truncated record leaves slot empty; bad magic falls back to defaults (libopenmpt).
#[expect(
    clippy::panic,
    reason = "every value is brought into ImpulseInstrument's ranges before it is built"
)]
fn instrument_at(
    bytes: &[u8],
    at: usize,
    old: bool,
    what: InstrumentPart,
    (charset, play_as): (Charset, PlayAs),
    warnings: &mut Vec<ParseWarning>,
) -> Option<ImpulseInstrument> {
    let record = (at != 0)
        .then(|| bytes.get(at..at.checked_add(INSTRUMENT_BYTES)?))
        .flatten()?;
    let parts = if !record.starts_with(INSTRUMENT_SIGNATURE) {
        default_parts()
    } else if old {
        old_format(record, what, charset, warnings)
    } else {
        new_format(
            record,
            keyboard_high(bytes, at, record),
            what,
            (charset, play_as),
            warnings,
        )
    };
    let Ok(instrument) = ImpulseInstrument::new(parts) else {
        panic!("an instrument read within Impulse Tracker's ranges is valid");
    };
    Some(instrument)
}

// Empty instrument table falls back to sample mode (libopenmpt).
pub(super) fn read_instruments(
    bytes: &[u8],
    header: &ItHeader,
    warnings: &mut Vec<ParseWarning>,
) -> Option<Box<[Option<ImpulseInstrument>]>> {
    if header.flags & FLAG_INSTRUMENTS == 0 {
        return None;
    }
    let old = header.compatible_with < OLD_FORMAT_BEFORE;
    let mut slots: Vec<Option<ImpulseInstrument>> = header
        .instruments
        .iter()
        .zip(1..=u8::MAX)
        .filter_map(|(&at, number)| Some((at, InstrumentPart(NonZeroU8::new(number)?))))
        .map(|(at, what)| {
            let at = usize::try_from(at).unwrap_or(usize::MAX);
            let slot = instrument_at(
                bytes,
                at,
                old,
                what,
                (header.charset, header.play_as),
                warnings,
            );
            if slot.is_none() && at != 0 {
                warnings.push(ParseWarning::Truncated {
                    what: FilePart::Instrument(what),
                });
            }
            slot
        })
        .collect();
    let held = slots.iter().rposition(Option::is_some)?;
    slots.truncate(held + 1);
    Some(slots.into_boxed_slice())
}
