#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::fs;
use std::num::{NonZeroU8, NonZeroU32};
use std::process::Command;
use std::sync::Arc;

use lighttracker_engine::{
    CELL_BYTES, ChannelCount, ChannelView, Effect, Engine, EngineView, Envelope, EnvelopePoint,
    EnvelopeValue, Extended, FormatRefusal, FrequencyModel, Instrument, InstrumentModelError,
    KEY_OFF_NOTE, KEYMAP_NOTES, LAST_NOTE, LoopKind, LoopSpan, MIDDLE_C_RATE, MISSING_PATTERN_ROWS,
    MiddleCNotes, MiddleCRate, Module, ModuleError, ModuleFormat, MtmField, MtmRefusal,
    NonEmptyVec, OPL_PATCH_BYTES, OffsetPastLoop, OutOfRangeOrderIndex, PAN64_FIRST, ParseWarning,
    Pattern, PatternRows, PlayAs, PlaybackMode, PlaybackRules, RenderError, RetriggerRule,
    STEREO_SEPARATION_LEAST, STEREO_SEPARATION_MOST, STEREO_SEPARATION_NEUTRAL, Sample, SampleLoop,
    SampleParts, SampleVolume, ScreamTrackerRuleOptions, SnapshotInterval, Song,
    StereoSeparationError, StmField, StmRefusal, TICK_SECONDS_AT_ONE_BPM, Tempo,
    TonePortaOnStopped, Tuning, UltField, UltRefusal, VibratoType, clamp_seek_target, f64_to_f32,
    fast_tracker_rules, log2, parse_module, pow, protracker_rules, round_half_up,
    scream_tracker_rules, tempo_of_tempo_byte,
};
use lighttracker_fixtures::charsets::{Charset, encode_text};
use lighttracker_fixtures::families_song::{CRAFTED_SONGS, crafted_song, song_of_families};
use lighttracker_fixtures::far_families::far_families;
use lighttracker_fixtures::far_writer::{
    FarFile, FarFrames, FarLoop, FarPattern, FarSample, effect as far_effect,
    effect_cell as far_effect_cell, lay_out_far, note_cell as far_note_cell,
};
use lighttracker_fixtures::it_writer::{
    ItBits, ItCell, ItLoop, ItPattern, ItSample, ItSong, write_it,
};
use lighttracker_fixtures::libopenmpt::{
    COMPARE_RATE, COMPARE_RATE_F64, Comparison, StereoPcm, cents_above, cents_by_tick,
    compare_renders, compare_with_libopenmpt, engine_render, render_tracker, tone_frequency,
};
use lighttracker_fixtures::mod_song::{ModSong, mod_instrument_of, mod_song_of};
use lighttracker_fixtures::mod_writer::write_mod;
use lighttracker_fixtures::mtm_song::{MtmSong, mtm_instrument_of, mtm_song_of};
use lighttracker_fixtures::mtm_writer::write_mtm;
use lighttracker_fixtures::order_lists::{
    END, MARKER, STM_END, jump_from, list_of, mod_file, mtm_file, no_jumps, s3m_file, s3m_file_of,
    stm_file, ult_file, xm_file, xm_file_of,
};
use lighttracker_fixtures::primitives::{
    TempDir, XorShift32, f64_to_usize_trunc, low_u8_usize, low_u16_usize, low_u32_usize, round_i32,
    u64_to_f64, usize_to_f64,
};
use lighttracker_fixtures::rules::draft_rules;
use lighttracker_fixtures::s3m_families::s3m_families;
use lighttracker_fixtures::s3m_song::{S3mSong, note as s3m_note, s3m_instrument_of, s3m_song_of};
use lighttracker_fixtures::s3m_writer::{S3M_TRACKERS, write_s3m};
use lighttracker_fixtures::showcase::{SHOWCASE_S3M, SHOWCASE_XM, showcase_module};
use lighttracker_fixtures::six69_families::six69_families;
use lighttracker_fixtures::six69_writer::{
    Six69File, Six69Magic, Six69Pattern, Six69Sample, command as six69_command,
    command_cell as six69_command_cell, lay_out_six69, note_cell as six69_note_cell,
};
use lighttracker_fixtures::song::{
    CellAt, empty_xm_instrument, envelope_of, instrument_of, mode_of, never_jumps_back, pattern_of,
    sample_loop, sample_of, song_of, tone, with_instrument_parts, with_module_parts,
    with_sample_parts,
};
use lighttracker_fixtures::stm_song::{StmSong, stm_instrument_of, stm_note, stm_song_of};
use lighttracker_fixtures::stm_writer::{
    STM_HEADER_BYTES, STM_SAMPLE_HEADER_BYTES, STM_SAMPLE_SLOTS, write_stm,
};
use lighttracker_fixtures::ult_song::{UltSong, ult_instrument_of, ult_song_of};
use lighttracker_fixtures::ult_writer::write_ult;
use lighttracker_fixtures::xm_families::space_pad_ft2_header;
use lighttracker_fixtures::xm_writer::write_xm;

const RATE_48K: f64 = 48_000.0;
const RATE_48K_USIZE: usize = 48_000;
const BLOCK: usize = 128;
const TICK_FRAMES_125: usize = 960;
const C4: u8 = 49;
const PATTERN_SECONDS: f64 = 7.68;
const OPL_SONG: &str = "s3m: AdLib melody synthesis and key-off release";

fn f32_canonical_bits(v: f32) -> u32 {
    let bits = v.to_bits();
    if bits == (-0.0_f32).to_bits() {
        0.0_f32.to_bits()
    } else {
        bits
    }
}

fn assert_f64_bits_eq(actual: f64, expected: f64, what: &str) {
    assert_eq!(
        actual.to_bits(),
        expected.to_bits(),
        "{what}: got {actual} (0x{:016x}), expected {expected} (0x{:016x})",
        actual.to_bits(),
        expected.to_bits()
    );
}

fn assert_opt_f64_slice_bits_eq(actual: &[Option<f64>], expected: &[Option<f64>], what: &str) {
    let actual_bits: Vec<Option<u64>> = actual.iter().map(|v| v.map(f64::to_bits)).collect();
    let expected_bits: Vec<Option<u64>> = expected.iter().map(|v| v.map(f64::to_bits)).collect();
    assert_eq!(
        actual_bits, expected_bits,
        "{what}: actual={actual:?}, expected={expected:?}"
    );
}

fn channel_view_bit_eq(a: &ChannelView, b: &ChannelView) -> bool {
    a.active == b.active
        && a.instrument == b.instrument
        && a.sample_index == b.sample_index
        && a.position.to_bits() == b.position.to_bits()
        && a.step.to_bits() == b.step.to_bits()
        && a.level.to_bits() == b.level.to_bits()
        && a.pan.to_bits() == b.pan.to_bits()
        && a.note == b.note
        && a.triggered_at == b.triggered_at
}

fn view_bit_eq(a: &EngineView, b: &EngineView) -> bool {
    a.order == b.order
        && a.pattern == b.pattern
        && a.row == b.row
        && a.rows == b.rows
        && a.tick == b.tick
        && a.speed == b.speed
        && a.tempo.to_bits() == b.tempo.to_bits()
        && a.global_volume.to_bits() == b.global_volume.to_bits()
        && a.frames == b.frames
        && a.seconds.to_bits() == b.seconds.to_bits()
        && a.ended == b.ended
        && a.loop_count == b.loop_count
        && a.channels().len() == b.channels().len()
        && a.channels()
            .iter()
            .zip(b.channels().iter())
            .all(|(ca, cb)| channel_view_bit_eq(ca, cb))
}

fn assert_view_bit_eq(actual: &EngineView, expected: &EngineView, what: &str) {
    assert!(
        view_bit_eq(actual, expected),
        "{what}: views differ:\nactual:   {actual:?}\nexpected: {expected:?}"
    );
}

fn view_of(engine: &Engine, channels: ChannelCount) -> EngineView {
    let mut view = EngineView::empty(channels);
    engine.view_into(&mut view);
    view
}

fn channel_in(view: &EngineView, index: usize) -> Result<ChannelView, String> {
    view.channels()
        .get(index)
        .copied()
        .ok_or_else(|| format!("the view has no channel {index}"))
}

fn assert_same_samples(actual: &[f32], expected: &[f32], what: &str) {
    assert_eq!(actual.len(), expected.len(), "{what}: length");
    for (idx, (&a, &b)) in actual.iter().zip(expected.iter()).enumerate() {
        assert_eq!(
            a.to_bits(),
            b.to_bits(),
            "{what}: frame {idx} is {a}, expected {b}"
        );
    }
}

fn assert_same_stereo(actual: &StereoPcm, expected: &StereoPcm, what: &str) {
    assert_same_samples(&actual.left, &expected.left, &format!("{what}, left"));
    assert_same_samples(&actual.right, &expected.right, &format!("{what}, right"));
}

fn first_stereo_diff(a: &StereoPcm, b: &StereoPcm) -> Option<usize> {
    if a.left.len() != b.left.len() || a.right.len() != b.right.len() {
        return Some(0);
    }
    a.left
        .iter()
        .zip(b.left.iter())
        .zip(a.right.iter().zip(b.right.iter()))
        .position(|((al, bl), (ar, br))| {
            al.to_bits() != bl.to_bits() || ar.to_bits() != br.to_bits()
        })
}

fn peak_slice(samples: &[f32]) -> f64 {
    samples
        .iter()
        .fold(0.0_f64, |most, &s| most.max(f64::from(s).abs()))
}

fn render_in_blocks(engine: &mut Engine, frames: usize, block: usize) -> Result<StereoPcm, String> {
    let mut left = vec![0.0_f32; frames];
    let mut right = vec![0.0_f32; frames];
    let mut offset = 0_usize;
    while offset < frames {
        let count = block.min(frames - offset);
        engine
            .render(&mut left, &mut right, count, offset)
            .map_err(|err| format!("render failed at {offset}: {err}"))?;
        offset += count;
    }
    Ok(StereoPcm { left, right })
}

fn play_discard(engine: &mut Engine, frames: usize) -> Result<(), String> {
    let mut left = vec![0.0_f32; 4_096];
    let mut right = vec![0.0_f32; 4_096];
    let mut done = 0_usize;
    while done < frames {
        let count = 4_096.min(frames - done);
        engine
            .render(&mut left, &mut right, count, 0)
            .map_err(|err| format!("play render failed at {done}: {err}"))?;
        done += count;
    }
    Ok(())
}

fn showcase_parsed(name: &str) -> Result<Module, String> {
    let bytes = showcase_module(name)?;
    let parsed = parse_module(&bytes).map_err(|err| format!("parse {name} failed: {err:?}"))?;
    assert!(
        parsed.warnings().is_empty(),
        "{name} emitted unexpected warnings: {:?}",
        parsed.warnings()
    );
    Ok(parsed.into_parts().0)
}

fn open_named_song(name: &str) -> Result<(Song, Module), String> {
    if let Some(module) = crafted_song(name)? {
        let song = Song::from_module(Arc::new(module.clone()));
        return Ok((song, module));
    }
    if let Some(s3m_name) = name.strip_prefix("s3m: ") {
        let families = s3m_families()?;
        if let Some(family) = families.into_iter().find(|f| f.name == s3m_name) {
            let module = song_of_families(&[family])?;
            let song = Song::from_module(Arc::new(module.clone()));
            return Ok((song, module));
        }
    }
    if let Some(six69_name) = name.strip_prefix("669: ") {
        let families = six69_families();
        if let Some(family) = families.into_iter().find(|f| f.name == six69_name) {
            let bytes = lay_out_six69(&family.file);
            let song = Song::open(&bytes)
                .map_err(|err| format!("Song::open refused '{name}': {err:?}"))?;
            let module = (**song.module()).clone();
            return Ok((song, module));
        }
    }
    if let Some(far_name) = name.strip_prefix("far: ") {
        let families = far_families();
        if let Some(family) = families.into_iter().find(|f| f.name == far_name) {
            let bytes = lay_out_far(&family.file);
            let song = Song::open(&bytes)
                .map_err(|err| format!("Song::open refused '{name}': {err:?}"))?;
            let module = (**song.module()).clone();
            return Ok((song, module));
        }
    }
    let bytes = showcase_module(name)?;
    let song = Song::open(&bytes).map_err(|err| format!("Song::open refused '{name}': {err:?}"))?;
    let module = (**song.module()).clone();
    Ok((song, module))
}

const ALLOCATION_CRAFTED_EXTRA: [&str; 2] = ["669: slides, lasting on later rows", "far: vibrato"];

fn is_opl_only(module: &Module) -> bool {
    let mut saw_sample = false;
    for instrument in module.instruments() {
        for sample in instrument.samples() {
            saw_sample = true;
            if sample.opl().is_none() {
                return false;
            }
        }
    }
    saw_sample
}

fn longest_tick_frames_48k() -> u64 {
    let min_tempo = (1_u8..=255)
        .map(tempo_of_tempo_byte)
        .fold(32.0_f64, f64::min);
    let ceil_frames = ((RATE_48K * TICK_SECONDS_AT_ONE_BPM) / min_tempo).ceil();
    u64::try_from(f64_to_usize_trunc(ceil_frames)).unwrap_or(u64::MAX)
}

#[test]
fn allocation_all_showcases_crafted_songs_and_families_render_cleanly_with_chunk_invariance()
-> Result<(), String> {
    let mut names: Vec<&str> = Vec::with_capacity(12);
    names.extend_from_slice(&SHOWCASE_XM);
    names.extend_from_slice(&SHOWCASE_S3M);
    names.extend_from_slice(&CRAFTED_SONGS);
    names.extend_from_slice(&ALLOCATION_CRAFTED_EXTRA);

    let chunk_sizes: [usize; 6] = [1, 13, 64, 127, 257, 1_024];
    let frames = 2 * RATE_48K_USIZE;

    for name in names {
        let (song, module) = open_named_song(name)?;
        let pass = song.measure_pass(RATE_48K);
        assert!(pass.frames() > 0, "{name}: pass has zero frames");

        let mut steady = song.engine(RATE_48K, PlaybackMode::Loop, Some(&pass));
        let expected = render_in_blocks(&mut steady, frames, BLOCK)?;
        for (&l, &r) in expected.left.iter().zip(expected.right.iter()) {
            assert!(
                l.is_finite() && (-1.0..=1.0).contains(&l),
                "{name}: invalid left sample {l}"
            );
            assert!(
                r.is_finite() && (-1.0..=1.0).contains(&r),
                "{name}: invalid right sample {r}"
            );
        }
        let peak = peak_slice(&expected.left).max(peak_slice(&expected.right));
        assert!(peak > 0.05, "{name}: window is silent (peak {peak})");

        let mut chunked = song.engine(RATE_48K, PlaybackMode::Loop, Some(&pass));
        let mut actual_left = vec![0.0_f32; frames];
        let mut actual_right = vec![0.0_f32; frames];
        let mut offset = 0_usize;
        let mut pick = 0_usize;
        while offset < frames {
            let size = chunk_sizes
                .get(pick % chunk_sizes.len())
                .copied()
                .unwrap_or(BLOCK);
            let count = size.min(frames - offset);
            chunked
                .render(&mut actual_left, &mut actual_right, count, offset)
                .map_err(|err| format!("{name}: chunked render failed: {err}"))?;
            offset += count;
            pick += 1;
        }
        let actual = StereoPcm {
            left: actual_left,
            right: actual_right,
        };
        assert_same_stereo(&actual, &expected, &format!("{name} chunk invariance"));
        assert_view_bit_eq(
            &view_of(&chunked, module.channels()),
            &view_of(&steady, module.channels()),
            &format!("{name} chunk invariance view"),
        );
    }

    let (opl_song, opl_module) = open_named_song(OPL_SONG)?;
    assert!(
        is_opl_only(&opl_module),
        "the song has a sample that is not an AdLib voice"
    );
    let opl_pass = opl_song.measure_pass(RATE_48K);
    let mut opl_steady = opl_song.engine(RATE_48K, PlaybackMode::Loop, Some(&opl_pass));
    let opl_expected = render_in_blocks(&mut opl_steady, RATE_48K_USIZE, BLOCK)?;
    let mut opl_chunked = opl_song.engine(RATE_48K, PlaybackMode::Loop, Some(&opl_pass));
    let mut opl_left = vec![0.0_f32; RATE_48K_USIZE];
    let mut opl_right = vec![0.0_f32; RATE_48K_USIZE];
    let mut offset = 0_usize;
    let mut pick = 0_usize;
    while offset < RATE_48K_USIZE {
        let size = chunk_sizes
            .get(pick % chunk_sizes.len())
            .copied()
            .unwrap_or(BLOCK);
        let count = size.min(RATE_48K_USIZE - offset);
        opl_chunked
            .render(&mut opl_left, &mut opl_right, count, offset)
            .map_err(|err| format!("OPL chunked render failed: {err}"))?;
        offset += count;
        pick += 1;
    }
    assert_same_stereo(
        &StereoPcm {
            left: opl_left,
            right: opl_right,
        },
        &opl_expected,
        "OPL song chunk invariance",
    );

    // 1 s rendered above + 53 s = 54 s warm-up.
    play_discard(&mut opl_steady, 53 * RATE_48K_USIZE)?;
    let warm_second = render_in_blocks(&mut opl_steady, RATE_48K_USIZE, BLOCK)?;
    let silent_frames = warm_second
        .left
        .iter()
        .zip(warm_second.right.iter())
        .filter(|&(&l, &r)| f32_canonical_bits(l) == 0 && f32_canonical_bits(r) == 0)
        .count();
    assert_eq!(
        silent_frames, 0,
        "frames of the OPL window in which no OPL voice sounded"
    );
    Ok(())
}

#[test]
fn allocation_seek_to_tenth_of_pass_premises_and_audible_window() -> Result<(), String> {
    let longest_tick = longest_tick_frames_48k();
    let mut names: Vec<&str> = Vec::with_capacity(12);
    names.extend_from_slice(&SHOWCASE_XM);
    names.extend_from_slice(&SHOWCASE_S3M);
    names.extend_from_slice(&CRAFTED_SONGS);
    names.extend_from_slice(&ALLOCATION_CRAFTED_EXTRA);
    names.push(OPL_SONG);

    for name in names {
        let (song, _) = open_named_song(name)?;
        let pass = song.measure_pass(RATE_48K);
        let mut engine = song.engine(RATE_48K, PlaybackMode::Loop, Some(&pass));
        let target = u64::try_from(f64_to_usize_trunc(
            (u64_to_f64(pass.frames()) * 0.1).floor(),
        ))
        .unwrap_or(0);
        let away = (pass.frames() / 2).max(target.saturating_add(1));
        engine.seek_frame(u64_to_f64(away));
        let frame_before = engine.song_frame();
        assert!(
            frame_before.saturating_add(longest_tick) < target || frame_before > target,
            "{name}: the engine stood at {frame_before} before the seek to {target}"
        );

        engine.seek_frame(u64_to_f64(target));
        let landed = engine.song_frame();
        assert!(
            landed <= target && target < landed.saturating_add(longest_tick),
            "{name}: seek to {target} landed at {landed}, ticks of at most {longest_tick} frames"
        );
        let after_seek = render_in_blocks(&mut engine, RATE_48K_USIZE, BLOCK)?;
        for (&l, &r) in after_seek.left.iter().zip(after_seek.right.iter()) {
            assert!(l.is_finite() && (-1.0..=1.0).contains(&l));
            assert!(r.is_finite() && (-1.0..=1.0).contains(&r));
        }
        let seek_peak = peak_slice(&after_seek.left);
        assert!(
            seek_peak > 0.05,
            "{name}: window after seek is silent (peak {seek_peak})"
        );
    }
    Ok(())
}

const UNWRITTEN: u8 = 9;

fn seconds_with(bytes: &[u8], play_as: PlayAs) -> Result<f64, String> {
    let song = Song::open_with(bytes, play_as).map_err(|err| format!("refused: {err:?}"))?;
    Ok(song.measure_pass(RATE_48K).seconds())
}

#[test]
fn blank_pattern_unwritten_at_end_plays_blank_rows_before_song_ends() -> Result<(), String> {
    assert_eq!(
        MISSING_PATTERN_ROWS, 64,
        "the lengths below count 64 blank rows"
    );
    let layout = list_of(&[0, 1, UNWRITTEN], 2, no_jumps());
    let files: [(&str, Vec<u8>); 4] = [
        ("s3m", s3m_file(&layout)?),
        ("xm", xm_file(&layout, 0)?),
        ("mtm", mtm_file(&layout)),
        ("ult", ult_file(&layout)?),
    ];
    let expected_warning = ParseWarning::OrderOutOfRange {
        order: OutOfRangeOrderIndex::new(2).map_err(|e| e.to_string())?,
        pattern: UNWRITTEN,
    };
    for (format, bytes) in files {
        let parsed = parse_module(&bytes).map_err(|err| format!("{format} refused: {err:?}"))?;
        assert_eq!(parsed.module().orders(), &[0, 1, UNWRITTEN], "{format}");
        assert_eq!(parsed.warnings(), &[expected_warning], "{format}");
        let mod_secs = Song::from_module(Arc::new(parsed.module().clone()))
            .measure_pass(RATE_48K)
            .seconds();
        assert_f64_bits_eq(mod_secs, 3.0 * PATTERN_SECONDS, format);
        assert_f64_bits_eq(
            seconds_with(&bytes, PlayAs::Openmpt)?,
            2.0 * PATTERN_SECONDS,
            &format!("openmpt {format}"),
        );
    }

    let mod_end = mod_file(&[0, 200]);
    assert_f64_bits_eq(
        seconds_with(&mod_end, PlayAs::Tracker)?,
        2.0 * PATTERN_SECONDS,
        "mod tracker",
    );
    assert_f64_bits_eq(
        seconds_with(&mod_end, PlayAs::Openmpt)?,
        PATTERN_SECONDS,
        "mod openmpt",
    );

    let stored = seconds_with(
        &stm_file(&list_of(&[0, 1], 2, no_jumps()))?,
        PlayAs::Tracker,
    )?;
    let stm_end = stm_file(&layout)?;
    assert_f64_bits_eq(
        seconds_with(&stm_end, PlayAs::Tracker)?,
        (stored * 3.0) / 2.0,
        "stm tracker",
    );
    assert_f64_bits_eq(
        seconds_with(&stm_end, PlayAs::Openmpt)?,
        stored,
        "stm openmpt",
    );
    Ok(())
}

#[test]
fn blank_pattern_unwritten_in_mid_song_s3m_xm_mod() -> Result<(), String> {
    let mid = list_of(&[0, UNWRITTEN, 1], 2, no_jumps());
    let s3m_mid = s3m_file(&mid)?;
    let xm_mid = xm_file(&mid, 0)?;
    let mod_mid = mod_file(&[0, 200, 0]);
    for (label, bytes) in [("s3m", &s3m_mid), ("xm", &xm_mid), ("mod", &mod_mid)] {
        assert_f64_bits_eq(
            seconds_with(bytes, PlayAs::Tracker)?,
            3.0 * PATTERN_SECONDS,
            &format!("tracker {label}"),
        );
        assert_f64_bits_eq(
            seconds_with(bytes, PlayAs::Openmpt)?,
            2.0 * PATTERN_SECONDS,
            &format!("openmpt {label}"),
        );
    }
    Ok(())
}

#[test]
fn blank_pattern_unwritten_in_mid_song_mtm_ult_stm() -> Result<(), String> {
    let mid = list_of(&[0, UNWRITTEN, 1], 2, no_jumps());
    let mtm_mid = mtm_file(&mid);
    let ult_mid = ult_file(&mid)?;
    let stm_mid = stm_file(&mid)?;
    assert_f64_bits_eq(
        seconds_with(&mtm_mid, PlayAs::Tracker)?,
        3.0 * PATTERN_SECONDS,
        "mtm tracker",
    );
    assert_f64_bits_eq(
        seconds_with(&ult_mid, PlayAs::Tracker)?,
        3.0 * PATTERN_SECONDS,
        "ult tracker",
    );
    let stored = seconds_with(
        &stm_file(&list_of(&[0, 1], 2, no_jumps()))?,
        PlayAs::Tracker,
    )?;
    assert_f64_bits_eq(
        seconds_with(&stm_mid, PlayAs::Tracker)?,
        (stored * 3.0) / 2.0,
        "stm tracker",
    );
    assert_f64_bits_eq(
        seconds_with(&mtm_mid, PlayAs::Openmpt)?,
        2.0 * PATTERN_SECONDS,
        "mtm openmpt",
    );
    assert_f64_bits_eq(
        seconds_with(&ult_mid, PlayAs::Openmpt)?,
        2.0 * PATTERN_SECONDS,
        "ult openmpt",
    );
    assert_f64_bits_eq(
        seconds_with(&stm_mid, PlayAs::Openmpt)?,
        stored,
        "stm openmpt",
    );
    Ok(())
}

#[test]
fn blank_pattern_stm_note_on_last_row_rings_into_blank_pattern() -> Result<(), String> {
    let wave: Vec<f32> = (0..64_usize)
        .map(|frame| if frame % 16 < 8 { 0.5_f32 } else { -0.5_f32 })
        .collect();
    let build_stm = |orders: &[u8]| -> Result<Vec<u8>, String> {
        let module = stm_song_of(StmSong {
            patterns: vec![
                pattern_of(64, 4, &[])?,
                pattern_of(64, 4, &[(63, 0, 49, 1, 0, 0, 0)])?,
            ],
            orders: orders.to_vec(),
            instruments: vec![stm_instrument_of("tone", &wave, true, 8_363.0)?],
            tempo: 0x60,
            global_volume: 64,
        })?;
        write_stm(&module)
    };
    let two_patterns = seconds_with(&build_stm(&[0, 1])?, PlayAs::Tracker)?;
    let mut bytes = build_stm(&[0, 1, 1])?;
    let patch_at = STM_HEADER_BYTES + STM_SAMPLE_SLOTS * STM_SAMPLE_HEADER_BYTES + 2;
    let slot = bytes
        .get_mut(patch_at)
        .ok_or_else(|| String::from("STM order table patch out of bounds"))?;
    *slot = UNWRITTEN;

    let ringing = parse_module(&bytes).map_err(|err| format!("refused: {err:?}"))?;
    assert_eq!(ringing.module().orders(), &[0, 1, UNWRITTEN]);
    let render = engine_render(ringing.module(), RATE_48K)?;
    let blank_starts = usize::try_from(round_i32(two_patterns * RATE_48K))
        .map_err(|_| String::from("negative blank_starts"))?;
    assert!(
        render.left.len() > blank_starts + RATE_48K_USIZE,
        "the song plays past its second pattern: {} frames",
        render.left.len()
    );
    let first_second = render
        .left
        .get(blank_starts..blank_starts + RATE_48K_USIZE)
        .ok_or_else(|| String::from("first_second slice out of bounds"))?;
    let peak = peak_slice(first_second);
    assert!(
        peak > 0.01,
        "the note rings into the blank pattern: peak {peak}"
    );
    Ok(())
}

fn draft_engine(
    module: &Module,
    sample_rate: f64,
    loop_mode: bool,
) -> Result<(Engine, ChannelCount), String> {
    let drafted = with_module_parts(module, |parts| {
        parts.rules = draft_rules(module.rules().periods);
    })?;
    let channels = drafted.channels();
    let song = Song::from_module(Arc::new(drafted));
    Ok((song.engine(sample_rate, mode_of(loop_mode), None), channels))
}

fn tick_views(engine: &mut Engine, channels: ChannelCount, ticks: usize) -> Vec<EngineView> {
    let mut views = Vec::with_capacity(ticks);
    for idx in 0..ticks {
        assert!(engine.advance_tick() > 0, "tick {idx}: length");
        views.push(view_of(engine, channels));
    }
    views
}

fn tick_run(
    module: &Module,
    sample_rate: f64,
    loop_mode: bool,
    ticks: usize,
) -> Result<Vec<EngineView>, String> {
    let (mut engine, channels) = draft_engine(module, sample_rate, loop_mode)?;
    Ok(tick_views(&mut engine, channels, ticks))
}

fn one_channel_draft(rows: u16, cells: &[CellAt]) -> Result<Module, String> {
    let loud = instrument_of(vec![sample_of(&tone(4_096), LoopKind::Forward, 0, 4_096)?])?;
    song_of(1, vec![pattern_of(rows, 1, cells)?], vec![0], vec![loud])
}

#[test]
fn crafted_dxy_and_bxx_on_same_row_keep_break_row() -> Result<(), String> {
    let pairs = [
        ((Effect::PatternBreak, 0x05_u8), (Effect::Jump, 0x01_u8)),
        ((Effect::Jump, 0x01_u8), (Effect::PatternBreak, 0x05_u8)),
    ];
    let speed1 = NonZeroU8::new(1).ok_or_else(|| String::from("speed 1"))?;
    for ((first, first_param), (second, second_param)) in pairs {
        let jumps = pattern_of(
            8,
            2,
            &[
                (0, 0, 0, 0, 0, first.as_u8(), first_param),
                (0, 1, 0, 0, 0, second.as_u8(), second_param),
            ],
        )?;
        let base = song_of(
            2,
            vec![jumps, pattern_of(8, 2, &[])?],
            vec![0, 1],
            vec![instrument_of(Vec::new())?],
        )?;
        let module = with_module_parts(&base, |p| p.default_speed = speed1)?;
        let views = tick_run(&module, RATE_48K, true, 2)?;
        let next = views.get(1).ok_or_else(|| String::from("missing tick 1"))?;
        assert_eq!((next.order, next.row), (1, 5), "{first:?} then {second:?}");
    }
    Ok(())
}

#[test]
fn crafted_f20_tempo_32_and_f1f_speed_31() -> Result<(), String> {
    let module = one_channel_draft(
        4,
        &[
            (0, 0, 0, 0, 0, Effect::SpeedTempo.as_u8(), 0x20),
            (1, 0, 0, 0, 0, Effect::SpeedTempo.as_u8(), 0x1f),
        ],
    )?;
    let (mut engine, channels) = draft_engine(&module, RATE_48K, true)?;
    assert_eq!(engine.advance_tick(), 3_750); // 48000 * 2.5 / 32
    let views = tick_views(&mut engine, channels, 6);
    let v4 = views.get(4).ok_or_else(|| String::from("missing v4"))?;
    let v5 = views.get(5).ok_or_else(|| String::from("missing v5"))?;
    assert_eq!(v4.speed, 6, "row 0 keeps default speed");
    assert_f64_bits_eq(v4.tempo, 32.0, "row 0 tempo");
    assert_eq!((v5.row, v5.speed), (1, 31), "row 1 sets 31 ticks a row");
    assert_f64_bits_eq(v5.tempo, 32.0, "row 1 tempo");
    Ok(())
}

#[test]
fn crafted_e60_and_e61_pattern_loop() -> Result<(), String> {
    let speed1 = NonZeroU8::new(1).ok_or_else(|| String::from("speed 1"))?;
    let base = one_channel_draft(
        8,
        &[
            (2, 0, 0, 0, 0, Effect::Extended.as_u8(), 0x60),
            (4, 0, 0, 0, 0, Effect::Extended.as_u8(), 0x61),
        ],
    )?;
    let module = with_module_parts(&base, |p| p.default_speed = speed1)?;
    let rows: Vec<usize> = tick_run(&module, RATE_48K, true, 11)?
        .iter()
        .map(|v| v.row)
        .collect();
    assert_eq!(rows, [0, 1, 2, 3, 4, 2, 3, 4, 5, 6, 7]);
    Ok(())
}

#[test]
fn crafted_ea0_repeats_last_eax() -> Result<(), String> {
    let vol32 = SampleVolume::new(32.0).map_err(|e| e.to_string())?;
    let quiet_sample = with_sample_parts(
        &sample_of(&tone(4_096), LoopKind::Forward, 0, 4_096)?,
        |p| p.volume = vol32,
    )?;
    let cells = pattern_of(
        4,
        1,
        &[
            (0, 0, C4, 1, 0, Effect::Extended.as_u8(), 0xa4),
            (1, 0, 0, 0, 0, Effect::Extended.as_u8(), 0xa0),
        ],
    )?;
    let speed1 = NonZeroU8::new(1).ok_or_else(|| String::from("speed 1"))?;
    let base = song_of(
        1,
        vec![cells],
        vec![0],
        vec![instrument_of(vec![quiet_sample])?],
    )?;
    let module = with_module_parts(&base, |p| p.default_speed = speed1)?;
    let views = tick_run(&module, RATE_48K, true, 2)?;
    let first = views
        .first()
        .ok_or_else(|| String::from("missing tick 0"))?;
    let second = views.get(1).ok_or_else(|| String::from("missing tick 1"))?;
    assert_f64_bits_eq(channel_in(first, 0)?.level, 36.0 / 64.0, "EA4 level");
    assert_f64_bits_eq(channel_in(second, 0)?.level, 40.0 / 64.0, "EA0 level");
    Ok(())
}

#[test]
fn crafted_9xx_at_sample_length_starts_nothing() -> Result<(), String> {
    let sample = sample_of(&tone(512), LoopKind::None, 0, 0)?;
    let cells = pattern_of(
        2,
        2,
        &[
            (0, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x02),
            (0, 1, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x01),
        ],
    )?;
    let module = song_of(2, vec![cells], vec![0], vec![instrument_of(vec![sample])?])?;
    let views = tick_run(&module, RATE_48K, true, 1)?;
    let started = views
        .first()
        .ok_or_else(|| String::from("missing tick 0"))?;
    assert!(!channel_in(started, 0)?.active);
    let ch1 = channel_in(started, 1)?;
    assert!(ch1.active);
    assert_f64_bits_eq(ch1.position, 256.0, "ch1 offset position");
    Ok(())
}

#[test]
fn crafted_kxx_releases_key_on_its_tick_only() -> Result<(), String> {
    let vol32 = SampleVolume::new(32.0).map_err(|e| e.to_string())?;
    let quiet_sample = with_sample_parts(
        &sample_of(&tone(4_096), LoopKind::Forward, 0, 4_096)?,
        |p| p.volume = vol32,
    )?;
    let cells = pattern_of(
        4,
        1,
        &[
            (0, 0, C4, 1, 0, 0, 0),
            (1, 0, 0, 0, 0x74, Effect::KeyOff.as_u8(), 0x02),
        ],
    )?;
    let module = song_of(
        1,
        vec![cells],
        vec![0],
        vec![instrument_of(vec![quiet_sample])?],
    )?;
    let views = tick_run(&module, RATE_48K, true, 12)?;
    let slice = views
        .get(6..)
        .ok_or_else(|| String::from("missing ticks 6.."))?;
    let expected = [32.0_f64, 36.0, 0.0, 4.0, 8.0, 12.0];
    assert_eq!(slice.len(), expected.len());
    for (idx, (view, &want)) in slice.iter().zip(expected.iter()).enumerate() {
        assert_f64_bits_eq(
            channel_in(view, 0)?.level * 64.0,
            want,
            &format!("K02 tick {idx}"),
        );
    }
    Ok(())
}

#[test]
fn crafted_rxy_keeps_volume_within_0_to_64() -> Result<(), String> {
    let vol60 = SampleVolume::new(60.0).map_err(|e| e.to_string())?;
    let sixty_sample = with_sample_parts(
        &sample_of(&tone(4_096), LoopKind::Forward, 0, 4_096)?,
        |p| p.volume = vol60,
    )?;
    let cells = pattern_of(
        4,
        1,
        &[
            (0, 0, C4, 1, 0, Effect::MultiRetrig.as_u8(), 0xd1),
            (1, 0, 0, 0, 0, Effect::VolSlide.as_u8(), 0x0f),
        ],
    )?;
    let speed2 = NonZeroU8::new(2).ok_or_else(|| String::from("speed 2"))?;
    let base = song_of(
        1,
        vec![cells],
        vec![0],
        vec![instrument_of(vec![sixty_sample])?],
    )?;
    let module = with_module_parts(&base, |p| p.default_speed = speed2)?;
    let views = tick_run(&module, RATE_48K, true, 4)?;
    let v0 = views.first().ok_or_else(|| String::from("v0"))?;
    let v1 = views.get(1).ok_or_else(|| String::from("v1"))?;
    let v3 = views.get(3).ok_or_else(|| String::from("v3"))?;
    assert_f64_bits_eq(channel_in(v0, 0)?.level, 60.0 / 64.0, "tick 0");
    assert_f64_bits_eq(channel_in(v1, 0)?.level, 1.0, "tick 1 clamped to 64");
    assert_f64_bits_eq(channel_in(v3, 0)?.level, 49.0 / 64.0, "tick 3 after slide");
    Ok(())
}

#[test]
fn crafted_arpeggio_restarts_on_pattern_delay() -> Result<(), String> {
    let cells = pattern_of(
        2,
        2,
        &[
            (0, 0, C4, 1, 0, Effect::Arpeggio.as_u8(), 0x47),
            (0, 1, 0, 0, 0, Effect::Extended.as_u8(), 0xe1),
        ],
    )?;
    let speed4 = NonZeroU8::new(4).ok_or_else(|| String::from("speed 4"))?;
    let base = song_of(
        2,
        vec![cells],
        vec![0],
        vec![instrument_of(vec![sample_of(
            &tone(4_096),
            LoopKind::Forward,
            0,
            4_096,
        )?])?],
    )?;
    let module = with_module_parts(&base, |p| p.default_speed = speed4)?;
    let views = tick_run(&module, RATE_48K, true, 8)?;
    let mut steps = Vec::with_capacity(views.len());
    for view in &views {
        steps.push(channel_in(view, 0)?.step);
    }
    let base_step = steps.first().copied().unwrap_or(0.0);
    assert!(base_step > 0.0);
    let expected = [0.0_f64, 4.0, 7.0, 0.0, 0.0, 4.0, 7.0, 0.0];
    for (idx, (&step, &want)) in steps.iter().zip(expected.iter()).enumerate() {
        let semi = (12.0 * (step / base_step).log2() * 1e9).round() / 1e9;
        assert_f64_bits_eq(semi, want, &format!("arpeggio tick {idx}"));
    }
    Ok(())
}

#[test]
fn crafted_vibrato_position_wraps_at_256() -> Result<(), String> {
    let cells = pattern_of(
        4,
        1,
        &[
            (0, 0, C4, 1, 0, Effect::Extended.as_u8(), 0x41),
            (1, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0xf1),
            (2, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0xf1),
            (3, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0xf1),
        ],
    )?;
    let speed31 = NonZeroU8::new(31).ok_or_else(|| String::from("speed 31"))?;
    let base = one_channel_draft(4, &[])?;
    let module = with_module_parts(&base, |p| {
        p.patterns = vec![cells].into_boxed_slice();
        p.default_speed = speed31;
    })?;
    let views = tick_run(&module, RATE_48K, true, 124)?;
    let mut steps = Vec::with_capacity(views.len());
    for view in &views {
        steps.push(channel_in(view, 0)?.step);
    }
    let vibrato = steps.get(31..).ok_or_else(|| String::from("short steps"))?;
    let distinct: HashSet<u64> = vibrato.iter().map(|s| s.to_bits()).collect();
    assert!(distinct.len() > 30, "the vibrato moves the pitch");
    for at in 0..vibrato.len().saturating_sub(64) {
        let a = vibrato
            .get(at)
            .copied()
            .ok_or_else(|| String::from("vibrato at"))?;
        let b = vibrato
            .get(at + 64)
            .copied()
            .ok_or_else(|| String::from("vibrato at+64"))?;
        assert_f64_bits_eq(b, a, &format!("tick {}", 31 + at));
    }
    Ok(())
}

#[test]
fn crafted_e44_keeps_vibrato_phase_across_new_note_unlike_e40() -> Result<(), String> {
    let speed1 = NonZeroU8::new(1).ok_or_else(|| String::from("speed 1"))?;
    let run_control = |control: u8| -> Result<Vec<f64>, String> {
        let cells = pattern_of(
            6,
            1,
            &[
                (0, 0, C4, 1, 0, Effect::Extended.as_u8(), 0x40 + control),
                (1, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0xf8),
                (2, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0xf8),
                (3, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0xf8),
                (4, 0, C4, 1, 0, Effect::Vibrato.as_u8(), 0xf8),
            ],
        )?;
        let base = one_channel_draft(6, &[])?;
        let module = with_module_parts(&base, |p| {
            p.patterns = vec![cells].into_boxed_slice();
            p.default_speed = speed1;
        })?;
        let views = tick_run(&module, RATE_48K, true, 5)?;
        let mut out = Vec::with_capacity(views.len());
        for v in &views {
            out.push(channel_in(v, 0)?.step);
        }
        Ok(out)
    };
    let kept = run_control(4)?;
    let restarted = run_control(0)?;
    let r0 = restarted
        .first()
        .copied()
        .ok_or_else(|| String::from("r0"))?;
    let r4 = restarted
        .get(4)
        .copied()
        .ok_or_else(|| String::from("r4"))?;
    let k0 = kept.first().copied().ok_or_else(|| String::from("k0"))?;
    let k4 = kept.get(4).copied().ok_or_else(|| String::from("k4"))?;
    assert_f64_bits_eq(r4, r0, "E40: new note starts at sine zero");
    assert!(
        k4 > k0,
        "E44: new note plays on from sine trough, sharp ({k4} vs {k0})"
    );
    Ok(())
}

#[test]
fn crafted_one_shot_sample_stops_at_length() -> Result<(), String> {
    let sample = sample_of(&tone(100), LoopKind::None, 0, 0)?;
    let module = song_of(
        1,
        vec![pattern_of(2, 1, &[(0, 0, C4, 1, 0, 0, 0)])?],
        vec![0],
        vec![instrument_of(vec![sample])?],
    )?;
    let (mut engine, channels) = draft_engine(&module, 8_363.0, true)?;
    let _ = render_in_blocks(&mut engine, 99, 99)?;
    let playing = channel_in(&view_of(&engine, channels), 0)?;
    assert!(playing.active);
    assert_f64_bits_eq(playing.step, 1.0, "step at 8363 Hz");
    assert_f64_bits_eq(playing.position, 99.0, "position after 99 frames");
    let _ = render_in_blocks(&mut engine, 1, 1)?;
    let stopped = channel_in(&view_of(&engine, channels), 0)?;
    assert!(!stopped.active);
    assert_f64_bits_eq(stopped.position, 100.0, "position after 100 frames");
    Ok(())
}

#[test]
fn crafted_e9x_restarts_sample_not_envelope() -> Result<(), String> {
    let sample = sample_of(&tone(48_000), LoopKind::Forward, 0, 48_000)?;
    let env = envelope_of(&[(0, 64), (16, 0)], None, None)?;
    let fading = with_instrument_parts(&instrument_of(vec![sample])?, |p| {
        p.volume_envelope = Some(env);
    })?;
    let cells = pattern_of(
        2,
        1,
        &[
            (0, 0, C4, 1, 0, 0, 0),
            (1, 0, 0, 0, 0, Effect::Extended.as_u8(), 0x93),
        ],
    )?;
    let module = song_of(1, vec![cells], vec![0], vec![fading])?;
    let (mut engine, channels) = draft_engine(&module, RATE_48K, true)?;
    play_discard(&mut engine, 9 * TICK_FRAMES_125)?;
    let _ = render_in_blocks(&mut engine, 1, 1)?;
    let retriggered = channel_in(&view_of(&engine, channels), 0)?;
    assert!(
        retriggered.position < 1.0,
        "the sample restarted (position {})",
        retriggered.position
    );
    assert_f64_bits_eq(
        retriggered.level,
        (64.0 - 4.0 * 9.0) / 64.0,
        "the envelope is at its tick 9, falling 4 a tick",
    );
    Ok(())
}

#[test]
fn crafted_e90_restarts_nothing_under_baseline() -> Result<(), String> {
    let sample = sample_of(&tone(48_000), LoopKind::Forward, 0, 48_000)?;
    let cells = pattern_of(
        2,
        1,
        &[
            (0, 0, C4, 1, 0, 0, 0),
            (1, 0, 0, 0, 0, Effect::Extended.as_u8(), 0x90),
        ],
    )?;
    let module = song_of(1, vec![cells], vec![0], vec![instrument_of(vec![sample])?])?;
    let (mut engine, channels) = draft_engine(&module, RATE_48K, true)?;
    play_discard(&mut engine, 6 * TICK_FRAMES_125 + 1)?;
    let ch = channel_in(&view_of(&engine, channels), 0)?;
    let expected = usize_to_f64(6 * TICK_FRAMES_125 + 1) * ch.step;
    assert!((ch.position - expected).abs() < 1e-6, "it played on");
    Ok(())
}

#[test]
fn crafted_render_refuses_short_outputs() -> Result<(), String> {
    let module = one_channel_draft(1, &[])?;
    let song = Song::from_module(Arc::new(module));
    let mut engine = song.engine(RATE_48K, PlaybackMode::Loop, None);
    let mut short = [0.0_f32; 127];
    let mut enough_l = [0.0_f32; 128];
    let mut enough_r = [0.0_f32; 128];

    assert!(matches!(
        engine.render(&mut short, &mut enough_r, 128, 0),
        Err(RenderError::StereoSliceOutOfBounds { .. })
    ));
    assert!(matches!(
        engine.render(&mut enough_l, &mut short, 128, 0),
        Err(RenderError::StereoSliceOutOfBounds { .. })
    ));
    assert!(matches!(
        engine.render(&mut enough_l, &mut enough_r, 128, 1),
        Err(RenderError::StereoSliceOutOfBounds { .. })
    ));
    assert!(matches!(
        engine.render(&mut enough_l, &mut enough_r, 1, usize::MAX),
        Err(RenderError::StereoSliceOutOfBounds { .. })
    ));
    assert!(matches!(
        engine.render_mono(&mut short, 128, 0),
        Err(RenderError::MonoSliceOutOfBounds { .. })
    ));
    engine
        .render(&mut enough_l, &mut enough_r, 128, 0)
        .map_err(|err| format!("valid render failed: {err}"))?;
    Ok(())
}

#[test]
fn crafted_invalid_loop_bounds_refused_by_model() -> Result<(), String> {
    assert!(matches!(
        LoopSpan::new(u32::MAX, NonZeroU32::MIN),
        Err(InstrumentModelError::LoopEndOverflow(u32::MAX, 1))
    ));
    for kind in [LoopKind::Forward, LoopKind::PingPong] {
        assert!(sample_loop(kind, 0, 0).is_err());
        assert!(sample_loop(kind, u32::MAX, 1).is_err());
    }
    for bad_frame in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        1.5_f32,
        -1.5_f32,
    ] {
        assert!(sample_of(&[bad_frame], LoopKind::None, 0, 0).is_err());
    }
    for bad_vol in [-1.0_f64, 65.0, f64::NAN, f64::INFINITY] {
        assert!(SampleVolume::new(bad_vol).is_err());
    }
    for bad_rate in [0.0_f64, -1.0, f64::NAN, f64::INFINITY] {
        assert!(MiddleCRate::new(bad_rate).is_err());
    }

    let wave = tone(600);
    let c5 = 61_u8;
    let cells = pattern_of(
        3,
        1,
        &[
            (0, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x01),
            (1, 0, c5, 1, 0, 0, 0),
            (2, 0, C4, 1, 0, 0, 0),
        ],
    )?;
    for offset_past_loop in [
        OffsetPastLoop::Plays,
        OffsetPastLoop::Stops,
        OffsetPastLoop::Wraps,
        OffsetPastLoop::RestartsLoop,
    ] {
        for kind in [LoopKind::Forward, LoopKind::PingPong] {
            let valid_sample = sample_of(&wave, kind, 0, 200)?;
            let base = song_of(
                1,
                vec![cells.clone()],
                vec![0],
                vec![instrument_of(vec![valid_sample])?],
            )?;
            let module = with_module_parts(&base, |p| p.rules.offset_past_loop = offset_past_loop)?;
            let song = Song::from_module(Arc::new(module));
            let mut engine = song.engine(RATE_48K, PlaybackMode::Pass, None);
            let pcm = render_in_blocks(&mut engine, 4_096, BLOCK)?;
            assert!(pcm.left.iter().all(|s| s.is_finite()));
            assert!(pcm.right.iter().all(|s| s.is_finite()));
        }
    }
    Ok(())
}

const ENGINE_SEED: u32 = 0x01f5_1473;
const WALK_MAX_CHANNELS: usize = 6;

#[test]
fn engine_showcase_xm_30s_deterministic_audible_and_advances_orders() -> Result<(), String> {
    for name in SHOWCASE_XM {
        let module = showcase_parsed(name)?;
        let channels = module.channels();
        let song = Song::from_module(Arc::new(module));

        let mut engine = song.engine(RATE_48K, PlaybackMode::Loop, None);
        let first = render_in_blocks(&mut engine, 30 * RATE_48K_USIZE, BLOCK)?;
        let first_view = view_of(&engine, channels);
        assert!(
            peak_slice(&first.left) > 0.05 && peak_slice(&first.right) > 0.05,
            "{name}: audible"
        );
        assert!(
            first
                .left
                .iter()
                .all(|&s| s.is_finite() && (-1.0..=1.0).contains(&s)),
            "{name}: left finite and bounded"
        );
        assert!(
            first
                .right
                .iter()
                .all(|&s| s.is_finite() && (-1.0..=1.0).contains(&s)),
            "{name}: right finite and bounded"
        );
        assert_eq!(first_view.frames, 30 * 48_000);
        assert!(first_view.order > 0, "{name}: moved past first order");

        let mut again = song.engine(RATE_48K, PlaybackMode::Loop, None);
        let second = render_in_blocks(&mut again, 30 * RATE_48K_USIZE, BLOCK)?;
        assert_same_stereo(&second, &first, &format!("{name} deterministic rerun"));
        assert_view_bit_eq(
            &view_of(&again, channels),
            &first_view,
            &format!("{name} view rerun"),
        );
    }
    Ok(())
}

#[test]
fn engine_showcase_xm_seek_mute_and_unmute() -> Result<(), String> {
    for name in SHOWCASE_XM {
        let module = showcase_parsed(name)?;
        let channels = module.channels();
        let song = Song::from_module(Arc::new(module));
        let mut engine = song.engine(RATE_48K, PlaybackMode::Loop, None);

        engine.seek(5, 16);
        let sought = view_of(&engine, channels);
        assert_eq!((sought.order, sought.row), (5, 16), "{name}");
        let before_mute = render_in_blocks(&mut engine, 5 * RATE_48K_USIZE, BLOCK)?;
        assert!(
            peak_slice(&before_mute.left) > 0.05 && peak_slice(&before_mute.right) > 0.05,
            "{name}: audible after seek"
        );

        engine.set_muted(0, true);
        engine.set_muted(3, true);
        let _ = render_in_blocks(&mut engine, 5 * RATE_48K_USIZE, BLOCK)?;
        let muted_view = view_of(&engine, channels);
        assert_f64_bits_eq(channel_in(&muted_view, 0)?.level, 0.0, "muted ch 0");
        assert_f64_bits_eq(channel_in(&muted_view, 3)?.level, 0.0, "muted ch 3");

        let mut still_muted_engine = engine.clone();
        engine.set_muted(3, false);
        let after_unmute = render_in_blocks(&mut engine, 5 * RATE_48K_USIZE, BLOCK)?;
        let still_muted = render_in_blocks(&mut still_muted_engine, 5 * RATE_48K_USIZE, BLOCK)?;
        assert!(after_unmute.left.iter().all(|s| s.is_finite()));
        assert!(after_unmute.right.iter().all(|s| s.is_finite()));
        assert!(
            peak_slice(&after_unmute.left) > 0.05 && peak_slice(&after_unmute.right) > 0.05,
            "{name}: audible after unmuting channel 3"
        );
        let max_diff = after_unmute
            .left
            .iter()
            .zip(still_muted.left.iter())
            .chain(after_unmute.right.iter().zip(still_muted.right.iter()))
            .fold(0.0_f64, |most, (&a, &b)| {
                most.max((f64::from(a) - f64::from(b)).abs())
            });
        assert!(
            max_diff > 1e-4,
            "{name}: unmuting channel 3 audibly changed output (max diff {max_diff})"
        );
    }
    Ok(())
}

#[test]
fn engine_showcase_xm_one_pass_last_order_ends_then_silence() -> Result<(), String> {
    for name in SHOWCASE_XM {
        let module = showcase_parsed(name)?;
        assert!(never_jumps_back(&module), "{name}: premise no Bxx");
        let last_order = module.orders().len().saturating_sub(1);
        let song = Song::from_module(Arc::new(module));
        let mut engine = song.engine(RATE_48K, PlaybackMode::Loop, None);
        engine.set_mode(PlaybackMode::Pass);
        engine.seek(last_order, 0);

        let limit = (120 * RATE_48K_USIZE) / BLOCK;
        let mut blocks = 0_usize;
        let mut after = 0_usize;
        let mut heard = false;
        let mut left = [0.0_f32; BLOCK];
        let mut right = [0.0_f32; BLOCK];
        while after < 8 && blocks < limit {
            engine
                .render(&mut left, &mut right, BLOCK, 0)
                .map_err(|err| format!("{name} block {blocks}: {err}"))?;
            let pl = peak_slice(&left);
            let pr = peak_slice(&right);
            if pl > 0.0 || pr > 0.0 {
                heard = true;
            }
            if engine.ended() {
                after += 1;
            }
            if after > 1 {
                assert_f64_bits_eq(pl, 0.0, &format!("{name} block {blocks} left silent"));
                assert_f64_bits_eq(pr, 0.0, &format!("{name} block {blocks} right silent"));
            }
            blocks += 1;
        }
        assert!(heard, "{name}: last order rendered audio before ending");
        assert!(engine.ended(), "{name}: song ends within two minutes");
    }
    Ok(())
}

#[test]
fn engine_showcase_xm_500_ticks_advance_and_resume_render() -> Result<(), String> {
    for name in SHOWCASE_XM {
        let module = showcase_parsed(name)?;
        let channels = module.channels();
        let song = Song::from_module(Arc::new(module));
        let mut engine = song.engine(RATE_48K, PlaybackMode::Loop, None);
        for tick in 0..500 {
            assert!(engine.advance_tick() > 0, "{name} tick {tick} lasts");
        }
        let moved = view_of(&engine, channels);
        assert!(
            moved.order > 0 || moved.row > 0,
            "{name}: ticks moved song on"
        );
        let first = render_in_blocks(&mut engine, RATE_48K_USIZE, BLOCK)?;
        assert!(
            peak_slice(&first.left) > 0.0 || peak_slice(&first.right) > 0.0,
            "{name}: audible after ticks"
        );
        for _ in 0..3 {
            assert!(engine.advance_tick() > 0);
        }
        let second = render_in_blocks(&mut engine, RATE_48K_USIZE, BLOCK)?;
        assert!(second.left.iter().all(|s| s.is_finite()));
        assert!(second.right.iter().all(|s| s.is_finite()));
    }
    Ok(())
}

#[test]
fn engine_showcase_xm_10s_chunk_invariant_seeded_blocks() -> Result<(), String> {
    let frames = 10 * RATE_48K_USIZE;
    for name in SHOWCASE_XM {
        let module = showcase_parsed(name)?;
        let channels = module.channels();
        let song = Song::from_module(Arc::new(module));
        let mut steady = song.engine(RATE_48K, PlaybackMode::Loop, None);
        let expected = render_in_blocks(&mut steady, frames, BLOCK)?;
        assert!(
            peak_slice(&expected.left) > 0.05 && peak_slice(&expected.right) > 0.05,
            "{name}: premise 10 s render is audible"
        );
        let steady_view = view_of(&steady, channels);

        let mut rng = XorShift32::new(ENGINE_SEED);
        for run in 0..4 {
            let size_count = 1 + rng.next_usize(64);
            let sizes: Vec<usize> = (0..size_count).map(|_| 1 + rng.next_usize(4_096)).collect();
            let mut chunked = song.engine(RATE_48K, PlaybackMode::Loop, None);
            let mut left = vec![0.0_f32; frames];
            let mut right = vec![0.0_f32; frames];
            let mut offset = 0_usize;
            while offset < frames {
                for &size in &sizes {
                    let count = size.min(frames - offset);
                    if count == 0 {
                        break;
                    }
                    chunked
                        .render(&mut left, &mut right, count, offset)
                        .map_err(|err| format!("{name} run {run}: {err}"))?;
                    offset += count;
                }
            }
            assert_same_stereo(
                &StereoPcm { left, right },
                &expected,
                &format!("{name} seeded chunk run {run}"),
            );
            assert_view_bit_eq(
                &view_of(&chunked, channels),
                &steady_view,
                &format!("{name} seeded chunk view {run}"),
            );
        }
    }
    Ok(())
}

fn next_lcg(state: u32) -> u32 {
    state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223)
}

fn gen_walk_sample(rng: &mut XorShift32) -> Result<Sample, String> {
    let length = if rng.next_bounded(7) == 0 {
        0_usize
    } else {
        1 + rng.next_usize(3_000)
    };
    let mut state = rng.next_u32();
    let mut data = Vec::with_capacity(length);
    for _ in 0..length {
        state = next_lcg(state);
        let val = f64_to_f32(f64::from(state) / 2_147_483_648.0 - 1.0).clamp(-1.0, 1.0);
        data.push(val);
    }
    let loop_kind = match rng.next_bounded(4) {
        0 => LoopKind::None,
        1 | 2 => LoopKind::Forward,
        _ => LoopKind::PingPong,
    };
    let loop_ = if loop_kind == LoopKind::None || length < 2 {
        SampleLoop::None
    } else {
        let start = rng.next_usize(length - 1);
        let span = 2 + rng.next_usize(length - start - 1);
        sample_loop(loop_kind, low_u32_usize(start), low_u32_usize(span))?
    };
    let volume = SampleVolume::new(f64::from(rng.next_bounded(65))).map_err(|e| e.to_string())?;
    let finetune =
        i8::try_from(i32::try_from(rng.next_bounded(256)).unwrap_or(0) - 128).unwrap_or(0);
    let relative_note =
        i8::try_from(i32::try_from(rng.next_bounded(97)).unwrap_or(0) - 48).unwrap_or(0);
    let panning = u8::try_from(rng.next_bounded(256)).unwrap_or(128);
    Sample::new(SampleParts {
        name: Box::from(""),
        data: data.into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_,
        volume,
        panning: Some(panning),
        tuning: Tuning::Relative {
            relative_note,
            finetune,
        },
    })
    .map_err(|e| e.to_string())
}

fn gen_walk_envelope(rng: &mut XorShift32) -> Result<Option<Envelope>, String> {
    if rng.next_bool() {
        return Ok(None);
    }
    let count = 1 + rng.next_usize(12);
    let mut tick: i32 = 0;
    let mut points = Vec::with_capacity(count);
    for _ in 0..count {
        let step = i32::try_from(rng.next_bounded(33)).unwrap_or(0) - 2;
        tick = (tick + step).max(0);
        let value = EnvelopeValue::new(u8::try_from(rng.next_bounded(65)).unwrap_or(0))
            .map_err(|e| e.to_string())?;
        points.push(EnvelopePoint {
            tick: u16::try_from(tick).unwrap_or(u16::MAX),
            value,
        });
    }
    let last = u8::try_from(count - 1).unwrap_or(0);
    let sustain = if rng.next_bool() {
        let s = u8::try_from(rng.next_bounded(12)).unwrap_or(0);
        (s <= last).then_some(s)
    } else {
        None
    };
    let loop_bounds = if rng.next_bool() {
        let a = u8::try_from(rng.next_bounded(12)).unwrap_or(0);
        let b = u8::try_from(rng.next_bounded(12)).unwrap_or(0);
        let lo = a.min(b);
        let hi = a.max(b);
        (hi <= last).then_some((lo, hi))
    } else {
        None
    };
    let nev = NonEmptyVec::try_from_vec(points).map_err(|e| e.to_string())?;
    Ok(Some(
        Envelope::new(nev, sustain, loop_bounds).map_err(|e| e.to_string())?,
    ))
}

fn gen_walk_instrument(rng: &mut XorShift32) -> Result<Instrument, String> {
    let sample_count = rng.next_usize(4);
    let mut samples = Vec::with_capacity(sample_count);
    for _ in 0..sample_count {
        samples.push(gen_walk_sample(rng)?);
    }
    let mut keymap_state = rng.next_u32();
    let mut keymap = [0_u8; KEYMAP_NOTES];
    for slot in &mut keymap {
        keymap_state = next_lcg(keymap_state);
        *slot = if sample_count == 0 {
            0
        } else {
            low_u8_usize(usize::try_from(keymap_state).unwrap_or(0) % sample_count)
        };
    }
    let volume_envelope = gen_walk_envelope(rng)?;
    let panning_envelope = gen_walk_envelope(rng)?;
    let vibrato_type = match rng.next_bounded(4) {
        0 => VibratoType::Sine,
        1 => VibratoType::Square,
        2 => VibratoType::RampDown,
        _ => VibratoType::RampUp,
    };
    let vibrato_sweep = if rng.next_bool() {
        0
    } else {
        u8::try_from(rng.next_bounded(256)).unwrap_or(0)
    };
    let vibrato_depth = match rng.next_bounded(3) {
        0 => 0,
        1 => u8::try_from(rng.next_bounded(16)).unwrap_or(0),
        _ => u8::try_from(rng.next_bounded(256)).unwrap_or(0),
    };
    let vibrato_rate = match rng.next_bounded(3) {
        0 => 0,
        1 => u8::try_from(rng.next_bounded(64)).unwrap_or(0),
        _ => u8::try_from(rng.next_bounded(256)).unwrap_or(0),
    };
    let fadeout = if rng.next_bool() {
        0
    } else {
        u16::try_from(rng.next_bounded(4_096)).unwrap_or(0)
    };
    Instrument::new(lighttracker_engine::InstrumentParts {
        name: Box::from(""),
        samples: samples.into_boxed_slice(),
        keymap,
        volume_envelope,
        panning_envelope,
        vibrato_type,
        vibrato_sweep,
        vibrato_depth,
        vibrato_rate,
        fadeout,
    })
    .map_err(|e| e.to_string())
}

fn gen_walk_module(rng: &mut XorShift32) -> Result<Module, String> {
    let eff_len = 1 + rng.next_usize(4);
    let mut effects = Vec::with_capacity(eff_len);
    for _ in 0..eff_len {
        let e = match rng.next_bounded(11) {
            0..=5 => u8::try_from(rng.next_bounded(36)).unwrap_or(0),
            6..=7 => 14,
            8 => 27,
            9 => [4_u8, 6, 7].get(rng.next_usize(3)).copied().unwrap_or(4),
            _ => u8::try_from(rng.next_bounded(256)).unwrap_or(0),
        };
        effects.push(e);
    }
    let vol_len = 1 + rng.next_usize(3);
    let volume_commands: Vec<u8> = (0..vol_len)
        .map(|_| u8::try_from(rng.next_bounded(16)).unwrap_or(0))
        .collect();
    let channels_usize = 1 + rng.next_usize(WALK_MAX_CHANNELS);
    let channels = low_u8_usize(channels_usize);
    let freq_model = if rng.next_bool() {
        FrequencyModel::Linear
    } else {
        FrequencyModel::Period
    };

    let pat_count = 1 + rng.next_usize(3);
    let mut patterns = Vec::with_capacity(pat_count);
    for _ in 0..pat_count {
        let rows_usize = 1 + rng.next_usize(16);
        let mut bytes = vec![0_u8; rows_usize * channels_usize * CELL_BYTES];
        for at in (0..bytes.len()).step_by(CELL_BYTES) {
            let note = match rng.next_bounded(9) {
                0..=2 => 0,
                3..=6 => u8::try_from(1 + rng.next_bounded(u32::from(LAST_NOTE))).unwrap_or(1),
                7 => KEY_OFF_NOTE,
                _ => u8::try_from(rng.next_bounded(256)).unwrap_or(0),
            };
            let inst = u8::try_from(rng.next_bounded(5)).unwrap_or(0);
            let raw_vol = u8::try_from(rng.next_bounded(256)).unwrap_or(0);
            let vol_cmd = volume_commands
                .get(usize::from(raw_vol >> 4) % volume_commands.len())
                .copied()
                .unwrap_or(0);
            let vol = (vol_cmd << 4) | (raw_vol & 15);
            let raw_eff = rng.next_usize(256);
            let eff = effects.get(raw_eff % effects.len()).copied().unwrap_or(0);
            let param = match rng.next_bounded(5) {
                0..=2 => u8::try_from(rng.next_bounded(256)).unwrap_or(0),
                3 => u8::try_from(rng.next_bounded(16)).unwrap_or(0),
                _ => 0,
            };
            if let Some(slot) = bytes.get_mut(at..at + CELL_BYTES) {
                slot.copy_from_slice(&[note, inst, vol, eff, param]);
            }
        }
        let pr = PatternRows::new(low_u16_usize(rows_usize)).map_err(|e| e.to_string())?;
        let cc = ChannelCount::new(channels).map_err(|e| e.to_string())?;
        patterns.push(Pattern::new(pr, cc, bytes.into_boxed_slice()).map_err(|e| e.to_string())?);
    }

    let ord_count = 1 + rng.next_usize(5);
    let mut orders = Vec::with_capacity(ord_count);
    for _ in 0..ord_count {
        let raw = if rng.next_bounded(10) < 9 {
            u8::try_from(rng.next_bounded(16)).unwrap_or(0)
        } else {
            u8::try_from(rng.next_bounded(256)).unwrap_or(0)
        };
        let entry = if raw < 16 {
            low_u8_usize(usize::from(raw) % pat_count)
        } else {
            raw
        };
        orders.push(entry);
    }
    let raw_restart = rng.next_usize(5);
    let restart_order = if raw_restart < orders.len() {
        low_u16_usize(raw_restart)
    } else {
        0
    };

    let inst_count = 1 + rng.next_usize(3);
    let mut instruments = Vec::with_capacity(inst_count);
    for _ in 0..inst_count {
        instruments.push(gen_walk_instrument(rng)?);
    }

    let speed_val = if rng.next_bounded(5) < 4 {
        u8::try_from(1 + rng.next_bounded(6)).unwrap_or(1)
    } else {
        u8::try_from(1 + rng.next_bounded(31)).unwrap_or(1)
    };
    let tempo_val = if rng.next_bounded(5) < 4 {
        125 + rng.next_bounded(131)
    } else {
        32 + rng.next_bounded(224)
    };
    let speed = NonZeroU8::new(speed_val).ok_or_else(|| String::from("speed non-zero"))?;
    let tempo = Tempo::new(f64::from(tempo_val)).map_err(|e| e.to_string())?;

    let base = song_of(channels, patterns, orders, instruments)?;
    with_module_parts(&base, |p| {
        p.rules = fast_tracker_rules(freq_model);
        p.restart_order = restart_order;
        p.default_speed = speed;
        p.default_tempo = tempo;
    })
}

#[derive(Debug, Clone, Copy)]
enum WalkAction {
    Render { frames: usize, offset: usize },
    Seek { order: i32, row: u32 },
    Mute { channel: usize, muted: bool },
    Loop(bool),
    Tick,
}

fn gen_walk_action(rng: &mut XorShift32) -> WalkAction {
    match rng.next_bounded(13) {
        0..=7 => WalkAction::Render {
            frames: 1 + rng.next_usize(4_096),
            offset: rng.next_usize(65),
        },
        8 => WalkAction::Seek {
            order: i32::try_from(rng.next_bounded(8)).unwrap_or(0) - 1,
            row: rng.next_bounded(71),
        },
        9 => WalkAction::Mute {
            channel: rng.next_usize(WALK_MAX_CHANNELS + 1),
            muted: rng.next_bool(),
        },
        10 => WalkAction::Loop(rng.next_bool()),
        _ => WalkAction::Tick,
    }
}

#[test]
fn engine_generated_modules_seeded_walk_invariants() -> Result<(), String> {
    let mut rng = XorShift32::new(ENGINE_SEED);
    let rates: [f64; 4] = [8_000.0, 22_050.0, 44_100.0, 48_000.0];
    let mut rendered: u64 = 0;

    for run in 0..1_000 {
        let module = gen_walk_module(&mut rng)?;
        let sample_rate = rates
            .get(rng.next_usize(rates.len()))
            .copied()
            .unwrap_or(RATE_48K);
        let mut loop_state = rng.next_bool();
        let action_count = 1 + rng.next_usize(40);
        let channels = module.channels();
        let channels_usize = usize::from(channels.get());
        let song = Song::from_module(Arc::new(module));
        let mut engine = song.engine(sample_rate, mode_of(loop_state), None);

        for idx in 0..action_count {
            let next = gen_walk_action(&mut rng);
            let was_ended = engine.ended();
            match next {
                WalkAction::Render { frames, offset } => {
                    let total = offset + frames + 8;
                    let mut left = vec![0.25_f32; total];
                    let mut right = vec![0.25_f32; total];
                    engine
                        .render(&mut left, &mut right, frames, offset)
                        .map_err(|err| format!("run {run} action {idx}: {err}"))?;
                    if let (Some(pre_l), Some(pre_r)) = (left.get(..offset), right.get(..offset)) {
                        for (&l, &r) in pre_l.iter().zip(pre_r.iter()) {
                            assert_eq!(l.to_bits(), 0.25_f32.to_bits(), "pre-guard left");
                            assert_eq!(r.to_bits(), 0.25_f32.to_bits(), "pre-guard right");
                        }
                    }
                    if let (Some(mid_l), Some(mid_r)) = (
                        left.get(offset..offset + frames),
                        right.get(offset..offset + frames),
                    ) {
                        for (&l, &r) in mid_l.iter().zip(mid_r.iter()) {
                            assert!(
                                l.is_finite() && (-1.0..=1.0).contains(&l),
                                "run {run} action {idx}: left {l}"
                            );
                            assert!(
                                r.is_finite() && (-1.0..=1.0).contains(&r),
                                "run {run} action {idx}: right {r}"
                            );
                        }
                    }
                    if let (Some(post_l), Some(post_r)) =
                        (left.get(offset + frames..), right.get(offset + frames..))
                    {
                        for (&l, &r) in post_l.iter().zip(post_r.iter()) {
                            assert_eq!(l.to_bits(), 0.25_f32.to_bits(), "post-guard left");
                            assert_eq!(r.to_bits(), 0.25_f32.to_bits(), "post-guard right");
                        }
                    }
                }
                WalkAction::Seek { order, row } => {
                    let (ord, clamped_row) =
                        clamp_seek_target(song.module(), f64::from(order), f64::from(row))
                            .map_err(|err| format!("clamp_seek_target: {err}"))?;
                    engine.seek(ord, clamped_row);
                }
                WalkAction::Mute { channel, muted } => {
                    engine.set_muted(channel, muted);
                }
                WalkAction::Loop(loop_flag) => {
                    loop_state = loop_flag;
                    engine.set_mode(mode_of(loop_flag));
                }
                WalkAction::Tick => {
                    let _ = engine.advance_tick();
                }
            }

            let view = view_of(&engine, channels);
            assert_eq!(view.channels().len(), channels_usize);
            assert!(view.seconds.is_finite() && view.seconds >= 0.0);
            if matches!(next, WalkAction::Seek { .. }) {
                assert!(!engine.ended(), "seek clears ended");
            }
            if loop_state && !was_ended {
                assert!(!engine.ended(), "loop mode never ends");
            }
        }
        rendered = rendered.saturating_add(view_of(&engine, channels).frames);
    }
    assert!(
        rendered > 1_000 * 4_096,
        "the walk rendered {rendered} frames"
    );
    Ok(())
}

#[test]
fn engine_generated_modules_chunk_invariance_two_way_and_multi_way() -> Result<(), String> {
    let mut rng = XorShift32::new(ENGINE_SEED);
    let rates: [f64; 4] = [8_000.0, 22_050.0, 44_100.0, 48_000.0];
    let mut one_shot_ended_mid_tick = 0_usize;
    let mut audible_runs = 0_usize;

    for run in 0..300 {
        let module = gen_walk_module(&mut rng)?;
        let sample_rate = rates
            .get(rng.next_usize(rates.len()))
            .copied()
            .unwrap_or(RATE_48K);
        let loop_flag = rng.next_bool();
        let frames = 1_024 + rng.next_usize(15_361);
        let raw_cut = 1 + rng.next_usize(16_383);
        let size_count = 1 + rng.next_usize(16);
        let sizes: Vec<usize> = (0..size_count).map(|_| 1 + rng.next_usize(32)).collect();

        let mode = if loop_flag || !never_jumps_back(&module) {
            PlaybackMode::Loop
        } else {
            PlaybackMode::Pass
        };
        let cut = 1 + (raw_cut % (frames - 1));
        let channels = module.channels();
        let song = Song::from_module(Arc::new(module));

        let mut whole = song.engine(sample_rate, mode, None);
        let mut split = song.engine(sample_rate, mode, None);
        let mut chunked = song.engine(sample_rate, mode, None);

        let whole_out = render_in_blocks(&mut whole, frames, frames)?;
        let whole_view = view_of(&whole, channels);
        if peak_slice(&whole_out.left) > 0.0 || peak_slice(&whole_out.right) > 0.0 {
            audible_runs += 1;
        }

        let mut split_l = vec![0.0_f32; frames];
        let mut split_r = vec![0.0_f32; frames];
        split
            .render(&mut split_l, &mut split_r, cut, 0)
            .map_err(|e| format!("run {run} split 1: {e}"))?;
        split
            .render(&mut split_l, &mut split_r, frames - cut, cut)
            .map_err(|e| format!("run {run} split 2: {e}"))?;
        assert_same_stereo(
            &StereoPcm {
                left: split_l,
                right: split_r,
            },
            &whole_out,
            &format!("run {run} split at {cut}/{frames}"),
        );
        assert_view_bit_eq(
            &view_of(&split, channels),
            &whole_view,
            &format!("run {run} split view"),
        );

        let mut chunked_l = vec![0.0_f32; frames];
        let mut chunked_r = vec![0.0_f32; frames];
        let mut offset = 0_usize;
        let mut previous = view_of(&chunked, channels);
        while offset < frames {
            for &size in &sizes {
                let count = size.min(frames - offset);
                if count == 0 {
                    break;
                }
                chunked
                    .render(&mut chunked_l, &mut chunked_r, count, offset)
                    .map_err(|e| format!("run {run} chunk: {e}"))?;
                offset += count;
                let current = view_of(&chunked, channels);
                if current.order == previous.order
                    && current.row == previous.row
                    && current.tick == previous.tick
                {
                    for (prev_ch, curr_ch) in
                        previous.channels().iter().zip(current.channels().iter())
                    {
                        if prev_ch.active && !curr_ch.active {
                            one_shot_ended_mid_tick += 1;
                        }
                    }
                }
                previous = current;
            }
        }
        assert_same_stereo(
            &StereoPcm {
                left: chunked_l,
                right: chunked_r,
            },
            &whole_out,
            &format!("run {run} chunked"),
        );
        assert_view_bit_eq(
            &view_of(&chunked, channels),
            &whole_view,
            &format!("run {run} chunked view"),
        );
    }

    assert!(
        one_shot_ended_mid_tick > 0,
        "premise: observed {one_shot_ended_mid_tick} one-shot channels ending mid-tick"
    );
    assert!(
        audible_runs > 0,
        "premise: observed {audible_runs} audible generated runs"
    );
    Ok(())
}

#[test]
fn engine_linear_periods_middle_c_log2_pitch_law() -> Result<(), String> {
    let sample_rate = RATE_48K;
    let c4_rate = 12_544.5_f64;
    let middle_c_sample = Sample::new(SampleParts {
        name: Box::from("midc"),
        data: tone(64).into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: sample_loop(LoopKind::Forward, 0, 64)?,
        volume: SampleVolume::new(64.0).map_err(|e| e.to_string())?,
        panning: Some(128),
        tuning: Tuning::MiddleC {
            rate: MiddleCRate::new(c4_rate).map_err(|e| e.to_string())?,
        },
    })
    .map_err(|e| e.to_string())?;

    let mut base_linear_rules = scream_tracker_rules(ScreamTrackerRuleOptions {
        mod_range_limits: false,
        fast_slides: false,
        shared_memory: false,
        swaps_sample: true,
    });
    base_linear_rules.periods = FrequencyModel::Linear;

    let base_mod = song_of(
        1,
        vec![pattern_of(4, 1, &[(0, 0, 56, 1, 0, 0, 0)])?],
        vec![0],
        vec![instrument_of(vec![middle_c_sample])?],
    )?;

    let model_mod = with_module_parts(&base_mod, |p| {
        p.rules = base_linear_rules;
        p.rules.middle_c_notes = MiddleCNotes::Model;
    })?;
    let model_channels = model_mod.channels();
    let model_song = Song::from_module(Arc::new(model_mod));
    let mut model_engine = model_song.engine(sample_rate, PlaybackMode::Pass, None);
    let model_pcm = render_in_blocks(&mut model_engine, 256, 256)?;
    assert!(
        model_pcm.left.iter().any(|&s| f32_canonical_bits(s) != 0),
        "premise: model middle-C linear note renders audible frames"
    );
    let expected_period_model =
        (7_680.0 - 55.0 * 64.0) - 768.0 * log2(c4_rate / f64::from(MIDDLE_C_RATE));
    let expected_step_model = (f64::from(MIDDLE_C_RATE)
        * pow(2.0, (4_608.0 - expected_period_model) / 768.0))
        / sample_rate;
    assert_f64_bits_eq(
        channel_in(&view_of(&model_engine, model_channels), 0)?.step,
        expected_step_model,
        "MiddleCNotes::Model step",
    );

    let whole_hz_mod = with_module_parts(&base_mod, |p| {
        p.rules = base_linear_rules;
        p.rules.middle_c_notes = MiddleCNotes::WholeHertz;
    })?;
    let whole_channels = whole_hz_mod.channels();
    let whole_song = Song::from_module(Arc::new(whole_hz_mod));
    let mut whole_engine = whole_song.engine(sample_rate, PlaybackMode::Pass, None);
    let whole_pcm = render_in_blocks(&mut whole_engine, 256, 256)?;
    assert!(
        whole_pcm.left.iter().any(|&s| f32_canonical_bits(s) != 0),
        "premise: wholeHertz middle-C linear note renders audible frames"
    );
    let whole_hertz =
        ((c4_rate * round_half_up(65_536.0 * pow(2.0, 7.0 / 12.0))) / 65_536.0).trunc();
    let expected_period_hz = 4_608.0 - 768.0 * log2(whole_hertz / f64::from(MIDDLE_C_RATE));
    let expected_step_hz =
        (f64::from(MIDDLE_C_RATE) * pow(2.0, (4_608.0 - expected_period_hz) / 768.0)) / sample_rate;
    assert_f64_bits_eq(
        channel_in(&view_of(&whole_engine, whole_channels), 0)?.step,
        expected_step_hz,
        "MiddleCNotes::WholeHertz step",
    );
    Ok(())
}

const HELD_NOTE_MOST_CENTS: f64 = 0.5;

fn module_clean(bytes: &[u8]) -> Result<Module, String> {
    let parsed = parse_module(bytes).map_err(|err| format!("refused: {err:?}"))?;
    assert!(
        parsed.warnings().is_empty(),
        "unexpected warnings: {:?}",
        parsed.warnings()
    );
    Ok(parsed.into_parts().0)
}

fn held_cents(
    bytes: &[u8],
    rows: usize,
    first_row: usize,
    last_row: usize,
    reference_hz: f64,
    override_retrigger: Option<RetriggerRule>,
) -> Result<(f64, f64), String> {
    let parsed = module_clean(bytes)?;
    let module = match override_retrigger {
        Some(rule) => with_module_parts(&parsed, |p| p.rules.retrigger = rule)?,
        None => parsed,
    };
    let ours = engine_render(&module, COMPARE_RATE_F64)?.left;
    let theirs = render_tracker(bytes, COMPARE_RATE)?.left;
    let row_frames = usize_to_f64(ours.len()) / usize_to_f64(rows);
    let start = usize::try_from(round_i32(usize_to_f64(first_row) * row_frames))
        .map_err(|_| String::from("negative start"))?;
    let end = usize::try_from(round_i32(usize_to_f64(last_row) * row_frames))
        .map_err(|_| String::from("negative end"))?;
    let ours_cents = cents_above(
        tone_frequency(&ours, start, end, COMPARE_RATE_F64)?,
        reference_hz,
    );
    let theirs_cents = cents_above(
        tone_frequency(&theirs, start, end, COMPARE_RATE_F64)?,
        reference_hz,
    );
    Ok((ours_cents, theirs_cents))
}

fn sine_32_i8() -> Vec<i8> {
    (0..3_200_usize)
        .map(|frame| {
            let v = round_i32(100.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            i8::try_from(v.clamp(i32::from(i8::MIN), i32::from(i8::MAX))).unwrap_or(0)
        })
        .collect()
}

fn quantized_sine(length: usize, cycle: f64) -> Vec<f32> {
    (0..length)
        .map(|frame| {
            let v = round_i32(64.0 * ((2.0 * PI * usize_to_f64(frame)) / cycle).sin());
            if v == 0 {
                0.0_f32
            } else {
                f64_to_f32(f64::from(v) / 128.0)
            }
        })
        .collect()
}

#[test]
fn held_note_far_4x_after_tone_porta_restarts_slid_note() -> Result<(), String> {
    let sine = sine_32_i8();
    let loop_end = low_u32_usize(sine.len());
    for (speed, label) in [(1_u8, "midway"), (0x0f_u8, "arrived")] {
        let mut cells = vec![
            far_note_cell(0, 0, 25, 1, 16, 0),
            far_note_cell(2, 0, 37, 1, 16, far_effect('3', speed)),
        ];
        for row in 4_u16..=7 {
            cells.push(far_effect_cell(row, 0, 0, far_effect('4', 1)));
        }
        let bytes = lay_out_far(&FarFile {
            title: String::new(),
            speed: 4,
            pans: vec![8; 16],
            channels_on: vec![true; 16],
            patterns: vec![FarPattern {
                rows: 16,
                cells,
                break_row: 0,
            }],
            orders: vec![0],
            restart: 0,
            samples: vec![Some(FarSample {
                name: String::new(),
                frames: FarFrames::I8(sine.clone()),
                volume: 16,
                loop_: Some(FarLoop {
                    start: 0,
                    end: loop_end,
                }),
            })],
        });
        let (ours, theirs) = held_cents(
            &bytes,
            16,
            9,
            15,
            16_726.0 / 32.0,
            Some(RetriggerRule::LaterTicks),
        )?;
        assert!(
            (theirs - 1_200.0).abs() < HELD_NOTE_MOST_CENTS,
            "{label}: libopenmpt sounds {theirs:.2} cents above C-4"
        );
        assert!(
            (ours - theirs).abs() < HELD_NOTE_MOST_CENTS,
            "{label}: engine sounds {ours:.2} cents above C-4 (theirs {theirs:.2})"
        );
    }
    Ok(())
}

#[test]
fn held_note_unis_669_h_after_frequency_porta() -> Result<(), String> {
    let frames: Vec<u8> = (0..32_usize)
        .map(|frame| {
            let v = 128 + round_i32(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            u8::try_from(v.clamp(0, 255)).unwrap_or(128)
        })
        .collect();
    let loop_end = low_u32_usize(frames.len());
    let bytes = lay_out_six69(&Six69File {
        magic: Six69Magic::Unis,
        title: String::new(),
        samples: vec![Six69Sample {
            name: String::from("tone"),
            frames,
            loop_start: 0,
            loop_end,
        }],
        patterns: vec![Six69Pattern {
            cells: vec![
                six69_note_cell(0, 0, 24, 1, 15, 0xff),
                six69_note_cell(2, 0, 36, 1, 15, six69_command('C', 1)),
                six69_command_cell(4, 0, six69_command('H', 1)),
                six69_command_cell(6, 0, six69_command('F', 4)),
            ],
            speed: 4,
            break_row: 15,
        }],
        orders: vec![0],
        restart: 0,
    });
    let (ours, theirs) = held_cents(&bytes, 16, 8, 15, 8_363.0 / 32.0, None)?;
    assert!(
        (theirs - 1_200.0).abs() < HELD_NOTE_MOST_CENTS,
        "libopenmpt sounds {theirs:.2} cents above C-4"
    );
    assert!(
        (ours - theirs).abs() < HELD_NOTE_MOST_CENTS,
        "engine sounds {ours:.2} cents above C-4"
    );
    Ok(())
}

#[test]
fn held_note_mtm_e9x_after_tone_porta() -> Result<(), String> {
    let sine = quantized_sine(3_200, 8.0);
    let cells = [
        (0, 0, s3m_note(5, 0), 1, 0, 0, 0),
        (1, 0, s3m_note(5, 7), 0, 0, Effect::TonePorta.as_u8(), 0x04),
        (
            2,
            0,
            0,
            0,
            0,
            Effect::RetrigOnce.as_u8(),
            (Extended::Retrig.as_u8() << 4) | 1,
        ),
        (15, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
    ];
    let module = mtm_song_of(MtmSong {
        patterns: vec![pattern_of(64, 1, &cells)?],
        orders: vec![0],
        instruments: vec![mtm_instrument_of("", &sine, true, 0)?],
        pans: vec![7],
    })?;
    let bytes = write_mtm(&module)?;
    let (ours, theirs) = held_cents(&bytes, 16, 4, 15, (2.0 * 8_363.0) / 8.0, None)?;
    assert!(
        (theirs - cents_above(856.0, 570.0)).abs() < HELD_NOTE_MOST_CENTS,
        "libopenmpt sounds {theirs:.2} cents above C-5"
    );
    assert!(
        (ours - theirs).abs() < HELD_NOTE_MOST_CENTS,
        "engine sounds {ours:.2} cents above C-5"
    );
    Ok(())
}

#[test]
fn held_note_stm_arpeggio_after_tone_porta() -> Result<(), String> {
    let sine = quantized_sine(3_200, 8.0);
    let cells = [
        (0, 0, stm_note(3, 0), 1, 0, 0, 0),
        (1, 0, stm_note(3, 7), 0, 0, Effect::TonePorta.as_u8(), 0x08),
        (2, 0, 0, 0, 0, Effect::ArpeggioByNote.as_u8(), 0x47),
        (15, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
    ];
    let module = stm_song_of(StmSong {
        patterns: vec![pattern_of(64, 4, &cells)?],
        orders: vec![0],
        instruments: vec![stm_instrument_of("", &sine, true, 8_363.0)?],
        tempo: 0x60,
        global_volume: 64,
    })?;
    let bytes = write_stm(&module)?;
    let (ours, theirs) = held_cents(&bytes, 16, 4, 15, (2.0 * 8_363.0) / 8.0, None)?;
    assert!(
        (theirs - cents_above(856.0, 381.0)).abs() < HELD_NOTE_MOST_CENTS,
        "libopenmpt sounds {theirs:.2} cents above C-5"
    );
    assert!(
        (ours - theirs).abs() < HELD_NOTE_MOST_CENTS,
        "engine sounds {ours:.2} cents above C-5"
    );
    Ok(())
}

#[test]
fn held_note_xm_amiga_arpeggio_after_tone_porta() -> Result<(), String> {
    let sine = quantized_sine(3_200, 16.0);
    let cells = [
        (0, 0, 73, 1, 0, 0, 0),
        (1, 0, 80, 0, 0, Effect::TonePorta.as_u8(), 0xff),
        (2, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x37),
        (3, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x37),
        (4, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x37),
    ];
    let sample = sample_of(&sine, LoopKind::Forward, 0, low_u32_usize(sine.len()))?;
    let base = song_of(
        1,
        vec![pattern_of(6, 1, &cells)?],
        vec![0],
        vec![instrument_of(vec![sample])?],
    )?;
    let module = with_module_parts(&base, |p| {
        p.rules = fast_tracker_rules(FrequencyModel::Period)
    })?;
    let bytes = space_pad_ft2_header(&write_xm(&module)?);
    let reference = (8_363.0 * 1_712.0) / 285.0 / 16.0;
    let ours = cents_by_tick(
        &engine_render(&module_clean(&bytes)?, COMPARE_RATE_F64)?.left,
        12,
        30,
        960,
        reference,
    )?;
    let theirs = cents_by_tick(
        &render_tracker(&bytes, COMPARE_RATE)?.left,
        12,
        30,
        960,
        reference,
    )?;
    let steps: HashSet<i32> = theirs.iter().map(|&c| round_i32(c)).collect();
    assert!(
        steps.contains(&0)
            && steps.contains(&round_i32(cents_above(285.0, 240.0)))
            && steps.contains(&round_i32(cents_above(285.0, 190.0))),
        "premise failed: theirs={theirs:?}"
    );
    assert_eq!(ours.len(), theirs.len());
    for (tick, (&o, &t)) in ours.iter().zip(theirs.iter()).enumerate() {
        assert!(
            (o - t).abs() < 0.3,
            "tick {tick}: ours={o:.2}, theirs={t:.2}"
        );
    }
    Ok(())
}

#[derive(Debug)]
struct SongRoad {
    orders: Vec<u8>,
    sequence_ends: Vec<u16>,
    jump_targets: Option<Vec<u16>>,
    seconds: f64,
}

fn song_road(bytes: &[u8]) -> Result<SongRoad, String> {
    let parsed = parse_module(bytes).map_err(|err| format!("refused: {err:?}"))?;
    let module = parsed.into_parts().0;
    let orders = module.orders().to_vec();
    let sequence_ends = module.sequence_ends().to_vec();
    let jump_targets = module.jump_targets().map(<[u16]>::to_vec);
    let seconds = Song::from_module(Arc::new(module))
        .measure_pass(RATE_48K)
        .seconds();
    Ok(SongRoad {
        orders,
        sequence_ends,
        jump_targets,
        seconds,
    })
}

fn assert_song_road(
    actual: &SongRoad,
    orders: &[u8],
    sequence_ends: &[u16],
    jump_targets: Option<&[u16]>,
    seconds: f64,
    what: &str,
) {
    assert_eq!(actual.orders.as_slice(), orders, "{what}: orders");
    assert_eq!(
        actual.sequence_ends.as_slice(),
        sequence_ends,
        "{what}: sequence_ends"
    );
    assert_eq!(
        actual.jump_targets.as_deref(),
        jump_targets,
        "{what}: jump_targets"
    );
    assert_f64_bits_eq(actual.seconds, seconds, &format!("{what}: seconds"));
}

#[test]
fn order_list_s3m_jump_across_end_code_and_sequence_end() -> Result<(), String> {
    let across_bytes = s3m_file(&list_of(&[0, END, 1, 2], 3, jump_from(0, 2)))?;
    let across = parse_module(&across_bytes).map_err(|e| format!("{e:?}"))?;
    assert!(across.warnings().is_empty());

    assert_song_road(
        &song_road(&across_bytes)?,
        &[0, 1, 2],
        &[0],
        Some(&[0, 3, 1, 2, 3, 3]),
        3.0 * PATTERN_SECONDS,
        "jump across to 2",
    );
    assert_song_road(
        &song_road(&s3m_file(&list_of(&[0, END, 1, 2], 3, jump_from(0, 3)))?)?,
        &[0, 2],
        &[0],
        Some(&[0, 2, 2, 1, 2, 2]),
        2.0 * PATTERN_SECONDS,
        "jump across to 3",
    );
    assert_song_road(
        &song_road(&s3m_file(&list_of(&[0, END, 1, 2], 3, no_jumps()))?)?,
        &[0],
        &[],
        None,
        PATTERN_SECONDS,
        "no jump",
    );
    Ok(())
}

#[test]
fn order_list_s3m_jump_across_end_matches_plain_render() -> Result<(), String> {
    let across = parse_module(&s3m_file(&list_of(&[0, END, 1, 2], 3, jump_from(0, 2)))?)
        .map_err(|e| format!("{e:?}"))?
        .into_parts()
        .0;
    let plain = parse_module(&s3m_file(&list_of(&[0, 1, 2], 3, jump_from(0, 1)))?)
        .map_err(|e| format!("{e:?}"))?
        .into_parts()
        .0;
    let ours = engine_render(&across, RATE_48K)?;
    let theirs = engine_render(&plain, RATE_48K)?;
    let expected_len = usize::try_from(round_i32(3.0 * PATTERN_SECONDS * RATE_48K))
        .map_err(|_| String::from("len overflow"))?;
    assert_eq!(ours.left.len(), expected_len);
    assert_eq!(ours.left.len(), theirs.left.len());
    let measures = compare_renders(&ours, &theirs);
    assert!(
        measures.left.correlation > 0.999_999 && measures.left.level_db.abs() < 1e-9,
        "{measures:?}"
    );
    let across_tl = Song::from_module(Arc::new(across))
        .measure_pass(RATE_48K)
        .to_song_timeline();
    let plain_tl = Song::from_module(Arc::new(plain))
        .measure_pass(RATE_48K)
        .to_song_timeline();
    assert_opt_f64_slice_bits_eq(
        across_tl.order_starts(),
        plain_tl.order_starts(),
        "order starts",
    );
    Ok(())
}

#[test]
fn order_list_leading_end_codes_and_markers() -> Result<(), String> {
    assert_song_road(
        &song_road(&s3m_file(&list_of(&[END, 0, 1, 2], 3, no_jumps()))?)?,
        &[0, 1, 2],
        &[],
        Some(&[3, 0, 1, 2, 3, 3]),
        3.0 * PATTERN_SECONDS,
        "leading END",
    );
    assert_song_road(
        &song_road(&s3m_file(&list_of(&[END, END, 0, 1], 2, no_jumps()))?)?,
        &[0, 1],
        &[],
        Some(&[2, 2, 0, 1, 2, 2]),
        2.0 * PATTERN_SECONDS,
        "two leading ENDs",
    );
    assert_song_road(
        &song_road(&s3m_file(&list_of(&[MARKER, END, 0, 1], 2, no_jumps()))?)?,
        &[0, 1],
        &[],
        Some(&[2, 2, 0, 1, 2, 2]),
        2.0 * PATTERN_SECONDS,
        "leading MARKER END",
    );
    assert_song_road(
        &song_road(&s3m_file(&list_of(&[MARKER, 0, 1, 2], 3, no_jumps()))?)?,
        &[0, 1, 2],
        &[],
        Some(&[0, 0, 1, 2, 3, 3]),
        3.0 * PATTERN_SECONDS,
        "leading MARKER",
    );
    Ok(())
}

#[test]
fn order_list_jump_onto_end_code_or_marker() -> Result<(), String> {
    assert_song_road(
        &song_road(&s3m_file(&list_of(&[0, 1, END, 2], 3, jump_from(0, 2)))?)?,
        &[0, 1],
        &[],
        None,
        PATTERN_SECONDS,
        "jump onto END",
    );
    assert_song_road(
        &song_road(&s3m_file(&list_of(
            &[0, END, MARKER, 1],
            2,
            jump_from(0, 2),
        ))?)?,
        &[0, 1],
        &[0],
        Some(&[0, 2, 1, 1, 2, 2]),
        2.0 * PATTERN_SECONDS,
        "jump onto MARKER before pattern",
    );
    assert_song_road(
        &song_road(&s3m_file(&list_of(
            &[0, 1, MARKER, END, 1],
            2,
            jump_from(0, 2),
        ))?)?,
        &[0, 1],
        &[],
        None,
        PATTERN_SECONDS,
        "jump onto MARKER before END",
    );
    Ok(())
}

#[test]
fn order_list_leaving_list_continues_at_restart_order() -> Result<(), String> {
    assert_song_road(
        &song_road(&xm_file(&list_of(&[0, 1, 2], 3, jump_from(0, 2)), 1)?)?,
        &[0, 1, 2],
        &[],
        None,
        3.0 * PATTERN_SECONDS,
        "xm restart 1 jump 2",
    );
    assert_song_road(
        &song_road(&xm_file(&list_of(&[0, 1, 2], 3, jump_from(0, 3)), 1)?)?,
        &[0, 1, 2],
        &[],
        None,
        3.0 * PATTERN_SECONDS,
        "xm restart 1 jump 3",
    );
    assert_song_road(
        &song_road(&xm_file(&list_of(&[0, 1, 2], 3, jump_from(0, 2)), 0)?)?,
        &[0, 1, 2],
        &[],
        None,
        2.0 * PATTERN_SECONDS,
        "xm restart 0 jump 2",
    );
    assert_song_road(
        &song_road(&xm_file(&list_of(&[0, 1, 2], 3, jump_from(0, 3)), 0)?)?,
        &[0, 1, 2],
        &[],
        None,
        PATTERN_SECONDS,
        "xm restart 0 jump 3",
    );
    let goes_on = parse_module(&xm_file(&list_of(&[0, 1, 2], 3, jump_from(0, 2)), 1)?)
        .map_err(|e| format!("{e:?}"))?
        .into_parts()
        .0;
    let tl = Song::from_module(Arc::new(goes_on))
        .measure_pass(RATE_48K)
        .to_song_timeline();
    assert_opt_f64_slice_bits_eq(
        tl.order_starts(),
        &[
            Some(0.0),
            Some(2.0 * PATTERN_SECONDS),
            Some(PATTERN_SECONDS),
        ],
        "xm goes_on order_starts",
    );
    Ok(())
}

#[test]
fn order_list_mtm_and_ult_end_codes_and_markers() -> Result<(), String> {
    assert_song_road(
        &song_road(&mtm_file(&list_of(&[0, END, 1], 2, jump_from(0, 2))))?,
        &[0, 1],
        &[0],
        Some(&[0, 2, 1]),
        2.0 * PATTERN_SECONDS,
        "mtm jump across END",
    );
    assert_song_road(
        &song_road(&mtm_file(&list_of(&[0, END, 1], 2, no_jumps())))?,
        &[0],
        &[],
        None,
        PATTERN_SECONDS,
        "mtm stop at END",
    );
    let ult_stop = song_road(&ult_file(&list_of(&[0, END, 1], 2, no_jumps()))?)?;
    assert_eq!(ult_stop.orders, [0]);
    assert!(ult_stop.sequence_ends.is_empty());
    assert!(ult_stop.jump_targets.is_none());
    assert_f64_bits_eq(ult_stop.seconds, PATTERN_SECONDS, "ult stop at END");

    assert_song_road(
        &song_road(&mtm_file(&list_of(&[END, 0], 1, no_jumps())))?,
        &[0],
        &[],
        Some(&[1, 0]),
        PATTERN_SECONDS,
        "mtm leading END",
    );
    let ult_leading = song_road(&ult_file(&list_of(&[END, 0], 1, no_jumps()))?)?;
    assert_eq!(ult_leading.orders, [0]);
    assert!(ult_leading.sequence_ends.is_empty());
    assert_eq!(
        ult_leading
            .jump_targets
            .as_deref()
            .and_then(|jt| jt.get(..3)),
        Some([1_u16, 0, 1].as_slice())
    );
    assert_f64_bits_eq(ult_leading.seconds, PATTERN_SECONDS, "ult leading END");
    Ok(())
}

#[test]
fn order_list_only_end_codes_and_markers_refused() -> Result<(), String> {
    assert_eq!(
        Song::open(&mtm_file(&list_of(&[END, MARKER], 1, no_jumps()))).err(),
        Some(ModuleError::Refused(FormatRefusal::Mtm(
            MtmRefusal::InvalidHeader {
                field: MtmField::Orders
            }
        )))
    );
    assert_eq!(
        Song::open(&ult_file(&list_of(&[END, MARKER], 1, no_jumps()))?).err(),
        Some(ModuleError::Refused(FormatRefusal::Ult(
            UltRefusal::InvalidHeader {
                field: UltField::Orders
            }
        )))
    );
    assert_eq!(
        Song::open(&stm_file(&list_of(&[STM_END], 1, no_jumps()))?).err(),
        Some(ModuleError::Refused(FormatRefusal::Stm(
            StmRefusal::InvalidHeader {
                field: StmField::Orders
            }
        )))
    );
    Ok(())
}

#[test]
fn order_list_stm_ends_at_99_and_leading_99_or_255() -> Result<(), String> {
    let two = song_road(&stm_file(&list_of(&[0, 1], 2, no_jumps()))?)?.seconds;
    let one = song_road(&stm_file(&list_of(&[0], 2, no_jumps()))?)?.seconds;
    assert!(two > one && one > 0.0, "{two} {one}");

    let across = song_road(&stm_file(&list_of(&[0, STM_END, 1], 2, jump_from(0, 2)))?)?;
    assert_eq!(across.orders, [0, 1]);
    assert_eq!(across.sequence_ends, [0]);
    let across_jt = across
        .jump_targets
        .as_deref()
        .ok_or_else(|| String::from("missing across jump_targets"))?;
    assert_eq!(across_jt.get(..3), Some([0_u16, 2, 1].as_slice()));
    assert!(across_jt.get(3..).unwrap_or(&[]).iter().all(|&t| t == 2));
    assert_f64_bits_eq(across.seconds, two, "stm across");

    let leading_99 = song_road(&stm_file(&list_of(&[STM_END, 0, 1], 2, no_jumps()))?)?;
    assert_eq!(leading_99.orders, [0, 1]);
    assert!(leading_99.sequence_ends.is_empty());
    assert_eq!(
        leading_99.jump_targets.as_deref().and_then(|j| j.get(..3)),
        Some([2_u16, 0, 1].as_slice())
    );
    assert_f64_bits_eq(leading_99.seconds, two, "stm leading 99");

    let leading_255 = song_road(&stm_file(&list_of(&[255, 0, 1], 2, no_jumps()))?)?;
    assert_eq!(leading_255.orders, [0, 1]);
    assert!(leading_255.sequence_ends.is_empty());
    assert_eq!(
        leading_255.jump_targets.as_deref().and_then(|j| j.get(..3)),
        Some([2_u16, 0, 1].as_slice())
    );
    assert_f64_bits_eq(leading_255.seconds, two, "stm leading 255");

    assert_song_road(
        &song_road(&stm_file(&list_of(&[0, STM_END, 1], 2, no_jumps()))?)?,
        &[0],
        &[],
        None,
        one,
        "stm stop at 99",
    );
    Ok(())
}

#[test]
fn order_list_restart_order_outside_list_ends_pass() -> Result<(), String> {
    let base = song_of(1, vec![pattern_of(4, 1, &[])?], vec![0], Vec::new())?;
    let module = with_module_parts(&base, |p| p.restart_order = 5)?;
    let secs = Song::from_module(Arc::new(module))
        .measure_pass(RATE_48K)
        .seconds();
    assert_f64_bits_eq(secs, 0.48, "restart outside list");
    Ok(())
}

const ROW_SECONDS: f64 = 0.12;

fn pat_1ch(cells: &[CellAt]) -> Result<Pattern, String> {
    pattern_of(64, 1, cells)
}

const fn jump_cell(row: u16, entry: u8) -> CellAt {
    (row, 0, 0, 0, 0, Effect::Jump.as_u8(), entry)
}

const fn break_to_cell(at: u16, row: u8) -> CellAt {
    (
        at,
        0,
        0,
        0,
        0,
        Effect::PatternBreak.as_u8(),
        (row / 10) * 16 + (row % 10),
    )
}

fn measure_secs(module: &Module) -> f64 {
    Song::from_module(Arc::new(module.clone()))
        .measure_pass(RATE_48K)
        .seconds()
}

fn run_pass_seconds(module: &Module, seek_fn: Option<fn(&mut Engine)>) -> Result<f64, String> {
    let song = Song::from_module(Arc::new(module.clone()));
    let pass = song.measure_pass(RATE_48K);
    let mut engine = song.engine(RATE_48K, PlaybackMode::Pass, Some(&pass));
    if let Some(f) = seek_fn {
        f(&mut engine);
    }
    let mut left = vec![0.0_f32; 4_096];
    let mut right = vec![0.0_f32; 4_096];
    for _ in 0..2_000 {
        if engine.ended() {
            break;
        }
        engine
            .render(&mut left, &mut right, 4_096, 0)
            .map_err(|e| format!("render failed: {e}"))?;
    }
    assert!(engine.ended(), "the run ends");
    Ok(u64_to_f64(engine.song_frame()) / RATE_48K)
}

#[test]
fn order_roads_break_leaving_list_continues_at_named_row_of_restart() -> Result<(), String> {
    let m1 = module_clean(&xm_file_of(
        &[pat_1ch(&[])?, pat_1ch(&[break_to_cell(10, 16)])?],
        &[0, 1],
        1,
    )?)?;
    assert_f64_bits_eq(
        measure_secs(&m1),
        (64.0 + 11.0 + 48.0) * ROW_SECONDS,
        "xm restart 1 D16",
    );

    let m2 = module_clean(&xm_file_of(&[pat_1ch(&[break_to_cell(10, 32)])?], &[0], 0)?)?;
    assert_f64_bits_eq(measure_secs(&m2), (11.0 + 32.0) * ROW_SECONDS, "xm [0] D32");

    let m3 = module_clean(&xm_file_of(
        &[pat_1ch(&[])?, pat_1ch(&[break_to_cell(10, 16)])?],
        &[0, 1],
        0,
    )?)?;
    assert_f64_bits_eq(
        measure_secs(&m3),
        (64.0 + 11.0) * ROW_SECONDS,
        "xm restart 0 D16",
    );

    let m4 = module_clean(&s3m_file_of(
        &[
            pat_1ch(&[break_to_cell(10, 16), jump_cell(63, 2)])?,
            pat_1ch(&[])?,
        ],
        &[0, END, 1],
    )?)?;
    assert_f64_bits_eq(
        measure_secs(&m4),
        (11.0 + 48.0 + 64.0) * ROW_SECONDS,
        "s3m [0, end, 1] D16 + B02",
    );

    let m5 = module_clean(&s3m_file_of(
        &[pat_1ch(&[break_to_cell(14, 16)])?],
        &[0, MARKER],
    )?)?;
    assert_f64_bits_eq(
        measure_secs(&m5),
        (15.0 + 48.0) * ROW_SECONDS,
        "s3m [0, marker] D16",
    );
    Ok(())
}

#[test]
fn order_roads_loop_mode_wrap_starts_at_break_row_of_restart() -> Result<(), String> {
    let module = module_clean(&xm_file_of(
        &[pat_1ch(&[])?, pat_1ch(&[break_to_cell(10, 16)])?],
        &[0, 1],
        1,
    )?)?;
    let channels = module.channels();
    let song = Song::from_module(Arc::new(module));
    let mut engine = song.engine(RATE_48K, PlaybackMode::Loop, None);
    let mut rows: Vec<(usize, usize)> = Vec::new();
    for _ in 0..(6 * 200) {
        if rows.len() >= 200 {
            break;
        }
        let _ = engine.advance_tick();
        let view = view_of(&engine, channels);
        if view.tick == 0 {
            rows.push((view.order, view.row));
        }
    }
    let after = rows
        .iter()
        .position(|&p| p == (1, 10))
        .ok_or_else(|| String::from("premise: order 1 breaks on row 10"))?;
    assert_eq!(
        rows.get(after..after + 3),
        Some([(1, 10), (1, 16), (1, 17)].as_slice())
    );
    let tail_start = after + 1 + 47;
    assert_eq!(
        rows.get(tail_start..tail_start + 3),
        Some([(1, 63), (1, 0), (1, 1)].as_slice()),
        "from its last row the pattern plays on in order 1"
    );
    Ok(())
}

#[test]
fn order_roads_marker_between_order_and_end_code() -> Result<(), String> {
    let last_row = module_clean(&s3m_file_of(
        &[
            pat_1ch(&[jump_cell(63, 4)])?,
            pat_1ch(&[])?,
            pat_1ch(&[jump_cell(63, 1)])?,
        ],
        &[0, 1, MARKER, END, 2],
    )?)?;
    assert_eq!(last_row.orders(), &[0, 1, 2]);
    assert_eq!(last_row.sequence_ends(), &[1]);
    assert_eq!(
        last_row.jump_targets(),
        Some([0_u16, 1, 3, 3, 2, 3].as_slice())
    );
    assert_f64_bits_eq(measure_secs(&last_row), 3.0 * 64.0 * ROW_SECONDS, "lastRow");

    let by_break = module_clean(&s3m_file_of(
        &[
            pat_1ch(&[jump_cell(63, 4)])?,
            pat_1ch(&[break_to_cell(10, 0)])?,
            pat_1ch(&[jump_cell(63, 1)])?,
        ],
        &[0, 1, MARKER, END, 2],
    )?)?;
    assert_eq!(by_break.sequence_ends(), &[1]);
    assert_f64_bits_eq(
        measure_secs(&by_break),
        (64.0 + 64.0 + 11.0) * ROW_SECONDS,
        "byBreak",
    );
    Ok(())
}

#[test]
fn order_roads_two_level_jump_reach() -> Result<(), String> {
    let module = module_clean(&s3m_file_of(
        &[
            pat_1ch(&[jump_cell(63, 2)])?,
            pat_1ch(&[jump_cell(63, 4)])?,
            pat_1ch(&[])?,
        ],
        &[0, END, 1, END, 2],
    )?)?;
    assert_eq!(module.orders(), &[0, 1, 2]);
    assert_eq!(module.sequence_ends(), &[0, 1]);
    assert_eq!(
        module.jump_targets(),
        Some([0_u16, 3, 1, 3, 2, 3].as_slice())
    );
    assert_f64_bits_eq(
        measure_secs(&module),
        3.0 * 64.0 * ROW_SECONDS,
        "two levels",
    );
    Ok(())
}

fn goes_on_module() -> Result<Module, String> {
    module_clean(&xm_file_of(
        &[pat_1ch(&[jump_cell(10, 2)])?, pat_1ch(&[])?, pat_1ch(&[])?],
        &[0, 1, 2],
        1,
    )?)
}

#[test]
fn order_roads_seek_frame_after_seek_outside_pass_restores_pass() -> Result<(), String> {
    let goes_on = goes_on_module()?;
    let expected = (11.0 + 64.0 + 64.0) * ROW_SECONDS;
    assert_f64_bits_eq(measure_secs(&goes_on), expected, "premise goes_on");
    let got = run_pass_seconds(
        &goes_on,
        Some(|engine| {
            engine.seek(0, 20);
            engine.seek_frame(0.0);
        }),
    )?;
    assert_f64_bits_eq(got, expected, "seekFrame(0) restores pass");
    Ok(())
}

#[test]
fn order_roads_seek_by_row_inside_pass_keeps_pass() -> Result<(), String> {
    let goes_on = goes_on_module()?;
    let expected = (11.0 + 64.0 + 64.0) * ROW_SECONDS;
    assert_f64_bits_eq(
        run_pass_seconds(&goes_on, Some(|e| e.seek(0, 0)))?,
        expected,
        "seek(0, 0)",
    );
    assert_f64_bits_eq(
        run_pass_seconds(&goes_on, Some(|e| e.seek(2, 5)))?,
        expected,
        "seek(2, 5)",
    );

    let last_row = module_clean(&xm_file_of(
        &[pat_1ch(&[jump_cell(63, 2)])?, pat_1ch(&[])?, pat_1ch(&[])?],
        &[0, 1, 2],
        1,
    )?)?;
    assert_f64_bits_eq(
        run_pass_seconds(&last_row, None)?,
        3.0 * 64.0 * ROW_SECONDS,
        "lastRow unseeked",
    );
    assert_f64_bits_eq(
        run_pass_seconds(&last_row, Some(|e| e.seek(0, 0)))?,
        3.0 * 64.0 * ROW_SECONDS,
        "lastRow seek(0, 0)",
    );
    Ok(())
}

#[test]
fn order_roads_never_jumps_back_refuses_pass_continuing_at_restart() -> Result<(), String> {
    let with_break = module_clean(&xm_file_of(
        &[
            pattern_of(16, 1, &[break_to_cell(0, 8)])?,
            pattern_of(16, 1, &[])?,
        ],
        &[0, 1],
        1,
    )?)?;
    assert_f64_bits_eq(measure_secs(&with_break), 2.04, "with_break seconds");
    assert!(!never_jumps_back(&with_break));

    let without_break = module_clean(&xm_file_of(
        &[pattern_of(16, 1, &[])?, pattern_of(16, 1, &[])?],
        &[0, 1],
        1,
    )?)?;
    assert!(never_jumps_back(&without_break), "without break it holds");
    Ok(())
}

#[test]
fn porta_no_period_restarts_sample_on_untouched_channel_matches_plain() -> Result<(), String> {
    let one_shot: Vec<f32> = (0..3_200_usize)
        .map(|frame| f64_to_f32(0.5 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin()))
        .collect();
    let build = |periods: FrequencyModel, effect: u8, param: u8| -> Result<Module, String> {
        let base = song_of(
            1,
            vec![pattern_of(16, 1, &[(0, 0, C4, 1, 0, effect, param)])?],
            vec![0],
            vec![instrument_of(vec![sample_of(
                &one_shot,
                LoopKind::None,
                0,
                0,
            )?])?],
        )?;
        with_module_parts(&base, |p| {
            p.rules = fast_tracker_rules(periods);
            p.rules.tone_porta_on_stopped = TonePortaOnStopped::RestartsSample;
        })
    };
    let render_one_sec = |module: Module| -> Result<StereoPcm, String> {
        let song = Song::from_module(Arc::new(module));
        let pass = song.measure_pass(RATE_48K);
        let mut engine = song.engine(RATE_48K, PlaybackMode::Pass, Some(&pass));
        render_in_blocks(&mut engine, RATE_48K_USIZE, BLOCK)
    };

    for periods in [FrequencyModel::Linear, FrequencyModel::Period] {
        let porta = render_one_sec(build(periods, Effect::TonePorta.as_u8(), 0x20)?)?;
        let plain = render_one_sec(build(periods, 0, 0)?)?;
        assert!(
            peak_slice(&plain.left) > 0.05,
            "{periods:?}: premise plain note sounds"
        );
        assert_eq!(
            first_stereo_diff(&porta, &plain),
            None,
            "{periods:?}: portamento cell parted from plain"
        );
    }
    Ok(())
}

#[test]
fn restart_past_end_far_and_669_play_on_matching_libopenmpt() -> Result<(), String> {
    const MOST_LEVEL_DB: f64 = 1.0;
    const LEAST_CORRELATION: f64 = 0.99;
    let fade_frames =
        usize::try_from(COMPARE_RATE).map_err(|_| String::from("rate overflows usize"))? / 10;

    let pluck_i8: Vec<i8> = (0..6_000_usize)
        .map(|frame| {
            let f = usize_to_f64(frame);
            let v = round_i32(120.0 * (-f / 1_400.0).exp() * ((2.0 * PI * f) / 16.0).sin());
            i8::try_from(v.clamp(i32::from(i8::MIN), i32::from(i8::MAX))).unwrap_or(0)
        })
        .collect();
    let pluck_u8: Vec<u8> = pluck_i8
        .iter()
        .map(|&level| u8::try_from(i32::from(level) + 128).unwrap_or(128))
        .collect();

    let far_pat = |note: u8| FarPattern {
        rows: 8,
        cells: vec![
            far_note_cell(0, 0, note, 1, 16, 0),
            far_note_cell(4, 0, note, 1, 10, 0),
        ],
        break_row: 0,
    };
    let far_bytes = lay_out_far(&FarFile {
        title: String::from("restart past end"),
        speed: 4,
        pans: vec![7],
        channels_on: vec![true; 16],
        patterns: vec![far_pat(25), far_pat(32), far_pat(37)],
        orders: vec![0, END, 1, 2],
        restart: 2,
        samples: vec![Some(FarSample {
            name: String::from("pluck"),
            frames: FarFrames::I8(pluck_i8),
            volume: 16,
            loop_: None,
        })],
    });

    let six69_pat = |note: u8| Six69Pattern {
        cells: vec![
            six69_note_cell(0, 0, note, 1, 15, 0xff),
            six69_note_cell(4, 0, note, 1, 9, 0xff),
        ],
        speed: 3,
        break_row: 7,
    };
    let six69_bytes = lay_out_six69(&Six69File {
        magic: Six69Magic::Composer,
        title: String::from("restart past end"),
        samples: vec![Six69Sample {
            name: String::from("pluck"),
            frames: pluck_u8,
            loop_start: 0,
            loop_end: 0,
        }],
        patterns: vec![six69_pat(24), six69_pat(31), six69_pat(36)],
        orders: vec![0, END, 1, 2],
        restart: 2,
    });

    let check_shortfalls = |measured: Comparison| -> Vec<String> {
        let mut found = Vec::new();
        for (side, m) in [("left", measured.left), ("right", measured.right)] {
            if !m.level_db.is_finite() || m.level_db.abs() > MOST_LEVEL_DB {
                found.push(format!(
                    "{side} level {:.2} dB from libopenmpt's",
                    m.level_db
                ));
            }
            if !m.correlation.is_finite() || m.correlation < LEAST_CORRELATION {
                found.push(format!("{side} envelope correlation {:.4}", m.correlation));
            }
        }
        if measured.frames.libopenmpt.checked_sub(measured.frames.ours) != Some(fade_frames) {
            found.push(format!(
                "{} frames, libopenmpt's {} with its fade",
                measured.frames.ours, measured.frames.libopenmpt
            ));
        }
        found
    };

    for (format, bytes) in [
        (ModuleFormat::Far, far_bytes),
        (ModuleFormat::Six69, six69_bytes),
    ] {
        let song = Song::open_format(format, &bytes)
            .map_err(|err| format!("{format:?} refused: {err:?}"))?;
        assert!(song.warnings().is_empty(), "{format:?}: warnings");
        assert_eq!(
            song.module().orders(),
            &[0, 1, 2],
            "{format:?}: orders from restart join the song"
        );
        assert_eq!(
            song.module().sequence_ends(),
            &[0],
            "{format:?}: end code follows first order"
        );
        assert_eq!(song.module().restart_order(), 1, "{format:?}");
        let measured = compare_with_libopenmpt(&bytes, song.module())?;
        let shortfalls = check_shortfalls(measured);
        assert!(shortfalls.is_empty(), "{format:?}: {shortfalls:?}");
    }
    Ok(())
}

const SONG_SEED: u32 = 0x2e1;

fn frames_of_exact(seconds: f64, sample_rate: f64) -> Result<u64, String> {
    let raw = seconds * sample_rate;
    let rounded = round_half_up(raw);
    assert!(
        (raw - rounded).abs() < 1e-6,
        "{seconds} s is no whole number of frames"
    );
    Ok(u64::try_from(f64_to_usize_trunc(rounded)).unwrap_or(0))
}

fn place_of(engine: &Engine, channels: ChannelCount) -> (usize, usize, u32) {
    let view = view_of(engine, channels);
    (view.order, view.row, view.tick)
}

fn rows_song(patterns: &[&[CellAt]], rows: u16, orders: &[u8]) -> Result<Module, String> {
    let loud = instrument_of(vec![sample_of(&tone(4_096), LoopKind::Forward, 0, 4_096)?])?;
    let mut built = Vec::with_capacity(patterns.len());
    for cells in patterns {
        let mut all = Vec::with_capacity(cells.len() + 1);
        all.push((0, 0, C4, 1, 0, 0, 0));
        all.extend_from_slice(cells);
        built.push(pattern_of(rows, 1, &all)?);
    }
    let speed1 = NonZeroU8::new(1).ok_or_else(|| String::from("speed 1"))?;
    let base = song_of(1, built, orders.to_vec(), vec![loud])?;
    with_module_parts(&base, |p| p.default_speed = speed1)
}

fn tail_bound(module: &Module, sample_rate: f64, boundary: u64) -> f64 {
    let longest = module
        .instruments()
        .iter()
        .flat_map(|inst| inst.samples().iter())
        .map(|sample| sample.data().len())
        .max()
        .unwrap_or(1)
        .max(1);
    let fastest_step = (8_363.0 * 64.0) / sample_rate;
    let longest_tick = ((sample_rate * 2.5) / 32.0).ceil();
    let magnitude = usize_to_f64(longest) + fastest_step * longest_tick;
    let ulp = 2.0_f64.powf(magnitude.log2().floor() - 52.0);
    let b = u64_to_f64(boundary);
    let per_channel = 0.4 * 2.0 * b * ulp + b * 2.0_f64.powi(-53);
    f64::from(module.channels().get()) * per_channel + 2.0_f64.powi(-24)
}

fn render_interleaved(engine: &mut Engine, frames: usize) -> Result<Vec<f32>, String> {
    let pcm = render_in_blocks(engine, frames, BLOCK)?;
    let mut out = Vec::with_capacity(2 * frames);
    for (&l, &r) in pcm.left.iter().zip(pcm.right.iter()) {
        out.push(l);
        out.push(r);
    }
    Ok(out)
}

fn compare_tails(
    module: &Module,
    sample_rate: f64,
    mode: PlaybackMode,
    target: f64,
    tail: usize,
    require_audible: bool,
) -> Result<f64, String> {
    let channels = module.channels();
    let song = Song::from_module(Arc::new(module.clone()));
    let mut sought = song.engine(sample_rate, mode, None);
    let mut continuous = song.engine(sample_rate, mode, None);

    sought.seek_frame(target);
    let boundary = sought.song_frame();
    assert!(
        u64_to_f64(boundary) <= target.max(0.0),
        "seekFrame({target}) landed past it, at {boundary}"
    );
    let boundary_usize =
        usize::try_from(boundary).map_err(|_| format!("boundary {boundary} overflows usize"))?;
    play_discard(&mut continuous, boundary_usize)?;
    let expected = render_interleaved(&mut continuous, tail)?;
    let actual = render_interleaved(&mut sought, tail)?;
    if require_audible {
        assert!(
            expected.iter().any(|&s| f32_canonical_bits(s) != 0),
            "premise: continuous tail at {boundary} is audible"
        );
    }
    let mut largest = 0.0_f64;
    for (&a, &e) in actual.iter().zip(expected.iter()) {
        largest = largest.max((f64::from(a) - f64::from(e)).abs());
    }
    let bound = tail_bound(module, sample_rate, boundary);
    assert!(
        largest <= bound,
        "seekFrame({target}) to {boundary}: tail differs by {largest}, bound {bound}"
    );
    assert_eq!(
        place_of(&sought, channels),
        place_of(&continuous, channels),
        "same order, row, tick"
    );
    assert_f64_bits_eq(
        view_of(&sought, channels).seconds,
        view_of(&continuous, channels).seconds,
        "same clock",
    );
    assert_eq!(sought.ended(), continuous.ended());
    Ok(largest)
}

fn render_stereo_bits(engine: &mut Engine, frames: usize) -> Result<(Vec<u32>, Vec<u32>), String> {
    let pcm = render_in_blocks(engine, frames, frames)?;
    let l: Vec<u32> = pcm.left.iter().map(|s| s.to_bits()).collect();
    let r: Vec<u32> = pcm.right.iter().map(|s| s.to_bits()).collect();
    Ok((l, r))
}

#[test]
fn song_showcase_xm_pass_ends_one_frame_after_measure_matching_tick_walk() -> Result<(), String> {
    for name in SHOWCASE_XM {
        let module = showcase_parsed(name)?;
        assert!(never_jumps_back(&module), "{name}: premise no Bxx");
        let channels = module.channels();
        let orders_len = module.orders().len();
        let song = Song::from_module(Arc::new(module));
        let pass = song.measure_pass(RATE_48K);
        let timeline = pass.to_song_timeline();
        let frames = frames_of_exact(timeline.seconds(), RATE_48K)?;
        let frames_usize = usize::try_from(frames).map_err(|_| String::from("frames overflow"))?;

        let mut engine = song.engine(RATE_48K, PlaybackMode::Pass, None);
        play_discard(&mut engine, frames_usize)?;
        assert!(!engine.ended(), "{name}: still playing last tick");
        assert_f64_bits_eq(view_of(&engine, channels).seconds, timeline.seconds(), name);
        play_discard(&mut engine, 1)?;
        assert!(engine.ended(), "{name}: ends where measure_pass says");
        assert_f64_bits_eq(
            view_of(&engine, channels).seconds,
            timeline.seconds(),
            "clock stops at end",
        );

        let mut starts: HashMap<usize, u64> = HashMap::new();
        let mut at = 0_u64;
        let mut walker = song.engine(RATE_48K, PlaybackMode::Pass, None);
        loop {
            let length = walker.advance_tick();
            if walker.ended() {
                break;
            }
            let view = view_of(&walker, channels);
            if view.tick == 0 {
                starts.entry(view.order).or_insert(at);
            }
            at = at.saturating_add(u64::from(length));
        }
        assert_eq!(frames, at, "{name}: tick walk plays as many frames");
        assert_eq!(timeline.order_starts().len(), orders_len);
        for (order, start_opt) in timeline.order_starts().iter().enumerate() {
            let start =
                start_opt.ok_or_else(|| format!("{name}: pass did not reach order {order}"))?;
            assert_eq!(
                Some(frames_of_exact(start, RATE_48K)?),
                starts.get(&order).copied(),
                "{name}: order {order} starts where tick walk reaches it"
            );
        }
    }
    Ok(())
}

#[test]
fn song_b00_last_order_jump_ends_after_one_pass_and_loops_with_clock() -> Result<(), String> {
    let p1 = [(3, 0, 0, 0, 0, Effect::Jump.as_u8(), 0x00)];
    let module = rows_song(&[&[], &p1], 4, &[0, 1])?;
    let channels = module.channels();
    let song = Song::from_module(Arc::new(module));
    let pass = song.measure_pass(RATE_48K);
    let tl = pass.to_song_timeline();
    assert_f64_bits_eq(tl.seconds(), (8.0 * 960.0) / RATE_48K, "B00 seconds");
    assert_opt_f64_slice_bits_eq(
        tl.order_starts(),
        &[Some(0.0), Some((4.0 * 960.0) / RATE_48K)],
        "B00 order_starts",
    );
    assert_eq!(pass.frames(), 8 * 960);
    assert_f64_bits_eq(pass.sample_rate(), RATE_48K, "sample_rate");

    let mut pass_eng = song.engine(RATE_48K, PlaybackMode::Pass, None);
    let mut rows = Vec::with_capacity(8);
    for _ in 0..8 {
        play_discard(&mut pass_eng, TICK_FRAMES_125)?;
        let (ord, row, _) = place_of(&pass_eng, channels);
        rows.push((ord, row));
    }
    assert_eq!(
        rows,
        [
            (0, 0),
            (0, 1),
            (0, 2),
            (0, 3),
            (1, 0),
            (1, 1),
            (1, 2),
            (1, 3)
        ]
    );
    assert!(!pass_eng.ended());
    play_discard(&mut pass_eng, 1)?;
    assert!(pass_eng.ended(), "B00 would play row 0 of order 0 again");

    let mut loop_eng = song.engine(RATE_48K, PlaybackMode::Loop, None);
    for tick in 1_u64..=24 {
        play_discard(&mut loop_eng, TICK_FRAMES_125)?;
        let expected_frame = (((tick - 1) % 8) + 1) * 960;
        assert_eq!(
            loop_eng.song_frame(),
            expected_frame,
            "clock after tick {tick}"
        );
        assert_f64_bits_eq(
            view_of(&loop_eng, channels).seconds,
            u64_to_f64(expected_frame) / RATE_48K,
            "seconds after tick",
        );
    }
    assert!(!loop_eng.ended());
    Ok(())
}

#[test]
fn song_e61_repeats_rows_before_going_on_in_one_pass() -> Result<(), String> {
    let p0 = [(4, 0, 0, 0, 0, Effect::Extended.as_u8(), 0x61)];
    let module = rows_song(&[&p0], 8, &[0])?;
    let channels = module.channels();
    let song = Song::from_module(Arc::new(module));

    let mut engine = song.engine(RATE_48K, PlaybackMode::Pass, None);
    let mut rows = Vec::with_capacity(13);
    for _ in 0..13 {
        let _ = engine.advance_tick();
        rows.push(view_of(&engine, channels).row);
    }
    assert_eq!(rows, [0, 1, 2, 3, 4, 0, 1, 2, 3, 4, 5, 6, 7]);
    assert!(!engine.ended());
    let _ = engine.advance_tick();
    assert!(engine.ended(), "order list runs out");
    assert_f64_bits_eq(
        song.measure_pass(RATE_48K).seconds(),
        (13.0 * 960.0) / RATE_48K,
        "E61 seconds",
    );

    let mut sought = song.engine(RATE_48K, PlaybackMode::Loop, None);
    sought.seek(0, 2);
    assert_eq!(sought.song_frame(), 2 * 960);

    let mut looping = song.engine(RATE_48K, PlaybackMode::Loop, None);
    for _ in 0..14 {
        let _ = looping.advance_tick();
    }
    assert_eq!(
        (looping.song_frame(), view_of(&looping, channels).row),
        (960, 0),
        "back at row 0, one tick into song"
    );
    Ok(())
}

#[test]
fn song_seek_frame_ping_pong_short_and_long_loops() -> Result<(), String> {
    let rate = 8_000.0;
    for (note, loop_length) in [(58_u8, 2_u32), (61, 3), (49, 3), (61, 5)] {
        let sample = sample_of(&tone(64), LoopKind::PingPong, 40, loop_length)?;
        let module = song_of(
            1,
            vec![pattern_of(16, 1, &[(0, 0, note, 1, 0, 0, 0)])?],
            vec![0],
            vec![instrument_of(vec![sample])?],
        )?;
        for target in [7.0 * 625.0 + 100.0, 11.0 * 625.0] {
            let _ = compare_tails(&module, rate, PlaybackMode::Pass, target, 2_000, true)?;
        }
    }
    Ok(())
}

#[test]
fn song_showcase_xm_seek_frame_tail_matches_continuous() -> Result<(), String> {
    for name in SHOWCASE_XM {
        let module = showcase_parsed(name)?;
        for target in [0.0, 3.0 * RATE_48K + 777.0, 9.0 * RATE_48K + 4_321.0] {
            let _ = compare_tails(
                &module,
                RATE_48K,
                PlaybackMode::Loop,
                target,
                RATE_48K_USIZE,
                true,
            )?;
        }
    }
    Ok(())
}

#[test]
fn song_showcase_xm_seek_frame_clock_accuracy_and_fresh_start() -> Result<(), String> {
    for name in SHOWCASE_XM {
        let module = showcase_parsed(name)?;
        let channels = module.channels();
        let song = Song::from_module(Arc::new(module));
        let pass = song.measure_pass(RATE_48K);
        let length = pass.seconds();
        let mut engine = song.engine(RATE_48K, PlaybackMode::Pass, Some(&pass));

        for fraction in [0.013, 0.25, 0.5, 0.731, 0.999] {
            let seconds = fraction * length;
            engine.seek_frame(round_half_up(seconds * RATE_48K));
            let view = view_of(&engine, channels);
            let behind = seconds - view.seconds;
            assert!(
                behind >= -0.5 / RATE_48K && behind < 2.5 / view.tempo + 1.5 / RATE_48K,
                "{name}: at {seconds} s clock reads {}",
                view.seconds
            );
        }

        let mut fresh = song.engine(RATE_48K, PlaybackMode::Pass, Some(&pass));
        engine.set_muted(2, true);
        fresh.set_muted(2, true);
        engine.seek_frame(RATE_48K);
        play_discard(&mut engine, RATE_48K_USIZE)?;
        engine.seek_frame(0.0);
        assert_f64_bits_eq(
            view_of(&engine, channels).seconds,
            0.0,
            "seekFrame(0) clock",
        );
        let expected = render_interleaved(&mut fresh, RATE_48K_USIZE / 2)?;
        let actual = render_interleaved(&mut engine, RATE_48K_USIZE / 2)?;
        assert!(
            expected.iter().any(|&s| f32_canonical_bits(s) != 0),
            "premise: fresh start is audible"
        );
        assert_same_samples(&actual, &expected, &format!("{name} seekFrame(0)"));
        assert_eq!(place_of(&engine, channels), place_of(&fresh, channels));
    }
    Ok(())
}

#[test]
fn song_showcase_xm_order_seek_clock_and_pass_end() -> Result<(), String> {
    for name in SHOWCASE_XM {
        let module = showcase_parsed(name)?;
        let channels = module.channels();
        let orders_len = module.orders().len();
        let song = Song::from_module(Arc::new(module));
        let pass = song.measure_pass(RATE_48K);
        let timeline = pass.to_song_timeline();
        let end = frames_of_exact(timeline.seconds(), RATE_48K)?;

        for order in [1_usize, orders_len / 2, orders_len - 1] {
            let start = timeline
                .order_starts()
                .get(order)
                .copied()
                .flatten()
                .ok_or_else(|| format!("{name}: missing order_start {order}"))?;
            let mut engine = song.engine(RATE_48K, PlaybackMode::Pass, Some(&pass));
            engine.seek(order, 0);
            assert_f64_bits_eq(
                view_of(&engine, channels).seconds,
                start,
                &format!("{name} order {order}"),
            );

            let mut sought = song.engine(RATE_48K, PlaybackMode::Pass, Some(&pass));
            sought.seek_frame(u64_to_f64(frames_of_exact(start, RATE_48K)?));
            assert_eq!(
                place_of(&sought, channels),
                (order, 0, 0),
                "{name} seekFrame to order {order}"
            );

            while !engine.ended() {
                let _ = engine.advance_tick();
            }
            assert!(
                engine.song_frame().abs_diff(end) <= 1,
                "{name} order {order}: ended at {}, not {end}",
                engine.song_frame()
            );
        }
    }
    Ok(())
}

#[test]
fn song_showcase_wide_loops_to_restart_order_4() -> Result<(), String> {
    let module = showcase_parsed("showcase-wide.xm")?;
    assert_eq!(module.restart_order(), 4);
    let channels = module.channels();
    let song = Song::from_module(Arc::new(module));
    let pass = song.measure_pass(RATE_48K);
    let timeline = pass.to_song_timeline();
    let end = frames_of_exact(timeline.seconds(), RATE_48K)?;
    let restart_secs = timeline
        .order_starts()
        .get(4)
        .copied()
        .flatten()
        .ok_or_else(|| String::from("missing order 4 start"))?;
    let restart = frames_of_exact(restart_secs, RATE_48K)?;

    let mut engine = song.engine(RATE_48K, PlaybackMode::Loop, Some(&pass));
    engine.seek_frame(u64_to_f64(end - 3_000));
    let from = engine.song_frame();
    let advance = usize::try_from(end - from + 5_000).map_err(|_| String::from("advance"))?;
    play_discard(&mut engine, advance)?;
    assert_eq!(
        engine.song_frame(),
        restart + 5_000,
        "pass wrapped at end, 5000 frames ago"
    );
    assert_eq!(view_of(&engine, channels).order, 4);

    engine.seek_frame(u64_to_f64(end));
    let (ord, row, tick) = place_of(&engine, channels);
    assert_eq!((engine.song_frame(), ord, row, tick), (restart, 4, 0, 0));

    engine.set_mode(PlaybackMode::Pass);
    engine.seek_frame(u64_to_f64(end));
    assert!(engine.ended(), "in one pass, the end is the end");
    Ok(())
}

#[test]
fn song_endless_pattern_loops_capped_at_one_hour() -> Result<(), String> {
    let cells: Vec<CellAt> = (0_u8..4)
        .map(|ch| {
            (
                u16::from(2 * ch + 1),
                ch,
                0,
                0,
                0,
                Effect::Extended.as_u8(),
                0x6f,
            )
        })
        .collect();
    let speed31 = NonZeroU8::new(31).ok_or_else(|| String::from("speed 31"))?;
    let tempo32 = Tempo::new(32.0).map_err(|e| e.to_string())?;
    let base = song_of(
        4,
        vec![pattern_of(8, 4, &cells)?],
        vec![0],
        vec![instrument_of(Vec::new())?],
    )?;
    let module = with_module_parts(&base, |p| {
        p.default_speed = speed31;
        p.default_tempo = tempo32;
    })?;
    let song = Song::from_module(Arc::new(module));
    let pass = song.measure_pass(8_000.0);
    let row = (31.0 * 2.5) / 32.0;
    assert!(
        pass.seconds() >= 3_600.0 && pass.seconds() < 3_600.0 + row,
        "pass lasts {} s",
        pass.seconds()
    );
    let mut engine = song.engine(8_000.0, PlaybackMode::Loop, Some(&pass));
    engine.seek_frame(f64::INFINITY);
    assert!(
        engine.song_frame() >= 3_600 * 8_000 && !engine.ended(),
        "seek past bound stops there in loop mode"
    );
    Ok(())
}

const SEEK_COMMANDS: [Effect; 12] = [
    Effect::Arpeggio,
    Effect::PortaUp,
    Effect::PortaDown,
    Effect::TonePorta,
    Effect::Vibrato,
    Effect::SampleOffset,
    Effect::VolSlide,
    Effect::Jump,
    Effect::PatternBreak,
    Effect::Extended,
    Effect::SpeedTempo,
    Effect::MultiRetrig,
];

fn gen_seek_sample(rng: &mut XorShift32) -> Result<Sample, String> {
    let length = 2 + rng.next_usize(399);
    let loop_kind = match rng.next_bounded(3) {
        0 => LoopKind::None,
        1 => LoopKind::Forward,
        _ => LoopKind::PingPong,
    };
    if loop_kind == LoopKind::None {
        return sample_of(&tone(length), LoopKind::None, 0, 0);
    }
    let start = rng.next_usize(length - 1);
    let span = 2 + rng.next_usize(length - start - 1);
    sample_of(
        &tone(length),
        loop_kind,
        low_u32_usize(start),
        low_u32_usize(span),
    )
}

fn gen_seek_song(rng: &mut XorShift32) -> Result<Module, String> {
    let channels_usize = 1 + rng.next_usize(3);
    let channels = low_u8_usize(channels_usize);
    let rows_usize = 1 + rng.next_usize(8);
    let pat_count = 1 + rng.next_usize(2);
    let mut patterns = Vec::with_capacity(pat_count);
    for _ in 0..pat_count {
        let mut cells = Vec::with_capacity(rows_usize * channels_usize);
        for at in 0..(rows_usize * channels_usize) {
            let note = if rng.next_bounded(5) < 2 {
                0
            } else {
                u8::try_from(1 + rng.next_bounded(97)).unwrap_or(1)
            };
            let inst = u8::try_from(rng.next_bounded(3)).unwrap_or(0);
            let eff = SEEK_COMMANDS
                .get(rng.next_usize(SEEK_COMMANDS.len()))
                .copied()
                .unwrap_or(Effect::Arpeggio);
            let param = u8::try_from(rng.next_bounded(256)).unwrap_or(0);
            cells.push((
                low_u16_usize(at / channels_usize),
                low_u8_usize(at % channels_usize),
                note,
                inst,
                0,
                eff.as_u8(),
                param,
            ));
        }
        patterns.push(pattern_of(low_u16_usize(rows_usize), channels, &cells)?);
    }
    let ord_count = 1 + rng.next_usize(3);
    let orders: Vec<u8> = (0..ord_count)
        .map(|_| low_u8_usize(rng.next_usize(2) % pat_count))
        .collect();
    let sample_count = 1 + rng.next_usize(2);
    let mut instruments = Vec::with_capacity(sample_count);
    for _ in 0..sample_count {
        instruments.push(instrument_of(vec![gen_seek_sample(rng)?])?);
    }
    let freq_model = if rng.next_bool() {
        FrequencyModel::Linear
    } else {
        FrequencyModel::Period
    };
    let speed = NonZeroU8::new(u8::try_from(1 + rng.next_bounded(6)).unwrap_or(1))
        .ok_or_else(|| String::from("speed"))?;
    let tempo = Tempo::new(f64::from(32 + rng.next_bounded(224))).map_err(|e| e.to_string())?;
    let base = song_of(channels, patterns, orders, instruments)?;
    with_module_parts(&base, |p| {
        p.rules = fast_tracker_rules(freq_model);
        p.default_speed = speed;
        p.default_tempo = tempo;
    })
}

fn rng_unit_f64(rng: &mut XorShift32) -> f64 {
    f64::from(rng.next_u32()) / 4_294_967_296.0
}

#[test]
fn song_generated_seek_frame_tail_matches_continuous() -> Result<(), String> {
    let mut rng = XorShift32::new(SONG_SEED);
    let rates: [f64; 3] = [8_000.0, 22_050.0, 48_000.0];
    let mut seen_ended = 0_usize;
    let mut seen_inside = 0_usize;

    for _ in 0..150 {
        let module = gen_seek_song(&mut rng)?;
        let sample_rate = rates
            .get(rng.next_usize(rates.len()))
            .copied()
            .unwrap_or(RATE_48K);
        let fraction = rng_unit_f64(&mut rng) * 1.5;
        let length = Song::from_module(Arc::new(module.clone()))
            .measure_pass(sample_rate)
            .seconds()
            * sample_rate;
        let target = round_half_up(fraction * length.min(sample_rate));
        let _ = compare_tails(
            &module,
            sample_rate,
            PlaybackMode::Pass,
            target,
            1_500,
            false,
        )?;
        if target >= length {
            seen_ended += 1;
        } else {
            seen_inside += 1;
        }
    }
    assert!(
        seen_ended > 10 && seen_inside > 50,
        "{seen_inside} seeks inside pass, {seen_ended} past it"
    );
    Ok(())
}

const VOLUME_BYTES: [u8; 13] = [
    0, 0x10, 0x28, 0x50, 0x62, 0x72, 0x82, 0x92, 0xa0, 0xb4, 0xc8, 0xe0, 0xf3,
];
const SNAPSHOT_COMMANDS: [Effect; 16] = [
    Effect::Arpeggio,
    Effect::PortaUp,
    Effect::PortaDown,
    Effect::TonePorta,
    Effect::Vibrato,
    Effect::SampleOffset,
    Effect::VolSlide,
    Effect::Jump,
    Effect::PatternBreak,
    Effect::Extended,
    Effect::SpeedTempo,
    Effect::MultiRetrig,
    Effect::Tremor,
    Effect::ExtendedSt3,
    Effect::ExitLoop,
    Effect::ReverseSampleOffset,
];
const OPL_PATCH: [u8; OPL_PATCH_BYTES] = [
    0x21, 0x21, 0x14, 0x00, 0xf4, 0xf4, 0x25, 0x25, 0x00, 0x00, 0x00,
];

fn gen_snapshot_sample(rng: &mut XorShift32) -> Result<Sample, String> {
    let base = gen_seek_sample(rng)?;
    match rng.next_bounded(4) {
        0 | 1 => Ok(base),
        2 => {
            let right_data: Vec<f32> = base
                .data()
                .iter()
                .map(|&v| f64_to_f32(-f64::from(v) * 0.5))
                .collect();
            with_sample_parts(&base, |p| {
                p.right_data = Some(right_data.into_boxed_slice());
            })
        }
        _ => Sample::new(SampleParts {
            name: Box::from(base.name()),
            data: Box::new([]),
            right_data: None,
            opl: Some(OPL_PATCH),
            loop_: SampleLoop::None,
            volume: base.volume(),
            panning: base.panning(),
            tuning: Tuning::MiddleC {
                rate: MiddleCRate::new(8_363.0).map_err(|e| e.to_string())?,
            },
        })
        .map_err(|e| e.to_string()),
    }
}

fn gen_snapshot_song(rng: &mut XorShift32) -> Result<Module, String> {
    let channels_usize = 1 + rng.next_usize(3);
    let channels = low_u8_usize(channels_usize);
    let rows_usize = 2 + rng.next_usize(7);
    let pat_count = 1 + rng.next_usize(2);
    let mut patterns = Vec::with_capacity(pat_count);
    for _ in 0..pat_count {
        let mut cells = Vec::with_capacity(rows_usize * channels_usize);
        for at in 0..(rows_usize * channels_usize) {
            let note = if rng.next_bounded(5) < 2 {
                0
            } else {
                u8::try_from(1 + rng.next_bounded(97)).unwrap_or(1)
            };
            let inst = u8::try_from(rng.next_bounded(4)).unwrap_or(0);
            let vol = VOLUME_BYTES
                .get(rng.next_usize(VOLUME_BYTES.len()))
                .copied()
                .unwrap_or(0);
            let eff = SNAPSHOT_COMMANDS
                .get(rng.next_usize(SNAPSHOT_COMMANDS.len()))
                .copied()
                .unwrap_or(Effect::Arpeggio);
            let param = u8::try_from(rng.next_bounded(256)).unwrap_or(0);
            cells.push((
                low_u16_usize(at / channels_usize),
                low_u8_usize(at % channels_usize),
                note,
                inst,
                vol,
                eff.as_u8(),
                param,
            ));
        }
        patterns.push(pattern_of(low_u16_usize(rows_usize), channels, &cells)?);
    }
    let ord_count = 1 + rng.next_usize(3);
    let orders: Vec<u8> = (0..ord_count)
        .map(|_| low_u8_usize(rng.next_usize(2) % pat_count))
        .collect();
    let inst_count = 1 + rng.next_usize(3);
    let mut instruments = Vec::with_capacity(inst_count);
    for _ in 0..inst_count {
        let s_count = 1 + rng.next_usize(2);
        let mut samples = Vec::with_capacity(s_count);
        for _ in 0..s_count {
            samples.push(gen_snapshot_sample(rng)?);
        }
        let keymap: [u8; KEYMAP_NOTES] =
            std::array::from_fn(|n| if s_count > 1 && n >= 48 { 1 } else { 0 });
        let inst = with_instrument_parts(&instrument_of(samples)?, |p| p.keymap = keymap)?;
        instruments.push(inst);
    }
    let rules = match rng.next_bounded(5) {
        0 => fast_tracker_rules(FrequencyModel::Linear),
        1 => fast_tracker_rules(FrequencyModel::Period),
        2 => PlaybackRules::MULTITRACKER,
        3 => protracker_rules(),
        _ => scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: false,
            swaps_sample: true,
        }),
    };
    let speed = NonZeroU8::new(u8::try_from(1 + rng.next_bounded(6)).unwrap_or(1))
        .ok_or_else(|| String::from("speed"))?;
    let tempo = Tempo::new(f64::from(32 + rng.next_bounded(224))).map_err(|e| e.to_string())?;
    let base = song_of(channels, patterns, orders, instruments)?;
    with_module_parts(&base, |p| {
        p.rules = rules;
        p.default_speed = speed;
        p.default_tempo = tempo;
    })
}

#[test]
fn song_pass_timeline_snapshot_seeks_match_unindexed() -> Result<(), String> {
    let mut rng = XorShift32::new(SONG_SEED);
    let rates: [f64; 3] = [8_000.0, 22_050.0, 48_000.0];
    let step_400 = SnapshotInterval::from_f64(400.0).map_err(|e| e.to_string())?;
    let mut snapshots_used = 0_usize;

    for run in 0..200 {
        let module = gen_snapshot_song(&mut rng)?;
        let sample_rate = rates
            .get(rng.next_usize(rates.len()))
            .copied()
            .unwrap_or(RATE_48K);
        let mode = if rng.next_bool() {
            PlaybackMode::Pass
        } else {
            PlaybackMode::Loop
        };
        let mutes = [rng.next_bool(), rng.next_bool(), rng.next_bool()];
        let pre_frames = rng.next_usize(1_025);
        let fraction = rng_unit_f64(&mut rng) * 1.25;
        let channels = module.channels();
        let song = Song::from_module(Arc::new(module));

        let pass_indexed = song.measure_pass_with_interval(sample_rate, step_400);
        let pass_unindexed = song.measure_pass_with_interval(sample_rate, SnapshotInterval::None);
        let target = round_half_up(fraction * u64_to_f64(pass_indexed.frames().max(800)));
        if pass_indexed
            .snapshot_frames()
            .first()
            .is_some_and(|&first_snap| target >= first_snap)
        {
            snapshots_used += 1;
        }

        let mut indexed = song.engine(sample_rate, mode, Some(&pass_indexed));
        let mut unindexed = song.engine(sample_rate, mode, Some(&pass_unindexed));
        for (ch, &muted) in mutes.iter().enumerate() {
            indexed.set_muted(ch, muted);
            unindexed.set_muted(ch, muted);
        }
        if pre_frames > 0 {
            play_discard(&mut indexed, pre_frames)?;
            play_discard(&mut unindexed, pre_frames)?;
        }
        indexed.seek_frame(target);
        unindexed.seek_frame(target);
        assert_view_bit_eq(
            &view_of(&indexed, channels),
            &view_of(&unindexed, channels),
            &format!("run {run} seek view"),
        );
        assert_eq!(
            render_stereo_bits(&mut indexed, 128)?,
            render_stereo_bits(&mut unindexed, 128)?,
            "run {run} first 128 frames"
        );

        let toggled = !mutes.first().copied().unwrap_or(false);
        indexed.set_muted(0, toggled);
        unindexed.set_muted(0, toggled);
        assert_eq!(
            render_stereo_bits(&mut indexed, 128)?,
            render_stereo_bits(&mut unindexed, 128)?,
            "run {run} after mute toggle"
        );
        assert_view_bit_eq(
            &view_of(&indexed, channels),
            &view_of(&unindexed, channels),
            &format!("run {run} post-toggle view"),
        );
    }
    assert!(
        snapshots_used > 100,
        "expected > 100 snapshot-restored runs, got {snapshots_used}"
    );

    let positive_sample = sample_of(&[0.5_f32; 64], LoopKind::Forward, 0, 64)?;
    let vol16 = SampleVolume::new(16.0).map_err(|e| e.to_string())?;
    let negative_sample = with_sample_parts(
        &sample_of(&[-0.75_f32; 64], LoopKind::Forward, 0, 64)?,
        |p| p.volume = vol16,
    )?;
    let speed1 = NonZeroU8::new(1).ok_or_else(|| String::from("speed 1"))?;
    let swap_base = song_of(
        1,
        vec![pattern_of(
            6,
            1,
            &[
                (0, 0, C4, 1, 0, 0, 0),
                (1, 0, 0, 2, 0, 0, 0),
                (2, 0, C4 + 2, 2, 0, Effect::TonePorta.as_u8(), 0x10),
            ],
        )?],
        vec![0],
        vec![
            instrument_of(vec![positive_sample])?,
            instrument_of(vec![negative_sample])?,
        ],
    )?;
    let swap_module = with_module_parts(&swap_base, |p| p.default_speed = speed1)?;
    let swap_ch = swap_module.channels();
    let swap_song = Song::from_module(Arc::new(swap_module));
    let tick_interval =
        SnapshotInterval::from_f64(usize_to_f64(TICK_FRAMES_125)).map_err(|e| e.to_string())?;
    let swap_pass = swap_song.measure_pass_with_interval(RATE_48K, tick_interval);
    let swap_unindexed_pass =
        swap_song.measure_pass_with_interval(RATE_48K, SnapshotInterval::None);
    assert!(
        swap_pass.snapshot_frames().len() >= 3,
        "premise: snapshots crossed instrument-only and tone-porta rows"
    );

    let mut swap_indexed = swap_song.engine(RATE_48K, PlaybackMode::Pass, Some(&swap_pass));
    let mut swap_unindexed =
        swap_song.engine(RATE_48K, PlaybackMode::Pass, Some(&swap_unindexed_pass));
    let mut muted_indexed = swap_song.engine(RATE_48K, PlaybackMode::Pass, Some(&swap_pass));
    let swap_target = usize_to_f64(3 * TICK_FRAMES_125 + 100);
    swap_indexed.seek_frame(swap_target);
    swap_unindexed.seek_frame(swap_target);
    assert_eq!(
        channel_in(&view_of(&swap_indexed, swap_ch), 0)?.instrument,
        NonZeroU8::new(2)
    );
    assert_view_bit_eq(
        &view_of(&swap_indexed, swap_ch),
        &view_of(&swap_unindexed, swap_ch),
        "swap view",
    );
    let swap_pcm = render_in_blocks(&mut swap_indexed, 256, 256)?;
    let first_sample = swap_pcm.left.first().copied().unwrap_or(0.0);
    assert!(
        first_sample > 0.0,
        "expected sample from instrument 1 (+0.5), got {first_sample}"
    );
    let expected_pcm = render_in_blocks(&mut swap_unindexed, 256, 256)?;
    assert_same_stereo(&swap_pcm, &expected_pcm, "swap pcm");

    muted_indexed.set_muted(0, true);
    muted_indexed.seek_frame(usize_to_f64(3 * TICK_FRAMES_125));
    let (muted_l, muted_r) = render_stereo_bits(&mut muted_indexed, 256)?;
    assert!(
        muted_l.iter().all(|&b| b == 0) && muted_r.iter().all(|&b| b == 0),
        "muted snapshot leaked gain"
    );

    let long_left: Vec<f32> = (0..70_000_usize)
        .map(|i| f64_to_f32(((2.0 * PI * usize_to_f64(i)) / 29.0).sin() * 0.6))
        .collect();
    let long_right: Vec<f32> = (0..70_000_usize)
        .map(|i| f64_to_f32(((2.0 * PI * usize_to_f64(i)) / 31.0).cos() * 0.6))
        .collect();
    let stereo_sample = with_sample_parts(
        &sample_of(&long_left, LoopKind::Forward, 66_000, 3_000)?,
        |p| p.right_data = Some(long_right.into_boxed_slice()),
    )?;
    let opl_sample = Sample::new(SampleParts {
        name: Box::from("opl"),
        data: Box::new([]),
        right_data: None,
        opl: Some(OPL_PATCH),
        loop_: SampleLoop::None,
        volume: SampleVolume::new(64.0).map_err(|e| e.to_string())?,
        panning: None,
        tuning: Tuning::MiddleC {
            rate: MiddleCRate::new(8_363.0).map_err(|e| e.to_string())?,
        },
    })
    .map_err(|e| e.to_string())?;

    let speed3 = NonZeroU8::new(3).ok_or_else(|| String::from("speed 3"))?;
    let speed4 = NonZeroU8::new(4).ok_or_else(|| String::from("speed 4"))?;
    let tempo125 = Tempo::new(125.0).map_err(|e| e.to_string())?;

    let ft2_base = song_of(
        2,
        vec![
            pattern_of(
                4,
                2,
                &[
                    (0, 0, C4, 1, 0, Effect::Extended.as_u8(), 0x60),
                    (1, 0, C4 + 2, 1, 0, Effect::Extended.as_u8(), 0x60),
                    (1, 1, C4 + 7, 1, 0, Effect::MultiRetrig.as_u8(), 0x62),
                    (2, 0, 0, 0, 0, Effect::Extended.as_u8(), 0x61),
                    (2, 1, 0, 0, 0, Effect::Tremor.as_u8(), 0x12),
                    (3, 1, 0, 0, 0, Effect::MultiRetrig.as_u8(), 0x02),
                ],
            )?,
            pattern_of(
                4,
                2,
                &[
                    (0, 0, C4 + 12, 1, 0, 0, 0),
                    (1, 1, 0, 0, 0, Effect::Tremor.as_u8(), 0x12),
                    (2, 1, 0, 0, 0, Effect::MultiRetrig.as_u8(), 0x02),
                ],
            )?,
        ],
        vec![0, 1],
        vec![instrument_of(vec![stereo_sample.clone()])?],
    )?;
    let ft2_stateful = with_module_parts(&ft2_base, |p| {
        p.rules = fast_tracker_rules(FrequencyModel::Linear);
        p.default_speed = speed3;
        p.default_tempo = tempo125;
    })?;

    let ext_base = song_of(
        3,
        vec![pattern_of(
            6,
            3,
            &[
                (
                    0,
                    0,
                    C4,
                    1,
                    PAN64_FIRST + 16,
                    Effect::ExtendedSt3.as_u8(),
                    0xa1,
                ),
                (0, 1, C4, 2, 0, Effect::Extended.as_u8(), 0x58),
                (0, 2, C4, 3, 0, 0, 0),
                (1, 0, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0x9f),
                (1, 1, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0x63),
                (2, 1, C4 + 4, 2, 0, 0, 0),
                (3, 0, 0, 0, 0, Effect::ExitLoop.as_u8(), 0),
                (3, 2, KEY_OFF_NOTE, 0, 0, 0, 0),
                (4, 0, C4 + 5, 1, 0, Effect::SampleOffset.as_u8(), 0x02),
            ],
        )?],
        vec![0],
        vec![
            instrument_of(vec![stereo_sample])?,
            instrument_of(vec![sample_of(&tone(64), LoopKind::Forward, 0, 64)?])?,
            instrument_of(vec![opl_sample])?,
        ],
    )?;
    let ext_stateful = with_module_parts(&ext_base, |p| {
        p.rules = scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: false,
            swaps_sample: true,
        });
        p.default_speed = speed4;
        p.default_tempo = tempo125;
    })?;

    for stateful in [ft2_stateful, ext_stateful] {
        let ch = stateful.channels();
        let stateful_song = Song::from_module(Arc::new(stateful));
        let warm_pass = stateful_song.measure_pass_with_interval(RATE_48K, tick_interval);
        let cold_pass = stateful_song.measure_pass_with_interval(RATE_48K, SnapshotInterval::None);
        assert!(warm_pass.snapshot_frames().len() >= 4);
        let end_minus_2 = u64_to_f64(warm_pass.frames().saturating_sub(2 * 960));
        for target in [
            usize_to_f64(2 * TICK_FRAMES_125 + 137),
            usize_to_f64(5 * TICK_FRAMES_125 + 411),
            end_minus_2,
        ] {
            let mut warm = stateful_song.engine(RATE_48K, PlaybackMode::Pass, Some(&warm_pass));
            let mut cold = stateful_song.engine(RATE_48K, PlaybackMode::Pass, Some(&cold_pass));
            warm.seek_frame(target);
            cold.seek_frame(target);
            assert_view_bit_eq(&view_of(&warm, ch), &view_of(&cold, ch), "stateful view");
            assert_eq!(
                render_stereo_bits(&mut warm, 512)?,
                render_stereo_bits(&mut cold, 512)?,
                "stateful audio at {target}"
            );
        }
    }

    let unit_loop_sample = Sample::new(SampleParts {
        name: Box::from("unit"),
        data: vec![1.0_f32; 2_048].into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: sample_loop(LoopKind::Forward, 0, 2_048)?,
        volume: SampleVolume::new(64.0).map_err(|e| e.to_string())?,
        panning: Some(128),
        tuning: Tuning::MiddleC {
            rate: MiddleCRate::new(RATE_48K).map_err(|e| e.to_string())?,
        },
    })
    .map_err(|e| e.to_string())?;
    let sub_ulp_base = song_of(
        1,
        vec![pattern_of(
            4,
            1,
            &[(0, 0, C4, 1, 0, Effect::ExtendedSt3.as_u8(), 0x9f)],
        )?],
        vec![0],
        vec![instrument_of(vec![unit_loop_sample])?],
    )?;
    let sub_ulp_module = with_module_parts(&sub_ulp_base, |p| {
        p.rules = scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: false,
            swaps_sample: true,
        });
        p.rules.periods = FrequencyModel::Linear;
    })?;
    let _ = compare_tails(
        &sub_ulp_module,
        RATE_48K,
        PlaybackMode::Pass,
        usize_to_f64(2 * TICK_FRAMES_125),
        512,
        true,
    )?;
    Ok(())
}

#[test]
fn song_ten_minute_32ch_seeks_fast_and_isolates_sample_rate() -> Result<(), String> {
    let cells: Vec<CellAt> = (0_u8..32)
        .map(|ch| (0, ch, C4 + (ch % 12), 1, 0, Effect::Vibrato.as_u8(), 0x42))
        .collect();
    let pattern = pattern_of(64, 32, &cells)?;
    let orders = vec![0_u8; 80];
    let voice = instrument_of(vec![sample_of(&tone(256), LoopKind::Forward, 0, 256)?])?;
    let ten_min = song_of(32, vec![pattern], orders, vec![voice])?;
    let channels = ten_min.channels();
    let song = Song::from_module(Arc::new(ten_min));

    let pass = song.measure_pass(RATE_48K);
    assert_f64_bits_eq(pass.seconds(), 614.4, "ten_min seconds");
    assert_eq!(pass.snapshot_frames().len(), 307);

    let mut engine = song.engine(RATE_48K, PlaybackMode::Pass, Some(&pass));
    for secs in [1.99, 2.05, 123.4, 307.2, 499.9, 613.9, 614.4] {
        engine.seek_frame(round_half_up(secs * RATE_48K));
        if secs < pass.seconds() {
            assert!(!engine.ended());
            assert!(engine.song_frame() > 0);
        } else {
            assert!(engine.ended());
        }
    }

    let other_rate = 44_100.0;
    let mut mismatched = song.engine(other_rate, PlaybackMode::Pass, Some(&pass));
    let mut fresh = song.engine(other_rate, PlaybackMode::Pass, None);
    mismatched.seek_frame(3.0 * other_rate);
    fresh.seek_frame(3.0 * other_rate);
    assert_view_bit_eq(
        &view_of(&mismatched, channels),
        &view_of(&fresh, channels),
        "44.1 kHz mismatched pass view",
    );
    let fresh_bits = render_stereo_bits(&mut fresh, 256)?;
    assert!(
        fresh_bits.0.iter().any(|&b| b != 0) || fresh_bits.1.iter().any(|&b| b != 0),
        "premise: 44.1 kHz seek slice is audible"
    );
    assert_eq!(
        render_stereo_bits(&mut mismatched, 256)?,
        fresh_bits,
        "44.1 kHz audio matches fresh"
    );
    Ok(())
}

#[test]
fn song_loop_mode_clamps_clock_to_pass_1_when_later_pass_slower() -> Result<(), String> {
    let p1 = [
        (2, 0, 0, 0, 0, Effect::SpeedTempo.as_u8(), 0x20),
        (3, 0, 0, 0, 0, Effect::Jump.as_u8(), 0x00),
    ];
    let module = rows_song(&[&[], &p1], 4, &[0, 1])?;
    let channels = module.channels();
    let song = Song::from_module(Arc::new(module));
    let pass = song.measure_pass(RATE_48K);
    let pass_unindexed = song.measure_pass_with_interval(RATE_48K, SnapshotInterval::None);
    assert_f64_bits_eq(pass.seconds(), 13_260.0 / RATE_48K, "pass 1 seconds");

    for pass_opt in [None, Some(&pass_unindexed), Some(&pass)] {
        for advance_by_tick in [false, true] {
            let mut engine = song.engine(RATE_48K, PlaybackMode::Loop, pass_opt);
            let mut saw_ceiling = false;
            let mut wrapped_after_ceiling = false;
            let steps = if advance_by_tick { 24 } else { 80 };
            for step in 0..steps {
                if advance_by_tick {
                    let _ = engine.advance_tick();
                } else {
                    play_discard(&mut engine, TICK_FRAMES_125)?;
                }
                let seconds = view_of(&engine, channels).seconds;
                assert!(
                    seconds >= 0.0 && seconds <= pass.seconds(),
                    "step {step}: {seconds} > {}",
                    pass.seconds()
                );
                if seconds.to_bits() == pass.seconds().to_bits() {
                    saw_ceiling = true;
                } else if saw_ceiling && seconds < pass.seconds() {
                    wrapped_after_ceiling = true;
                }
            }
            assert!(saw_ceiling, "pass 2 must reach pass-1 ceiling");
            assert!(
                wrapped_after_ceiling,
                "pass 3 must wrap clock back below ceiling"
            );
        }
    }

    let odd_base = rows_song(&[&[]], 4, &[0])?;
    let odd_restart = with_module_parts(&odd_base, |p| p.restart_order = 5)?;
    let odd_ch = odd_restart.channels();
    let odd_song = Song::from_module(Arc::new(odd_restart));
    let odd_pass = odd_song.measure_pass(RATE_48K);
    let odd_unindexed = odd_song.measure_pass_with_interval(RATE_48K, SnapshotInterval::None);
    for pass_opt in [None, Some(&odd_unindexed), Some(&odd_pass)] {
        let mut engine = odd_song.engine(RATE_48K, PlaybackMode::Loop, pass_opt);
        engine.seek_frame(100_000.0);
        assert!(view_of(&engine, odd_ch).seconds <= odd_pass.seconds());
        play_discard(&mut engine, 10_000)?;
        assert!(view_of(&engine, odd_ch).seconds <= odd_pass.seconds());
    }

    for pass_opt in [None, Some(&pass_unindexed), Some(&pass)] {
        let mut toggled = song.engine(RATE_48K, PlaybackMode::Loop, pass_opt);
        play_discard(&mut toggled, 28_000)?;
        assert_f64_bits_eq(
            view_of(&toggled, channels).seconds,
            pass.seconds(),
            "at ceiling before mode toggle",
        );
        toggled.set_mode(PlaybackMode::Pass);
        play_discard(&mut toggled, 5_000)?;
        toggled.set_mode(PlaybackMode::Loop);
        assert!(view_of(&toggled, channels).seconds <= pass.seconds());
    }

    let fast_p0 = [(0, 0, 0, 0, 0, Effect::SpeedTempo.as_u8(), 0xff)];
    let fast_mod = rows_song(&[&fast_p0, &[]], 4, &[0, 1])?;
    let fast_ch = fast_mod.channels();
    let fast_song = Song::from_module(Arc::new(fast_mod));
    let fast_pass = fast_song.measure_pass(RATE_48K);
    let mut sought_pass = fast_song.engine(RATE_48K, PlaybackMode::Pass, None);
    sought_pass.seek(1, 0);
    play_discard(&mut sought_pass, 4 * TICK_FRAMES_125)?;
    sought_pass.set_mode(PlaybackMode::Loop);
    assert!(view_of(&sought_pass, fast_ch).seconds <= fast_pass.seconds());
    Ok(())
}

fn looping_pass_module() -> Result<Module, String> {
    let raw_cells: [u8; 30] = [
        0, 0, 0, 14, 0, 0, 0, 0, 14, 0x61, 1, 0, 0, 14, 0, 1, 0, 0, 14, 0x61, 1, 0, 0, 14, 0, 97,
        0, 0, 14, 0,
    ];
    let pat = Pattern::new(
        PatternRows::new(3).map_err(|e| e.to_string())?,
        ChannelCount::new(2).map_err(|e| e.to_string())?,
        Box::new(raw_cells),
    )
    .map_err(|e| e.to_string())?;
    let speed1 = NonZeroU8::new(1).ok_or_else(|| String::from("speed 1"))?;
    let tempo125 = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let base = song_of(2, vec![pat], vec![0], vec![empty_xm_instrument("")?])?;
    with_module_parts(&base, |p| {
        p.default_speed = speed1;
        p.default_tempo = tempo125;
    })
}

fn end_frame(engine: &mut Engine, frames: usize) -> Result<Option<usize>, String> {
    let mut left = [0.0_f32; 1];
    let mut right = [0.0_f32; 1];
    for frame in 0..frames {
        engine
            .render(&mut left, &mut right, 1, 0)
            .map_err(|e| format!("render frame {frame}: {e}"))?;
        if engine.ended() {
            return Ok(Some(frame));
        }
    }
    Ok(None)
}

#[test]
fn song_pass_seek_outside_pass_ends_when_leaving_list() -> Result<(), String> {
    let module = looping_pass_module()?;
    let song = Song::from_module(Arc::new(module));
    let pass = song.measure_pass(8_000.0);
    assert_eq!(pass.to_song_timeline().order_starts().len(), 1);
    let mut engine = song.engine(8_000.0, PlaybackMode::Pass, Some(&pass));
    engine.seek(0, 2);
    assert_eq!(
        end_frame(&mut engine, 2 * 160)?,
        Some(160),
        "ends after row 2"
    );
    Ok(())
}

#[test]
fn song_pass_seek_outside_pass_loops_to_restart_in_loop_mode() -> Result<(), String> {
    let module = looping_pass_module()?;
    let channels = module.channels();
    let song = Song::from_module(Arc::new(module));
    let pass = song.measure_pass(8_000.0);
    let mut engine = song.engine(8_000.0, PlaybackMode::Loop, Some(&pass));
    engine.seek(0, 2);
    assert_eq!(end_frame(&mut engine, 160 + 1)?, None);
    let view = view_of(&engine, channels);
    assert_eq!((view.order, view.row), (0, 0));
    Ok(())
}

#[test]
fn song_pass_unseeked_looping_song_reaches_one_hour_limit() -> Result<(), String> {
    let module = looping_pass_module()?;
    let song = Song::from_module(Arc::new(module));
    let pass = song.measure_pass(8_000.0);
    let tl = pass.to_song_timeline();
    assert_f64_bits_eq(tl.seconds(), 3_600.0, "1 hour limit");
    assert_opt_f64_slice_bits_eq(tl.order_starts(), &[Some(0.0)], "order_starts");
    let mut engine = song.engine(8_000.0, PlaybackMode::Pass, Some(&pass));
    assert_eq!(end_frame(&mut engine, 40 * 160)?, None);
    Ok(())
}

#[test]
fn song_pass_dxx_break_before_end_code_leaves_list() -> Result<(), String> {
    let patterns = [
        pattern_of(64, 1, &[(63, 0, 0, 0, 0, Effect::Jump.as_u8(), 1)])?,
        pattern_of(
            64,
            1,
            &[
                (10, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
                (63, 0, 0, 0, 0, Effect::Jump.as_u8(), 3),
            ],
        )?,
        pattern_of(64, 1, &[])?,
    ];
    let bytes = s3m_file_of(&patterns, &[0, 1, END, 2])?;
    let song = Song::open(&bytes).map_err(|e| format!("refused: {e:?}"))?;
    assert_eq!(song.module().orders(), &[0, 1, 2]);
    assert_eq!(song.module().sequence_ends(), &[1]);
    assert_f64_bits_eq(song.measure_pass(RATE_48K).seconds(), 9.0, "75 rows = 9s");
    Ok(())
}

fn stereo_songs() -> Vec<&'static str> {
    let mut list: Vec<&'static str> = Vec::with_capacity(9);
    list.extend_from_slice(&SHOWCASE_XM);
    list.push("showcase-stereo.s3m");
    list.extend_from_slice(&CRAFTED_SONGS);
    list.push(OPL_SONG);
    list
}

fn rendered_at(module: &Module, percent: Option<f64>, frames: usize) -> Result<StereoPcm, String> {
    let song = Song::from_module(Arc::new(module.clone()));
    let mut engine = song.engine(RATE_48K, PlaybackMode::Pass, None);
    if let Some(p) = percent {
        engine
            .set_stereo_separation(p)
            .map_err(|err| format!("set_stereo_separation({p}): {err}"))?;
    }
    render_in_blocks(&mut engine, frames, BLOCK)
}

fn differing_frames(pcm: &StereoPcm) -> usize {
    pcm.left
        .iter()
        .zip(pcm.right.iter())
        .filter(|&(&l, &r)| f32_canonical_bits(l) != f32_canonical_bits(r))
        .count()
}

fn stereo_width(pcm: &StereoPcm) -> f64 {
    pcm.left
        .iter()
        .zip(pcm.right.iter())
        .map(|(&l, &r)| (f64::from(l) - f64::from(r)).abs())
        .sum()
}

#[test]
fn stereo_range_constants() -> Result<(), String> {
    assert_f64_bits_eq(STEREO_SEPARATION_LEAST, 0.0, "least");
    assert_f64_bits_eq(STEREO_SEPARATION_NEUTRAL, 100.0, "neutral");
    assert_f64_bits_eq(STEREO_SEPARATION_MOST, 200.0, "most");
    Ok(())
}

#[test]
fn stereo_clamping_and_nan_refusal() -> Result<(), String> {
    let (song, _) = open_named_song("showcase-stereo.s3m")?;
    for (given, taken) in [
        (-1.0_f64, 0.0_f64),
        (f64::NEG_INFINITY, 0.0),
        (0.0, 0.0),
        (37.5, 37.5),
        (200.0, 200.0),
        (201.0, 200.0),
        (f64::INFINITY, 200.0),
    ] {
        let mut engine = song.engine(RATE_48K, PlaybackMode::Pass, None);
        engine
            .set_stereo_separation(given)
            .map_err(|e| format!("{given}: {e}"))?;
        assert_f64_bits_eq(engine.stereo_separation(), taken, &format!("given {given}"));
    }

    let mut engine = song.engine(RATE_48K, PlaybackMode::Pass, None);
    engine
        .set_stereo_separation(50.0)
        .map_err(|e| e.to_string())?;
    assert_eq!(
        engine.set_stereo_separation(f64::NAN),
        Err(StereoSeparationError::NotANumber)
    );
    assert_f64_bits_eq(
        engine.stereo_separation(),
        50.0,
        "refused NaN leaves setting unchanged",
    );

    let default_engine = song.engine(RATE_48K, PlaybackMode::Pass, None);
    assert_f64_bits_eq(
        default_engine.stereo_separation(),
        STEREO_SEPARATION_NEUTRAL,
        "default is 100",
    );
    Ok(())
}

#[test]
fn stereo_default_equals_100_bit_for_bit() -> Result<(), String> {
    for name in stereo_songs() {
        let (_, module) = open_named_song(name)?;
        let never = rendered_at(&module, None, 60 * RATE_48K_USIZE)?;
        let told = rendered_at(&module, Some(100.0), 60 * RATE_48K_USIZE)?;
        assert!(
            differing_frames(&never) > 0,
            "{name}: premise, its sides differ"
        );
        assert_eq!(first_stereo_diff(&never, &told), None, "{name}");
    }
    Ok(())
}

#[test]
fn stereo_at_0_sides_are_identical() -> Result<(), String> {
    for name in stereo_songs() {
        let (_, module) = open_named_song(name)?;
        assert!(
            differing_frames(&rendered_at(&module, Some(100.0), 20 * RATE_48K_USIZE)?) > 0,
            "{name}: premise sides differ at 100"
        );
        let at0 = rendered_at(&module, Some(0.0), 20 * RATE_48K_USIZE)?;
        assert_eq!(differing_frames(&at0), 0, "{name}");
        assert!(
            at0.left.iter().any(|&s| f32_canonical_bits(s) != 0),
            "{name}: at 0 it sounds"
        );
    }
    Ok(())
}

#[test]
fn stereo_opl_song_at_0_has_identical_sides_and_sounds() -> Result<(), String> {
    let (_, module) = open_named_song(OPL_SONG)?;
    assert!(is_opl_only(&module), "every sample is an AdLib voice");
    let at100 = rendered_at(&module, Some(100.0), 30 * RATE_48K_USIZE)?;
    let at0 = rendered_at(&module, Some(0.0), 30 * RATE_48K_USIZE)?;
    assert!(
        differing_frames(&at100) > 0,
        "premise: at 100 its sides differ"
    );
    assert_f64_bits_eq(stereo_width(&at0), 0.0, "at 0 sides are one");
    assert!(
        at0.left.iter().any(|&s| f32_canonical_bits(s) != 0),
        "at 0 it sounds"
    );
    Ok(())
}

#[test]
fn stereo_wider_is_wider_50_100_150() -> Result<(), String> {
    for name in stereo_songs() {
        let (_, module) = open_named_song(name)?;
        let narrow = stereo_width(&rendered_at(&module, Some(50.0), 20 * RATE_48K_USIZE)?);
        let mixed = stereo_width(&rendered_at(&module, Some(100.0), 20 * RATE_48K_USIZE)?);
        let wide = stereo_width(&rendered_at(&module, Some(150.0), 20 * RATE_48K_USIZE)?);
        assert!(mixed > 0.0, "{name}: premise sides differ");
        assert!(
            narrow < mixed && mixed < wide,
            "{name}: {narrow} < {mixed} < {wide}"
        );
    }
    Ok(())
}

#[test]
fn stereo_change_bites_immediately_and_only_forward() -> Result<(), String> {
    let (_, module) = open_named_song("showcase-stereo.s3m")?;
    let total = 5 * RATE_48K_USIZE;
    for (before, after, cut) in [
        (100.0_f64, 30.0_f64, 12_345_usize),
        (30.0, 100.0, 50_000),
        (180.0, 0.0, 777),
        (0.0, 200.0, 96_000),
    ] {
        let song = Song::from_module(Arc::new(module.clone()));
        let mut changed = song.engine(RATE_48K, PlaybackMode::Pass, None);
        changed
            .set_stereo_separation(before)
            .map_err(|e| e.to_string())?;
        let mut left = vec![0.0_f32; total];
        let mut right = vec![0.0_f32; total];
        changed
            .render(&mut left, &mut right, cut, 0)
            .map_err(|e| e.to_string())?;
        changed
            .set_stereo_separation(after)
            .map_err(|e| e.to_string())?;
        changed
            .render(&mut left, &mut right, total - cut, cut)
            .map_err(|e| e.to_string())?;

        let old = rendered_at(&module, Some(before), total)?;
        let fresh = rendered_at(&module, Some(after), total)?;
        let diff_at = first_stereo_diff(&old, &fresh)
            .ok_or_else(|| format!("{before} -> {after}: old and fresh did not differ"))?;
        assert!(
            diff_at < cut,
            "{before} -> {after}: premise settings differ before cut ({diff_at} < {cut})"
        );
        let prefix_actual = StereoPcm {
            left: left.get(..cut).unwrap_or(&[]).to_vec(),
            right: right.get(..cut).unwrap_or(&[]).to_vec(),
        };
        let prefix_old = StereoPcm {
            left: old.left.get(..cut).unwrap_or(&[]).to_vec(),
            right: old.right.get(..cut).unwrap_or(&[]).to_vec(),
        };
        assert_eq!(
            first_stereo_diff(&prefix_actual, &prefix_old),
            None,
            "{before} -> {after}: before frame {cut}"
        );
        let suffix_actual = StereoPcm {
            left: left.get(cut..total).unwrap_or(&[]).to_vec(),
            right: right.get(cut..total).unwrap_or(&[]).to_vec(),
        };
        let suffix_fresh = StereoPcm {
            left: fresh.left.get(cut..total).unwrap_or(&[]).to_vec(),
            right: fresh.right.get(cut..total).unwrap_or(&[]).to_vec(),
        };
        assert_eq!(
            first_stereo_diff(&suffix_actual, &suffix_fresh),
            None,
            "{before} -> {after}: from frame {cut}"
        );
    }
    Ok(())
}

#[test]
fn stereo_seek_preserves_setting_with_or_without_snapshots() -> Result<(), String> {
    for name in ["showcase-stereo.s3m", "showcase-lead.xm", "crafted.mod"] {
        let (song, module) = open_named_song(name)?;
        let channels = module.channels();
        let pass = song.measure_pass(RATE_48K);
        assert!(
            pass.snapshot_frames().len() > 1,
            "{name}: premise pass with snapshots"
        );
        let target = round_half_up(u64_to_f64(pass.frames()) * 0.6);
        for percent in [0.0_f64, 60.0, 175.0] {
            let mut from_snapshot = song.engine(RATE_48K, PlaybackMode::Pass, Some(&pass));
            let mut from_none = song.engine(RATE_48K, PlaybackMode::Pass, None);
            let mut at_neutral = song.engine(RATE_48K, PlaybackMode::Pass, Some(&pass));
            from_snapshot
                .set_stereo_separation(percent)
                .map_err(|e| e.to_string())?;
            from_none
                .set_stereo_separation(percent)
                .map_err(|e| e.to_string())?;
            from_snapshot.seek_frame(target);
            from_none.seek_frame(target);
            at_neutral.seek_frame(target);

            assert_view_bit_eq(
                &view_of(&from_snapshot, channels),
                &view_of(&from_none, channels),
                &format!("{name} at {percent}%: state after seek"),
            );
            assert_f64_bits_eq(
                from_snapshot.stereo_separation(),
                percent,
                &format!("{name} at {percent}%: setting stands"),
            );
            let a = render_in_blocks(&mut from_snapshot, 2 * RATE_48K_USIZE, BLOCK)?;
            let b = render_in_blocks(&mut from_none, 2 * RATE_48K_USIZE, BLOCK)?;
            let c = render_in_blocks(&mut at_neutral, 2 * RATE_48K_USIZE, BLOCK)?;
            assert_eq!(
                first_stereo_diff(&a, &b),
                None,
                "{name} at {percent}%: frames after seek"
            );
            assert_ne!(
                first_stereo_diff(&a, &c),
                None,
                "{name} at {percent}%: differs from neutral 100"
            );

            from_none.seek(1, 0);
            assert_f64_bits_eq(from_none.stereo_separation(), percent, "after seek by row");
            from_none.seek_frame(0.0);
            assert_f64_bits_eq(
                from_none.stereo_separation(),
                percent,
                "after seek to start",
            );
        }
    }
    Ok(())
}

#[test]
fn stereo_render_mono_invariant_to_separation() -> Result<(), String> {
    let frames = 10 * RATE_48K_USIZE;
    for name in ["showcase-stereo.s3m", "crafted.mtm", OPL_SONG] {
        let (_, module) = open_named_song(name)?;
        assert!(
            first_stereo_diff(
                &rendered_at(&module, Some(0.0), frames)?,
                &rendered_at(&module, Some(100.0), frames)?
            )
            .is_some(),
            "{name}: premise in stereo 0 and 100 differ"
        );
        let render_mono_at = |percent: f64| -> Result<Vec<f32>, String> {
            let song = Song::from_module(Arc::new(module.clone()));
            let mut engine = song.engine(RATE_48K, PlaybackMode::Pass, None);
            engine
                .set_stereo_separation(percent)
                .map_err(|e| e.to_string())?;
            let mut out = vec![0.0_f32; frames];
            let mut offset = 0_usize;
            while offset < frames {
                let count = BLOCK.min(frames - offset);
                engine
                    .render_mono(&mut out, count, offset)
                    .map_err(|e| e.to_string())?;
                offset += count;
            }
            Ok(out)
        };
        let neutral = render_mono_at(100.0)?;
        for percent in [0.0_f64, 50.0, 150.0, 200.0] {
            let actual = render_mono_at(percent)?;
            assert_same_samples(&actual, &neutral, &format!("{name} mono at {percent}%"));
        }
    }
    Ok(())
}

const TEXT_DOS: &str = "Käräkärä ½ ▄▀█ ╔═╗ αß";
const TEXT_WINDOWS: &str = "“Brät” – €";
const TEXT_AMIGA: &str = "Amiga ÿé ▒ –";

fn take_chars(s: &str, count: usize) -> String {
    s.chars().take(count).collect()
}

fn text_tone_32() -> Vec<f32> {
    (0..32_usize)
        .map(|frame| {
            let v = round_i32(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            if v == 0 {
                0.0_f32
            } else {
                f64_to_f32(f64::from(v) / 128.0)
            }
        })
        .collect()
}

fn saved_by_openmpt(
    bytes: &[u8],
    version_at: usize,
    title_here: &str,
    name_here: &str,
) -> Result<Vec<u8>, String> {
    let mut copy = bytes.to_vec();
    let ver_slot = copy
        .get_mut(version_at..version_at + 2)
        .ok_or_else(|| format!("version_at {version_at} out of bounds"))?;
    ver_slot.copy_from_slice(&[0x30, 0x51]);
    let encoded = encode_text(
        TEXT_WINDOWS,
        TEXT_WINDOWS.chars().count(),
        Charset::Windows1252,
    );
    for stand_in in [title_here, name_here] {
        let needle = stand_in.as_bytes();
        let pos = copy
            .windows(needle.len())
            .position(|window| window == needle)
            .ok_or_else(|| format!("stand-in '{stand_in}' not laid out"))?;
        let slot = copy
            .get_mut(pos..pos + needle.len())
            .ok_or_else(|| String::from("stand-in patch out of bounds"))?;
        slot.copy_from_slice(&encoded);
    }
    Ok(copy)
}

fn ffprobe_tags(bytes: &[u8]) -> Result<(String, Vec<String>), String> {
    let dir = TempDir::new("lighttracker-text-")?;
    let file = dir.path().join("module");
    fs::write(&file, bytes).map_err(|err| format!("write temp module: {err}"))?;
    let probed = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format_tags", "-of", "json"])
        .arg(&file)
        .output()
        .map_err(|err| format!("ffprobe did not start: {err}"))?;
    let stderr = String::from_utf8_lossy(&probed.stderr);
    if !probed.status.success() || !stderr.is_empty() {
        return Err(format!(
            "ffprobe exited {:?}: {stderr}",
            probed.status.code()
        ));
    }
    let parsed: serde_json::Value = serde_json::from_slice(&probed.stdout)
        .map_err(|err| format!("ffprobe json error: {err}"))?;
    let tags = parsed.get("format").and_then(|f| f.get("tags"));
    let title = tags
        .and_then(|t| t.get("title"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim_end()
        .to_owned();
    let comment = tags
        .and_then(|t| t.get("comment"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .split('\n')
        .map(|line| line.trim_end().to_owned())
        .collect();
    Ok((title, comment))
}

#[derive(Debug)]
struct WrittenTextSong {
    format: ModuleFormat,
    bytes: Vec<u8>,
    title: String,
    name: Option<String>,
}

#[test]
fn text_it_message_cp437_matches_libopenmpt() -> Result<(), String> {
    let tone = text_tone_32();
    let message = vec![
        String::from(TEXT_DOS),
        String::from("╔═══╗ ½ ░▒▓"),
        String::from("Tulevaisuuden ryhmä"),
    ];
    let bytes = write_it(&ItSong {
        speed: 6,
        tempo: 125,
        orders: vec![0, 255],
        patterns: vec![ItPattern {
            rows: 8,
            cells: vec![vec![Some(ItCell {
                note: Some(60),
                instrument: Some(1),
                ..ItCell::default()
            })]],
        }],
        samples: vec![ItSample {
            frames: tone,
            bits: ItBits::Eight,
            c5_speed: 8_363,
            volume: 64,
            ..ItSample::default()
        }],
        message: Some(message.clone()),
        ..ItSong::default()
    });
    let song =
        Song::open_format(ModuleFormat::It, &bytes).map_err(|err| format!("refused: {err:?}"))?;
    let ours: Vec<String> = song
        .module()
        .message()
        .unwrap_or(&[])
        .iter()
        .map(|line| String::from(line.as_ref()))
        .collect();
    assert_eq!(ours, message);
    let (_, comment) = ffprobe_tags(&bytes)?;
    assert_eq!(comment.get(..message.len()), Some(ours.as_slice()));
    Ok(())
}

#[test]
fn text_all_formats_read_in_tracker_charset_matching_libopenmpt() -> Result<(), String> {
    let tone = text_tone_32();
    let win_chars = TEXT_WINDOWS.chars().count();
    let title_here = "T".repeat(win_chars);
    let name_here = "N".repeat(win_chars);
    let break_at = |row: u16| -> CellAt { (row, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0) };
    let mid_c = f64::from(MIDDLE_C_RATE);

    let make_s3m = |title: &str, name: &str| -> Result<Vec<u8>, String> {
        let base = s3m_song_of(S3mSong {
            patterns: vec![pattern_of(64, 1, &[(0, 0, 0x40, 1, 0, 0, 0), break_at(7)])?],
            orders: vec![0],
            instruments: vec![s3m_instrument_of(name, &tone, true, mid_c)?],
            pans: vec![0.0],
            speed: 6,
            tempo: 125.0,
        })?;
        let module = with_module_parts(&base, |p| {
            p.title = Box::from(title);
            p.tracker = Box::from(S3M_TRACKERS.shared);
        })?;
        write_s3m(&module)
    };

    let make_it = |title: &str, name: &str| -> Vec<u8> {
        write_it(&ItSong {
            title: Some(String::from(title)),
            speed: 6,
            tempo: 125,
            orders: vec![0, 255],
            patterns: vec![ItPattern {
                rows: 8,
                cells: vec![vec![Some(ItCell {
                    note: Some(60),
                    instrument: Some(1),
                    ..ItCell::default()
                })]],
            }],
            samples: vec![ItSample {
                name: Some(String::from(name)),
                frames: tone.clone(),
                bits: ItBits::Eight,
                c5_speed: 8_363,
                volume: 64,
                loop_: Some(ItLoop {
                    start: 0,
                    end: 32,
                    ping_pong: false,
                }),
                ..ItSample::default()
            }],
            ..ItSong::default()
        })
    };

    let make_xm = |title: &str, name: &str, tracker: &str| -> Result<Vec<u8>, String> {
        let inst = with_instrument_parts(
            &instrument_of(vec![sample_of(&tone, LoopKind::Forward, 0, 32)?])?,
            |p| p.name = Box::from(name),
        )?;
        let base = song_of(
            1,
            vec![pattern_of(8, 1, &[(0, 0, 49, 1, 0, 0, 0)])?],
            vec![0],
            vec![inst],
        )?;
        let module = with_module_parts(&base, |p| {
            p.title = Box::from(title);
            p.tracker = Box::from(tracker);
        })?;
        write_xm(&module)
    };

    let dos20 = take_chars(TEXT_DOS, 20);
    let dos18 = take_chars(TEXT_DOS, 18);
    let dos12 = take_chars(TEXT_DOS, 12);

    let mtm_base = mtm_song_of(MtmSong {
        patterns: vec![pattern_of(64, 1, &[(0, 0, 49, 1, 0, 0, 0), break_at(7)])?],
        orders: vec![0],
        instruments: vec![mtm_instrument_of(TEXT_DOS, &tone, true, 0)?],
        pans: vec![3],
    })?;
    let mtm_mod = with_module_parts(&mtm_base, |p| p.title = Box::from(dos18.as_str()))?;

    let stm_base = stm_song_of(StmSong {
        patterns: vec![pattern_of(64, 4, &[(0, 0, 0x40, 1, 0, 0, 0), break_at(7)])?],
        orders: vec![0],
        instruments: vec![stm_instrument_of(&dos12, &tone, true, mid_c)?],
        tempo: 0x60,
        global_volume: 64,
    })?;
    let stm_mod = with_module_parts(&stm_base, |p| p.title = Box::from(dos18.as_str()))?;

    let ult_base = ult_song_of(UltSong {
        patterns: vec![pattern_of(64, 1, &[(0, 0, 49, 1, 0, 0, 0), break_at(7)])?],
        orders: vec![0],
        instruments: vec![ult_instrument_of(
            TEXT_DOS,
            &tone,
            LoopKind::Forward,
            mid_c,
        )?],
        pans: vec![3],
    })?;
    let ult_mod = with_module_parts(&ult_base, |p| p.title = Box::from(TEXT_DOS))?;

    let far_frames: Vec<i8> = tone
        .iter()
        .map(|&level| {
            let v = round_i32(f64::from(level) * 127.0);
            i8::try_from(v.clamp(i32::from(i8::MIN), i32::from(i8::MAX))).unwrap_or(0)
        })
        .collect();
    let six69_frames: Vec<u8> = tone
        .iter()
        .map(|&level| {
            let v = round_i32(f64::from(level) * 127.0) + 128;
            u8::try_from(v.clamp(0, 255)).unwrap_or(128)
        })
        .collect();

    let mod_base = mod_song_of(ModSong {
        patterns: vec![pattern_of(64, 4, &[(0, 0, 49, 1, 0, 0, 0), break_at(7)])?],
        orders: vec![0],
        instruments: vec![mod_instrument_of(TEXT_AMIGA, &tone, true, 0)?],
    })?;
    let mod_mod = with_module_parts(&mod_base, |p| p.title = Box::from(TEXT_AMIGA))?;

    let cases = [
        WrittenTextSong {
            format: ModuleFormat::Xm,
            bytes: make_xm(&dos20, TEXT_DOS, "FastTracker v2.00")?,
            title: dos20,
            name: Some(String::from(TEXT_DOS)),
        },
        WrittenTextSong {
            format: ModuleFormat::Xm,
            bytes: make_xm(TEXT_WINDOWS, TEXT_WINDOWS, "OpenMPT 1.28.00.00")?,
            title: String::from(TEXT_WINDOWS),
            name: Some(String::from(TEXT_WINDOWS)),
        },
        WrittenTextSong {
            format: ModuleFormat::S3m,
            bytes: make_s3m(TEXT_DOS, TEXT_DOS)?,
            title: String::from(TEXT_DOS),
            name: Some(String::from(TEXT_DOS)),
        },
        WrittenTextSong {
            format: ModuleFormat::S3m,
            bytes: saved_by_openmpt(
                &make_s3m(&title_here, &name_here)?,
                40,
                &title_here,
                &name_here,
            )?,
            title: String::from(TEXT_WINDOWS),
            name: Some(String::from(TEXT_WINDOWS)),
        },
        WrittenTextSong {
            format: ModuleFormat::It,
            bytes: make_it(TEXT_DOS, TEXT_DOS),
            title: String::from(TEXT_DOS),
            name: Some(String::from(TEXT_DOS)),
        },
        WrittenTextSong {
            format: ModuleFormat::It,
            bytes: saved_by_openmpt(
                &make_it(&title_here, &name_here),
                0x28,
                &title_here,
                &name_here,
            )?,
            title: String::from(TEXT_WINDOWS),
            name: Some(String::from(TEXT_WINDOWS)),
        },
        WrittenTextSong {
            format: ModuleFormat::Mtm,
            bytes: write_mtm(&mtm_mod)?,
            title: dos18.clone(),
            name: Some(String::from(TEXT_DOS)),
        },
        WrittenTextSong {
            format: ModuleFormat::Stm,
            bytes: write_stm(&stm_mod)?,
            title: dos18,
            name: Some(dos12.clone()),
        },
        WrittenTextSong {
            format: ModuleFormat::Ult,
            bytes: write_ult(&ult_mod)?,
            title: String::from(TEXT_DOS),
            name: Some(String::from(TEXT_DOS)),
        },
        WrittenTextSong {
            format: ModuleFormat::Far,
            bytes: lay_out_far(&FarFile {
                title: String::from(TEXT_DOS),
                speed: 4,
                pans: vec![7],
                channels_on: vec![true; 16],
                patterns: vec![FarPattern {
                    rows: 8,
                    cells: vec![far_note_cell(0, 0, 25, 1, 16, 0)],
                    break_row: 0,
                }],
                orders: vec![0],
                restart: 0,
                samples: vec![Some(FarSample {
                    name: String::from(TEXT_DOS),
                    frames: FarFrames::I8(far_frames),
                    volume: 16,
                    loop_: Some(FarLoop { start: 0, end: 32 }),
                })],
            }),
            title: String::from(TEXT_DOS),
            name: Some(String::from(TEXT_DOS)),
        },
        WrittenTextSong {
            format: ModuleFormat::Six69,
            bytes: lay_out_six69(&Six69File {
                magic: Six69Magic::Composer,
                title: String::from(TEXT_DOS),
                samples: vec![Six69Sample {
                    name: dos12,
                    frames: six69_frames,
                    loop_start: 0,
                    loop_end: 32,
                }],
                patterns: vec![Six69Pattern {
                    cells: vec![six69_note_cell(0, 0, 24, 1, 15, 0xff)],
                    speed: 4,
                    break_row: 7,
                }],
                orders: vec![0],
                restart: 0,
            }),
            title: String::from(TEXT_DOS),
            name: None,
        },
        WrittenTextSong {
            format: ModuleFormat::Mod,
            bytes: write_mod(&mod_mod)?,
            title: String::from(TEXT_AMIGA),
            name: Some(String::from(TEXT_AMIGA)),
        },
    ];

    for song in cases {
        let opened = Song::open_format(song.format, &song.bytes)
            .map_err(|err| format!("{:?} refused: {err:?}", song.format))?;
        assert!(
            opened.warnings().is_empty(),
            "{:?}: written song reads clean, got {:?}",
            song.format,
            opened.warnings()
        );
        let our_title = opened.module().title();
        let our_name = opened.module().instruments().first().map(Instrument::name);
        assert_eq!(
            our_title, song.title,
            "{:?}: engine reads title as written",
            song.format
        );
        if let Some(expected_name) = song.name.as_deref() {
            assert_eq!(
                our_name,
                Some(expected_name),
                "{:?}: engine reads name as written",
                song.format
            );
        }
        let (their_title, their_comment) = ffprobe_tags(&song.bytes)?;
        assert_eq!(
            their_title, our_title,
            "{:?}: libopenmpt title",
            song.format
        );
        if song.name.is_some() {
            assert_eq!(
                their_comment.first().map(String::as_str),
                our_name,
                "{:?}: libopenmpt first name",
                song.format
            );
        }
    }
    Ok(())
}
