use core::cmp::Ordering;
use core::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::fs;
use std::path::{Path, PathBuf};

use lighttracker_engine::MODULE_EXTENSIONS;

const MAX_SCAN_DEPTH: usize = 64;
const MAX_SCAN_ENTRIES: usize = 20_000;

#[must_use]
fn is_supported_module_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    MODULE_EXTENSIONS
        .iter()
        .any(|ext| lower.ends_with(ext) && lower.len() > ext.len())
}

#[must_use]
fn by_reading_order(a: &str, b: &str) -> Ordering {
    let (na_owned, nb_owned);
    let (na, nb): (&str, &str) = if a.is_ascii() && b.is_ascii() {
        (a, b)
    } else {
        na_owned = glib::normalize(a, glib::NormalizeMode::DefaultCompose);
        nb_owned = glib::normalize(b, glib::NormalizeMode::DefaultCompose);
        (na_owned.as_str(), nb_owned.as_str())
    };
    let mut ai = na.chars().peekable();
    let mut bi = nb.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => break,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let da = take_digits(&mut ai);
                let db = take_digits(&mut bi);
                let ta = da.trim_start_matches('0');
                let tb = db.trim_start_matches('0');
                let ord = ta
                    .len()
                    .cmp(&tb.len())
                    .then_with(|| ta.cmp(tb))
                    .then_with(|| da.len().cmp(&db.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(_), Some(_)) => {
                let ca = ai.next().unwrap_or('\0');
                let cb = bi.next().unwrap_or('\0');
                let ord = ca.to_lowercase().cmp(cb.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
    na.cmp(nb).then_with(|| a.cmp(b))
}

fn take_digits(iter: &mut core::iter::Peekable<core::str::Chars<'_>>) -> String {
    let mut out = String::new();
    while let Some(&ch) = iter.peek() {
        if ch.is_ascii_digit() {
            out.push(ch);
            let _ = iter.next();
        } else {
            break;
        }
    }
    out
}

fn scan_directory_bounded(
    root: &Path,
    out: &mut Vec<PathBuf>,
    shutdown: &AtomicBool,
    max_depth: usize,
    max_entries: usize,
) -> Result<(), String> {
    let mut stack = vec![(root.to_path_buf(), 0_usize)];
    let mut visited_entries = 0_usize;
    while let Some((dir, depth)) = stack.pop() {
        if shutdown.load(AtomicOrdering::Acquire) {
            return Ok(());
        }
        let entries = fs::read_dir(&dir)
            .map_err(|err| format!("could not read folder {}: {err}", dir.display()))?;
        let mut children = Vec::new();
        for entry_res in entries {
            if shutdown.load(AtomicOrdering::Acquire) {
                return Ok(());
            }
            let entry = entry_res
                .map_err(|err| format!("could not read entry in {}: {err}", dir.display()))?;
            visited_entries = visited_entries.saturating_add(1);
            if visited_entries > max_entries {
                return Err(format!(
                    "folder scan under {} exceeded limit of {max_entries} entries",
                    root.display()
                ));
            }
            children.push(entry.path());
        }
        children.sort_by(|a, b| {
            let na = a.file_name().and_then(|s| s.to_str()).unwrap_or("");
            let nb = b.file_name().and_then(|s| s.to_str()).unwrap_or("");
            by_reading_order(na, nb)
        });
        let mut subdirs = Vec::new();
        for child in children {
            let meta = fs::symlink_metadata(&child)
                .map_err(|err| format!("could not inspect {}: {err}", child.display()))?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                let next_depth = depth.saturating_add(1);
                if next_depth > max_depth {
                    return Err(format!(
                        "folder nesting at {} exceeded limit of {max_depth} levels",
                        child.display()
                    ));
                }
                subdirs.push((child, next_depth));
            } else if meta.is_file() && is_supported_module_path(&child) {
                out.push(child);
            }
        }
        // Reverse-push so the LIFO stack visits subdirs in reading order.
        for sub in subdirs.into_iter().rev() {
            stack.push(sub);
        }
    }
    Ok(())
}

#[must_use]
pub(crate) fn scan_paths_blocking(
    inputs: &[PathBuf],
    shutdown: &AtomicBool,
) -> (Vec<PathBuf>, bool, Option<String>) {
    let mut collected = Vec::new();
    let mut saw_dir = false;
    let mut first_error = None;
    for path in inputs {
        if shutdown.load(AtomicOrdering::Acquire) {
            break;
        }
        match fs::metadata(path) {
            Ok(meta) if meta.is_dir() => {
                saw_dir = true;
                if let Err(err) = scan_directory_bounded(
                    path,
                    &mut collected,
                    shutdown,
                    MAX_SCAN_DEPTH,
                    MAX_SCAN_ENTRIES,
                ) && first_error.is_none()
                {
                    first_error = Some(err);
                }
            }
            Ok(_) => collected.push(path.clone()),
            Err(err) => {
                if first_error.is_none() {
                    first_error = Some(format!("could not open {}: {err}", path.display()));
                }
            }
        }
    }
    let empty_dir = saw_dir && collected.is_empty() && first_error.is_none();
    (collected, empty_dir, first_error)
}

#[cfg(test)]
mod tests {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    use lighttracker_cli_core::naming;

    use super::*;

    fn scan_names() -> Vec<String> {
        let mut names: Vec<String> = [
            "track1.xm",
            "track2.xm",
            "Track2.xm",
            "track02.xm",
            "track002.xm",
            "track10.xm",
            "TRACK10.XM",
            "track9b.xm",
            "7.669",
            "07.669",
            "007.669",
            "10 song.s3m",
            "9 song.s3m",
            "a1b22c333.it",
            "a1b22c334.it",
            "ann\u{00e9}e 2.mod",
            "Anne\u{0301}e 10.mod",
            "caf\u{00e9} 2.xm",
            "cafe\u{0301} 10.xm",
            "dir/song.xm",
            "song.xm.bak",
            "song.wav",
            "readme.txt",
            "xm",
            ".xm",
            "song.",
            "",
            "-",
        ]
        .iter()
        .map(ToString::to_string)
        .collect();
        for ext in MODULE_EXTENSIONS {
            names.extend([
                format!("song{ext}"),
                format!("SONG{}", ext.to_ascii_uppercase()),
                ext.to_owned(),
            ]);
        }
        names
    }

    #[test]
    fn the_folder_scan_takes_and_orders_files_as_the_command_line_tool_does() {
        let names = scan_names();
        for name in &names {
            assert_eq!(
                is_supported_module_path(Path::new(name)),
                naming::is_module_name(name),
                "{name:?}"
            );
            for other in &names {
                assert_eq!(
                    by_reading_order(name, other),
                    naming::by_reading_order(name, other),
                    "{name:?} {other:?}"
                );
            }
        }
    }

    #[test]
    fn scan_enforces_depth_entry_limits_and_honors_shutdown() -> Result<(), String> {
        let tag = RandomState::new().build_hasher().finish();
        let root = std::env::temp_dir().join(format!("lt-scan-{}-{tag:016x}", std::process::id()));
        let mut deep = root.clone();
        for _ in 0..4 {
            deep.push("d");
        }
        fs::create_dir_all(&deep).map_err(|e| e.to_string())?;
        fs::write(deep.join("song.xm"), b"x").map_err(|e| e.to_string())?;

        let running = AtomicBool::new(false);
        let mut out = Vec::new();
        assert!(scan_directory_bounded(&root, &mut out, &running, 2, 100).is_err());
        out.clear();
        assert!(scan_directory_bounded(&root, &mut out, &running, 5, 2).is_err());
        out.clear();
        assert!(scan_directory_bounded(&root, &mut out, &running, 5, 100).is_ok());
        assert_eq!(out.len(), 1);

        let stopped = AtomicBool::new(true);
        out.clear();
        assert!(scan_directory_bounded(&root, &mut out, &stopped, 5, 100).is_ok());
        assert!(out.is_empty());

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }
}
