use core::sync::atomic::{AtomicU64, Ordering};
use std::collections::hash_map::RandomState;
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use lighttracker_cli_core::ports::{AtomicWriteStream, FsError};

use crate::signals;

static NEXT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn err_interrupted() -> FsError {
    FsError::Io(String::from("interrupted by signal"))
}

pub(crate) fn map_io_err(path: &Path, err: &io::Error) -> FsError {
    let msg = format!("{}: {err}", path.display());
    let kind = err.kind();
    if kind == io::ErrorKind::NotFound {
        FsError::NotFound(msg)
    } else if kind == io::ErrorKind::PermissionDenied {
        FsError::PermissionDenied(msg)
    } else if kind == io::ErrorKind::AlreadyExists {
        FsError::AlreadyExists(msg)
    } else if kind == io::ErrorKind::IsADirectory {
        FsError::IsDirectory(msg)
    } else if kind == io::ErrorKind::StorageFull {
        FsError::NoSpace(msg)
    } else {
        FsError::Io(msg)
    }
}

fn random_hex_u64() -> u64 {
    RandomState::new().build_hasher().finish()
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    s.get(..s.floor_char_boundary(max_bytes)).unwrap_or("")
}

#[derive(Debug)]
pub(crate) struct OsAtomicStream {
    #[cfg(unix)]
    dir_fd: rustix::fd::OwnedFd,
    dest_path: PathBuf,
    #[cfg(unix)]
    dest_name: String,
    tmp_path: PathBuf,
    #[cfg(unix)]
    tmp_name: String,
    file: Option<File>,
    allow_replace: bool,
    #[cfg(unix)]
    mode: Option<u32>,
    committed: bool,
    #[cfg(feature = "test-hooks")]
    chunks_written: u64,
    #[cfg(feature = "test-hooks")]
    bytes_written: u64,
}

#[cfg(unix)]
fn open_excl(dir_fd: &rustix::fd::OwnedFd, name: &str, p: &Path) -> Result<Option<File>, FsError> {
    use rustix::fs::{Mode, OFlags, openat};
    let fl = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
    match openat(dir_fd, name, fl, Mode::from_raw_mode(0o666)) {
        Ok(fd) => Ok(Some(File::from(fd))),
        Err(rustix::io::Errno::EXIST) => Ok(None),
        Err(e) => Err(FsError::Io(format!("create temp {}: {e}", p.display()))),
    }
}

#[cfg(not(unix))]
fn open_excl(_dir_fd: &(), _name: &str, p: &Path) -> Result<Option<File>, FsError> {
    match fs::OpenOptions::new().write(true).create_new(true).open(p) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(None),
        Err(e) => Err(map_io_err(p, &e)),
    }
}

impl OsAtomicStream {
    pub(crate) fn open(
        dest: &Path,
        allow_replace: bool,
        mode: Option<u32>,
    ) -> Result<Self, FsError> {
        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let dest_name = dest
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| FsError::Io(format!("{}: invalid name", dest.display())))?
            .to_owned();
        let pid = std::process::id();
        let short = truncate_utf8_bytes(&dest_name, 48);
        #[cfg(unix)]
        let dir_fd = {
            use rustix::fs::{Mode, OFlags, openat};
            let fl = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            openat(rustix::fs::CWD, parent, fl, Mode::empty())
                .map_err(|e| FsError::Io(format!("open dir {}: {e}", parent.display())))?
        };
        #[cfg(not(unix))]
        let (dir_fd, _) = ((), mode);
        for _ in 0..64_u32 {
            let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let rand = random_hex_u64();
            let tmp_name = format!(".lighttracker-tmp-{pid}-{seq}-{rand:016x}-{short}");
            let tmp_path = parent.join(&tmp_name);
            let file = match signals::open_temp_file(&tmp_path, || {
                open_excl(&dir_fd, &tmp_name, &tmp_path)
            }) {
                Ok(Some(f)) => f,
                Ok(None) => continue,
                Err(e) => return Err(e.unwrap_or_else(err_interrupted)),
            };
            return Ok(Self {
                #[cfg(unix)]
                dir_fd,
                dest_path: dest.to_path_buf(),
                #[cfg(unix)]
                dest_name,
                tmp_path,
                #[cfg(unix)]
                tmp_name,
                file: Some(file),
                allow_replace,
                #[cfg(unix)]
                mode,
                committed: false,
                #[cfg(feature = "test-hooks")]
                chunks_written: 0,
                #[cfg(feature = "test-hooks")]
                bytes_written: 0,
            });
        }
        Err(FsError::Io(format!(
            "exhausted temp names in {}",
            parent.display()
        )))
    }

    fn cleanup_uncommitted(&mut self) {
        if self.committed {
            return;
        }
        self.file = None;
        #[cfg(unix)]
        let rm_err =
            rustix::fs::unlinkat(&self.dir_fd, &self.tmp_name, rustix::fs::AtFlags::empty())
                .err()
                .filter(|&e| e != rustix::io::Errno::NOENT)
                .map(|e| e.to_string());
        #[cfg(not(unix))]
        let rm_err = fs::remove_file(&self.tmp_path)
            .err()
            .filter(|e| e.kind() != io::ErrorKind::NotFound)
            .map(|e| e.to_string());
        if let Some(msg) = rm_err {
            let _ = writeln!(
                io::stderr().lock(),
                "warning: remove temp {}: {msg}",
                self.tmp_path.display()
            );
        }
        signals::unregister_temp_file(&self.tmp_path);
        self.committed = true;
    }

    fn place_atomically(&self) -> Result<(), FsError> {
        let dest = self.dest_path.display();
        #[cfg(unix)]
        {
            use rustix::fs::{
                AtFlags, RenameFlags, fsync, linkat, renameat, renameat_with, unlinkat,
            };
            use rustix::io::Errno;
            let (d, tmp, dst) = (&self.dir_fd, &self.tmp_name, &self.dest_name);
            let io_e = |op: &str, e: Errno| FsError::Io(format!("{op} {dest}: {e}"));
            if self.allow_replace {
                renameat(d, tmp, d, dst).map_err(|e| io_e("rename", e))?;
            } else {
                match renameat_with(d, tmp, d, dst, RenameFlags::NOREPLACE) {
                    Ok(()) => {}
                    Err(Errno::EXIST) => return Err(FsError::AlreadyExists(dest.to_string())),
                    Err(Errno::NOSYS | Errno::INVAL | Errno::OPNOTSUPP) => {
                        linkat(d, tmp, d, dst, AtFlags::empty()).map_err(|e| {
                            if e == Errno::EXIST {
                                FsError::AlreadyExists(dest.to_string())
                            } else {
                                io_e("link", e)
                            }
                        })?;
                        if let Err(e) = unlinkat(d, tmp, AtFlags::empty())
                            && e != Errno::NOENT
                        {
                            return Err(io_e("unlink temp", e));
                        }
                    }
                    Err(e) => return Err(io_e("rename", e)),
                }
            }
            fsync(d).map_err(|e| io_e("sync dir", e))
        }
        #[cfg(not(unix))]
        {
            if self.allow_replace {
                return fs::rename(&self.tmp_path, &self.dest_path)
                    .map_err(|e| map_io_err(&self.dest_path, &e));
            }
            if fs::symlink_metadata(&self.dest_path).is_ok() {
                return Err(FsError::AlreadyExists(dest.to_string()));
            }
            match fs::hard_link(&self.tmp_path, &self.dest_path) {
                Ok(()) => {
                    if let Err(e) = fs::remove_file(&self.tmp_path)
                        && e.kind() != io::ErrorKind::NotFound
                    {
                        return Err(map_io_err(&self.tmp_path, &e));
                    }
                    Ok(())
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    Err(FsError::AlreadyExists(dest.to_string()))
                }
                Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                    if fs::symlink_metadata(&self.dest_path).is_ok() {
                        return Err(FsError::AlreadyExists(dest.to_string()));
                    }
                    fs::rename(&self.tmp_path, &self.dest_path)
                        .map_err(|err| map_io_err(&self.dest_path, &err))
                }
                Err(e) => Err(map_io_err(&self.dest_path, &e)),
            }
        }
    }
}

impl Drop for OsAtomicStream {
    fn drop(&mut self) {
        self.cleanup_uncommitted();
    }
}

impl AtomicWriteStream for OsAtomicStream {
    fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), FsError> {
        if signals::is_interrupted() {
            return Err(err_interrupted());
        }
        let Some(ref mut file) = self.file else {
            return Err(FsError::Io(String::from("atomic stream already closed")));
        };
        file.write_all(bytes)
            .map_err(|e| map_io_err(&self.tmp_path, &e))?;
        #[cfg(feature = "test-hooks")]
        {
            self.chunks_written = self.chunks_written.saturating_add(1);
            let n = u64::try_from(bytes.len()).unwrap_or(0);
            self.bytes_written = self.bytes_written.saturating_add(n);
            test_hooks::after_write(
                file,
                &self.tmp_path,
                self.chunks_written,
                self.bytes_written,
            )?;
        }
        Ok(())
    }

    fn write_head(&mut self, head: &[u8]) -> Result<(), FsError> {
        if signals::is_interrupted() {
            return Err(err_interrupted());
        }
        let Some(ref mut file) = self.file else {
            return Err(FsError::Io(String::from("atomic stream already closed")));
        };
        let io = |e: io::Error| map_io_err(&self.tmp_path, &e);
        file.seek(SeekFrom::Start(0)).map_err(io)?;
        file.write_all(head).map_err(io)?;
        file.seek(SeekFrom::End(0)).map(|_| ()).map_err(io)
    }

    fn commit(mut self: Box<Self>) -> Result<(), FsError> {
        if signals::is_interrupted() {
            self.cleanup_uncommitted();
            return Err(err_interrupted());
        }
        let file = self
            .file
            .take()
            .ok_or_else(|| FsError::Io(String::from("atomic stream already closed")))?;
        #[cfg(unix)]
        if let Some(m) = self.mode {
            use std::os::unix::fs::PermissionsExt;
            let perms = fs::Permissions::from_mode((m & 0o777) & !0o002);
            file.set_permissions(perms)
                .map_err(|e| map_io_err(&self.tmp_path, &e))?;
        }
        file.sync_all()
            .map_err(|e| map_io_err(&self.tmp_path, &e))?;
        drop(file);
        #[cfg(feature = "test-hooks")]
        test_hooks::wait_at("before-rename");
        match signals::commit_temp_file(&self.tmp_path, || self.place_atomically()) {
            Ok(()) => {
                self.committed = true;
                Ok(())
            }
            Err(e) => {
                self.cleanup_uncommitted();
                Err(e.unwrap_or_else(err_interrupted))
            }
        }
    }

    fn abort(mut self: Box<Self>) {
        self.cleanup_uncommitted();
    }
}

#[cfg(feature = "test-hooks")]
mod test_hooks {
    use std::io::Write;
    use std::path::Path;
    use std::time::Duration;

    use lighttracker_cli_core::ports::FsError;

    pub(super) fn wait_at(expected: &str) {
        if std::env::var("LIGHTTRACKER_TEST_KILL_POINT").as_deref() == Ok(expected) {
            if let Ok(m) = std::env::var("LIGHTTRACKER_TEST_KILL_MARKER")
                && let Err(e) = std::fs::write(&m, expected.as_bytes())
            {
                let _ = writeln!(std::io::stderr().lock(), "test-hooks marker {m}: {e}");
            }
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    pub(super) fn after_write(
        f: &mut std::fs::File,
        p: &Path,
        ch: u64,
        b: u64,
    ) -> Result<(), FsError> {
        if ch == 1 {
            f.flush().map_err(|e| super::map_io_err(p, &e))?;
            wait_at("after-first-write");
        }
        if ch == 2 || b >= 65_536 {
            f.flush().map_err(|e| super::map_io_err(p, &e))?;
            wait_at("mid-write");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_stream_uses_random_bounded_temp_name_and_refuses_existing_dest() -> Result<(), String>
    {
        let root = std::env::temp_dir().join(format!(
            "lt-atomic-{}-{:016x}",
            std::process::id(),
            random_hex_u64()
        ));
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let dest = root.join("target.wav");
        fs::write(&dest, b"original").map_err(|e| e.to_string())?;

        let mut stream =
            Box::new(OsAtomicStream::open(&dest, false, None).map_err(|e| e.to_string())?);
        let tmp_name = stream
            .tmp_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        let parts: Vec<&str> = tmp_name.split('-').collect();
        assert!(
            parts
                .get(4)
                .is_some_and(|hex| hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit())),
            "expected 16-hex random token in temp name, got {tmp_name}"
        );
        stream
            .write_chunk(b"replacement")
            .map_err(|e| e.to_string())?;
        let commit_res = stream.commit();
        let kept = fs::read(&dest).map_err(|e| e.to_string())?;
        let leftovers: Vec<_> = fs::read_dir(&root)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect();
        let _ = fs::remove_dir_all(&root);

        assert!(
            matches!(commit_res, Err(FsError::AlreadyExists(_))),
            "expected AlreadyExists when allow_replace is false, got {commit_res:?}"
        );
        assert_eq!(kept, b"original");
        assert_eq!(
            leftovers.len(),
            1,
            "temp file must be cleaned up on refusal"
        );
        Ok(())
    }
}
