use std::num::NonZeroU8;

use lighttracker_engine::{
    Amplification, ChannelCount, GlobalVolume, Instrument, LoopKind, Module, ModuleFormat,
    ModuleParts, NonEmptyVec, Pattern, PlaybackRules, Sample, SampleLoop, SampleParts,
    SampleVolume, Tempo, Tuning, instrument_of_sample,
};

use crate::commands::pan_of_nibble;
use crate::mtm_writer::MTM_TRACKER;
use crate::song::{channel_pans_of, sample_loop};

/// `eighths` is ProTracker finetune in eighths of a semitone (split into relative note + finetune).
///
/// # Errors
/// Fails if `data` is invalid or `loops` on an empty sample.
pub fn mtm_instrument_of(
    name: &str,
    data: &[f32],
    loops: bool,
    eighths: i8,
) -> Result<Instrument, String> {
    let relative_note = eighths.div_euclid(8);
    let finetune = eighths.rem_euclid(8) * 16;
    let loop_ = if loops {
        let len =
            u32::try_from(data.len()).map_err(|_| String::from("MTM sample length exceeds u32"))?;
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
            relative_note,
            finetune,
        },
    })
    .map_err(|e| e.to_string())?;
    Ok(instrument_of_sample(name, sample))
}

#[derive(Debug, Clone)]
pub struct MtmSong {
    pub patterns: Vec<Pattern>,
    pub orders: Vec<u8>,
    pub instruments: Vec<Instrument>,
    /// Per-channel MTM pan nibbles (`0..=15`).
    pub pans: Vec<u8>,
}

/// MultiTracker 1.0 module (speed 6, tempo 125).
///
/// # Errors
/// Fails if [`Module::new`] invariants fail.
pub fn mtm_song_of(song: MtmSong) -> Result<Module, String> {
    let ch_u8 =
        u8::try_from(song.pans.len()).map_err(|_| String::from("MTM channel count exceeds u8"))?;
    let channels = ChannelCount::new(ch_u8).map_err(|e| e.to_string())?;
    let pans_f64: Vec<f64> = song.pans.iter().copied().map(pan_of_nibble).collect();
    let channel_pans = Some(channel_pans_of(&pans_f64)?);
    let orders = NonEmptyVec::try_from_vec(song.orders).map_err(|e| e.to_string())?;
    let default_speed = NonZeroU8::new(6).ok_or_else(|| String::from("speed 6 non-zero"))?;
    let default_tempo = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let global_volume = GlobalVolume::new(64).map_err(|e| e.to_string())?;
    let amplification = Amplification::new(1.0).map_err(|e| e.to_string())?;
    Module::new(ModuleParts {
        format: ModuleFormat::Mtm,
        rules: PlaybackRules::MULTITRACKER,
        title: Box::from(""),
        tracker: Box::from(MTM_TRACKER),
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
