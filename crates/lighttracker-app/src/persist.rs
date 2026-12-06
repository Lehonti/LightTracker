use core::fmt;
use lighttracker_encoders::ExportFormat;
use std::path::PathBuf;

use lighttracker_engine::{
    INTERPOLATION_DEFAULT, INTERPOLATION_MODES, InterpolationMode, MOD_FILTER_DEFAULT, MOD_FILTERS,
    ModFilter, PLAY_AS, PLAY_AS_DEFAULT, PlayAs,
};
use serde::{Deserialize, Serialize};

use crate::model::{LoadedState, Model, StereoSeparation, Volume};
use crate::playlist::RepeatMode;

pub const SESSION_SCHEMA_VERSION: u32 = 1;

const MAX_SESSION_ENTRIES: usize = 5_000;

#[derive(Debug, Clone, PartialEq)]
pub enum SessionParseError {
    InvalidJson(String),
    UnsupportedVersion(u32),
    TooManyEntries { count: usize, max: usize },
    InvalidVolume(f64),
    InvalidStereoSeparation(f64),
    InvalidInterpolation(String),
    InvalidModFilter(String),
    InvalidPlayAs(String),
    InvalidExportFormat(String),
    InvalidCurrentIndex { index: usize, len: usize },
}

impl fmt::Display for SessionParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(msg) => write!(f, "invalid session JSON: {msg}"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported session schema version: {v}"),
            Self::TooManyEntries { count, max } => {
                write!(
                    f,
                    "persisted session has {count} entries, exceeding cap {max}"
                )
            }
            Self::InvalidVolume(v) => write!(f, "invalid persisted volume: {v}"),
            Self::InvalidStereoSeparation(s) => {
                write!(f, "invalid persisted stereo separation: {s}")
            }
            Self::InvalidExportFormat(key) => write!(f, "invalid persisted export format: {key:?}"),
            Self::InvalidInterpolation(name) => {
                write!(f, "invalid persisted interpolation: {name:?}")
            }
            Self::InvalidModFilter(name) => {
                write!(f, "invalid persisted MOD filter: {name:?}")
            }
            Self::InvalidPlayAs(name) => write!(f, "invalid persisted play-as mode: {name:?}"),
            Self::InvalidCurrentIndex { index, len } => {
                write!(
                    f,
                    "persisted current_index {index} out of bounds for {len} entries"
                )
            }
        }
    }
}

impl core::error::Error for SessionParseError {}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredSession {
    pub version: u32,
    pub entries: Vec<PathBuf>,
    pub current_index: Option<usize>,
    pub repeat: RepeatMode,
    pub volume: Volume,
    pub stereo_separation: StereoSeparation,
    pub interpolation: InterpolationMode,
    pub mod_filter: ModFilter,
    pub play_as: PlayAs,
    /// 0-based subsong index.
    pub subsong: usize,
    pub export_format: ExportFormat,
}

impl StoredSession {
    #[must_use]
    pub fn from_model(model: &Model) -> Self {
        Self {
            version: SESSION_SCHEMA_VERSION,
            entries: model
                .playlist
                .entries
                .iter()
                .map(|entry| entry.path.clone())
                .collect(),
            current_index: model.playlist.current_index(),
            repeat: model.playlist.repeat,
            volume: model.volume,
            stereo_separation: model.stereo_separation,
            interpolation: model.interpolation,
            mod_filter: model.mod_filter,
            play_as: model.play_as,
            export_format: model.export_format,
            subsong: match model.loaded {
                LoadedState::Ready(ref ready) => ready.subsong,
                LoadedState::Loading { subsong, .. } => subsong,
                LoadedState::Empty | LoadedState::Failed { .. } => 0,
            },
        }
    }
}

#[derive(Debug, Deserialize)]
struct SessionEnvelope {
    version: u32,
}

#[derive(Debug, Serialize, Deserialize)]
struct WireSession {
    version: u32,
    entries: Vec<PathBuf>,
    current_index: Option<usize>,
    repeat: RepeatMode,
    volume: f64,
    #[serde(default)]
    stereo_separation: Option<f64>,
    #[serde(default)]
    interpolation: Option<String>,
    #[serde(default)]
    mod_filter: Option<String>,
    #[serde(default)]
    play_as: Option<String>,
    #[serde(default)]
    subsong: Option<usize>,
    #[serde(default)]
    export_format: Option<String>,
}

/// # Errors
/// Returns [`SessionParseError::InvalidJson`] if serialization fails.
pub fn encode_session(session: &StoredSession) -> Result<String, SessionParseError> {
    let wire = WireSession {
        version: session.version,
        entries: session.entries.clone(),
        current_index: session.current_index,
        repeat: session.repeat,
        volume: session.volume.as_f64(),
        stereo_separation: Some(session.stereo_separation.as_f64()),
        interpolation: Some(session.interpolation.name().to_owned()),
        mod_filter: Some(session.mod_filter.name().to_owned()),
        play_as: Some(session.play_as.name().to_owned()),
        subsong: Some(session.subsong),
        export_format: Some(session.export_format.key().to_owned()),
    };
    serde_json::to_string_pretty(&wire)
        .map_err(|err| SessionParseError::InvalidJson(err.to_string()))
}

/// # Errors
/// Returns [`SessionParseError`] on invalid JSON, unsupported version, entry cap overflow,
/// out-of-range volume/stereo/index, or unknown enum key.
pub fn parse_session(raw: &str) -> Result<StoredSession, SessionParseError> {
    // Check version first so future schemas with different fields report UnsupportedVersion.
    let envelope: SessionEnvelope =
        serde_json::from_str(raw).map_err(|err| SessionParseError::InvalidJson(err.to_string()))?;
    if envelope.version != SESSION_SCHEMA_VERSION {
        return Err(SessionParseError::UnsupportedVersion(envelope.version));
    }
    let wire: WireSession =
        serde_json::from_str(raw).map_err(|err| SessionParseError::InvalidJson(err.to_string()))?;
    if wire.entries.len() > MAX_SESSION_ENTRIES {
        return Err(SessionParseError::TooManyEntries {
            count: wire.entries.len(),
            max: MAX_SESSION_ENTRIES,
        });
    }
    let volume =
        Volume::try_exact(wire.volume).ok_or(SessionParseError::InvalidVolume(wire.volume))?;
    let stereo_separation = match wire.stereo_separation {
        None => StereoSeparation::NEUTRAL,
        Some(raw_sep) => StereoSeparation::try_exact(raw_sep)
            .ok_or(SessionParseError::InvalidStereoSeparation(raw_sep))?,
    };
    let interpolation = match wire.interpolation {
        None => INTERPOLATION_DEFAULT,
        Some(name) => INTERPOLATION_MODES
            .into_iter()
            .find(|mode| mode.name() == name)
            .ok_or(SessionParseError::InvalidInterpolation(name))?,
    };
    let mod_filter = match wire.mod_filter {
        None => MOD_FILTER_DEFAULT,
        Some(name) => MOD_FILTERS
            .into_iter()
            .find(|model| model.name() == name)
            .ok_or(SessionParseError::InvalidModFilter(name))?,
    };
    let play_as = match wire.play_as {
        None => PLAY_AS_DEFAULT,
        Some(name) => PLAY_AS
            .into_iter()
            .find(|mode| mode.name() == name)
            .ok_or(SessionParseError::InvalidPlayAs(name))?,
    };
    // Known format compiled out of this build falls back to WAV instead of failing.
    let export_format = wire
        .export_format
        .map(|key| ExportFormat::from_key(&key).ok_or(SessionParseError::InvalidExportFormat(key)))
        .transpose()?
        .filter(|format| format.is_available())
        .unwrap_or(ExportFormat::Wav);
    if let Some(index) = wire.current_index
        && index >= wire.entries.len()
    {
        return Err(SessionParseError::InvalidCurrentIndex {
            index,
            len: wire.entries.len(),
        });
    }
    Ok(StoredSession {
        version: wire.version,
        entries: wire.entries,
        current_index: wire.current_index,
        repeat: wire.repeat,
        volume,
        stereo_separation,
        interpolation,
        mod_filter,
        play_as,
        subsong: wire.subsong.unwrap_or(0),
        export_format,
    })
}
