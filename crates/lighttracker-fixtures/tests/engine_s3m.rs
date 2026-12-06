#![forbid(unsafe_code)]

mod crafted {
    use std::f64::consts::PI;
    use std::sync::Arc;

    use lighttracker_engine::{
        Effect, Module, PlayAs, PlaybackMode, PlaybackRules, SampleVolumeRule,
        ScreamTrackerRuleOptions, SnapshotInterval, Song, f64_to_f32, parse_module,
        parse_module_with, scream_tracker_rules,
    };
    use lighttracker_fixtures::libopenmpt::{
        COMPARE_RATE, COMPARE_RATE_F64, Comparison, STEPS_A_CYCLE, WaveKind,
        compare_with_libopenmpt, engine_render, level_db, render_tracker, wave_run, wave_span,
    };
    use lighttracker_fixtures::primitives::{f64_to_usize_trunc, round_i32, usize_to_f64};
    use lighttracker_fixtures::rules::{BASELINE_DRAFT_RULES, rules_beyond_baseline};
    use lighttracker_fixtures::s3m_families::{Family, Measure, s3m_families};
    use lighttracker_fixtures::s3m_song::{
        S3mSong, note, s3m_instrument_of, s3m_song_of, volume_of,
    };
    use lighttracker_fixtures::s3m_writer::write_s3m;
    use lighttracker_fixtures::song::{CellAt, pattern_of, with_module_parts};

    const MOST_LEVEL_DB: f64 = 1.0;
    const LEAST_CORRELATION: f64 = 0.99;
    const LEAST_PITCH_AGREEMENT: f64 = 0.9;
    const LEAST_SOUNDING_TICKS: usize = 20;

    fn find_family(name: &str) -> Result<Family, String> {
        s3m_families()?
            .into_iter()
            .find(|each| each.name == name)
            .ok_or_else(|| format!("no family is named {name}"))
    }

    fn written(family: &Family) -> Result<(Vec<u8>, Module), String> {
        let bytes = write_s3m(&family.module)?;
        let read = parse_module(&bytes)
            .map_err(|e| format!("{}: the written song is refused: {e:?}", family.name))?;
        Ok((bytes, read.module().clone()))
    }

    fn shortfalls(family: &Family, measured: Comparison) -> Vec<String> {
        let mut found = Vec::new();
        for (side_name, measures) in [("left", measured.left), ("right", measured.right)] {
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

    fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, String> {
        let slice = bytes
            .get(offset..offset.saturating_add(2))
            .ok_or_else(|| format!("u16 at {offset} out of bounds"))?;
        let arr: [u8; 2] = slice.try_into().map_err(|_| String::from("u16 bytes"))?;
        Ok(u16::from_le_bytes(arr))
    }

    fn measure_frames(module: &Module) -> u64 {
        Song::from_module(Arc::new(module.clone()))
            .measure_pass(COMPARE_RATE_F64)
            .frames()
    }

    #[test]
    fn crafted_s3m_family_count_is_27() -> Result<(), String> {
        assert_eq!(s3m_families()?.len(), 27);
        Ok(())
    }

    #[test]
    fn crafted_volume_slides_fine_and_shared_memory() -> Result<(), String> {
        assert_crafted_family("volume slides, fine and shared memory")
    }

    #[test]
    fn crafted_volume_slides_under_per_effect_memory() -> Result<(), String> {
        assert_crafted_family("volume slides under per-effect memory")
    }

    #[test]
    fn crafted_fast_volume_slides() -> Result<(), String> {
        assert_crafted_family("fast volume slides")
    }

    #[test]
    fn crafted_portamento_and_vibrato_memory() -> Result<(), String> {
        assert_crafted_family("portamento and vibrato memory")
    }

    #[test]
    fn crafted_tone_portamento() -> Result<(), String> {
        assert_crafted_family("tone portamento")
    }

    #[test]
    fn crafted_arpeggio() -> Result<(), String> {
        assert_crafted_family("arpeggio")
    }

    #[test]
    fn crafted_retrigger() -> Result<(), String> {
        assert_crafted_family("retrigger")
    }

    #[test]
    fn crafted_tremolo() -> Result<(), String> {
        assert_crafted_family("tremolo")
    }

    #[test]
    fn crafted_notes_without_an_instrument() -> Result<(), String> {
        assert_crafted_family("notes without an instrument")
    }

    #[test]
    fn crafted_tremor() -> Result<(), String> {
        assert_crafted_family("tremor")
    }

    #[test]
    fn crafted_note_cut_and_delay() -> Result<(), String> {
        assert_crafted_family("note cut and delay")
    }

    #[test]
    fn crafted_pattern_loop_and_delay() -> Result<(), String> {
        assert_crafted_family("pattern loop and delay")
    }

    #[test]
    fn crafted_speed_and_tempo() -> Result<(), String> {
        assert_crafted_family("speed and tempo")
    }

    #[test]
    fn crafted_global_volume() -> Result<(), String> {
        assert_crafted_family("global volume")
    }

    #[test]
    fn crafted_panning() -> Result<(), String> {
        assert_crafted_family("panning")
    }

    #[test]
    fn crafted_sample_offset() -> Result<(), String> {
        assert_crafted_family("sample offset")
    }

    #[test]
    fn crafted_sample_offset_past_the_loop() -> Result<(), String> {
        assert_crafted_family("sample offset past the loop")
    }

    #[test]
    fn crafted_amiga_limits() -> Result<(), String> {
        assert_crafted_family("Amiga limits")
    }

    #[test]
    fn crafted_slide_past_the_least_period() -> Result<(), String> {
        assert_crafted_family("a slide past the least period")
    }

    #[test]
    fn crafted_adlib_melody_synthesis_and_key_off_release() -> Result<(), String> {
        assert_crafted_family("AdLib melody synthesis and key-off release")
    }

    #[test]
    fn crafted_stereo_sample_mixing() -> Result<(), String> {
        assert_crafted_family("stereo sample mixing")
    }

    #[test]
    fn crafted_sample_swap_without_a_note() -> Result<(), String> {
        assert_crafted_family("sample swap without a note")
    }

    #[test]
    fn crafted_sax_high_sample_offset() -> Result<(), String> {
        assert_crafted_family("SAx high sample offset")
    }

    #[test]
    fn crafted_s33_and_s43_random_waveforms() -> Result<(), String> {
        assert_crafted_family("S33 and S43 random waveforms")
    }

    #[test]
    fn crafted_65_step_volume_column_panning() -> Result<(), String> {
        assert_crafted_family("65-step volume-column panning")
    }

    #[test]
    fn crafted_s31_ramp_vibrato() -> Result<(), String> {
        assert_crafted_family("S31 ramp vibrato")
    }

    #[test]
    fn crafted_s41_ramp_tremolo() -> Result<(), String> {
        assert_crafted_family("S41 ramp tremolo")
    }

    #[test]
    fn s31_ramp_vibrato_premise_runs_past_cycle_and_libopenmpt_swing_heard() -> Result<(), String> {
        let (bytes, module) = written(&find_family("S31 ramp vibrato")?)?;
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
    fn s41_ramp_tremolo_premise_runs_past_cycle_and_libopenmpt_swing_heard() -> Result<(), String> {
        let (bytes, module) = written(&find_family("S41 ramp tremolo")?)?;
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
    fn every_rule_but_tick_frames_has_a_witness() -> Result<(), String> {
        let mut expected_with_tick_frames = [
            "commands",
            "periods",
            "periodLimits",
            "effectMemory",
            "volumeSlides",
            "firstTickWaves",
            "tremoloDepth",
            "panLaw",
            "tickFrames",
            "sampleVolume",
            "offsetPastLoop",
            "gainRamp",
            "tremorCount",
        ];
        expected_with_tick_frames.sort_unstable();
        let full_st3 = scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: true,
            fast_slides: true,
            shared_memory: true,
            swaps_sample: true,
        });
        let mut beyond = rules_beyond_baseline(full_st3);
        beyond.sort_unstable();
        assert_eq!(beyond.as_slice(), expected_with_tick_frames.as_slice());

        let (_bytes, tremolo_mod) = written(&find_family("tremolo")?)?;
        let r = tremolo_mod.rules();
        let base = BASELINE_DRAFT_RULES;
        let PlaybackRules {
            commands: _,
            periods: _,
            period_limits: _,
            effect_memory: _,
            volume_slides: _,
            first_tick_waves: _,
            tremolo_depth: _,
            pan_law: _,
            tick_frames: _,
            tempo_from,
            retrigger,
            delayed_sample,
            sample_volume: _,
            offset_past_loop: _,
            gain_ramp: _,
            tremor_count: _,
            glissando,
            note_offset,
            middle_c_notes,
            relative_notes,
            tone_porta_on_stopped,
            sample_finetune,
            sample_loops,
            arpeggio,
            extended_pan,
            random_wave,
            pattern_delay_repeats,
            channel_finetune,
            set_finetune,
            missing_pattern,
            sample_end_decay,
            mod_filter,
            impulse_filter,
            impulse_extensions,
        } = r;
        assert_eq!(tempo_from, base.tempo_from);
        assert_eq!(retrigger, base.retrigger);
        assert_eq!(delayed_sample, base.delayed_sample);
        assert_eq!(glissando, base.glissando);
        assert_eq!(note_offset, base.note_offset);
        assert_eq!(middle_c_notes, base.middle_c_notes);
        assert_eq!(relative_notes, base.relative_notes);
        assert_eq!(tone_porta_on_stopped, base.tone_porta_on_stopped);
        assert_eq!(sample_finetune, base.sample_finetune);
        assert_eq!(sample_loops, base.sample_loops);
        assert_eq!(arpeggio, base.arpeggio);
        assert_eq!(extended_pan, base.extended_pan);
        assert_eq!(random_wave, base.random_wave);
        assert_eq!(pattern_delay_repeats, base.pattern_delay_repeats);
        assert_eq!(channel_finetune, base.channel_finetune);
        assert_eq!(set_finetune, base.set_finetune);
        assert_eq!(missing_pattern, base.missing_pattern);
        assert_eq!(sample_end_decay, base.sample_end_decay);
        assert_eq!(mod_filter, base.mod_filter);
        assert_eq!(impulse_filter, base.impulse_filter);
        assert_eq!(impulse_extensions, base.impulse_extensions);
        Ok(())
    }

    fn assert_witness_diverges(
        rule_name: &str,
        family_name: &str,
        flip: impl FnOnce(&mut PlaybackRules),
    ) -> Result<(), String> {
        let witness = find_family(family_name)?;
        let (bytes, module) = written(&witness)?;
        let flipped = with_module_parts(&module, |p| flip(&mut p.rules))?;
        assert_ne!(
            module.rules(),
            flipped.rules(),
            "premise: the family plays the rule's Scream Tracker value ({rule_name})"
        );
        let issues = shortfalls(&witness, compare_with_libopenmpt(&bytes, &flipped)?);
        assert!(
            !issues.is_empty(),
            "under FastTracker 2's {rule_name}, '{family_name}' must diverge from libopenmpt"
        );
        Ok(())
    }

    #[test]
    fn witness_commands_diverges() -> Result<(), String> {
        assert_witness_diverges("commands", "volume slides, fine and shared memory", |r| {
            r.commands = BASELINE_DRAFT_RULES.commands;
        })
    }

    #[test]
    fn witness_periods_diverges() -> Result<(), String> {
        assert_witness_diverges("periods", "tone portamento", |r| {
            r.periods = BASELINE_DRAFT_RULES.periods;
        })
    }

    #[test]
    fn witness_period_limits_diverges() -> Result<(), String> {
        assert_witness_diverges("periodLimits", "Amiga limits", |r| {
            r.period_limits = BASELINE_DRAFT_RULES.period_limits;
        })
    }

    #[test]
    fn witness_effect_memory_diverges() -> Result<(), String> {
        assert_witness_diverges(
            "effectMemory",
            "volume slides, fine and shared memory",
            |r| r.effect_memory = BASELINE_DRAFT_RULES.effect_memory,
        )
    }

    #[test]
    fn witness_volume_slides_diverges() -> Result<(), String> {
        assert_witness_diverges("volumeSlides", "fast volume slides", |r| {
            r.volume_slides = BASELINE_DRAFT_RULES.volume_slides;
        })
    }

    #[test]
    fn witness_first_tick_waves_diverges() -> Result<(), String> {
        assert_witness_diverges("firstTickWaves", "tremolo", |r| {
            r.first_tick_waves = BASELINE_DRAFT_RULES.first_tick_waves;
        })
    }

    #[test]
    fn witness_tremolo_depth_diverges() -> Result<(), String> {
        assert_witness_diverges("tremoloDepth", "tremolo", |r| {
            r.tremolo_depth = BASELINE_DRAFT_RULES.tremolo_depth;
        })
    }

    #[test]
    fn witness_pan_law_diverges() -> Result<(), String> {
        assert_witness_diverges("panLaw", "panning", |r| {
            r.pan_law = BASELINE_DRAFT_RULES.pan_law;
        })
    }

    #[test]
    fn witness_sample_volume_diverges() -> Result<(), String> {
        assert_witness_diverges("sampleVolume", "notes without an instrument", |r| {
            r.sample_volume = BASELINE_DRAFT_RULES.sample_volume;
        })
    }

    #[test]
    fn witness_offset_past_loop_diverges() -> Result<(), String> {
        assert_witness_diverges("offsetPastLoop", "sample offset past the loop", |r| {
            r.offset_past_loop = BASELINE_DRAFT_RULES.offset_past_loop;
        })
    }

    #[test]
    fn witness_gain_ramp_diverges() -> Result<(), String> {
        assert_witness_diverges("gainRamp", "pattern loop and delay", |r| {
            r.gain_ramp = BASELINE_DRAFT_RULES.gain_ramp;
        })
    }

    #[test]
    fn witness_tremor_count_diverges() -> Result<(), String> {
        assert_witness_diverges("tremorCount", "tremor", |r| {
            r.tremor_count = BASELINE_DRAFT_RULES.tremor_count;
        })
    }

    #[test]
    fn premise_slide_past_least_period_cuts_note_until_row_3() -> Result<(), String> {
        let cut = engine_render(
            &find_family("a slide past the least period")?.module,
            COMPARE_RATE_F64,
        )?;
        let before = level_db(cut.left.get(0..960).unwrap_or(&[]));
        let after = level_db(cut.left.get(18 * 960..20 * 960).unwrap_or(&[]));
        assert!(
            before.is_finite() && after.is_finite(),
            "premise: notes before the cut and on row 3 sound"
        );
        let silent = level_db(cut.left.get(13 * 960..17 * 960).unwrap_or(&[]));
        assert!(
            silent.is_infinite() && silent.is_sign_negative(),
            "expected -inf dB during cut, got {silent}"
        );
        Ok(())
    }

    #[test]
    fn sample_swap_witness_under_with_instrument_diverges() -> Result<(), String> {
        let swap_family = find_family("sample swap without a note")?;
        let (bytes, module) = written(&swap_family)?;
        assert_eq!(module.rules().sample_volume, SampleVolumeRule::SwapsSample);
        let without_swap = with_module_parts(&module, |p| {
            p.rules.sample_volume = SampleVolumeRule::WithInstrument;
        })?;
        assert!(
            !shortfalls(
                &swap_family,
                compare_with_libopenmpt(&bytes, &without_swap)?
            )
            .is_empty()
        );
        Ok(())
    }

    fn tone_32() -> Vec<f32> {
        (0..32_usize)
            .map(|frame| {
                let raw = round_i32(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
                if raw == 0 {
                    0.0_f32
                } else {
                    f64_to_f32(f64::from(raw) / 128.0)
                }
            })
            .collect()
    }

    #[test]
    fn parameter_without_command_enters_st3_shared_memory() -> Result<(), String> {
        let tone = tone_32();
        let slide = Effect::VolumeSlideWithFine.as_u8();
        let song_with = |with_param: bool| -> Result<Family, String> {
            let mut cells: Vec<CellAt> = vec![(0, 0, note(4, 0), 1, volume_of(64), slide, 0x04)];
            if with_param {
                cells.push((1, 0, 0, 0, 0, Effect::ParameterOnly.as_u8(), 0x0a));
            }
            cells.push((2, 0, 0, 0, 0, slide, 0x00));
            cells.push((3, 0, 0, 0, 0, slide, 0x00));
            cells.push((4, 1, 0, 0, 0, Effect::PatternBreak.as_u8(), 0x00));
            Ok(Family {
                name: String::from(if with_param {
                    "a parameter without a command"
                } else {
                    "the same rows without it"
                }),
                module: s3m_song_of(S3mSong {
                    patterns: vec![pattern_of(64, 2, &cells)?],
                    orders: vec![0],
                    instruments: vec![s3m_instrument_of("tone", &tone, true, 8363.0)?],
                    pans: vec![51.0, 204.0],
                    speed: 6,
                    tempo: 125.0,
                })?,
                measure: Measure::Envelope,
            })
        };
        let with_it = song_with(true)?;
        let (bytes, module) = written(&with_it)?;
        let parsed = parse_module(&bytes).map_err(|e| format!("refused: {e:?}"))?;
        assert!(parsed.warnings().is_empty(), "the parameter is no repair");
        assert!(shortfalls(&with_it, compare_with_libopenmpt(&bytes, &module)?).is_empty());
        assert!(
            !shortfalls(
                &with_it,
                compare_with_libopenmpt(&bytes, &song_with(false)?.module)?
            )
            .is_empty()
        );
        Ok(())
    }

    #[test]
    fn sd0_parameter_enters_st3_shared_memory_while_openmpt_passes_over() -> Result<(), String> {
        let tone = tone_32();
        let slide = Effect::VolumeSlideWithFine.as_u8();
        let song_with = |name: &str, effect: u8| -> Result<Family, String> {
            Ok(Family {
                name: String::from(name),
                module: s3m_song_of(S3mSong {
                    patterns: vec![pattern_of(
                        64,
                        2,
                        &[
                            (0, 0, note(4, 0), 1, volume_of(64), slide, 0x04),
                            (1, 0, 0, 0, 0, effect, 0xd0),
                            (2, 0, 0, 0, 0, slide, 0x00),
                            (3, 0, 0, 0, 0, slide, 0x00),
                            (4, 1, 0, 0, 0, Effect::PatternBreak.as_u8(), 0x00),
                        ],
                    )?],
                    orders: vec![0],
                    instruments: vec![s3m_instrument_of("tone", &tone, true, 8363.0)?],
                    pans: vec![51.0, 204.0],
                    speed: 6,
                    tempo: 125.0,
                })?,
                measure: Measure::Envelope,
            })
        };
        let delayed = song_with("SD0", Effect::ExtendedSt3.as_u8())?;
        let param_only = song_with(".D0", Effect::ParameterOnly.as_u8())?;
        let (delayed_bytes, delayed_mod) = written(&delayed)?;
        let (param_bytes, param_mod) = written(&param_only)?;

        let render_delayed = engine_render(&delayed_mod, COMPARE_RATE_F64)?;
        let render_param = engine_render(&param_mod, COMPARE_RATE_F64)?;
        let l_delayed: Vec<u32> = render_delayed.left.iter().map(|s| s.to_bits()).collect();
        let l_param: Vec<u32> = render_param.left.iter().map(|s| s.to_bits()).collect();
        let r_delayed: Vec<u32> = render_delayed.right.iter().map(|s| s.to_bits()).collect();
        let r_param: Vec<u32> = render_param.right.iter().map(|s| s.to_bits()).collect();
        assert_eq!(l_delayed, l_param);
        assert_eq!(r_delayed, r_param);

        assert!(
            shortfalls(
                &param_only,
                compare_with_libopenmpt(&param_bytes, &param_mod)?
            )
            .is_empty()
        );
        assert!(
            !shortfalls(
                &delayed,
                compare_with_libopenmpt(&delayed_bytes, &delayed_mod)?
            )
            .is_empty(),
            "libopenmpt recalls 04"
        );
        let openmpt_parsed = parse_module_with(&delayed_bytes, PlayAs::Openmpt)
            .map_err(|e| format!("openmpt refused: {e:?}"))?;
        assert!(
            shortfalls(
                &delayed,
                compare_with_libopenmpt(&delayed_bytes, openmpt_parsed.module())?
            )
            .is_empty()
        );
        Ok(())
    }

    #[test]
    fn adpcm4_packed_s3m_plays_within_libopenmpt_bounds_with_zero_warnings() -> Result<(), String> {
        const TABLE: [i8; 16] = [
            0, 25, 22, 16, 8, 0, -8, -16, -22, -25, -24, -12, 12, 24, 4, -4,
        ];
        const NIBBLES: [u8; 32] = [
            1, 2, 3, 4, 5, 6, 7, 8, 9, 9, 8, 7, 6, 5, 4, 3, 9, 8, 7, 6, 5, 4, 3, 2, 1, 1, 2, 3, 4,
            5, 6, 7,
        ];
        let base = find_family("panning")?.module;
        let mut patched = write_s3m(&base)?;
        let mut packed_adpcm = [0_u8; 32];
        for (slot, &delta) in packed_adpcm.iter_mut().take(16).zip(TABLE.iter()) {
            let [byte] = delta.to_le_bytes();
            *slot = byte;
        }
        for i in 0..16_usize {
            let lo = NIBBLES.get(i.saturating_mul(2)).copied().unwrap_or(0);
            let hi = NIBBLES
                .get(i.saturating_mul(2).saturating_add(1))
                .copied()
                .unwrap_or(0);
            if let Some(slot) = packed_adpcm.get_mut(16_usize.saturating_add(i)) {
                *slot = lo | (hi << 4);
            }
        }

        let order_count = usize::from(read_u16_le(&patched, 32)?);
        let inst_header_at =
            usize::from(read_u16_le(&patched, 96_usize.saturating_add(order_count))?)
                .saturating_mul(16);
        if let Some(slot) = patched.get_mut(inst_header_at.saturating_add(30)) {
            *slot = 4; // PACK_ADPCM
        }
        if let Some(slot) = patched.get_mut(inst_header_at.saturating_add(31)) {
            *slot = 1; // forward loop, 8-bit mono
        }
        let hi = usize::from(
            patched
                .get(inst_header_at.saturating_add(13))
                .copied()
                .unwrap_or(0),
        );
        let lo = usize::from(read_u16_le(&patched, inst_header_at.saturating_add(14))?);
        let data_at = ((hi << 16) | lo).saturating_mul(16);
        assert!(
            inst_header_at.saturating_add(80) <= data_at
                && data_at.saturating_add(packed_adpcm.len()) <= patched.len()
        );
        if let Some(dst) = patched.get_mut(data_at..data_at.saturating_add(packed_adpcm.len())) {
            dst.copy_from_slice(&packed_adpcm);
        }

        let parsed = parse_module(&patched).map_err(|e| format!("ADPCM4 S3M refused: {e:?}"))?;
        assert!(
            parsed.warnings().is_empty(),
            "unexpected ADPCM4 warnings: {:?}",
            parsed.warnings()
        );
        let adpcm_family = Family {
            name: String::from("ADPCM4"),
            module: parsed.module().clone(),
            measure: Measure::Envelope,
        };
        assert!(
            shortfalls(
                &adpcm_family,
                compare_with_libopenmpt(&patched, parsed.module())?
            )
            .is_empty()
        );
        Ok(())
    }

    #[test]
    fn pass_timeline_warm_seeks_match_cold_across_opl2_sax_and_stereo() -> Result<(), String> {
        for name in [
            "AdLib melody synthesis and key-off release",
            "SAx high sample offset",
            "stereo sample mixing",
        ] {
            let song_mod = find_family(name)?.module;
            let cold = engine_render(&song_mod, COMPARE_RATE_F64)?;
            assert!(
                cold.left.iter().any(|&s| s.abs() > 0.0)
                    || cold.right.iter().any(|&s| s.abs() > 0.0),
                "{name}: cold render is audible"
            );
            let opened = Song::from_module(Arc::new(song_mod));
            let interval = SnapshotInterval::from_f64(4_800.0).map_err(|e| e.to_string())?;
            let timeline = opened.measure_pass_with_interval(COMPARE_RATE_F64, interval);
            assert!(
                !timeline.snapshot_frames().is_empty(),
                "{name}: PassTimeline captured snapshots"
            );
            let targets = [
                4_800_usize,
                9_600,
                f64_to_usize_trunc(usize_to_f64(cold.left.len()) * 0.65),
            ];
            for target in targets {
                if target >= cold.left.len() {
                    continue;
                }
                let mut warm = opened.engine(COMPARE_RATE_F64, PlaybackMode::Pass, Some(&timeline));
                warm.seek_frame(usize_to_f64(target));
                let boundary =
                    usize::try_from(warm.song_frame()).map_err(|_| String::from("boundary"))?;
                let slice = 2_048_usize.min(cold.left.len().saturating_sub(boundary));
                let mut left = vec![0.0_f32; slice];
                let mut right = vec![0.0_f32; slice];
                warm.render(&mut left, &mut right, slice, 0)
                    .map_err(|e| e.to_string())?;
                for i in 0..slice {
                    let dl = (f64::from(left.get(i).copied().unwrap_or(0.0))
                        - f64::from(
                            cold.left
                                .get(boundary.saturating_add(i))
                                .copied()
                                .unwrap_or(0.0),
                        ))
                    .abs();
                    let dr = (f64::from(right.get(i).copied().unwrap_or(0.0))
                        - f64::from(
                            cold.right
                                .get(boundary.saturating_add(i))
                                .copied()
                                .unwrap_or(0.0),
                        ))
                    .abs();
                    assert!(dl <= 1e-6, "{name} seekFrame({target}) left[{i}] diff={dl}");
                    assert!(
                        dr <= 1e-6,
                        "{name} seekFrame({target}) right[{i}] diff={dr}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn sd0_clears_delay_and_s6x_extends_each_sex_repeat_as_libopenmpt() -> Result<(), String> {
        const TICK_FRAMES: usize = 960;
        const C4: u8 = 49;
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

        let square: Vec<f32> = (0..2_048_usize)
            .map(|i| if i % 32 < 16 { 0.5_f32 } else { -0.5_f32 })
            .collect();
        let sd0_song = s3m_song_of(S3mSong {
            patterns: vec![pattern_of(
                64,
                2,
                &[
                    (0, 0, C4, 1, 0x40, Effect::ExtendedSt3.as_u8(), 0xd5),
                    (1, 0, C4, 1, 0x30, Effect::ExtendedSt3.as_u8(), 0xd0),
                    (1, 1, 0, 0, 0, Effect::SetSpeed.as_u8(), 8),
                    (2, 0, C4, 1, 0, 0, 0),
                    (4, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
                ],
            )?],
            orders: vec![0],
            instruments: vec![s3m_instrument_of("sq", &square, true, 8363.0)?],
            pans: vec![51.0, 204.0],
            speed: 3,
            tempo: 125.0,
        })?;
        let sd0_render = engine_render(&sd0_song, COMPARE_RATE_F64)?;
        for t in 0..11_usize {
            assert_eq!(
                tick_peak(&sd0_render.left, t).to_bits(),
                0.0_f64.to_bits(),
                "SD5->SD0 tick {t} stays silent"
            );
        }
        assert!(
            tick_peak(&sd0_render.left, 11) > 0.05,
            "row 2 note triggers on tick 11"
        );
        let sd0_family = Family {
            name: String::from("SD5->SD0"),
            module: sd0_song.clone(),
            measure: Measure::Envelope,
        };
        let (sd0_bytes, sd0_parsed) = written(&sd0_family)?;
        assert!(
            shortfalls(
                &sd0_family,
                compare_with_libopenmpt(&sd0_bytes, &sd0_parsed)?
            )
            .is_empty()
        );

        let mut post_seek = vec![0.0_f32; 8 * TICK_FRAMES];
        let mut post_seek_right = vec![0.0_f32; 8 * TICK_FRAMES];
        let mut scratch_l = vec![0.0_f32; TICK_FRAMES];
        let mut scratch_r = vec![0.0_f32; TICK_FRAMES];
        let sd0_opened = Song::from_module(Arc::new(sd0_song));
        let mut sought = sd0_opened.engine(COMPARE_RATE_F64, PlaybackMode::Pass, None);
        sought
            .render(&mut scratch_l, &mut scratch_r, TICK_FRAMES, 0)
            .map_err(|e| e.to_string())?;
        sought.seek(0, 1);
        sought
            .render(&mut post_seek, &mut post_seek_right, 8 * TICK_FRAMES, 0)
            .map_err(|e| e.to_string())?;
        for t in 0..8_usize {
            assert_eq!(
                tick_peak(&post_seek, t).to_bits(),
                0.0_f64.to_bits(),
                "post-seek SD0 tick {t} stays silent"
            );
        }

        let impulse: Vec<f32> = (0..4_096_usize)
            .map(|i| if i < 64 { 0.875_f32 } else { 0.125_f32 })
            .collect();
        let duration_song = s3m_song_of(S3mSong {
            patterns: vec![pattern_of(
                64,
                3,
                &[
                    (0, 0, C4, 1, 0, 0, 0),
                    (0, 1, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0x62),
                    (0, 2, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0xe2),
                    (1, 0, C4, 1, 0, 0, 0),
                    (2, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
                ],
            )?],
            orders: vec![0],
            instruments: vec![s3m_instrument_of("imp", &impulse, false, 8363.0)?],
            pans: vec![51.0, 204.0, 136.0],
            speed: 3,
            tempo: 125.0,
        })?;
        let dur_render = engine_render(&duration_song, COMPARE_RATE_F64)?;
        assert!(tick_peak(&dur_render.left, 0) > 0.12);
        for t in 1..15_usize {
            assert!(
                tick_peak(&dur_render.left, t) < 0.05,
                "tick {t} sustains inside 15-tick S62+SE2 row"
            );
        }
        assert!(
            tick_peak(&dur_render.left, 15) > 0.12,
            "row 1 triggers on tick 15 = (3 + 2) * (2 + 1)"
        );
        let dur_family = Family {
            name: String::from("S62+SE2"),
            module: duration_song,
            measure: Measure::Envelope,
        };
        let (dur_bytes, dur_parsed) = written(&dur_family)?;
        assert!(
            shortfalls(
                &dur_family,
                compare_with_libopenmpt(&dur_bytes, &dur_parsed)?
            )
            .is_empty()
        );

        let slide_song = s3m_song_of(S3mSong {
            patterns: vec![pattern_of(
                64,
                3,
                &[
                    (0, 0, C4, 1, 0, Effect::VolumeSlideWithFine.as_u8(), 0xf8),
                    (0, 1, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0x62),
                    (0, 2, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0xe1),
                    (1, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
                ],
            )?],
            orders: vec![0],
            instruments: vec![s3m_instrument_of("sq", &square, true, 8363.0)?],
            pans: vec![51.0, 204.0, 136.0],
            speed: 3,
            tempo: 125.0,
        })?;
        assert_eq!(measure_frames(&slide_song), 13 * 960);
        let slide_render = engine_render(&slide_song, COMPARE_RATE_F64)?;
        let level0 = tick_peak(&slide_render.left, 0);
        for t in 1..=4_usize {
            assert!((tick_peak(&slide_render.left, t) - level0).abs() < 1e-5);
        }
        assert!(((tick_peak(&slide_render.left, 6) / level0) - (48.0 / 56.0)).abs() < 0.01);
        let slide_family = Family {
            name: String::from("DF8+S62+SE1"),
            module: slide_song,
            measure: Measure::Envelope,
        };
        let (slide_bytes, slide_parsed) = written(&slide_family)?;
        assert!(
            shortfalls(
                &slide_family,
                compare_with_libopenmpt(&slide_bytes, &slide_parsed)?
            )
            .is_empty()
        );

        let delay_song = s3m_song_of(S3mSong {
            patterns: vec![pattern_of(
                64,
                3,
                &[
                    (0, 0, C4, 1, 0, Effect::ExtendedSt3.as_u8(), 0xd4),
                    (0, 1, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0x62),
                    (0, 2, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0xe1),
                    (1, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
                ],
            )?],
            orders: vec![0],
            instruments: vec![s3m_instrument_of("imp", &impulse, false, 8363.0)?],
            pans: vec![51.0, 204.0, 136.0],
            speed: 3,
            tempo: 125.0,
        })?;
        let delay_render = engine_render(&delay_song, COMPARE_RATE_F64)?;
        for t in 0..4_usize {
            assert_eq!(
                tick_peak(&delay_render.left, t).to_bits(),
                0.0_f64.to_bits()
            );
        }
        assert!(tick_peak(&delay_render.left, 4) > 0.12);
        let delay_family = Family {
            name: String::from("SD4+S62+SE1"),
            module: delay_song,
            measure: Measure::Envelope,
        };
        let (delay_bytes, delay_parsed) = written(&delay_family)?;
        assert!(
            shortfalls(
                &delay_family,
                compare_with_libopenmpt(&delay_bytes, &delay_parsed)?
            )
            .is_empty()
        );
        Ok(())
    }
}

mod decisions {
    use std::f64::consts::PI;

    use lighttracker_engine::{
        Effect, FrequencyModel, MiddleCNotes, Module, PeriodLimits, PlayAs, SampleVolumeRule,
        SetFinetuneRule, f64_to_f32, parse_module_with,
    };
    use lighttracker_fixtures::libopenmpt::{
        COMPARE_RATE, COMPARE_RATE_F64, cents_above, engine_render, level_db, render_tracker,
        tone_frequency,
    };
    use lighttracker_fixtures::primitives::{round_i32, usize_to_f64};
    use lighttracker_fixtures::s3m_song::{S3mSong, note, s3m_instrument_of, s3m_song_of};
    use lighttracker_fixtures::s3m_writer::write_s3m;
    use lighttracker_fixtures::song::{pattern_of, tone};

    const HEADER_BYTES: usize = 96;
    const AT_ORDER_COUNT: usize = 32;
    const AT_INSTRUMENT_COUNT: usize = 34;
    const AT_PATTERN_COUNT: usize = 36;
    const AT_TRACKER: usize = 40;
    const AT_MASTER_VOLUME: usize = 51;
    const AT_ULTRA_CLICK: usize = 52;
    const STEREO: u8 = 0x80;
    const PAN_SET: u8 = 0x20;

    fn read_u16_le(bytes: &[u8], at: usize) -> Result<u16, String> {
        let slice = bytes
            .get(at..at.saturating_add(2))
            .ok_or_else(|| format!("u16 at {at} out of bounds"))?;
        let arr: [u8; 2] = slice.try_into().map_err(|_| String::from("u16 bytes"))?;
        Ok(u16::from_le_bytes(arr))
    }

    fn scream_tracker_320(orders: usize) -> Result<Vec<u8>, String> {
        let data: Vec<f32> = tone(2_000)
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
        let song = s3m_song_of(S3mSong {
            patterns: vec![pattern_of(64, 2, &[(0, 0, 49, 1, 0, 0, 0)])?],
            orders: vec![0; orders],
            instruments: vec![s3m_instrument_of("", &data, true, 8363.0)?],
            pans: vec![51.0, 204.0],
            speed: 1,
            tempo: 125.0,
        })?;
        write_s3m(&song)
    }

    fn mono(bytes: &[u8]) -> Result<Vec<u8>, String> {
        let mut copy = bytes.to_vec();
        if let Some(slot) = copy.get_mut(AT_MASTER_VOLUME) {
            *slot &= !STEREO;
        }
        let orders = usize::from(read_u16_le(&copy, AT_ORDER_COUNT)?);
        let insts = usize::from(read_u16_le(&copy, AT_INSTRUMENT_COUNT)?);
        let pats = usize::from(read_u16_le(&copy, AT_PATTERN_COUNT)?);
        let table = HEADER_BYTES
            .saturating_add(orders)
            .saturating_add(2_usize.saturating_mul(insts.saturating_add(pats)));
        for channel in 0..32_usize {
            if let Some(slot) = copy.get_mut(table.saturating_add(channel)) {
                *slot &= !PAN_SET;
            }
        }
        Ok(copy)
    }

    fn saved_by(bytes: &[u8], word: u16, ultra_click: u8) -> Result<Vec<u8>, String> {
        let mut copy = bytes.to_vec();
        let tracker_slot = copy
            .get_mut(AT_TRACKER..AT_TRACKER + 2)
            .ok_or_else(|| String::from("tracker offset out of bounds"))?;
        tracker_slot.copy_from_slice(&word.to_le_bytes());
        if let Some(slot) = copy.get_mut(AT_ULTRA_CLICK) {
            *slot = ultra_click;
        }
        Ok(copy)
    }

    fn left_less_right(bytes: &[u8]) -> Result<f64, String> {
        let pcm = render_tracker(bytes, COMPARE_RATE)?;
        Ok(level_db(&pcm.left) - level_db(&pcm.right))
    }

    fn read_as(bytes: &[u8], play_as: PlayAs) -> Result<Module, String> {
        let parsed = parse_module_with(bytes, play_as)
            .map_err(|e| format!("refused ({play_as:?}): {e:?}"))?;
        Ok(parsed.module().clone())
    }

    #[test]
    fn s3m_reads_header_stereo_bit_and_st3_periods_whoever_saved_it() -> Result<(), String> {
        let own = mono(&scream_tracker_320(15)?)?;
        assert_eq!(read_u16_le(&own, AT_ORDER_COUNT)?, 16);
        let own_uc = own.get(AT_ULTRA_CLICK).copied().unwrap_or(0);
        let impulse = saved_by(&own, 0x3214, own_uc)?;
        let mod_plug = saved_by(&own, 0x1320, 0)?;

        let mp_lr = left_less_right(&mod_plug)?;
        assert!(
            mp_lr > 6.0,
            "libopenmpt plays the marked file {mp_lr} dB left of right"
        );
        assert!(left_less_right(&own)?.abs() < 0.1);

        let own_read = read_as(&own, PlayAs::Tracker)?;
        let impulse_read = read_as(&impulse, PlayAs::Tracker)?;
        let mod_plug_read = read_as(&mod_plug, PlayAs::Tracker)?;
        assert_eq!(
            [
                own_read.tracker(),
                impulse_read.tracker(),
                mod_plug_read.tracker()
            ],
            [
                "Scream Tracker 3.20",
                "Impulse Tracker 2.14",
                "ModPlug Tracker"
            ]
        );
        for module in [&own_read, &impulse_read, &mod_plug_read] {
            let pan_bits: Vec<u64> = module
                .channel_pans()
                .map(|s| s.iter().map(|p| p.to_bits()).collect())
                .unwrap_or_default();
            assert_eq!(
                pan_bits,
                [128.0_f64.to_bits(), 128.0_f64.to_bits()],
                "{}: mono, as its header's bit says",
                module.tracker()
            );
            assert!(
                module.amplification().bit_eq(own_read.amplification()),
                "{}",
                module.tracker()
            );
            assert_eq!(
                module.rules().periods,
                FrequencyModel::Period,
                "{}",
                module.tracker()
            );
            assert_eq!(
                module.rules().period_limits,
                own_read.rules().period_limits,
                "{}",
                module.tracker()
            );
        }

        let mod_plug_openmpt = read_as(&mod_plug, PlayAs::Openmpt)?;
        let mod_plug_pcm = engine_render(&mod_plug_openmpt, COMPARE_RATE_F64)?;
        assert!(
            level_db(&mod_plug_pcm.left) - level_db(&mod_plug_pcm.right) > 6.0,
            "OpenMPT mode plays ModPlug S3M in stereo"
        );
        let impulse_openmpt = read_as(&impulse, PlayAs::Openmpt)?;
        assert_eq!(impulse_openmpt.rules().periods, FrequencyModel::Period);
        assert_eq!(
            impulse_openmpt.rules().middle_c_notes,
            MiddleCNotes::WholeHertz
        );
        assert_eq!(
            impulse_openmpt.rules().period_limits,
            PeriodLimits::ImpulseTracker
        );
        assert_eq!(
            impulse_openmpt.rules().sample_volume,
            SampleVolumeRule::SwapsSample
        );

        let sine: Vec<f32> = (0..3_200_usize)
            .map(|frame| {
                let raw = round_i32(64.0 * ((2.0 * PI * usize_to_f64(frame)) / 8.0).sin());
                if raw == 0 {
                    0.0_f32
                } else {
                    f64_to_f32(f64::from(raw) / 128.0)
                }
            })
            .collect();
        let slide_song = saved_by(
            &write_s3m(&s3m_song_of(S3mSong {
                patterns: vec![pattern_of(
                    64,
                    2,
                    &[
                        (
                            0,
                            0,
                            note(5, 0),
                            1,
                            0,
                            Effect::PortaDownWithFine.as_u8(),
                            0x08,
                        ),
                        (4, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
                    ],
                )?],
                orders: vec![0],
                instruments: vec![s3m_instrument_of("", &sine, true, 8363.0)?],
                pans: vec![51.0, 204.0],
                speed: 6,
                tempo: 125.0,
            })?)?,
            0x3214,
            0x10,
        )?;
        let row_frames = 6 * 960;
        let ours_slide =
            engine_render(&read_as(&slide_song, PlayAs::Openmpt)?, COMPARE_RATE_F64)?.left;
        let theirs_slide = render_tracker(&slide_song, COMPARE_RATE)?.left;
        let ours_hz = tone_frequency(
            &ours_slide,
            row_frames + 600,
            3 * row_frames - 600,
            COMPARE_RATE_F64,
        )?;
        let theirs_hz = tone_frequency(
            &theirs_slide,
            row_frames + 600,
            3 * row_frames - 600,
            COMPARE_RATE_F64,
        )?;
        assert!(
            cents_above(ours_hz, theirs_hz).abs() < 1.0,
            "IT-saved S3M slide pitch: ours={ours_hz:.2} Hz vs theirs={theirs_hz:.2} Hz"
        );
        Ok(())
    }

    #[test]
    fn s3m_modplug_marks_with_order_count_4_8_24_is_st320() -> Result<(), String> {
        for (orders, count) in [(3_usize, 4_u16), (7, 8), (23, 24)] {
            let marked = saved_by(&mono(&scream_tracker_320(orders)?)?, 0x1320, 0)?;
            assert_eq!(read_u16_le(&marked, AT_ORDER_COUNT)?, count);
            let lr = left_less_right(&marked)?;
            assert!(
                lr.abs() < 0.1,
                "an order count of {count}: libopenmpt plays it {lr} dB left of right"
            );
            assert_eq!(
                read_as(&marked, PlayAs::Tracker)?.tracker(),
                "Scream Tracker 3.20",
                "an order count of {count}"
            );
        }
        Ok(())
    }

    #[test]
    fn s3m_modplug_marks_with_order_count_32_48_is_modplug() -> Result<(), String> {
        for (orders, count) in [(31_usize, 32_u16), (47, 48)] {
            let marked = saved_by(&mono(&scream_tracker_320(orders)?)?, 0x1320, 0)?;
            assert_eq!(read_u16_le(&marked, AT_ORDER_COUNT)?, count);
            let lr = left_less_right(&marked)?;
            assert!(
                lr > 6.0,
                "an order count of {count}: libopenmpt plays it {lr} dB left of right"
            );
            assert_eq!(
                read_as(&marked, PlayAs::Tracker)?.tracker(),
                "ModPlug Tracker",
                "an order count of {count}"
            );
        }
        Ok(())
    }

    #[test]
    fn s3m_s2x_retunes_nothing_that_plays_and_openmpt_retunes_playing() -> Result<(), String> {
        let sine: Vec<f32> = (0..3_200_usize)
            .map(|frame| {
                let raw = round_i32(64.0 * ((2.0 * PI * usize_to_f64(frame)) / 8.0).sin());
                if raw == 0 {
                    0.0_f32
                } else {
                    f64_to_f32(f64::from(raw) / 128.0)
                }
            })
            .collect();
        let bytes = write_s3m(&s3m_song_of(S3mSong {
            patterns: vec![pattern_of(
                64,
                2,
                &[
                    (0, 0, note(5, 0), 1, 0, 0, 0),
                    (2, 0, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0x20),
                    (4, 0, note(5, 0), 0, 0, Effect::ExtendedSt3.as_u8(), 0x2f),
                    (6, 0, note(5, 0), 0, 0, 0, 0),
                    (8, 0, note(5, 0), 1, 0, 0, 0),
                    (9, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
                ],
            )?],
            orders: vec![0],
            instruments: vec![s3m_instrument_of("", &sine, true, 8363.0)?],
            pans: vec![51.0, 204.0],
            speed: 6,
            tempo: 125.0,
        })?)?;
        let row_frames = 6 * 960;
        let ref_hz = (2.0 * 8_363.0) / 8.0;
        let pairs = |left: &[f32]| -> Result<[f64; 5], String> {
            let mut out = [0.0_f64; 5];
            for (slot, row) in out.iter_mut().zip([0_usize, 2, 4, 6, 8]) {
                let start = row.saturating_mul(row_frames).saturating_add(600);
                let end = row
                    .saturating_add(2)
                    .saturating_mul(row_frames)
                    .saturating_sub(600);
                *slot = cents_above(tone_frequency(left, start, end, COMPARE_RATE_F64)?, ref_hz);
            }
            Ok(out)
        };
        let ours =
            pairs(&engine_render(&read_as(&bytes, PlayAs::Tracker)?, COMPARE_RATE_F64)?.left)?;
        let theirs = pairs(&render_tracker(&bytes, COMPARE_RATE)?.left)?;
        let [first, after_s20, beside_s2f, next, with_sample] = ours;
        let [_t0, t1, t2, _t3, _t4] = theirs;

        assert!(
            (after_s20 - first).abs() < 0.1
                && beside_s2f < -90.0
                && next > 70.0
                && (with_sample - first).abs() < 0.1,
            "ours={ours:?} theirs={theirs:?}"
        );
        for pair in [0_usize, 3, 4] {
            let oc = ours.get(pair).copied().unwrap_or(f64::NAN);
            let tc = theirs.get(pair).copied().unwrap_or(f64::NAN);
            assert!(
                (oc - tc).abs() < 0.5,
                "pair {pair}: ours={oc:.2} theirs={tc:.2}"
            );
        }
        assert!(
            (t1 - beside_s2f).abs() < 0.5 && (t2 - next).abs() < 0.5,
            "theirs retunes playing note: t1={t1:.2} vs {beside_s2f:.2}, t2={t2:.2} vs {next:.2}"
        );

        let openmpt_mod = read_as(&bytes, PlayAs::Openmpt)?;
        assert_eq!(
            openmpt_mod.rules().set_finetune,
            SetFinetuneRule::RetunesPlaying
        );
        let ours_openmpt = pairs(&engine_render(&openmpt_mod, COMPARE_RATE_F64)?.left)?;
        for (pair, (&oc, &tc)) in ours_openmpt.iter().zip(theirs.iter()).enumerate() {
            assert!(
                (oc - tc).abs() < 0.5,
                "openmpt pair {pair}: {oc:.2}/{tc:.2}"
            );
        }
        Ok(())
    }
}

mod opl_drums {
    use std::f64::consts::PI;

    use lighttracker_engine::{Effect, MIDDLE_C_RATE, ModuleFormat, f64_to_f32, parse_module};
    use lighttracker_fixtures::libopenmpt::compare_bytes_with_libopenmpt;
    use lighttracker_fixtures::primitives::{round_i32, usize_to_f64};
    use lighttracker_fixtures::s3m_song::{S3mSong, note, s3m_instrument_of, s3m_song_of};
    use lighttracker_fixtures::s3m_writer::{S3M_TRACKERS, write_s3m};
    use lighttracker_fixtures::song::{pattern_of, with_module_parts};

    const MOST_LEVEL_DB: f64 = 1.0;
    const LEAST_CORRELATION: f64 = 0.99;

    fn song_with_drum(drum_type: u8) -> Result<Vec<u8>, String> {
        let tone: Vec<f32> = (0..32_usize)
            .map(|frame| {
                let raw = round_i32(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
                if raw == 0 {
                    0.0_f32
                } else {
                    f64_to_f32(f64::from(raw) / 128.0)
                }
            })
            .collect();
        let mid_c = f64::from(MIDDLE_C_RATE);
        let base = s3m_song_of(S3mSong {
            patterns: vec![pattern_of(
                64,
                1,
                &[
                    (0, 0, note(4, 0), 1, 0, 0, 0),
                    (8, 0, note(4, 0), 2, 0, 0, 0),
                    (16, 0, note(4, 7), 1, 0, 0, 0),
                    (23, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
                ],
            )?],
            orders: vec![0],
            instruments: vec![
                s3m_instrument_of("tone", &tone, true, mid_c)?,
                s3m_instrument_of("drum", &tone, true, mid_c)?,
            ],
            pans: vec![7.0 * 17.0],
            speed: 6,
            tempo: 125.0,
        })?;
        let module = with_module_parts(&base, |p| p.tracker = Box::from(S3M_TRACKERS.shared))?;
        let mut bytes = write_s3m(&module)?;
        let order_count_arr: [u8; 2] = bytes
            .get(32..34)
            .ok_or("order count")?
            .try_into()
            .map_err(|_| "u16")?;
        let order_count = usize::from(u16::from_le_bytes(order_count_arr));
        let ptr_at = 96_usize.saturating_add(order_count).saturating_add(2);
        let ptr_arr: [u8; 2] = bytes
            .get(ptr_at..ptr_at.saturating_add(2))
            .ok_or("drum ptr")?
            .try_into()
            .map_err(|_| "u16")?;
        let drum_at = usize::from(u16::from_le_bytes(ptr_arr)).saturating_mul(16);
        let slot = bytes.get_mut(drum_at).ok_or("drum type offset")?;
        *slot = drum_type;
        Ok(bytes)
    }

    fn assert_adlib_drum_silent(drum_type: u8) -> Result<(), String> {
        let bytes = song_with_drum(drum_type)?;
        let parsed = parse_module(&bytes).map_err(|e| format!("refused: {e:?}"))?;
        assert!(
            parsed.warnings().is_empty(),
            "type {drum_type}: unexpected warnings: {:?}",
            parsed.warnings()
        );
        assert_eq!(
            parsed
                .module()
                .instruments()
                .get(1)
                .and_then(|i| i.samples().first())
                .map(|s| s.data().len()),
            Some(0),
            "the drum holds no sound"
        );
        let measured = compare_bytes_with_libopenmpt(&bytes, ModuleFormat::S3m)?;
        for side in [measured.left, measured.right] {
            assert!(
                side.level_db.is_finite() && side.level_db.abs() <= MOST_LEVEL_DB,
                "type {drum_type}: level {:.2} dB from libopenmpt's",
                side.level_db
            );
            assert!(
                side.correlation.is_finite() && side.correlation >= LEAST_CORRELATION,
                "type {drum_type}: envelope correlation {:.4}",
                side.correlation
            );
        }
        Ok(())
    }

    #[test]
    fn adlib_drum_type_3_plays_nothing_unwarned() -> Result<(), String> {
        assert_adlib_drum_silent(3)
    }

    #[test]
    fn adlib_drum_type_4_plays_nothing_unwarned() -> Result<(), String> {
        assert_adlib_drum_silent(4)
    }

    #[test]
    fn adlib_drum_type_5_plays_nothing_unwarned() -> Result<(), String> {
        assert_adlib_drum_silent(5)
    }

    #[test]
    fn adlib_drum_type_6_plays_nothing_unwarned() -> Result<(), String> {
        assert_adlib_drum_silent(6)
    }

    #[test]
    fn adlib_drum_type_7_plays_nothing_unwarned() -> Result<(), String> {
        assert_adlib_drum_silent(7)
    }
}

mod parse {
    use std::num::NonZeroU8;

    use lighttracker_engine::{
        CELL_BYTES, Effect, FADE_FULL, FilePart, FormatRefusal, InstrumentPart,
        InvalidSampleLoopLength, KEY_OFF_NOTE, LoopKind, LoopName, Module, ModuleError,
        ModuleFormat, OPL_PATCH_BYTES, OutOfRangeGlobalVolume, OutOfRangeOrderIndex,
        OutOfRangeSampleRate, OutOfRangeSampleVolume, OutOfRangeSpeed, OutOfRangeTempo,
        PAN64_FIRST, PAN64_LAST, ParseWarning, Parsed, PatternCellCount, PatternPart, S3mError,
        S3mField, S3mRefusal, Sample, SampleIndex, SamplePart, SampleVolumeRule,
        ScreamTrackerRuleOptions, Tuning, UNPLAYED_LETTER_BASE, parse_module, parse_s3m,
        scream_tracker_rules,
    };
    use lighttracker_fixtures::commands::letter_code;
    use lighttracker_fixtures::primitives::{
        ByteWriter, low_u8_usize, low_u16_usize, low_u32_usize,
    };
    use lighttracker_fixtures::showcase::showcase_module;
    use lighttracker_fixtures::song::sample_loop;

    const MIDI_CODE: u8 = 26;

    #[derive(Debug, Clone)]
    struct RawInstrument {
        inst_type: u8,
        length: u32,
        loop_start: u32,
        loop_end: u32,
        volume: u8,
        pack: u8,
        flags: u8,
        rate: u32,
        gus: u16,
        opl: Option<[u8; OPL_PATCH_BYTES]>,
        data: Vec<u8>,
    }

    #[derive(Debug, Clone)]
    struct RawFile {
        file_type: u8,
        flags: u16,
        tracker: u16,
        sample_format: u16,
        global_volume: u8,
        speed: u8,
        tempo: u8,
        master_volume: u8,
        channels: Vec<u8>,
        pans: Option<Vec<u8>>,
        orders: Vec<u8>,
        instruments: Vec<RawInstrument>,
        patterns: Vec<Vec<u8>>,
    }

    fn plain_instrument() -> RawInstrument {
        RawInstrument {
            inst_type: 1,
            length: 4,
            loop_start: 0,
            loop_end: 0,
            volume: 64,
            pack: 0,
            flags: 0,
            rate: 8_363,
            gus: 1,
            opl: None,
            data: vec![0x80, 0xc0, 0x80, 0x40],
        }
    }

    fn base_raw() -> RawFile {
        RawFile {
            file_type: 0x10,
            flags: 0,
            tracker: 0x1320,
            sample_format: 2,
            global_volume: 64,
            speed: 6,
            tempo: 125,
            master_volume: 0xb0,
            channels: vec![0, 8],
            pans: None,
            orders: vec![0, 255],
            instruments: vec![plain_instrument()],
            patterns: vec![vec![0_u8; 64]],
        }
    }

    const fn paragraph(offset: usize) -> usize {
        offset.div_ceil(16) * 16
    }

    fn raw_s3m(file: &RawFile) -> Result<Vec<u8>, String> {
        let tables = 96_usize
            .saturating_add(file.orders.len())
            .saturating_add(
                2_usize.saturating_mul(file.instruments.len().saturating_add(file.patterns.len())),
            )
            .saturating_add(if file.pans.is_some() { 32 } else { 0 });
        let instruments_at = paragraph(tables);
        let mut at = instruments_at.saturating_add(80_usize.saturating_mul(file.instruments.len()));
        let mut patterns_at = Vec::with_capacity(file.patterns.len());
        for pattern in &file.patterns {
            let offset = paragraph(at);
            at = offset.saturating_add(2).saturating_add(pattern.len());
            patterns_at.push(offset);
        }
        let mut data_at = Vec::with_capacity(file.instruments.len());
        for instrument in &file.instruments {
            let offset = paragraph(at);
            at = offset.saturating_add(instrument.data.len());
            data_at.push(offset);
        }

        let mut w = ByteWriter::cp437();
        w.zeros_to(28)?;
        w.u8(0x1a);
        w.u8(file.file_type);
        w.zeros_to(32)?;
        w.u16_le(low_u16_usize(file.orders.len()));
        w.u16_le(low_u16_usize(file.instruments.len()));
        w.u16_le(low_u16_usize(file.patterns.len()));
        w.u16_le(file.flags);
        w.u16_le(file.tracker);
        w.u16_le(file.sample_format);
        w.raw(b"SCRM");
        w.u8(file.global_volume);
        w.u8(file.speed);
        w.u8(file.tempo);
        w.u8(file.master_volume);
        w.u8(16); // ultra click
        w.u8(if file.pans.is_some() { 0xfc } else { 0 });
        w.zeros_to(64)?;
        for channel in 0..32_usize {
            w.u8(file.channels.get(channel).copied().unwrap_or(0xff));
        }
        w.raw(&file.orders);
        for index in 0..file.instruments.len() {
            w.u16_le(low_u16_usize(
                instruments_at.saturating_add(80_usize.saturating_mul(index)) / 16,
            ));
        }
        for &offset in &patterns_at {
            w.u16_le(low_u16_usize(offset / 16));
        }
        if let Some(ref pans) = file.pans {
            for channel in 0..32_usize {
                w.u8(pans.get(channel).copied().unwrap_or(0));
            }
        }
        for (index, inst) in file.instruments.iter().enumerate() {
            let inst_off = instruments_at.saturating_add(80_usize.saturating_mul(index));
            w.zeros_to(inst_off)?;
            w.u8(inst.inst_type);
            w.zeros_to(inst_off.saturating_add(13))?;
            if let Some(patch) = inst.opl {
                w.u8(0);
                w.u16_le(0);
                w.raw(&patch);
                w.u8(0);
                w.u8(inst.volume);
                w.u8(0);
                w.u8(0);
                w.u8(0);
                w.u32_le(inst.rate);
                w.zeros_to(inst_off.saturating_add(76))?;
                w.raw(b"SCRI");
            } else {
                let pointer = data_at.get(index).copied().unwrap_or(0) / 16;
                w.u8(low_u8_usize(pointer >> 16));
                w.u16_le(low_u16_usize(pointer & 0xffff));
                w.u32_le(inst.length);
                w.u32_le(inst.loop_start);
                w.u32_le(inst.loop_end);
                w.u8(inst.volume);
                w.u8(0);
                w.u8(inst.pack);
                w.u8(inst.flags);
                w.u32_le(inst.rate);
                w.zeros_to(inst_off.saturating_add(40))?;
                w.u16_le(inst.gus);
                w.zeros_to(inst_off.saturating_add(76))?;
                w.raw(b"SCRS");
            }
        }
        for (index, pattern) in file.patterns.iter().enumerate() {
            let pat_off = patterns_at.get(index).copied().unwrap_or(0);
            w.zeros_to(pat_off)?;
            w.u16_le(low_u16_usize(pattern.len().saturating_add(2)));
            w.raw(pattern);
        }
        for (index, inst) in file.instruments.iter().enumerate() {
            let d_off = data_at.get(index).copied().unwrap_or(0);
            w.zeros_to(d_off)?;
            w.raw(&inst.data);
        }
        Ok(w.into_bytes())
    }

    #[derive(Debug, Clone, Copy)]
    struct RawCell {
        channel: u8,
        note: Option<u8>,
        volume: Option<u8>,
        command: Option<(u8, u8)>,
    }

    fn packed(rows: &[&[RawCell]]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for &row in rows {
            for cell in row {
                let info = cell.channel
                    | if cell.note.is_some() { 0x20 } else { 0 }
                    | if cell.volume.is_some() { 0x40 } else { 0 }
                    | if cell.command.is_some() { 0x80 } else { 0 };
                bytes.push(info);
                if let Some(note_byte) = cell.note {
                    bytes.push(note_byte);
                    bytes.push(1);
                }
                if let Some(vol) = cell.volume {
                    bytes.push(vol);
                }
                if let Some((code, param)) = cell.command {
                    bytes.push(code);
                    bytes.push(param);
                }
            }
            bytes.push(0);
        }
        bytes.resize(
            bytes
                .len()
                .saturating_add(64_usize.saturating_sub(rows.len())),
            0,
        );
        bytes
    }

    fn read_s3m(bytes: &[u8]) -> Result<Parsed, String> {
        parse_s3m(bytes).map_err(|e| format!("refused: {e:?}"))
    }

    fn read_raw(file: &RawFile) -> Result<Parsed, String> {
        read_s3m(&raw_s3m(file)?)
    }

    fn cell_of(module: &Module, pattern: usize, row: usize, channel: usize) -> [u8; CELL_BYTES] {
        let ch_count = usize::from(module.channels().get());
        let at = row
            .saturating_mul(ch_count)
            .saturating_add(channel)
            .saturating_mul(CELL_BYTES);
        let slice = module
            .patterns()
            .get(pattern)
            .and_then(|p| p.cells().get(at..at.saturating_add(CELL_BYTES)))
            .unwrap_or(&[]);
        let mut out = [0_u8; CELL_BYTES];
        for (dst, &src) in out.iter_mut().zip(slice.iter()) {
            *dst = src;
        }
        out
    }

    fn inst_part(n: u8) -> Result<InstrumentPart, String> {
        NonZeroU8::new(n)
            .map(InstrumentPart)
            .ok_or_else(|| format!("inst {n} non-zero"))
    }

    fn sample_part(inst: u8, s: u8) -> Result<SamplePart, String> {
        Ok(SamplePart {
            instrument: inst_part(inst)?,
            sample: SampleIndex::new(s).map_err(|e| e.to_string())?,
        })
    }

    fn pan_bits_of(module: &Module) -> Vec<u64> {
        module
            .channel_pans()
            .map(|s| s.iter().map(|p| p.to_bits()).collect())
            .unwrap_or_default()
    }

    fn f32_bits(slice: &[f32]) -> Vec<u32> {
        slice.iter().map(|s| s.to_bits()).collect()
    }

    #[test]
    fn showcase_stereo_s3m_reads_as_header_says() -> Result<(), String> {
        let parsed = read_s3m(&showcase_module("showcase-stereo.s3m")?)?;
        let m = parsed.module();
        assert!(parsed.warnings().is_empty());
        assert_eq!(m.format(), ModuleFormat::S3m);
        assert_eq!(m.tracker(), "Imago Orpheus 1.00");
        assert_eq!(
            m.rules(),
            scream_tracker_rules(ScreamTrackerRuleOptions {
                mod_range_limits: false,
                fast_slides: false,
                shared_memory: false,
                swaps_sample: false,
            })
        );
        assert_eq!(m.channels().get(), 12);
        let expected_pans: Vec<u64> = [
            34.0_f64, 221.0, 68.0, 187.0, 102.0, 153.0, 119.0, 153.0, 85.0, 187.0, 51.0, 221.0,
        ]
        .into_iter()
        .map(f64::to_bits)
        .collect();
        assert_eq!(pan_bits_of(m), expected_pans);
        assert_eq!(m.global_volume().get(), 64);
        assert_eq!(m.amplification().to_bits(), (64.0_f64 / 48.0).to_bits());
        assert_eq!(m.default_speed().get(), 4);
        assert_eq!(m.default_tempo().to_bits(), 125.0_f64.to_bits());
        assert_eq!(m.orders().len(), 42);
        assert!(m.jump_targets().is_none());
        assert_eq!(m.patterns().len(), 6);
        assert_eq!(m.instruments().len(), 9);

        let inst0 = m.instruments().first().ok_or("inst 0")?;
        let sample = inst0.samples().first().ok_or("sample 0")?;
        assert_eq!(sample.data().len(), 128);
        assert_eq!(sample.loop_(), sample_loop(LoopKind::Forward, 0, 128)?);
        assert_eq!(sample.volume().to_bits(), 64.0_f64.to_bits());
        match sample.tuning() {
            Tuning::MiddleC { rate } => assert_eq!(rate.to_bits(), 16_726.0_f64.to_bits()),
            Tuning::Relative { .. } => return Err(String::from("expected MiddleC tuning")),
        }
        assert_eq!(inst0.fadeout(), FADE_FULL);
        assert_eq!(
            m.instruments()
                .get(8)
                .and_then(|i| i.samples().first())
                .map(|s| s.data().len()),
            Some(0)
        );
        Ok(())
    }

    #[test]
    fn showcase_mono_s3m_reads_as_header_says() -> Result<(), String> {
        let parsed = read_s3m(&showcase_module("showcase-mono.s3m")?)?;
        let m = parsed.module();
        assert!(parsed.warnings().is_empty());
        assert_eq!(m.tracker(), "Scream Tracker 3.01");
        assert_eq!(
            m.rules(),
            scream_tracker_rules(ScreamTrackerRuleOptions {
                mod_range_limits: false,
                fast_slides: false,
                shared_memory: true,
                swaps_sample: true,
            })
        );
        assert_eq!(m.channels().get(), 4);
        assert_eq!(pan_bits_of(m), [128.0_f64.to_bits(); 4]);
        assert_eq!(m.global_volume().get(), 48);
        assert_eq!(m.amplification().to_bits(), (23.0_f64 / 48.0).to_bits());
        assert_eq!(m.default_speed().get(), 3);
        assert_eq!(m.default_tempo().to_bits(), 122.0_f64.to_bits());
        assert_eq!(m.orders().len(), 24);
        assert_eq!(m.patterns().len(), 4);
        assert_eq!(m.instruments().len(), 3);
        let sample = m
            .instruments()
            .first()
            .and_then(|i| i.samples().first())
            .ok_or("sample 0")?;
        assert_eq!(sample.data().len(), 64);
        assert_eq!(sample.loop_(), sample_loop(LoopKind::Forward, 0, 64)?);
        match sample.tuning() {
            Tuning::MiddleC { rate } => assert_eq!(rate.to_bits(), 8_363.0_f64.to_bits()),
            Tuning::Relative { .. } => return Err(String::from("expected MiddleC tuning")),
        }
        Ok(())
    }

    #[test]
    fn raw_s3m_base_reads_with_no_warning() -> Result<(), String> {
        let parsed = read_raw(&base_raw())?;
        assert!(parsed.warnings().is_empty());
        assert_eq!(
            pan_bits_of(parsed.module()),
            [51.0_f64.to_bits(), 204.0_f64.to_bits()]
        );
        let data = parsed
            .module()
            .instruments()
            .first()
            .and_then(|i| i.samples().first())
            .map(|s| f32_bits(s.data()))
            .unwrap_or_default();
        assert_eq!(data, f32_bits(&[0.0, 0.5, 0.0, -0.5]));
        Ok(())
    }

    #[test]
    fn crafted_s3m_refusals_and_door_translation() -> Result<(), String> {
        let raw = base_raw();
        let whole = raw_s3m(&raw)?;
        let bad_file_type = raw_s3m(&RawFile {
            file_type: 0x11,
            ..raw.clone()
        })?;
        let bad_sample_fmt = raw_s3m(&RawFile {
            sample_format: 3,
            ..raw.clone()
        })?;
        let empty_orders = raw_s3m(&RawFile {
            orders: vec![254, 255],
            ..raw.clone()
        })?;
        let too_many_insts = raw_s3m(&RawFile {
            instruments: vec![plain_instrument(); 256],
            ..raw
        })?;

        let cases: [(&str, &[u8], S3mError); 7] = [
            ("no signature", &[0_u8; 200], S3mError::NotS3m),
            (
                "file type 0x11",
                &bad_file_type,
                S3mError::Refused(S3mRefusal::InvalidHeader {
                    field: S3mField::FileType,
                }),
            ),
            (
                "sample format 3",
                &bad_sample_fmt,
                S3mError::Refused(S3mRefusal::InvalidHeader {
                    field: S3mField::SampleFormat,
                }),
            ),
            (
                "an order list that ends before its first order",
                &empty_orders,
                S3mError::Refused(S3mRefusal::InvalidHeader {
                    field: S3mField::Orders,
                }),
            ),
            (
                "256 instruments, more than a cell names",
                &too_many_insts,
                S3mError::Refused(S3mRefusal::InvalidHeader {
                    field: S3mField::Instruments,
                }),
            ),
            (
                "a file cut inside its header",
                whole.get(..60).ok_or("cut 60")?,
                S3mError::Refused(S3mRefusal::Truncated {
                    what: FilePart::Header,
                }),
            ),
            (
                "a file cut inside its parapointers",
                whole.get(..98).ok_or("cut 98")?,
                S3mError::Refused(S3mRefusal::Truncated {
                    what: FilePart::Header,
                }),
            ),
        ];
        for (name, bytes, expected) in cases {
            assert_eq!(parse_s3m(bytes).err(), Some(expected), "refusing {name}");
        }

        assert_eq!(
            parse_module(&bad_file_type).err(),
            Some(ModuleError::Refused(FormatRefusal::S3m(
                S3mRefusal::InvalidHeader {
                    field: S3mField::FileType,
                },
            )))
        );
        assert_eq!(
            parse_module(&[0_u8; 200]).err(),
            Some(ModuleError::UnknownFormat)
        );
        Ok(())
    }

    #[test]
    fn header_speed_tempo_and_global_volume_repairs_warned() -> Result<(), String> {
        let raw = base_raw();
        let parsed = read_raw(&RawFile {
            speed: 0,
            tempo: 20,
            global_volume: 70,
            ..raw.clone()
        })?;
        assert_eq!(parsed.module().default_speed().get(), 6);
        assert_eq!(
            parsed.module().default_tempo().to_bits(),
            125.0_f64.to_bits()
        );
        assert_eq!(parsed.module().global_volume().get(), 64);
        assert_eq!(
            parsed.warnings(),
            &[
                ParseWarning::SpeedOutOfRange {
                    speed: OutOfRangeSpeed::new(0).map_err(|e| e.to_string())?,
                },
                ParseWarning::TempoOutOfRange {
                    tempo: OutOfRangeTempo::new(20).map_err(|e| e.to_string())?,
                },
                ParseWarning::GlobalVolumeOutOfRange {
                    global_volume: OutOfRangeGlobalVolume::new(70).map_err(|e| e.to_string())?,
                },
            ]
        );
        let imago = read_raw(&RawFile {
            tracker: 0x2100,
            tempo: 20,
            ..raw
        })?;
        assert_eq!(imago.module().default_tempo().to_bits(), 32.0_f64.to_bits());
        Ok(())
    }

    #[test]
    fn instrument_volume_loop_and_rate_repairs_warned() -> Result<(), String> {
        let inst = RawInstrument {
            volume: 70,
            flags: 1,
            loop_start: 1,
            loop_end: 9,
            rate: 0,
            ..plain_instrument()
        };
        let parsed = read_raw(&RawFile {
            instruments: vec![inst],
            ..base_raw()
        })?;
        let sample = parsed
            .module()
            .instruments()
            .first()
            .and_then(|i| i.samples().first())
            .ok_or("sample 0")?;
        assert_eq!(sample.volume().to_bits(), 64.0_f64.to_bits());
        assert_eq!(sample.loop_(), sample_loop(LoopKind::Forward, 1, 3)?);
        match sample.tuning() {
            Tuning::MiddleC { rate } => assert_eq!(rate.to_bits(), 8_363.0_f64.to_bits()),
            Tuning::Relative { .. } => return Err(String::from("expected MiddleC")),
        }
        assert_eq!(
            parsed.warnings(),
            &[
                ParseWarning::SampleVolumeOutOfRange {
                    what: sample_part(1, 1)?,
                    volume: OutOfRangeSampleVolume::new(70).map_err(|e| e.to_string())?,
                },
                ParseWarning::SampleRateOutOfRange {
                    what: sample_part(1, 1)?,
                    rate: OutOfRangeSampleRate::new(0).map_err(|e| e.to_string())?,
                },
                ParseWarning::SampleLoopOutOfRange {
                    what: sample_part(1, 1)?,
                    loop_name: LoopName::Loop,
                    loop_start: 1,
                    loop_length: InvalidSampleLoopLength::new(8).map_err(|e| e.to_string())?,
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn middle_c_rate_floor_and_st3_16bit_cap() -> Result<(), String> {
        let rate_of = |stated: u32, tracker: u16| -> Result<f64, String> {
            let parsed = read_raw(&RawFile {
                tracker,
                instruments: vec![RawInstrument {
                    rate: stated,
                    ..plain_instrument()
                }],
                ..base_raw()
            })?;
            match parsed
                .module()
                .instruments()
                .first()
                .and_then(|i| i.samples().first())
                .map(Sample::tuning)
            {
                Some(Tuning::MiddleC { rate }) => Ok(rate.get()),
                Some(Tuning::Relative { .. }) | None => Err(String::from("expected MiddleC")),
            }
        };
        assert_eq!(rate_of(500, 0x1320)?.to_bits(), 1_024.0_f64.to_bits());
        assert_eq!(rate_of(70_000, 0x1320)?.to_bits(), 65_535.0_f64.to_bits());
        assert_eq!(rate_of(70_000, 0x2100)?.to_bits(), 70_000.0_f64.to_bits());
        Ok(())
    }

    #[test]
    fn stereo_signed_adpcm4_and_unknown_packing() -> Result<(), String> {
        let stereo = read_raw(&RawFile {
            instruments: vec![RawInstrument {
                flags: 2,
                length: 2,
                ..plain_instrument()
            }],
            ..base_raw()
        })?;
        assert!(stereo.warnings().is_empty());
        let stereo_s = stereo
            .module()
            .instruments()
            .first()
            .and_then(|i| i.samples().first())
            .ok_or("stereo sample")?;
        assert_eq!(f32_bits(stereo_s.data()), f32_bits(&[0.0, 0.5]));
        assert_eq!(
            stereo_s.right_data().map(f32_bits),
            Some(f32_bits(&[0.0, -0.5]))
        );
        let mono_s = read_raw(&base_raw())?
            .module()
            .instruments()
            .first()
            .and_then(|i| i.samples().first())
            .cloned()
            .ok_or("mono sample")?;
        assert!(mono_s.right_data().is_none());

        let signed = read_raw(&RawFile {
            sample_format: 1,
            instruments: vec![RawInstrument {
                data: vec![0x40, 0xc0, 0, 0],
                ..plain_instrument()
            }],
            ..base_raw()
        })?;
        let signed_data = signed
            .module()
            .instruments()
            .first()
            .and_then(|i| i.samples().first())
            .map(|s| f32_bits(s.data()))
            .unwrap_or_default();
        assert_eq!(signed_data, f32_bits(&[0.5, -0.5, 0.0, 0.0]));

        let mut adpcm_bytes = vec![0_u8; 17];
        if let Some(head) = adpcm_bytes.get_mut(..4) {
            head.copy_from_slice(&[0, 16, 32, 0xf0]);
        }
        if let Some(last) = adpcm_bytes.get_mut(16) {
            *last = 0x31;
        }
        let adpcm = read_raw(&RawFile {
            instruments: vec![RawInstrument {
                pack: 4,
                length: 2,
                data: adpcm_bytes,
                ..plain_instrument()
            }],
            ..base_raw()
        })?;
        assert!(adpcm.warnings().is_empty());
        let adpcm_data = adpcm
            .module()
            .instruments()
            .first()
            .and_then(|i| i.samples().first())
            .map(|s| f32_bits(s.data()))
            .unwrap_or_default();
        assert_eq!(adpcm_data, f32_bits(&[0.125, 0.0]));

        let truncated_adpcm = read_raw(&RawFile {
            instruments: vec![RawInstrument {
                pack: 4,
                length: 4,
                ..plain_instrument()
            }],
            ..base_raw()
        })?;
        assert_eq!(
            truncated_adpcm
                .module()
                .instruments()
                .first()
                .and_then(|i| i.samples().first())
                .map(|s| s.data().len()),
            Some(0)
        );
        assert_eq!(
            truncated_adpcm.warnings(),
            &[ParseWarning::Truncated {
                what: FilePart::Sample(sample_part(1, 1)?),
            }]
        );

        let unknown_pack = read_raw(&RawFile {
            instruments: vec![RawInstrument {
                pack: 1,
                ..plain_instrument()
            }],
            ..base_raw()
        })?;
        assert_eq!(
            unknown_pack
                .module()
                .instruments()
                .first()
                .and_then(|i| i.samples().first())
                .map(|s| s.data().len()),
            Some(0)
        );
        assert_eq!(
            unknown_pack.warnings(),
            &[ParseWarning::SamplePacked {
                what: sample_part(1, 1)?,
            }]
        );
        Ok(())
    }

    #[test]
    fn adlib_melody_drums_and_type_past_7() -> Result<(), String> {
        let patch: [u8; OPL_PATCH_BYTES] = [
            0x21, 0x21, 0x10, 0x00, 0xf4, 0xf4, 0x26, 0x26, 0x01, 0x00, 0x06,
        ];
        let melody = read_raw(&RawFile {
            instruments: vec![RawInstrument {
                inst_type: 2,
                opl: Some(patch),
                volume: 52,
                rate: 8_400,
                ..plain_instrument()
            }],
            ..base_raw()
        })?;
        assert!(melody.warnings().is_empty());
        let ms = melody
            .module()
            .instruments()
            .first()
            .and_then(|i| i.samples().first())
            .ok_or("melody sample")?;
        assert!(ms.data().is_empty());
        assert_eq!(ms.opl(), Some(&patch));
        assert_eq!(ms.volume().to_bits(), 52.0_f64.to_bits());
        match ms.tuning() {
            Tuning::MiddleC { rate } => assert_eq!(rate.to_bits(), 8_400.0_f64.to_bits()),
            Tuning::Relative { .. } => return Err(String::from("expected MiddleC")),
        }
        let pcm = read_raw(&base_raw())?;
        assert!(
            pcm.module()
                .instruments()
                .first()
                .and_then(|i| i.samples().first())
                .and_then(Sample::opl)
                .is_none()
        );

        for drum_type in 3_u8..=7 {
            let drum = read_raw(&RawFile {
                instruments: vec![RawInstrument {
                    inst_type: drum_type,
                    ..plain_instrument()
                }],
                ..base_raw()
            })?;
            assert_eq!(
                drum.module()
                    .instruments()
                    .first()
                    .and_then(|i| i.samples().first())
                    .map(|s| s.data().len()),
                Some(0),
                "type {drum_type}"
            );
            assert!(drum.warnings().is_empty(), "type {drum_type}");
        }

        let unknown = read_raw(&RawFile {
            instruments: vec![RawInstrument {
                inst_type: 8,
                ..plain_instrument()
            }],
            ..base_raw()
        })?;
        assert_eq!(
            unknown
                .module()
                .instruments()
                .first()
                .and_then(|i| i.samples().first())
                .map(|s| s.data().len()),
            Some(0)
        );
        assert_eq!(
            unknown.warnings(),
            &[ParseWarning::OplSilent {
                what: inst_part(1)?,
            }]
        );
        Ok(())
    }

    #[test]
    fn cells_notes_keyoff_volumes_pan64_and_unplayed_letters() -> Result<(), String> {
        let row0 = [
            RawCell {
                channel: 0,
                note: Some(0x40),
                volume: Some(40),
                command: Some((letter_code('D'), 0x0f)),
            },
            RawCell {
                channel: 1,
                note: Some(0xfe),
                volume: Some(100),
                command: Some((MIDI_CODE, 0x10)),
            },
        ];
        let row1 = [
            RawCell {
                channel: 0,
                note: Some(0x80),
                volume: None,
                command: None,
            },
            RawCell {
                channel: 1,
                note: None,
                volume: Some(160),
                command: None,
            },
        ];
        let parsed = read_raw(&RawFile {
            patterns: vec![packed(&[&row0, &row1])],
            ..base_raw()
        })?;
        assert_eq!(
            cell_of(parsed.module(), 0, 0, 0),
            [49, 1, 0x10 + 40, Effect::VolumeSlideWithFine.as_u8(), 0x0f]
        );
        assert_eq!(
            cell_of(parsed.module(), 0, 0, 1),
            [
                KEY_OFF_NOTE,
                1,
                0x10 + 64,
                UNPLAYED_LETTER_BASE + MIDI_CODE,
                0x10,
            ]
        );
        assert_eq!(cell_of(parsed.module(), 0, 1, 0), [0, 1, 0, 0, 0]);
        assert_eq!(
            cell_of(parsed.module(), 0, 1, 1),
            [0, 0, PAN64_FIRST + 32, 0, 0]
        );
        let one_cell = PatternCellCount::new(1).map_err(|e| e.to_string())?;
        assert_eq!(
            parsed.warnings(),
            &[
                ParseWarning::NoteOutOfRange {
                    what: PatternPart(0),
                    cells: one_cell,
                },
                ParseWarning::VolumeOutOfRange {
                    what: PatternPart(0),
                    cells: one_cell,
                },
                ParseWarning::EffectNotPlayed {
                    what: PatternPart(0),
                    cells: one_cell,
                },
            ]
        );

        let ext_row = [
            RawCell {
                channel: 0,
                note: None,
                volume: Some(128),
                command: None,
            },
            RawCell {
                channel: 1,
                note: None,
                volume: Some(192),
                command: None,
            },
        ];
        let extremes = read_raw(&RawFile {
            patterns: vec![packed(&[&ext_row])],
            ..base_raw()
        })?;
        assert!(extremes.warnings().is_empty());
        assert_eq!(
            cell_of(extremes.module(), 0, 0, 0).get(2).copied(),
            Some(PAN64_FIRST)
        );
        assert_eq!(
            cell_of(extremes.module(), 0, 0, 1).get(2).copied(),
            Some(PAN64_LAST)
        );
        Ok(())
    }

    #[test]
    fn order_markers_jump_targets_and_out_of_range_orders() -> Result<(), String> {
        let parsed = read_raw(&RawFile {
            orders: vec![0, 254, 0, 255, 0, 255],
            ..base_raw()
        })?;
        assert_eq!(parsed.module().orders(), &[0, 0]);
        assert_eq!(
            parsed.module().jump_targets(),
            Some([0_u16, 1, 1, 2, 2, 2].as_slice())
        );
        let trailing = read_raw(&RawFile {
            orders: vec![0, 0, 254, 255],
            ..base_raw()
        })?;
        assert!(
            trailing.module().jump_targets().is_none(),
            "a marker past every order moves no jump"
        );
        let out_of_range = read_raw(&RawFile {
            orders: vec![0, 5, 255, 255],
            ..base_raw()
        })?;
        assert_eq!(
            out_of_range.warnings(),
            &[ParseWarning::OrderOutOfRange {
                order: OutOfRangeOrderIndex::new(1).map_err(|e| e.to_string())?,
                pattern: 5,
            }]
        );
        Ok(())
    }

    #[test]
    fn muted_channel_plays_nothing_under_st3_commands_act_under_other_tracker() -> Result<(), String>
    {
        let row0 = [RawCell {
            channel: 1,
            note: Some(0x40),
            volume: Some(40),
            command: Some((letter_code('A'), 0x03)),
        }];
        let pat = packed(&[&row0]);
        let st3 = read_raw(&RawFile {
            channels: vec![0, 0x88],
            patterns: vec![pat.clone()],
            ..base_raw()
        })?;
        assert_eq!(cell_of(st3.module(), 0, 0, 1), [0, 0, 0, 0, 0]);
        let imago = read_raw(&RawFile {
            tracker: 0x2100,
            channels: vec![0, 0x88],
            patterns: vec![pat],
            ..base_raw()
        })?;
        assert_eq!(
            cell_of(imago.module(), 0, 0, 1),
            [0, 0, 0, Effect::SetSpeed.as_u8(), 0x03]
        );
        Ok(())
    }

    #[test]
    fn before_st320_sax_pans_and_from_320_sets_high_offset() -> Result<(), String> {
        let sax = |parameter: u8, channel: u8, tracker: u16| -> Result<Parsed, String> {
            let row0 = [RawCell {
                channel,
                note: None,
                volume: None,
                command: Some((letter_code('S'), parameter)),
            }];
            read_raw(&RawFile {
                tracker,
                patterns: vec![packed(&[&row0])],
                ..base_raw()
            })
        };
        let cmd_of = |parsed: &Parsed, channel: usize| -> [u8; 2] {
            let cell = cell_of(parsed.module(), 0, 0, channel);
            [
                cell.get(3).copied().unwrap_or(0),
                cell.get(4).copied().unwrap_or(0),
            ]
        };
        assert_eq!(
            cmd_of(&sax(0xa0, 0, 0x1301)?, 0),
            [Effect::ExtendedSt3.as_u8(), 0x83]
        );
        assert_eq!(
            cmd_of(&sax(0xa0, 1, 0x1301)?, 1),
            [Effect::ExtendedSt3.as_u8(), 0x8c]
        );
        assert_eq!(
            cmd_of(&sax(0xa1, 1, 0x1301)?, 1),
            [Effect::ExtendedSt3.as_u8(), 0x83]
        );
        assert_eq!(
            cmd_of(&sax(0xa5, 0, 0x1301)?, 0),
            [Effect::ExtendedSt3.as_u8(), 0x88]
        );

        let unplayed_old = sax(0xa8, 0, 0x1301)?;
        assert_eq!(
            cmd_of(&unplayed_old, 0),
            [UNPLAYED_LETTER_BASE + letter_code('S'), 0xa8],
            "kept as SA8, its letter for the views"
        );
        assert_eq!(
            unplayed_old.warnings(),
            &[ParseWarning::EffectNotPlayed {
                what: PatternPart(0),
                cells: PatternCellCount::new(1).map_err(|e| e.to_string())?,
            }]
        );
        for param in [0xa0_u8, 0xa1, 0xaf] {
            let high_offset = sax(param, 0, 0x1320)?;
            assert_eq!(
                cmd_of(&high_offset, 0),
                [Effect::ExtendedSt3.as_u8(), param]
            );
            assert!(high_offset.warnings().is_empty());
        }
        Ok(())
    }

    #[test]
    fn parameter_without_command_sample_volume_o00_and_unplayed_letters() -> Result<(), String> {
        let param_row = [
            RawCell {
                channel: 0,
                note: None,
                volume: None,
                command: Some((0, 0x0a)),
            },
            RawCell {
                channel: 1,
                note: None,
                volume: None,
                command: Some((0, 0)),
            },
        ];
        let parsed = read_raw(&RawFile {
            patterns: vec![packed(&[&param_row])],
            ..base_raw()
        })?;
        assert!(parsed.warnings().is_empty());
        assert_eq!(
            cell_of(parsed.module(), 0, 0, 0),
            [0, 0, 0, Effect::ParameterOnly.as_u8(), 0x0a]
        );
        assert_eq!(cell_of(parsed.module(), 0, 0, 1), [0, 0, 0, 0, 0]);

        assert_eq!(
            read_raw(&RawFile {
                tracker: 0x1320,
                ..base_raw()
            })?
            .module()
            .rules()
            .sample_volume,
            SampleVolumeRule::SwapsSample
        );
        assert_eq!(
            read_raw(&RawFile {
                tracker: 0x1320,
                instruments: vec![RawInstrument {
                    gus: 0x2a,
                    ..plain_instrument()
                }],
                ..base_raw()
            })?
            .module()
            .rules()
            .sample_volume,
            SampleVolumeRule::WithInstrument
        );
        assert_eq!(
            read_raw(&RawFile {
                tracker: 0x3214,
                ..base_raw()
            })?
            .module()
            .rules()
            .sample_volume,
            SampleVolumeRule::SwapsSample
        );
        assert_eq!(
            read_raw(&RawFile {
                tracker: 0x2100,
                ..base_raw()
            })?
            .module()
            .rules()
            .sample_volume,
            SampleVolumeRule::WithInstrument
        );

        let o00_row = [RawCell {
            channel: 0,
            note: None,
            volume: None,
            command: Some((letter_code('O'), 0)),
        }];
        let o00_pat = packed(&[&o00_row]);
        let st301 = read_raw(&RawFile {
            tracker: 0x1301,
            patterns: vec![o00_pat.clone()],
            ..base_raw()
        })?;
        assert_eq!(
            cell_of(st301.module(), 0, 0, 0).get(3..5),
            Some([UNPLAYED_LETTER_BASE + letter_code('O'), 0].as_slice())
        );
        assert!(st301.warnings().is_empty());
        let st320 = read_raw(&RawFile {
            tracker: 0x1320,
            patterns: vec![o00_pat],
            ..base_raw()
        })?;
        assert_eq!(
            cell_of(st320.module(), 0, 0, 0).get(3..5),
            Some([Effect::SampleOffset.as_u8(), 0].as_slice())
        );

        let unplayed_letters = ['M', 'N', 'P', 'Y', 'Z'];
        let rows_owned: Vec<[RawCell; 1]> = unplayed_letters
            .iter()
            .enumerate()
            .map(|(row, &letter)| {
                [RawCell {
                    channel: 0,
                    note: None,
                    volume: None,
                    command: Some((letter_code(letter), low_u8_usize(row))),
                }]
            })
            .collect();
        let row_slices: Vec<&[RawCell]> = rows_owned.iter().map(|r| r.as_slice()).collect();
        let unplayed = read_raw(&RawFile {
            patterns: vec![packed(&row_slices)],
            ..base_raw()
        })?;
        for (row, &letter) in unplayed_letters.iter().enumerate() {
            assert_eq!(
                cell_of(unplayed.module(), 0, row, 0).get(3..5),
                Some(
                    [
                        UNPLAYED_LETTER_BASE + letter_code(letter),
                        low_u8_usize(row)
                    ]
                    .as_slice()
                )
            );
        }
        assert_eq!(
            unplayed.warnings(),
            &[ParseWarning::EffectNotPlayed {
                what: PatternPart(0),
                cells: PatternCellCount::new(low_u32_usize(unplayed_letters.len()))
                    .map_err(|e| e.to_string())?,
            }]
        );
        Ok(())
    }

    #[test]
    fn master_volume_and_truncation_cases() -> Result<(), String> {
        let mono_64 = read_raw(&RawFile {
            master_volume: 0x40,
            ..base_raw()
        })?;
        assert_eq!(
            mono_64.module().amplification().to_bits(),
            (47.0_f64 / 48.0).to_bits()
        );
        assert_eq!(
            pan_bits_of(mono_64.module()),
            [128.0_f64.to_bits(), 128.0_f64.to_bits()],
            "mono: every channel at center"
        );
        let zero_mv = read_raw(&RawFile {
            master_volume: 0x80,
            ..base_raw()
        })?;
        assert_eq!(
            zero_mv.module().amplification().to_bits(),
            1.0_f64.to_bits()
        );
        let gus = read_raw(&RawFile {
            master_volume: 0xf0,
            instruments: vec![
                plain_instrument(),
                RawInstrument {
                    gus: 0x2a,
                    ..plain_instrument()
                },
            ],
            ..base_raw()
        })?;
        assert_eq!(gus.module().amplification().to_bits(), 1.0_f64.to_bits());

        let note_row = [RawCell {
            channel: 0,
            note: Some(0x40),
            volume: Some(40),
            command: None,
        }];
        let pat_bytes = raw_s3m(&RawFile {
            patterns: vec![packed(&[&note_row])],
            instruments: Vec::new(),
            ..base_raw()
        })?;
        let cut_pat = read_s3m(
            pat_bytes
                .get(..pat_bytes.len().saturating_sub(40))
                .ok_or("cut pat")?,
        )?;
        assert_eq!(cell_of(cut_pat.module(), 0, 0, 0), [49, 1, 0x10 + 40, 0, 0]);
        assert_eq!(
            cut_pat.warnings(),
            &[ParseWarning::Truncated {
                what: FilePart::Pattern(PatternPart(0)),
            }]
        );

        let raw = base_raw();
        let whole = raw_s3m(&raw)?;
        let inst_at = usize::from(
            whole
                .get(96_usize.saturating_add(raw.orders.len()))
                .copied()
                .unwrap_or(0),
        )
        .saturating_mul(16);
        let lost = read_s3m(whole.get(..inst_at.saturating_add(40)).ok_or("cut inst")?)?;
        assert_eq!(
            lost.module()
                .instruments()
                .first()
                .and_then(|i| i.samples().first())
                .map(|s| s.data().len()),
            Some(0)
        );
        assert_eq!(
            lost.warnings(),
            &[
                ParseWarning::Truncated {
                    what: FilePart::Instrument(inst_part(1)?),
                },
                ParseWarning::Truncated {
                    what: FilePart::Pattern(PatternPart(0)),
                },
            ]
        );

        let cut_sample = read_s3m(
            whole
                .get(..whole.len().saturating_sub(1))
                .ok_or("cut sample")?,
        )?;
        let held = cut_sample
            .module()
            .instruments()
            .first()
            .and_then(|i| i.samples().first())
            .map(|s| f32_bits(s.data()))
            .unwrap_or_default();
        assert_eq!(held, f32_bits(&[0.0, 0.5, 0.0]));
        assert_eq!(
            cut_sample.warnings(),
            &[ParseWarning::Truncated {
                what: FilePart::Sample(sample_part(1, 1)?),
            }]
        );
        Ok(())
    }
}

mod reference {
    use lighttracker_engine::{Module, TickFrames, parse_module};
    use lighttracker_fixtures::libopenmpt::{
        COMPARE_RATE, COMPARE_RATE_F64, Comparison, compare_renders, engine_render, render_tracker,
    };
    use lighttracker_fixtures::showcase::{SHOWCASE_S3M, showcase_module};
    use lighttracker_fixtures::song::with_module_parts;

    const MOST_LEVEL_DB: f64 = 1.0;
    const LEAST_CORRELATION: f64 = 0.99;

    fn shortfalls(measured: Comparison) -> Vec<String> {
        let mut found = Vec::new();
        for (side_name, measures) in [("left", measured.left), ("right", measured.right)] {
            if !measures.level_db.is_finite() || measures.level_db.abs() > MOST_LEVEL_DB {
                found.push(format!(
                    "{side_name} level {:.2} dB from libopenmpt's",
                    measures.level_db
                ));
            }
            if !measures.correlation.is_finite() || measures.correlation < LEAST_CORRELATION {
                found.push(format!(
                    "{side_name} envelope correlation {:.4}",
                    measures.correlation
                ));
            }
        }
        found
    }

    fn read_showcase(name: &str) -> Result<Module, String> {
        let parsed =
            parse_module(&showcase_module(name)?).map_err(|e| format!("{name}: refused: {e:?}"))?;
        assert!(
            parsed.warnings().is_empty(),
            "{name}: premise: reads with no repair, got {:?}",
            parsed.warnings()
        );
        Ok(parsed.module().clone())
    }

    fn assert_showcase_s3m_matches_libopenmpt(name: &str) -> Result<(), String> {
        let module = read_showcase(name)?;
        let bytes = showcase_module(name)?;
        let theirs = render_tracker(&bytes, COMPARE_RATE)?;
        let measured = compare_renders(&engine_render(&module, COMPARE_RATE_F64)?, &theirs);
        let rate_usize =
            usize::try_from(COMPARE_RATE).map_err(|_| String::from("rate fits usize"))?;
        assert!(
            measured.frames.ours.abs_diff(measured.frames.libopenmpt) < rate_usize,
            "{name}: frames ours={} libopenmpt={}",
            measured.frames.ours,
            measured.frames.libopenmpt
        );
        let issues = shortfalls(measured);
        assert!(issues.is_empty(), "{name}: shortfalls {issues:?}");
        if name == "showcase-mono.s3m" {
            assert_eq!(module.rules().tick_frames, TickFrames::Truncated);
            let carried = with_module_parts(&module, |p| {
                p.rules.tick_frames = TickFrames::Carried;
            })?;
            let carried_issues = shortfalls(compare_renders(
                &engine_render(&carried, COMPARE_RATE_F64)?,
                &theirs,
            ));
            assert!(
                !carried_issues.is_empty(),
                "showcase-mono.s3m under carried tickFrames must diverge from libopenmpt"
            );
        }
        Ok(())
    }

    #[test]
    fn showcase_s3m_list_matches_both_songs() {
        assert_eq!(SHOWCASE_S3M, ["showcase-stereo.s3m", "showcase-mono.s3m"]);
    }

    #[test]
    fn showcase_stereo_s3m_plays_whole_song_as_libopenmpt() -> Result<(), String> {
        assert_showcase_s3m_matches_libopenmpt("showcase-stereo.s3m")
    }

    #[test]
    fn showcase_mono_s3m_plays_whole_song_as_libopenmpt_and_holds_tick_frames_rule()
    -> Result<(), String> {
        assert_showcase_s3m_matches_libopenmpt("showcase-mono.s3m")
    }
}
