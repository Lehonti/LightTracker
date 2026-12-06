use lighttracker_engine::{
    Effect, Instrument, KEY_OFF_NOTE, LoopKind, MiddleCRate, Module, OPL_PATCH_BYTES, PAN64_FIRST,
    PAN64_LAST, Sample, SampleLoop, SampleParts, SampleVolume, ScreamTrackerRuleOptions, Tuning,
    f64_to_f32, instrument_of_sample, scream_tracker_rules,
};

use crate::primitives::{round_i32, usize_to_f64};
use crate::s3m_song::{S3mSong, note, s3m_instrument_of, s3m_song_of, volume_of};
use crate::s3m_writer::S3M_TRACKERS;
use crate::song::{CellAt, pattern_of, sample_loop, with_module_parts};
pub use crate::song::{Family, Measure};

const C4: u8 = note(4, 0);
const D: u8 = Effect::VolumeSlideWithFine.as_u8();
const E: u8 = Effect::PortaDownWithFine.as_u8();
const F: u8 = Effect::PortaUpWithFine.as_u8();
const S: u8 = Effect::ExtendedSt3.as_u8();

const ST3: ScreamTrackerRuleOptions = ScreamTrackerRuleOptions {
    mod_range_limits: false,
    fast_slides: false,
    shared_memory: true,
    swaps_sample: true,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaveChoice {
    Tone,
    Pluck,
}

fn tone_wave() -> Vec<f32> {
    (0..32_usize)
        .map(|frame| {
            let v = round_i32(
                127.0 * ((2.0 * std::f64::consts::PI * usize_to_f64(frame)) / 32.0).sin(),
            );
            f64_to_f32(f64::from(v) / 128.0)
        })
        .collect()
}

fn pluck_wave() -> Vec<f32> {
    (0..6_000_usize)
        .map(|frame| {
            let f = usize_to_f64(frame);
            let v = round_i32(
                127.0 * (-f / 1500.0).exp() * ((2.0 * std::f64::consts::PI * f) / 16.0).sin(),
            );
            f64_to_f32(f64::from(v) / 128.0)
        })
        .collect()
}

fn stereo_right_wave() -> Vec<f32> {
    (0..6_000_usize)
        .map(|frame| {
            let f = usize_to_f64(frame);
            let env = if frame < 2000 {
                f / 2000.0
            } else {
                (-(f - 2000.0) / 1500.0).exp()
            };
            let v = round_i32(127.0 * env * ((2.0 * std::f64::consts::PI * f) / 16.0).sin());
            f64_to_f32(f64::from(v) / 128.0)
        })
        .collect()
}

fn high_offset_wave() -> Vec<f32> {
    let mut frames = vec![0.0_f32; 70_000];
    for (i, slot) in frames.iter_mut().enumerate() {
        if (65_536..66_560).contains(&i) {
            let offset = usize_to_f64(i - 65_536);
            let v = round_i32(32.0 * ((2.0 * std::f64::consts::PI * offset) / 32.0).sin());
            *slot = f64_to_f32(f64::from(v) / 128.0);
        } else if i >= 66_560 {
            let offset = usize_to_f64(i - 66_560);
            let v = round_i32(
                127.0
                    * (-offset / 1200.0).exp()
                    * ((2.0 * std::f64::consts::PI * offset) / 16.0).sin(),
            );
            *slot = f64_to_f32(f64::from(v) / 128.0);
        }
    }
    frames
}

fn custom_song_of(
    cells: &[CellAt],
    pans: &[f64],
    last_row: u16,
    instruments: Vec<Instrument>,
) -> Result<Module, String> {
    let channels =
        u8::try_from(pans.len()).map_err(|_| String::from("channel count exceeds u8"))?;
    let last_ch = channels
        .checked_sub(1)
        .ok_or_else(|| String::from("pans must be non-empty"))?;
    let mut all_cells = Vec::with_capacity(cells.len().saturating_add(1));
    all_cells.extend_from_slice(cells);
    all_cells.push((last_row, last_ch, 0, 0, 0, Effect::PatternBreak.as_u8(), 0));
    s3m_song_of(S3mSong {
        patterns: vec![pattern_of(64, channels, &all_cells)?],
        orders: vec![0],
        instruments,
        pans: pans.to_vec(),
        speed: 6,
        tempo: 125.0,
    })
}

fn song_of(
    cells: &[CellAt],
    pans: &[f64],
    last_row: u16,
    sample: WaveChoice,
    tone: &[f32],
    pluck: &[f32],
) -> Result<Module, String> {
    let inst = match sample {
        WaveChoice::Tone => s3m_instrument_of("tone", tone, true, 8363.0)?,
        WaveChoice::Pluck => s3m_instrument_of("pluck", pluck, false, 8363.0)?,
    };
    custom_song_of(cells, pans, last_row, vec![inst])
}

fn under(module: &Module, rules: ScreamTrackerRuleOptions) -> Result<Module, String> {
    with_module_parts(module, |parts| {
        parts.rules = scream_tracker_rules(rules);
        parts.tracker = Box::from(if rules.shared_memory {
            S3M_TRACKERS.shared
        } else {
            S3M_TRACKERS.per_effect
        });
    })
}

fn opl_instrument(name: &str, patch: [u8; OPL_PATCH_BYTES]) -> Result<Instrument, String> {
    let volume = SampleVolume::new(64.0).map_err(|e| e.to_string())?;
    let rate = MiddleCRate::new(8363.0).map_err(|e| e.to_string())?;
    let sample = Sample::new(SampleParts {
        name: Box::from(name),
        data: Box::new([]),
        right_data: None,
        opl: Some(patch),
        loop_: SampleLoop::None,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    })
    .map_err(|e| e.to_string())?;
    Ok(instrument_of_sample(name, sample))
}

fn stereo_instrument(left: &[f32], right: &[f32]) -> Result<Instrument, String> {
    let volume = SampleVolume::new(64.0).map_err(|e| e.to_string())?;
    let rate = MiddleCRate::new(8363.0).map_err(|e| e.to_string())?;
    let sample = Sample::new(SampleParts {
        name: Box::from("stereo"),
        data: left.to_vec().into_boxed_slice(),
        right_data: Some(right.to_vec().into_boxed_slice()),
        opl: None,
        loop_: SampleLoop::None,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    })
    .map_err(|e| e.to_string())?;
    Ok(instrument_of_sample("stereo", sample))
}

fn swap_high_instrument() -> Result<Instrument, String> {
    let data: Vec<f32> = (0..64_usize)
        .map(|frame| {
            let v = round_i32(
                127.0 * ((2.0 * std::f64::consts::PI * usize_to_f64(frame)) / 32.0).sin(),
            );
            f64_to_f32(f64::from(v) / 128.0)
        })
        .collect();
    let volume = SampleVolume::new(36.0).map_err(|e| e.to_string())?;
    let rate = MiddleCRate::new(16_726.0).map_err(|e| e.to_string())?;
    let sample = Sample::new(SampleParts {
        name: Box::from("swap-high"),
        data: data.into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: sample_loop(LoopKind::Forward, 0, 64)?,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    })
    .map_err(|e| e.to_string())?;
    Ok(instrument_of_sample("swap-high", sample))
}

/// Builds all 27 crafted Scream Tracker 3 (`S3M`) corpus families.
///
/// # Errors
/// Fails if building any family module fails.
pub fn s3m_families() -> Result<Vec<Family>, String> {
    let tone = tone_wave();
    let pluck = pluck_wave();

    let volume_slides: [CellAt; 11] = [
        (0, 0, C4, 1, volume_of(64), D, 0x02),
        (1, 0, 0, 0, 0, D, 0x00),
        (2, 0, 0, 0, 0, D, 0xf3),
        (3, 0, 0, 0, 0, D, 0x30),
        (4, 0, 0, 0, 0, D, 0x2f),
        (5, 0, 0, 0, 0, D, 0x00),
        (6, 0, 0, 0, 0, D, 0x0f),
        (8, 0, C4, 1, volume_of(48), E, 0x01),
        (9, 0, 0, 0, 0, D, 0x00),
        (10, 0, 0, 0, 0, D, 0x00),
        (11, 0, 0, 0, 0, D, 0xf0),
    ];

    let mut fast_slides = Vec::with_capacity(31);
    fast_slides.push((0, 0, C4, 1, volume_of(64), Effect::SetSpeed.as_u8(), 0x02));
    fast_slides.push((1, 0, 0, 0, 0, D, 0x02));
    for row in 2..16_u16 {
        fast_slides.push((row, 0, 0, 0, 0, D, 0x00));
    }
    fast_slides.push((16, 0, 0, 0, 0, D, 0x30));
    for row in 17..31_u16 {
        fast_slides.push((row, 0, 0, 0, 0, D, 0x00));
    }

    let portamento_and_vibrato: [CellAt; 12] = [
        (0, 0, C4, 1, 0, F, 0x04),
        (1, 0, 0, 0, 0, F, 0x00),
        (2, 0, 0, 0, 0, E, 0x00),
        (3, 0, 0, 0, 0, E, 0xf8),
        (4, 0, 0, 0, 0, E, 0xe8),
        (5, 0, 0, 0, 0, F, 0x00),
        (6, 0, C4, 1, 0, Effect::Vibrato.as_u8(), 0x48),
        (7, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00),
        (8, 0, 0, 0, 0, Effect::FineVibrato.as_u8(), 0x8f),
        (9, 0, 0, 0, 0, Effect::FineVibrato.as_u8(), 0x00),
        (
            10,
            0,
            0,
            0,
            0,
            Effect::VibratoVolumeSlideWithFine.as_u8(),
            0x01,
        ),
        (11, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00),
    ];

    let tone_portamento: [CellAt; 6] = [
        (0, 0, C4, 1, 0, 0, 0),
        (1, 0, note(4, 7), 0, 0, Effect::TonePorta.as_u8(), 0x08),
        (3, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0x00),
        (5, 0, note(3, 9), 0, 0, Effect::TonePorta.as_u8(), 0x10),
        (
            7,
            0,
            note(5, 0),
            0,
            0,
            Effect::TonePortaVolumeSlideWithFine.as_u8(),
            0x01,
        ),
        (
            8,
            0,
            0,
            0,
            0,
            Effect::TonePortaVolumeSlideWithFine.as_u8(),
            0x00,
        ),
    ];

    let arpeggio: [CellAt; 4] = [
        (0, 0, C4, 1, 0, Effect::ArpeggioWithMemory.as_u8(), 0x47),
        (1, 0, 0, 0, 0, Effect::ArpeggioWithMemory.as_u8(), 0x00),
        (2, 0, 0, 0, 0, Effect::ArpeggioWithMemory.as_u8(), 0x3c),
        (
            3,
            0,
            note(5, 0),
            1,
            0,
            Effect::ArpeggioWithMemory.as_u8(),
            0x00,
        ),
    ];

    let retrigger: [CellAt; 6] = [
        (
            0,
            0,
            C4,
            1,
            volume_of(48),
            Effect::RetrigFromNote.as_u8(),
            0x03,
        ),
        (1, 0, 0, 0, 0, Effect::RetrigFromNote.as_u8(), 0x00),
        (2, 0, 0, 0, 0, Effect::RetrigFromNote.as_u8(), 0x24),
        (3, 0, 0, 0, 0, Effect::RetrigFromNote.as_u8(), 0xa2),
        (
            4,
            0,
            C4,
            1,
            volume_of(40),
            Effect::RetrigFromNote.as_u8(),
            0x65,
        ),
        (5, 0, 0, 0, 0, Effect::RetrigFromNote.as_u8(), 0x00),
    ];

    let mut tremolo = Vec::with_capacity(16);
    tremolo.push((0, 0, C4, 1, volume_of(16), Effect::Tremolo.as_u8(), 0x48));
    for row in 1..8_u16 {
        tremolo.push((row, 0, 0, 0, 0, Effect::Tremolo.as_u8(), 0x00));
    }
    tremolo.push((8, 0, 0, 0, 0, S, 0x42));
    for row in 9..16_u16 {
        tremolo.push((row, 0, 0, 0, 0, Effect::Tremolo.as_u8(), 0x00));
    }

    let notes_without_instrument: [CellAt; 6] = [
        (0, 0, C4, 1, volume_of(16), 0, 0),
        (2, 0, note(4, 4), 0, 0, 0, 0),
        (4, 0, note(4, 7), 0, 0, 0, 0),
        (6, 0, C4, 1, 0, 0, 0),
        (8, 0, note(4, 4), 0, volume_of(32), 0, 0),
        (10, 0, note(4, 7), 0, 0, 0, 0),
    ];

    let tremor: [CellAt; 4] = [
        (0, 0, C4, 1, 0, Effect::Tremor.as_u8(), 0x12),
        (1, 0, 0, 0, 0, Effect::Tremor.as_u8(), 0x00),
        (2, 0, 0, 0, 0, Effect::Tremor.as_u8(), 0x31),
        (3, 0, 0, 0, 0, Effect::Tremor.as_u8(), 0x00),
    ];

    let cut_and_delay: [CellAt; 7] = [
        (0, 0, C4, 1, 0, S, 0xc3),
        (1, 0, C4, 1, volume_of(32), S, 0xd2),
        (2, 0, C4, 1, 0, S, 0xd4),
        (3, 0, KEY_OFF_NOTE, 0, 0, 0, 0),
        (4, 0, 0, 0, volume_of(64), 0, 0),
        (5, 0, C4, 1, volume_of(20), S, 0xd0),
        (6, 0, C4, 1, volume_of(56), S, 0xc0),
    ];

    let loop_and_delay: [CellAt; 6] = [
        (0, 0, C4, 1, volume_of(64), 0, 0),
        (1, 0, C4, 1, volume_of(16), S, 0xb0),
        (2, 0, C4, 1, volume_of(32), 0, 0),
        (3, 0, C4, 1, volume_of(48), S, 0xb2),
        (4, 0, C4, 1, volume_of(24), S, 0xe2),
        (5, 0, C4, 1, volume_of(56), S, 0xb1),
    ];

    let speed_and_tempo: [CellAt; 8] = [
        (0, 0, C4, 1, volume_of(64), Effect::SetSpeed.as_u8(), 0x03),
        (1, 0, C4, 1, volume_of(32), Effect::SetTempo.as_u8(), 0x96),
        (2, 0, C4, 1, volume_of(64), Effect::SetTempo.as_u8(), 0x08),
        (3, 0, C4, 1, volume_of(32), Effect::SetTempo.as_u8(), 0x00),
        (4, 0, C4, 1, volume_of(64), Effect::SetSpeed.as_u8(), 0x08),
        (5, 0, C4, 1, volume_of(32), Effect::SetTempo.as_u8(), 0x14),
        (6, 0, C4, 1, volume_of(64), Effect::SetTempo.as_u8(), 0x40),
        (7, 0, C4, 1, volume_of(32), 0, 0),
    ];

    let global_volume: [CellAt; 5] = [
        (0, 0, C4, 1, 0, Effect::GlobalVolume.as_u8(), 0x20),
        (
            1,
            0,
            0,
            0,
            0,
            Effect::GlobalVolumeSlideWithFine.as_u8(),
            0x20,
        ),
        (
            2,
            0,
            0,
            0,
            0,
            Effect::GlobalVolumeSlideWithFine.as_u8(),
            0x04,
        ),
        (
            3,
            0,
            0,
            0,
            0,
            Effect::GlobalVolumeSlideWithFine.as_u8(),
            0x8f,
        ),
        (4, 0, 0, 0, 0, Effect::GlobalVolume.as_u8(), 0x40),
    ];

    let panning: [CellAt; 8] = [
        (0, 0, C4, 1, 0, 0, 0),
        (0, 1, note(5, 0), 1, 0, 0, 0),
        (2, 0, 0, 0, 0, Effect::SetPanTo80.as_u8(), 0x00),
        (2, 1, 0, 0, 0, Effect::SetPanTo80.as_u8(), 0x80),
        (4, 0, 0, 0, 0, S, 0x8c),
        (4, 1, 0, 0, 0, S, 0x82),
        (6, 0, 0, 0, 0, Effect::SetPanTo80.as_u8(), 0xa4),
        (6, 1, 0, 0, 0, Effect::SetPanTo80.as_u8(), 0x30),
    ];

    let offset: [CellAt; 5] = [
        (0, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x08),
        (2, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x00),
        (4, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x10),
        (6, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x40),
        (8, 0, C4, 1, 0, 0, 0),
    ];

    let offset_past_loop: [CellAt; 2] = [
        (0, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x01),
        (
            2,
            0,
            note(5, 0),
            1,
            volume_of(32),
            Effect::SampleOffset.as_u8(),
            0x02,
        ),
    ];

    let limits: [CellAt; 7] = [
        (0, 0, note(7, 0), 1, 0, 0, 0),
        (1, 0, note(1, 0), 1, 0, 0, 0),
        (2, 0, C4, 1, 0, F, 0x20),
        (3, 0, 0, 0, 0, F, 0x00),
        (4, 0, 0, 0, 0, E, 0x40),
        (5, 0, 0, 0, 0, E, 0x00),
        (6, 0, 0, 0, 0, E, 0x00),
    ];

    let slide_past_least: [CellAt; 4] = [
        (0, 0, note(6, 0), 1, 0, F, 0x20),
        (1, 0, 0, 0, 0, F, 0x00),
        (2, 0, 0, 0, volume_of(64), 0, 0),
        (3, 0, C4, 1, 0, 0, 0),
    ];

    let opl_sustained = opl_instrument(
        "opl-sustain",
        [
            0x21, 0x21, 0x3f, 0x00, 0xf4, 0xf4, 0x25, 0x25, 0x00, 0x00, 0x00,
        ],
    )?;
    let opl_percussive = opl_instrument(
        "opl-perc",
        [
            0x01, 0x01, 0x18, 0x00, 0xf4, 0xf4, 0x25, 0x25, 0x00, 0x00, 0x00,
        ],
    )?;
    let opl_melody: [CellAt; 5] = [
        (0, 0, C4, 1, volume_of(64), 0, 0),
        (3, 0, KEY_OFF_NOTE, 0, 0, 0, 0),
        (6, 0, note(4, 4), 2, volume_of(64), 0, 0),
        (
            9,
            0,
            note(4, 7),
            1,
            volume_of(48),
            Effect::SetPanTo80.as_u8(),
            0x20,
        ),
        (
            11,
            0,
            note(5, 0),
            1,
            volume_of(64),
            Effect::SetPanTo80.as_u8(),
            0x60,
        ),
    ];

    let stereo_right = stereo_right_wave();
    let stereo_inst = stereo_instrument(&pluck, &stereo_right)?;
    let stereo_mixing: [CellAt; 3] = [
        (0, 0, C4, 1, volume_of(64), S, 0x88),
        (3, 0, note(4, 4), 1, volume_of(64), S, 0x83),
        (6, 0, note(4, 7), 1, volume_of(64), S, 0x8c),
    ];

    let swap_low_data: Vec<f32> = (0..64_usize)
        .map(|frame| {
            let v = round_i32(
                127.0 * ((2.0 * std::f64::consts::PI * usize_to_f64(frame)) / 64.0).sin(),
            );
            f64_to_f32(f64::from(v) / 128.0)
        })
        .collect();
    let swap_low = s3m_instrument_of("swap-low", &swap_low_data, true, 8363.0)?;
    let swap_high = swap_high_instrument()?;
    let swap_short = s3m_instrument_of("swap-short", &tone, false, 8363.0)?;
    let sample_swap: [CellAt; 4] = [
        (0, 0, C4, 1, 0, 0, 0),
        (2, 0, 0, 2, 0, 0, 0),
        (4, 0, note(4, 4), 3, 0, 0, 0),
        (6, 0, 0, 2, 0, 0, 0),
    ];

    let high_offset_data = high_offset_wave();
    let high_offset_cells: [CellAt; 5] = [
        (0, 0, C4, 1, 0, S, 0xa1),
        (2, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x04),
        (4, 0, C4, 1, 0, 0, 0),
        (6, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x00),
        (8, 0, C4, 1, 0, S, 0xa0),
    ];

    let mut random_waves = Vec::with_capacity(12);
    random_waves.push((0, 0, C4, 1, volume_of(32), S, 0x43));
    for index in 0..5_u16 {
        random_waves.push((
            1 + index,
            0,
            0,
            0,
            0,
            Effect::Tremolo.as_u8(),
            if index == 0 { 0x4f } else { 0x00 },
        ));
    }
    random_waves.push((6, 0, C4, 1, volume_of(48), S, 0x33));
    for index in 0..5_u16 {
        random_waves.push((
            7 + index,
            0,
            0,
            0,
            0,
            Effect::Vibrato.as_u8(),
            if index == 0 { 0x4c } else { 0x00 },
        ));
    }

    let mut ramp_vibrato = vec![
        (0, 0, C4, 1, volume_of(64), S, 0x31),
        (1, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x48),
    ];
    for row in 2..=6_u16 {
        ramp_vibrato.push((row, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00));
    }
    ramp_vibrato.push((7, 0, C4, 1, 0, Effect::Vibrato.as_u8(), 0x00));
    for row in 8..=10_u16 {
        ramp_vibrato.push((row, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00));
    }

    let mut ramp_tremolo = vec![
        (0, 0, C4, 1, volume_of(32), S, 0x41),
        (1, 0, 0, 0, 0, Effect::Tremolo.as_u8(), 0x48),
    ];
    for row in 2..=6_u16 {
        ramp_tremolo.push((row, 0, 0, 0, 0, Effect::Tremolo.as_u8(), 0x00));
    }
    ramp_tremolo.push((7, 0, C4, 0, 0, Effect::Vibrato.as_u8(), 0x81));
    for row in 8..=12_u16 {
        ramp_tremolo.push((row, 0, 0, 0, 0, Effect::Tremolo.as_u8(), 0x00));
    }

    let pan64_cells: [CellAt; 5] = [
        (0, 0, C4, 1, PAN64_FIRST, 0, 0),
        (2, 0, 0, 0, PAN64_FIRST + 16, 0, 0),
        (4, 0, 0, 0, PAN64_FIRST + 32, 0, 0),
        (6, 0, 0, 0, PAN64_FIRST + 48, 0, 0),
        (8, 0, 0, 0, PAN64_LAST, 0, 0),
    ];

    let vol_slides_base = song_of(
        &volume_slides,
        &[51.0, 204.0],
        12,
        WaveChoice::Tone,
        &tone,
        &pluck,
    )?;
    let vol_slides_per_effect = under(
        &vol_slides_base,
        ScreamTrackerRuleOptions {
            shared_memory: false,
            swaps_sample: false,
            ..ST3
        },
    )?;
    let fast_slides_mod = under(
        &song_of(
            &fast_slides,
            &[51.0, 204.0],
            31,
            WaveChoice::Tone,
            &tone,
            &pluck,
        )?,
        ScreamTrackerRuleOptions {
            fast_slides: true,
            ..ST3
        },
    )?;
    let limits_mod = under(
        &song_of(&limits, &[51.0], 8, WaveChoice::Tone, &tone, &pluck)?,
        ScreamTrackerRuleOptions {
            mod_range_limits: true,
            ..ST3
        },
    )?;

    Ok(vec![
        Family {
            name: String::from("volume slides, fine and shared memory"),
            module: vol_slides_base,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("volume slides under per-effect memory"),
            module: vol_slides_per_effect,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("fast volume slides"),
            module: fast_slides_mod,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("portamento and vibrato memory"),
            module: song_of(
                &portamento_and_vibrato,
                &[51.0],
                12,
                WaveChoice::Tone,
                &tone,
                &pluck,
            )?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("tone portamento"),
            module: song_of(
                &tone_portamento,
                &[51.0],
                10,
                WaveChoice::Tone,
                &tone,
                &pluck,
            )?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("arpeggio"),
            module: song_of(&arpeggio, &[51.0], 5, WaveChoice::Tone, &tone, &pluck)?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("retrigger"),
            module: song_of(
                &retrigger,
                &[51.0, 204.0],
                7,
                WaveChoice::Pluck,
                &tone,
                &pluck,
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("tremolo"),
            module: song_of(
                &tremolo,
                &[51.0, 204.0],
                15,
                WaveChoice::Tone,
                &tone,
                &pluck,
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("notes without an instrument"),
            module: song_of(
                &notes_without_instrument,
                &[51.0, 204.0],
                12,
                WaveChoice::Pluck,
                &tone,
                &pluck,
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("tremor"),
            module: song_of(&tremor, &[51.0, 204.0], 5, WaveChoice::Tone, &tone, &pluck)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("note cut and delay"),
            module: song_of(
                &cut_and_delay,
                &[51.0, 204.0],
                8,
                WaveChoice::Pluck,
                &tone,
                &pluck,
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("pattern loop and delay"),
            module: song_of(
                &loop_and_delay,
                &[51.0, 204.0],
                7,
                WaveChoice::Pluck,
                &tone,
                &pluck,
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("speed and tempo"),
            module: song_of(
                &speed_and_tempo,
                &[51.0, 204.0],
                9,
                WaveChoice::Pluck,
                &tone,
                &pluck,
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("global volume"),
            module: song_of(
                &global_volume,
                &[51.0, 204.0],
                6,
                WaveChoice::Tone,
                &tone,
                &pluck,
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("panning"),
            module: song_of(&panning, &[0.0, 255.0], 8, WaveChoice::Tone, &tone, &pluck)?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("sample offset"),
            module: song_of(
                &offset,
                &[51.0, 204.0],
                10,
                WaveChoice::Pluck,
                &tone,
                &pluck,
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("sample offset past the loop"),
            module: song_of(
                &offset_past_loop,
                &[51.0],
                4,
                WaveChoice::Tone,
                &tone,
                &pluck,
            )?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("Amiga limits"),
            module: limits_mod,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("a slide past the least period"),
            module: song_of(
                &slide_past_least,
                &[51.0, 204.0],
                5,
                WaveChoice::Tone,
                &tone,
                &pluck,
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("AdLib melody synthesis and key-off release"),
            module: custom_song_of(
                &opl_melody,
                &[136.0, 136.0],
                13,
                vec![opl_sustained, opl_percussive],
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("stereo sample mixing"),
            module: custom_song_of(&stereo_mixing, &[136.0, 136.0], 9, vec![stereo_inst])?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("sample swap without a note"),
            module: custom_song_of(
                &sample_swap,
                &[51.0, 204.0],
                8,
                vec![swap_low, swap_high, swap_short],
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("SAx high sample offset"),
            module: custom_song_of(
                &high_offset_cells,
                &[51.0, 204.0],
                10,
                vec![s3m_instrument_of("high", &high_offset_data, false, 8363.0)?],
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("S33 and S43 random waveforms"),
            module: song_of(
                &random_waves,
                &[51.0, 204.0],
                12,
                WaveChoice::Tone,
                &tone,
                &pluck,
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("65-step volume-column panning"),
            module: song_of(
                &pan64_cells,
                &[136.0, 136.0],
                10,
                WaveChoice::Tone,
                &tone,
                &pluck,
            )?,
            measure: Measure::Envelope,
        },
        Family {
            name: String::from("S31 ramp vibrato"),
            module: song_of(&ramp_vibrato, &[51.0], 11, WaveChoice::Tone, &tone, &pluck)?,
            measure: Measure::Pitch,
        },
        Family {
            name: String::from("S41 ramp tremolo"),
            module: song_of(
                &ramp_tremolo,
                &[51.0, 204.0],
                13,
                WaveChoice::Tone,
                &tone,
                &pluck,
            )?,
            measure: Measure::Envelope,
        },
    ])
}
