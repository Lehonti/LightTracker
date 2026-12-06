use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::playback::impulse::crafted::{
    C5, INSTRUMENTS, command, engine, file_with, instrument, play, ticks, voice, with_bytes,
};
use crate::playback::impulse::frequency::random_swing;

const PITCH_PAN_AT: usize = 0x16;
const SWINGS_AT: usize = 0x1a;

#[test]
fn pitch_pan_separation_moves_each_note_from_the_centers_pan_until_a_pan_command_moves_the_pan()
-> Result<(), String> {
    let record = with_bytes(instrument(|key| (key, 1)), PITCH_PAN_AT, &[8, 60]);
    let rows = vec![
        vec![play(C5)],
        vec![play(C5 + 2)],
        vec![play(C5 - 1)],
        vec![command(b'X', 0x40)],
        vec![play(C5 + 2)],
    ];
    let bytes = file_with(INSTRUMENTS, 1, &[0, 255], &[rows], 256, &[record]);
    let pans = ticks(&bytes, 5, |state| voice(state, 0).map(|v| v.pan))?;
    assert_eq!(pans, [128, 136, 124, 64, 72]);
    Ok(())
}

#[test]
fn the_swings_draw_volume_then_pan_for_each_new_note_by_impulse_trackers_formulas()
-> Result<(), String> {
    let record = with_bytes(instrument(|key| (key, 1)), SWINGS_AT, &[100, 32]);
    let bytes = file_with(
        INSTRUMENTS,
        1,
        &[0, 255],
        &[vec![vec![play(C5)]; 6]],
        256,
        &[record],
    );
    let mut seed = engine(&bytes)?
        .impulse
        .as_deref()
        .map(|impulse| impulse.seed)
        .ok_or("an Impulse Tracker module")?;
    let expected: Vec<(i16, i16)> = (0..6)
        .map(|_| {
            let volume = (random_swing(&mut seed) * 100 / 64 + 1) * 64 / 199;
            let pan = random_swing(&mut seed) * 32 * 4 / 128;
            (
                i16::try_from(volume).unwrap_or(i16::MAX),
                i16::try_from(pan).unwrap_or(i16::MAX),
            )
        })
        .collect();
    let swings = ticks(&bytes, 6, |state| {
        voice(state, 0).map(|v| (v.volume_swing, v.pan_swing))
    })?;
    assert_eq!(swings, expected);
    assert!(
        swings
            .iter()
            .all(|&(volume, pan)| volume.abs() <= 64 && pan.abs() <= 128)
    );
    assert!(
        swings
            .windows(2)
            .any(|pair| matches!(pair, [a, b] if a != b))
    );
    Ok(())
}
