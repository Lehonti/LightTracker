use lighttracker_encoders::ExportFormat;
use wasm_bindgen::prelude::wasm_bindgen;

use crate::shipped_state::{EncoderSlot, STATE, ptr_to_u32};

const FORMAT_WAV: u32 = 0;
const FORMAT_FLAC: u32 = 1;
const FORMAT_MP3: u32 = 2;

const fn decode_export_format(format: u32) -> Option<ExportFormat> {
    match format {
        FORMAT_WAV => Some(ExportFormat::Wav),
        FORMAT_FLAC => Some(ExportFormat::Flac),
        FORMAT_MP3 => Some(ExportFormat::Mp3),
        _ => None,
    }
}

/// Handle `>= 1` for `format` (`0 = wav`, `1 = flac`, `2 = mp3`) at `sample_rate` Hz (`0` on error).
#[wasm_bindgen]
#[must_use]
pub fn lt_enc_new(format: u32, sample_rate: u32) -> u32 {
    let Some(export_format) = decode_export_format(format) else {
        return 0;
    };
    let Ok(encoder) = export_format.encoder(sample_rate, None) else {
        return 0;
    };
    STATE.with_borrow_mut(|state| {
        let Some(id) = state.alloc_id() else {
            return 0;
        };
        state.encoders.push(EncoderSlot {
            id,
            encoder,
            in_left: Vec::new(),
            in_right: Vec::new(),
            head_buf: Vec::new(),
            out_buf: Vec::new(),
        });
        id
    })
}

/// Grows planar `f32` staging buffers to >= `frames`; `1` on success, `0` on invalid handle or OOM.
#[wasm_bindgen]
#[must_use]
pub fn lt_enc_in_prepare(encoder: u32, frames: u32) -> u32 {
    let Ok(count) = usize::try_from(frames) else {
        return 0;
    };
    STATE.with_borrow_mut(|state| {
        let Some(slot) = state.encoder_mut(encoder) else {
            return 0;
        };
        if count > slot.in_left.len() {
            let grow = count.saturating_sub(slot.in_left.len());
            if slot.in_left.try_reserve_exact(grow).is_err() {
                return 0;
            }
            slot.in_left.resize(count, 0.0);
        }
        if count > slot.in_right.len() {
            let grow = count.saturating_sub(slot.in_right.len());
            if slot.in_right.try_reserve_exact(grow).is_err() {
                return 0;
            }
            slot.in_right.resize(count, 0.0);
        }
        1
    })
}

/// Left `f32` staging address (`0` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_enc_in_left_ptr(encoder: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.encoder(encoder)
            .map_or(0, |slot| ptr_to_u32(slot.in_left.as_ptr()))
    })
}

/// Right `f32` staging address (`0` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_enc_in_right_ptr(encoder: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.encoder(encoder)
            .map_or(0, |slot| ptr_to_u32(slot.in_right.as_ptr()))
    })
}

/// Encodes `frames` staged stereo samples; `1` on success, `0` on error (UTF-8 reason in out buf for live handles).
#[wasm_bindgen]
#[must_use]
pub fn lt_enc_write(encoder: u32, frames: u32) -> u32 {
    let Ok(count) = usize::try_from(frames) else {
        return 0;
    };
    STATE.with_borrow_mut(|state| {
        let Some(slot) = state.encoder_mut(encoder) else {
            return 0;
        };
        slot.out_buf.clear();
        let (Some(left), Some(right)) = (slot.in_left.get(..count), slot.in_right.get(..count))
        else {
            slot.out_buf = b"encoder staging buffer is smaller than frame count".to_vec();
            return 0;
        };
        match slot.encoder.write_into(left, right, &mut slot.out_buf) {
            Ok(()) => 1,
            Err(error) => {
                slot.out_buf = error.to_string().into_bytes();
                0
            }
        }
    })
}

/// Finalizes into head and out buffers; `1` on success, `0` on error (UTF-8 reason in out buf for live handles).
#[wasm_bindgen]
#[must_use]
pub fn lt_enc_finish(encoder: u32) -> u32 {
    STATE.with_borrow_mut(|state| {
        let Some(slot) = state.encoder_mut(encoder) else {
            return 0;
        };
        slot.head_buf.clear();
        slot.out_buf.clear();
        match slot.encoder.finish_into(&mut slot.out_buf) {
            Ok(head) => {
                slot.head_buf = head;
                1
            }
            Err(error) => {
                slot.out_buf = error.to_string().into_bytes();
                0
            }
        }
    })
}

/// Head buffer address (`0` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_enc_head_ptr(encoder: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.encoder(encoder)
            .map_or(0, |slot| ptr_to_u32(slot.head_buf.as_ptr()))
    })
}

/// Head buffer byte length (`0` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_enc_head_len(encoder: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.encoder(encoder)
            .map_or(0, |slot| u32::try_from(slot.head_buf.len()).unwrap_or(0))
    })
}

/// Output buffer address (`0` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_enc_out_ptr(encoder: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.encoder(encoder)
            .map_or(0, |slot| ptr_to_u32(slot.out_buf.as_ptr()))
    })
}

/// Output buffer byte length (`0` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_enc_out_len(encoder: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.encoder(encoder)
            .map_or(0, |slot| u32::try_from(slot.out_buf.len()).unwrap_or(0))
    })
}

/// Idempotent; returns `1` if freed, `0` if absent.
#[wasm_bindgen]
#[must_use]
pub fn lt_enc_free(encoder: u32) -> u32 {
    STATE.with_borrow_mut(|state| {
        let Some(pos) = state.encoders.iter().position(|slot| slot.id == encoder) else {
            return 0;
        };
        state.encoders.swap_remove(pos);
        state.release_scratch_if_idle();
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_handles_roundtrip_wav_flac_mp3_and_reject_misuse() {
        assert_eq!(lt_enc_new(99, 48_000), 0);
        assert_eq!(lt_enc_new(FORMAT_MP3, 22_050), 0);
        assert_eq!(lt_enc_new(FORMAT_WAV, 0), 0);
        assert_eq!(lt_enc_free(999), 0);
        assert_eq!(lt_enc_in_prepare(999, 16), 0);
        assert_eq!(lt_enc_write(999, 16), 0);
        assert_eq!(lt_enc_finish(999), 0);

        for (format, expected_magic) in [
            (FORMAT_WAV, &b"RIFF"[..]),
            (FORMAT_FLAC, &b"fLaC"[..]),
            (FORMAT_MP3, &[0xff_u8][..]),
        ] {
            let id = lt_enc_new(format, 48_000);
            assert!(id >= 1);
            assert_eq!(lt_enc_in_prepare(id, 4), 1);
            STATE.with_borrow_mut(|state| {
                if let Some(slot) = state.encoder_mut(id) {
                    slot.in_left.copy_from_slice(&[0.0, 0.25, -0.25, 0.5]);
                    slot.in_right.copy_from_slice(&[0.0, -0.25, 0.25, -0.5]);
                }
            });
            assert_eq!(lt_enc_write(id, 4), 1);
            assert_eq!(lt_enc_finish(id), 1);
            assert!(lt_enc_head_len(id) > 0);
            STATE.with_borrow(|state| {
                let head = state
                    .encoder(id)
                    .map(|slot| slot.head_buf.as_slice())
                    .unwrap_or_default();
                assert!(head.starts_with(expected_magic));
            });
            assert_eq!(lt_enc_write(id, 1), 0);
            assert!(lt_enc_out_len(id) > 0);
            assert_eq!(lt_enc_finish(id), 0);
            assert_eq!(lt_enc_free(id), 1);
            assert_eq!(lt_enc_free(id), 0);
        }
    }
}
