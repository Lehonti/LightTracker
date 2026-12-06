use std::env;
use std::fs;
use std::hint::black_box;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cap::Cap;
use lighttracker_engine::{
    MODULE_MAX_BYTES, Recognition, SUPPORTED_EXTENSIONS, SUPPORTED_MEDIA_TYPES, recognize_module,
};

#[global_allocator]
static ALLOCATOR: Cap<std::alloc::System> = Cap::new(std::alloc::System, usize::MAX);

const EXPECTED_CORPUS_COUNT: usize = 196;
const POSITIVE_CONTROL_BYTES: usize = 64;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_sorted_corpus(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    let mut names = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("dir entry error: {e}"))?;
        let file_type = entry
            .file_type()
            .map_err(|e| format!("file_type error: {e}"))?;
        if !file_type.is_file() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| String::from("non-UTF-8 filename in target/corpus"))?;
        names.push(name);
    }
    names.sort_unstable();
    let mut files = Vec::with_capacity(names.len());
    for name in names {
        let path = dir.join(&name);
        let bytes = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        files.push((name, bytes));
    }
    Ok(files)
}

fn build_adversarial_buffers() -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    out.push(Vec::new());
    out.push(b"E".to_vec());
    out.push(b"Extended Module: ".to_vec());

    let mut xm_short = vec![0_u8; 59];
    if let Some(m) = xm_short.get_mut(..17) {
        m.copy_from_slice(b"Extended Module: ");
    }
    out.push(xm_short);

    let mut near_s3m = vec![0_u8; 48];
    if let Some(m) = near_s3m.get_mut(..3) {
        m.copy_from_slice(b"MTM");
    }
    if let Some(s) = near_s3m.get_mut(44..47) {
        s.copy_from_slice(b"SCR");
    }
    out.push(near_s3m);

    let mut near_stm = vec![0_u8; 30];
    if let Some(u) = near_stm.get_mut(..14) {
        u.copy_from_slice(b"MAS_UTrack_V00");
    }
    if let Some(t) = near_stm.get_mut(20..28) {
        t.copy_from_slice(b"!Scream!");
    }
    out.push(near_stm);

    let mut near_mod = vec![0_u8; 1_084];
    if let Some(m) = near_mod.get_mut(1_080..1_083) {
        m.copy_from_slice(b"M.K");
    }
    out.push(near_mod);

    let mut six69_ctrl = vec![0x20_u8; 497];
    if let Some(m) = six69_ctrl.get_mut(..2) {
        m.copy_from_slice(b"if");
    }
    if let Some(c) = six69_ctrl.get_mut(2..43) {
        c.fill(1);
    }
    out.push(six69_ctrl);

    let mut state = 0x2026_1126_u64;
    for len in [1_usize, 16, 48, 60, 497, 1_084, 1_200] {
        let mut buf = vec![0_u8; len];
        for b in &mut buf {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            *b = u8::try_from((state >> 56) & 0xff).unwrap_or(0);
        }
        out.push(buf);
    }
    out
}

struct ZeroAllocSummary {
    positive_alloc: usize,
    positive_freed: usize,
    corpus_count: usize,
    calls: usize,
    allocated: usize,
    freed: usize,
}

fn run_suite() -> Result<ZeroAllocSummary, String> {
    let corpus_dir = match env::var("LIGHTTRACKER_RECOGNITION_CORPUS_DIR") {
        Ok(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => repo_root().join("target/corpus"),
    };
    let corpus = read_sorted_corpus(&corpus_dir)?;
    if corpus.len() != EXPECTED_CORPUS_COUNT {
        return Err(format!(
            "expected {EXPECTED_CORPUS_COUNT} corpus entries, found {}",
            corpus.len()
        ));
    }
    let adversarial = build_adversarial_buffers();
    let max_bytes_u64 =
        u64::try_from(MODULE_MAX_BYTES).map_err(|_| String::from("MODULE_MAX_BYTES overflow"))?;
    let over_max_u64 = max_bytes_u64.saturating_add(1);

    let pos_total_before = ALLOCATOR.total_allocated();
    let pos_live_before = ALLOCATOR.allocated();
    let pos_freed_before = pos_total_before.saturating_sub(pos_live_before);
    {
        let mut probe = Vec::<u8>::with_capacity(POSITIVE_CONTROL_BYTES);
        probe.resize(POSITIVE_CONTROL_BYTES, 0xa5);
        black_box(probe.as_slice());
    }
    let pos_total_after = ALLOCATOR.total_allocated();
    let pos_live_after = ALLOCATOR.allocated();
    let pos_freed_after = pos_total_after.saturating_sub(pos_live_after);
    let positive_alloc = pos_total_after.saturating_sub(pos_total_before);
    let positive_freed = pos_freed_after.saturating_sub(pos_freed_before);

    if positive_alloc < POSITIVE_CONTROL_BYTES || positive_freed < POSITIVE_CONTROL_BYTES {
        return Err(format!(
            "positive allocation control failed: alloc={positive_alloc} freed={positive_freed}"
        ));
    }

    let total_before = ALLOCATOR.total_allocated();
    let live_before = ALLOCATOR.allocated();
    let freed_before = total_before.saturating_sub(live_before);

    let mut calls = 0_usize;
    let mut ext_bytes = 0_usize;
    for &ext in black_box(SUPPORTED_EXTENSIONS) {
        ext_bytes = ext_bytes.saturating_add(ext.len());
    }
    let mut mt_bytes = 0_usize;
    for &mt in black_box(SUPPORTED_MEDIA_TYPES) {
        mt_bytes = mt_bytes.saturating_add(mt.len());
    }
    black_box((ext_bytes, mt_bytes));

    for (_, bytes) in &corpus {
        let whole_len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let max_cut = bytes.len().min(Recognition::SETTLING_BYTES);
        for cut in 0..=max_cut {
            if let Some(slice) = bytes.get(..cut) {
                black_box(recognize_module(black_box(slice), black_box(None)));
                black_box(recognize_module(
                    black_box(slice),
                    black_box(Some(whole_len)),
                ));
                calls = calls.saturating_add(2);
            }
        }
        black_box(recognize_module(
            black_box(bytes.as_slice()),
            black_box(None),
        ));
        black_box(recognize_module(
            black_box(bytes.as_slice()),
            black_box(Some(whole_len)),
        ));
        black_box(recognize_module(
            black_box(bytes.as_slice()),
            black_box(Some(over_max_u64)),
        ));
        calls = calls.saturating_add(3);
    }

    for buf in &adversarial {
        let len_u64 = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        let max_cut = buf.len().min(Recognition::SETTLING_BYTES);
        for cut in 0..=max_cut {
            if let Some(slice) = buf.get(..cut) {
                black_box(recognize_module(black_box(slice), black_box(None)));
                black_box(recognize_module(black_box(slice), black_box(Some(len_u64))));
                black_box(recognize_module(black_box(slice), black_box(Some(20))));
                black_box(recognize_module(black_box(slice), black_box(Some(59))));
                black_box(recognize_module(
                    black_box(slice),
                    black_box(Some(over_max_u64)),
                ));
                black_box(recognize_module(
                    black_box(slice),
                    black_box(Some(u64::MAX)),
                ));
                calls = calls.saturating_add(6);
            }
        }
        if buf.len() > 4 {
            black_box(recognize_module(
                black_box(buf.as_slice()),
                black_box(Some(0)),
            ));
            black_box(recognize_module(
                black_box(buf.as_slice()),
                black_box(Some(2)),
            ));
            black_box(recognize_module(
                black_box(buf.as_slice()),
                black_box(Some(4)),
            ));
            calls = calls.saturating_add(3);
        }
    }

    let total_after = ALLOCATOR.total_allocated();
    let live_after = ALLOCATOR.allocated();
    let freed_after = total_after.saturating_sub(live_after);

    Ok(ZeroAllocSummary {
        positive_alloc,
        positive_freed,
        corpus_count: corpus.len(),
        calls,
        allocated: total_after.saturating_sub(total_before),
        freed: freed_after.saturating_sub(freed_before),
    })
}

fn main() -> ExitCode {
    let mut out = std::io::stdout().lock();
    match run_suite() {
        Ok(s) => {
            let _ = writeln!(
                out,
                "RECOGNITION_ZERO_ALLOC positive_alloc={} positive_freed={} corpus={} calls={} allocated={} freed={}",
                s.positive_alloc, s.positive_freed, s.corpus_count, s.calls, s.allocated, s.freed
            );
            if s.positive_alloc >= POSITIVE_CONTROL_BYTES
                && s.positive_freed >= POSITIVE_CONTROL_BYTES
                && s.corpus_count == EXPECTED_CORPUS_COUNT
                && s.calls >= 100_000
                && s.allocated == 0
                && s.freed == 0
            {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            let _ = writeln!(out, "RECOGNITION_ZERO_ALLOC_ERROR {err}");
            ExitCode::FAILURE
        }
    }
}
