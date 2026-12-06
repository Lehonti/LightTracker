use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lighttracker_engine::ModuleFormat;

use crate::far_families::far_families;
use crate::far_writer::lay_out_far;
use crate::it_families::{it_corpus_songs, it_families};
use crate::it_writer::{ItSong, write_it};
use crate::mod_families::mod_families;
use crate::mod_writer::write_mod;
use crate::mtm_families::mtm_families;
use crate::mtm_writer::write_mtm;
use crate::s3m_families::s3m_families;
use crate::s3m_writer::write_s3m;
use crate::showcase::{SHOWCASE_S3M, SHOWCASE_XM, showcase_module};
use crate::six69_families::six69_families;
use crate::six69_writer::lay_out_six69;
use crate::stm_families::stm_families;
use crate::stm_writer::write_stm;
use crate::ult_families::ult_families;
use crate::ult_writer::write_ult;
use crate::xm_families::{space_pad_ft2_header, xm_families};
use crate::xm_writer::write_xm;

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CorpusKind {
    Reference,
    Crafted,
}

#[derive(Debug, Clone)]
pub struct CorpusEntry {
    pub id: String,
    pub format: &'static str,
    pub kind: CorpusKind,
    pub file_name: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CorpusManifestEntry {
    pub id: String,
    pub format: String,
    pub kind: CorpusKind,
    pub file_name: String,
}

fn slug_of(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_dash = false;
    for ch in text.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            out.push(ch);
            prev_dash = false;
        } else if !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn push_showcases(
    entries: &mut Vec<CorpusEntry>,
    format: ModuleFormat,
    names: &[&str],
) -> Result<(), String> {
    let short = format.short_name();
    for &name in names {
        let bytes = showcase_module(name)?;
        entries.push(CorpusEntry {
            id: format!("showcase:{short}:{}", slug_of(name)),
            format: short,
            kind: CorpusKind::Reference,
            file_name: String::from(name),
            bytes,
        });
    }
    Ok(())
}

fn push_crafted<T, F>(
    entries: &mut Vec<CorpusEntry>,
    format: ModuleFormat,
    families: &[T],
    name_of: impl Fn(&T) -> &str,
    mut encode: F,
) -> Result<(), String>
where
    F: FnMut(&T) -> Result<Vec<u8>, String>,
{
    let short = format.short_name();
    let ext = format.extension();
    for (index, family) in families.iter().enumerate() {
        let num = format!("{:02}", index + 1);
        let slug = slug_of(name_of(family));
        let bytes = encode(family)?;
        entries.push(CorpusEntry {
            id: format!("crafted:{short}:{num}-{slug}"),
            format: short,
            kind: CorpusKind::Crafted,
            file_name: format!("crafted-{short}-{num}-{slug}{ext}"),
            bytes,
        });
    }
    Ok(())
}

pub(crate) fn write_bytes_atomic_in_dir(
    tmp_dir: &Path,
    prefix: &str,
    target: &Path,
    bytes: &[u8],
) -> Result<(), String> {
    let pid = std::process::id();
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    for _ in 0..64 {
        let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = tmp_dir.join(format!(".{prefix}-{pid}-{seq}-{file_name}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(mut file) => {
                if let Err(err) = file.write_all(bytes) {
                    drop(file);
                    let _ = fs::remove_file(&tmp_path);
                    return Err(format!("failed to write '{}': {err}", tmp_path.display()));
                }
                drop(file);
                if let Err(err) = fs::rename(&tmp_path, target) {
                    let _ = fs::remove_file(&tmp_path);
                    return Err(format!(
                        "failed to rename '{}' to '{}': {err}",
                        tmp_path.display(),
                        target.display()
                    ));
                }
                return Ok(());
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(format!(
                    "failed to create temp file '{}': {err}",
                    tmp_path.display()
                ));
            }
        }
    }
    Err(format!(
        "exhausted atomic temp file candidates for '{}'",
        target.display()
    ))
}

pub(crate) fn write_bytes_atomic(target: &Path, prefix: &str, bytes: &[u8]) -> Result<(), String> {
    let dir = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if dir != Path::new(".") {
        fs::create_dir_all(dir)
            .map_err(|err| format!("failed to create directory '{}': {err}", dir.display()))?;
    }
    write_bytes_atomic_in_dir(dir, prefix, target, bytes)
}

/// Builds all 196 corpus entries in canonical order (showcases, then crafted families by format).
///
/// # Errors
/// Fails if building or serializing any entry fails.
pub fn corpus_entries() -> Result<Vec<CorpusEntry>, String> {
    let mut entries = Vec::with_capacity(196);

    push_showcases(&mut entries, ModuleFormat::Xm, &SHOWCASE_XM)?;
    push_showcases(&mut entries, ModuleFormat::S3m, &SHOWCASE_S3M)?;

    let xm = xm_families()?;
    push_crafted(
        &mut entries,
        ModuleFormat::Xm,
        &xm,
        |family| &family.name,
        |family| Ok(space_pad_ft2_header(&write_xm(&family.module)?)),
    )?;

    let s3m = s3m_families()?;
    push_crafted(
        &mut entries,
        ModuleFormat::S3m,
        &s3m,
        |family| &family.name,
        |family| write_s3m(&family.module),
    )?;

    let mtm = mtm_families()?;
    push_crafted(
        &mut entries,
        ModuleFormat::Mtm,
        &mtm,
        |family| &family.name,
        |family| write_mtm(&family.module),
    )?;

    let stm = stm_families()?;
    push_crafted(
        &mut entries,
        ModuleFormat::Stm,
        &stm,
        |family| &family.name,
        |family| write_stm(&family.module),
    )?;

    let ult = ult_families()?;
    push_crafted(
        &mut entries,
        ModuleFormat::Ult,
        &ult,
        |family| &family.name,
        |family| write_ult(&family.module),
    )?;

    let six69 = six69_families();
    push_crafted(
        &mut entries,
        ModuleFormat::Six69,
        &six69,
        |family| &family.name,
        |family| Ok(lay_out_six69(&family.file)),
    )?;

    let far = far_families();
    push_crafted(
        &mut entries,
        ModuleFormat::Far,
        &far,
        |family| &family.name,
        |family| Ok(lay_out_far(&family.file)),
    )?;

    let protracker = mod_families()?;
    push_crafted(
        &mut entries,
        ModuleFormat::Mod,
        &protracker,
        |family| &family.name,
        |family| write_mod(&family.module),
    )?;

    let mut it_all: Vec<(String, ItSong)> = it_families()
        .into_iter()
        .map(|family| (family.name, family.song))
        .collect();
    for extra in it_corpus_songs() {
        it_all.push((extra.name, extra.song));
    }
    push_crafted(
        &mut entries,
        ModuleFormat::It,
        &it_all,
        |(name, _)| name.as_str(),
        |(_, song)| Ok(write_it(song)),
    )?;

    Ok(entries)
}

/// Atomically writes changed corpus files into `folder` and deletes stale files there.
///
/// # Errors
/// Fails on corpus generation or file I/O error.
pub fn write_corpus(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = corpus_entries()?;
    fs::create_dir_all(folder)
        .map_err(|err| format!("failed to create corpus dir '{}': {err}", folder.display()))?;

    let parent = folder
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let named: HashSet<&str> = entries
        .iter()
        .map(|entry| entry.file_name.as_str())
        .collect();
    let dir_entries = fs::read_dir(folder)
        .map_err(|err| format!("failed to read corpus dir '{}': {err}", folder.display()))?;
    for entry_res in dir_entries {
        let dir_entry = entry_res
            .map_err(|err| format!("failed to read entry in '{}': {err}", folder.display()))?;
        let file_type = dir_entry
            .file_type()
            .map_err(|err| format!("failed to stat '{}': {err}", dir_entry.path().display()))?;
        if !file_type.is_file() {
            continue;
        }
        let keep = dir_entry
            .file_name()
            .to_str()
            .is_some_and(|name| named.contains(name));
        if !keep {
            let stale_path = dir_entry.path();
            fs::remove_file(&stale_path).map_err(|err| {
                format!(
                    "failed to remove stale corpus file '{}': {err}",
                    stale_path.display()
                )
            })?;
        }
    }

    let mut written = Vec::with_capacity(entries.len());
    for entry in &entries {
        let target = folder.join(&entry.file_name);
        if let Ok(existing) = fs::read(&target)
            && existing == entry.bytes
        {
            written.push(target);
            continue;
        }
        write_bytes_atomic_in_dir(parent, "corpus", &target, &entry.bytes)?;
        written.push(target);
    }

    Ok(written)
}

/// Atomically writes the JSON manifest only when content differs.
///
/// # Errors
/// Fails on JSON serialization or file I/O error.
pub fn write_corpus_manifest(path: &Path, entries: &[CorpusEntry]) -> Result<(), String> {
    let manifest: Vec<CorpusManifestEntry> = entries
        .iter()
        .map(|entry| CorpusManifestEntry {
            id: entry.id.clone(),
            format: String::from(entry.format),
            kind: entry.kind,
            file_name: entry.file_name.clone(),
        })
        .collect();
    let mut bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|err| format!("failed to serialize corpus manifest: {err}"))?;
    bytes.push(b'\n');

    if let Ok(existing) = fs::read(path)
        && existing == bytes
    {
        return Ok(());
    }

    write_bytes_atomic(path, "corpus-manifest", &bytes)
}
