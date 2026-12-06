use alloc::vec;
use alloc::vec::Vec;

use crate::formats::it::instruments_tests::{
    FIRST, file_with, put, read_one, read_with_warnings, values,
};
use crate::model::diagnostics::{EnvelopeName, LoopName, ParseWarning};
use crate::model::impulse::{DuplicateAction, DuplicateCheck, KeyboardEntry, NewNoteAction};

#[test]
fn an_old_format_record_reads_its_volume_envelope_and_halved_fadeout() {
    let bytes = file_with(&|r| {
        put(r, 0x11, &[0x07, 0, 1, 1, 5]);
        put(r, 0x18, &32_u16.to_le_bytes());
        put(r, 0x1a, &[2, 1]);
        put(r, 0x20, b"Old");
        put(r, 0x40, &[48, 2]);
        put(r, 0x1f8, &[0, 64, 10, 32, 30, 0, 0xff, 0xff, 40, 40]);
    });
    let (Some(old), repaired) = read_with_warnings(&bytes, 0x0100) else {
        unreachable!("an instrument-mode file reads its instruments")
    };
    assert_eq!(
        repaired,
        [ParseWarning::EnvelopeLoopOutOfRange {
            what: FIRST,
            envelope: EnvelopeName::Volume,
            loop_name: LoopName::Sustain,
            loop_start: 1,
            loop_end: 5,
        }],
        "the sustain loop 1..=5 runs past the three nodes"
    );
    let parts = old.parts();
    assert_eq!(parts.name.as_ref(), "Old");
    assert_eq!(parts.fadeout, 64);
    assert_eq!(
        (
            parts.new_note_action,
            parts.duplicate_check,
            parts.duplicate_action
        ),
        (
            NewNoteAction::NoteOff,
            DuplicateCheck::Note,
            DuplicateAction::Cut
        )
    );
    assert_eq!(
        (parts.global_volume, parts.pan, parts.pitch_pan_center),
        (128, None, 60)
    );
    assert_eq!(
        parts.keyboard.first(),
        Some(&KeyboardEntry {
            note: 48,
            sample: 2
        })
    );
    let volume = parts.volume_envelope.as_ref();
    assert_eq!(values(volume), [(0, 64), (10, 32), (30, 0)]);
    assert!(
        volume
            .is_some_and(|e| e.enabled() && e.loop_range().is_some() && e.sustain_loop().is_none())
    );
    assert!(parts.pan_envelope.is_none() && parts.pitch_envelope.is_none());
}

#[test]
fn an_old_format_loop_ending_on_the_last_node_is_kept_and_one_past_it_dropped() {
    let old = |loop_end: u8| {
        let bytes = file_with(&|r| {
            put(r, 0x11, &[0x03, 0, loop_end]);
            put(r, 0x1f8, &[0, 64, 10, 32, 20, 0, 0xff, 0xff]);
        });
        let (instrument, warnings) = read_with_warnings(&bytes, 0x0100);
        let looped = instrument
            .as_ref()
            .and_then(|i| i.parts().volume_envelope.as_ref())
            .map(|e| e.loop_range().is_some());
        (looped, warnings)
    };
    assert_eq!(old(2), (Some(true), Vec::new()));
    assert_eq!(
        old(3),
        (
            Some(false),
            vec![ParseWarning::EnvelopeLoopOutOfRange {
                what: FIRST,
                envelope: EnvelopeName::Volume,
                loop_name: LoopName::Loop,
                loop_start: 0,
                loop_end: 3,
            }]
        )
    );
}

#[test]
fn old_format_ticks_are_bytes_kept_rising_and_end_at_a_0xff_tick() {
    let old = |nodes: &[u8], duplicate_check: u8| {
        let bytes = file_with(&|r| {
            put(r, 0x11, &[0x01]);
            put(r, 0x1b, &[duplicate_check]);
            put(r, 0x1f8, nodes);
        });
        read_one(&bytes, 0x0100)
    };
    let rising = old(&[0, 64, 20, 32, 10, 0, 0xff, 0xff], 0);
    assert_eq!(
        values(
            rising
                .as_ref()
                .and_then(|i| i.parts().volume_envelope.as_ref())
        ),
        [(0, 64), (20, 32), (20, 0)]
    );
    let ended = old(&[0, 64, 10, 32, 0xff, 20, 30, 0], 0);
    assert_eq!(
        values(
            ended
                .as_ref()
                .and_then(|i| i.parts().volume_envelope.as_ref())
        ),
        [(0, 64), (10, 32)]
    );
    let checks: Vec<_> = (0..=4)
        .map(|byte| old(&[0xff, 0xff], byte).map(|i| i.parts().duplicate_check))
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
}

#[test]
fn an_old_format_action_byte_reads_in_the_file_s_order_and_past_it_as_a_cut() {
    let actions: Vec<_> = (0..=4)
        .map(|byte| {
            read_one(&file_with(&|r| put(r, 0x1a, &[byte])), 0x0100)
                .map(|i| i.parts().new_note_action)
        })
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
}
