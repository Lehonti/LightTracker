mod arpeggio;
mod channel;
mod effect_steps;
mod engine;
mod envelope;
mod farandole;
mod fast_tracker_periods;
mod filter;
mod glissando;
mod impulse;
mod invert_loop;
mod measure;
mod mix_frame;
mod mixer;
mod mod_filter;
#[cfg(test)]
mod mod_filter_tests;
mod note;
mod offset_decay;
mod opl;
mod opl_tables;
mod pass;
mod pass_end;
mod pass_timeline;
mod periods;
mod retrig;
mod row_continue;
mod row_start;
mod row_start_extended;
mod sample_read;
mod seek;
mod skip;
mod slides;
mod snapshot;
mod state;
mod stereo;
mod subsongs;
mod tick;
mod types;
mod voice;
mod waveforms;

pub use engine::Engine;
pub use measure::Song;
pub use mod_filter::{MOD_FILTER_DEFAULT, MOD_FILTERS, ModFilter};
pub use pass_timeline::PassTimeline;
pub use sample_read::{INTERPOLATION_DEFAULT, INTERPOLATION_MODES, InterpolationMode};
pub use subsongs::SubsongError;
pub use types::{
    ChannelView, EngineView, GAIN_DB_LEAST, GAIN_DB_MOST, GAIN_DB_NEUTRAL, GainError, PlaybackMode,
    RenderError, STEREO_SEPARATION_LEAST, STEREO_SEPARATION_MOST, STEREO_SEPARATION_NEUTRAL,
    SeekError, StereoSeparationError, clamp_gain_db, clamp_seek_target, clamp_stereo_separation,
};

#[cfg(any(test, feature = "test-api"))]
pub use channel::{Channel, Direction, VoiceFilter};
#[cfg(any(test, feature = "test-api"))]
pub use effect_steps::retrig_volume_of;
#[cfg(any(test, feature = "test-api"))]
pub use measure::measure_song;
#[cfg(any(test, feature = "test-api"))]
pub use mixer::{mix, mix_mono};
#[cfg(any(test, feature = "test-api"))]
pub use opl::{
    OplStage, OplVoice, create_opl_voice, release_opl_voice, restore_opl_into, snapshot_opl,
    step_opl_frame, trigger_opl_patch,
};
#[cfg(any(test, feature = "test-api"))]
pub use opl_tables::OplTables;
#[cfg(any(test, feature = "test-api"))]
pub use pass::{advance_song_frame, has_played, mark_row, move_to, restart, start_pass, strike};
#[cfg(any(test, feature = "test-api"))]
pub use pass_timeline::EngineSnapshot;
#[cfg(any(test, feature = "test-api"))]
pub use periods::{
    NoteRules, VibratoShare, arpeggio_period, clamp_held_period, clamp_played_period,
    finetune_rate, middle_c_period, note_period, period_frequency, ruled_period, slid_period,
    slide_cuts, slide_step, vibrato_period,
};
#[cfg(any(test, feature = "test-api"))]
pub use seek::{
    SnapshotInterval, SnapshotIntervalError, measure_pass_with_interval, passes_measured_count,
};
#[cfg(any(test, feature = "test-api"))]
pub use skip::{skip_channels, skip_frames};
#[cfg(any(test, feature = "test-api"))]
pub use snapshot::{find_snapshot, restore_snapshot, snapshot_of};
#[cfg(any(test, feature = "test-api"))]
pub use state::{EngineState, MixObserver, SnapshotRestoreCounts, starting_pan};
#[cfg(any(test, feature = "test-api"))]
pub use stereo::{FinishObserver, finish_frames, finish_frames_mono};
#[cfg(any(test, feature = "test-api"))]
pub use tick::{pattern_at, play_tick};
