use core::fmt;
use lighttracker_encoders::ExportFormat;
use std::path::PathBuf;
use std::sync::Arc;

use lighttracker_engine::{
    ChannelCount, EngineView, INTERPOLATION_DEFAULT, INTERPOLATION_MODES, InterpolationMode,
    MOD_FILTER_DEFAULT, MOD_FILTERS, ModFilter, ModuleError, PLAY_AS, PLAY_AS_DEFAULT,
    ParseWarning, PlayAs, STEREO_SEPARATION_LEAST, STEREO_SEPARATION_MOST,
    STEREO_SEPARATION_NEUTRAL, StereoSeparationError, clamp_stereo_separation,
};
use lighttracker_wav::EXPORT_RATE;

use crate::playlist::{EntryId, PlaylistState};
use crate::song_text::SongText;

macro_rules! id_newtype {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u64);

        impl $name {
            #[must_use]
            pub const fn new(raw: u64) -> Self {
                Self(raw)
            }
            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }
        }
    };
    ($name:ident, bump) => {
        id_newtype!($name);
        impl $name {
            pub(crate) fn bump(&mut self) -> Self {
                let id = *self;
                self.0 = self.0.saturating_add(1);
                id
            }
        }
    };
}

id_newtype!(LoadId, bump);
id_newtype!(ExportJobId, bump);
id_newtype!(DialogId, bump);

/// Finite volume in `0.0..=1.0` (default `1.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Volume(f64);

impl Volume {
    const MIN: f64 = 0.0;
    const MAX: f64 = 1.0;
    pub const FULL: Self = Self(1.0);
    #[must_use]
    pub(crate) fn try_exact(raw: f64) -> Option<Self> {
        (raw.is_finite() && (Self::MIN..=Self::MAX).contains(&raw)).then_some(Self(raw))
    }
    #[must_use]
    pub(crate) fn from_clamped(raw: f64) -> Option<Self> {
        (!raw.is_nan()).then(|| Self(raw.clamp(Self::MIN, Self::MAX)))
    }
    #[must_use]
    pub const fn as_f64(self) -> f64 {
        self.0
    }
    #[expect(
        clippy::as_conversions,
        reason = "validated finite unit-interval volume 0.0..=1.0 converts cleanly to f32 gain"
    )]
    #[must_use]
    pub(crate) const fn as_f32(self) -> f32 {
        self.0 as f32
    }
}

impl Default for Volume {
    fn default() -> Self {
        Self::FULL
    }
}

/// Finite stereo separation percentage bounded by `LEAST..=MOST` (default `NEUTRAL`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StereoSeparation(f64);

impl StereoSeparation {
    pub const LEAST: f64 = STEREO_SEPARATION_LEAST;
    pub const NEUTRAL: Self = Self(STEREO_SEPARATION_NEUTRAL);
    pub const MOST: f64 = STEREO_SEPARATION_MOST;
    pub(crate) fn from_clamped(raw: f64) -> Result<Self, StereoSeparationError> {
        clamp_stereo_separation(raw).map(Self)
    }
    #[must_use]
    pub(crate) fn try_exact(raw: f64) -> Option<Self> {
        (raw.is_finite() && (Self::LEAST..=Self::MOST).contains(&raw)).then_some(Self(raw))
    }
    #[must_use]
    pub const fn as_f64(self) -> f64 {
        self.0
    }
    #[must_use]
    fn is_neutral(self) -> bool {
        self.0.to_bits() == STEREO_SEPARATION_NEUTRAL.to_bits()
    }
}

impl Default for StereoSeparation {
    fn default() -> Self {
        Self::NEUTRAL
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MediaKeyIntent {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    SeekBySeconds(f64),
    SeekToSeconds(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadIntent {
    Cue,
    Play,
    ResumeOnOutput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadCause {
    User,
    AutoAdvance,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadFailure {
    FileUnreadable(String),
    TooLarge { bytes: u64 },
    UnsupportedOrInvalid(ModuleError),
}

impl fmt::Display for LoadFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FileUnreadable(msg) => f.write_str(msg),
            Self::TooLarge { bytes } => write!(f, "module is {bytes} bytes, exceeding 64 MiB cap"),
            Self::UnsupportedOrInvalid(err) => write!(f, "{err}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransportPlayState {
    Cued,
    Playing,
    Paused,
    Ended,
    Suspended { resume_seconds: f64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SongPatternWords {
    pub patterns: Vec<Vec<Vec<String>>>,
    /// Placeholder cell matching this song's cell width (e.g. `... .. .. ...`, wider for IT).
    pub empty_cell: String,
}

/// Unified module order index and its pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SongOrder {
    pub order: usize,
    pub pattern: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReadySong {
    pub entry: EntryId,
    pub load_id: LoadId,
    pub path: PathBuf,
    pub bytes: Arc<[u8]>,
    pub title: String,
    pub format_name: String,
    pub channels: ChannelCount,
    /// Ascending unified orders played by this subsong (all module orders for 0; pass-start orders for later ones).
    pub song_orders: Vec<SongOrder>,
    /// 0-based subsong index.
    pub subsong: usize,
    /// Subsong count (`>= 1`).
    pub subsongs: usize,
    pub duration_secs: f64,
    pub warnings: Vec<ParseWarning>,
    pub muted: Vec<usize>,
    pub play: TransportPlayState,
    pub initial_view: EngineView,
    pub view: EngineView,
    pub pending_seek_secs: Option<f64>,
    pub pattern_words: Arc<SongPatternWords>,
    pub song_text: Arc<SongText>,
}

impl ReadySong {
    /// Default export filename bounded to 255 UTF-8 bytes, safe on Windows/POSIX, with `" (song N)"` for subsong > 0.
    #[must_use]
    pub fn suggested_file_name(&self, format: ExportFormat) -> String {
        const MAX_FILENAME_BYTES: usize = 255;
        let suffix = self.song_suffix();
        let ext = format.extension();
        let budget = MAX_FILENAME_BYTES.saturating_sub(suffix.len().saturating_add(ext.len()));
        let raw_stem = self
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("module");
        let stem = crate::song_text::sanitize_suggested_stem(raw_stem, budget);
        format!("{stem}{suffix}{ext}")
    }

    #[must_use]
    pub(crate) fn song_suffix(&self) -> String {
        if self.subsong == 0 {
            String::new()
        } else {
            format!(" (song {})", self.subsong.saturating_add(1))
        }
    }

    #[must_use]
    pub(crate) fn clamp_seconds(&self, seconds: f64) -> Option<f64> {
        if seconds.is_nan() {
            return None;
        }
        let nn = seconds.max(0.0);
        if self.duration_secs.is_finite() && self.duration_secs >= 0.0 {
            Some(nn.min(self.duration_secs))
        } else {
            Some(if nn.is_finite() { nn } else { 0.0 })
        }
    }

    /// Index in `song_orders` of the last listed order `<= view.order` (0 if none).
    #[must_use]
    pub fn order_place(&self) -> usize {
        self.song_orders
            .iter()
            .rposition(|listed| listed.order <= self.view.order)
            .unwrap_or(0)
    }

    /// Unified order one step before (`forward == false`) or after `order_place()`; `None` at ends.
    #[must_use]
    pub fn order_step(&self, forward: bool) -> Option<usize> {
        let place = self.order_place();
        let next = if forward {
            place.checked_add(1)?
        } else {
            place.checked_sub(1)?
        };
        self.song_orders.get(next).map(|listed| listed.order)
    }

    pub(crate) fn toggle_mute(&mut self, ch: usize) -> Option<bool> {
        (ch < usize::from(self.channels.get())).then(|| {
            if let Some(pos) = self.muted.iter().position(|&c| c == ch) {
                self.muted.remove(pos);
                false
            } else {
                self.muted.push(ch);
                self.muted.sort_unstable();
                true
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LoadedState {
    Empty,
    Loading {
        entry: EntryId,
        load_id: LoadId,
        path: PathBuf,
        /// 0-based subsong index.
        subsong: usize,
        then: LoadIntent,
        resume_at_secs: f64,
        cause: LoadCause,
        skipped: usize,
    },
    Ready(Box<ReadySong>),
    Failed {
        entry: EntryId,
        path: PathBuf,
        reason: LoadFailure,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputState {
    Available { sample_rate: u32, channels: u16 },
    Absent { reason: String },
    Lost { reason: String },
}

impl OutputState {
    #[must_use]
    pub const fn is_available(&self) -> bool {
        matches!(*self, Self::Available { .. })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExportState {
    Idle,
    Choosing {
        dialog_id: DialogId,
        source_path: PathBuf,
        /// 0-based subsong index.
        subsong: usize,
        title: String,
        format: ExportFormat,
    },
    Exporting {
        job_id: ExportJobId,
        dest_path: PathBuf,
        progress: f64,
        format: ExportFormat,
    },
    Succeeded {
        dest_path: PathBuf,
        format: ExportFormat,
    },
    Failed {
        reason: String,
        format: ExportFormat,
    },
}

impl ExportState {
    // Keeps Choosing open (it snapshots its own source/subsong/format) and leaves Exporting running.
    pub(crate) fn close_finished(&mut self) {
        if matches!(*self, Self::Succeeded { .. } | Self::Failed { .. }) {
            *self = Self::Idle;
        }
    }

    pub(crate) fn close_non_running(&mut self) {
        if matches!(
            *self,
            Self::Choosing { .. } | Self::Succeeded { .. } | Self::Failed { .. }
        ) {
            *self = Self::Idle;
        }
    }

    pub(crate) fn cancel_dialog(&mut self, dialog_id: DialogId) {
        if matches!(*self, Self::Choosing { dialog_id: a, .. } if a == dialog_id) {
            *self = Self::Idle;
        }
    }

    pub(crate) fn advance_progress(&mut self, job_id: ExportJobId, fraction: f64) {
        if let Self::Exporting {
            job_id: a,
            progress,
            ..
        } = self
            && job_id == *a
            && fraction.is_finite()
        {
            *progress = fraction.clamp(*progress, 1.0);
        }
    }

    pub(crate) fn finish_job(&mut self, job_id: ExportJobId, outcome: Result<PathBuf, String>) {
        if let Self::Exporting {
            job_id: a, format, ..
        } = *self
            && a == job_id
        {
            *self = outcome.map_or_else(
                |reason| Self::Failed { reason, format },
                |dest_path| Self::Succeeded { dest_path, format },
            );
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopBusState {
    Connected,
    Unavailable { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    EmptyFolder,
    ScanFailed(String),
    SessionCorrupt(String),
    SessionSaveFailed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub playlist: PlaylistState,
    pub loaded: LoadedState,
    pub output: OutputState,
    pub export: ExportState,
    pub bus: DesktopBusState,
    pub volume: Volume,
    pub stereo_separation: StereoSeparation,
    pub interpolation: InterpolationMode,
    pub mod_filter: ModFilter,
    pub play_as: PlayAs,
    pub export_format: ExportFormat,
    pub song_text_shown: bool,
    pub(crate) next_load_id: LoadId,
    next_export_job_id: ExportJobId,
    next_dialog_id: DialogId,
    pub(crate) scan_epoch: u64,
    pub active_open_dialog_id: Option<DialogId>,
    pub notice: Option<Notice>,
}

impl Default for Model {
    fn default() -> Self {
        Self::new()
    }
}

impl Model {
    #[must_use]
    pub fn new() -> Self {
        Self {
            playlist: PlaylistState::default(),
            loaded: LoadedState::Empty,
            output: OutputState::Absent {
                reason: String::from("audio output not yet initialized"),
            },
            export: ExportState::Idle,
            bus: DesktopBusState::Unavailable {
                reason: String::from("desktop media bus not yet initialized"),
            },
            volume: Volume::FULL,
            stereo_separation: StereoSeparation::NEUTRAL,
            interpolation: INTERPOLATION_DEFAULT,
            mod_filter: MOD_FILTER_DEFAULT,
            play_as: PLAY_AS_DEFAULT,
            export_format: ExportFormat::Wav,
            song_text_shown: false,
            next_load_id: LoadId::new(1),
            next_export_job_id: ExportJobId::new(1),
            next_dialog_id: DialogId::new(1),
            scan_epoch: 0,
            active_open_dialog_id: None,
            notice: None,
        }
    }

    pub(crate) fn alloc_load_id(&mut self) -> LoadId {
        self.next_load_id.bump()
    }
    pub(crate) fn alloc_export_job_id(&mut self) -> ExportJobId {
        self.next_export_job_id.bump()
    }
    pub(crate) fn alloc_dialog_id(&mut self) -> DialogId {
        self.next_dialog_id.bump()
    }
    #[must_use]
    pub(crate) const fn prepare_sample_rate(&self) -> u32 {
        match self.output {
            OutputState::Available { sample_rate, .. } => sample_rate,
            OutputState::Absent { .. } | OutputState::Lost { .. } => EXPORT_RATE,
        }
    }
    #[must_use]
    pub(crate) fn next_interpolation(&self) -> InterpolationMode {
        next_in(&INTERPOLATION_MODES, self.interpolation)
    }
    #[must_use]
    pub(crate) fn next_mod_filter(&self) -> ModFilter {
        next_in(&MOD_FILTERS, self.mod_filter)
    }
    #[must_use]
    pub(crate) fn next_play_as(&self) -> PlayAs {
        next_in(&PLAY_AS, self.play_as)
    }
    /// `true` when export (always 100% stereo) differs from live `stereo_separation`.
    #[must_use]
    pub fn export_differs_from_live_stereo(&self) -> bool {
        !self.stereo_separation.is_neutral()
    }
}

fn next_in<T: Copy + PartialEq>(list: &[T], current: T) -> T {
    list.iter()
        .skip_while(|&&item| item != current)
        .nth(1)
        .copied()
        .or_else(|| list.first().copied())
        .unwrap_or(current)
}
