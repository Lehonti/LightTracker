use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::playback::impulse::crafted::{
    C5, C5_SPEED, Cell, ENVELOPE_CARRY, ENVELOPE_ON, ENVELOPE_SUSTAIN, INSTRUMENTS,
    PAN_ENVELOPE_AT, PITCH_ENVELOPE_AT, RATE, VOLUME_ENVELOPE_AT, command, file_with, instrument,
    play, same, step, ticks, voice, with_envelope, with_fadeout,
};
use crate::playback::impulse::tables::LINEAR_SLIDE_UP;
use crate::playback::state::EngineState;

fn keys() -> Vec<u8> {
    instrument(|key| (key, 1))
}

fn instrumented(speed: u8, record: Vec<u8>, rows: Vec<Vec<Cell>>) -> Vec<u8> {
    file_with(INSTRUMENTS, speed, &[0, 255], &[rows], 256, &[record])
}

const OFF: Cell = Cell {
    note: Some(255),
    instrument: None,
    volume: None,
    effect: None,
};

fn level(state: &EngineState) -> Result<f64, String> {
    state
        .channels
        .first()
        .map(|channel| channel.level)
        .ok_or_else(|| String::from("no engine channel"))
}

fn levels(bytes: &[u8], count: usize) -> Result<Vec<f64>, String> {
    ticks(bytes, count, level)
}

fn equal(seen: &[f64], expected: &[f64]) -> bool {
    seen.len() == expected.len() && seen.iter().zip(expected).all(|(&a, &b)| same(a, b))
}

#[test]
fn the_volume_envelope_draws_lines_between_nodes_and_its_end_on_zero_cuts_the_note()
-> Result<(), String> {
    let record = with_envelope(
        keys(),
        VOLUME_ENVELOPE_AT,
        ENVELOPE_ON,
        [0; 4],
        &[(64, 0), (0, 4)],
    );
    let bytes = instrumented(8, record, vec![vec![play(C5)]]);
    assert!(equal(
        &levels(&bytes, 6)?,
        &[1.0, 0.75, 0.5, 0.25, 0.0, 0.0]
    ));
    let fades = ticks(&bytes, 6, |state| {
        voice(state, 0).map(|v| (v.note_fade, v.fade_volume))
    })?;
    let mut expected = vec![(false, 65_536); 5];
    expected.push((true, 0));
    assert_eq!(fades, expected);
    Ok(())
}

#[test]
fn the_sustain_loop_holds_until_the_tick_after_a_note_off_then_the_envelope_plays_out()
-> Result<(), String> {
    let record = with_envelope(
        keys(),
        VOLUME_ENVELOPE_AT,
        ENVELOPE_ON | ENVELOPE_SUSTAIN,
        [0, 0, 1, 2],
        &[(64, 0), (32, 2), (16, 4), (0, 6)],
    );
    let bytes = instrumented(
        5,
        record,
        vec![vec![play(C5)], vec![OFF], vec![Cell::default()]],
    );
    let expected = [
        1.0, 0.75, 0.5, 0.375, 0.25, 0.5, 0.375, 0.25, 0.125, 0.0, 0.0,
    ];
    assert!(equal(&levels(&bytes, 11)?, &expected));
    Ok(())
}

#[test]
fn a_carried_envelope_goes_on_through_a_new_note_and_one_without_carry_starts_again()
-> Result<(), String> {
    let bare = Cell {
        note: Some(C5),
        ..Cell::default()
    };
    for second in [bare, play(C5)] {
        let rows = vec![vec![play(C5)], vec![second]];
        for (flags, expected) in [
            (ENVELOPE_ON | ENVELOPE_CARRY, [1.0, 0.875, 0.75, 0.625]),
            (ENVELOPE_ON, [1.0, 0.875, 1.0, 0.875]),
        ] {
            let record = with_envelope(
                keys(),
                VOLUME_ENVELOPE_AT,
                flags,
                [0; 4],
                &[(64, 0), (0, 8)],
            );
            assert!(equal(
                &levels(&instrumented(2, record, rows.clone()), 4)?,
                &expected
            ));
        }
    }
    Ok(())
}

#[test]
fn a_note_after_a_cut_starts_a_carried_envelope_again() -> Result<(), String> {
    let cut = Cell {
        note: Some(254),
        ..Cell::default()
    };
    let bare = Cell {
        note: Some(C5),
        ..Cell::default()
    };
    let record = with_envelope(
        keys(),
        VOLUME_ENVELOPE_AT,
        ENVELOPE_ON | ENVELOPE_CARRY,
        [0; 4],
        &[(64, 0), (0, 8)],
    );
    let rows = vec![vec![play(C5)], vec![cut], vec![bare]];
    let played = levels(&instrumented(2, record, rows), 6)?;
    assert!(
        equal(&played, &[1.0, 0.875, 0.0, 0.0, 1.0, 0.875]),
        "{played:?}"
    );
    Ok(())
}

#[test]
fn the_pan_envelope_swings_toward_the_nearer_edge() -> Result<(), String> {
    let record = with_envelope(
        keys(),
        PAN_ENVELOPE_AT,
        ENVELOPE_ON,
        [0; 4],
        &[(-32, 0), (32, 4)],
    );
    let pans = ticks(&instrumented(5, record, vec![vec![play(C5)]]), 5, |state| {
        state
            .channels
            .first()
            .map(|channel| channel.pan)
            .ok_or_else(|| String::from("no engine channel"))
    })?;
    assert!(equal(&pans, &[0.0, 64.0, 128.0, 192.0, 255.0]));
    Ok(())
}

#[test]
fn the_pitch_envelope_bends_by_sixteenths_of_a_semitone_up_to_255() -> Result<(), String> {
    let record = with_envelope(
        keys(),
        PITCH_ENVELOPE_AT,
        ENVELOPE_ON,
        [0; 4],
        &[(0, 0), (32, 2)],
    );
    let steps = ticks(&instrumented(3, record, vec![vec![play(C5)]]), 3, |state| {
        step(state, 0)
    })?;
    let bent = |steps: usize| -> Result<f64, String> {
        let ratio = LINEAR_SLIDE_UP
            .get(steps)
            .copied()
            .ok_or("the table holds it")?;
        let frequency = C5_SPEED * i64::from(ratio) / 65_536;
        Ok(f64::from(i32::try_from(frequency).map_err(|err| alloc::format!("{err}"))?) / RATE)
    };
    assert!(equal(&steps, &[bent(0)?, bent(128)?, bent(255)?]));
    Ok(())
}

#[test]
fn a_note_off_without_a_volume_envelope_fades_by_the_instruments_step() -> Result<(), String> {
    let record = with_fadeout(keys(), 512);
    let bytes = instrumented(2, record, vec![vec![play(C5)], vec![OFF]]);
    assert!(equal(&levels(&bytes, 4)?, &[1.0, 1.0, 0.5, 0.0]));
    Ok(())
}

#[test]
fn s77_pauses_an_envelope_that_s78_starts_from_its_first_tick() -> Result<(), String> {
    let record = with_envelope(
        keys(),
        VOLUME_ENVELOPE_AT,
        ENVELOPE_ON,
        [0; 4],
        &[(64, 0), (0, 4)],
    );
    let rows = vec![vec![play(C5).with(b'S', 0x77)], vec![command(b'S', 0x78)]];
    assert!(equal(
        &levels(&instrumented(2, record, rows), 4)?,
        &[1.0, 1.0, 1.0, 0.75]
    ));
    Ok(())
}
