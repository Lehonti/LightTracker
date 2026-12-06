use alloc::vec;
use alloc::vec::Vec;

use crate::formats::it::header::ItHeader;
use crate::formats::it::instruments::read_instruments;
use crate::model::diagnostics::{
    ClampedEnvelopePoints, DiagnosticsModelError, EnvelopeName, ExcessEnvelopePoints, FilePart,
    InstrumentPart, LoopName, OutOfRangeImpulseValue, ParseWarning,
};
use crate::model::impulse::{
    DuplicateAction, DuplicateCheck, ImpulseEnvelope, ImpulseField, ImpulseInstrument, ImpulsePan,
    KeyboardEntry, NewNoteAction, PitchEnvelopeTarget,
};

const RECORD_BYTES: usize = 554;
const AT: usize = 16;
const INSTRUMENT_MODE: u16 = 0x0004;

pub(super) fn file_with(fill: &dyn Fn(&mut [u8])) -> Vec<u8> {
    let mut bytes = vec![0_u8; AT + RECORD_BYTES];
    if let Some(record) = bytes.get_mut(AT..) {
        if let Some(magic) = record.get_mut(..4) {
            magic.copy_from_slice(b"IMPI");
        }
        fill(record);
    }
    bytes
}

pub(super) fn put(record: &mut [u8], offset: usize, value: &[u8]) {
    for (slot, &byte) in record.iter_mut().skip(offset).zip(value) {
        *slot = byte;
    }
}

pub(super) fn read_one(bytes: &[u8], compatible_with: u16) -> Option<ImpulseInstrument> {
    read_with_warnings(bytes, compatible_with).0
}

pub(super) fn read_with_warnings(
    bytes: &[u8],
    compatible_with: u16,
) -> (Option<ImpulseInstrument>, Vec<ParseWarning>) {
    let header = ItHeader {
        flags: INSTRUMENT_MODE,
        compatible_with,
        instruments: vec![u32::try_from(AT).unwrap_or(0)],
        ..ItHeader::for_tests()
    };
    let mut warnings = Vec::new();
    let read = read_instruments(bytes, &header, &mut warnings);
    (
        read.and_then(|all| all.first().cloned().flatten()),
        warnings,
    )
}

fn envelope_block(flags: u8, bounds: [u8; 4], nodes: &[(i8, u16)]) -> Vec<u8> {
    let mut block = vec![flags, u8::try_from(nodes.len()).unwrap_or(0)];
    block.extend_from_slice(&bounds);
    for &(value, tick) in nodes {
        block.extend_from_slice(&value.to_le_bytes());
        block.extend_from_slice(&tick.to_le_bytes());
    }
    block
}

pub(super) const FIRST: InstrumentPart = InstrumentPart(core::num::NonZeroU8::MIN);

fn past(field: ImpulseField, stated: i32) -> Result<ParseWarning, DiagnosticsModelError> {
    Ok(ParseWarning::ImpulseValueOutOfRange {
        what: FilePart::Instrument(FIRST),
        value: OutOfRangeImpulseValue::new(field, stated)?,
    })
}

pub(super) fn values(envelope: Option<&ImpulseEnvelope>) -> Vec<(u16, u8)> {
    envelope
        .map(|e| e.nodes().iter().map(|n| (n.tick, n.value.get())).collect())
        .unwrap_or_default()
}

#[test]
fn a_new_format_record_reads_its_fields_within_impulse_trackers_ranges()
-> Result<(), DiagnosticsModelError> {
    let bytes = file_with(&|r| {
        put(r, 0x11, &[1, 2, 2]);
        put(r, 0x14, &256_u16.to_le_bytes());
        put(r, 0x16, &[0xf8, 48, 100, 100, 50, 20]);
        put(r, 0x20, b"\0Lead");
        put(r, 0x3a, &[0x80 | 90, 0x40]);
    });
    let (Some(lead), quiet) = read_with_warnings(&bytes, 0x0214) else {
        unreachable!("an instrument-mode file reads its instruments")
    };
    assert_eq!(quiet, []);
    let parts = lead.parts();
    assert_eq!(parts.name.as_ref(), " Lead");
    assert_eq!(
        (
            parts.new_note_action,
            parts.duplicate_check,
            parts.duplicate_action
        ),
        (
            NewNoteAction::Continue,
            DuplicateCheck::Sample,
            DuplicateAction::NoteFade
        )
    );
    assert_eq!(
        (
            parts.fadeout,
            parts.pitch_pan_separation,
            parts.pitch_pan_center,
            parts.global_volume
        ),
        (256, -8, 48, 100)
    );
    assert_eq!(parts.pan.map(ImpulsePan::position), Some(None));
    assert_eq!((parts.volume_swing, parts.pan_swing), (50, 20));
    assert_eq!(
        (parts.filter_cutoff, parts.filter_resonance),
        (Some(90), None)
    );

    let past = file_with(&|r| {
        put(r, 0x11, &[7, 4, 5]);
        put(r, 0x14, &2_000_u16.to_le_bytes());
        put(r, 0x16, &[40, 130, 200, 70, 150, 100]);
    });
    let (Some(clamped), repaired) = read_with_warnings(&past, 0x0214) else {
        unreachable!("an instrument-mode file reads its instruments")
    };
    assert_eq!(
        repaired,
        [
            self::past(ImpulseField::Fadeout, 2_000)?,
            self::past(ImpulseField::PitchPanSeparation, 40)?,
            self::past(ImpulseField::PitchPanCenter, 130)?,
            self::past(ImpulseField::InstrumentGlobalVolume, 200)?,
            self::past(ImpulseField::VolumeSwing, 150)?,
            self::past(ImpulseField::PanSwing, 100)?,
        ]
    );
    let parts = clamped.parts();
    assert_eq!(
        (
            parts.new_note_action,
            parts.duplicate_check,
            parts.duplicate_action
        ),
        (
            NewNoteAction::Cut,
            DuplicateCheck::Off,
            DuplicateAction::Cut
        )
    );
    assert_eq!(
        (
            parts.fadeout,
            parts.pitch_pan_separation,
            parts.pitch_pan_center,
            parts.global_volume
        ),
        (1024, 32, 119, 128)
    );
    assert_eq!(parts.pan.map(ImpulsePan::get), Some(32));
    assert_eq!((parts.volume_swing, parts.pan_swing), (100, 64));
    let unused_pan = file_with(&|r| put(r, 0x19, &[0x80 | 20]));
    assert_eq!(
        read_one(&unused_pan, 0x0214).and_then(|i| i.parts().pan),
        None
    );
    let negative = file_with(&|r| put(r, 0x16, &[0xd8]));
    let (instrument, repaired) = read_with_warnings(&negative, 0x0214);
    assert_eq!(
        instrument.map(|i| i.parts().pitch_pan_separation),
        Some(-32)
    );
    assert_eq!(
        repaired,
        [self::past(ImpulseField::PitchPanSeparation, -40)?]
    );
    Ok(())
}

#[test]
fn each_new_format_action_and_check_byte_reads_in_the_file_s_order_and_past_it_as_the_default() {
    let new_format = |bytes: [u8; 3]| {
        read_one(&file_with(&|r| put(r, 0x11, &bytes)), 0x0214).map(|i| {
            let parts = i.parts();
            (
                parts.new_note_action,
                parts.duplicate_check,
                parts.duplicate_action,
            )
        })
    };
    let actions: Vec<_> = (0..=4)
        .map(|byte| new_format([byte, 0, 0]).map(|(action, _, _)| action))
        .collect();
    assert_eq!(
        actions,
        [
            NewNoteAction::Cut,
            NewNoteAction::Continue,
            NewNoteAction::NoteOff,
            NewNoteAction::NoteFade,
            NewNoteAction::Cut
        ]
        .map(Some)
    );
    let checks: Vec<_> = (0..=4)
        .map(|byte| new_format([0, byte, 0]).map(|(_, check, _)| check))
        .collect();
    assert_eq!(
        checks,
        [
            DuplicateCheck::Off,
            DuplicateCheck::Note,
            DuplicateCheck::Sample,
            DuplicateCheck::Instrument,
            DuplicateCheck::Off
        ]
        .map(Some)
    );
    let duplicates: Vec<_> = (0..=3)
        .map(|byte| new_format([0, 0, byte]).map(|(_, _, action)| action))
        .collect();
    assert_eq!(
        duplicates,
        [
            DuplicateAction::Cut,
            DuplicateAction::NoteOff,
            DuplicateAction::NoteFade,
            DuplicateAction::Cut
        ]
        .map(Some)
    );
}

#[test]
fn the_keyboard_maps_each_key_and_keeps_samples_past_the_modules() {
    let bytes = file_with(&|r| {
        put(r, 0x40, &[60, 1, 61, 3, 254, 0, 12, 9]);
    });
    let Some(mapped) = read_one(&bytes, 0x0214) else {
        unreachable!("an instrument-mode file reads its instruments")
    };
    let keys = mapped.parts().keyboard;
    assert_eq!(
        keys.get(..4),
        Some(
            &[
                KeyboardEntry {
                    note: 60,
                    sample: 1
                },
                KeyboardEntry {
                    note: 61,
                    sample: 3
                },
                KeyboardEntry {
                    note: 254,
                    sample: 0
                },
                KeyboardEntry {
                    note: 12,
                    sample: 9
                },
            ][..]
        )
    );
    assert_eq!(keys.get(119), Some(&KeyboardEntry { note: 0, sample: 0 }));
}

#[test]
fn envelopes_read_their_nodes_loops_carry_and_filter_flag() {
    let bytes = file_with(&|r| {
        put(
            r,
            0x130,
            &envelope_block(0x0f, [0, 1, 1, 2], &[(64, 0), (32, 10), (0, 20)]),
        );
        put(
            r,
            0x182,
            &envelope_block(0x01, [0, 0, 0, 0], &[(-32, 0), (32, 4), (96, 8), (40, 12)]),
        );
        put(
            r,
            0x1d4,
            &envelope_block(0x83, [3, 9, 0, 0], &[(0, 5), (8, 10), (16, 4)]),
        );
    });
    let (Some(enveloped), repaired) = read_with_warnings(&bytes, 0x0214) else {
        unreachable!("an instrument-mode file reads its instruments")
    };
    assert_eq!(
        repaired,
        ClampedEnvelopePoints::new(2)
            .map(|points| ParseWarning::EnvelopeValueOutOfRange {
                what: FIRST,
                envelope: EnvelopeName::Panning,
                points,
            })
            .into_iter()
            .chain([ParseWarning::EnvelopeLoopCut {
                what: FIRST,
                envelope: EnvelopeName::Pitch,
                loop_name: LoopName::Loop,
            }])
            .collect::<Vec<_>>(),
        "the pan envelope's 96 and 40 lie past +32, the pitch envelope's loop 3..=9 past its last node"
    );
    let parts = enveloped.parts();
    let volume = parts.volume_envelope.as_ref();
    assert_eq!(values(volume), [(0, 64), (10, 32), (20, 0)]);
    assert!(volume.is_some_and(|e| e.enabled() && e.carry()));
    let bounds = |e: Option<&ImpulseEnvelope>| {
        e.map(|e| {
            (
                e.loop_range().map(|l| (l.start(), l.end())),
                e.sustain_loop().map(|l| (l.start(), l.end())),
            )
        })
    };
    assert_eq!(bounds(volume), Some((Some((0, 1)), Some((1, 2)))));
    assert_eq!(
        values(parts.pan_envelope.as_ref()),
        [(0, 0), (4, 64), (8, 0), (12, 64)]
    );
    let pitch = parts.pitch_envelope.as_ref();
    assert_eq!(
        parts.pitch_envelope_target,
        PitchEnvelopeTarget::FilterCutoff
    );
    assert_eq!(values(pitch), [(0, 32), (10, 40), (260, 48)]);
    assert_eq!(bounds(pitch), Some((Some((2, 2)), None)));
    let empty = file_with(&|r| put(r, 0x130, &envelope_block(0x01, [0, 0, 0, 0], &[])));
    assert!(read_one(&empty, 0x0214).is_some_and(|i| i.parts().volume_envelope.is_none()));
}

#[test]
fn a_new_format_volume_node_past_64_plays_at_64_and_warns() -> Result<(), DiagnosticsModelError> {
    let bytes = file_with(&|r| {
        put(
            r,
            0x130,
            &envelope_block(0x01, [0; 4], &[(64, 0), (80, 10)]),
        );
    });
    let (instrument, warnings) = read_with_warnings(&bytes, 0x0214);
    assert_eq!(
        values(
            instrument
                .as_ref()
                .and_then(|i| i.parts().volume_envelope.as_ref())
        ),
        [(0, 64), (10, 64)]
    );
    assert_eq!(
        warnings,
        [ParseWarning::EnvelopeValueOutOfRange {
            what: FIRST,
            envelope: EnvelopeName::Volume,
            points: ClampedEnvelopePoints::new(1)?,
        }]
    );
    Ok(())
}

#[test]
fn slots_the_file_lacks_hold_no_instrument_and_unsigned_records_take_the_defaults() {
    let bytes = file_with(&|_| {});
    let sample_mode = ItHeader {
        instruments: vec![u32::try_from(AT).unwrap_or(0)],
        ..ItHeader::for_tests()
    };
    let mut warnings = Vec::new();
    assert!(read_instruments(&bytes, &sample_mode, &mut warnings).is_none());
    let unsigned = file_with(&|r| put(r, 0, b"XXXX"));
    let at = u32::try_from(AT).unwrap_or(0);
    let header = |instruments: Vec<u32>| ItHeader {
        flags: INSTRUMENT_MODE,
        instruments,
        ..ItHeader::for_tests()
    };
    assert!(read_instruments(&unsigned, &header(vec![0, 0]), &mut warnings).is_none());
    let trailing = read_instruments(&unsigned, &header(vec![at, 0]), &mut warnings);
    assert_eq!(trailing.map(|slots| slots.len()), Some(1));
    let Some(slots) = read_instruments(&unsigned, &header(vec![0, at]), &mut warnings) else {
        unreachable!("an instrument-mode file holding an instrument reads its instruments")
    };
    assert!(warnings.is_empty());
    assert_eq!(slots.len(), 2);
    assert!(slots.first().is_some_and(Option::is_none));
    for slot in slots.iter().flatten() {
        let parts = slot.parts();
        assert!(parts.keyboard.iter().all(|key| key.sample == 0));
        assert_eq!(
            (parts.fadeout, parts.global_volume, parts.pan),
            (8, 128, None)
        );
        assert!(parts.volume_envelope.is_none());
    }
    assert_eq!(
        slots
            .get(1)
            .and_then(Option::as_ref)
            .map(|s| s.parts().keyboard.get(60).map(|k| k.note)),
        Some(Some(60))
    );
}

#[test]
fn node_ticks_take_a_missing_high_byte_from_the_tick_before_then_never_fall() {
    let ticks = |nodes: &[(i8, u16)]| {
        let bytes = file_with(&|r| put(r, 0x130, &envelope_block(0x01, [0; 4], nodes)));
        read_one(&bytes, 0x0214)
            .map(|i| values(i.parts().volume_envelope.as_ref()))
            .unwrap_or_default()
            .into_iter()
            .map(|(tick, _)| tick)
            .collect::<Vec<_>>()
    };
    assert_eq!(ticks(&[(64, 10), (0, 4)]), [0, 260]);
    assert_eq!(
        ticks(&[(64, 0), (32, 0x300), (16, 0x200), (0, 0x50)]),
        [0, 0x300, 0x300, 0x300]
    );
    assert_eq!(ticks(&[(64, 0), (32, 20), (0, 10)]), [0, 20, 266]);
}

#[test]
fn openmpt_keyboard_high_bytes_name_samples_past_the_255_the_module_holds() {
    let key_sample = |marker: &[u8; 4]| {
        let mut bytes = file_with(&|r| {
            put(r, 0x40, &[60, 44, 61, 45]);
            put(r, 0x226, marker);
        });
        bytes.extend_from_slice(&[1, 0]);
        bytes.resize(AT + RECORD_BYTES + 120, 0);
        read_one(&bytes, 0x0214).map(|i| {
            let keys = &i.parts().keyboard;
            (
                keys.first().map(|k| k.sample),
                keys.get(1).map(|k| k.sample),
            )
        })
    };
    assert_eq!(key_sample(b"XTPM"), Some((Some(0), Some(45))));
    assert_eq!(key_sample(b"MPTX"), Some((Some(0), Some(45))));
    assert_eq!(key_sample(b"\0\0\0\0"), Some((Some(44), Some(45))));
}

#[test]
fn a_record_the_file_cuts_short_is_no_instrument_and_warns() {
    let mut bytes = file_with(&|r| put(r, 0x11, &[1, 2, 2]));
    bytes.truncate(AT + 100);
    let (cut, warnings) = read_with_warnings(&bytes, 0x0214);
    assert!(cut.is_none());
    assert_eq!(
        warnings,
        [ParseWarning::Truncated {
            what: FilePart::Instrument(InstrumentPart(core::num::NonZeroU8::MIN))
        }]
    );
    let (_, whole) = read_with_warnings(&file_with(&|_| {}), 0x0214);
    assert!(whole.is_empty());
}

#[test]
fn node_counts_past_25_old_fadeouts_and_old_node_values_past_64_warn()
-> Result<(), DiagnosticsModelError> {
    let many = file_with(&|r| put(r, 0x182, &[0x01, 30]));
    let (Some(instrument), repaired) = read_with_warnings(&many, 0x0214) else {
        unreachable!("an instrument-mode file reads its instruments")
    };
    assert_eq!(values(instrument.parts().pan_envelope.as_ref()).len(), 25);
    assert_eq!(
        repaired,
        [ParseWarning::EnvelopePointsOutOfRange {
            what: FIRST,
            envelope: EnvelopeName::Panning,
            points: ExcessEnvelopePoints::new(30, 25)?,
        }]
    );
    let old = file_with(&|r| {
        put(r, 0x11, &[0x01]);
        put(r, 0x18, &600_u16.to_le_bytes());
        put(r, 0x1f8, &[0, 80, 10, 32, 0xff, 0xff]);
    });
    let (Some(instrument), repaired) = read_with_warnings(&old, 0x0100) else {
        unreachable!("an instrument-mode file reads its instruments")
    };
    assert_eq!(instrument.parts().fadeout, 1024);
    assert_eq!(
        values(instrument.parts().volume_envelope.as_ref()),
        [(0, 64), (10, 32)]
    );
    assert_eq!(
        repaired,
        [
            past(ImpulseField::Fadeout, 1_200)?,
            ParseWarning::EnvelopeValueOutOfRange {
                what: FIRST,
                envelope: EnvelopeName::Volume,
                points: ClampedEnvelopePoints::new(1)?,
            },
        ],
        "an old fadeout of 600 is 1200 in the new format's steps"
    );
    Ok(())
}
