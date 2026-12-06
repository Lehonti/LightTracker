use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use core::num::NonZeroU32;

use crate::formats::it::parse_it;
use crate::model::{LoopSpan, SampleLoop};
use crate::playback::channel::Direction;
use crate::playback::impulse::crafted::{
    C5, Cell, HELD_SAMPLE, LOOPS, PING_PONG, PING_PONG_SUSTAIN, RATE, SUSTAINS, SampleShape,
    command, engine, file_shaped, play, same, song, ticks, voice,
};
use crate::playback::measure::Song;
use crate::playback::mixer::mix;
use crate::playback::seek::seek_frame;
use crate::playback::tick::play_tick;
use crate::playback::types::PlaybackMode;

const OFF: Cell = Cell {
    note: Some(255),
    instrument: None,
    volume: None,
    effect: None,
};

fn shaped(speed: u8, rows: Vec<Vec<Cell>>, shape: SampleShape) -> Vec<u8> {
    file_shaped(0, speed, &[0, 255], &[rows], 256, &[], shape)
}

// Reference `(depth_256ths, next_wave_pos, freq_16ths_hz)` for C-5 (8363 Hz) from libopenmpt `ProcessSampleAutoVibrato`.
const SINE: [(u16, u8, u32); 8] = [
    (255, 64, 133_808),
    (510, 128, 133_928),
    (765, 192, 133_808),
    (1_020, 0, 133_446),
    (1_275, 64, 133_808),
    (1_530, 128, 134_412),
    (1_785, 192, 133_808),
    (2_040, 0, 132_964),
];
const SQUARE: [(u16, u8, u32); 6] = [
    (255, 96, 133_808),
    (510, 192, 133_928),
    (765, 32, 133_808),
    (1_020, 128, 134_171),
    (1_024, 224, 133_808),
    (1_024, 64, 133_808),
];
const RAMP_UP: [(u16, u8, u32); 10] = [
    (255, 32, 133_808),
    (510, 64, 133_808),
    (765, 96, 133_687),
    (1_020, 128, 133_808),
    (1_275, 160, 133_808),
    (1_530, 192, 133_928),
    (1_785, 224, 134_171),
    (2_040, 0, 134_412),
    (2_048, 32, 132_846),
    (2_048, 64, 133_085),
];
const RAMP_DOWN: [(u16, u8, u32); 6] = [
    (200, 48, 133_808),
    (400, 96, 133_808),
    (600, 144, 133_808),
    (800, 192, 133_808),
    (1_000, 240, 133_687),
    (1_200, 32, 133_446),
];

fn vibrating(bytes: &[u8], count: usize) -> Result<Vec<(u16, u8, f64)>, String> {
    ticks(bytes, count, |state| {
        let v = voice(state, 0)?;
        let step = state
            .channels
            .first()
            .map(|channel| channel.step)
            .ok_or("no engine channel")?;
        Ok((v.auto_vibrato_depth, v.auto_vibrato_position, step))
    })
}

#[test]
fn the_auto_vibrato_deepens_by_its_rate_and_bends_the_note_by_fine_linear_steps()
-> Result<(), String> {
    for (vibrato, expected) in [
        ([64, 32, 255, 0], &SINE[..]),
        ([96, 4, 255, 2], &SQUARE[..]),
        ([32, 8, 255, 4], &RAMP_UP[..]),
        ([48, 64, 200, 1], &RAMP_DOWN[..]),
    ] {
        let shape = SampleShape {
            vibrato,
            ..SampleShape::LOOPING
        };
        let seen = vibrating(&shaped(16, vec![vec![play(C5)]], shape), expected.len())?;
        assert_eq!(seen.len(), expected.len());
        for (&(depth, position, step), &(want_depth, want_position, sixteenths)) in
            seen.iter().zip(expected)
        {
            assert_eq!((depth, position), (want_depth, want_position));
            assert!(same(step, f64::from(sixteenths) / 16.0 / RATE));
        }
    }
    let still = SampleShape {
        vibrato: [0, 32, 255, 0],
        ..SampleShape::LOOPING
    };
    let steps = vibrating(&shaped(16, vec![vec![play(C5)]], still), 4)?;
    assert!(
        steps
            .iter()
            .all(|&(depth, _, step)| depth == 0 && same(step, 8_363.0 / RATE))
    );
    Ok(())
}

#[test]
fn a_new_note_starts_the_auto_vibrato_again_and_a_portamento_carries_it_on() -> Result<(), String> {
    let glide = Cell {
        note: Some(C5 + 2),
        ..Cell::default()
    }
    .with(b'G', 0x01);
    let rows = vec![vec![play(C5)], vec![glide], vec![play(C5)]];
    let shape = SampleShape {
        vibrato: [64, 32, 255, 0],
        ..SampleShape::LOOPING
    };
    let seen = vibrating(&shaped(2, rows, shape), 6)?;
    let carried: Vec<(u16, u8)> = seen
        .iter()
        .map(|&(depth, position, _)| (depth, position))
        .collect();
    assert_eq!(
        carried,
        [
            (255, 64),
            (510, 128),
            (765, 192),
            (1_020, 0),
            (255, 64),
            (510, 128)
        ]
    );
    Ok(())
}

fn pans(bytes: &[u8], count: usize) -> Result<Vec<f64>, String> {
    ticks(bytes, count, |state| {
        state
            .channels
            .first()
            .map(|channel| channel.pan)
            .ok_or_else(|| String::from("no engine channel"))
    })
}

#[test]
fn the_panbrello_swings_the_pan_on_rows_with_y_and_holds_its_value_until_a_note_or_pan()
-> Result<(), String> {
    let rows = vec![
        vec![play(C5).with(b'Y', 0x84)],
        vec![Cell::default()],
        vec![play(C5)],
        vec![command(b'Y', 0x84)],
        vec![command(b'X', 0x80)],
    ];
    let seen = pans(&song(0, 4, rows), 20)?;
    let expected = [
        128.0, 134.0, 140.0, 146.0, 146.0, 146.0, 146.0, 146.0, 128.0, 128.0, 128.0, 128.0, 150.0,
        154.0, 157.0, 159.0, 128.0, 128.0, 128.0, 128.0,
    ];
    assert_eq!(seen.len(), expected.len());
    assert!(seen.iter().zip(expected).all(|(&a, b)| same(a, b)));
    Ok(())
}

#[test]
fn a_random_panbrello_holds_each_value_for_its_speed_in_ticks() -> Result<(), String> {
    let rows = vec![vec![play(C5).with(b'S', 0x53)], vec![command(b'Y', 0x2f)]];
    let seen = pans(&song(0, 8, rows), 16)?;
    let row: Vec<f64> = seen.iter().skip(8).copied().collect();
    assert!(row.chunks(2).all(|pair| match pair {
        [a, b] => same(*a, *b),
        _ => false,
    }));
    assert!(
        row.chunks(2)
            .any(|pair| pair.first().is_some_and(|&a| !same(a, 128.0)))
    );
    Ok(())
}

#[derive(Debug, Clone, Copy)]
struct Played {
    ticked: Direction,
    position: f64,
    direction: Direction,
    active: bool,
    held: Option<SampleLoop>,
}

fn played(bytes: &[u8], count: usize) -> Result<Vec<Played>, String> {
    let mut state = engine(bytes)?;
    let (mut left, mut right) = (vec![0.0; 1_000], vec![0.0; 1_000]);
    (0..count)
        .map(|_| {
            let frames = usize::try_from(play_tick(&mut state)).map_err(|err| format!("{err}"))?;
            let ticked = state
                .channels
                .first()
                .map(|channel| channel.direction)
                .ok_or("no engine channel")?;
            mix(&mut state, &mut left, &mut right, 0, frames.min(1_000));
            let channel = state.channels.first().ok_or("no engine channel")?;
            Ok(Played {
                ticked,
                position: channel.position,
                direction: channel.direction,
                active: channel.active,
                held: channel.held_loop,
            })
        })
        .collect()
}

fn span(start: u32, length: u32) -> Result<LoopSpan, String> {
    NonZeroU32::new(length)
        .ok_or("a loop has frames")
        .and_then(|length| LoopSpan::new(start, length).map_err(|_| "a loop fits"))
        .map_err(String::from)
}

fn held_then_off() -> Vec<Vec<Cell>> {
    let mut rows = vec![vec![play(C5)]];
    rows.extend((0..9).map(|_| vec![Cell::default()]));
    rows.push(vec![OFF]);
    rows.extend((0..12).map(|_| vec![Cell::default()]));
    rows
}

#[test]
fn the_sustain_loop_holds_the_note_until_its_note_off_and_the_sample_loop_takes_over()
-> Result<(), String> {
    let shape = SampleShape {
        flags: HELD_SAMPLE | LOOPS | SUSTAINS,
        sustain: (64, 96),
        ..SampleShape::LOOPING
    };
    let seen = played(&shaped(1, held_then_off(), shape), 23)?;
    let sustain = Some(SampleLoop::Forward(span(64, 32)?));
    let (held, let_go) = seen.split_at(10);
    assert!(
        held.iter().all(|tick| (64.0..96.0).contains(&tick.position)
            && tick.active
            && tick.held == sustain)
    );
    assert!(let_go.iter().all(|tick| tick.active && tick.held.is_none()));
    assert!(
        let_go
            .iter()
            .any(|tick| !(64.0..96.0).contains(&tick.position))
    );
    Ok(())
}

#[test]
fn a_note_off_past_the_sample_loop_brings_the_position_into_it_and_without_one_plays_on_to_the_end()
-> Result<(), String> {
    let into_loop = SampleShape {
        flags: HELD_SAMPLE | LOOPS | SUSTAINS,
        looped: Some((0, 16)),
        sustain: (64, 96),
        ..SampleShape::LOOPING
    };
    let seen = played(&shaped(1, held_then_off(), into_loop), 12)?;
    assert!(
        seen.iter()
            .take(10)
            .all(|tick| (64.0..96.0).contains(&tick.position))
    );
    assert!(
        seen.iter()
            .skip(10)
            .all(|tick| (0.0..16.0).contains(&tick.position))
    );
    let unlooped = SampleShape {
        flags: HELD_SAMPLE | SUSTAINS,
        sustain: (64, 96),
        ..SampleShape::LOOPING
    };
    let seen = played(&shaped(1, held_then_off(), unlooped), 23)?;
    assert!(seen.iter().take(10).all(|tick| tick.active));
    assert_eq!(seen.last().map(|tick| tick.active), Some(false));
    Ok(())
}

#[test]
fn a_ping_pong_sustain_loop_turns_and_lets_go_forward_into_a_forward_loop_or_as_it_goes_into_a_ping_pong_one()
-> Result<(), String> {
    for (own, keeps) in [(LOOPS, false), (LOOPS | PING_PONG, true)] {
        let shape = SampleShape {
            flags: HELD_SAMPLE | own | SUSTAINS | PING_PONG_SUSTAIN,
            sustain: (64, 96),
            ..SampleShape::LOOPING
        };
        let mut rows = vec![vec![play(C5)]];
        rows.extend((0..30).map(|_| vec![Cell::default()]));
        let held = played(&shaped(1, rows, shape), 31)?;
        assert!(
            held.iter()
                .all(|tick| (64.0..96.0).contains(&tick.position))
        );
        assert!(held.iter().any(|tick| tick.direction == Direction::Forward));
        let backward = held
            .iter()
            .position(|tick| tick.direction == Direction::Backward)
            .ok_or("the sustain loop turns")?;
        let mut released = vec![vec![play(C5)]];
        released.extend((0..backward).map(|_| vec![Cell::default()]));
        released.push(vec![OFF]);
        let seen = played(&shaped(1, released, shape), backward + 2)?;
        let at_release = seen.last().ok_or("the note off plays")?;
        let expected = if keeps {
            Direction::Backward
        } else {
            Direction::Forward
        };
        assert_eq!((at_release.ticked, at_release.held), (expected, None));
    }
    Ok(())
}

#[test]
fn a_seek_into_a_held_note_finds_it_in_its_sustain_loop_and_after_the_note_off_in_the_sample_loop()
-> Result<(), String> {
    let shape = SampleShape {
        flags: HELD_SAMPLE | LOOPS | SUSTAINS,
        looped: Some((0, 16)),
        sustain: (64, 96),
        ..SampleShape::LOOPING
    };
    let bytes = shaped(1, held_then_off(), shape);
    for (tick, region) in [
        (3_u32, 64.0..96.0),
        (8, 64.0..96.0),
        (14, 0.0..16.0),
        (20, 0.0..16.0),
    ] {
        let mut state = engine(&bytes)?;
        seek_frame(&mut state, f64::from(tick * 882 + 441));
        let channel = state.channels.first().ok_or("no engine channel")?;
        assert!(
            region.contains(&channel.position),
            "tick {tick}: {}",
            channel.position
        );
    }
    Ok(())
}

type Renders = (Vec<f32>, Vec<f32>, Vec<f32>);

fn rendered(bytes: &[u8]) -> Result<Renders, String> {
    let song = Song::from_parsed(parse_it(bytes).map_err(|err| format!("{err:?}"))?);
    let pass = song.measure_pass(RATE);
    let frames = usize::try_from(pass.frames()).map_err(|err| format!("{err}"))?;
    let mut engine = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
    engine
        .render(&mut left, &mut right, frames, 0)
        .map_err(|err| format!("{err:?}"))?;
    let mut alone = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    let mut mono = vec![0.0; frames];
    alone
        .render_mono(&mut mono, frames, 0)
        .map_err(|err| format!("{err:?}"))?;
    Ok((left, right, mono))
}

fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|sample| sample.to_bits()).collect()
}

fn negated(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|sample| (-sample).to_bits()).collect()
}

#[test]
fn a_stereo_sample_plays_its_right_channel_on_the_right() -> Result<(), String> {
    let rows = vec![vec![play(C5)], vec![Cell::default()]];
    let stereo = SampleShape {
        stereo: true,
        ..SampleShape::LOOPING
    };
    let (left, right, _) = rendered(&shaped(4, rows.clone(), stereo))?;
    assert!(left.iter().any(|sample| sample.abs() > 0.01));
    assert_eq!(bits(&right), negated(&left));
    let (mono_left, mono_right, _) = rendered(&shaped(4, rows, SampleShape::LOOPING))?;
    assert_eq!(bits(&mono_right), bits(&mono_left));
    Ok(())
}

#[test]
fn surround_inverts_the_right_side_in_a_stereo_render_and_sums_to_the_center_in_a_mono_one()
-> Result<(), String> {
    let rows = |letter: u8, parameter: u8| {
        vec![
            vec![play(C5).with(letter, parameter)],
            vec![Cell::default()],
        ]
    };
    let (left, right, mono) = rendered(&song(0, 4, rows(b'S', 0x91)))?;
    let (center_left, center_right, center_mono) = rendered(&song(0, 4, rows(b'X', 0x80)))?;
    assert!(left.iter().any(|sample| sample.abs() > 0.01));
    assert_eq!(bits(&left), bits(&center_left));
    assert_eq!(bits(&right), negated(&center_right));
    assert_eq!(bits(&mono), bits(&center_mono));
    assert!(mono.iter().any(|sample| sample.abs() > 0.01));
    Ok(())
}

#[test]
fn seeks_and_render_cuts_through_held_and_released_sustain_loops_are_bit_exact()
-> Result<(), String> {
    let rows: Vec<Vec<Cell>> = (0_u8..48)
        .map(|row| match row % 4 {
            0 => vec![play(40 + row % 12)],
            2 => vec![OFF],
            _ => vec![Cell::default()],
        })
        .collect();
    let shape = SampleShape {
        flags: HELD_SAMPLE | LOOPS | SUSTAINS | PING_PONG_SUSTAIN,
        looped: Some((8, 40)),
        sustain: (64, 96),
        vibrato: [24, 16, 64, 0],
        ..SampleShape::LOOPING
    };
    let bytes = shaped(3, rows, shape);
    let song = Song::from_parsed(parse_it(&bytes).map_err(|err| format!("{err:?}"))?);
    let pass = song.measure_pass(RATE);
    let frames = usize::try_from(pass.frames()).map_err(|err| format!("{err}"))?;
    let (whole, _, _) = rendered(&bytes)?;
    let mut engine = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
    let mut done = 0;
    for cut in [1, 7, 19, 159, 881, 882, 883, 4_096].iter().cycle() {
        let count = (*cut).min(frames - done);
        engine
            .render(&mut left, &mut right, count, done)
            .map_err(|err| format!("{err:?}"))?;
        done += count;
        if done == frames {
            break;
        }
    }
    assert_eq!(bits(&left), bits(&whole));
    for at in [frames / 3, frames / 2, frames * 4 / 5] {
        let target = f64::from(u32::try_from(at).map_err(|err| format!("{err}"))?);
        let heard = [Some(&pass), None].map(|attached| -> Result<(u64, Vec<f32>), String> {
            let mut engine = song.engine(RATE, PlaybackMode::Pass, attached);
            engine.seek_frame(target);
            let (mut left, mut right) = (vec![0.0; 4_096], vec![0.0; 4_096]);
            engine
                .render(&mut left, &mut right, 4_096, 0)
                .map_err(|err| format!("{err:?}"))?;
            Ok((engine.song_frame(), left.into_iter().chain(right).collect()))
        });
        let [Ok((snapshot_frame, snapshot)), Ok((walked_frame, walked))] = heard else {
            return Err(String::from("both seeks render"));
        };
        assert_eq!(snapshot_frame, walked_frame);
        assert!(snapshot.iter().any(|sample| sample.abs() > 0.01));
        assert_eq!(bits(&snapshot), bits(&walked));
    }
    Ok(())
}
