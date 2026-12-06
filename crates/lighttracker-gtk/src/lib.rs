#![forbid(unsafe_code)]

pub mod actions;
mod channel_header;
mod choice_group;
mod controls_view;
mod desktop_files;
mod export_choice;
mod export_view;
mod file_dialog_os;
mod folder_scan;
mod interpolation_view;
pub mod io_worker;
mod mod_filter_view;
mod mpris_os;
mod order_strip_view;
mod pattern_view;
mod play_as_view;
mod playlist_view;
pub mod runner;
mod screens;
mod slice_rows;
pub mod song_render;
mod song_text_view;
mod state_store_os;
mod subsong_view;
mod warning_words;
#[cfg(test)]
mod warning_words_tests;
pub mod window;

pub use desktop_files::{APP_ID, install_desktop_files};
pub use mpris_os::GlibMprisPort;
pub use runner::{DesktopPorts, run_desktop_app, run_with_ports};
pub use state_store_os::OsStateStore;
