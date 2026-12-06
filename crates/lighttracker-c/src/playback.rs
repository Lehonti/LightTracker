use core::mem::MaybeUninit;

use crate::boundary;
use crate::catch;
use crate::codes::LT_OK;
use crate::handle::lt_module;

type RenderPcmFn<T> = fn(&mut lt_module, &mut [MaybeUninit<T>], usize) -> Result<usize, i32>;

#[expect(
    unsafe_code,
    reason = "Validates caller audio buffer in a scoped borrow before writing out_frames via OutSlot"
)]
unsafe fn read_pcm<T: Copy + Default>(
    handle: &mut lt_module,
    out: *mut T,
    frames: usize,
    out_frames: *mut usize,
    render: RenderPcmFn<T>,
) -> Result<i32, i32> {
    let out_frames_slot = boundary::validate_required_out(out_frames)?;
    let written = {
        // SAFETY: Caller guarantees exclusive writable aligned `out[0..frames*2]` when `out` is non-null and `frames > 0`.
        let dst = unsafe { boundary::output_stereo_slice_mut(out, frames) }?;
        render(handle, dst, frames)?
    };
    // SAFETY: `out_frames_slot` was validated non-null and aligned; audio slice borrow ended above.
    unsafe { out_frames_slot.write(written) };
    #[cfg(feature = "test-overflow")]
    if written > 0 && !out.is_null() && handle.take_overflow_armed() {
        // SAFETY: Test-only negative control intentionally writes one frame past `out[..written*2]` to trap guard pages.
        unsafe { boundary::write_one_past_end(out, written.saturating_mul(2), T::default()) };
    }
    Ok(LT_OK)
}

/// Starts or restarts song 0 at frame 0 (clearing mutes and resetting loop count to 0) at `sample_rate` Hz (`0` ->
/// `LT_ERR_INVALID_RATE`), `mode` (`LT_MODE_ONCE`/`LT_MODE_LOOP`, else `LT_ERR_INVALID_ARG`), and `stereo_separation`
/// (percent; `NaN` -> `LT_ERR_INVALID_ARG`; out-of-range/inf clamped), with default `LT_INTERP_LINEAR` interpolation,
/// `0.0` dB master gain and `LT_MOD_FILTER_OFF` (use `lt_start_song` to choose a later sub-song, interpolation mode, or
/// initial gain, and `lt_set_mod_filter` to choose a MOD output filter).
/// Allocates fixed render scratch and resets the 16-bit quantizer (reads perform no further allocations); bad args
/// keep state. Not RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows caller handle through catch::call_handle"
)]
pub unsafe extern "C" fn lt_start(
    r#mod: *mut lt_module,
    sample_rate: u32,
    mode: u32,
    stereo_separation: f64,
) -> i32 {
    let body = |handle: &mut lt_module| Ok(handle.start(sample_rate, mode, stereo_separation));
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Sets playback mode (`Started`; unknown mode -> `LT_ERR_INVALID_ARG`). Switching `LT_MODE_LOOP` -> `LT_MODE_ONCE`
/// while `ended == 0` preserves playback position, audio state, pass-end tracking, and `out_loops`, ending cleanly at
/// the end of the current pass (`ended = 1`, final short tail if any then `*out_frames = 0`, `out_loops` unchanged).
/// To play `N` passes cleanly: start in `LT_MODE_LOOP`, poll `lt_position` and switch to `LT_MODE_ONCE` once
/// `out_loops == N - 1`, then read until `*out_frames == 0` (keeping `LT_MODE_LOOP` read chunks smaller than one pass
/// length so a single read cannot cross multiple wraps). Switching `LT_MODE_ONCE` -> `LT_MODE_LOOP` after
/// `ended == 1` does not clear `ended` (call `lt_seek_frame`, `lt_seek_order_row`, `lt_start`, or `lt_start_song` to
/// resume; reads in `LT_MODE_LOOP` while `ended == 1` write `frames` silent frames). RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows caller handle through catch::call_handle"
)]
pub unsafe extern "C" fn lt_set_mode(r#mod: *mut lt_module, mode: u32) -> i32 {
    let body = |handle: &mut lt_module| Ok(handle.set_mode(mode));
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Mutes (`muted != 0`) or unmutes (`muted == 0`) 0-based channel (`Started`). RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows caller handle through catch::call_handle"
)]
pub unsafe extern "C" fn lt_set_muted(r#mod: *mut lt_module, channel: u32, muted: u32) -> i32 {
    let body = |handle: &mut lt_module| Ok(handle.set_muted(channel, muted));
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Sets stereo separation percent (`Started`; `NaN` -> `LT_ERR_INVALID_ARG` unchanged; out-of-range/inf clamped).
/// RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows caller handle through catch::call_handle"
)]
pub unsafe extern "C" fn lt_set_stereo_separation(r#mod: *mut lt_module, percent: f64) -> i32 {
    let body = |handle: &mut lt_module| Ok(handle.set_stereo_separation(percent));
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Sets sample interpolation mode (`LT_INTERP_NONE`, `LT_INTERP_LINEAR`, or `LT_INTERP_CUBIC`; `Started`; unknown
/// mode -> `LT_ERR_INVALID_ARG` leaving the current mode unchanged; takes effect from the next rendered frame).
/// RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows caller handle through catch::call_handle"
)]
pub unsafe extern "C" fn lt_set_interpolation(r#mod: *mut lt_module, mode: u32) -> i32 {
    let body = |handle: &mut lt_module| Ok(handle.set_interpolation(mode));
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Sets the MOD output filter (`LT_MOD_FILTER_OFF`, `LT_MOD_FILTER_A500`, or `LT_MOD_FILTER_A1200`; `Started`; unknown model ->
/// `LT_ERR_INVALID_ARG` leaving the current one unchanged). It acts on a MOD song alone, from the next rendered frame,
/// on which its filters settle so the change makes no click; choosing the filter already chosen changes nothing. Kept
/// across seeks and mode changes; `lt_start` and `lt_start_song` begin at `LT_MOD_FILTER_OFF`. RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows caller handle through catch::call_handle"
)]
pub unsafe extern "C" fn lt_set_mod_filter(r#mod: *mut lt_module, model: u32) -> i32 {
    let body = |handle: &mut lt_module| Ok(handle.set_mod_filter(model));
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Sets master output gain in decibels (`Started`; `NaN` -> `LT_ERR_INVALID_ARG` leaving the current gain unchanged;
/// out-of-range and infinite values clamped into `lt_gain_db_bounds`; takes effect from the next rendered frame).
/// RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows caller handle through catch::call_handle"
)]
pub unsafe extern "C" fn lt_set_gain_db(r#mod: *mut lt_module, db: f64) -> i32 {
    let body = |handle: &mut lt_module| Ok(handle.set_gain_db(db));
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Reads up to `frames` interleaved stereo `(L, R)` IEEE-754 float pairs (soft-clipped finite samples in
/// `[-1.0, 1.0]`) into `out[0..frames*2]` (`Started`; align 4; `out == NULL` ok iff `frames == 0`; `out_frames`
/// required; `frames > PTRDIFF_MAX / (2 * sizeof(float))` -> `LT_ERR_OUT_OF_RANGE`). Writes `*out_frames` (`0` when
/// `frames == 0`, not EOF; when `frames > 0`: only the final block before EOF may return `0 < *out_frames < frames` in
/// `LT_MODE_ONCE`, followed by `0` at EOF; always `frames` in `LT_MODE_LOOP`) and only `*out_frames * 2` floats. Does
/// not advance the handle's 16-bit quantizer. RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; `out_frames` must point to valid
/// writable aligned `size_t` storage; when `out` is non-null and `frames > 0`, `out[0..frames*2]` must be valid
/// exclusive writable aligned `float` storage for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export validates caller audio buffer in a scoped borrow before writing out_frames via OutSlot"
)]
pub unsafe extern "C" fn lt_read_f32(
    r#mod: *mut lt_module,
    out: *mut f32,
    frames: usize,
    out_frames: *mut usize,
) -> i32 {
    let body = |handle: &mut lt_module| {
        // SAFETY: Caller guarantees aligned writable `out_frames` and exclusive writable aligned `out[0..frames*2]` when `out` is non-null and `frames > 0`.
        unsafe { read_pcm(handle, out, frames, out_frames, lt_module::read_f32) }
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Reads up to `frames` interleaved stereo `(L, R)` host-endian signed two's-complement 16-bit PCM pairs in
/// `[-32768, 32767]` via the handle's single TPDF-dithered quantizer (`Started`; align 2; `out == NULL` ok iff
/// `frames == 0`; `out_frames` required; `frames > PTRDIFF_MAX / (2 * sizeof(int16_t))` -> `LT_ERR_OUT_OF_RANGE`).
/// Quantizer is initialized once in `lt_start` or `lt_start_song` and preserved across reads and seeks; interleaving
/// with `lt_read_f32` is valid (`lt_read_f32` does not advance the quantizer). Same `*out_frames` rules as
/// `lt_read_f32` (only the final block before EOF may return `0 < *out_frames < frames` in `LT_MODE_ONCE`); writes
/// only `*out_frames * 2` samples. RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; `out_frames` must point to valid
/// writable aligned `size_t` storage; when `out` is non-null and `frames > 0`, `out[0..frames*2]` must be valid
/// exclusive writable aligned `int16_t` storage for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export validates caller audio buffer in a scoped borrow before writing out_frames via OutSlot"
)]
pub unsafe extern "C" fn lt_read_i16(
    r#mod: *mut lt_module,
    out: *mut i16,
    frames: usize,
    out_frames: *mut usize,
) -> i32 {
    let body = |handle: &mut lt_module| {
        // SAFETY: Caller guarantees aligned writable `out_frames` and exclusive writable aligned `out[0..frames*2]` when `out` is non-null and `frames > 0`.
        unsafe { read_pcm(handle, out, frames, out_frames, lt_module::read_i16) }
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Seeks to the tick boundary at or before `frame` in pass 1 (`Started`; restores from precomputed pass snapshots for
/// a bounded short walk rather than walking from frame 0; lands with the song's state there, a MOD's LED filter
/// included; preserves channel mutes, stereo separation, interpolation, gain, and MOD filter, its filters afresh;
/// resets `out_loops` to `0`; clears `ended` to `0` when seeking before pass end). At/past pass end: pass end with
/// `ended = 1` in `LT_MODE_ONCE`, or engine pass-wrap restart with `ended = 0` in `LT_MODE_LOOP`; returns `LT_OK`.
/// RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows caller handle through catch::call_handle"
)]
pub unsafe extern "C" fn lt_seek_frame(r#mod: *mut lt_module, frame: u64) -> i32 {
    let body = |handle: &mut lt_module| Ok(handle.seek_frame(frame));
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Seeks to unified `(order, row)` (`Started`; `order >= orders` from `lt_module_counts` or `row >= order_rows` ->
/// `LT_ERR_OUT_OF_RANGE`, unchanged). Preserves channel mutes, stereo separation, interpolation, gain, and MOD filter
/// (its filters afresh), and the song's state as it was (a MOD's LED filter included); resets `out_loops` to `0`;
/// sets `out_frame` to the pass-1 frame where `(order, row)` first plays (or `0` if outside pass 1 of the active
/// song). RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows caller handle through catch::call_handle"
)]
pub unsafe extern "C" fn lt_seek_order_row(r#mod: *mut lt_module, order: u32, row: u32) -> i32 {
    let body = |handle: &mut lt_module| Ok(handle.seek_order_row(order, row));
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Writes current pass frame (in `LT_MODE_LOOP`, clamped to pass 1 length and reset on pass wrap to the repeated
/// row's pass-1 frame on self-repeat or to `0` on a later-song reset), `ended` (`0`/`1`), unified `order`, `pattern`,
/// `row`, `speed` (ticks per row), `tempo` (BPM as `double`), and completed pass-end loop wraps `out_loops`
/// (`Started`; each `out_*` pointer optional, aligned if non-null). Immediately after `lt_start` or `lt_start_song`
/// reports `frame = 0`, `ended = 0`, `loops = 0`. Pass-end checks occur at tick boundaries inside
/// `lt_read_f32`/`lt_read_i16` when starting the tick after a pass's final frame (so reading the exact pass-1 frame
/// count leaves `ended == 0` / `out_loops == 0` until the next read crosses that tick boundary). `out_loops`
/// increments by `1` on each pass-end wrap in `LT_MODE_LOOP`, does not increment in `LT_MODE_ONCE` (remaining `0`
/// when started in `LT_MODE_ONCE`), is preserved across `lt_set_mode`, and resets to `0` on `lt_start`,
/// `lt_start_song`, `lt_seek_frame`, and `lt_seek_order_row`. RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; every non-null `out_*` pointer must point
/// to valid writable aligned storage for its target type for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows handle and writes validated optional OutSlots"
)]
pub unsafe extern "C" fn lt_position(
    r#mod: *mut lt_module,
    out_frame: *mut u64,
    out_ended: *mut u32,
    out_order: *mut u32,
    out_pattern: *mut u32,
    out_row: *mut u32,
    out_speed: *mut u32,
    out_tempo: *mut f64,
    out_loops: *mut u64,
) -> i32 {
    let body = |handle: &mut lt_module| {
        let frame_slot = boundary::validate_optional_out(out_frame)?;
        let ended_slot = boundary::validate_optional_out(out_ended)?;
        let order_slot = boundary::validate_optional_out(out_order)?;
        let pattern_slot = boundary::validate_optional_out(out_pattern)?;
        let row_slot = boundary::validate_optional_out(out_row)?;
        let speed_slot = boundary::validate_optional_out(out_speed)?;
        let tempo_slot = boundary::validate_optional_out(out_tempo)?;
        let loops_slot = boundary::validate_optional_out(out_loops)?;
        let pos = handle.position()?;
        if let Some(slot) = frame_slot {
            // SAFETY: `out_frame` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(pos.frame) };
        }
        if let Some(slot) = ended_slot {
            // SAFETY: `out_ended` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(pos.ended) };
        }
        if let Some(slot) = order_slot {
            // SAFETY: `out_order` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(pos.order) };
        }
        if let Some(slot) = pattern_slot {
            // SAFETY: `out_pattern` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(pos.pattern) };
        }
        if let Some(slot) = row_slot {
            // SAFETY: `out_row` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(pos.row) };
        }
        if let Some(slot) = speed_slot {
            // SAFETY: `out_speed` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(pos.speed) };
        }
        if let Some(slot) = tempo_slot {
            // SAFETY: `out_tempo` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(pos.tempo) };
        }
        if let Some(slot) = loops_slot {
            // SAFETY: `out_loops` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(pos.loops) };
        }
        Ok(LT_OK)
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}
