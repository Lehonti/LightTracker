#![cfg(feature = "test-api")]

use std::error::Error;
use std::f64::consts::PI;
use std::num::NonZeroU8;

use lighttracker_engine::{Engine, PlaybackMode, SampleLoop, Song, restore_snapshot, snapshot_of};

type TestResult = Result<(), Box<dyn Error>>;

const RATE: f64 = 48_000.0;
// 1 tick at speed 6, 125 BPM, 48 kHz.
const TICK: usize = 960;
const ROW: usize = 6 * TICK;
const C2: u16 = 428;

// MOD loop_length == 2 means no loop.
struct RawSample {
    data: Vec<u8>,
    loop_start: usize,
    loop_length: usize,
}

// (row, channel, period, sample, nibble, parameter)
type Cell = (usize, usize, u16, u8, u8, u8);

fn byte_of(level: f64) -> u8 {
    #[expect(
        clippy::as_conversions,
        reason = "level is clamped to -127.0..=127.0 before rounding to signed PCM byte"
    )]
    let signed = level.clamp(-127.0, 127.0).round() as i8;
    let [byte] = signed.to_le_bytes();
    byte
}

fn frame_f64(frame: usize) -> f64 {
    f64::from(u32::try_from(frame).unwrap_or(u32::MAX))
}

fn sine(cycle: f64, frames: usize) -> Vec<u8> {
    (0..frames)
        .map(|frame| byte_of(127.0 * (2.0 * PI * frame_f64(frame) / cycle).sin()))
        .collect()
}

fn pluck(frames: usize) -> Vec<u8> {
    (0..frames)
        .map(|frame| {
            let at = frame_f64(frame);
            byte_of(127.0 * (-at / 1500.0).exp() * (2.0 * PI * at / 16.0).sin())
        })
        .collect()
}

fn put(out: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(slot) = out.get_mut(at..at + bytes.len()) {
        slot.copy_from_slice(bytes);
    }
}

fn mod_file(samples: &[RawSample], patterns: &[&[Cell]]) -> Vec<u8> {
    let words = |bytes: usize| u16::try_from(bytes / 2).unwrap_or(0).to_be_bytes();
    let mut out = vec![0_u8; 1_084];
    for (slot, sample) in samples.iter().enumerate() {
        let at = 20 + slot * 30;
        put(&mut out, at + 22, &words(sample.data.len()));
        put(&mut out, at + 25, &[64]);
        put(&mut out, at + 26, &words(sample.loop_start));
        put(&mut out, at + 28, &words(sample.loop_length));
    }
    put(
        &mut out,
        950,
        &[u8::try_from(patterns.len()).unwrap_or(1), 0x7f],
    );
    for order in 0..patterns.len() {
        put(&mut out, 952 + order, &[u8::try_from(order).unwrap_or(0)]);
    }
    put(&mut out, 1_080, b"M.K.");
    for cells in patterns {
        let mut pattern = vec![0_u8; 1_024];
        for &(row, channel, period, sample, nibble, parameter) in *cells {
            let [high, low] = period.to_be_bytes();
            put(
                &mut pattern,
                (row * 4 + channel) * 4,
                &[
                    (sample & 0x10) | (high & 0x0f),
                    low,
                    ((sample & 0x0f) << 4) | (nibble & 0x0f),
                    parameter,
                ],
            );
        }
        out.extend(pattern);
    }
    for sample in samples {
        out.extend(&sample.data);
    }
    out
}

fn samples() -> Vec<RawSample> {
    let looped = |data: Vec<u8>| {
        let loop_length = data.len();
        RawSample {
            data,
            loop_start: 0,
            loop_length,
        }
    };
    vec![
        looped(sine(32.0, 32)),
        looped(sine(16.0, 32)),
        RawSample {
            data: pluck(4_000),
            loop_start: 0,
            loop_length: 500,
        },
        RawSample {
            data: pluck(600),
            loop_start: 0,
            loop_length: 2,
        },
    ]
}

// Ch 0: sample swaps + E92/C20; ch 1: start-loop + 904; ch 2: expired pluck -> loop; ch 3: EFx invert.
const FIRST: &[Cell] = &[
    (0, 0, C2, 1, 0, 0),
    (2, 0, 0, 2, 0, 0),
    (4, 0, 0, 1, 0, 0),
    (6, 0, C2, 2, 0, 0),
    (8, 0, 0, 1, 0xe, 0x92),
    (10, 0, 0, 2, 0xc, 0x20),
    (0, 1, C2, 3, 0, 0),
    (16, 1, C2, 3, 0x9, 0x04),
    (0, 2, C2, 4, 0, 0),
    (4, 2, 0, 1, 0, 0),
    (0, 3, C2, 1, 0xe, 0xf8),
    (4, 3, 0, 0, 0xe, 0xff),
    (10, 3, C2, 1, 0, 0),
    (12, 3, 0, 0, 0xe, 0xf0),
    (31, 3, 0, 0, 0xd, 0),
];
const SECOND: &[Cell] = &[
    (0, 0, 0, 2, 0, 0),
    (3, 3, C2, 1, 0xe, 0xf4),
    (8, 2, 0, 3, 0, 0),
    (20, 3, 0, 0, 0xd, 0),
];

fn song() -> Result<Song, Box<dyn Error>> {
    Ok(Song::open(&mod_file(&samples(), &[FIRST, SECOND]))?)
}

type Frames = Vec<(f32, f32)>;

fn render(engine: &mut Engine, frames: usize, slice: usize) -> Result<Frames, Box<dyn Error>> {
    let mut left = vec![0.0_f32; frames];
    let mut right = vec![0.0_f32; frames];
    let mut at = 0;
    while at < frames {
        let take = slice.min(frames - at);
        engine.render(&mut left, &mut right, take, at)?;
        at += take;
    }
    Ok(left.into_iter().zip(right).collect())
}

fn parting(a: &[(f32, f32)], b: &[(f32, f32)], within: f32) -> Option<(usize, f32)> {
    let most = a
        .iter()
        .zip(b)
        .map(|(x, y)| (x.0 - y.0).abs().max((x.1 - y.1).abs()))
        .fold(0.0_f32, f32::max);
    a.iter()
        .zip(b)
        .position(|(x, y)| (x.0 - y.0).abs() > within || (x.1 - y.1).abs() > within)
        .map(|frame| (frame, most))
}

#[test]
fn the_named_sample_takes_the_voice_where_the_playing_loop_ends() -> TestResult {
    let song = song()?;
    let mut engine = song.engine(RATE, PlaybackMode::Pass, None);
    render(&mut engine, 2 * ROW + 1, 1)?;
    let channel = engine.state().channels.first().ok_or("no channel")?;
    assert_eq!(
        (channel.sample_instrument, channel.next_sample),
        (NonZeroU8::new(1), NonZeroU8::new(2))
    );
    // 32-frame loop at C-2 (~8,287 Hz) wraps within 186 output frames.
    render(&mut engine, 200, 1)?;
    let channel = engine.state().channels.first().ok_or("no channel")?;
    assert_eq!(
        (channel.sample_instrument, channel.next_sample),
        (NonZeroU8::new(2), None)
    );
    assert!(channel.active && channel.position < 32.0);
    Ok(())
}

#[test]
fn a_loop_from_its_samples_start_waits_for_a_pass_through_the_whole_sample() -> TestResult {
    let song = song()?;
    let mut engine = song.engine(RATE, PlaybackMode::Pass, None);
    render(&mut engine, ROW, TICK)?;
    let channel = engine.state().channels.get(1).ok_or("no channel")?;
    assert_eq!(channel.held_loop, Some(SampleLoop::None));
    assert!(
        channel.position > 500.0,
        "a row in, the pass plays on past the loop's end"
    );
    // 4,000 frames at C-2 take ~23,200 output frames.
    render(&mut engine, 18_000, 1_000)?;
    let channel = engine.state().channels.get(1).ok_or("no channel")?;
    assert_eq!((channel.held_loop, channel.next_sample), (None, None));
    assert!(channel.active && channel.position < 500.0);
    Ok(())
}

#[test]
fn a_lone_number_on_a_voice_whose_sample_played_out_starts_the_named_loop() -> TestResult {
    let song = song()?;
    let mut engine = song.engine(RATE, PlaybackMode::Pass, None);
    render(&mut engine, 4 * ROW, 1_000)?;
    let channel = engine.state().channels.get(2).ok_or("no channel")?;
    assert!(!channel.active, "the short pluck has played out by row 4");
    render(&mut engine, 1, 1)?;
    let channel = engine.state().channels.get(2).ok_or("no channel")?;
    assert!(channel.active, "row 4's lone number starts sample 1's loop");
    assert_eq!(channel.sample_instrument, NonZeroU8::new(1));
    Ok(())
}

#[test]
fn efx_inverts_frames_in_the_engines_own_copy_and_leaves_the_songs() -> TestResult {
    let song = song()?;
    let without_efx_cells = |cells: &[Cell]| -> Vec<Cell> {
        cells
            .iter()
            .map(|&(r, ch, p, s, nib, param)| {
                if nib == 0xe && (param >> 4) == 0xf {
                    (r, ch, p, s, 0, 0)
                } else {
                    (r, ch, p, s, nib, param)
                }
            })
            .collect()
    };
    let first_plain = without_efx_cells(FIRST);
    let second_plain = without_efx_cells(SECOND);
    let plain_song = Song::open(&mod_file(&samples(), &[&first_plain, &second_plain]))?;
    let first_frames = |song: &Song| {
        song.module()
            .instruments()
            .first()
            .and_then(|instrument| instrument.samples().first())
            .map(|sample| sample.data().to_vec())
    };
    let before = first_frames(&song);
    let pass = song.measure_pass(RATE);
    let frames = usize::try_from(pass.frames())?;
    let mut engine = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    assert!(
        engine.state().inverted.is_some(),
        "the song's cells hold EFx"
    );
    let with_efx = render(&mut engine, frames, 4_096)?;
    let mut plain_engine = plain_song.engine(RATE, PlaybackMode::Pass, None);
    let without_efx = render(&mut plain_engine, frames, 4_096)?;
    assert!(
        parting(&with_efx, &without_efx, 1e-4).is_some(),
        "EFx must invert frames in the engine's copy and change rendered output"
    );
    assert_eq!(first_frames(&song), before);
    Ok(())
}

#[test]
fn rendering_in_slices_of_any_length_plays_the_same_frames() -> TestResult {
    let song = song()?;
    let pass = song.measure_pass(RATE);
    let frames = usize::try_from(pass.frames())?;
    let whole = render(
        &mut song.engine(RATE, PlaybackMode::Pass, Some(&pass)),
        frames,
        frames,
    )?;
    for slice in [1, 97, 977, 4_096] {
        let sliced = render(
            &mut song.engine(RATE, PlaybackMode::Pass, Some(&pass)),
            frames,
            slice,
        )?;
        assert!(parting(&sliced, &whole, 0.0).is_none(), "slices of {slice}");
    }
    Ok(())
}

#[test]
fn a_snapshot_taken_while_the_song_plays_restores_into_a_fresh_engine_bit_for_bit() -> TestResult {
    let song = song()?;
    let pass = song.measure_pass(RATE);
    let mut through = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    let mut checked = 0_usize;
    for _ in 0..12 {
        render(&mut through, 7 * TICK, TICK)?;
        if through.ended() {
            break;
        }
        checked += 1;
        let snapshot = snapshot_of(through.state());
        let expected = render(&mut through, ROW, TICK)?;
        let mut restored = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
        restore_snapshot(restored.state_mut(), &pass, &snapshot);
        let actual = render(&mut restored, ROW, TICK)?;
        let parted = parting(&actual, &expected, 0.0);
        assert!(
            parted.is_none(),
            "at song frame {}: {parted:?}",
            snapshot.song_frame
        );
    }
    assert!(checked > 0, "premise: checked at least one snapshot");
    Ok(())
}

#[test]
fn a_seek_renders_on_as_playing_through_did() -> TestResult {
    let song = song()?;
    let pass = song.measure_pass(RATE);
    let frames = usize::try_from(pass.frames())?;
    let through = render(
        &mut song.engine(RATE, PlaybackMode::Pass, Some(&pass)),
        frames,
        TICK,
    )?;
    let mut checked = 0_usize;
    for tick in [3, 13, 50, 97, 150, 211, 260, 330] {
        let at = tick * TICK;
        let Some(expected) = through.get(at..at + 4 * TICK) else {
            continue;
        };
        checked += 1;
        for attached in [true, false] {
            let mut sought = song.engine(RATE, PlaybackMode::Pass, attached.then_some(&pass));
            sought.seek_frame(f64::from(u32::try_from(at)?));
            assert_eq!(sought.song_frame(), u64::try_from(at)?);
            let actual = render(&mut sought, 4 * TICK, TICK)?;
            // Unheard seek snaps gains to targets instead of ramping, allowing <= 1e-6 diff.
            let parted = parting(&actual, expected, 1e-6);
            assert!(
                parted.is_none(),
                "tick {tick}, pass attached {attached}: {parted:?}"
            );
        }
    }
    assert!(checked > 0, "premise: checked at least one seek point");
    Ok(())
}
