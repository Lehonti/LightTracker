use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::formats::it::parse_it;
use crate::playback::impulse::crafted::{
    C5, C5_SPEED, Cell, INSTRUMENTS, RATE, command, file_with, instrument, play, song, ticks,
    with_bytes,
};
use crate::playback::impulse::state::{BACKGROUND_VOICES, ImpulseVoice};
use crate::playback::measure::Song;
use crate::playback::state::EngineState;
use crate::playback::types::PlaybackMode;

const ACTIONS_AT: usize = 0x11;
const CONTINUE: u8 = 1;
const NOTE_OFF: u8 = 2;
const FADE: u8 = 3;
const CHECK_NOTE: u8 = 1;

fn acting(actions: [u8; 3]) -> Vec<u8> {
    let record = with_bytes(instrument(|key| (key, 1)), ACTIONS_AT, &actions);
    with_bytes(record, 0x14, &64_u16.to_le_bytes())
}

fn instrumented(record: Vec<u8>, rows: Vec<Vec<Cell>>) -> Vec<u8> {
    file_with(INSTRUMENTS, 1, &[0, 255], &[rows], 256, &[record])
}

fn pooled(state: &EngineState, slot: usize) -> Result<(ImpulseVoice, bool), String> {
    let voice = state
        .impulse
        .as_deref()
        .and_then(|impulse| impulse.voices.get(1 + slot).copied())
        .ok_or("no background voice")?;
    let active = state
        .channels
        .get(1 + slot)
        .is_some_and(|channel| channel.active);
    Ok((voice, active))
}

#[test]
fn sample_mode_sends_the_old_note_to_the_pool_to_ramp_out() -> Result<(), String> {
    let bytes = song(0, 1, vec![vec![play(C5)], vec![play(C5 + 12)]]);
    let seen = ticks(&bytes, 2, |state| pooled(state, 0))?;
    let [(_, before), (moved, sounding)] = seen.as_slice() else {
        return Err(String::from("two ticks"));
    };
    assert!(!before);
    assert!(*sounding);
    assert_eq!(
        (
            moved.master,
            moved.frequency,
            moved.note,
            moved.fade_volume,
            moved.note_fade
        ),
        (Some(0), C5_SPEED, 61, 0, true)
    );
    Ok(())
}

#[test]
fn each_new_note_action_acts_on_the_voice_it_hands_to_the_pool() -> Result<(), String> {
    for (action, (key_off, note_fade, fading)) in [
        (0, (false, true, true)),
        (CONTINUE, (false, false, false)),
        (NOTE_OFF, (true, true, false)),
        (FADE, (false, true, false)),
    ] {
        let bytes = instrumented(
            acting([action, 0, 0]),
            vec![vec![play(C5)], vec![play(C5 + 4)]],
        );
        let seen = ticks(&bytes, 2, |state| pooled(state, 0))?;
        let (moved, sounding) = seen.last().copied().ok_or("two ticks")?;
        assert!(sounding);
        assert_eq!(moved.master, Some(0));
        assert_eq!(
            (moved.key_off, moved.note_fade, moved.fade_volume == 0),
            (key_off, note_fade, fading)
        );
    }
    Ok(())
}

#[test]
fn a_duplicate_note_is_cut_before_it_would_go_on() -> Result<(), String> {
    for (check, again, expected) in [
        (CHECK_NOTE, C5, (0, true)),
        (CHECK_NOTE, C5 + 2, (256, false)),
        (0, C5, (256, false)),
    ] {
        let rows = vec![vec![play(C5)], vec![play(again)]];
        let bytes = instrumented(acting([CONTINUE, check, 0]), rows);
        let seen = ticks(&bytes, 2, |state| pooled(state, 0))?;
        let (moved, _) = seen.last().copied().ok_or("two ticks")?;
        assert_eq!((moved.volume, moved.fade_volume == 0), expected);
    }
    Ok(())
}

#[test]
fn s70_to_s72_cut_release_and_fade_the_voices_the_channel_sent_to_the_pool() -> Result<(), String> {
    for (value, expected) in [
        (0, (false, true, true)),
        (1, (true, true, false)),
        (2, (false, true, false)),
    ] {
        let rows = vec![
            vec![play(C5)],
            vec![play(C5 + 4)],
            vec![command(b'S', 0x70 | value)],
        ];
        let seen = ticks(&instrumented(acting([CONTINUE, 0, 0]), rows), 3, |state| {
            pooled(state, 0)
        })?;
        let (moved, _) = seen.last().copied().ok_or("three ticks")?;
        assert_eq!(
            (moved.key_off, moved.note_fade, moved.fade_volume == 0),
            expected
        );
    }
    Ok(())
}

#[test]
fn a_full_pool_gives_up_its_quietest_voice_a_looping_one_counting_half() -> Result<(), String> {
    let count = BACKGROUND_VOICES + 2;
    let rows: Vec<Vec<Cell>> = (0..count)
        .map(|row| vec![play(u8::try_from(12 + row).unwrap_or(0))])
        .collect();
    let bytes = instrumented(acting([CONTINUE, 0, 0]), rows);
    let notes = |state: &EngineState| -> Result<Vec<u8>, String> {
        (0..BACKGROUND_VOICES)
            .map(|slot| pooled(state, slot).map(|(voice, _)| voice.note))
            .collect()
    };
    let seen = ticks(&bytes, count, notes)?;
    let full: Vec<u8> = (0..BACKGROUND_VOICES)
        .map(|slot| u8::try_from(13 + slot).unwrap_or(0))
        .collect();
    assert_eq!(seen.get(count - 2), Some(&full));
    let mut stolen = full.clone();
    if let Some(first) = stolen.first_mut() {
        *first = u8::try_from(13 + BACKGROUND_VOICES).unwrap_or(0);
    }
    assert_eq!(seen.last(), Some(&stolen));
    Ok(())
}

fn rendered(
    bytes: &[u8],
    frames: usize,
    prepare: impl Fn(&mut crate::playback::engine::Engine),
) -> Result<Vec<f32>, String> {
    let song = Song::from_parsed(parse_it(bytes).map_err(|err| format!("{err:?}"))?);
    let pass = song.measure_pass(RATE);
    let mut engine = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    prepare(&mut engine);
    let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
    engine
        .render(&mut left, &mut right, frames, 0)
        .map_err(|err| format!("{err:?}"))?;
    Ok(left.into_iter().chain(right).collect())
}

#[test]
fn a_muted_channel_silences_the_voices_it_sent_to_the_pool() -> Result<(), String> {
    let rows = vec![vec![play(C5)], vec![play(C5 + 4)], vec![Cell::default()]];
    let bytes = instrumented(acting([CONTINUE, 0, 0]), rows);
    let heard = rendered(&bytes, 2_000, |_| {})?;
    assert!(heard.iter().any(|sample| sample.abs() > 0.01));
    let muted = rendered(&bytes, 2_000, |engine| engine.set_muted(0, true))?;
    assert!(muted.iter().all(|&sample| sample.abs() < 1e-6));
    Ok(())
}

#[test]
fn seeks_and_render_cuts_among_background_voices_are_bit_exact() -> Result<(), String> {
    let rows: Vec<Vec<Cell>> = (0..48)
        .map(|row| vec![play(u8::try_from(40 + row % 12).unwrap_or(C5))])
        .collect();
    let bytes = file_with(
        INSTRUMENTS,
        3,
        &[0, 255],
        &[rows],
        256,
        &[acting([CONTINUE, 0, 0])],
    );
    let song = Song::from_parsed(parse_it(&bytes).map_err(|err| format!("{err:?}"))?);
    let pass = song.measure_pass(RATE);
    let frames = usize::try_from(pass.frames()).map_err(|err| format!("{err}"))?;
    let same = |ours: &[f32], theirs: &[f32]| {
        ours.len() == theirs.len()
            && ours
                .iter()
                .zip(theirs)
                .all(|(a, b)| a.to_bits() == b.to_bits())
    };
    let whole = rendered(&bytes, frames, |_| {})?;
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
    assert!(same(&cut, &whole));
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
        assert!(same(&snapshot, &walked));
    }
    Ok(())
}
