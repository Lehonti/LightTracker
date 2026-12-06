use core::ptr::null_mut;

use crate::boundary;
use crate::codes::{LT_ERR_FAULTED, LT_ERR_PANIC, LT_OK};
use crate::handle::lt_module;

// Sole unwind barrier for the entire crate (enforced by census test).
fn run_caught<T>(f: impl FnOnce() -> T) -> Result<T, ()> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|_| ())
}

pub(crate) fn call_u32(f: impl FnOnce() -> u32) -> u32 {
    run_caught(f).unwrap_or(0)
}

pub(crate) fn call_status(f: impl FnOnce() -> Result<i32, i32>) -> i32 {
    run_caught(f).map_or(LT_ERR_PANIC, |status| status.unwrap_or_else(|code| code))
}

#[expect(
    unsafe_code,
    reason = "Writes status once through validated optional OutSlot inside catch barrier"
)]
pub(crate) unsafe fn call_open(
    out_status: *mut i32,
    f: impl FnOnce() -> (*mut lt_module, i32),
) -> *mut lt_module {
    let Ok(Ok(status_slot)) = run_caught(|| boundary::validate_optional_out(out_status)) else {
        return null_mut();
    };
    let (handle, status) = run_caught(f).unwrap_or((null_mut(), LT_ERR_PANIC));
    if let Some(slot) = status_slot {
        let _ = run_caught(|| {
            // SAFETY: `out_status` was validated non-null and aligned above; caller guarantees writable `i32` storage.
            unsafe { slot.write(status) };
        });
    }
    handle
}

#[expect(
    unsafe_code,
    reason = "Borrows caller handle through boundary helper and transitions it to Faulted if an unwind is caught"
)]
pub(crate) unsafe fn call_handle(
    mod_ptr: *mut lt_module,
    f: impl FnOnce(&mut lt_module) -> Result<i32, i32>,
) -> i32 {
    match run_caught(|| {
        // SAFETY: Caller guarantees `mod_ptr`, when non-null and aligned, is a live unclosed handle with exclusive access.
        let handle = match unsafe { boundary::borrow_handle(mod_ptr) } {
            Ok(h) => h,
            Err(code) => return code,
        };
        if handle.is_faulted() {
            return LT_ERR_FAULTED;
        }
        f(handle).unwrap_or_else(|code| code)
    }) {
        Ok(status) => status,
        Err(()) => {
            let _ = run_caught(|| {
                // SAFETY: `mod_ptr` was validated as a live exclusive handle before the unwind; marking it faulted performs no fallible drop.
                if let Ok(handle) = unsafe { boundary::borrow_handle(mod_ptr) } {
                    handle.mark_faulted();
                }
            });
            LT_ERR_PANIC
        }
    }
}

#[expect(
    unsafe_code,
    reason = "Reclaims caller handle through boundary helper inside catch barrier"
)]
pub(crate) unsafe fn call_close(mod_ptr: *mut lt_module) -> i32 {
    run_caught(|| {
        // SAFETY: Caller transfers exclusive ownership of `mod_ptr` when non-null and aligned.
        match unsafe { boundary::take_handle(mod_ptr) } {
            Ok(Some(boxed)) => {
                drop(boxed);
                LT_OK
            }
            Ok(None) => LT_OK,
            Err(code) => code,
        }
    })
    .unwrap_or(LT_ERR_PANIC)
}
