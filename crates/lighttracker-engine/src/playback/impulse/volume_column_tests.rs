use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::playback::impulse::crafted::{
    C5, C5_SPEED, COMPATIBLE_GXX, Cell, LINEAR, RATE, command, play, same, slid, song, step, ticks,
    voice,
};
use crate::playback::impulse::frequency::note_frequency;

const fn set_volume(x: u8) -> u8 {
    x
}
const fn fine_up(x: u8) -> u8 {
    65 + x
}
const fn fine_down(x: u8) -> u8 {
    75 + x
}
const fn slide_up(x: u8) -> u8 {
    85 + x
}
const fn slide_down(x: u8) -> u8 {
    95 + x
}
const fn pitch_down(x: u8) -> u8 {
    105 + x
}
const fn pitch_up(x: u8) -> u8 {
    115 + x
}
const fn set_pan(x: u8) -> u8 {
    128 + x
}
const fn porta(x: u8) -> u8 {
    193 + x
}
const fn depth(x: u8) -> u8 {
    203 + x
}

const fn column(byte: u8) -> Cell {
    Cell {
        note: None,
        instrument: None,
        volume: Some(byte),
        effect: None,
    }
}

#[test]
fn a_to_d_share_one_memory_that_d_never_feeds_and_c_and_d_feed_ds() -> Result<(), String> {
    let rows = vec![
        vec![play(C5).volume(set_volume(32))],
        vec![column(fine_up(2))],
        vec![column(fine_up(0))],
        vec![column(fine_down(0))],
        vec![column(slide_up(0))],
        vec![command(b'D', 0x00)],
        vec![command(b'D', 0x04)],
        vec![column(slide_down(0))],
    ];
    let volumes = ticks(&song(0, 3, rows), 24, |state| {
        voice(state, 0).map(|v| v.volume)
    })?;
    assert_eq!(
        volumes,
        [
            128, 128, 128, 136, 136, 136, 144, 144, 144, 136, 136, 136, 136, 144, 152, 152, 160,
            168, 168, 152, 136, 136, 128, 120
        ]
    );
    Ok(())
}

#[test]
fn e_and_f_slide_four_times_e_and_fs_memory_and_never_fine() -> Result<(), String> {
    let rows = vec![
        vec![play(C5).with(b'F', 0x02)],
        vec![column(pitch_down(0))],
        vec![column(pitch_up(1))],
        vec![command(b'E', 0x00)],
        vec![command(b'F', 0xf1)],
        vec![column(pitch_down(0))],
    ];
    let seen = ticks(&song(LINEAR, 3, rows), 18, |state| {
        voice(state, 0).map(|v| v.frequency)
    })?;
    let mut expected = vec![C5_SPEED];
    for amount in [8, 8, 0, -8, -8, 0, 16, 16, 0, -16, -16] {
        let last = expected.last().copied().unwrap_or(0);
        expected.push(if amount == 0 {
            last
        } else {
            slid(last, amount)
        });
    }
    let fine = slid(expected.last().copied().unwrap_or(0), 4);
    let coarse = slid(fine, -4 * 0xf1);
    expected.extend([fine, fine, fine, fine, coarse, slid(coarse, -4 * 0xf1)]);
    assert_eq!(seen, expected);
    Ok(())
}

#[test]
fn g_slides_by_its_table_through_gs_memory_which_e_shares_without_compatible_gxx()
-> Result<(), String> {
    let rows = vec![
        vec![play(C5)],
        vec![Cell {
            note: Some(C5 + 2),
            ..column(porta(3))
        }],
        vec![command(b'G', 0x00)],
        vec![command(b'E', 0x00)],
    ];
    let target = note_frequency(63, 8_363);
    let toward = |from: i64| slid(from, 4 * 8).min(target);
    let (first, second) = (toward(C5_SPEED), toward(toward(C5_SPEED)));
    let (third, fourth) = (toward(second), toward(toward(second)));
    let mut plain = vec![C5_SPEED; 3];
    plain.extend([C5_SPEED, first, second, second, third, fourth, fourth]);
    let mut compatible = plain.clone();
    plain.extend([slid(fourth, -32), slid(slid(fourth, -32), -32)]);
    compatible.extend([fourth, fourth]);
    for (flags, expected) in [(LINEAR, plain), (LINEAR | COMPATIBLE_GXX, compatible)] {
        let seen = ticks(&song(flags, 3, rows.clone()), 12, |state| {
            voice(state, 0).map(|v| v.frequency)
        })?;
        assert_eq!(seen, expected);
    }
    Ok(())
}

#[test]
fn h_sets_the_depth_h0_keeps_it_and_both_play_the_vibrato() -> Result<(), String> {
    let rows = vec![
        vec![play(C5).with(b'H', 0x44)],
        vec![column(depth(0))],
        vec![column(depth(2))],
        vec![Cell::default()],
    ];
    let seen = ticks(&song(LINEAR, 2, rows), 8, |state| {
        Ok((voice(state, 0)?.vibrato_depth, step(state, 0)?))
    })?;
    let depths: Vec<u8> = seen.iter().map(|&(depth, _)| depth).collect();
    assert_eq!(depths, [16, 16, 16, 16, 8, 8, 8, 8]);
    let still = 8_363.0 / RATE;
    let bent: Vec<bool> = seen.iter().map(|&(_, step)| !same(step, still)).collect();
    assert_eq!(bent, [true, true, true, true, true, true, false, false]);
    Ok(())
}

#[test]
fn v_and_p_act_on_the_trigger_tick_and_the_slides_from_the_note_delay_on() -> Result<(), String> {
    let rows = vec![
        vec![play(C5)],
        vec![play(C5).with(b'S', 0xd2).volume(set_volume(16))],
        vec![command(b'S', 0xd1).volume(fine_up(4))],
        vec![command(b'S', 0x91)],
        vec![column(set_pan(16))],
    ];
    let seen = ticks(&song(0, 3, rows), 15, |state| {
        let v = voice(state, 0)?;
        Ok((v.volume, v.pan, v.surround))
    })?;
    let volumes: Vec<u16> = seen.iter().map(|&(volume, _, _)| volume).collect();
    assert_eq!(
        volumes,
        [
            256, 256, 256, 256, 256, 64, 64, 80, 80, 80, 80, 80, 80, 80, 80
        ]
    );
    let pans: Vec<(u16, bool)> = seen
        .iter()
        .skip(9)
        .map(|&(_, pan, surround)| (pan, surround))
        .collect();
    assert_eq!(
        pans,
        [
            (128, true),
            (128, true),
            (128, true),
            (64, false),
            (64, false),
            (64, false)
        ]
    );
    Ok(())
}
