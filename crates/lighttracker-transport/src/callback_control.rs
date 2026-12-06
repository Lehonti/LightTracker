use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::Arc;

use lighttracker_engine::{
    ChannelCount, Engine, InterpolationMode, ModFilter, ModuleError, PlaybackMode,
};
use rtrb::{Consumer, Producer, PushError};

use crate::protocol::CallbackReport;

#[derive(Debug, Default)]
pub(crate) struct CallbackFlags {
    pub(crate) stop_requested: AtomicBool,
    pub(crate) songs_finished: AtomicUsize,
    pub(crate) dropped_view_reports: AtomicU64,
}

/// Commands consumed by [`crate::CallbackCore`] in FIFO order.
#[derive(Debug)]
pub enum CallbackCommand {
    InstallEngine {
        id: u64,
        engine: Box<Engine>,
        channels: ChannelCount,
    },
    EnqueuePass {
        engine: Box<Engine>,
        remaining_frames: u64,
    },
    Unload,
    Play,
    Pause,
    Seek(usize, usize),
    SeekTime(f64),
    Mute(usize, bool),
    Mode(PlaybackMode),
    StereoSeparation(f64),
    Interpolation(InterpolationMode),
    ModFilter(ModFilter),
    Volume(f32),
    MarkRefused {
        id: u64,
        error: ModuleError,
    },
}

#[derive(Debug)]
pub struct CallbackControl {
    cmd_tx: Producer<CallbackCommand>,
    retire_rx: Consumer<Box<Engine>>,
    report_rx: Option<Consumer<CallbackReport>>,
    stream_failed: Arc<AtomicBool>,
    flags: Arc<CallbackFlags>,
}

#[derive(Debug)]
pub struct ReportReceiver {
    rx: Consumer<CallbackReport>,
    flags: Arc<CallbackFlags>,
}

impl ReportReceiver {
    /// Non-blocking FIFO pop.
    pub fn pop(&mut self) -> Option<CallbackReport> {
        self.rx.pop().ok()
    }

    /// Unread reports currently queued.
    #[must_use]
    pub fn slots(&self) -> usize {
        self.rx.slots()
    }

    #[must_use]
    pub fn capacity(&self) -> usize {
        self.rx.buffer().capacity()
    }

    /// Count of periodic `View` reports dropped under ring backpressure.
    #[must_use]
    pub fn dropped_view_reports(&self) -> u64 {
        self.flags
            .dropped_view_reports
            .load(AtomicOrdering::Relaxed)
    }
}

impl CallbackControl {
    pub(crate) const fn new(
        cmd_tx: Producer<CallbackCommand>,
        retire_rx: Consumer<Box<Engine>>,
        report_rx: Consumer<CallbackReport>,
        stream_failed: Arc<AtomicBool>,
        flags: Arc<CallbackFlags>,
    ) -> Self {
        Self {
            cmd_tx,
            retire_rx,
            report_rx: Some(report_rx),
            stream_failed,
            flags,
        }
    }

    /// Non-blocking FIFO push.
    ///
    /// # Errors
    /// Returns `cmd` if the command ring is full.
    pub fn push_command(&mut self, cmd: CallbackCommand) -> Result<(), CallbackCommand> {
        self.cmd_tx
            .push(cmd)
            .map_err(|PushError::Full(returned)| returned)
    }

    pub(crate) fn drain_retired(&mut self) -> usize {
        let mut drained = 0_usize;
        while let Ok(done) = self.retire_rx.pop() {
            drop(done);
            drained = drained.saturating_add(1);
        }
        drained
    }

    pub(crate) fn drain_reports(&mut self) -> usize {
        let mut drained = 0_usize;
        if let Some(rx) = self.report_rx.as_mut() {
            while rx.pop().is_ok() {
                drained = drained.saturating_add(1);
            }
        }
        drained
    }

    /// Takes the single report receiver; subsequent calls return `None`.
    pub fn take_report_consumer(&mut self) -> Option<ReportReceiver> {
        self.report_rx.take().map(|rx| ReportReceiver {
            rx,
            flags: Arc::clone(&self.flags),
        })
    }

    pub(crate) fn request_stop(&self) {
        self.flags
            .stop_requested
            .store(true, AtomicOrdering::Release);
    }

    #[must_use]
    pub(crate) fn stream_failed(&self) -> bool {
        self.stream_failed.load(AtomicOrdering::Acquire)
    }

    #[must_use]
    pub(crate) fn songs_finished(&self) -> usize {
        self.flags.songs_finished.load(AtomicOrdering::Acquire)
    }

    /// Count of periodic `View` reports dropped under ring backpressure.
    #[must_use]
    pub fn dropped_view_reports(&self) -> u64 {
        self.flags
            .dropped_view_reports
            .load(AtomicOrdering::Relaxed)
    }
}
