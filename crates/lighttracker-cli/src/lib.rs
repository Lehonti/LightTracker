#![forbid(unsafe_code)]

mod app;
mod atomic_write_os;
mod audio_options;
pub mod exit;
mod fs_os;
pub mod parser;
mod prescan;
mod render_info;
mod render_plan;
pub mod render_view;
mod signals;
pub mod streams;
pub mod surfaces;
mod trash_os;

pub use app::run_process;
