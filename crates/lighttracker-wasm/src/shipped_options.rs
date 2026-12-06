use lighttracker_engine::ModFilter;
use wasm_bindgen::prelude::wasm_bindgen;

use crate::shipped_encode::encode_pass_timeline;
use crate::shipped_state::{
    INVALID_U32, STATE, create_engine_slot, decode_interpolation, encode_interpolation,
    resolve_pass_for_song,
};
use crate::wire_tags::u64_to_f64;

/// Sub-song count (`>= 1`), cached per song; `0` on invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_song_count(song: u32) -> u32 {
    STATE.with_borrow_mut(|state| {
        let Some(slot) = state.song_mut(song) else {
            return 0;
        };
        *slot
            .song_count
            .get_or_insert_with(|| u32::try_from(slot.song.song_count()).unwrap_or(u32::MAX))
    })
}

/// Encodes `LTWT\x01` for `(song_index, sample_rate)` into out buf; `1` on success, `0` on error.
#[wasm_bindgen]
#[must_use]
pub fn lt_song_measure_subsong(song: u32, song_index: u32, sample_rate: f64) -> u32 {
    let Ok(idx) = usize::try_from(song_index) else {
        return 0;
    };
    STATE.with_borrow_mut(|state| {
        let Some(encoded) = state.song_mut(song).and_then(|slot| {
            resolve_pass_for_song(&slot.song, &mut slot.passes, idx, sample_rate)
                .map(encode_pass_timeline)
        }) else {
            return 0;
        };
        state.out_buf = encoded;
        1
    })
}

/// Handle `>= 1` for `song_index` (`mode`: `0 = pass`, `1 = loop`), or `0` on error.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_new_subsong(song: u32, song_index: u32, sample_rate: f64, mode: u32) -> u32 {
    create_engine_slot(song, song_index, sample_rate, mode)
}

/// `0 = none`, `1 = linear`, `2 = cubic`, or `u32::MAX` on invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_interpolation(engine: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.engine(engine).map_or(INVALID_U32, |slot| {
            encode_interpolation(slot.engine.interpolation())
        })
    })
}

/// `mode`: `0 = none`, `1 = linear`, `2 = cubic`; `1` on success, `0` on error.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_set_interpolation(engine: u32, mode: u32) -> u32 {
    let Some(interp) = decode_interpolation(mode) else {
        return 0;
    };
    STATE.with_borrow_mut(|s| {
        let Some(slot) = s.engine_mut(engine) else {
            return 0;
        };
        slot.engine.set_interpolation(interp);
        1
    })
}

/// `0 = off`, `1 = a500`, `2 = a1200`, or `u32::MAX` on invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_mod_filter(engine: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.engine(engine).map_or(INVALID_U32, |slot| {
            u32::from(slot.engine.mod_filter().as_u8())
        })
    })
}

/// `model`: `0 = off`, `1 = a500`, `2 = a1200`; `1` on success, `0` on error.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_set_mod_filter(engine: u32, model: u32) -> u32 {
    let Some(model) = u8::try_from(model).ok().and_then(ModFilter::from_u8) else {
        return 0;
    };
    STATE.with_borrow_mut(|s| {
        let Some(slot) = s.engine_mut(engine) else {
            return 0;
        };
        slot.engine.set_mod_filter(model);
        1
    })
}

/// Master gain in dB (`-40.0..=20.0`, or `f64::NAN` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_gain_db(engine: u32) -> f64 {
    STATE.with_borrow(|s| {
        s.engine(engine)
            .map_or(f64::NAN, |slot| slot.engine.gain_db())
    })
}

/// Clamps `db` to `-40.0..=20.0`; `1` on success, `0` on `NaN` or invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_set_gain_db(engine: u32, db: f64) -> u32 {
    STATE.with_borrow_mut(|s| {
        s.engine_mut(engine)
            .map_or(0, |slot| u32::from(slot.engine.set_gain_db(db).is_ok()))
    })
}

/// Completed pass-end loop wraps (`f64::NAN` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_loop_count(engine: u32) -> f64 {
    STATE.with_borrow(|s| {
        s.engine(engine)
            .map_or(f64::NAN, |slot| u64_to_f64(slot.engine.loop_count()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shipped_state::MODE_PASS;

    #[test]
    fn option_exports_reject_invalid_handles_and_modes() {
        let zero = lt_song_count(999)
            | lt_song_measure_subsong(999, 0, 48_000.0)
            | lt_engine_new_subsong(999, 0, 48_000.0, MODE_PASS)
            | lt_engine_set_interpolation(999, 1)
            | lt_engine_set_interpolation(1, 99)
            | lt_engine_set_mod_filter(999, 1)
            | lt_engine_set_mod_filter(1, 3)
            | lt_engine_set_gain_db(999, 0.0);
        assert_eq!(zero, 0);
        assert_eq!(lt_engine_interpolation(999), INVALID_U32);
        assert_eq!(lt_engine_mod_filter(999), INVALID_U32);
        assert!(lt_engine_gain_db(999).is_nan() && lt_engine_loop_count(999).is_nan());
    }
}
