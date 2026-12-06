use core::num::{NonZeroU8, NonZeroU32};

use lighttracker_engine::{
    Amplification, BYTE_WORD_TABLE_LEN, CellField, CellWords, ChannelCount, ChannelPan,
    ClampedEnvelopePoints, DiagnosticsModelError, EFFECT_WORD_TABLE_LEN, Envelope, EnvelopePoint,
    EnvelopeValue, ExcessEnvelopePoints, FormatCellWords, FrequencyModel, GlobalVolume,
    ImpulseField, Instrument, InstrumentModelError, InstrumentParts, InvalidSampleLoopLength,
    InvalidVibratoTypeByte, KEYMAP_NOTES, KeymapOutOfRangeCount, LoopKind, LoopSpan,
    MAX_EXACT_F64_INT_U64, MiddleCRate, Module, ModuleFormat, ModuleParts, NonEmptyVec,
    OldXmVersion, OutOfRangeGlobalVolume, OutOfRangeImpulseValue, OutOfRangeOrderIndex,
    OutOfRangePatternRows, OutOfRangeSampleCount, OutOfRangeSampleRate, OutOfRangeSampleVolume,
    OutOfRangeSpeed, OutOfRangeTempo, OversizedByteCount, Parsed, Pattern, PatternCellCount,
    PatternRows, PlaybackRules, READ_FORMATS, Sample, SampleIndex, SampleLoop, SampleParts,
    SampleVolume, ShortHeaderBytes, SongModelError, SongTimeline, Tempo, Tuning, VibratoType,
    file_input_accept, opl_wave_step, order_after, read_formats_words, read_trackers_words,
    rows_of, song_title,
};

fn base_sample() -> Result<Sample, InstrumentModelError> {
    Sample::new(SampleParts {
        name: Box::from("lead"),
        data: Box::from([-0.0_f32, 0.5_f32, -1.0_f32, 1.0_f32]),
        right_data: None,
        opl: None,
        loop_: SampleLoop::None,
        volume: SampleVolume::new(63.75)?,
        panning: Some(128),
        tuning: Tuning::MiddleC {
            rate: MiddleCRate::new(12_544.5)?,
        },
    })
}

fn base_module_parts() -> Result<ModuleParts, SongModelError> {
    let channels = ChannelCount::new(4)?;
    let rows = PatternRows::new(4)?;
    let pattern = Pattern::new(rows, channels, vec![0_u8; 4 * 4 * 5].into_boxed_slice())?;
    Ok(ModuleParts {
        format: ModuleFormat::Xm,
        rules: PlaybackRules::fast_tracker(FrequencyModel::Linear),
        title: Box::from("  Song  "),
        tracker: Box::from("FastTracker v2.00"),
        channels,
        channel_pans: None,
        orders: NonEmptyVec::from_head_and_tail(0_u8, vec![1_u8, 0_u8]),
        sequence_ends: Box::from([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: Box::from([pattern]),
        instruments: Box::from([]),
        default_speed: NonZeroU8::MIN,
        default_tempo: Tempo::new(125.0)?,
        global_volume: GlobalVolume::new(64)?,
        amplification: Amplification::new(1.0)?,
    })
}

#[test]
fn instrument_and_sample_constructors_refuse_invalid_inputs() -> Result<(), String> {
    assert_eq!(
        NonEmptyVec::<u8>::try_from_vec(Vec::new()),
        Err(InstrumentModelError::EmptyList)
    );
    let non_empty = NonEmptyVec::from_head_and_tail(7_u8, vec![9_u8]);
    assert_eq!(*non_empty.first(), 7_u8);
    assert_eq!(non_empty.len().get(), 2);

    let len_ten = NonZeroU32::new(10).ok_or("10 is non-zero")?;
    assert_eq!(
        LoopSpan::new(u32::MAX - 5, len_ten),
        Err(InstrumentModelError::LoopEndOverflow(u32::MAX - 5, 10))
    );
    assert_eq!(
        SampleLoop::forward(u32::MAX - 5, len_ten),
        Err(InstrumentModelError::LoopEndOverflow(u32::MAX - 5, 10))
    );
    assert_eq!(
        SampleLoop::ping_pong(u32::MAX - 5, len_ten),
        Err(InstrumentModelError::LoopEndOverflow(u32::MAX - 5, 10))
    );
    let valid_loop = SampleLoop::forward(4, len_ten).map_err(|e| e.to_string())?;
    assert_eq!(valid_loop.kind(), LoopKind::Forward);
    assert!(valid_loop.span().is_some());
    let ping_pong_loop = SampleLoop::ping_pong(4, len_ten).map_err(|e| e.to_string())?;
    assert_eq!(ping_pong_loop.kind(), LoopKind::PingPong);
    assert!(ping_pong_loop.span().is_some());
    assert!(SampleLoop::None.span().is_none());

    assert_eq!(VibratoType::from_byte(0), Some(VibratoType::Sine));
    assert_eq!(VibratoType::from_byte(1), Some(VibratoType::Square));
    assert_eq!(VibratoType::from_byte(2), Some(VibratoType::RampDown));
    assert_eq!(VibratoType::from_byte(3), Some(VibratoType::RampUp));
    assert_eq!(VibratoType::from_byte(4), Some(VibratoType::Random));
    assert_eq!(VibratoType::from_byte(5), None);
    assert_eq!(VibratoType::from_byte(255), None);

    for bad_rate in [0.0, -0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(MiddleCRate::new(bad_rate).is_err());
    }
    assert!(MiddleCRate::new(4_294_967_295.0).is_ok());

    for bad_vol in [-0.01, 64.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(SampleVolume::new(bad_vol).is_err());
    }
    let neg_zero_vol = SampleVolume::new(-0.0).map_err(|e| e.to_string())?;
    let pos_zero_vol = SampleVolume::new(0.0).map_err(|e| e.to_string())?;
    assert!(!neg_zero_vol.bit_eq(pos_zero_vol));

    let sample = base_sample().map_err(|e| e.to_string())?;
    assert_eq!(
        Sample::new(SampleParts {
            name: Box::from("nan"),
            data: Box::from([0.0_f32, f32::NAN]),
            right_data: None,
            opl: None,
            loop_: SampleLoop::None,
            volume: pos_zero_vol,
            panning: None,
            tuning: sample.tuning(),
        })
        .err(),
        Some(InstrumentModelError::NonFiniteOrOutOfScaleSampleFrame(
            1,
            f32::NAN.to_bits()
        ))
    );
    assert_eq!(
        Sample::new(SampleParts {
            name: Box::from("loud"),
            data: Box::from([-1.01_f32]),
            right_data: None,
            opl: None,
            loop_: SampleLoop::None,
            volume: pos_zero_vol,
            panning: None,
            tuning: sample.tuning(),
        })
        .err(),
        Some(InstrumentModelError::NonFiniteOrOutOfScaleSampleFrame(
            0,
            (-1.01_f32).to_bits()
        ))
    );
    assert_eq!(
        Sample::new(SampleParts {
            name: Box::from("mismatch"),
            data: Box::from([0.0_f32, 0.25_f32]),
            right_data: Some(Box::from([0.0_f32])),
            opl: None,
            loop_: SampleLoop::None,
            volume: pos_zero_vol,
            panning: None,
            tuning: sample.tuning(),
        })
        .err(),
        Some(InstrumentModelError::StereoSampleLengthMismatch(2, 1))
    );
    for bad_frame in [1.5_f32, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(
            Sample::new(SampleParts {
                name: Box::from("bad-left"),
                data: Box::from([bad_frame]),
                right_data: None,
                opl: None,
                loop_: SampleLoop::None,
                volume: pos_zero_vol,
                panning: None,
                tuning: sample.tuning(),
            })
            .err(),
            Some(InstrumentModelError::NonFiniteOrOutOfScaleSampleFrame(
                0,
                bad_frame.to_bits()
            ))
        );
    }
    for bad_right in [f32::NAN, 1.5_f32, -1.01_f32, f32::INFINITY] {
        assert_eq!(
            Sample::new(SampleParts {
                name: Box::from("bad-right"),
                data: Box::from([0.0_f32, 0.25_f32]),
                right_data: Some(Box::from([0.0_f32, bad_right])),
                opl: None,
                loop_: SampleLoop::None,
                volume: pos_zero_vol,
                panning: None,
                tuning: sample.tuning(),
            })
            .err(),
            Some(InstrumentModelError::NonFiniteOrOutOfScaleSampleFrame(
                1,
                bad_right.to_bits()
            ))
        );
    }

    assert_eq!(
        EnvelopeValue::new(65),
        Err(InstrumentModelError::EnvelopeValueAboveMax(65))
    );
    let ev_zero = EnvelopeValue::new(0).map_err(|e| e.to_string())?;
    let ev_max = EnvelopeValue::new(64).map_err(|e| e.to_string())?;
    let pt0 = EnvelopePoint {
        tick: 0,
        value: ev_zero,
    };
    let pt1 = EnvelopePoint {
        tick: 12,
        value: ev_max,
    };
    let thirteen_pts = NonEmptyVec::from_head_and_tail(pt0, vec![pt1; 12]);
    assert_eq!(
        Envelope::new(thirteen_pts, None, None),
        Err(InstrumentModelError::TooManyEnvelopePoints(13))
    );
    let two_pts = NonEmptyVec::from_head_and_tail(pt0, vec![pt1]);
    assert_eq!(
        Envelope::new(two_pts.clone(), Some(2), None),
        Err(InstrumentModelError::EnvelopeSustainPastEnd(2, 2))
    );
    assert_eq!(
        Envelope::new(two_pts.clone(), None, Some((1, 0))),
        Err(InstrumentModelError::EnvelopeLoopInvalid(1, 0, 2))
    );
    assert_eq!(
        Envelope::new(two_pts, None, Some((0, 2))),
        Err(InstrumentModelError::EnvelopeLoopInvalid(0, 2, 2))
    );

    assert_eq!(
        Instrument::new(InstrumentParts {
            name: Box::from("too-many"),
            samples: vec![sample.clone(); 33].into_boxed_slice(),
            keymap: [0; KEYMAP_NOTES],
            volume_envelope: None,
            panning_envelope: None,
            vibrato_type: VibratoType::Sine,
            vibrato_sweep: 0,
            vibrato_depth: 0,
            vibrato_rate: 0,
            fadeout: 0,
        })
        .err(),
        Some(InstrumentModelError::TooManySamples(33))
    );
    let mut bad_empty_keymap = [0_u8; KEYMAP_NOTES];
    if let Some(slot) = bad_empty_keymap.get_mut(5) {
        *slot = 1;
    }
    assert_eq!(
        Instrument::new(InstrumentParts {
            name: Box::from("empty-bad-keymap"),
            samples: Box::from([]),
            keymap: bad_empty_keymap,
            volume_envelope: None,
            panning_envelope: None,
            vibrato_type: VibratoType::Sine,
            vibrato_sweep: 0,
            vibrato_depth: 0,
            vibrato_rate: 0,
            fadeout: 0,
        })
        .err(),
        Some(InstrumentModelError::KeymapSampleOutOfRange(5, 1, 0))
    );
    assert_eq!(
        Instrument::new(InstrumentParts {
            name: Box::from("one-sample-bad-keymap"),
            samples: Box::from([sample]),
            keymap: bad_empty_keymap,
            volume_envelope: None,
            panning_envelope: None,
            vibrato_type: VibratoType::Sine,
            vibrato_sweep: 0,
            vibrato_depth: 0,
            vibrato_rate: 0,
            fadeout: 0,
        })
        .err(),
        Some(InstrumentModelError::KeymapSampleOutOfRange(5, 1, 1))
    );
    Ok(())
}

#[test]
fn song_and_module_constructors_refuse_invalid_inputs() -> Result<(), String> {
    assert_eq!(
        ChannelCount::new(0),
        Err(SongModelError::ChannelCountOutOfRange(0))
    );
    assert_eq!(
        ChannelCount::new(65),
        Err(SongModelError::ChannelCountOutOfRange(65))
    );
    assert!(ChannelCount::new(64).is_ok());
    assert_eq!(
        PatternRows::new(0),
        Err(SongModelError::PatternRowsOutOfRange(0))
    );
    assert_eq!(
        PatternRows::new(1024),
        Err(SongModelError::PatternRowsOutOfRange(1024))
    );
    let rows_max = PatternRows::new(1023).map_err(|e| e.to_string())?;
    assert_eq!(rows_max.get(), 1023);

    let ch4 = ChannelCount::new(4).map_err(|e| e.to_string())?;
    let r2 = PatternRows::new(2).map_err(|e| e.to_string())?;
    assert_eq!(
        Pattern::new(r2, ch4, Box::from([0_u8; 39])),
        Err(SongModelError::PatternCellLengthMismatch(40, 39))
    );

    for bad_pan in [-0.1, 255.1, f64::NAN, f64::INFINITY] {
        assert!(ChannelPan::new(bad_pan).is_err());
    }
    for bad_tempo in [0.0, -0.0, -5.0, 255.0001, f64::NAN, f64::INFINITY] {
        assert!(Tempo::new(bad_tempo).is_err());
    }
    assert_eq!(
        GlobalVolume::new(65),
        Err(SongModelError::GlobalVolumeAboveMax(65))
    );
    for bad_amp in [0.0, -0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(Amplification::new(bad_amp).is_err());
    }

    let base = base_module_parts().map_err(|e| e.to_string())?;

    let mut bad_pans = base.clone();
    bad_pans.channel_pans = Some(Box::from([
        ChannelPan::new(128.0).map_err(|e| e.to_string())?
    ]));
    assert_eq!(
        Module::new(bad_pans).err(),
        Some(SongModelError::ChannelPanCountMismatch(4, 1))
    );

    let mut too_many_orders = base.clone();
    too_many_orders.orders = NonEmptyVec::from_head_and_tail(0_u8, vec![0_u8; 65_535]);
    assert_eq!(
        Module::new(too_many_orders).err(),
        Some(SongModelError::TooManyOrders(65_536))
    );

    let mut seq_past_end = base.clone();
    seq_past_end.sequence_ends = Box::from([2_u16]);
    assert_eq!(
        Module::new(seq_past_end).err(),
        Some(SongModelError::SequenceEndsNotStrictlyAscendingOrPastEnd)
    );

    let mut seq_unsorted = base.clone();
    seq_unsorted.sequence_ends = Box::from([1_u16, 1_u16]);
    assert_eq!(
        Module::new(seq_unsorted).err(),
        Some(SongModelError::SequenceEndsNotStrictlyAscendingOrPastEnd)
    );

    let mut seq_single_order = base.clone();
    seq_single_order.orders = NonEmptyVec::from_head_and_tail(0_u8, Vec::new());
    seq_single_order.sequence_ends = Box::from([0_u16]);
    assert_eq!(
        Module::new(seq_single_order).err(),
        Some(SongModelError::SequenceEndsNotStrictlyAscendingOrPastEnd)
    );

    let mut empty_jumps = base.clone();
    empty_jumps.jump_targets = Some(Box::from([]));
    assert_eq!(
        Module::new(empty_jumps).err(),
        Some(SongModelError::JumpTargetsInvalid)
    );

    let mut too_many_jumps = base.clone();
    too_many_jumps.jump_targets = Some(vec![0_u16; 65_536].into_boxed_slice());
    assert_eq!(
        Module::new(too_many_jumps).err(),
        Some(SongModelError::JumpTargetsInvalid)
    );

    let mut oob_jumps = base.clone();
    oob_jumps.jump_targets = Some(Box::from([4_u16]));
    assert_eq!(
        Module::new(oob_jumps).err(),
        Some(SongModelError::JumpTargetsInvalid)
    );

    let mut redundant_jumps = base.clone();
    redundant_jumps.jump_targets = Some(Box::from([0_u16, 1_u16, 2_u16, 3_u16, 3_u16]));
    assert_eq!(
        Module::new(redundant_jumps).err(),
        Some(SongModelError::JumpTargetsRedundant)
    );

    let mut short_non_redundant = base.clone();
    short_non_redundant.jump_targets = Some(Box::from([0_u16]));
    assert!(Module::new(short_non_redundant).is_ok());

    let ch2 = ChannelCount::new(2).map_err(|e| e.to_string())?;
    let mismatch_pat = Pattern::new(r2, ch2, Box::from([0_u8; 20])).map_err(|e| e.to_string())?;
    let mut bad_pat_ch = base.clone();
    bad_pat_ch.patterns = Box::from([mismatch_pat]);
    assert_eq!(
        Module::new(bad_pat_ch).err(),
        Some(SongModelError::PatternChannelsMismatch(0))
    );

    let mut too_many_pats = base.clone();
    let valid_pat = Pattern::new(r2, ch4, Box::from([0_u8; 40])).map_err(|e| e.to_string())?;
    too_many_pats.patterns = vec![valid_pat; 257].into_boxed_slice();
    assert_eq!(
        Module::new(too_many_pats).err(),
        Some(SongModelError::TooManyPatterns(257))
    );

    let empty_inst = Instrument::new(InstrumentParts {
        name: Box::from(""),
        samples: Box::from([]),
        keymap: [0; KEYMAP_NOTES],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    })
    .map_err(|e| e.to_string())?;
    let mut too_many_insts = base.clone();
    too_many_insts.instruments = vec![empty_inst; 256].into_boxed_slice();
    assert_eq!(
        Module::new(too_many_insts).err(),
        Some(SongModelError::TooManyInstruments(256))
    );

    let mut valid_with_seq = base;
    valid_with_seq.sequence_ends = Box::from([0_u16]);
    let module = Module::new(valid_with_seq).map_err(|e| e.to_string())?;
    assert_eq!(rows_of(&module, 0), 4);
    assert_eq!(rows_of(&module, 1), 64);
    assert_eq!(rows_of(&module, 99), 64);
    assert_eq!(order_after(&module, 0), 3);
    assert_eq!(order_after(&module, 1), 2);
    assert_eq!(order_after(&module, 2), 3);
    assert_eq!(order_after(&module, usize::MAX), 3);

    let parsed = Parsed::new(module.clone(), Box::from([]));
    assert!(parsed.module().bit_eq(&module));
    assert!(parsed.warnings().is_empty());

    assert!(SongTimeline::new(-0.001, Box::from([])).is_err());
    assert!(SongTimeline::new(f64::NAN, Box::from([])).is_err());
    assert!(SongTimeline::new(f64::INFINITY, Box::from([])).is_err());
    assert!(SongTimeline::new(1.0, Box::from([Some(-0.1)])).is_err());
    assert!(SongTimeline::new(1.0, Box::from([Some(f64::NAN)])).is_err());
    assert!(SongTimeline::new(1.0, Box::from([Some(f64::INFINITY)])).is_err());
    assert!(SongTimeline::new(1.0, Box::from([None, Some(0.0)])).is_ok());

    let byte_words = || vec![Box::<str>::from("..."); BYTE_WORD_TABLE_LEN].into_boxed_slice();
    let short_words = || vec![Box::<str>::from("..."); BYTE_WORD_TABLE_LEN - 1].into_boxed_slice();
    assert_eq!(
        CellWords::new(
            short_words(),
            byte_words(),
            byte_words(),
            Box::from([0_u16]),
            Box::from([Box::from("...")])
        ),
        Err(SongModelError::InvalidEffectWordTable)
    );
    assert_eq!(
        CellWords::new(
            byte_words(),
            short_words(),
            byte_words(),
            Box::from([0_u16]),
            Box::from([Box::from("...")])
        ),
        Err(SongModelError::InvalidEffectWordTable)
    );
    assert_eq!(
        CellWords::new(
            byte_words(),
            byte_words(),
            short_words(),
            Box::from([0_u16]),
            Box::from([Box::from("...")])
        ),
        Err(SongModelError::InvalidEffectWordTable)
    );
    assert_eq!(
        CellWords::new(
            byte_words(),
            byte_words(),
            byte_words(),
            Box::from([]),
            Box::from([])
        ),
        Err(SongModelError::InvalidEffectWordTable)
    );
    assert_eq!(
        CellWords::new(
            byte_words(),
            byte_words(),
            byte_words(),
            Box::from([0_u16]),
            Box::from([Box::from("..."), Box::from("100")])
        ),
        Err(SongModelError::InvalidEffectWordTable)
    );
    assert_eq!(
        CellWords::new(
            byte_words(),
            byte_words(),
            byte_words(),
            Box::from([1_u16]),
            Box::from([Box::from("100")])
        ),
        Err(SongModelError::InvalidEffectWordTable)
    );
    assert_eq!(
        CellWords::new(
            byte_words(),
            byte_words(),
            byte_words(),
            Box::from([0_u16, 5_u16, 5_u16]),
            Box::from([Box::from("..."), Box::from("005"), Box::from("005")])
        ),
        Err(SongModelError::InvalidEffectWordTable)
    );
    assert!(
        CellWords::new(
            byte_words(),
            byte_words(),
            byte_words(),
            Box::from([0_u16, 256_u16]),
            Box::from([Box::from("..."), Box::from("100")])
        )
        .is_ok()
    );

    let full_effects = || vec![Box::<str>::from("..."); EFFECT_WORD_TABLE_LEN].into_boxed_slice();
    assert_eq!(
        FormatCellWords::new(short_words(), byte_words(), byte_words(), full_effects()),
        Err(SongModelError::InvalidFormatCellWordsLength)
    );
    assert_eq!(
        FormatCellWords::new(byte_words(), short_words(), byte_words(), full_effects()),
        Err(SongModelError::InvalidFormatCellWordsLength)
    );
    assert_eq!(
        FormatCellWords::new(byte_words(), byte_words(), short_words(), full_effects()),
        Err(SongModelError::InvalidFormatCellWordsLength)
    );
    assert_eq!(
        FormatCellWords::new(
            byte_words(),
            byte_words(),
            byte_words(),
            Box::from([Box::from("...")])
        ),
        Err(SongModelError::InvalidFormatCellWordsLength)
    );
    let fmt_words = FormatCellWords::new(byte_words(), byte_words(), byte_words(), full_effects())
        .map_err(|e| e.to_string())?;
    assert_eq!(fmt_words.effects().len(), EFFECT_WORD_TABLE_LEN);
    Ok(())
}

#[test]
fn diagnostics_range_newtypes_and_helpers_behave_as_specified() -> Result<(), String> {
    assert_eq!(
        SampleIndex::new(0),
        Err(DiagnosticsModelError::SampleIndexOutOfRange(0))
    );
    assert_eq!(
        SampleIndex::new(33),
        Err(DiagnosticsModelError::SampleIndexOutOfRange(33))
    );
    assert!(SampleIndex::new(32).is_ok());

    assert!(ShortHeaderBytes::new(276).is_err());
    assert!(ShortHeaderBytes::new(275).is_ok());
    assert!(OutOfRangeOrderIndex::new(65_535).is_err());
    assert!(OutOfRangeOrderIndex::new(65_534).is_ok());

    assert!(OutOfRangeSpeed::new(1).is_err());
    assert!(OutOfRangeSpeed::new(31).is_err());
    assert!(OutOfRangeSpeed::new(0).is_ok());
    assert!(OutOfRangeSpeed::new(32).is_ok());

    assert!(OutOfRangeTempo::new(33).is_err());
    assert!(OutOfRangeTempo::new(255).is_err());
    assert!(OutOfRangeTempo::new(32).is_ok());
    assert!(OutOfRangeTempo::new(256).is_ok());

    assert!(OutOfRangeGlobalVolume::new(1).is_err());
    assert!(OutOfRangeGlobalVolume::new(64).is_err());
    assert!(OutOfRangeGlobalVolume::new(0).is_ok());
    assert!(OutOfRangeGlobalVolume::new(65).is_ok());

    assert!(KeymapOutOfRangeCount::new(0).is_err());
    assert!(KeymapOutOfRangeCount::new(97).is_err());
    assert!(KeymapOutOfRangeCount::new(96).is_ok());

    assert!(InvalidVibratoTypeByte::new(3).is_err());
    assert!(InvalidVibratoTypeByte::new(4).is_ok());

    assert!(ExcessEnvelopePoints::new(12, 12).is_err());
    assert!(ExcessEnvelopePoints::new(13, 12).is_ok());
    assert!(ExcessEnvelopePoints::new(25, 25).is_err());
    assert!(ExcessEnvelopePoints::new(26, 25).is_ok());
    assert!(ExcessEnvelopePoints::new(13, 0).is_err());
    assert_eq!(
        ExcessEnvelopePoints::new(30, 25).map(|points| (points.get(), points.kept().get())),
        Ok((30, 25))
    );

    assert!(ClampedEnvelopePoints::new(0).is_err());
    assert!(ClampedEnvelopePoints::new(26).is_err());
    assert!(ClampedEnvelopePoints::new(25).is_ok());

    assert!(OutOfRangeImpulseValue::new(ImpulseField::Fadeout, 1024).is_err());
    assert_eq!(
        OutOfRangeImpulseValue::new(ImpulseField::Fadeout, 1025)
            .map(OutOfRangeImpulseValue::played),
        Ok(1024)
    );
    assert!(OutOfRangeImpulseValue::new(ImpulseField::PitchPanSeparation, -32).is_err());
    assert_eq!(
        OutOfRangeImpulseValue::new(ImpulseField::PitchPanSeparation, -33)
            .map(OutOfRangeImpulseValue::played),
        Ok(-32)
    );

    assert!(OutOfRangeSampleCount::new(255).is_err());
    assert!(OutOfRangeSampleCount::new(256).is_ok());

    assert!(OutOfRangePatternRows::new(0).is_ok());
    assert!(OutOfRangePatternRows::new(1).is_err());
    assert!(OutOfRangePatternRows::new(1024).is_err());
    assert!(OutOfRangePatternRows::new(1025).is_ok());

    assert!(OutOfRangeSampleVolume::new(16).is_err());
    assert!(OutOfRangeSampleVolume::new(17).is_ok());

    assert!(InvalidSampleLoopLength::new(-4_294_967_296).is_err());
    assert!(InvalidSampleLoopLength::new(4_294_967_296).is_err());
    assert!(InvalidSampleLoopLength::new(-4_294_967_295).is_ok());

    assert!(OutOfRangeSampleRate::new(1024).is_err());
    assert!(OutOfRangeSampleRate::new(65_535).is_err());
    assert!(OutOfRangeSampleRate::new(1023).is_ok());
    assert!(OutOfRangeSampleRate::new(65_536).is_ok());

    assert!(PatternCellCount::new(0).is_err());
    assert!(PatternCellCount::new(33_554_433).is_err());
    assert!(PatternCellCount::new(33_554_432).is_ok());

    assert!(OversizedByteCount::new(67_108_864).is_err());
    assert!(OversizedByteCount::new(MAX_EXACT_F64_INT_U64 + 1).is_err());
    assert!(OversizedByteCount::new(67_108_865).is_ok());

    assert!(OldXmVersion::new(0x0104).is_err());
    assert!(OldXmVersion::new(0x0103).is_ok());

    assert_eq!(u8::from(CellField::Parameter), 4);
    assert_eq!(usize::from(CellField::Effect), 3);

    assert_eq!(song_title("\u{FEFF} \t\n ", "Untitled"), "Untitled");
    assert_eq!(song_title("\u{0085}", "Untitled"), "\u{0085}");
    assert_eq!(song_title("  Aurora  ", "Untitled"), "Aurora");

    assert_eq!(READ_FORMATS.len(), 9);
    assert!(read_trackers_words().ends_with("and Composer 669"));
    assert!(read_formats_words().contains("FastTracker 2 (.xm)"));
    assert!(file_input_accept().starts_with(".xm,audio/x-xm,audio/xm,"));
    assert_eq!(
        opl_wave_step(6, 0, f64::sin, f64::powf).to_bits(),
        1.0_f64.to_bits()
    );
    assert_eq!(
        opl_wave_step(6, 512, f64::sin, f64::powf).to_bits(),
        (-1.0_f64).to_bits()
    );
    Ok(())
}
