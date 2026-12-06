mod charset;
pub(crate) mod far;
pub(crate) mod it;
mod listed_song;
mod message;
pub(crate) mod mtm;
mod openmpt;
pub(crate) mod protracker;
mod reader;
pub(crate) mod s3m;
mod sample_data;
mod shared;
#[cfg(test)]
mod shared_tests;
pub(crate) mod six69;
pub(crate) mod stm;
pub(crate) mod ult;
pub(crate) mod xm;

#[cfg(any(test, feature = "test-api"))]
pub use far::parse_far;
#[cfg(any(test, feature = "test-api"))]
pub use it::parse_it;
#[cfg(any(test, feature = "test-api"))]
pub use mtm::parse_mtm;
#[cfg(any(test, feature = "test-api"))]
pub use protracker::{outside_protracker_mode_rules, parse_mod, protracker_rules};
#[cfg(any(test, feature = "test-api"))]
pub use s3m::{S3M_SIGNATURE, parse_s3m, scream_tracker_rules};
#[cfg(any(test, feature = "test-api"))]
pub use shared::{SCREAM_TRACKER_CODES, instrument_of_sample, list_with_song, song_of};
#[cfg(any(test, feature = "test-api"))]
pub use six69::parse_six69;
#[cfg(any(test, feature = "test-api"))]
pub use stm::parse_stm;
#[cfg(any(test, feature = "test-api"))]
pub use ult::{ULT_SIGNATURE, parse_ult};
#[cfg(any(test, feature = "test-api"))]
pub use xm::{XM_MAGIC, fast_tracker_rules, parse_xm};
