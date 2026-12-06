use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::audio_callback::CallbackCore;
use crate::ports::{AudioOpenError, AudioOutputPort, AudioStreamHandle};
use crate::protocol::{AudioStreamConfig, OutputSampleFormat};

/// `AudioOutputPort` using `cpal`'s default host and output device.
#[derive(Debug, Clone, Copy)]
pub struct CpalAudioOutput {
    should_stop: fn() -> bool,
}

impl CpalAudioOutput {
    /// `should_stop` is polled on the control thread to end [`AudioStreamHandle::step`].
    #[must_use]
    pub const fn new(should_stop: fn() -> bool) -> Self {
        Self { should_stop }
    }
}

struct CpalStreamHandle {
    _stream: cpal::Stream,
    stream_failed: Arc<AtomicBool>,
    should_stop: fn() -> bool,
}

impl fmt::Debug for CpalStreamHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpalStreamHandle")
            .field("stream_failed", &self.stream_failed.load(Ordering::Acquire))
            .finish()
    }
}

impl AudioStreamHandle for CpalStreamHandle {
    fn step(&mut self) -> Result<bool, AudioOpenError> {
        if (self.should_stop)() {
            return Ok(false);
        }
        if self.stream_failed.load(Ordering::Acquire) {
            return Err(AudioOpenError::StreamLost(String::from(
                "audio output stream failed during playback",
            )));
        }
        std::thread::sleep(Duration::from_millis(10));
        if (self.should_stop)() {
            return Ok(false);
        }
        if self.stream_failed.load(Ordering::Acquire) {
            return Err(AudioOpenError::StreamLost(String::from(
                "audio output stream failed during playback",
            )));
        }
        Ok(true)
    }

    fn stream_error(&self) -> Option<String> {
        self.stream_failed
            .load(Ordering::Acquire)
            .then(|| String::from("audio output stream failed during playback"))
    }
}

fn map_sample_format(fmt: cpal::SampleFormat) -> Result<OutputSampleFormat, AudioOpenError> {
    match fmt {
        cpal::SampleFormat::F32 => Ok(OutputSampleFormat::F32),
        cpal::SampleFormat::I16 => Ok(OutputSampleFormat::I16),
        cpal::SampleFormat::U16 => Ok(OutputSampleFormat::U16),
        cpal::SampleFormat::I32 => Ok(OutputSampleFormat::I32),
        cpal::SampleFormat::I8
        | cpal::SampleFormat::U8
        | cpal::SampleFormat::I24
        | cpal::SampleFormat::U24
        | cpal::SampleFormat::U32
        | cpal::SampleFormat::I64
        | cpal::SampleFormat::U64
        | cpal::SampleFormat::F64
        | cpal::SampleFormat::DsdU8
        | cpal::SampleFormat::DsdU16
        | cpal::SampleFormat::DsdU32
        | _ => Err(AudioOpenError::Unavailable(format!(
            "unsupported audio output sample format: {fmt:?}"
        ))),
    }
}

fn default_output_device() -> Result<cpal::Device, AudioOpenError> {
    let host = cpal::default_host();
    host.default_output_device().ok_or_else(|| {
        AudioOpenError::Unavailable(String::from("no default audio output device available"))
    })
}

impl AudioOutputPort for CpalAudioOutput {
    fn probe_config(&self) -> Result<AudioStreamConfig, AudioOpenError> {
        let device = default_output_device()?;
        let supported = device.default_output_config().map_err(|err| {
            AudioOpenError::Unavailable(format!(
                "default audio output device configuration unavailable: {err}"
            ))
        })?;
        let sample_format = map_sample_format(supported.sample_format())?;
        Ok(AudioStreamConfig {
            sample_rate: supported.sample_rate(),
            channels: supported.channels(),
            sample_format,
        })
    }

    fn start_stream(
        &mut self,
        config: AudioStreamConfig,
        mut core: CallbackCore,
    ) -> Result<Box<dyn AudioStreamHandle>, AudioOpenError> {
        let device = default_output_device()?;
        let stream_config = cpal::StreamConfig {
            channels: config.channels,
            sample_rate: config.sample_rate,
            buffer_size: cpal::BufferSize::Default,
        };
        let stream_failed = core.stream_failed_flag();
        let err_flag = Arc::clone(&stream_failed);
        let err_fn = move |_err| {
            err_flag.store(true, Ordering::Release);
        };

        let stream = match config.sample_format {
            OutputSampleFormat::F32 => device.build_output_stream(
                stream_config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    core.render_into_f32(data);
                },
                err_fn,
                None,
            ),
            OutputSampleFormat::I16 => device.build_output_stream(
                stream_config,
                move |data: &mut [i16], _: &cpal::OutputCallbackInfo| {
                    core.render_into_i16(data);
                },
                err_fn,
                None,
            ),
            OutputSampleFormat::U16 => device.build_output_stream(
                stream_config,
                move |data: &mut [u16], _: &cpal::OutputCallbackInfo| {
                    core.render_into_u16(data);
                },
                err_fn,
                None,
            ),
            OutputSampleFormat::I32 => device.build_output_stream(
                stream_config,
                move |data: &mut [i32], _: &cpal::OutputCallbackInfo| {
                    core.render_into_i32(data);
                },
                err_fn,
                None,
            ),
        }
        .map_err(|err| {
            AudioOpenError::Unavailable(format!("failed to build audio output stream: {err}"))
        })?;

        stream.play().map_err(|err| {
            AudioOpenError::Unavailable(format!("failed to start audio output stream: {err}"))
        })?;

        Ok(Box::new(CpalStreamHandle {
            _stream: stream,
            stream_failed,
            should_stop: self.should_stop,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_sample_format_covers_supported_and_rejects_unsupported_variants() {
        assert_eq!(
            map_sample_format(cpal::SampleFormat::F32),
            Ok(OutputSampleFormat::F32)
        );
        assert_eq!(
            map_sample_format(cpal::SampleFormat::I16),
            Ok(OutputSampleFormat::I16)
        );
        assert_eq!(
            map_sample_format(cpal::SampleFormat::U16),
            Ok(OutputSampleFormat::U16)
        );
        assert_eq!(
            map_sample_format(cpal::SampleFormat::I32),
            Ok(OutputSampleFormat::I32)
        );
        for unsupported in [
            cpal::SampleFormat::I8,
            cpal::SampleFormat::U8,
            cpal::SampleFormat::I24,
            cpal::SampleFormat::U24,
            cpal::SampleFormat::U32,
            cpal::SampleFormat::I64,
            cpal::SampleFormat::U64,
            cpal::SampleFormat::F64,
            cpal::SampleFormat::DsdU8,
            cpal::SampleFormat::DsdU16,
            cpal::SampleFormat::DsdU32,
        ] {
            assert!(
                matches!(
                    map_sample_format(unsupported),
                    Err(AudioOpenError::Unavailable(_))
                ),
                "expected Unavailable for {unsupported:?}"
            );
        }
    }
}
