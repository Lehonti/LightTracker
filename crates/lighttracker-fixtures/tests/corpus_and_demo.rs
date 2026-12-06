#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::sync::Arc;

use lighttracker_engine::{
    CELL_BYTES, CellField, EngineView, LAST_NOTE, Module, PassTimeline, PlaybackMode, READ_FORMATS,
    Song,
};
use lighttracker_fixtures::corpus::{CorpusKind, corpus_entries, write_corpus};
use lighttracker_fixtures::demo_song::{
    CHANNEL_ARPEGGIO, CHANNEL_BASS, CHANNEL_ECHO, CHANNEL_HAT, CHANNEL_KICK, CHANNEL_LEAD,
    CHANNEL_PAD, CHANNEL_SNARE, demo_song, demo_xm_bytes,
};
use lighttracker_fixtures::primitives::{TempDir, f64_to_usize_trunc, round_i32, usize_to_f64};
use lighttracker_fixtures::song::first_module_difference;

const RATE: usize = 48_000;
const RATE_F64: f64 = 48_000.0;
const RATE_U64: u64 = 48_000;
const RENDER_CHUNK: usize = 128;
const PAST_END: usize = RATE / 10;

const COMMITTED_DEMO_XM: &[u8] = include_bytes!("../../../web/public/demo.xm");

const DEMO_CHANNELS: [(&str, usize); 8] = [
    ("lead", CHANNEL_LEAD),
    ("arpeggio", CHANNEL_ARPEGGIO),
    ("bass", CHANNEL_BASS),
    ("kick", CHANNEL_KICK),
    ("snare", CHANNEL_SNARE),
    ("hat", CHANNEL_HAT),
    ("pad", CHANNEL_PAD),
    ("echo", CHANNEL_ECHO),
];

#[derive(Debug)]
struct DemoRender {
    left: Vec<f32>,
    right: Vec<f32>,
    ended: bool,
    view: EngineView,
}

#[derive(Debug, Clone, Copy)]
struct Level {
    peak: f64,
    rms_db: f64,
}

fn served_demo() -> Result<(Song, PassTimeline), String> {
    let song = Song::open(COMMITTED_DEMO_XM)
        .map_err(|err| format!("Song::open refuses web/public/demo.xm: {err:?}"))?;
    assert!(
        song.warnings().is_empty(),
        "web/public/demo.xm reads with no repair, got {:?}",
        song.warnings()
    );
    let timeline = song.measure_pass(RATE_F64);
    Ok((song, timeline))
}

fn render_demo(
    module: &Arc<Module>,
    mode: PlaybackMode,
    frames: usize,
    heard: &[usize],
) -> Result<DemoRender, String> {
    let song = Song::from_module(Arc::clone(module));
    let pass = song.measure_pass(RATE_F64);
    let mut engine = song.engine(RATE_F64, mode, Some(&pass));
    let channels = usize::from(module.channels().get());
    for channel in 0..channels {
        engine.set_muted(channel, !heard.contains(&channel));
    }
    let mut left = vec![0.0_f32; frames];
    let mut right = vec![0.0_f32; frames];
    let mut at = 0_usize;
    while at < frames {
        let count = RENDER_CHUNK.min(frames - at);
        engine
            .render(&mut left, &mut right, count, at)
            .map_err(|err| format!("render failed at {at}: {err}"))?;
        at += count;
    }
    let mut view = EngineView::empty(module.channels());
    engine.view_into(&mut view);
    Ok(DemoRender {
        left,
        right,
        ended: engine.ended(),
        view,
    })
}

fn level_of(sound: &DemoRender, from: usize, to: usize) -> Result<Level, String> {
    let left_slice = sound
        .left
        .get(from..to)
        .ok_or_else(|| format!("left slice {from}..{to} out of bounds"))?;
    let right_slice = sound
        .right
        .get(from..to)
        .ok_or_else(|| format!("right slice {from}..{to} out of bounds"))?;
    let mut peak = 0.0_f64;
    let mut energy = 0.0_f64;
    for &sample in left_slice.iter().chain(right_slice.iter()) {
        let v = f64::from(sample);
        peak = peak.max(v.abs());
        energy += v * v;
    }
    let denom = 2.0 * usize_to_f64(to.saturating_sub(from));
    let rms_db = 10.0 * (energy / denom).log10();
    Ok(Level { peak, rms_db })
}

fn rounded_frames(seconds: f64) -> Result<usize, String> {
    let raw = round_i32(seconds * RATE_F64);
    usize::try_from(raw).map_err(|_| format!("negative frame count {raw}"))
}

#[test]
fn corpus_lists_all_196_entries_and_opens_measures_and_renders_cleanly() -> Result<(), String> {
    let entries = corpus_entries()?;
    let mut by_format: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut references = 0_usize;
    let mut crafted = 0_usize;
    let mut ids = HashSet::with_capacity(entries.len());
    let mut file_names = HashSet::with_capacity(entries.len());

    let mut left_buf = vec![0.0_f32; 4_096];
    let mut right_buf = vec![0.0_f32; 4_096];

    for entry in &entries {
        assert!(
            ids.insert(entry.id.as_str()),
            "duplicate corpus id: {}",
            entry.id
        );
        assert!(
            file_names.insert(entry.file_name.as_str()),
            "duplicate corpus fileName: {}",
            entry.file_name
        );
        *by_format.entry(entry.format).or_insert(0) += 1;
        match entry.kind {
            CorpusKind::Reference => references += 1,
            CorpusKind::Crafted => crafted += 1,
        }

        assert!(!entry.bytes.is_empty(), "{}: empty bytes", entry.id);
        let song = Song::open(&entry.bytes)
            .map_err(|err| format!("{}: Song::open refused corpus entry: {err:?}", entry.id))?;
        assert!(
            song.warnings().iter().all(|w| !w.is_repair()),
            "{}: unexpected repair parse warnings: {:?}",
            entry.id,
            song.warnings()
        );
        assert_eq!(
            song.module().format().short_name(),
            entry.format,
            "{}: format mismatch",
            entry.id
        );

        let pass = song.measure_pass(RATE_F64);
        assert!(
            pass.frames() > 0 && pass.seconds() > 0.0,
            "{}: measured empty pass ({} frames, {} s)",
            entry.id,
            pass.frames(),
            pass.seconds()
        );

        let mut engine = song.engine(RATE_F64, PlaybackMode::Pass, Some(&pass));
        let min_check = usize::try_from(pass.frames().min(RATE_U64)).unwrap_or(RATE);
        let max_check = usize::try_from(pass.frames().min(5 * RATE_U64)).unwrap_or(5 * RATE);
        let mut checked = 0_usize;
        let mut peak = 0.0_f64;
        while checked < max_check && (checked < min_check || peak <= 0.0) {
            let block = left_buf.len().min(max_check - checked);
            engine
                .render(&mut left_buf, &mut right_buf, block, 0)
                .map_err(|err| format!("{}: render failed: {err}", entry.id))?;
            if let (Some(ls), Some(rs)) = (left_buf.get(..block), right_buf.get(..block)) {
                for (&l, &r) in ls.iter().zip(rs.iter()) {
                    assert!(
                        l.is_finite() && (-1.0..=1.0).contains(&l),
                        "{}: non-finite or out-of-range left sample {l}",
                        entry.id
                    );
                    assert!(
                        r.is_finite() && (-1.0..=1.0).contains(&r),
                        "{}: non-finite or out-of-range right sample {r}",
                        entry.id
                    );
                    peak = peak.max(f64::from(l).abs()).max(f64::from(r).abs());
                }
            }
            checked += block;
        }
        assert!(
            peak > 0.0,
            "{}: rendered {checked} frames of silence",
            entry.id
        );
    }

    assert_eq!(references, 4);
    assert_eq!(crafted, 192);
    assert_eq!(entries.len(), 196);
    for desc in &READ_FORMATS {
        let count = by_format.get(desc.short_name()).copied().unwrap_or(0);
        assert!(
            count >= 10,
            "format {} has fewer than 10 corpus entries ({count})",
            desc.short_name()
        );
    }
    let expected: BTreeMap<&str, usize> = BTreeMap::from([
        ("669", 10),
        ("far", 10),
        ("it", 48),
        ("mod", 35),
        ("mtm", 20),
        ("s3m", 29),
        ("stm", 12),
        ("ult", 19),
        ("xm", 13),
    ]);
    assert_eq!(by_format, expected);
    Ok(())
}

#[test]
fn write_corpus_writes_every_entry_byte_for_byte() -> Result<(), String> {
    let entries = corpus_entries()?;
    let dir = TempDir::new("lighttracker-corpus-")?;
    let written = write_corpus(dir.path())?;
    assert_eq!(written.len(), entries.len());
    for (path, entry) in written.iter().zip(entries.iter()) {
        assert_eq!(*path, dir.path().join(&entry.file_name));
        let disk =
            fs::read(path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
        assert_eq!(
            disk, entry.bytes,
            "{}: written file differs from entry.bytes",
            entry.id
        );
    }
    Ok(())
}

#[test]
fn write_corpus_removes_stale_files() -> Result<(), String> {
    let entries = corpus_entries()?;
    let dir = TempDir::new("lighttracker-corpus-")?;
    let stale = dir.path().join("crafted-stm-01-a-name-since-changed.stm");
    fs::write(&stale, [1_u8, 2, 3]).map_err(|err| format!("failed to write stale file: {err}"))?;
    write_corpus(dir.path())?;

    let mut actual = Vec::new();
    let read_dir =
        fs::read_dir(dir.path()).map_err(|err| format!("failed to read corpus temp dir: {err}"))?;
    for item in read_dir {
        let entry = item.map_err(|err| format!("dir entry error: {err}"))?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| String::from("non-UTF-8 filename in corpus dir"))?;
        actual.push(name);
    }
    actual.sort();

    let mut expected: Vec<String> = entries.iter().map(|e| e.file_name.clone()).collect();
    expected.sort();
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn demo_xm_matches_committed_file_byte_for_byte() -> Result<(), String> {
    let generated = demo_xm_bytes()?;
    if COMMITTED_DEMO_XM.len() != generated.len() {
        return Err(format!(
            "web/public/demo.xm length {} differs from generated {} (run demo generator)",
            COMMITTED_DEMO_XM.len(),
            generated.len()
        ));
    }
    for (idx, (&a, &b)) in COMMITTED_DEMO_XM.iter().zip(generated.iter()).enumerate() {
        if a != b {
            return Err(format!(
                "web/public/demo.xm differs from demo_xm_bytes() at byte {idx}: {a:#04x} vs {b:#04x}"
            ));
        }
    }
    Ok(())
}

#[test]
fn demo_song_reads_cleanly_with_title_channels_tempo_and_credit() -> Result<(), String> {
    let (song, _) = served_demo()?;
    let expected = demo_song()?;
    assert_eq!(
        first_module_difference(song.module(), &expected),
        None,
        "committed demo.xm must parse to the exact demo_song() module"
    );
    assert_eq!(song.module().title(), "LightTracker demo");
    let channels = song.module().channels().get();
    assert!((6..=8).contains(&channels), "{channels} channels");
    assert_eq!(
        DEMO_CHANNELS.len(),
        usize::from(channels),
        "every channel has a voice"
    );
    assert!(
        song.module()
            .instruments()
            .iter()
            .any(|instrument| instrument.name() == "by LightTracker"),
        "the instrument names credit it"
    );
    assert_eq!(song.module().default_speed().get(), 6);
    assert!(
        (song.module().default_tempo().get() - 120.0).abs() < 1e-9,
        "demo tempo should be 120 BPM, got {}",
        song.module().default_tempo().get()
    );
    Ok(())
}

#[test]
fn demo_song_one_pass_lasts_30_to_45_seconds() -> Result<(), String> {
    let (_, timeline) = served_demo()?;
    let secs = timeline.seconds();
    assert!((30.0..=45.0).contains(&secs), "{secs} s");
    Ok(())
}

#[test]
fn demo_song_pass_never_clips_is_audible_stereo_and_ends_on_silence() -> Result<(), String> {
    let (song, timeline) = served_demo()?;
    let song_frames = rounded_frames(timeline.seconds())?;
    let all_channels = DEMO_CHANNELS.map(|(_, ch)| ch);
    let sound = render_demo(
        song.module(),
        PlaybackMode::Pass,
        song_frames + PAST_END,
        &all_channels,
    )?;
    assert!(sound.ended, "the pass reached its end");

    for (&l, &r) in sound.left.iter().zip(sound.right.iter()) {
        assert!(l.is_finite() && (-1.0..=1.0).contains(&l));
        assert!(r.is_finite() && (-1.0..=1.0).contains(&r));
    }

    let whole = level_of(&sound, 0, song_frames)?;
    assert!(whole.peak < 0.98, "peak {:.3}", whole.peak);
    assert!(whole.rms_db > -24.0, "level {:.1} dBFS", whole.rms_db);

    let stereo_diff = sound
        .left
        .iter()
        .zip(sound.right.iter())
        .take(song_frames)
        .filter(|&(&l, &r)| (f64::from(l) - f64::from(r)).abs() > 0.0)
        .count();
    assert!(stereo_diff > 0, "demo mix must carry stereo separation");

    let half_second = f64_to_usize_trunc(RATE_F64 / 2.0);
    let ending = level_of(&sound, song_frames - half_second, song_frames)?;
    assert!(
        ending.peak < 1e-3,
        "the last half second peaks at {:.2e}",
        ending.peak
    );
    let after = level_of(&sound, song_frames, song_frames + PAST_END)?;
    assert_eq!(
        after.peak.to_bits(),
        0.0_f64.to_bits(),
        "nothing plays past the end"
    );
    Ok(())
}

#[test]
fn demo_song_loop_mode_continues_from_start_after_pass() -> Result<(), String> {
    let (song, timeline) = served_demo()?;
    let song_frames = rounded_frames(timeline.seconds())?;
    let all_channels = DEMO_CHANNELS.map(|(_, ch)| ch);
    let sound = render_demo(
        song.module(),
        PlaybackMode::Loop,
        song_frames + RATE,
        &all_channels,
    )?;
    assert!(!sound.view.ended);
    assert_eq!(sound.view.order, 0, "the song is back in its first order");
    assert!(
        sound.view.seconds < 1.5,
        "the clock went back to the start: {:.2} s",
        sound.view.seconds
    );
    let intro_again = level_of(&sound, song_frames, song_frames + RATE)?;
    assert!(intro_again.peak > 0.0, "the intro sounds again");
    Ok(())
}

#[test]
fn demo_song_every_voice_heard_and_lead_and_arpeggio_above_drums() -> Result<(), String> {
    let (song, timeline) = served_demo()?;
    let song_frames = rounded_frames(timeline.seconds())?;
    let alone = |channels: &[usize]| -> Result<f64, String> {
        let sound = render_demo(song.module(), PlaybackMode::Pass, song_frames, channels)?;
        Ok(level_of(&sound, 0, song_frames)?.rms_db)
    };

    for &(voice, channel) in &DEMO_CHANNELS {
        let rms_db = alone(&[channel])?;
        assert!(rms_db > -45.0, "{voice} alone: {rms_db:.1} dBFS");
    }

    let drums = alone(&[CHANNEL_KICK, CHANNEL_SNARE, CHANNEL_HAT])?;
    for (voice, channel) in [("lead", CHANNEL_LEAD), ("arpeggio", CHANNEL_ARPEGGIO)] {
        let voice_db = alone(&[channel])?;
        assert!(
            voice_db > drums,
            "{voice} alone {voice_db:.1} dBFS, the drums together {drums:.1} dBFS"
        );
    }
    Ok(())
}

#[test]
fn demo_song_every_channel_holds_a_note_in_played_pattern() -> Result<(), String> {
    let (song, _) = served_demo()?;
    let module = song.module();
    let channels = usize::from(module.channels().get());
    for &(_, channel) in &DEMO_CHANNELS {
        let has_note = module.orders().iter().any(|&order| {
            let Some(pattern) = module.patterns().get(usize::from(order)) else {
                return false;
            };
            let rows = usize::from(pattern.rows().get());
            (0..rows).any(|row| {
                let at = (row * channels + channel) * CELL_BYTES + CellField::Note.offset();
                pattern
                    .cells()
                    .get(at)
                    .copied()
                    .is_some_and(|note| (1..=LAST_NOTE).contains(&note))
            })
        });
        assert!(has_note, "channel {} holds a note", channel + 1);
    }
    Ok(())
}
