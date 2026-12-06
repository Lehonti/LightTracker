use std::num::NonZeroU8;

use lighttracker_engine::{
    Amplification, ChannelCount, GlobalVolume, Instrument, LoopKind, Module, ModuleFormat,
    ModuleParts, NonEmptyVec, Pattern, Sample, SampleLoop, SampleParts, SampleVolume, Tempo,
    Tuning, instrument_of_sample, protracker_rules,
};

use crate::commands::{MOD_AMPLIFICATION, MOD_CHANNEL_PANS};
use crate::song::{channel_pans_of, sample_loop};

pub const MOD_TRACKER: &str = "ProTracker (M.K.)";

const CHANNELS: u8 = 4;

/// `eighths` is ProTracker finetune in eighths of a semitone (`-8..=7`).
///
/// # Errors
/// Fails if `eighths * 16` overflows `i8`, `data` is invalid, or `loops` on an empty sample.
pub fn mod_instrument_of(
    name: &str,
    data: &[f32],
    loops: bool,
    eighths: i8,
) -> Result<Instrument, String> {
    let finetune = eighths
        .checked_mul(16)
        .ok_or_else(|| format!("MOD finetune eighths {eighths} out of i8 range"))?;
    let loop_ = if loops {
        let len =
            u32::try_from(data.len()).map_err(|_| String::from("MOD sample length exceeds u32"))?;
        sample_loop(LoopKind::Forward, 0, len)?
    } else {
        SampleLoop::None
    };
    let volume = SampleVolume::new(64.0).map_err(|e| e.to_string())?;
    let sample = Sample::new(SampleParts {
        name: Box::from(name),
        data: data.to_vec().into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_,
        volume,
        panning: None,
        tuning: Tuning::Relative {
            relative_note: 0,
            finetune,
        },
    })
    .map_err(|e| e.to_string())?;
    Ok(instrument_of_sample(name, sample))
}

/// Patterns must be 4-channel.
#[derive(Debug, Clone)]
pub struct ModSong {
    pub patterns: Vec<Pattern>,
    pub orders: Vec<u8>,
    pub instruments: Vec<Instrument>,
}

/// 4-channel `'M.K.'` MOD (speed 6, tempo 125).
///
/// # Errors
/// Fails if [`Module::new`] invariants fail.
pub fn mod_song_of(song: ModSong) -> Result<Module, String> {
    let channels = ChannelCount::new(CHANNELS).map_err(|e| e.to_string())?;
    let channel_pans = Some(channel_pans_of(&MOD_CHANNEL_PANS)?);
    let orders = NonEmptyVec::try_from_vec(song.orders).map_err(|e| e.to_string())?;
    let default_speed = NonZeroU8::new(6).ok_or_else(|| String::from("speed 6 non-zero"))?;
    let default_tempo = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let global_volume = GlobalVolume::new(64).map_err(|e| e.to_string())?;
    let amplification = Amplification::new(MOD_AMPLIFICATION).map_err(|e| e.to_string())?;
    Module::new(ModuleParts {
        format: ModuleFormat::Mod,
        rules: protracker_rules(),
        title: Box::from(""),
        tracker: Box::from(MOD_TRACKER),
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
