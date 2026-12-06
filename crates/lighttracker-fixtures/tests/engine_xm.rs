#![forbid(unsafe_code)]

mod crafted {
    use std::f64::consts::PI;
    use std::sync::Arc;

    use lighttracker_engine::{
        Effect, EngineView, Extended, FrequencyModel, LoopKind, Module, PlaybackMode, Sample,
        SampleParts, SampleVolume, SnapshotInterval, Song, Tuning, f64_to_f32, fast_tracker_rules,
        parse_module,
    };
    use lighttracker_fixtures::libopenmpt::{
        COMPARE_RATE, COMPARE_RATE_F64, Comparison, STEPS_A_CYCLE, WaveKind, cents_by_tick,
        compare_with_libopenmpt, engine_render, render_tracker, wave_run, wave_span,
    };
    use lighttracker_fixtures::primitives::{
        f64_to_usize_trunc, round_i32, u64_to_f64, usize_to_f64,
    };
    use lighttracker_fixtures::rules::{BASELINE_DRAFT_RULES, rules_beyond_baseline};
    use lighttracker_fixtures::song::{Measure, sample_loop, with_module_parts};
    use lighttracker_fixtures::xm_families::{
        ARPEGGIO, C4, C5, CellTuple, E4, G4, GLISSANDO, InstrumentOptions, RAMP_TREMOLO,
        RAMP_VIBRATO, SampleOptions, Side, XmFamily, XmModuleOptions, arpeggio_family,
        build_pattern, build_xm_module, glissando_family, make_instrument, make_sample,
        space_pad_ft2_header, square_loop, xm_families,
    };
    use lighttracker_fixtures::xm_writer::write_xm;

    const MOST_LEVEL_DB: f64 = 1.0;
    const LEAST_CORRELATION: f64 = 0.99;
    const LEAST_PITCH_AGREEMENT: f64 = 0.9;
    const LEAST_SOUNDING_TICKS: usize = 16;
    const FADE_FRAMES: usize = 4_800; // COMPARE_RATE * 0.1 s

    fn played_families() -> Result<Vec<XmFamily>, String> {
        let mut all = xm_families()?;
        all.push(glissando_family()?);
        all.push(arpeggio_family()?);
        Ok(all)
    }

    fn find_family(name: &str) -> Result<XmFamily, String> {
        played_families()?
            .into_iter()
            .find(|each| each.name == name)
            .ok_or_else(|| format!("no XM family named {name}"))
    }

    fn written(family: &XmFamily) -> Result<(Vec<u8>, Module), String> {
        let bytes = space_pad_ft2_header(&write_xm(&family.module)?);
        let parsed = parse_module(&bytes)
            .map_err(|e| format!("{}: written XM refused: {e:?}", family.name))?;
        Ok((bytes, parsed.module().clone()))
    }

    fn shortfalls(family: &XmFamily, measured: Comparison) -> Vec<String> {
        let mut found = Vec::new();
        let default_sides = [Side::Left, Side::Right];
        let sides: &[Side] = family.sides.as_deref().unwrap_or(&default_sides);
        for &side in sides {
            let (side_name, measures) = match side {
                Side::Left => ("left", measured.left),
                Side::Right => ("right", measured.right),
            };
            if !measures.level_db.is_finite() || measures.level_db.abs() > MOST_LEVEL_DB {
                found.push(format!(
                    "{side_name} level {:.2} dB from libopenmpt's",
                    measures.level_db
                ));
            }
            if matches!(
                family.measure,
                Measure::Envelope | Measure::EnvelopeAndPitch
            ) && (!measures.correlation.is_finite() || measures.correlation < LEAST_CORRELATION)
            {
                found.push(format!(
                    "{side_name} envelope correlation {:.4}",
                    measures.correlation
                ));
            }
        }
        if matches!(family.measure, Measure::Pitch | Measure::EnvelopeAndPitch) {
            let sounding = measured.pitch.sounding;
            let agreeing = measured.pitch.agreeing;
            if sounding < LEAST_SOUNDING_TICKS {
                found.push(format!("only {sounding} ticks sound"));
            } else if usize_to_f64(agreeing) / usize_to_f64(sounding) < LEAST_PITCH_AGREEMENT {
                found.push(format!("{agreeing} of {sounding} ticks agree in pitch"));
            }
        }
        if measured.frames.libopenmpt.checked_sub(measured.frames.ours) != Some(FADE_FRAMES) {
            found.push(format!(
                "{} frames, libopenmpt's {} with its fade",
                measured.frames.ours, measured.frames.libopenmpt
            ));
        }
        found
    }

    fn assert_crafted_family(name: &str) -> Result<(), String> {
        let family = find_family(name)?;
        let (bytes, module) = written(&family)?;
        let issues = shortfalls(&family, compare_with_libopenmpt(&bytes, &module)?);
        assert!(
            issues.is_empty(),
            "{name}: shortfalls against libopenmpt: {issues:?}"
        );
        Ok(())
    }

    #[test]
    fn crafted_a1_notes_without_instrument_and_bare_instruments() -> Result<(), String> {
        assert_crafted_family("A1 notes without instrument and bare instruments")
    }

    #[test]
    fn crafted_a2_k00_beside_note_and_edx_delayed_volume() -> Result<(), String> {
        assert_crafted_family("A2 K00 beside a note and EDx delayed volume")
    }

    #[test]
    fn crafted_a3_bxx_after_dxy_and_dxy_past_row_63() -> Result<(), String> {
        assert_crafted_family("A3 Bxx after Dxy and Dxy past row 63")
    }

    #[test]
    fn crafted_a4_ft2_panning_law_and_px_shift() -> Result<(), String> {
        assert_crafted_family("A4 FT2 panning law and Px shift")
    }

    #[test]
    fn crafted_a5_auto_vibrato_and_first_tick_vibrato_hold() -> Result<(), String> {
        assert_crafted_family("A5 auto-vibrato and first-tick vibrato hold")
    }

    #[test]
    fn crafted_a6_multi_retrig_r6y_and_e9x_envelope_restart() -> Result<(), String> {
        assert_crafted_family("A6 multi-retrig counter, R6y, and E90/E9x envelope restart")
    }

    #[test]
    fn crafted_a7_envelope_loop_end_sustain_and_e6x_next_pattern_row() -> Result<(), String> {
        assert_crafted_family("A7 envelope loop-end sustain release and E6x next-pattern row")
    }

    #[test]
    fn crafted_a8_sample_offset_past_loop_and_tremor_hold() -> Result<(), String> {
        assert_crafted_family("A8 sample offset past loop stops and tremor holds on tick 0")
    }

    #[test]
    fn crafted_quick_gain_ramp_on_slow_tempo_cuts() -> Result<(), String> {
        assert_crafted_family("quick gain ramp on slow-tempo cuts")
    }

    #[test]
    fn crafted_ramp_vibrato_e41() -> Result<(), String> {
        assert_crafted_family(RAMP_VIBRATO)
    }

    #[test]
    fn crafted_ramp_tremolo_e71() -> Result<(), String> {
        assert_crafted_family(RAMP_TREMOLO)
    }

    #[test]
    fn crafted_glissando_e31() -> Result<(), String> {
        assert_crafted_family(GLISSANDO)
    }

    #[test]
    fn crafted_arpeggio_0xy_and_ee1() -> Result<(), String> {
        assert_crafted_family(ARPEGGIO)
    }

    #[test]
    fn ramp_vibrato_premise_runs_past_cycle_and_libopenmpt_swing_heard() -> Result<(), String> {
        let (bytes, module) = written(&find_family(RAMP_VIBRATO)?)?;
        let run = wave_run(&module, 0, WaveKind::Vibrato)?;
        assert_eq!(run.shapes, [1]);
        assert!(
            run.most_steps > STEPS_A_CYCLE,
            "the wave runs {} steps from a note",
            run.most_steps
        );
        let span = wave_span(&render_tracker(&bytes, COMPARE_RATE)?, WaveKind::Vibrato);
        assert!(
            span >= 50.0,
            "libopenmpt's vibrato spans {span:.1}, under 50"
        );
        Ok(())
    }

    #[test]
    fn ramp_tremolo_premise_runs_past_cycle_and_libopenmpt_swing_heard() -> Result<(), String> {
        let (bytes, module) = written(&find_family(RAMP_TREMOLO)?)?;
        let run = wave_run(&module, 0, WaveKind::Tremolo)?;
        assert_eq!(run.shapes, [1]);
        assert!(
            run.most_steps > STEPS_A_CYCLE,
            "the wave runs {} steps from a note",
            run.most_steps
        );
        let span = wave_span(&render_tracker(&bytes, COMPARE_RATE)?, WaveKind::Tremolo);
        assert!(span >= 6.0, "libopenmpt's tremolo spans {span:.1}, under 6");
        Ok(())
    }

    #[test]
    fn every_rule_fast_tracker_rules_states_otherwise_has_a_witness() {
        let mut witnessed = [
            "commands",
            "firstTickWaves",
            "panLaw",
            "sampleVolume",
            "offsetPastLoop",
            "gainRamp",
            "glissando",
            "arpeggio",
            "sampleFinetune",
        ];
        witnessed.sort_unstable();
        let mut beyond = rules_beyond_baseline(fast_tracker_rules(FrequencyModel::Linear));
        beyond.sort_unstable();
        assert_eq!(beyond.as_slice(), witnessed.as_slice());
    }

    fn assert_witness_diverges(
        rule_name: &str,
        family_name: &str,
        flip: impl FnOnce(&mut lighttracker_engine::PlaybackRules),
    ) -> Result<(), String> {
        let witness = find_family(family_name)?;
        let (bytes, module) = written(&witness)?;
        let flipped = with_module_parts(&module, |p| flip(&mut p.rules))?;
        assert_ne!(
            module.rules(),
            flipped.rules(),
            "premise: {rule_name} differs from draft baseline"
        );
        let issues = shortfalls(&witness, compare_with_libopenmpt(&bytes, &flipped)?);
        assert!(
            !issues.is_empty(),
            "under draftRules' {rule_name}, '{family_name}' must diverge from libopenmpt"
        );
        Ok(())
    }

    #[test]
    fn witness_commands_diverges_under_draft() -> Result<(), String> {
        assert_witness_diverges(
            "commands",
            "A2 K00 beside a note and EDx delayed volume",
            |r| {
                r.commands = BASELINE_DRAFT_RULES.commands;
            },
        )
    }

    #[test]
    fn witness_first_tick_waves_diverges_under_draft() -> Result<(), String> {
        assert_witness_diverges(
            "firstTickWaves",
            "A5 auto-vibrato and first-tick vibrato hold",
            |r| r.first_tick_waves = BASELINE_DRAFT_RULES.first_tick_waves,
        )
    }

    #[test]
    fn witness_pan_law_diverges_under_draft() -> Result<(), String> {
        assert_witness_diverges("panLaw", "A4 FT2 panning law and Px shift", |r| {
            r.pan_law = BASELINE_DRAFT_RULES.pan_law;
        })
    }

    #[test]
    fn witness_sample_volume_diverges_under_draft() -> Result<(), String> {
        assert_witness_diverges(
            "sampleVolume",
            "A1 notes without instrument and bare instruments",
            |r| r.sample_volume = BASELINE_DRAFT_RULES.sample_volume,
        )
    }

    #[test]
    fn witness_offset_past_loop_diverges_under_draft() -> Result<(), String> {
        assert_witness_diverges(
            "offsetPastLoop",
            "A8 sample offset past loop stops and tremor holds on tick 0",
            |r| r.offset_past_loop = BASELINE_DRAFT_RULES.offset_past_loop,
        )
    }

    #[test]
    fn witness_gain_ramp_diverges_under_draft() -> Result<(), String> {
        assert_witness_diverges("gainRamp", "quick gain ramp on slow-tempo cuts", |r| {
            r.gain_ramp = BASELINE_DRAFT_RULES.gain_ramp;
        })
    }

    #[test]
    fn witness_glissando_diverges_under_draft() -> Result<(), String> {
        assert_witness_diverges("glissando", GLISSANDO, |r| {
            r.glissando = BASELINE_DRAFT_RULES.glissando;
        })
    }

    #[test]
    fn witness_arpeggio_diverges_under_draft() -> Result<(), String> {
        assert_witness_diverges("arpeggio", ARPEGGIO, |r| {
            r.arpeggio = BASELINE_DRAFT_RULES.arpeggio;
        })
    }

    #[test]
    fn a4_direct_ft2_laws_pan_px_e8x_and_sqrt_pan_law() -> Result<(), String> {
        let dc = vec![1.0_f32; 256];
        let sample = Sample::new(SampleParts {
            name: Box::from("dc"),
            data: dc.into_boxed_slice(),
            right_data: None,
            opl: None,
            loop_: sample_loop(LoopKind::Forward, 0, 256)?,
            volume: SampleVolume::new(64.0).map_err(|e| e.to_string())?,
            panning: None,
            tuning: Tuning::Relative {
                relative_note: 0,
                finetune: 0,
            },
        })
        .map_err(|e| e.to_string())?;
        let module = build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0],
            default_speed: Some(1),
            default_tempo: None,
            instruments: vec![make_instrument(vec![sample], InstrumentOptions::default())?],
            patterns: vec![build_pattern(
                4,
                2,
                &[
                    (
                        0,
                        0,
                        C4,
                        1,
                        0,
                        Effect::Extended.as_u8(),
                        Extended::Pan.as_u8() << 4,
                    ),
                    (
                        1,
                        0,
                        0,
                        0,
                        0xcf,
                        Effect::Extended.as_u8(),
                        Extended::Pan.as_u8() << 4,
                    ),
                    (2, 0, 0, 0, 0, Effect::SetPan.as_u8(), 0xff),
                    (
                        3,
                        0,
                        0,
                        0,
                        0xc0,
                        Effect::Extended.as_u8(),
                        (Extended::Pan.as_u8() << 4) | 0x0f,
                    ),
                ],
            )?],
        })?;
        let song = Song::from_module(Arc::new(module.clone()));
        let mut engine = song.engine(COMPARE_RATE_F64, PlaybackMode::Pass, None);
        let mut view = EngineView::empty(module.channels());
        let mut left = vec![0.0_f32; 960];
        let mut right = vec![0.0_f32; 960];

        let expected: [(f64, f64, f64); 4] = [
            (
                128.0,
                (0.4 * 0.5_f64.sqrt()).tanh(),
                (0.4 * 0.5_f64.sqrt()).tanh(),
            ),
            (
                240.0,
                (0.4 * 0.25_f64).tanh(),
                (0.4 * (240.0_f64 / 256.0).sqrt()).tanh(),
            ),
            (
                255.0,
                (0.4 * 0.0625_f64).tanh(),
                (0.4 * (255.0_f64 / 256.0).sqrt()).tanh(),
            ),
            (0.0, 0.4_f64.tanh(), 0.0),
        ];

        for (step, (exp_pan, exp_l, exp_r)) in expected.into_iter().enumerate() {
            engine
                .render(&mut left, &mut right, 960, 0)
                .map_err(|e| e.to_string())?;
            engine.view_into(&mut view);
            let ch0 = view
                .channels()
                .first()
                .ok_or_else(|| String::from("missing channel 0"))?;
            assert_eq!(ch0.pan.to_bits(), exp_pan.to_bits(), "row {step} pan");
            let l900 = f64::from(left.get(900).copied().unwrap_or(0.0));
            let r900 = f64::from(right.get(900).copied().unwrap_or(0.0));
            assert!(
                (l900 - exp_l).abs() < 1e-6,
                "row {step} left[900]={l900} vs {exp_l}"
            );
            assert!(
                (r900 - exp_r).abs() < 1e-6,
                "row {step} right[900]={r900} vs {exp_r}"
            );
        }
        Ok(())
    }

    #[test]
    fn pass_timeline_warm_seeks_restore_retrig_tremor_and_next_pattern_row() -> Result<(), String> {
        let sq = square_loop();
        let module = build_xm_module(XmModuleOptions {
            channels: 2,
            orders: vec![0, 1],
            default_speed: Some(3),
            default_tempo: None,
            instruments: vec![make_instrument(
                vec![make_sample(
                    &sq,
                    SampleOptions {
                        loop_: sample_loop(LoopKind::Forward, 0, 2048)?,
                        volume: 64.0,
                        panning: 128,
                    },
                )?],
                InstrumentOptions::default(),
            )?],
            patterns: vec![
                build_pattern(
                    6,
                    2,
                    &[
                        (0, 0, C4, 1, 0, Effect::MultiRetrig.as_u8(), 0x62),
                        (0, 1, E4, 1, 0, Effect::Tremor.as_u8(), 0x11),
                        (1, 0, 0, 0, 0, Effect::MultiRetrig.as_u8(), 0x62),
                        (1, 1, 0, 0, 0, Effect::Tremor.as_u8(), 0x11),
                        (
                            2,
                            0,
                            0,
                            0,
                            0,
                            Effect::Extended.as_u8(),
                            Extended::Loop.as_u8() << 4,
                        ),
                        (2, 1, 0, 0, 0, Effect::Tremor.as_u8(), 0x11),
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
                    4,
                    2,
                    &[
                        (0, 0, G4, 1, 0, 0, 0),
                        (2, 0, C4, 1, 0, Effect::MultiRetrig.as_u8(), 0xc2),
                        (3, 1, 0, 0, 0, Effect::Tremor.as_u8(), 0x11),
                    ],
                )?,
            ],
        })?;

        let song = Song::from_module(Arc::new(module.clone()));
        let interval = SnapshotInterval::from_f64(256.0).map_err(|e| e.to_string())?;
        let pass = song.measure_pass_with_interval(COMPARE_RATE_F64, interval);
        assert!(
            pass.snapshot_frames().len() >= 20,
            "premise: dense snapshots captured ({})",
            pass.snapshot_frames().len()
        );

        let mut cold = song.engine(COMPARE_RATE_F64, PlaybackMode::Pass, None);
        let mut warm = song.engine(COMPARE_RATE_F64, PlaybackMode::Pass, Some(&pass));
        let mut cold_view = EngineView::empty(module.channels());
        let mut warm_view = EngineView::empty(module.channels());
        let pass_frames =
            usize::try_from(pass.frames()).map_err(|_| String::from("pass frames"))?;

        let mut audible_slices = 0_usize;
        let mut seed: u32 = 0x51f7_2a19;
        for _ in 0..24 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let target =
                f64_to_usize_trunc((f64::from(seed) / 4_294_967_296.0) * u64_to_f64(pass.frames()));
            let slice = 1_920_usize.min(pass_frames.saturating_sub(target));
            if slice == 0 {
                continue;
            }
            cold.seek_frame(usize_to_f64(target));
            warm.seek_frame(usize_to_f64(target));
            let mut cold_left = vec![0.0_f32; slice];
            let mut cold_right = vec![0.0_f32; slice];
            let mut warm_left = vec![0.0_f32; slice];
            let mut warm_right = vec![0.0_f32; slice];
            cold.render(&mut cold_left, &mut cold_right, slice, 0)
                .map_err(|e| e.to_string())?;
            warm.render(&mut warm_left, &mut warm_right, slice, 0)
                .map_err(|e| e.to_string())?;
            if cold_left.iter().any(|&s| s.abs() > 0.0) || cold_right.iter().any(|&s| s.abs() > 0.0)
            {
                audible_slices = audible_slices.saturating_add(1);
            }
            for i in 0..slice {
                let wl = warm_left.get(i).copied().unwrap_or(0.0);
                let cl = cold_left.get(i).copied().unwrap_or(0.0);
                let wr = warm_right.get(i).copied().unwrap_or(0.0);
                let cr = cold_right.get(i).copied().unwrap_or(0.0);
                assert_eq!(
                    wl.to_bits(),
                    cl.to_bits(),
                    "warm seek left audio mismatch at frame {target}, sample {i}"
                );
                assert_eq!(
                    wr.to_bits(),
                    cr.to_bits(),
                    "warm seek right audio mismatch at frame {target}, sample {i}"
                );
            }
            cold.view_into(&mut cold_view);
            warm.view_into(&mut warm_view);
            assert_eq!(
                warm_view, cold_view,
                "warm seek view mismatch at frame {target}"
            );
        }
        assert!(
            audible_slices > 0,
            "premise: observed {audible_slices} audible warm-seek slices"
        );
        Ok(())
    }

    #[test]
    fn a6_ft2_rxy_post_increment_volume_gating_persistence_and_boundary_seek() -> Result<(), String>
    {
        const TICK_FRAMES: usize = 960;
        let impulse: Vec<f32> = (0..4_096_usize)
            .map(|i| if i < 64 { 0.875_f32 } else { 0.125_f32 })
            .collect();
        let inst = make_instrument(
            vec![make_sample(
                &impulse,
                SampleOptions {
                    loop_: sample_loop(LoopKind::Forward, 512, 512)?,
                    volume: 64.0,
                    panning: 128,
                },
            )?],
            InstrumentOptions::default(),
        )?;
        let tick_peak = |samples: &[f32], tick: usize| -> f64 {
            let start = tick.saturating_mul(TICK_FRAMES).saturating_add(120);
            let end = tick
                .saturating_add(1)
                .saturating_mul(TICK_FRAMES)
                .saturating_sub(40);
            let mut max = 0.0_f64;
            for i in start..end {
                let v = f64::from(samples.get(i).copied().unwrap_or(0.0)).abs();
                if v > max {
                    max = v;
                }
            }
            max
        };
        let hits_of = |samples: &[f32], total_ticks: usize| -> Vec<usize> {
            (0..total_ticks)
                .filter(|&t| tick_peak(samples, t) > 0.1)
                .collect()
        };
        let assert_rxy_ticks = |speed: u8,
                                rows: u16,
                                entries: &[CellTuple],
                                total_ticks: usize,
                                expected: &[usize]|
         -> Result<Module, String> {
            let module = build_xm_module(XmModuleOptions {
                channels: 2,
                orders: vec![0],
                default_speed: Some(speed),
                default_tempo: None,
                instruments: vec![inst.clone()],
                patterns: vec![build_pattern(rows, 2, entries)?],
            })?;
            let total_frames = total_ticks.saturating_mul(TICK_FRAMES);
            let mut left = vec![0.0_f32; total_frames];
            let mut right = vec![0.0_f32; total_frames];
            let song = Song::from_module(Arc::new(module.clone()));
            let mut engine = song.engine(COMPARE_RATE_F64, PlaybackMode::Pass, None);
            engine
                .render(&mut left, &mut right, total_frames, 0)
                .map_err(|e| e.to_string())?;
            assert_eq!(hits_of(&left, total_ticks), expected);
            let mpt = render_tracker(&space_pad_ft2_header(&write_xm(&module)?), COMPARE_RATE)?;
            assert_eq!(hits_of(&mpt.left, total_ticks), expected);
            Ok(module)
        };

        assert_rxy_ticks(
            6,
            1,
            &[(0, 0, C4, 1, 0, Effect::MultiRetrig.as_u8(), 0x02)],
            6,
            &[0, 1, 3, 5],
        )?;
        assert_rxy_ticks(
            6,
            1,
            &[(0, 0, C4, 1, 0x40, Effect::MultiRetrig.as_u8(), 0x02)],
            6,
            &[0, 2, 4],
        )?;
        assert_rxy_ticks(
            6,
            1,
            &[(0, 0, C4, 1, 0x61, Effect::MultiRetrig.as_u8(), 0x02)],
            6,
            &[0, 1, 3, 5],
        )?;
        assert_rxy_ticks(
            3,
            2,
            &[
                (0, 0, C4, 1, 0, 0, 0),
                (1, 0, 0, 0, 0, Effect::MultiRetrig.as_u8(), 0x01),
            ],
            6,
            &[0, 4, 5],
        )?;

        let multi_row = assert_rxy_ticks(
            2,
            5,
            &[
                (0, 0, C4, 1, 0, Effect::MultiRetrig.as_u8(), 0x03),
                (1, 0, E4, 1, 0, 0, 0),
                (2, 0, 0, 0, 0, Effect::MultiRetrig.as_u8(), 0x03),
                (3, 0, 0, 1, 0, Effect::MultiRetrig.as_u8(), 0x03),
                (4, 0, 0, 0, 0, Effect::MultiRetrig.as_u8(), 0x03),
            ],
            10,
            &[0, 2, 4, 8],
        )?;

        let multi_row_song = Song::from_module(Arc::new(multi_row));
        let interval = SnapshotInterval::from_f64(256.0).map_err(|e| e.to_string())?;
        let pass = multi_row_song.measure_pass_with_interval(COMPARE_RATE_F64, interval);

        let total_frames = 10_usize.saturating_mul(TICK_FRAMES);
        let mut cold = vec![0.0_f32; total_frames];
        let mut cold_right = vec![0.0_f32; total_frames];
        let mut cold_engine = multi_row_song.engine(COMPARE_RATE_F64, PlaybackMode::Pass, None);
        cold_engine
            .render(&mut cold, &mut cold_right, total_frames, 0)
            .map_err(|e| e.to_string())?;

        let mut warm_engine =
            multi_row_song.engine(COMPARE_RATE_F64, PlaybackMode::Pass, Some(&pass));
        warm_engine.seek_frame(usize_to_f64(
            4_usize.saturating_mul(TICK_FRAMES).saturating_add(300),
        ));
        let boundary =
            usize::try_from(warm_engine.song_frame()).map_err(|_| String::from("boundary"))?;
        assert_eq!(boundary, 4_usize.saturating_mul(TICK_FRAMES));
        let rem = total_frames.saturating_sub(boundary);
        let mut warm_left = vec![0.0_f32; rem];
        let mut warm_right = vec![0.0_f32; rem];
        warm_engine
            .render(&mut warm_left, &mut warm_right, rem, 0)
            .map_err(|e| e.to_string())?;
        for i in 0..rem {
            let wl = warm_left.get(i).copied().unwrap_or(0.0);
            let cl = cold.get(boundary.saturating_add(i)).copied().unwrap_or(0.0);
            assert_eq!(
                wl.to_bits(),
                cl.to_bits(),
                "boundary seek audio mismatch at offset {i}"
            );
        }
        Ok(())
    }

    #[test]
    fn xm_arpeggio_on_slid_pitch_relocates_via_period2_note_period() -> Result<(), String> {
        let sine: Vec<f32> = (0..2_048_usize)
            .map(|frame| {
                let raw = round_i32(120.0 * ((2.0 * PI * usize_to_f64(frame)) / 16.0).sin());
                if raw == 0 {
                    0.0_f32
                } else {
                    f64_to_f32(f64::from(raw) / 128.0)
                }
            })
            .collect();
        let base_hz = (8_363.0 * 2.0) / 16.0;
        for periods in [FrequencyModel::Linear, FrequencyModel::Period] {
            let base = build_xm_module(XmModuleOptions {
                channels: 1,
                orders: vec![0],
                default_speed: Some(6),
                default_tempo: None,
                instruments: vec![make_instrument(
                    vec![make_sample(
                        &sine,
                        SampleOptions {
                            loop_: sample_loop(LoopKind::Forward, 0, 2048)?,
                            volume: 64.0,
                            panning: 128,
                        },
                    )?],
                    InstrumentOptions::default(),
                )?],
                patterns: vec![build_pattern(
                    5,
                    1,
                    &[
                        (0, 0, C5, 1, 0, 0, 0),
                        (1, 0, 0, 0, 0, Effect::PortaUp.as_u8(), 2),
                        (2, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
                        (3, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x40),
                        (4, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
                    ],
                )?],
            })?;
            let module = with_module_parts(&base, |p| p.rules = fast_tracker_rules(periods))?;
            let bytes = space_pad_ft2_header(&write_xm(&module)?);
            let parsed =
                parse_module(&bytes).map_err(|e| format!("refused ({periods:?}): {e:?}"))?;
            let ours = cents_by_tick(
                &engine_render(parsed.module(), COMPARE_RATE_F64)?.left,
                12,
                24,
                960,
                base_hz,
            )?;
            let theirs = cents_by_tick(
                &render_tracker(&bytes, COMPARE_RATE)?.left,
                12,
                24,
                960,
                base_hz,
            )?;
            let t0 = theirs.first().copied().unwrap_or(0.0);
            let t1 = theirs.get(1).copied().unwrap_or(0.0);
            let t7 = theirs.get(7).copied().unwrap_or(0.0);
            assert!(
                (t0 - 100.0).abs() > 10.0 && t0.abs() > 40.0,
                "{periods:?}: row 2 tick 0 slid away from semitone: {t0:.1}"
            );
            assert!(
                (t1 - 800.0).abs() < 5.0,
                "{periods:?}: tick 1 snaps onto +800 cents: {t1:.1}"
            );
            assert!(
                (t7 - 100.0).abs() < 5.0,
                "{periods:?}: 040 zero-nibble snaps to C#-5: {t7:.1}"
            );
            for (tick, (&oc, &tc)) in ours.iter().zip(theirs.iter()).enumerate() {
                assert!(
                    (oc - tc).abs() < 2.0,
                    "{periods:?} tick {tick}: ours {oc:.1} vs theirs {tc:.1}"
                );
            }
        }
        Ok(())
    }
}

mod decisions {
    use std::f64::consts::PI;
    use std::num::NonZeroU8;
    use std::sync::Arc;

    use lighttracker_engine::{
        Effect, Extended, ExtendedPanRule, FrequencyModel, GlissandoRule, LoopKind, Module, PanLaw,
        PlayAs, RandomWaveRule, RelativeNotes, Song, TICK_SECONDS_AT_ONE_BPM, Tempo, TickFrames,
        Tuning, VibratoType, f64_to_f32, fast_tracker_rules, parse_module_with,
    };
    use lighttracker_fixtures::libopenmpt::{
        COMPARE_RATE, COMPARE_RATE_F64, cents_above, cents_by_tick, compare_with_libopenmpt,
        engine_render, held_pitches, level_db, render_tracker, render_tracker_at,
    };
    use lighttracker_fixtures::primitives::{round_i32, u64_to_f64, usize_to_f64};
    use lighttracker_fixtures::song::{
        CellAt, instrument_of, pattern_of, sample_of, song_of, tone, with_instrument_parts,
        with_module_parts, with_sample_parts,
    };
    use lighttracker_fixtures::xm_writer::write_xm;

    const C4: u8 = 49;
    const C6: u8 = 73;
    const TEMPO: f64 = 122.0;
    const SPEED: u8 = 6;
    const ROWS: u16 = 64;
    const FT2_TRACKER: &[u8; 20] = b"FastTracker v2.00   ";
    const TRACKER_AT: usize = 38;
    const PERIOD_ROWS_A_NOTE: usize = 8;
    const PERIOD_ROW_FRAMES: usize = 6 * 960;
    const PITCH_CENTS: f64 = 0.05;
    const VIBRATO_TYPE_AT: usize = 235;
    const VIBRATO_ROWS: u16 = 16;
    const VIBRATO_TICKS: usize = 16 * 6;
    const LOOP_NOTES: [u8; 2] = [61, 90];
    const LOOP_ROWS_A_NOTE: usize = 8;

    fn sine_16() -> Vec<f32> {
        (0..3_200_usize)
            .map(|frame| {
                let raw = round_i32(64.0 * ((2.0 * PI * usize_to_f64(frame)) / 16.0).sin());
                if raw == 0 {
                    0.0_f32
                } else {
                    f64_to_f32(f64::from(raw) / 128.0)
                }
            })
            .collect()
    }

    fn stamp_ft2_tracker(bytes: &mut [u8]) {
        if let Some(dst) = bytes.get_mut(TRACKER_AT..TRACKER_AT + FT2_TRACKER.len()) {
            dst.copy_from_slice(FT2_TRACKER);
        }
    }

    fn space_pad_title_and_tracker(bytes: &mut [u8]) {
        if let Some(title) = bytes.get_mut(17..37) {
            for slot in title {
                if *slot == 0 {
                    *slot = 0x20;
                }
            }
        }
        stamp_ft2_tracker(bytes);
    }

    fn song_nul_title(title: &str) -> Result<Vec<u8>, String> {
        let data: Vec<f32> = tone(4_000)
            .into_iter()
            .map(|level| {
                let raw = round_i32(f64::from(level) * 128.0);
                if raw == 0 {
                    0.0_f32
                } else {
                    f64_to_f32(f64::from(raw) / 128.0)
                }
            })
            .collect();
        let sample = sample_of(&data, LoopKind::Forward, 0, 4_000)?;
        let base = song_of(
            1,
            vec![pattern_of(ROWS, 1, &[(0, 0, C4, 1, 0, 0, 0)])?],
            vec![0],
            vec![instrument_of(vec![sample])?],
        )?;
        let speed = NonZeroU8::new(SPEED).ok_or_else(|| String::from("speed non-zero"))?;
        let tempo = Tempo::new(TEMPO).map_err(|e| e.to_string())?;
        let module = with_module_parts(&base, |p| {
            p.title = Box::from(title);
            p.default_speed = speed;
            p.default_tempo = tempo;
        })?;
        let mut bytes = write_xm(&module)?;
        stamp_ft2_tracker(&mut bytes);
        Ok(bytes)
    }

    struct PeriodNote {
        name: &'static str,
        note: u8,
        finetune: i8,
        fast_tracker: f64,
        libopenmpt: f64,
    }

    const PERIOD_NOTES: [PeriodNote; 4] = [
        PeriodNote {
            name: "B-3",
            note: 48,
            finetune: 0,
            fast_tracker: 1_814.0,
            libopenmpt: 1_812.0,
        },
        PeriodNote {
            name: "B-3 at +127",
            note: 48,
            finetune: 127,
            fast_tracker: 1_718.0,
            libopenmpt: 1_724.0,
        },
        PeriodNote {
            name: "C-4",
            note: 49,
            finetune: 0,
            fast_tracker: 1_712.0,
            libopenmpt: 1_712.0,
        },
        PeriodNote {
            name: "B-5 at +127",
            note: 72,
            finetune: 127,
            fast_tracker: 429.0,
            libopenmpt: 431.0,
        },
    ];

    fn pitch_of_period(period: f64) -> f64 {
        (8_363.0 * 1_712.0) / period / 16.0
    }

    fn period_table_song() -> Result<Vec<u8>, String> {
        let s16 = sine_16();
        let len_u32 = u32::try_from(s16.len()).map_err(|_| String::from("len fits u32"))?;
        let mut cells: Vec<CellAt> = Vec::with_capacity(PERIOD_NOTES.len());
        let mut instruments = Vec::with_capacity(PERIOD_NOTES.len());
        for (index, item) in PERIOD_NOTES.iter().enumerate() {
            let row = u16::try_from(index.saturating_mul(PERIOD_ROWS_A_NOTE))
                .map_err(|_| String::from("row fits u16"))?;
            let inst_idx =
                u8::try_from(index.saturating_add(1)).map_err(|_| String::from("inst fits u8"))?;
            cells.push((row, 0, item.note, inst_idx, 0, 0, 0));
            let base_sample = sample_of(&s16, LoopKind::Forward, 0, len_u32)?;
            let tuned = with_sample_parts(&base_sample, |p| {
                p.tuning = Tuning::Relative {
                    relative_note: 0,
                    finetune: item.finetune,
                };
            })?;
            instruments.push(instrument_of(vec![tuned])?);
        }
        let rows = u16::try_from(PERIOD_NOTES.len().saturating_mul(PERIOD_ROWS_A_NOTE))
            .map_err(|_| String::from("rows fit u16"))?;
        let base = song_of(1, vec![pattern_of(rows, 1, &cells)?], vec![0], instruments)?;
        let module = with_module_parts(&base, |p| {
            p.rules = fast_tracker_rules(FrequencyModel::Period)
        })?;
        let mut bytes = write_xm(&module)?;
        space_pad_title_and_tracker(&mut bytes);
        Ok(bytes)
    }

    fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, String> {
        let slice = bytes
            .get(offset..offset.saturating_add(2))
            .ok_or_else(|| format!("u16 at {offset} out of bounds"))?;
        let arr: [u8; 2] = slice.try_into().map_err(|_| String::from("u16 bytes"))?;
        Ok(u16::from_le_bytes(arr))
    }

    fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, String> {
        let slice = bytes
            .get(offset..offset.saturating_add(4))
            .ok_or_else(|| format!("u32 at {offset} out of bounds"))?;
        let arr: [u8; 4] = slice.try_into().map_err(|_| String::from("u32 bytes"))?;
        Ok(u32::from_le_bytes(arr))
    }

    fn first_instrument_at(bytes: &[u8]) -> Result<usize, String> {
        let header_size =
            usize::try_from(read_u32_le(bytes, 60)?).map_err(|_| String::from("header_size"))?;
        let mut at = 60_usize.saturating_add(header_size);
        let pattern_count = usize::from(read_u16_le(bytes, 70)?);
        for _ in 0..pattern_count {
            let pat_hdr =
                usize::try_from(read_u32_le(bytes, at)?).map_err(|_| String::from("pat_hdr"))?;
            let packed = usize::from(read_u16_le(bytes, at.saturating_add(7))?);
            at = at.saturating_add(pat_hdr).saturating_add(packed);
        }
        Ok(at)
    }

    fn vibrato_song(vib_type: u8) -> Result<Vec<u8>, String> {
        let s16 = sine_16();
        let len_u32 = u32::try_from(s16.len()).map_err(|_| String::from("len fits u32"))?;
        let sample = sample_of(&s16, LoopKind::Forward, 0, len_u32)?;
        let inst = with_instrument_parts(&instrument_of(vec![sample])?, |p| {
            p.vibrato_type = VibratoType::Sine;
            p.vibrato_sweep = 0;
            p.vibrato_depth = 15;
            p.vibrato_rate = 40;
        })?;
        let module = song_of(
            1,
            vec![pattern_of(VIBRATO_ROWS, 1, &[(0, 0, C6, 1, 0, 0, 0)])?],
            vec![0],
            vec![inst],
        )?;
        let mut bytes = write_xm(&module)?;
        space_pad_title_and_tracker(&mut bytes);
        let inst_at = first_instrument_at(&bytes)?;
        let slot = bytes
            .get_mut(inst_at.saturating_add(VIBRATO_TYPE_AT))
            .ok_or_else(|| String::from("vibrato type offset out of bounds"))?;
        *slot = vib_type;
        Ok(bytes)
    }

    fn glissando_then_slide_song() -> Result<Vec<u8>, String> {
        let s16 = sine_16();
        let len_u32 = u32::try_from(s16.len()).map_err(|_| String::from("len fits u32"))?;
        let sample = sample_of(&s16, LoopKind::Forward, 0, len_u32)?;
        let cells: [CellAt; 5] = [
            (
                0,
                0,
                C6,
                1,
                0,
                Effect::Extended.as_u8(),
                (Extended::Glissando.as_u8() << 4) | 1,
            ),
            (1, 0, C6 + 12, 0, 0, Effect::TonePorta.as_u8(), 6),
            (2, 0, 0, 0, 0, Effect::PortaUp.as_u8(), 2),
            (3, 0, 0, 0, 0, Effect::PortaUp.as_u8(), 2),
            (4, 0, 0, 0, 0, Effect::PortaUp.as_u8(), 2),
        ];
        let module = song_of(
            1,
            vec![pattern_of(6, 1, &cells)?],
            vec![0],
            vec![instrument_of(vec![sample])?],
        )?;
        let mut bytes = write_xm(&module)?;
        space_pad_title_and_tracker(&mut bytes);
        Ok(bytes)
    }

    fn loop_song() -> Result<Vec<u8>, String> {
        let zero_interleaved: Vec<f32> = (0..64_usize)
            .map(|frame| {
                if frame.is_multiple_of(2) {
                    0.0_f32
                } else if frame < 32 {
                    96.0_f32 / 128.0_f32
                } else {
                    -96.0_f32 / 128.0_f32
                }
            })
            .collect();
        let cells: Vec<CellAt> = LOOP_NOTES
            .iter()
            .enumerate()
            .map(|(index, &note)| {
                let row = u16::try_from(index.saturating_mul(LOOP_ROWS_A_NOTE)).unwrap_or(0);
                (row, 0, note, 1, 0, 0, 0)
            })
            .collect();
        let sample = sample_of(&zero_interleaved, LoopKind::Forward, 0, 64)?;
        let rows = u16::try_from(LOOP_NOTES.len().saturating_mul(LOOP_ROWS_A_NOTE))
            .map_err(|_| String::from("rows fit u16"))?;
        let module = song_of(
            1,
            vec![pattern_of(rows, 1, &cells)?],
            vec![0],
            vec![instrument_of(vec![sample])?],
        )?;
        let mut bytes = write_xm(&module)?;
        space_pad_title_and_tracker(&mut bytes);
        Ok(bytes)
    }

    fn loop_levels(left: &[f32], rate: usize) -> Vec<f64> {
        LOOP_NOTES
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let start = index
                    .saturating_mul(LOOP_ROWS_A_NOTE)
                    .saturating_add(2)
                    .saturating_mul(6)
                    .saturating_mul(rate)
                    / 50;
                let end = index
                    .saturating_mul(LOOP_ROWS_A_NOTE)
                    .saturating_add(7)
                    .saturating_mul(6)
                    .saturating_mul(rate)
                    / 50;
                level_db(left.get(start..end).unwrap_or(&[]))
            })
            .collect()
    }

    fn vibrato_ticks(left: &[f32]) -> Result<Vec<f64>, String> {
        cents_by_tick(left, 1, VIBRATO_TICKS - 1, 960, (8_363.0 * 4.0) / 16.0)
    }

    fn measure_frames(module: &Module) -> u64 {
        Song::from_module(Arc::new(module.clone()))
            .measure_pass(COMPARE_RATE_F64)
            .frames()
    }

    #[test]
    fn xm_tick_keeps_exact_carried_length() -> Result<(), String> {
        let bytes = song_nul_title("carried")?;
        let read =
            parse_module_with(&bytes, PlayAs::Tracker).map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(read.module().rules().tick_frames, TickFrames::Carried);
        let ticks = u64::from(ROWS).saturating_mul(u64::from(SPEED));
        let exact = (u64_to_f64(ticks) * TICK_SECONDS_AT_ONE_BPM * COMPARE_RATE_F64) / TEMPO;
        assert!((exact - 377_704.92).abs() < 0.01, "the derivation: {exact}");
        let frames = measure_frames(read.module());
        assert!(
            (u64_to_f64(frames) - exact).abs() <= 1.0,
            "the pass lasts {frames} frames"
        );
        let tick_whole = u64::try_from(lighttracker_fixtures::primitives::trunc_i32(
            ((TICK_SECONDS_AT_ONE_BPM * COMPARE_RATE_F64) / TEMPO).floor(),
        ))
        .map_err(|_| String::from("tick_whole fits u64"))?;
        let truncated = ticks.saturating_mul(tick_whole);
        assert_ne!(frames, truncated);
        let as_openmpt =
            parse_module_with(&bytes, PlayAs::Openmpt).map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(
            as_openmpt.module().rules().tick_frames,
            TickFrames::Truncated
        );
        assert_eq!(measure_frames(as_openmpt.module()), truncated);
        Ok(())
    }

    #[test]
    fn xm_modplug_marked_header_reads_to_ft2_rules_and_level() -> Result<(), String> {
        let mod_plug_marked = song_nul_title("mark")?;
        let mut space_padded = mod_plug_marked.clone();
        if let Some(title) = space_padded.get_mut(17..37) {
            for slot in title {
                if *slot == 0 {
                    *slot = 0x20;
                }
            }
        }
        assert!(mod_plug_marked.get(17..37).unwrap_or(&[]).contains(&0));
        assert!(!space_padded.get(17..37).unwrap_or(&[]).contains(&0));

        let marked = parse_module_with(&mod_plug_marked, PlayAs::Tracker)
            .map_err(|e| format!("refused: {e:?}"))?;
        let plain = parse_module_with(&space_padded, PlayAs::Tracker)
            .map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(
            marked.module().rules(),
            fast_tracker_rules(FrequencyModel::Linear)
        );
        assert_eq!(marked.module().rules(), plain.module().rules());
        assert!(
            marked
                .module()
                .amplification()
                .bit_eq(plain.module().amplification())
        );

        let their_marked = render_tracker(&mod_plug_marked, COMPARE_RATE)?;
        let quieter = level_db(&render_tracker(&space_padded, COMPARE_RATE)?.left)
            - level_db(&their_marked.left);
        assert!(
            quieter > 6.0,
            "libopenmpt plays the marked file {quieter} dB quieter"
        );

        let as_openmpt = parse_module_with(&mod_plug_marked, PlayAs::Openmpt)
            .map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(as_openmpt.module().rules().pan_law, PanLaw::Linear);
        assert!(as_openmpt.module().amplification().get() < plain.module().amplification().get());
        let openmpt_render = engine_render(as_openmpt.module(), COMPARE_RATE_F64)?;
        let diff_db = level_db(&openmpt_render.left) - level_db(&their_marked.left);
        assert!(
            diff_db.abs() <= 1.0,
            "OpenMPT mode level diff {diff_db:.2} dB"
        );
        Ok(())
    }

    #[test]
    fn xm_amiga_frequencies_play_ft2_own_table() -> Result<(), String> {
        let bytes = period_table_song()?;
        let read =
            parse_module_with(&bytes, PlayAs::Tracker).map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(
            read.module().rules().relative_notes,
            RelativeNotes::FastTrackerSixteenths
        );
        let ours = held_pitches(
            &engine_render(read.module(), COMPARE_RATE_F64)?.left,
            PERIOD_NOTES.len(),
            PERIOD_ROWS_A_NOTE,
            PERIOD_ROW_FRAMES,
        )?;
        let theirs = held_pitches(
            &render_tracker(&bytes, COMPARE_RATE)?.left,
            PERIOD_NOTES.len(),
            PERIOD_ROWS_A_NOTE,
            PERIOD_ROW_FRAMES,
        )?;
        for (index, item) in PERIOD_NOTES.iter().enumerate() {
            let o = ours.get(index).copied().unwrap_or(0.0);
            let t = theirs.get(index).copied().unwrap_or(0.0);
            assert!(
                cents_above(o, pitch_of_period(item.fast_tracker)).abs() < PITCH_CENTS,
                "{}: the engine at {o} Hz",
                item.name
            );
            assert!(
                cents_above(t, pitch_of_period(item.libopenmpt)).abs() < PITCH_CENTS,
                "{}: libopenmpt at {t} Hz",
                item.name
            );
        }
        let d0 = cents_above(
            theirs.first().copied().unwrap_or(0.0),
            ours.first().copied().unwrap_or(0.0),
        );
        let d3 = cents_above(
            theirs.get(3).copied().unwrap_or(0.0),
            ours.get(3).copied().unwrap_or(0.0),
        );
        assert!(
            (d0 - 1.91).abs() < 0.1 && (d3 + 8.05).abs() < 0.1,
            "B-3 diff {d0:.2}, B-5+127 diff {d3:.2}"
        );

        let as_openmpt =
            parse_module_with(&bytes, PlayAs::Openmpt).map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(
            as_openmpt.module().rules().relative_notes,
            RelativeNotes::FastTrackerTableClamped
        );
        let openmpt_pitches = held_pitches(
            &engine_render(as_openmpt.module(), COMPARE_RATE_F64)?.left,
            PERIOD_NOTES.len(),
            PERIOD_ROWS_A_NOTE,
            PERIOD_ROW_FRAMES,
        )?;
        for (index, item) in PERIOD_NOTES.iter().enumerate() {
            let p = openmpt_pitches.get(index).copied().unwrap_or(0.0);
            assert!(
                cents_above(p, pitch_of_period(item.libopenmpt)).abs() < PITCH_CENTS,
                "openmpt {}: {p} Hz",
                item.name
            );
        }
        Ok(())
    }

    #[test]
    fn xm_auto_vibrato_type_above_3_plays_ft2_sine_while_libopenmpt_plays_type_4_random()
    -> Result<(), String> {
        let render = |vib_type: u8| -> Result<Vec<f32>, String> {
            let read = parse_module_with(&vibrato_song(vib_type)?, PlayAs::Tracker)
                .map_err(|e| format!("refused: {e:?}"))?;
            Ok(engine_render(read.module(), COMPARE_RATE_F64)?.left)
        };
        let sine = render(0)?;
        let sine_bits: Vec<u32> = sine.iter().map(|s| s.to_bits()).collect();
        for vib_type in [4_u8, 5, 255] {
            let other_bits: Vec<u32> = render(vib_type)?.iter().map(|s| s.to_bits()).collect();
            assert_eq!(
                other_bits, sine_bits,
                "type {vib_type} plays otherwise than the sine"
            );
        }
        let ours = vibrato_ticks(&sine)?;
        let max_c = ours.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let min_c = ours.iter().copied().fold(f64::INFINITY, f64::min);
        assert!(
            max_c > 15.0 && min_c < -15.0,
            "range {min_c:.1}..{max_c:.1}"
        );

        let their_sine = render_tracker(&vibrato_song(0)?, COMPARE_RATE)?.left;
        let theirs = vibrato_ticks(&their_sine)?;
        for (tick, (&tc, &oc)) in theirs.iter().zip(ours.iter()).enumerate() {
            assert!(
                (tc - oc).abs() < 5.0,
                "tick {tick}: theirs {tc:.1} vs ours {oc:.1}"
            );
        }
        let their_five = render_tracker(&vibrato_song(5)?, COMPARE_RATE)?.left;
        let their_sine_bits: Vec<u32> = their_sine.iter().map(|s| s.to_bits()).collect();
        let their_five_bits: Vec<u32> = their_five.iter().map(|s| s.to_bits()).collect();
        assert_eq!(their_five_bits, their_sine_bits);

        let random = vibrato_ticks(&render_tracker(&vibrato_song(4)?, COMPARE_RATE)?.left)?;
        let parted = random
            .iter()
            .zip(theirs.iter())
            .filter(|&(&rc, &tc)| (rc - tc).abs() > 5.0)
            .count();
        assert!(
            parted > random.len() / 2,
            "{parted} of {} ticks part from the sine",
            random.len()
        );

        let openmpt_read = parse_module_with(&vibrato_song(4)?, PlayAs::Openmpt)
            .map_err(|e| format!("refused: {e:?}"))?;
        assert!(
            openmpt_read.warnings().is_empty(),
            "unexpected OpenMPT warnings: {:?}",
            openmpt_read.warnings()
        );
        assert_eq!(
            openmpt_read
                .module()
                .instruments()
                .first()
                .map(lighttracker_engine::Instrument::vibrato_type),
            Some(VibratoType::Random)
        );
        let openmpt_random =
            vibrato_ticks(&engine_render(openmpt_read.module(), COMPARE_RATE_F64)?.left)?;
        for (tick, (&oc, &rc)) in openmpt_random.iter().zip(random.iter()).enumerate() {
            assert!(
                (oc - rc).abs() < 5.0,
                "openmpt random tick {tick}: {oc:.1} vs {rc:.1}"
            );
        }
        Ok(())
    }

    #[test]
    fn xm_e31_pitch_slide_after_tone_porta_slides_smoothly() -> Result<(), String> {
        let bytes = glissando_then_slide_song()?;
        let read =
            parse_module_with(&bytes, PlayAs::Tracker).map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(read.module().rules().glissando, GlissandoRule::FastTracker);
        let by_tick = |left: &[f32]| cents_by_tick(left, 6, 30, 960, (8_363.0 * 4.0) / 16.0);
        let ours = by_tick(&engine_render(read.module(), COMPARE_RATE_F64)?.left)?;
        let theirs = by_tick(&render_tracker(&bytes, COMPARE_RATE)?.left)?;

        let slide: [f64; 6] = [0.0, 0.0, 100.0, 100.0, 100.0, 200.0];
        for (tick, &cents) in slide.iter().enumerate() {
            let oc = ours.get(tick).copied().unwrap_or(f64::NAN);
            let tc = theirs.get(tick).copied().unwrap_or(f64::NAN);
            assert!(
                (oc - cents).abs() < 1.0 && (tc - cents).abs() < 1.0,
                "tick {tick}: ours {oc:.1} theirs {tc:.1} vs {cents}"
            );
        }
        for row in 0_usize..3 {
            for tick in 0_usize..6 {
                let at = 6_usize
                    .saturating_add(row.saturating_mul(6))
                    .saturating_add(tick);
                let slid = if row == 0 && tick == 0 {
                    200.0
                } else {
                    187.5 + 12.5 * usize_to_f64(row.saturating_mul(5).saturating_add(tick))
                };
                let oc = ours.get(at).copied().unwrap_or(f64::NAN);
                assert!(
                    (oc - slid).abs() < 1.0,
                    "row {} tick {tick}: ours {oc:.1} vs {slid:.1}",
                    row + 2
                );
            }
        }
        let theirs_tail = theirs.get(6..).unwrap_or(&[]);
        let ours_tail = ours.get(6..).unwrap_or(&[]);
        let on_semitones = theirs_tail
            .iter()
            .all(|&c| (c - 100.0 * (c / 100.0).round()).abs() < 1.0);
        let most = theirs_tail
            .iter()
            .zip(ours_tail.iter())
            .map(|(&tc, &oc)| (tc - oc).abs())
            .fold(0.0_f64, f64::max);
        assert!(
            on_semitones && most > 40.0,
            "libopenmpt apart by up to {most:.1} cents (on_semitones={on_semitones})"
        );

        let as_openmpt =
            parse_module_with(&bytes, PlayAs::Openmpt).map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(
            as_openmpt.module().rules().glissando,
            GlissandoRule::WhileSliding
        );
        let openmpt_ticks = by_tick(&engine_render(as_openmpt.module(), COMPARE_RATE_F64)?.left)?;
        for (tick, (&oc, &tc)) in openmpt_ticks.iter().zip(theirs.iter()).enumerate() {
            assert!(
                (oc - tc).abs() < 1.0,
                "openmpt tick {tick}: {oc:.1} vs {tc:.1}"
            );
        }
        Ok(())
    }

    #[test]
    fn xm_openmpt_mode_e8x_e43_and_windows_1252_text() -> Result<(), String> {
        let s16 = sine_16();
        let len_u32 = u32::try_from(s16.len()).map_err(|_| String::from("len fits u32"))?;
        let tone_sample = sample_of(&s16, LoopKind::Forward, 0, len_u32)?;

        let mut e8x_bytes = write_xm(&song_of(
            1,
            vec![pattern_of(
                8,
                1,
                &[
                    (
                        0,
                        0,
                        C4,
                        1,
                        0,
                        Effect::Extended.as_u8(),
                        Extended::Pan.as_u8() << 4,
                    ),
                    (
                        4,
                        0,
                        0,
                        0,
                        0,
                        Effect::Extended.as_u8(),
                        (Extended::Pan.as_u8() << 4) | 0x0f,
                    ),
                ],
            )?],
            vec![0],
            vec![instrument_of(vec![tone_sample.clone()])?],
        )?)?;
        space_pad_title_and_tracker(&mut e8x_bytes);
        let e8x_tracker = parse_module_with(&e8x_bytes, PlayAs::Tracker)
            .map_err(|e| format!("refused: {e:?}"))?;
        let e8x_openmpt = parse_module_with(&e8x_bytes, PlayAs::Openmpt)
            .map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(
            e8x_tracker.module().rules().extended_pan,
            ExtendedPanRule::ByCommands
        );
        assert_eq!(
            e8x_openmpt.module().rules().extended_pan,
            ExtendedPanRule::S3m15
        );
        let e8x_tracker_pcm = engine_render(e8x_tracker.module(), COMPARE_RATE_F64)?;
        assert!(
            (level_db(&e8x_tracker_pcm.left) - level_db(&e8x_tracker_pcm.right)).abs() < 0.01,
            "Tracker E8x leaves center pan"
        );
        let e8x_cmp = compare_with_libopenmpt(&e8x_bytes, e8x_openmpt.module())?;
        assert!(
            e8x_cmp.left.correlation >= 0.99 && e8x_cmp.right.correlation >= 0.99,
            "OpenMPT E8x corr {}/{}",
            e8x_cmp.left.correlation,
            e8x_cmp.right.correlation
        );
        assert!(
            e8x_cmp.left.level_db.abs() <= 1.0 && e8x_cmp.right.level_db.abs() <= 1.0,
            "OpenMPT E8x level {}/{}",
            e8x_cmp.left.level_db,
            e8x_cmp.right.level_db
        );

        let mut e43_bytes = write_xm(&song_of(
            1,
            vec![pattern_of(
                8,
                1,
                &[
                    (
                        0,
                        0,
                        C6,
                        1,
                        0,
                        Effect::Extended.as_u8(),
                        (Extended::VibratoWave.as_u8() << 4) | 3,
                    ),
                    (1, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x48),
                    (2, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00),
                    (3, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00),
                ],
            )?],
            vec![0],
            vec![instrument_of(vec![tone_sample])?],
        )?)?;
        space_pad_title_and_tracker(&mut e43_bytes);
        let e43_tracker = parse_module_with(&e43_bytes, PlayAs::Tracker)
            .map_err(|e| format!("refused: {e:?}"))?;
        let e43_openmpt = parse_module_with(&e43_bytes, PlayAs::Openmpt)
            .map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(
            e43_tracker.module().rules().random_wave,
            RandomWaveRule::ByCommands
        );
        assert_eq!(
            e43_openmpt.module().rules().random_wave,
            RandomWaveRule::Table
        );
        let e43_ticks = |left: &[f32]| cents_by_tick(left, 6, 24, 960, (8_363.0 * 4.0) / 16.0);
        let e43_theirs = e43_ticks(&render_tracker(&e43_bytes, COMPARE_RATE)?.left)?;
        let e43_ours_openmpt =
            e43_ticks(&engine_render(e43_openmpt.module(), COMPARE_RATE_F64)?.left)?;
        let e43_ours_tracker =
            e43_ticks(&engine_render(e43_tracker.module(), COMPARE_RATE_F64)?.left)?;
        assert!(
            e43_ours_openmpt
                .iter()
                .zip(e43_ours_tracker.iter())
                .any(|(&o, &t)| (o - t).abs() > 15.0),
            "premise: random table parts from square wave"
        );
        for (i, (&oc, &tc)) in e43_ours_openmpt.iter().zip(e43_theirs.iter()).enumerate() {
            assert!(
                (oc - tc).abs() < 5.0,
                "E43 tick {i}: ours {oc:.1} vs theirs {tc:.1}"
            );
        }

        let mut text_bytes = song_nul_title("mark")?;
        if let Some(slot) = text_bytes.get_mut(17..20) {
            slot.copy_from_slice(&[0x80, 0x93, 0x00]);
        }
        let text_tracker = parse_module_with(&text_bytes, PlayAs::Tracker)
            .map_err(|e| format!("refused: {e:?}"))?;
        let text_openmpt = parse_module_with(&text_bytes, PlayAs::Openmpt)
            .map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(text_tracker.module().title(), "Çô");
        assert_eq!(text_openmpt.module().title(), "€“");
        Ok(())
    }

    #[test]
    fn xm_loop_played_faster_than_output_rate_keeps_level() -> Result<(), String> {
        let bytes = loop_song()?;
        let read =
            parse_module_with(&bytes, PlayAs::Tracker).map_err(|e| format!("refused: {e:?}"))?;
        let rate_48k =
            usize::try_from(COMPARE_RATE).map_err(|_| String::from("rate fits usize"))?;
        let rate_96k = rate_48k.saturating_mul(2);
        let ours = loop_levels(
            &engine_render(read.module(), COMPARE_RATE_F64)?.left,
            rate_48k,
        );
        let twice = loop_levels(
            &engine_render(read.module(), 2.0 * COMPARE_RATE_F64)?.left,
            rate_96k,
        );
        let theirs = loop_levels(&render_tracker(&bytes, COMPARE_RATE)?.left, rate_48k);
        let theirs_twice = loop_levels(
            &render_tracker_at(&bytes, COMPARE_RATE.saturating_mul(2))?.left,
            rate_96k,
        );
        let o0 = ours.first().copied().unwrap_or(f64::NAN);
        let o1 = ours.get(1).copied().unwrap_or(f64::NAN);
        let tw0 = twice.first().copied().unwrap_or(f64::NAN);
        let tw1 = twice.get(1).copied().unwrap_or(f64::NAN);
        let th0 = theirs.first().copied().unwrap_or(f64::NAN);
        let th1 = theirs.get(1).copied().unwrap_or(f64::NAN);
        let th_tw1 = theirs_twice.get(1).copied().unwrap_or(f64::NAN);

        for db in [o1, tw0, tw1] {
            assert!(
                (db - o0).abs() < 0.05,
                "ours {ours:?}, twice {twice:?}: {db:.2} vs {o0:.2}"
            );
        }
        assert!(
            (th0 - o0).abs() < 0.5,
            "premise: below Nyquist libopenmpt {th0:.2} vs ours {o0:.2}"
        );
        assert!(
            o1 - th1 > 1.5,
            "at 48 kHz libopenmpt cuts F-7: ours {o1:.2} vs theirs {th1:.2}"
        );
        assert!(
            (th_tw1 - tw1).abs() < 0.5,
            "at 96 kHz libopenmpt matches F-7: theirs {th_tw1:.2} vs ours {tw1:.2}"
        );
        Ok(())
    }
}

mod finetune {
    use std::f64::consts::PI;

    use lighttracker_engine::{
        Effect, Extended, FrequencyModel, LoopKind, Module, RelativeNotes, Sample, SampleFinetune,
        SampleParts, SampleVolume, Tuning, f64_to_f32, fast_tracker_rules, parse_module,
    };
    use lighttracker_fixtures::libopenmpt::{
        COMPARE_RATE, COMPARE_RATE_F64, cents_above, engine_render, held_pitches, render_tracker,
    };
    use lighttracker_fixtures::primitives::{round_i32, usize_to_f64};
    use lighttracker_fixtures::song::{
        CellAt, instrument_of, pattern_of, sample_loop, song_of, with_module_parts,
    };
    use lighttracker_fixtures::xm_families::space_pad_ft2_header;
    use lighttracker_fixtures::xm_writer::write_xm;

    const MOST_CENTS: f64 = 0.05;
    const ROWS_A_NOTE: usize = 8;
    const ROW_FRAMES: usize = 6 * 960;
    const C4: u8 = 49;
    const FINETUNES: [i8; 14] = [1, 2, 3, 4, 5, 6, 7, -1, -2, -3, -4, -5, -6, -7];
    const E5X_FINETUNE: u8 = 9;
    const BETWEEN_ENTRIES: [i8; 18] = [
        1, 2, 3, 4, 5, 6, 7, -1, -2, -3, -4, -5, -6, -7, 8, -8, 24, -24,
    ];

    fn sine_wave() -> Vec<f32> {
        (0..3_200_usize)
            .map(|frame| {
                let raw = round_i32(64.0 * ((2.0 * PI * usize_to_f64(frame)) / 16.0).sin());
                if raw == 0 {
                    0.0_f32
                } else {
                    f64_to_f32(f64::from(raw) / 128.0)
                }
            })
            .collect()
    }

    fn tuned_sample(sine: &[f32], finetune: i8) -> Result<Sample, String> {
        let len_u32 = u32::try_from(sine.len()).map_err(|_| String::from("len fits u32"))?;
        Sample::new(SampleParts {
            name: Box::from(""),
            data: sine.to_vec().into_boxed_slice(),
            right_data: None,
            opl: None,
            loop_: sample_loop(LoopKind::Forward, 0, len_u32)?,
            volume: SampleVolume::new(64.0).map_err(|e| e.to_string())?,
            panning: Some(128),
            tuning: Tuning::Relative {
                relative_note: 0,
                finetune,
            },
        })
        .map_err(|e| e.to_string())
    }

    fn build_song(periods: FrequencyModel, finetunes: &[i8]) -> Result<(Vec<u8>, Module), String> {
        let sine = sine_wave();
        let notes = finetunes.len().saturating_add(1);
        let mut cells: Vec<CellAt> = Vec::with_capacity(notes);
        let mut instruments = Vec::with_capacity(notes);
        for (index, &ft) in finetunes.iter().enumerate() {
            let row = u16::try_from(index.saturating_mul(ROWS_A_NOTE))
                .map_err(|_| String::from("row fits u16"))?;
            let inst_num =
                u8::try_from(index.saturating_add(1)).map_err(|_| String::from("inst fits u8"))?;
            cells.push((row, 0, C4, inst_num, 0, 0, 0));
            instruments.push(instrument_of(vec![tuned_sample(&sine, ft)?])?);
        }
        let e5x_row = u16::try_from(finetunes.len().saturating_mul(ROWS_A_NOTE))
            .map_err(|_| String::from("e5x row fits u16"))?;
        let notes_u8 = u8::try_from(notes).map_err(|_| String::from("notes fit u8"))?;
        cells.push((
            e5x_row,
            0,
            C4,
            notes_u8,
            0,
            Effect::Extended.as_u8(),
            (Extended::Finetune.as_u8() << 4) | E5X_FINETUNE,
        ));
        instruments.push(instrument_of(vec![tuned_sample(&sine, 0)?])?);

        let total_rows = u16::try_from(notes.saturating_mul(ROWS_A_NOTE))
            .map_err(|_| String::from("total rows fit u16"))?;
        let base = song_of(
            1,
            vec![pattern_of(total_rows, 1, &cells)?],
            vec![0],
            instruments,
        )?;
        let module = with_module_parts(&base, |p| p.rules = fast_tracker_rules(periods))?;
        let bytes = space_pad_ft2_header(&write_xm(&module)?);
        let read = parse_module(&bytes).map_err(|e| format!("refused: {e:?}"))?;
        assert!(
            read.warnings().is_empty(),
            "unexpected warnings: {:?}",
            read.warnings()
        );
        Ok((bytes, read.module().clone()))
    }

    fn stepped_i8(finetune: i8) -> i32 {
        i32::from(finetune).div_euclid(8) * 8
    }

    #[test]
    fn xm_sample_finetune_plays_in_ft2_sixteenths_linear() -> Result<(), String> {
        let (bytes, module) = build_song(FrequencyModel::Linear, &FINETUNES)?;
        let notes = FINETUNES.len().saturating_add(1);
        assert_eq!(module.rules().periods, FrequencyModel::Linear);
        let ours = held_pitches(
            &engine_render(&module, COMPARE_RATE_F64)?.left,
            notes,
            ROWS_A_NOTE,
            ROW_FRAMES,
        )?;
        let theirs = held_pitches(
            &render_tracker(&bytes, COMPARE_RATE)?.left,
            notes,
            ROWS_A_NOTE,
            ROW_FRAMES,
        )?;
        for (index, (&t, &o)) in theirs.iter().zip(ours.iter()).enumerate() {
            let cents = cents_above(t, o);
            assert!(
                cents.abs() < MOST_CENTS,
                "linear note {index}: {cents:.3} cents apart"
            );
        }
        Ok(())
    }

    #[test]
    fn xm_sample_finetune_plays_in_ft2_sixteenths_period() -> Result<(), String> {
        let (bytes, module) = build_song(FrequencyModel::Period, &FINETUNES)?;
        let notes = FINETUNES.len().saturating_add(1);
        assert_eq!(module.rules().periods, FrequencyModel::Period);
        let ours = held_pitches(
            &engine_render(&module, COMPARE_RATE_F64)?.left,
            notes,
            ROWS_A_NOTE,
            ROW_FRAMES,
        )?;
        let theirs = held_pitches(
            &render_tracker(&bytes, COMPARE_RATE)?.left,
            notes,
            ROWS_A_NOTE,
            ROW_FRAMES,
        )?;
        for (index, (&t, &o)) in theirs.iter().zip(ours.iter()).enumerate() {
            let cents = cents_above(t, o);
            assert!(
                cents.abs() < MOST_CENTS,
                "period note {index}: {cents:.3} cents apart"
            );
        }
        Ok(())
    }

    #[test]
    fn xm_sample_finetune_all_bits_plays_every_bit_distinct_from_ft2_sixteenths()
    -> Result<(), String> {
        let notes = FINETUNES.len().saturating_add(1);
        for periods in [FrequencyModel::Linear, FrequencyModel::Period] {
            let (_bytes, module) = build_song(periods, &FINETUNES)?;
            let mut parsed_finetunes = Vec::with_capacity(FINETUNES.len());
            for inst in module.instruments().iter().take(FINETUNES.len()) {
                let ft = match inst.samples().first().map(Sample::tuning) {
                    Some(Tuning::Relative { finetune, .. }) => finetune,
                    Some(Tuning::MiddleC { .. }) | None => {
                        return Err(String::from("expected relative tuning"));
                    }
                };
                parsed_finetunes.push(ft);
            }
            assert_eq!(parsed_finetunes, FINETUNES);
            assert!(
                parsed_finetunes
                    .iter()
                    .all(|&ft| stepped_i8(ft) != i32::from(ft))
            );

            let ft2_mod = with_module_parts(&module, |p| {
                p.rules.relative_notes = RelativeNotes::Exact;
            })?;
            let all_bits_mod = with_module_parts(&module, |p| {
                p.rules.sample_finetune = SampleFinetune::AllBits;
                p.rules.relative_notes = RelativeNotes::Exact;
            })?;
            let ft2_pitches = held_pitches(
                &engine_render(&ft2_mod, COMPARE_RATE_F64)?.left,
                notes,
                ROWS_A_NOTE,
                ROW_FRAMES,
            )?;
            let all_bits_pitches = held_pitches(
                &engine_render(&all_bits_mod, COMPARE_RATE_F64)?.left,
                notes,
                ROWS_A_NOTE,
                ROW_FRAMES,
            )?;
            for (index, &ft) in FINETUNES.iter().enumerate() {
                let expected_shift = f64::from(i32::from(ft) - stepped_i8(ft)) * (100.0 / 128.0);
                let measured_shift = cents_above(
                    all_bits_pitches.get(index).copied().unwrap_or(0.0),
                    ft2_pitches.get(index).copied().unwrap_or(0.0),
                );
                assert!(
                    (measured_shift - expected_shift).abs() < 0.25,
                    "{periods:?} note {index}: shift {measured_shift:.3} vs {expected_shift:.3} cents"
                );
            }
            let e59_diff = cents_above(
                all_bits_pitches
                    .get(FINETUNES.len())
                    .copied()
                    .unwrap_or(0.0),
                ft2_pitches.get(FINETUNES.len()).copied().unwrap_or(0.0),
            );
            assert!(e59_diff.abs() < 0.25, "E59 diff {e59_diff:.3}");
        }
        Ok(())
    }

    #[test]
    fn xm_amiga_table_between_eighths_matches_libopenmpt_and_mtm_table_rule() -> Result<(), String>
    {
        let (bytes, module) = build_song(FrequencyModel::Period, &BETWEEN_ENTRIES)?;
        let notes = BETWEEN_ENTRIES.len().saturating_add(1);
        assert_eq!(
            module.rules().relative_notes,
            RelativeNotes::FastTrackerSixteenths
        );
        let pitches_of = |relative_notes: RelativeNotes| -> Result<Vec<f64>, String> {
            let m = with_module_parts(&module, |p| p.rules.relative_notes = relative_notes)?;
            held_pitches(
                &engine_render(&m, COMPARE_RATE_F64)?.left,
                notes,
                ROWS_A_NOTE,
                ROW_FRAMES,
            )
        };
        let theirs = held_pitches(
            &render_tracker(&bytes, COMPARE_RATE)?.left,
            notes,
            ROWS_A_NOTE,
            ROW_FRAMES,
        )?;
        let exact = pitches_of(RelativeNotes::Exact)?;
        assert!(
            theirs
                .iter()
                .zip(exact.iter())
                .any(|(&t, &e)| cents_above(t, e).abs() > MOST_CENTS),
            "premise: exact diverges from libopenmpt between eighths"
        );
        for rule in [
            RelativeNotes::FastTrackerSixteenths,
            RelativeNotes::FastTrackerTable,
        ] {
            let ours = pitches_of(rule)?;
            for (index, (&t, &o)) in theirs.iter().zip(ours.iter()).enumerate() {
                let cents = cents_above(t, o);
                assert!(
                    cents.abs() < MOST_CENTS,
                    "{rule:?} note {index}: {cents:.3} cents apart"
                );
            }
        }
        Ok(())
    }
}

mod parse {
    use std::collections::BTreeSet;
    use std::num::NonZeroU8;

    use lighttracker_engine::{
        ClampedEnvelopePoints, EnvelopeName, ExcessEnvelopePoints, FilePart, FrequencyModel,
        Instrument, InstrumentPart, InvalidSampleLoopLength, InvalidVibratoTypeByte,
        KeymapOutOfRangeCount, LoopKind, LoopName, MODULE_MAX_BYTES, Module, ModuleFormat,
        NonEmptyVec, OldXmVersion, OutOfRangeOrderIndex, OutOfRangeSampleVolume, OutOfRangeSpeed,
        OutOfRangeTempo, OversizedByteCount, ParseWarning, Parsed, PatternPart, SampleIndex,
        SampleLoop, SamplePart, ShortHeaderBytes, VibratoType, XmError, XmField, XmRefusal,
        fast_tracker_rules, parse_xm,
    };
    use lighttracker_fixtures::primitives::{
        XorShift32, f64_to_usize_trunc, low_u8_usize, usize_to_f64,
    };
    use lighttracker_fixtures::showcase::{SHOWCASE_XM, showcase_module};
    use lighttracker_fixtures::song::{
        first_module_difference, sample_loop, with_instrument_parts, with_module_parts,
    };

    const LEAD: &str = "showcase-lead.xm";
    const WIDE: &str = "showcase-wide.xm";

    const AT_VERSION: usize = 58;
    const AT_HEADER_SIZE: usize = 60;
    const AT_SONG_LENGTH: usize = 64;
    const AT_RESTART: usize = 66;
    const AT_CHANNELS: usize = 68;
    const AT_PATTERNS: usize = 70;
    const AT_INSTRUMENTS: usize = 72;
    const AT_FLAGS: usize = 74;
    const AT_SPEED: usize = 76;
    const AT_TEMPO: usize = 78;
    const AT_ORDER_TABLE: usize = 80;
    const INSTRUMENT_HEADER_FIELDS: usize = 241;

    #[derive(Debug, Clone, Copy)]
    enum Edit {
        U8(usize, u8),
        U16(usize, u16),
        U32(usize, u32),
    }

    fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, String> {
        let slice = bytes
            .get(offset..offset.saturating_add(2))
            .ok_or_else(|| format!("u16 at {offset} out of bounds"))?;
        let arr: [u8; 2] = slice.try_into().map_err(|_| String::from("u16 bytes"))?;
        Ok(u16::from_le_bytes(arr))
    }

    fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, String> {
        let slice = bytes
            .get(offset..offset.saturating_add(4))
            .ok_or_else(|| format!("u32 at {offset} out of bounds"))?;
        let arr: [u8; 4] = slice.try_into().map_err(|_| String::from("u32 bytes"))?;
        Ok(u32::from_le_bytes(arr))
    }

    fn write_edit(copy: &mut [u8], edit: Edit) -> Result<(), String> {
        match edit {
            Edit::U8(at, val) => {
                let slot = copy
                    .get_mut(at)
                    .ok_or_else(|| format!("u8 edit at {at} out of bounds"))?;
                *slot = val;
            }
            Edit::U16(at, val) => {
                let slot = copy
                    .get_mut(at..at.saturating_add(2))
                    .ok_or_else(|| format!("u16 edit at {at} out of bounds"))?;
                slot.copy_from_slice(&val.to_le_bytes());
            }
            Edit::U32(at, val) => {
                let slot = copy
                    .get_mut(at..at.saturating_add(4))
                    .ok_or_else(|| format!("u32 edit at {at} out of bounds"))?;
                slot.copy_from_slice(&val.to_le_bytes());
            }
        }
        Ok(())
    }

    fn edited(bytes: &[u8], edits: &[Edit]) -> Result<Vec<u8>, String> {
        let mut copy = bytes.to_vec();
        for &edit in edits {
            write_edit(&mut copy, edit)?;
        }
        Ok(copy)
    }

    fn spliced(bytes: &[u8], at: usize, remove: usize, insert: &[u8]) -> Result<Vec<u8>, String> {
        let head = bytes
            .get(..at)
            .ok_or_else(|| format!("splice head ..{at} out of bounds"))?;
        let tail = bytes
            .get(at.saturating_add(remove)..)
            .ok_or_else(|| format!("splice tail {}.. out of bounds", at.saturating_add(remove)))?;
        let mut out = Vec::with_capacity(
            head.len()
                .saturating_add(insert.len())
                .saturating_add(tail.len()),
        );
        out.extend_from_slice(head);
        out.extend_from_slice(insert);
        out.extend_from_slice(tail);
        Ok(out)
    }

    #[derive(Debug)]
    struct LeadLayout {
        bytes: Vec<u8>,
        pat0: usize,
        pat3: usize,
        pat0_packed: u16,
        inst1: usize,
        inst3: usize,
        inst4: usize,
        inst5: usize,
        inst7: usize,
        sample_header: usize,
    }

    fn locate_lead() -> Result<LeadLayout, String> {
        let bytes = showcase_module(LEAD)?;
        let header_size =
            usize::try_from(read_u32_le(&bytes, AT_HEADER_SIZE)?).map_err(|_| "header_size")?;
        let pattern_count = usize::from(read_u16_le(&bytes, AT_PATTERNS)?);
        let instrument_count = usize::from(read_u16_le(&bytes, AT_INSTRUMENTS)?);
        let mut at = 60_usize.saturating_add(header_size);
        let mut patterns = Vec::with_capacity(pattern_count);
        for _ in 0..pattern_count {
            patterns.push(at);
            let pat_hdr = usize::try_from(read_u32_le(&bytes, at)?).map_err(|_| "pat_hdr")?;
            let packed = usize::from(read_u16_le(&bytes, at.saturating_add(7))?);
            at = at.saturating_add(pat_hdr).saturating_add(packed);
        }
        let mut instruments = Vec::with_capacity(instrument_count);
        for _ in 0..instrument_count {
            instruments.push(at);
            let inst_hdr = usize::try_from(read_u32_le(&bytes, at)?).map_err(|_| "inst_hdr")?;
            let sample_count = usize::from(read_u16_le(&bytes, at.saturating_add(27))?);
            if sample_count == 0 {
                at = at.saturating_add(inst_hdr);
            } else {
                let sample_hdr_size = usize::try_from(read_u32_le(&bytes, at.saturating_add(29))?)
                    .map_err(|_| "sample_hdr_size")?;
                let mut data_bytes = 0_usize;
                let mut sample_at = at.saturating_add(inst_hdr);
                for _ in 0..sample_count {
                    let s_len =
                        usize::try_from(read_u32_le(&bytes, sample_at)?).map_err(|_| "s_len")?;
                    data_bytes = data_bytes.saturating_add(s_len);
                    sample_at = sample_at.saturating_add(sample_hdr_size);
                }
                at = sample_at.saturating_add(data_bytes);
            }
        }
        let pat0 = patterns.first().copied().ok_or("pat0")?;
        let pat3 = patterns.get(3).copied().ok_or("pat3")?;
        let pat0_packed = read_u16_le(&bytes, pat0.saturating_add(7))?;
        let inst1 = instruments.first().copied().ok_or("inst1")?;
        let inst3 = instruments.get(2).copied().ok_or("inst3")?;
        let inst4 = instruments.get(3).copied().ok_or("inst4")?;
        let inst5 = instruments.get(4).copied().ok_or("inst5")?;
        let inst7 = instruments.get(6).copied().ok_or("inst7")?;
        let sample_header =
            usize::try_from(read_u32_le(&bytes, inst1)?).map_err(|_| "sample_header")?;
        Ok(LeadLayout {
            bytes,
            pat0,
            pat3,
            pat0_packed,
            inst1,
            inst3,
            inst4,
            inst5,
            inst7,
            sample_header,
        })
    }

    fn outcome_of(result: &Result<Parsed, XmError>) -> &'static str {
        match result {
            Ok(parsed) => {
                if parsed.warnings().is_empty() {
                    "ok"
                } else {
                    "ok with warnings"
                }
            }
            Err(XmError::TooLarge { .. }) => "tooLarge",
            Err(XmError::NotXm) => "notXm",
            Err(XmError::Refused(XmRefusal::OldVersion { .. })) => "oldVersion",
            Err(XmError::Refused(XmRefusal::InvalidHeader { .. })) => "invalidHeader",
            Err(XmError::Refused(XmRefusal::Truncated { .. })) => "truncated",
        }
    }

    fn inst_part(n: u8) -> Result<InstrumentPart, String> {
        NonZeroU8::new(n)
            .map(InstrumentPart)
            .ok_or_else(|| format!("instrument {n} non-zero"))
    }

    fn sample_part(inst: u8, s: u8) -> Result<SamplePart, String> {
        Ok(SamplePart {
            instrument: inst_part(inst)?,
            sample: SampleIndex::new(s).map_err(|e| e.to_string())?,
        })
    }

    fn instrument_at(parsed: &Parsed, number: usize) -> Option<&Instrument> {
        number
            .checked_sub(1)
            .and_then(|idx| parsed.module().instruments().get(idx))
    }

    fn lead_with_instrument(
        lead_module: &Module,
        number: usize,
        change: impl FnOnce(&Instrument) -> Result<Instrument, String>,
    ) -> Result<Module, String> {
        let mut insts = lead_module.instruments().to_vec();
        let idx = number
            .checked_sub(1)
            .ok_or_else(|| String::from("1-based instrument number"))?;
        let target = insts
            .get(idx)
            .ok_or_else(|| format!("missing instrument {number}"))?;
        let updated = change(target)?;
        if let Some(slot) = insts.get_mut(idx) {
            *slot = updated;
        }
        with_module_parts(lead_module, |p| p.instruments = insts.into_boxed_slice())
    }

    fn instrument3_with(loc: &LeadLayout, count: u16) -> Result<Vec<u8>, String> {
        let extra = usize::from(count.saturating_sub(1)).saturating_mul(40);
        let relaid = spliced(
            &loc.bytes,
            loc.inst3
                .saturating_add(loc.sample_header)
                .saturating_add(40),
            0,
            &vec![0_u8; extra],
        )?;
        edited(&relaid, &[Edit::U16(loc.inst3.saturating_add(27), count)])
    }

    #[test]
    fn showcase_xm_files_parse_cleanly_with_no_warnings() -> Result<(), String> {
        for file in SHOWCASE_XM {
            let bytes = showcase_module(file)?;
            assert_eq!(outcome_of(&parse_xm(&bytes)), "ok", "{file}");
        }
        Ok(())
    }

    #[test]
    fn showcase_xm_truncation_cuts_reach_all_four_outcomes() -> Result<(), String> {
        for file in SHOWCASE_XM {
            let whole = showcase_module(file)?;
            let mut cuts = BTreeSet::new();
            for cut in 0..=512_usize {
                cuts.insert(cut.min(whole.len()));
            }
            for step in 0..200_usize {
                let cut = f64_to_usize_trunc(
                    ((usize_to_f64(step) * usize_to_f64(whole.len())) / 199.0).round(),
                );
                cuts.insert(cut.min(whole.len()));
            }
            let mut outcomes = BTreeSet::new();
            for cut in cuts {
                let slice = whole.get(..cut).unwrap_or(&[]);
                outcomes.insert(outcome_of(&parse_xm(slice)));
            }
            let got: Vec<&str> = outcomes.into_iter().collect();
            assert_eq!(
                got.as_slice(),
                ["notXm", "ok", "ok with warnings", "truncated"].as_slice(),
                "{file}"
            );
        }
        Ok(())
    }

    #[test]
    fn crafted_xm_refusals() -> Result<(), String> {
        let loc = locate_lead()?;
        let s3m = showcase_module("showcase-stereo.s3m")?;
        let oversized = vec![0_u8; MODULE_MAX_BYTES.saturating_add(1)];
        let cut_in_orders = edited(&loc.bytes, &[Edit::U16(AT_CHANNELS, 0)])?
            .get(..100)
            .ok_or_else(|| String::from("cut to 100"))?
            .to_vec();

        let cases = [
            (
                "version 0x0103",
                edited(&loc.bytes, &[Edit::U16(AT_VERSION, 0x0103)])?,
                XmError::Refused(XmRefusal::OldVersion {
                    version: OldXmVersion::new(0x0103).map_err(|e| e.to_string())?,
                }),
            ),
            (
                "channels 0",
                edited(&loc.bytes, &[Edit::U16(AT_CHANNELS, 0)])?,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::Channels,
                }),
            ),
            (
                "channels 33",
                edited(&loc.bytes, &[Edit::U16(AT_CHANNELS, 33)])?,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::Channels,
                }),
            ),
            (
                "song length 0",
                edited(&loc.bytes, &[Edit::U16(AT_SONG_LENGTH, 0)])?,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::SongLength,
                }),
            ),
            (
                "song length 257",
                edited(&loc.bytes, &[Edit::U16(AT_SONG_LENGTH, 257)])?,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::SongLength,
                }),
            ),
            (
                "header size 19",
                edited(&loc.bytes, &[Edit::U32(AT_HEADER_SIZE, 19)])?,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::HeaderSize,
                }),
            ),
            (
                "header size 5000",
                edited(&loc.bytes, &[Edit::U32(AT_HEADER_SIZE, 5_000)])?,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::HeaderSize,
                }),
            ),
            (
                "patterns 257",
                edited(&loc.bytes, &[Edit::U16(AT_PATTERNS, 257)])?,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::Patterns,
                }),
            ),
            (
                "instruments 129",
                edited(&loc.bytes, &[Edit::U16(AT_INSTRUMENTS, 129)])?,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::Instruments,
                }),
            ),
            (
                "pattern 0 with 0 rows",
                edited(&loc.bytes, &[Edit::U16(loc.pat0.saturating_add(5), 0)])?,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::PatternRows(PatternPart(0)),
                }),
            ),
            (
                "pattern 0 with 257 rows",
                edited(&loc.bytes, &[Edit::U16(loc.pat0.saturating_add(5), 257)])?,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::PatternRows(PatternPart(0)),
                }),
            ),
            (
                "pattern 3 with 0 rows",
                edited(&loc.bytes, &[Edit::U16(loc.pat3.saturating_add(5), 0)])?,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::PatternRows(PatternPart(3)),
                }),
            ),
            (
                "pattern 3 with 257 rows",
                edited(&loc.bytes, &[Edit::U16(loc.pat3.saturating_add(5), 257)])?,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::PatternRows(PatternPart(3)),
                }),
            ),
            ("an S3M file", s3m, XmError::NotXm),
            (
                "a magic in the wrong case",
                edited(&loc.bytes, &[Edit::U8(0, b'e')])?,
                XmError::NotXm,
            ),
            (
                "one byte over 64 MiB",
                oversized,
                XmError::TooLarge {
                    bytes: OversizedByteCount::new(64 * 1024 * 1024 + 1)
                        .map_err(|e| e.to_string())?,
                },
            ),
            (
                "a last cell running past its packed size",
                edited(
                    &loc.bytes,
                    &[Edit::U16(
                        loc.pat0.saturating_add(7),
                        loc.pat0_packed.saturating_sub(1),
                    )],
                )?,
                XmError::Refused(XmRefusal::Truncated {
                    what: FilePart::Pattern(PatternPart(0)),
                }),
            ),
            (
                "channels 0 in a file cut inside the order table",
                cut_in_orders,
                XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::Channels,
                }),
            ),
        ];

        for (name, bytes, expected) in cases {
            assert_eq!(parse_xm(&bytes).err(), Some(expected), "refusing {name}");
        }
        Ok(())
    }

    #[test]
    fn header_failing_two_checks_refuses_first_checked_for_every_pair() -> Result<(), String> {
        let loc = locate_lead()?;
        let checks: [(XmField, Edit); 5] = [
            (XmField::HeaderSize, Edit::U32(AT_HEADER_SIZE, 19)),
            (XmField::Channels, Edit::U16(AT_CHANNELS, 0)),
            (XmField::SongLength, Edit::U16(AT_SONG_LENGTH, 257)),
            (XmField::Patterns, Edit::U16(AT_PATTERNS, 257)),
            (XmField::Instruments, Edit::U16(AT_INSTRUMENTS, 129)),
        ];
        let mut pairs = 0_usize;
        for (index, &(first_field, first_edit)) in checks.iter().enumerate() {
            for &(second_field, second_edit) in checks.get(index.saturating_add(1)..).unwrap_or(&[])
            {
                for edits in [[first_edit, second_edit], [second_edit, first_edit]] {
                    let actual = parse_xm(&edited(&loc.bytes, &edits)?);
                    assert_eq!(
                        actual.err(),
                        Some(XmError::Refused(XmRefusal::InvalidHeader {
                            field: first_field,
                        })),
                        "{first_field:?} and {second_field:?}"
                    );
                }
                pairs = pairs.saturating_add(1);
            }
        }
        for (field, edit) in checks {
            assert_eq!(
                parse_xm(&edited(&loc.bytes, &[edit])?).err(),
                Some(XmError::Refused(XmRefusal::InvalidHeader { field }))
            );
        }
        assert_eq!(pairs, 10);
        Ok(())
    }

    #[test]
    fn boundary_limits_pass_their_own_header_check() -> Result<(), String> {
        let loc = locate_lead()?;
        let limits: [(&str, Edit, XmField); 9] = [
            ("channels 1", Edit::U16(AT_CHANNELS, 1), XmField::Channels),
            ("channels 32", Edit::U16(AT_CHANNELS, 32), XmField::Channels),
            (
                "song length 1",
                Edit::U16(AT_SONG_LENGTH, 1),
                XmField::SongLength,
            ),
            (
                "song length 256",
                Edit::U16(AT_SONG_LENGTH, 256),
                XmField::SongLength,
            ),
            (
                "header size 4096",
                Edit::U32(AT_HEADER_SIZE, 4_096),
                XmField::HeaderSize,
            ),
            (
                "patterns 256",
                Edit::U16(AT_PATTERNS, 256),
                XmField::Patterns,
            ),
            (
                "instruments 128",
                Edit::U16(AT_INSTRUMENTS, 128),
                XmField::Instruments,
            ),
            (
                "pattern 0 with 1 row",
                Edit::U16(loc.pat0.saturating_add(5), 1),
                XmField::PatternRows(PatternPart(0)),
            ),
            (
                "pattern 0 with 256 rows",
                Edit::U16(loc.pat0.saturating_add(5), 256),
                XmField::PatternRows(PatternPart(0)),
            ),
        ];
        for (name, edit, field) in limits {
            let result = parse_xm(&edited(&loc.bytes, &[edit])?);
            assert_ne!(
                result.err(),
                Some(XmError::Refused(XmRefusal::InvalidHeader { field })),
                "letting {name} through"
            );
        }
        Ok(())
    }

    #[test]
    fn file_at_exactly_64_mib_is_read() -> Result<(), String> {
        let lead = showcase_module(LEAD)?;
        let mut bytes = vec![0_u8; MODULE_MAX_BYTES];
        if let Some(dst) = bytes.get_mut(..lead.len()) {
            dst.copy_from_slice(&lead);
        }
        assert_eq!(outcome_of(&parse_xm(&bytes)), "ok");
        Ok(())
    }

    #[test]
    fn all_repairs_produce_expected_values_and_warnings() -> Result<(), String> {
        let loc = locate_lead()?;
        let vol_env = loc.inst1.saturating_add(225);
        let loop_at = loc.inst5.saturating_add(loc.sample_header);
        let read_edited = |edits: &[Edit]| -> Result<Parsed, String> {
            parse_xm(&edited(&loc.bytes, edits)?).map_err(|e| format!("refused: {e:?}"))
        };
        type EnvSummary = (usize, Option<u8>, Option<u8>, Option<u8>);
        let vol_env_summary = |parsed: &Parsed| -> Option<EnvSummary> {
            let env = instrument_at(parsed, 1)?.volume_envelope()?;
            Some((
                env.points().len(),
                env.sustain_point(),
                env.loop_start(),
                env.loop_end(),
            ))
        };
        let inst5_loop = |parsed: &Parsed| -> Option<SampleLoop> {
            Some(instrument_at(parsed, 5)?.samples().first()?.loop_())
        };

        let p = read_edited(&[Edit::U16(AT_RESTART, 7)])?;
        assert_eq!(p.module().restart_order(), 7);
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U16(AT_RESTART, 8)])?;
        assert_eq!(p.module().restart_order(), 0);
        assert_eq!(
            p.warnings(),
            &[ParseWarning::RestartOutOfRange { restart_order: 8 }]
        );

        let p = read_edited(&[Edit::U16(AT_SPEED, 0)])?;
        assert_eq!(p.module().default_speed().get(), 6);
        assert_eq!(
            p.warnings(),
            &[ParseWarning::SpeedOutOfRange {
                speed: OutOfRangeSpeed::new(0).map_err(|e| e.to_string())?,
            }]
        );

        let p = read_edited(&[Edit::U16(AT_SPEED, 31)])?;
        assert_eq!(p.module().default_speed().get(), 31);
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U16(AT_SPEED, 32)])?;
        assert_eq!(p.module().default_speed().get(), 6);
        assert_eq!(
            p.warnings(),
            &[ParseWarning::SpeedOutOfRange {
                speed: OutOfRangeSpeed::new(32).map_err(|e| e.to_string())?,
            }]
        );

        let p = read_edited(&[Edit::U16(AT_TEMPO, 31)])?;
        assert_eq!(p.module().default_tempo().to_bits(), 125.0_f64.to_bits());
        assert_eq!(
            p.warnings(),
            &[ParseWarning::TempoOutOfRange {
                tempo: OutOfRangeTempo::new(31).map_err(|e| e.to_string())?,
            }]
        );

        let p = read_edited(&[Edit::U16(AT_TEMPO, 32)])?;
        assert_eq!(p.module().default_tempo().to_bits(), 32.0_f64.to_bits());
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U16(AT_TEMPO, 255)])?;
        assert_eq!(p.module().default_tempo().to_bits(), 255.0_f64.to_bits());
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U16(AT_TEMPO, 300)])?;
        assert_eq!(p.module().default_tempo().to_bits(), 125.0_f64.to_bits());
        assert_eq!(
            p.warnings(),
            &[ParseWarning::TempoOutOfRange {
                tempo: OutOfRangeTempo::new(300).map_err(|e| e.to_string())?,
            }]
        );

        let p = read_edited(&[
            Edit::U16(AT_SPEED, 0),
            Edit::U16(AT_TEMPO, 300),
            Edit::U16(AT_RESTART, 200),
        ])?;
        assert_eq!(p.module().default_speed().get(), 6);
        assert_eq!(p.module().default_tempo().to_bits(), 125.0_f64.to_bits());
        assert_eq!(p.module().restart_order(), 0);
        assert_eq!(
            p.warnings(),
            &[
                ParseWarning::RestartOutOfRange { restart_order: 200 },
                ParseWarning::SpeedOutOfRange {
                    speed: OutOfRangeSpeed::new(0).map_err(|e| e.to_string())?,
                },
                ParseWarning::TempoOutOfRange {
                    tempo: OutOfRangeTempo::new(300).map_err(|e| e.to_string())?,
                },
            ]
        );

        let p = read_edited(&[Edit::U16(AT_FLAGS, 0)])?;
        assert_eq!(p.module().rules().periods, FrequencyModel::Period);
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U8(AT_ORDER_TABLE, 3)])?;
        assert_eq!(p.module().restart_order(), 0);
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U8(AT_ORDER_TABLE, 4)])?;
        assert_eq!(p.module().restart_order(), 0);
        assert_eq!(
            p.warnings(),
            &[ParseWarning::OrderOutOfRange {
                order: OutOfRangeOrderIndex::new(0).map_err(|e| e.to_string())?,
                pattern: 4,
            }]
        );

        let p = read_edited(&[
            Edit::U8(loc.inst1.saturating_add(33), 1),
            Edit::U8(loc.inst1.saturating_add(34), 2),
        ])?;
        assert_eq!(
            instrument_at(&p, 1).and_then(|i| i.keymap().get(0..3)),
            Some([1_u8, 0, 0].as_slice())
        );
        assert_eq!(
            p.warnings(),
            &[ParseWarning::KeymapOutOfRange {
                what: inst_part(1)?,
                notes: KeymapOutOfRangeCount::new(1).map_err(|e| e.to_string())?,
            }]
        );

        let p = read_edited(&[Edit::U8(
            loc.inst3
                .saturating_add(loc.sample_header)
                .saturating_add(12),
            64,
        )])?;
        assert_eq!(
            instrument_at(&p, 3)
                .and_then(|i| i.samples().first())
                .map(|s| s.volume().to_bits()),
            Some(64.0_f64.to_bits())
        );
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U8(
            loc.inst3
                .saturating_add(loc.sample_header)
                .saturating_add(12),
            65,
        )])?;
        assert_eq!(
            instrument_at(&p, 3)
                .and_then(|i| i.samples().first())
                .map(|s| s.volume().to_bits()),
            Some(64.0_f64.to_bits())
        );
        assert_eq!(
            p.warnings(),
            &[ParseWarning::SampleVolumeOutOfRange {
                what: sample_part(3, 1)?,
                volume: OutOfRangeSampleVolume::new(65).map_err(|e| e.to_string())?,
            }]
        );

        let p = read_edited(&[Edit::U8(loop_at.saturating_add(14), 3)])?;
        assert_eq!(
            inst5_loop(&p).map(SampleLoop::kind),
            Some(LoopKind::PingPong)
        );
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U32(loop_at.saturating_add(8), 600)])?;
        assert_eq!(
            inst5_loop(&p),
            Some(sample_loop(LoopKind::Forward, 64, 512 - 64)?)
        );
        assert_eq!(
            p.warnings(),
            &[ParseWarning::SampleLoopOutOfRange {
                what: sample_part(5, 1)?,
                loop_name: LoopName::Loop,
                loop_start: 64,
                loop_length: InvalidSampleLoopLength::new(600).map_err(|e| e.to_string())?,
            }]
        );

        let p = read_edited(&[Edit::U32(loop_at.saturating_add(4), 600)])?;
        assert_eq!(inst5_loop(&p), Some(SampleLoop::None));
        assert_eq!(
            p.warnings(),
            &[ParseWarning::SampleLoopOutOfRange {
                what: sample_part(5, 1)?,
                loop_name: LoopName::Loop,
                loop_start: 600,
                loop_length: InvalidSampleLoopLength::new(256).map_err(|e| e.to_string())?,
            }]
        );

        let p = read_edited(&[Edit::U32(loop_at.saturating_add(8), 1)])?;
        assert_eq!(inst5_loop(&p), Some(SampleLoop::None));
        assert_eq!(
            p.warnings(),
            &[ParseWarning::SampleLoopOutOfRange {
                what: sample_part(5, 1)?,
                loop_name: LoopName::Loop,
                loop_start: 64,
                loop_length: InvalidSampleLoopLength::new(1).map_err(|e| e.to_string())?,
            }]
        );

        let p = read_edited(&[Edit::U32(loop_at.saturating_add(8), 2)])?;
        assert_eq!(inst5_loop(&p), Some(sample_loop(LoopKind::Forward, 64, 2)?));
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U8(
            loc.inst7
                .saturating_add(loc.sample_header)
                .saturating_add(14),
            16,
        )])?;
        assert_eq!(
            instrument_at(&p, 7)
                .and_then(|i| i.samples().first())
                .map(|s| s.data().len()),
            Some(1023 / 2)
        );
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U8(vol_env.saturating_add(2), 3)])?;
        assert_eq!(vol_env_summary(&p), Some((4, Some(3), Some(1), Some(2))));
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U8(vol_env.saturating_add(2), 4)])?;
        assert_eq!(vol_env_summary(&p), Some((4, None, Some(1), Some(2))));
        assert_eq!(
            p.warnings(),
            &[ParseWarning::EnvelopeSustainOutOfRange {
                what: inst_part(1)?,
                envelope: EnvelopeName::Volume,
                sustain_point: NonZeroU8::new(4).ok_or("4")?,
            }]
        );

        let p = read_edited(&[Edit::U8(vol_env.saturating_add(4), 4)])?;
        assert_eq!(vol_env_summary(&p), Some((4, Some(1), None, None)));
        assert_eq!(
            p.warnings(),
            &[ParseWarning::EnvelopeLoopOutOfRange {
                what: inst_part(1)?,
                envelope: EnvelopeName::Volume,
                loop_name: LoopName::Loop,
                loop_start: 1,
                loop_end: 4,
            }]
        );

        let p = read_edited(&[
            Edit::U8(vol_env.saturating_add(3), 2),
            Edit::U8(vol_env.saturating_add(4), 1),
        ])?;
        assert_eq!(vol_env_summary(&p), Some((4, Some(1), None, None)));
        assert_eq!(
            p.warnings(),
            &[ParseWarning::EnvelopeLoopOutOfRange {
                what: inst_part(1)?,
                envelope: EnvelopeName::Volume,
                loop_name: LoopName::Loop,
                loop_start: 2,
                loop_end: 1,
            }]
        );

        let p = read_edited(&[Edit::U8(vol_env, 13)])?;
        assert_eq!(vol_env_summary(&p), Some((12, Some(1), Some(1), Some(2))));
        assert_eq!(
            p.warnings(),
            &[ParseWarning::EnvelopePointsOutOfRange {
                what: inst_part(1)?,
                envelope: EnvelopeName::Volume,
                points: ExcessEnvelopePoints::new(13, 12).map_err(|e| e.to_string())?,
            }]
        );

        let p = read_edited(&[
            Edit::U8(vol_env, 1),
            Edit::U8(vol_env.saturating_add(2), 0),
            Edit::U8(vol_env.saturating_add(3), 0),
            Edit::U8(vol_env.saturating_add(4), 1),
        ])?;
        assert_eq!(vol_env_summary(&p), Some((1, Some(0), None, None)));
        assert_eq!(
            p.warnings(),
            &[ParseWarning::EnvelopeLoopOutOfRange {
                what: inst_part(1)?,
                envelope: EnvelopeName::Volume,
                loop_name: LoopName::Loop,
                loop_start: 0,
                loop_end: 1,
            }]
        );

        let p = read_edited(&[Edit::U8(vol_env.saturating_add(8), 1)])?;
        assert_eq!(vol_env_summary(&p), Some((4, None, None, None)));
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U8(vol_env, 0)])?;
        assert_eq!(vol_env_summary(&p), None);
        assert!(p.warnings().is_empty());

        let p = read_edited(&[Edit::U8(vol_env.saturating_add(8), 6)])?;
        assert_eq!(vol_env_summary(&p), None);
        assert!(p.warnings().is_empty());

        let p = read_edited(&[
            Edit::U8(loc.inst1.saturating_add(235), 2),
            Edit::U8(loc.inst1.saturating_add(236), 7),
        ])?;
        let i1 = instrument_at(&p, 1).ok_or("inst 1")?;
        assert_eq!(
            [
                i1.vibrato_type().as_u8(),
                i1.vibrato_sweep(),
                i1.vibrato_depth(),
                i1.vibrato_rate(),
            ],
            [2, 7, 12, 20]
        );
        assert!(p.warnings().is_empty());
        Ok(())
    }

    #[test]
    fn stated_header_sizes_versions_trailing_bytes_and_warning_ordering() -> Result<(), String> {
        let loc = locate_lead()?;
        let lead_module = parse_xm(&loc.bytes)
            .map_err(|e| format!("lead refused: {e:?}"))?
            .module()
            .clone();

        let bytes = edited(&loc.bytes, &[Edit::U32(loc.inst3.saturating_add(29), 39)])?;
        let parsed = parse_xm(&bytes).map_err(|e| format!("refused: {e:?}"))?;
        assert!(parsed.warnings().is_empty());
        assert_eq!(first_module_difference(parsed.module(), &lead_module), None);

        let inst4_size = usize::try_from(read_u32_le(&loc.bytes, loc.inst4)?).map_err(|_| "u32")?;
        let relaid = spliced(
            &loc.bytes,
            loc.inst4.saturating_add(29),
            inst4_size.saturating_sub(29),
            &[],
        )?;
        let bytes = edited(&relaid, &[Edit::U32(loc.inst4, 28)])?;
        let parsed = parse_xm(&bytes).map_err(|e| format!("refused: {e:?}"))?;
        assert!(parsed.warnings().is_empty());
        assert_eq!(first_module_difference(parsed.module(), &lead_module), None);

        for version in [0x0105_u16, 0x0200, 0xffff] {
            let bytes = edited(&loc.bytes, &[Edit::U16(AT_VERSION, version)])?;
            let parsed = parse_xm(&bytes).map_err(|e| format!("refused: {e:?}"))?;
            assert!(parsed.warnings().is_empty(), "version {version:#x}");
            assert_eq!(
                first_module_difference(parsed.module(), &lead_module),
                None,
                "version {version:#x}"
            );
        }

        let edited_order = edited(&loc.bytes, &[Edit::U8(AT_ORDER_TABLE, 4)])?;
        let cut = edited_order
            .get(..loc.inst5.saturating_add(100))
            .ok_or("cut")?;
        let parsed = parse_xm(cut).map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(
            parsed.warnings(),
            &[
                ParseWarning::Truncated {
                    what: FilePart::Instrument(inst_part(5)?),
                },
                ParseWarning::OrderOutOfRange {
                    order: OutOfRangeOrderIndex::new(0).map_err(|e| e.to_string())?,
                    pattern: 4,
                },
            ]
        );

        let relaid = spliced(
            &loc.bytes,
            loc.pat0
                .saturating_add(9)
                .saturating_add(usize::from(loc.pat0_packed)),
            0,
            &[0x9f],
        )?;
        let bytes = edited(
            &relaid,
            &[Edit::U16(
                loc.pat0.saturating_add(7),
                loc.pat0_packed.saturating_add(1),
            )],
        )?;
        let parsed = parse_xm(&bytes).map_err(|e| format!("refused: {e:?}"))?;
        assert!(parsed.warnings().is_empty());
        assert_eq!(first_module_difference(parsed.module(), &lead_module), None);

        assert_eq!(
            parse_xm(&edited(&loc.bytes, &[Edit::U32(AT_HEADER_SIZE, 20)])?).err(),
            Some(XmError::Refused(XmRefusal::InvalidHeader {
                field: XmField::HeaderSize,
            }))
        );
        let relaid_28 = edited(
            &spliced(&loc.bytes, AT_ORDER_TABLE.saturating_add(8), 256 - 8, &[])?,
            &[Edit::U32(AT_HEADER_SIZE, 28)],
        )?;
        let parsed_28 = parse_xm(&relaid_28).map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(
            first_module_difference(parsed_28.module(), &lead_module),
            None
        );
        assert_eq!(
            parsed_28.warnings(),
            &[ParseWarning::ShortHeader {
                what: FilePart::Header,
                bytes: ShortHeaderBytes::new(28).map_err(|e| e.to_string())?,
            }]
        );

        let relaid_25 = edited(
            &spliced(&loc.bytes, AT_ORDER_TABLE.saturating_add(5), 256 - 5, &[])?,
            &[Edit::U32(AT_HEADER_SIZE, 25)],
        )?;
        let parsed_25 = parse_xm(&relaid_25).map_err(|e| format!("refused: {e:?}"))?;
        let first_five = NonEmptyVec::try_from_vec(
            lead_module
                .orders()
                .get(..5)
                .ok_or("first 5 orders")?
                .to_vec(),
        )
        .map_err(|e| e.to_string())?;
        let expected_cut = with_module_parts(&lead_module, |p| p.orders = first_five)?;
        assert_eq!(
            first_module_difference(parsed_25.module(), &expected_cut),
            None
        );
        assert_eq!(
            parsed_25.warnings(),
            &[ParseWarning::ShortHeader {
                what: FilePart::Header,
                bytes: ShortHeaderBytes::new(25).map_err(|e| e.to_string())?,
            }]
        );

        assert_eq!(
            parse_xm(&edited(&loc.bytes, &[Edit::U32(AT_HEADER_SIZE, 200)])?).err(),
            Some(XmError::Refused(XmRefusal::InvalidHeader {
                field: XmField::PatternHeaderSize(PatternPart(0)),
            }))
        );

        for size in [0_u32, 8] {
            assert_eq!(
                parse_xm(&edited(&loc.bytes, &[Edit::U32(loc.pat0, size)])?).err(),
                Some(XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::PatternHeaderSize(PatternPart(0)),
                }))
            );
        }
        assert_eq!(
            parse_xm(&edited(&loc.bytes, &[Edit::U32(loc.pat3, 8)])?).err(),
            Some(XmError::Refused(XmRefusal::InvalidHeader {
                field: XmField::PatternHeaderSize(PatternPart(3)),
            }))
        );
        let pat10 = edited(
            &spliced(&loc.bytes, loc.pat0.saturating_add(9), 0, &[0])?,
            &[Edit::U32(loc.pat0, 10)],
        )?;
        let parsed_pat10 = parse_xm(&pat10).map_err(|e| format!("refused: {e:?}"))?;
        assert!(parsed_pat10.warnings().is_empty());
        assert_eq!(
            first_module_difference(parsed_pat10.module(), &lead_module),
            None
        );

        let parsed_zero = parse_xm(&edited(&loc.bytes, &[Edit::U32(loc.inst1, 0)])?)
            .map_err(|e| format!("refused: {e:?}"))?;
        assert_eq!(
            first_module_difference(parsed_zero.module(), &lead_module),
            None
        );
        assert_eq!(
            parsed_zero.warnings(),
            &[ParseWarning::ShortHeader {
                what: FilePart::Instrument(inst_part(1)?),
                bytes: ShortHeaderBytes::new(0).map_err(|e| e.to_string())?,
            }]
        );

        let relaid_239 = edited(
            &spliced(
                &loc.bytes,
                loc.inst1.saturating_add(239),
                loc.sample_header.saturating_sub(239),
                &[],
            )?,
            &[Edit::U32(loc.inst1, 239)],
        )?;
        let parsed_239 = parse_xm(&relaid_239).map_err(|e| format!("refused: {e:?}"))?;
        let exp_239 = lead_with_instrument(&lead_module, 1, |inst| {
            with_instrument_parts(inst, |p| p.fadeout = 0)
        })?;
        assert_eq!(first_module_difference(parsed_239.module(), &exp_239), None);
        assert_eq!(
            parsed_239.warnings(),
            &[ParseWarning::ShortHeader {
                what: FilePart::Instrument(inst_part(1)?),
                bytes: ShortHeaderBytes::new(239).map_err(|e| e.to_string())?,
            }]
        );

        let relaid_235 = edited(
            &spliced(
                &loc.bytes,
                loc.inst1.saturating_add(235),
                loc.sample_header.saturating_sub(235),
                &[],
            )?,
            &[Edit::U32(loc.inst1, 235)],
        )?;
        let parsed_235 = parse_xm(&relaid_235).map_err(|e| format!("refused: {e:?}"))?;
        let exp_235 = lead_with_instrument(&lead_module, 1, |inst| {
            with_instrument_parts(inst, |p| {
                p.fadeout = 0;
                p.vibrato_type = VibratoType::Sine;
                p.vibrato_sweep = 0;
                p.vibrato_depth = 0;
                p.vibrato_rate = 0;
            })
        })?;
        assert_eq!(first_module_difference(parsed_235.module(), &exp_235), None);
        assert_eq!(
            parsed_235.warnings(),
            &[ParseWarning::ShortHeader {
                what: FilePart::Instrument(inst_part(1)?),
                bytes: ShortHeaderBytes::new(235).map_err(|e| e.to_string())?,
            }]
        );

        let relaid_241 = edited(
            &spliced(
                &loc.bytes,
                loc.inst1.saturating_add(INSTRUMENT_HEADER_FIELDS),
                loc.sample_header.saturating_sub(INSTRUMENT_HEADER_FIELDS),
                &[],
            )?,
            &[Edit::U32(
                loc.inst1,
                u32::try_from(INSTRUMENT_HEADER_FIELDS).map_err(|_| "241")?,
            )],
        )?;
        let parsed_241 = parse_xm(&relaid_241).map_err(|e| format!("refused: {e:?}"))?;
        assert!(parsed_241.warnings().is_empty());
        assert_eq!(
            first_module_difference(parsed_241.module(), &lead_module),
            None
        );

        for size in [1_u32, 28] {
            assert_eq!(
                parse_xm(&edited(&loc.bytes, &[Edit::U32(loc.inst1, size)])?).err(),
                Some(XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::InstrumentHeaderSize(inst_part(1)?),
                }))
            );
        }
        Ok(())
    }

    #[test]
    fn sample_count_limits_and_64_mib_sample_headers_guard() -> Result<(), String> {
        let loc = locate_lead()?;
        let lead_module = parse_xm(&loc.bytes)
            .map_err(|e| format!("lead refused: {e:?}"))?
            .module()
            .clone();

        let parsed_32 =
            parse_xm(&instrument3_with(&loc, 32)?).map_err(|e| format!("refused: {e:?}"))?;
        let samples = instrument_at(&parsed_32, 3).ok_or("inst 3")?.samples();
        assert_eq!(samples.len(), 32);
        let orig_sample = lead_module
            .instruments()
            .get(2)
            .and_then(|i| i.samples().first())
            .ok_or("orig sample")?;
        assert!(samples.first().is_some_and(|s| s.bit_eq(orig_sample)));
        assert!(
            samples
                .get(1..)
                .unwrap_or(&[])
                .iter()
                .all(|s| s.data().is_empty() && s.loop_() == SampleLoop::None)
        );
        assert!(parsed_32.warnings().is_empty());
        let samples_box = samples.to_vec().into_boxed_slice();
        let expected = lead_with_instrument(&lead_module, 3, |inst| {
            with_instrument_parts(inst, |p| p.samples = samples_box)
        })?;
        assert_eq!(first_module_difference(parsed_32.module(), &expected), None);

        for count in [33_u16, 255, 65_535] {
            assert_eq!(
                parse_xm(&edited(
                    &loc.bytes,
                    &[Edit::U16(loc.inst3.saturating_add(27), count)]
                )?)
                .err(),
                Some(XmError::Refused(XmRefusal::InvalidHeader {
                    field: XmField::InstrumentSamples(inst_part(3)?),
                }))
            );
        }
        assert_eq!(
            parse_xm(&instrument3_with(&loc, 33)?).err(),
            Some(XmError::Refused(XmRefusal::InvalidHeader {
                field: XmField::InstrumentSamples(inst_part(3)?),
            }))
        );

        let mut bytes = vec![0_u8; MODULE_MAX_BYTES];
        if let (Some(dst), Some(src)) = (
            bytes.get_mut(..AT_HEADER_SIZE),
            loc.bytes.get(..AT_HEADER_SIZE),
        ) {
            dst.copy_from_slice(src);
        }
        for edit in [
            Edit::U32(AT_HEADER_SIZE, 276),
            Edit::U16(AT_SONG_LENGTH, 1),
            Edit::U16(AT_CHANNELS, 1),
            Edit::U16(AT_PATTERNS, 0),
            Edit::U16(AT_INSTRUMENTS, 128),
            Edit::U16(AT_SPEED, 6),
            Edit::U16(AT_TEMPO, 125),
        ] {
            write_edit(&mut bytes, edit)?;
        }
        let sh_u32 = u32::try_from(loc.sample_header).map_err(|_| "sh_u32")?;
        let stride = loc
            .sample_header
            .saturating_add(65_535_usize.saturating_mul(40));
        let mut at = loc.pat0;
        while at.saturating_add(loc.sample_header) <= bytes.len() {
            write_edit(&mut bytes, Edit::U32(at, sh_u32))?;
            write_edit(&mut bytes, Edit::U16(at.saturating_add(27), 65_535))?;
            write_edit(&mut bytes, Edit::U32(at.saturating_add(29), 40))?;
            at = at.saturating_add(stride);
        }
        assert_eq!(
            parse_xm(&bytes).err(),
            Some(XmError::Refused(XmRefusal::InvalidHeader {
                field: XmField::InstrumentSamples(inst_part(1)?),
            }))
        );
        Ok(())
    }

    #[test]
    fn envelope_value_and_auto_vibrato_type_clamping() -> Result<(), String> {
        let loc = locate_lead()?;
        let point0_value = loc.inst1.saturating_add(129).saturating_add(2);
        for value in [65_u16, 256, 65_535] {
            let parsed = parse_xm(&edited(&loc.bytes, &[Edit::U16(point0_value, value)])?)
                .map_err(|e| format!("refused: {e:?}"))?;
            assert_eq!(
                instrument_at(&parsed, 1)
                    .and_then(Instrument::volume_envelope)
                    .and_then(|e| e.points().first())
                    .map(|pt| pt.value.get()),
                Some(64)
            );
            assert_eq!(
                parsed.warnings(),
                &[ParseWarning::EnvelopeValueOutOfRange {
                    what: inst_part(1)?,
                    envelope: EnvelopeName::Volume,
                    points: ClampedEnvelopePoints::new(1).map_err(|e| e.to_string())?,
                }]
            );
        }
        assert_eq!(
            outcome_of(&parse_xm(&edited(
                &loc.bytes,
                &[Edit::U16(point0_value, 64)]
            )?)),
            "ok"
        );

        let pan_points = loc.inst1.saturating_add(177);
        let parsed = parse_xm(&edited(
            &loc.bytes,
            &[
                Edit::U16(pan_points.saturating_add(2), 1_000),
                Edit::U16(pan_points.saturating_add(6), 70),
            ],
        )?)
        .map_err(|e| format!("refused: {e:?}"))?;
        let vals: Vec<u8> = instrument_at(&parsed, 1)
            .and_then(Instrument::panning_envelope)
            .map(|e| e.points().iter().take(2).map(|pt| pt.value.get()).collect())
            .unwrap_or_default();
        assert_eq!(vals, [64, 64]);
        assert_eq!(
            parsed.warnings(),
            &[ParseWarning::EnvelopeValueOutOfRange {
                what: inst_part(1)?,
                envelope: EnvelopeName::Panning,
                points: ClampedEnvelopePoints::new(2).map_err(|e| e.to_string())?,
            }]
        );

        for vib_type in [4_u8, 5, 255] {
            let parsed = parse_xm(&edited(
                &loc.bytes,
                &[Edit::U8(loc.inst1.saturating_add(235), vib_type)],
            )?)
            .map_err(|e| format!("refused: {e:?}"))?;
            assert_eq!(
                instrument_at(&parsed, 1).map(Instrument::vibrato_type),
                Some(VibratoType::Sine)
            );
            assert_eq!(
                parsed.warnings(),
                &[ParseWarning::VibratoTypeOutOfRange {
                    what: inst_part(1)?,
                    vibrato_type: InvalidVibratoTypeByte::new(vib_type)
                        .map_err(|e| e.to_string())?,
                }]
            );
        }
        for vib_type in [0_u8, 1, 2, 3] {
            let bytes = edited(
                &loc.bytes,
                &[Edit::U8(loc.inst1.saturating_add(235), vib_type)],
            )?;
            let parsed = parse_xm(&bytes).map_err(|e| format!("refused: {e:?}"))?;
            assert!(parsed.warnings().is_empty());
            assert_eq!(
                instrument_at(&parsed, 1).map(|i| i.vibrato_type().as_u8()),
                Some(vib_type)
            );
        }
        Ok(())
    }

    #[test]
    fn seeded_random_byte_mutations_of_showcase_lead() -> Result<(), String> {
        let loc = locate_lead()?;
        let mut rng = XorShift32::new(20_261_113);
        let mut outcomes = BTreeSet::new();
        let tail_len = loc.bytes.len().saturating_sub(loc.inst1);

        for _ in 0..200 {
            let mut bytes = loc.bytes.clone();
            let count = 1_usize.saturating_add(rng.next_usize(8));
            for _ in 0..count {
                let at = if rng.next_bool() {
                    rng.next_usize(loc.inst1)
                } else {
                    loc.inst1.saturating_add(rng.next_usize(tail_len))
                };
                let value = low_u8_usize(rng.next_usize(256));
                if let Some(slot) = bytes.get_mut(at) {
                    *slot = value;
                }
            }
            let actual = parse_xm(&bytes);
            outcomes.insert(outcome_of(&actual));
            if let Ok(parsed) = actual {
                let ch = parsed.module().channels().get();
                assert!((1..=32).contains(&ch));
                let ord = parsed.module().orders().len();
                assert!((1..=256).contains(&ord));
            }
        }
        let refused_count = outcomes
            .iter()
            .filter(|kind| !kind.starts_with("ok"))
            .count();
        assert!(
            outcomes.contains("ok") && outcomes.contains("ok with warnings") && refused_count > 0,
            "outcomes: {outcomes:?}"
        );
        Ok(())
    }

    #[test]
    fn showcase_xm_anchors_read_as_header_bytes_say() -> Result<(), String> {
        struct Anchor {
            file: &'static str,
            title: &'static str,
            tracker: &'static str,
            channels: u8,
            orders: usize,
            restart_order: u16,
            patterns: usize,
            instruments: usize,
            default_speed: u8,
            default_tempo: f64,
            periods: FrequencyModel,
        }
        const ANCHORS: [Anchor; 2] = [
            Anchor {
                file: LEAD,
                title: "Showcase Lead",
                tracker: "FastTracker v2.00",
                channels: 12,
                orders: 8,
                restart_order: 0,
                patterns: 4,
                instruments: 10,
                default_speed: 4,
                default_tempo: 125.0,
                periods: FrequencyModel::Linear,
            },
            Anchor {
                file: WIDE,
                title: "Showcase Wide",
                tracker: "FastTracker v2.00",
                channels: 30,
                orders: 16,
                restart_order: 4,
                patterns: 4,
                instruments: 4,
                default_speed: 4,
                default_tempo: 125.0,
                periods: FrequencyModel::Period,
            },
        ];
        for anchor in ANCHORS {
            let parsed = parse_xm(&showcase_module(anchor.file)?)
                .map_err(|e| format!("{}: refused: {e:?}", anchor.file))?;
            let m = parsed.module();
            assert_eq!(m.format(), ModuleFormat::Xm);
            assert_eq!(m.rules(), fast_tracker_rules(anchor.periods));
            assert_eq!(m.title(), anchor.title);
            assert_eq!(m.tracker(), anchor.tracker);
            assert_eq!(m.channels().get(), anchor.channels);
            assert!(m.channel_pans().is_none());
            assert_eq!(m.orders().len(), anchor.orders);
            assert!(m.sequence_ends().is_empty());
            assert!(m.jump_targets().is_none());
            assert_eq!(m.restart_order(), anchor.restart_order);
            assert_eq!(m.patterns().len(), anchor.patterns);
            assert_eq!(m.instruments().len(), anchor.instruments);
            assert_eq!(m.default_speed().get(), anchor.default_speed);
            assert_eq!(m.default_tempo().to_bits(), anchor.default_tempo.to_bits());
            assert_eq!(m.global_volume().get(), 64);
            assert_eq!(m.amplification().to_bits(), 1.0_f64.to_bits());
        }
        Ok(())
    }
}
