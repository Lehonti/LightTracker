use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::convert::{f64_eq, f64_to_u32_wrapping};
use crate::playback::impulse::crafted::{
    C5, C5_SPEED, COMPATIBLE_GXX, Cell, LINEAR, OLD_EFFECTS, RATE, command, file, play, same, slid,
    song, step, ticks, voice,
};
use crate::playback::impulse::frequency::note_frequency;
use crate::playback::impulse::tables::SINE;
use crate::playback::state::EngineState;

#[test]
fn a_note_plays_its_sample_at_its_c5_speed_and_default_volume() -> Result<(), String> {
    let bytes = song(0, 2, vec![vec![play(C5)], vec![play(C5 + 12)]]);
    let seen = ticks(&bytes, 3, |state| {
        voice(state, 0).map(|voice| (voice.note, voice.frequency, voice.volume))
    })?;
    assert_eq!(
        seen,
        [
            (61, C5_SPEED, 256),
            (61, C5_SPEED, 256),
            (73, 2 * C5_SPEED, 256)
        ]
    );
    let first = ticks(&bytes, 1, |state| step(state, 0))?;
    assert!(first.iter().all(|&step| same(step, 8_363.0 / RATE)));
    assert_eq!(note_frequency(73, 8_363), 2 * C5_SPEED);
    Ok(())
}

#[test]
fn d_slides_on_later_ticks_its_fine_forms_on_the_first_and_d0f_on_every_tick() -> Result<(), String>
{
    let rows = vec![
        vec![play(C5).with(b'D', 0x02)],
        vec![command(b'D', 0x00)],
        vec![command(b'D', 0x2f)],
        vec![command(b'D', 0x0f)],
    ];
    let volumes = ticks(&song(0, 4, rows), 16, |state| {
        voice(state, 0).map(|v| v.volume)
    })?;
    assert_eq!(
        volumes,
        [
            256, 248, 240, 232, 232, 224, 216, 208, 216, 216, 216, 216, 156, 96, 36, 0
        ]
    );
    Ok(())
}

#[test]
fn e_and_f_share_a_memory_that_g_reads_unless_compatible_gxx() -> Result<(), String> {
    let rows = vec![
        vec![play(C5).with(b'F', 0x01)],
        vec![command(b'E', 0x00)],
        vec![command(b'E', 0x03)],
        vec![Cell {
            note: Some(C5 + 2),
            ..command(b'G', 0x00)
        }],
    ];
    let plain = ticks(&song(LINEAR, 3, rows.clone()), 12, |state| {
        voice(state, 0).map(|v| v.frequency)
    })?;
    let (once, twice) = (slid(C5_SPEED, 4), slid(slid(C5_SPEED, 4), 4));
    let back = slid(slid(twice, -4), -4);
    let down = slid(slid(back, -12), -12);
    let target = note_frequency(63, 8_363);
    let toward = slid(down, 12).min(target);
    let mut expected = vec![C5_SPEED, once, twice, twice, slid(twice, -4), back];
    expected.extend([
        back,
        slid(back, -12),
        down,
        down,
        toward,
        slid(toward, 12).min(target),
    ]);
    assert_eq!(plain, expected);
    let compatible = ticks(&song(LINEAR | COMPATIBLE_GXX, 3, rows), 12, |state| {
        voice(state, 0).map(|v| v.frequency)
    })?;
    assert_eq!(compatible.get(9..), Some([down; 3].as_slice()));
    Ok(())
}

#[test]
fn vibrato_bends_the_played_frequency_and_old_effects_waits_past_the_first_tick()
-> Result<(), String> {
    let rows = vec![vec![play(C5).with(b'H', 0x48)]];
    let sine = |position: usize| i32::from(SINE.get(position).copied().unwrap_or(0));
    let read = |state: &EngineState| -> Result<(f64, i64), String> {
        Ok((step(state, 0)?, voice(state, 0)?.frequency))
    };
    let new = ticks(&song(LINEAR, 3, rows.clone()), 1, read)?;
    let bent = f64::from(i32::try_from(slid(C5_SPEED, sine(16) * 32 / 64)).unwrap_or(0)) / RATE;
    assert!(
        new.iter()
            .all(|&(step, stored)| same(step, bent) && stored == C5_SPEED)
    );
    let old = ticks(&song(LINEAR | OLD_EFFECTS, 3, rows), 2, read)?;
    let down = f64::from(i32::try_from(slid(C5_SPEED, -sine(16) * 32 / 32)).unwrap_or(0)) / RATE;
    let steps: Vec<f64> = old.iter().map(|&(step, _)| step).collect();
    assert!(
        matches!(steps.as_slice(), [first, second] if same(*first, 8_363.0 / RATE) && same(*second, down))
    );
    Ok(())
}

#[test]
fn the_volume_columns_h_beside_h_runs_the_vibrato_twice_a_tick() -> Result<(), String> {
    let rows = vec![vec![play(C5).volume(203 + 4).with(b'H', 0x40)]];
    let seen = ticks(&song(LINEAR, 3, rows), 1, |state| {
        Ok((
            step(state, 0)?,
            voice(state, 0)?.vibrato_position,
            voice(state, 0)?.vibrato_depth,
        ))
    })?;
    let once = slid(
        C5_SPEED,
        i32::from(SINE.get(16).copied().unwrap_or(0)) * 16 / 64,
    );
    let twice = slid(
        once,
        i32::from(SINE.get(32).copied().unwrap_or(0)) * 16 / 64,
    );
    let expected = f64::from(i32::try_from(twice).unwrap_or(0)) / RATE;
    assert!(matches!(seen.as_slice(), [(step, 32, 16)] if same(*step, expected)));
    Ok(())
}

#[test]
fn t_sets_and_slides_the_tempo_within_32_to_255() -> Result<(), String> {
    let rows = [0x80, 0x02, 0x00, 0x1f, 0x20, 0x05]
        .map(|parameter| vec![command(b'T', parameter)])
        .to_vec();
    let tempos = ticks(&song(0, 3, rows), 18, |state| {
        Ok(f64_to_u32_wrapping(state.tempo))
    })?;
    assert_eq!(
        tempos,
        [
            128, 128, 128, 128, 126, 124, 124, 122, 120, 120, 135, 150, 32, 32, 32, 32, 32, 32
        ]
    );
    Ok(())
}

#[test]
fn a_header_tempo_below_32_plays_as_stated_slides_up_from_there_and_down_to_32()
-> Result<(), String> {
    let rows = vec![vec![command(b'T', 0x11)], vec![command(b'T', 0x01)]];
    let mut bytes = song(0, 3, rows);
    if let Some(tempo) = bytes.get_mut(0x33) {
        *tempo = 20;
    }
    let tempos = ticks(&bytes, 6, |state| Ok(f64_to_u32_wrapping(state.tempo)))?;
    assert_eq!(tempos, [20, 21, 22, 22, 32, 32]);
    Ok(())
}

#[test]
fn v_w_m_and_n_set_and_slide_the_global_and_channel_volumes() -> Result<(), String> {
    let rows = vec![
        vec![play(C5).with(b'V', 0x40), play(C5).with(b'M', 0x20)],
        vec![command(b'W', 0x02), command(b'N', 0x02)],
        vec![command(b'W', 0xf1), command(b'N', 0x2f)],
    ];
    let seen = ticks(&song(0, 3, rows), 9, |state| {
        let global = state
            .impulse
            .as_deref()
            .map_or(0, |impulse| impulse.global_volume);
        Ok((global, voice(state, 1)?.channel_volume, state.global_volume))
    })?;
    let volumes: Vec<(u16, u8)> = seen
        .iter()
        .map(|&(global, channel, _)| (global, channel))
        .collect();
    assert_eq!(
        volumes,
        [
            (128, 32),
            (128, 32),
            (128, 32),
            (128, 32),
            (124, 30),
            (120, 28),
            (118, 30),
            (118, 30),
            (118, 30)
        ]
    );
    assert!(
        seen.iter()
            .all(|&(global, _, engine)| f64_eq(engine, f64::from(global) / 4.0))
    );
    Ok(())
}

#[test]
fn x_p_and_s8x_set_and_slide_the_pan() -> Result<(), String> {
    let rows = vec![
        vec![play(C5).with(b'X', 0x40)],
        vec![command(b'P', 0x02)],
        vec![command(b'P', 0xf1)],
        vec![command(b'S', 0x8f)],
    ];
    let pans = ticks(&song(0, 3, rows), 12, |state| {
        voice(state, 0).map(|v| v.pan)
    })?;
    assert_eq!(pans, [64, 64, 64, 64, 72, 80, 84, 84, 84, 256, 256, 256]);
    Ok(())
}

#[test]
fn q_retriggers_every_y_ticks_across_rows_changing_the_volume() -> Result<(), String> {
    let rows = vec![vec![play(C5).with(b'Q', 0x13)], vec![command(b'Q', 0x00)]];
    let volumes = ticks(&song(0, 6, rows), 12, |state| {
        voice(state, 0).map(|v| v.volume)
    })?;
    assert_eq!(
        volumes,
        [256, 256, 256, 252, 252, 252, 248, 248, 248, 244, 244, 244]
    );
    Ok(())
}

#[test]
fn o_offsets_past_the_high_offset_and_past_the_end_by_old_effects() -> Result<(), String> {
    let rows = vec![
        vec![play(C5).with(b'O', 0x02)],
        vec![command(b'S', 0xa1)],
        vec![play(C5).with(b'O', 0x00)],
        vec![command(b'S', 0xa0)],
        vec![play(C5).with(b'O', 0x08)],
    ];
    for (flags, past_end) in [(0, 0.0), (OLD_EFFECTS, 4_096.0)] {
        let bytes = file(flags, 1, &[0, 255], core::slice::from_ref(&rows), 4_096);
        let positions = ticks(&bytes, 5, |state| {
            state
                .channels
                .first()
                .map(|channel| channel.position)
                .ok_or_else(|| String::from("no engine channel"))
        })?;
        let expected = [512.0, 512.0, past_end, past_end, 2_048.0];
        assert!(
            positions
                .iter()
                .zip(expected)
                .all(|(&at, want)| same(at, want))
        );
    }
    Ok(())
}

#[test]
fn tremor_mutes_its_off_phase_one_tick_longer_each_side_with_old_effects() -> Result<(), String> {
    let rows = vec![vec![play(C5).with(b'I', 0x21)]];
    for (flags, muted) in [
        (0, [false, false, true, false, false, true]),
        (OLD_EFFECTS, [false, false, false, true, true, false]),
    ] {
        let seen = ticks(&song(flags, 6, rows.clone()), 6, |state| {
            state
                .channels
                .first()
                .map(|channel| f64_eq(channel.level, 0.0))
                .ok_or_else(|| String::from("no engine channel"))
        })?;
        assert_eq!(seen, muted);
    }
    Ok(())
}
