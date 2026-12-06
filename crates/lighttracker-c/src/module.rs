use core::ffi::c_char;
use core::ptr::null_mut;

use lighttracker_engine::{
    Impulse, ImpulseInstrument, Instrument, MODULE_MAX_BYTES, Module, ModuleError, Song, rows_of,
};

use crate::boundary::{self, Utf8Out};
use crate::catch;
#[cfg(feature = "test-fault")]
use crate::codes::TEST_FAULT_SENTINEL;
use crate::codes::{
    LT_ERR_NULL, LT_ERR_OUT_OF_RANGE, LT_ERR_REFUSED, LT_ERR_TOO_LARGE, LT_ERR_UNKNOWN_FORMAT,
    LT_OK, LT_PLAY_AS_TRACKER, format_index_of, play_as_from_c, u32_to_usize, usize_to_u32,
};
use crate::handle::lt_module;
#[cfg(feature = "test-fault")]
use crate::handle::trigger_test_fault;

fn cell_instruments(module: &Module) -> CellInstruments<'_> {
    module.impulse().and_then(Impulse::instruments).map_or(
        CellInstruments::Module(module.instruments()),
        CellInstruments::Impulse,
    )
}

enum CellInstruments<'a> {
    Module(&'a [Instrument]),
    Impulse(&'a [Option<ImpulseInstrument>]),
}

impl<'a> CellInstruments<'a> {
    const fn len(&self) -> usize {
        match self {
            Self::Module(instruments) => instruments.len(),
            Self::Impulse(slots) => slots.len(),
        }
    }

    fn name(&self, index: usize) -> Option<&'a str> {
        match self {
            Self::Module(instruments) => instruments.get(index).map(Instrument::name),
            Self::Impulse(slots) => slots.get(index).map(|slot| {
                slot.as_ref()
                    .map_or("", |instrument| &instrument.parts().name)
            }),
        }
    }
}

#[expect(
    unsafe_code,
    reason = "Validates caller byte slice and writes optional format slot through OutSlot inside catch::call_open"
)]
unsafe fn open_module_body(
    data: *const u8,
    data_len: usize,
    play_as: u32,
    out_format_index: *mut u32,
) -> (*mut lt_module, i32) {
    let fmt_slot = match boundary::validate_optional_out(out_format_index) {
        Ok(slot) => slot,
        Err(code) => return (null_mut(), code),
    };
    if data.is_null() && data_len > 0 {
        return (null_mut(), LT_ERR_NULL);
    }
    let mode = match play_as_from_c(play_as) {
        Ok(mode) => mode,
        Err(code) => return (null_mut(), code),
    };
    if data_len > MODULE_MAX_BYTES {
        return (null_mut(), LT_ERR_TOO_LARGE);
    }
    if data_len == 0 {
        return (null_mut(), LT_ERR_UNKNOWN_FORMAT);
    }
    let opened = {
        // SAFETY: `data` is non-null and `1 <= data_len <= MODULE_MAX_BYTES <= isize::MAX`; caller guarantees readable bytes.
        let bytes = match unsafe { boundary::input_bytes(data, data_len) } {
            Ok(slice) => slice,
            Err(code) => return (null_mut(), code),
        };
        Song::open_with(bytes, mode)
    };
    match opened {
        Ok(song) => {
            let idx = format_index_of(song.module().format());
            if let Some(slot) = fmt_slot {
                // SAFETY: `fmt_slot` was validated non-null and aligned; input slice borrow ended above.
                unsafe { slot.write(idx) };
            }
            let raw = boundary::into_raw_handle(Box::new(lt_module::new(song)));
            (raw, LT_OK)
        }
        Err(ModuleError::UnknownFormat) => (null_mut(), LT_ERR_UNKNOWN_FORMAT),
        Err(ModuleError::TooLarge { .. }) => (null_mut(), LT_ERR_TOO_LARGE),
        Err(ModuleError::Refused(refusal)) => {
            if let Some(slot) = fmt_slot {
                // SAFETY: `fmt_slot` was validated non-null and aligned; input slice borrow ended above.
                unsafe { slot.write(format_index_of(refusal.format())) };
            }
            (null_mut(), LT_ERR_REFUSED)
        }
    }
}

/// Parses caller-owned `data[0..data_len]` into a new `Opened` handle under `LT_PLAY_AS_TRACKER` (`NULL` on failure;
/// `data` not retained). `data == NULL` ok iff `data_len == 0` (-> `LT_ERR_UNKNOWN_FORMAT`);
/// `data == NULL && data_len > 0` -> `LT_ERR_NULL` (checked before length); `data_len > 67,108,864` (64 MiB engine
/// limit, incl. `> PTRDIFF_MAX`) -> `LT_ERR_TOO_LARGE`. Optional `out_status` gets `LT_OK`/`LT_ERR_*` (including
/// `LT_ERR_PANIC` on a caught unwind, returning `NULL`; if `out_status` itself is misaligned, returns `NULL` without
/// writing it); optional `out_format_index` written on `LT_OK` and `LT_ERR_REFUSED`. Not RT-safe.
///
/// # Safety
/// When `data` is non-null and `data_len > 0` (up to the engine limit), `data[0..data_len]` must be valid readable
/// initialized memory for this call. Non-null `out_status` and `out_format_index` must point to valid writable
/// aligned storage for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export delegates to catch::call_open around validated open_module_body"
)]
pub unsafe extern "C" fn lt_open(
    data: *const u8,
    data_len: usize,
    out_status: *mut i32,
    out_format_index: *mut u32,
) -> *mut lt_module {
    // SAFETY: Caller guarantees `out_status`, `data`, and `out_format_index` satisfy `lt_open` preconditions.
    unsafe {
        catch::call_open(out_status, || {
            open_module_body(data, data_len, LT_PLAY_AS_TRACKER, out_format_index)
        })
    }
}

/// Parses caller-owned `data[0..data_len]` into a new `Opened` handle under compatibility mode `play_as`
/// (`LT_PLAY_AS_TRACKER` or `LT_PLAY_AS_OPENMPT`; unknown `play_as` -> `LT_ERR_INVALID_ARG`). Same buffer, status,
/// and format-index contract as `lt_open`. Not RT-safe.
///
/// # Safety
/// When `data` is non-null and `data_len > 0` (up to the engine limit), `data[0..data_len]` must be valid readable
/// initialized memory for this call. Non-null `out_status` and `out_format_index` must point to valid writable
/// aligned storage for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export delegates to catch::call_open around validated open_module_body"
)]
pub unsafe extern "C" fn lt_open_with(
    data: *const u8,
    data_len: usize,
    play_as: u32,
    out_status: *mut i32,
    out_format_index: *mut u32,
) -> *mut lt_module {
    // SAFETY: Caller guarantees `out_status`, `data`, and `out_format_index` satisfy `lt_open_with` preconditions.
    unsafe {
        catch::call_open(out_status, || {
            open_module_body(data, data_len, play_as, out_format_index)
        })
    }
}

/// Closes handle in `Opened`, `Started`, or `Faulted` state (`NULL` -> `LT_OK` no-op; misaligned -> `LT_ERR_ALIGN`
/// without freeing). Handle is invalid after return on any non-alignment outcome. Not RT-safe.
///
/// # Safety
/// `mod` must be `NULL` or an unclosed pointer previously returned by `lt_open` with exclusive ownership transferred
/// to this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export reclaims handle through catch::call_close"
)]
pub unsafe extern "C" fn lt_close(r#mod: *mut lt_module) -> i32 {
    // SAFETY: Caller transfers exclusive ownership of `mod` (or passes `NULL`).
    unsafe { catch::call_close(r#mod) }
}

/// Writes format index in engine order (`Opened`/`Started`; `out_format_index` required). RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; `out_format_index` must point to
/// valid writable aligned `uint32_t` storage when non-null.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows handle and writes output slot through OutSlot::write"
)]
pub unsafe extern "C" fn lt_module_format(
    r#mod: *mut lt_module,
    out_format_index: *mut u32,
) -> i32 {
    let body = |handle: &mut lt_module| {
        let slot = boundary::validate_required_out(out_format_index)?;
        // SAFETY: `slot` was validated non-null and aligned; caller guarantees writable `uint32_t` storage.
        unsafe { slot.write(format_index_of(handle.module().format())) };
        Ok(LT_OK)
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Writes channel (`<= 64`), unified playable order (`0..orders` across all songs in the file), pattern, instrument
/// (sample-only formats expose their samples as instruments; an Impulse Tracker file in instrument mode its instrument
/// slots, an empty slot among them), and parse-warning counts (`Opened`/`Started`; each `out_*` optional). RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; every non-null `out_*` pointer must point
/// to valid writable aligned `uint32_t` storage for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows handle and writes validated optional OutSlots"
)]
pub unsafe extern "C" fn lt_module_counts(
    r#mod: *mut lt_module,
    out_channels: *mut u32,
    out_orders: *mut u32,
    out_patterns: *mut u32,
    out_instruments: *mut u32,
    out_warnings: *mut u32,
) -> i32 {
    let body = |handle: &mut lt_module| {
        let ch_slot = boundary::validate_optional_out(out_channels)?;
        let ord_slot = boundary::validate_optional_out(out_orders)?;
        let pat_slot = boundary::validate_optional_out(out_patterns)?;
        let inst_slot = boundary::validate_optional_out(out_instruments)?;
        let warn_slot = boundary::validate_optional_out(out_warnings)?;
        let module = handle.module();
        let channels = u32::from(module.channels().get());
        let orders = usize_to_u32(module.total_orders())?;
        let patterns = usize_to_u32(module.patterns().len())?;
        let instruments = usize_to_u32(cell_instruments(module).len())?;
        let warnings = usize_to_u32(handle.warnings_len())?;
        if let Some(slot) = ch_slot {
            // SAFETY: `out_channels` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(channels) };
        }
        if let Some(slot) = ord_slot {
            // SAFETY: `out_orders` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(orders) };
        }
        if let Some(slot) = pat_slot {
            // SAFETY: `out_patterns` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(patterns) };
        }
        if let Some(slot) = inst_slot {
            // SAFETY: `out_instruments` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(instruments) };
        }
        if let Some(slot) = warn_slot {
            // SAFETY: `out_warnings` was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(warnings) };
        }
        Ok(LT_OK)
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Writes row count of unified `order` (`0..orders` from `lt_module_counts`; `Opened`/`Started`; `out_rows` required;
/// always `>= 1`). RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; `out_rows` must point to valid
/// writable aligned `uint32_t` storage when non-null.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows handle and writes output slot through OutSlot::write"
)]
pub unsafe extern "C" fn lt_module_order_rows(
    r#mod: *mut lt_module,
    order: u32,
    out_rows: *mut u32,
) -> i32 {
    let body = |handle: &mut lt_module| {
        let slot = boundary::validate_required_out(out_rows)?;
        #[cfg(feature = "test-fault")]
        if order == TEST_FAULT_SENTINEL {
            trigger_test_fault();
        }
        let ord_idx = u32_to_usize(order)?;
        let module = handle.module();
        if ord_idx >= module.total_orders() {
            return Err(LT_ERR_OUT_OF_RANGE);
        }
        let rows = u32::from(rows_of(module, ord_idx));
        // SAFETY: `slot` was validated non-null and aligned; caller guarantees writable `uint32_t` storage.
        unsafe { slot.write(rows) };
        Ok(LT_OK)
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Copies module title (`Opened`/`Started`) via UTF-8 copy rules. RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; `out_len` and non-null `buf[0..buf_len]`
/// must be valid writable memory for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows handle and writes caller UTF-8 output through boundary::Utf8Out"
)]
pub unsafe extern "C" fn lt_module_title(
    r#mod: *mut lt_module,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> i32 {
    let body = |handle: &mut lt_module| {
        let utf8 = Utf8Out::new(buf, buf_len, out_len)?;
        // SAFETY: Caller guarantees valid writable UTF-8 output buffer and aligned `out_len` slot.
        Ok(unsafe { utf8.write_str(handle.module().title()) })
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Copies saved-by tracker name (`Opened`/`Started`) via UTF-8 copy rules. RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; `out_len` and non-null `buf[0..buf_len]`
/// must be valid writable memory for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows handle and writes caller UTF-8 output through boundary::Utf8Out"
)]
pub unsafe extern "C" fn lt_module_tracker(
    r#mod: *mut lt_module,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> i32 {
    let body = |handle: &mut lt_module| {
        let utf8 = Utf8Out::new(buf, buf_len, out_len)?;
        // SAFETY: Caller guarantees valid writable UTF-8 output buffer and aligned `out_len` slot.
        Ok(unsafe { utf8.write_str(handle.module().tracker()) })
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Copies 0-based instrument name (sample-only formats expose their samples as instruments; an Impulse Tracker file in
/// instrument mode its instrument slots, an empty slot named `""`; `Opened`/`Started`) via UTF-8 copy rules. RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; `out_len` and non-null `buf[0..buf_len]`
/// must be valid writable memory for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows handle and writes caller UTF-8 output through boundary::Utf8Out"
)]
pub unsafe extern "C" fn lt_module_instrument_name(
    r#mod: *mut lt_module,
    index: u32,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> i32 {
    let body = |handle: &mut lt_module| {
        let utf8 = Utf8Out::new(buf, buf_len, out_len)?;
        let idx = u32_to_usize(index)?;
        let name = cell_instruments(handle.module())
            .name(idx)
            .ok_or(LT_ERR_OUT_OF_RANGE)?;
        // SAFETY: Caller guarantees valid writable UTF-8 output buffer and aligned `out_len` slot.
        Ok(unsafe { utf8.write_str(name) })
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}

/// Measures one full pass of song 0 at `sample_rate` Hz into required `out_frames` (`Opened`/`Started`; `rate == 0`
/// -> `LT_ERR_INVALID_RATE`; leaves active playback state unchanged in `Started`; use `lt_measure_song_pass_frames`
/// for later songs). Timing-only walk skipping audio synthesis across the whole pass regardless of mode; stops when a
/// row repeats or at the 3,600-second pass cap (`>= 1` frame for valid modules). Frame-exact with pass 1 rendered by
/// `lt_read_f32`/`lt_read_i16`. Not RT-safe.
///
/// # Safety
/// `mod` must be a live unclosed handle with exclusive access for this call; `out_frames` must point to valid
/// writable aligned `uint64_t` storage when non-null.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export borrows handle and writes output slot through OutSlot::write"
)]
pub unsafe extern "C" fn lt_measure_pass_frames(
    r#mod: *mut lt_module,
    sample_rate: u32,
    out_frames: *mut u64,
) -> i32 {
    let body = |handle: &mut lt_module| {
        let slot = boundary::validate_required_out(out_frames)?;
        let frames = handle.measure_song_pass_frames(0, sample_rate)?;
        // SAFETY: `slot` was validated non-null and aligned; caller guarantees writable `uint64_t` storage.
        unsafe { slot.write(frames) };
        Ok(LT_OK)
    };
    // SAFETY: Caller guarantees exclusive access to live unclosed handle `mod`.
    unsafe { catch::call_handle(r#mod, body) }
}
