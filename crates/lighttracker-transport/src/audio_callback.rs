use core::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;

use lighttracker_engine::{
    ChannelCount, Engine, EngineView, StereoSeparationError, clamp_stereo_separation,
};
use rtrb::{Consumer, Producer, PushError, RingBuffer};

use crate::callback_control::{CallbackCommand, CallbackControl, CallbackFlags};
use crate::protocol::{
    AudioStreamConfig, CallbackReport, OutputSample, REPORT_FRAMES, seek_seconds_to_frame,
};

const CALLBACK_SCRATCH_FRAMES: usize = 1_024;

const MIN_COMMAND_RING_CAPACITY: usize = 256;
const MIN_RETIRE_RING_CAPACITY: usize = 64;
const REPORT_RING_CAPACITY: usize = 1_024;
const LIFECYCLE_RESERVE_SLOTS: usize = 64;

#[derive(Debug, Clone, Copy)]
enum ActiveMode {
    Interactive { id: u64, channels: ChannelCount },
    Pass { remaining_frames: u64 },
}

#[derive(Debug)]
struct ActiveEngine {
    engine: Box<Engine>,
    mode: ActiveMode,
}

fn capture_view(engine: &Engine, channels: ChannelCount) -> EngineView {
    let mut view = EngineView::empty(channels);
    engine.view_into(&mut view);
    view
}

/// Wait-free, lock-free, zero-alloc/zero-free audio callback state; `render_into_*` writes interleaved PCM.
#[derive(Debug)]
pub struct CallbackCore {
    config: AudioStreamConfig,
    cmd_rx: Consumer<CallbackCommand>,
    retire_tx: Producer<Box<Engine>>,
    report_tx: Producer<CallbackReport>,
    active: Option<ActiveEngine>,
    pending_retire: Option<Box<Engine>>,
    pending_lifecycle: Option<CallbackReport>,
    playing: bool,
    end_reported: bool,
    since_report: usize,
    volume: f32,
    scratch_left: Box<[f32]>,
    scratch_right: Box<[f32]>,
    scratch_mono: Box<[f32]>,
    stream_failed: Arc<AtomicBool>,
    flags: Arc<CallbackFlags>,
}

impl CallbackCore {
    /// Allocates ring buffers and callback scratch on the control thread.
    #[must_use]
    pub fn channel_pair(config: AudioStreamConfig, capacity: usize) -> (CallbackControl, Self) {
        let (cmd_tx, cmd_rx) =
            RingBuffer::<CallbackCommand>::new(capacity.max(MIN_COMMAND_RING_CAPACITY));
        let (retire_tx, retire_rx) =
            RingBuffer::<Box<Engine>>::new(capacity.max(MIN_RETIRE_RING_CAPACITY));
        let (report_tx, report_rx) = RingBuffer::<CallbackReport>::new(REPORT_RING_CAPACITY);
        let stream_failed = Arc::new(AtomicBool::new(false));
        let flags = Arc::new(CallbackFlags::default());
        let control = CallbackControl::new(
            cmd_tx,
            retire_rx,
            report_rx,
            Arc::clone(&stream_failed),
            Arc::clone(&flags),
        );
        let core = Self {
            config,
            cmd_rx,
            retire_tx,
            report_tx,
            active: None,
            pending_retire: None,
            pending_lifecycle: None,
            playing: false,
            end_reported: false,
            since_report: 0,
            volume: 1.0_f32,
            scratch_left: vec![0.0_f32; CALLBACK_SCRATCH_FRAMES].into_boxed_slice(),
            scratch_right: vec![0.0_f32; CALLBACK_SCRATCH_FRAMES].into_boxed_slice(),
            scratch_mono: vec![0.0_f32; CALLBACK_SCRATCH_FRAMES].into_boxed_slice(),
            stream_failed,
            flags,
        };
        (control, core)
    }

    #[must_use]
    pub(crate) const fn config(&self) -> AudioStreamConfig {
        self.config
    }

    /// Atomic flag a host stream-error callback can store `true` into without locking.
    #[must_use]
    pub fn stream_failed_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stream_failed)
    }

    pub(crate) fn mark_stream_failed(&self) {
        self.stream_failed.store(true, AtomicOrdering::Release);
    }

    pub fn render_into_f32(&mut self, out: &mut [f32]) {
        self.render_into_typed(out);
    }

    pub fn render_into_i16(&mut self, out: &mut [i16]) {
        self.render_into_typed(out);
    }

    pub fn render_into_u16(&mut self, out: &mut [u16]) {
        self.render_into_typed(out);
    }

    pub fn render_into_i32(&mut self, out: &mut [i32]) {
        self.render_into_typed(out);
    }

    fn flush_pending(&mut self) -> bool {
        if let Some(retired) = self.pending_retire.take()
            && let Err(PushError::Full(returned)) = self.retire_tx.push(retired)
        {
            self.pending_retire = Some(returned);
            return false;
        }
        if let Some(report) = self.pending_lifecycle.take()
            && let Err(PushError::Full(returned)) = self.report_tx.push(report)
        {
            self.pending_lifecycle = Some(returned);
            return false;
        }
        true
    }

    fn retire_engine(&mut self, engine: Box<Engine>) {
        if let Err(PushError::Full(returned)) = self.retire_tx.push(engine) {
            self.pending_retire = Some(returned);
        }
    }

    fn push_lifecycle(&mut self, report: CallbackReport) {
        if let Err(PushError::Full(returned)) = self.report_tx.push(report) {
            self.pending_lifecycle = Some(returned);
        }
    }

    fn emit_interactive_view(&mut self) {
        if let Some(active) = self.active.as_ref()
            && let ActiveMode::Interactive { id, channels } = active.mode
        {
            let view = capture_view(&active.engine, channels);
            self.push_lifecycle(CallbackReport::View { id, view });
        }
    }

    fn reset_active(&mut self) {
        if let Some(prev) = self.active.take() {
            self.retire_engine(prev.engine);
        }
        self.playing = false;
        self.end_reported = false;
        self.since_report = 0;
    }

    fn retire_finished_pass(&mut self) {
        let done = self.active.as_ref().is_some_and(|a| {
            matches!(a.mode, ActiveMode::Pass { remaining_frames } if remaining_frames == 0 || a.engine.ended())
        });
        if done
            && self.pending_retire.is_none()
            && let Some(finished) = self.active.take()
        {
            self.retire_engine(finished.engine);
            self.flags
                .songs_finished
                .fetch_add(1, AtomicOrdering::Release);
            self.playing = false;
            self.end_reported = false;
            self.since_report = 0;
        }
    }

    fn drain_commands(&mut self) {
        while self.flush_pending() {
            if self.active.is_some()
                && matches!(self.cmd_rx.peek(), Ok(CallbackCommand::EnqueuePass { .. }))
            {
                break;
            }
            let Ok(cmd) = self.cmd_rx.pop() else {
                break;
            };
            self.apply_command(cmd);
        }
    }

    fn apply_command(&mut self, cmd: CallbackCommand) {
        match cmd {
            CallbackCommand::InstallEngine {
                id,
                engine,
                channels,
            } => {
                self.reset_active();
                let view = capture_view(&engine, channels);
                self.active = Some(ActiveEngine {
                    engine,
                    mode: ActiveMode::Interactive { id, channels },
                });
                self.push_lifecycle(CallbackReport::Loaded { id, view });
            }
            CallbackCommand::EnqueuePass {
                engine,
                remaining_frames,
            } => {
                self.reset_active();
                self.active = Some(ActiveEngine {
                    engine,
                    mode: ActiveMode::Pass { remaining_frames },
                });
                self.playing = true;
            }
            CallbackCommand::Unload => self.reset_active(),
            CallbackCommand::Play => self.playing = true,
            CallbackCommand::Pause => {
                self.playing = false;
                self.emit_interactive_view();
            }
            CallbackCommand::Seek(order, row) => {
                if let Some(active) = self.active.as_mut() {
                    active.engine.seek(order, row);
                }
                self.end_reported = false;
                self.emit_interactive_view();
            }
            CallbackCommand::SeekTime(seconds) => {
                let target = seek_seconds_to_frame(seconds, f64::from(self.config.sample_rate));
                if let Some(active) = self.active.as_mut() {
                    active.engine.seek_frame(target);
                }
                self.end_reported = false;
                self.emit_interactive_view();
            }
            CallbackCommand::Mute(ch, muted) => {
                if let Some(active) = self.active.as_mut() {
                    active.engine.set_muted(ch, muted);
                }
            }
            CallbackCommand::Mode(mode) => {
                if let Some(active) = self.active.as_mut() {
                    active.engine.set_mode(mode);
                }
            }
            CallbackCommand::StereoSeparation(percent) => {
                if let Ok(clamped) = clamp_stereo_separation(percent)
                    && let Some(active) = self.active.as_mut()
                {
                    match active.engine.set_stereo_separation(clamped) {
                        Ok(()) | Err(StereoSeparationError::NotANumber) => {}
                    }
                }
            }
            CallbackCommand::Interpolation(mode) => {
                if let Some(active) = self.active.as_mut() {
                    active.engine.set_interpolation(mode);
                }
            }
            CallbackCommand::ModFilter(model) => {
                if let Some(active) = self.active.as_mut() {
                    active.engine.set_mod_filter(model);
                }
            }
            CallbackCommand::Volume(gain) => {
                if gain.is_finite() {
                    self.volume = gain.clamp(0.0_f32, 1.0_f32);
                }
            }
            CallbackCommand::MarkRefused { id, error } => {
                self.reset_active();
                self.push_lifecycle(CallbackReport::Refused { id, error });
            }
        }
    }

    fn render_chunk<S: OutputSample>(&mut self, channels: usize, chunk: usize, dst: &mut [S]) {
        let Some(active) = self.active.as_mut() else {
            dst.fill(S::SILENCE);
            return;
        };
        let scale = self.volume.to_bits() != 1.0_f32.to_bits();
        let vol = self.volume;
        if channels == 1 {
            if active
                .engine
                .render_mono(&mut self.scratch_mono, chunk, 0)
                .is_ok()
                && let Some(src) = self.scratch_mono.get(..chunk)
            {
                for (&s, slot) in src.iter().zip(dst.iter_mut()) {
                    *slot = S::from_f32(if scale { s * vol } else { s });
                }
                return;
            }
        } else if active
            .engine
            .render(&mut self.scratch_left, &mut self.scratch_right, chunk, 0)
            .is_ok()
            && let (Some(sl), Some(sr)) = (
                self.scratch_left.get(..chunk),
                self.scratch_right.get(..chunk),
            )
        {
            for ((&l, &r), frame) in sl.iter().zip(sr.iter()).zip(dst.chunks_exact_mut(channels)) {
                if let Some((first, rest)) = frame.split_first_mut() {
                    *first = S::from_f32(if scale { l * vol } else { l });
                    if let Some((second, extras)) = rest.split_first_mut() {
                        *second = S::from_f32(if scale { r * vol } else { r });
                        extras.fill(S::SILENCE);
                    }
                }
            }
            return;
        }
        dst.fill(S::SILENCE);
    }

    fn render_into_typed<S: OutputSample>(&mut self, out: &mut [S]) {
        let channels = usize::from(self.config.channels);
        if channels == 0 {
            out.fill(S::SILENCE);
            return;
        }
        let total_frames = out.len() / channels;
        let used = total_frames.saturating_mul(channels);
        if let Some(tail) = out.get_mut(used..) {
            tail.fill(S::SILENCE);
        }
        if self.flags.stop_requested.load(AtomicOrdering::Acquire)
            || self.stream_failed.load(AtomicOrdering::Acquire)
        {
            if let Some(body) = out.get_mut(..used) {
                body.fill(S::SILENCE);
            }
            return;
        }

        self.retire_finished_pass();
        self.drain_commands();

        let mut cursor = 0_usize;
        while cursor < total_frames {
            self.retire_finished_pass();
            if self.active.is_none() {
                self.drain_commands();
            }
            let Some(active) = self.active.as_ref() else {
                fill_silence_from(out, cursor, channels, used);
                break;
            };
            let (is_pass, rem) = match active.mode {
                ActiveMode::Pass { remaining_frames } => (true, remaining_frames),
                ActiveMode::Interactive { .. } => (false, u64::MAX),
            };
            if is_pass && (rem == 0 || active.engine.ended()) {
                self.retire_finished_pass();
                if self.active.is_none() {
                    continue;
                }
                fill_silence_from(out, cursor, channels, used);
                break;
            }
            if !is_pass && (!self.playing || self.pending_lifecycle.is_some()) {
                fill_silence_from(out, cursor, channels, used);
                break;
            }

            let chunk = total_frames
                .saturating_sub(cursor)
                .min(usize::try_from(rem).unwrap_or(usize::MAX))
                .min(CALLBACK_SCRATCH_FRAMES);
            let start = cursor.saturating_mul(channels);
            let end = cursor.saturating_add(chunk).saturating_mul(channels);
            let Some(dst) = out.get_mut(start..end) else {
                break;
            };
            self.render_chunk(channels, chunk, dst);
            cursor = cursor.saturating_add(chunk);

            if is_pass {
                if let Some(active) = self.active.as_mut()
                    && let ActiveMode::Pass {
                        ref mut remaining_frames,
                    } = active.mode
                {
                    *remaining_frames =
                        remaining_frames.saturating_sub(u64::try_from(chunk).unwrap_or(u64::MAX));
                }
                continue;
            }

            self.since_report = self.since_report.saturating_add(chunk);
            if self.post_interactive_chunk() {
                fill_silence_from(out, cursor, channels, used);
                break;
            }
        }
        self.retire_finished_pass();
    }

    fn post_interactive_chunk(&mut self) -> bool {
        let Some(active) = self.active.as_ref() else {
            return false;
        };
        let ActiveMode::Interactive { id, channels } = active.mode else {
            return false;
        };
        if active.engine.ended() && !self.end_reported {
            let report = CallbackReport::Ended {
                id,
                view: capture_view(&active.engine, channels),
            };
            self.end_reported = true;
            self.playing = false;
            self.push_lifecycle(report);
            return true;
        }
        if self.since_report >= REPORT_FRAMES {
            self.since_report = 0;
            if self.report_tx.slots() > LIFECYCLE_RESERVE_SLOTS {
                let report = CallbackReport::View {
                    id,
                    view: capture_view(&active.engine, channels),
                };
                if self.report_tx.push(report).is_err() {
                    self.flags
                        .dropped_view_reports
                        .fetch_add(1, AtomicOrdering::Relaxed);
                }
            } else {
                self.flags
                    .dropped_view_reports
                    .fetch_add(1, AtomicOrdering::Relaxed);
            }
        }
        false
    }
}

fn fill_silence_from<S: OutputSample>(out: &mut [S], cursor: usize, channels: usize, used: usize) {
    if let Some(rem) = out.get_mut(cursor.saturating_mul(channels)..used) {
        rem.fill(S::SILENCE);
    }
}
