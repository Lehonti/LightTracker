#![forbid(unsafe_code)]

mod common;
#[path = "common/s3m.rs"]
mod s3m;

use core::sync::atomic::AtomicBool;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use lighttracker_app::{
    DesktopBusState, Effect, MediaControlsPort, Message, Model, NowPlayingSnapshot, RepeatMode,
    StateStoreError, StateStorePort, StoredSession, Volume, update,
};
use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{
    INTERPOLATION_DEFAULT, InterpolationMode, MOD_FILTER_DEFAULT, ModFilter, PLAY_AS_DEFAULT,
    PlayAs, PlaybackMode, READ_FORMATS, STEREO_SEPARATION_NEUTRAL, Song,
};
use lighttracker_gtk::io_worker::{IoDelayHooks, prepare_song_blocking};
use lighttracker_gtk::song_render::{ExportedSong, export_blocking};
use lighttracker_gtk::{APP_ID, GlibMprisPort, OsStateStore, install_desktop_files};
use lighttracker_transport::{
    AudioStreamConfig, NativeTransport, OutputSampleFormat, RecordingAudioOutput, ToTransport,
    TransportConfig, TransportReport,
};
use lighttracker_wav::{DITHER_SEED, EXPORT_BLOCK_FRAMES, EXPORT_RATE, WavStreamWriter};

use crate::common::build_two_song_xm;

fn write_stdout(line: &str) {
    let mut out = io::stdout().lock();
    match writeln!(out, "{line}") {
        Ok(()) | Err(_) => {}
    }
}

fn write_stderr(line: &str) {
    let mut err = io::stderr().lock();
    match writeln!(err, "{line}") {
        Ok(()) | Err(_) => {}
    }
}

fn repo_root() -> Result<PathBuf, String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| String::from("could not locate workspace root"))
}

fn make_temp_dir(prefix: &str) -> Result<PathBuf, String> {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0_u128, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|err| format!("failed to create {}: {err}", dir.display()))?;
    Ok(dir)
}

fn snapshot_dir_tree(dir: &Path) -> BTreeMap<PathBuf, u64> {
    let mut map = BTreeMap::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.is_dir() {
                for (k, v) in snapshot_dir_tree(&path) {
                    map.insert(k, v);
                }
            } else {
                map.insert(path, meta.len());
            }
        }
    }
    map
}

fn run_crash_writer_child(base_dir: &Path) -> ExitCode {
    let store = OsStateStore::in_base_dir(base_dir.to_path_buf());
    let mut toggle = false;
    loop {
        let sep_raw = if toggle { 60.0 } else { 140.0 };
        toggle = !toggle;
        let (seeded, _) = update(Model::new(), Message::StereoSeparationSet(sep_raw));
        let session = StoredSession {
            version: 1,
            entries: vec![PathBuf::from("/tmp/sample-track.xm")],
            current_index: Some(0),
            repeat: RepeatMode::All,
            volume: Volume::FULL,
            stereo_separation: seeded.stereo_separation,
            interpolation: if toggle {
                InterpolationMode::Cubic
            } else {
                InterpolationMode::None
            },
            mod_filter: if toggle {
                ModFilter::A500
            } else {
                ModFilter::A1200
            },
            play_as: if toggle {
                PlayAs::Openmpt
            } else {
                PlayAs::Tracker
            },
            subsong: usize::from(toggle),
            export_format: ExportFormat::Wav,
        };
        if store.save(&session).is_err() {
            return ExitCode::FAILURE;
        }
    }
}

fn run_no_bus_play_child(song_path: &Path) -> Result<(), String> {
    let (msg_tx, _msg_rx) = async_channel::unbounded();
    let (mut mpris, bus_state) = GlibMprisPort::connect("org.mpris.MediaPlayer2.lt_nobus", msg_tx);
    if !matches!(bus_state, DesktopBusState::Unavailable { .. }) {
        return Err(format!(
            "expected Unavailable bus without DBUS_SESSION_BUS_ADDRESS, got {bus_state:?}"
        ));
    }
    mpris.publish(&NowPlayingSnapshot {
        title: Some(String::from("Short")),
        duration_secs: 0.2,
        position_secs: 0.0,
        playing: true,
        can_play: true,
        can_pause: true,
        can_next: false,
        can_previous: false,
    });
    drop(mpris);

    let bytes = fs::read(song_path)
        .map_err(|err| format!("failed to read {}: {err}", song_path.display()))?;
    let cfg = AudioStreamConfig {
        sample_rate: 48_000,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let (out, driver) = RecordingAudioOutput::new_manual(cfg);
    let mut transport =
        NativeTransport::spawn(Box::new(out), TransportConfig::default(), Box::new(|_| {}))
            .map_err(|err| format!("transport spawn failed: {err}"))?;
    let seq = transport
        .send(ToTransport::Load {
            id: 1,
            bytes: Arc::from(bytes.into_boxed_slice()),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| err.to_string())?;
    transport.wait_processed(seq);
    let play_seq = transport
        .send(ToTransport::Play)
        .map_err(|err| err.to_string())?;
    transport.wait_processed(play_seq);

    let mut saw_ended = false;
    for _ in 0..20_000 {
        let _ = driver
            .pump_f32_frames(512)
            .map_err(|err| format!("pump failed: {err}"))?;
        for report in transport.poll_reports() {
            if matches!(report, TransportReport::Ended { id: 1, .. }) {
                saw_ended = true;
            }
        }
        if saw_ended {
            break;
        }
    }
    if !saw_ended {
        return Err(String::from("no-bus child did not reach Ended report"));
    }
    Ok(())
}

fn build_short_xm() -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"Extended Module: ");
    let mut title = [b' '; 20];
    title[..5].copy_from_slice(b"Short");
    buf.extend_from_slice(&title);
    buf.push(0x1a);
    let mut tracker = [b' '; 20];
    tracker[..19].copy_from_slice(b"FastTracker v2.00  ");
    buf.extend_from_slice(&tracker);
    buf.extend_from_slice(&0x0104_u16.to_le_bytes());
    buf.extend_from_slice(&276_u32.to_le_bytes());
    buf.extend_from_slice(&1_u16.to_le_bytes());
    buf.extend_from_slice(&0_u16.to_le_bytes());
    buf.extend_from_slice(&4_u16.to_le_bytes());
    buf.extend_from_slice(&1_u16.to_le_bytes());
    buf.extend_from_slice(&0_u16.to_le_bytes());
    buf.extend_from_slice(&1_u16.to_le_bytes());
    buf.extend_from_slice(&1_u16.to_le_bytes());
    buf.extend_from_slice(&250_u16.to_le_bytes());
    buf.extend_from_slice(&[0_u8; 256]);
    buf.extend_from_slice(&9_u32.to_le_bytes());
    buf.push(0);
    buf.extend_from_slice(&4_u16.to_le_bytes());
    let packed = vec![0x80_u8; 4 * 4];
    let packed_len = u16::try_from(packed.len()).unwrap_or(0);
    buf.extend_from_slice(&packed_len.to_le_bytes());
    buf.extend_from_slice(&packed);
    buf
}

fn render_reference_wav_bytes(
    song_path: &Path,
    subsong: usize,
    interpolation: InterpolationMode,
    mod_filter: ModFilter,
    play_as: PlayAs,
) -> Result<Vec<u8>, String> {
    let bytes = fs::read(song_path).map_err(|err| err.to_string())?;
    let song = Song::open_with(&bytes, play_as).map_err(|err| err.to_string())?;
    let rate = f64::from(EXPORT_RATE);
    let pass = song
        .measure_subsong_pass(subsong, rate)
        .map_err(|err| err.to_string())?;
    let total = pass.frames();
    let mut engine = song
        .engine_for_subsong(subsong, rate, PlaybackMode::Pass, Some(&pass))
        .map_err(|err| err.to_string())?;
    engine
        .set_stereo_separation(STEREO_SEPARATION_NEUTRAL)
        .map_err(|err| err.to_string())?;
    engine.set_interpolation(interpolation);
    engine.set_mod_filter(mod_filter);
    let mut writer = WavStreamWriter::new(EXPORT_RATE, DITHER_SEED, Some(total))
        .map_err(|err| err.to_string())?;
    let mut out = Vec::new();
    out.extend_from_slice(&writer.header().map_err(|err| err.to_string())?);
    let mut left = vec![0.0_f32; EXPORT_BLOCK_FRAMES];
    let mut right = vec![0.0_f32; EXPORT_BLOCK_FRAMES];
    let mut pcm = Vec::with_capacity(EXPORT_BLOCK_FRAMES.saturating_mul(4));
    let block_u64 = u64::try_from(EXPORT_BLOCK_FRAMES).unwrap_or(u64::MAX);
    let mut done = 0_u64;
    while done < total {
        let n_u64 = total.saturating_sub(done).min(block_u64);
        let n = usize::try_from(n_u64).unwrap_or(EXPORT_BLOCK_FRAMES);
        engine
            .render(&mut left, &mut right, n, 0)
            .map_err(|err| err.to_string())?;
        pcm.clear();
        let (Some(sl), Some(sr)) = (left.get(..n), right.get(..n)) else {
            return Err(String::from("slice shorter than block"));
        };
        writer
            .write_block_into(sl, sr, &mut pcm)
            .map_err(|err| err.to_string())?;
        out.extend_from_slice(&pcm);
        done = done.saturating_add(n_u64);
    }
    writer.finish().map_err(|err| err.to_string())?;
    Ok(out)
}

fn check_desktop_install_and_mime(
    tmp_root: &Path,
) -> Result<(usize, bool, usize, Vec<String>), String> {
    let real_home_share = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join(".local/share"));
    let home_before = real_home_share
        .as_deref()
        .map(snapshot_dir_tree)
        .unwrap_or_default();

    let priv_data = tmp_root.join("xdg-data");
    let gtk_bin = std::env::var_os("LIGHTTRACKER_GTK_BIN").map(PathBuf::from);
    let reported_files = if let Some(bin) = gtk_bin.filter(|p| p.is_file()) {
        let out = Command::new(&bin)
            .arg("--install-desktop")
            .env("XDG_DATA_HOME", &priv_data)
            .output()
            .map_err(|err| format!("failed to run {}: {err}", bin.display()))?;
        if !out.status.success() {
            return Err(format!(
                "--install-desktop exited {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count()
    } else {
        install_desktop_files(&priv_data, "lighttracker-gtk")?.len()
    };

    let home_after = real_home_share
        .as_deref()
        .map(snapshot_dir_tree)
        .unwrap_or_default();
    let real_home_unchanged = home_before == home_after;

    let sample_dir = tmp_root.join("mime-samples");
    fs::create_dir_all(&sample_dir).map_err(|err| err.to_string())?;
    let xdg_data_dirs = format!("{}:/usr/local/share:/usr/share", priv_data.display());
    let desktop_id = format!("{APP_ID}.desktop");

    let mut offered = 0_usize;
    let mut missing = Vec::new();
    for desc in &READ_FORMATS {
        let sample = sample_dir.join(format!("sample{}", desc.extension()));
        // Non-empty bytes avoid shared-mime-info's application/x-zerosize override.
        fs::write(&sample, b"LIGHTTRACKER-MIME-PROBE-BYTES\n").map_err(|err| err.to_string())?;

        let info = Command::new("gio")
            .args(["info", "-a", "standard::content-type"])
            .arg(&sample)
            .env("XDG_DATA_HOME", &priv_data)
            .env("XDG_DATA_DIRS", &xdg_data_dirs)
            .output()
            .map_err(|err| format!("gio info failed: {err}"))?;
        if !info.status.success() {
            return Err(format!(
                "gio info exited {}: {}",
                info.status,
                String::from_utf8_lossy(&info.stderr)
            ));
        }
        let info_out = String::from_utf8_lossy(&info.stdout);
        let detected_mime = info_out
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("standard::content-type:")
                    .map(str::trim)
            })
            .ok_or_else(|| {
                format!(
                    "gio info returned no content-type for {}: {info_out}",
                    desc.extension()
                )
            })?;

        let mime_query = Command::new("gio")
            .args(["mime", detected_mime])
            .env("XDG_DATA_HOME", &priv_data)
            .env("XDG_DATA_DIRS", &xdg_data_dirs)
            .output()
            .map_err(|err| format!("gio mime failed: {err}"))?;
        if !mime_query.status.success() {
            return Err(format!(
                "gio mime {detected_mime} exited {}: {}",
                mime_query.status,
                String::from_utf8_lossy(&mime_query.stderr)
            ));
        }
        let mime_out = String::from_utf8_lossy(&mime_query.stdout);
        if mime_out.contains(&desktop_id) {
            offered = offered.saturating_add(1);
        } else {
            missing.push(format!("{} ({detected_mime})", desc.extension()));
        }
    }

    Ok((reported_files, real_home_unchanged, offered, missing))
}

fn check_atomic_session_crash_safety(tmp_root: &Path) -> Result<bool, String> {
    let base = tmp_root.join("atomic-store");
    let store = OsStateStore::in_base_dir(base.clone());
    let initial = StoredSession::from_model(&Model::new());
    store.save(&initial).map_err(|err| err.to_string())?;

    let self_exe = std::env::current_exe().map_err(|err| err.to_string())?;
    let mut child_writes_observed = 0_usize;
    for _ in 0..8 {
        let mut child = Command::new(&self_exe)
            .arg("--crash-writer-child")
            .arg(&base)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| format!("failed to spawn crash writer child: {err}"))?;
        std::thread::sleep(Duration::from_millis(25));
        let _ = child.kill();
        let _ = child.wait();

        let loaded = store
            .load()
            .map_err(|err| format!("session.json corrupted after SIGKILL: {err}"))?;
        let Some(sess) = loaded else {
            return Err(String::from("session.json disappeared after SIGKILL"));
        };
        let sep = sess.stereo_separation.as_f64();
        let is_child_val =
            sep.to_bits() == 60.0_f64.to_bits() || sep.to_bits() == 140.0_f64.to_bits();
        if is_child_val {
            child_writes_observed = child_writes_observed.saturating_add(1);
        }
        let ok_val = sep.to_bits() == 100.0_f64.to_bits() || is_child_val;
        if !ok_val {
            return Err(format!("unexpected stereo value after kill: {sep}"));
        }
    }
    if child_writes_observed == 0 {
        return Err(String::from(
            "crash writer child never completed a write before SIGKILL",
        ));
    }

    let corrupt_dir = tmp_root.join("corrupt-store");
    let corrupt_store = OsStateStore::in_base_dir(corrupt_dir);
    let path = corrupt_store.session_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    fs::write(&path, "{not valid json").map_err(|err| err.to_string())?;
    if !matches!(corrupt_store.load(), Err(StateStoreError::Corrupt(_))) {
        return Err(String::from(
            "corrupt session.json must return StateStoreError::Corrupt",
        ));
    }

    Ok(true)
}

fn check_no_bus_child(tmp_root: &Path) -> Result<(i32, usize), String> {
    let short_xm = tmp_root.join("short.xm");
    fs::write(&short_xm, build_short_xm()).map_err(|err| err.to_string())?;
    let empty_runtime = tmp_root.join("no-bus-runtime");
    fs::create_dir_all(&empty_runtime).map_err(|err| err.to_string())?;

    let self_exe = std::env::current_exe().map_err(|err| err.to_string())?;
    let out = Command::new(&self_exe)
        .arg("--no-bus-play-child")
        .arg(&short_xm)
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env("XDG_RUNTIME_DIR", &empty_runtime)
        .output()
        .map_err(|err| format!("failed to run no-bus child: {err}"))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let panic_lines = stderr
        .lines()
        .filter(|line| line.contains("panicked at"))
        .count();
    let code = out.status.code().unwrap_or(-1);
    if code != 0 {
        return Err(format!("no-bus child exited {code}: {stderr}"));
    }
    Ok((code, panic_lines))
}

fn drive_model_export(
    model: Model,
    stereo_percent: f64,
    dest_path: PathBuf,
    expect_differs: bool,
) -> Result<(Model, Vec<u8>), String> {
    let (model, _) = update(model, Message::StereoSeparationSet(stereo_percent));
    if model.stereo_separation.as_f64().to_bits() != stereo_percent.to_bits() {
        return Err(format!(
            "expected model stereo {stereo_percent}, got {}",
            model.stereo_separation.as_f64()
        ));
    }
    if model.export_differs_from_live_stereo() != expect_differs {
        return Err(format!(
            "export_differs_from_live_stereo mismatch at {stereo_percent}%"
        ));
    }
    let (model, effects) = update(model, Message::ExportRequested);
    let dialog_id = effects
        .into_iter()
        .find_map(|eff| {
            if let Effect::OpenExportSaveDialog { dialog_id, .. } = eff {
                Some(dialog_id)
            } else {
                None
            }
        })
        .ok_or_else(|| String::from("ExportRequested did not emit OpenExportSaveDialog"))?;
    let (model, effects) = update(
        model,
        Message::ExportDestinationChosen {
            dialog_id,
            dest_path,
        },
    );
    let (job_id, src, subsong, dst, interpolation, mod_filter, play_as, format) = effects
        .into_iter()
        .find_map(|eff| {
            if let Effect::Export {
                job_id,
                source_path,
                subsong,
                dest_path,
                interpolation,
                mod_filter,
                play_as,
                format,
            } = eff
            {
                Some((
                    job_id,
                    source_path,
                    subsong,
                    dest_path,
                    interpolation,
                    mod_filter,
                    play_as,
                    format,
                ))
            } else {
                None
            }
        })
        .ok_or_else(|| String::from("ExportDestinationChosen did not emit Effect::Export"))?;
    if interpolation != model.interpolation
        || mod_filter != model.mod_filter
        || play_as != model.play_as
    {
        return Err(format!(
            "export uses ({interpolation:?}, {mod_filter:?}, {play_as:?}) while listener hears ({:?}, {:?}, {:?})",
            model.interpolation, model.mod_filter, model.play_as
        ));
    }
    let cancel = AtomicBool::new(false);
    let outcome = export_blocking(
        &ExportedSong {
            source: &src,
            subsong,
            interpolation,
            mod_filter,
            play_as,
            format,
        },
        &dst,
        &cancel,
        |_| {},
    )
    .map_err(|err| err.to_string());
    let (model, _) = update(model, Message::ExportFinished { job_id, outcome });
    let (model, _) = update(model, Message::ExportDismissed);
    let bytes = fs::read(&dst).map_err(|err| format!("failed to read {}: {err}", dst.display()))?;
    Ok((model, bytes))
}

fn check_wav_export_parity(
    root: &Path,
    tmp_root: &Path,
) -> Result<(bool, usize, usize, bool), String> {
    let stereo_path = tmp_root.join("showcase-stereo.s3m");
    let mono_path = tmp_root.join("showcase-mono.s3m");
    fs::write(
        &stereo_path,
        s3m::build_showcase_s3m("Showcase Stereo", 0x2100, 2, true, "Showcase Lead"),
    )
    .map_err(|err| err.to_string())?;
    fs::write(
        &mono_path,
        s3m::build_showcase_s3m("Showcase Mono", 0x1320, 2, false, "Chip Square"),
    )
    .map_err(|err| err.to_string())?;
    let corpus_songs = [stereo_path, mono_path];
    let cli_bin = cli_bin(root);

    let mut export_at_60_matches_100 = true;
    let mut verified_count = 0_usize;
    let mut mismatches = 0_usize;
    let mut cubic_followed = true;

    for (idx, song_path) in corpus_songs.iter().enumerate() {
        let (model, effects) = update(
            Model::new(),
            Message::PathsScanned {
                scan_epoch: 0,
                paths: vec![song_path.clone()],
                empty_dir: false,
                error: None,
            },
        );
        let load_id = effects
            .into_iter()
            .find_map(|eff| {
                if let Effect::PrepareSong { load_id, .. } = eff {
                    Some(load_id)
                } else {
                    None
                }
            })
            .ok_or_else(|| String::from("PathsScanned did not emit PrepareSong"))?;
        let prepared = prepare_song_blocking(
            song_path,
            EXPORT_RATE,
            0,
            PLAY_AS_DEFAULT,
            &IoDelayHooks::default(),
        );
        let (model, _) = update(
            model,
            Message::SongPrepared {
                load_id,
                outcome: prepared,
            },
        );

        let wav_60 = tmp_root.join(format!("gtk-export-{idx}-60.wav"));
        let wav_100 = tmp_root.join(format!("gtk-export-{idx}-100.wav"));
        let (model, bytes_60) = drive_model_export(model, 60.0, wav_60, true)?;
        let (model, bytes_100) = drive_model_export(model, 100.0, wav_100, false)?;
        if bytes_60 != bytes_100 || bytes_60.len() <= 44 {
            export_at_60_matches_100 = false;
        }
        if model.interpolation != INTERPOLATION_DEFAULT {
            return Err(format!(
                "a fresh player reads with {:?}",
                model.interpolation
            ));
        }
        let (model, _) = update(model, Message::InterpolationSet(InterpolationMode::Cubic));
        let wav_cubic = tmp_root.join(format!("gtk-export-{idx}-cubic.wav"));
        let (_model, bytes_cubic) = drive_model_export(model, 100.0, wav_cubic, false)?;
        if bytes_cubic
            != render_reference_wav_bytes(
                song_path,
                0,
                InterpolationMode::Cubic,
                MOD_FILTER_DEFAULT,
                PLAY_AS_DEFAULT,
            )?
            || bytes_cubic == bytes_100
        {
            cubic_followed = false;
        }

        let cli_bytes = if let Some(ref bin) = cli_bin {
            let cli_wav = tmp_root.join(format!("cli-render-{idx}.wav"));
            let out = Command::new(bin)
                .args(["render"])
                .arg(song_path)
                .args(["--output"])
                .arg(&cli_wav)
                .output()
                .map_err(|err| format!("CLI render failed: {err}"))?;
            if !out.status.success() {
                return Err(format!(
                    "CLI render exited {}: {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
            fs::read(&cli_wav).map_err(|err| err.to_string())?
        } else {
            render_reference_wav_bytes(
                song_path,
                0,
                INTERPOLATION_DEFAULT,
                MOD_FILTER_DEFAULT,
                PLAY_AS_DEFAULT,
            )?
        };

        if bytes_60 != cli_bytes || bytes_100 != cli_bytes {
            mismatches = mismatches.saturating_add(1);
        }
        verified_count = verified_count.saturating_add(1);
    }

    Ok((
        export_at_60_matches_100,
        verified_count,
        mismatches,
        cubic_followed,
    ))
}

fn cli_bin(root: &Path) -> Option<PathBuf> {
    std::env::var_os("LIGHTTRACKER_CLI_BIN")
        .map(PathBuf::from)
        .or_else(|| {
            let staged = root.join("target/verify-bins/lighttracker");
            staged.is_file().then_some(staged)
        })
}

fn check_cli_format_parity(root: &Path, tmp_root: &Path) -> Result<(usize, usize), String> {
    let bin = cli_bin(root).ok_or_else(|| {
        String::from(
            "the CLI binary is needed: set LIGHTTRACKER_CLI_BIN or stage target/verify-bins",
        )
    })?;
    let song = tmp_root.join("showcase-mono.s3m");
    fs::write(
        &song,
        s3m::build_showcase_s3m("Showcase Mono", 0x1320, 2, false, "Chip Square"),
    )
    .map_err(|err| err.to_string())?;
    let (mut compared, mut mismatches) = (0_usize, 0_usize);
    for format in [ExportFormat::Flac, ExportFormat::Mp3, ExportFormat::Ogg] {
        let ext = format.extension();
        let gtk = tmp_root.join(format!("gtk-format{ext}"));
        let exported = ExportedSong {
            source: &song,
            subsong: 0,
            interpolation: INTERPOLATION_DEFAULT,
            mod_filter: MOD_FILTER_DEFAULT,
            play_as: PLAY_AS_DEFAULT,
            format,
        };
        export_blocking(&exported, &gtk, &AtomicBool::new(false), |_| {})
            .map_err(|err| err.to_string())?;
        let cli = tmp_root.join(format!("cli-format{ext}"));
        let mut render = Command::new(&bin);
        render.arg("render").arg(&song).arg("--output").arg(&cli);
        if format != ExportFormat::Flac {
            render.args(["--to", format.key()]);
        }
        let out = render
            .output()
            .map_err(|err| format!("CLI render failed: {err}"))?;
        if !out.status.success() {
            return Err(format!(
                "CLI render to {} exited {}: {}",
                format.name(),
                out.status,
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        let (gtk_bytes, cli_bytes) = (
            fs::read(&gtk).map_err(|err| err.to_string())?,
            fs::read(&cli).map_err(|err| err.to_string())?,
        );
        if gtk_bytes != cli_bytes || gtk_bytes.len() < 1_024 {
            mismatches = mismatches.saturating_add(1);
        }
        compared = compared.saturating_add(1);
    }
    Ok((compared, mismatches))
}

fn ready_with(model: Model, effects: Vec<Effect>, path: &Path) -> Result<Model, String> {
    let (load_id, subsong, play_as) = effects
        .into_iter()
        .find_map(|eff| {
            if let Effect::PrepareSong {
                load_id,
                subsong,
                play_as,
                ..
            } = eff
            {
                Some((load_id, subsong, play_as))
            } else {
                None
            }
        })
        .ok_or_else(|| String::from("no PrepareSong"))?;
    let outcome = prepare_song_blocking(
        path,
        EXPORT_RATE,
        subsong,
        play_as,
        &IoDelayHooks::default(),
    );
    let (model, _) = update(model, Message::SongPrepared { load_id, outcome });
    Ok(model)
}

fn check_subsong_export(tmp_root: &Path) -> Result<bool, String> {
    let path = tmp_root.join("two-songs.xm");
    fs::write(&path, build_two_song_xm()).map_err(|err| err.to_string())?;
    let (model, effects) = update(
        Model::new(),
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![path.clone()],
            empty_dir: false,
            error: None,
        },
    );
    let model = ready_with(model, effects, &path)?;
    let (model, first) = drive_model_export(model, 100.0, tmp_root.join("song-1.wav"), false)?;
    let (model, effects) = update(model, Message::NextSubsongRequested);
    let model = ready_with(model, effects, &path)?;
    let named = matches!(
        model.loaded,
        lighttracker_app::LoadedState::Ready(ref ready)
            if ready.subsong == 1
                && ready.subsongs == 2
                && ready.suggested_file_name(ExportFormat::Wav) == "two-songs (song 2).wav"
    );
    let (_, second) = drive_model_export(model, 100.0, tmp_root.join("song-2.wav"), false)?;
    let reference = render_reference_wav_bytes(
        &path,
        1,
        INTERPOLATION_DEFAULT,
        MOD_FILTER_DEFAULT,
        PLAY_AS_DEFAULT,
    )?;
    Ok(named && second == reference && second != first)
}

fn build_mod_filter_song() -> Vec<u8> {
    let mut bytes = vec![0_u8; 20 + 31 * 30 + 2 + 128 + 4 + 64 * 4 * 4 + 64];
    let put = |buf: &mut [u8], at: usize, src: &[u8]| {
        if let Some(dst) = buf.get_mut(at..at + src.len()) {
            dst.copy_from_slice(src);
        }
    };
    put(&mut bytes, 0, b"Amiga Test");
    put(&mut bytes, 20 + 22, &[0, 32, 0, 64, 0, 0, 0, 32]);
    put(&mut bytes, 20 + 31 * 30, &[1, 127]);
    put(&mut bytes, 20 + 31 * 30 + 2 + 128, b"M.K.");
    let pat = 20 + 31 * 30 + 2 + 128 + 4;
    // Row 0 ch 0: C-3 + E00 (LED on); row 2 ch 0: D00 break.
    put(&mut bytes, pat, &[0x00, 0xd6, 0x1e, 0x00]);
    put(&mut bytes, pat + 2 * 16, &[0x00, 0x00, 0x0d, 0x00]);
    let pcm_at = pat + 64 * 4 * 4;
    for i in 0..64 {
        if let Some(slot) = bytes.get_mut(pcm_at + i) {
            *slot = if i % 4 < 2 { 100 } else { 156 };
        }
    }
    bytes
}

fn check_mod_filter_export(tmp_root: &Path) -> Result<bool, String> {
    let path = tmp_root.join("amiga-filter.mod");
    fs::write(&path, build_mod_filter_song()).map_err(|err| err.to_string())?;
    let (model, effects) = update(
        Model::new(),
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![path.clone()],
            empty_dir: false,
            error: None,
        },
    );
    let mut model = ready_with(model, effects, &path)?;
    let mut exports = Vec::new();
    for (idx, amiga) in [ModFilter::Off, ModFilter::A500, ModFilter::A1200]
        .into_iter()
        .enumerate()
    {
        let (next, _) = update(model, Message::ModFilterSet(amiga));
        let out = tmp_root.join(format!("amiga-{idx}.wav"));
        let (next, bytes) = drive_model_export(next, 100.0, out, false)?;
        let expected =
            render_reference_wav_bytes(&path, 0, INTERPOLATION_DEFAULT, amiga, PLAY_AS_DEFAULT)?;
        if bytes != expected {
            return Ok(false);
        }
        exports.push(bytes);
        model = next;
    }
    Ok(matches!(
        exports.as_slice(),
        [off, a500, a1200] if off != a500 && a500 != a1200 && off != a1200
    ))
}

fn build_play_as_xm() -> Vec<u8> {
    let mut out = vec![0_u8; 336];
    let put = |buf: &mut [u8], at: usize, src: &[u8]| {
        if let Some(dst) = buf.get_mut(at..at + src.len()) {
            dst.copy_from_slice(src);
        }
    };
    put(&mut out, 0, b"Extended Module: ");
    put(&mut out, 17, b"Play as");
    put(&mut out, 37, &[0x1a]);
    put(&mut out, 38, b"FastTracker v2.00   ");
    put(&mut out, 58, &0x0104_u16.to_le_bytes());
    put(&mut out, 60, &276_u32.to_le_bytes());
    put(&mut out, 64, &1_u16.to_le_bytes());
    put(&mut out, 68, &1_u16.to_le_bytes());
    put(&mut out, 70, &1_u16.to_le_bytes());
    put(&mut out, 72, &1_u16.to_le_bytes());
    put(&mut out, 74, &1_u16.to_le_bytes());
    put(&mut out, 76, &1_u16.to_le_bytes());
    put(&mut out, 78, &122_u16.to_le_bytes());
    out.extend_from_slice(&9_u32.to_le_bytes());
    out.push(0);
    out.extend_from_slice(&8_u16.to_le_bytes());
    out.extend_from_slice(&10_u16.to_le_bytes());
    out.extend_from_slice(&[0x83, 49, 1, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80]);

    let mut inst = vec![0_u8; 263];
    put(&mut inst, 0, &263_u32.to_le_bytes());
    put(&mut inst, 27, &1_u16.to_le_bytes());
    put(&mut inst, 29, &40_u32.to_le_bytes());
    out.extend_from_slice(&inst);

    let mut smp = vec![0_u8; 40];
    put(&mut smp, 0, &128_u32.to_le_bytes());
    put(&mut smp, 8, &128_u32.to_le_bytes());
    put(&mut smp, 12, &[64, 0, 1, 128]);
    out.extend_from_slice(&smp);

    let mut pcm = vec![0_u8; 128];
    put(&mut pcm, 0, &[0x60]);
    put(&mut pcm, 64, &[0x40]);
    out.extend_from_slice(&pcm);
    out
}

fn check_play_as_export(tmp_root: &Path) -> Result<bool, String> {
    let path = tmp_root.join("play-as.xm");
    fs::write(&path, build_play_as_xm()).map_err(|err| err.to_string())?;
    let (model, effects) = update(
        Model::new(),
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![path.clone()],
            empty_dir: false,
            error: None,
        },
    );
    let model = ready_with(model, effects, &path)?;
    let (model, tracker_wav) =
        drive_model_export(model, 100.0, tmp_root.join("play-as-tracker.wav"), false)?;
    let (model, effects) = update(model, Message::PlayAsSet(PlayAs::Openmpt));
    let model = ready_with(model, effects, &path)?;
    let (_, openmpt_wav) =
        drive_model_export(model, 100.0, tmp_root.join("play-as-openmpt.wav"), false)?;
    let ref_tracker = render_reference_wav_bytes(
        &path,
        0,
        INTERPOLATION_DEFAULT,
        MOD_FILTER_DEFAULT,
        PlayAs::Tracker,
    )?;
    let ref_openmpt = render_reference_wav_bytes(
        &path,
        0,
        INTERPOLATION_DEFAULT,
        MOD_FILTER_DEFAULT,
        PlayAs::Openmpt,
    )?;
    Ok(tracker_wav == ref_tracker && openmpt_wav == ref_openmpt && tracker_wav != openmpt_wav)
}

fn run_all() -> Result<(), String> {
    let root = repo_root()?;
    let tmp_root = make_temp_dir("lt-gtk-desktop-int")?;

    let result = (|| -> Result<(), String> {
        let (reported_files, real_home_unchanged, offered, missing) =
            check_desktop_install_and_mime(&tmp_root)?;
        let atomic_crash_safe = check_atomic_session_crash_safety(&tmp_root)?;
        let (no_bus_exit, no_bus_panics) = check_no_bus_child(&tmp_root)?;
        let (export_60_eq_100, export_count, export_mismatches, export_cubic) =
            check_wav_export_parity(&root, &tmp_root)?;
        let export_mod_filter = check_mod_filter_export(&tmp_root)?;
        let export_play_as = check_play_as_export(&tmp_root)?;
        let export_subsong = check_subsong_export(&tmp_root)?;
        let (formats_compared, formats_mismatched) = check_cli_format_parity(&root, &tmp_root)?;

        let missing_json: Vec<String> = missing
            .iter()
            .map(|m| format!("\"{}\"", m.replace('"', "\\\"")))
            .collect();
        write_stdout(&format!(
            "DESKTOP_INTEGRATION_SUMMARY={{\"desktopInstallReportedFiles\":{reported_files},\"realHomeUnchanged\":{real_home_unchanged},\"formatsOfferedByDesktop\":{offered},\"missingDesktopFormats\":[{}],\"atomicSessionCrashSafe\":{atomic_crash_safe},\"mprisNoBusExitCode\":{no_bus_exit},\"mprisNoBusPanicLines\":{no_bus_panics},\"exportAt60Matches100ByteExact\":{export_60_eq_100},\"exportMatchesCliRenderCorpusCount\":{export_count},\"exportMatchesCliRenderMismatches\":{export_mismatches},\"exportFollowsInterpolation\":{export_cubic},\"exportFollowsModFilter\":{export_mod_filter},\"exportFollowsPlayAs\":{export_play_as},\"exportFollowsSubsong\":{export_subsong},\"formatsMatchCliRenderCount\":{formats_compared},\"formatsMatchCliRenderMismatches\":{formats_mismatched}}}",
            missing_json.join(",")
        ));

        if reported_files != 3
            || !real_home_unchanged
            || offered != READ_FORMATS.len()
            || !missing.is_empty()
            || !atomic_crash_safe
            || no_bus_exit != 0
            || no_bus_panics != 0
            || !export_60_eq_100
            || export_count < 2
            || export_mismatches != 0
            || !export_cubic
            || !export_mod_filter
            || !export_play_as
            || !export_subsong
            || formats_compared != 3
            || formats_mismatched != 0
        {
            return Err(String::from(
                "one or more desktop integration checks failed",
            ));
        }
        Ok(())
    })();

    let _ = fs::remove_dir_all(&tmp_root);
    result
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--crash-writer-child") {
        if let Some(dir) = args.get(2) {
            return run_crash_writer_child(Path::new(dir));
        }
        return ExitCode::FAILURE;
    }
    if args.get(1).map(String::as_str) == Some("--no-bus-play-child") {
        let Some(song) = args.get(2) else {
            return ExitCode::FAILURE;
        };
        return match run_no_bus_play_child(Path::new(song)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                write_stderr(&format!("no-bus child failed: {err}"));
                ExitCode::FAILURE
            }
        };
    }

    match run_all() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            write_stderr(&format!("desktop_integration failed: {err}"));
            ExitCode::FAILURE
        }
    }
}
