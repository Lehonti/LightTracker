#![cfg(feature = "test-api")]

use std::error::Error;

use lighttracker_engine::{
    MOD_FILTERS, ModFilter, ModFilterRule, PassTimeline, PlayAs, PlaybackMode, Song,
};

type TestResult = Result<(), Box<dyn Error>>;

const RATE: f64 = 48_000.0;
// 6 ticks x 960 frames (speed 6, 125 BPM at 48 kHz).
const ROW_FRAMES: usize = 5_760;
// ProTracker C-3 (16,574 Hz), reaching past the LED filter corner.
const PERIOD_C3: u16 = 214;
const COMMAND_EXTENDED: u8 = 0xE;
const NOISE_BYTES: usize = 4_096;
const PATTERNS_AT: usize = 1_084;

// (row, channel, period, sample, command, parameter)
type Cell = (usize, usize, u16, u8, u8, u8);

fn put(bytes: &mut [u8], at: usize, data: &[u8]) -> Result<(), Box<dyn Error>> {
    bytes
        .get_mut(at..at + data.len())
        .ok_or("write past the file")?
        .copy_from_slice(data);
    Ok(())
}

fn mod_bytes(cells: &[Cell]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut bytes = vec![0_u8; PATTERNS_AT + 64 * 4 * 4];
    put(&mut bytes, 0, b"amiga output")?;
    let words = u16::try_from(NOISE_BYTES / 2)?.to_be_bytes();
    put(&mut bytes, 20 + 22, &words)?;
    put(&mut bytes, 20 + 25, &[64])?;
    put(&mut bytes, 20 + 28, &words)?;
    for sample in 1..31 {
        put(&mut bytes, 20 + 30 * sample + 28, &1_u16.to_be_bytes())?;
    }
    put(&mut bytes, 950, &[1, 0x7F])?;
    put(&mut bytes, 1_080, b"M.K.")?;
    for &(row, channel, period, sample, command, parameter) in cells {
        let at = PATTERNS_AT + (row * 4 + channel) * 4;
        let [period_high, period_low] = period.to_be_bytes();
        put(
            &mut bytes,
            at,
            &[
                (sample & 0xF0) | (period_high & 0x0F),
                period_low,
                ((sample & 0x0F) << 4) | command,
                parameter,
            ],
        )?;
    }
    let mut seed = 0x2026_1201_u32;
    for _ in 0..NOISE_BYTES {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        bytes.push(seed.to_le_bytes()[0]);
    }
    Ok(bytes)
}

fn song_with(switches: &[(usize, u8)]) -> Result<Song, Box<dyn Error>> {
    let mut cells = vec![(0, 0, PERIOD_C3, 1, 0, 0)];
    cells.extend(
        switches
            .iter()
            .map(|&(row, parameter)| (row, 3, 0, 0, COMMAND_EXTENDED, parameter)),
    );
    Ok(Song::open(&mod_bytes(&cells)?)?)
}

fn render(song: &Song, model: ModFilter, frames: usize) -> Result<[Vec<f32>; 2], Box<dyn Error>> {
    let mut engine = song.engine(RATE, PlaybackMode::Pass, None);
    engine.set_mod_filter(model);
    let (mut left, mut right) = (vec![0.0_f32; frames], vec![0.0_f32; frames]);
    let mut done = 0;
    while done < frames {
        let block = (frames - done).min(4_096);
        engine.render(&mut left, &mut right, block, done)?;
        done += block;
    }
    Ok([left, right])
}

fn bits(frames: &[f32]) -> Vec<u32> {
    frames.iter().map(|value| value.to_bits()).collect()
}

fn same_bits(a: &[Vec<f32>; 2], b: &[Vec<f32>; 2], range: std::ops::Range<usize>) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| x.get(range.clone()).map(bits) == y.get(range.clone()).map(bits))
}

fn rms(frames: &[f32]) -> f64 {
    let sum: f64 = frames
        .iter()
        .map(|&value| f64::from(value) * f64::from(value))
        .sum();
    let count = f64::from(u32::try_from(frames.len()).unwrap_or(u32::MAX));
    (sum / count).sqrt()
}

#[test]
fn off_renders_bit_for_bit_as_an_engine_never_told_and_the_choice_is_kept() -> TestResult {
    let song = song_with(&[(16, 0x00), (32, 0x01)])?;
    let frames = 40 * ROW_FRAMES;
    let untold = {
        let mut engine = song.engine(RATE, PlaybackMode::Pass, None);
        assert_eq!(engine.mod_filter(), ModFilter::Off);
        let (mut left, mut right, mut mono) = (
            vec![0.0_f32; frames],
            vec![0.0_f32; frames],
            vec![0.0_f32; frames],
        );
        engine.render(&mut left, &mut right, frames, 0)?;
        let mut again = song.engine(RATE, PlaybackMode::Pass, None);
        again.render_mono(&mut mono, frames, 0)?;
        (left, right, mono)
    };
    for model in MOD_FILTERS {
        let mut engine = song.engine(RATE, PlaybackMode::Pass, None);
        engine.set_mod_filter(model);
        assert_eq!(engine.mod_filter(), model);
        engine.set_mod_filter(ModFilter::Off);
        assert_eq!(engine.mod_filter(), ModFilter::Off);
        let (mut left, mut right) = (vec![0.0_f32; frames], vec![0.0_f32; frames]);
        engine.render(&mut left, &mut right, frames, 0)?;
        assert_eq!(bits(&left), bits(&untold.0), "{model:?} then off, left");
        assert_eq!(bits(&right), bits(&untold.1), "{model:?} then off, right");
        let mut mono_engine = song.engine(RATE, PlaybackMode::Pass, None);
        mono_engine.set_mod_filter(model);
        mono_engine.set_mod_filter(ModFilter::Off);
        let mut mono = vec![0.0_f32; frames];
        mono_engine.render_mono(&mut mono, frames, 0)?;
        assert_eq!(bits(&mono), bits(&untold.2), "{model:?} then off, mono");
    }
    Ok(())
}

#[test]
fn e0x_is_heard_only_through_a_mod_filter_from_e00_to_e01() -> TestResult {
    let switched = song_with(&[(16, 0x00), (32, 0x01)])?;
    let plain = song_with(&[])?;
    let frames = 48 * ROW_FRAMES;
    let (on_at, off_at) = (16 * ROW_FRAMES, 32 * ROW_FRAMES);
    let quiet = render(&switched, ModFilter::Off, frames)?;
    assert!(same_bits(
        &quiet,
        &render(&plain, ModFilter::Off, frames)?,
        0..frames
    ));
    for model in [ModFilter::A500, ModFilter::A1200] {
        let heard = render(&switched, model, frames)?;
        let without = render(&plain, model, frames)?;
        assert!(
            same_bits(&heard, &without, 0..on_at),
            "{model:?} before E00"
        );
        assert!(
            same_bits(&heard, &without, off_at..frames),
            "{model:?} after E01"
        );
        for (side, (with_led, alone)) in heard.iter().zip(&without).enumerate() {
            let span = on_at + ROW_FRAMES..off_at;
            let differing = with_led
                .get(span.clone())
                .zip(alone.get(span.clone()))
                .map_or(0, |(a, b)| {
                    a.iter()
                        .zip(b)
                        .filter(|(x, y)| x.to_bits() != y.to_bits())
                        .count()
                });
            assert!(
                differing * 10 > span.len() * 9,
                "{model:?} side {side}: {differing} of {}",
                span.len()
            );
            let (led_level, open_level) = (
                rms(with_led.get(span.clone()).unwrap_or(&[])),
                rms(alone.get(span.clone()).unwrap_or(&[])),
            );
            assert!(
                led_level < 0.9 * open_level,
                "{model:?} side {side}: {led_level} against {open_level}"
            );
        }
        assert!(
            !same_bits(&heard, &quiet, 0..on_at),
            "{model:?} filters before the LED too"
        );
    }
    Ok(())
}

#[test]
fn a_seek_lands_with_the_led_state_the_song_had_there() -> TestResult {
    let song = song_with(&[(8, 0x00), (40, 0x01)])?;
    let plain = song_with(&[])?;
    let pass = song.measure_pass(RATE);
    let plain_pass = plain.measure_pass(RATE);
    for model in [ModFilter::A500, ModFilter::A1200] {
        for (target, led_on) in [(24_000.0, false), (144_000.0, true), (288_000.0, false)] {
            let seek = |song: &Song,
                        pass: Option<&PassTimeline>,
                        led: bool,
                        played_first: bool|
             -> Result<[Vec<f32>; 2], Box<dyn Error>> {
                let mut engine = song.engine(RATE, PlaybackMode::Pass, pass);
                engine.set_mod_filter(model);
                if played_first {
                    let (mut left, mut right) =
                        (vec![0.0_f32; 3 * ROW_FRAMES], vec![0.0_f32; 3 * ROW_FRAMES]);
                    engine.render(&mut left, &mut right, 3 * ROW_FRAMES, 0)?;
                }
                engine.seek_frame(target);
                assert_eq!(engine.state().led_filter, led, "{model:?} at {target}");
                let (mut left, mut right) = (vec![0.0_f32; 8_192], vec![0.0_f32; 8_192]);
                engine.render(&mut left, &mut right, 8_192, 0)?;
                Ok([left, right])
            };
            let restored = seek(&song, Some(&pass), led_on, false)?;
            let walked = seek(&song, None, led_on, false)?;
            assert!(
                same_bits(&restored, &walked, 0..8_192),
                "{model:?} at {target}"
            );
            let after_play = seek(&song, Some(&pass), led_on, true)?;
            assert!(
                same_bits(&restored, &after_play, 0..8_192),
                "{model:?} at {target} after play"
            );
            let unswitched = seek(&plain, Some(&plain_pass), false, false)?;
            assert_eq!(
                !same_bits(&restored, &unswitched, 0..8_192),
                led_on,
                "{model:?} at {target}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_row_seek_keeps_the_led_state_and_the_songs_start_turns_it_off() -> TestResult {
    let song = song_with(&[(8, 0x00)])?;
    let pass = song.measure_pass(RATE);
    let mut engine = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    engine.set_mod_filter(ModFilter::A500);
    let (mut left, mut right) = (
        vec![0.0_f32; 12 * ROW_FRAMES],
        vec![0.0_f32; 12 * ROW_FRAMES],
    );
    engine.render(&mut left, &mut right, 12 * ROW_FRAMES, 0)?;
    assert!(engine.state().led_filter);
    engine.seek(0, 0);
    assert!(engine.state().led_filter);
    engine.seek_frame(0.0);
    assert!(!engine.state().led_filter);
    engine.render(&mut left, &mut right, 12 * ROW_FRAMES, 0)?;
    assert!(engine.state().led_filter);
    let mut unmeasured = song.engine(RATE, PlaybackMode::Pass, None);
    unmeasured.render(&mut left, &mut right, 12 * ROW_FRAMES, 0)?;
    assert!(unmeasured.state().led_filter);
    unmeasured.seek_frame(0.0);
    assert!(
        !unmeasured.state().led_filter,
        "a walk from the song's start starts with the filter off"
    );
    engine.seek(0, 20);
    engine.render(&mut left, &mut right, ROW_FRAMES, 0)?;
    let silent = left
        .get(..ROW_FRAMES)
        .zip(right.get(..ROW_FRAMES))
        .is_some_and(|(l, r)| l.iter().chain(r).all(|value| value.to_bits() == 0));
    assert!(silent, "the filters' memory sounded after a row seek");
    Ok(())
}

#[test]
fn every_render_cut_and_every_engine_render_alike() -> TestResult {
    let song = song_with(&[(16, 0x00), (32, 0x01)])?;
    let (start, frames) = (16 * ROW_FRAMES - 3_000, 6_000);
    for model in [ModFilter::A500, ModFilter::A1200] {
        let whole = render(&song, model, start + frames)?;
        let mut engine = song.engine(RATE, PlaybackMode::Pass, None);
        engine.set_mod_filter(model);
        let (mut left, mut right) = (vec![0.0_f32; start + frames], vec![0.0_f32; start + frames]);
        engine.render(&mut left, &mut right, start, 0)?;
        let cuts = [1_usize, 2, 959, 960, 961, 17, 1_100];
        let mut at = start;
        for cut in cuts.into_iter().cycle() {
            if at >= start + frames {
                break;
            }
            let cut = cut.min(start + frames - at);
            engine.render(&mut left, &mut right, cut, at)?;
            at += cut;
        }
        assert!(
            same_bits(&whole, &[left, right], 0..start + frames),
            "{model:?}"
        );
        assert!(same_bits(
            &whole,
            &render(&song, model, start + frames)?,
            0..start + frames
        ));
    }
    Ok(())
}

#[test]
fn openmpt_disables_mod_filter_on_seven_led_transitions_or_past_mod_range_notes() -> TestResult {
    // libopenmpt SONG_ISAMIGA threshold: 6 keeps filter, 7 disables.
    let led_mod = |transitions: usize| -> Result<Vec<u8>, Box<dyn Error>> {
        let mut cells = vec![(0, 0, PERIOD_C3, 1, 0, 0)];
        for step in 0..transitions {
            cells.push((step + 1, 3, 0, 0, COMMAND_EXTENDED, u8::try_from(step & 1)?));
        }
        mod_bytes(&cells)
    };
    let six_openmpt = Song::open_with(&led_mod(6)?, PlayAs::Openmpt)?;
    assert_eq!(
        six_openmpt.module().rules().mod_filter,
        ModFilterRule::ByFormat
    );
    let led_bytes = led_mod(7)?;
    let tracker_led = Song::open_with(&led_bytes, PlayAs::Tracker)?;
    let openmpt_led = Song::open_with(&led_bytes, PlayAs::Openmpt)?;
    assert_eq!(
        tracker_led.module().rules().mod_filter,
        ModFilterRule::ByFormat
    );
    assert_eq!(openmpt_led.module().rules().mod_filter, ModFilterRule::Off);
    let frames = 4 * ROW_FRAMES;
    let off = render(&openmpt_led, ModFilter::Off, frames)?;
    let a500 = render(&openmpt_led, ModFilter::A500, frames)?;
    assert!(
        same_bits(&off, &a500, 0..frames),
        "7 LED transitions disable A500 filter in OpenMPT mode"
    );

    // Period 1712 is outside the 3-octave Amiga range.
    let past_bytes = mod_bytes(&[(0, 0, PERIOD_C3, 1, 0, 0), (1, 1, 1712, 1, 0, 0)])?;
    let tracker_past = Song::open_with(&past_bytes, PlayAs::Tracker)?;
    let openmpt_past = Song::open_with(&past_bytes, PlayAs::Openmpt)?;
    assert_eq!(
        tracker_past.module().rules().mod_filter,
        ModFilterRule::ByFormat
    );
    assert_eq!(openmpt_past.module().rules().mod_filter, ModFilterRule::Off);
    let past_off = render(&openmpt_past, ModFilter::Off, frames)?;
    let past_a1200 = render(&openmpt_past, ModFilter::A1200, frames)?;
    assert!(
        same_bits(&past_off, &past_a1200, 0..frames),
        "notes past Amiga octaves disable A1200 filter in OpenMPT mode"
    );
    Ok(())
}
