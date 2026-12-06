use lighttracker_encoders::ExportFormat;
use std::path::PathBuf;
use std::sync::Arc;

use lighttracker_engine::{
    ChannelCount, EngineView, InterpolationMode, ModFilter, ParseWarning, PlayAs,
};
use lighttracker_transport::{OutputEvent, TransportReport};

use crate::effect::StateStoreError;
use crate::model::{
    DesktopBusState, DialogId, ExportJobId, LoadFailure, LoadId, MediaKeyIntent, ReadySong,
    SongOrder, SongPatternWords, TransportPlayState,
};
use crate::persist::StoredSession;
use crate::playlist::{EntryId, RepeatMode};
use crate::song_text::SongText;

#[derive(Debug, Clone, PartialEq)]
pub enum RestoredSession {
    Empty,
    Loaded(StoredSession),
    Failed(StateStoreError),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreparedSongFacts {
    pub bytes: Arc<[u8]>,
    pub title: String,
    pub format_name: String,
    pub channels: ChannelCount,
    pub song_orders: Vec<SongOrder>,
    pub subsong: usize,
    pub subsongs: usize,
    pub duration_secs: f64,
    pub warnings: Vec<ParseWarning>,
    pub initial_view: EngineView,
    pub pattern_words: Arc<SongPatternWords>,
    pub song_text: Arc<SongText>,
}

impl PreparedSongFacts {
    #[must_use]
    pub fn into_ready(
        self,
        entry: EntryId,
        load_id: LoadId,
        path: PathBuf,
        play: TransportPlayState,
        pending_seek_secs: Option<f64>,
    ) -> Box<ReadySong> {
        Box::new(ReadySong {
            entry,
            load_id,
            path,
            bytes: self.bytes,
            title: self.title,
            format_name: self.format_name,
            channels: self.channels,
            song_orders: self.song_orders,
            subsong: self.subsong,
            subsongs: self.subsongs,
            duration_secs: self.duration_secs,
            warnings: self.warnings,
            muted: Vec::new(),
            play,
            initial_view: self.initial_view,
            view: self.initial_view,
            pending_seek_secs,
            pattern_words: self.pattern_words,
            song_text: self.song_text,
        })
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    OpenFilesRequested,
    OpenFolderRequested,
    TrackChosen(EntryId),
    TrackCued(EntryId),
    TrackRemoved(EntryId),
    PlaylistCleared,
    PlayRequested,
    PauseRequested,
    PlayPauseToggled,
    StopRequested,
    NextRequested,
    PreviousRequested,
    NextSubsongRequested,
    PreviousSubsongRequested,
    SongTextToggled,
    SongTextClosed,
    SeekToSecondsRequested(f64),
    SeekBySecondsRequested(f64),
    SeekToOrderRowRequested {
        order: usize,
        row: usize,
    },
    PreviousOrderRequested,
    NextOrderRequested,
    ChannelMuteToggled(usize),
    RepeatModeCycled,
    RepeatModeSet(RepeatMode),
    VolumeSet(f64),
    StereoSeparationSet(f64),
    InterpolationSet(InterpolationMode),
    InterpolationCycled,
    ModFilterSet(ModFilter),
    ModFilterCycled,
    PlayAsSet(PlayAs),
    PlayAsCycled,
    ExportFormatChosen(ExportFormat),
    ExportRequested,
    ExportCanceled,
    ExportDismissed,
    OutputRetryRequested,
    NoticeDismissed,

    SessionRestored(RestoredSession),
    SessionSaveFailed(String),
    OpenDialogPathsChosen {
        dialog_id: DialogId,
        paths: Vec<PathBuf>,
    },
    OpenDialogCanceled {
        dialog_id: DialogId,
    },
    ExternalPathsSubmitted {
        paths: Vec<PathBuf>,
    },
    PathsScanned {
        scan_epoch: u64,
        paths: Vec<PathBuf>,
        empty_dir: bool,
        error: Option<String>,
    },
    SongPrepared {
        load_id: LoadId,
        outcome: Result<Box<PreparedSongFacts>, LoadFailure>,
    },
    TransportReport(Box<TransportReport>),
    OutputEvent(OutputEvent),
    ExportDestinationChosen {
        dialog_id: DialogId,
        dest_path: PathBuf,
    },
    ExportDialogCanceled {
        dialog_id: DialogId,
    },
    ExportProgress {
        job_id: ExportJobId,
        fraction: f64,
    },
    ExportFinished {
        job_id: ExportJobId,
        outcome: Result<PathBuf, String>,
    },
    DesktopBusChanged(DesktopBusState),
    MediaKeyReceived(MediaKeyIntent),
}

impl Message {
    #[must_use]
    pub(crate) const fn from_media_key(intent: MediaKeyIntent) -> Self {
        match intent {
            MediaKeyIntent::Play => Self::PlayRequested,
            MediaKeyIntent::Pause => Self::PauseRequested,
            MediaKeyIntent::PlayPause => Self::PlayPauseToggled,
            MediaKeyIntent::Stop => Self::StopRequested,
            MediaKeyIntent::Next => Self::NextRequested,
            MediaKeyIntent::Previous => Self::PreviousRequested,
            MediaKeyIntent::SeekBySeconds(delta) => Self::SeekBySecondsRequested(delta),
            MediaKeyIntent::SeekToSeconds(secs) => Self::SeekToSecondsRequested(secs),
        }
    }
}
