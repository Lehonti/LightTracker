use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_char;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicUsize, Ordering};
use std::alloc::System;
use std::fs;
use std::hint::black_box;
use std::io::Write;
use std::path::{Path, PathBuf};

use lighttracker_c::{
    LT_ERR_BUFFER_TOO_SMALL, LT_ERR_OUT_OF_RANGE, LT_FMT_SHORT_NAME, LT_INTERP_CUBIC,
    LT_INTERP_LINEAR, LT_INTERP_NONE, LT_MOD_FILTER_A500, LT_MOD_FILTER_A1200, LT_MOD_FILTER_OFF,
    LT_MODE_LOOP, LT_MODE_ONCE, LT_OK, LT_PLAY_AS_OPENMPT, LT_PLAY_AS_TRACKER, lt_close,
    lt_format_info, lt_gain_db_bounds, lt_interpolation_count, lt_interpolation_default,
    lt_interpolation_name, lt_measure_pass_frames, lt_mod_filter_count, lt_mod_filter_default,
    lt_mod_filter_name, lt_module_counts, lt_module_format, lt_module_message_line,
    lt_module_message_line_count, lt_module_song_count, lt_module_title, lt_open, lt_play_as_count,
    lt_play_as_default, lt_play_as_name, lt_position, lt_probe, lt_read_f32, lt_read_i16,
    lt_seek_frame, lt_seek_order_row, lt_set_gain_db, lt_set_interpolation, lt_set_mod_filter,
    lt_set_mode, lt_set_muted, lt_set_stereo_separation, lt_start, lt_stereo_separation_bounds,
};

const EXPECTED_CORPUS_COUNT: usize = 196;
const BLOCK_SIZES: [usize; 8] = [1, 7, 128, 4_096, 8_192, 8_193, 32_768, 100_000];
const MAX_BLOCK_FRAMES: usize = 100_000;

struct CountingAllocator;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static FREES: AtomicUsize = AtomicUsize::new(0);
static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static GLOBAL_ALLOC: CountingAllocator = CountingAllocator;

#[expect(
    unsafe_code,
    reason = "Zero-dependency test-only GlobalAlloc wrapper counting every heap allocation and free"
)]
// SAFETY: Delegates directly to `std::alloc::System` while recording atomic counters without allocating.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: Forwards caller layout preconditions directly to `System::alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: Forwards caller layout preconditions directly to `System::alloc_zeroed`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        FREES.fetch_add(1, Ordering::Relaxed);
        // SAFETY: Forwards caller deallocation preconditions directly to `System::dealloc`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        FREES.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(new_size, Ordering::Relaxed);
        // SAFETY: Forwards caller reallocation preconditions directly to `System::realloc`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct AllocSnapshot {
    allocs: usize,
    frees: usize,
    bytes: usize,
}

impl AllocSnapshot {
    fn now() -> Self {
        Self {
            allocs: ALLOCS.load(Ordering::SeqCst),
            frees: FREES.load(Ordering::SeqCst),
            bytes: ALLOC_BYTES.load(Ordering::SeqCst),
        }
    }

    const fn delta(self, earlier: Self) -> Self {
        Self {
            allocs: self.allocs.saturating_sub(earlier.allocs),
            frees: self.frees.saturating_sub(earlier.frees),
            bytes: self.bytes.saturating_sub(earlier.bytes),
        }
    }

    const fn add(&mut self, other: Self) {
        self.allocs = self.allocs.saturating_add(other.allocs);
        self.frees = self.frees.saturating_add(other.frees);
        self.bytes = self.bytes.saturating_add(other.bytes);
    }

    const fn is_zero(self) -> bool {
        self.allocs == 0 && self.frees == 0 && self.bytes == 0
    }
}

fn read_sorted_corpus() -> Result<Vec<(String, Vec<u8>)>, String> {
    let dir: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus");
    let entries = fs::read_dir(&dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    let mut names = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("entry: {e}"))?;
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
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let bytes = fs::read(dir.join(&name)).map_err(|e| format!("read {name}: {e}"))?;
        out.push((name, bytes));
    }
    if out.len() != EXPECTED_CORPUS_COUNT {
        return Err(format!(
            "expected {EXPECTED_CORPUS_COUNT} corpus entries, found {}",
            out.len()
        ));
    }
    Ok(out)
}

#[test]
#[expect(
    unsafe_code,
    reason = "Verifies zero heap allocations and zero frees across all RT-safe C API exports and 100,000-frame reads"
)]
fn read_and_controls_are_zero_alloc_across_corpus_with_positive_control() -> Result<(), String> {
    let corpus = read_sorted_corpus()?;
    let mut f32_buf = vec![0.0_f32; MAX_BLOCK_FRAMES * 2];
    let mut i16_buf = vec![0_i16; MAX_BLOCK_FRAMES * 2];
    let mut text_buf = [0_u8; 256];

    let mut total_window = AllocSnapshot::default();
    let mut total_100k_f32 = AllocSnapshot::default();
    let mut total_100k_i16 = AllocSnapshot::default();
    let mut total_ops = 0_usize;

    for (name, bytes) in &corpus {
        let mut open_st = i32::MIN;
        // SAFETY: `bytes` slice is valid for `lt_open`.
        let handle = unsafe { lt_open(bytes.as_ptr(), bytes.len(), &raw mut open_st, null_mut()) };
        if handle.is_null() {
            return Err(format!("{name}: lt_open failed ({open_st})"));
        }

        let mut pass_frames = 0_u64;
        let mut orders = 0_u32;
        let mut song_count = 0_u32;
        // SAFETY: Live handle and aligned slots.
        let m_rc = unsafe { lt_measure_pass_frames(handle, 48_000, &raw mut pass_frames) };
        // SAFETY: Live handle and aligned slot; warms lazy sub-song discovery cache before RT window.
        let sc_rc = unsafe { lt_module_song_count(handle, &raw mut song_count) };
        // SAFETY: Live handle and aligned slots.
        let c_rc = unsafe {
            lt_module_counts(
                handle,
                null_mut(),
                &raw mut orders,
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        // SAFETY: Live handle; `lt_start` performs the upfront scratch & timeline allocation.
        let s_rc = unsafe { lt_start(handle, 48_000, LT_MODE_ONCE, 100.0) };
        if m_rc != LT_OK || sc_rc != LT_OK || song_count == 0 || c_rc != LT_OK || s_rc != LT_OK {
            // SAFETY: Close handle on setup error.
            unsafe {
                let _ = lt_close(handle);
            }
            return Err(format!(
                "{name}: setup failed {m_rc}/{sc_rc}({song_count})/{c_rc}/{s_rc}"
            ));
        }

        let last_order = orders.saturating_sub(1);
        let half_frame = pass_frames / 2;
        let past_end = pass_frames.saturating_add(48_000);

        let mut got_frames = 0_usize;
        let mut pos_frame = 0_u64;
        let mut pos_ended = 0_u32;
        let mut pos_order = 0_u32;
        let mut pos_pat = 0_u32;
        let mut pos_row = 0_u32;
        let mut pos_speed = 0_u32;
        let mut pos_tempo = 0.0_f64;
        let mut pos_loops = 0_u64;
        let mut probe_res = 0_i32;
        let mut fmt_idx = 0_u32;
        let mut text_len = 0_usize;
        let mut sep_min = 0.0_f64;
        let mut gain_min = 0.0_f64;
        let mut song_count_rt = 0_u32;
        let mut msg_lines = 0_u32;

        let mut all_ok = true;
        let before = AllocSnapshot::now();

        // SAFETY: Valid buffers and aligned output slots.
        unsafe {
            all_ok &= lt_probe(
                bytes.as_ptr(),
                bytes.len().min(1_084),
                u64::try_from(bytes.len()).unwrap_or(0),
                1,
                &raw mut probe_res,
                &raw mut fmt_idx,
            ) == LT_OK;
            all_ok &= lt_format_info(
                0,
                LT_FMT_SHORT_NAME,
                text_buf.as_mut_ptr().cast::<c_char>(),
                text_buf.len(),
                &raw mut text_len,
            ) == LT_OK;
            all_ok &=
                lt_stereo_separation_bounds(&raw mut sep_min, null_mut(), null_mut()) == LT_OK;
            all_ok &= lt_gain_db_bounds(&raw mut gain_min, null_mut(), null_mut()) == LT_OK;
            all_ok &= lt_interpolation_count() == 3;
            all_ok &= lt_interpolation_default() == LT_INTERP_LINEAR;
            all_ok &= lt_interpolation_name(
                LT_INTERP_LINEAR,
                text_buf.as_mut_ptr().cast::<c_char>(),
                text_buf.len(),
                &raw mut text_len,
            ) == LT_OK;
            all_ok &= lt_mod_filter_count() == 3;
            all_ok &= lt_mod_filter_default() == LT_MOD_FILTER_OFF;
            all_ok &= lt_mod_filter_name(
                LT_MOD_FILTER_A500,
                text_buf.as_mut_ptr().cast::<c_char>(),
                text_buf.len(),
                &raw mut text_len,
            ) == LT_OK;
            all_ok &= lt_play_as_count() == 2;
            all_ok &= lt_play_as_default() == LT_PLAY_AS_TRACKER;
            all_ok &= lt_play_as_name(
                LT_PLAY_AS_OPENMPT,
                text_buf.as_mut_ptr().cast::<c_char>(),
                text_buf.len(),
                &raw mut text_len,
            ) == LT_OK;
            all_ok &= lt_module_format(handle, &raw mut fmt_idx) == LT_OK;
            all_ok &= lt_module_song_count(handle, &raw mut song_count_rt) == LT_OK
                && song_count_rt == song_count;
            all_ok &= lt_module_message_line_count(handle, &raw mut msg_lines) == LT_OK;
            let msg_rc = lt_module_message_line(
                handle,
                0,
                text_buf.as_mut_ptr().cast::<c_char>(),
                text_buf.len(),
                &raw mut text_len,
            );
            all_ok &= if msg_lines > 0 {
                msg_rc == LT_OK || msg_rc == LT_ERR_BUFFER_TOO_SMALL
            } else {
                msg_rc == LT_ERR_OUT_OF_RANGE
            };
            let title_rc = lt_module_title(
                handle,
                text_buf.as_mut_ptr().cast::<c_char>(),
                text_buf.len(),
                &raw mut text_len,
            );
            all_ok &= title_rc == LT_OK || title_rc == LT_ERR_BUFFER_TOO_SMALL;
        }
        total_ops = total_ops.saturating_add(15);

        for &blk in &BLOCK_SIZES {
            // SAFETY: `f32_buf` holds `MAX_BLOCK_FRAMES * 2` floats.
            let rc_f =
                unsafe { lt_read_f32(handle, f32_buf.as_mut_ptr(), blk, &raw mut got_frames) };
            all_ok &= rc_f == LT_OK;
            // SAFETY: Valid aligned output slots.
            let rc_p = unsafe {
                lt_position(
                    handle,
                    &raw mut pos_frame,
                    &raw mut pos_ended,
                    &raw mut pos_order,
                    &raw mut pos_pat,
                    &raw mut pos_row,
                    &raw mut pos_speed,
                    &raw mut pos_tempo,
                    &raw mut pos_loops,
                )
            };
            all_ok &= rc_p == LT_OK;
            total_ops = total_ops.saturating_add(2);
        }

        // SAFETY: Exercise seeks, mutes, mode switches, stereo separation, interpolation, gain, and Amiga output in
        // measured window, the reads after them through an Amiga 500's output.
        unsafe {
            all_ok &= lt_seek_frame(handle, half_frame) == LT_OK;
            all_ok &= lt_seek_frame(handle, past_end) == LT_OK;
            all_ok &= lt_seek_frame(handle, 0) == LT_OK;
            all_ok &= lt_seek_order_row(handle, last_order, 0) == LT_OK;
            all_ok &= lt_seek_order_row(handle, 0, 0) == LT_OK;
            all_ok &= lt_set_muted(handle, 0, 1) == LT_OK;
            all_ok &= lt_set_muted(handle, 0, 0) == LT_OK;
            all_ok &= lt_set_stereo_separation(handle, 33.3) == LT_OK;
            all_ok &= lt_set_stereo_separation(handle, 100.0) == LT_OK;
            all_ok &= lt_set_interpolation(handle, LT_INTERP_NONE) == LT_OK;
            all_ok &= lt_set_interpolation(handle, LT_INTERP_CUBIC) == LT_OK;
            all_ok &= lt_set_interpolation(handle, LT_INTERP_LINEAR) == LT_OK;
            all_ok &= lt_set_gain_db(handle, -6.0) == LT_OK;
            all_ok &= lt_set_gain_db(handle, 0.0) == LT_OK;
            all_ok &= lt_set_mod_filter(handle, LT_MOD_FILTER_A1200) == LT_OK;
            all_ok &= lt_set_mod_filter(handle, LT_MOD_FILTER_A500) == LT_OK;
            all_ok &= lt_set_mode(handle, LT_MODE_LOOP) == LT_OK;
        }
        total_ops = total_ops.saturating_add(17);

        let b100f = AllocSnapshot::now();
        // SAFETY: `f32_buf` holds `100_000 * 2` floats.
        let rc_100f = unsafe {
            lt_read_f32(
                handle,
                f32_buf.as_mut_ptr(),
                MAX_BLOCK_FRAMES,
                &raw mut got_frames,
            )
        };
        let d100f = AllocSnapshot::now().delta(b100f);
        all_ok &= rc_100f == LT_OK && got_frames == MAX_BLOCK_FRAMES;
        total_100k_f32.add(d100f);

        for &blk in &BLOCK_SIZES {
            let bi = AllocSnapshot::now();
            // SAFETY: `i16_buf` holds `MAX_BLOCK_FRAMES * 2` samples.
            let rc_i =
                unsafe { lt_read_i16(handle, i16_buf.as_mut_ptr(), blk, &raw mut got_frames) };
            let di = AllocSnapshot::now().delta(bi);
            all_ok &= rc_i == LT_OK && got_frames == blk;
            if blk == MAX_BLOCK_FRAMES {
                total_100k_i16.add(di);
            }
            total_ops = total_ops.saturating_add(1);
        }

        // SAFETY: Switch back to ONCE and query final position.
        unsafe {
            all_ok &= lt_set_mode(handle, LT_MODE_ONCE) == LT_OK;
            all_ok &= lt_position(
                handle,
                &raw mut pos_frame,
                &raw mut pos_ended,
                &raw mut pos_order,
                &raw mut pos_pat,
                &raw mut pos_row,
                &raw mut pos_speed,
                &raw mut pos_tempo,
                &raw mut pos_loops,
            ) == LT_OK;
        }
        total_ops = total_ops.saturating_add(3);

        let delta = AllocSnapshot::now().delta(before);
        total_window.add(delta);

        // SAFETY: Free handle outside measured window.
        let close_rc = unsafe { lt_close(handle) };
        if !all_ok || close_rc != LT_OK {
            return Err(format!("{name}: RT call returned error (close={close_rc})"));
        }
        if !delta.is_zero() {
            return Err(format!(
                "{name}: non-zero allocation in RT window: allocs={}, frees={}, bytes={}",
                delta.allocs, delta.frees, delta.bytes
            ));
        }
    }

    let pos_before = AllocSnapshot::now();
    {
        let mut probe_vec: Vec<u8> = Vec::with_capacity(256);
        probe_vec.push(black_box(42_u8));
        black_box(&probe_vec);
    }
    let pos_delta = AllocSnapshot::now().delta(pos_before);

    let mut err = std::io::stderr().lock();
    let _ = writeln!(
        err,
        "READ_ZERO_ALLOC corpus={} ops={} read100k_f32=({},{},{}) read100k_i16=({},{},{}) total=({},{},{}) pos_ctrl=({},{},{})",
        corpus.len(),
        total_ops,
        total_100k_f32.allocs,
        total_100k_f32.frees,
        total_100k_f32.bytes,
        total_100k_i16.allocs,
        total_100k_i16.frees,
        total_100k_i16.bytes,
        total_window.allocs,
        total_window.frees,
        total_window.bytes,
        pos_delta.allocs,
        pos_delta.frees,
        pos_delta.bytes
    );

    assert!(total_window.is_zero());
    assert!(total_100k_f32.is_zero());
    assert!(total_100k_i16.is_zero());
    assert!(
        pos_delta.allocs >= 1 && pos_delta.frees >= 1 && pos_delta.bytes >= 256,
        "positive control failed to detect heap allocation: {pos_delta:?}"
    );
    Ok(())
}
