use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::formats::it::parse_it;
use crate::playback::impulse::crafted::{
    C5, C5_SPEED, Cell, LINEAR, OLD_EFFECTS, RATE, command, engine, file, play, song, ticks, voice,
};
use crate::playback::measure::Song;
use crate::playback::pass_timeline::PassTimeline;
use crate::playback::seek::seek;
use crate::playback::tick::play_tick;
use crate::playback::types::PlaybackMode;

#[test]
fn a_note_delay_plays_on_its_tick_sd0_on_the_second_and_past_the_row_never() -> Result<(), String> {
    let rows = vec![vec![
        play(C5).with(b'S', 0xd3),
        play(C5).with(b'S', 0xd0),
        play(C5).with(b'S', 0xd7),
    ]];
    let seen = ticks(&song(0, 6, rows), 6, |state| {
        Ok([
            voice(state, 0)?.frequency,
            voice(state, 1)?.frequency,
            voice(state, 2)?.frequency,
        ])
    })?;
    let (on, off) = (C5_SPEED, 0);
    assert_eq!(
        seen,
        [
            [off, off, off],
            [off, on, off],
            [off, on, off],
            [on, on, off],
            [on, on, off],
            [on, on, off]
        ]
    );
    Ok(())
}

#[test]
fn s00_repeats_the_last_sxy() -> Result<(), String> {
    let rows = vec![
        vec![play(C5).with(b'S', 0xd2)],
        vec![play(C5 + 12).with(b'S', 0x00)],
    ];
    let seen = ticks(&song(0, 4, rows), 8, |state| {
        voice(state, 0).map(|v| v.frequency)
    })?;
    let (low, high) = (C5_SPEED, 2 * C5_SPEED);
    assert_eq!(seen, [0, 0, low, low, low, low, high, high]);
    Ok(())
}

#[test]
fn a_pattern_delay_repeats_the_row_a_fine_delay_lengthens_it_and_a_runs_once() -> Result<(), String>
{
    let rows = vec![
        vec![play(C5).volume(32)],
        vec![command(b'S', 0xe2).volume(65 + 2)],
        vec![command(b'S', 0x62).volume(85 + 2)],
        vec![Cell::default()],
    ];
    let seen = ticks(&song(0, 3, rows), 18, |state| {
        Ok((state.row, voice(state, 0)?.volume))
    })?;
    let rows: Vec<usize> = seen.iter().map(|&(row, _)| row).collect();
    let mut expected: Vec<usize> = vec![0; 3];
    expected.extend([1; 9].iter().chain(&[2; 5]).chain(&[3]));
    assert_eq!(rows, expected);
    let volumes: Vec<u16> = seen.iter().map(|&(_, volume)| volume).collect();
    assert_eq!(volumes.get(11), Some(&136));
    assert_eq!(
        volumes.get(12..17),
        Some([136, 144, 152, 160, 168].as_slice())
    );
    Ok(())
}

fn walk(bytes: &[u8]) -> Result<Vec<(usize, usize)>, String> {
    let mut state = engine(bytes)?;
    let mut rows = Vec::new();
    while rows.len() < 32 {
        let _ = play_tick(&mut state);
        if state.ended {
            break;
        }
        rows.push((state.order, state.row));
    }
    Ok(rows)
}

#[test]
fn a_pattern_loop_repeats_c_breaks_to_its_row_and_b_jumps_to_its_order() -> Result<(), String> {
    let empty = vec![vec![Cell::default()]; 4];
    let looped = vec![
        vec![command(b'S', 0xb0)],
        vec![command(b'S', 0xb1)],
        vec![command(b'C', 0x02)],
        vec![Cell::default()],
    ];
    let bytes = file(0, 1, &[0, 1, 255], &[looped, empty.clone()], 256);
    assert_eq!(
        walk(&bytes)?,
        [(0, 0), (0, 1), (0, 0), (0, 1), (0, 2), (1, 2), (1, 3)]
    );
    let jump = vec![vec![command(b'B', 0x02)], vec![Cell::default()]];
    let bytes = file(0, 1, &[0, 1, 2, 255], &[jump, empty.clone(), empty], 256);
    assert_eq!(walk(&bytes)?, [(0, 0), (2, 0), (2, 1), (2, 2), (2, 3)]);
    Ok(())
}

#[test]
fn scx_cuts_on_its_tick_and_sc0_on_the_second() -> Result<(), String> {
    let rows = vec![vec![play(C5).with(b'S', 0xc2), play(C5).with(b'S', 0xc0)]];
    let seen = ticks(&song(0, 4, rows), 4, |state| {
        Ok((voice(state, 0)?.stopped, voice(state, 1)?.stopped))
    })?;
    assert_eq!(
        seen,
        [(false, false), (false, true), (true, true), (true, true)]
    );
    Ok(())
}

#[test]
fn crafted_files_with_bytes_changed_play_without_a_panic() -> Result<(), String> {
    let rows = vec![
        vec![
            play(C5).with(b'D', 0x0f),
            play(C5).with(b'G', 0x10).volume(200),
            play(C5).with(b'Q', 0x00),
        ],
        vec![
            command(b'S', 0xe3),
            command(b'S', 0xb1).volume(70),
            command(b'J', 0x37),
        ],
        vec![
            play(254).with(b'H', 0xff),
            play(255).with(b'O', 0xff),
            play(119).with(b'T', 0x10),
        ],
        vec![
            command(b'B', 0x00),
            command(b'C', 0x3f),
            command(b'W', 0x0f).volume(210),
        ],
    ];
    let original = file(
        LINEAR | OLD_EFFECTS,
        2,
        &[0, 1, 0, 255],
        &[rows.clone(), rows],
        64,
    );
    let mut seed = 0x1234_5678_u32;
    let mut played = 0_usize;
    for _ in 0..400 {
        let mut bytes = original.clone();
        for _ in 0..6 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let at = usize::try_from(seed).unwrap_or(0) % bytes.len();
            if let Some(byte) = bytes.get_mut(at) {
                *byte = seed.to_le_bytes().get(1).copied().unwrap_or(0);
            }
        }
        let Ok(mut state) = engine(&bytes) else {
            continue;
        };
        played += 1;
        for _ in 0..2_000 {
            let _ = play_tick(&mut state);
            if state.ended {
                break;
            }
        }
    }
    assert!(played > 0, "premise: at least one mutated file played");
    Ok(())
}

#[test]
fn the_song_starts_afresh_with_its_measured_pass_attached_and_rewound_to_its_first_frame()
-> Result<(), String> {
    let rows = vec![
        vec![play(C5)],
        vec![command(b'V', 0x00)],
        vec![command(b'M', 0x00)],
        vec![command(b'X', 0x00)],
    ];
    let song = Song::from_parsed(parse_it(&song(0, 3, rows)).map_err(|err| format!("{err:?}"))?);
    let pass = song.measure_pass(RATE);
    let frames = usize::try_from(pass.frames()).map_err(|err| format!("{err}"))?;
    let render = |attached: Option<&PassTimeline>, rewound: bool| -> Result<Vec<f32>, String> {
        let mut engine = song.engine(RATE, PlaybackMode::Pass, attached);
        let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
        if rewound {
            engine
                .render(&mut left, &mut right, frames, 0)
                .map_err(|err| format!("{err:?}"))?;
            engine.seek_frame(0.0);
        }
        engine
            .render(&mut left, &mut right, frames, 0)
            .map_err(|err| format!("{err:?}"))?;
        Ok(left.into_iter().chain(right).collect())
    };
    let alone = render(None, false)?;
    assert!(alone.iter().any(|sample| sample.abs() > 0.1));
    for (attached, rewound) in [(Some(&pass), false), (None, true), (Some(&pass), true)] {
        let again = render(attached, rewound)?;
        assert!(
            again
                .iter()
                .zip(&alone)
                .all(|(left, right)| left.to_bits() == right.to_bits())
        );
    }
    Ok(())
}

#[test]
fn a_seek_forgets_the_pattern_loops() -> Result<(), String> {
    let looped = vec![
        vec![command(b'S', 0xb0)],
        vec![command(b'S', 0xb1)],
        vec![Cell::default()],
        vec![Cell::default()],
    ];
    let mut state = engine(&file(0, 1, &[0, 255], &[looped], 256))?;
    for _ in 0..3 {
        let _ = play_tick(&mut state);
    }
    seek(&mut state, 0, 0);
    let rows: Vec<(usize, usize)> = (0..5)
        .map(|_| {
            let _ = play_tick(&mut state);
            (state.order, state.row)
        })
        .collect();
    assert_eq!(rows, [(0, 0), (0, 1), (0, 0), (0, 1), (0, 2)]);
    Ok(())
}
