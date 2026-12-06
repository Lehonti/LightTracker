#![cfg(feature = "test-api")]

use std::error::Error;
use std::num::{NonZeroU8, NonZeroU32};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use lighttracker_engine::{
    Amplification, CELL_BYTES, CellField, Channel, ChannelCount, Direction, Effect, Engine,
    EngineView, GainRamp, GlobalVolume, Instrument, InstrumentParts, KEY_OFF_NOTE, LoopSpan,
    MIDDLE_C_RATE, MiddleCRate, MixObserver, Module, ModuleFormat, ModuleParts, NonEmptyVec,
    OplTables, Pattern, PatternRows, PlaybackMode, RenderError, Sample, SampleLoop, SampleParts,
    SampleVolume, ScreamTrackerRuleOptions, Tempo, Tuning, VibratoType, f64_to_f32, finish_frames,
    finish_frames_mono, mix, mix_mono, pow, release_opl_voice, scream_tracker_rules, skip_channels,
    skip_frames, tanh, trigger_opl_patch,
};

type TestResult = Result<(), Box<dyn Error>>;

fn chan_ref(channels: &[Channel], idx: usize) -> Result<&Channel, Box<dyn Error>> {
    channels.get(idx).ok_or_else(|| "missing channel".into())
}

fn chan_mut(channels: &mut [Channel], idx: usize) -> Result<&mut Channel, Box<dyn Error>> {
    channels
        .get_mut(idx)
        .ok_or_else(|| "missing channel".into())
}

fn sample_clone(module: &Module, idx: usize) -> Result<Sample, Box<dyn Error>> {
    let inst = module.instruments().first().ok_or("missing inst")?;
    Ok(inst.samples().get(idx).ok_or("missing sample")?.clone())
}

fn make_sample(
    name: &str,
    data: &[f32],
    right_data: Option<&[f32]>,
    loop_: SampleLoop,
    opl: Option<[u8; 11]>,
) -> Result<Sample, Box<dyn Error>> {
    let vol64 = SampleVolume::new(64.0)?;
    let c4_rate = MiddleCRate::new(f64::from(MIDDLE_C_RATE))?;
    Ok(Sample::new(SampleParts {
        name: Box::from(name),
        data: data.to_vec().into_boxed_slice(),
        right_data: right_data.map(|r| r.to_vec().into_boxed_slice()),
        opl,
        loop_,
        volume: vol64,
        panning: Some(128),
        tuning: Tuning::MiddleC { rate: c4_rate },
    })?)
}

fn make_module(samples: Vec<Sample>, whole_tick_ramp: bool) -> Result<Arc<Module>, Box<dyn Error>> {
    let chan_count = ChannelCount::new(4)?;
    let rows = PatternRows::new(4)?;
    let cells = vec![0_u8; 4 * 4 * 5].into_boxed_slice();
    let pattern = Pattern::new(rows, chan_count, cells)?;
    let inst = Instrument::new(InstrumentParts {
        name: Box::from("inst"),
        samples: samples.into_boxed_slice(),
        keymap: [0_u8; 96],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    })?;
    let mut rules = scream_tracker_rules(ScreamTrackerRuleOptions {
        mod_range_limits: false,
        fast_slides: false,
        shared_memory: true,
        swaps_sample: false,
    });
    rules.gain_ramp = if whole_tick_ramp {
        GainRamp::WholeTick
    } else {
        GainRamp::ByChange
    };
    let speed = NonZeroU8::new(2).ok_or("speed")?;
    let tempo = Tempo::new(125.0)?;
    let gv = GlobalVolume::new(64)?;
    let amp = Amplification::new(1.0)?;
    Ok(Arc::new(Module::new(ModuleParts {
        format: ModuleFormat::S3m,
        rules,
        title: Box::from("mixer-test"),
        tracker: Box::from("test"),
        channels: chan_count,
        channel_pans: None,
        orders: NonEmptyVec::from_head_and_tail(0, Vec::new()),
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: Box::from([pattern]),
        instruments: Box::from([inst]),
        default_speed: speed,
        default_tempo: tempo,
        global_volume: gv,
        amplification: amp,
    })?))
}

#[test]
fn stereo_separation_anchors_bypass_at_100_and_mono_double_tanh_hold() {
    // Precomputed binary64 mid/side + tanh anchors rounded once to f32.
    let anchors: [(f64, f32, f32); 5] = [
        (0.0, 0.124_353_f32, 0.124_353_f32),
        (50.0, 0.302_709_73_f32, -0.062_418_748_f32),
        (100.0, 0.462_117_17_f32, -0.244_918_66_f32),
        (150.0, 0.596_373_56_f32, -0.411_570_04_f32),
        (200.0, 0.703_905_6_f32, -0.554_599_7_f32),
    ];
    for (sep, exp_l, exp_r) in anchors {
        let mut l = [0.5_f32];
        let mut r = [-0.25_f32];
        finish_frames(&mut l, &mut r, 0, 1, sep);
        let [lv] = l;
        let [rv] = r;
        assert_eq!(lv.to_bits(), exp_l.to_bits(), "left@{sep}");
        assert_eq!(rv.to_bits(), exp_r.to_bits(), "right@{sep}");
    }

    let tiny_r = f64_to_f32(pow(2.0, -35.0) * 1.2345678);
    let expected_tiny_r_100 = 3.593_065e-11_f32;
    let mid = (1.5 + f64::from(tiny_r)) / 2.0;
    let side = (1.5 - f64::from(tiny_r)) / 2.0;
    assert_eq!(
        (mid - side).to_bits(),
        3.593_059_183_515_379e-11_f64.to_bits()
    );
    assert_ne!(
        (mid - side).to_bits(),
        f64::from(expected_tiny_r_100).to_bits()
    );
    let mut bypass_l = [9.0_f32, 1.5_f32, 9.0_f32];
    let mut bypass_r = [-9.0_f32, tiny_r, -9.0_f32];
    finish_frames(&mut bypass_l, &mut bypass_r, 1, 1, 100.0);
    let [bl0, bl1, _bl2] = bypass_l;
    let [_br0, br1, br2] = bypass_r;
    assert_eq!(bl1.to_bits(), 0.905_148_27_f32.to_bits());
    assert_eq!(br1.to_bits(), expected_tiny_r_100.to_bits());
    assert_eq!(bl0.to_bits(), 9.0_f32.to_bits());
    assert_eq!(br2.to_bits(), (-9.0_f32).to_bits());

    let mut near_l = [1.5_f32];
    let mut near_r = [tiny_r];
    finish_frames(&mut near_l, &mut near_r, 0, 1, 100.0 + 1e-9);
    let [nr0] = near_r;
    assert_ne!(nr0.to_bits(), expected_tiny_r_100.to_bits());

    let single_tanh_neg_075 = -0.635_148_94_f32;
    let double_tanh_neg_075 = -0.561_587_45_f32;
    assert_ne!(double_tanh_neg_075.to_bits(), single_tanh_neg_075.to_bits());
    for sep in [0.0, 33.5, 50.0, 100.0, 150.0, 200.0] {
        let mut mono = [1.25_f32, -0.75, 0.0, -0.0, 2.5];
        finish_frames_mono(&mut mono, 1, 3, sep);
        let [m0, m1, m2, m3, m4] = mono;
        assert_eq!(m0.to_bits(), 1.25_f32.to_bits());
        assert_eq!(m1.to_bits(), double_tanh_neg_075.to_bits());
        assert_eq!(m2.to_bits(), 0.0_f32.to_bits());
        assert_eq!(m3.to_bits(), (-0.0_f32).to_bits());
        assert_eq!(m4.to_bits(), 2.5_f32.to_bits());
    }
}

#[test]
fn mixer_edge_cases_nan_termination_negative_whole_backward_forward_wrap_and_gain_snaps_hold()
-> TestResult {
    let nz4 = NonZeroU32::new(4).ok_or("nz4")?;
    let nz2 = NonZeroU32::new(2).ok_or("nz2")?;
    let s_none = make_sample(
        "none",
        &[0.5, -0.25, 0.75, -0.5],
        None,
        SampleLoop::None,
        None,
    )?;
    let s_fwd = make_sample(
        "fwd",
        &[0.1, 0.4, -0.6, 0.8, -0.2, 0.3],
        Some(&[-0.1, -0.4, 0.6, -0.8, 0.2, -0.3]),
        SampleLoop::Forward(LoopSpan::new(1, nz4)?),
        None,
    )?;
    let s_pp = make_sample(
        "pp",
        &[0.2, -0.5, 0.9, -0.4],
        None,
        SampleLoop::PingPong(LoopSpan::new(1, nz2)?),
        None,
    )?;
    let s_opl = make_sample(
        "opl",
        &[],
        None,
        SampleLoop::None,
        Some([
            0x21, 0x21, 0x00, 0x00, 0xff, 0xff, 0x0f, 0x0f, 0x00, 0x00, 0x0e,
        ]),
    )?;
    let module = make_module(vec![s_none, s_fwd, s_pp, s_opl], true)?;
    let tables = Arc::new(OplTables::new());
    let mut eng = Engine::from_parts(
        Arc::clone(&module),
        Arc::clone(&tables),
        48_000.0,
        PlaybackMode::Pass,
        None,
    );

    {
        let st = eng.state_mut();
        {
            let ch0 = chan_mut(&mut st.channels, 0)?;
            ch0.sample_instrument = NonZeroU8::new(1);
            ch0.sample_index = Some(0);
            ch0.active = true;
            ch0.position = f64::NAN;
            ch0.step = 0.5;
            ch0.gain_left = 0.1;
            ch0.gain_right = 0.2;
            ch0.gain_target_left = 0.75;
            ch0.gain_target_right = 0.625;
            ch0.ramp_frames = 5;
        }
        {
            let ch1 = chan_mut(&mut st.channels, 1)?;
            ch1.active = false;
            ch1.gain_left = 0.05;
            ch1.gain_right = 0.05;
            ch1.gain_target_left = 0.5;
            ch1.gain_target_right = 0.25;
            ch1.ramp_frames = 9;
        }

        let mut l = [0.0_f32; 4];
        let mut r = [0.0_f32; 4];
        mix(st, &mut l, &mut r, 0, 4);
        let ch0 = chan_ref(&st.channels, 0)?;
        assert!(!ch0.active, "NaN position stops LoopKind::None channel");
        assert_eq!(ch0.gain_left.to_bits(), 0.75_f64.to_bits());
        assert_eq!(ch0.gain_right.to_bits(), 0.625_f64.to_bits());
        assert_eq!(ch0.ramp_frames, 0);

        let ch1 = chan_ref(&st.channels, 1)?;
        assert_eq!(ch1.gain_left.to_bits(), 0.5_f64.to_bits());
        assert_eq!(ch1.gain_right.to_bits(), 0.25_f64.to_bits());
        assert_eq!(ch1.ramp_frames, 0);

        let sample0 = sample_clone(&module, 0)?;
        let ch0_mut = chan_mut(&mut st.channels, 0)?;
        ch0_mut.active = true;
        ch0_mut.position = f64::NAN;
        skip_frames(ch0_mut, &sample0, 4);
        assert!(
            !ch0_mut.active,
            "NaN position stops SampleLoop::None in skip_frames"
        );
    }

    // -0.5 -> whole = 0, frac = -0.5.
    {
        let st = eng.state_mut();
        for ch in &mut st.channels {
            ch.active = false;
        }
        {
            let ch0 = chan_mut(&mut st.channels, 0)?;
            ch0.sample_instrument = NonZeroU8::new(1);
            ch0.sample_index = Some(0);
            ch0.active = true;
            ch0.position = -0.5;
            ch0.direction = Direction::Forward;
            ch0.step = 1.0;
            ch0.gain_left = 1.0;
            ch0.gain_right = 1.0;
            ch0.gain_step_left = 0.0;
            ch0.gain_step_right = 0.0;
            ch0.gain_target_left = 1.0;
            ch0.gain_target_right = 1.0;
            ch0.ramp_frames = 0;
        }
        let mut l = [0.0_f32; 1];
        let mut r = [0.0_f32; 1];
        mix(st, &mut l, &mut r, 0, 1);
        let [l0] = l;
        assert_eq!(l0.to_bits(), f64_to_f32(tanh(0.875)).to_bits());
    }

    {
        let st = eng.state_mut();
        for ch in &mut st.channels {
            ch.active = false;
        }
        {
            let ch0 = chan_mut(&mut st.channels, 0)?;
            ch0.sample_instrument = NonZeroU8::new(1);
            ch0.sample_index = Some(1);
            ch0.active = true;
            ch0.position = 1.0;
            ch0.direction = Direction::Backward;
            ch0.step = 4.0;
            ch0.gain_left = 0.5;
            ch0.gain_right = 0.5;
            ch0.gain_step_left = 0.0;
            ch0.gain_step_right = 0.0;
        }
        let mut l = [0.0_f32; 1];
        let mut r = [0.0_f32; 1];
        mix(st, &mut l, &mut r, 0, 1);
        assert_eq!(
            chan_ref(&st.channels, 0)?.position.to_bits(),
            1.0_f64.to_bits()
        );

        let sample_fwd = sample_clone(&module, 1)?;
        let ch0 = chan_mut(&mut st.channels, 0)?;
        ch0.position = 1.0;
        ch0.direction = Direction::Backward;
        ch0.step = 1.0;
        skip_frames(ch0, &sample_fwd, 4);
        assert_eq!(ch0.position.to_bits(), 1.0_f64.to_bits());
    }

    {
        let st = eng.state_mut();
        {
            let ch0 = chan_mut(&mut st.channels, 0)?;
            ch0.sample_instrument = NonZeroU8::new(1);
            ch0.sample_index = Some(1);
            ch0.active = true;
            ch0.position = 1.5;
            ch0.direction = Direction::Forward;
            ch0.step = 0.75;
        }
        {
            let ch1 = chan_mut(&mut st.channels, 1)?;
            ch1.sample_instrument = NonZeroU8::new(1);
            ch1.sample_index = Some(2);
            ch1.active = true;
            ch1.position = 1.25;
            ch1.direction = Direction::Forward;
            ch1.step = 0.5;
        }
        {
            let ch2 = chan_mut(&mut st.channels, 2)?;
            ch2.sample_instrument = NonZeroU8::new(1);
            ch2.sample_index = Some(2);
            ch2.active = true;
            ch2.position = 1.25;
            ch2.direction = Direction::Forward;
            ch2.step = 1.25;
        }
        {
            let ch3 = chan_mut(&mut st.channels, 3)?;
            ch3.sample_instrument = NonZeroU8::new(1);
            ch3.sample_index = Some(3);
            ch3.active = true;
            ch3.opl_freq_hz = 440.0;
            ch3.opl_volume = 64.0;
            ch3.step = 1.0;
            let patch = [
                0x21, 0x21, 0x00, 0x00, 0xff, 0xff, 0x0f, 0x0f, 0x00, 0x00, 0x0e,
            ];
            trigger_opl_patch(&mut ch3.opl, &patch);
        }

        let mut ch0_mix = chan_ref(&st.channels, 0)?.clone();
        let mut ch1_mix = chan_ref(&st.channels, 1)?.clone();
        skip_channels(st, 7);
        assert_eq!(st.skip_way_counts.opl, 1);
        assert_eq!(st.skip_way_counts.mixer_ping_pong, 1);
        assert_eq!(st.skip_way_counts.closed_form, 2);

        let mut single_eng = Engine::from_parts(
            Arc::clone(&module),
            Arc::clone(&tables),
            48_000.0,
            PlaybackMode::Pass,
            None,
        );
        for ch in &mut single_eng.state_mut().channels {
            ch.active = false;
        }
        ch0_mix.gain_target_left = 0.25;
        ch0_mix.gain_target_right = 0.25;
        ch1_mix.gain_target_left = 0.25;
        ch1_mix.gain_target_right = 0.25;
        *chan_mut(&mut single_eng.state_mut().channels, 0)? = ch0_mix;
        *chan_mut(&mut single_eng.state_mut().channels, 1)? = ch1_mix;
        let mut scratch = [0.0_f32; 7];
        mix_mono(single_eng.state_mut(), &mut scratch, 0, 7);

        let skipped0 = chan_ref(&st.channels, 0)?;
        let mixed0 = chan_ref(&single_eng.state().channels, 0)?;
        assert_eq!(skipped0.direction, mixed0.direction);
        assert!((skipped0.position - mixed0.position).abs() < 1e-12);

        let skipped1 = chan_ref(&st.channels, 1)?;
        let mixed1 = chan_ref(&single_eng.state().channels, 1)?;
        assert_eq!(skipped1.direction, mixed1.direction);
        assert!((skipped1.position - mixed1.position).abs() < 1e-12);
    }

    // Bounds check precedes frames == 0 and safe_rate == 0 guards.
    {
        let mut zero_rate = Engine::new(Arc::clone(&module), 0.0, PlaybackMode::Pass, None);
        let mut l = [5.0_f32; 4];
        let mut r = [5.0_f32; 3];
        assert_eq!(
            zero_rate.render(&mut l, &mut r, 2, 2),
            Err(RenderError::StereoSliceOutOfBounds {
                offset: 2,
                frames: 2,
                left_len: 4,
                right_len: 3,
            })
        );
        assert_eq!(
            zero_rate.render_mono(&mut r, 2, 2),
            Err(RenderError::MonoSliceOutOfBounds {
                offset: 2,
                frames: 2,
                len: 3,
            })
        );
        let mut r_ok = [5.0_f32; 4];
        zero_rate.render(&mut l, &mut r_ok, 2, 1)?;
        let [l0, l1, l2, l3] = l;
        assert_eq!(l0.to_bits(), 5.0_f32.to_bits());
        assert_eq!(l1.to_bits(), 0.0_f32.to_bits());
        assert_eq!(l2.to_bits(), 0.0_f32.to_bits());
        assert_eq!(l3.to_bits(), 5.0_f32.to_bits());
        let mut view = EngineView::empty(module.channels());
        zero_rate.view_into(&mut view);
        assert_eq!(view.frames, 0);

        let observed = Arc::new(AtomicUsize::new(0));
        let obs_clone = Arc::clone(&observed);
        eng.set_mix_observer(Some(MixObserver::new(move |_l, _r, _s, count| {
            let _ = obs_clone.fetch_add(count, Ordering::Relaxed);
        })));
        let mut out_l = [0.0_f32; 16];
        let mut out_r = [0.0_f32; 16];
        eng.render(&mut out_l, &mut out_r, 16, 0)?;
        assert_eq!(observed.load(Ordering::Relaxed), 16);

        let st = eng.state_mut();
        for ch in &mut st.channels {
            ch.active = false;
        }
        {
            let ch3 = chan_mut(&mut st.channels, 3)?;
            ch3.sample_instrument = NonZeroU8::new(1);
            ch3.sample_index = Some(3);
            ch3.active = true;
            ch3.opl_freq_hz = 440.0;
            ch3.opl_volume = 64.0;
            ch3.step = 1.0;
            ch3.gain_left = 0.1;
            ch3.gain_right = 0.2;
            ch3.gain_step_left = 0.0;
            ch3.gain_step_right = 0.0;
            ch3.gain_target_left = 0.875;
            ch3.gain_target_right = 0.625;
            ch3.ramp_frames = 40;
            let fast_patch = [
                0x01, 0x01, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x01,
            ];
            trigger_opl_patch(&mut ch3.opl, &fast_patch);
            release_opl_voice(&mut ch3.opl);
        }
        let mut opl_l = [0.0_f32; 512];
        let mut opl_r = [0.0_f32; 512];
        mix(st, &mut opl_l, &mut opl_r, 0, 512);
        let ch3 = chan_ref(&st.channels, 3)?;
        assert!(!ch3.active, "released fast OPL voice finishes mid-mix");
        assert_eq!(ch3.gain_left.to_bits(), 0.875_f64.to_bits());
        assert_eq!(ch3.gain_right.to_bits(), 0.625_f64.to_bits());
        assert_eq!(ch3.ramp_frames, 0);
    }

    {
        let chan_count = ChannelCount::new(2)?;
        let rows = PatternRows::new(1)?;
        let mut cells = vec![0_u8; 2 * CELL_BYTES];
        // Vol slide 0x08 leaves nonzero gain_step at song end.
        if let Some(c0) = cells.get_mut(0..CELL_BYTES) {
            if let Some(slot) = c0.get_mut(CellField::Note.offset()) {
                *slot = 49;
            }
            if let Some(slot) = c0.get_mut(CellField::Instrument.offset()) {
                *slot = 1;
            }
            if let Some(slot) = c0.get_mut(CellField::Effect.offset()) {
                *slot = Effect::VolumeSlideWithFine.as_u8();
            }
            if let Some(slot) = c0.get_mut(CellField::Parameter.offset()) {
                *slot = 0x08;
            }
        }
        if let Some(c1) = cells.get_mut(CELL_BYTES..2 * CELL_BYTES) {
            if let Some(slot) = c1.get_mut(CellField::Note.offset()) {
                *slot = 49;
            }
            if let Some(slot) = c1.get_mut(CellField::Instrument.offset()) {
                *slot = 2;
            }
            if let Some(slot) = c1.get_mut(CellField::Effect.offset()) {
                *slot = Effect::VolumeSlideWithFine.as_u8();
            }
            if let Some(slot) = c1.get_mut(CellField::Parameter.offset()) {
                *slot = 0x08;
            }
        }
        let pattern = Pattern::new(rows, chan_count, cells.into_boxed_slice())?;
        let pcm_loop = make_sample(
            "pcm",
            &[0.6, 0.6, 0.6, 0.6],
            None,
            SampleLoop::Forward(LoopSpan::new(0, nz4)?),
            None,
        )?;
        let opl_tone = make_sample(
            "opl",
            &[],
            None,
            SampleLoop::None,
            Some([
                0x21, 0x21, 0x00, 0x00, 0xf0, 0xf0, 0x0f, 0x0f, 0x00, 0x00, 0x0e,
            ]),
        )?;
        let inst_pcm = Instrument::new(InstrumentParts {
            name: Box::from("i1"),
            samples: Box::from([pcm_loop]),
            keymap: [0_u8; 96],
            volume_envelope: None,
            panning_envelope: None,
            vibrato_type: VibratoType::Sine,
            vibrato_sweep: 0,
            vibrato_depth: 0,
            vibrato_rate: 0,
            fadeout: 0,
        })?;
        let inst_opl = Instrument::new(InstrumentParts {
            name: Box::from("i2"),
            samples: Box::from([opl_tone]),
            keymap: [0_u8; 96],
            volume_envelope: None,
            panning_envelope: None,
            vibrato_type: VibratoType::Sine,
            vibrato_sweep: 0,
            vibrato_depth: 0,
            vibrato_rate: 0,
            fadeout: 0,
        })?;
        let mut wt_rules = scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: true,
            swaps_sample: false,
        });
        wt_rules.gain_ramp = GainRamp::WholeTick;
        let speed2 = NonZeroU8::new(2).ok_or("speed2")?;
        let tempo125 = Tempo::new(125.0)?;
        let gv64 = GlobalVolume::new(64)?;
        let amp1 = Amplification::new(1.0)?;
        let wt_mod = Arc::new(Module::new(ModuleParts {
            format: ModuleFormat::S3m,
            rules: wt_rules,
            title: Box::from("wt-end"),
            tracker: Box::from("test"),
            channels: chan_count,
            channel_pans: None,
            orders: NonEmptyVec::from_head_and_tail(0, Vec::new()),
            sequence_ends: Box::new([]),
            jump_targets: None,
            extra_orders: None,
            message: None,
            restart_order: 0,
            patterns: Box::from([pattern]),
            instruments: Box::from([inst_pcm, inst_opl]),
            default_speed: speed2,
            default_tempo: tempo125,
            global_volume: gv64,
            amplification: amp1,
        })?);

        // 8 kHz, 125 BPM -> 160 frames/tick; 2 ticks + 1 end frame = 321 frames.
        let mut wt_pcm = Engine::from_parts(
            Arc::clone(&wt_mod),
            Arc::clone(&tables),
            8_000.0,
            PlaybackMode::Pass,
            None,
        );
        wt_pcm.set_muted(1, true);
        let mut pcm_l = [0.0_f32; 330];
        let mut pcm_r = [0.0_f32; 330];
        wt_pcm.render(&mut pcm_l, &mut pcm_r, 330, 0)?;
        assert!(wt_pcm.ended());
        assert_eq!(chan_ref(&wt_pcm.state().channels, 0)?.ramp_frames, -1);

        let mut wt_opl = Engine::from_parts(
            Arc::clone(&wt_mod),
            Arc::clone(&tables),
            8_000.0,
            PlaybackMode::Pass,
            None,
        );
        wt_opl.set_muted(0, true);
        let mut opl_end_l = [0.0_f32; 330];
        let mut opl_end_r = [0.0_f32; 330];
        wt_opl.render(&mut opl_end_l, &mut opl_end_r, 330, 0)?;
        assert!(wt_opl.ended());
        assert_eq!(chan_ref(&wt_opl.state().channels, 1)?.ramp_frames, -1);
    }

    Ok(())
}

fn next_u64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[test]
fn render_cut_invariance_property_across_gain_ramps_separations_and_mid_tick_stops() -> TestResult {
    let nz6 = NonZeroU32::new(6).ok_or("nz6")?;
    let nz3 = NonZeroU32::new(3).ok_or("nz3")?;
    let s_short = make_sample(
        "short",
        &[0.8, -0.6, 0.5, -0.4, 0.7, -0.3, 0.6, -0.5, 0.4, -0.2],
        None,
        SampleLoop::None,
        None,
    )?;
    let s_stereo_fwd = make_sample(
        "stereo-fwd",
        &[0.2, 0.6, -0.5, 0.8, -0.7, 0.4, -0.3, 0.5],
        Some(&[-0.3, 0.4, -0.7, 0.2, 0.6, -0.8, 0.5, -0.2]),
        SampleLoop::Forward(LoopSpan::new(1, nz6)?),
        None,
    )?;
    let s_pp = make_sample(
        "pp",
        &[0.5, -0.9, 0.7, -0.4, 0.3],
        None,
        SampleLoop::PingPong(LoopSpan::new(1, nz3)?),
        None,
    )?;
    let s_opl = make_sample(
        "opl-fast",
        &[],
        None,
        SampleLoop::None,
        Some([
            0x21, 0x21, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x0e,
        ]),
    )?;

    let chan4 = ChannelCount::new(4)?;
    let rows4 = PatternRows::new(4)?;
    let mut raw_cells = vec![0_u8; 4 * 4 * CELL_BYTES];
    let set_cell = |buf: &mut [u8], row: usize, ch: usize, vals: [u8; CELL_BYTES]| {
        let base = (row * 4 + ch) * CELL_BYTES;
        if let Some(dst) = buf.get_mut(base..base + CELL_BYTES) {
            dst.copy_from_slice(&vals);
        }
    };
    set_cell(&mut raw_cells, 0, 0, [52, 1, 0, Effect::SetPan.as_u8(), 32]);
    set_cell(
        &mut raw_cells,
        0,
        1,
        [49, 2, 0, Effect::VolSlide.as_u8(), 0x04],
    );
    set_cell(
        &mut raw_cells,
        0,
        2,
        [55, 3, 0, Effect::SetPan.as_u8(), 200],
    );
    set_cell(&mut raw_cells, 0, 3, [49, 4, 0, 0, 0]);
    set_cell(
        &mut raw_cells,
        1,
        1,
        [0, 0, 0, Effect::VolSlide.as_u8(), 0x30],
    );
    set_cell(&mut raw_cells, 1, 3, [KEY_OFF_NOTE, 0, 0, 0, 0]);
    set_cell(&mut raw_cells, 2, 0, [48, 1, 0, 0, 0]);
    set_cell(
        &mut raw_cells,
        2,
        2,
        [60, 3, 0, Effect::VolSlide.as_u8(), 0x06],
    );

    let pattern = Pattern::new(rows4, chan4, raw_cells.into_boxed_slice())?;
    let inst = Instrument::new(InstrumentParts {
        name: Box::from("cut-inst"),
        samples: vec![s_short, s_stereo_fwd, s_pp, s_opl].into_boxed_slice(),
        keymap: [0_u8; 96],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    })?;
    let mut instruments = Vec::with_capacity(4);
    for sample in inst.samples() {
        instruments.push(Instrument::new(InstrumentParts {
            name: Box::from("i"),
            samples: Box::from([sample.clone()]),
            keymap: [0_u8; 96],
            volume_envelope: None,
            panning_envelope: None,
            vibrato_type: VibratoType::Sine,
            vibrato_sweep: 0,
            vibrato_depth: 0,
            vibrato_rate: 0,
            fadeout: 0,
        })?);
    }

    let tables = Arc::new(OplTables::new());
    let total_frames = 1_400_usize;
    let separations: [f64; 6] = [0.0, 33.7, 50.0, 100.0, 142.25, 200.0];
    let cut_choices: [usize; 11] = [0, 1, 2, 3, 7, 19, 64, 159, 160, 161, 311];

    for (ramp_idx, gain_ramp) in [
        GainRamp::WholeTick,
        GainRamp::ByChange,
        GainRamp::QuickSlides,
    ]
    .into_iter()
    .enumerate()
    {
        let mut rules = scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: true,
            swaps_sample: false,
        });
        rules.gain_ramp = gain_ramp;
        let module = Arc::new(Module::new(ModuleParts {
            format: ModuleFormat::S3m,
            rules,
            title: Box::from("cut-prop"),
            tracker: Box::from("test"),
            channels: chan4,
            channel_pans: None,
            orders: NonEmptyVec::from_head_and_tail(0, Vec::new()),
            sequence_ends: Box::new([]),
            jump_targets: None,
            extra_orders: None,
            message: None,
            restart_order: 0,
            patterns: Box::from([pattern.clone()]),
            instruments: instruments.clone().into_boxed_slice(),
            default_speed: NonZeroU8::new(2).ok_or("speed")?,
            default_tempo: Tempo::new(125.0)?,
            global_volume: GlobalVolume::new(64)?,
            amplification: Amplification::new(1.0)?,
        })?);

        for seed_step in 0_u64..12 {
            let mut rng = 0x2026_1122_0000_0000_u64
                ^ ((u64::try_from(ramp_idx).unwrap_or(0) << 16) | seed_step);
            let sep_idx = usize::try_from(next_u64(&mut rng) % 6).unwrap_or(0);
            let sep = separations.get(sep_idx).copied().unwrap_or(100.0);

            let mut ref_stereo = Engine::from_parts(
                Arc::clone(&module),
                Arc::clone(&tables),
                8_000.0,
                PlaybackMode::Pass,
                None,
            );
            let mut ref_mono = Engine::from_parts(
                Arc::clone(&module),
                Arc::clone(&tables),
                8_000.0,
                PlaybackMode::Pass,
                None,
            );
            ref_stereo.set_stereo_separation(sep)?;
            ref_mono.set_stereo_separation(sep)?;

            let mut exp_l = vec![0.0_f32; total_frames];
            let mut exp_r = vec![0.0_f32; total_frames];
            let mut exp_m = vec![0.0_f32; total_frames];
            let mut exp_ramps: Vec<[i32; 4]> = Vec::with_capacity(total_frames + 1);
            let mut exp_views: Vec<EngineView> = Vec::with_capacity(total_frames + 1);
            let mut exp_sf: Vec<u64> = Vec::with_capacity(total_frames + 1);
            let mut exp_ended: Vec<bool> = Vec::with_capacity(total_frames + 1);

            let snapshot_ramps = |eng: &Engine| -> [i32; 4] {
                let chs = &eng.state().channels;
                [
                    chs.first().map_or(0, |c| c.ramp_frames),
                    chs.get(1).map_or(0, |c| c.ramp_frames),
                    chs.get(2).map_or(0, |c| c.ramp_frames),
                    chs.get(3).map_or(0, |c| c.ramp_frames),
                ]
            };

            let mut v0 = EngineView::empty(chan4);
            ref_stereo.view_into(&mut v0);
            exp_ramps.push(snapshot_ramps(&ref_stereo));
            exp_views.push(v0);
            exp_sf.push(ref_stereo.song_frame());
            exp_ended.push(ref_stereo.ended());

            for f in 0..total_frames {
                ref_stereo.render(&mut exp_l, &mut exp_r, 1, f)?;
                ref_mono.render_mono(&mut exp_m, 1, f)?;
                let mut vf = EngineView::empty(chan4);
                ref_stereo.view_into(&mut vf);
                exp_ramps.push(snapshot_ramps(&ref_stereo));
                exp_views.push(vf);
                exp_sf.push(ref_stereo.song_frame());
                exp_ended.push(ref_stereo.ended());
            }

            let mut cut_stereo = Engine::from_parts(
                Arc::clone(&module),
                Arc::clone(&tables),
                8_000.0,
                PlaybackMode::Pass,
                None,
            );
            let mut cut_mono = Engine::from_parts(
                Arc::clone(&module),
                Arc::clone(&tables),
                8_000.0,
                PlaybackMode::Pass,
                None,
            );
            cut_stereo.set_stereo_separation(sep)?;
            cut_mono.set_stereo_separation(sep)?;

            let mut cursor = 0_usize;
            let mut view_s = EngineView::empty(chan4);
            let mut view_m = EngineView::empty(chan4);
            while cursor < total_frames {
                let c_idx = usize::try_from(next_u64(&mut rng) % 11).unwrap_or(1);
                let raw_cut = cut_choices.get(c_idx).copied().unwrap_or(1);
                // Avoid infinite consecutive 0-frame cuts.
                let cut = if raw_cut == 0 && (next_u64(&mut rng) & 1) == 1 {
                    1
                } else {
                    raw_cut.min(total_frames - cursor)
                };
                let pad = usize::try_from(next_u64(&mut rng) % 6).unwrap_or(0);
                let sentinel = -42.25_f32;
                let buf_len = pad + cut + 3;
                let mut bl = vec![sentinel; buf_len];
                let mut br = vec![sentinel; buf_len];
                let mut bm = vec![sentinel; buf_len];

                cut_stereo.render(&mut bl, &mut br, cut, pad)?;
                cut_mono.render_mono(&mut bm, cut, pad)?;

                for i in 0..pad {
                    assert_eq!(
                        bl.get(i).copied().map(f32::to_bits),
                        Some(sentinel.to_bits())
                    );
                    assert_eq!(
                        br.get(i).copied().map(f32::to_bits),
                        Some(sentinel.to_bits())
                    );
                    assert_eq!(
                        bm.get(i).copied().map(f32::to_bits),
                        Some(sentinel.to_bits())
                    );
                }
                for i in (pad + cut)..buf_len {
                    assert_eq!(
                        bl.get(i).copied().map(f32::to_bits),
                        Some(sentinel.to_bits())
                    );
                    assert_eq!(
                        br.get(i).copied().map(f32::to_bits),
                        Some(sentinel.to_bits())
                    );
                    assert_eq!(
                        bm.get(i).copied().map(f32::to_bits),
                        Some(sentinel.to_bits())
                    );
                }
                for k in 0..cut {
                    assert_eq!(
                        bl.get(pad + k).copied().map(f32::to_bits),
                        exp_l.get(cursor + k).copied().map(f32::to_bits),
                        "stereo L mismatch ramp={gain_ramp:?} seed={seed_step} frame={}",
                        cursor + k
                    );
                    assert_eq!(
                        br.get(pad + k).copied().map(f32::to_bits),
                        exp_r.get(cursor + k).copied().map(f32::to_bits),
                        "stereo R mismatch ramp={gain_ramp:?} seed={seed_step} frame={}",
                        cursor + k
                    );
                    assert_eq!(
                        bm.get(pad + k).copied().map(f32::to_bits),
                        exp_m.get(cursor + k).copied().map(f32::to_bits),
                        "mono mismatch ramp={gain_ramp:?} seed={seed_step} frame={}",
                        cursor + k
                    );
                }

                cursor += cut;
                assert_eq!(
                    Some(snapshot_ramps(&cut_stereo)),
                    exp_ramps.get(cursor).copied(),
                    "stereo ramp_frames after cut at cursor={cursor} ramp={gain_ramp:?} seed={seed_step}"
                );
                assert_eq!(
                    Some(snapshot_ramps(&cut_mono)),
                    exp_ramps.get(cursor).copied(),
                    "mono ramp_frames after cut at cursor={cursor} ramp={gain_ramp:?} seed={seed_step}"
                );
                cut_stereo.view_into(&mut view_s);
                cut_mono.view_into(&mut view_m);
                assert_eq!(Some(view_s), exp_views.get(cursor).copied());
                assert_eq!(view_s, view_m);
                assert_eq!(Some(cut_stereo.song_frame()), exp_sf.get(cursor).copied());
                assert_eq!(Some(cut_stereo.ended()), exp_ended.get(cursor).copied());
            }
        }
    }

    Ok(())
}

fn stereo_law(mixed_left: f64, mixed_right: f64, percent: f64) -> (f32, f32) {
    if percent.to_bits() == 100.0_f64.to_bits() {
        return (f64_to_f32(tanh(mixed_left)), f64_to_f32(tanh(mixed_right)));
    }
    let scale = percent / 100.0;
    let mid = (mixed_left + mixed_right) / 2.0;
    let side = (mixed_left - mixed_right) / 2.0;
    (
        f64_to_f32(tanh(mid + side * scale)),
        f64_to_f32(tanh(mid - side * scale)),
    )
}

#[test]
fn seeded_mix_observer_walk_and_mono_intermediate_f32_rounding_hold() -> TestResult {
    // Sequential f32 adds of 2^-27 tie-to-even back to 0.125, whereas summing in f64 gives 0.125 + 2^-26.
    {
        let nz4 = NonZeroU32::new(4).ok_or("nz4")?;
        let ulp_half = 0.0625_f32 * f32::EPSILON; // 2^-27 (half ULP at 0.125)
        let s_const = make_sample(
            "one",
            &[1.0, 1.0, 1.0, 1.0],
            None,
            SampleLoop::Forward(LoopSpan::new(0, nz4)?),
            None,
        )?;
        let module = make_module(vec![s_const], false)?;
        let tables = Arc::new(OplTables::new());
        let mut eng = Engine::from_parts(
            Arc::clone(&module),
            Arc::clone(&tables),
            48_000.0,
            PlaybackMode::Pass,
            None,
        );
        {
            let st = eng.state_mut();
            for ch in &mut st.channels {
                ch.active = false;
            }
            {
                let ch0 = chan_mut(&mut st.channels, 0)?;
                ch0.sample_instrument = NonZeroU8::new(1);
                ch0.sample_index = Some(0);
                ch0.active = true;
                ch0.position = 0.0;
                ch0.step = 0.0;
                ch0.gain_left = 0.125;
                ch0.gain_right = 0.0;
                ch0.gain_step_left = 0.0;
                ch0.gain_step_right = 0.0;
                ch0.gain_target_left = 0.125;
                ch0.gain_target_right = 0.0;
                ch0.ramp_frames = 0;
            }
            {
                let ch1 = chan_mut(&mut st.channels, 1)?;
                ch1.sample_instrument = NonZeroU8::new(1);
                ch1.sample_index = Some(0);
                ch1.active = true;
                ch1.position = 0.0;
                ch1.step = 0.0;
                ch1.gain_left = f64::from(ulp_half);
                ch1.gain_right = f64::from(ulp_half);
                ch1.gain_step_left = 0.0;
                ch1.gain_step_right = 0.0;
                ch1.gain_target_left = f64::from(ulp_half);
                ch1.gain_target_right = f64::from(ulp_half);
                ch1.ramp_frames = 0;
            }

            let mut mono_buf = [0.0_f32];
            mix_mono(st, &mut mono_buf, 0, 1);
            let expected_two_stores = {
                let after_first = f64_to_f32(tanh(0.125));
                f64_to_f32(tanh(f64::from(after_first)))
            };
            let single_sum_wrong = {
                let wrong_mixed = f64_to_f32(0.125 + 2.0 * f64::from(ulp_half));
                let after_first = f64_to_f32(tanh(f64::from(wrong_mixed)));
                f64_to_f32(tanh(f64::from(after_first)))
            };
            assert_ne!(expected_two_stores.to_bits(), single_sum_wrong.to_bits());
            let [m0] = mono_buf;
            assert_eq!(m0.to_bits(), expected_two_stores.to_bits());
        }
    }

    let nz6 = NonZeroU32::new(6).ok_or("nz6")?;
    let nz4 = NonZeroU32::new(4).ok_or("nz4")?;
    let s_pcm = make_sample(
        "pcm",
        &[0.7, -0.5, 0.4, -0.8, 0.6, -0.3],
        None,
        SampleLoop::Forward(LoopSpan::new(0, nz6)?),
        None,
    )?;
    let s_stereo = make_sample(
        "st",
        &[0.4, 0.8, -0.6, 0.3],
        Some(&[-0.5, 0.2, 0.7, -0.4]),
        SampleLoop::PingPong(LoopSpan::new(0, nz4)?),
        None,
    )?;
    let s_opl = make_sample(
        "opl",
        &[],
        None,
        SampleLoop::None,
        Some([
            0x21, 0x21, 0x10, 0x00, 0xf3, 0xf3, 0x24, 0x24, 0x00, 0x00, 0x06,
        ]),
    )?;

    let chan3 = ChannelCount::new(3)?;
    let rows8 = PatternRows::new(8)?;
    let mut cells = vec![0_u8; 8 * 3 * CELL_BYTES];
    let put = |buf: &mut [u8], r: usize, c: usize, v: [u8; CELL_BYTES]| {
        let b = (r * 3 + c) * CELL_BYTES;
        if let Some(d) = buf.get_mut(b..b + CELL_BYTES) {
            d.copy_from_slice(&v);
        }
    };
    put(&mut cells, 0, 0, [49, 1, 0, Effect::SetPan.as_u8(), 40]);
    put(&mut cells, 0, 1, [52, 2, 0, Effect::SetPan.as_u8(), 210]);
    put(&mut cells, 0, 2, [56, 3, 0, Effect::VolSlide.as_u8(), 0x03]);
    put(&mut cells, 4, 0, [54, 1, 0, 0, 0]);
    put(&mut cells, 4, 1, [47, 2, 0, 0, 0]);
    let pat = Pattern::new(rows8, chan3, cells.into_boxed_slice())?;

    let mut insts = Vec::with_capacity(3);
    for smp in [s_pcm, s_stereo, s_opl] {
        insts.push(Instrument::new(InstrumentParts {
            name: Box::from("i"),
            samples: Box::from([smp]),
            keymap: [0_u8; 96],
            volume_envelope: None,
            panning_envelope: None,
            vibrato_type: VibratoType::Sine,
            vibrato_sweep: 0,
            vibrato_depth: 0,
            vibrato_rate: 0,
            fadeout: 0,
        })?);
    }
    let rules = scream_tracker_rules(ScreamTrackerRuleOptions {
        mod_range_limits: false,
        fast_slides: false,
        shared_memory: true,
        swaps_sample: false,
    });
    let song_mod = Arc::new(Module::new(ModuleParts {
        format: ModuleFormat::S3m,
        rules,
        title: Box::from("stereo-walk"),
        tracker: Box::from("test"),
        channels: chan3,
        channel_pans: None,
        orders: NonEmptyVec::from_head_and_tail(0, vec![0]),
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: Box::from([pat]),
        instruments: insts.into_boxed_slice(),
        default_speed: NonZeroU8::new(3).ok_or("speed")?,
        default_tempo: Tempo::new(125.0)?,
        global_volume: GlobalVolume::new(64)?,
        amplification: Amplification::new(1.0)?,
    })?);
    let song = lighttracker_engine::Song::from_module(Arc::clone(&song_mod));
    let pass = song.measure_pass(48_000.0);

    let settings: [f64; 12] = [
        -40.0,
        0.0,
        12.5,
        50.0,
        99.0,
        100.0,
        101.0,
        150.0,
        200.0,
        260.0,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    let mut rng = 20_261_118_u64;
    let mut compared = 0_usize;
    let mut compared_off_100 = 0_usize;

    for run in 0..24_usize {
        let mode = if (next_u64(&mut rng) & 1) == 0 {
            PlaybackMode::Pass
        } else {
            PlaybackMode::Loop
        };
        let attach = (next_u64(&mut rng) % 10) < 7;
        let mut engine = song.engine(48_000.0, mode, attach.then_some(&pass));
        let mut setting = 100.0_f64;

        let captured = Arc::new(std::sync::Mutex::new((
            Vec::<f64>::new(),
            Vec::<f64>::new(),
            0_usize,
        )));
        let cap_clone = Arc::clone(&captured);
        engine.set_mix_observer(Some(MixObserver::new(move |left, right, start, frames| {
            let mut guard = cap_clone
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let base = guard.2;
            for f in 0..frames {
                let dst = start.saturating_sub(base).saturating_add(f);
                let lv = left.get(start + f).copied().map_or(f64::NAN, f64::from);
                let rv = right.get(start + f).copied().map_or(f64::NAN, f64::from);
                if let Some(slot) = guard.0.get_mut(dst) {
                    *slot = lv;
                }
                if let Some(slot) = guard.1.get_mut(dst) {
                    *slot = rv;
                }
            }
        })));

        for step in 0..30_usize {
            let roll = next_u64(&mut rng) % 10;
            if roll < 4 {
                let frames = 1 + usize::try_from(next_u64(&mut rng) % 1_200).unwrap_or(1);
                let offset = usize::try_from(next_u64(&mut rng) % 128).unwrap_or(0);
                let mut left = vec![0.0_f32; offset + frames];
                let mut right = vec![0.0_f32; offset + frames];
                {
                    let mut guard = captured
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    guard.0.clear();
                    guard.0.resize(frames, f64::NAN);
                    guard.1.clear();
                    guard.1.resize(frames, f64::NAN);
                    guard.2 = offset;
                }
                engine.render(&mut left, &mut right, frames, offset)?;
                let guard = captured
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for f in 0..frames {
                    let ml = guard.0.get(f).copied().unwrap_or(f64::NAN);
                    let mr = guard.1.get(f).copied().unwrap_or(f64::NAN);
                    if engine.ended() && ml.is_nan() {
                        continue;
                    }
                    let (exp_l, exp_r) = stereo_law(ml, mr, setting);
                    let act_l = left.get(offset + f).copied().unwrap_or(f32::NAN);
                    let act_r = right.get(offset + f).copied().unwrap_or(f32::NAN);
                    assert_eq!(
                        act_l.to_bits(),
                        exp_l.to_bits(),
                        "run {run} step {step} frame {f} @{setting}% L"
                    );
                    assert_eq!(
                        act_r.to_bits(),
                        exp_r.to_bits(),
                        "run {run} step {step} frame {f} @{setting}% R"
                    );
                    compared += 1;
                    if setting.to_bits() != 100.0_f64.to_bits() {
                        compared_off_100 += 1;
                    }
                }
            } else if roll == 4 {
                let max_f = pass.frames().max(48_000) + 4_800;
                let target_u64 = next_u64(&mut rng) % max_f;
                let target = f64::from(u32::try_from(target_u64).unwrap_or(u32::MAX));
                engine.seek_frame(target);
            } else if roll == 5 {
                let ord = usize::try_from(next_u64(&mut rng) % 2).unwrap_or(0);
                let row = usize::try_from(next_u64(&mut rng) % 8).unwrap_or(0);
                engine.seek(ord, row);
            } else if roll == 6 {
                let ch = usize::try_from(next_u64(&mut rng) % 3).unwrap_or(0);
                engine.set_muted(ch, (next_u64(&mut rng) & 1) == 0);
            } else if roll == 7 {
                engine.set_mode(if (next_u64(&mut rng) & 1) == 0 {
                    PlaybackMode::Pass
                } else {
                    PlaybackMode::Loop
                });
            } else {
                let s_idx = usize::try_from(next_u64(&mut rng) % 12).unwrap_or(5);
                let val = settings.get(s_idx).copied().unwrap_or(100.0);
                engine.set_stereo_separation(val)?;
                setting = val.clamp(0.0, 200.0);
                assert_eq!(engine.stereo_separation().to_bits(), setting.to_bits());
            }
        }
    }
    assert!(
        compared > 0 && compared_off_100 > 0 && compared_off_100 < compared,
        "compared={compared}, off100={compared_off_100}"
    );

    Ok(())
}

#[test]
fn mono_forward_loop_stereo_mix_wraps_last_frame_to_loop_start() -> TestResult {
    let nz4 = NonZeroU32::new(4).ok_or("nz4")?;
    let tables = Arc::new(OplTables::new());
    let expected_vals: [f64; 4] = [
        -0.5 + (0.5 - (-0.5)) * 0.5, // pos = 2.5 -> idx 2..3 = 0.0
        0.5,                         // pos = 3.0 -> idx 3..0 (frac 0.0) = 0.5
        0.5 + (0.25 - 0.5) * 0.5,    // pos = 3.5 -> idx 3 wraps nxt to data[0] = 0.375
        0.25,                        // pos = 0.0 -> idx 0..1 (frac 0.0) = 0.25
    ];
    let exact: &[f32] = &[0.25, 0.75, -0.5, 0.5];
    let with_tail: &[f32] = &[0.25, 0.75, -0.5, 0.5, -0.75];

    for (label, pcm) in [("exact-loop", exact), ("trailing-tail", with_tail)] {
        let s_mono_fwd = make_sample(
            label,
            pcm,
            None,
            SampleLoop::Forward(LoopSpan::new(0, nz4)?),
            None,
        )?;
        let module = make_module(vec![s_mono_fwd], false)?;

        for ramp_frames in [0_i32, 4] {
            let mut eng = Engine::from_parts(
                Arc::clone(&module),
                Arc::clone(&tables),
                48_000.0,
                PlaybackMode::Pass,
                None,
            );
            let st = eng.state_mut();
            for ch in &mut st.channels {
                ch.active = false;
            }
            {
                let ch0 = chan_mut(&mut st.channels, 0)?;
                ch0.sample_instrument = NonZeroU8::new(1);
                ch0.sample_index = Some(0);
                ch0.active = true;
                ch0.position = 2.5;
                ch0.direction = Direction::Forward;
                ch0.step = 0.5;
                ch0.gain_left = 1.0;
                ch0.gain_right = 0.5;
                ch0.gain_step_left = 0.0;
                ch0.gain_step_right = 0.0;
                ch0.gain_target_left = 1.0;
                ch0.gain_target_right = 0.5;
                ch0.ramp_frames = ramp_frames;
            }
            let mut l = [0.0_f32; 4];
            let mut r = [0.0_f32; 4];
            mix(st, &mut l, &mut r, 0, 4);
            for (f, &val) in expected_vals.iter().enumerate() {
                let exp_l = f64_to_f32(tanh(val * 1.0));
                let exp_r = f64_to_f32(tanh(val * 0.5));
                assert_eq!(
                    l.get(f).copied().map(f32::to_bits),
                    Some(exp_l.to_bits()),
                    "{label}: left mismatch at frame {f} (ramp_frames={ramp_frames})"
                );
                assert_eq!(
                    r.get(f).copied().map(f32::to_bits),
                    Some(exp_r.to_bits()),
                    "{label}: right mismatch at frame {f} (ramp_frames={ramp_frames})"
                );
            }
            assert_eq!(
                chan_ref(&st.channels, 0)?.position.to_bits(),
                0.5_f64.to_bits()
            );
        }
    }
    Ok(())
}
