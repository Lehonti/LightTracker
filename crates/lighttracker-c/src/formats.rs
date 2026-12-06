use core::ffi::c_char;

use lighttracker_engine::{
    GAIN_DB_LEAST, GAIN_DB_MOST, GAIN_DB_NEUTRAL, INTERPOLATION_DEFAULT, INTERPOLATION_MODES,
    MOD_FILTER_DEFAULT, MOD_FILTERS, PLAY_AS, PLAY_AS_DEFAULT, Recognition,
    STEREO_SEPARATION_LEAST, STEREO_SEPARATION_MOST, STEREO_SEPARATION_NEUTRAL,
    SUPPORTED_EXTENSIONS, SUPPORTED_MEDIA_TYPES, recognize_module,
};

use crate::boundary::{self, Utf8Out};
use crate::catch;
use crate::codes::{
    ABI_FORMAT_ORDER, LT_ERR_INVALID_ARG, LT_ERR_OUT_OF_RANGE, LT_FMT_EXTENSION, LT_FMT_SHORT_NAME,
    LT_FMT_TRACKER_NAME, LT_INTERFACE_VERSION, LT_OK, LT_PROBE_MORE, LT_PROBE_NO, LT_PROBE_YES,
    format_descriptor_by_abi_index, format_index_of, u32_to_usize, usize_to_u32, usize_to_u64,
};

fn get_indexed<T>(table: &[T], index: u32) -> Result<&T, i32> {
    table.get(u32_to_usize(index)?).ok_or(LT_ERR_OUT_OF_RANGE)
}

/// Returns `LT_INTERFACE_VERSION`. RT-safe.
///
/// # Safety
/// Takes no pointers and has no caller preconditions.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export requires #[unsafe(no_mangle)] symbol attribute"
)]
pub extern "C" fn lt_interface_version() -> u32 {
    catch::call_u32(|| LT_INTERFACE_VERSION)
}

/// Returns count of readable formats in engine recognition order. RT-safe.
///
/// # Safety
/// Takes no pointers and has no caller preconditions.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export requires #[unsafe(no_mangle)] symbol attribute"
)]
pub extern "C" fn lt_format_count() -> u32 {
    catch::call_u32(|| usize_to_u32(ABI_FORMAT_ORDER.len()).unwrap_or(0))
}

/// Copies format field (`LT_FMT_SHORT_NAME`, `LT_FMT_TRACKER_NAME`, or dotless `LT_FMT_EXTENSION`) via UTF-8 copy
/// rules; unknown field -> `LT_ERR_INVALID_ARG`. RT-safe.
///
/// # Safety
/// `out_len` must be a valid writable pointer to `size_t` when non-null and aligned; when `buf` is non-null,
/// `buf[0..buf_len]` must be valid writable memory for the duration of this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export writes validated UTF-8 output through boundary::Utf8Out"
)]
pub unsafe extern "C" fn lt_format_info(
    format_index: u32,
    field: u32,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> i32 {
    catch::call_status(|| {
        let utf8 = Utf8Out::new(buf, buf_len, out_len)?;
        let desc = format_descriptor_by_abi_index(format_index)?;
        let text = match field {
            LT_FMT_SHORT_NAME => desc.short_name(),
            LT_FMT_TRACKER_NAME => desc.tracker_name(),
            LT_FMT_EXTENSION => desc
                .extension()
                .strip_prefix('.')
                .unwrap_or(desc.extension()),
            _ => return Err(LT_ERR_INVALID_ARG),
        };
        // SAFETY: Caller satisfies C99 UTF-8 output buffer preconditions for this call.
        Ok(unsafe { utf8.write_str(text) })
    })
}

/// Writes media-type count for `format_index` (`out_count` required). RT-safe.
///
/// # Safety
/// `out_count`, when non-null and aligned, must point to valid writable `uint32_t` storage for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export writes validated output slot through OutSlot::write"
)]
pub unsafe extern "C" fn lt_format_media_type_count(format_index: u32, out_count: *mut u32) -> i32 {
    catch::call_status(|| {
        let count_slot = boundary::validate_required_out(out_count)?;
        let desc = format_descriptor_by_abi_index(format_index)?;
        let count = usize_to_u32(desc.media_types().len())?;
        // SAFETY: `count_slot` was validated non-null and aligned; caller guarantees writable `uint32_t` storage.
        unsafe { count_slot.write(count) };
        Ok(LT_OK)
    })
}

/// Copies `media_index`-th media type of `format_index` (primary first) via UTF-8 copy rules. RT-safe.
///
/// # Safety
/// `out_len` must be valid writable `size_t` storage when non-null and aligned; when `buf` is non-null,
/// `buf[0..buf_len]` must be valid writable memory for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export writes validated UTF-8 output through boundary::Utf8Out"
)]
pub unsafe extern "C" fn lt_format_media_type(
    format_index: u32,
    media_index: u32,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> i32 {
    catch::call_status(|| {
        let utf8 = Utf8Out::new(buf, buf_len, out_len)?;
        let desc = format_descriptor_by_abi_index(format_index)?;
        let &media_type = get_indexed(desc.media_types(), media_index)?;
        // SAFETY: Caller satisfies C99 UTF-8 output buffer preconditions for this call.
        Ok(unsafe { utf8.write_str(media_type) })
    })
}

/// Returns count of unique dotless lowercase extensions across all formats in engine order. RT-safe.
///
/// # Safety
/// Takes no pointers and has no caller preconditions.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export requires #[unsafe(no_mangle)] symbol attribute"
)]
pub extern "C" fn lt_extension_count() -> u32 {
    catch::call_u32(|| usize_to_u32(SUPPORTED_EXTENSIONS.len()).unwrap_or(0))
}

/// Copies `index`-th unique dotless lowercase extension via UTF-8 copy rules. RT-safe.
///
/// # Safety
/// `out_len` must be valid writable `size_t` storage when non-null and aligned; when `buf` is non-null,
/// `buf[0..buf_len]` must be valid writable memory for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export writes validated UTF-8 output through boundary::Utf8Out"
)]
pub unsafe extern "C" fn lt_extension(
    index: u32,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> i32 {
    catch::call_status(|| {
        let utf8 = Utf8Out::new(buf, buf_len, out_len)?;
        let &ext = get_indexed(SUPPORTED_EXTENSIONS, index)?;
        // SAFETY: Caller satisfies C99 UTF-8 output buffer preconditions for this call.
        Ok(unsafe { utf8.write_str(ext) })
    })
}

/// Returns count of unique media types across all formats in engine order. RT-safe.
///
/// # Safety
/// Takes no pointers and has no caller preconditions.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export requires #[unsafe(no_mangle)] symbol attribute"
)]
pub extern "C" fn lt_media_type_count() -> u32 {
    catch::call_u32(|| usize_to_u32(SUPPORTED_MEDIA_TYPES.len()).unwrap_or(0))
}

/// Copies `index`-th unique media type via UTF-8 copy rules. RT-safe.
///
/// # Safety
/// `out_len` must be valid writable `size_t` storage when non-null and aligned; when `buf` is non-null,
/// `buf[0..buf_len]` must be valid writable memory for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export writes validated UTF-8 output through boundary::Utf8Out"
)]
pub unsafe extern "C" fn lt_media_type(
    index: u32,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> i32 {
    catch::call_status(|| {
        let utf8 = Utf8Out::new(buf, buf_len, out_len)?;
        let &media_type = get_indexed(SUPPORTED_MEDIA_TYPES, index)?;
        // SAFETY: Caller satisfies C99 UTF-8 output buffer preconditions for this call.
        Ok(unsafe { utf8.write_str(media_type) })
    })
}

/// Returns fewest bytes from offset 0 that settle `lt_probe` for all formats and non-modules (currently `1,084` bytes;
/// always `> 0`, stack-safe). RT-safe.
///
/// # Safety
/// Takes no pointers and has no caller preconditions.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export requires #[unsafe(no_mangle)] symbol attribute"
)]
pub extern "C" fn lt_probe_settling_bytes() -> u32 {
    catch::call_u32(|| usize_to_u32(Recognition::SETTLING_BYTES).unwrap_or(0))
}

/// Recognizes prefix `data[0..data_len]` (`NULL` allowed iff `data_len == 0`). If `has_total_len != 0`, `total_len` is
/// whole file size (must be `>= data_len` else `LT_ERR_INVALID_ARG`; `> 67,108,864` [64 MiB cap] -> `LT_PROBE_NO`).
/// When `has_total_len == 0 && data_len > 67,108,864`, also returns `LT_OK` with `*out_result = LT_PROBE_NO`. Passing
/// the whole file (`has_total_len != 0 && total_len == data_len`, including `0` bytes) or
/// `data_len >= lt_probe_settling_bytes()` always settles (`LT_PROBE_YES` or `LT_PROBE_NO`, never `LT_PROBE_MORE`);
/// `LT_PROBE_NO` has zero false negatives relative to `lt_open`. Writes `LT_PROBE_*` to `out_result` (required) and
/// matched format index to optional `out_format_index` iff `LT_PROBE_YES`. RT-safe.
///
/// # Safety
/// When `data` is non-null and `data_len > 0`, `data[0..data_len]` must be valid readable initialized memory for this
/// call. `out_result` and non-null `out_format_index` must point to valid writable aligned storage for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export validates caller input slice and writes validated OutSlots after input borrow ends"
)]
pub unsafe extern "C" fn lt_probe(
    data: *const u8,
    data_len: usize,
    total_len: u64,
    has_total_len: u32,
    out_result: *mut i32,
    out_format_index: *mut u32,
) -> i32 {
    catch::call_status(|| {
        let result_slot = boundary::validate_required_out(out_result)?;
        let fmt_slot = boundary::validate_optional_out(out_format_index)?;
        let recognition = {
            // SAFETY: Caller guarantees valid readable initialized `data[0..data_len]` when `data` is non-null and `data_len > 0`.
            let bytes = unsafe { boundary::input_bytes(data, data_len) }?;
            let total = if has_total_len != 0 {
                if total_len < usize_to_u64(bytes.len()) {
                    return Err(LT_ERR_INVALID_ARG);
                }
                Some(total_len)
            } else {
                None
            };
            recognize_module(bytes, total)
        };
        let (probe_code, fmt_idx) = match recognition {
            Recognition::No => (LT_PROBE_NO, None),
            Recognition::More => (LT_PROBE_MORE, None),
            Recognition::Yes(format) => (LT_PROBE_YES, Some(format_index_of(format))),
        };
        // SAFETY: `result_slot` is validated non-null and aligned; input slice borrow ended above.
        unsafe { result_slot.write(probe_code) };
        if let (Some(slot), Some(idx)) = (fmt_slot, fmt_idx) {
            // SAFETY: `fmt_slot` is validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(idx) };
        }
        Ok(LT_OK)
    })
}

#[expect(
    unsafe_code,
    reason = "Validates and writes optional f64 bound pointers through OutSlot::write"
)]
unsafe fn write_bounds(
    out_min: *mut f64,
    out_default: *mut f64,
    out_max: *mut f64,
    (min, default, max): (f64, f64, f64),
) -> Result<i32, i32> {
    let slots = (
        boundary::validate_optional_out(out_min)?,
        boundary::validate_optional_out(out_default)?,
        boundary::validate_optional_out(out_max)?,
    );
    for (slot, val) in [(slots.0, min), (slots.1, default), (slots.2, max)] {
        if let Some(slot) = slot {
            // SAFETY: Output pointer was validated non-null and aligned; no conflicting Rust reference is live.
            unsafe { slot.write(val) };
        }
    }
    Ok(LT_OK)
}

/// Writes engine stereo separation min, default, and max in percent (`0.0` mono, `100.0` neutral/default, `200.0`
/// max; each pointer optional). RT-safe.
///
/// # Safety
/// Every non-null output pointer must point to valid writable aligned `double` storage for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export writes validated optional output pointers through write_bounds"
)]
pub unsafe extern "C" fn lt_stereo_separation_bounds(
    out_min: *mut f64,
    out_default: *mut f64,
    out_max: *mut f64,
) -> i32 {
    catch::call_status(|| {
        // SAFETY: Caller guarantees every non-null output pointer points to valid writable aligned `double` storage.
        unsafe {
            write_bounds(
                out_min,
                out_default,
                out_max,
                (
                    STEREO_SEPARATION_LEAST,
                    STEREO_SEPARATION_NEUTRAL,
                    STEREO_SEPARATION_MOST,
                ),
            )
        }
    })
}

/// Writes engine master gain min, default, and max in decibels (`-40.0`, `0.0`, `+20.0`; each pointer optional).
/// RT-safe.
///
/// # Safety
/// Every non-null output pointer must point to valid writable aligned `double` storage for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export writes validated optional output pointers through write_bounds"
)]
pub unsafe extern "C" fn lt_gain_db_bounds(
    out_min: *mut f64,
    out_default: *mut f64,
    out_max: *mut f64,
) -> i32 {
    catch::call_status(|| {
        // SAFETY: Caller guarantees every non-null output pointer points to valid writable aligned `double` storage.
        unsafe {
            write_bounds(
                out_min,
                out_default,
                out_max,
                (GAIN_DB_LEAST, GAIN_DB_NEUTRAL, GAIN_DB_MOST),
            )
        }
    })
}

/// Returns the number of supported sample interpolation modes (`3`: `LT_INTERP_NONE`, `LT_INTERP_LINEAR`,
/// `LT_INTERP_CUBIC`). RT-safe.
///
/// # Safety
/// Takes no pointers and has no caller preconditions.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export requires #[unsafe(no_mangle)] symbol attribute"
)]
pub extern "C" fn lt_interpolation_count() -> u32 {
    catch::call_u32(|| usize_to_u32(INTERPOLATION_MODES.len()).unwrap_or(0))
}

/// Returns the default sample interpolation mode code (`LT_INTERP_LINEAR`). RT-safe.
///
/// # Safety
/// Takes no pointers and has no caller preconditions.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export requires #[unsafe(no_mangle)] symbol attribute"
)]
pub extern "C" fn lt_interpolation_default() -> u32 {
    catch::call_u32(|| u32::from(INTERPOLATION_DEFAULT.as_u8()))
}

/// Copies the lowercase name of sample interpolation `mode` (`"none"`, `"linear"`, `"cubic"`) via UTF-8 copy rules;
/// `mode >= lt_interpolation_count()` -> `LT_ERR_OUT_OF_RANGE`. RT-safe.
///
/// # Safety
/// `out_len` must be valid writable `size_t` storage when non-null and aligned; when `buf` is non-null,
/// `buf[0..buf_len]` must be valid writable memory for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export writes validated UTF-8 output through boundary::Utf8Out"
)]
pub unsafe extern "C" fn lt_interpolation_name(
    mode: u32,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> i32 {
    catch::call_status(|| {
        let utf8 = Utf8Out::new(buf, buf_len, out_len)?;
        let &interp = get_indexed(&INTERPOLATION_MODES, mode)?;
        // SAFETY: Caller satisfies C99 UTF-8 output buffer preconditions for this call.
        Ok(unsafe { utf8.write_str(interp.name()) })
    })
}

/// Returns the number of MOD output filters (`3`: `LT_MOD_FILTER_OFF`, `LT_MOD_FILTER_A500`, `LT_MOD_FILTER_A1200`). RT-safe.
///
/// # Safety
/// Takes no pointers and has no caller preconditions.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export requires #[unsafe(no_mangle)] symbol attribute"
)]
pub extern "C" fn lt_mod_filter_count() -> u32 {
    catch::call_u32(|| usize_to_u32(MOD_FILTERS.len()).unwrap_or(0))
}

/// Returns the default MOD output filter code (`LT_MOD_FILTER_OFF`). RT-safe.
///
/// # Safety
/// Takes no pointers and has no caller preconditions.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export requires #[unsafe(no_mangle)] symbol attribute"
)]
pub extern "C" fn lt_mod_filter_default() -> u32 {
    catch::call_u32(|| u32::from(MOD_FILTER_DEFAULT.as_u8()))
}

/// Copies the lowercase name of MOD output filter `model` (`"off"`, `"a500"`, `"a1200"`) via UTF-8 copy rules;
/// `model >= lt_mod_filter_count()` -> `LT_ERR_OUT_OF_RANGE`. RT-safe.
///
/// # Safety
/// `out_len` must be valid writable `size_t` storage when non-null and aligned; when `buf` is non-null,
/// `buf[0..buf_len]` must be valid writable memory for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export writes validated UTF-8 output through boundary::Utf8Out"
)]
pub unsafe extern "C" fn lt_mod_filter_name(
    model: u32,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> i32 {
    catch::call_status(|| {
        let utf8 = Utf8Out::new(buf, buf_len, out_len)?;
        let &output = get_indexed(&MOD_FILTERS, model)?;
        // SAFETY: Caller satisfies C99 UTF-8 output buffer preconditions for this call.
        Ok(unsafe { utf8.write_str(output.name()) })
    })
}

/// Returns the number of compatibility modes (`2`: `LT_PLAY_AS_TRACKER`, `LT_PLAY_AS_OPENMPT`). RT-safe.
///
/// # Safety
/// Takes no pointers and has no caller preconditions.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export requires #[unsafe(no_mangle)] symbol attribute"
)]
pub extern "C" fn lt_play_as_count() -> u32 {
    catch::call_u32(|| usize_to_u32(PLAY_AS.len()).unwrap_or(0))
}

/// Returns the default compatibility mode code (`LT_PLAY_AS_TRACKER`). RT-safe.
///
/// # Safety
/// Takes no pointers and has no caller preconditions.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export requires #[unsafe(no_mangle)] symbol attribute"
)]
pub extern "C" fn lt_play_as_default() -> u32 {
    catch::call_u32(|| u32::from(PLAY_AS_DEFAULT.as_u8()))
}

/// Copies the lowercase name of compatibility `mode` (`"tracker"`, `"openmpt"`) via UTF-8 copy rules;
/// `mode >= lt_play_as_count()` -> `LT_ERR_OUT_OF_RANGE`. RT-safe.
///
/// # Safety
/// `out_len` must be valid writable `size_t` storage when non-null and aligned; when `buf` is non-null,
/// `buf[0..buf_len]` must be valid writable memory for this call.
#[unsafe(no_mangle)]
#[expect(
    unsafe_code,
    reason = "C99 ABI export writes validated UTF-8 output through boundary::Utf8Out"
)]
pub unsafe extern "C" fn lt_play_as_name(
    mode: u32,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> i32 {
    catch::call_status(|| {
        let utf8 = Utf8Out::new(buf, buf_len, out_len)?;
        let &play_as = get_indexed(&PLAY_AS, mode)?;
        // SAFETY: Caller satisfies C99 UTF-8 output buffer preconditions for this call.
        Ok(unsafe { utf8.write_str(play_as.name()) })
    })
}
