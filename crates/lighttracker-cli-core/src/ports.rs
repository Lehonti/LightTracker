use core::fmt;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::naming::{by_reading_order, is_module_name};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileIdentity {
    pub device: u64,
    pub inode: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsEntryKind {
    Missing,
    RegularFile,
    Symlink,
    Directory,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathMetadata {
    pub kind: FsEntryKind,
    pub mode: Option<u32>,
    pub identity: Option<FileIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundedRead {
    Bytes(Vec<u8>),
    TooLarge { bytes: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsError {
    NotFound(String),
    PermissionDenied(String),
    IsDirectory(String),
    AlreadyExists(String),
    NoSpace(String),
    Io(String),
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(msg)
            | Self::PermissionDenied(msg)
            | Self::IsDirectory(msg)
            | Self::AlreadyExists(msg)
            | Self::NoSpace(msg)
            | Self::Io(msg) => f.write_str(msg),
        }
    }
}

impl core::error::Error for FsError {}

/// Incremental sibling temp-file writer committed atomically via sync + rename.
pub trait AtomicWriteStream: fmt::Debug {
    /// # Errors
    /// Returns [`FsError`] on write or out-of-space failure.
    fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), FsError>;

    /// Overwrites the first `head.len()` bytes reserved by an earlier [`Self::write_chunk`]; later chunks still append.
    ///
    /// # Errors
    /// Returns [`FsError`] on seek or write failure.
    fn write_head(&mut self, head: &[u8]) -> Result<(), FsError>;

    /// Syncs the temp file, renames it to the destination, and syncs the parent directory.
    ///
    /// # Errors
    /// Returns [`FsError`] on sync or rename failure; unfinished temp files are removed.
    fn commit(self: Box<Self>) -> Result<(), FsError>;

    /// Removes the unfinished temp file without touching the destination.
    fn abort(self: Box<Self>);
}

pub trait FsPort {
    /// Does not follow a final symlink; missing paths return `Ok(FsEntryKind::Missing)`.
    ///
    /// # Errors
    /// Returns [`FsError`] on permission or I/O failure.
    fn stat_nofollow(&self, path: &Path) -> Result<PathMetadata, FsError>;

    /// Follows symlinks; missing paths return `Ok(FsEntryKind::Missing)`.
    ///
    /// # Errors
    /// Returns [`FsError`] on permission or I/O failure.
    fn stat_follow(&self, path: &Path) -> Result<PathMetadata, FsError>;

    /// Returns `Ok(None)` if absent or unsupported on the host.
    ///
    /// # Errors
    /// Returns [`FsError`] on permission or I/O failure.
    fn file_identity(&self, path: &Path) -> Result<Option<FileIdentity>, FsError>;

    /// Defaults to [`FsPort::file_identity`] equality.
    ///
    /// # Errors
    /// Returns [`FsError`] on permission or I/O failure.
    fn is_same_file(&self, a: &Path, b: &Path) -> Result<bool, FsError> {
        let Some(id_a) = self.file_identity(a)? else {
            return Ok(false);
        };
        Ok(self.file_identity(b)? == Some(id_a))
    }

    /// Refuses files exceeding `max_bytes` before full allocation.
    ///
    /// # Errors
    /// Returns [`FsError`] if missing, unreadable, or a directory.
    fn read_bounded(&self, path: &Path, max_bytes: usize) -> Result<BoundedRead, FsError>;

    /// Recursively lists files under `dir` (unsorted).
    ///
    /// # Errors
    /// Returns [`FsError`] if `dir` cannot be traversed.
    fn walk_dir(&self, dir: &Path) -> Result<Vec<PathBuf>, FsError>;

    /// Free bytes on the volume of `path` (or nearest existing ancestor), or `Ok(None)` if unsupported.
    ///
    /// # Errors
    /// Returns [`FsError`] on query failure.
    fn available_space(&self, path: &Path) -> Result<Option<u64>, FsError>;

    /// # Errors
    /// Returns [`FsError`] if directory creation fails.
    fn ensure_dir(&self, path: &Path) -> Result<(), FsError>;

    /// Opens a sibling temp file committed atomically on `commit`.
    ///
    /// # Errors
    /// Returns [`FsError`] if temp-file creation fails.
    fn begin_atomic_stream(
        &self,
        path: &Path,
        allow_replace: bool,
        mode: Option<u32>,
    ) -> Result<Box<dyn AtomicWriteStream>, FsError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashedLocation {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrashError {
    Unavailable,
    Failed(String),
}

impl fmt::Display for TrashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => f.write_str("no platform trash is available"),
            Self::Failed(msg) => f.write_str(msg),
        }
    }
}

impl core::error::Error for TrashError {}

pub trait TrashPort {
    fn is_available(&self) -> bool;

    /// Moves `path` itself (never a symlink's target) to system trash.
    ///
    /// # Errors
    /// Returns [`TrashError::Unavailable`] or [`TrashError::Failed`].
    fn move_to_trash(&self, path: &Path) -> Result<TrashedLocation, TrashError>;
}

pub(crate) struct InputIdentitySet {
    inputs: Vec<PathBuf>,
    indexed: RefCell<Option<(HashSet<FileIdentity>, Vec<PathBuf>)>>,
}

impl InputIdentitySet {
    pub(crate) fn new(inputs: Vec<PathBuf>) -> Self {
        Self {
            inputs,
            indexed: RefCell::new(None),
        }
    }

    pub(crate) fn contains_same_file(&self, fs: &dyn FsPort, dest: &Path) -> Result<bool, FsError> {
        if self.inputs.is_empty() {
            return Ok(false);
        }
        if let Some(dest_id) = fs.file_identity(dest)? {
            let mut slot = self.indexed.borrow_mut();
            let (ids, fallback) = match slot.as_ref() {
                Some(pair) => pair,
                None => {
                    let mut ids = HashSet::with_capacity(self.inputs.len());
                    let mut fallback = Vec::new();
                    for p in &self.inputs {
                        match fs.file_identity(p)? {
                            Some(id) => {
                                ids.insert(id);
                            }
                            None => fallback.push(p.clone()),
                        }
                    }
                    slot.insert((ids, fallback))
                }
            };
            if ids.contains(&dest_id) {
                return Ok(true);
            }
            for p in fallback {
                if fs.is_same_file(dest, p)? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        // Skip O(N) fallback scan when destination does not exist.
        if fs.stat_follow(dest)?.kind == FsEntryKind::Missing {
            return Ok(false);
        }
        same_file_identity(fs, dest, &self.inputs)
    }
}

pub(crate) fn same_file_identity(
    fs: &dyn FsPort,
    dest: &Path,
    inputs: &[PathBuf],
) -> Result<bool, FsError> {
    for p in inputs {
        if fs.is_same_file(dest, p)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn preserved_file_mode(meta: PathMetadata) -> Option<u32> {
    (meta.kind == FsEntryKind::RegularFile)
        .then_some(meta.mode)
        .flatten()
        .map(|m| (m & 0o777) & !0o002)
}

fn walk_filtered_sorted(fs: &dyn FsPort, dir: &Path) -> Result<Vec<PathBuf>, FsError> {
    let mut files = fs.walk_dir(dir)?;
    files.retain(|p| is_module_name(&p.display().to_string()));
    files.sort_by(|a, b| by_reading_order(&a.display().to_string(), &b.display().to_string()));
    Ok(files)
}

#[derive(Debug)]
pub enum ExpandedOperand {
    StandardInput,
    File { display: String, path: PathBuf },
    EmptyDir(String),
    Missing(String),
    Error { display: String, err: FsError },
}

/// Expands files, recursively walked directories (module files in reading order), and `None` as stdin.
#[must_use]
pub fn expand_path_operands<'a>(
    fs: &dyn FsPort,
    operands: impl Iterator<Item = Option<&'a Path>>,
) -> Vec<ExpandedOperand> {
    let mut out = Vec::new();
    for operand in operands {
        let Some(path) = operand else {
            out.push(ExpandedOperand::StandardInput);
            continue;
        };
        let display = path.display().to_string();
        match fs.stat_follow(path) {
            Ok(meta) if meta.kind == FsEntryKind::Directory => {
                match walk_filtered_sorted(fs, path) {
                    Ok(files) if files.is_empty() => out.push(ExpandedOperand::EmptyDir(display)),
                    Ok(files) => out.extend(files.into_iter().map(|f| ExpandedOperand::File {
                        display: f.display().to_string(),
                        path: f,
                    })),
                    Err(err) => out.push(ExpandedOperand::Error { display, err }),
                }
            }
            Ok(meta) if meta.kind == FsEntryKind::Missing => {
                out.push(ExpandedOperand::Missing(display));
            }
            Ok(_) => out.push(ExpandedOperand::File {
                display,
                path: path.to_path_buf(),
            }),
            Err(err) => out.push(ExpandedOperand::Error { display, err }),
        }
    }
    out
}

pub(crate) fn read_input_bounded(
    fs: &dyn FsPort,
    path: Option<&Path>,
    stdin_bytes: Option<&[u8]>,
    max_bytes: usize,
) -> Result<BoundedRead, FsError> {
    if let Some(p) = path {
        return fs.read_bounded(p, max_bytes);
    }
    let bytes = stdin_bytes
        .ok_or_else(|| FsError::Io(String::from("Standard input bytes unavailable.")))?;
    if bytes.len() > max_bytes {
        return Ok(BoundedRead::TooLarge {
            bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        });
    }
    Ok(BoundedRead::Bytes(bytes.to_vec()))
}
