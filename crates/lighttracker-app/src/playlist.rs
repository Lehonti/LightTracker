use std::path::PathBuf;

use lighttracker_engine::PlaybackMode;
use serde::{Deserialize, Serialize};

/// Monotonic playlist entry ID, never reused within a [`PlaylistState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryId(u64);

impl EntryId {
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    #[must_use]
    pub(crate) const fn cycle(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }

    #[must_use]
    pub(crate) const fn playback_mode(self) -> PlaybackMode {
        match self {
            Self::One => PlaybackMode::Loop,
            Self::Off | Self::All => PlaybackMode::Pass,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistEntry {
    pub id: EntryId,
    pub path: PathBuf,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistState {
    pub entries: Vec<PlaylistEntry>,
    pub current: Option<EntryId>,
    pub repeat: RepeatMode,
    next_entry_id: u64,
}

impl Default for PlaylistState {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            current: None,
            repeat: RepeatMode::Off,
            next_entry_id: 1,
        }
    }
}

impl PlaylistState {
    /// Appends `paths` and returns the first newly added `EntryId`, if any.
    pub fn append_paths(&mut self, paths: Vec<PathBuf>) -> Option<EntryId> {
        let mut first = None;
        for path in paths {
            let id = EntryId::new(self.next_entry_id);
            self.next_entry_id = self.next_entry_id.saturating_add(1);
            let display_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .map_or_else(|| path.display().to_string(), ToOwned::to_owned);
            self.entries.push(PlaylistEntry {
                id,
                path,
                display_name,
            });
            first = first.or(Some(id));
        }
        first
    }

    #[must_use]
    pub(crate) fn find(&self, id: EntryId) -> Option<&PlaylistEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    #[must_use]
    pub fn index_of(&self, id: EntryId) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == id)
    }

    #[must_use]
    pub fn current_index(&self) -> Option<usize> {
        self.current.and_then(|id| self.index_of(id))
    }

    #[must_use]
    pub(crate) fn next_after(&self, from: EntryId, wrap: bool) -> Option<EntryId> {
        let idx = self.index_of(from)?;
        self.entries
            .get(idx.saturating_add(1))
            .or_else(|| wrap.then(|| self.entries.first()).flatten())
            .map(|e| e.id)
    }

    #[must_use]
    fn previous_before(&self, from: EntryId) -> Option<EntryId> {
        let idx = self.index_of(from)?;
        let prev = if idx > 0 {
            self.entries.get(idx - 1)
        } else {
            self.entries.last()
        };
        prev.map(|e| e.id)
    }

    #[must_use]
    pub(crate) fn next_or_first(&self) -> Option<EntryId> {
        self.current
            .and_then(|c| self.next_after(c, true))
            .or_else(|| self.entries.first().map(|e| e.id))
    }

    #[must_use]
    pub(crate) fn previous_or_last(&self) -> Option<EntryId> {
        self.current
            .and_then(|c| self.previous_before(c))
            .or_else(|| self.entries.last().map(|e| e.id))
    }
}
