mod surface;

use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use lighttracker_cli::exit::exit_code_of;
use lighttracker_cli::parser::{CliAction, parse_args};
use lighttracker_cli::render_view::render_diagnostics;
use lighttracker_cli::streams::StreamConfig;
use lighttracker_cli::surfaces::{CompletionShell, generate_completions, generate_man_page};
use lighttracker_cli_core::diagnostics::{
    DIAGNOSTIC_CATALOG, Diagnostic, DiagnosticLocation, diagnostic_spec,
};
use lighttracker_cli_core::request::OutputFormat;

use surface::surface;

type TestResult = Result<(), Box<dyn Error>>;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

fn make_temp_dir(prefix: &str) -> Result<PathBuf, io::Error> {
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("lt-cli-{prefix}-{}-{seq}", std::process::id()));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_lighttracker")
}

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn data_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data")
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

// 4 ch, 2 instruments, 6 orders [0, 1, 2, 1, 2, 3] -> 42.24 s at 48 kHz, zero warnings.
fn build_synth_arp_xm() -> Vec<u8> {
    let mut b = Vec::with_capacity(2048);
    b.extend_from_slice(b"Extended Module: ");
    push_padded(&mut b, "Sunrise Arp", 20);
    b.push(0x1a);
    push_padded(&mut b, "FastTracker v2.00", 20);
    b.extend_from_slice(&0x0104_u16.to_le_bytes());
    b.extend_from_slice(&276_u32.to_le_bytes());
    b.extend_from_slice(&6_u16.to_le_bytes());
    b.extend_from_slice(&0_u16.to_le_bytes());
    b.extend_from_slice(&4_u16.to_le_bytes());
    b.extend_from_slice(&4_u16.to_le_bytes());
    b.extend_from_slice(&2_u16.to_le_bytes());
    b.extend_from_slice(&1_u16.to_le_bytes());
    b.extend_from_slice(&6_u16.to_le_bytes());
    b.extend_from_slice(&125_u16.to_le_bytes());
    let mut orders = [0_u8; 256];
    let seq = [0_u8, 1, 2, 1, 2, 3];
    if let Some(dst) = orders.get_mut(..seq.len()) {
        dst.copy_from_slice(&seq);
    }
    b.extend_from_slice(&orders);

    let mut pat0 = Vec::new();
    pat0.extend_from_slice(&[0x83, 49, 1]);
    pat0.extend_from_slice(&[0x83, 37, 2]);
    pat0.resize(pat0.len() + 254, 0x80);
    b.extend_from_slice(&9_u32.to_le_bytes());
    b.push(0);
    b.extend_from_slice(&64_u16.to_le_bytes());
    let pat0_len = u16::try_from(pat0.len()).unwrap_or(0);
    b.extend_from_slice(&pat0_len.to_le_bytes());
    b.extend_from_slice(&pat0);

    for rows in [64_u16, 64, 32] {
        b.extend_from_slice(&9_u32.to_le_bytes());
        b.push(0);
        b.extend_from_slice(&rows.to_le_bytes());
        b.extend_from_slice(&0_u16.to_le_bytes());
    }

    for (name, high) in [("Lead Square", 12_000_i16), ("Soft Bass", 8_000_i16)] {
        b.extend_from_slice(&263_u32.to_le_bytes());
        push_padded(&mut b, name, 22);
        b.push(0);
        b.extend_from_slice(&1_u16.to_le_bytes());
        b.extend_from_slice(&40_u32.to_le_bytes());
        b.extend_from_slice(&[0_u8; 96]);
        b.extend_from_slice(&[0_u8; 48]);
        b.extend_from_slice(&[0_u8; 48]);
        b.extend_from_slice(&[0_u8; 16]);
        b.extend_from_slice(&[0_u8; 22]);

        b.extend_from_slice(&64_u32.to_le_bytes());
        b.extend_from_slice(&0_u32.to_le_bytes());
        b.extend_from_slice(&64_u32.to_le_bytes());
        b.push(64);
        b.push(0);
        b.push(0x11);
        b.push(128);
        b.push(0);
        b.push(0);
        push_padded(&mut b, name, 22);

        let mut prev = 0_i16;
        for i in 0..32_u8 {
            let target = if i < 16 { high } else { -high };
            let delta = target.wrapping_sub(prev);
            prev = target;
            b.extend_from_slice(&delta.to_le_bytes());
        }
    }
    b
}

fn build_broken_header_s3m() -> Vec<u8> {
    let mut b = vec![0_u8; 96];
    if let Some(slot) = b.get_mut(29) {
        *slot = 0x17;
    }
    if let Some(magic) = b.get_mut(44..48) {
        magic.copy_from_slice(b"SCRM");
    }
    b
}

fn run_with_stdout_pty(
    cwd: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
) -> Result<(i32, String, String), Box<dyn Error>> {
    let script = r#"
import os, pty, select, subprocess, sys
master, slave = pty.openpty()
cmd = sys.argv[1:]
p = subprocess.Popen(cmd, stdout=slave, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL)
os.close(slave)
out_chunks = []
while True:
    r, _, _ = select.select([master], [], [], 0.1)
    if r:
        try:
            data = os.read(master, 65536)
        except OSError:
            break
        if not data:
            break
        out_chunks.append(data)
    elif p.poll() is not None:
        break
os.close(master)
err = p.stderr.read()
rc = p.wait()
sys.stdout.buffer.write(b"".join(out_chunks).replace(b"\r\n", b"\n"))
sys.stderr.buffer.write(err)
sys.exit(rc)
"#;
    let mut cmd = Command::new("python3");
    cmd.arg("-c").arg(script).arg(bin_path()).args(args);
    cmd.current_dir(cwd).env("NO_COLOR", "1");
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let out: Output = cmd.output()?;
    let code = out.status.code().unwrap_or(-1);
    Ok((
        code,
        String::from_utf8(out.stdout)?,
        String::from_utf8(out.stderr)?,
    ))
}

fn split_posix_words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut in_single = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
            continue;
        }
        if ch == '\'' {
            in_single = true;
            in_word = true;
        } else if ch == '\\' {
            if let Some(next) = chars.next() {
                cur.push(next);
                in_word = true;
            }
        } else if ch.is_whitespace() {
            if in_word {
                out.push(std::mem::take(&mut cur));
                in_word = false;
            }
        } else {
            cur.push(ch);
            in_word = true;
        }
    }
    if in_word {
        out.push(cur);
    }
    out
}

#[test]
fn all_six_golden_screens_match_byte_for_byte_within_80_columns() -> TestResult {
    let dir = make_temp_dir("screens")?;
    let xdg = dir.join("xdg");
    fs::create_dir_all(&xdg)?;

    let xm = build_synth_arp_xm();
    fs::write(dir.join("synth-arp.xm"), &xm)?;
    fs::write(dir.join("demo '01'.xm"), &xm)?;
    fs::write(dir.join("demo '01'.wav"), b"existing-demo-wav")?;
    fs::write(dir.join("broken-header.s3m"), build_broken_header_s3m())?;

    let s1 = Command::new(bin_path())
        .arg("describe")
        .current_dir(&dir)
        .output()?;
    assert_eq!(s1.status.code(), Some(0));
    assert!(s1.stderr.is_empty());
    let g1 = surface(&golden_dir().join("screen-1-describe.txt"))?;
    assert_eq!(String::from_utf8(s1.stdout)?, g1);

    let s2 = Command::new(bin_path())
        .arg("--help")
        .current_dir(&dir)
        .output()?;
    assert_eq!(s2.status.code(), Some(0));
    assert!(s2.stderr.is_empty());
    let g2 = surface(&golden_dir().join("screen-2-help.txt"))?;
    assert_eq!(String::from_utf8(s2.stdout)?, g2);

    let s3 = Command::new(bin_path())
        .args(["info", "synth-arp.xm"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(s3.status.code(), Some(0));
    assert!(s3.stderr.is_empty());
    let g3 = surface(&golden_dir().join("screen-3-info.txt"))?;
    assert_eq!(String::from_utf8(s3.stdout)?, g3);

    let xdg_s = xdg.to_string_lossy().into_owned();
    let (c4, out4, err4) = run_with_stdout_pty(
        &dir,
        &["render", "-n", "synth-arp.xm"],
        &[("XDG_DATA_HOME", &xdg_s)],
    )?;
    assert_eq!(c4, 0);
    assert!(err4.is_empty());
    let g4 = surface(&golden_dir().join("screen-4-render-plan.txt"))?;
    assert_eq!(out4, g4);

    let (c5, out5, err5) = run_with_stdout_pty(
        &dir,
        &["render", "demo '01'.xm"],
        &[("XDG_DATA_HOME", &xdg_s)],
    )?;
    assert_eq!(c5, 1);
    assert!(out5.is_empty());
    let g5 = surface(&golden_dir().join("screen-5-occupied.txt"))?;
    assert_eq!(err5, g5);
    assert_eq!(fs::read(dir.join("demo '01'.wav"))?, b"existing-demo-wav");

    let s6 = Command::new(bin_path())
        .args(["check", "synth-arp.xm", "broken-header.s3m"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(s6.status.code(), Some(4));
    assert!(s6.stderr.is_empty());
    let g6 = surface(&golden_dir().join("screen-6-check-fail.txt"))?;
    assert_eq!(String::from_utf8(s6.stdout)?, g6);

    for (name, text) in [
        ("screen-1", g1),
        ("screen-2", g2),
        ("screen-3", g3),
        ("screen-4", g4),
        ("screen-5", g5),
        ("screen-6", g6),
    ] {
        for line in text.lines() {
            assert!(
                line.chars().count() <= 80,
                "{name} line exceeds 80 columns: {line}"
            );
        }
        assert!(
            !text.contains("sha256:")
                && !["wav@", "flac@", "mp3@", "ogg@"]
                    .iter()
                    .any(|pin| text.contains(pin))
                && !text.contains("lighttracker.cli@1"),
            "{name} leaked canonical hash or schema tag"
        );
    }

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn verb_help_completions_manpage_and_printed_commands_hold() -> TestResult {
    for verb in ["info", "check", "render", "play"] {
        let out = Command::new(bin_path()).args([verb, "--help"]).output()?;
        assert_eq!(out.status.code(), Some(0));
        assert!(out.stderr.is_empty());
        let actual = String::from_utf8(out.stdout)?;
        let expected = surface(&golden_dir().join(format!("help-{verb}.txt")))?;
        assert_eq!(actual, expected);
        for line in actual.lines() {
            assert!(
                line.chars().count() <= 80,
                "help-{verb} exceeds 80 columns: {line}"
            );
        }
        if matches!(verb, "render" | "play") {
            assert!(actual.contains("--stereo-separation") && actual.contains("0..=200"));
        } else {
            assert!(!actual.contains("--stereo-separation"));
        }
    }

    for (shell, rel) in [
        (CompletionShell::Bash, "completions/lighttracker.bash"),
        (CompletionShell::Zsh, "completions/_lighttracker"),
        (CompletionShell::Fish, "completions/lighttracker.fish"),
    ] {
        let mut buf = Vec::new();
        generate_completions(shell, &mut buf)?;
        assert_eq!(
            String::from_utf8(buf)?,
            surface(&data_dir().join(rel))?,
            "completion mismatch for {rel}"
        );
    }

    let mut man = Vec::new();
    generate_man_page(&mut man)?;
    assert_eq!(
        String::from_utf8(man)?,
        surface(&data_dir().join("man/lighttracker.1"))?
    );

    struct BrokenPipeWriter;
    impl Write for BrokenPipeWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed pipe"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let bp = generate_completions(CompletionShell::Bash, &mut BrokenPipeWriter);
    assert!(bp.is_err_and(|e| e.kind() == io::ErrorKind::BrokenPipe));

    let mut printed_count = 0_usize;
    for name in [
        "screen-1-describe.txt",
        "screen-2-help.txt",
        "screen-3-info.txt",
        "screen-4-render-plan.txt",
        "screen-5-occupied.txt",
        "screen-6-check-fail.txt",
    ] {
        let text = surface(&golden_dir().join(name))?;
        for line in text.lines() {
            if !line.starts_with("  ") || line.starts_with("           ") {
                continue;
            }
            let trimmed = line.trim();
            let candidate = trimmed.strip_prefix("Explain: ").unwrap_or(trimmed);
            if candidate.starts_with("lighttracker ") && !candidate.contains('<') {
                let words = split_posix_words(candidate);
                let action = parse_args(&words);
                assert!(
                    !matches!(action, CliAction::UsageError { .. }),
                    "printed command failed to parse: {candidate} -> {action:?}"
                );
                printed_count = printed_count.saturating_add(1);
            }
        }
    }
    assert!(printed_count >= 12);
    Ok(())
}

#[test]
fn random_argv_vectors_never_panic_and_all_72_diagnostics_are_covered() -> TestResult {
    let vocab = [
        "",
        "-",
        "--",
        "-h",
        "-V",
        "-f",
        "-y",
        "-i",
        "-r",
        "-0",
        "--help",
        "--version",
        "--format",
        "json",
        "jsonl",
        "plain",
        "xml",
        "--color",
        "auto",
        "never",
        "--no-color",
        "--dry-run",
        "-n",
        "--verbose",
        "-v",
        "--quiet",
        "-q",
        "--progress",
        "--output",
        "-o",
        "--into",
        "--overwrite",
        "--rate",
        "48000",
        "-1",
        "0",
        "nan",
        "--mute",
        "1",
        "99",
        "--stereo-separation",
        "50",
        "201",
        "--seed",
        "--jobs",
        "--fail-on",
        "warning",
        "--to",
        "wav",
        "flac",
        "mp3",
        "ogg",
        "aiff",
        "--files-from",
        "--null",
        "--by",
        "--config",
        "--ver",
        "info",
        "check",
        "render",
        "play",
        "help",
        "explain",
        "describe",
        "rendre",
        "song.xm",
        "weird\x1bname",
    ];
    let mut state = 0x9e37_79b9_u32;
    let mut next_u32 = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };

    for _ in 0..260_usize {
        let len = usize::try_from(next_u32() % 6).unwrap_or(0);
        let mut argv = Vec::with_capacity(len + 1);
        argv.push(String::from("lighttracker"));
        for _ in 0..len {
            let idx = usize::try_from(next_u32()).unwrap_or(0) % vocab.len();
            if let Some(&tok) = vocab.get(idx) {
                argv.push(tok.to_owned());
            }
        }
        let _ = parse_args(&argv);
    }

    assert_eq!(DIAGNOSTIC_CATALOG.len(), 78);
    let mut codes = BTreeSet::new();
    let cfg = StreamConfig {
        stdout_is_tty: false,
        stderr_is_tty: false,
        color_stdout: false,
        color_stderr: false,
    };
    for entry in DIAGNOSTIC_CATALOG {
        let id = entry.id;
        let spec = diagnostic_spec(id);
        assert!(codes.insert(spec.code));
        let d = Diagnostic::new(id, DiagnosticLocation::input("sample.xm"), spec.summary);
        assert_eq!(d.id, id);
        for fmt in [OutputFormat::Plain, OutputFormat::Json, OutputFormat::Jsonl] {
            let rendered = render_diagnostics(std::slice::from_ref(&d), fmt, cfg, true, true)?;
            assert!(rendered.contains(spec.code));
            if fmt != OutputFormat::Plain {
                let parsed: serde_json::Value = serde_json::from_str(rendered.trim())?;
                let expected = u64::from(exit_code_of(d.exit_class));
                assert_eq!(
                    parsed.get("exit_code").and_then(|v| v.as_u64()),
                    Some(expected)
                );
            }
        }
        let explain = Command::new(bin_path())
            .args(["explain", spec.code])
            .output()?;
        assert_eq!(
            explain.status.code(),
            Some(0),
            "explain failed for {}",
            spec.code
        );
    }
    assert_eq!(codes.len(), 78);
    Ok(())
}
