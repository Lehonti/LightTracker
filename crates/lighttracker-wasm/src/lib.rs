//! Shipped zero-import numeric `wasm-bindgen` WebAssembly wrapper exposing engine and export entry points to JavaScript hosts.
#![forbid(unsafe_code)]

mod shipped;
mod shipped_encode;
mod shipped_export;
mod shipped_options;
mod shipped_state;
#[cfg(feature = "test-trap")]
mod test_trap;
mod wire_diag_encode;
mod wire_impulse;
mod wire_module_encode;
mod wire_module_extra;
mod wire_sample_loop;
mod wire_tags;

pub use shipped::{
    lt_engine_ended, lt_engine_free, lt_engine_mode, lt_engine_new, lt_engine_render,
    lt_engine_render_left_ptr, lt_engine_render_right_ptr, lt_engine_seek, lt_engine_seek_frame,
    lt_engine_set_mode, lt_engine_set_muted, lt_engine_set_stereo_separation, lt_engine_song_frame,
    lt_engine_stereo_separation, lt_engine_view, lt_engine_view_len, lt_engine_view_ptr,
    lt_format_of, lt_input_buf_ptr, lt_live_sessions, lt_out_len, lt_out_ptr, lt_song_facts,
    lt_song_free, lt_song_measure, lt_song_open, lt_song_open_with, lt_song_words,
};
pub use shipped_export::{
    lt_enc_finish, lt_enc_free, lt_enc_head_len, lt_enc_head_ptr, lt_enc_in_left_ptr,
    lt_enc_in_prepare, lt_enc_in_right_ptr, lt_enc_new, lt_enc_out_len, lt_enc_out_ptr,
    lt_enc_write,
};
pub use shipped_options::{
    lt_engine_gain_db, lt_engine_interpolation, lt_engine_loop_count, lt_engine_mod_filter,
    lt_engine_new_subsong, lt_engine_set_gain_db, lt_engine_set_interpolation,
    lt_engine_set_mod_filter, lt_song_count, lt_song_measure_subsong,
};
