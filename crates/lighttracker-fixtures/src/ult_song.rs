use std::num::NonZeroU8;

use lighttracker_engine::{
    Amplification, ChannelCount, GlobalVolume, Instrument, LoopKind, MiddleCRate, Module,
    ModuleFormat, ModuleParts, NonEmptyVec, Pattern, PlaybackRules, Sample, SampleParts,
    SampleVolume, Tempo, Tuning, instrument_of_sample,
};

use crate::commands::pan_of_nibble;
use crate::song::{channel_pans_of, sample_loop};
use crate::ult_writer::ULT_TRACKER;

/// Full volume (`63.75` = `255/4`) at C-4 `rate` Hz; loops full length when looped.
///
/// # Errors
/// Fails if `data`, loop bounds, or `rate` violate [`Sample::new`].
pub fn ult_instrument_of(
    name: &str,
    data: &[f32],
    loops: LoopKind,
    rate: f64,
) -> Result<Instrument, String> {
    let loop_length = u32::try_from(data.len())
        .map_err(|_| String::from("ULT sample length exceeds u32::MAX"))?;
    ult_instrument_of_loop(name, data, loops, rate, loop_length, 0)
}

/// `loop_start`/`loop_length` are ignored when `loops == LoopKind::None`.
///
/// # Errors
/// Fails if `data`, loop bounds, or `rate` violate [`Sample::new`].
pub fn ult_instrument_of_loop(
    name: &str,
    data: &[f32],
    loops: LoopKind,
    rate: f64,
    loop_length: u32,
    loop_start: u32,
) -> Result<Instrument, String> {
    let loop_ = sample_loop(loops, loop_start, loop_length)?;
    let volume = SampleVolume::new(63.75).map_err(|e| e.to_string())?;
    let middle_c = MiddleCRate::new(rate).map_err(|e| e.to_string())?;
    let sample = Sample::new(SampleParts {
        name: Box::from(name),
        data: data.to_vec().into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate: middle_c },
    })
    .map_err(|e| e.to_string())?;
    Ok(instrument_of_sample(name, sample))
}

#[derive(Debug, Clone)]
pub struct UltSong {
    pub patterns: Vec<Pattern>,
    pub orders: Vec<u8>,
    pub instruments: Vec<Instrument>,
    /// Per-channel ULT pan nibbles (`0..=15`).
    pub pans: Vec<u8>,
}

/// UltraTracker 1.6 module (speed 6, tempo 125).
///
/// # Errors
/// Fails if [`Module::new`] invariants fail.
pub fn ult_song_of(song: UltSong) -> Result<Module, String> {
    let channel_count =
        u8::try_from(song.pans.len()).map_err(|_| String::from("ULT channel count exceeds u8"))?;
    let channels = ChannelCount::new(channel_count).map_err(|e| e.to_string())?;
    let pans: Vec<f64> = song
        .pans
        .iter()
        .map(|&nibble| pan_of_nibble(nibble))
        .collect();
    let channel_pans = channel_pans_of(&pans)?;
    let orders = NonEmptyVec::try_from_vec(song.orders).map_err(|e| e.to_string())?;
    let default_speed = NonZeroU8::new(6).ok_or_else(|| String::from("speed 6 non-zero"))?;
    let default_tempo = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let global_volume = GlobalVolume::new(64).map_err(|e| e.to_string())?;
    let amplification = Amplification::new(1.0).map_err(|e| e.to_string())?;

    Module::new(ModuleParts {
        format: ModuleFormat::Ult,
        rules: PlaybackRules::ULTRATRACKER,
        title: Box::from(""),
        tracker: Box::from(ULT_TRACKER),
        channels,
        channel_pans: Some(channel_pans),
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
