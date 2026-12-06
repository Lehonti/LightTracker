use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use lighttracker_cli::exit::exit_code_of;
use lighttracker_cli_core::diagnostics::{ALL_EXIT_CLASSES, ExitClass};

type TestResult = Result<(), Box<dyn Error>>;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn make_temp_dir(prefix: &str) -> Result<PathBuf, io::Error> {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("lt-sig-{prefix}-{}-{seq}", std::process::id()));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_lighttracker")
}

fn push_padded(out: &mut Vec<u8>, text: &str, len: usize) {
    let bytes = text.as_bytes();
    let take = bytes.len().min(len);
    if let Some(slice) = bytes.get(..take) {
        out.extend_from_slice(slice);
    }
    for _ in take..len {
        out.push(0);
    }
}

fn build_xm(title: &str, orders_count: u16) -> Vec<u8> {
    let mut b = Vec::with_capacity(2048);
    b.extend_from_slice(b"Extended Module: ");
    push_padded(&mut b, title, 20);
    b.push(0x1a);
    push_padded(&mut b, "FastTracker v2.00", 20);
    b.extend_from_slice(&0x0104_u16.to_le_bytes());
    b.extend_from_slice(&276_u32.to_le_bytes());
    b.extend_from_slice(&orders_count.to_le_bytes());
    b.extend_from_slice(&0_u16.to_le_bytes());
    b.extend_from_slice(&2_u16.to_le_bytes());
    b.extend_from_slice(&1_u16.to_le_bytes());
    b.extend_from_slice(&1_u16.to_le_bytes());
    b.extend_from_slice(&1_u16.to_le_bytes());
    b.extend_from_slice(&6_u16.to_le_bytes());
    b.extend_from_slice(&125_u16.to_le_bytes());
    b.extend_from_slice(&[0_u8; 256]);

    let mut pat = vec![0x83, 49, 1];
    pat.resize(pat.len() + 127, 0x80);
    b.extend_from_slice(&9_u32.to_le_bytes());
    b.push(0);
    b.extend_from_slice(&64_u16.to_le_bytes());
    let pat_len = u16::try_from(pat.len()).unwrap_or(0);
    b.extend_from_slice(&pat_len.to_le_bytes());
    b.extend_from_slice(&pat);

    b.extend_from_slice(&263_u32.to_le_bytes());
    push_padded(&mut b, "Tone", 22);
    b.push(0);
    b.extend_from_slice(&1_u16.to_le_bytes());
    b.extend_from_slice(&40_u32.to_le_bytes());
    b.extend_from_slice(&[0_u8; 96 + 48 + 48 + 16 + 22]);

    b.extend_from_slice(&64_u32.to_le_bytes());
    b.extend_from_slice(&0_u32.to_le_bytes());
    b.extend_from_slice(&64_u32.to_le_bytes());
    b.push(64);
    b.push(0);
    b.push(0x11);
    b.push(128);
    b.push(0);
    b.push(0);
    push_padded(&mut b, "Tone", 22);
    let mut prev = 0_i16;
    for i in 0..32_u8 {
        let target = if i < 16 { 10_000_i16 } else { -10_000_i16 };
        let delta = target.wrapping_sub(prev);
        prev = target;
        b.extend_from_slice(&delta.to_le_bytes());
    }
    b
}

fn temp_files_in(dir: &Path) -> Result<Vec<String>, io::Error> {
    let mut hits = Vec::new();
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.starts_with(".lighttracker-tmp-") {
            hits.push(name);
        }
    }
    Ok(hits)
}

#[test]
fn exit_code_table_pins_and_closed_pipe_returns_141_quietly() -> TestResult {
    let codes: Vec<u8> = ALL_EXIT_CLASSES.iter().map(|&c| exit_code_of(c)).collect();
    assert_eq!(codes, vec![0, 1, 2, 3, 4, 69, 70, 130, 141, 143]);
    for forbidden in [5_u8, 75, 78] {
        assert!(!codes.contains(&forbidden));
    }
    assert_eq!(
        ExitClass::TargetRefused.combine_batch(ExitClass::VerdictFailed),
        ExitClass::VerdictFailed
    );
    assert_eq!(
        ExitClass::Failed.combine_batch(ExitClass::Usage),
        ExitClass::Usage
    );

    let dir = make_temp_dir("pipe")?;
    fs::write(dir.join("big.xm"), build_xm("Pipe Test", 4))?;
    let mut child = Command::new(bin_path())
        .args(["render", "big.xm"])
        .current_dir(&dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    drop(child.stdout.take());
    let output = child.wait_with_output()?;
    assert_eq!(output.status.code(), Some(141));
    assert!(
        output.stderr.is_empty(),
        "closed pipe must produce 0 stderr bytes, got: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[cfg(feature = "test-hooks")]
#[test]
fn deliberate_panic_exits_70_with_location_and_sigkill_preserves_whole_files() -> TestResult {
    let dir = make_temp_dir("hooks")?;
    let plain = Command::new(bin_path())
        .arg("describe")
        .env("LIGHTTRACKER_TEST_FORCE_PANIC", "1")
        .output()?;
    assert_eq!(plain.status.code(), Some(70));
    let plain_err = String::from_utf8(plain.stderr)?;
    assert!(plain_err.contains("internal.panic") && plain_err.contains("app.rs:"));

    let json = Command::new(bin_path())
        .args(["describe", "--format", "json"])
        .env("LIGHTTRACKER_TEST_FORCE_PANIC", "1")
        .output()?;
    assert_eq!(json.status.code(), Some(70));
    let parsed: serde_json::Value = serde_json::from_slice(&json.stderr)?;
    assert_eq!(parsed.get("exit_code").and_then(|v| v.as_u64()), Some(70));
    assert_eq!(
        parsed.get("id").and_then(|v| v.as_str()),
        Some("internal.panic")
    );

    fs::write(dir.join("song.xm"), build_xm("Kill Test", 2))?;
    let sentinel = b"PREEXISTING-SENTINEL-BYTES-MUST-SURVIVE-SIGKILL";
    let dest = dir.join("out.wav");
    for point in ["after-first-write", "mid-write", "before-rename"] {
        fs::write(&dest, sentinel)?;
        let marker = dir.join(format!("marker-{point}"));
        let _ = fs::remove_file(&marker);
        let mut child = Command::new(bin_path())
            .args(["render", "song.xm", "--output", "out.wav", "--overwrite"])
            .current_dir(&dir)
            .env("XDG_DATA_HOME", "/dev/null")
            .env("LIGHTTRACKER_TEST_KILL_POINT", point)
            .env("LIGHTTRACKER_TEST_KILL_MARKER", &marker)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        let deadline = Instant::now() + Duration::from_secs(15);
        while !marker.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(marker.exists(), "marker never appeared for {point}");
        child.kill()?;
        let _ = child.wait()?;
        assert_eq!(
            fs::read(&dest)?,
            sentinel,
            "destination corrupted at {point}"
        );
    }

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[cfg(not(feature = "test-hooks"))]
#[test]
fn shipped_binary_ignores_test_hook_environment_variables() -> TestResult {
    let out = Command::new(bin_path())
        .arg("describe")
        .env("LIGHTTRACKER_TEST_FORCE_PANIC", "1")
        .env("LIGHTTRACKER_TEST_KILL_POINT", "after-first-write")
        .output()?;
    assert_eq!(out.status.code(), Some(0));
    Ok(())
}

#[cfg(unix)]
#[test]
fn sigint_and_sigterm_clean_up_temp_files_and_exit_with_signal_codes() -> TestResult {
    let dir = make_temp_dir("signals")?;
    // 80 orders (~10 min at 48 kHz) renders long enough to observe the live temp file.
    fs::write(dir.join("ten-min.xm"), build_xm("Ten Min", 80))?;

    for (sig_name, expected_sig) in [("INT", 2_i32), ("TERM", 15_i32)] {
        let out_dir = dir.join(format!("out-{sig_name}"));
        fs::create_dir_all(&out_dir)?;
        let mut child = Command::new(bin_path())
            .args([
                "render",
                "ten-min.xm",
                "--output",
                &out_dir.join("long.wav").to_string_lossy(),
            ])
            .current_dir(&dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        let deadline = Instant::now() + Duration::from_secs(15);
        let mut saw_temp = false;
        while Instant::now() < deadline {
            if !temp_files_in(&out_dir)?.is_empty() {
                saw_temp = true;
                break;
            }
            if child.try_wait()?.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(saw_temp, "never observed live temp file before {sig_name}");
        let kill_status = Command::new("kill")
            .args([&format!("-{sig_name}"), &child.id().to_string()])
            .status()?;
        assert!(kill_status.success());
        let status = child.wait()?;
        use std::os::unix::process::ExitStatusExt;
        let ok = status.signal() == Some(expected_sig) || status.code() == Some(128 + expected_sig);
        assert!(ok, "unexpected exit status for {sig_name}: {status:?}");
        assert!(
            temp_files_in(&out_dir)?.is_empty(),
            "leftover temp files after {sig_name}: {:?}",
            temp_files_in(&out_dir)?
        );
        assert!(!out_dir.join("long.wav").exists());
    }

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn link_aliasing_occupied_matrix_into_naming_and_concurrent_runs_hold() -> TestResult {
    let dir = make_temp_dir("writes")?;
    let xdg = dir.join("xdg");
    fs::create_dir_all(&xdg)?;
    let xm = build_xm("Short", 1);
    let src = dir.join("a.xm");
    fs::write(&src, &xm)?;

    let hard = dir.join("hard.wav");
    fs::hard_link(&src, &hard)?;
    let hard_res = Command::new(bin_path())
        .args(["render", "a.xm", "--output", "hard.wav", "--overwrite"])
        .current_dir(&dir)
        .env("XDG_DATA_HOME", "/dev/null")
        .output()?;
    assert_eq!(hard_res.status.code(), Some(2));
    assert_eq!(fs::read(&src)?, xm);

    let sym = dir.join("sym.wav");
    std::os::unix::fs::symlink(&src, &sym)?;
    let sym_res = Command::new(bin_path())
        .args(["render", "a.xm", "--output", "sym.wav", "--overwrite"])
        .current_dir(&dir)
        .env("XDG_DATA_HOME", "/dev/null")
        .output()?;
    assert_eq!(sym_res.status.code(), Some(2));
    assert_eq!(fs::read(&src)?, xm);

    let victim = dir.join("victim.wav");
    fs::write(&victim, b"UNTOUCHED-VICTIM-BYTES")?;
    let link_out = dir.join("link-out.wav");
    std::os::unix::fs::symlink(&victim, &link_out)?;
    let link_res = Command::new(bin_path())
        .args(["render", "a.xm", "--output", "link-out.wav", "--overwrite"])
        .current_dir(&dir)
        .env("XDG_DATA_HOME", "/dev/null")
        .output()?;
    assert_eq!(link_res.status.code(), Some(0));
    assert_eq!(fs::read(&victim)?, b"UNTOUCHED-VICTIM-BYTES");
    assert!(!fs::symlink_metadata(&link_out)?.file_type().is_symlink());

    let named = dir.join("named.wav");
    fs::write(&named, b"OLD-NAMED-TRASH")?;
    let with_trash = Command::new(bin_path())
        .args(["render", "a.xm", "--output", "named.wav"])
        .current_dir(&dir)
        .env("XDG_DATA_HOME", &xdg)
        .output()?;
    assert_eq!(with_trash.status.code(), Some(0));
    assert!(fs::read(&named)?.starts_with(b"RIFF"));

    fs::write(&named, b"OLD-NAMED-NO-TRASH")?;
    let no_trash = Command::new(bin_path())
        .args(["render", "a.xm", "--output", "named.wav"])
        .current_dir(&dir)
        .env("XDG_DATA_HOME", "/dev/null")
        .output()?;
    assert_eq!(no_trash.status.code(), Some(1));
    assert_eq!(fs::read(&named)?, b"OLD-NAMED-NO-TRASH");

    let no_trash_ow = Command::new(bin_path())
        .args(["render", "a.xm", "--output", "named.wav", "--overwrite"])
        .current_dir(&dir)
        .env("XDG_DATA_HOME", "/dev/null")
        .output()?;
    assert_eq!(no_trash_ow.status.code(), Some(0));
    assert!(fs::read(&named)?.starts_with(b"RIFF"));

    fs::write(dir.join("b.xm"), &xm)?;
    let multi_out = Command::new(bin_path())
        .args(["render", "a.xm", "b.xm", "--output", "combined.wav"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(multi_out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&multi_out.stderr).contains("--into"));

    let sub1 = dir.join("s1");
    let sub2 = dir.join("s2");
    fs::create_dir_all(&sub1)?;
    fs::create_dir_all(&sub2)?;
    fs::write(sub1.join("cafe\u{0301}.xm"), &xm)?; // NFD
    fs::write(sub2.join("caf\u{00e9}.xm"), &xm)?; // NFC
    let into_dir = dir.join("out-into");
    let into_res = Command::new(bin_path())
        .args([
            "render",
            &sub1.join("cafe\u{0301}.xm").to_string_lossy(),
            &sub2.join("caf\u{00e9}.xm").to_string_lossy(),
            "--into",
            &into_dir.to_string_lossy(),
        ])
        .current_dir(&dir)
        .output()?;
    assert_eq!(into_res.status.code(), Some(0));
    let entries: Vec<String> = fs::read_dir(&into_dir)?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries.len(), 2);

    let conc_dir = dir.join("conc");
    let h1 = thread::spawn({
        let d = dir.clone();
        let o = conc_dir.clone();
        move || {
            Command::new(bin_path())
                .args(["render", "a.xm", "--into", &o.to_string_lossy()])
                .current_dir(&d)
                .output()
        }
    });
    let h2 = thread::spawn({
        let d = dir.clone();
        let o = conc_dir.clone();
        move || {
            Command::new(bin_path())
                .args(["render", "b.xm", "--into", &o.to_string_lossy()])
                .current_dir(&d)
                .output()
        }
    });
    let r1 = h1.join().map_err(|_| "thread 1 panicked")??;
    let r2 = h2.join().map_err(|_| "thread 2 panicked")??;
    assert_eq!(r1.status.code(), Some(0));
    assert_eq!(r2.status.code(), Some(0));
    assert!(fs::read(conc_dir.join("a.wav"))?.starts_with(b"RIFF"));
    assert!(fs::read(conc_dir.join("b.wav"))?.starts_with(b"RIFF"));
    assert!(temp_files_in(&conc_dir)?.is_empty());

    fs::remove_dir_all(&dir)?;
    Ok(())
}
