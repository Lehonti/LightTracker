#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::io;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;

use lighttracker_cli_core::ports::{TrashError, TrashPort, TrashedLocation};

#[cfg(target_os = "linux")]
use crate::fs_os::nearest_existing_ancestor;

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct OsTrash;

#[cfg(target_os = "linux")]
fn linux_trash_base_dir() -> Option<PathBuf> {
    let abs = |k| {
        std::env::var_os(k)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    abs("XDG_DATA_HOME").or_else(|| abs("HOME").map(|h| h.join(".local/share")))
}

#[cfg(target_os = "linux")]
fn is_writable_dir(p: &Path, follow: bool) -> Option<bool> {
    let res = if follow {
        fs::metadata(p)
    } else {
        fs::symlink_metadata(p)
    };
    let mode = rustix::fs::Access::WRITE_OK | rustix::fs::Access::EXEC_OK;
    match res {
        Ok(m) => Some(m.is_dir() && rustix::fs::access(p, mode).is_ok()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some(false),
    }
}

impl TrashPort for OsTrash {
    fn is_available(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            let Some(base) = linux_trash_base_dir() else {
                return false;
            };
            is_writable_dir(&base.join("Trash"), false)
                .or_else(|| is_writable_dir(&base, false))
                .or_else(|| is_writable_dir(&nearest_existing_ancestor(&base), true))
                .unwrap_or(false)
        }
        #[cfg(not(target_os = "linux"))]
        {
            true
        }
    }

    fn move_to_trash(&self, path: &Path) -> Result<TrashedLocation, TrashError> {
        if !self.is_available() {
            return Err(TrashError::Unavailable);
        }
        let name = path.file_name().map(std::ffi::OsStr::to_os_string);
        trash::delete(path)
            .map_err(|e| TrashError::Failed(format!("trash {}: {e}", path.display())))?;
        #[cfg(target_os = "linux")]
        if let Some(base) = linux_trash_base_dir() {
            let path = base
                .join("Trash/files")
                .join(name.unwrap_or_default())
                .display()
                .to_string();
            return Ok(TrashedLocation { path });
        }
        let _ = name;
        Ok(TrashedLocation {
            path: String::from("system trash"),
        })
    }
}
