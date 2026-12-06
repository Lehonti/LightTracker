#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};

use lighttracker_fixtures::c_api_generated::{WriteCApiGeneratedOptions, write_c_api_generated};
use lighttracker_fixtures::corpus::{corpus_entries, write_corpus, write_corpus_manifest};
use lighttracker_fixtures::demo_song::demo_xm_bytes;
use lighttracker_fixtures::playback_walks::{WritePlaybackWalksOptions, write_playback_walks};
use lighttracker_fixtures::showcase::write_special_fixtures;

const C_API_GENERATED_PER_FORMAT: usize = 25;
const C_API_GENERATED_SEED: u32 = 0x2026_0803;
const C_API_GENERATED_MIN_TOTAL: usize = 225;

const PLAYBACK_WALKS_COUNT: usize = 520;
const PLAYBACK_WALKS_SEED: u32 = 0x2026_0306;

const USAGE: &str = "\
usage: lighttracker-fixtures <subcommand> <path>
  corpus <dir>
  fixtures <dir>
  c-api-generated <path>
  playback-walks <path>
  demo <path>
  all <target-dir>";

static DEMO_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn write_file_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Ok(existing) = fs::read(target)
        && existing == bytes
    {
        return Ok(());
    }
    let dir = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if dir != Path::new(".") {
        fs::create_dir_all(dir)
            .map_err(|err| format!("failed to create directory '{}': {err}", dir.display()))?;
    }
    let pid = std::process::id();
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("demo.xm");
    for _ in 0..64 {
        let seq = DEMO_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = dir.join(format!(".demo-{pid}-{seq}-{file_name}.tmp"));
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

fn run_corpus(dir: &Path, err: &mut impl Write) -> Result<(), String> {
    let paths = write_corpus(dir)?;
    let _ = writeln!(
        err,
        "lighttracker-fixtures: materialized {} corpus files into {}",
        paths.len(),
        dir.display(),
    );
    Ok(())
}

fn run_fixtures(dir: &Path, err: &mut impl Write) -> Result<(), String> {
    let special_count = write_special_fixtures(dir)?;
    let entries = corpus_entries()?;
    let manifest_path = dir.join("corpus-manifest.json");
    write_corpus_manifest(&manifest_path, &entries)?;
    let _ = writeln!(
        err,
        "lighttracker-fixtures: materialized {special_count} special fixtures and {} manifest entries into {}",
        entries.len(),
        dir.display(),
    );
    Ok(())
}

fn run_c_api_generated(path: &Path, err: &mut impl Write) -> Result<(), String> {
    let summary = write_c_api_generated(
        path,
        WriteCApiGeneratedOptions {
            per_format: C_API_GENERATED_PER_FORMAT,
            seed: C_API_GENERATED_SEED,
        },
    )?;
    if summary.total_count < C_API_GENERATED_MIN_TOTAL
        || summary.distinct_sha256_count != summary.total_count
        || summary.corpus_overlap_count != 0
    {
        return Err(format!(
            "c-api-generated materialization failed (total={}, distinct={}, overlap={})",
            summary.total_count, summary.distinct_sha256_count, summary.corpus_overlap_count,
        ));
    }
    let _ = writeln!(
        err,
        "lighttracker-fixtures: materialized {} generated modules into {}",
        summary.total_count,
        path.display(),
    );
    Ok(())
}

fn run_playback_walks(path: &Path, err: &mut impl Write) -> Result<(), String> {
    let summary = write_playback_walks(
        path,
        WritePlaybackWalksOptions {
            count: PLAYBACK_WALKS_COUNT,
            seed: PLAYBACK_WALKS_SEED,
        },
    )?;
    if summary.mixer_ping_pong_seek_count == 0 {
        return Err(String::from(
            "playback-walks materialization failed (mixer_ping_pong_seek_count=0)",
        ));
    }
    let _ = writeln!(
        err,
        "lighttracker-fixtures: materialized {} playback walks (mixer_ping_pong_seeks={}) into {}",
        summary.walk_count,
        summary.mixer_ping_pong_seek_count,
        path.display(),
    );
    Ok(())
}

fn run_demo(path: &Path, err: &mut impl Write) -> Result<(), String> {
    let bytes = demo_xm_bytes()?;
    write_file_atomic(path, &bytes)?;
    let _ = writeln!(
        err,
        "lighttracker-fixtures: materialized {} ({} bytes)",
        path.display(),
        bytes.len(),
    );
    Ok(())
}

fn run(args: &[OsString], err: &mut impl Write) -> Result<(), String> {
    let (Some(cmd_os), Some(path_os)) = (args.first(), args.get(1)) else {
        return Err(String::from(USAGE));
    };
    if args.len() != 2 {
        return Err(String::from(USAGE));
    }
    let cmd = cmd_os
        .to_str()
        .ok_or_else(|| String::from("subcommand is not valid UTF-8"))?;
    let target = PathBuf::from(path_os);

    match cmd {
        "corpus" => run_corpus(&target, err),
        "fixtures" => run_fixtures(&target, err),
        "c-api-generated" => run_c_api_generated(&target, err),
        "playback-walks" => run_playback_walks(&target, err),
        "demo" => run_demo(&target, err),
        "all" => {
            run_corpus(&target.join("corpus"), err)?;
            run_fixtures(&target.join("fixtures"), err)?;
            run_c_api_generated(&target.join("c-api-generated.bin"), err)?;
            run_playback_walks(&target.join("playback-walks.bin"), err)?;
            Ok(())
        }
        other => Err(format!("unknown subcommand '{other}'\n{USAGE}")),
    }
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let stderr = std::io::stderr();
    let mut err = stderr.lock();
    match run(&args, &mut err) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = writeln!(err, "lighttracker-fixtures: {message}");
            ExitCode::FAILURE
        }
    }
}
