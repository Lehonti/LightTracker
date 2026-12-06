use core::ffi::c_char;
use core::ptr::null_mut;

use lighttracker_c::{
    LT_ERR_OUT_OF_RANGE, LT_FMT_SHORT_NAME, LT_OK, lt_close, lt_format_info, lt_module,
    lt_module_counts, lt_module_format, lt_module_instrument_name, lt_open,
};

const HEADER_BYTES: usize = 192;
const INSTRUMENT_BYTES: usize = 554;
const SAMPLE_HEADER_BYTES: usize = 80;
const STEREO_LINEAR: u16 = 0x09;
const INSTRUMENT_MODE: u16 = 0x04;

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    for (slot, &byte) in bytes.iter_mut().skip(at).zip(value) {
        *slot = byte;
    }
}

fn le16(value: usize) -> [u8; 2] {
    u16::try_from(value).unwrap_or(0).to_le_bytes()
}

fn le32(value: usize) -> [u8; 4] {
    u32::try_from(value).unwrap_or(0).to_le_bytes()
}

fn it_file(flags: u16, instruments: &[Option<&[u8]>]) -> Vec<u8> {
    let samples: [&[u8]; 2] = [b"Pad", b"Kick"];
    let mut bytes = vec![0_u8; HEADER_BYTES];
    put(&mut bytes, 0, b"IMPM");
    put(&mut bytes, 0x20, &le16(1));
    put(&mut bytes, 0x22, &le16(instruments.len()));
    put(&mut bytes, 0x24, &le16(samples.len()));
    put(&mut bytes, 0x26, &le16(1));
    put(&mut bytes, 0x28, &0x0214_u16.to_le_bytes());
    put(&mut bytes, 0x2a, &0x0214_u16.to_le_bytes());
    put(&mut bytes, 0x2c, &flags.to_le_bytes());
    put(&mut bytes, 0x30, &[128, 48, 6, 125, 128]);
    put(&mut bytes, 0x40, &[32; 64]);
    put(&mut bytes, 0x80, &[64; 64]);
    bytes.push(0);
    let pointers = bytes.len();
    bytes.resize(pointers + 4 * (instruments.len() + samples.len() + 1), 0);
    let mut slot = pointers;
    for name in instruments {
        if let Some(name) = name {
            let at = bytes.len();
            put(&mut bytes, slot, &le32(at));
            bytes.resize(at + INSTRUMENT_BYTES, 0);
            put(&mut bytes, at, b"IMPI");
            put(&mut bytes, at + 0x20, name);
            for key in 0..120 {
                put(
                    &mut bytes,
                    at + 0x40 + 2 * key,
                    &[u8::try_from(key).unwrap_or(0), 1],
                );
            }
        }
        slot += 4;
    }
    for name in samples {
        let at = bytes.len();
        put(&mut bytes, slot, &le32(at));
        slot += 4;
        bytes.resize(at + SAMPLE_HEADER_BYTES, 0);
        put(&mut bytes, at, b"IMPS");
        put(&mut bytes, at + 0x11, &[64, 0x01, 64]);
        put(&mut bytes, at + 0x14, name);
        put(&mut bytes, at + 0x2e, &[0x01]);
        put(&mut bytes, at + 0x30, &le32(2));
        put(&mut bytes, at + 0x3c, &8_363_u32.to_le_bytes());
        put(&mut bytes, at + 0x48, &le32(at + SAMPLE_HEADER_BYTES));
        bytes.extend_from_slice(&[0, 0]);
    }
    let at = bytes.len();
    put(&mut bytes, slot, &le32(at));
    bytes.extend_from_slice(&le16(4));
    bytes.extend_from_slice(&le16(4));
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&[0; 4]);
    bytes
}

#[expect(
    unsafe_code,
    reason = "the test calls the C interface the library exports, through valid stack and heap buffers"
)]
fn instruments_of(bytes: &[u8]) -> Result<(u32, Vec<String>), String> {
    let mut status = -1_i32;
    let mut format = u32::MAX;
    // SAFETY: `bytes` is readable for its length; the out slots are valid aligned locals.
    let handle: *mut lt_module = unsafe {
        lt_open(
            bytes.as_ptr(),
            bytes.len(),
            &raw mut status,
            &raw mut format,
        )
    };
    if handle.is_null() {
        return Err(format!("lt_open refused the file: {status}"));
    }
    let mut count = 0_u32;
    // SAFETY: `handle` is live and unshared; null out slots are optional.
    let counted = unsafe {
        lt_module_counts(
            handle,
            null_mut(),
            null_mut(),
            null_mut(),
            &raw mut count,
            null_mut(),
        )
    };
    let mut reported = u32::MAX;
    // SAFETY: `handle` is live and unshared; `reported` is a valid aligned local.
    let formatted = unsafe { lt_module_format(handle, &raw mut reported) };
    let mut names = Vec::new();
    let mut buf = [0_u8; 64];
    for index in 0..=count {
        let mut len = 0_usize;
        // SAFETY: `handle` is live and unshared; `buf` and `len` are valid writable locals.
        let named = unsafe {
            lt_module_instrument_name(
                handle,
                index,
                buf.as_mut_ptr().cast::<c_char>(),
                buf.len(),
                &raw mut len,
            )
        };
        if index == count {
            assert_eq!(named, LT_ERR_OUT_OF_RANGE, "no instrument past the count");
            break;
        }
        assert_eq!(named, LT_OK, "instrument {index}");
        let name = buf.get(..len).ok_or("the name fits the buffer")?;
        names.push(String::from_utf8_lossy(name).into_owned());
    }
    // SAFETY: `handle` is live, unshared and not used again.
    let closed = unsafe { lt_close(handle) };
    assert_eq!(
        (status, counted, formatted, closed),
        (LT_OK, LT_OK, LT_OK, LT_OK)
    );
    assert_eq!(format, reported, "lt_open and lt_module_format agree");
    Ok((reported, names))
}

#[expect(
    unsafe_code,
    reason = "the test reads a format's short name through the C interface into a stack buffer"
)]
fn short_name(format: u32) -> Result<String, String> {
    let mut buf = [0_u8; 16];
    let mut len = 0_usize;
    // SAFETY: `buf` and `len` are valid writable locals.
    let rc = unsafe {
        lt_format_info(
            format,
            LT_FMT_SHORT_NAME,
            buf.as_mut_ptr().cast::<c_char>(),
            buf.len(),
            &raw mut len,
        )
    };
    assert_eq!(rc, LT_OK);
    let name = buf.get(..len).ok_or("the short name fits the buffer")?;
    Ok(String::from_utf8_lossy(name).into_owned())
}

#[test]
fn an_impulse_tracker_file_in_instrument_mode_exposes_its_instrument_slots() -> Result<(), String> {
    let (format, names) = instruments_of(&it_file(
        STEREO_LINEAR | INSTRUMENT_MODE,
        &[Some(b"Lead"), None, Some(b"Bass")],
    ))?;
    assert_eq!(short_name(format)?, "it");
    assert_eq!(names, ["Lead", "", "Bass"]);
    Ok(())
}

#[test]
fn an_impulse_tracker_file_in_sample_mode_exposes_its_samples() -> Result<(), String> {
    let (format, names) = instruments_of(&it_file(STEREO_LINEAR, &[]))?;
    assert_eq!(short_name(format)?, "it");
    assert_eq!(names, ["Pad", "Kick"]);
    Ok(())
}
