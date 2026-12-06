use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use lighttracker_cli_core::ports::{
    AtomicWriteStream, BoundedRead, FileIdentity, FsEntryKind, FsError, FsPort, PathMetadata,
};

use crate::atomic_write_os::{OsAtomicStream, map_io_err};

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct OsFs;

const MAX_WALK_DEPTH: usize = 64;
const MAX_WALK_ENTRIES: usize = 20_000;

fn stat_helper(path: &Path, res: io::Result<fs::Metadata>) -> Result<PathMetadata, FsError> {
    let meta = match res {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(PathMetadata {
                kind: FsEntryKind::Missing,
                mode: None,
                identity: None,
            });
        }
        Err(e) => return Err(map_io_err(path, &e)),
    };
    let ft = meta.file_type();
    let kind = match (ft.is_symlink(), ft.is_dir(), ft.is_file()) {
        (true, _, _) => FsEntryKind::Symlink,
        (_, true, _) => FsEntryKind::Directory,
        (_, _, true) => FsEntryKind::RegularFile,
        _ => FsEntryKind::Other,
    };
    #[cfg(unix)]
    let (mode, identity) = {
        use std::os::unix::fs::MetadataExt;
        let id = FileIdentity {
            device: meta.dev(),
            inode: meta.ino(),
        };
        (Some(meta.mode()), Some(id))
    };
    #[cfg(not(unix))]
    let (mode, identity) = (None, None);
    Ok(PathMetadata {
        kind,
        mode,
        identity,
    })
}

#[cfg(unix)]
pub(crate) fn nearest_existing_ancestor(mut cur: &Path) -> PathBuf {
    while !cur.as_os_str().is_empty() {
        if fs::symlink_metadata(cur).is_ok_and(|m| !m.file_type().is_symlink()) {
            return cur.to_path_buf();
        }
        let Some(p) = cur.parent().filter(|p| !p.as_os_str().is_empty()) else {
            break;
        };
        cur = p;
    }
    PathBuf::from(".")
}

// Cycle key: (dev, ino) on Unix, canonical path elsewhere (resolves Windows junctions).
#[cfg(unix)]
type DirKey = (u64, u64);
#[cfg(not(unix))]
type DirKey = PathBuf;

fn dir_key(dir: &Path) -> Result<DirKey, FsError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = fs::metadata(dir).map_err(|e| map_io_err(dir, &e))?;
        Ok((m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        fs::canonicalize(dir).map_err(|e| map_io_err(dir, &e))
    }
}

fn walk_dir_with_limits(
    root: &Path,
    max_depth: usize,
    max_entries: usize,
) -> Result<Vec<PathBuf>, FsError> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut visited_entries = 0_usize;
    let mut stack = vec![(root.to_path_buf(), 0_usize)];
    while let Some((dir, depth)) = stack.pop() {
        if !seen.insert(dir_key(&dir)?) {
            continue;
        }
        for entry in fs::read_dir(&dir).map_err(|e| map_io_err(&dir, &e))? {
            let p = entry.map_err(|e| map_io_err(&dir, &e))?.path();
            visited_entries = visited_entries.saturating_add(1);
            if visited_entries > max_entries {
                return Err(FsError::Io(format!(
                    "{}: directory walk exceeded limit of {max_entries} entries",
                    root.display()
                )));
            }
            match fs::metadata(&p) {
                Ok(m) if m.is_dir() => {
                    let next_depth = depth.saturating_add(1);
                    if next_depth > max_depth {
                        return Err(FsError::Io(format!(
                            "{}: directory nesting exceeded limit of {max_depth} levels",
                            p.display()
                        )));
                    }
                    stack.push((p, next_depth));
                }
                Ok(m) if m.is_file() => out.push(p),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(map_io_err(&p, &e)),
            }
        }
    }
    Ok(out)
}

impl FsPort for OsFs {
    fn stat_nofollow(&self, p: &Path) -> Result<PathMetadata, FsError> {
        stat_helper(p, fs::symlink_metadata(p))
    }
    fn stat_follow(&self, p: &Path) -> Result<PathMetadata, FsError> {
        stat_helper(p, fs::metadata(p))
    }
    fn file_identity(&self, p: &Path) -> Result<Option<FileIdentity>, FsError> {
        Ok(self.stat_follow(p)?.identity)
    }
    fn is_same_file(&self, a: &Path, b: &Path) -> Result<bool, FsError> {
        match same_file::is_same_file(a, b) {
            Ok(eq) => Ok(eq),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(map_io_err(a, &e)),
        }
    }
    fn walk_dir(&self, dir: &Path) -> Result<Vec<PathBuf>, FsError> {
        walk_dir_with_limits(dir, MAX_WALK_DEPTH, MAX_WALK_ENTRIES)
    }
    fn ensure_dir(&self, path: &Path) -> Result<(), FsError> {
        fs::create_dir_all(path).map_err(|e| map_io_err(path, &e))
    }
    fn begin_atomic_stream(
        &self,
        path: &Path,
        allow_replace: bool,
        mode: Option<u32>,
    ) -> Result<Box<dyn AtomicWriteStream>, FsError> {
        Ok(Box::new(OsAtomicStream::open(path, allow_replace, mode)?))
    }
    fn read_bounded(&self, path: &Path, max_bytes: usize) -> Result<BoundedRead, FsError> {
        let meta = fs::metadata(path).map_err(|e| map_io_err(path, &e))?;
        if meta.is_dir() {
            return Err(FsError::IsDirectory(format!(
                "{}: is a directory",
                path.display()
            )));
        }
        if meta.len() > u64::try_from(max_bytes).unwrap_or(u64::MAX) {
            return Ok(BoundedRead::TooLarge { bytes: meta.len() });
        }
        let f = File::open(path).map_err(|e| map_io_err(path, &e))?;
        read_stream_bounded(f, max_bytes, path)
    }
    fn available_space(&self, path: &Path) -> Result<Option<u64>, FsError> {
        #[cfg(unix)]
        {
            let anc = nearest_existing_ancestor(path);
            let st = rustix::fs::statvfs(&anc)
                .map_err(|e| FsError::Io(format!("statvfs {}: {e}", anc.display())))?;
            Ok(Some(st.f_bavail.saturating_mul(st.f_frsize)))
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            Ok(None)
        }
    }
}

fn read_stream_bounded<R: Read>(
    r: R,
    max_bytes: usize,
    label: &Path,
) -> Result<BoundedRead, FsError> {
    let cap = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut buf = Vec::new();
    r.take(cap)
        .read_to_end(&mut buf)
        .map_err(|e| map_io_err(label, &e))?;
    if buf.len() > max_bytes {
        let bytes = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        Ok(BoundedRead::TooLarge { bytes })
    } else {
        Ok(BoundedRead::Bytes(buf))
    }
}

pub(crate) fn read_files_from(path: &Path, null_delimited: bool) -> Result<Vec<PathBuf>, FsError> {
    const CAP: usize = 16 * 1024 * 1024;
    let raw = if path.as_os_str() == "-" {
        read_stream_bounded(io::stdin().lock(), CAP, path)?
    } else {
        OsFs.read_bounded(path, CAP)?
    };
    let BoundedRead::Bytes(bytes) = raw else {
        return Err(FsError::Io(format!(
            "{}: file list exceeds 16 MiB cap",
            path.display()
        )));
    };
    let text = String::from_utf8(bytes)
        .map_err(|e| FsError::Io(format!("{}: invalid UTF-8: {e}", path.display())))?;
    let sep = if null_delimited { '\0' } else { '\n' };
    Ok(text
        .split(sep)
        .map(|l| {
            if null_delimited {
                l
            } else {
                l.trim_end_matches('\r')
            }
        })
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect())
}

#[cfg(test)]
mod tests {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    use super::*;

    #[test]
    fn walk_dir_enforces_depth_and_entry_limits() -> Result<(), String> {
        let tag = RandomState::new().build_hasher().finish();
        let root = std::env::temp_dir().join(format!("lt-walk-{}-{tag:016x}", std::process::id()));
        let mut deep = root.clone();
        for _ in 0..4 {
            deep.push("d");
        }
        fs::create_dir_all(&deep).map_err(|e| e.to_string())?;
        let r_depth_err = walk_dir_with_limits(&root, 2, 100);
        let r_ok = walk_dir_with_limits(&root, 5, 100);
        let r_entries_err = walk_dir_with_limits(&root, 5, 2);
        let _ = fs::remove_dir_all(&root);
        assert!(r_depth_err.is_err());
        assert!(r_ok.is_ok());
        assert!(r_entries_err.is_err());
        Ok(())
    }
}
