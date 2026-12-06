use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::playback::PassTimeline;
use crate::playback::impulse::crafted::{
    C5, Cell, INSTRUMENTS, RATE, command, file_with, instrument, play, with_bytes, with_fadeout,
};
use crate::playback::impulse::rich_song::{
    ACTIONS_AT, CONTINUE, FILTER_AT, SET, TICK, frame_of, parting, pooled_active, render_frames,
    render_ticks, rich, song_of,
};
use crate::playback::measure::Song;
use crate::playback::seek::SnapshotInterval;
use crate::playback::snapshot::{restore_snapshot, snapshot_of};
use crate::playback::types::PlaybackMode;

#[test]
fn a_snapshot_taken_while_rendering_restores_into_a_fresh_engine_bit_for_bit() -> Result<(), String>
{
    let song = song_of(&rich())?;
    let pass = song.measure_pass(RATE);
    let mut through = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    let mut heard = Vec::new();
    let mut checked = Vec::new();
    for _ in 0..7 {
        render_ticks(&mut through, 31, &mut heard)?;
        if through.ended() {
            break;
        }
        let snapshot = snapshot_of(through.state());
        let pool = pooled_active(&through);
        let filtered = through
            .state()
            .channels
            .iter()
            .filter(|channel| channel.active && channel.filter.on)
            .count();
        let mut expected = Vec::new();
        render_ticks(&mut through, 12, &mut expected)?;
        let mut restored = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
        restore_snapshot(restored.state_mut(), &pass, &snapshot);
        let mut actual = Vec::new();
        render_ticks(&mut restored, 12, &mut actual)?;
        checked.push((
            snapshot.song_frame,
            pool,
            filtered,
            parting(&actual, &expected, 0.0),
        ));
    }
    assert!(
        checked
            .iter()
            .any(|&(_, pool, filtered, _)| pool > 4 && filtered > 4),
        "the song keeps filtered background voices sounding: {checked:?}"
    );
    assert!(
        checked.iter().all(|&(.., parted)| parted.is_none()),
        "(snapshot frame, pool voices, filtered voices, first parting frame and largest difference): {checked:?}"
    );
    Ok(())
}

type Frames = Vec<(f32, f32)>;
type Partings = Vec<(u64, bool, Option<(usize, f32)>)>;

fn played_through(song: &Song, pass: &PassTimeline) -> Result<(Vec<u64>, Frames), String> {
    let mut through = song.engine(RATE, PlaybackMode::Pass, Some(pass));
    let mut starts = Vec::new();
    let mut heard = Vec::new();
    while !through.ended() {
        starts.push(through.song_frame());
        render_ticks(&mut through, 1, &mut heard)?;
    }
    Ok((starts, heard))
}

// `within > 0` allows closed-form skip vs frame-by-frame mix rounding and target-gain snapping during seeks.
fn seeks_against_playing_through(
    song: &Song,
    picks: &[usize],
    within: f32,
) -> Result<Partings, String> {
    let pass = song.measure_pass(RATE);
    let (starts, heard) = played_through(song, &pass)?;
    let mut parted = Vec::new();
    for &pick in picks {
        let Some(&at) = starts.get(pick * starts.len() / 1_000) else {
            continue;
        };
        let start = usize::try_from(at).map_err(|err| format!("{err}"))?;
        let Some(expected) = heard.get(start..start + 2_048) else {
            continue;
        };
        for attached in [true, false] {
            let mut sought = song.engine(RATE, PlaybackMode::Pass, attached.then_some(&pass));
            sought.seek_frame(frame_of(at)?);
            assert_eq!(
                sought.song_frame(),
                at,
                "the seek lands on the tick boundary"
            );
            let actual = render_frames(&mut sought, 2_048)?;
            parted.push((at, attached, parting(&actual, expected, within)));
        }
    }
    Ok(parted)
}

#[test]
fn a_seek_into_a_filtered_note_renders_on_as_playing_through_did() -> Result<(), String> {
    let record = with_bytes(
        instrument(|key| (key, 1)),
        FILTER_AT,
        &[SET | 70, SET | 110],
    );
    let rows: Vec<Vec<Cell>> = (0_u8..64)
        .map(|row| {
            let sweep = command(b'Z', (row * 2) % 128);
            vec![if row == 0 {
                play(C5).with(b'Z', 0)
            } else {
                sweep
            }]
        })
        .collect();
    let bytes = file_with(INSTRUMENTS, 4, &[0, 255], &[rows], 256, &[record]);
    let parted = seeks_against_playing_through(&song_of(&bytes)?, &[200, 450, 700, 900], 1e-5)?;
    assert!(!parted.is_empty());
    assert!(
        parted.iter().all(|&(.., part)| part.is_none()),
        "(tick start, with the measured pass, first frame apart by more than 1e-5, largest): {parted:?}"
    );
    Ok(())
}

#[test]
fn a_seek_into_the_rich_song_renders_on_as_playing_through_did() -> Result<(), String> {
    let parted = seeks_against_playing_through(&song_of(&rich())?, &[150, 400, 600, 850], 1e-5)?;
    assert!(!parted.is_empty());
    assert!(
        parted.iter().all(|&(.., part)| part.is_none()),
        "(tick start, with the measured pass, first frame apart by more than 1e-5, largest): {parted:?}"
    );
    Ok(())
}

#[test]
fn a_muted_channels_background_voices_stay_silent_after_a_seek() -> Result<(), String> {
    let record = with_fadeout(
        with_bytes(instrument(|key| (key, 1)), ACTIONS_AT, &[CONTINUE, 0, 0]),
        8,
    );
    let rows: Vec<Vec<Cell>> = (0_u8..48).map(|row| vec![play(C5 + row % 12)]).collect();
    let bytes = file_with(INSTRUMENTS, 2, &[0, 255], &[rows], 256, &[record]);
    let song = song_of(&bytes)?;
    let interval = SnapshotInterval::from_f64(8.0 * 882.0).map_err(|err| format!("{err}"))?;
    let pass = song.measure_pass_with_interval(RATE, interval);
    let mut from_start = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    from_start.set_muted(0, true);
    let rendered = render_frames(&mut from_start, 40 * TICK)?;
    assert!(
        rendered
            .iter()
            .all(|&(l, r)| l.abs() == 0.0 && r.abs() == 0.0)
    );
    assert!(
        !pass.snapshot_frames().is_empty(),
        "premise: measured pass recorded snapshots"
    );
    let mut heard = Vec::new();
    for snapshot in pass.snapshot_frames().iter().take(4) {
        let mut sought = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
        sought.set_muted(0, true);
        sought.seek_frame(*snapshot);
        let after = render_frames(&mut sought, TICK)?;
        let loud = after
            .iter()
            .filter(|&&(l, r)| l.abs().max(r.abs()) > 1e-4)
            .count();
        let loudest = after
            .iter()
            .map(|&(l, r)| l.abs().max(r.abs()))
            .fold(0.0_f32, f32::max);
        heard.push((*snapshot, loud, loudest));
    }
    assert!(
        heard.iter().all(|&(_, loud, _)| loud == 0),
        "(snapshot frame sought, frames of the muted channel above 1e-4, loudest): {heard:?}"
    );
    Ok(())
}

#[test]
fn a_seek_renders_alike_whatever_was_played_before_it() -> Result<(), String> {
    let record = with_bytes(instrument(|key| (key, 1)), ACTIONS_AT, &[CONTINUE, 0, 0]);
    let rows: Vec<Vec<Cell>> = (0_u8..64)
        .map(|row| {
            if row % 2 == 0 {
                vec![play(C5 + row % 12), Cell::default()]
            } else {
                vec![Cell::default(), play(C5 + 5 + row % 7)]
            }
        })
        .collect();
    let bytes = file_with(INSTRUMENTS, 2, &[0, 255], &[rows], 256, &[record]);
    let song = song_of(&bytes)?;
    let interval = SnapshotInterval::from_f64(8.0 * 882.0).map_err(|err| format!("{err}"))?;
    let pass = song.measure_pass_with_interval(RATE, interval);
    let frames = usize::try_from(pass.frames()).map_err(|err| format!("{err}"))?;
    assert!(
        !pass.snapshot_frames().is_empty(),
        "premise: measured pass recorded snapshots"
    );
    for muted in [false, true] {
        let mut parted = Vec::new();
        for snapshot in pass.snapshot_frames().iter().take(6) {
            let mut fresh = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
            fresh.set_muted(0, muted);
            fresh.seek_frame(*snapshot);
            let ours = render_frames(&mut fresh, TICK)?;
            let mut traveled = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
            traveled.set_muted(0, muted);
            let _ = render_frames(&mut traveled, frames.saturating_sub(TICK))?;
            traveled.seek_frame(*snapshot);
            let theirs = render_frames(&mut traveled, TICK)?;
            if let Some(part) = parting(&ours, &theirs, 0.0) {
                parted.push((*snapshot, part));
            }
        }
        assert!(
            parted.is_empty(),
            "first channel muted: {muted}; (snapshot frame sought, first parting frame and largest difference): \
             {parted:?}"
        );
    }
    Ok(())
}
