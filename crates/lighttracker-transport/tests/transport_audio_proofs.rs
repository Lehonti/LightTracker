use core::sync::atomic::{AtomicUsize, Ordering};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use cap::Cap;
use lighttracker_engine::{
    INTERPOLATION_DEFAULT, InterpolationMode, MOD_FILTER_DEFAULT, ModFilter, PLAY_AS_DEFAULT,
    PlayAs, PlaybackMode, STEREO_SEPARATION_NEUTRAL, Song,
};
use lighttracker_transport::protocol::seek_seconds_to_frame;
use lighttracker_transport::{
    AudioStreamConfig, CallbackReport, NativeTransport, OutputEvent, OutputSampleFormat,
    RecordingAudioOutput, RecordingDriver, ToTransport, TransportConfig, TransportReport,
};

#[global_allocator]
static ALLOCATOR: Cap<std::alloc::System> = Cap::new(std::alloc::System, usize::MAX);

const QUANTUM_FRAMES: usize = 128;
const STEREO_TEST_PERCENT: f64 = 60.0;

struct CorpusEntryBytes {
    name: String,
    bytes: Arc<[u8]>,
}

fn repo_root() -> Result<PathBuf, String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| String::from("could not resolve repository root"))
}

fn load_valid_corpus_entries(corpus_dir: &Path) -> Result<Vec<CorpusEntryBytes>, String> {
    let mut names = Vec::new();
    let entries = fs::read_dir(corpus_dir).map_err(|err| {
        format!(
            "failed to read corpus dir '{}': {err}",
            corpus_dir.display()
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("read_dir entry error: {err}"))?;
        let path = entry.path();
        if path.is_file()
            && let Some(name) = path.file_name().and_then(|s| s.to_str())
        {
            names.push(name.to_owned());
        }
    }
    names.sort();

    let mut valid = Vec::new();
    for name in names {
        let bytes = fs::read(corpus_dir.join(&name))
            .map_err(|err| format!("failed to read corpus file '{name}': {err}"))?;
        if Song::open(&bytes).is_ok() {
            valid.push(CorpusEntryBytes {
                name,
                bytes: Arc::from(bytes),
            });
        }
    }
    if valid.len() < 10 {
        return Err(format!(
            "expected >= 10 valid corpus songs in '{}', found {}",
            corpus_dir.display(),
            valid.len()
        ));
    }
    Ok(valid)
}

fn render_direct_interleaved(
    bytes: &[u8],
    sample_rate: u32,
    stereo_percent: f64,
    seek_seconds: Option<f64>,
    frames: usize,
) -> Result<Vec<f32>, String> {
    let song = Song::open(bytes).map_err(|err| format!("Song::open: {err}"))?;
    let rate_f64 = f64::from(sample_rate);
    let pass = song.measure_pass(rate_f64);
    let mut engine = song.engine(rate_f64, PlaybackMode::Pass, Some(&pass));
    engine
        .set_stereo_separation(stereo_percent)
        .map_err(|err| format!("set_stereo_separation: {err}"))?;
    if let Some(secs) = seek_seconds {
        let frame = seek_seconds_to_frame(secs, rate_f64);
        engine.seek_frame(frame);
    }
    let mut left = vec![0.0_f32; frames];
    let mut right = vec![0.0_f32; frames];
    engine
        .render(&mut left, &mut right, frames, 0)
        .map_err(|err| format!("engine.render: {err}"))?;
    let mut out = Vec::with_capacity(frames.saturating_mul(2));
    for (&l, &r) in left.iter().zip(right.iter()) {
        out.push(l);
        out.push(r);
    }
    Ok(out)
}

fn render_direct_read_with(
    bytes: &[u8],
    spans: &[(InterpolationMode, usize)],
) -> Result<Vec<f32>, String> {
    let song = Song::open(bytes).map_err(|err| format!("Song::open: {err}"))?;
    let pass = song.measure_pass(48_000.0);
    let mut engine = song.engine(48_000.0, PlaybackMode::Pass, Some(&pass));
    let mut out = Vec::new();
    for &(mode, frames) in spans {
        engine.set_interpolation(mode);
        let mut left = vec![0.0_f32; frames];
        let mut right = vec![0.0_f32; frames];
        engine
            .render(&mut left, &mut right, frames, 0)
            .map_err(|err| format!("engine.render: {err}"))?;
        for (&l, &r) in left.iter().zip(right.iter()) {
            out.push(l);
            out.push(r);
        }
    }
    Ok(out)
}

fn render_direct_mod_filter_with(
    bytes: &[u8],
    spans: &[(ModFilter, usize)],
) -> Result<Vec<f32>, String> {
    let song = Song::open(bytes).map_err(|err| format!("Song::open: {err}"))?;
    let pass = song.measure_pass(48_000.0);
    let mut engine = song.engine(48_000.0, PlaybackMode::Pass, Some(&pass));
    let mut out = Vec::new();
    for &(model, frames) in spans {
        engine.set_mod_filter(model);
        let mut left = vec![0.0_f32; frames];
        let mut right = vec![0.0_f32; frames];
        engine
            .render(&mut left, &mut right, frames, 0)
            .map_err(|err| format!("engine.render: {err}"))?;
        for (&l, &r) in left.iter().zip(right.iter()) {
            out.push(l);
            out.push(r);
        }
    }
    Ok(out)
}

fn f32_slices_bit_eq(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(&x, &y)| x.to_bits() == y.to_bits())
}

fn find_two_stereo_distinct_songs(
    entries: &[CorpusEntryBytes],
) -> Result<(&CorpusEntryBytes, &CorpusEntryBytes), String> {
    let mut found = Vec::new();
    for entry in entries {
        let Ok(song) = Song::open(&entry.bytes) else {
            continue;
        };
        let pass = song.measure_pass(48_000.0);
        if pass.seconds() < 0.5 || song.module().channels().get() < 2 {
            continue;
        }
        let at60 = render_direct_interleaved(&entry.bytes, 48_000, STEREO_TEST_PERCENT, None, 512)?;
        let at100 =
            render_direct_interleaved(&entry.bytes, 48_000, STEREO_SEPARATION_NEUTRAL, None, 512)?;
        let mid60 =
            render_direct_interleaved(&entry.bytes, 48_000, STEREO_TEST_PERCENT, None, 1024)?;
        let mid100 =
            render_direct_interleaved(&entry.bytes, 48_000, STEREO_SEPARATION_NEUTRAL, None, 1024)?;
        let seek60 = render_direct_interleaved(
            &entry.bytes,
            48_000,
            STEREO_TEST_PERCENT,
            Some(6_144.0 / 44_100.0),
            512,
        )?;
        let seek100 = render_direct_interleaved(
            &entry.bytes,
            48_000,
            STEREO_SEPARATION_NEUTRAL,
            Some(6_144.0 / 44_100.0),
            512,
        )?;
        let tail_differs = match (mid60.get(1024..), mid100.get(1024..)) {
            (Some(a), Some(b)) => !f32_slices_bit_eq(a, b),
            _ => false,
        };
        if !f32_slices_bit_eq(&at60, &at100)
            && tail_differs
            && !f32_slices_bit_eq(&seek60, &seek100)
        {
            found.push(entry);
            if found.len() == 2 {
                break;
            }
        }
    }
    match (found.first().copied(), found.get(1).copied()) {
        (Some(a), Some(b)) => Ok((a, b)),
        _ => Err(String::from(
            "could not find 2 stereo-distinct corpus songs differing at 60% vs 100%",
        )),
    }
}

fn spawn_transport(
    sample_rate: u32,
    initial_stereo: f64,
    poll_interval: Duration,
) -> Result<
    (
        NativeTransport,
        RecordingDriver,
        mpsc::Receiver<OutputEvent>,
    ),
    String,
> {
    let config = AudioStreamConfig {
        sample_rate,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let (audio, driver) = RecordingAudioOutput::new_manual(config);
    let (ev_tx, ev_rx) = mpsc::channel();
    let tcfg = TransportConfig {
        command_capacity: 256,
        initial_stereo_separation: initial_stereo,
        poll_interval,
        ..TransportConfig::default()
    };
    let transport = NativeTransport::spawn(
        Box::new(audio),
        tcfg,
        Box::new(move |ev| {
            let _ = ev_tx.send(ev);
        }),
    )
    .map_err(|err| format!("NativeTransport::spawn failed: {err}"))?;
    let sync_seq = transport
        .request_drain_retired()
        .map_err(|err| format!("initial sync failed: {err}"))?;
    transport.wait_processed(sync_seq);
    Ok((transport, driver, ev_rx))
}

struct TenLoadResult {
    songs_loaded: usize,
    allocated_bytes: usize,
    deallocated_bytes: usize,
    retired_engines: usize,
    callbacks_measured: usize,
}

fn prove_ten_loads_while_playing_zero_alloc_zero_free(
    entries: &[CorpusEntryBytes],
) -> Result<TenLoadResult, String> {
    // 60s poll interval prevents worker timer wakes from allocating during the global Cap probe.
    let (mut transport, driver, _ev_rx) =
        spawn_transport(48_000, STEREO_SEPARATION_NEUTRAL, Duration::from_secs(60))?;

    let alloc_bytes = Arc::new(AtomicUsize::new(0));
    let dealloc_bytes = Arc::new(AtomicUsize::new(0));
    let callbacks = Arc::new(AtomicUsize::new(0));

    let a_hook = Arc::clone(&alloc_bytes);
    let d_hook = Arc::clone(&dealloc_bytes);
    let c_hook = Arc::clone(&callbacks);
    driver.set_callback_probe(Box::new(move |invoke| {
        let total_before = ALLOCATOR.total_allocated();
        let live_before = ALLOCATOR.allocated();
        let freed_before = total_before.saturating_sub(live_before);

        invoke();

        let total_after = ALLOCATOR.total_allocated();
        let live_after = ALLOCATOR.allocated();
        let freed_after = total_after.saturating_sub(live_after);

        a_hook.fetch_add(total_after.saturating_sub(total_before), Ordering::Relaxed);
        d_hook.fetch_add(freed_after.saturating_sub(freed_before), Ordering::Relaxed);
        c_hook.fetch_add(1, Ordering::Relaxed);
    }));

    let mut songs_loaded = 0_usize;
    let mut reports = Vec::new();
    for (idx, entry) in entries.iter().take(10).enumerate() {
        let id = u64::try_from(idx.saturating_add(1)).unwrap_or(u64::MAX);
        let load_seq = transport
            .send(ToTransport::Load {
                id,
                bytes: Arc::clone(&entry.bytes),
                mode: PlaybackMode::Pass,
                song: 0,
                play_as: PLAY_AS_DEFAULT,
            })
            .map_err(|err| format!("Load #{id} ('{}') failed: {err}", entry.name))?;
        let play_seq = transport
            .send(ToTransport::Play)
            .map_err(|err| format!("Play #{id} failed: {err}"))?;
        transport.wait_processed(play_seq);
        let _ = load_seq;

        for _ in 0..8 {
            let _ = driver
                .pump_f32_frames(QUANTUM_FRAMES)
                .map_err(|err| format!("pump during song #{id} failed: {err}"))?;
        }
        transport.poll_reports_into(&mut reports);

        let drain_seq = transport
            .request_drain_retired()
            .map_err(|err| format!("request_drain_retired failed: {err}"))?;
        transport.wait_processed(drain_seq);
        songs_loaded = songs_loaded.saturating_add(1);
    }

    let unload_seq = transport
        .send(ToTransport::Unload)
        .map_err(|err| format!("Unload failed: {err}"))?;
    transport.wait_processed(unload_seq);
    let _ = driver
        .pump_f32_frames(QUANTUM_FRAMES)
        .map_err(|err| format!("final unload pump failed: {err}"))?;
    let final_drain = transport
        .request_drain_retired()
        .map_err(|err| format!("final drain failed: {err}"))?;
    transport.wait_processed(final_drain);
    driver.clear_callback_probe();
    transport.poll_reports_into(&mut reports);

    let loaded_reports = reports
        .iter()
        .filter(|r| matches!(**r, CallbackReport::Loaded { .. }))
        .count();
    let refused_reports = reports
        .iter()
        .filter(|r| matches!(**r, CallbackReport::Refused { .. }))
        .count();
    if loaded_reports != 10 || refused_reports != 0 {
        return Err(format!(
            "expected 10 Loaded and 0 Refused reports across 10 corpus loads, got loaded={loaded_reports}, refused={refused_reports}"
        ));
    }

    let callbacks_measured = callbacks.load(Ordering::Relaxed);
    if callbacks_measured != 81 {
        return Err(format!(
            "expected 81 measured audio callbacks (10x8 + 1 unload), got {callbacks_measured}"
        ));
    }

    let retired_engines = transport.retired_engine_count();
    if retired_engines != 10 {
        return Err(format!(
            "expected 10 retired engines reclaimed on lt-transport, got {retired_engines}"
        ));
    }

    Ok(TenLoadResult {
        songs_loaded,
        allocated_bytes: alloc_bytes.load(Ordering::Relaxed),
        deallocated_bytes: dealloc_bytes.load(Ordering::Relaxed),
        retired_engines,
        callbacks_measured,
    })
}

fn pump_n_quanta(driver: &RecordingDriver, quanta: usize) -> Result<Vec<f32>, String> {
    let mut out = Vec::with_capacity(quanta.saturating_mul(QUANTUM_FRAMES).saturating_mul(2));
    for _ in 0..quanta {
        let chunk = driver
            .pump_f32_frames(QUANTUM_FRAMES)
            .map_err(|err| format!("pump_f32_frames failed: {err}"))?;
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn prove_stereo_frame0_mid_and_second_song(
    song_a: &CorpusEntryBytes,
    song_b: &CorpusEntryBytes,
) -> Result<(bool, bool, bool), String> {
    let (transport, driver, _ev_rx) =
        spawn_transport(48_000, STEREO_SEPARATION_NEUTRAL, Duration::from_millis(5))?;
    let _ = transport
        .send(ToTransport::StereoSeparation {
            percent: STEREO_TEST_PERCENT,
        })
        .map_err(|err| format!("StereoSeparation(60) failed: {err}"))?;
    let _ = transport
        .send(ToTransport::Load {
            id: 1,
            bytes: Arc::clone(&song_a.bytes),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| format!("Load(song_a) failed: {err}"))?;
    let seq = transport
        .send(ToTransport::Play)
        .map_err(|err| format!("Play failed: {err}"))?;
    transport.wait_processed(seq);
    let got_frame0 = pump_n_quanta(&driver, 4)?;
    let exp_frame0_60 =
        render_direct_interleaved(&song_a.bytes, 48_000, STEREO_TEST_PERCENT, None, 512)?;
    let exp_frame0_100 =
        render_direct_interleaved(&song_a.bytes, 48_000, STEREO_SEPARATION_NEUTRAL, None, 512)?;
    let stereo_at_60_from_frame_zero = f32_slices_bit_eq(&got_frame0, &exp_frame0_60)
        && !f32_slices_bit_eq(&got_frame0, &exp_frame0_100);

    let _ = transport
        .send(ToTransport::StereoSeparation {
            percent: STEREO_SEPARATION_NEUTRAL,
        })
        .map_err(|err| format!("StereoSeparation(100) failed: {err}"))?;
    let _ = transport
        .send(ToTransport::Load {
            id: 2,
            bytes: Arc::clone(&song_a.bytes),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| format!("Load(song_a @ 100%) failed: {err}"))?;
    let seq = transport
        .send(ToTransport::Play)
        .map_err(|err| format!("Play failed: {err}"))?;
    transport.wait_processed(seq);
    let first_half = pump_n_quanta(&driver, 4)?;
    let sep_seq = transport
        .send(ToTransport::StereoSeparation {
            percent: STEREO_TEST_PERCENT,
        })
        .map_err(|err| format!("mid-song StereoSeparation(60) failed: {err}"))?;
    transport.wait_processed(sep_seq);
    let second_half = pump_n_quanta(&driver, 4)?;
    let mut got_mid = first_half;
    got_mid.extend_from_slice(&second_half);

    let ref_song = Song::open(&song_a.bytes).map_err(|err| format!("Song::open: {err}"))?;
    let ref_pass = ref_song.measure_pass(48_000.0);
    let mut ref_engine = ref_song.engine(48_000.0, PlaybackMode::Pass, Some(&ref_pass));
    let mut l1 = vec![0.0_f32; 512];
    let mut r1 = vec![0.0_f32; 512];
    ref_engine
        .render(&mut l1, &mut r1, 512, 0)
        .map_err(|err| format!("ref render 1: {err}"))?;
    ref_engine
        .set_stereo_separation(STEREO_TEST_PERCENT)
        .map_err(|err| format!("ref set_stereo_separation: {err}"))?;
    let mut l2 = vec![0.0_f32; 512];
    let mut r2 = vec![0.0_f32; 512];
    ref_engine
        .render(&mut l2, &mut r2, 512, 0)
        .map_err(|err| format!("ref render 2: {err}"))?;
    let mut exp_mid = Vec::with_capacity(2048);
    for (&l, &r) in l1.iter().zip(r1.iter()).chain(l2.iter().zip(r2.iter())) {
        exp_mid.push(l);
        exp_mid.push(r);
    }
    let exp_all_100 =
        render_direct_interleaved(&song_a.bytes, 48_000, STEREO_SEPARATION_NEUTRAL, None, 1024)?;
    let stereo_changed_mid_song_exact =
        f32_slices_bit_eq(&got_mid, &exp_mid) && !f32_slices_bit_eq(&got_mid, &exp_all_100);

    let _ = transport
        .send(ToTransport::Load {
            id: 3,
            bytes: Arc::clone(&song_b.bytes),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| format!("Load(song_b) failed: {err}"))?;
    let seq = transport
        .send(ToTransport::Play)
        .map_err(|err| format!("Play(song_b) failed: {err}"))?;
    transport.wait_processed(seq);
    let got_second = pump_n_quanta(&driver, 4)?;
    let exp_second_60 =
        render_direct_interleaved(&song_b.bytes, 48_000, STEREO_TEST_PERCENT, None, 512)?;
    let exp_second_100 =
        render_direct_interleaved(&song_b.bytes, 48_000, STEREO_SEPARATION_NEUTRAL, None, 512)?;
    let stereo_persisted_to_second_song_exact = f32_slices_bit_eq(&got_second, &exp_second_60)
        && !f32_slices_bit_eq(&got_second, &exp_second_100);

    Ok((
        stereo_at_60_from_frame_zero,
        stereo_changed_mid_song_exact,
        stereo_persisted_to_second_song_exact,
    ))
}

fn prove_interpolation_frame0_mid_and_second_song(
    song_a: &CorpusEntryBytes,
    song_b: &CorpusEntryBytes,
) -> Result<(bool, bool, bool), String> {
    let (transport, driver, _ev_rx) =
        spawn_transport(48_000, STEREO_SEPARATION_NEUTRAL, Duration::from_millis(5))?;
    let _ = transport
        .send(ToTransport::Interpolation {
            mode: InterpolationMode::Cubic,
        })
        .map_err(|err| format!("Interpolation(cubic) failed: {err}"))?;
    let _ = transport
        .send(ToTransport::Load {
            id: 1,
            bytes: Arc::clone(&song_a.bytes),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| format!("Load(song_a) failed: {err}"))?;
    let seq = transport
        .send(ToTransport::Play)
        .map_err(|err| format!("Play failed: {err}"))?;
    transport.wait_processed(seq);
    let got_first = pump_n_quanta(&driver, 4)?;
    let cubic_from_frame_zero = f32_slices_bit_eq(
        &got_first,
        &render_direct_read_with(&song_a.bytes, &[(InterpolationMode::Cubic, 512)])?,
    ) && !f32_slices_bit_eq(
        &got_first,
        &render_direct_read_with(&song_a.bytes, &[(INTERPOLATION_DEFAULT, 512)])?,
    );

    let mode_seq = transport
        .send(ToTransport::Interpolation {
            mode: InterpolationMode::None,
        })
        .map_err(|err| format!("mid-song Interpolation(none) failed: {err}"))?;
    transport.wait_processed(mode_seq);
    let mut got_both = got_first;
    got_both.extend_from_slice(&pump_n_quanta(&driver, 4)?);
    let changed_mid_song = f32_slices_bit_eq(
        &got_both,
        &render_direct_read_with(
            &song_a.bytes,
            &[
                (InterpolationMode::Cubic, 512),
                (InterpolationMode::None, 512),
            ],
        )?,
    ) && !f32_slices_bit_eq(
        &got_both,
        &render_direct_read_with(&song_a.bytes, &[(InterpolationMode::Cubic, 1024)])?,
    );

    let _ = transport
        .send(ToTransport::Load {
            id: 2,
            bytes: Arc::clone(&song_b.bytes),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| format!("Load(song_b) failed: {err}"))?;
    let seq = transport
        .send(ToTransport::Play)
        .map_err(|err| format!("Play(song_b) failed: {err}"))?;
    transport.wait_processed(seq);
    let got_second = pump_n_quanta(&driver, 4)?;
    let carried_to_second_song = f32_slices_bit_eq(
        &got_second,
        &render_direct_read_with(&song_b.bytes, &[(InterpolationMode::None, 512)])?,
    ) && !f32_slices_bit_eq(
        &got_second,
        &render_direct_read_with(&song_b.bytes, &[(INTERPOLATION_DEFAULT, 512)])?,
    );

    Ok((
        cubic_from_frame_zero,
        changed_mid_song,
        carried_to_second_song,
    ))
}

fn prove_mod_filter_frame0_mid_and_second_song(
    entries: &[CorpusEntryBytes],
) -> Result<(bool, bool, bool), String> {
    let mut mods = Vec::new();
    for entry in entries {
        let off = render_direct_mod_filter_with(&entry.bytes, &[(MOD_FILTER_DEFAULT, 512)])?;
        let a500 = render_direct_mod_filter_with(&entry.bytes, &[(ModFilter::A500, 512)])?;
        let a1200 = render_direct_mod_filter_with(&entry.bytes, &[(ModFilter::A1200, 512)])?;
        let mid = render_direct_mod_filter_with(
            &entry.bytes,
            &[(ModFilter::A500, 512), (ModFilter::A1200, 512)],
        )?;
        let stay = render_direct_mod_filter_with(&entry.bytes, &[(ModFilter::A500, 1024)])?;
        if !f32_slices_bit_eq(&off, &a500)
            && !f32_slices_bit_eq(&off, &a1200)
            && !f32_slices_bit_eq(&mid, &stay)
        {
            mods.push(entry);
            if mods.len() == 2 {
                break;
            }
        }
    }
    let (Some(mod_a), Some(mod_b)) = (mods.first().copied(), mods.get(1).copied()) else {
        return Err(String::from(
            "expected at least two corpus MOD entries sensitive to Amiga output",
        ));
    };
    let (transport, driver, _ev_rx) =
        spawn_transport(48_000, STEREO_SEPARATION_NEUTRAL, Duration::from_millis(5))?;
    let _ = transport
        .send(ToTransport::ModFilter {
            model: ModFilter::A500,
        })
        .map_err(|err| format!("ModFilter(a500) failed: {err}"))?;
    let _ = transport
        .send(ToTransport::Load {
            id: 1,
            bytes: Arc::clone(&mod_a.bytes),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| format!("Load(mod_a) failed: {err}"))?;
    let seq = transport
        .send(ToTransport::Play)
        .map_err(|err| format!("Play(mod_a) failed: {err}"))?;
    transport.wait_processed(seq);
    let got_first = pump_n_quanta(&driver, 4)?;
    let from_frame_zero = f32_slices_bit_eq(
        &got_first,
        &render_direct_mod_filter_with(&mod_a.bytes, &[(ModFilter::A500, 512)])?,
    ) && !f32_slices_bit_eq(
        &got_first,
        &render_direct_mod_filter_with(&mod_a.bytes, &[(MOD_FILTER_DEFAULT, 512)])?,
    );

    let switch_seq = transport
        .send(ToTransport::ModFilter {
            model: ModFilter::A1200,
        })
        .map_err(|err| format!("mid-song ModFilter(a1200) failed: {err}"))?;
    transport.wait_processed(switch_seq);
    let mut got_both = got_first;
    got_both.extend_from_slice(&pump_n_quanta(&driver, 4)?);
    let changed_mid_song = f32_slices_bit_eq(
        &got_both,
        &render_direct_mod_filter_with(
            &mod_a.bytes,
            &[(ModFilter::A500, 512), (ModFilter::A1200, 512)],
        )?,
    ) && !f32_slices_bit_eq(
        &got_both,
        &render_direct_mod_filter_with(&mod_a.bytes, &[(ModFilter::A500, 1024)])?,
    );

    let _ = transport
        .send(ToTransport::Load {
            id: 2,
            bytes: Arc::clone(&mod_b.bytes),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| format!("Load(mod_b) failed: {err}"))?;
    let seq = transport
        .send(ToTransport::Play)
        .map_err(|err| format!("Play(mod_b) failed: {err}"))?;
    transport.wait_processed(seq);
    let got_second = pump_n_quanta(&driver, 4)?;
    let carried_to_second_song = f32_slices_bit_eq(
        &got_second,
        &render_direct_mod_filter_with(&mod_b.bytes, &[(ModFilter::A1200, 512)])?,
    ) && !f32_slices_bit_eq(
        &got_second,
        &render_direct_mod_filter_with(&mod_b.bytes, &[(MOD_FILTER_DEFAULT, 512)])?,
    );

    Ok((from_frame_zero, changed_mid_song, carried_to_second_song))
}

fn render_subsong(bytes: &[u8], subsong: usize, frames: usize) -> Result<Vec<f32>, String> {
    let song = Song::open(bytes).map_err(|err| format!("Song::open: {err}"))?;
    let pass = song
        .measure_subsong_pass(subsong, 48_000.0)
        .map_err(|err| format!("measure_subsong_pass: {err}"))?;
    let mut engine = song
        .engine_for_subsong(subsong, 48_000.0, PlaybackMode::Pass, Some(&pass))
        .map_err(|err| format!("engine_for_subsong: {err}"))?;
    let mut left = vec![0.0_f32; frames];
    let mut right = vec![0.0_f32; frames];
    engine
        .render(&mut left, &mut right, frames, 0)
        .map_err(|err| format!("engine.render: {err}"))?;
    Ok(left
        .iter()
        .zip(right.iter())
        .flat_map(|(&l, &r)| [l, r])
        .collect())
}

fn prove_later_song_and_missing_song_loads(
    entries: &[CorpusEntryBytes],
) -> Result<(bool, bool), String> {
    let mut multi = None;
    for entry in entries {
        let song = Song::open(&entry.bytes).map_err(|err| format!("Song::open: {err}"))?;
        if song.song_count() > 1
            && !f32_slices_bit_eq(
                &render_subsong(&entry.bytes, 0, 512)?,
                &render_subsong(&entry.bytes, 1, 512)?,
            )
        {
            multi = Some(entry);
            break;
        }
    }
    let entry = multi.ok_or_else(|| {
        String::from("no corpus file holds a second song unlike its first from the start")
    })?;
    let (transport, driver, _ev_rx) =
        spawn_transport(48_000, STEREO_SEPARATION_NEUTRAL, Duration::from_millis(5))?;
    let mut heard = Vec::new();
    for (id, song) in [(1_u64, 1_usize), (2, 99)] {
        let _ = transport
            .send(ToTransport::Load {
                id,
                bytes: Arc::clone(&entry.bytes),
                mode: PlaybackMode::Pass,
                song,
                play_as: PLAY_AS_DEFAULT,
            })
            .map_err(|err| format!("Load(song {song}) failed: {err}"))?;
        let seq = transport
            .send(ToTransport::Play)
            .map_err(|err| format!("Play failed: {err}"))?;
        transport.wait_processed(seq);
        heard.push(pump_n_quanta(&driver, 4)?);
    }
    let (first, second) = (
        render_subsong(&entry.bytes, 0, 512)?,
        render_subsong(&entry.bytes, 1, 512)?,
    );
    let later_exact = heard
        .first()
        .is_some_and(|got| f32_slices_bit_eq(got, &second) && !f32_slices_bit_eq(got, &first));
    let missing_plays_first = heard
        .get(1)
        .is_some_and(|got| f32_slices_bit_eq(got, &first));
    Ok((later_exact, missing_plays_first))
}

// 8-row 122 BPM FT2 XM whose audio and length differ under Tracker vs Openmpt.
fn synth_play_as_xm() -> Vec<u8> {
    let mut out = vec![0_u8; 336];
    if let Some(s) = out.get_mut(0..17) {
        s.copy_from_slice(b"Extended Module: ");
    }
    if let Some(s) = out.get_mut(17..24) {
        s.copy_from_slice(b"Play as");
    }
    if let Some(b) = out.get_mut(37) {
        *b = 0x1a;
    }
    if let Some(s) = out.get_mut(38..58) {
        s.copy_from_slice(b"FastTracker v2.00   ");
    }
    for (at, val) in [
        (58_usize, 0x0104_u16),
        (64, 1),
        (66, 0),
        (68, 1),
        (70, 1),
        (72, 1),
        (74, 1),
        (76, 1),
        (78, 122),
    ] {
        if let Some(s) = out.get_mut(at..at + 2) {
            s.copy_from_slice(&val.to_le_bytes());
        }
    }
    if let Some(s) = out.get_mut(60..64) {
        s.copy_from_slice(&276_u32.to_le_bytes());
    }
    let packed = [0x83_u8, 49, 1, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80];
    out.extend_from_slice(&9_u32.to_le_bytes());
    out.push(0);
    out.extend_from_slice(&8_u16.to_le_bytes());
    out.extend_from_slice(&10_u16.to_le_bytes());
    out.extend_from_slice(&packed);

    let mut inst = vec![0_u8; 263];
    if let Some(s) = inst.get_mut(0..4) {
        s.copy_from_slice(&263_u32.to_le_bytes());
    }
    if let Some(s) = inst.get_mut(27..29) {
        s.copy_from_slice(&1_u16.to_le_bytes());
    }
    if let Some(s) = inst.get_mut(29..33) {
        s.copy_from_slice(&40_u32.to_le_bytes());
    }
    out.extend_from_slice(&inst);

    let mut smp = vec![0_u8; 40];
    if let Some(s) = smp.get_mut(0..4) {
        s.copy_from_slice(&128_u32.to_le_bytes());
    }
    if let Some(s) = smp.get_mut(8..12) {
        s.copy_from_slice(&128_u32.to_le_bytes());
    }
    if let Some(b) = smp.get_mut(12) {
        *b = 64;
    }
    if let Some(b) = smp.get_mut(14) {
        *b = 1;
    }
    if let Some(b) = smp.get_mut(15) {
        *b = 128;
    }
    out.extend_from_slice(&smp);

    let mut pcm = vec![0_u8; 128];
    if let Some(b) = pcm.get_mut(0) {
        *b = 0x60;
    }
    if let Some(b) = pcm.get_mut(64) {
        *b = 0x40;
    }
    out.extend_from_slice(&pcm);
    out
}

fn render_direct_play_as(bytes: &[u8], play_as: PlayAs, frames: usize) -> Result<Vec<f32>, String> {
    let song = Song::open_with(bytes, play_as).map_err(|err| format!("Song::open_with: {err}"))?;
    let pass = song.measure_pass(48_000.0);
    let mut engine = song.engine(48_000.0, PlaybackMode::Pass, Some(&pass));
    let mut left = vec![0.0_f32; frames];
    let mut right = vec![0.0_f32; frames];
    engine
        .render(&mut left, &mut right, frames, 0)
        .map_err(|err| format!("engine.render: {err}"))?;
    Ok(left
        .iter()
        .zip(right.iter())
        .flat_map(|(&l, &r)| [l, r])
        .collect())
}

fn prove_play_as_openmpt_exact() -> Result<bool, String> {
    let raw: Arc<[u8]> = Arc::from(synth_play_as_xm());
    let ref_tracker = render_direct_play_as(&raw, PlayAs::Tracker, 512)?;
    let ref_openmpt = render_direct_play_as(&raw, PlayAs::Openmpt, 512)?;
    if f32_slices_bit_eq(&ref_tracker, &ref_openmpt) {
        return Err(String::from(
            "premise failed: synth_play_as_xm rendered identically under Tracker and Openmpt",
        ));
    }
    let (transport, driver, _ev_rx) =
        spawn_transport(48_000, STEREO_SEPARATION_NEUTRAL, Duration::from_millis(5))?;
    let mut got = Vec::new();
    for (id, play_as) in [(1_u64, PlayAs::Tracker), (2, PlayAs::Openmpt)] {
        let _ = transport
            .send(ToTransport::Load {
                id,
                bytes: Arc::clone(&raw),
                mode: PlaybackMode::Pass,
                song: 0,
                play_as,
            })
            .map_err(|err| format!("Load({play_as:?}) failed: {err}"))?;
        let seq = transport
            .send(ToTransport::Play)
            .map_err(|err| format!("Play({play_as:?}) failed: {err}"))?;
        transport.wait_processed(seq);
        got.push(pump_n_quanta(&driver, 4)?);
    }
    let tracker_ok = got
        .first()
        .is_some_and(|pcm| f32_slices_bit_eq(pcm, &ref_tracker));
    let openmpt_ok = got
        .get(1)
        .is_some_and(|pcm| f32_slices_bit_eq(pcm, &ref_openmpt));
    Ok(tracker_ok && openmpt_ok)
}

fn wait_for_output_event(
    rx: &mpsc::Receiver<OutputEvent>,
    predicate: impl Fn(&OutputEvent) -> bool,
    label: &str,
) -> Result<OutputEvent, String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let now = std::time::Instant::now();
        if now >= deadline {
            return Err(format!("timed out waiting for OutputEvent ({label})"));
        }
        let rem = deadline.saturating_duration_since(now);
        match rx.recv_timeout(rem) {
            Ok(ev) if predicate(&ev) => return Ok(ev),
            Ok(_) => {}
            Err(err) => return Err(format!("failed waiting for OutputEvent ({label}): {err}")),
        }
    }
}

fn prove_rate_recovery_and_sticky_stereo(
    song_a: &CorpusEntryBytes,
) -> Result<(bool, bool), String> {
    let (mut transport, driver, ev_rx) =
        spawn_transport(44_100, STEREO_TEST_PERCENT, Duration::from_millis(5))?;
    let _ = wait_for_output_event(
        &ev_rx,
        |e| {
            matches!(
                *e,
                OutputEvent::Available {
                    sample_rate: 44_100,
                    channels: 2
                }
            )
        },
        "initial Available 44100 Hz",
    )?;

    let _ = transport
        .send(ToTransport::Load {
            id: 1,
            bytes: Arc::clone(&song_a.bytes),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| format!("Load at 44100 failed: {err}"))?;
    let seq = transport
        .send(ToTransport::Play)
        .map_err(|err| format!("Play at 44100 failed: {err}"))?;
    transport.wait_processed(seq);

    let _ = pump_n_quanta(&driver, 48)?;
    let reports = transport.poll_reports();
    let stop_view = reports
        .iter()
        .rev()
        .find_map(|r| match *r {
            TransportReport::View { view, .. } => Some(view),
            CallbackReport::Loaded { .. }
            | CallbackReport::Ended { .. }
            | CallbackReport::Refused { .. } => None,
        })
        .ok_or_else(|| String::from("expected View report before stream failure"))?;
    let stop_seconds = stop_view.seconds;
    let tick_seconds = 2.5 / stop_view.tempo.max(1.0);

    driver.fail_active_stream("simulated mid-song disconnect");
    let _ = wait_for_output_event(
        &ev_rx,
        |e| matches!(*e, OutputEvent::Lost { .. }),
        "Lost after fail_active_stream",
    )?;

    driver.set_next_config(AudioStreamConfig {
        sample_rate: 48_000,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    });
    let reopen_seq = transport
        .send(ToTransport::ReopenOutput)
        .map_err(|err| format!("ReopenOutput failed: {err}"))?;
    transport.wait_processed(reopen_seq);
    let _ = wait_for_output_event(
        &ev_rx,
        |e| {
            matches!(
                *e,
                OutputEvent::Restored {
                    sample_rate: 48_000,
                    channels: 2
                }
            )
        },
        "Restored 48000 Hz",
    )?;

    let _ = transport
        .send(ToTransport::Load {
            id: 2,
            bytes: Arc::clone(&song_a.bytes),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| format!("reload at 48000 failed: {err}"))?;
    let seek_seq = transport
        .send(ToTransport::SeekTime {
            seconds: stop_seconds,
        })
        .map_err(|err| format!("SeekTime at 48000 failed: {err}"))?;
    transport.wait_processed(seek_seq);
    let _ = driver
        .pump_f32_frames(0)
        .map_err(|err| format!("drain seek at 48000 failed: {err}"))?;
    let seek_reports = transport.poll_reports();
    let sought_view = seek_reports
        .iter()
        .rev()
        .find_map(|r| match *r {
            TransportReport::View { id: 2, view } => Some(view),
            CallbackReport::Loaded { .. }
            | CallbackReport::View { .. }
            | CallbackReport::Ended { .. }
            | CallbackReport::Refused { .. } => None,
        })
        .ok_or_else(|| {
            String::from("expected View report after SeekTime on restored 48000 Hz stream")
        })?;

    let within_one_tick = (sought_view.seconds - stop_seconds).abs() <= tick_seconds;

    let play_seq = transport
        .send(ToTransport::Play)
        .map_err(|err| format!("Play at 48000 failed: {err}"))?;
    transport.wait_processed(play_seq);
    let resumed_samples = pump_n_quanta(&driver, 4)?;
    let exp_resumed_60 = render_direct_interleaved(
        &song_a.bytes,
        48_000,
        STEREO_TEST_PERCENT,
        Some(stop_seconds),
        512,
    )?;
    let exp_resumed_100 = render_direct_interleaved(
        &song_a.bytes,
        48_000,
        STEREO_SEPARATION_NEUTRAL,
        Some(stop_seconds),
        512,
    )?;
    let stereo_preserved = f32_slices_bit_eq(&resumed_samples, &exp_resumed_60)
        && !f32_slices_bit_eq(&resumed_samples, &exp_resumed_100);

    Ok((within_one_tick, stereo_preserved))
}

fn run() -> Result<(), String> {
    let root = repo_root()?;
    let corpus_dir = root.join("target/corpus");
    let entries = load_valid_corpus_entries(&corpus_dir)?;
    let (song_a, song_b) = find_two_stereo_distinct_songs(&entries)?;

    let ten_load = prove_ten_loads_while_playing_zero_alloc_zero_free(&entries)?;
    let (at60_frame0, mid_exact, second_exact) =
        prove_stereo_frame0_mid_and_second_song(song_a, song_b)?;
    let (rate_within_tick, stereo_across_rate) = prove_rate_recovery_and_sticky_stereo(song_a)?;
    let (read_frame0, read_mid, read_second) =
        prove_interpolation_frame0_mid_and_second_song(song_a, song_b)?;
    let (mod_filter_frame0, mod_filter_mid, mod_filter_second) =
        prove_mod_filter_frame0_mid_and_second_song(&entries)?;
    let (later_song, missing_song) = prove_later_song_and_missing_song_loads(&entries)?;
    let play_as_openmpt = prove_play_as_openmpt_exact()?;

    let summary = format!(
        "TRANSPORT_AUDIO_PROOFS_SUMMARY={{\"songsLoadedWhilePlaying\":{},\"allocatedBytes\":{},\"deallocatedBytes\":{},\"retiredEngines\":{},\"callbacksMeasured\":{},\"rateRecoveryWithinOneTick\":{},\"stereoAt60FromFrameZero\":{},\"stereoChangedMidSongExact\":{},\"stereoPersistedToSecondSongExact\":{},\"stereoPreservedAcrossRateChange\":{},\"interpolationFromFrameZeroExact\":{read_frame0},\"interpolationChangedMidSongExact\":{read_mid},\"interpolationPersistedToSecondSongExact\":{read_second},\"modFilterFromFrameZeroExact\":{mod_filter_frame0},\"modFilterChangedMidSongExact\":{mod_filter_mid},\"modFilterPersistedToSecondSongExact\":{mod_filter_second},\"laterSongLoadedExact\":{later_song},\"missingSongPlaysFirst\":{missing_song},\"playAsOpenmptExact\":{play_as_openmpt}}}",
        ten_load.songs_loaded,
        ten_load.allocated_bytes,
        ten_load.deallocated_bytes,
        ten_load.retired_engines,
        ten_load.callbacks_measured,
        rate_within_tick,
        at60_frame0,
        mid_exact,
        second_exact,
        stereo_across_rate,
    );
    writeln!(std::io::stdout(), "{summary}")
        .map_err(|err| format!("failed to write audio proofs summary: {err}"))?;

    if ten_load.songs_loaded != 10
        || ten_load.allocated_bytes != 0
        || ten_load.deallocated_bytes != 0
        || !rate_within_tick
        || !at60_frame0
        || !mid_exact
        || !second_exact
        || !stereo_across_rate
        || !read_frame0
        || !read_mid
        || !read_second
        || !mod_filter_frame0
        || !mod_filter_mid
        || !mod_filter_second
        || !later_song
        || !missing_song
        || !play_as_openmpt
    {
        return Err(format!(
            "one or more transport audio proofs failed: {summary}"
        ));
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(std::io::stderr(), "transport_audio_proofs FAILED: {err}");
            ExitCode::FAILURE
        }
    }
}
