use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::formats::it::parse_it;
use crate::playback::Engine;
use crate::playback::impulse::crafted::{
    C5, Cell, ENVELOPE_ON, INSTRUMENTS, RATE, VOLUME_ENVELOPE_AT, command, file_with, instrument,
    play, with_bytes, with_envelope, with_fadeout,
};
use crate::playback::impulse::rich_song::{
    ACTIONS_AT, FADE, LONE, frame_of, pooled_active, render_frames, render_ticks, rich, song_of,
};
use crate::playback::measure::Song;
use crate::playback::types::PlaybackMode;

#[test]
fn a_faded_voice_is_freed_by_the_tick_after_it_falls_silent() -> Result<(), String> {
    let record = with_fadeout(
        with_bytes(instrument(|key| (key, 1)), ACTIONS_AT, &[FADE, 0, 0]),
        1_024,
    );
    let rows: Vec<Vec<Cell>> = (0_u8..48).map(|row| vec![play(C5 + row % 12)]).collect();
    let bytes = file_with(INSTRUMENTS, 2, &[0, 255], &[rows], 256, &[record]);
    let song = song_of(&bytes)?;
    let pass = song.measure_pass(RATE);
    let mut through = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    let mut heard = Vec::new();
    let mut silent_for = vec![0_u32; through.state().channels.len()];
    let mut longest = 0_u32;
    let mut parted = Vec::new();
    for tick in 1..=80 {
        render_ticks(&mut through, 1, &mut heard)?;
        let state = through.state();
        let impulse = state.impulse.as_deref().ok_or("no Impulse Tracker state")?;
        for ((channel, voice), ticks) in state
            .channels
            .iter()
            .zip(impulse.voices.iter())
            .zip(silent_for.iter_mut())
        {
            let silent = channel.active
                && voice.note_fade
                && voice.fade_volume == 0
                && channel.gain_target_left.abs() == 0.0
                && channel.gain_target_right.abs() == 0.0;
            *ticks = if silent { *ticks + 1 } else { 0 };
            longest = longest.max(*ticks);
        }
        let mut skipped = song.engine(RATE, PlaybackMode::Pass, None);
        skipped.seek_frame(frame_of(through.song_frame())?);
        if pooled_active(&through) != pooled_active(&skipped) {
            parted.push((tick, pooled_active(&through), pooled_active(&skipped)));
        }
    }
    assert!(
        longest <= 1,
        "a faded voice stayed active {longest} ticks after its gains' targets reached 0; (tick, background voices \
         active after rendering, after the unheard walk to the same tick): {parted:?}"
    );
    Ok(())
}

#[test]
fn the_random_numbers_drawn_by_a_tick_do_not_depend_on_whether_earlier_ticks_were_rendered()
-> Result<(), String> {
    let song = song_of(&rich())?;
    let pass = song.measure_pass(RATE);
    let mut parted = Vec::new();
    for ticks in [40, 90, 150, 210] {
        let mut through = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
        let mut heard = Vec::new();
        render_ticks(&mut through, ticks, &mut heard)?;
        let at = through.song_frame();
        let mut walked = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
        walked.seek_frame(frame_of(at)?);
        let _ = render_frames(&mut through, 1)?;
        let _ = render_frames(&mut walked, 1)?;
        let seed = |engine: &Engine| {
            engine
                .state()
                .impulse
                .as_deref()
                .map(|impulse| impulse.seed)
        };
        if seed(&through) != seed(&walked) {
            parted.push((ticks, seed(&through), seed(&walked)));
        }
    }
    assert!(
        parted.is_empty(),
        "(ticks played, seed after rendering, seed after the walk): {parted:?}"
    );
    Ok(())
}

#[test]
fn a_lone_instrument_restarts_a_note_whose_envelope_ended_it() -> Result<(), String> {
    let record = with_envelope(
        instrument(|key| (key, 1)),
        VOLUME_ENVELOPE_AT,
        ENVELOPE_ON,
        [0; 4],
        &[(64, 0), (0, 4)],
    );
    let mut rows = vec![vec![play(C5)], vec![Cell::default()], vec![Cell::default()]];
    rows.extend([vec![Cell::default()], vec![LONE]]);
    rows.extend(vec![vec![Cell::default()]; 8]);
    let bytes = file_with(INSTRUMENTS, 2, &[0, 255], &[rows], 256, &[record]);
    let song = song_of(&bytes)?;
    let pass = song.measure_pass(RATE);
    let mut through = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    let mut heard = Vec::new();
    render_ticks(&mut through, 8, &mut heard)?;
    let lingering = through
        .state()
        .channels
        .first()
        .is_some_and(|channel| channel.active);
    let mut after_rendering = Vec::new();
    render_ticks(&mut through, 4, &mut after_rendering)?;
    let mut sought = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    sought.seek_frame(frame_of(8 * 882)?);
    let after_the_walk = render_frames(&mut sought, after_rendering.len())?;
    let loudness = |frames: &[(f32, f32)]| {
        frames
            .iter()
            .map(|&(l, r)| l.abs().max(r.abs()))
            .fold(0.0_f32, f32::max)
    };
    assert!(
        loudness(&after_the_walk) > 0.1,
        "the walk restarts the note"
    );
    assert!(
        loudness(&after_rendering) > 0.1,
        "rendered through, the lone instrument restarted nothing (the ended voice still active at tick 8: \
         {lingering}; loudest frame after it {} where the walk's is {})",
        loudness(&after_rendering),
        loudness(&after_the_walk)
    );
    Ok(())
}

#[test]
fn a_pattern_loop_under_a_pattern_delay_ends_its_pass() -> Result<(), String> {
    let rows = vec![
        vec![play(C5), command(b'S', 0xb0)],
        vec![command(b'S', 0xe1), command(b'S', 0xb1)],
        vec![Cell::default(), Cell::default()],
        vec![Cell::default(), Cell::default()],
    ];
    let bytes = file_with(0, 6, &[0, 255], &[rows], 256, &[]);
    let pass = song_of(&bytes)?.measure_pass(RATE);
    assert!(
        pass.frames() <= 48 * 882,
        "the pass lasts {} frames ({} s)",
        pass.frames(),
        pass.seconds()
    );
    Ok(())
}

#[test]
fn the_rich_song_with_bytes_changed_reads_measures_renders_and_seeks_without_a_panic()
-> Result<(), String> {
    const FUZZ_RATE: f64 = 8_000.0;
    let original = rich();
    let mut seed = 0x9e37_79b9_u32;
    let mut played = 0_usize;
    for _ in 0..300 {
        let mut bytes = original.clone();
        for _ in 0..8 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let at = usize::try_from(seed).unwrap_or(0) % bytes.len();
            if let Some(byte) = bytes.get_mut(at) {
                *byte = seed.to_le_bytes().get(2).copied().unwrap_or(0);
            }
        }
        let Ok(parsed) = parse_it(&bytes) else {
            continue;
        };
        let song = Song::from_parsed(parsed);
        let pass = song.measure_pass(FUZZ_RATE);
        let mut engine = song.engine(FUZZ_RATE, PlaybackMode::Loop, Some(&pass));
        let _ = render_frames(&mut engine, 6_000)?;
        engine.seek_frame(crate::convert::u64_to_f64(pass.frames() / 2));
        let _ = render_frames(&mut engine, 2_000)?;
        engine.set_muted(0, true);
        engine.seek(1, 3);
        let _ = render_frames(&mut engine, 2_000)?;
        let mut mono = vec![0.0_f32; 1_000];
        engine
            .render_mono(&mut mono, 1_000, 0)
            .map_err(|err| format!("{err:?}"))?;
        played += 1;
    }
    assert!(played > 100, "{played} of the changed files read");
    Ok(())
}
