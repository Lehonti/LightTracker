//! C99 decoder interface crate (`lighttracker-c`).

mod boundary;
mod catch;
mod codes;
mod formats;
mod handle;
mod module;
mod playback;
mod subsongs;

pub use codes::{
    LT_ERR_ALIGN, LT_ERR_BUFFER_TOO_SMALL, LT_ERR_FAULTED, LT_ERR_INVALID_ARG, LT_ERR_INVALID_RATE,
    LT_ERR_NOT_STARTED, LT_ERR_NULL, LT_ERR_OUT_OF_RANGE, LT_ERR_PANIC, LT_ERR_REFUSED,
    LT_ERR_TOO_LARGE, LT_ERR_UNKNOWN_FORMAT, LT_FMT_EXTENSION, LT_FMT_SHORT_NAME,
    LT_FMT_TRACKER_NAME, LT_INTERFACE_VERSION, LT_INTERP_CUBIC, LT_INTERP_LINEAR, LT_INTERP_NONE,
    LT_MOD_FILTER_A500, LT_MOD_FILTER_A1200, LT_MOD_FILTER_OFF, LT_MODE_LOOP, LT_MODE_ONCE, LT_OK,
    LT_PLAY_AS_OPENMPT, LT_PLAY_AS_TRACKER, LT_PROBE_MORE, LT_PROBE_NO, LT_PROBE_YES,
};
pub use formats::{
    lt_extension, lt_extension_count, lt_format_count, lt_format_info, lt_format_media_type,
    lt_format_media_type_count, lt_gain_db_bounds, lt_interface_version, lt_interpolation_count,
    lt_interpolation_default, lt_interpolation_name, lt_media_type, lt_media_type_count,
    lt_mod_filter_count, lt_mod_filter_default, lt_mod_filter_name, lt_play_as_count,
    lt_play_as_default, lt_play_as_name, lt_probe, lt_probe_settling_bytes,
    lt_stereo_separation_bounds,
};
pub use handle::lt_module;
pub use module::{
    lt_close, lt_measure_pass_frames, lt_module_counts, lt_module_format,
    lt_module_instrument_name, lt_module_order_rows, lt_module_title, lt_module_tracker, lt_open,
    lt_open_with,
};
pub use playback::{
    lt_position, lt_read_f32, lt_read_i16, lt_seek_frame, lt_seek_order_row, lt_set_gain_db,
    lt_set_interpolation, lt_set_mod_filter, lt_set_mode, lt_set_muted, lt_set_stereo_separation,
    lt_start,
};
pub use subsongs::{
    lt_measure_song_pass_frames, lt_module_message_line, lt_module_message_line_count,
    lt_module_song_count, lt_start_song,
};
