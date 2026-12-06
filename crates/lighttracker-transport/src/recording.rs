use core::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use crate::audio_callback::CallbackCore;
use crate::ports::{AudioOpenError, AudioOutputPort, AudioStreamHandle};
use crate::protocol::{AudioStreamConfig, OutputSampleFormat};

/// Hook wrapping each `CallbackCore::render_into_*` call with no internal mutex held;
/// re-entrant changes via [`RecordingDriver`] take effect on the next callback.
pub type CallbackProbeFn = Box<dyn FnMut(&mut dyn FnMut()) + Send>;

struct RecordingShared {
    config: AudioStreamConfig,
    unavailable_reason: Option<String>,
    f32_samples: Vec<f32>,
    i16_samples: Vec<i16>,
    u16_samples: Vec<u16>,
    i32_samples: Vec<i32>,
    callbacks_run: usize,
    probe: Option<CallbackProbeFn>,
    probe_generation: u64,
    manual_core: Option<CallbackCore>,
    stream_generation: u64,
    forced_stream_error: Option<String>,
    scratch_f32: Vec<f32>,
}

impl fmt::Debug for RecordingShared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecordingShared")
            .field("config", &self.config)
            .field("f32_len", &self.f32_samples.len())
            .field("i16_len", &self.i16_samples.len())
            .field("u16_len", &self.u16_samples.len())
            .field("i32_len", &self.i32_samples.len())
            .field("callbacks_run", &self.callbacks_run)
            .field("manual_active", &self.manual_core.is_some())
            .finish()
    }
}

fn lock_shared(shared: &Arc<Mutex<RecordingShared>>) -> std::sync::MutexGuard<'_, RecordingShared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Clone)]
pub struct RecordingDriver {
    shared: Arc<Mutex<RecordingShared>>,
}

impl RecordingDriver {
    /// Wraps each `CallbackCore::render_into_*` call with no internal mutex held.
    pub fn set_callback_probe(&self, probe: CallbackProbeFn) {
        let mut guard = lock_shared(&self.shared);
        guard.probe = Some(probe);
        guard.probe_generation = guard.probe_generation.wrapping_add(1);
    }

    pub fn clear_callback_probe(&self) {
        let mut guard = lock_shared(&self.shared);
        guard.probe = None;
        guard.probe_generation = guard.probe_generation.wrapping_add(1);
    }

    /// Sets the config returned by subsequent `probe_config` calls.
    pub fn set_next_config(&self, config: AudioStreamConfig) {
        lock_shared(&self.shared).config = config;
    }

    pub fn fail_active_stream(&self, reason: impl Into<String>) {
        let mut guard = lock_shared(&self.shared);
        let msg = reason.into();
        if let Some(ref core) = guard.manual_core {
            core.mark_stream_failed();
        }
        guard.forced_stream_error = Some(msg);
    }

    /// Pumps `frames` through [`CallbackCore`] without holding the internal mutex; returns interleaved samples.
    ///
    /// # Errors
    /// Returns [`AudioOpenError::StreamLost`] if no manual stream is active or a failure was injected.
    pub fn pump_f32_frames(&self, frames: usize) -> Result<Vec<f32>, AudioOpenError> {
        let (mut core, mut scratch, channels, generation) = {
            let mut guard = lock_shared(&self.shared);
            if let Some(ref err) = guard.forced_stream_error {
                return Err(AudioOpenError::StreamLost(err.clone()));
            }
            let Some(core) = guard.manual_core.take() else {
                return Err(AudioOpenError::StreamLost(String::from(
                    "no active manual recording stream",
                )));
            };
            let generation = guard.stream_generation;
            let channels = usize::from(core.config().channels);
            let samples = frames.saturating_mul(channels);
            let mut scratch = core::mem::take(&mut guard.scratch_f32);
            if scratch.len() < samples {
                scratch.resize(samples, 0.0_f32);
            }
            (core, scratch, channels, generation)
        };

        let samples = frames.saturating_mul(channels);
        if let Some(slice) = scratch.get_mut(..samples) {
            invoke_with_probe(&self.shared, &mut || core.render_into_f32(slice));
        }

        let recorded_chunk = scratch
            .get(..samples)
            .map_or_else(Vec::new, <[f32]>::to_vec);

        let mut guard = lock_shared(&self.shared);
        guard.scratch_f32 = scratch;
        if guard.forced_stream_error.is_none() && guard.stream_generation == generation {
            guard.manual_core = Some(core);
        }
        guard.f32_samples.extend_from_slice(&recorded_chunk);
        guard.callbacks_run = guard.callbacks_run.saturating_add(1);
        Ok(recorded_chunk)
    }

    pub fn clear_recorded_f32(&self) {
        lock_shared(&self.shared).f32_samples.clear();
    }
}

#[derive(Debug)]
pub struct RecordingAudioOutput {
    buffer_frames: Vec<usize>,
    fail_on_callback: Option<usize>,
    manual_pump: bool,
    shared: Arc<Mutex<RecordingShared>>,
}

impl RecordingAudioOutput {
    /// Empty `buffer_frames` defaults to `[256]`.
    #[must_use]
    pub fn new(config: AudioStreamConfig, buffer_frames: Vec<usize>) -> Self {
        let schedule = if buffer_frames.is_empty() {
            vec![256]
        } else {
            buffer_frames
        };
        Self {
            buffer_frames: schedule,
            fail_on_callback: None,
            manual_pump: false,
            shared: Arc::new(Mutex::new(RecordingShared {
                config,
                unavailable_reason: None,
                f32_samples: Vec::new(),
                i16_samples: Vec::new(),
                u16_samples: Vec::new(),
                i32_samples: Vec::new(),
                callbacks_run: 0,
                probe: None,
                probe_generation: 0,
                manual_core: None,
                stream_generation: 0,
                forced_stream_error: None,
                scratch_f32: Vec::new(),
            })),
        }
    }

    #[must_use]
    pub fn new_manual(config: AudioStreamConfig) -> (Self, RecordingDriver) {
        let mut out = Self::new(config, vec![128]);
        out.manual_pump = true;
        let driver = RecordingDriver {
            shared: Arc::clone(&out.shared),
        };
        (out, driver)
    }

    #[must_use]
    pub fn unavailable(reason: impl Into<String>) -> Self {
        let out = Self::new(
            AudioStreamConfig {
                sample_rate: 48_000,
                channels: 2,
                sample_format: OutputSampleFormat::F32,
            },
            vec![256],
        );
        lock_shared(&out.shared).unavailable_reason = Some(reason.into());
        out
    }

    /// Fails with `StreamLost` at 0-based `callback_idx`.
    #[must_use]
    pub const fn with_mid_stream_error_at(mut self, callback_idx: usize) -> Self {
        self.fail_on_callback = Some(callback_idx);
        self
    }

    /// Wraps each `CallbackCore::render_into_*` call with no internal mutex held.
    pub fn set_callback_probe(&mut self, probe: CallbackProbeFn) {
        let mut guard = lock_shared(&self.shared);
        guard.probe = Some(probe);
        guard.probe_generation = guard.probe_generation.wrapping_add(1);
    }

    #[must_use]
    pub fn recorded_f32(&self) -> Vec<f32> {
        lock_shared(&self.shared).f32_samples.clone()
    }

    #[must_use]
    pub fn recorded_i16(&self) -> Vec<i16> {
        lock_shared(&self.shared).i16_samples.clone()
    }

    #[must_use]
    pub fn recorded_u16(&self) -> Vec<u16> {
        lock_shared(&self.shared).u16_samples.clone()
    }

    #[must_use]
    pub fn recorded_i32(&self) -> Vec<i32> {
        lock_shared(&self.shared).i32_samples.clone()
    }
}

struct RecordingStreamHandle {
    config: AudioStreamConfig,
    core: CallbackCore,
    buffer_frames: Vec<usize>,
    schedule_idx: usize,
    fail_on_callback: Option<usize>,
    stream_error: Option<String>,
    shared: Arc<Mutex<RecordingShared>>,
    scratch_f32: Vec<f32>,
    scratch_i16: Vec<i16>,
    scratch_u16: Vec<u16>,
    scratch_i32: Vec<i32>,
}

fn invoke_with_probe(shared: &Arc<Mutex<RecordingShared>>, render: &mut dyn FnMut()) {
    let (mut probe, probe_gen) = {
        let mut guard = lock_shared(shared);
        (guard.probe.take(), guard.probe_generation)
    };
    if let Some(ref mut hook) = probe {
        hook(render);
    } else {
        render();
    }
    let mut guard = lock_shared(shared);
    if guard.probe_generation == probe_gen {
        guard.probe = probe;
    }
}

fn step_typed<T: Copy>(
    shared: &Arc<Mutex<RecordingShared>>,
    scratch: &mut [T],
    samples: usize,
    mut render: impl FnMut(&mut [T]),
    recorded: impl FnOnce(&mut RecordingShared) -> &mut Vec<T>,
) {
    if let Some(slice) = scratch.get_mut(..samples) {
        invoke_with_probe(shared, &mut || render(slice));
        recorded(&mut lock_shared(shared)).extend_from_slice(slice);
    }
}

impl AudioStreamHandle for RecordingStreamHandle {
    fn step(&mut self) -> Result<bool, AudioOpenError> {
        let cb_idx = lock_shared(&self.shared).callbacks_run;
        if let Some(fail_at) = self.fail_on_callback
            && cb_idx >= fail_at
        {
            let msg = format!("simulated mid-stream audio device loss at callback {cb_idx}");
            self.core.mark_stream_failed();
            self.stream_error = Some(msg.clone());
            return Err(AudioOpenError::StreamLost(msg));
        }

        let frames = self
            .buffer_frames
            .get(self.schedule_idx % self.buffer_frames.len())
            .copied()
            .unwrap_or(256);
        self.schedule_idx = self.schedule_idx.saturating_add(1);
        let samples = frames.saturating_mul(usize::from(self.config.channels));

        match self.config.sample_format {
            OutputSampleFormat::F32 => step_typed(
                &self.shared,
                &mut self.scratch_f32,
                samples,
                |s| self.core.render_into_f32(s),
                |sh| &mut sh.f32_samples,
            ),
            OutputSampleFormat::I16 => step_typed(
                &self.shared,
                &mut self.scratch_i16,
                samples,
                |s| self.core.render_into_i16(s),
                |sh| &mut sh.i16_samples,
            ),
            OutputSampleFormat::U16 => step_typed(
                &self.shared,
                &mut self.scratch_u16,
                samples,
                |s| self.core.render_into_u16(s),
                |sh| &mut sh.u16_samples,
            ),
            OutputSampleFormat::I32 => step_typed(
                &self.shared,
                &mut self.scratch_i32,
                samples,
                |s| self.core.render_into_i32(s),
                |sh| &mut sh.i32_samples,
            ),
        }

        let mut shared = lock_shared(&self.shared);
        shared.callbacks_run = shared.callbacks_run.saturating_add(1);
        Ok(true)
    }

    fn stream_error(&self) -> Option<String> {
        self.stream_error.clone()
    }
}

struct ManualStreamHandle {
    shared: Arc<Mutex<RecordingShared>>,
    generation: u64,
}

impl AudioStreamHandle for ManualStreamHandle {
    fn step(&mut self) -> Result<bool, AudioOpenError> {
        if let Some(err) = lock_shared(&self.shared).forced_stream_error.clone() {
            return Err(AudioOpenError::StreamLost(err));
        }
        Ok(true)
    }

    fn stream_error(&self) -> Option<String> {
        lock_shared(&self.shared).forced_stream_error.clone()
    }
}

impl Drop for ManualStreamHandle {
    fn drop(&mut self) {
        let mut guard = lock_shared(&self.shared);
        if guard.stream_generation == self.generation {
            guard.stream_generation = guard.stream_generation.wrapping_add(1);
            let _ = guard.manual_core.take();
        }
    }
}

impl AudioOutputPort for RecordingAudioOutput {
    fn probe_config(&self) -> Result<AudioStreamConfig, AudioOpenError> {
        let guard = lock_shared(&self.shared);
        if let Some(ref reason) = guard.unavailable_reason {
            return Err(AudioOpenError::Unavailable(reason.clone()));
        }
        Ok(guard.config)
    }

    fn start_stream(
        &mut self,
        config: AudioStreamConfig,
        core: CallbackCore,
    ) -> Result<Box<dyn AudioStreamHandle>, AudioOpenError> {
        if let Some(reason) = lock_shared(&self.shared).unavailable_reason.clone() {
            return Err(AudioOpenError::Unavailable(reason));
        }
        if self.manual_pump {
            let mut guard = lock_shared(&self.shared);
            guard.stream_generation = guard.stream_generation.wrapping_add(1);
            let generation = guard.stream_generation;
            guard.forced_stream_error = None;
            guard.manual_core = Some(core);
            return Ok(Box::new(ManualStreamHandle {
                shared: Arc::clone(&self.shared),
                generation,
            }));
        }
        let max_frames = self.buffer_frames.iter().copied().max().unwrap_or(256);
        let max_samples = max_frames.saturating_mul(usize::from(config.channels));
        Ok(Box::new(RecordingStreamHandle {
            config,
            core,
            buffer_frames: self.buffer_frames.clone(),
            schedule_idx: 0,
            fail_on_callback: self.fail_on_callback,
            stream_error: None,
            shared: Arc::clone(&self.shared),
            scratch_f32: vec![0.0_f32; max_samples],
            scratch_i16: vec![0_i16; max_samples],
            scratch_u16: vec![32_768_u16; max_samples],
            scratch_i32: vec![0_i32; max_samples],
        }))
    }
}
