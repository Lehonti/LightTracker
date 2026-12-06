use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lighttracker_app::LoadFailure;
use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{
    InterpolationMode, MODULE_MAX_BYTES, ModFilter, PlayAs, PlaybackMode,
    STEREO_SEPARATION_NEUTRAL, Song,
};
use lighttracker_transport::song_pass_and_engine;
use lighttracker_wav::{EXPORT_BLOCK_FRAMES, EXPORT_RATE};

use crate::state_store_os::{TempFileGuard, create_exclusive_temp, sync_parent_dir};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportError {
    Canceled,
    SameFile,
    Read(LoadFailure),
    Parse(String),
    Encode(String),
    Empty,
    Write(String),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Canceled => f.write_str("export canceled"),
            Self::SameFile => {
                f.write_str("export destination resolves to the same file as the source module")
            }
            Self::Read(err) => fmt::Display::fmt(err, f),
            Self::Parse(msg) | Self::Encode(msg) | Self::Write(msg) => f.write_str(msg),
            Self::Empty => f.write_str("measured song pass produced zero frames"),
        }
    }
}

impl core::error::Error for ExportError {}

pub(crate) fn read_bounded_bytes(path: &Path) -> Result<Arc<[u8]>, LoadFailure> {
    let file = File::open(path).map_err(|err| LoadFailure::FileUnreadable(err.to_string()))?;
    let cap_plus_one = u64::try_from(MODULE_MAX_BYTES)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut buf = Vec::new();
    file.take(cap_plus_one)
        .read_to_end(&mut buf)
        .map_err(|err| LoadFailure::FileUnreadable(err.to_string()))?;
    if buf.len() > MODULE_MAX_BYTES {
        let bytes = fs::metadata(path).map_or_else(
            |_| u64::try_from(buf.len()).unwrap_or(u64::MAX),
            |m| m.len(),
        );
        return Err(LoadFailure::TooLarge { bytes });
    }
    Ok(Arc::from(buf.into_boxed_slice()))
}

/// Export input specification (`subsong` is 0-based).
#[derive(Debug, Clone, Copy)]
pub struct ExportedSong<'a> {
    pub source: &'a Path,
    pub subsong: usize,
    pub interpolation: InterpolationMode,
    pub mod_filter: ModFilter,
    pub play_as: PlayAs,
    pub format: ExportFormat,
}

fn is_same_file_path(source: &Path, dest: &Path) -> Result<bool, ExportError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let src_meta = match fs::metadata(source) {
            Ok(m) => m,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(ExportError::Write(err.to_string())),
        };
        let dst_meta = match fs::metadata(dest) {
            Ok(m) => m,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(ExportError::Write(err.to_string())),
        };
        Ok(src_meta.dev() == dst_meta.dev() && src_meta.ino() == dst_meta.ino())
    }
    #[cfg(not(unix))]
    {
        let src_canon = match fs::canonicalize(source) {
            Ok(p) => p,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(ExportError::Write(err.to_string())),
        };
        let dst_canon = match fs::canonicalize(dest) {
            Ok(p) => p,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(ExportError::Write(err.to_string())),
        };
        Ok(src_canon == dst_canon)
    }
}

fn write_reserved_head(out: &mut File, head_len: usize, head: &[u8]) -> Result<(), ExportError> {
    if head.len() != head_len {
        return Err(ExportError::Encode(format!(
            "the encoder's head is {} bytes, not the {head_len} reserved",
            head.len()
        )));
    }
    if head_len > 0 {
        out.seek(SeekFrom::Start(0))
            .map_err(|err| ExportError::Write(err.to_string()))?;
        out.write_all(head)
            .map_err(|err| ExportError::Write(err.to_string()))?;
    }
    Ok(())
}

/// Exports `song` atomically to `dest_path` at 48 kHz and 100% stereo separation.
///
/// # Errors
/// Returns [`ExportError`] on read/parse/encode/write failure, same-file destination, empty pass, or cancellation.
pub fn export_blocking(
    song: &ExportedSong<'_>,
    dest_path: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(f64),
) -> Result<PathBuf, ExportError> {
    if cancel.load(AtomicOrdering::Acquire) {
        return Err(ExportError::Canceled);
    }
    if is_same_file_path(song.source, dest_path)? {
        return Err(ExportError::SameFile);
    }
    let bytes = read_bounded_bytes(song.source).map_err(ExportError::Read)?;
    let opened =
        Song::open_with(&bytes, song.play_as).map_err(|err| ExportError::Parse(err.to_string()))?;
    let (_, pass, mut engine) = song_pass_and_engine(
        &opened,
        song.subsong,
        f64::from(EXPORT_RATE),
        PlaybackMode::Pass,
    );
    let total_frames = pass.frames();
    if total_frames == 0 {
        return Err(ExportError::Empty);
    }
    engine
        .set_stereo_separation(STEREO_SEPARATION_NEUTRAL)
        .map_err(|err| ExportError::Encode(err.to_string()))?;
    engine.set_interpolation(song.interpolation);
    engine.set_mod_filter(song.mod_filter);
    let mut encoder = song
        .format
        .encoder(EXPORT_RATE, Some(total_frames))
        .map_err(|err| ExportError::Encode(err.to_string()))?;
    let head_len = encoder.head_len();

    let parent = dest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|err| ExportError::Write(err.to_string()))?;

    // Bind `guard` before `out` so `out` closes before `guard` unlinks on drop/unwind.
    // Fixed-width temp name (~56 bytes) stays under NAME_MAX (255) for any destination name.
    let (mut guard, tmp_path, mut out) = {
        let (path, file) = create_exclusive_temp(parent, ".lighttracker-export-", ".tmp")
            .map_err(|err| ExportError::Write(err.to_string()))?;
        (TempFileGuard::new(path.clone()), path, file)
    };
    let write_res = (|| -> Result<(), ExportError> {
        out.write_all(&vec![0; head_len])
            .map_err(|err| ExportError::Write(err.to_string()))?;

        let block_n = EXPORT_BLOCK_FRAMES;
        let block_u64 = u64::try_from(block_n).unwrap_or(u64::MAX);
        let mut left = vec![0.0_f32; block_n];
        let mut right = vec![0.0_f32; block_n];
        let mut bytes = Vec::with_capacity(block_n.saturating_mul(4));
        let mut rendered = 0_u64;
        while rendered < total_frames {
            if cancel.load(AtomicOrdering::Acquire) {
                return Err(ExportError::Canceled);
            }
            let count_u64 = total_frames.saturating_sub(rendered).min(block_u64);
            let count = usize::try_from(count_u64).unwrap_or(block_n);
            engine
                .render(&mut left, &mut right, count, 0)
                .map_err(|err| ExportError::Encode(err.to_string()))?;
            bytes.clear();
            let (Some(sl), Some(sr)) = (left.get(..count), right.get(..count)) else {
                return Err(ExportError::Encode(String::from(
                    "render slice shorter than block",
                )));
            };
            encoder
                .write_into(sl, sr, &mut bytes)
                .map_err(|err| ExportError::Encode(err.to_string()))?;
            out.write_all(&bytes)
                .map_err(|err| ExportError::Write(err.to_string()))?;
            rendered = rendered.saturating_add(count_u64);
            #[expect(
                clippy::as_conversions,
                reason = "u64 rendered/total frame counts convert cleanly to progress fraction in 0.0..=1.0"
            )]
            let frac = (rendered as f64) / (total_frames as f64);
            on_progress(frac.clamp(0.0, 1.0));
            if cancel.load(AtomicOrdering::Acquire) {
                return Err(ExportError::Canceled);
            }
        }
        bytes.clear();
        let head = encoder
            .finish_into(&mut bytes)
            .map_err(|err| ExportError::Encode(err.to_string()))?;
        out.write_all(&bytes)
            .map_err(|err| ExportError::Write(err.to_string()))?;
        write_reserved_head(&mut out, head_len, &head)?;
        out.sync_all()
            .map_err(|err| ExportError::Write(err.to_string()))
    })();
    drop(out);
    write_res?;

    if cancel.load(AtomicOrdering::Acquire) {
        return Err(ExportError::Canceled);
    }
    if is_same_file_path(song.source, dest_path)? {
        return Err(ExportError::SameFile);
    }
    fs::rename(&tmp_path, dest_path).map_err(|err| ExportError::Write(err.to_string()))?;
    guard.disarm();
    sync_parent_dir(parent).map_err(|err| ExportError::Write(err.to_string()))?;
    Ok(dest_path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use lighttracker_engine::{INTERPOLATION_DEFAULT, MOD_FILTER_DEFAULT, PLAY_AS_DEFAULT};

    use super::*;

    fn synth_short_mod() -> Vec<u8> {
        let mut bytes = vec![0_u8; 1_084 + 64 * 4 * 4 + 128];
        if let Some(slot) = bytes.get_mut(950) {
            *slot = 1;
        }
        if let Some(tag) = bytes.get_mut(1_080..1_084) {
            tag.copy_from_slice(b"M.K.");
        }
        if let Some(len) = bytes.get_mut(42..44) {
            len.copy_from_slice(&64_u16.to_be_bytes());
        }
        if let Some(vol) = bytes.get_mut(45) {
            *vol = 64;
        }
        if let Some(fx) = bytes.get_mut(1_086) {
            *fx = 0x0D;
        }
        bytes
    }

    #[test]
    fn export_refuses_same_file_handles_cancel_and_uses_bounded_temp_names() -> Result<(), String> {
        let root = std::env::temp_dir().join(format!(
            "lt-exp-{}-{:016x}",
            std::process::id(),
            crate::state_store_os::random_hex_u64()
        ));
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let src = root.join("song.mod");
        let raw = synth_short_mod();
        fs::write(&src, &raw).map_err(|e| e.to_string())?;
        let spec = ExportedSong {
            source: &src,
            subsong: 0,
            interpolation: INTERPOLATION_DEFAULT,
            mod_filter: MOD_FILTER_DEFAULT,
            play_as: PLAY_AS_DEFAULT,
            format: ExportFormat::Wav,
        };

        let same_res = export_blocking(&spec, &src, &AtomicBool::new(false), |_| {});
        assert_eq!(same_res, Err(ExportError::SameFile));
        assert_eq!(fs::read(&src).map_err(|e| e.to_string())?, raw);

        let dest = root.join("out.wav");
        let legacy_tmp = root.join(format!(".out.wav.{}.tmp", std::process::id()));
        fs::write(&legacy_tmp, b"untouched").map_err(|e| e.to_string())?;

        let cancel = AtomicBool::new(false);
        let cancel_res = export_blocking(&spec, &dest, &cancel, |_| {
            cancel.store(true, AtomicOrdering::Release);
        });
        assert_eq!(cancel_res, Err(ExportError::Canceled));
        assert!(!dest.exists());
        assert_eq!(
            fs::read(&legacy_tmp).map_err(|e| e.to_string())?,
            b"untouched"
        );

        let ok_res = export_blocking(&spec, &dest, &AtomicBool::new(false), |_| {});
        assert_eq!(ok_res, Ok(dest.clone()));
        assert!(dest.is_file());
        let _ = fs::remove_dir_all(&root);
        Ok(())
    }
}
