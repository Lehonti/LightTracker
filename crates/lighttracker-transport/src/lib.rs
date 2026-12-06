#![forbid(unsafe_code)]

mod audio_callback;
mod callback_control;
#[cfg(feature = "cpal-output")]
mod cpal_adapter;
mod ports;
pub mod protocol;
mod recording;
mod transport;
mod worker;

pub use audio_callback::CallbackCore;
pub use callback_control::{CallbackCommand, CallbackControl, ReportReceiver};
#[cfg(feature = "cpal-output")]
pub use cpal_adapter::CpalAudioOutput;
pub use ports::{AudioOpenError, AudioOutputPort, AudioStreamHandle};
pub use protocol::{
    AudioStreamConfig, CallbackReport, OutputEvent, OutputSampleFormat, REPORT_FRAMES,
    SequenceSettings, ToTransport, TransportReport,
};
pub use recording::{CallbackProbeFn, RecordingAudioOutput, RecordingDriver};
pub use transport::{
    NativeTransport, PlayedPassSummary, TransportConfig, TransportDriver, TransportError,
};
pub use worker::song_pass_and_engine;
