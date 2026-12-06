use core::ffi::c_char;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicUsize, Ordering};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::thread;

use lighttracker_c::{
    LT_ERR_BUFFER_TOO_SMALL, LT_ERR_INVALID_ARG, LT_ERR_INVALID_RATE, LT_ERR_NOT_STARTED,
    LT_ERR_OUT_OF_RANGE, LT_ERR_REFUSED, LT_FMT_EXTENSION, LT_FMT_SHORT_NAME, LT_FMT_TRACKER_NAME,
    LT_INTERFACE_VERSION, LT_INTERP_CUBIC, LT_INTERP_LINEAR, LT_INTERP_NONE, LT_MODE_LOOP,
    LT_MODE_ONCE, LT_OK, LT_PROBE_MORE, LT_PROBE_NO, LT_PROBE_YES, lt_close, lt_extension,
    lt_extension_count, lt_format_count, lt_format_info, lt_format_media_type,
    lt_format_media_type_count, lt_gain_db_bounds, lt_interface_version, lt_interpolation_count,
    lt_interpolation_default, lt_interpolation_name, lt_measure_pass_frames,
    lt_measure_song_pass_frames, lt_media_type, lt_media_type_count, lt_module, lt_module_counts,
    lt_module_format, lt_module_instrument_name, lt_module_message_line,
    lt_module_message_line_count, lt_module_order_rows, lt_module_song_count, lt_module_title,
    lt_module_tracker, lt_open, lt_position, lt_probe, lt_probe_settling_bytes, lt_read_f32,
    lt_read_i16, lt_seek_frame, lt_seek_order_row, lt_set_gain_db, lt_set_interpolation,
    lt_set_mode, lt_set_muted, lt_set_stereo_separation, lt_start, lt_start_song,
    lt_stereo_separation_bounds,
};
use lighttracker_engine::{
    Engine, EngineView, GAIN_DB_LEAST, GAIN_DB_MOST, GAIN_DB_NEUTRAL, INTERPOLATION_DEFAULT,
    INTERPOLATION_MODES, Impulse, Instrument, InterpolationMode, MODULE_MAX_BYTES, PlaybackMode,
    READ_FORMATS, Recognition, STEREO_SEPARATION_LEAST, STEREO_SEPARATION_MOST,
    STEREO_SEPARATION_NEUTRAL, SUPPORTED_EXTENSIONS, SUPPORTED_MEDIA_TYPES, Song, recognize_module,
    rows_of,
};
use lighttracker_wav::{Xorshift32, quantize};

const EXPECTED_CORPUS_COUNT: usize = 196;
const EXPECTED_GENERATED_MIN: usize = 225;
const EXPECTED_GENERATED_PER_FORMAT_MIN: usize = 25;
const TEST_RATES: [u32; 3] = [48_000, 44_100, 96_000];
const WALK_FILE_MAGIC: &[u8; 5] = b"LTWK\x01";
const GENERATED_FILE_MAGIC: &[u8; 5] = b"LTCG\x01";
const F32_SENTINEL: f32 = -123.75_f32;
const I16_SENTINEL: i16 = -22_222_i16;

#[derive(Debug, Clone)]
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        let Ok(bound_u64) = u64::try_from(bound) else {
            return 0;
        };
        usize::try_from(self.next_u64() % bound_u64).unwrap_or(0)
    }
}

#[expect(
    clippy::as_conversions,
    reason = "u64 frame targets match Engine::seek_frame f64 parameter"
)]
const fn u64_to_f64(v: u64) -> f64 {
    v as f64
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_sorted_corpus() -> Result<Vec<(String, PathBuf, Vec<u8>)>, String> {
    let dir = repo_root().join("target/corpus");
    let entries = fs::read_dir(&dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    let mut names = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("dir entry: {e}"))?;
        if entry
            .file_type()
            .map_err(|e| format!("file_type: {e}"))?
            .is_file()
        {
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| String::from("non-UTF-8 corpus name"))?;
            names.push(name);
        }
    }
    names.sort_unstable();
    let mut files = Vec::with_capacity(names.len());
    for name in names {
        let path = dir.join(&name);
        let bytes = fs::read(&path).map_err(|e| format!("read {name}: {e}"))?;
        files.push((name, path, bytes));
    }
    if files.len() != EXPECTED_CORPUS_COUNT {
        return Err(format!(
            "expected {EXPECTED_CORPUS_COUNT} corpus files, found {}",
            files.len()
        ));
    }
    Ok(files)
}

fn read_walk_modules() -> Result<Vec<Vec<u8>>, String> {
    let path = repo_root().join("target/playback-walks.bin");
    let bytes = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut off = 0_usize;
    let take = |off: &mut usize, n: usize| -> Result<&[u8], String> {
        let end = off
            .checked_add(n)
            .ok_or_else(|| String::from("walk cursor overflow"))?;
        let slice = bytes
            .get(*off..end)
            .ok_or_else(|| String::from("truncated playback-walks.bin"))?;
        *off = end;
        Ok(slice)
    };
    let take_u32 = |off: &mut usize| -> Result<u32, String> {
        let raw = take(off, 4)?;
        let arr: [u8; 4] = raw
            .try_into()
            .map_err(|_| String::from("u32 slice mismatch"))?;
        Ok(u32::from_le_bytes(arr))
    };
    if take(&mut off, 5)? != WALK_FILE_MAGIC {
        return Err(String::from("bad playback-walks.bin magic"));
    }
    let count = usize::try_from(take_u32(&mut off)?).map_err(|_| String::from("count overflow"))?;
    let mut modules = Vec::with_capacity(count);
    for _ in 0..count {
        let _rate = take(&mut off, 8)?;
        let _mode = take(&mut off, 1)?;
        let _has_pp = take(&mut off, 1)?;
        let mod_len =
            usize::try_from(take_u32(&mut off)?).map_err(|_| String::from("mod_len overflow"))?;
        let mod_bytes = take(&mut off, mod_len)?.to_vec();
        let ops_len =
            usize::try_from(take_u32(&mut off)?).map_err(|_| String::from("ops_len overflow"))?;
        let ops_bytes = ops_len
            .checked_mul(17)
            .ok_or_else(|| String::from("ops_bytes overflow"))?;
        let _ops = take(&mut off, ops_bytes)?;
        let _sha = take(&mut off, 32)?;
        modules.push(mod_bytes);
    }
    Ok(modules)
}

fn read_generated_modules() -> Result<Vec<(String, Vec<u8>)>, String> {
    let path = repo_root().join("target/c-api-generated.bin");
    let bytes = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut off = 0_usize;
    let take = |off: &mut usize, n: usize| -> Result<&[u8], String> {
        let end = off
            .checked_add(n)
            .ok_or_else(|| String::from("generated cursor overflow"))?;
        let slice = bytes
            .get(*off..end)
            .ok_or_else(|| String::from("truncated c-api-generated.bin"))?;
        *off = end;
        Ok(slice)
    };
    let take_u16 = |off: &mut usize| -> Result<u16, String> {
        let raw = take(off, 2)?;
        let arr: [u8; 2] = raw
            .try_into()
            .map_err(|_| String::from("u16 slice mismatch"))?;
        Ok(u16::from_le_bytes(arr))
    };
    let take_u32 = |off: &mut usize| -> Result<u32, String> {
        let raw = take(off, 4)?;
        let arr: [u8; 4] = raw
            .try_into()
            .map_err(|_| String::from("u32 slice mismatch"))?;
        Ok(u32::from_le_bytes(arr))
    };
    if take(&mut off, 5)? != GENERATED_FILE_MAGIC {
        return Err(String::from("bad c-api-generated.bin magic"));
    }
    let count = usize::try_from(take_u32(&mut off)?).map_err(|_| String::from("count overflow"))?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let name_len = usize::from(take_u16(&mut off)?);
        let name_raw = take(&mut off, name_len)?;
        let name = core::str::from_utf8(name_raw)
            .map_err(|e| format!("invalid UTF-8 generated name: {e}"))?
            .to_owned();
        let data_len =
            usize::try_from(take_u32(&mut off)?).map_err(|_| String::from("data_len overflow"))?;
        let data = take(&mut off, data_len)?.to_vec();
        out.push((name, data));
    }
    if off != bytes.len() {
        return Err(format!(
            "trailing bytes in c-api-generated.bin: consumed {off}, len {}",
            bytes.len()
        ));
    }
    Ok(out)
}

#[expect(
    unsafe_code,
    reason = "Test helper exercises C99 UTF-8 string copy contract across sizing, too-small, and exact-fit calls"
)]
fn read_c_string_strict(
    mut call: impl FnMut(*mut c_char, usize, *mut usize) -> i32,
) -> Result<String, String> {
    let mut needed = usize::MAX;
    let status = call(null_mut(), 0, &raw mut needed);
    if status != LT_OK {
        return Err(format!("sizing query failed with {status}"));
    }

    let mut small = vec![0x5A_u8; needed.max(1)];
    let mut small_len = usize::MAX;
    let small_cap = needed;
    let status_small = call(
        small.as_mut_ptr().cast::<c_char>(),
        small_cap,
        &raw mut small_len,
    );
    if status_small != LT_ERR_BUFFER_TOO_SMALL {
        return Err(format!(
            "expected LT_ERR_BUFFER_TOO_SMALL for cap {small_cap}, got {status_small}"
        ));
    }
    if small_len != needed {
        return Err(format!(
            "too-small query returned len {small_len}, expected {needed}"
        ));
    }
    if small.iter().any(|&b| b != 0x5A) {
        return Err(String::from("too-small call modified caller buffer bytes"));
    }

    let mut buf = vec![0xA5_u8; needed.saturating_add(1)];
    let mut written_len = usize::MAX;
    let status_ok = call(
        buf.as_mut_ptr().cast::<c_char>(),
        buf.len(),
        &raw mut written_len,
    );
    if status_ok != LT_OK {
        return Err(format!("exact-fit copy failed with {status_ok}"));
    }
    if written_len != needed {
        return Err(format!("written len {written_len} != needed {needed}"));
    }
    if buf.get(needed).copied() != Some(0) {
        return Err(String::from("missing trailing NUL terminator"));
    }
    let slice = buf
        .get(..needed)
        .ok_or_else(|| String::from("buffer shorter than needed"))?;
    let text = core::str::from_utf8(slice).map_err(|e| format!("invalid UTF-8: {e}"))?;
    // SAFETY: No extra unsafe beyond caller pointer construction; validated strictly above.
    let _ = unsafe { buf.as_ptr().read() };
    Ok(text.to_owned())
}

#[expect(
    unsafe_code,
    reason = "Test helper compares lt_position against Engine::view_into and Engine::song_frame"
)]
fn assert_position_matches(
    handle: *mut lt_module,
    engine: &Engine,
    view: &mut EngineView,
    ctx: &str,
) -> Result<(), String> {
    engine.view_into(view);
    let mut frame = u64::MAX;
    let mut ended = u32::MAX;
    let mut order = u32::MAX;
    let mut pattern = u32::MAX;
    let mut row = u32::MAX;
    let mut speed = u32::MAX;
    let mut tempo = f64::NAN;
    let mut loops = u64::MAX;
    // SAFETY: `handle` is live and all output pointers are aligned stack slots.
    let status = unsafe {
        lt_position(
            handle,
            &raw mut frame,
            &raw mut ended,
            &raw mut order,
            &raw mut pattern,
            &raw mut row,
            &raw mut speed,
            &raw mut tempo,
            &raw mut loops,
        )
    };
    if status != LT_OK {
        return Err(format!("{ctx}: lt_position returned {status}"));
    }
    let exp_frame = engine.song_frame();
    let exp_ended = u32::from(view.ended);
    let exp_order = u32::try_from(view.order).map_err(|_| String::from("order u32"))?;
    let exp_pattern = u32::from(view.pattern);
    let exp_row = u32::try_from(view.row).map_err(|_| String::from("row u32"))?;
    if frame != exp_frame
        || ended != exp_ended
        || order != exp_order
        || pattern != exp_pattern
        || row != exp_row
        || speed != view.speed
        || tempo.to_bits() != view.tempo.to_bits()
        || loops != view.loop_count
    {
        return Err(format!(
            "{ctx}: lt_position mismatch: got (frame={frame}, ended={ended}, order={order}, pattern={pattern}, row={row}, speed={speed}, tempo={tempo}, loops={loops}) expected (frame={exp_frame}, ended={exp_ended}, order={exp_order}, pattern={exp_pattern}, row={exp_row}, speed={}, tempo={}, loops={})",
            view.speed, view.tempo, view.loop_count
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
enum SeqOp {
    Read(usize),
    SeekFrame(u64),
    SeekOrderRow(u32, u32),
    SetMode(u32),
    SetMuted(u32, u32),
    SetStereoSep(f64),
    SetInterpolation(u32),
    SetGainDb(f64),
}

#[expect(
    unsafe_code,
    reason = "Evaluates a full C API playback operation sequence against Engine and Xorshift32"
)]
fn eval_sequence(
    bytes: &[u8],
    rate: u32,
    initial_mode: u32,
    initial_sep: f64,
    ops: &[SeqOp],
) -> Result<(), String> {
    let song = Song::open(bytes).map_err(|e| format!("Song::open: {e}"))?;
    let pass = song.measure_pass(f64::from(rate));
    let ref_mode = if initial_mode == LT_MODE_LOOP {
        PlaybackMode::Loop
    } else {
        PlaybackMode::Pass
    };
    let mut engine = song.engine(f64::from(rate), ref_mode, Some(&pass));
    engine
        .set_stereo_separation(initial_sep)
        .map_err(|e| format!("ref set_stereo_separation: {e}"))?;
    let mut view = EngineView::empty(song.module().channels());
    let mut ref_rng = Xorshift32::default_seed();

    let mut status_f = i32::MIN;
    let mut status_i = i32::MIN;
    let mut status_i2 = i32::MIN;
    // SAFETY: `bytes` slice is valid for the duration of `lt_open`.
    let mod_f = unsafe { lt_open(bytes.as_ptr(), bytes.len(), &raw mut status_f, null_mut()) };
    // SAFETY: `bytes` slice is valid for the duration of `lt_open`.
    let mod_i = unsafe { lt_open(bytes.as_ptr(), bytes.len(), &raw mut status_i, null_mut()) };
    // SAFETY: `bytes` slice is valid for the duration of `lt_open`.
    let mod_i2 = unsafe { lt_open(bytes.as_ptr(), bytes.len(), &raw mut status_i2, null_mut()) };
    if mod_f.is_null() || mod_i.is_null() || mod_i2.is_null() {
        // SAFETY: `lt_close` accepts NULL or open handles.
        unsafe {
            let _ = lt_close(mod_f);
            let _ = lt_close(mod_i);
            let _ = lt_close(mod_i2);
        }
        return Err(format!("lt_open failed: {status_f}/{status_i}/{status_i2}"));
    }

    let run = (|| -> Result<(), String> {
        // SAFETY: Handles are live and exclusively owned in this test.
        let s1 = unsafe { lt_start(mod_f, rate, initial_mode, initial_sep) };
        // SAFETY: Handles are live and exclusively owned in this test.
        let s2 = unsafe { lt_start(mod_i, rate, initial_mode, initial_sep) };
        // SAFETY: Handles are live and exclusively owned in this test.
        let s3 = unsafe { lt_start(mod_i2, rate, initial_mode, initial_sep) };
        if s1 != LT_OK || s2 != LT_OK || s3 != LT_OK {
            return Err(format!("lt_start failed: {s1}/{s2}/{s3}"));
        }
        assert_position_matches(mod_f, &engine, &mut view, "after start (f32)")?;
        assert_position_matches(mod_i, &engine, &mut view, "after start (i16)")?;

        let mut left = Vec::new();
        let mut right = Vec::new();
        let mut f32_buf = Vec::new();
        let mut i16_buf = Vec::new();
        let mut i16_buf2 = Vec::new();

        for (step_idx, &op) in ops.iter().enumerate() {
            let ctx = format!("step {step_idx} ({op:?})");
            match op {
                SeqOp::Read(frames) => {
                    let elem_len = frames.saturating_mul(2);
                    let guard_len = elem_len.saturating_add(4);
                    f32_buf.clear();
                    f32_buf.resize(guard_len, F32_SENTINEL);
                    i16_buf.clear();
                    i16_buf.resize(guard_len, I16_SENTINEL);
                    i16_buf2.clear();
                    i16_buf2.resize(guard_len, I16_SENTINEL);
                    if left.len() < frames {
                        left.resize(frames, 0.0_f32);
                        right.resize(frames, 0.0_f32);
                    }

                    let mut got_f = usize::MAX;
                    let mut got_i = usize::MAX;
                    let mut got_i2 = usize::MAX;
                    let f_ptr = if frames == 0 {
                        null_mut()
                    } else {
                        f32_buf.as_mut_ptr()
                    };
                    let i_ptr = if frames == 0 {
                        null_mut()
                    } else {
                        i16_buf.as_mut_ptr()
                    };
                    let i2_ptr = if frames == 0 {
                        null_mut()
                    } else {
                        i16_buf2.as_mut_ptr()
                    };
                    // SAFETY: Buffers hold at least `frames * 2` elements when `frames > 0`.
                    let rf = unsafe { lt_read_f32(mod_f, f_ptr, frames, &raw mut got_f) };
                    // SAFETY: Buffers hold at least `frames * 2` elements when `frames > 0`.
                    let ri = unsafe { lt_read_i16(mod_i, i_ptr, frames, &raw mut got_i) };
                    // SAFETY: Buffers hold at least `frames * 2` elements when `frames > 0`.
                    let ri2 = unsafe { lt_read_i16(mod_i2, i2_ptr, frames, &raw mut got_i2) };
                    if rf != LT_OK || ri != LT_OK || ri2 != LT_OK {
                        return Err(format!("{ctx}: read status {rf}/{ri}/{ri2}"));
                    }
                    if got_f != got_i || got_i != got_i2 {
                        return Err(format!(
                            "{ctx}: read counts differ {got_f}/{got_i}/{got_i2}"
                        ));
                    }

                    let is_once = engine.mode() == PlaybackMode::Pass;
                    let expected_frames = if frames == 0 || (is_once && engine.ended()) {
                        0
                    } else {
                        let before_sf = engine.song_frame();
                        engine
                            .render(&mut left, &mut right, frames, 0)
                            .map_err(|e| format!("{ctx}: ref render: {e}"))?;
                        if is_once && engine.ended() {
                            usize::try_from(engine.song_frame().saturating_sub(before_sf))
                                .unwrap_or(frames)
                                .min(frames)
                        } else {
                            frames
                        }
                    };

                    if !is_once && got_f != frames {
                        return Err(format!("{ctx}: loop read returned {got_f} < {frames}"));
                    }
                    if got_f != expected_frames {
                        return Err(format!(
                            "{ctx}: got_f={got_f} != expected_frames={expected_frames}"
                        ));
                    }

                    for idx in 0..got_f {
                        let ref_l = left.get(idx).copied().unwrap_or(0.0);
                        let ref_r = right.get(idx).copied().unwrap_or(0.0);
                        let got_l = f32_buf.get(idx * 2).copied().unwrap_or(f32::NAN);
                        let got_r = f32_buf.get(idx * 2 + 1).copied().unwrap_or(f32::NAN);
                        if got_l.to_bits() != ref_l.to_bits() || got_r.to_bits() != ref_r.to_bits()
                        {
                            return Err(format!(
                                "{ctx}: f32 mismatch at frame {idx}: got ({got_l}, {got_r}) expected ({ref_l}, {ref_r})"
                            ));
                        }
                        let exp_ql = quantize(ref_l, &mut ref_rng)
                            .map_err(|e| format!("{ctx}: ref quantize L: {e}"))?;
                        let exp_qr = quantize(ref_r, &mut ref_rng)
                            .map_err(|e| format!("{ctx}: ref quantize R: {e}"))?;
                        let got_ql = i16_buf.get(idx * 2).copied().unwrap_or(0);
                        let got_qr = i16_buf.get(idx * 2 + 1).copied().unwrap_or(0);
                        let got_ql2 = i16_buf2.get(idx * 2).copied().unwrap_or(0);
                        let got_qr2 = i16_buf2.get(idx * 2 + 1).copied().unwrap_or(0);
                        if got_ql != exp_ql || got_qr != exp_qr {
                            return Err(format!(
                                "{ctx}: i16 mismatch at frame {idx}: got ({got_ql}, {got_qr}) expected ({exp_ql}, {exp_qr})"
                            ));
                        }
                        if got_ql != got_ql2 || got_qr != got_qr2 {
                            return Err(format!("{ctx}: determinism mismatch at frame {idx}"));
                        }
                    }

                    let written_elems = got_f.saturating_mul(2);
                    if let Some(tail_f) = f32_buf.get(written_elems..)
                        && tail_f
                            .iter()
                            .any(|&v| v.to_bits() != F32_SENTINEL.to_bits())
                    {
                        return Err(format!("{ctx}: f32 write past *out_frames * 2"));
                    }
                    if let Some(tail_i) = i16_buf.get(written_elems..)
                        && tail_i.iter().any(|&v| v != I16_SENTINEL)
                    {
                        return Err(format!("{ctx}: i16 write past *out_frames * 2"));
                    }
                }
                SeqOp::SeekFrame(target) => {
                    engine.seek_frame(u64_to_f64(target));
                    // SAFETY: Handles are live.
                    let sf = unsafe { lt_seek_frame(mod_f, target) };
                    // SAFETY: Handles are live.
                    let si = unsafe { lt_seek_frame(mod_i, target) };
                    // SAFETY: Handles are live.
                    let si2 = unsafe { lt_seek_frame(mod_i2, target) };
                    if sf != LT_OK || si != LT_OK || si2 != LT_OK {
                        return Err(format!("{ctx}: lt_seek_frame returned {sf}/{si}/{si2}"));
                    }
                    if engine.song_frame() > target && target < pass.frames() {
                        return Err(format!(
                            "{ctx}: seek_frame landed at {} > target {target}",
                            engine.song_frame()
                        ));
                    }
                }
                SeqOp::SeekOrderRow(ord, row) => {
                    let ord_u = usize::try_from(ord).unwrap_or(usize::MAX);
                    let valid = ord_u < song.module().total_orders()
                        && row < u32::from(rows_of(song.module(), ord_u));
                    if valid {
                        let row_u = usize::try_from(row).unwrap_or(0);
                        engine.seek(ord_u, row_u);
                    }
                    let exp_code = if valid { LT_OK } else { LT_ERR_OUT_OF_RANGE };
                    // SAFETY: Handles are live.
                    let sf = unsafe { lt_seek_order_row(mod_f, ord, row) };
                    // SAFETY: Handles are live.
                    let si = unsafe { lt_seek_order_row(mod_i, ord, row) };
                    // SAFETY: Handles are live.
                    let si2 = unsafe { lt_seek_order_row(mod_i2, ord, row) };
                    if sf != exp_code || si != exp_code || si2 != exp_code {
                        return Err(format!(
                            "{ctx}: lt_seek_order_row expected {exp_code}, got {sf}/{si}/{si2}"
                        ));
                    }
                }
                SeqOp::SetMode(mode_c) => {
                    let next_mode = if mode_c == LT_MODE_LOOP {
                        PlaybackMode::Loop
                    } else {
                        PlaybackMode::Pass
                    };
                    engine.set_mode(next_mode);
                    // SAFETY: Handles are live.
                    let sf = unsafe { lt_set_mode(mod_f, mode_c) };
                    // SAFETY: Handles are live.
                    let si = unsafe { lt_set_mode(mod_i, mode_c) };
                    // SAFETY: Handles are live.
                    let si2 = unsafe { lt_set_mode(mod_i2, mode_c) };
                    if sf != LT_OK || si != LT_OK || si2 != LT_OK {
                        return Err(format!("{ctx}: lt_set_mode returned {sf}/{si}/{si2}"));
                    }
                }
                SeqOp::SetMuted(ch, muted) => {
                    let valid = ch < u32::from(song.module().channels().get());
                    if valid {
                        let ch_u = usize::try_from(ch).unwrap_or(0);
                        engine.set_muted(ch_u, muted != 0);
                    }
                    let exp_code = if valid { LT_OK } else { LT_ERR_OUT_OF_RANGE };
                    // SAFETY: Handles are live.
                    let sf = unsafe { lt_set_muted(mod_f, ch, muted) };
                    // SAFETY: Handles are live.
                    let si = unsafe { lt_set_muted(mod_i, ch, muted) };
                    // SAFETY: Handles are live.
                    let si2 = unsafe { lt_set_muted(mod_i2, ch, muted) };
                    if sf != exp_code || si != exp_code || si2 != exp_code {
                        return Err(format!(
                            "{ctx}: lt_set_muted expected {exp_code}, got {sf}/{si}/{si2}"
                        ));
                    }
                }
                SeqOp::SetStereoSep(pct) => {
                    let exp_code = if pct.is_nan() {
                        LT_ERR_INVALID_ARG
                    } else {
                        let _ = engine.set_stereo_separation(pct);
                        LT_OK
                    };
                    // SAFETY: Handles are live.
                    let sf = unsafe { lt_set_stereo_separation(mod_f, pct) };
                    // SAFETY: Handles are live.
                    let si = unsafe { lt_set_stereo_separation(mod_i, pct) };
                    // SAFETY: Handles are live.
                    let si2 = unsafe { lt_set_stereo_separation(mod_i2, pct) };
                    if sf != exp_code || si != exp_code || si2 != exp_code {
                        return Err(format!(
                            "{ctx}: lt_set_stereo_separation expected {exp_code}, got {sf}/{si}/{si2}"
                        ));
                    }
                }
                SeqOp::SetInterpolation(interp_c) => {
                    let exp_code = match interp_c {
                        LT_INTERP_NONE => {
                            engine.set_interpolation(InterpolationMode::None);
                            LT_OK
                        }
                        LT_INTERP_LINEAR => {
                            engine.set_interpolation(InterpolationMode::Linear);
                            LT_OK
                        }
                        LT_INTERP_CUBIC => {
                            engine.set_interpolation(InterpolationMode::Cubic);
                            LT_OK
                        }
                        _ => LT_ERR_INVALID_ARG,
                    };
                    // SAFETY: Handles are live.
                    let sf = unsafe { lt_set_interpolation(mod_f, interp_c) };
                    // SAFETY: Handles are live.
                    let si = unsafe { lt_set_interpolation(mod_i, interp_c) };
                    // SAFETY: Handles are live.
                    let si2 = unsafe { lt_set_interpolation(mod_i2, interp_c) };
                    if sf != exp_code || si != exp_code || si2 != exp_code {
                        return Err(format!(
                            "{ctx}: lt_set_interpolation expected {exp_code}, got {sf}/{si}/{si2}"
                        ));
                    }
                }
                SeqOp::SetGainDb(db) => {
                    let exp_code = if db.is_nan() {
                        LT_ERR_INVALID_ARG
                    } else {
                        let _ = engine.set_gain_db(db);
                        LT_OK
                    };
                    // SAFETY: Handles are live.
                    let sf = unsafe { lt_set_gain_db(mod_f, db) };
                    // SAFETY: Handles are live.
                    let si = unsafe { lt_set_gain_db(mod_i, db) };
                    // SAFETY: Handles are live.
                    let si2 = unsafe { lt_set_gain_db(mod_i2, db) };
                    if sf != exp_code || si != exp_code || si2 != exp_code {
                        return Err(format!(
                            "{ctx}: lt_set_gain_db expected {exp_code}, got {sf}/{si}/{si2}"
                        ));
                    }
                }
            }
            assert_position_matches(mod_f, &engine, &mut view, &format!("{ctx} (f32)"))?;
            assert_position_matches(mod_i, &engine, &mut view, &format!("{ctx} (i16)"))?;
        }
        Ok(())
    })();

    // SAFETY: Close all three handles before returning.
    unsafe {
        let _ = lt_close(mod_f);
        let _ = lt_close(mod_i);
        let _ = lt_close(mod_i2);
    }
    run
}

fn shrink_failing_sequence(
    bytes: &[u8],
    rate: u32,
    initial_mode: u32,
    initial_sep: f64,
    ops: &[SeqOp],
) -> (Vec<SeqOp>, String) {
    let mut best = ops.to_vec();
    let mut last_err = eval_sequence(bytes, rate, initial_mode, initial_sep, &best)
        .err()
        .unwrap_or_default();
    let mut changed = true;
    while changed && best.len() > 1 {
        changed = false;
        let mut idx = 0_usize;
        while idx < best.len() {
            let mut candidate = best.clone();
            candidate.remove(idx);
            if let Err(err) = eval_sequence(bytes, rate, initial_mode, initial_sep, &candidate) {
                best = candidate;
                last_err = err;
                changed = true;
            } else {
                idx = idx.saturating_add(1);
            }
        }
    }
    for idx in 0..best.len() {
        if let Some(SeqOp::Read(mut sz)) = best.get(idx).copied() {
            while sz > 1 {
                let half = sz / 2;
                let mut candidate = best.clone();
                if let Some(slot) = candidate.get_mut(idx) {
                    *slot = SeqOp::Read(half);
                }
                if let Err(err) = eval_sequence(bytes, rate, initial_mode, initial_sep, &candidate)
                {
                    best = candidate;
                    last_err = err;
                    sz = half;
                } else {
                    break;
                }
            }
        }
    }
    (best, last_err)
}

#[test]
#[expect(
    unsafe_code,
    reason = "Tests stateless metadata, probe, and module fact C exports against lighttracker-engine"
)]
fn metadata_probe_and_module_facts_match_engine() -> Result<(), String> {
    assert_eq!(lt_interface_version(), LT_INTERFACE_VERSION);
    assert_eq!(
        usize::try_from(lt_format_count()).unwrap_or(0),
        READ_FORMATS.len()
    );
    assert_eq!(
        usize::try_from(lt_extension_count()).unwrap_or(0),
        SUPPORTED_EXTENSIONS.len()
    );
    assert_eq!(
        usize::try_from(lt_media_type_count()).unwrap_or(0),
        SUPPORTED_MEDIA_TYPES.len()
    );
    assert_eq!(
        usize::try_from(lt_probe_settling_bytes()).unwrap_or(0),
        Recognition::SETTLING_BYTES
    );

    for (idx, desc) in READ_FORMATS.iter().enumerate() {
        let fmt_u32 = u32::try_from(idx).map_err(|_| String::from("fmt idx"))?;
        let short = read_c_string_strict(|b, l, o| {
            // SAFETY: Pointers come from `read_c_string_strict` stack buffers or NULL sizing queries.
            unsafe { lt_format_info(fmt_u32, LT_FMT_SHORT_NAME, b, l, o) }
        })?;
        assert_eq!(short, desc.short_name());
        let tracker = read_c_string_strict(|b, l, o| {
            // SAFETY: Pointers come from `read_c_string_strict`.
            unsafe { lt_format_info(fmt_u32, LT_FMT_TRACKER_NAME, b, l, o) }
        })?;
        assert_eq!(tracker, desc.tracker_name());
        let ext = read_c_string_strict(|b, l, o| {
            // SAFETY: Pointers come from `read_c_string_strict`.
            unsafe { lt_format_info(fmt_u32, LT_FMT_EXTENSION, b, l, o) }
        })?;
        assert_eq!(ext, desc.extension().strip_prefix('.').unwrap_or(""));

        let mut mt_count = u32::MAX;
        // SAFETY: Valid aligned stack slot.
        let rc = unsafe { lt_format_media_type_count(fmt_u32, &raw mut mt_count) };
        assert_eq!(rc, LT_OK);
        assert_eq!(
            usize::try_from(mt_count).unwrap_or(0),
            desc.media_types().len()
        );
        for (m_idx, &expected_mt) in desc.media_types().iter().enumerate() {
            let m_u32 = u32::try_from(m_idx).map_err(|_| String::from("mt idx"))?;
            let got_mt = read_c_string_strict(|b, l, o| {
                // SAFETY: Pointers come from `read_c_string_strict`.
                unsafe { lt_format_media_type(fmt_u32, m_u32, b, l, o) }
            })?;
            assert_eq!(got_mt, expected_mt);
        }
    }

    for (idx, &expected_ext) in SUPPORTED_EXTENSIONS.iter().enumerate() {
        let idx_u32 = u32::try_from(idx).map_err(|_| String::from("ext idx"))?;
        let got = read_c_string_strict(|b, l, o| {
            // SAFETY: Pointers come from `read_c_string_strict`.
            unsafe { lt_extension(idx_u32, b, l, o) }
        })?;
        assert_eq!(got, expected_ext);
    }

    for (idx, &expected_mt) in SUPPORTED_MEDIA_TYPES.iter().enumerate() {
        let idx_u32 = u32::try_from(idx).map_err(|_| String::from("mt idx"))?;
        let got = read_c_string_strict(|b, l, o| {
            // SAFETY: Pointers come from `read_c_string_strict`.
            unsafe { lt_media_type(idx_u32, b, l, o) }
        })?;
        assert_eq!(got, expected_mt);
    }

    let (mut mn, mut df, mut mx) = (f64::NAN, f64::NAN, f64::NAN);
    // SAFETY: Aligned stack doubles.
    let rc_bounds = unsafe { lt_stereo_separation_bounds(&raw mut mn, &raw mut df, &raw mut mx) };
    assert_eq!(rc_bounds, LT_OK);
    assert_eq!(mn.to_bits(), STEREO_SEPARATION_LEAST.to_bits());
    assert_eq!(df.to_bits(), STEREO_SEPARATION_NEUTRAL.to_bits());
    assert_eq!(mx.to_bits(), STEREO_SEPARATION_MOST.to_bits());
    // SAFETY: All optional NULLs are permitted.
    let rc_bounds_null = unsafe { lt_stereo_separation_bounds(null_mut(), null_mut(), null_mut()) };
    assert_eq!(rc_bounds_null, LT_OK);

    let (mut g_mn, mut g_df, mut g_mx) = (f64::NAN, f64::NAN, f64::NAN);
    // SAFETY: Aligned stack doubles.
    let rc_gbounds = unsafe { lt_gain_db_bounds(&raw mut g_mn, &raw mut g_df, &raw mut g_mx) };
    assert_eq!(rc_gbounds, LT_OK);
    assert_eq!(g_mn.to_bits(), GAIN_DB_LEAST.to_bits());
    assert_eq!(g_df.to_bits(), GAIN_DB_NEUTRAL.to_bits());
    assert_eq!(g_mx.to_bits(), GAIN_DB_MOST.to_bits());
    // SAFETY: All optional NULLs are permitted.
    let rc_gbounds_null = unsafe { lt_gain_db_bounds(null_mut(), null_mut(), null_mut()) };
    assert_eq!(rc_gbounds_null, LT_OK);

    assert_eq!(
        usize::try_from(lt_interpolation_count()).unwrap_or(0),
        INTERPOLATION_MODES.len()
    );
    assert_eq!(
        lt_interpolation_default(),
        u32::from(INTERPOLATION_DEFAULT.as_u8())
    );
    for (idx, &mode) in INTERPOLATION_MODES.iter().enumerate() {
        let mode_u32 = u32::try_from(idx).map_err(|_| String::from("interp idx"))?;
        let got_name = read_c_string_strict(|b, l, o| {
            // SAFETY: Pointers come from `read_c_string_strict`.
            unsafe { lt_interpolation_name(mode_u32, b, l, o) }
        })?;
        assert_eq!(got_name, mode.name());
    }

    let corpus = read_sorted_corpus()?;
    for (name, _, bytes) in &corpus {
        let song = Song::open(bytes).map_err(|e| format!("{name}: Song::open: {e}"))?;
        let exp_fmt = READ_FORMATS
            .iter()
            .position(|d| d.format() == song.module().format())
            .and_then(|i| u32::try_from(i).ok())
            .ok_or_else(|| format!("{name}: missing format index"))?;

        for cut in [0_usize, 1, 16, 48, 1_084, bytes.len()] {
            let take_len = cut.min(bytes.len());
            let prefix = bytes.get(..take_len).unwrap_or(&[]);
            for has_total in [0_u32, 1_u32] {
                let total_u64 = u64::try_from(bytes.len()).unwrap_or(0);
                let exp = recognize_module(prefix, (has_total != 0).then_some(total_u64));
                let mut res = i32::MIN;
                let mut fmt_out = u32::MAX;
                let ptr = if take_len == 0 {
                    null()
                } else {
                    prefix.as_ptr()
                };
                // SAFETY: `prefix` is readable for `take_len` bytes; output slots are aligned.
                let st = unsafe {
                    lt_probe(
                        ptr,
                        take_len,
                        total_u64,
                        has_total,
                        &raw mut res,
                        &raw mut fmt_out,
                    )
                };
                assert_eq!(st, LT_OK, "{name} cut={cut} has_total={has_total}");
                match exp {
                    Recognition::No => {
                        assert_eq!(res, LT_PROBE_NO);
                        assert_eq!(fmt_out, u32::MAX);
                    }
                    Recognition::More => {
                        assert_eq!(res, LT_PROBE_MORE);
                        assert_eq!(fmt_out, u32::MAX);
                    }
                    Recognition::Yes(_) => {
                        assert_eq!(res, LT_PROBE_YES);
                        assert_eq!(fmt_out, exp_fmt);
                    }
                }
            }
        }

        let mut res_over = i32::MIN;
        let over_total = u64::try_from(MODULE_MAX_BYTES)
            .unwrap_or(0)
            .saturating_add(1);
        // SAFETY: Valid prefix and output slot.
        let rc_over = unsafe {
            lt_probe(
                bytes.as_ptr(),
                bytes.len().min(64),
                over_total,
                1,
                &raw mut res_over,
                null_mut(),
            )
        };
        assert_eq!(rc_over, LT_OK);
        assert_eq!(res_over, LT_PROBE_NO);
        if bytes.len() >= 16 {
            let mut res_bad = 77_i32;
            // SAFETY: Valid prefix and output slot.
            let rc_bad =
                unsafe { lt_probe(bytes.as_ptr(), 16, 8, 1, &raw mut res_bad, null_mut()) };
            assert_eq!(rc_bad, LT_ERR_INVALID_ARG);
            assert_eq!(res_bad, 77);
        }

        let mut open_status = i32::MIN;
        let mut open_fmt = u32::MAX;
        // SAFETY: `bytes` is readable for `bytes.len()`.
        let handle = unsafe {
            lt_open(
                bytes.as_ptr(),
                bytes.len(),
                &raw mut open_status,
                &raw mut open_fmt,
            )
        };
        assert!(!handle.is_null(), "{name}: lt_open failed ({open_status})");
        assert_eq!(open_status, LT_OK);
        assert_eq!(open_fmt, exp_fmt);

        let mut got_fmt = u32::MAX;
        // SAFETY: Live handle and aligned slot.
        let rc_fmt = unsafe { lt_module_format(handle, &raw mut got_fmt) };
        assert_eq!(rc_fmt, LT_OK);
        assert_eq!(got_fmt, exp_fmt);

        let (mut ch, mut ord, mut pat, mut inst, mut warn) = (0_u32, 0_u32, 0_u32, 0_u32, 0_u32);
        // SAFETY: Live handle and aligned slots.
        let rc_counts = unsafe {
            lt_module_counts(
                handle,
                &raw mut ch,
                &raw mut ord,
                &raw mut pat,
                &raw mut inst,
                &raw mut warn,
            )
        };
        assert_eq!(rc_counts, LT_OK);
        assert_eq!(ch, u32::from(song.module().channels().get()));
        assert_eq!(
            usize::try_from(ord).unwrap_or(0),
            song.module().total_orders()
        );
        assert_eq!(
            usize::try_from(pat).unwrap_or(0),
            song.module().patterns().len()
        );
        let names = cell_instrument_names(&song);
        assert_eq!(usize::try_from(inst).unwrap_or(0), names.len());
        assert_eq!(usize::try_from(warn).unwrap_or(0), song.warnings().len());

        for o in 0..song.module().total_orders() {
            let o_u32 = u32::try_from(o).map_err(|_| String::from("ord u32"))?;
            let mut got_rows = u32::MAX;
            // SAFETY: Live handle and aligned slot.
            let rc_rows = unsafe { lt_module_order_rows(handle, o_u32, &raw mut got_rows) };
            assert_eq!(rc_rows, LT_OK);
            assert_eq!(got_rows, u32::from(rows_of(song.module(), o)));
        }

        let mut song_count = 0_u32;
        // SAFETY: Live handle and aligned slot.
        let rc_sc = unsafe { lt_module_song_count(handle, &raw mut song_count) };
        assert_eq!(rc_sc, LT_OK);
        assert_eq!(usize::try_from(song_count).unwrap_or(0), song.song_count());

        let mut msg_lines = u32::MAX;
        // SAFETY: Live handle and aligned slot.
        let rc_mlc = unsafe { lt_module_message_line_count(handle, &raw mut msg_lines) };
        assert_eq!(rc_mlc, LT_OK);
        let exp_msg = song.module().message().unwrap_or(&[]);
        assert_eq!(usize::try_from(msg_lines).unwrap_or(0), exp_msg.len());
        for (l_idx, exp_line) in exp_msg.iter().enumerate() {
            let l_u32 = u32::try_from(l_idx).map_err(|_| String::from("msg line u32"))?;
            let got_line = read_c_string_strict(|b, l, o| {
                // SAFETY: Live handle and validated buffers.
                unsafe { lt_module_message_line(handle, l_u32, b, l, o) }
            })?;
            assert_eq!(got_line, exp_line.as_ref());
        }

        let title = read_c_string_strict(|b, l, o| {
            // SAFETY: Live handle and validated buffers.
            unsafe { lt_module_title(handle, b, l, o) }
        })?;
        assert_eq!(title, song.module().title());
        let tracker = read_c_string_strict(|b, l, o| {
            // SAFETY: Live handle and validated buffers.
            unsafe { lt_module_tracker(handle, b, l, o) }
        })?;
        assert_eq!(tracker, song.module().tracker());

        for (i_idx, expected) in names.iter().enumerate() {
            let i_u32 = u32::try_from(i_idx).map_err(|_| String::from("inst u32"))?;
            let got_name = read_c_string_strict(|b, l, o| {
                // SAFETY: Live handle and validated buffers.
                unsafe { lt_module_instrument_name(handle, i_u32, b, l, o) }
            })?;
            assert_eq!(got_name, *expected);
        }

        let mut dummy_frames = 999_u64;
        // SAFETY: Live handle and aligned slot.
        let rc_zero_rate = unsafe { lt_measure_pass_frames(handle, 0, &raw mut dummy_frames) };
        assert_eq!(rc_zero_rate, LT_ERR_INVALID_RATE);
        assert_eq!(dummy_frames, 999);

        let mut pass_frames = 0_u64;
        // SAFETY: Live handle and aligned slot.
        let rc_pass = unsafe { lt_measure_pass_frames(handle, 48_000, &raw mut pass_frames) };
        assert_eq!(rc_pass, LT_OK);
        assert_eq!(pass_frames, song.measure_pass(48_000.0).frames());

        for s_idx in 0..song.song_count() {
            let s_u32 = u32::try_from(s_idx).map_err(|_| String::from("song u32"))?;
            let mut sub_frames = 0_u64;
            // SAFETY: Live handle and aligned slot.
            let rc_sub =
                unsafe { lt_measure_song_pass_frames(handle, s_u32, 48_000, &raw mut sub_frames) };
            assert_eq!(rc_sub, LT_OK);
            let exp_sub = song
                .measure_subsong_pass(s_idx, 48_000.0)
                .map_err(|e| format!("{name} subsong {s_idx}: {e}"))?;
            assert_eq!(sub_frames, exp_sub.frames());
        }

        // SAFETY: Close handle.
        let rc_close = unsafe { lt_close(handle) };
        assert_eq!(rc_close, LT_OK);
    }

    if let Some((_, _, first_bytes)) = corpus.first() {
        let mut truncated = first_bytes
            .get(..64.min(first_bytes.len()))
            .unwrap_or(&[])
            .to_vec();
        if let Some(xm) = corpus
            .iter()
            .find(|(_, _, b)| b.starts_with(b"Extended Module: ") && b.len() > 80)
        {
            truncated = xm.2.get(..70).unwrap_or(&[]).to_vec();
        }
        let mut st = i32::MIN;
        let mut fmt = u32::MAX;
        // SAFETY: `truncated` slice is readable.
        let h = unsafe {
            lt_open(
                truncated.as_ptr(),
                truncated.len(),
                &raw mut st,
                &raw mut fmt,
            )
        };
        if h.is_null() {
            assert_eq!(st, LT_ERR_REFUSED);
            assert_eq!(fmt, 0);
        } else {
            // SAFETY: Close if unexpectedly opened.
            unsafe {
                let _ = lt_close(h);
            }
            return Err(String::from("expected 70-byte truncated XM to be refused"));
        }

        let mut st_open = i32::MIN;
        // SAFETY: `first_bytes` is readable.
        let h_active = unsafe {
            lt_open(
                first_bytes.as_ptr(),
                first_bytes.len(),
                &raw mut st_open,
                null_mut(),
            )
        };
        assert!(!h_active.is_null());
        // SAFETY: Live handle.
        let rc_st = unsafe { lt_start(h_active, 48_000, LT_MODE_ONCE, 100.0) };
        assert_eq!(rc_st, LT_OK);
        let mut buf_a = vec![0.0_f32; 256];
        let mut got_a = 0_usize;
        // SAFETY: Live handle and valid buffer.
        let rc_a = unsafe { lt_read_f32(h_active, buf_a.as_mut_ptr(), 128, &raw mut got_a) };
        assert_eq!(rc_a, LT_OK);
        let mut pf_44k = 0_u64;
        // SAFETY: Measuring another rate in Started state must leave active playback intact.
        let rc_m = unsafe { lt_measure_pass_frames(h_active, 44_100, &raw mut pf_44k) };
        assert_eq!(rc_m, LT_OK);
        let mut buf_b = vec![0.0_f32; 256];
        let mut got_b = 0_usize;
        // SAFETY: Live handle and valid buffer.
        let rc_b = unsafe { lt_read_f32(h_active, buf_b.as_mut_ptr(), 128, &raw mut got_b) };
        assert_eq!(rc_b, LT_OK);
        let ref_song = Song::open(first_bytes).map_err(|e| format!("ref open: {e}"))?;
        let ref_pass = ref_song.measure_pass(48_000.0);
        let mut ref_eng = ref_song.engine(48_000.0, PlaybackMode::Pass, Some(&ref_pass));
        let (mut rl, mut rr) = (vec![0.0_f32; 256], vec![0.0_f32; 256]);
        ref_eng
            .render(&mut rl, &mut rr, 256, 0)
            .map_err(|e| format!("ref render: {e}"))?;
        for i in 0..got_b {
            assert_eq!(
                buf_b.get(i * 2).copied().unwrap_or(0.0).to_bits(),
                rl.get(128 + i).copied().unwrap_or(0.0).to_bits()
            );
            assert_eq!(
                buf_b.get(i * 2 + 1).copied().unwrap_or(0.0).to_bits(),
                rr.get(128 + i).copied().unwrap_or(0.0).to_bits()
            );
        }
        // SAFETY: Close handle.
        assert_eq!(unsafe { lt_close(h_active) }, LT_OK);
    }

    Ok(())
}

#[test]
#[expect(
    unsafe_code,
    reason = "Tests whole-song random-block f32 parity (0..=100,000 frames), EOF tail/zero, LOOP mode, and determinism"
)]
fn full_pass_random_block_parity_and_determinism_across_corpus_and_generated() -> Result<(), String>
{
    let corpus = read_sorted_corpus()?;
    let generated = read_generated_modules()?;
    assert!(
        generated.len() >= EXPECTED_GENERATED_MIN,
        "expected >= {EXPECTED_GENERATED_MIN} generated modules, found {}",
        generated.len()
    );

    let corpus_set: BTreeSet<&[u8]> = corpus.iter().map(|(_, _, b)| b.as_slice()).collect();
    let mut gen_set: BTreeSet<&[u8]> = BTreeSet::new();
    let mut per_format_counts = vec![0_usize; READ_FORMATS.len()];
    for (name, bytes) in &generated {
        assert!(
            gen_set.insert(bytes.as_slice()),
            "duplicate generated module bytes for {name}"
        );
        assert!(
            !corpus_set.contains(bytes.as_slice()),
            "generated module {name} overlaps target/corpus"
        );
        let song = Song::open(bytes).map_err(|e| format!("{name}: Song::open: {e}"))?;
        let fmt_idx = READ_FORMATS
            .iter()
            .position(|d| d.format() == song.module().format())
            .ok_or_else(|| format!("{name}: unknown format"))?;
        if let Some(slot) = per_format_counts.get_mut(fmt_idx) {
            *slot = slot.saturating_add(1);
        }
    }
    for (fmt_idx, desc) in READ_FORMATS.iter().enumerate() {
        let count = per_format_counts.get(fmt_idx).copied().unwrap_or(0);
        assert!(
            count >= EXPECTED_GENERATED_PER_FORMAT_MIN,
            "format {} has only {count} generated modules (expected >= {EXPECTED_GENERATED_PER_FORMAT_MIN})",
            desc.short_name()
        );
    }

    let boundary_sizes: [usize; 8] = [0, 1, 7, 128, 8_191, 8_192, 8_193, 100_000];

    let check_full_pass = |label: &str,
                           bytes: &[u8],
                           rate: u32,
                           rng: &mut SplitMix64,
                           f32_buf: &mut [f32],
                           ref_l: &mut [f32],
                           ref_r: &mut [f32]|
     -> Result<u64, String> {
        let song = Song::open(bytes).map_err(|e| format!("{label}: open: {e}"))?;
        let pass = song.measure_pass(f64::from(rate));
        let mut engine = song.engine(f64::from(rate), PlaybackMode::Pass, Some(&pass));
        let mut view = EngineView::empty(song.module().channels());

        let mut st = i32::MIN;
        // SAFETY: `bytes` slice is readable.
        let h = unsafe { lt_open(bytes.as_ptr(), bytes.len(), &raw mut st, null_mut()) };
        if h.is_null() {
            return Err(format!("{label}: lt_open returned NULL ({st})"));
        }
        let res = (|| -> Result<u64, String> {
            // SAFETY: Live handle.
            assert_eq!(unsafe { lt_start(h, rate, LT_MODE_ONCE, 100.0) }, LT_OK);
            let mut total_read = 0_u64;
            let mut step = 0_usize;
            loop {
                let ask = if step < boundary_sizes.len() {
                    boundary_sizes.get(step).copied().unwrap_or(128)
                } else {
                    rng.next_usize(100_001)
                };
                step = step.saturating_add(1);
                let tail_guard_end = ask.saturating_mul(2).saturating_add(4).min(f32_buf.len());
                if let Some(sub) = f32_buf.get_mut(..tail_guard_end) {
                    sub.fill(F32_SENTINEL);
                }
                let mut got = usize::MAX;
                let ptr = if ask == 0 {
                    null_mut()
                } else {
                    f32_buf.as_mut_ptr()
                };
                // SAFETY: `f32_buf` holds `100_000 * 2 + 4` floats.
                let rc = unsafe { lt_read_f32(h, ptr, ask, &raw mut got) };
                assert_eq!(rc, LT_OK, "{label} rate={rate} step={step}");

                if ask == 0 {
                    assert_eq!(got, 0);
                    assert_position_matches(h, &engine, &mut view, label)?;
                    continue;
                }

                let before_sf = engine.song_frame();
                engine
                    .render(ref_l, ref_r, ask, 0)
                    .map_err(|e| format!("{label}: ref render: {e}"))?;
                let exp_got = if engine.ended() {
                    usize::try_from(engine.song_frame().saturating_sub(before_sf))
                        .unwrap_or(ask)
                        .min(ask)
                } else {
                    ask
                };
                assert_eq!(got, exp_got, "{label} rate={rate} ask={ask}");
                for i in 0..got {
                    assert_eq!(
                        f32_buf.get(i * 2).copied().unwrap_or(f32::NAN).to_bits(),
                        ref_l.get(i).copied().unwrap_or(f32::NAN).to_bits(),
                        "{label} rate={rate} L frame {i}"
                    );
                    assert_eq!(
                        f32_buf
                            .get(i * 2 + 1)
                            .copied()
                            .unwrap_or(f32::NAN)
                            .to_bits(),
                        ref_r.get(i).copied().unwrap_or(f32::NAN).to_bits(),
                        "{label} rate={rate} R frame {i}"
                    );
                }
                if let Some(tail) = f32_buf.get(got * 2..tail_guard_end) {
                    assert!(
                        tail.iter().all(|&v| v.to_bits() == F32_SENTINEL.to_bits()),
                        "{label}: wrote past got * 2"
                    );
                }
                assert_position_matches(h, &engine, &mut view, label)?;
                total_read = total_read.saturating_add(u64::try_from(got).unwrap_or(0));
                if got == 0 || got < ask {
                    for _ in 0..2 {
                        let mut z_buf = [F32_SENTINEL; 16];
                        let mut z_got = usize::MAX;
                        // SAFETY: Live handle and valid buffer.
                        let z_rc = unsafe { lt_read_f32(h, z_buf.as_mut_ptr(), 8, &raw mut z_got) };
                        assert_eq!(z_rc, LT_OK);
                        assert_eq!(z_got, 0);
                        assert!(z_buf.iter().all(|&v| v.to_bits() == F32_SENTINEL.to_bits()));
                    }
                    break;
                }
            }
            assert_eq!(
                total_read,
                pass.frames(),
                "{label} rate={rate}: total frames read != pass.frames()"
            );
            Ok(total_read)
        })();
        // SAFETY: Close handle.
        assert_eq!(unsafe { lt_close(h) }, LT_OK);
        res
    };

    // Corpus first so longer tracks start early across workers without tail stragglers.
    let mut tasks: Vec<(&str, &[u8], u32)> = Vec::with_capacity(
        corpus
            .len()
            .saturating_add(generated.len())
            .saturating_mul(TEST_RATES.len()),
    );
    for (name, _, bytes) in &corpus {
        for rate in TEST_RATES {
            tasks.push((name.as_str(), bytes.as_slice(), rate));
        }
    }
    for (name, bytes) in &generated {
        for rate in TEST_RATES {
            tasks.push((name.as_str(), bytes.as_slice(), rate));
        }
    }
    let expected_passes = tasks.len();
    assert_eq!(
        expected_passes,
        EXPECTED_CORPUS_COUNT
            .saturating_add(generated.len())
            .saturating_mul(TEST_RATES.len())
    );

    let next_idx = AtomicUsize::new(0);
    let worker_count = thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4)
        .clamp(1, 8);
    let tasks_ref = tasks.as_slice();
    let check_ref = &check_full_pass;

    let completed_passes = thread::scope(|scope| -> Result<usize, String> {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let next_ref = &next_idx;
            handles.push(scope.spawn(move || -> Result<usize, String> {
                let mut f32_buf = vec![0.0_f32; 100_000 * 2 + 4];
                let mut ref_l = vec![0.0_f32; 100_000];
                let mut ref_r = vec![0.0_f32; 100_000];
                let mut local_done = 0_usize;
                loop {
                    let task_id = next_ref.fetch_add(1, Ordering::Relaxed);
                    let Some(&(label, bytes, rate)) = tasks_ref.get(task_id) else {
                        break;
                    };
                    let task_u64 = u64::try_from(task_id).unwrap_or(0);
                    let seed = 0x0803_A1B2_C3D4_E5F6_u64
                        ^ task_u64.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                    let mut rng = SplitMix64::new(seed);
                    let _frames = check_ref(
                        label,
                        bytes,
                        rate,
                        &mut rng,
                        &mut f32_buf,
                        &mut ref_l,
                        &mut ref_r,
                    )?;
                    local_done = local_done.saturating_add(1);
                }
                Ok(local_done)
            }));
        }
        let mut total_done = 0_usize;
        for h in handles {
            let worker_done = h
                .join()
                .map_err(|_| String::from("full-pass worker thread panicked"))??;
            total_done = total_done.saturating_add(worker_done);
        }
        Ok(total_done)
    })?;
    assert_eq!(completed_passes, expected_passes);

    for (name, _, bytes) in corpus.iter().take(16) {
        let mut st = i32::MIN;
        // SAFETY: `bytes` is readable.
        let h1 = unsafe { lt_open(bytes.as_ptr(), bytes.len(), &raw mut st, null_mut()) };
        // SAFETY: `bytes` is readable.
        let h2 = unsafe { lt_open(bytes.as_ptr(), bytes.len(), &raw mut st, null_mut()) };
        assert!(!h1.is_null() && !h2.is_null(), "{name}: open failed");
        // SAFETY: Live handles.
        assert_eq!(unsafe { lt_start(h1, 48_000, LT_MODE_LOOP, 100.0) }, LT_OK);
        // SAFETY: Live handles.
        assert_eq!(unsafe { lt_start(h2, 48_000, LT_MODE_LOOP, 100.0) }, LT_OK);
        let mut f_a = vec![0.0_f32; 16_386 * 2];
        let mut f_b = vec![0.0_f32; 16_386 * 2];
        for &ask in &[1_usize, 8_191, 8_192, 8_193, 16_386] {
            let mut g1 = 0_usize;
            let mut g2 = 0_usize;
            // SAFETY: Buffers hold `16_386 * 2` floats.
            let r1 = unsafe { lt_read_f32(h1, f_a.as_mut_ptr(), ask, &raw mut g1) };
            // SAFETY: Buffers hold `16_386 * 2` floats.
            let r2 = unsafe { lt_read_f32(h2, f_b.as_mut_ptr(), ask, &raw mut g2) };
            assert_eq!(r1, LT_OK);
            assert_eq!(r2, LT_OK);
            assert_eq!(g1, ask, "{name}: LOOP read returned fewer than asked");
            assert_eq!(g2, ask);
            for idx in 0..ask.saturating_mul(2) {
                assert_eq!(
                    f_a.get(idx).copied().unwrap_or(0.0).to_bits(),
                    f_b.get(idx).copied().unwrap_or(0.0).to_bits(),
                    "{name}: f32 determinism mismatch at {idx}"
                );
            }
        }
        // SAFETY: Close handles.
        assert_eq!(unsafe { lt_close(h1) }, LT_OK);
        // SAFETY: Close handles.
        assert_eq!(unsafe { lt_close(h2) }, LT_OK);
    }

    Ok(())
}

#[test]
fn random_op_sequences_with_shrinker_for_f32_and_i16() -> Result<(), String> {
    let corpus = read_sorted_corpus()?;
    let generated = read_generated_modules()?;
    let walks = read_walk_modules()?;
    let mut rng = SplitMix64::new(0x0803_DEAD_BEEF_1234);
    let sep_choices: [f64; 9] = [
        0.0,
        33.3,
        50.0,
        100.0,
        160.0,
        200.0,
        -50.0,
        f64::INFINITY,
        f64::NAN,
    ];
    let block_choices: [usize; 9] = [0, 1, 7, 64, 128, 4_096, 8_191, 8_192, 8_193];

    let run_one = |label: &str,
                   bytes: &[u8],
                   rate: u32,
                   rng: &mut SplitMix64|
     -> Result<(), String> {
        let song = Song::open(bytes).map_err(|e| format!("{label}: open: {e}"))?;
        let pass = song.measure_pass(f64::from(rate));
        let orders_u32 = u32::try_from(song.module().total_orders()).unwrap_or(1);
        let channels_u32 = u32::from(song.module().channels().get());
        let initial_mode = if (rng.next_u64() & 1) == 0 {
            LT_MODE_ONCE
        } else {
            LT_MODE_LOOP
        };
        let initial_sep = match rng.next_usize(3) {
            0 => 33.3,
            1 => 100.0,
            _ => 160.0,
        };

        let interp_choices: [u32; 4] = [LT_INTERP_NONE, LT_INTERP_LINEAR, LT_INTERP_CUBIC, 99];
        let gain_choices: [f64; 8] = [-40.0, -6.0, 0.0, 6.0, 20.0, -99.0, f64::INFINITY, f64::NAN];

        let mut ops = Vec::with_capacity(16);
        ops.push(SeqOp::Read(
            block_choices
                .get(rng.next_usize(block_choices.len()))
                .copied()
                .unwrap_or(128),
        ));
        let seek_target = if pass.frames() > 0 {
            rng.next_u64() % pass.frames().saturating_add(8_192)
        } else {
            0
        };
        ops.push(SeqOp::SeekFrame(seek_target));
        ops.push(SeqOp::Read(16_385));
        let ord = u32::try_from(rng.next_usize(usize::try_from(orders_u32).unwrap_or(1) + 1))
            .unwrap_or(0);
        let row = u32::try_from(rng.next_usize(80)).unwrap_or(0);
        ops.push(SeqOp::SeekOrderRow(ord, row));
        ops.push(SeqOp::SetMuted(
            u32::try_from(rng.next_usize(usize::try_from(channels_u32).unwrap_or(1) + 1))
                .unwrap_or(0),
            1,
        ));
        ops.push(SeqOp::SetStereoSep(
            sep_choices
                .get(rng.next_usize(sep_choices.len()))
                .copied()
                .unwrap_or(100.0),
        ));
        ops.push(SeqOp::SetInterpolation(
            interp_choices
                .get(rng.next_usize(interp_choices.len()))
                .copied()
                .unwrap_or(LT_INTERP_LINEAR),
        ));
        ops.push(SeqOp::SetGainDb(
            gain_choices
                .get(rng.next_usize(gain_choices.len()))
                .copied()
                .unwrap_or(0.0),
        ));
        ops.push(SeqOp::Read(1 + rng.next_usize(2_048)));
        ops.push(SeqOp::SetMode(if initial_mode == LT_MODE_ONCE {
            LT_MODE_LOOP
        } else {
            LT_MODE_ONCE
        }));
        ops.push(SeqOp::SetMuted(0, 0));
        ops.push(SeqOp::SeekFrame(pass.frames().saturating_add(4_096)));
        ops.push(SeqOp::Read(257));
        ops.push(SeqOp::SetStereoSep(f64::NEG_INFINITY));
        ops.push(SeqOp::Read(0));
        ops.push(SeqOp::Read(8_193));

        if eval_sequence(bytes, rate, initial_mode, initial_sep, &ops).is_err() {
            let (minimal, err) =
                shrink_failing_sequence(bytes, rate, initial_mode, initial_sep, &ops);
            return Err(format!(
                "{label} rate={rate} FAILED; minimal shrunk sequence ({} ops): {minimal:?} -> {err}",
                minimal.len()
            ));
        }
        Ok(())
    };

    for (idx, (name, _, bytes)) in corpus.iter().enumerate() {
        let rate = TEST_RATES
            .get(idx % TEST_RATES.len())
            .copied()
            .unwrap_or(48_000);
        run_one(name, bytes, rate, &mut rng)?;
    }
    for (idx, (name, bytes)) in generated.iter().enumerate() {
        let rate = TEST_RATES
            .get(idx % TEST_RATES.len())
            .copied()
            .unwrap_or(48_000);
        run_one(name, bytes, rate, &mut rng)?;
    }
    for (idx, bytes) in walks.iter().take(240).enumerate() {
        let rate = TEST_RATES
            .get(idx % TEST_RATES.len())
            .copied()
            .unwrap_or(48_000);
        run_one(&format!("walk-seq-{idx}"), bytes, rate, &mut rng)?;
    }

    if let Some((name, _, bytes)) = corpus.first() {
        let ops = [
            SeqOp::Read(100_000),
            SeqOp::SeekFrame(12_345),
            SeqOp::Read(100_000),
        ];
        if eval_sequence(bytes, 48_000, LT_MODE_LOOP, 73.25, &ops).is_err() {
            let (minimal, err) = shrink_failing_sequence(bytes, 48_000, LT_MODE_LOOP, 73.25, &ops);
            return Err(format!("{name} 100k loop failed: {minimal:?} -> {err}"));
        }
    }

    Ok(())
}

fn locate_or_build_cli_bin() -> Result<PathBuf, String> {
    static CLI_BIN: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    CLI_BIN
        .get_or_init(|| {
            let root = repo_root();
            // `cargo test --workspace --profile program` builds target/program/lighttracker beside this test, while
            // the gate stages target/verify-bins only after its tests have run.
            for rel in [
                "target/program/lighttracker",
                "target/verify-bins/lighttracker",
            ] {
                let candidate = root.join(rel);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
            let tmp_target =
                std::env::temp_dir().join(format!("lt-c-api-cli-ref-{}", std::process::id()));
            let output = Command::new("cargo")
                .current_dir(&root)
                .args([
                    "build",
                    "--locked",
                    "--offline",
                    "-p",
                    "lighttracker-cli",
                    "--bin",
                    "lighttracker",
                    "--profile",
                    "program",
                    "--target-dir",
                ])
                .arg(&tmp_target)
                .output()
                .map_err(|e| format!("spawn cargo build lighttracker-cli: {e}"))?;
            if !output.status.success() {
                return Err(format!(
                    "cargo build lighttracker-cli failed:\n{}",
                    String::from_utf8_lossy(&output.stderr)
                ));
            }
            let bin = tmp_target.join("program/lighttracker");
            if !bin.is_file() {
                return Err(format!("missing built CLI binary at {}", bin.display()));
            }
            Ok(bin)
        })
        .clone()
}

fn cell_instrument_names(song: &Song) -> Vec<&str> {
    let module = song.module();
    module.impulse().and_then(Impulse::instruments).map_or_else(
        || module.instruments().iter().map(Instrument::name).collect(),
        |slots| {
            slots
                .iter()
                .map(|slot| {
                    slot.as_ref()
                        .map_or("", |instrument| &*instrument.parts().name)
                })
                .collect()
        },
    )
}

#[test]
#[expect(
    unsafe_code,
    reason = "Compares whole-song lt_read_i16 stream byte-for-byte against CLI lighttracker render WAV data chunk"
)]
fn whole_song_i16_matches_cli_render_wav_data_at_default_and_non_100_stereo_sep()
-> Result<(), String> {
    let cli_bin = locate_or_build_cli_bin()?;
    let corpus = read_sorted_corpus()?;

    let mut picked: [Option<&(String, PathBuf, Vec<u8>)>; READ_FORMATS.len()] =
        [None; READ_FORMATS.len()];
    for entry in &corpus {
        let song = Song::open(&entry.2).map_err(|e| format!("{}: {e}", entry.0))?;
        let Some(fmt_idx) = READ_FORMATS
            .iter()
            .position(|d| d.format() == song.module().format())
        else {
            continue;
        };
        if let Some(slot) = picked.get_mut(fmt_idx)
            && slot.is_none()
        {
            let frames = song.measure_pass(48_000.0).frames();
            if frames > 0 && frames <= 600_000 {
                *slot = Some(entry);
            }
        }
    }
    let selected: Vec<&(String, PathBuf, Vec<u8>)> = picked.into_iter().flatten().collect();
    assert_eq!(
        selected.len(),
        READ_FORMATS.len(),
        "expected 1 song per format"
    );

    let out_dir = std::env::temp_dir().join(format!("lt-c-wav-parity-{}", std::process::id()));
    fs::create_dir_all(&out_dir).map_err(|e| format!("create_dir_all: {e}"))?;

    let test_cases: [(u32, f64, &str); 4] = [
        (48_000, 100.0, "100"),
        (44_100, 33.3, "33.3"),
        (96_000, 160.0, "160"),
        (48_000, 0.0, "0"),
    ];
    let block_pattern: [usize; 7] = [1, 7, 128, 8_191, 8_192, 8_193, 100_000];
    let mut i16_buf = vec![0_i16; 100_000 * 2];

    let result = (|| -> Result<(), String> {
        for (song_idx, (name, path, bytes)) in selected.iter().enumerate() {
            for (case_idx, &(rate, sep, sep_arg)) in test_cases.iter().enumerate() {
                if song_idx > 1 && case_idx != 0 && case_idx != 1 {
                    continue;
                }
                let wav_path = out_dir.join(format!("s{song_idx}-c{case_idx}.wav"));
                let _ = fs::remove_file(&wav_path);
                let out = Command::new(&cli_bin)
                    .args([
                        "render",
                        "--rate",
                        &rate.to_string(),
                        "--stereo-separation",
                        sep_arg,
                        "--overwrite",
                        "--output",
                    ])
                    .arg(&wav_path)
                    .arg(path)
                    .output()
                    .map_err(|e| format!("spawn lighttracker render: {e}"))?;
                if !out.status.success() {
                    return Err(format!(
                        "CLI render failed for {name} rate={rate} sep={sep_arg}:\n{}",
                        String::from_utf8_lossy(&out.stderr)
                    ));
                }
                let wav_bytes = fs::read(&wav_path)
                    .map_err(|e| format!("read wav {}: {e}", wav_path.display()))?;
                if wav_bytes.len() < 44
                    || wav_bytes.get(..4) != Some(b"RIFF".as_slice())
                    || wav_bytes.get(36..40) != Some(b"data".as_slice())
                {
                    return Err(format!("{name}: invalid WAV header from CLI"));
                }
                let cli_pcm = wav_bytes
                    .get(44..)
                    .ok_or_else(|| String::from("missing WAV data slice"))?;

                let mut st = i32::MIN;
                // SAFETY: `bytes` is readable.
                let h = unsafe { lt_open(bytes.as_ptr(), bytes.len(), &raw mut st, null_mut()) };
                assert!(!h.is_null(), "{name}: lt_open failed ({st})");
                // SAFETY: Live handle.
                assert_eq!(unsafe { lt_start(h, rate, LT_MODE_ONCE, sep) }, LT_OK);

                let mut c_pcm = Vec::with_capacity(cli_pcm.len());
                let mut step = 0_usize;
                loop {
                    let ask = block_pattern
                        .get((step + song_idx) % block_pattern.len())
                        .copied()
                        .unwrap_or(8_192);
                    step = step.saturating_add(1);
                    let mut got = usize::MAX;
                    // SAFETY: `i16_buf` holds `100_000 * 2` samples.
                    let rc = unsafe { lt_read_i16(h, i16_buf.as_mut_ptr(), ask, &raw mut got) };
                    assert_eq!(rc, LT_OK);
                    if got == 0 {
                        break;
                    }
                    if let Some(samples) = i16_buf.get(..got.saturating_mul(2)) {
                        for &s in samples {
                            c_pcm.extend_from_slice(&s.to_le_bytes());
                        }
                    }
                }
                // SAFETY: Close handle.
                assert_eq!(unsafe { lt_close(h) }, LT_OK);

                if c_pcm != cli_pcm {
                    let first_diff = c_pcm.iter().zip(cli_pcm.iter()).position(|(a, b)| a != b);
                    return Err(format!(
                        "{name} rate={rate} sep={sep}: C API i16 PCM ({} bytes) != CLI WAV data ({} bytes), first diff at {first_diff:?}",
                        c_pcm.len(),
                        cli_pcm.len()
                    ));
                }
            }
        }
        Ok(())
    })();

    let _ = fs::remove_dir_all(&out_dir);
    result
}

#[test]
#[expect(
    unsafe_code,
    reason = "Tests v2 sub-songs, lt_start_song atomicity, interpolation, master gain, messages, and loop_count parity"
)]
fn v2_subsongs_messages_interpolation_gain_and_loops_parity() -> Result<(), String> {
    let corpus = read_sorted_corpus()?;

    let mut multi_song_checked = 0_usize;
    let mut message_modules_checked = 0_usize;
    let interp_pairs: [(u32, InterpolationMode); 3] = [
        (LT_INTERP_NONE, InterpolationMode::None),
        (LT_INTERP_LINEAR, InterpolationMode::Linear),
        (LT_INTERP_CUBIC, InterpolationMode::Cubic),
    ];

    for (name, _, bytes) in &corpus {
        let song = Song::open(bytes).map_err(|e| format!("{name}: open: {e}"))?;
        if song.module().message().is_some() {
            message_modules_checked = message_modules_checked.saturating_add(1);
        }
        if song.song_count() <= 1 {
            continue;
        }
        multi_song_checked = multi_song_checked.saturating_add(1);

        let mut st = i32::MIN;
        // SAFETY: `bytes` is readable for `bytes.len()`.
        let h = unsafe { lt_open(bytes.as_ptr(), bytes.len(), &raw mut st, null_mut()) };
        assert!(!h.is_null() && st == LT_OK, "{name}: lt_open failed ({st})");

        let mut sc = 0_u32;
        // SAFETY: Live handle and aligned slot.
        assert_eq!(unsafe { lt_module_song_count(h, &raw mut sc) }, LT_OK);
        assert_eq!(usize::try_from(sc).unwrap_or(0), song.song_count());

        // SAFETY: Live handle.
        let rc_bad_song =
            unsafe { lt_start_song(h, sc, 48_000, LT_MODE_ONCE, 100.0, LT_INTERP_LINEAR, 0.0) };
        assert_eq!(rc_bad_song, LT_ERR_OUT_OF_RANGE);
        // SAFETY: Live handle.
        let rc_bad_rate =
            unsafe { lt_start_song(h, 0, 0, LT_MODE_ONCE, 100.0, LT_INTERP_LINEAR, 0.0) };
        assert_eq!(rc_bad_rate, LT_ERR_INVALID_RATE);
        // SAFETY: Live handle.
        let rc_bad_mode = unsafe { lt_start_song(h, 0, 48_000, 99, 100.0, LT_INTERP_LINEAR, 0.0) };
        assert_eq!(rc_bad_mode, LT_ERR_INVALID_ARG);
        // SAFETY: Live handle.
        let rc_bad_interp = unsafe { lt_start_song(h, 0, 48_000, LT_MODE_ONCE, 100.0, 99, 0.0) };
        assert_eq!(rc_bad_interp, LT_ERR_INVALID_ARG);
        // SAFETY: Live handle.
        let rc_bad_sep =
            unsafe { lt_start_song(h, 0, 48_000, LT_MODE_ONCE, f64::NAN, LT_INTERP_LINEAR, 0.0) };
        assert_eq!(rc_bad_sep, LT_ERR_INVALID_ARG);
        // SAFETY: Live handle.
        let rc_bad_gain = unsafe {
            lt_start_song(
                h,
                0,
                48_000,
                LT_MODE_ONCE,
                100.0,
                LT_INTERP_LINEAR,
                f64::NAN,
            )
        };
        assert_eq!(rc_bad_gain, LT_ERR_INVALID_ARG);
        let mut dummy_got = 0_usize;
        // SAFETY: Handle must still be Opened after failed lt_start_song calls.
        let rc_unstarted = unsafe { lt_read_f32(h, null_mut(), 0, &raw mut dummy_got) };
        assert_eq!(rc_unstarted, LT_ERR_NOT_STARTED);

        let mut view = EngineView::empty(song.module().channels());
        for s_idx in 0..song.song_count() {
            let s_u32 = u32::try_from(s_idx).map_err(|_| String::from("song u32"))?;
            let pass = song
                .measure_subsong_pass(s_idx, 48_000.0)
                .map_err(|e| format!("{name} sub {s_idx}: {e}"))?;
            let (interp_c, interp_ref) = interp_pairs
                .get(s_idx % interp_pairs.len())
                .copied()
                .unwrap_or((LT_INTERP_LINEAR, InterpolationMode::Linear));
            let gain_db = if s_idx % 2 == 0 { -6.0 } else { 99.0 };

            // SAFETY: Live handle.
            let rc_start =
                unsafe { lt_start_song(h, s_u32, 48_000, LT_MODE_LOOP, 75.0, interp_c, gain_db) };
            assert_eq!(rc_start, LT_OK);

            let mut ref_eng = song
                .engine_for_subsong(s_idx, 48_000.0, PlaybackMode::Loop, Some(&pass))
                .map_err(|e| format!("{name} ref sub {s_idx}: {e}"))?;
            ref_eng
                .set_stereo_separation(75.0)
                .map_err(|e| format!("ref sep: {e}"))?;
            ref_eng.set_interpolation(interp_ref);
            ref_eng
                .set_gain_db(gain_db)
                .map_err(|e| format!("ref gain: {e}"))?;

            // SAFETY: Live handle.
            let rc_s_bad_song =
                unsafe { lt_start_song(h, sc, 48_000, LT_MODE_ONCE, 100.0, LT_INTERP_LINEAR, 0.0) };
            assert_eq!(rc_s_bad_song, LT_ERR_OUT_OF_RANGE);
            // SAFETY: Live handle.
            let rc_s_bad_interp =
                unsafe { lt_start_song(h, 0, 48_000, LT_MODE_ONCE, 100.0, 99, 0.0) };
            assert_eq!(rc_s_bad_interp, LT_ERR_INVALID_ARG);
            // SAFETY: Live handle.
            let rc_s_bad_gain = unsafe {
                lt_start_song(
                    h,
                    0,
                    48_000,
                    LT_MODE_ONCE,
                    100.0,
                    LT_INTERP_LINEAR,
                    f64::NAN,
                )
            };
            assert_eq!(rc_s_bad_gain, LT_ERR_INVALID_ARG);

            let total_frames = usize::try_from(pass.frames().saturating_mul(2).saturating_add(512))
                .unwrap_or(8_192)
                .min(200_000);
            let mut c_buf = vec![0.0_f32; total_frames.saturating_mul(2)];
            let mut rl = vec![0.0_f32; total_frames];
            let mut rr = vec![0.0_f32; total_frames];
            let mut got = 0_usize;
            // SAFETY: `c_buf` holds `total_frames * 2` floats.
            let rc_read = unsafe { lt_read_f32(h, c_buf.as_mut_ptr(), total_frames, &raw mut got) };
            assert_eq!(rc_read, LT_OK);
            assert_eq!(got, total_frames);
            ref_eng
                .render(&mut rl, &mut rr, total_frames, 0)
                .map_err(|e| format!("ref render: {e}"))?;
            for idx in 0..total_frames {
                assert_eq!(
                    c_buf.get(idx * 2).copied().unwrap_or(f32::NAN).to_bits(),
                    rl.get(idx).copied().unwrap_or(f32::NAN).to_bits()
                );
                assert_eq!(
                    c_buf
                        .get(idx * 2 + 1)
                        .copied()
                        .unwrap_or(f32::NAN)
                        .to_bits(),
                    rr.get(idx).copied().unwrap_or(f32::NAN).to_bits()
                );
            }
            assert_position_matches(h, &ref_eng, &mut view, &format!("{name} sub {s_idx} loops"))?;
            if pass.frames().saturating_mul(2) < u64::try_from(total_frames).unwrap_or(0) {
                assert!(
                    view.loop_count >= 2,
                    "{name} sub {s_idx}: expected loop_count >= 2"
                );
            }

            ref_eng.seek_frame(0.0);
            // SAFETY: Live handle.
            assert_eq!(unsafe { lt_seek_frame(h, 0) }, LT_OK);
            assert_position_matches(h, &ref_eng, &mut view, &format!("{name} sub {s_idx} reset"))?;
            assert_eq!(view.loop_count, 0);
        }

        // SAFETY: Close handle.
        assert_eq!(unsafe { lt_close(h) }, LT_OK);
    }

    assert!(
        multi_song_checked >= 1,
        "expected at least one multi-song module in corpus"
    );
    assert!(
        message_modules_checked >= 1,
        "expected at least one message-bearing module in corpus"
    );
    Ok(())
}
