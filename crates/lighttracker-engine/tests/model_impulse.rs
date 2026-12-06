use core::num::NonZeroU8;

use lighttracker_engine::{
    Amplification, AutoVibrato, ChannelCount, DuplicateAction, DuplicateCheck, EnvelopePoint,
    EnvelopeValue, FilterMacro, FrequencyModel, GlobalVolume, IMPULSE_CHANNELS, IMPULSE_NOTES,
    Impulse, ImpulseChannel, ImpulseEnvelope, ImpulseEnvelopeParts, ImpulseField, ImpulseFlags,
    ImpulseInstrument, ImpulseInstrumentParts, ImpulseMacros, ImpulseModelError, ImpulsePan,
    ImpulseParts, ImpulseSample, ImpulseSampleParts, ImpulseSong, ImpulseVibratoWave, Instrument,
    InstrumentParts, KEYMAP_NOTES, KeyboardEntry, MiddleCRate, Module, ModuleFormat, ModuleParts,
    NewNoteAction, NonEmptyVec, Pattern, PatternRows, PitchEnvelopeTarget, PlaybackRules, Sample,
    SampleLoop, SampleParts, SampleVolume, SongModelError, Tempo, Tuning, VibratoType,
};

fn instrument_of(name: &str, frames: usize) -> Result<Instrument, String> {
    instrument_holding(name, vec![sample_of(name, frames)?])
}

fn sample_of(name: &str, frames: usize) -> Result<Sample, String> {
    Sample::new(SampleParts {
        name: Box::from(name),
        data: vec![0.25_f32; frames].into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: SampleLoop::None,
        volume: SampleVolume::new(64.0).map_err(|err| err.to_string())?,
        panning: None,
        tuning: Tuning::MiddleC {
            rate: MiddleCRate::new(8_363.0).map_err(|err| err.to_string())?,
        },
    })
    .map_err(|err| err.to_string())
}

fn instrument_holding(name: &str, samples: Vec<Sample>) -> Result<Instrument, String> {
    Instrument::new(InstrumentParts {
        name: Box::from(name),
        samples: samples.into_boxed_slice(),
        keymap: [0; KEYMAP_NOTES],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    })
    .map_err(|err| err.to_string())
}

fn parts_of(instruments: Vec<Instrument>) -> Result<ModuleParts, String> {
    parts_in(ModuleFormat::It, instruments)
}

fn parts_in(format: ModuleFormat, instruments: Vec<Instrument>) -> Result<ModuleParts, String> {
    let channels = ChannelCount::new(4).map_err(|err| err.to_string())?;
    let rows = PatternRows::new(64).map_err(|err| err.to_string())?;
    let pattern = Pattern::new(rows, channels, vec![0_u8; 64 * 4 * 5].into_boxed_slice())
        .map_err(|err| err.to_string())?;
    Ok(ModuleParts {
        format,
        rules: PlaybackRules::fast_tracker(FrequencyModel::Linear),
        title: Box::from("impulse"),
        tracker: Box::from("Impulse Tracker 2.14"),
        channels,
        channel_pans: None,
        orders: NonEmptyVec::from_head_and_tail(0_u8, Vec::new()),
        sequence_ends: Box::from([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: Box::from([pattern]),
        instruments: instruments.into_boxed_slice(),
        default_speed: NonZeroU8::MIN,
        default_tempo: Tempo::new(125.0).map_err(|err| err.to_string())?,
        global_volume: GlobalVolume::new(64).map_err(|err| err.to_string())?,
        amplification: Amplification::new(1.0).map_err(|err| err.to_string())?,
    })
}

fn sample_parts() -> ImpulseSampleParts {
    ImpulseSampleParts {
        global_volume: 64,
        pan: None,
        sustain_loop: SampleLoop::None,
        auto_vibrato: AutoVibrato {
            wave: ImpulseVibratoWave::Sine,
            speed: 0,
            depth: 0,
            rate: 0,
        },
    }
}

fn instrument_parts() -> ImpulseInstrumentParts {
    ImpulseInstrumentParts {
        name: Box::from("pad"),
        new_note_action: NewNoteAction::Cut,
        duplicate_check: DuplicateCheck::Off,
        duplicate_action: DuplicateAction::Cut,
        fadeout: 0,
        pitch_pan_separation: 0,
        pitch_pan_center: 60,
        global_volume: 128,
        pan: None,
        volume_swing: 0,
        pan_swing: 0,
        filter_cutoff: None,
        filter_resonance: None,
        keyboard: [KeyboardEntry {
            note: 60,
            sample: 1,
        }; IMPULSE_NOTES],
        volume_envelope: None,
        pan_envelope: None,
        pitch_envelope: None,
        pitch_envelope_target: PitchEnvelopeTarget::Pitch,
    }
}

fn envelope_parts(ticks: &[u16]) -> Result<ImpulseEnvelopeParts, String> {
    let value = EnvelopeValue::new(32).map_err(|err| err.to_string())?;
    let nodes = ticks
        .iter()
        .map(|&tick| EnvelopePoint { tick, value })
        .collect();
    Ok(ImpulseEnvelopeParts {
        nodes: NonEmptyVec::try_from_vec(nodes).map_err(|err| err.to_string())?,
        enabled: true,
        loop_nodes: None,
        sustain_nodes: None,
        carry: false,
    })
}

fn song() -> ImpulseSong {
    let center = ImpulsePan::new(32).unwrap_or_else(|_| unreachable!("32 is a pan position"));
    ImpulseSong {
        flags: ImpulseFlags {
            stereo: true,
            linear_slides: true,
            old_effects: false,
            compatible_gxx: false,
        },
        macros: ImpulseMacros::default(),
        global_volume: 128,
        mix_volume: 48,
        separation: 128,
        channels: [ImpulseChannel {
            pan: center,
            volume: 64,
            enabled: true,
        }; IMPULSE_CHANNELS],
    }
}

fn samples_of(count: usize) -> Result<Box<[ImpulseSample]>, String> {
    (0..count)
        .map(|_| ImpulseSample::new(sample_parts()).map_err(|err| err.to_string()))
        .collect()
}

#[test]
fn a_default_pan_is_a_position_or_surround() -> Result<(), String> {
    for raw in [0_u8, 32, 64] {
        let pan = ImpulsePan::new(raw).map_err(|err| err.to_string())?;
        assert_eq!((pan.get(), pan.position()), (raw, Some(raw)));
    }
    let surround = ImpulsePan::new(100).map_err(|err| err.to_string())?;
    assert_eq!((surround.get(), surround.position()), (100, None));
    for raw in [65_u8, 99, 101, 255] {
        assert_eq!(
            ImpulsePan::new(raw),
            Err(ImpulseModelError::PanOutOfRange(raw))
        );
    }
    Ok(())
}

#[test]
fn a_sample_global_volume_stops_at_64() -> Result<(), String> {
    let full = ImpulseSample::new(sample_parts()).map_err(|err| err.to_string())?;
    assert_eq!(full.parts().global_volume, 64);
    assert_eq!(
        ImpulseSample::new(ImpulseSampleParts {
            global_volume: 65,
            ..sample_parts()
        }),
        Err(ImpulseModelError::OutOfRange(
            ImpulseField::SampleGlobalVolume,
            65
        ))
    );
    Ok(())
}

#[test]
fn an_envelope_holds_25_nodes_from_tick_0_and_loops_inside_them() -> Result<(), String> {
    let ticks: Vec<u16> = (0..25).map(|tick| tick * 4).collect();
    let full = ImpulseEnvelope::new(envelope_parts(&ticks)?).map_err(|err| err.to_string())?;
    assert_eq!(full.nodes().len(), 25);
    let past: Vec<u16> = (0..26).collect();
    assert_eq!(
        ImpulseEnvelope::new(envelope_parts(&past)?),
        Err(ImpulseModelError::TooManyEnvelopeNodes(26))
    );
    assert_eq!(
        ImpulseEnvelope::new(envelope_parts(&[1, 5])?),
        Err(ImpulseModelError::EnvelopeTicksOutOfOrder(0))
    );
    assert_eq!(
        ImpulseEnvelope::new(envelope_parts(&[0, 5, 4])?),
        Err(ImpulseModelError::EnvelopeTicksOutOfOrder(2))
    );
    let held = ImpulseEnvelope::new(ImpulseEnvelopeParts {
        loop_nodes: Some((0, 2)),
        sustain_nodes: Some((1, 1)),
        carry: true,
        ..envelope_parts(&[0, 5, 5])?
    })
    .map_err(|err| err.to_string())?;
    let bounds =
        |span: Option<lighttracker_engine::EnvelopeLoop>| span.map(|s| (s.start(), s.end()));
    assert_eq!(
        (bounds(held.loop_range()), bounds(held.sustain_loop())),
        (Some((0, 2)), Some((1, 1)))
    );
    assert!(held.enabled() && held.carry());
    for (loop_nodes, sustain_nodes, refused) in [
        (
            Some((1, 0)),
            None,
            ImpulseModelError::EnvelopeLoopInvalid(1, 0, 3),
        ),
        (
            Some((0, 3)),
            None,
            ImpulseModelError::EnvelopeLoopInvalid(0, 3, 3),
        ),
        (
            None,
            Some((2, 1)),
            ImpulseModelError::EnvelopeSustainInvalid(2, 1, 3),
        ),
        (
            None,
            Some((3, 3)),
            ImpulseModelError::EnvelopeSustainInvalid(3, 3, 3),
        ),
    ] {
        assert_eq!(
            ImpulseEnvelope::new(ImpulseEnvelopeParts {
                loop_nodes,
                sustain_nodes,
                ..envelope_parts(&[0, 5, 9])?
            }),
            Err(refused)
        );
    }
    Ok(())
}

#[test]
fn an_instrument_keeps_impulse_tracker_ranges() -> Result<(), String> {
    let edges = [
        ImpulseInstrumentParts {
            fadeout: 1024,
            pitch_pan_separation: -32,
            pitch_pan_center: 119,
            volume_swing: 100,
            pan_swing: 64,
            filter_cutoff: Some(127),
            filter_resonance: Some(127),
            ..instrument_parts()
        },
        ImpulseInstrumentParts {
            pitch_pan_separation: 32,
            pitch_pan_center: 0,
            global_volume: 0,
            filter_cutoff: Some(0),
            filter_resonance: Some(0),
            ..instrument_parts()
        },
    ];
    for parts in edges {
        ImpulseInstrument::new(parts).map_err(|err| err.to_string())?;
    }
    let past = [
        (
            ImpulseField::Fadeout,
            1025,
            ImpulseInstrumentParts {
                fadeout: 1025,
                ..instrument_parts()
            },
        ),
        (
            ImpulseField::PitchPanSeparation,
            -33,
            ImpulseInstrumentParts {
                pitch_pan_separation: -33,
                ..instrument_parts()
            },
        ),
        (
            ImpulseField::PitchPanSeparation,
            33,
            ImpulseInstrumentParts {
                pitch_pan_separation: 33,
                ..instrument_parts()
            },
        ),
        (
            ImpulseField::PitchPanCenter,
            120,
            ImpulseInstrumentParts {
                pitch_pan_center: 120,
                ..instrument_parts()
            },
        ),
        (
            ImpulseField::InstrumentGlobalVolume,
            129,
            ImpulseInstrumentParts {
                global_volume: 129,
                ..instrument_parts()
            },
        ),
        (
            ImpulseField::VolumeSwing,
            101,
            ImpulseInstrumentParts {
                volume_swing: 101,
                ..instrument_parts()
            },
        ),
        (
            ImpulseField::PanSwing,
            65,
            ImpulseInstrumentParts {
                pan_swing: 65,
                ..instrument_parts()
            },
        ),
        (
            ImpulseField::FilterCutoff,
            128,
            ImpulseInstrumentParts {
                filter_cutoff: Some(128),
                ..instrument_parts()
            },
        ),
        (
            ImpulseField::FilterResonance,
            128,
            ImpulseInstrumentParts {
                filter_resonance: Some(128),
                ..instrument_parts()
            },
        ),
    ];
    for (field, value, parts) in past {
        assert_eq!(
            ImpulseInstrument::new(parts),
            Err(ImpulseModelError::OutOfRange(field, value))
        );
    }
    Ok(())
}

#[test]
fn a_module_carries_impulse_parts_that_fit_its_samples() -> Result<(), String> {
    let shared = parts_of(vec![instrument_of("kick", 8)?, instrument_of("snare", 8)?])?;
    assert_eq!(
        Module::new(shared.clone()).map(|_| ()),
        Err(SongModelError::ImpulsePartsMissing)
    );
    assert_eq!(
        Module::new_impulse(
            shared.clone(),
            ImpulseParts {
                song: song(),
                samples: samples_of(1)?,
                instruments: None,
            }
        )
        .map(|_| ()),
        Err(SongModelError::Impulse(
            ImpulseModelError::SampleCountMismatch(1, 2)
        ))
    );
    let mut keyboard = [KeyboardEntry {
        note: 60,
        sample: 2,
    }; IMPULSE_NOTES];
    if let Some(key) = keyboard.get_mut(7) {
        key.sample = 3;
    }
    let past_last = ImpulseInstrument::new(ImpulseInstrumentParts {
        keyboard,
        ..instrument_parts()
    })
    .map_err(|err| err.to_string())?;
    // Sample index past sample count is valid (IT empty slot = silence).
    assert_eq!(
        Module::new_impulse(
            shared.clone(),
            ImpulseParts {
                song: song(),
                samples: samples_of(2)?,
                instruments: Some(Box::new([Some(past_last)])),
            }
        )
        .map(|_| ()),
        Ok(())
    );

    let silent_key = [KeyboardEntry {
        note: 60,
        sample: 0,
    }; IMPULSE_NOTES];
    let instruments: Box<[Option<ImpulseInstrument>]> = [
        instrument_parts(),
        ImpulseInstrumentParts {
            keyboard: silent_key,
            ..instrument_parts()
        },
    ]
    .into_iter()
    .map(|parts| {
        ImpulseInstrument::new(parts)
            .map(Some)
            .map_err(|err| err.to_string())
    })
    .collect::<Result<_, _>>()?;
    let played = Module::new_impulse(
        shared.clone(),
        ImpulseParts {
            song: song(),
            samples: samples_of(2)?,
            instruments: Some(instruments),
        },
    )
    .map_err(|err| err.to_string())?;
    let impulse = played.impulse().ok_or("the parts were attached")?;
    assert_eq!(impulse.samples().len(), 2);
    assert_eq!(
        impulse
            .instruments()
            .map(<[Option<ImpulseInstrument>]>::len),
        Some(2)
    );
    assert!(played.bit_eq(&played.clone()));

    let sample_mode = Module::new_impulse(
        shared,
        ImpulseParts {
            song: song(),
            samples: samples_of(2)?,
            instruments: None,
        },
    )
    .map_err(|err| err.to_string())?;
    assert_eq!(sample_mode.impulse().map(Impulse::instruments), Some(None));
    assert!(!sample_mode.bit_eq(&played));
    Ok(())
}

#[test]
fn the_filter_macros_set_values_up_to_127() -> Result<(), String> {
    let shared = parts_of(vec![instrument_of("kick", 8)?])?;
    let attach = |macros: ImpulseMacros| -> Result<Result<(), SongModelError>, String> {
        Ok(Module::new_impulse(
            shared.clone(),
            ImpulseParts {
                song: ImpulseSong { macros, ..song() },
                samples: samples_of(1)?,
                instruments: None,
            },
        )
        .map(|_| ()))
    };
    let defaults = ImpulseMacros::default();
    assert_eq!(
        (
            defaults.parametered.first(),
            defaults.fixed.get(15),
            defaults.fixed.get(16)
        ),
        (
            Some(&Some(FilterMacro::Cutoff(None))),
            Some(&Some(FilterMacro::Resonance(Some(120)))),
            Some(&None)
        )
    );
    assert_eq!(attach(defaults)?, Ok(()));
    assert_eq!(attach(ImpulseMacros::NONE)?, Ok(()));
    for (setting, field) in [
        (FilterMacro::Cutoff(Some(128)), ImpulseField::FilterCutoff),
        (
            FilterMacro::Resonance(Some(128)),
            ImpulseField::FilterResonance,
        ),
    ] {
        let mut macros = ImpulseMacros::NONE;
        if let Some(slot) = macros.fixed.get_mut(3) {
            *slot = Some(setting);
        }
        assert_eq!(
            attach(macros)?,
            Err(SongModelError::Impulse(ImpulseModelError::OutOfRange(
                field, 128
            )))
        );
    }
    Ok(())
}

#[test]
fn only_an_impulse_tracker_module_of_single_sample_instruments_takes_the_parts()
-> Result<(), String> {
    let parts = || -> Result<ImpulseParts, String> {
        Ok(ImpulseParts {
            song: song(),
            samples: samples_of(1)?,
            instruments: None,
        })
    };
    let scream = parts_in(ModuleFormat::S3m, vec![instrument_of("kick", 8)?])?;
    assert_eq!(
        Module::new_impulse(scream, parts()?).map(|_| ()),
        Err(SongModelError::Impulse(
            ImpulseModelError::NotImpulseTracker(ModuleFormat::S3m)
        ))
    );
    let doubled = instrument_holding("kick", vec![sample_of("left", 8)?, sample_of("right", 8)?])?;
    assert_eq!(
        Module::new_impulse(parts_of(vec![doubled])?, parts()?).map(|_| ()),
        Err(SongModelError::Impulse(ImpulseModelError::NotSingleSample(
            0, 2
        )))
    );
    let mut quiet = song();
    if let Some(channel) = quiet.channels.get_mut(5) {
        channel.volume = 65;
    }
    assert_eq!(
        Module::new_impulse(
            parts_of(vec![instrument_of("kick", 8)?])?,
            ImpulseParts {
                song: quiet,
                ..parts()?
            }
        )
        .map(|_| ()),
        Err(SongModelError::Impulse(
            ImpulseModelError::ChannelVolumeOutOfRange(5, 65)
        ))
    );
    Ok(())
}

#[test]
fn an_instrument_table_holds_up_to_255_slots_and_ends_on_an_instrument() -> Result<(), String> {
    let shared = parts_of(vec![instrument_of("kick", 8)?])?;
    let pad = ImpulseInstrument::new(ImpulseInstrumentParts {
        keyboard: [KeyboardEntry {
            note: 60,
            sample: 1,
        }; IMPULSE_NOTES],
        ..instrument_parts()
    })
    .map_err(|err| err.to_string())?;
    let with_slots =
        |slots: Vec<Option<ImpulseInstrument>>| -> Result<Result<(), SongModelError>, String> {
            Ok(Module::new_impulse(
                shared.clone(),
                ImpulseParts {
                    song: song(),
                    samples: samples_of(1)?,
                    instruments: Some(slots.into_boxed_slice()),
                },
            )
            .map(|_| ()))
        };
    assert_eq!(with_slots(vec![Some(pad.clone()); 255])?, Ok(()));
    assert_eq!(
        with_slots(vec![Some(pad.clone()); 256])?,
        Err(SongModelError::Impulse(
            ImpulseModelError::TooManyInstruments(256)
        ))
    );
    assert_eq!(with_slots(vec![None, Some(pad.clone())])?, Ok(()));
    for ending in [vec![], vec![None], vec![Some(pad.clone()), None]] {
        assert_eq!(
            with_slots(ending)?,
            Err(SongModelError::Impulse(
                ImpulseModelError::LastInstrumentMissing
            ))
        );
    }
    Ok(())
}
