use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cap::Cap;
use lighttracker_engine::{
    EngineView, GainError, INTERPOLATION_MODES, InterpolationMode, MOD_FILTERS, ModFilter,
    PlaybackMode, Song, StereoSeparationError, clamp_seek_target,
};

#[global_allocator]
static ALLOCATOR: Cap<std::alloc::System> = Cap::new(std::alloc::System, usize::MAX);

const EXPECTED_CORPUS_COUNT: usize = 196;
const QUANTUM_FRAMES: usize = 128;
const EXPORT_BLOCK_FRAMES: usize = 8_192;
const WALK_FILE_MAGIC: &[u8; 5] = b"LTWK\x01";

#[derive(Debug)]
struct WalkOp {
    op_kind: u8,
    arg_a: f64,
    arg_b: f64,
}

#[derive(Debug)]
struct WalkRecord {
    sample_rate: f64,
    initial_mode: PlaybackMode,
    has_mixer_pp: bool,
    module_bytes: Vec<u8>,
    ops: Vec<WalkOp>,
}

#[derive(Debug)]
struct ByteCursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> ByteCursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.offset.checked_add(len)?;
        let slice = self.bytes.get(self.offset..end)?;
        self.offset = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    fn u32_le(&mut self) -> Option<u32> {
        let raw = self.take(4)?;
        let arr: [u8; 4] = raw.try_into().ok()?;
        Some(u32::from_le_bytes(arr))
    }

    fn f64_le(&mut self) -> Option<f64> {
        let raw = self.take(8)?;
        let arr: [u8; 8] = raw.try_into().ok()?;
        Some(f64::from_le_bytes(arr))
    }
}

#[expect(
    clippy::as_conversions,
    reason = "u64 frame counts up to 2^53 convert losslessly to IEEE-754 f64"
)]
const fn u64_to_f64(v: u64) -> f64 {
    v as f64
}

#[expect(
    clippy::as_conversions,
    reason = "bounded non-negative finite walk arguments convert safely to usize"
)]
fn f64_to_usize_nonneg(v: f64) -> Option<usize> {
    if !v.is_finite() || !(0.0..=1_048_576.0).contains(&v) {
        return None;
    }
    Some(v as usize)
}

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

fn read_walks(path: &Path) -> Result<Vec<WalkRecord>, String> {
    let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut cur = ByteCursor::new(&bytes);
    let magic = cur.take(5).ok_or_else(|| String::from("truncated magic"))?;
    if magic != WALK_FILE_MAGIC {
        return Err(String::from("unexpected walk file magic"));
    }
    let count = usize::try_from(
        cur.u32_le()
            .ok_or_else(|| String::from("truncated walk count"))?,
    )
    .map_err(|_| String::from("walk count overflow"))?;
    let mut records = Vec::with_capacity(count);
    for idx in 0..count {
        let sample_rate = cur
            .f64_le()
            .ok_or_else(|| format!("walk {idx}: truncated sample_rate"))?;
        let mode_byte = cur
            .u8()
            .ok_or_else(|| format!("walk {idx}: truncated initial_mode"))?;
        let initial_mode = match mode_byte {
            0 => PlaybackMode::Loop,
            1 => PlaybackMode::Pass,
            other => return Err(format!("walk {idx}: invalid initial_mode tag {other}")),
        };
        let has_mixer_pp = cur
            .u8()
            .ok_or_else(|| format!("walk {idx}: truncated has_mixer_pp"))?
            != 0;
        let mod_len = usize::try_from(
            cur.u32_le()
                .ok_or_else(|| format!("walk {idx}: truncated module len"))?,
        )
        .map_err(|_| format!("walk {idx}: module len overflow"))?;
        let module_bytes = cur
            .take(mod_len)
            .ok_or_else(|| format!("walk {idx}: truncated module bytes"))?
            .to_vec();
        let ops_len = usize::try_from(
            cur.u32_le()
                .ok_or_else(|| format!("walk {idx}: truncated ops len"))?,
        )
        .map_err(|_| format!("walk {idx}: ops len overflow"))?;
        let mut ops = Vec::with_capacity(ops_len);
        for op_idx in 0..ops_len {
            let op_kind = cur
                .u8()
                .ok_or_else(|| format!("walk {idx} op {op_idx}: truncated op_kind"))?;
            let arg_a = cur
                .f64_le()
                .ok_or_else(|| format!("walk {idx} op {op_idx}: truncated arg_a"))?;
            let arg_b = cur
                .f64_le()
                .ok_or_else(|| format!("walk {idx} op {op_idx}: truncated arg_b"))?;
            ops.push(WalkOp {
                op_kind,
                arg_a,
                arg_b,
            });
        }
        let _sha = cur
            .take(32)
            .ok_or_else(|| format!("walk {idx}: truncated expected sha256"))?;
        records.push(WalkRecord {
            sample_rate,
            initial_mode,
            has_mixer_pp,
            module_bytes,
            ops,
        });
    }
    Ok(records)
}

fn run_suite() -> Result<(usize, usize, usize, usize), String> {
    let root = repo_root();
    let corpus = read_sorted_corpus(&root.join("target/corpus"))?;
    if corpus.len() != EXPECTED_CORPUS_COUNT {
        return Err(format!(
            "expected {EXPECTED_CORPUS_COUNT} corpus entries, found {}",
            corpus.len()
        ));
    }
    let walks = read_walks(&root.join("target/playback-walks.bin"))?;

    let mut max_walk_buf = EXPORT_BLOCK_FRAMES;
    for walk in &walks {
        for op in &walk.ops {
            if op.op_kind == 0 || op.op_kind == 1 {
                let frames = f64_to_usize_nonneg(op.arg_a).unwrap_or(0);
                let offset = f64_to_usize_nonneg(op.arg_b).unwrap_or(0);
                let needed = frames.saturating_add(offset);
                if needed > max_walk_buf {
                    max_walk_buf = needed;
                }
            }
        }
    }

    let mut left = vec![0.0_f32; max_walk_buf];
    let mut right = vec![0.0_f32; max_walk_buf];
    let mut total_allocated = 0_usize;
    let mut total_ops = 0_usize;

    let sep_values = [0.0_f64, 50.0, 73.25, 100.0, 150.0, 200.0];

    for (name, bytes) in &corpus {
        let song =
            Song::open(bytes).map_err(|e| format!("corpus {name}: Song::open failed: {e}"))?;
        let pass = song.measure_pass(48_000.0);
        let mut engine = song.engine(48_000.0, PlaybackMode::Pass, Some(&pass));
        let mut view = EngineView::empty(song.module().channels());
        let last_order = song.module().orders().len().saturating_sub(1);
        let half_frame = u64_to_f64(pass.frames() / 2);
        let past_end = u64_to_f64(pass.frames().saturating_add(48_000));

        // Warm once outside measured window.
        engine
            .render(&mut left, &mut right, QUANTUM_FRAMES, 0)
            .map_err(|e| format!("corpus {name}: warm render failed: {e}"))?;
        engine.view_into(&mut view);

        let before = ALLOCATOR.total_allocated();

        let r1 = engine.render(&mut left, &mut right, QUANTUM_FRAMES, 0);
        let r2 = engine.render(&mut left, &mut right, EXPORT_BLOCK_FRAMES, 0);
        let r3 = engine.render_mono(&mut left, QUANTUM_FRAMES, 0);
        engine.seek(0, 0);
        engine.view_into(&mut view);
        engine.seek(last_order, 0);
        let r4 = engine.render(&mut left, &mut right, QUANTUM_FRAMES, 0);
        engine.seek_frame(half_frame);
        let r5 = engine.render(&mut left, &mut right, QUANTUM_FRAMES, 0);
        engine.seek_frame(past_end);
        engine.view_into(&mut view);
        engine.set_muted(0, true);
        let r6 = engine.render(&mut left, &mut right, QUANTUM_FRAMES, 0);
        engine.set_muted(0, false);
        engine.set_mode(PlaybackMode::Loop);
        engine.set_mode(PlaybackMode::Pass);
        let mut sep_ok = true;
        for &pct in &sep_values {
            if engine.set_stereo_separation(pct).is_err() {
                sep_ok = false;
            }
        }
        let sep_render_ok = engine.set_stereo_separation(60.0).is_ok()
            && engine
                .render(&mut left, &mut right, QUANTUM_FRAMES, 0)
                .is_ok();
        let nan_refused = matches!(
            engine.set_stereo_separation(f64::NAN),
            Err(StereoSeparationError::NotANumber)
        );
        let reset_ok = engine.set_stereo_separation(100.0).is_ok();
        let mut interp_ok = true;
        for mode in INTERPOLATION_MODES {
            engine.set_interpolation(mode);
            if engine
                .render(&mut left, &mut right, QUANTUM_FRAMES, 0)
                .is_err()
                || engine.render_mono(&mut left, QUANTUM_FRAMES, 0).is_err()
            {
                interp_ok = false;
            }
        }
        engine.set_interpolation(InterpolationMode::Linear);
        let gain_ok = engine.set_gain_db(-6.0).is_ok()
            && engine
                .render(&mut left, &mut right, QUANTUM_FRAMES, 0)
                .is_ok()
            && engine.render_mono(&mut left, QUANTUM_FRAMES, 0).is_ok()
            && matches!(engine.set_gain_db(f64::NAN), Err(GainError::NotANumber))
            && engine.set_gain_db(0.0).is_ok();
        let mut mod_filter_ok = true;
        for model in MOD_FILTERS {
            engine.set_mod_filter(model);
            engine.seek_frame(half_frame);
            if engine
                .render(&mut left, &mut right, QUANTUM_FRAMES, 0)
                .is_err()
                || engine.render_mono(&mut left, QUANTUM_FRAMES, 0).is_err()
            {
                mod_filter_ok = false;
            }
        }
        engine.set_mod_filter(ModFilter::Off);
        engine.view_into(&mut view);

        let after = ALLOCATOR.total_allocated();
        total_allocated = total_allocated.saturating_add(after.saturating_sub(before));
        total_ops = total_ops.saturating_add(52);

        if r1.is_err()
            || r2.is_err()
            || r3.is_err()
            || r4.is_err()
            || r5.is_err()
            || r6.is_err()
            || !sep_ok
            || !sep_render_ok
            || !nan_refused
            || !reset_ok
            || !interp_ok
            || !gain_ok
            || !mod_filter_ok
        {
            return Err(format!(
                "corpus {name}: audio operation returned unexpected error"
            ));
        }
    }

    let mut mixer_seek_walks = 0_usize;
    for (idx, walk) in walks.iter().enumerate() {
        if !walk.has_mixer_pp {
            continue;
        }
        let song = Song::open(&walk.module_bytes)
            .map_err(|e| format!("walk {idx}: Song::open failed: {e}"))?;
        let pass = song.measure_pass(walk.sample_rate);
        let mut engine = song.engine(walk.sample_rate, walk.initial_mode, Some(&pass));
        let mut view = EngineView::empty(song.module().channels());
        engine.view_into(&mut view);

        let before = ALLOCATOR.total_allocated();
        let mut ok = true;
        for op in &walk.ops {
            match op.op_kind {
                0 => {
                    let Some(frames) = f64_to_usize_nonneg(op.arg_a) else {
                        ok = false;
                        break;
                    };
                    let Some(offset) = f64_to_usize_nonneg(op.arg_b) else {
                        ok = false;
                        break;
                    };
                    if engine
                        .render(&mut left, &mut right, frames, offset)
                        .is_err()
                    {
                        ok = false;
                        break;
                    }
                }
                1 => {
                    let Some(frames) = f64_to_usize_nonneg(op.arg_a) else {
                        ok = false;
                        break;
                    };
                    let Some(offset) = f64_to_usize_nonneg(op.arg_b) else {
                        ok = false;
                        break;
                    };
                    if engine.render_mono(&mut left, frames, offset).is_err() {
                        ok = false;
                        break;
                    }
                }
                2 => {
                    let Ok((ord, row)) = clamp_seek_target(song.module(), op.arg_a, op.arg_b)
                    else {
                        ok = false;
                        break;
                    };
                    engine.seek(ord, row);
                }
                3 => {
                    engine.seek_frame(op.arg_a);
                }
                4 => {
                    if let Some(ch) = f64_to_usize_nonneg(op.arg_a) {
                        let muted = op.arg_b.partial_cmp(&0.0) != Some(std::cmp::Ordering::Equal);
                        engine.set_muted(ch, muted);
                    }
                }
                5 => {
                    let mode = if op.arg_a.partial_cmp(&0.0) == Some(std::cmp::Ordering::Equal) {
                        PlaybackMode::Loop
                    } else {
                        PlaybackMode::Pass
                    };
                    engine.set_mode(mode);
                }
                6 => {
                    if engine.set_stereo_separation(op.arg_a).is_err() {
                        ok = false;
                        break;
                    }
                }
                _ => {
                    ok = false;
                    break;
                }
            }
            engine.view_into(&mut view);
            total_ops = total_ops.saturating_add(1);
        }
        let after = ALLOCATOR.total_allocated();
        total_allocated = total_allocated.saturating_add(after.saturating_sub(before));
        if !ok {
            return Err(format!("walk {idx}: replay failed"));
        }
        mixer_seek_walks = mixer_seek_walks.saturating_add(1);
    }

    Ok((corpus.len(), total_ops, mixer_seek_walks, total_allocated))
}

fn main() -> ExitCode {
    let mut out = std::io::stdout().lock();
    match run_suite() {
        Ok((corpus_count, ops, mixer_seeks, allocated)) => {
            let _ = writeln!(
                out,
                "AUDIO_ZERO_ALLOC corpus={corpus_count} quantum={QUANTUM_FRAMES} export_block={EXPORT_BLOCK_FRAMES} ops={ops} mixer_seeks={mixer_seeks} allocated={allocated}"
            );
            if allocated == 0
                && corpus_count == EXPECTED_CORPUS_COUNT
                && ops >= 1_000
                && mixer_seeks > 0
            {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            let _ = writeln!(out, "AUDIO_ZERO_ALLOC_ERROR {err}");
            ExitCode::FAILURE
        }
    }
}
