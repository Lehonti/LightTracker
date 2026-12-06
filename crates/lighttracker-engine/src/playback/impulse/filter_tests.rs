use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::formats::it::parse_it;
use crate::playback::channel::VoiceFilter;
use crate::playback::impulse::crafted::{
    C5, Cell, ENVELOPE_ON, INSTRUMENTS, PITCH_ENVELOPE_AT, RATE, command, engine, file_with,
    instrument, play, same, song, ticks, voice, with_bytes, with_envelope,
};
use crate::playback::measure::Song;
use crate::playback::mixer::mix;
use crate::playback::sample_read::InterpolationMode;
use crate::playback::state::EngineState;
use crate::playback::tick::play_tick;
use crate::playback::types::PlaybackMode;

const FILTER_AT: usize = 0x3a;
const SET: u8 = 0x80;
const FILTER_ENVELOPE: u8 = 0x80;
const ACTIONS_AT: usize = 0x11;
const CONTINUE: u8 = 1;

// Independent f64 reference `(a0, b0, b1)` at 44.1 kHz from libopenmpt `SetupChannelFilter`.
const CUTOFF_64_RESONANCE_32: [f64; 3] = [
    0.013_133_619_866_186_493,
    1.924_662_012_963_768_6,
    -0.937_795_632_829_955,
];
const CUTOFF_64: [f64; 3] = [
    0.012_367_925_757_100_103,
    1.870_753_931_000_383_8,
    -0.883_121_856_757_483_9,
];
const CUTOFF_32: [f64; 3] = [
    0.002_102_247_718_026_619_3,
    1.951_032_513_415_403_2,
    -0.953_134_761_133_429_7,
];
const CUTOFF_32_RESONANCE_32: [f64; 3] = [
    0.002_152_568_262_044_001_6,
    1.973_796_944_573_023_2,
    -0.975_949_512_835_067_4,
];
const CUTOFF_16_RESONANCE_32: [f64; 3] = [
    0.000_862_136_796_681_428_2,
    1.984_100_889_168_662_5,
    -0.984_963_025_965_344,
];
const OPEN_RESONANCE_8: [f64; 3] = [
    0.258_377_814_611_351_1,
    1.226_432_116_114_415_2,
    -0.484_809_930_725_766_2,
];
const OPEN_BENT_192: [f64; 3] = [
    0.127_215_007_797_311_46,
    1.469_947_088_515_542_3,
    -0.597_162_096_312_854,
];
const OPEN_BENT_128: [f64; 3] = [
    0.061_842_188_480_317_28,
    1.664_391_403_811_689_2,
    -0.726_233_592_292_006_5,
];
const OPEN_BENT_MINUS_64: [f64; 3] = [
    0.005_039_637_475_777_689,
    1.921_584_428_902_985,
    -0.926_624_066_378_762_9,
];
const CLOSED: [f64; 3] = [
    0.000_340_890_677_005_933_57,
    1.981_027_799_374_032_4,
    -0.981_368_690_051_038_4,
];

fn filtered(cutoff: u8, resonance: u8) -> Vec<u8> {
    with_bytes(instrument(|key| (key, 1)), FILTER_AT, &[cutoff, resonance])
}

fn instrumented(records: &[Vec<u8>], speed: u8, rows: Vec<Vec<Cell>>) -> Vec<u8> {
    file_with(INSTRUMENTS, speed, &[0, 255], &[rows], 256, records)
}

fn coefficients(state: &EngineState, channel: usize) -> Result<Option<[f64; 3]>, String> {
    let filter = state
        .channels
        .get(channel)
        .map(|found| found.filter)
        .ok_or("no engine channel")?;
    Ok(filter.on.then_some([filter.a0, filter.b0, filter.b1]))
}

fn near(seen: &[Option<[f64; 3]>], expected: &[Option<[f64; 3]>]) -> bool {
    seen.len() == expected.len()
        && seen.iter().zip(expected).all(|pair| match pair {
            (Some(seen), Some(expected)) => seen
                .iter()
                .zip(expected)
                .all(|(&a, &b)| (a - b).abs() <= 1e-12 * b.abs()),
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        })
}

fn bits(pairs: &[(f64, f64)]) -> Vec<(u64, u64)> {
    pairs
        .iter()
        .map(|&(left, right)| (left.to_bits(), right.to_bits()))
        .collect()
}

#[test]
fn the_filter_runs_two_poles_a_side_and_clips_what_it_feeds_back() {
    let mut filter = VoiceFilter {
        on: true,
        a0: 0.5,
        b0: 0.25,
        b1: 0.125,
        ..VoiceFilter::OFF
    };
    let mono: Vec<(f64, f64)> = [1.0, 0.0, 0.0, 0.0]
        .iter()
        .map(|&input| filter.run(input, None))
        .collect();
    let expected = [
        (0.5, 0.5),
        (0.125, 0.125),
        (0.093_75, 0.093_75),
        (0.039_062_5, 0.039_062_5),
    ];
    assert_eq!(bits(&mono), bits(&expected));
    assert_eq!(filter.right.map(f64::to_bits), [0; 2]);
    let mut stereo = VoiceFilter {
        on: true,
        a0: 0.5,
        b0: 0.25,
        b1: 0.125,
        ..VoiceFilter::OFF
    };
    assert_eq!(
        bits(&[stereo.run(1.0, Some(-1.0)), stereo.run(0.0, Some(0.0))]),
        bits(&[(0.5, -0.5), (0.125, -0.125)])
    );
    let mut clipped = VoiceFilter {
        left: [3.0, -5.0],
        ..stereo
    };
    assert_eq!(bits(&[clipped.run(1.0, None)]), bits(&[(0.75, 0.75)]));
    assert_eq!(
        clipped.left.map(f64::to_bits),
        [0.75, 3.0].map(f64::to_bits)
    );
}

#[test]
fn a_filter_passing_its_input_mixes_as_the_unfiltered_voice_in_every_interpolation()
-> Result<(), String> {
    let bytes = song(0, 3, vec![vec![play(C5)], vec![play(C5 + 7)]]);
    let passing = VoiceFilter {
        on: true,
        ..VoiceFilter::OFF
    };
    let halving = VoiceFilter { a0: 0.5, ..passing };
    for mode in [
        InterpolationMode::None,
        InterpolationMode::Linear,
        InterpolationMode::Cubic,
    ] {
        let rendered = |filter: Option<VoiceFilter>| -> Result<Vec<f32>, String> {
            let mut state = engine(&bytes)?;
            state.interpolation = mode;
            let (mut left, mut right) = (vec![0.0; 6 * 1_000], vec![0.0; 6 * 1_000]);
            let mut done = 0;
            for _ in 0..6 {
                let frames =
                    usize::try_from(play_tick(&mut state)).map_err(|err| format!("{err}"))?;
                if let Some(filter) = filter {
                    for channel in &mut state.channels {
                        channel.filter = filter;
                    }
                }
                mix(&mut state, &mut left, &mut right, done, frames);
                done += frames;
            }
            Ok(left.into_iter().chain(right).collect())
        };
        let plain = rendered(None)?;
        assert!(plain.iter().any(|sample| sample.abs() > 0.01));
        let through = rendered(Some(passing))?;
        assert!(
            plain
                .iter()
                .zip(&through)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
        assert!(
            plain
                .iter()
                .zip(rendered(Some(halving))?)
                .any(|(a, b)| a.to_bits() != b.to_bits())
        );
    }
    Ok(())
}

#[test]
fn a_note_sets_its_instruments_cutoff_and_resonance_up_and_keeps_them_for_one_setting_none()
-> Result<(), String> {
    let other = Cell {
        note: Some(C5 + 2),
        instrument: Some(2),
        ..Cell::default()
    };
    let bytes = instrumented(
        &[filtered(SET | 64, SET | 32), filtered(0, 0)],
        2,
        vec![vec![play(C5)], vec![other]],
    );
    let seen = ticks(&bytes, 4, |state| coefficients(state, 0))?;
    assert!(near(&seen, &[Some(CUTOFF_64_RESONANCE_32); 4]));
    let held = ticks(&bytes, 4, |state| {
        voice(state, 0).map(|v| (v.cutoff, v.resonance))
    })?;
    assert_eq!(held, [(64, 32); 4]);
    let cutoff_only = instrumented(&[filtered(SET | 64, 32)], 1, vec![vec![play(C5)]]);
    assert!(near(
        &ticks(&cutoff_only, 1, |state| coefficients(state, 0))?,
        &[Some(CUTOFF_64)]
    ));
    Ok(())
}

#[test]
fn an_open_filter_without_resonance_is_off_and_z7f_leaves_a_sounding_filter_as_it_was()
-> Result<(), String> {
    let rows = vec![
        vec![play(C5)],
        vec![command(b'Z', 0x40)],
        vec![command(b'Z', 0x7f)],
        vec![play(C5 + 2)],
        vec![command(b'Z', 0x81)],
    ];
    let bytes = song(0, 1, rows);
    let seen = ticks(&bytes, 5, |state| coefficients(state, 0))?;
    assert!(near(
        &seen,
        &[
            None,
            Some(CUTOFF_64),
            Some(CUTOFF_64),
            None,
            Some(OPEN_RESONANCE_8)
        ]
    ));
    let cutoffs = ticks(&bytes, 5, |state| voice(state, 0).map(|v| v.cutoff))?;
    assert_eq!(cutoffs, [127, 64, 127, 127, 127]);
    Ok(())
}

#[test]
fn z00_to_z7f_set_the_cutoff_while_sf0_is_chosen_and_z80_to_z8f_the_resonance() -> Result<(), String>
{
    let rows = vec![
        vec![play(C5).with(b'Z', 0x20)],
        vec![command(b'Z', 0x84)],
        vec![command(b'S', 0xf1)],
        vec![command(b'Z', 0x10)],
        vec![command(b'S', 0xf0)],
        vec![command(b'Z', 0x10)],
        vec![command(b'Z', 0x90)],
    ];
    let bytes = song(0, 1, rows);
    let seen = ticks(&bytes, 7, |state| coefficients(state, 0))?;
    assert!(near(
        &seen,
        &[
            Some(CUTOFF_32),
            Some(CUTOFF_32_RESONANCE_32),
            Some(CUTOFF_32_RESONANCE_32),
            Some(CUTOFF_32_RESONANCE_32),
            Some(CUTOFF_32_RESONANCE_32),
            Some(CUTOFF_16_RESONANCE_32),
            Some(CUTOFF_16_RESONANCE_32)
        ]
    ));
    let settings = ticks(&bytes, 7, |state| {
        voice(state, 0).map(|v| (v.cutoff, v.resonance, v.active_macro))
    })?;
    assert_eq!(
        settings,
        [
            (32, 0, 0),
            (32, 32, 0),
            (32, 32, 1),
            (32, 32, 1),
            (32, 32, 0),
            (16, 32, 0),
            (16, 32, 0)
        ]
    );
    Ok(())
}

#[test]
fn a_file_saved_before_impulse_tracker_2_14_plays_nothing_for_zxx() -> Result<(), String> {
    let rows = vec![vec![play(C5).with(b'Z', 0x20)], vec![command(b'Z', 0x84)]];
    let saved = |version: u8| with_bytes(song(0, 1, rows.clone()), 0x28, &[version, 0x02]);
    let old = ticks(&saved(0x13), 2, |state| {
        Ok((coefficients(state, 0)?, voice(state, 0)?.cutoff))
    })?;
    assert_eq!(old, [(None, 127), (None, 127)]);
    let new = ticks(&saved(0x14), 1, |state| coefficients(state, 0))?;
    assert!(near(&new, &[Some(CUTOFF_32)]));
    Ok(())
}

#[test]
fn the_filter_envelope_scales_the_cutoff_from_as_it_is_to_closed() -> Result<(), String> {
    let record = with_envelope(
        instrument(|key| (key, 1)),
        PITCH_ENVELOPE_AT,
        ENVELOPE_ON | FILTER_ENVELOPE,
        [0; 4],
        &[(32, 0), (16, 2), (-32, 4)],
    );
    let bytes = instrumented(&[record], 8, vec![vec![play(C5)]]);
    let seen = ticks(&bytes, 6, |state| coefficients(state, 0))?;
    assert!(near(
        &seen,
        &[
            None,
            Some(OPEN_BENT_192),
            Some(OPEN_BENT_128),
            Some(OPEN_BENT_MINUS_64),
            Some(CLOSED),
            Some(CLOSED)
        ]
    ));
    let steps = ticks(&bytes, 3, |state| {
        state
            .channels
            .first()
            .map(|channel| channel.step)
            .ok_or_else(|| String::from("no engine channel"))
    })?;
    assert!(steps.windows(2).all(|pair| match pair {
        [a, b] => same(*a, *b),
        _ => false,
    }));
    Ok(())
}

#[test]
fn a_background_voice_keeps_the_filter_it_left_with_and_the_new_note_starts_its_own()
-> Result<(), String> {
    let record = with_bytes(filtered(SET | 64, SET | 32), ACTIONS_AT, &[CONTINUE]);
    let rows = vec![
        vec![play(C5)],
        vec![command(b'Z', 0x20)],
        vec![play(C5 + 4)],
    ];
    let bytes = instrumented(&[record], 1, rows);
    let seen = ticks(&bytes, 3, |state| {
        Ok((coefficients(state, 0)?, coefficients(state, 1)?))
    })?;
    let (pattern, background): (Vec<_>, Vec<_>) = seen.into_iter().unzip();
    assert!(near(
        &pattern,
        &[
            Some(CUTOFF_64_RESONANCE_32),
            Some(CUTOFF_32_RESONANCE_32),
            Some(CUTOFF_64_RESONANCE_32)
        ]
    ));
    assert!(near(
        &background,
        &[None, None, Some(CUTOFF_32_RESONANCE_32)]
    ));
    Ok(())
}

fn rendered(song: &Song, frames: usize) -> Result<Vec<f32>, String> {
    let pass = song.measure_pass(RATE);
    let mut engine = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
    engine
        .render(&mut left, &mut right, frames, 0)
        .map_err(|err| format!("{err:?}"))?;
    Ok(left.into_iter().chain(right).collect())
}

#[test]
fn seeks_and_render_cuts_through_filter_sweeps_are_bit_exact() -> Result<(), String> {
    let rows: Vec<Vec<Cell>> = (0_u8..48)
        .map(|row| vec![play(40 + row % 12).with(b'Z', (row % 11) * 13)])
        .collect();
    let record = with_bytes(filtered(SET | 90, SET | 60), ACTIONS_AT, &[CONTINUE]);
    let bytes = file_with(INSTRUMENTS, 3, &[0, 255], &[rows], 256, &[record]);
    let song = Song::from_parsed(parse_it(&bytes).map_err(|err| format!("{err:?}"))?);
    let pass = song.measure_pass(RATE);
    let frames = usize::try_from(pass.frames()).map_err(|err| format!("{err}"))?;
    let same_bits = |ours: &[f32], theirs: &[f32]| {
        ours.len() == theirs.len()
            && ours
                .iter()
                .zip(theirs)
                .all(|(a, b)| a.to_bits() == b.to_bits())
    };
    let whole = rendered(&song, frames)?;
    let open = file_with(
        INSTRUMENTS,
        3,
        &[0, 255],
        &[(0_u8..48).map(|row| vec![play(40 + row % 12)]).collect()],
        256,
        &[with_bytes(
            instrument(|key| (key, 1)),
            ACTIONS_AT,
            &[CONTINUE],
        )],
    );
    let unfiltered = rendered(
        &Song::from_parsed(parse_it(&open).map_err(|err| format!("{err:?}"))?),
        frames,
    )?;
    assert!(!same_bits(&whole, &unfiltered));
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
    let cut: Vec<f32> = left.into_iter().chain(right).collect();
    assert!(same_bits(&cut, &whole));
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
        assert!(same_bits(&snapshot, &walked));
    }
    Ok(())
}
