use core::sync::atomic::{AtomicU64, Ordering};
use std::collections::hash_map::RandomState;
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use lighttracker_app::{
    StateStoreError, StateStorePort, StoredSession, encode_session, parse_session,
};

const MAX_SESSION_BYTES: usize = 8 * 1024 * 1024;
const MAX_TEMP_ATTEMPTS: u32 = 64;
static NEXT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
pub struct OsStateStore {
    app_dir: PathBuf,
}

impl OsStateStore {
    #[must_use]
    pub(crate) fn from_user_data_dir() -> Self {
        Self::in_base_dir(glib::user_data_dir())
    }

    /// Stores session data under `<base_dir>/lighttracker`.
    #[must_use]
    pub fn in_base_dir(base_dir: PathBuf) -> Self {
        Self {
            app_dir: base_dir.join("lighttracker"),
        }
    }

    #[must_use]
    pub fn session_path(&self) -> PathBuf {
        self.app_dir.join("session.json")
    }

    fn lock_path(&self) -> PathBuf {
        self.app_dir.join(".session.lock")
    }
}

pub(crate) struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    pub(crate) const fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    pub(crate) fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(ref path) = self.path {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) fn random_hex_u64() -> u64 {
    RandomState::new().build_hasher().finish()
}

pub(crate) fn create_exclusive_temp(
    dir: &Path,
    prefix: &str,
    suffix: &str,
) -> io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..MAX_TEMP_ATTEMPTS {
        let next_seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let rand = random_hex_u64();
        let tmp_path = dir.join(format!("{prefix}{pid}-{next_seq}-{rand:016x}{suffix}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(file) => return Ok((tmp_path, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        format!("exhausted temporary file names in {}", dir.display()),
    ))
}

#[cfg(unix)]
pub(crate) fn sync_parent_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
pub(crate) fn sync_parent_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

fn read_bounded_utf8(path: &Path, max_bytes: usize) -> Result<Option<String>, StateStoreError> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(StateStoreError::Io(err.to_string())),
    };
    let meta = file
        .metadata()
        .map_err(|err| StateStoreError::Io(err.to_string()))?;
    if !meta.is_file() {
        return Err(StateStoreError::Io(format!(
            "session path {} is not a regular file",
            path.display()
        )));
    }
    let cap_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    if meta.len() > cap_u64 {
        return Err(StateStoreError::Io(format!(
            "session file {} exceeds {max_bytes}-byte limit",
            path.display()
        )));
    }
    let mut buf = Vec::new();
    file.take(cap_u64.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|err| StateStoreError::Io(err.to_string()))?;
    if buf.len() > max_bytes {
        return Err(StateStoreError::Io(format!(
            "session file {} exceeds {max_bytes}-byte limit",
            path.display()
        )));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|err| StateStoreError::Io(format!("session file is not valid UTF-8: {err}")))
}

impl StateStorePort for OsStateStore {
    fn load(&self) -> Result<Option<StoredSession>, StateStoreError> {
        let _shared_lock = match OpenOptions::new().read(true).open(self.lock_path()) {
            Ok(lock_file) => {
                lock_file
                    .lock_shared()
                    .map_err(|err| StateStoreError::Io(err.to_string()))?;
                Some(lock_file)
            }
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(err) => return Err(StateStoreError::Io(err.to_string())),
        };
        let Some(raw) = read_bounded_utf8(&self.session_path(), MAX_SESSION_BYTES)? else {
            return Ok(None);
        };
        parse_session(&raw)
            .map(Some)
            .map_err(StateStoreError::Corrupt)
    }

    fn save(&self, session: &StoredSession) -> Result<(), StateStoreError> {
        let encoded = encode_session(session).map_err(StateStoreError::Corrupt)?;
        fs::create_dir_all(&self.app_dir).map_err(|err| StateStoreError::Io(err.to_string()))?;
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.lock_path())
            .map_err(|err| StateStoreError::Io(err.to_string()))?;
        lock_file
            .lock()
            .map_err(|err| StateStoreError::Io(err.to_string()))?;

        // Bind `guard` before `file` so `file` closes before `guard` unlinks on drop/unwind.
        let (mut guard, tmp_path, mut file) = {
            let (path, file) = create_exclusive_temp(&self.app_dir, ".session.json.", ".tmp")
                .map_err(|err| StateStoreError::Io(err.to_string()))?;
            (TempFileGuard::new(path.clone()), path, file)
        };
        let write_res = (|| -> io::Result<()> {
            file.write_all(encoded.as_bytes())?;
            file.write_all(b"\n")?;
            file.sync_all()
        })();
        drop(file);
        write_res.map_err(|err| StateStoreError::Io(err.to_string()))?;

        let target_path = self.session_path();
        fs::rename(&tmp_path, &target_path).map_err(|err| StateStoreError::Io(err.to_string()))?;
        guard.disarm();
        sync_parent_dir(&self.app_dir).map_err(|err| StateStoreError::Io(err.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lighttracker_app::Model;

    use super::*;

    #[test]
    fn load_rejects_oversized_session_and_concurrent_saves_stay_valid() -> Result<(), String> {
        let root = std::env::temp_dir().join(format!(
            "lt-store-{}-{:016x}",
            std::process::id(),
            random_hex_u64()
        ));
        let store = Arc::new(OsStateStore::in_base_dir(root.clone()));
        fs::create_dir_all(&store.app_dir).map_err(|e| e.to_string())?;

        let oversized = vec![b' '; MAX_SESSION_BYTES + 16];
        fs::write(store.session_path(), oversized).map_err(|e| e.to_string())?;
        let oversized_res = store.load();
        assert!(
            matches!(oversized_res, Err(StateStoreError::Io(_))),
            "expected Io error for oversized session, got {oversized_res:?}"
        );

        let session = StoredSession::from_model(&Model::new());
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..6)
                .map(|_| {
                    let st = Arc::clone(&store);
                    let sess = session.clone();
                    scope.spawn(move || st.save(&sess))
                })
                .collect();
            for h in handles {
                let res = h
                    .join()
                    .map_err(|_| String::from("worker panicked"))?
                    .map_err(|e| e.to_string());
                res?;
            }
            Ok::<(), String>(())
        })?;

        let loaded = store.load().map_err(|e| e.to_string())?;
        assert_eq!(loaded, Some(session));
        let leftover_tmps: Vec<_> = fs::read_dir(&store.app_dir)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        let _ = fs::remove_dir_all(&root);
        assert!(
            leftover_tmps.is_empty(),
            "leftover temp files: {leftover_tmps:?}"
        );
        Ok(())
    }
}
