use core::ffi::c_char;
use core::mem::{MaybeUninit, size_of};
use core::ptr::{NonNull, null_mut};

use crate::codes::{
    LT_ERR_ALIGN, LT_ERR_BUFFER_TOO_SMALL, LT_ERR_NULL, LT_ERR_OUT_OF_RANGE, LT_OK,
};

const MAX_SLICE_BYTES: usize = isize::MAX.unsigned_abs();

// Non-null, aligned raw output pointer; writes via raw pointer to avoid aliasing `&mut`.
#[derive(Debug)]
pub(crate) struct OutSlot<T>(NonNull<T>);

impl<T> OutSlot<T> {
    // Safety: pointer must refer to valid writable `T` storage with no conflicting Rust references.
    #[expect(
        unsafe_code,
        reason = "Writes a validated output value directly through a non-null aligned raw pointer at the FFI boundary"
    )]
    pub(crate) unsafe fn write(self, value: T) {
        // SAFETY: `self.0` is non-null and aligned for `T`; caller guarantees valid writable storage for `T`.
        unsafe { self.0.as_ptr().write(value) };
    }
}

pub(crate) fn validate_required_out<T>(ptr: *mut T) -> Result<OutSlot<T>, i32> {
    let Some(non_null) = NonNull::new(ptr) else {
        return Err(LT_ERR_NULL);
    };
    if !ptr.is_aligned() {
        return Err(LT_ERR_ALIGN);
    }
    Ok(OutSlot(non_null))
}

pub(crate) fn validate_optional_out<T>(ptr: *mut T) -> Result<Option<OutSlot<T>>, i32> {
    let Some(non_null) = NonNull::new(ptr) else {
        return Ok(None);
    };
    if !ptr.is_aligned() {
        return Err(LT_ERR_ALIGN);
    }
    Ok(Some(OutSlot(non_null)))
}

#[expect(
    unsafe_code,
    reason = "Sole raw-pointer-to-shared-slice boundary conversion after null and length checks"
)]
pub(crate) unsafe fn input_bytes<'a>(data: *const u8, len: usize) -> Result<&'a [u8], i32> {
    if data.is_null() {
        return if len == 0 { Ok(&[]) } else { Err(LT_ERR_NULL) };
    }
    if len > MAX_SLICE_BYTES {
        return Err(LT_ERR_OUT_OF_RANGE);
    }
    if len == 0 {
        return Ok(&[]);
    }
    // SAFETY: `data` is non-null, `len` is in `1..=MAX_SLICE_BYTES`, alignment of `u8` is `1`,
    // and caller guarantees `data[0..len]` is valid initialized readable memory for `'a`.
    Ok(unsafe { core::slice::from_raw_parts(data, len) })
}

#[expect(
    unsafe_code,
    reason = "Sole raw-pointer-to-mutable-slice boundary conversion yielding MaybeUninit elements"
)]
unsafe fn output_slice_mut<'a, T>(
    out: *mut T,
    elem_count: usize,
) -> Result<&'a mut [MaybeUninit<T>], i32> {
    if out.is_null() {
        return if elem_count == 0 {
            Ok(&mut [])
        } else {
            Err(LT_ERR_NULL)
        };
    }
    if !out.is_aligned() {
        return Err(LT_ERR_ALIGN);
    }
    let Some(byte_len) = elem_count.checked_mul(size_of::<T>()) else {
        return Err(LT_ERR_OUT_OF_RANGE);
    };
    if byte_len > MAX_SLICE_BYTES {
        return Err(LT_ERR_OUT_OF_RANGE);
    }
    if elem_count == 0 {
        return Ok(&mut []);
    }
    // SAFETY: `out` is non-null and aligned for `T` (`MaybeUninit<T>`), `byte_len <= isize::MAX`,
    // and caller guarantees exclusive writable storage for `elem_count` elements for `'a`.
    Ok(unsafe { core::slice::from_raw_parts_mut(out.cast::<MaybeUninit<T>>(), elem_count) })
}

// Checks null and alignment before `frames * 2` overflow.
#[expect(
    unsafe_code,
    reason = "Delegates validated stereo frame count to sole raw-slice constructor output_slice_mut"
)]
pub(crate) unsafe fn output_stereo_slice_mut<'a, T>(
    out: *mut T,
    frames: usize,
) -> Result<&'a mut [MaybeUninit<T>], i32> {
    if out.is_null() {
        return if frames == 0 {
            Ok(&mut [])
        } else {
            Err(LT_ERR_NULL)
        };
    }
    if !out.is_aligned() {
        return Err(LT_ERR_ALIGN);
    }
    let Some(elem_count) = frames.checked_mul(2) else {
        return Err(LT_ERR_OUT_OF_RANGE);
    };
    // SAFETY: Caller guarantees `out` points to exclusive writable storage for `frames * 2` elements for `'a`.
    unsafe { output_slice_mut(out, elem_count) }
}

#[derive(Debug)]
pub(crate) struct Utf8Out {
    buf: *mut u8,
    buf_len: usize,
    out_len: OutSlot<usize>,
}

impl Utf8Out {
    pub(crate) fn new(buf: *mut c_char, buf_len: usize, out_len: *mut usize) -> Result<Self, i32> {
        let out_len_slot = validate_required_out(out_len)?;
        let buf_u8 = buf.cast::<u8>();
        if buf_u8.is_null() {
            if buf_len > 0 {
                return Err(LT_ERR_NULL);
            }
            return Ok(Self {
                buf: null_mut(),
                buf_len: 0,
                out_len: out_len_slot,
            });
        }
        if buf_len > MAX_SLICE_BYTES {
            return Err(LT_ERR_OUT_OF_RANGE);
        }
        Ok(Self {
            buf: buf_u8,
            buf_len,
            out_len: out_len_slot,
        })
    }

    // Safety: `out_len` must be valid writable `usize`; when `buf` is non-null and `buf_len > text.len()`,
    // `buf[0..buf_len]` must be valid exclusive writable storage during the copy.
    #[expect(
        unsafe_code,
        reason = "Copies UTF-8 bytes inside a tightly scoped mutable slice borrow before writing out_len via OutSlot"
    )]
    pub(crate) unsafe fn write_str(self, text: &str) -> i32 {
        let bytes = text.as_bytes();
        let needed = bytes.len();
        let status = if self.buf.is_null() {
            LT_OK
        } else if self.buf_len <= needed {
            LT_ERR_BUFFER_TOO_SMALL
        } else {
            {
                // SAFETY: `self.buf` is non-null, `self.buf_len <= MAX_SLICE_BYTES`, and `self.buf_len > needed`;
                // caller guarantees exclusive writable storage for `self.buf[0..self.buf_len]` during this scoped block.
                let dst = match unsafe { output_slice_mut(self.buf, self.buf_len) } {
                    Ok(slice) => slice,
                    Err(code) => return code,
                };
                for (slot, &b) in dst.iter_mut().zip(bytes.iter()) {
                    slot.write(b);
                }
                if let Some(nul_slot) = dst.get_mut(needed) {
                    nul_slot.write(0);
                }
            }
            LT_OK
        };
        // SAFETY: Any scoped `&mut [MaybeUninit<u8>]` borrow ended above; `self.out_len` is validated non-null and aligned.
        unsafe { self.out_len.write(needed) };
        status
    }
}

pub(crate) fn into_raw_handle<T>(value: Box<T>) -> *mut T {
    Box::into_raw(value)
}

#[expect(
    unsafe_code,
    reason = "Borrows caller-owned opaque Box handle after null and alignment checks"
)]
pub(crate) unsafe fn borrow_handle<'a, T>(ptr: *mut T) -> Result<&'a mut T, i32> {
    if ptr.is_null() {
        return Err(LT_ERR_NULL);
    }
    if !ptr.is_aligned() {
        return Err(LT_ERR_ALIGN);
    }
    // SAFETY: Caller guarantees `ptr`, when non-null and aligned, was returned by `into_raw_handle`,
    // has not been closed, and has no concurrent caller during `'a`.
    Ok(unsafe { &mut *ptr })
}

#[expect(
    unsafe_code,
    reason = "Reclaims caller-owned opaque Box handle for deallocation after null and alignment checks"
)]
pub(crate) unsafe fn take_handle<T>(ptr: *mut T) -> Result<Option<Box<T>>, i32> {
    if ptr.is_null() {
        return Ok(None);
    }
    if !ptr.is_aligned() {
        return Err(LT_ERR_ALIGN);
    }
    // SAFETY: Caller guarantees `ptr`, when non-null and aligned, was returned by `into_raw_handle`,
    // has not been closed, and transfers exclusive ownership to this call.
    Ok(Some(unsafe { Box::from_raw(ptr) }))
}

#[cfg(feature = "test-overflow")]
#[expect(
    unsafe_code,
    reason = "Test-only negative control intentionally writes past caller buffer end under feature test-overflow"
)]
pub(crate) unsafe fn write_one_past_end<T: Copy>(out: *mut T, written_elems: usize, val: T) {
    // SAFETY: Enabled solely under feature `test-overflow` when explicitly armed to prove a
    // guard-page-backed caller buffer traps on a one-frame overrun.
    unsafe {
        out.add(written_elems).write(val);
        out.add(written_elems.saturating_add(1)).write(val);
    }
}
