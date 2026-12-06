use lighttracker_engine::{
    Amplification, ChannelCount, GlobalVolume, Instrument, LoopKind, MIDDLE_C_RATE, MiddleCRate,
    Module, ModuleFormat, ModuleParts, NonEmptyVec, Pattern, PlaybackRules, Sample, SampleLoop,
    SampleParts, SampleVolume, Tempo, Tuning, instrument_of_sample, speed_of_tempo_byte,
    tempo_of_tempo_byte,
};

use crate::commands::pan_of_stm_channel;
use crate::song::{channel_pans_of, sample_loop};
use crate::stm_writer::{STM_CHANNELS, STM_SAMPLE_SLOTS, STM_TRACKER};

/// `rate` is the C-4 playback rate in Hz.
///
/// # Errors
/// Fails if `data`, `rate`, or loop bounds violate [`Sample::new`].
pub fn stm_instrument_of(
    name: &str,
    data: &[f32],
    loops: bool,
    rate: f64,
) -> Result<Instrument, String> {
    let loop_ = if loops {
        let len = u32::try_from(data.len())
            .map_err(|_| String::from("STM sample length exceeds u32::MAX"))?;
        sample_loop(LoopKind::Forward, 0, len)?
    } else {
        SampleLoop::None
    };
    let volume = SampleVolume::new(64.0).map_err(|e| e.to_string())?;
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

/// # Errors
/// Fails if [`Sample::new`] rejects the empty slot.
pub fn empty_stm_slot() -> Result<Instrument, String> {
    let volume = SampleVolume::new(0.0).map_err(|e| e.to_string())?;
    let rate = MiddleCRate::new(f64::from(MIDDLE_C_RATE)).map_err(|e| e.to_string())?;
    let sample = Sample::new(SampleParts {
        name: Box::from(""),
        data: Box::new([]),
        right_data: None,
        opl: None,
        loop_: SampleLoop::None,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    })
    .map_err(|e| e.to_string())?;
    Ok(instrument_of_sample("", sample))
}

#[derive(Debug, Clone)]
pub struct StmSong {
    pub patterns: Vec<Pattern>,
    pub orders: Vec<u8>,
    /// Remaining slots up to 31 are zero-filled.
    pub instruments: Vec<Instrument>,
    /// Header tempo byte (high nibble = speed).
    pub tempo: u8,
    pub global_volume: u8,
}

/// Scream Tracker 2.21 module (4 channels, 31 sample slots).
///
/// # Errors
/// Fails if [`Module::new`] invariants fail.
pub fn stm_song_of(song: StmSong) -> Result<Module, String> {
    let channels = ChannelCount::new(STM_CHANNELS).map_err(|e| e.to_string())?;
    let pans: Vec<f64> = (0..usize::from(STM_CHANNELS))
        .map(pan_of_stm_channel)
        .collect();
    let channel_pans = channel_pans_of(&pans)?;
    let orders = NonEmptyVec::try_from_vec(song.orders).map_err(|e| e.to_string())?;
    let empty_slot = empty_stm_slot()?;
    let mut instruments = Vec::with_capacity(STM_SAMPLE_SLOTS);
    for slot in 0..STM_SAMPLE_SLOTS {
        let inst = song
            .instruments
            .get(slot)
            .cloned()
            .unwrap_or_else(|| empty_slot.clone());
        instruments.push(inst);
    }
    let default_speed = speed_of_tempo_byte(song.tempo);
    let default_tempo = Tempo::new(tempo_of_tempo_byte(song.tempo)).map_err(|e| e.to_string())?;
    let global_volume = GlobalVolume::new(song.global_volume).map_err(|e| e.to_string())?;
    let amplification = Amplification::new(1.0).map_err(|e| e.to_string())?;

    Module::new(ModuleParts {
        format: ModuleFormat::Stm,
        rules: PlaybackRules::SCREAM_TRACKER_2,
        title: Box::from(""),
        tracker: Box::from(STM_TRACKER),
        channels,
        channel_pans: Some(channel_pans),
        orders,
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: song.patterns.into_boxed_slice(),
        instruments: instruments.into_boxed_slice(),
        default_speed,
        default_tempo,
        global_volume,
        amplification,
    })
    .map_err(|e| e.to_string())
}

/// ST2 octave/semitone -> engine note byte (ST2 C-2 = engine C-4 = `stm_note(2, 0)`).
#[must_use]
pub const fn stm_note(octave: u8, semitone: u8) -> u8 {
    25_u8
        .saturating_add(octave.saturating_mul(12))
        .saturating_add(semitone)
}
