use std::error::Error;
use std::num::{NonZeroU8, NonZeroU32};

use lighttracker_engine::{
    Amplification, CELL_BYTES, ChannelCount, EngineView, GlobalVolume, INTERPOLATION_DEFAULT,
    INTERPOLATION_MODES, Instrument, InstrumentParts, InterpolationMode, LoopSpan, MiddleCRate,
    Module, ModuleFormat, ModuleParts, NonEmptyVec, Parsed, Pattern, PatternRows, PlaybackMode,
    PlaybackRules, Sample, SampleLoop, SampleParts, SampleVolume, ScreamTrackerRuleOptions, Song,
    Tempo, Tuning, VibratoType,
};

type TestResult = Result<(), Box<dyn Error>>;

fn make_s3m_song(
    data: Vec<f32>,
    right_data: Option<Vec<f32>>,
    loop_: SampleLoop,
    c4_rate: f64,
    note: u8,
) -> Result<Song, Box<dyn Error>> {
    let sample = Sample::new(SampleParts {
        name: Box::from("interp"),
        data: data.into_boxed_slice(),
        right_data: right_data.map(Vec::into_boxed_slice),
        opl: None,
        loop_,
        volume: SampleVolume::new(64.0)?,
        panning: None,
        tuning: Tuning::MiddleC {
            rate: MiddleCRate::new(c4_rate)?,
        },
    })?;
    let inst = Instrument::new(InstrumentParts {
        name: Box::from("i"),
        samples: Box::from([sample]),
        keymap: [0_u8; 96],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    })?;
    let channels = ChannelCount::new(1)?;
    let rows = PatternRows::new(16)?;
    let mut cells = vec![0_u8; 16 * CELL_BYTES];
    if let Some(c0) = cells.get_mut(0..CELL_BYTES) {
        c0.copy_from_slice(&[note, 1, 0, 0, 0]);
    }
    let pat = Pattern::new(rows, channels, cells.into_boxed_slice())?;
    let module = Module::new(ModuleParts {
        format: ModuleFormat::S3m,
        rules: PlaybackRules::scream_tracker(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: true,
            swaps_sample: false,
        }),
        title: Box::from("interp-test"),
        tracker: Box::from("Scream Tracker 3.20"),
        channels,
        channel_pans: None,
        orders: NonEmptyVec::from_head_and_tail(0, Vec::new()),
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: Box::from([pat]),
        instruments: Box::from([inst]),
        default_speed: NonZeroU8::new(6).ok_or("speed")?,
        default_tempo: Tempo::new(125.0)?,
        global_volume: GlobalVolume::new(64)?,
        amplification: Amplification::new(1.0)?,
    })?;
    Ok(Song::from_parsed(Parsed::new(module, Box::new([]))))
}

#[test]
fn mode_constants_round_trips_and_engine_accessors() -> TestResult {
    assert_eq!(INTERPOLATION_DEFAULT, InterpolationMode::Linear);
    assert_eq!(
        INTERPOLATION_MODES,
        [
            InterpolationMode::None,
            InterpolationMode::Linear,
            InterpolationMode::Cubic,
        ]
    );
    assert_eq!(InterpolationMode::None.as_u8(), 0);
    assert_eq!(InterpolationMode::Linear.as_u8(), 1);
    assert_eq!(InterpolationMode::Cubic.as_u8(), 2);
    assert_eq!(InterpolationMode::from_u8(0), Some(InterpolationMode::None));
    assert_eq!(
        InterpolationMode::from_u8(1),
        Some(InterpolationMode::Linear)
    );
    assert_eq!(
        InterpolationMode::from_u8(2),
        Some(InterpolationMode::Cubic)
    );
    assert_eq!(InterpolationMode::from_u8(3), None);
    assert_eq!(InterpolationMode::None.name(), "none");
    assert_eq!(InterpolationMode::Linear.name(), "linear");
    assert_eq!(InterpolationMode::Cubic.name(), "cubic");

    let song = make_s3m_song(vec![0.25_f32; 32], None, SampleLoop::None, 8_000.0, 49)?;
    let mut eng = song.engine(16_000.0, PlaybackMode::Pass, None);
    assert_eq!(eng.interpolation(), InterpolationMode::Linear);
    eng.set_interpolation(InterpolationMode::Cubic);
    assert_eq!(eng.interpolation(), InterpolationMode::Cubic);
    eng.set_interpolation(InterpolationMode::None);
    assert_eq!(eng.interpolation(), InterpolationMode::None);
    Ok(())
}

#[test]
fn constant_and_straight_line_samples_preserve_exact_values_and_impulse_shows_cubic_lobes()
-> TestResult {
    let nz16 = NonZeroU32::new(16).ok_or("nz16")?;
    let const_song = make_s3m_song(
        vec![0.375_f32; 16],
        None,
        SampleLoop::Forward(LoopSpan::new(0, nz16)?),
        8_363.0,
        49,
    )?;
    let mut outputs = Vec::new();
    for mode in INTERPOLATION_MODES {
        let mut eng = const_song.engine(48_000.0, PlaybackMode::Pass, None);
        eng.set_interpolation(mode);
        let mut l = [0.0_f32; 256];
        let mut r = [0.0_f32; 256];
        eng.render(&mut l, &mut r, 256, 0)?;
        outputs.push((l, r));
    }
    let Some((l0, r0)) = outputs.first() else {
        return Err("missing outputs[0]".into());
    };
    assert!(l0.iter().any(|&v| v.abs() > 0.01));
    for (l, r) in outputs.iter().skip(1) {
        for (&a, &b) in l0.iter().zip(l.iter()) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
        for (&a, &b) in r0.iter().zip(r.iter()) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
    }

    let ramp: Vec<f32> = (0..128_i16)
        .map(|i| f32::from(i - 64) / 128.0_f32)
        .collect();
    let ramp_song = make_s3m_song(ramp, None, SampleLoop::None, 8_000.0, 49)?;
    let mut lin = ramp_song.engine(32_000.0, PlaybackMode::Pass, None);
    let mut cub = ramp_song.engine(32_000.0, PlaybackMode::Pass, None);
    lin.set_interpolation(InterpolationMode::Linear);
    cub.set_interpolation(InterpolationMode::Cubic);
    let mut ll = [0.0_f32; 200];
    let mut lr = [0.0_f32; 200];
    let mut cl = [0.0_f32; 200];
    let mut cr = [0.0_f32; 200];
    lin.render(&mut ll, &mut lr, 200, 0)?;
    cub.render(&mut cl, &mut cr, 200, 0)?;
    // Skip edge frames where clamped `idx - 1` introduces curvature.
    for idx in 8..180_usize {
        assert_eq!(
            ll.get(idx).copied().map(f32::to_bits),
            cl.get(idx).copied().map(f32::to_bits),
            "interior ramp left mismatch at frame {idx}"
        );
        assert_eq!(
            lr.get(idx).copied().map(f32::to_bits),
            cr.get(idx).copied().map(f32::to_bits),
            "interior ramp right mismatch at frame {idx}"
        );
    }

    let mut impulse = vec![0.0_f32; 32];
    if let Some(slot) = impulse.get_mut(8) {
        *slot = 1.0_f32;
    }
    let imp_song = make_s3m_song(impulse, None, SampleLoop::None, 8_363.0, 49)?;
    // C-4 at 8,363 Hz / 16,726 Hz gives exact step = 0.5.
    let mut imp_none = imp_song.engine(16_726.0, PlaybackMode::Pass, None);
    let mut imp_lin = imp_song.engine(16_726.0, PlaybackMode::Pass, None);
    let mut imp_cub = imp_song.engine(16_726.0, PlaybackMode::Pass, None);
    imp_none.set_interpolation(InterpolationMode::None);
    imp_lin.set_interpolation(InterpolationMode::Linear);
    imp_cub.set_interpolation(InterpolationMode::Cubic);
    let mut nl = [0.0_f32; 40];
    let mut nr = [0.0_f32; 40];
    let mut lnl = [0.0_f32; 40];
    let mut lnr = [0.0_f32; 40];
    let mut cbl = [0.0_f32; 40];
    let mut cbr = [0.0_f32; 40];
    imp_none.render(&mut nl, &mut nr, 40, 0)?;
    imp_lin.render(&mut lnl, &mut lnr, 40, 0)?;
    imp_cub.render(&mut cbl, &mut cbr, 40, 0)?;
    assert!(nl.iter().all(|&v| v >= 0.0));
    assert!(lnl.iter().all(|&v| v >= 0.0));
    assert!(
        cbl.iter().any(|&v| v < -0.001),
        "Cubic interpolation of a positive impulse must show negative Catmull-Rom side lobes"
    );
    Ok(())
}

#[test]
fn non_looping_short_sample_clamps_start_and_end_without_silence_dip() -> TestResult {
    // step ≈ 0.25 across 8 frames hits clamped edge stencils at base = 0, 6, 7.
    let cases = [
        ("mono-constant", vec![0.375_f32; 8], None),
        (
            "stereo-constant",
            vec![0.375_f32; 8],
            Some(vec![-0.25_f32; 8]),
        ),
    ];
    for (label, left_data, right_data) in cases {
        let song = make_s3m_song(left_data, right_data.clone(), SampleLoop::None, 8_000.0, 49)?;
        let mut rendered = Vec::new();
        for mode in INTERPOLATION_MODES {
            let mut eng = song.engine(32_000.0, PlaybackMode::Pass, None);
            eng.set_interpolation(mode);
            let mut l = [0.0_f32; 64];
            let mut r = [0.0_f32; 64];
            eng.render(&mut l, &mut r, 64, 0)?;
            rendered.push((mode, l, r));
        }
        let Some((_, ref_l, ref_r)) = rendered.first() else {
            return Err("missing reference mode output".into());
        };
        let sounding_l = ref_l.iter().filter(|&&v| v > 0.01).count();
        assert!(
            sounding_l >= 28,
            "{label}: premise requires >= 28 sounding frames traversing base = 0..=7, got {sounding_l}"
        );
        for idx in [1_usize, 25, 29, 31] {
            let v = ref_l.get(idx).copied().unwrap_or(0.0);
            assert!(
                v > 0.01,
                "{label}: premise requires sounding audio at frame {idx}, got {v}"
            );
        }
        if right_data.is_some() {
            // Frame 1 is inside the 363 us attack ramp (~-0.0042); frames 25..=31 are steady (~-0.025).
            let r1 = ref_r.get(1).copied().unwrap_or(0.0);
            assert!(
                r1 < -0.001,
                "{label}: premise requires negative right-channel audio at frame 1, got {r1}"
            );
            for idx in [25_usize, 29, 31] {
                let v = ref_r.get(idx).copied().unwrap_or(0.0);
                assert!(
                    v < -0.01,
                    "{label}: premise requires negative right-channel audio at frame {idx}, got {v}"
                );
            }
        }
        for idx in 48..64_usize {
            assert_eq!(
                ref_l.get(idx).copied().map(f32::to_bits),
                Some(0.0_f32.to_bits()),
                "{label}: expected silence after non-looping sample end at frame {idx}"
            );
            assert_eq!(
                ref_r.get(idx).copied().map(f32::to_bits),
                Some(0.0_f32.to_bits()),
                "{label}: expected right silence after non-looping sample end at frame {idx}"
            );
        }
        for (mode, l, r) in rendered.iter().skip(1) {
            for (idx, (&a, &b)) in ref_l.iter().zip(l.iter()).enumerate() {
                assert_eq!(
                    a.to_bits(),
                    b.to_bits(),
                    "{label}: {mode:?} left mismatch against None at frame {idx}"
                );
            }
            for (idx, (&a, &b)) in ref_r.iter().zip(r.iter()).enumerate() {
                assert_eq!(
                    a.to_bits(),
                    b.to_bits(),
                    "{label}: {mode:?} right mismatch against None at frame {idx}"
                );
            }
        }
    }

    // Distinct plateaus distinguish edge clamping from wrap-around and zero-fill.
    let plateau_song = make_s3m_song(
        vec![0.125_f32, 0.125, 0.125, 0.125, 0.5, 0.5, 0.5, 0.5],
        None,
        SampleLoop::None,
        8_000.0,
        49,
    )?;
    let mut plateau_out = Vec::new();
    for mode in INTERPOLATION_MODES {
        let mut eng = plateau_song.engine(32_000.0, PlaybackMode::Pass, None);
        eng.set_interpolation(mode);
        let mut l = [0.0_f32; 64];
        let mut r = [0.0_f32; 64];
        eng.render(&mut l, &mut r, 64, 0)?;
        plateau_out.push((mode, l, r));
    }
    let Some((_, pl_ref_l, pl_ref_r)) = plateau_out.first() else {
        return Err("missing plateau reference output".into());
    };
    for idx in [1_usize, 2, 3, 25, 26, 27, 29, 30, 31] {
        let v = pl_ref_l.get(idx).copied().unwrap_or(0.0);
        assert!(
            v > 0.005,
            "plateau premise requires sounding audio at frame {idx}, got {v}"
        );
    }
    for (mode, l, r) in plateau_out.iter().skip(1) {
        for idx in (0..4_usize).chain(24..32_usize).chain(48..64_usize) {
            assert_eq!(
                pl_ref_l.get(idx).copied().map(f32::to_bits),
                l.get(idx).copied().map(f32::to_bits),
                "plateau {mode:?} left mismatch at edge frame {idx}"
            );
            assert_eq!(
                pl_ref_r.get(idx).copied().map(f32::to_bits),
                r.get(idx).copied().map(f32::to_bits),
                "plateau {mode:?} right mismatch at edge frame {idx}"
            );
        }
    }
    Ok(())
}

#[test]
fn all_modes_preserve_render_cut_invariance_seek_invariance_and_mid_song_switches() -> TestResult {
    let left_wave: Vec<f32> = (0..32_u32)
        .map(|i| {
            let x = f64::from(i) / 32.0 * core::f64::consts::TAU;
            #[expect(clippy::as_conversions, reason = "test waveform literal")]
            let v = (x.sin() * 0.8 + (x * 2.0).cos() * 0.15) as f32;
            v
        })
        .collect();
    let right_wave: Vec<f32> = (0..32_u32)
        .map(|i| {
            let x = f64::from(i) / 32.0 * core::f64::consts::TAU;
            #[expect(clippy::as_conversions, reason = "test waveform literal")]
            let v = (x.cos() * 0.7 - (x * 3.0).sin() * 0.2) as f32;
            v
        })
        .collect();
    let nz12 = NonZeroU32::new(12).ok_or("nz12")?;
    let song = make_s3m_song(
        left_wave,
        Some(right_wave),
        SampleLoop::PingPong(LoopSpan::new(4, nz12)?),
        8_363.0,
        49,
    )?;
    let pass = song.measure_pass(8_000.0);

    for mode in INTERPOLATION_MODES {
        let mut ref_eng = song.engine(8_000.0, PlaybackMode::Pass, Some(&pass));
        let mut cut_eng = song.engine(8_000.0, PlaybackMode::Pass, Some(&pass));
        ref_eng.set_interpolation(mode);
        cut_eng.set_interpolation(mode);

        let total = 2_000_usize;
        let mut ref_l = vec![0.0_f32; total];
        let mut ref_r = vec![0.0_f32; total];
        for frame in 0..total {
            ref_eng.render(&mut ref_l, &mut ref_r, 1, frame)?;
        }
        let mut cut_l = vec![0.0_f32; total];
        let mut cut_r = vec![0.0_f32; total];
        let cuts = [1_usize, 3, 7, 19, 64, 159, 160, 161, 311, 512, 603];
        let mut cur = 0_usize;
        for &n in &cuts {
            cut_eng.render(&mut cut_l, &mut cut_r, n, cur)?;
            cur += n;
        }
        assert_eq!(cur, total);
        for (idx, (&a, &b)) in ref_l.iter().zip(cut_l.iter()).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "{mode:?} left cut at {idx}");
        }
        for (idx, (&a, &b)) in ref_r.iter().zip(cut_r.iter()).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "{mode:?} right cut at {idx}");
        }

        let mut with_pass = song.engine(8_000.0, PlaybackMode::Pass, Some(&pass));
        let mut no_pass = song.engine(8_000.0, PlaybackMode::Pass, None);
        with_pass.set_interpolation(mode);
        no_pass.set_interpolation(mode);
        with_pass.seek_frame(3_500.0);
        no_pass.seek_frame(3_500.0);
        assert_eq!(with_pass.interpolation(), mode);
        assert_eq!(no_pass.interpolation(), mode);
        let mut vw = EngineView::empty(song.module().channels());
        let mut vn = EngineView::empty(song.module().channels());
        with_pass.view_into(&mut vw);
        no_pass.view_into(&mut vn);
        assert_eq!((vw.order, vw.row, vw.tick), (vn.order, vn.row, vn.tick));
        let mut wl = [0.0_f32; 256];
        let mut wr = [0.0_f32; 256];
        let mut nl = [0.0_f32; 256];
        let mut nr = [0.0_f32; 256];
        with_pass.render(&mut wl, &mut wr, 256, 0)?;
        no_pass.render(&mut nl, &mut nr, 256, 0)?;
        for (&a, &b) in wl.iter().zip(nl.iter()) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
        for (&a, &b) in wr.iter().zip(nr.iter()) {
            assert_eq!(a.to_bits(), b.to_bits());
        }

        with_pass.seek(0, 4);
        assert_eq!(with_pass.interpolation(), mode);

        let k = 417_usize;
        let m = 583_usize;
        let mut sw = song.engine(8_000.0, PlaybackMode::Pass, None);
        let mut co = song.engine(8_000.0, PlaybackMode::Pass, None);
        co.set_interpolation(mode);
        let mut sl = vec![0.0_f32; k + m];
        let mut sr = vec![0.0_f32; k + m];
        sw.render(&mut sl, &mut sr, k, 0)?;
        sw.set_interpolation(mode);
        sw.render(&mut sl, &mut sr, m, k)?;
        let mut col = vec![0.0_f32; k + m];
        let mut cor = vec![0.0_f32; k + m];
        co.render(&mut col, &mut cor, k + m, 0)?;
        for idx in k..(k + m) {
            assert_eq!(
                sl.get(idx).copied().map(f32::to_bits),
                col.get(idx).copied().map(f32::to_bits),
                "{mode:?} mid-song left at {idx}"
            );
            assert_eq!(
                sr.get(idx).copied().map(f32::to_bits),
                cor.get(idx).copied().map(f32::to_bits),
                "{mode:?} mid-song right at {idx}"
            );
        }
    }

    for loop_len in [1_u32, 2] {
        let nz = NonZeroU32::new(loop_len).ok_or("nz")?;
        for loop_ in [
            SampleLoop::Forward(LoopSpan::new(0, nz)?),
            SampleLoop::PingPong(LoopSpan::new(0, nz)?),
        ] {
            let short_song =
                make_s3m_song(vec![0.4_f32, -0.4, 0.2, -0.2], None, loop_, 48_000.0, 61)?;
            for mode in INTERPOLATION_MODES {
                let mut eng = short_song.engine(8_000.0, PlaybackMode::Pass, None);
                eng.set_interpolation(mode);
                let mut l = [0.0_f32; 256];
                let mut r = [0.0_f32; 256];
                eng.render(&mut l, &mut r, 256, 0)?;
                assert!(l.iter().all(|v| v.is_finite()));
                assert!(r.iter().all(|v| v.is_finite()));
            }
        }
    }

    let nz2 = NonZeroU32::new(2).ok_or("nz2")?;
    let pp2 = SampleLoop::PingPong(LoopSpan::new(0, nz2)?);
    let pp_song = make_s3m_song(vec![0.4_f32, -0.4, 0.2, -0.2], None, pp2, 48_000.0, 61)?;
    let const_pos = make_s3m_song(vec![0.4_f32; 4], None, pp2, 48_000.0, 61)?;
    let const_neg = make_s3m_song(vec![-0.4_f32; 4], None, pp2, 48_000.0, 61)?;

    let mut pp_none = pp_song.engine(8_000.0, PlaybackMode::Pass, None);
    let mut pp_cubic = pp_song.engine(8_000.0, PlaybackMode::Pass, None);
    let mut ref_pos = const_pos.engine(8_000.0, PlaybackMode::Pass, None);
    let mut ref_neg = const_neg.engine(8_000.0, PlaybackMode::Pass, None);
    pp_none.set_interpolation(InterpolationMode::None);
    pp_cubic.set_interpolation(InterpolationMode::Cubic);
    ref_pos.set_interpolation(InterpolationMode::None);
    ref_neg.set_interpolation(InterpolationMode::None);

    let (mut nl, mut nr) = ([0.0_f32; 256], [0.0_f32; 256]);
    let (mut cl, mut cr) = ([0.0_f32; 256], [0.0_f32; 256]);
    let (mut pl, mut pr) = ([0.0_f32; 256], [0.0_f32; 256]);
    let (mut ml, mut mr) = ([0.0_f32; 256], [0.0_f32; 256]);
    pp_none.render(&mut nl, &mut nr, 256, 0)?;
    pp_cubic.render(&mut cl, &mut cr, 256, 0)?;
    ref_pos.render(&mut pl, &mut pr, 256, 0)?;
    ref_neg.render(&mut ml, &mut mr, 256, 0)?;

    // S3M note 61 (C-5) at c4_rate = 48_000 Hz yields period = floor(8363 * 1712 / 96000) = 149.
    let step = ((8_363.0_f64 * 1_712.0) / 149.0) / 8_000.0;
    let gain_l = 0.4_f64 * (1.0 - 64.0 / 255.0);
    let gain_r = 0.4_f64 * (64.0 / 255.0);
    let mut pos = 0.0_f64;
    let mut forward = true;
    let mut neg_frames = 0_usize;
    let mut steady_neg_frames = 0_usize;
    for f in 0..256_usize {
        if pos < 0.0 {
            assert!(!forward, "negative position arises on backward bounce");
            neg_frames += 1;
            // Floored base = -1 wraps under PingPong(0, 2) Backward to index 1 (-0.4).
            assert_eq!(
                nl.get(f).copied().map(f32::to_bits),
                ml.get(f).copied().map(f32::to_bits),
                "None left mismatch at negative ping-pong frame {f} (pos={pos})"
            );
            assert_eq!(
                nr.get(f).copied().map(f32::to_bits),
                mr.get(f).copied().map(f32::to_bits),
                "None right mismatch at negative ping-pong frame {f} (pos={pos})"
            );
            if (4..160).contains(&f) {
                steady_neg_frames += 1;
                // Cubic stencil at base = -1 is [0, 1, 1, 0] = [0.4, -0.4, -0.4, 0.4], frac = pos + 1.0.
                let frac = pos + 1.0;
                let s0 = f64::from(0.4_f32);
                let s1 = f64::from(-0.4_f32);
                let cubic_val = s1 - 0.5 * frac * (1.0 - frac) * (2.0 * s0);
                let got_cl = f64::from(cl.get(f).copied().unwrap_or(0.0));
                let got_cr = f64::from(cr.get(f).copied().unwrap_or(0.0));
                assert!(
                    (got_cl - (cubic_val * gain_l).tanh()).abs() <= 1e-6,
                    "Cubic left mismatch at negative frame {f} (pos={pos})"
                );
                assert!(
                    (got_cr - (cubic_val * gain_r).tanh()).abs() <= 1e-6,
                    "Cubic right mismatch at negative frame {f} (pos={pos})"
                );
                assert!(
                    got_cl < f64::from(ml.get(f).copied().unwrap_or(0.0)),
                    "Cubic overshoot at negative frame {f} must stay strictly below -0.4 plateau"
                );
            }
        } else {
            let (exp_l, exp_r) = if pos < 1.0 {
                (pl.get(f), pr.get(f))
            } else {
                (ml.get(f), mr.get(f))
            };
            assert_eq!(
                nl.get(f).copied().map(f32::to_bits),
                exp_l.copied().map(f32::to_bits),
                "None left mismatch at frame {f} (pos={pos})"
            );
            assert_eq!(
                nr.get(f).copied().map(f32::to_bits),
                exp_r.copied().map(f32::to_bits),
                "None right mismatch at frame {f} (pos={pos})"
            );
        }

        pos += if forward { step } else { -step };
        if forward {
            if pos >= 2.0 {
                pos = 1.0 - ((pos - 2.0) % 2.0);
                forward = false;
            }
        } else if pos < 0.0 {
            pos = (-pos) % 2.0;
            forward = true;
        }
    }
    assert!(
        neg_frames >= 50 && steady_neg_frames >= 30,
        "premise: 2-frame ping-pong loop must hit negative fractional coordinates (got {neg_frames}/{steady_neg_frames})"
    );

    Ok(())
}
