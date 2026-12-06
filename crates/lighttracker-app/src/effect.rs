use core::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{InterpolationMode, ModFilter, PlayAs};
use lighttracker_transport::ToTransport;

use crate::model::{
    DialogId, ExportJobId, LoadId, LoadedState, Model, ReadySong, StereoSeparation,
    TransportPlayState, Volume,
};
use crate::persist::{SessionParseError, StoredSession};
use crate::playlist::RepeatMode;

#[derive(Debug, Clone, PartialEq)]
pub enum StateStoreError {
    Io(String),
    Corrupt(SessionParseError),
}

impl fmt::Display for StateStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => f.write_str(msg),
            Self::Corrupt(err) => write!(f, "{err}"),
        }
    }
}

impl core::error::Error for StateStoreError {}

pub trait StateStorePort {
    /// Returns `Ok(None)` if no session file exists.
    ///
    /// # Errors
    /// Returns [`StateStoreError::Io`] on unreadable storage or [`StateStoreError::Corrupt`] on bad data.
    fn load(&self) -> Result<Option<StoredSession>, StateStoreError>;

    /// Atomically persists `session` whole (temp file, sync, rename).
    ///
    /// # Errors
    /// Returns [`StateStoreError::Io`] on write or rename failure.
    fn save(&self, session: &StoredSession) -> Result<(), StateStoreError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDialogError {
    Canceled,
    Failed(String),
}

impl fmt::Display for FileDialogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Canceled => f.write_str("file dialog canceled"),
            Self::Failed(msg) => f.write_str(msg),
        }
    }
}

impl core::error::Error for FileDialogError {}

pub trait FileDialogPort {
    /// # Errors
    /// Returns [`FileDialogError::Canceled`] or [`FileDialogError::Failed`].
    fn pick_files(&self, dialog_id: DialogId) -> Result<Vec<PathBuf>, FileDialogError>;

    /// # Errors
    /// Returns [`FileDialogError::Canceled`] or [`FileDialogError::Failed`].
    fn pick_folder(&self, dialog_id: DialogId) -> Result<PathBuf, FileDialogError>;

    /// # Errors
    /// Returns [`FileDialogError::Canceled`] or [`FileDialogError::Failed`].
    fn pick_export(
        &self,
        dialog_id: DialogId,
        suggested_name: &str,
        format: ExportFormat,
    ) -> Result<PathBuf, FileDialogError>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct NowPlayingSnapshot {
    pub title: Option<String>,
    pub playing: bool,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_next: bool,
    pub can_previous: bool,
    pub position_secs: f64,
    pub duration_secs: f64,
}

impl NowPlayingSnapshot {
    #[must_use]
    pub fn from_model(model: &Model) -> Self {
        let has_entries = !model.playlist.entries.is_empty();
        let can_audio = model.output.is_available();
        match &model.loaded {
            LoadedState::Ready(ready) => {
                let playing = matches!(ready.play, TransportPlayState::Playing);
                Self {
                    title: Some(format!("{}{}", ready.title, ready.song_suffix())),
                    playing,
                    can_play: can_audio && !playing,
                    can_pause: playing,
                    can_next: has_entries,
                    can_previous: has_entries,
                    position_secs: ready.pending_seek_secs.unwrap_or(ready.view.seconds),
                    duration_secs: ready.duration_secs,
                }
            }
            LoadedState::Empty | LoadedState::Loading { .. } | LoadedState::Failed { .. } => Self {
                title: None,
                playing: false,
                can_play: can_audio && has_entries,
                can_pause: false,
                can_next: has_entries,
                can_previous: has_entries,
                position_secs: 0.0,
                duration_secs: 0.0,
            },
        }
    }
}

pub trait MediaControlsPort {
    /// Probes bus availability without constructing a connection.
    fn is_bus_available(&self) -> bool;

    fn publish(&mut self, snapshot: &NowPlayingSnapshot);
}

#[derive(Debug, Clone)]
pub enum Effect {
    OpenFilesDialog {
        dialog_id: DialogId,
    },
    OpenFolderDialog {
        dialog_id: DialogId,
    },
    ScanPaths {
        scan_epoch: u64,
        paths: Vec<PathBuf>,
    },
    OpenExportSaveDialog {
        dialog_id: DialogId,
        suggested_name: String,
        format: ExportFormat,
    },
    PrepareSong {
        load_id: LoadId,
        path: PathBuf,
        sample_rate: u32,
        /// 0-based subsong; out-of-range prepares `0`.
        subsong: usize,
        play_as: PlayAs,
    },
    TransportBatch(Vec<ToTransport>),
    RetryAudioOutput,
    PersistSession(StoredSession),
    Export {
        job_id: ExportJobId,
        source_path: PathBuf,
        /// 0-based subsong.
        subsong: usize,
        dest_path: PathBuf,
        interpolation: InterpolationMode,
        mod_filter: ModFilter,
        play_as: PlayAs,
        format: ExportFormat,
    },
    CancelExport(ExportJobId),
    UpdateMediaControls(NowPlayingSnapshot),
}

impl Effect {
    #[must_use]
    pub(crate) fn transport_one(cmd: ToTransport) -> Self {
        Self::TransportBatch(vec![cmd])
    }

    #[must_use]
    pub(crate) fn persist_model(model: &Model) -> Self {
        Self::PersistSession(StoredSession::from_model(model))
    }

    #[must_use]
    pub(crate) const fn open_dialog(dialog_id: DialogId, folder: bool) -> Self {
        if folder {
            Self::OpenFolderDialog { dialog_id }
        } else {
            Self::OpenFilesDialog { dialog_id }
        }
    }

    #[must_use]
    pub(crate) const fn prepare_song(
        load_id: LoadId,
        path: PathBuf,
        sample_rate: u32,
        subsong: usize,
        play_as: PlayAs,
    ) -> Self {
        Self::PrepareSong {
            load_id,
            path,
            sample_rate,
            subsong,
            play_as,
        }
    }

    #[must_use]
    pub(crate) const fn scan_paths(scan_epoch: u64, paths: Vec<PathBuf>) -> Self {
        Self::ScanPaths { scan_epoch, paths }
    }

    #[must_use]
    pub(crate) const fn open_export_dialog(
        dialog_id: DialogId,
        suggested_name: String,
        format: ExportFormat,
    ) -> Self {
        Self::OpenExportSaveDialog {
            dialog_id,
            suggested_name,
            format,
        }
    }

    #[must_use]
    pub(crate) const fn export(
        job_id: ExportJobId,
        source_path: PathBuf,
        subsong: usize,
        dest_path: PathBuf,
        sound: (InterpolationMode, ModFilter, PlayAs),
        format: ExportFormat,
    ) -> Self {
        let (interpolation, mod_filter, play_as) = sound;
        Self::Export {
            job_id,
            source_path,
            subsong,
            dest_path,
            interpolation,
            mod_filter,
            play_as,
            format,
        }
    }

    #[must_use]
    pub(crate) fn set_interpolation(mode: InterpolationMode) -> Self {
        Self::transport_one(ToTransport::Interpolation { mode })
    }

    #[must_use]
    pub(crate) fn set_mod_filter(model: ModFilter) -> Self {
        Self::transport_one(ToTransport::ModFilter { model })
    }

    #[must_use]
    pub(crate) fn set_stereo(sep: StereoSeparation) -> Self {
        Self::transport_one(ToTransport::StereoSeparation {
            percent: sep.as_f64(),
        })
    }

    #[must_use]
    pub(crate) fn set_volume(vol: Volume) -> Self {
        Self::transport_one(ToTransport::Volume { gain: vol.as_f32() })
    }

    #[must_use]
    pub(crate) fn set_mode(repeat: RepeatMode) -> Self {
        Self::transport_one(ToTransport::Mode {
            mode: repeat.playback_mode(),
        })
    }

    #[must_use]
    pub(crate) fn seek_time(seconds: f64) -> Self {
        Self::transport_one(ToTransport::SeekTime { seconds })
    }

    #[must_use]
    pub(crate) fn seek_order_row(order: usize, row: usize) -> Self {
        Self::transport_one(ToTransport::Seek { order, row })
    }

    #[must_use]
    pub(crate) fn set_mute(channel: usize, muted: bool) -> Self {
        Self::transport_one(ToTransport::Mute { channel, muted })
    }

    #[must_use]
    pub(crate) fn media_controls(model: &Model) -> Self {
        Self::UpdateMediaControls(NowPlayingSnapshot::from_model(model))
    }

    #[must_use]
    pub(crate) fn load_from_model(
        model: &Model,
        ready: &ReadySong,
        seek_secs: Option<f64>,
        auto_play: bool,
    ) -> Self {
        Self::load_ready_song(
            (
                model.stereo_separation,
                model.interpolation,
                model.mod_filter,
                model.volume,
            ),
            model.playlist.repeat,
            model.play_as,
            ready,
            seek_secs,
            auto_play,
        )
    }

    fn sound_commands(
        stereo: StereoSeparation,
        interpolation: InterpolationMode,
        mod_filter: ModFilter,
        volume: Volume,
    ) -> Vec<ToTransport> {
        vec![
            ToTransport::StereoSeparation {
                percent: stereo.as_f64(),
            },
            ToTransport::Interpolation {
                mode: interpolation,
            },
            ToTransport::ModFilter { model: mod_filter },
            ToTransport::Volume {
                gain: volume.as_f32(),
            },
        ]
    }

    #[must_use]
    pub(crate) fn sync_sound_settings(model: &Model) -> Self {
        Self::TransportBatch(Self::sound_commands(
            model.stereo_separation,
            model.interpolation,
            model.mod_filter,
            model.volume,
        ))
    }

    #[must_use]
    pub(crate) fn restore_session_transport(model: &Model) -> Self {
        let mut cmds = Self::sound_commands(
            model.stereo_separation,
            model.interpolation,
            model.mod_filter,
            model.volume,
        );
        if matches!(model.loaded, LoadedState::Ready(_)) {
            cmds.push(ToTransport::Mode {
                mode: model.playlist.repeat.playback_mode(),
            });
        }
        Self::TransportBatch(cmds)
    }

    #[must_use]
    pub(crate) fn stop_transport(was_playing: bool) -> Self {
        let mut cmds = Vec::with_capacity(2);
        if was_playing {
            cmds.push(ToTransport::Pause);
        }
        cmds.push(ToTransport::SeekTime { seconds: 0.0 });
        Self::TransportBatch(cmds)
    }

    #[must_use]
    pub(crate) fn replay_from_start() -> Self {
        Self::TransportBatch(vec![
            ToTransport::SeekTime { seconds: 0.0 },
            ToTransport::Play,
        ])
    }

    #[must_use]
    pub(crate) fn load_ready_song(
        sound: (StereoSeparation, InterpolationMode, ModFilter, Volume),
        repeat: RepeatMode,
        play_as: PlayAs,
        ready: &ReadySong,
        seek_secs: Option<f64>,
        auto_play: bool,
    ) -> Self {
        let (stereo, interpolation, mod_filter, volume) = sound;
        let mut batch = Self::sound_commands(stereo, interpolation, mod_filter, volume);
        batch.push(ToTransport::Load {
            id: ready.load_id.get(),
            bytes: Arc::clone(&ready.bytes),
            mode: repeat.playback_mode(),
            song: ready.subsong,
            play_as,
        });
        for &ch in &ready.muted {
            batch.push(ToTransport::Mute {
                channel: ch,
                muted: true,
            });
        }
        if let Some(secs) = seek_secs
            && secs > 0.0
        {
            batch.push(ToTransport::SeekTime { seconds: secs });
        }
        if auto_play {
            batch.push(ToTransport::Play);
        }
        Self::TransportBatch(batch)
    }
}
