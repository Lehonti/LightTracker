use std::num::NonZeroU8;

use lighttracker_engine::{
    Amplification, ChannelCount, GlobalVolume, Instrument, LoopKind, MiddleCRate, Module,
    ModuleFormat, ModuleParts, NonEmptyVec, Pattern, Sample, SampleLoop, SampleParts, SampleVolume,
    ScreamTrackerRuleOptions, Tempo, Tuning, instrument_of_sample, scream_tracker_rules,
};

use crate::s3m_writer::S3M_TRACKERS;
use crate::song::{channel_pans_of, sample_loop};

/// `rate` is the C-4 playback rate in Hz.
///
/// # Errors
/// Fails if `data`, `rate`, or loop bounds violate [`Sample::new`].
pub fn s3m_instrument_of(
    name: &str,
    data: &[f32],
    loops: bool,
    rate: f64,
) -> Result<Instrument, String> {
    let loop_ = if loops {
        let len_u32 =
            u32::try_from(data.len()).map_err(|_| String::from("sample length exceeds u32"))?;
        sample_loop(LoopKind::Forward, 0, len_u32)?
    } else {
        SampleLoop::None
    };
    let volume = SampleVolume::new(64.0).map_err(|e| e.to_string())?;
    let middle_c_rate = MiddleCRate::new(rate).map_err(|e| e.to_string())?;
    let sample = Sample::new(SampleParts {
        name: Box::from(name),
        data: data.to_vec().into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_,
        volume,
        panning: None,
        tuning: Tuning::MiddleC {
            rate: middle_c_rate,
        },
    })
    .map_err(|e| e.to_string())?;
    Ok(instrument_of_sample(name, sample))
}

#[derive(Debug, Clone)]
pub struct S3mSong {
    pub patterns: Vec<Pattern>,
    pub orders: Vec<u8>,
    pub instruments: Vec<Instrument>,
    /// Per-channel pans in ST3's 16 steps (multiples of 17).
    pub pans: Vec<f64>,
    pub speed: u8,
    pub tempo: f64,
}

/// Scream Tracker 3.20 defaults (shared memory, slides on later ticks, no Amiga limits).
///
/// # Errors
/// Fails if [`Module::new`] invariants fail.
pub fn s3m_song_of(song: S3mSong) -> Result<Module, String> {
    let chan_u8 =
        u8::try_from(song.pans.len()).map_err(|_| String::from("channel count exceeds u8"))?;
    let channels = ChannelCount::new(chan_u8).map_err(|e| e.to_string())?;
    let channel_pans = Some(channel_pans_of(&song.pans)?);
    let orders = NonEmptyVec::try_from_vec(song.orders).map_err(|e| e.to_string())?;
    let default_speed =
        NonZeroU8::new(song.speed).ok_or_else(|| String::from("speed must be non-zero"))?;
    let default_tempo = Tempo::new(song.tempo).map_err(|e| e.to_string())?;
    let global_volume = GlobalVolume::new(64).map_err(|e| e.to_string())?;
    let amplification = Amplification::new(1.0).map_err(|e| e.to_string())?;
    Module::new(ModuleParts {
        format: ModuleFormat::S3m,
        rules: scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: true,
            swaps_sample: true,
        }),
        title: Box::from(""),
        tracker: Box::from(S3M_TRACKERS.shared),
        channels,
        channel_pans,
        orders,
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: song.patterns.into_boxed_slice(),
        instruments: song.instruments.into_boxed_slice(),
        default_speed,
        default_tempo,
        global_volume,
        amplification,
    })
    .map_err(|e| e.to_string())
}

/// Volume column byte for `0..=64`.
#[must_use]
pub const fn volume_of(volume: u8) -> u8 {
    0x10_u8.wrapping_add(volume)
}

/// ST3 octave/semitone -> engine note byte (C-4 = `note(4, 0)`).
#[must_use]
pub const fn note(octave: u8, semitone: u8) -> u8 {
    octave
        .wrapping_mul(12)
        .wrapping_add(semitone)
        .wrapping_add(1)
}
