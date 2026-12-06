use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use crate::audio_callback::CallbackCore;
use crate::callback_control::{CallbackCommand, CallbackControl, ReportReceiver};
use crate::ports::{AudioOpenError, AudioOutputPort, AudioStreamHandle};
use crate::protocol::{AudioStreamConfig, OutputEvent, ToTransport};
use lighttracker_engine::{
    Engine, InterpolationMode, ModFilter, PassTimeline, PlayAs, PlaybackMode, Song,
    StereoSeparationError, clamp_stereo_separation,
};

#[derive(Debug, Default)]
pub(crate) struct SyncState {
    pub(crate) accepted_seq: u64,
    pub(crate) processed_seq: u64,
    pub(crate) retired_count: usize,
    pub(crate) closed: bool,
}

pub(crate) enum WorkerMessage {
    Command(ToTransport),
    DrainRetired,
    Shutdown,
}

pub(crate) struct ActiveStream {
    config: AudioStreamConfig,
    control: CallbackControl,
    handle: Box<dyn AudioStreamHandle>,
}

pub(crate) fn lock_sync(
    sync: &(Mutex<SyncState>, Condvar),
) -> std::sync::MutexGuard<'_, SyncState> {
    sync.0.lock().unwrap_or_else(PoisonError::into_inner)
}
fn record_retired(sync: &(Mutex<SyncState>, Condvar), drained: usize) {
    if drained > 0 {
        let mut st = lock_sync(sync);
        st.retired_count = st.retired_count.saturating_add(drained);
        sync.1.notify_all();
    }
}
fn advance_sync(sync: &(Mutex<SyncState>, Condvar), seq: u64, processed: bool) {
    let mut st = lock_sync(sync);
    st.accepted_seq = st.accepted_seq.max(seq);
    if processed {
        st.processed_seq = st.processed_seq.max(seq);
    }
    sync.1.notify_all();
}
fn teardown_stream(stream: ActiveStream, sync: &(Mutex<SyncState>, Condvar)) {
    let mut control = stream.control;
    control.request_stop();
    drop(stream.handle);
    record_retired(sync, control.drain_retired());
}

/// Measures and builds an engine for 0-based `song`, falling back to subsong `0` if out of range.
#[must_use]
pub fn song_pass_and_engine(
    opened: &Song,
    song: usize,
    rate: f64,
    mode: PlaybackMode,
) -> (usize, PassTimeline, Engine) {
    opened
        .measure_subsong_pass(song, rate)
        .and_then(|pass| {
            let engine = opened.engine_for_subsong(song, rate, mode, Some(&pass))?;
            Ok((song, pass, engine))
        })
        .unwrap_or_else(|_| {
            let pass = opened.measure_pass(rate);
            let engine = opened.engine(rate, mode, Some(&pass));
            (0, pass, engine)
        })
}

fn push_cmd(
    stream: &mut ActiveStream,
    mut cmd: CallbackCommand,
    shutdown: &AtomicBool,
    sync: &(Mutex<SyncState>, Condvar),
) -> bool {
    loop {
        match stream.control.push_command(cmd) {
            Ok(()) => return true,
            Err(returned) => {
                record_retired(sync, stream.control.drain_retired());
                if shutdown.load(Ordering::Acquire)
                    || stream.control.stream_failed()
                    || stream.handle.stream_error().is_some()
                {
                    drop(returned);
                    return false;
                }
                cmd = returned;
                thread::yield_now();
            }
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct ReportSlot {
    pending: Option<ReportReceiver>,
}

impl ReportSlot {
    fn store(&mut self, next: ReportReceiver) {
        self.pending = Some(next);
    }

    pub(crate) fn take(&mut self) -> Option<ReportReceiver> {
        self.pending.take()
    }
}

pub(crate) fn lock_report_slot(slot: &Mutex<ReportSlot>) -> std::sync::MutexGuard<'_, ReportSlot> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct WorkerInit {
    pub(crate) audio: Box<dyn AudioOutputPort + Send>,
    pub(crate) command_capacity: usize,
    pub(crate) sticky_stereo: f64,
    pub(crate) sticky_interpolation: InterpolationMode,
    pub(crate) sticky_mod_filter: ModFilter,
    pub(crate) sticky_volume: f32,
    pub(crate) poll_interval: Duration,
    pub(crate) build_delay_hook: Option<Box<dyn FnMut(u64) + Send>>,
    pub(crate) on_output_event: Box<dyn FnMut(OutputEvent) + Send>,
    pub(crate) report_slot: Arc<Mutex<ReportSlot>>,
    pub(crate) shutdown: Arc<AtomicBool>,
    pub(crate) sync: Arc<(Mutex<SyncState>, Condvar)>,
}

pub(crate) struct WorkerState {
    pub(crate) init: WorkerInit,
    pub(crate) active_stream: Option<ActiveStream>,
}

impl WorkerState {
    pub(crate) fn open_initial(&mut self) {
        self.open_or_emit(false);
        advance_sync(&self.init.sync, 0, true);
    }

    pub(crate) fn check_stream_loss(&mut self) {
        let Some(ref mut stream) = self.active_stream else {
            return;
        };
        record_retired(&self.init.sync, stream.control.drain_retired());
        if let Some(reason) = stream_loss_reason(&stream.control, stream.handle.as_ref()) {
            if let Some(dead) = self.active_stream.take() {
                teardown_stream(dead, &self.init.sync);
            }
            (self.init.on_output_event)(OutputEvent::Lost { reason });
        }
    }

    fn forward(&mut self, cmd: CallbackCommand) {
        if let Some(ref mut stream) = self.active_stream
            && !push_cmd(stream, cmd, &self.init.shutdown, &self.init.sync)
        {
            self.check_stream_loss();
        }
    }

    fn handle_load(
        &mut self,
        seq: u64,
        id: u64,
        bytes: &[u8],
        mode: PlaybackMode,
        song: usize,
        play_as: PlayAs,
    ) {
        self.forward(CallbackCommand::Unload);
        advance_sync(&self.init.sync, seq, false);
        if let Some(ref mut hook) = self.init.build_delay_hook {
            hook(id);
        }
        if self.init.shutdown.load(Ordering::Acquire) {
            return;
        }
        self.check_stream_loss();
        let Some(ref mut stream) = self.active_stream else {
            return;
        };
        let cmd = match Song::open_with(bytes, play_as) {
            Err(error) => CallbackCommand::MarkRefused { id, error },
            Ok(opened) => {
                let rate = f64::from(stream.config.sample_rate);
                let mut engine = Box::new(song_pass_and_engine(&opened, song, rate, mode).2);
                match engine.set_stereo_separation(self.init.sticky_stereo) {
                    Ok(()) | Err(StereoSeparationError::NotANumber) => {}
                }
                engine.set_interpolation(self.init.sticky_interpolation);
                engine.set_mod_filter(self.init.sticky_mod_filter);
                CallbackCommand::InstallEngine {
                    id,
                    engine,
                    channels: opened.module().channels(),
                }
            }
        };
        if !push_cmd(stream, cmd, &self.init.shutdown, &self.init.sync) {
            self.check_stream_loss();
        }
    }

    fn try_open_stream(&mut self) -> Result<ActiveStream, AudioOpenError> {
        let config = self.init.audio.probe_config()?;
        let (mut control, core) = CallbackCore::channel_pair(config, self.init.command_capacity);
        let init_ok = control
            .push_command(CallbackCommand::StereoSeparation(self.init.sticky_stereo))
            .is_ok()
            && control
                .push_command(CallbackCommand::Volume(self.init.sticky_volume))
                .is_ok();
        if !init_ok {
            return Err(AudioOpenError::Unavailable(String::from(
                "failed to enqueue initial sound settings on audio stream",
            )));
        }
        let report_rx = control.take_report_consumer();
        let handle = self.init.audio.start_stream(config, core)?;
        if let Some(rx) = report_rx {
            lock_report_slot(&self.init.report_slot).store(rx);
        }
        Ok(ActiveStream {
            config,
            control,
            handle,
        })
    }

    fn open_or_emit(&mut self, is_reopen: bool) {
        if let Some(old) = self.active_stream.take() {
            teardown_stream(old, &self.init.sync);
        }
        match self.try_open_stream() {
            Ok(stream) => {
                let sample_rate = stream.config.sample_rate;
                let channels = stream.config.channels;
                self.active_stream = Some(stream);
                let ev = if is_reopen {
                    OutputEvent::Restored {
                        sample_rate,
                        channels,
                    }
                } else {
                    OutputEvent::Available {
                        sample_rate,
                        channels,
                    }
                };
                (self.init.on_output_event)(ev);
            }
            Err(err) => (self.init.on_output_event)(OutputEvent::Absent {
                reason: err.to_string(),
            }),
        }
    }

    pub(crate) fn handle_command(&mut self, seq: u64, cmd: ToTransport) {
        match cmd {
            ToTransport::Load {
                id,
                bytes,
                mode,
                song,
                play_as,
            } => self.handle_load(seq, id, &bytes, mode, song, play_as),
            ToTransport::Unload => self.forward(CallbackCommand::Unload),
            ToTransport::Play => self.forward(CallbackCommand::Play),
            ToTransport::Pause => self.forward(CallbackCommand::Pause),
            ToTransport::Seek { order, row } => self.forward(CallbackCommand::Seek(order, row)),
            ToTransport::SeekTime { seconds } => self.forward(CallbackCommand::SeekTime(seconds)),
            ToTransport::Mute { channel, muted } => {
                self.forward(CallbackCommand::Mute(channel, muted));
            }
            ToTransport::Mode { mode } => self.forward(CallbackCommand::Mode(mode)),
            ToTransport::StereoSeparation { percent } => {
                if let Ok(clamped) = clamp_stereo_separation(percent) {
                    self.init.sticky_stereo = clamped;
                    self.forward(CallbackCommand::StereoSeparation(clamped));
                }
            }
            ToTransport::Interpolation { mode } => {
                self.init.sticky_interpolation = mode;
                self.forward(CallbackCommand::Interpolation(mode));
            }
            ToTransport::ModFilter { model } => {
                self.init.sticky_mod_filter = model;
                self.forward(CallbackCommand::ModFilter(model));
            }
            ToTransport::Volume { gain } => {
                if gain.is_finite() {
                    self.init.sticky_volume = gain.clamp(0.0_f32, 1.0_f32);
                    self.forward(CallbackCommand::Volume(self.init.sticky_volume));
                }
            }
            ToTransport::ReopenOutput => self.open_or_emit(true),
        }
        advance_sync(&self.init.sync, seq, true);
    }

    fn drain_retired(&mut self) {
        if let Some(ref mut stream) = self.active_stream {
            let drained = stream.control.drain_retired();
            record_retired(&self.init.sync, drained);
        }
    }

    pub(crate) fn teardown(&mut self) {
        if let Some(stream) = self.active_stream.take() {
            teardown_stream(stream, &self.init.sync);
        }
        lock_sync(&self.init.sync).closed = true;
        self.init.sync.1.notify_all();
    }

    pub(crate) fn run(mut self, cmd_rx: &Receiver<(u64, WorkerMessage)>) {
        self.open_initial();
        loop {
            self.check_stream_loss();
            if self.init.shutdown.load(Ordering::Acquire) {
                break;
            }
            let received = if self.active_stream.is_some() {
                cmd_rx.recv_timeout(self.init.poll_interval)
            } else {
                cmd_rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match received {
                Ok((_, WorkerMessage::Shutdown)) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
                Ok((seq, WorkerMessage::DrainRetired)) => {
                    self.drain_retired();
                    advance_sync(&self.init.sync, seq, true);
                }
                Ok((seq, WorkerMessage::Command(cmd))) => self.handle_command(seq, cmd),
            }
        }
        self.teardown();
    }
}

pub(crate) fn stream_loss_reason(
    ctrl: &CallbackControl,
    handle: &dyn AudioStreamHandle,
) -> Option<String> {
    handle.stream_error().or_else(|| {
        ctrl.stream_failed()
            .then(|| String::from("audio output stream failed during playback"))
    })
}

pub(crate) fn drain_control(control: &mut CallbackControl) {
    control.drain_retired();
    control.drain_reports();
}
