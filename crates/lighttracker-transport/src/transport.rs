use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use lighttracker_engine::{
    INTERPOLATION_DEFAULT, MOD_FILTER_DEFAULT, PlaybackMode, STEREO_SEPARATION_NEUTRAL, Song,
    StereoSeparationError, clamp_stereo_separation,
};

use crate::audio_callback::CallbackCore;
use crate::callback_control::{CallbackCommand, ReportReceiver};
use crate::ports::{AudioOpenError, AudioOutputPort};
use crate::protocol::{OutputEvent, SequenceSettings, ToTransport, TransportReport};
use crate::worker::{
    ReportSlot, SyncState, WorkerInit, WorkerMessage, WorkerState, drain_control, lock_report_slot,
    lock_sync, song_pass_and_engine, stream_loss_reason,
};

const DEFAULT_COMMAND_CAPACITY: usize = 256;
const SEQUENCE_RING_CAPACITY: usize = 16;
const SEQUENCE_PRELOAD: usize = 2;
const WORKER_POLL_INTERVAL: Duration = Duration::from_millis(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    Unavailable(String),
    StreamLost(String),
    QueueRefused(String),
    WorkerExited,
    InvalidStereoSeparation(StereoSeparationError),
    SpawnFailed(String),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(msg)
            | Self::StreamLost(msg)
            | Self::QueueRefused(msg)
            | Self::SpawnFailed(msg) => f.write_str(msg),
            Self::InvalidStereoSeparation(err) => fmt::Display::fmt(err, f),
            Self::WorkerExited => f.write_str("audio transport worker is no longer running"),
        }
    }
}

impl core::error::Error for TransportError {}

impl From<AudioOpenError> for TransportError {
    fn from(err: AudioOpenError) -> Self {
        match err {
            AudioOpenError::Unavailable(msg) => Self::Unavailable(msg),
            AudioOpenError::StreamLost(msg) => Self::StreamLost(msg),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayedPassSummary {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: u64,
}

pub struct TransportConfig {
    pub command_capacity: usize,
    pub initial_stereo_separation: f64,
    pub initial_volume: f32,
    pub poll_interval: Duration,
    /// Hook run on `lt-transport` after pushing `Unload` and signaling `accepted_seq`, before building.
    pub build_delay_hook: Option<Box<dyn FnMut(u64) + Send>>,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            command_capacity: DEFAULT_COMMAND_CAPACITY,
            initial_stereo_separation: STEREO_SEPARATION_NEUTRAL,
            initial_volume: 1.0_f32,
            poll_interval: WORKER_POLL_INTERVAL,
            build_delay_hook: None,
        }
    }
}

impl fmt::Debug for TransportConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransportConfig")
            .field("command_capacity", &self.command_capacity)
            .field("initial_stereo_separation", &self.initial_stereo_separation)
            .field("initial_volume", &self.initial_volume)
            .finish_non_exhaustive()
    }
}

fn drain_report_receiver(rx: &mut ReportReceiver, out: &mut Vec<TransportReport>) {
    while let Some(report) = rx.pop() {
        out.push(report);
    }
}

fn poll_report_slot(
    report_slot: &Mutex<ReportSlot>,
    report_rx: &mut Option<ReportReceiver>,
    out: &mut Vec<TransportReport>,
) {
    if let Some(rx) = report_rx.as_mut() {
        drain_report_receiver(rx, out);
    }
    if let Some(mut next) = lock_report_slot(report_slot).take() {
        if let Some(prev) = report_rx.as_mut() {
            drain_report_receiver(prev, out);
        }
        drain_report_receiver(&mut next, out);
        *report_rx = Some(next);
    }
}

struct PreparedWorker {
    init: WorkerInit,
    queue_capacity: usize,
    report_slot: Arc<Mutex<ReportSlot>>,
    shutdown: Arc<AtomicBool>,
    sync: Arc<(Mutex<SyncState>, Condvar)>,
}

fn prepare_worker(
    audio: Box<dyn AudioOutputPort + Send>,
    config: TransportConfig,
    on_output_event: Box<dyn FnMut(OutputEvent) + Send>,
) -> Result<PreparedWorker, TransportError> {
    let sticky_stereo = clamp_stereo_separation(config.initial_stereo_separation)
        .map_err(TransportError::InvalidStereoSeparation)?;
    let sticky_volume = if config.initial_volume.is_finite() {
        config.initial_volume.clamp(0.0_f32, 1.0_f32)
    } else {
        1.0_f32
    };
    let report_slot = Arc::new(Mutex::new(ReportSlot::default()));
    let shutdown = Arc::new(AtomicBool::new(false));
    let sync = Arc::new((Mutex::new(SyncState::default()), Condvar::new()));
    let queue_capacity = config.command_capacity.max(1);
    let init = WorkerInit {
        audio,
        command_capacity: config.command_capacity.max(DEFAULT_COMMAND_CAPACITY),
        sticky_stereo,
        sticky_interpolation: INTERPOLATION_DEFAULT,
        sticky_mod_filter: MOD_FILTER_DEFAULT,
        sticky_volume,
        poll_interval: config.poll_interval.max(Duration::from_millis(1)),
        build_delay_hook: config.build_delay_hook,
        on_output_event,
        report_slot: Arc::clone(&report_slot),
        shutdown: Arc::clone(&shutdown),
        sync: Arc::clone(&sync),
    };
    Ok(PreparedWorker {
        init,
        queue_capacity,
        report_slot,
        shutdown,
        sync,
    })
}

/// Synchronous audio transport driven on the caller's thread (no background worker).
pub struct TransportDriver {
    worker: WorkerState,
    report_slot: Arc<Mutex<ReportSlot>>,
    report_rx: Option<ReportReceiver>,
    next_seq: u64,
}

impl fmt::Debug for TransportDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransportDriver")
            .field("next_seq", &self.next_seq)
            .finish_non_exhaustive()
    }
}

impl TransportDriver {
    /// Opens the initial output stream immediately on the caller's thread.
    ///
    /// # Errors
    /// Returns [`TransportError::InvalidStereoSeparation`] on `NaN`.
    pub fn new(
        audio: Box<dyn AudioOutputPort + Send>,
        config: TransportConfig,
        on_output_event: Box<dyn FnMut(OutputEvent) + Send>,
    ) -> Result<Self, TransportError> {
        let prepared = prepare_worker(audio, config, on_output_event)?;
        let mut worker = WorkerState {
            init: prepared.init,
            active_stream: None,
        };
        worker.open_initial();
        Ok(Self {
            worker,
            report_slot: prepared.report_slot,
            report_rx: None,
            next_seq: 1,
        })
    }

    pub fn apply(&mut self, cmd: ToTransport) {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        self.worker.check_stream_loss();
        self.worker.handle_command(seq, cmd);
    }

    fn poll_reports_into(&mut self, out: &mut Vec<TransportReport>) {
        poll_report_slot(&self.report_slot, &mut self.report_rx, out);
    }

    #[must_use]
    pub fn poll_reports(&mut self) -> Vec<TransportReport> {
        let mut out = Vec::new();
        self.poll_reports_into(&mut out);
        out
    }
}

impl Drop for TransportDriver {
    fn drop(&mut self) {
        self.worker.teardown();
    }
}

pub struct NativeTransport {
    cmd_tx: SyncSender<(u64, WorkerMessage)>,
    report_slot: Arc<Mutex<ReportSlot>>,
    report_rx: Option<ReportReceiver>,
    next_seq: AtomicU64,
    shutdown: Arc<AtomicBool>,
    sync: Arc<(Mutex<SyncState>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl fmt::Debug for NativeTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeTransport")
            .field("next_seq", &self.next_seq.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl NativeTransport {
    /// Spawns the `lt-transport` worker. `on_output_event` runs serially on that thread without
    /// holding the barrier mutex and must not block or call [`NativeTransport::wait_processed`].
    ///
    /// # Errors
    /// Returns [`TransportError::InvalidStereoSeparation`] on `NaN`, or [`TransportError::SpawnFailed`].
    pub fn spawn(
        audio: Box<dyn AudioOutputPort + Send>,
        config: TransportConfig,
        on_output_event: Box<dyn FnMut(OutputEvent) + Send>,
    ) -> Result<Self, TransportError> {
        let prepared = prepare_worker(audio, config, on_output_event)?;
        let (cmd_tx, cmd_rx) = mpsc::sync_channel(prepared.queue_capacity);
        let init = prepared.init;
        let worker = thread::Builder::new()
            .name(String::from("lt-transport"))
            .spawn(move || {
                WorkerState {
                    init,
                    active_stream: None,
                }
                .run(&cmd_rx);
            })
            .map_err(|err| TransportError::SpawnFailed(err.to_string()))?;
        Ok(Self {
            cmd_tx,
            report_slot: prepared.report_slot,
            report_rx: None,
            next_seq: AtomicU64::new(1),
            shutdown: prepared.shutdown,
            sync: prepared.sync,
            worker: Some(worker),
        })
    }

    fn enqueue(&self, msg: WorkerMessage) -> Result<u64, TransportError> {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        match self.cmd_tx.try_send((seq, msg)) {
            Ok(()) => Ok(seq),
            Err(TrySendError::Full(_)) => Err(TransportError::QueueRefused(String::from(
                "audio transport command queue is full",
            ))),
            Err(TrySendError::Disconnected(_)) => Err(TransportError::WorkerExited),
        }
    }

    /// Non-blocking FIFO enqueue; returns the monotonic sequence number.
    ///
    /// # Errors
    /// Returns [`TransportError::QueueRefused`] if full, or [`TransportError::WorkerExited`] if stopped.
    pub fn send(&self, cmd: ToTransport) -> Result<u64, TransportError> {
        self.enqueue(WorkerMessage::Command(cmd))
    }

    /// # Errors
    /// Returns [`TransportError::QueueRefused`] if full, or [`TransportError::WorkerExited`] if stopped.
    pub fn request_drain_retired(&self) -> Result<u64, TransportError> {
        self.enqueue(WorkerMessage::DrainRetired)
    }

    /// Blocks off-audio until `seq` is accepted (for `Load`, after `Unload` is pushed, before build).
    pub fn wait_accepted(&self, seq: u64) {
        let mut st = lock_sync(&self.sync);
        while st.accepted_seq < seq && !st.closed {
            st = self.sync.1.wait(st).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Blocks off-audio until `seq` has been pushed to the audio callback ring.
    pub fn wait_processed(&self, seq: u64) {
        let mut st = lock_sync(&self.sync);
        while st.processed_seq < seq && !st.closed {
            st = self.sync.1.wait(st).unwrap_or_else(PoisonError::into_inner);
        }
    }

    #[must_use]
    pub fn retired_engine_count(&self) -> usize {
        lock_sync(&self.sync).retired_count
    }

    /// Wait-free FIFO drain; swaps in newly opened report consumers.
    pub fn poll_reports_into(&mut self, out: &mut Vec<TransportReport>) {
        poll_report_slot(&self.report_slot, &mut self.report_rx, out);
    }

    #[must_use]
    pub fn poll_reports(&mut self) -> Vec<TransportReport> {
        let mut out = Vec::new();
        self.poll_reports_into(&mut out);
        out
    }

    /// Plays one pass of each song sequentially on the caller's thread.
    ///
    /// # Errors
    /// Returns [`TransportError`] if output is unavailable, separation is `NaN`, queue is full, or the stream fails.
    pub fn play_sequence(
        audio: &mut dyn AudioOutputPort,
        songs: &[(&Song, &[usize])],
        settings: SequenceSettings,
    ) -> Result<Vec<PlayedPassSummary>, TransportError> {
        let clamped_stereo = clamp_stereo_separation(settings.stereo_separation)
            .map_err(TransportError::InvalidStereoSeparation)?;
        let config = audio.probe_config()?;
        let (mut control, core) = CallbackCore::channel_pair(config, SEQUENCE_RING_CAPACITY);
        let rate_f64 = f64::from(config.sample_rate);
        let mut summaries = Vec::with_capacity(songs.len());
        let mut enqueued = 0_usize;

        let enqueue_next = |control: &mut crate::callback_control::CallbackControl,
                            summaries: &mut Vec<PlayedPassSummary>,
                            idx: usize|
         -> Result<(), TransportError> {
            let Some(&(song, muted)) = songs.get(idx) else {
                return Ok(());
            };
            let (_, pass, mut engine) =
                song_pass_and_engine(song, settings.song, rate_f64, PlaybackMode::Pass);
            engine
                .set_stereo_separation(clamped_stereo)
                .map_err(TransportError::InvalidStereoSeparation)?;
            engine.set_interpolation(settings.interpolation);
            engine.set_mod_filter(settings.mod_filter);
            for &ch in muted {
                engine.set_muted(ch, true);
            }
            let cmd = CallbackCommand::EnqueuePass {
                engine: Box::new(engine),
                remaining_frames: pass.frames(),
            };
            if control.push_command(cmd).is_err() {
                return Err(TransportError::QueueRefused(String::from(
                    "audio callback queue refused song",
                )));
            }
            summaries.push(PlayedPassSummary {
                sample_rate: config.sample_rate,
                channels: config.channels,
                frames: pass.frames(),
            });
            Ok(())
        };

        while enqueued < songs.len() && enqueued < SEQUENCE_PRELOAD {
            enqueue_next(&mut control, &mut summaries, enqueued)?;
            enqueued = enqueued.saturating_add(1);
        }

        let mut handle = audio.start_stream(config, core)?;
        let mut post_finish_steps = 0_usize;
        let result = 'playback: loop {
            drain_control(&mut control);
            while enqueued < songs.len()
                && enqueued.saturating_sub(control.songs_finished()) < SEQUENCE_PRELOAD
            {
                if let Err(err) = enqueue_next(&mut control, &mut summaries, enqueued) {
                    break 'playback Err(err);
                }
                enqueued = enqueued.saturating_add(1);
            }
            if let Some(err_msg) = stream_loss_reason(&control, handle.as_ref()) {
                break Err(TransportError::StreamLost(err_msg));
            }
            match handle.step() {
                Ok(true) => {}
                Ok(false) => break Ok(()),
                Err(err) => break Err(TransportError::StreamLost(err.to_string())),
            }
            drain_control(&mut control);
            if enqueued >= songs.len() && control.songs_finished() >= songs.len() {
                post_finish_steps = post_finish_steps.saturating_add(1);
                if post_finish_steps >= 2 {
                    break Ok(());
                }
            }
        };
        control.request_stop();
        drop(handle);
        drain_control(&mut control);
        result.map(|()| summaries)
    }
}

impl Drop for NativeTransport {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let _ = self.cmd_tx.try_send((seq, WorkerMessage::Shutdown));
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}
