use core::fmt;

use crate::audio_callback::CallbackCore;
use crate::protocol::AudioStreamConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioOpenError {
    Unavailable(String),
    StreamLost(String),
}

impl fmt::Display for AudioOpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(msg) | Self::StreamLost(msg) => f.write_str(msg),
        }
    }
}

impl core::error::Error for AudioOpenError {}

pub trait AudioStreamHandle {
    /// Polls or advances the stream; returns `Ok(false)` on clean stop.
    ///
    /// # Errors
    /// Returns [`AudioOpenError::StreamLost`] if the device fails mid-playback.
    fn step(&mut self) -> Result<bool, AudioOpenError>;

    fn stream_error(&self) -> Option<String>;
}

pub trait AudioOutputPort {
    /// # Errors
    /// Returns [`AudioOpenError::Unavailable`] if no usable output device or config exists.
    fn probe_config(&self) -> Result<AudioStreamConfig, AudioOpenError>;

    /// # Errors
    /// Returns [`AudioOpenError::Unavailable`] if the stream cannot be built or started.
    fn start_stream(
        &mut self,
        config: AudioStreamConfig,
        core: CallbackCore,
    ) -> Result<Box<dyn AudioStreamHandle>, AudioOpenError>;
}
