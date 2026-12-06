use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::playback::impulse::crafted::{
    C5, C5_SPEED, Cell, INSTRUMENTS, LINEAR, RATE, command, file_with, instrument, play, same,
    slid, song, step, ticks, voice,
};
use crate::playback::impulse::frequency::{Slid, note_frequency, slide};
use crate::playback::impulse::tables::LINEAR_SLIDE_UP;
use crate::tables::SCREAM_TRACKER_FINETUNE_RATES;

fn amiga(frequency: i64, amount: i32) -> Option<i64> {
    match slide(frequency, amount, false) {
        Slid::To(slid) => Some(slid),
        Slid::PastTop => None,
    }
}

const fn bare(note: u8) -> Cell {
    Cell {
        note: Some(note),
        instrument: None,
        volume: None,
        effect: None,
    }
}

#[test]
fn period_slides_move_by_periods_and_one_past_the_top_cuts_the_note() -> Result<(), String> {
    let rows = vec![
        vec![play(C5).with(b'F', 0x10)],
        vec![command(b'E', 0x10)],
        vec![command(b'F', 0xdf)],
    ];
    let seen = ticks(&song(0, 3, rows), 9, |state| {
        voice(state, 0).map(|v| (v.frequency, v.stopped))
    })?;
    let up = amiga(C5_SPEED, 64).ok_or("C-5 slides")?;
    let top = amiga(up, 64).ok_or("C-5 slides")?;
    let down = amiga(top, -64).ok_or("C-5 slides")?;
    let back = amiga(down, -64).ok_or("C-5 slides")?;
    let high = amiga(back, 4 * 0xdf).ok_or("one slide up stays below the top")?;
    assert_eq!(amiga(high, 4 * 0xdf), None);
    let frequencies: Vec<i64> = seen.iter().map(|&(frequency, _)| frequency).collect();
    assert_eq!(
        frequencies,
        [C5_SPEED, up, top, top, down, back, back, high, 0]
    );
    assert_eq!(seen.last().map(|&(_, stopped)| stopped), Some(true));
    Ok(())
}

#[test]
fn a_tone_portamento_stops_at_its_target_even_past_the_mod_range_top() -> Result<(), String> {
    let rows = vec![
        vec![play(C5), play(108)],
        vec![bare(C5 + 12).with(b'G', 0xff), bare(119).with(b'G', 0xff)],
    ];
    let seen = ticks(&song(0, 3, rows), 6, |state| {
        Ok((voice(state, 0)?.frequency, voice(state, 1)?.frequency))
    })?;
    let (low, high) = (note_frequency(109, 8_363), note_frequency(120, 8_363));
    assert_eq!(amiga(low, 4 * 0xff), None);
    assert!(amiga(C5_SPEED, 4 * 0xff).is_some_and(|slid| slid > 2 * C5_SPEED));
    assert_eq!(
        seen,
        [
            (C5_SPEED, low),
            (C5_SPEED, low),
            (C5_SPEED, low),
            (C5_SPEED, low),
            (2 * C5_SPEED, high),
            (2 * C5_SPEED, high)
        ]
    );
    Ok(())
}

#[test]
fn glissando_plays_the_note_at_or_above_the_slid_frequency() -> Result<(), String> {
    let rows = vec![
        vec![play(C5).with(b'S', 0x11)],
        vec![bare(C5 + 2).with(b'G', 0x04)],
    ];
    let seen = ticks(&song(LINEAR, 3, rows), 6, |state| {
        Ok((voice(state, 0)?.frequency, step(state, 0)?))
    })?;
    let once = slid(C5_SPEED, 16);
    let twice = slid(once, 16);
    let sharp = note_frequency(62, 8_363);
    assert!(twice < sharp);
    let expected = [
        (C5_SPEED, C5_SPEED),
        (C5_SPEED, C5_SPEED),
        (C5_SPEED, C5_SPEED),
        (C5_SPEED, C5_SPEED),
        (once, sharp),
        (twice, sharp),
    ];
    assert_eq!(seen.len(), expected.len());
    for (&(stored, played), (want_stored, want_played)) in seen.iter().zip(expected) {
        assert_eq!(stored, want_stored);
        let heard = f64::from(i32::try_from(want_played).map_err(|err| format!("{err}"))?) / RATE;
        assert!(same(played, heard));
    }
    Ok(())
}

#[test]
fn s2x_sets_the_c5_speed_of_the_playing_note_until_the_next_note() -> Result<(), String> {
    let rows = vec![
        vec![play(C5)],
        vec![command(b'S', 0x2f)],
        vec![play(C5 + 12)],
    ];
    let seen = ticks(&song(0, 2, rows), 6, |state| {
        voice(state, 0).map(|v| (v.frequency, v.c5_speed))
    })?;
    assert_eq!(SCREAM_TRACKER_FINETUNE_RATES.get(15), Some(&8_757));
    assert_eq!(
        seen,
        [
            (C5_SPEED, 8_363),
            (C5_SPEED, 8_363),
            (8_757, 8_757),
            (8_757, 8_757),
            (2 * C5_SPEED, 8_363),
            (2 * C5_SPEED, 8_363)
        ]
    );
    Ok(())
}

#[test]
fn arpeggio_cycles_afresh_in_each_pattern_delay_repetition() -> Result<(), String> {
    let rows = vec![vec![play(C5).with(b'J', 0x37), command(b'S', 0xe1)]];
    let steps = ticks(&song(LINEAR, 4, rows), 8, |state| step(state, 0))?;
    let up = |semitones: usize| -> Result<f64, String> {
        let ratio = LINEAR_SLIDE_UP
            .get(semitones * 16)
            .copied()
            .ok_or("the table holds the semitone")?;
        let frequency = (C5_SPEED * i64::from(ratio) + 32_768) / 65_536;
        Ok(f64::from(i32::try_from(frequency).map_err(|err| format!("{err}"))?) / RATE)
    };
    let (base, third, fifth) = (8_363.0 / RATE, up(3)?, up(7)?);
    let expected = [base, third, fifth, base, base, third, fifth, base];
    assert_eq!(steps.len(), expected.len());
    assert!(
        steps
            .iter()
            .zip(expected)
            .all(|(&step, want)| same(step, want))
    );
    Ok(())
}

#[test]
fn a_note_plays_the_keyboards_note_and_an_empty_key_leaves_the_last_note_playing()
-> Result<(), String> {
    let keyboard = instrument(|key| match key {
        62 => (62, 0),
        _ => (key.saturating_add(12).min(119), 1),
    });
    let rows = vec![vec![play(C5)], vec![play(C5 + 2)], vec![play(C5 - 1)]];
    let bytes = file_with(INSTRUMENTS, 2, &[0, 255], &[rows], 256, &[keyboard]);
    let seen = ticks(&bytes, 6, |state| {
        voice(state, 0).map(|v| (v.note, v.frequency, v.instrument, v.sample))
    })?;
    let b5 = note_frequency(72, 8_363);
    assert_eq!(
        seen,
        [
            (61, 2 * C5_SPEED, 1, 1),
            (61, 2 * C5_SPEED, 1, 1),
            (61, 2 * C5_SPEED, 1, 1),
            (61, 2 * C5_SPEED, 1, 1),
            (60, b5, 1, 1),
            (60, b5, 1, 1)
        ]
    );
    Ok(())
}
