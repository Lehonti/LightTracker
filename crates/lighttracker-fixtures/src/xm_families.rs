use std::num::NonZeroU8;

use lighttracker_engine::{
    Amplification, ChannelCount, ENVELOPE_MAX, Effect, Envelope, Extended, FrequencyModel,
    GlobalVolume, Instrument, InstrumentParts, KEY_OFF_NOTE, KEYMAP_NOTES, LoopKind, Module,
    ModuleFormat, ModuleParts, NonEmptyVec, Pattern, Sample, SampleLoop, SampleParts, SampleVolume,
    Tempo, Tuning, VibratoType, f64_to_f32, fast_tracker_rules,
};

use crate::primitives::{round_i32, usize_to_f64};
use crate::song::{CellAt, Measure, envelope_of, pattern_of, sample_loop};

pub const C4: u8 = 49;
pub const E4: u8 = 53;
pub const G4: u8 = 56;
pub const C5: u8 = 61;

pub const RAMP_VIBRATO: &str = "ramp vibrato (E41) from a note and from the next";
pub const GLISSANDO: &str =
    "glissando (E31) under 3xx and 5xy, its semitone held where the slide stops";
pub const RAMP_TREMOLO: &str = "ramp tremolo (E71) under the vibrato position before it";
pub const ARPEGGIO: &str =
    "arpeggio (0xy) stepped by the tick timer counting down from speeds 3 to 20 and under EE1";

pub type CellTuple = CellAt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

#[derive(Debug, Clone)]
pub struct XmFamily {
    pub name: String,
    pub measure: Measure,
    pub module: Module,
    pub sides: Option<Vec<Side>>,
}

#[derive(Debug, Clone, Copy)]
pub struct SampleOptions {
    pub loop_: SampleLoop,
    pub volume: f64,
    pub panning: u8,
}

#[derive(Debug, Clone, Default)]
pub struct InstrumentOptions {
    pub volume_envelope: Option<Envelope>,
    pub panning_envelope: Option<Envelope>,
    pub vibrato_type: Option<VibratoType>,
    pub vibrato_sweep: u8,
    pub vibrato_depth: u8,
    pub vibrato_rate: u8,
    pub fadeout: u16,
}

#[derive(Debug, Clone)]
pub struct XmModuleOptions {
    pub channels: u8,
    pub orders: Vec<u8>,
    pub patterns: Vec<Pattern>,
    pub instruments: Vec<Instrument>,
    pub default_speed: Option<u8>,
    pub default_tempo: Option<f64>,
}

/// Space-pads the 20-byte title and `'FastTracker v2.00   '` tracker field so `libopenmpt` enables FT2 quirks.
#[must_use]
pub fn space_pad_ft2_header(bytes: &[u8]) -> Vec<u8> {
    let mut padded = bytes.to_vec();
    let title_end = padded.len().min(37);
    if let Some(title) = padded.get_mut(17..title_end) {
        for slot in title {
            if *slot == 0 {
                *slot = 0x20;
            }
        }
    }
    const TRACKER: &[u8; 20] = b"FastTracker v2.00   ";
    let tracker_end = padded.len().min(58);
    if let Some(dst) = padded.get_mut(38..tracker_end) {
        for (slot, &byte) in dst.iter_mut().zip(TRACKER.iter()) {
            *slot = byte;
        }
    }
    padded
}

fn sine_wave(period_frames: usize, repeats: usize) -> Vec<f32> {
    if period_frames == 0 {
        return Vec::new();
    }
    let total = period_frames.saturating_mul(repeats);
    let period_f = usize_to_f64(period_frames);
    (0..total)
        .map(|i| {
            let phase = (usize_to_f64(i % period_frames) / period_f) * std::f64::consts::PI * 2.0;
            let raw = round_i32(phase.sin() * 96.0);
            f64_to_f32(f64::from(raw) / 128.0)
        })
        .collect()
}

fn square_wave(period_frames: usize, repeats: usize) -> Vec<f32> {
    if period_frames == 0 {
        return Vec::new();
    }
    let total = period_frames.saturating_mul(repeats);
    let half = period_frames / 2;
    (0..total)
        .map(|i| {
            if (i % period_frames) < half {
                96.0_f32 / 128.0_f32
            } else {
                -96.0_f32 / 128.0_f32
            }
        })
        .collect()
}

fn tone_loop() -> Vec<f32> {
    sine_wave(32, 64)
}

/// 2,048-frame 8-bit square loop (`±96/128`, period 32).
#[must_use]
pub fn square_loop() -> Vec<f32> {
    square_wave(32, 64)
}

/// # Errors
/// Fails if `options.volume` or `data` violates [`Sample::new`].
pub fn make_sample(data: &[f32], options: SampleOptions) -> Result<Sample, String> {
    let volume = SampleVolume::new(options.volume).map_err(|e| e.to_string())?;
    Sample::new(SampleParts {
        name: Box::from("s"),
        data: data.to_vec().into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: options.loop_,
        volume,
        panning: Some(options.panning),
        tuning: Tuning::Relative {
            relative_note: 0,
            finetune: 0,
        },
    })
    .map_err(|e| e.to_string())
}

/// # Errors
/// Fails if `samples` violates [`Instrument::new`].
pub fn make_instrument(
    samples: Vec<Sample>,
    options: InstrumentOptions,
) -> Result<Instrument, String> {
    Instrument::new(InstrumentParts {
        name: Box::from("inst"),
        samples: samples.into_boxed_slice(),
        keymap: [0; KEYMAP_NOTES],
        volume_envelope: options.volume_envelope,
        panning_envelope: options.panning_envelope,
        vibrato_type: options.vibrato_type.unwrap_or(VibratoType::Sine),
        vibrato_sweep: options.vibrato_sweep,
        vibrato_depth: options.vibrato_depth,
        vibrato_rate: options.vibrato_rate,
        fadeout: options.fadeout,
    })
    .map_err(|e| e.to_string())
}

/// # Errors
/// Fails if `rows`/`channels` are invalid or a cell lies out of bounds.
pub fn build_pattern(rows: u16, channels: u8, entries: &[CellTuple]) -> Result<Pattern, String> {
    pattern_of(rows, channels, entries)
}

/// Linear-frequency XM (defaults: speed 4, tempo 125).
///
/// # Errors
/// Fails if any field violates [`Module::new`].
pub fn build_xm_module(options: XmModuleOptions) -> Result<Module, String> {
    let channels = ChannelCount::new(options.channels).map_err(|e| e.to_string())?;
    let orders = NonEmptyVec::try_from_vec(options.orders).map_err(|e| e.to_string())?;
    let speed_raw = options.default_speed.unwrap_or(4);
    let default_speed =
        NonZeroU8::new(speed_raw).ok_or_else(|| String::from("default_speed must be non-zero"))?;
    let default_tempo =
        Tempo::new(options.default_tempo.unwrap_or(125.0)).map_err(|e| e.to_string())?;
    let global_volume = GlobalVolume::new(64).map_err(|e| e.to_string())?;
    let amplification = Amplification::new(1.0).map_err(|e| e.to_string())?;
    Module::new(ModuleParts {
        format: ModuleFormat::Xm,
        rules: fast_tracker_rules(FrequencyModel::Linear),
        title: Box::from("ft2 crafted"),
        tracker: Box::from("FastTracker v2.00"),
        channels,
        channel_pans: None,
        orders,
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: options.patterns.into_boxed_slice(),
        instruments: options.instruments.into_boxed_slice(),
        default_speed,
        default_tempo,
        global_volume,
        amplification,
    })
    .map_err(|e| e.to_string())
}

fn forward_sample(data: &[f32], loop_len: u32) -> Result<Sample, String> {
    make_sample(
        data,
        SampleOptions {
            loop_: sample_loop(LoopKind::Forward, 0, loop_len)?,
            volume: 64.0,
            panning: 128,
        },
    )
}

/// Builds all 11 crafted XM corpus families.
///
/// # Errors
/// Fails if building any family module fails.
pub fn xm_families() -> Result<Vec<XmFamily>, String> {
    let square = square_loop();
    let tone = tone_loop();

    let f1 = XmFamily {
        name: String::from("A1 notes without instrument and bare instruments"),
        measure: Measure::Envelope,
        module: build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0],
            default_speed: Some(4),
            default_tempo: None,
            instruments: vec![make_instrument(
                vec![forward_sample(&square, 2048)?],
                InstrumentOptions {
                    volume_envelope: Some(envelope_of(&[(0, ENVELOPE_MAX), (8, 24)], None, None)?),
                    fadeout: 4096,
                    ..InstrumentOptions::default()
                },
            )?],
            patterns: vec![build_pattern(
                8,
                2,
                &[
                    (0, 0, C4, 1, 0, Effect::SetVolume.as_u8(), 16),
                    (1, 0, E4, 0, 0, 0, 0),
                    (3, 0, 0, 1, 0, 0, 0),
                    (5, 0, G4, 0, 0, 0, 0),
                    (6, 0, KEY_OFF_NOTE, 1, 0, 0, 0),
                ],
            )?],
        })?,
        sides: None,
    };

    let f2 = XmFamily {
        name: String::from("A2 K00 beside a note and EDx delayed volume"),
        measure: Measure::Envelope,
        module: build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0],
            default_speed: Some(6),
            default_tempo: None,
            instruments: vec![make_instrument(
                vec![forward_sample(&square, 2048)?],
                InstrumentOptions::default(),
            )?],
            patterns: vec![build_pattern(
                6,
                2,
                &[
                    (0, 0, C4, 1, 0, 0, 0),
                    (1, 0, E4, 0, 0x20, Effect::KeyOff.as_u8(), 0),
                    (2, 0, G4, 1, 0, Effect::KeyOff.as_u8(), 0),
                    (
                        3,
                        0,
                        E4,
                        1,
                        0x18,
                        Effect::Extended.as_u8(),
                        (Extended::Delay.as_u8() << 4) | 3,
                    ),
                    (5, 0, C4, 0, 0, Effect::KeyOff.as_u8(), 0),
                ],
            )?],
        })?,
        sides: None,
    };

    let f3 = XmFamily {
        name: String::from("A3 Bxx after Dxy and Dxy past row 63"),
        measure: Measure::Envelope,
        module: build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0, 1, 2],
            default_speed: Some(4),
            default_tempo: None,
            instruments: vec![make_instrument(
                vec![forward_sample(&square, 2048)?],
                InstrumentOptions::default(),
            )?],
            patterns: vec![
                build_pattern(
                    4,
                    2,
                    &[
                        (0, 0, C4, 1, 0, Effect::PatternBreak.as_u8(), 0x03),
                        (0, 1, 0, 0, 0, Effect::Jump.as_u8(), 1),
                    ],
                )?,
                build_pattern(
                    4,
                    2,
                    &[
                        (0, 0, E4, 1, 0, 0, 0),
                        (1, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0x64),
                        (3, 0, KEY_OFF_NOTE, 0, 0, 0, 0),
                    ],
                )?,
                build_pattern(
                    4,
                    2,
                    &[(0, 0, G4, 1, 0, 0, 0), (2, 0, KEY_OFF_NOTE, 0, 0, 0, 0)],
                )?,
            ],
        })?,
        sides: None,
    };

    let f4 = XmFamily {
        name: String::from("A4 FT2 panning law and Px shift"),
        measure: Measure::Envelope,
        module: build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0],
            default_speed: Some(4),
            default_tempo: None,
            instruments: vec![make_instrument(
                vec![forward_sample(&square, 2048)?],
                InstrumentOptions::default(),
            )?],
            patterns: vec![build_pattern(
                6,
                2,
                &[
                    (0, 0, C4, 1, 0xcf, 0, 0),
                    (2, 0, 0, 0, 0, Effect::SetPan.as_u8(), 0xff),
                    (4, 0, KEY_OFF_NOTE, 0, 0, 0, 0),
                ],
            )?],
        })?,
        sides: None,
    };

    let mut a5_cells = Vec::with_capacity(12);
    a5_cells.push((0, 0, C4, 1, 0, Effect::Vibrato.as_u8(), 0x88));
    for row in 1..12_u16 {
        a5_cells.push((row, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x88));
    }
    let f5 = XmFamily {
        name: String::from("A5 auto-vibrato and first-tick vibrato hold"),
        measure: Measure::Pitch,
        module: build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0],
            default_speed: Some(3),
            default_tempo: None,
            instruments: vec![make_instrument(
                vec![forward_sample(&tone, 2048)?],
                InstrumentOptions {
                    vibrato_type: Some(VibratoType::RampDown),
                    vibrato_sweep: 0,
                    vibrato_depth: 12,
                    vibrato_rate: 32,
                    ..InstrumentOptions::default()
                },
            )?],
            patterns: vec![build_pattern(12, 2, &a5_cells)?],
        })?,
        sides: None,
    };

    let f6 = XmFamily {
        name: String::from("A6 multi-retrig counter, R6y, and E90/E9x envelope restart"),
        measure: Measure::Envelope,
        module: build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0],
            default_speed: Some(4),
            default_tempo: None,
            instruments: vec![
                make_instrument(
                    vec![forward_sample(&square, 2048)?],
                    InstrumentOptions::default(),
                )?,
                make_instrument(
                    vec![forward_sample(&square, 2048)?],
                    InstrumentOptions {
                        volume_envelope: Some(envelope_of(
                            &[(0, ENVELOPE_MAX), (2, 8)],
                            None,
                            None,
                        )?),
                        ..InstrumentOptions::default()
                    },
                )?,
            ],
            patterns: vec![build_pattern(
                8,
                2,
                &[
                    (0, 0, C4, 1, 0, Effect::MultiRetrig.as_u8(), 0x61),
                    (1, 0, C4, 1, 0x20, Effect::MultiRetrig.as_u8(), 0xc2),
                    (2, 0, 0, 0, 0, Effect::MultiRetrig.as_u8(), 0xc2),
                    (4, 0, E4, 2, 0, 0, 0),
                    (
                        5,
                        0,
                        0,
                        0,
                        0,
                        Effect::Extended.as_u8(),
                        Extended::Retrig.as_u8() << 4,
                    ),
                    (
                        6,
                        0,
                        0,
                        0,
                        0,
                        Effect::Extended.as_u8(),
                        (Extended::Retrig.as_u8() << 4) | 2,
                    ),
                ],
            )?],
        })?,
        sides: None,
    };

    let f7 = XmFamily {
        name: String::from("A7 envelope loop-end sustain release and E6x next-pattern row"),
        measure: Measure::Envelope,
        module: build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0, 1],
            default_speed: Some(3),
            default_tempo: None,
            instruments: vec![make_instrument(
                vec![forward_sample(&square, 2048)?],
                InstrumentOptions {
                    volume_envelope: Some(envelope_of(
                        &[(0, ENVELOPE_MAX), (2, 48), (4, ENVELOPE_MAX), (7, 0)],
                        Some(2),
                        Some((1, 2)),
                    )?),
                    ..InstrumentOptions::default()
                },
            )?],
            patterns: vec![
                build_pattern(
                    6,
                    2,
                    &[
                        (0, 0, C4, 1, 0, 0, 0),
                        (
                            2,
                            0,
                            KEY_OFF_NOTE,
                            0,
                            0,
                            Effect::Extended.as_u8(),
                            Extended::Loop.as_u8() << 4,
                        ),
                        (
                            4,
                            0,
                            0,
                            0,
                            0,
                            Effect::Extended.as_u8(),
                            (Extended::Loop.as_u8() << 4) | 1,
                        ),
                    ],
                )?,
                build_pattern(
                    6,
                    2,
                    &[
                        (0, 0, G4, 1, 0, 0, 0),
                        (1, 0, G4, 1, 0, 0, 0),
                        (3, 0, E4, 1, 0, 0, 0),
                    ],
                )?,
            ],
        })?,
        sides: None,
    };

    let f8 = XmFamily {
        name: String::from("A8 sample offset past loop stops and tremor holds on tick 0"),
        measure: Measure::Envelope,
        module: build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0],
            default_speed: Some(3),
            default_tempo: None,
            instruments: vec![make_instrument(
                vec![forward_sample(&square, 512)?],
                InstrumentOptions::default(),
            )?],
            patterns: vec![build_pattern(
                6,
                2,
                &[
                    (0, 0, C4, 1, 0, Effect::SampleOffset.as_u8(), 0x04),
                    (2, 0, E4, 1, 0, Effect::Tremor.as_u8(), 0x11),
                    (3, 0, 0, 0, 0, Effect::Tremor.as_u8(), 0x11),
                    (4, 0, 0, 0, 0, Effect::Tremor.as_u8(), 0x11),
                ],
            )?],
        })?,
        sides: None,
    };

    let f9 = XmFamily {
        name: String::from("quick gain ramp on slow-tempo cuts"),
        measure: Measure::Envelope,
        module: build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0],
            default_speed: Some(1),
            default_tempo: Some(32.0),
            instruments: vec![make_instrument(
                vec![forward_sample(&square, 2048)?],
                InstrumentOptions::default(),
            )?],
            patterns: vec![build_pattern(
                8,
                2,
                &[
                    (0, 0, C4, 1, 0, 0, 0),
                    (1, 0, KEY_OFF_NOTE, 0, 0, 0, 0),
                    (2, 0, E4, 1, 0, 0, 0),
                    (3, 0, KEY_OFF_NOTE, 0, 0, 0, 0),
                    (4, 0, G4, 1, 0, 0, 0),
                    (5, 0, KEY_OFF_NOTE, 0, 0, 0, 0),
                    (6, 0, C4, 1, 0, 0, 0),
                    (7, 0, KEY_OFF_NOTE, 0, 0, 0, 0),
                ],
            )?],
        })?,
        sides: None,
    };

    let mut ramp_vib_cells = vec![
        (
            0,
            0,
            C4,
            1,
            0,
            Effect::Extended.as_u8(),
            (Extended::VibratoWave.as_u8() << 4) | 1,
        ),
        (1, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x48),
    ];
    for row in 2..=6_u16 {
        ramp_vib_cells.push((row, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00));
    }
    ramp_vib_cells.push((7, 0, C4, 1, 0, Effect::Vibrato.as_u8(), 0x00));
    for row in 8..=10_u16 {
        ramp_vib_cells.push((row, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00));
    }
    ramp_vib_cells.push((11, 1, 0, 0, 0, Effect::PatternBreak.as_u8(), 0x00));

    let f10 = XmFamily {
        name: String::from(RAMP_VIBRATO),
        measure: Measure::Pitch,
        module: build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0],
            default_speed: Some(6),
            default_tempo: None,
            instruments: vec![make_instrument(
                vec![forward_sample(&tone, 2048)?],
                InstrumentOptions::default(),
            )?],
            patterns: vec![build_pattern(12, 2, &ramp_vib_cells)?],
        })?,
        sides: None,
    };

    let mut ramp_trem_cells = vec![
        (
            0,
            0,
            C4,
            1,
            0x30,
            Effect::Extended.as_u8(),
            (Extended::TremoloWave.as_u8() << 4) | 1,
        ),
        (1, 0, 0, 0, 0, Effect::Tremolo.as_u8(), 0x48),
    ];
    for row in 2..=6_u16 {
        ramp_trem_cells.push((row, 0, 0, 0, 0, Effect::Tremolo.as_u8(), 0x00));
    }
    ramp_trem_cells.push((7, 0, C4, 0, 0x30, Effect::Vibrato.as_u8(), 0x81));
    for row in 8..=12_u16 {
        ramp_trem_cells.push((row, 0, 0, 0, 0, Effect::Tremolo.as_u8(), 0x00));
    }
    ramp_trem_cells.push((13, 1, 0, 0, 0, Effect::PatternBreak.as_u8(), 0x00));

    let f11 = XmFamily {
        name: String::from(RAMP_TREMOLO),
        measure: Measure::Envelope,
        module: build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0],
            default_speed: Some(6),
            default_tempo: None,
            instruments: vec![make_instrument(
                vec![forward_sample(&tone, 2048)?],
                InstrumentOptions::default(),
            )?],
            patterns: vec![build_pattern(14, 2, &ramp_trem_cells)?],
        })?,
        sides: None,
    };

    Ok(vec![f1, f2, f3, f4, f5, f6, f7, f8, f9, f10, f11])
}

/// Standalone FT2 glissando (`E31`) family (outside the corpus).
///
/// # Errors
/// Fails if building the module fails.
pub fn glissando_family() -> Result<XmFamily, String> {
    let tone = tone_loop();
    Ok(XmFamily {
        name: String::from(GLISSANDO),
        measure: Measure::Pitch,
        module: build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0],
            default_speed: Some(6),
            default_tempo: None,
            instruments: vec![make_instrument(
                vec![forward_sample(&tone, 2048)?],
                InstrumentOptions::default(),
            )?],
            patterns: vec![build_pattern(
                17,
                2,
                &[
                    (
                        0,
                        0,
                        C4,
                        1,
                        0,
                        Effect::Extended.as_u8(),
                        (Extended::Glissando.as_u8() << 4) | 1,
                    ),
                    (1, 0, C5, 0, 0, Effect::TonePorta.as_u8(), 6),
                    (2, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0),
                    (3, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0),
                    (5, 0, 0, 0, 0, Effect::TonePortaVolSlide.as_u8(), 0),
                    (6, 0, 0, 0, 0, Effect::TonePortaVolSlide.as_u8(), 0),
                    (8, 0, E4, 0, 0, Effect::TonePorta.as_u8(), 6),
                    (9, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0),
                    (10, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0),
                    (
                        12,
                        0,
                        0,
                        0,
                        0,
                        Effect::Extended.as_u8(),
                        Extended::Glissando.as_u8() << 4,
                    ),
                    (13, 0, C4, 0, 0, Effect::TonePorta.as_u8(), 6),
                    (14, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0),
                    (16, 1, 0, 0, 0, Effect::PatternBreak.as_u8(), 0x00),
                ],
            )?],
        })?,
        sides: None,
    })
}

/// Standalone FT2 arpeggio (`0xy` / `EE1`) family (outside the corpus).
///
/// # Errors
/// Fails if building the module fails.
pub fn arpeggio_family() -> Result<XmFamily, String> {
    let tone = tone_loop();
    Ok(XmFamily {
        name: String::from(ARPEGGIO),
        measure: Measure::Pitch,
        module: build_xm_module(XmModuleOptions {
            channels: 3,
            orders: vec![0],
            default_speed: Some(6),
            default_tempo: None,
            instruments: vec![make_instrument(
                vec![forward_sample(&tone, 2048)?],
                InstrumentOptions::default(),
            )?],
            patterns: vec![build_pattern(
                9,
                3,
                &[
                    (0, 0, C5, 1, 0, Effect::Arpeggio.as_u8(), 0x47),
                    (1, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
                    (2, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x37),
                    (2, 1, 0, 0, 0, Effect::SpeedTempo.as_u8(), 3),
                    (3, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x37),
                    (4, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x5c),
                    (4, 1, 0, 0, 0, Effect::SpeedTempo.as_u8(), 4),
                    (5, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
                    (5, 1, 0, 0, 0, Effect::SpeedTempo.as_u8(), 5),
                    (6, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
                    (6, 1, 0, 0, 0, Effect::SpeedTempo.as_u8(), 20),
                    (7, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
                    (7, 1, 0, 0, 0, Effect::SpeedTempo.as_u8(), 5),
                    (
                        7,
                        2,
                        0,
                        0,
                        0,
                        Effect::Extended.as_u8(),
                        (Extended::PatternDelay.as_u8() << 4) | 1,
                    ),
                    (8, 1, 0, 0, 0, Effect::PatternBreak.as_u8(), 0x00),
                ],
            )?],
        })?,
        sides: None,
    })
}
