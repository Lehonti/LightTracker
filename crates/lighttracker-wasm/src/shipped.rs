use lighttracker_engine::{PLAY_AS_DEFAULT, PlayAs, Song, clamp_seek_target, format_of};
use wasm_bindgen::prelude::wasm_bindgen;

use crate::shipped_encode::{encode_song_parsed, encode_song_words, write_engine_view};
use crate::shipped_state::{
    INVALID_U32, STATE, SongSlot, create_engine_slot, decode_mode, encode_mode, ptr_to_u32,
};
use crate::wire_diag_encode::encode_module_error_wire;
use crate::wire_module_encode::format_tag;
use crate::wire_tags::u64_to_f64;

/// Resizes input buffer to `len` bytes and returns its byte address (`0` on OOM; `len == 0` releases capacity).
#[wasm_bindgen]
#[must_use]
pub fn lt_input_buf_ptr(len: u32) -> u32 {
    let Ok(target_len) = usize::try_from(len) else {
        return 0;
    };
    STATE.with_borrow_mut(|state| {
        if target_len == 0 {
            state.input_buf = Vec::new();
            return ptr_to_u32(state.input_buf.as_mut_ptr());
        }
        state.input_buf.clear();
        if state.input_buf.try_reserve_exact(target_len).is_err() {
            state.input_buf = Vec::new();
            return 0;
        }
        state.input_buf.resize(target_len, 0);
        ptr_to_u32(state.input_buf.as_mut_ptr())
    })
}

#[wasm_bindgen]
#[must_use]
pub fn lt_out_ptr() -> u32 {
    STATE.with_borrow(|state| ptr_to_u32(state.out_buf.as_ptr()))
}

#[wasm_bindgen]
#[must_use]
pub fn lt_out_len() -> u32 {
    STATE.with_borrow(|state| u32::try_from(state.out_buf.len()).unwrap_or(0))
}

/// Format tag `0..=8` (or `u32::MAX` if unknown) for `len` staged bytes; consumes and releases the input buffer.
#[wasm_bindgen]
#[must_use]
pub fn lt_format_of(len: u32) -> u32 {
    let Ok(byte_len) = usize::try_from(len) else {
        return INVALID_U32;
    };
    STATE.with_borrow_mut(|state| {
        let raw = core::mem::take(&mut state.input_buf);
        let Some(slice) = raw.get(..byte_len) else {
            return INVALID_U32;
        };
        format_of(slice).map_or(INVALID_U32, |fmt| u32::from(format_tag(fmt)))
    })
}

/// Opens `len` staged bytes as `PlayAs::Tracker`; handle `>= 1` on success, `0` on refusal (`LTWE\x01` in out buf).
#[wasm_bindgen]
#[must_use]
pub fn lt_song_open(len: u32) -> u32 {
    lt_song_open_with(len, u32::from(PLAY_AS_DEFAULT.as_u8()))
}

/// Opens `len` staged bytes under `play_as` (`0 = tracker`, `1 = openmpt`); handle `>= 1`, or `0` (empty out buf on bad `play_as`, `LTWE\x01` on refusal).
#[wasm_bindgen]
#[must_use]
pub fn lt_song_open_with(len: u32, play_as: u32) -> u32 {
    let Ok(byte_len) = usize::try_from(len) else {
        return 0;
    };
    STATE.with_borrow_mut(|state| {
        state.out_buf = Vec::new();
        let raw = core::mem::take(&mut state.input_buf);
        let Some(mode) = u8::try_from(play_as).ok().and_then(PlayAs::from_u8) else {
            return 0;
        };
        let Some(slice) = raw.get(..byte_len) else {
            return 0;
        };
        let opened = Song::open_with(slice, mode);
        drop(raw);
        match opened {
            Ok(song) => {
                let Some(id) = state.alloc_id() else {
                    return 0;
                };
                state.songs.push(SongSlot {
                    id,
                    song,
                    song_count: None,
                    passes: Vec::new(),
                });
                id
            }
            Err(error) => {
                state.out_buf = encode_module_error_wire(error);
                0
            }
        }
    })
}

/// Idempotent; returns `1` if freed, `0` if absent.
#[wasm_bindgen]
#[must_use]
pub fn lt_song_free(song: u32) -> u32 {
    STATE.with_borrow_mut(|state| {
        let Some(pos) = state.songs.iter().position(|slot| slot.id == song) else {
            return 0;
        };
        state.songs.swap_remove(pos);
        if state.songs.is_empty() {
            state.out_buf = Vec::new();
        }
        state.release_scratch_if_idle();
        1
    })
}

/// Encodes `LTWP\x01` into out buf; `1` on success, `0` on invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_song_facts(song: u32) -> u32 {
    STATE.with_borrow_mut(|state| {
        let Some(encoded) = state.song(song).map(|slot| encode_song_parsed(&slot.song)) else {
            return 0;
        };
        state.out_buf = encoded;
        1
    })
}

/// Encodes `LTWS\x01` into out buf; `1` on success, `0` on invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_song_words(song: u32) -> u32 {
    STATE.with_borrow_mut(|state| {
        let Some(encoded) = state.song(song).map(|slot| encode_song_words(&slot.song)) else {
            return 0;
        };
        state.out_buf = encoded;
        1
    })
}

/// Encodes `LTWT\x01` for sub-song 0 at `sample_rate` into out buf; `1` on success, `0` on error.
#[wasm_bindgen]
#[must_use]
pub fn lt_song_measure(song: u32, sample_rate: f64) -> u32 {
    crate::shipped_options::lt_song_measure_subsong(song, 0, sample_rate)
}

/// Handle `>= 1` for sub-song 0 (`mode`: `0 = pass`, `1 = loop`), or `0` on error.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_new(song: u32, sample_rate: f64, mode: u32) -> u32 {
    create_engine_slot(song, 0, sample_rate, mode)
}

/// Idempotent; returns `1` if freed, `0` if absent.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_free(engine: u32) -> u32 {
    STATE.with_borrow_mut(|state| {
        let Some(pos) = state.engines.iter().position(|slot| slot.id == engine) else {
            return 0;
        };
        state.engines.swap_remove(pos);
        state.release_scratch_if_idle();
        1
    })
}

/// Left/mono `f32` render buffer address (`0` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_render_left_ptr(engine: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.engine(engine)
            .map_or(0, |slot| ptr_to_u32(slot.out_left.as_ptr()))
    })
}

/// Right `f32` render buffer address (`0` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_render_right_ptr(engine: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.engine(engine)
            .map_or(0, |slot| ptr_to_u32(slot.out_right.as_ptr()))
    })
}

/// Renders `frames` stereo (`mono == 0`) or mono (`mono != 0`); returns `frames` or `u32::MAX` on error.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_render(engine: u32, frames: u32, mono: u32) -> u32 {
    if frames == INVALID_U32 {
        return INVALID_U32;
    }
    let Ok(frame_count) = usize::try_from(frames) else {
        return INVALID_U32;
    };
    STATE.with_borrow_mut(|state| {
        let Some(slot) = state.engine_mut(engine) else {
            return INVALID_U32;
        };
        #[cfg(feature = "test-trap")]
        slot.trap_probe.on_render_block();
        if mono != 0 {
            if frame_count > slot.out_left.len() {
                let needed = frame_count.saturating_sub(slot.out_left.len());
                if slot.out_left.try_reserve_exact(needed).is_err() {
                    return INVALID_U32;
                }
                slot.out_left.resize(frame_count, 0.0);
            }
            return slot
                .engine
                .render_mono(&mut slot.out_left, frame_count, 0)
                .map_or(INVALID_U32, |()| frames);
        }
        let grow_left = frame_count.saturating_sub(slot.out_left.len());
        let grow_right = frame_count.saturating_sub(slot.out_right.len());
        if grow_left > 0 && slot.out_left.try_reserve_exact(grow_left).is_err() {
            return INVALID_U32;
        }
        if grow_right > 0 && slot.out_right.try_reserve_exact(grow_right).is_err() {
            if grow_left > 0 {
                slot.out_left.shrink_to_fit();
            }
            return INVALID_U32;
        }
        if grow_left > 0 {
            slot.out_left.resize(frame_count, 0.0);
        }
        if grow_right > 0 {
            slot.out_right.resize(frame_count, 0.0);
        }
        slot.engine
            .render(&mut slot.out_left, &mut slot.out_right, frame_count, 0)
            .map_or(INVALID_U32, |()| frames)
    })
}

/// `f64` view buffer address (`0` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_view_ptr(engine: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.engine(engine)
            .map_or(0, |slot| ptr_to_u32(slot.view_buf.as_ptr()))
    })
}

/// `f64` element count in view buffer (`0` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_view_len(engine: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.engine(engine)
            .map_or(0, |slot| u32::try_from(slot.view_buf.len()).unwrap_or(0))
    })
}

/// Populates preallocated `f64` view buffer (zero allocations); `1` on success, `0` on invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_view(engine: u32) -> u32 {
    STATE.with_borrow_mut(|state| {
        let Some(slot) = state.engine_mut(engine) else {
            return 0;
        };
        slot.engine.view_into(&mut slot.view);
        write_engine_view(&slot.view, &mut slot.view_buf);
        1
    })
}

/// Clamps `(order, row)` and seeks; `1` on success, `0` on `NaN` or invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_seek(engine: u32, order: f64, row: f64) -> u32 {
    STATE.with_borrow_mut(|state| {
        let Some(slot) = state.engine_mut(engine) else {
            return 0;
        };
        let Ok((clamped_order, clamped_row)) = clamp_seek_target(&slot.module, order, row) else {
            return 0;
        };
        slot.engine.seek(clamped_order, clamped_row);
        1
    })
}

/// Seeks pass 1 to `frame`; `1` on success, `0` on invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_seek_frame(engine: u32, frame: f64) -> u32 {
    STATE.with_borrow_mut(|state| {
        let Some(slot) = state.engine_mut(engine) else {
            return 0;
        };
        slot.engine.seek_frame(frame);
        1
    })
}

/// `1` on success, `0` on invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_set_muted(engine: u32, channel: u32, muted: u32) -> u32 {
    STATE.with_borrow_mut(|state| {
        let Some(slot) = state.engine_mut(engine) else {
            return 0;
        };
        if let Ok(ch) = usize::try_from(channel) {
            slot.engine.set_muted(ch, muted != 0);
        }
        1
    })
}

/// `mode`: `0 = pass`, `1 = loop`; `1` on success, `0` on invalid mode/handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_set_mode(engine: u32, mode: u32) -> u32 {
    let Some(playback_mode) = decode_mode(mode) else {
        return 0;
    };
    STATE.with_borrow_mut(|state| {
        let Some(slot) = state.engine_mut(engine) else {
            return 0;
        };
        slot.engine.set_mode(playback_mode);
        1
    })
}

/// `0 = pass`, `1 = loop`, or `u32::MAX` on invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_mode(engine: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.engine(engine)
            .map_or(INVALID_U32, |slot| encode_mode(slot.engine.mode()))
    })
}

/// Clamps `percent`; `1` on success, `0` on `NaN` or invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_set_stereo_separation(engine: u32, percent: f64) -> u32 {
    STATE.with_borrow_mut(|s| {
        s.engine_mut(engine).map_or(0, |slot| {
            u32::from(slot.engine.set_stereo_separation(percent).is_ok())
        })
    })
}

/// Stereo separation percent (`f64::NAN` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_stereo_separation(engine: u32) -> f64 {
    STATE.with_borrow(|s| {
        s.engine(engine)
            .map_or(f64::NAN, |slot| slot.engine.stereo_separation())
    })
}

/// `1` if ended, `0` otherwise, `u32::MAX` on invalid handle.
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_ended(engine: u32) -> u32 {
    STATE.with_borrow(|s| {
        s.engine(engine)
            .map_or(INVALID_U32, |slot| u32::from(slot.engine.ended()))
    })
}

/// Current `song_frame` (`f64::NAN` on invalid handle).
#[wasm_bindgen]
#[must_use]
pub fn lt_engine_song_frame(engine: u32) -> f64 {
    STATE.with_borrow(|s| {
        s.engine(engine)
            .map_or(f64::NAN, |slot| u64_to_f64(slot.engine.song_frame()))
    })
}

/// Total live `Song` + `Engine` handles (excludes `Encoder` handles).
#[wasm_bindgen]
#[must_use]
pub fn lt_live_sessions() -> u32 {
    STATE.with_borrow(|s| {
        u32::try_from(s.songs.len().saturating_add(s.engines.len())).unwrap_or(INVALID_U32)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shipped_state::MODE_PASS;

    #[test]
    fn invalid_handles_and_refusals_leave_zero_live_sessions() {
        let zero = lt_live_sessions()
            | lt_song_free(999)
            | lt_engine_free(999)
            | lt_song_facts(999)
            | lt_song_words(999)
            | lt_song_measure(999, 48_000.0)
            | lt_engine_new(999, 48_000.0, MODE_PASS)
            | lt_engine_new(1, 48_000.0, 7)
            | lt_engine_view(999)
            | lt_engine_seek(999, 0.0, 0.0)
            | lt_engine_set_mode(999, 99);
        assert_eq!(zero, 0);
        let bad = lt_engine_render(999, 128, 0)
            & lt_engine_render(1, INVALID_U32, 0)
            & lt_engine_mode(999)
            & lt_engine_ended(999);
        assert_eq!(bad, INVALID_U32);
        assert!(lt_engine_stereo_separation(999).is_nan() && lt_engine_song_frame(999).is_nan());
        let (_p0, _p1) = (lt_input_buf_ptr(4), lt_input_buf_ptr(0));
        let _p2 = lt_input_buf_ptr(4);
        assert!(lt_song_open(4) == 0 && lt_out_len() >= 5 && lt_live_sessions() == 0);
        let _p3 = lt_input_buf_ptr(4);
        assert!(lt_song_open_with(4, 99) == 0 && lt_out_len() == 0 && lt_live_sessions() == 0);
    }
}
