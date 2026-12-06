use core::ffi::c_char;

use crate::boundary::{self, Utf8Out};
use crate::catch;
use crate::codes::{LT_ERR_OUT_OF_RANGE, LT_OK, interp_from_c, u32_to_usize, usize_to_u32};
use crate::handle::lt_module;

/// Writes the number of playable sub-songs (`>= 1`) into required `out_count` (`Opened`/`Started`). Lazily
/// discovered and cached on the handle on the first call (does not run during `lt_open`); leaves active playback
/// state unchanged in `Started`. Not RT-safe on first call; subsequent calls on the same handle return the cached
/// count without allocating.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; `out_count` must point to valid writable
/// aligned `uint32_t` storage when non-null.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows handle and writes validated output slot through OutSlot::write"
)]
pub unsafe extern "C" fn lt_module_song_count(r#mod: *mut lt_module, out_count: *mut u32) -> i32 {
    let body = |handle: &mut lt_module| {
        let slot = boundary::validate_required_out(out_count)?;
        let count = handle.song_count()?;
        // SAFETY: `slot` was validated non-null and aligned; caller guarantees writable `uint32_t` storage.
        unsafe { slot.write(count) };
        Ok(LT_OK)
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Measures one full pass of 0-based `song_index` at `sample_rate` Hz into required `out_frames` (`Opened`/`Started`;
/// `sample_rate == 0` -> `LT_ERR_INVALID_RATE`; `song_index >= song_count` -> `LT_ERR_OUT_OF_RANGE`; leaves active
/// playback state unchanged in `Started`). Timing-only walk skipping audio synthesis across the whole pass regardless
/// of mode; stops when a row repeats (or enters an earlier song's visited row) or at the 3,600-second pass cap
/// (`>= 1` frame for valid songs). Frame-exact with pass 1 rendered by `lt_read_f32`/`lt_read_i16`. Not RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; `out_frames` must point to valid writable
/// aligned `uint64_t` storage when non-null.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows handle and writes validated output slot through OutSlot::write"
)]
pub unsafe extern "C" fn lt_measure_song_pass_frames(
    r#mod: *mut lt_module,
    song_index: u32,
    sample_rate: u32,
    out_frames: *mut u64,
) -> i32 {
    let body = |handle: &mut lt_module| {
        let slot = boundary::validate_required_out(out_frames)?;
        let frames = handle.measure_song_pass_frames(song_index, sample_rate)?;
        // SAFETY: `slot` was validated non-null and aligned; caller guarantees writable `uint64_t` storage.
        unsafe { slot.write(frames) };
        Ok(LT_OK)
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Writes the number of module message lines into required `out_lines` (`Opened`/`Started`; `0` when the module
/// carries no message or only blank lines). RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; `out_lines` must point to valid writable
/// aligned `uint32_t` storage when non-null.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows handle and writes validated output slot through OutSlot::write"
)]
pub unsafe extern "C" fn lt_module_message_line_count(
    r#mod: *mut lt_module,
    out_lines: *mut u32,
) -> i32 {
    let body = |handle: &mut lt_module| {
        let slot = boundary::validate_required_out(out_lines)?;
        let raw_len = handle.module().message().map_or(0, <[Box<str>]>::len);
        let count = usize_to_u32(raw_len)?;
        // SAFETY: `slot` was validated non-null and aligned; caller guarantees writable `uint32_t` storage.
        unsafe { slot.write(count) };
        Ok(LT_OK)
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Copies 0-based module message line `line_index` (`Opened`/`Started`; `line_index >= line_count` ->
/// `LT_ERR_OUT_OF_RANGE`) via UTF-8 copy rules. RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; `out_len` and non-null `buf[0..buf_len]`
/// must be valid writable memory for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows handle and writes caller UTF-8 output through boundary::Utf8Out"
)]
pub unsafe extern "C" fn lt_module_message_line(
    r#mod: *mut lt_module,
    line_index: u32,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> i32 {
    let body = |handle: &mut lt_module| {
        let utf8 = Utf8Out::new(buf, buf_len, out_len)?;
        let idx = u32_to_usize(line_index)?;
        let line = handle
            .module()
            .message()
            .and_then(|lines| lines.get(idx))
            .ok_or(LT_ERR_OUT_OF_RANGE)?;
        // SAFETY: Caller guarantees valid writable UTF-8 output buffer and aligned `out_len` slot.
        Ok(unsafe { utf8.write_str(line) })
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Starts or restarts 0-based `song_index` at frame 0 (`Opened`/`Started`; moves `Opened` -> `Started` or restarts an
/// active `Started` handle, clearing channel mutes, resetting the 16-bit quantizer, and resetting `out_loops` to `0`).
/// Validates every argument before mutating handle state (`sample_rate == 0` -> `LT_ERR_INVALID_RATE`; unknown
/// `mode`/`interpolation` or `NaN` `stereo_separation`/`gain_db` -> `LT_ERR_INVALID_ARG`; `song_index >= song_count`
/// -> `LT_ERR_OUT_OF_RANGE`; out-of-range/infinite `stereo_separation` and `gain_db` are clamped to engine bounds;
/// failed calls keep prior state intact). Starts at `LT_MOD_FILTER_OFF` (`lt_set_mod_filter` chooses another). Allocates
/// fixed render scratch and pass timeline (subsequent reads perform no further allocations). Not RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows caller handle through catch::call_handle"
)]
pub unsafe extern "C" fn lt_start_song(
    r#mod: *mut lt_module,
    song_index: u32,
    sample_rate: u32,
    mode: u32,
    stereo_separation: f64,
    interpolation: u32,
    gain_db: f64,
) -> i32 {
    let body = |handle: &mut lt_module| {
        Ok(handle.start_song(
            song_index,
            sample_rate,
            mode,
            stereo_separation,
            interp_from_c(interpolation),
            gain_db,
        ))
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}
