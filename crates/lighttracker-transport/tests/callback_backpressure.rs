use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use lighttracker_engine::{
    INTERPOLATION_DEFAULT, MOD_FILTER_DEFAULT, PlayAs, PlaybackMode, Song, StereoSeparationError,
};
use lighttracker_transport::{
    AudioOpenError, AudioOutputPort, AudioStreamConfig, AudioStreamHandle, CallbackCommand,
    CallbackControl, CallbackCore, CallbackReport, NativeTransport, OutputEvent,
    OutputSampleFormat, RecordingAudioOutput, ReportReceiver, SequenceSettings, ToTransport,
    TransportConfig, TransportDriver, TransportError,
};

type TestResult<T = ()> = Result<T, String>;

const REPORT_RING_CAPACITY: usize = 1_024;
const FILLER_SEEK_COUNT: usize = REPORT_RING_CAPACITY - 1;
const INITIAL_PREMISE_FRAMES: u64 = 128;
const STALLED_SEEK_SECONDS: f64 = 0.04;
const STALLED_SEEK_FRAME: u64 = 1_920;
const FULL_RING_STALL_QUANTA: usize = 60;
const EXPECTED_SHORT_MOD_FRAMES: u64 = 5_760;

fn synth_short_mod() -> Vec<u8> {
    const SAMPLE_BYTES: usize = 128;
    const PATTERN_OFFSET: usize = 1_084;
    const PATTERN_BYTES: usize = 64 * 4 * 4;
    const SAMPLE_OFFSET: usize = PATTERN_OFFSET + PATTERN_BYTES;

    let mut bytes = vec![0_u8; SAMPLE_OFFSET + SAMPLE_BYTES];
    // Sample 1: 64 words (128 B), vol 64, full loop.
    if let Some(len) = bytes.get_mut(42..44) {
        len.copy_from_slice(&[0x00, 0x40]);
    }
    if let Some(vol) = bytes.get_mut(45) {
        *vol = 64;
    }
    if let Some(loop_len) = bytes.get_mut(48..50) {
        loop_len.copy_from_slice(&[0x00, 0x40]);
    }
    if let Some(slot) = bytes.get_mut(950) {
        *slot = 1;
    }
    if let Some(slot) = bytes.get_mut(951) {
        *slot = 127;
    }
    if let Some(slot) = bytes.get_mut(952) {
        *slot = 0;
    }
    if let Some(sig) = bytes.get_mut(1_080..1_084) {
        sig.copy_from_slice(b"M.K.");
    }
    // Row 0 ch 0: C-2 (period 428), sample 1, D00 break (1 row = 5,760 frames @ 48 kHz).
    if let Some(cell) = bytes.get_mut(PATTERN_OFFSET..PATTERN_OFFSET + 4) {
        cell.copy_from_slice(&[0x01, 0xAC, 0x1D, 0x00]);
    }
    // Signed 8-bit +96 / -96 PCM.
    if let Some(first_half) = bytes.get_mut(SAMPLE_OFFSET..SAMPLE_OFFSET + SAMPLE_BYTES / 2) {
        first_half.fill(0x60);
    }
    if let Some(second_half) =
        bytes.get_mut(SAMPLE_OFFSET + SAMPLE_BYTES / 2..SAMPLE_OFFSET + SAMPLE_BYTES)
    {
        second_half.fill(0xA0);
    }
    bytes
}

#[test]
fn seek_while_playing_under_full_report_ring_preserves_fifo_and_never_drops_reports() -> TestResult
{
    let bytes = synth_short_mod();
    let song = Song::open(&bytes).map_err(|e| format!("Song::open: {e}"))?;
    let pass = song.measure_pass(48_000.0);
    assert_eq!(
        pass.frames(),
        EXPECTED_SHORT_MOD_FRAMES,
        "expected 1-row 125 BPM MOD at 48 kHz to measure {EXPECTED_SHORT_MOD_FRAMES} frames"
    );

    let mut probe_engine = song.engine(48_000.0, PlaybackMode::Pass, Some(&pass));
    let mut probe_left = [0.0_f32; 128];
    let mut probe_right = [0.0_f32; 128];
    probe_engine
        .render(&mut probe_left, &mut probe_right, 128, 0)
        .map_err(|e| format!("probe engine.render: {e}"))?;
    assert!(
        probe_left
            .iter()
            .chain(probe_right.iter())
            .any(|&s| s.to_bits() != 0.0_f32.to_bits()),
        "premise failed: synth_short_mod() must render non-zero audio in its first 128 frames"
    );

    let config = AudioStreamConfig {
        sample_rate: 48_000,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let (mut control, mut core) = CallbackCore::channel_pair(config, 16);
    let Some(mut rx) = control.take_report_consumer() else {
        return Err(String::from("missing report consumer"));
    };

    let engine = song.engine(48_000.0, PlaybackMode::Pass, Some(&pass));
    control
        .push_command(CallbackCommand::InstallEngine {
            id: 1,
            engine: Box::new(engine),
            channels: song.module().channels(),
        })
        .map_err(|_| String::from("push InstallEngine"))?;
    control
        .push_command(CallbackCommand::Play)
        .map_err(|_| String::from("push Play"))?;

    let mut buf = vec![0.0_f32; 256];
    core.render_into_f32(&mut buf);
    assert!(
        buf.iter().any(|&s| s.to_bits() != 0.0_f32.to_bits()),
        "premise failed: CallbackCore must emit non-zero audio while report_tx is not backed up"
    );
    assert_eq!(
        rx.slots(),
        1,
        "expected exactly 1 Loaded report in report_tx before ring saturation"
    );

    let mut queued = 0_usize;
    while queued < FILLER_SEEK_COUNT {
        let batch = (FILLER_SEEK_COUNT - queued).min(128);
        for _ in 0..batch {
            control
                .push_command(CallbackCommand::SeekTime(0.0))
                .map_err(|_| format!("push SeekTime #{queued}"))?;
        }
        core.render_into_f32(&mut []);
        queued = queued.saturating_add(batch);
    }
    assert_eq!(
        rx.capacity(),
        REPORT_RING_CAPACITY,
        "expected report ring capacity {REPORT_RING_CAPACITY}"
    );
    assert_eq!(
        rx.slots(),
        rx.capacity(),
        "expected all {} report_tx slots saturated before stalled seek",
        rx.capacity()
    );

    control
        .push_command(CallbackCommand::SeekTime(STALLED_SEEK_SECONDS))
        .map_err(|_| String::from("push stalled SeekTime(0.04)"))?;
    core.render_into_f32(&mut []);
    assert_eq!(
        rx.slots(),
        REPORT_RING_CAPACITY,
        "expected report_tx to remain completely full after stashing 1,025th lifecycle report"
    );

    for q in 0..FULL_RING_STALL_QUANTA {
        buf.fill(1.0_f32);
        core.render_into_f32(&mut buf);
        assert!(
            buf.iter().all(|&s| s.to_bits() == 0.0_f32.to_bits()),
            "expected exact-zero silence on stalled quantum {q} while pending_lifecycle is backed up"
        );
    }

    let mut reports = Vec::with_capacity(REPORT_RING_CAPACITY + 16);
    let first = rx
        .pop()
        .ok_or_else(|| String::from("pop Loaded: empty report receiver"))?;
    assert!(matches!(first, CallbackReport::Loaded { id: 1, .. }));
    reports.push(first);
    assert_eq!(rx.slots(), REPORT_RING_CAPACITY - 1);

    core.render_into_f32(&mut []);
    assert_eq!(
        rx.slots(),
        REPORT_RING_CAPACITY,
        "expected stashed 1,025th lifecycle report to flush into freed slot"
    );

    while let Some(rep) = rx.pop() {
        reports.push(rep);
    }
    assert_eq!(
        reports.len(),
        REPORT_RING_CAPACITY + 1,
        "expected exact 1 Loaded + 1,023 filler Views + 1 stalled SeekTime(0.04) View before resuming playback"
    );

    for idx in 1..=FILLER_SEEK_COUNT {
        let Some(CallbackReport::View { id: 1, view }) = reports.get(idx) else {
            return Err(format!("expected filler View at report index {idx}"));
        };
        assert_eq!(
            view.seconds.to_bits(),
            0.0_f64.to_bits(),
            "expected filler SeekTime(0.0) report[{idx}] at 0.0 s, got {} s",
            view.seconds
        );
        assert_eq!(
            view.frames, INITIAL_PREMISE_FRAMES,
            "expected filler SeekTime(0.0) report[{idx}] monotonic frames={INITIAL_PREMISE_FRAMES}, got {}",
            view.frames
        );
        assert!(!view.ended, "filler report[{idx}] unexpectedly ended");
    }
    let Some(CallbackReport::View {
        id: 1,
        view: stalled_view,
    }) = reports.get(REPORT_RING_CAPACITY)
    else {
        return Err(format!(
            "expected distinct 1,025th stalled SeekTime(0.04) View at index {REPORT_RING_CAPACITY}, got {:?}",
            reports.get(REPORT_RING_CAPACITY)
        ));
    };
    let expected_stalled_seconds = 1_920.0_f64 / 48_000.0_f64;
    assert_eq!(
        stalled_view.seconds.to_bits(),
        expected_stalled_seconds.to_bits(),
        "expected 1,025th stalled View at {expected_stalled_seconds} s, got {} s",
        stalled_view.seconds
    );
    assert_eq!(
        stalled_view.frames, INITIAL_PREMISE_FRAMES,
        "expected 1,025th stalled View before any stalled-window advance (frames={INITIAL_PREMISE_FRAMES}), got {}",
        stalled_view.frames
    );
    assert!(
        !stalled_view.ended,
        "expected 1,025th stalled View strictly before Ended"
    );

    let mut saw_ended = false;
    let mut post_stall_audible = false;
    for _ in 0..1_000 {
        buf.fill(0.0_f32);
        core.render_into_f32(&mut buf);
        if buf.iter().any(|&s| s.to_bits() != 0.0_f32.to_bits()) {
            post_stall_audible = true;
        }
        while let Some(rep) = rx.pop() {
            if matches!(rep, CallbackReport::Ended { id: 1, .. }) {
                saw_ended = true;
            }
            reports.push(rep);
        }
        if saw_ended {
            break;
        }
    }
    assert!(
        post_stall_audible,
        "expected post-stall playback to resume emitting non-zero audio"
    );
    assert!(saw_ended, "expected Ended after report_tx drained");
    let expected_total_reports = 1 + FILLER_SEEK_COUNT + 1 + 3 + 1;
    assert_eq!(
        reports.len(),
        expected_total_reports,
        "expected exact {expected_total_reports} reports (1 Loaded + 1,023 filler Views + 1 stalled SeekTime(0.04) View + 3 periodic Views + 1 Ended), got {}",
        reports.len()
    );
    let Some(CallbackReport::Ended {
        id: 1,
        view: ended_view,
    }) = reports.last()
    else {
        return Err(format!(
            "expected Ended strictly last (FIFO order), got {:?}",
            reports.last()
        ));
    };
    assert!(ended_view.ended, "final Ended report must have ended=true");
    let expected_ended_seconds = 5_760.0_f64 / 48_000.0_f64;
    assert_eq!(
        ended_view.seconds.to_bits(),
        expected_ended_seconds.to_bits(),
        "expected Ended at {expected_ended_seconds} s, got {} s",
        ended_view.seconds
    );
    // One trailing 128-frame quantum hits the tick boundary after frame 5,760 and sets ended=true.
    let expected_ended_frames = INITIAL_PREMISE_FRAMES
        + (EXPECTED_SHORT_MOD_FRAMES - STALLED_SEEK_FRAME)
        + INITIAL_PREMISE_FRAMES;
    assert_eq!(
        ended_view.frames, expected_ended_frames,
        "expected Ended monotonic frames={expected_ended_frames}, got {}",
        ended_view.frames
    );
    Ok(())
}

struct FlagOnlyFailurePort {
    config: AudioStreamConfig,
    flag: Option<Arc<AtomicBool>>,
}

struct FlagOnlyFailureHandle {
    core: CallbackCore,
    flag: Arc<AtomicBool>,
    steps: usize,
}

impl AudioStreamHandle for FlagOnlyFailureHandle {
    fn step(&mut self) -> Result<bool, AudioOpenError> {
        self.steps = self.steps.saturating_add(1);
        if self.steps == 2 {
            self.flag.store(true, Ordering::Release);
        }
        if self.steps > 200 {
            return Ok(false);
        }
        let mut buf = [0.0_f32; 256];
        self.core.render_into_f32(&mut buf);
        Ok(true)
    }

    fn stream_error(&self) -> Option<String> {
        None
    }
}

impl AudioOutputPort for FlagOnlyFailurePort {
    fn probe_config(&self) -> Result<AudioStreamConfig, AudioOpenError> {
        Ok(self.config)
    }

    fn start_stream(
        &mut self,
        _config: AudioStreamConfig,
        core: CallbackCore,
    ) -> Result<Box<dyn AudioStreamHandle>, AudioOpenError> {
        let flag = core.stream_failed_flag();
        self.flag = Some(Arc::clone(&flag));
        Ok(Box::new(FlagOnlyFailureHandle {
            core,
            flag,
            steps: 0,
        }))
    }
}

#[test]
fn play_sequence_exits_with_stream_lost_when_callback_flag_latches() -> TestResult {
    let bytes = synth_short_mod();
    let song = Song::open(&bytes).map_err(|e| format!("Song::open: {e}"))?;
    let mut port = FlagOnlyFailurePort {
        config: AudioStreamConfig {
            sample_rate: 48_000,
            channels: 2,
            sample_format: OutputSampleFormat::F32,
        },
        flag: None,
    };
    let settings = SequenceSettings {
        stereo_separation: 100.0,
        interpolation: INTERPOLATION_DEFAULT,
        mod_filter: MOD_FILTER_DEFAULT,
        song: 0,
    };
    let result = NativeTransport::play_sequence(&mut port, &[(&song, &[])], settings);
    assert!(
        matches!(result, Err(TransportError::StreamLost(_))),
        "expected StreamLost when stream_failed atomic latches, got {result:?}"
    );
    Ok(())
}

#[test]
fn transport_surface_exposes_owned_report_receiver_and_typed_stereo_error() -> TestResult {
    let config = AudioStreamConfig {
        sample_rate: 48_000,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let (mut control, _core): (CallbackControl, CallbackCore) =
        CallbackCore::channel_pair(config, 16);
    let mut rx: ReportReceiver = control
        .take_report_consumer()
        .ok_or_else(|| String::from("expected ReportReceiver"))?;
    assert_eq!(rx.slots(), 0);
    assert!(rx.pop().is_none());

    let bytes = synth_short_mod();
    let song = Song::open(&bytes).map_err(|e| format!("Song::open: {e}"))?;
    let mut port = FlagOnlyFailurePort { config, flag: None };
    let settings = SequenceSettings {
        stereo_separation: f64::NAN,
        interpolation: INTERPOLATION_DEFAULT,
        mod_filter: MOD_FILTER_DEFAULT,
        song: 0,
    };
    let result = NativeTransport::play_sequence(&mut port, &[(&song, &[])], settings);
    assert_eq!(
        result,
        Err(TransportError::InvalidStereoSeparation(
            StereoSeparationError::NotANumber
        ))
    );
    Ok(())
}

#[test]
fn periodic_view_drops_under_full_report_ring_are_counted() -> TestResult {
    let bytes = synth_short_mod();
    let song = Song::open(&bytes).map_err(|e| format!("Song::open: {e}"))?;
    let pass = song.measure_pass(48_000.0);
    let config = AudioStreamConfig {
        sample_rate: 48_000,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let (mut control, mut core) = CallbackCore::channel_pair(config, 16);
    let rx = control
        .take_report_consumer()
        .ok_or_else(|| String::from("missing report consumer"))?;
    let engine = song.engine(48_000.0, PlaybackMode::Loop, Some(&pass));
    control
        .push_command(CallbackCommand::InstallEngine {
            id: 1,
            engine: Box::new(engine),
            channels: song.module().channels(),
        })
        .map_err(|_| String::from("push InstallEngine"))?;
    control
        .push_command(CallbackCommand::Play)
        .map_err(|_| String::from("push Play"))?;

    let mut buf = vec![0.0_f32; 2_048];
    for _ in 0..1_100 {
        core.render_into_f32(&mut buf);
    }
    let dropped = control.dropped_view_reports();
    assert!(
        dropped > 0,
        "expected dropped periodic View snapshots when report ring is unread"
    );
    assert_eq!(
        rx.dropped_view_reports(),
        dropped,
        "ReportReceiver and CallbackControl must report the same dropped-view count"
    );
    Ok(())
}

#[test]
fn transport_driver_operates_synchronously_without_spawning_worker_thread() -> TestResult {
    let config = AudioStreamConfig {
        sample_rate: 48_000,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let (out, recording) = RecordingAudioOutput::new_manual(config);
    let events: Arc<std::sync::Mutex<Vec<OutputEvent>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let events_sink = Arc::clone(&events);
    let mut driver = TransportDriver::new(
        Box::new(out),
        TransportConfig::default(),
        Box::new(move |ev| {
            if let Ok(mut guard) = events_sink.lock() {
                guard.push(ev);
            }
        }),
    )
    .map_err(|e| format!("TransportDriver::new: {e}"))?;

    driver.apply(ToTransport::Load {
        id: 7,
        bytes: Arc::<[u8]>::from(synth_short_mod()),
        mode: PlaybackMode::Pass,
        song: 0,
        play_as: PlayAs::default(),
    });
    driver.apply(ToTransport::Play);

    let samples = recording
        .pump_f32_frames(128)
        .map_err(|e| format!("pump_f32_frames: {e}"))?;
    assert!(
        samples.iter().any(|&s| s.to_bits() != 0.0_f32.to_bits()),
        "synchronous TransportDriver must render audible audio without a background thread"
    );
    let reports = driver.poll_reports();
    assert!(
        reports
            .iter()
            .any(|rep| matches!(rep, CallbackReport::Loaded { id: 7, .. })),
        "expected Loaded report from synchronous TransportDriver, got {reports:?}"
    );
    assert!(
        events
            .lock()
            .is_ok_and(|g| matches!(g.first(), Some(OutputEvent::Available { .. }))),
        "expected initial OutputEvent::Available"
    );
    Ok(())
}

#[test]
fn native_transport_command_queue_is_bounded_and_refuses_when_saturated() -> TestResult {
    let config = AudioStreamConfig {
        sample_rate: 48_000,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let (out, _recording) = RecordingAudioOutput::new_manual(config);
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let transport_cfg = TransportConfig {
        command_capacity: 2,
        build_delay_hook: Some(Box::new(move |_id| {
            let _ = entered_tx.send(());
            let _ = release_rx.recv();
        })),
        ..TransportConfig::default()
    };
    let transport = NativeTransport::spawn(Box::new(out), transport_cfg, Box::new(|_| {}))
        .map_err(|e| format!("NativeTransport::spawn: {e}"))?;
    transport.wait_processed(0);

    transport
        .send(ToTransport::Load {
            id: 1,
            bytes: Arc::<[u8]>::from(synth_short_mod()),
            mode: PlaybackMode::Pass,
            song: 0,
            play_as: PlayAs::default(),
        })
        .map_err(|e| format!("send Load: {e}"))?;
    entered_rx
        .recv()
        .map_err(|e| format!("wait for build hook: {e}"))?;

    transport
        .send(ToTransport::Play)
        .map_err(|e| format!("send 1/2: {e}"))?;
    transport
        .send(ToTransport::Pause)
        .map_err(|e| format!("send 2/2: {e}"))?;
    let overflow = transport.send(ToTransport::Play);
    let _ = release_tx.send(());
    drop(transport);

    assert!(
        matches!(overflow, Err(TransportError::QueueRefused(_))),
        "expected QueueRefused when bounded command queue is full, got {overflow:?}"
    );
    Ok(())
}

#[test]
fn play_sequence_streams_beyond_command_ring_capacity_without_upfront_growth() -> TestResult {
    let bytes = synth_short_mod();
    let song = Song::open(&bytes).map_err(|e| format!("Song::open: {e}"))?;
    // Exceeds MIN_COMMAND_RING_CAPACITY (256) to prove incremental enqueue.
    let entries: Vec<(&Song, &[usize])> = vec![(&song, &[]); 260];
    let config = AudioStreamConfig {
        sample_rate: 48_000,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let mut out = RecordingAudioOutput::new(config, vec![1_024]);
    let settings = SequenceSettings {
        stereo_separation: 100.0,
        interpolation: INTERPOLATION_DEFAULT,
        mod_filter: MOD_FILTER_DEFAULT,
        song: 0,
    };
    let summaries = NativeTransport::play_sequence(&mut out, &entries, settings)
        .map_err(|e| format!("play_sequence 260 songs: {e}"))?;
    assert_eq!(summaries.len(), 260);
    assert!(
        summaries
            .iter()
            .all(|s| s.frames == EXPECTED_SHORT_MOD_FRAMES)
    );
    Ok(())
}

#[test]
fn reentrant_clear_callback_probe_is_not_overwritten_on_return() -> TestResult {
    let config = AudioStreamConfig {
        sample_rate: 48_000,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let (out, recording) = RecordingAudioOutput::new_manual(config);
    let _driver = TransportDriver::new(Box::new(out), TransportConfig::default(), Box::new(|_| {}))
        .map_err(|e| format!("TransportDriver::new: {e}"))?;

    let calls = Arc::new(core::sync::atomic::AtomicUsize::new(0));
    let calls_in_probe = Arc::clone(&calls);
    let driver_in_probe = recording.clone();
    recording.set_callback_probe(Box::new(move |render| {
        calls_in_probe.fetch_add(1, Ordering::Relaxed);
        driver_in_probe.clear_callback_probe();
        render();
    }));

    recording
        .pump_f32_frames(64)
        .map_err(|e| format!("pump 1: {e}"))?;
    recording
        .pump_f32_frames(64)
        .map_err(|e| format!("pump 2: {e}"))?;
    assert_eq!(
        calls.load(Ordering::Relaxed),
        1,
        "re-entrant clear_callback_probe must not be overwritten when the outer probe returns"
    );
    Ok(())
}
