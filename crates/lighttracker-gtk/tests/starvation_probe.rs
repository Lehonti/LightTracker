#![forbid(unsafe_code)]

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use lighttracker_app::{
    Effect, LoadedState, Message, Model, OutputState, TransportPlayState, update,
};
use lighttracker_engine::{PLAY_AS_DEFAULT, PlaybackMode};
use lighttracker_gtk::io_worker::{IoDelayHooks, prepare_song_blocking};
use lighttracker_transport::{
    AudioOpenError, AudioOutputPort, AudioStreamConfig, AudioStreamHandle, CallbackCore,
    NativeTransport, OutputEvent, OutputSampleFormat, RecordingAudioOutput, ToTransport,
    TransportConfig,
};

const PROBE_RATE: u32 = 48_000;
const PROBE_CHANNELS: u16 = 2;
const PROBE_BLOCK_FRAMES: usize = 512;
const BLOCK_PERIOD_US: u64 = 10_667; // 512 / 48_000 s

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

#[path = "common/s3m.rs"]
mod s3m;

#[derive(Debug, Default)]
struct PacedStats {
    callbacks: usize,
    underruns: usize,
    audible_callbacks: usize,
    silent_while_playing: usize,
    latencies_us: Vec<u64>,
}

struct PacedAudioOutput {
    config: AudioStreamConfig,
    stats: Arc<Mutex<PacedStats>>,
    expect_audible: Arc<AtomicBool>,
}

struct PacedStreamHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl AudioStreamHandle for PacedStreamHandle {
    fn step(&mut self) -> Result<bool, AudioOpenError> {
        Ok(!self.stop.load(Ordering::Acquire))
    }

    fn stream_error(&self) -> Option<String> {
        None
    }
}

impl Drop for PacedStreamHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl AudioOutputPort for PacedAudioOutput {
    fn probe_config(&self) -> Result<AudioStreamConfig, AudioOpenError> {
        Ok(self.config)
    }

    fn start_stream(
        &mut self,
        config: AudioStreamConfig,
        mut core: CallbackCore,
    ) -> Result<Box<dyn AudioStreamHandle>, AudioOpenError> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let stats = Arc::clone(&self.stats);
        let expect_audible = Arc::clone(&self.expect_audible);
        let channels = usize::from(config.channels);
        let period = Duration::from_micros(BLOCK_PERIOD_US);

        let join = thread::Builder::new()
            .name(String::from("lt-audio-rt"))
            .spawn(move || {
                let mut buf = vec![0.0_f32; PROBE_BLOCK_FRAMES.saturating_mul(channels)];
                let mut next_tick = Instant::now();
                while !stop_bg.load(Ordering::Acquire) {
                    let t0 = Instant::now();
                    core.render_into_f32(&mut buf);
                    let elapsed = t0.elapsed();
                    let elapsed_us = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
                    let peak = buf.iter().fold(0.0_f32, |acc, &s| acc.max(s.abs()));

                    {
                        let mut guard = stats.lock().unwrap_or_else(PoisonError::into_inner);
                        guard.callbacks = guard.callbacks.saturating_add(1);
                        if elapsed_us > BLOCK_PERIOD_US {
                            guard.underruns = guard.underruns.saturating_add(1);
                        }
                        if peak > 1e-4_f32 {
                            guard.audible_callbacks = guard.audible_callbacks.saturating_add(1);
                        } else if expect_audible.load(Ordering::Acquire) {
                            guard.silent_while_playing =
                                guard.silent_while_playing.saturating_add(1);
                        }
                        guard.latencies_us.push(elapsed_us);
                    }

                    next_tick += period;
                    let now = Instant::now();
                    if next_tick > now {
                        thread::sleep(next_tick.saturating_duration_since(now));
                    } else {
                        next_tick = now;
                    }
                }
            })
            .map_err(|err| AudioOpenError::Unavailable(err.to_string()))?;

        Ok(Box::new(PacedStreamHandle {
            stop,
            join: Some(join),
        }))
    }
}

fn percentile_us(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = sorted.len().saturating_sub(1).saturating_mul(pct) / 100;
    sorted.get(idx).copied().unwrap_or(0)
}

fn run_main_thread_freeze_probe(song_bytes: &[u8]) -> Result<(usize, usize, usize), String> {
    let stats = Arc::new(Mutex::new(PacedStats::default()));
    let expect_audible = Arc::new(AtomicBool::new(false));
    let output = PacedAudioOutput {
        config: AudioStreamConfig {
            sample_rate: PROBE_RATE,
            channels: PROBE_CHANNELS,
            sample_format: OutputSampleFormat::F32,
        },
        stats: Arc::clone(&stats),
        expect_audible: Arc::clone(&expect_audible),
    };
    let mut transport = NativeTransport::spawn(
        Box::new(output),
        TransportConfig::default(),
        Box::new(|_| {}),
    )
    .map_err(|err| format!("failed to spawn paced transport: {err}"))?;

    let load_seq = transport
        .send(ToTransport::Load {
            id: 1,
            bytes: Arc::from(song_bytes.to_vec().into_boxed_slice()),
            mode: PlaybackMode::Loop,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| err.to_string())?;
    transport.wait_processed(load_seq);
    let play_seq = transport
        .send(ToTransport::Play)
        .map_err(|err| err.to_string())?;
    transport.wait_processed(play_seq);

    let wait_start = Instant::now();
    while wait_start.elapsed() < Duration::from_secs(3) {
        let audible = stats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .audible_callbacks;
        if audible >= 5 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let pre_audible = stats
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .audible_callbacks;
    if pre_audible < 5 {
        return Err(format!(
            "audio was not audible before freeze (audible_callbacks={pre_audible})"
        ));
    }

    {
        let mut g = stats.lock().unwrap_or_else(PoisonError::into_inner);
        g.callbacks = 0;
        g.underruns = 0;
        g.audible_callbacks = 0;
        g.silent_while_playing = 0;
        g.latencies_us.clear();
    }
    expect_audible.store(true, Ordering::Release);

    thread::sleep(Duration::from_millis(1_050));
    expect_audible.store(false, Ordering::Release);

    let (callbacks, underruns, audible_during_freeze) = {
        let g = stats.lock().unwrap_or_else(PoisonError::into_inner);
        (g.callbacks, g.underruns, g.audible_callbacks)
    };
    let drained = transport.poll_reports();
    drop(transport);

    if callbacks < 70 || audible_during_freeze < 60 || drained.is_empty() {
        return Err(format!(
            "1s freeze probe invalid (callbacks={callbacks}, audible={audible_during_freeze}, drained={})",
            drained.len()
        ));
    }
    Ok((callbacks, underruns, audible_during_freeze))
}

struct DelayGateGuard(Arc<(Mutex<bool>, Condvar)>);

impl DelayGateGuard {
    fn release(&self) {
        let mut released = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !*released {
            *released = true;
            self.0.1.notify_all();
        }
    }
}

impl Drop for DelayGateGuard {
    fn drop(&mut self) {
        self.release();
    }
}

fn run_stream_loss_and_build_delay_probe(
    song_path: &Path,
    song_bytes: &[u8],
) -> Result<(bool, usize), String> {
    let cfg48 = AudioStreamConfig {
        sample_rate: 48_000,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let (out, driver) = RecordingAudioOutput::new_manual(cfg48);
    let lost_events = Arc::new(AtomicUsize::new(0));
    let restored_events = Arc::new(AtomicUsize::new(0));
    let lost_cb = Arc::clone(&lost_events);
    let restored_cb = Arc::clone(&restored_events);

    let events: Arc<Mutex<Vec<OutputEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_cb = Arc::clone(&events);

    let delay_gate = Arc::new((Mutex::new(false), Condvar::new()));
    let delay_gate_hook = Arc::clone(&delay_gate);

    let transport = NativeTransport::spawn(
        Box::new(out),
        TransportConfig {
            build_delay_hook: Some(Box::new(move |id| {
                if id == 2 {
                    let mut released = delay_gate_hook
                        .0
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    while !*released {
                        released = delay_gate_hook
                            .1
                            .wait(released)
                            .unwrap_or_else(PoisonError::into_inner);
                    }
                }
            })),
            ..TransportConfig::default()
        },
        Box::new(move |ev| {
            match ev {
                OutputEvent::Lost { .. } => {
                    lost_cb.fetch_add(1, Ordering::Relaxed);
                }
                OutputEvent::Restored { .. } => {
                    restored_cb.fetch_add(1, Ordering::Relaxed);
                }
                OutputEvent::Available { .. } | OutputEvent::Absent { .. } => {}
            }
            events_cb
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(ev);
        }),
    )
    .map_err(|err| err.to_string())?;
    let delay_guard = DelayGateGuard(delay_gate);

    let load1 = transport
        .send(ToTransport::Load {
            id: 1,
            bytes: Arc::from(song_bytes.to_vec().into_boxed_slice()),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| err.to_string())?;
    transport.wait_processed(load1);
    let play1 = transport
        .send(ToTransport::Play)
        .map_err(|err| err.to_string())?;
    transport.wait_processed(play1);

    let mut song1_audible = false;
    for _ in 0..16 {
        let chunk = driver.pump_f32_frames(256).map_err(|err| err.to_string())?;
        if chunk.iter().any(|&s| s.abs() > 1e-6) {
            song1_audible = true;
        }
    }
    if !song1_audible {
        return Err(String::from("song 1 was silent before delayed load"));
    }

    let load2 = transport
        .send(ToTransport::Load {
            id: 2,
            bytes: Arc::from(song_bytes.to_vec().into_boxed_slice()),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| err.to_string())?;
    transport.wait_accepted(load2);
    let mut silent_delay_quanta = 0_usize;
    for _ in 0..4 {
        let chunk = driver.pump_f32_frames(128).map_err(|err| err.to_string())?;
        if chunk.iter().all(|&s| s.to_bits() == 0.0_f32.to_bits()) {
            silent_delay_quanta = silent_delay_quanta.saturating_add(1);
        }
    }
    delay_guard.release();
    transport.wait_processed(load2);
    let play2 = transport
        .send(ToTransport::Play)
        .map_err(|err| err.to_string())?;
    transport.wait_processed(play2);
    let mut song2_audible = false;
    for _ in 0..16 {
        let chunk = driver.pump_f32_frames(256).map_err(|err| err.to_string())?;
        if chunk.iter().any(|&s| s.abs() > 1e-6) {
            song2_audible = true;
        }
    }
    if !song2_audible {
        return Err(String::from("song 2 was silent after build delay"));
    }

    driver.fail_active_stream("simulated USB DAC unplug");
    let wait_lost = Instant::now();
    while lost_events.load(Ordering::Relaxed) == 0 && wait_lost.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(10));
    }

    driver.set_next_config(AudioStreamConfig {
        sample_rate: 44_100,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    });
    let reopen = transport
        .send(ToTransport::ReopenOutput)
        .map_err(|err| err.to_string())?;
    transport.wait_processed(reopen);

    let (model, _) = update(
        Model::new(),
        Message::OutputEvent(OutputEvent::Available {
            sample_rate: 48_000,
            channels: 2,
        }),
    );
    let (model, effects) = update(
        model,
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![song_path.to_path_buf()],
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
        48_000,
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
    let (mut model, _) = update(model, Message::PlayRequested);
    if !matches!(
        model.loaded,
        LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Playing)
    ) {
        return Err(String::from(
            "model did not enter Ready(Playing) before OutputEvent::Lost",
        ));
    }

    let collected = events
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let mut saw_lost_suspended = false;
    let mut saw_restored_state = false;
    let mut recovery_cmds: Vec<ToTransport> = Vec::new();
    for ev in collected {
        let (next, ev_effects) = update(model, Message::OutputEvent(ev));
        model = next;
        if matches!(model.output, OutputState::Lost { .. })
            && matches!(
                model.loaded,
                LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Suspended { .. })
            )
        {
            saw_lost_suspended = true;
        }
        if saw_lost_suspended
            && matches!(
                model.output,
                OutputState::Available {
                    sample_rate: 44_100,
                    ..
                }
            )
        {
            saw_restored_state = true;
            for eff in ev_effects {
                if let Effect::TransportBatch(cmds) = eff {
                    recovery_cmds.extend(cmds);
                }
            }
        }
    }

    if recovery_cmds.is_empty() {
        return Err(String::from(
            "OutputEvent::Restored did not emit recovery TransportBatch",
        ));
    }
    let mut last_recovery_seq = 0_u64;
    for cmd in recovery_cmds {
        last_recovery_seq = transport.send(cmd).map_err(|err| err.to_string())?;
    }
    transport.wait_processed(last_recovery_seq);

    let mut resumed_audible = false;
    for _ in 0..16 {
        let chunk = driver.pump_f32_frames(256).map_err(|err| err.to_string())?;
        if chunk.iter().any(|&s| s.abs() > 1e-6) {
            resumed_audible = true;
        }
    }
    if !resumed_audible {
        return Err(String::from(
            "reopened 44.1 kHz stream produced only silence",
        ));
    }

    let recovered = saw_lost_suspended
        && saw_restored_state
        && resumed_audible
        && restored_events.load(Ordering::Relaxed) >= 1
        && silent_delay_quanta == 4;
    Ok((recovered, silent_delay_quanta))
}

struct OneMinuteStats {
    callbacks: usize,
    underruns: usize,
    audible_callbacks: usize,
    silent_while_playing: usize,
    p50_us: u64,
    p95_us: u64,
    p99_us: u64,
    max_us: u64,
}

fn run_one_minute_census(song_bytes: &[u8]) -> Result<OneMinuteStats, String> {
    let stats = Arc::new(Mutex::new(PacedStats::default()));
    let expect_audible = Arc::new(AtomicBool::new(false));
    let output = PacedAudioOutput {
        config: AudioStreamConfig {
            sample_rate: PROBE_RATE,
            channels: PROBE_CHANNELS,
            sample_format: OutputSampleFormat::F32,
        },
        stats: Arc::clone(&stats),
        expect_audible: Arc::clone(&expect_audible),
    };
    let mut transport = NativeTransport::spawn(
        Box::new(output),
        TransportConfig::default(),
        Box::new(|_| {}),
    )
    .map_err(|err| err.to_string())?;

    let load_seq = transport
        .send(ToTransport::Load {
            id: 1,
            bytes: Arc::from(song_bytes.to_vec().into_boxed_slice()),
            mode: PlaybackMode::Loop,
            song: 0,
            play_as: PLAY_AS_DEFAULT,
        })
        .map_err(|err| err.to_string())?;
    transport.wait_processed(load_seq);
    let play_seq = transport
        .send(ToTransport::Play)
        .map_err(|err| err.to_string())?;
    transport.wait_processed(play_seq);

    let warm_start = Instant::now();
    while warm_start.elapsed() < Duration::from_secs(3) {
        let audible = stats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .audible_callbacks;
        if audible >= 5 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let pre_audible = stats
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .audible_callbacks;
    if pre_audible < 5 {
        return Err(format!(
            "audio was not audible before 60s census (audible_callbacks={pre_audible})"
        ));
    }
    {
        let mut g = stats.lock().unwrap_or_else(PoisonError::into_inner);
        g.callbacks = 0;
        g.underruns = 0;
        g.audible_callbacks = 0;
        g.silent_while_playing = 0;
        g.latencies_us.clear();
    }
    expect_audible.store(true, Ordering::Release);

    let start = Instant::now();
    let mut stereo_step = 0_u32;
    while start.elapsed() < Duration::from_secs(60) {
        let _ = transport.poll_reports();
        if stereo_step % 300 == 150 {
            let pct = if (stereo_step / 300).is_multiple_of(2) {
                60.0
            } else {
                100.0
            };
            let _ = transport.send(ToTransport::StereoSeparation { percent: pct });
        }
        stereo_step = stereo_step.saturating_add(1);
        thread::sleep(Duration::from_millis(16));
    }
    expect_audible.store(false, Ordering::Release);
    drop(transport);

    let mut g = stats.lock().unwrap_or_else(PoisonError::into_inner);
    g.latencies_us.sort_unstable();
    let p50 = percentile_us(&g.latencies_us, 50);
    let p95 = percentile_us(&g.latencies_us, 95);
    let p99 = percentile_us(&g.latencies_us, 99);
    let max = g.latencies_us.last().copied().unwrap_or(0);
    Ok(OneMinuteStats {
        callbacks: g.callbacks,
        underruns: g.underruns,
        audible_callbacks: g.audible_callbacks,
        silent_while_playing: g.silent_while_playing,
        p50_us: p50,
        p95_us: p95,
        p99_us: p99,
        max_us: max,
    })
}

fn run_probe(one_minute: bool) -> Result<(), String> {
    let song_bytes = s3m::build_showcase_s3m("Showcase Stereo", 0x2100, 42, true, "Showcase Lead");
    let song_path =
        std::env::temp_dir().join(format!("lt-starvation-probe-{}.s3m", std::process::id()));
    fs::write(&song_path, &song_bytes)
        .map_err(|err| format!("failed to write {}: {err}", song_path.display()))?;

    let probe_result = (|| -> Result<(), String> {
        let (freeze_cbs, freeze_underruns, freeze_audible) =
            run_main_thread_freeze_probe(&song_bytes)?;
        let (stream_recovered, delay_silent_quanta) =
            run_stream_loss_and_build_delay_probe(&song_path, &song_bytes)?;

        if one_minute {
            let s = run_one_minute_census(&song_bytes)?;
            write_stdout(&format!(
                "STARVATION_PROBE_SUMMARY={{\"starvationMainBlocked1sCallbacks\":{freeze_cbs},\"starvationMainBlocked1sAudibleCallbacks\":{freeze_audible},\"starvationMainBlocked1sUnderruns\":{freeze_underruns},\"starvationDelaySilentQuanta\":{delay_silent_quanta},\"starvationStreamLossRecovered\":{stream_recovered},\"oneMinuteCallbacks\":{},\"oneMinuteAudibleCallbacks\":{},\"oneMinuteSilentWhilePlaying\":{},\"oneMinuteUnderruns\":{},\"oneMinuteP50Us\":{},\"oneMinuteP95Us\":{},\"oneMinuteP99Us\":{},\"oneMinuteMaxUs\":{}}}",
                s.callbacks,
                s.audible_callbacks,
                s.silent_while_playing,
                s.underruns,
                s.p50_us,
                s.p95_us,
                s.p99_us,
                s.max_us,
            ));
            if s.underruns != 0
                || s.callbacks < 5_000
                || s.audible_callbacks < 4_900
                || s.silent_while_playing != 0
            {
                return Err(format!(
                    "60s census failed (cbs={}, audible={}, silent={}, underruns={})",
                    s.callbacks, s.audible_callbacks, s.silent_while_playing, s.underruns
                ));
            }
        } else {
            write_stdout(&format!(
                "STARVATION_PROBE_SUMMARY={{\"starvationMainBlocked1sCallbacks\":{freeze_cbs},\"starvationMainBlocked1sAudibleCallbacks\":{freeze_audible},\"starvationMainBlocked1sUnderruns\":{freeze_underruns},\"starvationDelaySilentQuanta\":{delay_silent_quanta},\"starvationStreamLossRecovered\":{stream_recovered}}}"
            ));
        }

        if freeze_underruns != 0 || !stream_recovered {
            return Err(format!(
                "starvation probe failed (freeze_underruns={freeze_underruns}, stream_recovered={stream_recovered})"
            ));
        }
        Ok(())
    })();
    let _ = fs::remove_file(&song_path);
    probe_result
}

fn main() -> ExitCode {
    let one_minute = std::env::args().any(|a| a == "--one-minute");
    match run_probe(one_minute) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            write_stderr(&format!("starvation_probe failed: {err}"));
            ExitCode::FAILURE
        }
    }
}
