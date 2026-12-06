use std::error::Error;
use std::sync::{Arc, Mutex};

use cap::Cap;
use lighttracker_engine::{
    ChannelCount, Engine, EngineView, MODULE_MAX_BYTES, ModuleError, PlaybackMode, RenderError,
    STEREO_SEPARATION_NEUTRAL, SeekError, Song, StereoSeparationError, clamp_seek_target,
    clamp_stereo_separation, parse_module,
};

#[global_allocator]
static ALLOCATOR: Cap<std::alloc::System> = Cap::new(std::alloc::System, usize::MAX);

static SERIAL: Mutex<()> = Mutex::new(());

type TestResult = Result<(), Box<dyn Error>>;

fn set_byte(buf: &mut [u8], at: usize, val: u8) {
    if let Some(slot) = buf.get_mut(at) {
        *slot = val;
    }
}

fn set_slice(buf: &mut [u8], start: usize, src: &[u8]) {
    if let Some(dst) = buf.get_mut(start..start + src.len()) {
        dst.copy_from_slice(src);
    }
}

fn build_valid_six69_bytes(title: &[u8]) -> Vec<u8> {
    let sample_len = 64_u32;
    let header_and_sample_hdrs = 497 + 25;
    let patterns_bytes = 2 * 1_536;
    let mut buf = vec![0_u8; header_and_sample_hdrs + patterns_bytes + 64];
    set_slice(&mut buf, 0, b"if");
    let copy_len = title.len().min(36);
    if let Some(src) = title.get(..copy_len) {
        set_slice(&mut buf, 2, src);
    }
    set_byte(&mut buf, 110, 1); // 1 sample
    set_byte(&mut buf, 111, 2); // 2 patterns
    set_byte(&mut buf, 112, 0); // restart order 0
    if let Some(orders) = buf.get_mut(113..241) {
        orders.fill(0xff);
    }
    set_byte(&mut buf, 113, 0);
    set_byte(&mut buf, 114, 1);
    if let Some(tempos) = buf.get_mut(241..369) {
        tempos.fill(6);
    }
    if let Some(breaks) = buf.get_mut(369..497) {
        breaks.fill(63);
    }

    let sh = 497;
    set_slice(&mut buf, sh, b"lead");
    set_slice(&mut buf, sh + 13, &sample_len.to_le_bytes());
    set_slice(&mut buf, sh + 17, &0_u32.to_le_bytes());
    set_slice(&mut buf, sh + 21, &sample_len.to_le_bytes());

    let pat0 = header_and_sample_hdrs;
    let note_inst = 24_u8 << 2;
    set_slice(&mut buf, pat0, &[note_inst, 0x0f, 0x02]);
    for pat_idx in 0..2 {
        let p_off = header_and_sample_hdrs + pat_idx * 1_536;
        for cell_idx in 0..512 {
            if pat_idx == 0 && cell_idx == 0 {
                continue;
            }
            let c_off = p_off + cell_idx * 3;
            set_slice(&mut buf, c_off, &[0xfe, 0x00, 0xff]);
        }
    }
    let pcm_off = header_and_sample_hdrs + patterns_bytes;
    for i in 0..64 {
        set_byte(&mut buf, pcm_off + i, if i < 32 { 200 } else { 56 });
    }
    buf
}

fn build_all_channel_six69_bytes() -> Vec<u8> {
    let mut buf = build_valid_six69_bytes(b"Wide Eight Channel Probe");
    let pat0 = 497 + 25;
    let note_inst = 24_u8 << 2;
    for ch in 0..8 {
        set_slice(&mut buf, pat0 + ch * 3, &[note_inst, 0x0f, 0xff]);
    }
    buf
}

fn build_valid_four_channel_mod_bytes() -> Vec<u8> {
    let mut buf = vec![0_u8; 1_084 + 1_024 + 64];
    set_slice(&mut buf, 0, b"Narrow Four Ch");
    // Sample 1: len=32 words, vol=64, loop=0..32 words.
    set_slice(&mut buf, 20 + 22, &32_u16.to_be_bytes());
    set_byte(&mut buf, 20 + 25, 64);
    set_slice(&mut buf, 20 + 26, &0_u16.to_be_bytes());
    set_slice(&mut buf, 20 + 28, &32_u16.to_be_bytes());
    set_byte(&mut buf, 950, 1); // song length = 1 order
    set_byte(&mut buf, 951, 0x7f); // ProTracker restart byte
    set_byte(&mut buf, 952, 0); // order 0 -> pattern 0
    set_slice(&mut buf, 1_080, b"M.K.");
    // Pat 0 row 0 ch 0: inst 1, period 428 (C-4).
    set_slice(&mut buf, 1_084, &[0x11, 0xac, 0x00, 0x00]);
    for i in 0..64 {
        set_byte(&mut buf, 2_108 + i, if i < 32 { 64 } else { 192 });
    }
    buf
}

fn assert_f32_bits_eq(actual: &[f32], expected: &[f32], label: &str) {
    assert_eq!(actual.len(), expected.len(), "{label}: len");
    for (idx, (&a, &e)) in actual.iter().zip(expected.iter()).enumerate() {
        assert_eq!(
            a.to_bits(),
            e.to_bits(),
            "{label}[{idx}]: actual={a} ({:#010x}) != expected={e} ({:#010x})",
            a.to_bits(),
            e.to_bits()
        );
    }
}

#[test]
fn shipped_song_and_engine_surface_measures_seeks_renders_and_enforces_contracts() -> TestResult {
    let _guard = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut raw = build_valid_six69_bytes(b"Shipped Surface Probe");
    let song = Song::open(&raw)?;
    raw.fill(0);
    assert_eq!(song.module().title(), "Shipped Surface Probe");
    assert!(song.warnings().is_empty());
    let words = song.words();
    assert!(!words.effect_words().is_empty());

    let fresh_bytes = build_valid_six69_bytes(b"Shipped Surface Probe");
    let parsed = parse_module(&fresh_bytes)?;
    let song_from_parsed = Song::from_parsed(parsed);
    assert!(song.module().bit_eq(song_from_parsed.module()));

    let mut warn_bytes = build_valid_six69_bytes(b"Warn Probe");
    set_byte(&mut warn_bytes, 112, 50);
    let warn_song = Song::open(&warn_bytes)?;
    assert!(!warn_song.warnings().is_empty());
    let warn_parsed = parse_module(&warn_bytes)?;
    let warn_from_parsed = Song::from_parsed(warn_parsed);
    assert_eq!(
        warn_from_parsed.warnings().len(),
        warn_song.warnings().len(),
        "Song::from_parsed must preserve ParseWarning slice"
    );

    let oversized = vec![0_u8; MODULE_MAX_BYTES + 1];
    assert!(matches!(
        Song::open(&oversized),
        Err(ModuleError::TooLarge { .. })
    ));

    let pass = song.measure_pass(8_000.0);
    assert_eq!(pass.sample_rate().to_bits(), 8_000.0_f64.to_bits());
    assert!(
        pass.frames() > 16_000,
        "expected > 2 s pass at 8 kHz, got {}",
        pass.frames()
    );
    let snap_frames = pass.snapshot_frames();
    assert!(
        !snap_frames.is_empty(),
        "shipped PassTimeline::snapshot_frames must populate real snapshot frames"
    );
    assert!(snap_frames.first().copied().is_some_and(|f| f >= 16_000.0));
    let song_tl = pass.to_song_timeline();
    assert_eq!(song_tl.order_starts().len(), 2);
    assert_eq!(
        song_tl
            .order_starts()
            .first()
            .copied()
            .flatten()
            .map(f64::to_bits),
        Some(0.0_f64.to_bits())
    );
    assert!(
        song_tl
            .order_starts()
            .get(1)
            .copied()
            .flatten()
            .is_some_and(|t| t > 2.0)
    );

    let neg_one_bits = (-1.0_f64).to_bits();
    for bad_rate in [0.0, -48_000.0, f64::NAN, f64::INFINITY] {
        let deg = song.measure_pass(bad_rate);
        assert_eq!(deg.sample_rate().to_bits(), 0.0_f64.to_bits());
        assert_eq!(deg.frames(), 0);
        assert_eq!(deg.seconds().to_bits(), 0.0_f64.to_bits());
        assert!(deg.snapshot_frames().is_empty());
        assert!(deg.rows().iter().all(|v| v.to_bits() == neg_one_bits));
        assert!(deg.orders().iter().all(|v| v.to_bits() == neg_one_bits));

        let mut deg_eng = song.engine(bad_rate, PlaybackMode::Pass, Some(&deg));
        deg_eng.seek(1, 5);
        deg_eng.seek_frame(500.0);
        let mut view = EngineView::empty(song.module().channels());
        deg_eng.view_into(&mut view);
        assert_eq!(view.order, 0);
        assert_eq!(view.row, 0);
        assert_eq!(view.tick, 0);
        assert!(view.channels().first().is_some_and(|c| c.active));
        assert_eq!(view.seconds.to_bits(), 0.0_f64.to_bits());
        let mut l = [1.0_f32; 8];
        let mut r = [1.0_f32; 8];
        assert_eq!(deg_eng.render(&mut l, &mut r, 4, 2), Ok(()));
        assert_f32_bits_eq(
            l.get(2..6).unwrap_or(&[]),
            &[0.0; 4],
            "deg render zero fill",
        );
        assert_eq!(
            deg_eng.render(&mut l, &mut r, 8, 2),
            Err(RenderError::StereoSliceOutOfBounds {
                offset: 2,
                frames: 8,
                left_len: 8,
                right_len: 8,
            })
        );
        assert_eq!(
            deg_eng.render_mono(&mut l, 8, 2),
            Err(RenderError::MonoSliceOutOfBounds {
                offset: 2,
                frames: 8,
                len: 8,
            })
        );
    }

    let mut attached = song.engine(8_000.0, PlaybackMode::Pass, Some(&pass));
    let mut unattached = Engine::new(Arc::clone(song.module()), 8_000.0, PlaybackMode::Pass, None);

    assert_eq!(
        clamp_stereo_separation(f64::NAN),
        Err(StereoSeparationError::NotANumber)
    );
    assert_eq!(
        attached.set_stereo_separation(f64::NAN),
        Err(StereoSeparationError::NotANumber)
    );
    assert_eq!(
        attached.stereo_separation().to_bits(),
        STEREO_SEPARATION_NEUTRAL.to_bits()
    );
    assert_eq!(attached.set_stereo_separation(140.0), Ok(()));
    assert_eq!(unattached.set_stereo_separation(140.0), Ok(()));
    attached.set_muted(1, true);
    unattached.set_muted(1, true);

    attached.seek_frame(20_500.0);
    unattached.seek_frame(20_500.0);

    let mut view_a = EngineView::empty(ChannelCount::new(32)?);
    let mut view_u = EngineView::empty(song.module().channels());
    attached.view_into(&mut view_a);
    unattached.view_into(&mut view_u);
    assert_eq!(
        view_a, view_u,
        "view_into must canonicalize channel_count and trailing slots"
    );

    let wide_song = Song::open(&build_all_channel_six69_bytes())?;
    let narrow_song = Song::open(&build_valid_four_channel_mod_bytes())?;
    let narrow_count = usize::from(narrow_song.module().channels().get());
    assert_eq!(narrow_count, 4);
    let mut wide_eng = wide_song.engine(8_000.0, PlaybackMode::Pass, None);
    let mut narrow_eng = narrow_song.engine(8_000.0, PlaybackMode::Pass, None);
    let mut wide_l = [0.0_f32; 64];
    let mut wide_r = [0.0_f32; 64];
    let mut narrow_l = [0.0_f32; 64];
    let mut narrow_r = [0.0_f32; 64];
    assert_eq!(wide_eng.render(&mut wide_l, &mut wide_r, 64, 0), Ok(()));
    assert_eq!(
        narrow_eng.render(&mut narrow_l, &mut narrow_r, 64, 0),
        Ok(())
    );
    let mut view_reused = EngineView::empty(wide_song.module().channels());
    wide_eng.view_into(&mut view_reused);
    assert!(
        view_reused
            .channels()
            .get(narrow_count..)
            .unwrap_or(&[])
            .iter()
            .any(|ch| ch.active),
        "8-channel fixture must populate active trailing channels 4..8 before 4-channel view_into"
    );
    let mut view_fresh = EngineView::empty(narrow_song.module().channels());
    narrow_eng.view_into(&mut view_reused);
    narrow_eng.view_into(&mut view_fresh);
    assert_eq!(
        view_reused, view_fresh,
        "view_into must reset active trailing slots above narrow channel_count"
    );

    let mut l_a = vec![0.0_f32; 512];
    let mut r_a = vec![0.0_f32; 512];
    let mut l_u = vec![0.0_f32; 512];
    let mut r_u = vec![0.0_f32; 512];
    assert_eq!(attached.render(&mut l_a, &mut r_a, 512, 0), Ok(()));
    assert_eq!(unattached.render(&mut l_u, &mut r_u, 512, 0), Ok(()));
    assert_f32_bits_eq(&l_a, &l_u, "seek_frame left");
    assert_f32_bits_eq(&r_a, &r_u, "seek_frame right");

    attached.seek_frame(f64::INFINITY);
    assert!(attached.ended());
    assert_eq!(attached.song_frame(), pass.frames());

    attached.set_mode(PlaybackMode::Loop);
    attached.seek_frame(25_000.0);
    assert!(!attached.ended());

    let mut shipped_unattached_loop =
        Engine::new(Arc::clone(song.module()), 8_000.0, PlaybackMode::Loop, None);
    shipped_unattached_loop.seek_frame(pass.seconds() * 8_000.0 + 1_000.0);
    assert_eq!(shipped_unattached_loop.song_frame(), 0);

    assert_eq!(
        clamp_seek_target(song.module(), f64::NAN, 0.0),
        Err(SeekError::NaNCoordinate)
    );
    assert_eq!(
        clamp_seek_target(song.module(), 0.0, f64::NAN),
        Err(SeekError::NaNCoordinate)
    );
    assert_eq!(clamp_seek_target(song.module(), -5.0, -2.0), Ok((0, 0)));
    assert_eq!(clamp_seek_target(song.module(), 0.7, 12.9), Ok((0, 12)));
    assert_eq!(clamp_seek_target(song.module(), 1.8, 12.9), Ok((1, 12)));
    assert_eq!(clamp_seek_target(song.module(), 99.0, 999.0), Ok((1, 63)));

    let mut mono_buf = vec![0.0_f32; 256];
    let before_alloc = ALLOCATOR.total_allocated();
    attached.set_muted(0, false);
    let _ = attached.set_stereo_separation(120.0);
    attached.seek(0, 4);
    let _ = attached.render(&mut l_a, &mut r_a, 128, 0);
    attached.seek_frame(18_000.0);
    let _ = attached.render_mono(&mut mono_buf, 128, 0);
    attached.set_mode(PlaybackMode::Pass);
    attached.view_into(&mut view_a);
    let after_alloc = ALLOCATOR.total_allocated();
    assert_eq!(
        after_alloc - before_alloc,
        0,
        "warmed Engine render/seek/seek_frame/view_into with attached PassTimeline must allocate 0 bytes"
    );
    Ok(())
}

#[cfg(feature = "test-api")]
mod white_box {
    use std::error::Error;
    use std::num::{NonZeroU8, NonZeroU32};
    use std::sync::Arc;

    use lighttracker_engine::{
        Amplification, CELL_BYTES, ChannelCount, Effect, Engine, FrequencyModel, GlobalVolume,
        Instrument, InstrumentParts, LoopSpan, MIDDLE_C_RATE, MiddleCRate, Module, ModuleError,
        ModuleFormat, ModuleParts, NonEmptyVec, Pattern, PatternRows, PeriodLimits, PlaybackMode,
        PlaybackRules, Sample, SampleLoop, SampleParts, SampleVolume, ScreamTrackerRuleOptions,
        SnapshotInterval, SnapshotIntervalError, Song, Tempo, Tuning, VibratoType, measure_song,
        passes_measured_count,
    };

    use super::{ALLOCATOR, SERIAL, TestResult, assert_f32_bits_eq, build_valid_six69_bytes};

    fn put_cell(cells: &mut [u8], channels: usize, row: usize, ch: usize, vals: [u8; CELL_BYTES]) {
        let base = (row * channels + ch) * CELL_BYTES;
        if let Some(sub) = cells.get_mut(base..base + CELL_BYTES) {
            sub.copy_from_slice(&vals);
        }
    }

    fn tone_data(len: usize) -> Box<[f32]> {
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            let phase = u16::try_from(i % 16).unwrap_or(0);
            let sample = (f32::from(phase) / 8.0_f32) - 1.0_f32;
            out.push(sample * 0.75_f32);
        }
        out.into_boxed_slice()
    }

    fn make_pcm_instrument(
        data: Box<[f32]>,
        loop_spec: SampleLoop,
    ) -> Result<Instrument, Box<dyn Error>> {
        let c4_rate = MiddleCRate::new(f64::from(MIDDLE_C_RATE))?;
        let sample = Sample::new(SampleParts {
            name: Box::from("pcm"),
            data,
            right_data: None,
            opl: None,
            loop_: loop_spec,
            volume: SampleVolume::new(64.0)?,
            panning: None,
            tuning: Tuning::MiddleC { rate: c4_rate },
        })?;
        Ok(Instrument::new(InstrumentParts {
            name: Box::from("inst"),
            samples: Box::from([sample]),
            keymap: [0_u8; 96],
            volume_envelope: None,
            panning_envelope: None,
            vibrato_type: VibratoType::Sine,
            vibrato_sweep: 0,
            vibrato_depth: 0,
            vibrato_rate: 0,
            fadeout: 0,
        })?)
    }

    fn make_opl_instrument() -> Result<Instrument, Box<dyn Error>> {
        let c4_rate = MiddleCRate::new(f64::from(MIDDLE_C_RATE))?;
        let sample = Sample::new(SampleParts {
            name: Box::from("opl"),
            data: Box::new([]),
            right_data: None,
            opl: Some([
                0x21, 0x21, 0x10, 0x00, 0xf2, 0xf2, 0x33, 0x33, 0x01, 0x00, 0x06,
            ]),
            loop_: SampleLoop::None,
            volume: SampleVolume::new(64.0)?,
            panning: None,
            tuning: Tuning::MiddleC { rate: c4_rate },
        })?;
        Ok(Instrument::new(InstrumentParts {
            name: Box::from("opl-inst"),
            samples: Box::from([sample]),
            keymap: [0_u8; 96],
            volume_envelope: None,
            panning_envelope: None,
            vibrato_type: VibratoType::Sine,
            vibrato_sweep: 0,
            vibrato_depth: 0,
            vibrato_rate: 0,
            fadeout: 0,
        })?)
    }

    #[test]
    fn white_box_seek_ways_snapshot_intervals_and_outside_pass_row_seek_hold() -> TestResult {
        let _guard = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(
            SnapshotInterval::from_f64(f64::NAN),
            Err(SnapshotIntervalError::InvalidFrameStep)
        );
        assert_eq!(
            SnapshotInterval::from_f64(0.5),
            Err(SnapshotIntervalError::InvalidFrameStep)
        );
        assert_eq!(
            SnapshotInterval::from_f64(f64::INFINITY),
            Err(SnapshotIntervalError::InvalidFrameStep)
        );

        let nz2 = NonZeroU32::new(2).ok_or("nz2")?;
        let nz16 = NonZeroU32::new(16).ok_or("nz16")?;
        let pp_short =
            make_pcm_instrument(tone_data(64), SampleLoop::PingPong(LoopSpan::new(20, nz2)?))?;
        let fwd = make_pcm_instrument(tone_data(64), SampleLoop::Forward(LoopSpan::new(8, nz16)?))?;
        let opl = make_opl_instrument()?;

        let chan3 = ChannelCount::new(3)?;
        let rows = PatternRows::new(8)?;
        let mut pat0 = vec![0_u8; 8 * 3 * CELL_BYTES];
        put_cell(&mut pat0, 3, 0, 0, [58, 1, 0, Effect::Jump.as_u8(), 2]);
        put_cell(&mut pat0, 3, 0, 1, [49, 2, 0, 0, 0]);
        put_cell(&mut pat0, 3, 0, 2, [49, 3, 0, 0, 0]);

        let mut pat1 = vec![0_u8; 8 * 3 * CELL_BYTES];
        put_cell(&mut pat1, 3, 0, 0, [49, 2, 0, 0, 0]);

        let mut pat2 = vec![0_u8; 8 * 3 * CELL_BYTES];
        put_cell(
            &mut pat2,
            3,
            0,
            0,
            [49, 1, 0, Effect::FrequencySlideUp.as_u8(), 3],
        );
        put_cell(
            &mut pat2,
            3,
            3,
            0,
            [37, 1, 0, Effect::ReverseSampleOffset.as_u8(), 0],
        );
        put_cell(&mut pat2, 3, 5, 0, [52, 1, 0, 0, 0]);

        let patterns = vec![
            Pattern::new(rows, chan3, pat0.into_boxed_slice())?,
            Pattern::new(rows, chan3, pat1.into_boxed_slice())?,
            Pattern::new(rows, chan3, pat2.into_boxed_slice())?,
        ]
        .into_boxed_slice();

        let orders = NonEmptyVec::from_head_and_tail(0_u8, vec![1, 2]);
        let mut rules = PlaybackRules::scream_tracker(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: true,
            swaps_sample: false,
        });
        rules.periods = FrequencyModel::Hertz;
        rules.period_limits = PeriodLimits::Composer669;

        let module = Arc::new(Module::new(ModuleParts {
            format: ModuleFormat::S3m,
            rules,
            title: Box::from("seek-ways"),
            tracker: Box::from("test"),
            channels: chan3,
            channel_pans: None,
            orders,
            sequence_ends: Box::new([]),
            jump_targets: None,
            extra_orders: None,
            message: None,
            restart_order: 0,
            patterns,
            instruments: vec![pp_short, fwd, opl].into_boxed_slice(),
            default_speed: NonZeroU8::new(6).ok_or("bad speed")?,
            default_tempo: Tempo::new(125.0)?,
            global_volume: GlobalVolume::new(64)?,
            amplification: Amplification::new(1.0)?,
        })?);

        let before = passes_measured_count();
        let song = Song::from_module(Arc::clone(&module));
        for bad_rate in [0.0, -48_000.0, f64::NAN, f64::INFINITY] {
            let _ = song.measure_pass(bad_rate);
        }
        assert_eq!(passes_measured_count(), before);
        let iv_short = SnapshotInterval::from_f64(480.0)?;
        let pass_short = song.measure_pass_with_interval(8_000.0, iv_short);
        let pass_none = song.measure_pass_with_interval(8_000.0, SnapshotInterval::None);
        assert_eq!(passes_measured_count(), before + 2);
        assert!(!pass_short.snapshots().is_empty());
        assert!(pass_none.snapshots().is_empty());

        let (tl, measured) = measure_song(Arc::clone(&module), 8_000.0);
        assert_eq!(passes_measured_count(), before + 3);
        assert_eq!(tl.order_starts().len(), 3);
        assert_eq!(
            tl.order_starts()
                .first()
                .copied()
                .flatten()
                .map(f64::to_bits),
            Some(0.0_f64.to_bits())
        );
        assert_eq!(tl.order_starts().get(1).copied().flatten(), None);
        assert_eq!(
            tl.order_starts()
                .get(2)
                .copied()
                .flatten()
                .map(f64::to_bits),
            Some((960.0_f64 / 8_000.0_f64).to_bits())
        );
        assert_eq!(measured.frames(), pass_short.frames());

        let count_before_seeks = passes_measured_count();
        let mut eng_short = song.engine(8_000.0, PlaybackMode::Pass, Some(&pass_short));
        let mut eng_none = song.engine(8_000.0, PlaybackMode::Pass, Some(&pass_none));

        eng_short.seek(2, 2);
        eng_none.seek(2, 2);
        let ch0 = eng_short.state().channels.first().ok_or("missing ch0")?;
        assert_eq!(ch0.lasting, Some(Effect::FrequencySlideUp));
        assert_eq!(ch0.lasting_parameter, 3);
        assert!(!eng_short.state().outside_the_pass);

        eng_short.seek(1, 0);
        eng_none.seek(1, 0);
        assert!(eng_short.state().outside_the_pass);
        assert_eq!(eng_short.song_frame(), 0);
        assert_eq!(passes_measured_count(), count_before_seeks);

        let mut over_l = vec![0.0_f32; 10_000];
        let mut over_r = vec![0.0_f32; 10_000];
        assert_eq!(
            eng_short.render(&mut over_l, &mut over_r, 10_000, 0),
            Ok(())
        );
        assert_eq!(eng_short.song_frame(), 10_000);
        eng_short.set_mode(PlaybackMode::Loop);
        assert_eq!(eng_short.song_frame(), pass_short.frames());
        eng_short.set_mode(PlaybackMode::Pass);

        let mut unattached_loop =
            Engine::new(Arc::clone(&module), 8_000.0, PlaybackMode::Loop, None);
        unattached_loop.seek_frame(9_200.0);
        assert_eq!(unattached_loop.song_frame(), 0);

        eng_short.seek_frame(2_500.0);
        eng_none.seek_frame(2_500.0);
        eng_short.set_mode(PlaybackMode::Loop);
        eng_none.set_mode(PlaybackMode::Loop);
        eng_short.seek_frame(4_500.0);
        eng_none.seek_frame(4_500.0);

        let ways = eng_short.skip_way_counts();
        assert!(ways.opl > 0);
        assert!(ways.mixer_ping_pong > 0);
        assert!(ways.closed_form > 0);
        let restores = eng_short.snapshot_restore_counts();
        assert!(restores.pass > 0);
        assert!(restores.loop_mode > 0);

        let mut l_s = vec![0.0_f32; 256];
        let mut r_s = vec![0.0_f32; 256];
        let mut l_n = vec![0.0_f32; 256];
        let mut r_n = vec![0.0_f32; 256];
        assert_eq!(eng_short.render(&mut l_s, &mut r_s, 256, 0), Ok(()));
        assert_eq!(eng_none.render(&mut l_n, &mut r_n, 256, 0), Ok(()));
        assert_f32_bits_eq(&l_s, &l_n, "short vs none left");
        assert_f32_bits_eq(&r_s, &r_n, "short vs none right");

        eng_short.seek_frame(9_200.0);
        eng_none.seek_frame(9_200.0);
        assert_eq!(eng_short.song_frame(), 0);
        assert_eq!(eng_none.song_frame(), 0);
        assert_eq!(eng_short.render(&mut l_s, &mut r_s, 256, 0), Ok(()));
        assert_eq!(eng_none.render(&mut l_n, &mut r_n, 256, 0), Ok(()));
        assert_f32_bits_eq(&l_s, &l_n, "loop rewind short vs none left");
        assert_f32_bits_eq(&r_s, &r_n, "loop rewind short vs none right");

        // Out-of-range restart_order in Loop mode holds song_frame at pass end (960).
        let one_row_pat = Pattern::new(
            PatternRows::new(1)?,
            ChannelCount::new(1)?,
            vec![0_u8; CELL_BYTES].into_boxed_slice(),
        )?;
        let out_restart_mod = Arc::new(Module::new(ModuleParts {
            format: ModuleFormat::S3m,
            rules,
            title: Box::from("restarts-outside"),
            tracker: Box::from("test"),
            channels: ChannelCount::new(1)?,
            channel_pans: None,
            orders: NonEmptyVec::from_head_and_tail(0_u8, Vec::new()),
            sequence_ends: Box::new([]),
            jump_targets: None,
            extra_orders: None,
            message: None,
            restart_order: 1,
            patterns: Box::from([one_row_pat]),
            instruments: Box::new([]),
            default_speed: NonZeroU8::new(6).ok_or("bad speed")?,
            default_tempo: Tempo::new(125.0)?,
            global_volume: GlobalVolume::new(64)?,
            amplification: Amplification::new(1.0)?,
        })?);
        let mut out_restart_eng = Engine::new(out_restart_mod, 8_000.0, PlaybackMode::Loop, None);
        out_restart_eng.seek_frame(5_000.0);
        assert_eq!(out_restart_eng.song_frame(), 960);

        let nz1 = NonZeroU32::new(1).ok_or("nz1")?;
        let pp1 = make_pcm_instrument(tone_data(4), SampleLoop::PingPong(LoopSpan::new(0, nz1)?))?;
        let mut long_cells = vec![0_u8; 2 * CELL_BYTES];
        put_cell(&mut long_cells, 1, 0, 0, [49, 1, 0, 0, 0]);
        let long_pat = Pattern::new(
            PatternRows::new(2)?,
            ChannelCount::new(1)?,
            long_cells.into_boxed_slice(),
        )?;
        let long_mod = Arc::new(Module::new(ModuleParts {
            format: ModuleFormat::S3m,
            rules,
            title: Box::from("long-unheard"),
            tracker: Box::from("test"),
            channels: ChannelCount::new(1)?,
            channel_pans: None,
            orders: NonEmptyVec::from_head_and_tail(0_u8, Vec::new()),
            sequence_ends: Box::new([]),
            jump_targets: None,
            extra_orders: None,
            message: None,
            restart_order: 0,
            patterns: Box::from([long_pat]),
            instruments: Box::from([pp1]),
            default_speed: NonZeroU8::new(2).ok_or("bad speed")?,
            default_tempo: Tempo::new(0.005)?,
            global_volume: GlobalVolume::new(64)?,
            amplification: Amplification::new(1.0)?,
        })?);
        let long_song = Song::from_module(long_mod);
        let long_pass = long_song.measure_pass_with_interval(40_000.0, SnapshotInterval::None);
        let mut long_eng = long_song.engine(40_000.0, PlaybackMode::Pass, Some(&long_pass));
        let alloc_before_long = ALLOCATOR.total_allocated();
        long_eng.seek_frame(25_000_000.0);
        let alloc_after_long = ALLOCATOR.total_allocated();
        assert_eq!(
            alloc_after_long - alloc_before_long,
            0,
            "seek_frame over 20,000,000-frame tick must allocate 0 bytes"
        );
        assert_eq!(long_eng.song_frame(), 20_000_000);

        let six69_bytes = build_valid_six69_bytes(b"OpenFormat");
        assert!(Song::open_format(ModuleFormat::Six69, &six69_bytes).is_ok());
        assert!(matches!(
            Song::open_format(ModuleFormat::Xm, &six69_bytes),
            Err(ModuleError::UnknownFormat)
        ));
        Ok(())
    }

    fn next_u64_seed(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn frame_by_frame_interleaved(
        eng: &mut Engine,
        frames: usize,
    ) -> Result<Vec<f32>, Box<dyn Error>> {
        let mut l = [0.0_f32; 1];
        let mut r = [0.0_f32; 1];
        let mut out = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            eng.render(&mut l, &mut r, 1, 0)?;
            let [lv] = l;
            let [rv] = r;
            out.push(lv);
            out.push(rv);
        }
        Ok(out)
    }

    fn tail_bound(module: &Module, sample_rate: f64, boundary: u64) -> f64 {
        let mut longest = 1_usize;
        for inst in module.instruments() {
            for smp in inst.samples() {
                if smp.data().len() > longest {
                    longest = smp.data().len();
                }
            }
        }
        let longest_f64 = f64::from(u32::try_from(longest).unwrap_or(u32::MAX));
        let fastest_step = (8_363.0 * 64.0) / sample_rate;
        let longest_tick = ((sample_rate * 2.5) / 32.0).ceil();
        let magnitude = longest_f64 + fastest_step * longest_tick;
        let exp = lighttracker_engine::floor(lighttracker_engine::log2(magnitude)) - 52.0;
        let ulp = lighttracker_engine::pow(2.0, exp);
        let boundary_f64 = f64::from(u32::try_from(boundary).unwrap_or(u32::MAX));
        let per_channel =
            0.4 * 2.0 * boundary_f64 * ulp + boundary_f64 * lighttracker_engine::pow(2.0, -53.0);
        f64::from(module.channels().get()) * per_channel + lighttracker_engine::pow(2.0, -24.0)
    }

    fn compare_tails(
        module: &Arc<Module>,
        sample_rate: f64,
        mode: PlaybackMode,
        target: f64,
        tail: usize,
    ) -> TestResult {
        let mut sought = Engine::new(Arc::clone(module), sample_rate, mode, None);
        sought.seek_frame(target);
        let boundary = sought.song_frame();
        let boundary_f64 = f64::from(u32::try_from(boundary).unwrap_or(u32::MAX));
        assert!(
            boundary_f64 <= target.max(0.0),
            "seek_frame({target}) landed past target at {boundary}"
        );
        let boundary_usize = usize::try_from(boundary).unwrap_or(0);
        let mut continuous = Engine::new(Arc::clone(module), sample_rate, mode, None);
        let _ = frame_by_frame_interleaved(&mut continuous, boundary_usize)?;
        let expected = frame_by_frame_interleaved(&mut continuous, tail)?;
        let actual = frame_by_frame_interleaved(&mut sought, tail)?;
        let mut largest = 0.0_f64;
        for (&a, &e) in actual.iter().zip(expected.iter()) {
            let diff = (f64::from(a) - f64::from(e)).abs();
            if diff > largest {
                largest = diff;
            }
        }
        let bound = tail_bound(module, sample_rate, boundary);
        assert!(
            largest <= bound,
            "seek_frame({target}) to {boundary}: tail diff {largest} > bound {bound}"
        );
        let mut vs = lighttracker_engine::EngineView::empty(module.channels());
        let mut vc = lighttracker_engine::EngineView::empty(module.channels());
        sought.view_into(&mut vs);
        continuous.view_into(&mut vc);
        assert_eq!((vs.order, vs.row, vs.tick), (vc.order, vc.row, vc.tick));
        assert_eq!(vs.seconds.to_bits(), vc.seconds.to_bits());
        assert_eq!(sought.ended(), continuous.ended());
        Ok(())
    }

    fn gen_protracker_module(
        rng: &mut u64,
        outside_mode: bool,
    ) -> Result<Arc<Module>, Box<dyn Error>> {
        let ch_u8 = 1 + u8::try_from(next_u64_seed(rng) % 4).unwrap_or(0);
        let channels = ChannelCount::new(ch_u8)?;
        let ch_usize = usize::from(ch_u8);
        let rows_u16 = 6 + u16::try_from(next_u64_seed(rng) % 11).unwrap_or(0);
        let rows = PatternRows::new(rows_u16)?;
        let rows_usize = usize::from(rows_u16);
        let pat_count = 1 + usize::try_from(next_u64_seed(rng) % 2).unwrap_or(0);
        let mut patterns = Vec::with_capacity(pat_count);
        for _ in 0..pat_count {
            let mut cells = vec![0_u8; rows_usize * ch_usize * CELL_BYTES];
            for r in 0..rows_usize {
                for c in 0..ch_usize {
                    let note = if next_u64_seed(rng).is_multiple_of(3) {
                        0_u8
                    } else {
                        37 + u8::try_from(next_u64_seed(rng) % 36).unwrap_or(0)
                    };
                    let inst = u8::try_from(next_u64_seed(rng) % 3).unwrap_or(0);
                    let cmd_roll = next_u64_seed(rng) % (if outside_mode { 6 } else { 4 });
                    let (eff, param) = match cmd_roll {
                        0 => {
                            let choices = [0x30_u8, 0x31, 0x3f];
                            let p = choices
                                .get(usize::try_from(next_u64_seed(rng) % 3).unwrap_or(0))
                                .copied()
                                .unwrap_or(0x31);
                            (Effect::Extended.as_u8(), p)
                        }
                        1 => {
                            let e = if (next_u64_seed(rng) & 1) == 0 {
                                Effect::TonePorta.as_u8()
                            } else {
                                Effect::TonePortaVolSlide.as_u8()
                            };
                            let p = u8::try_from(next_u64_seed(rng) % 0x41).unwrap_or(4);
                            (e, p)
                        }
                        2 => {
                            let p = u8::try_from(next_u64_seed(rng) % 4).unwrap_or(1);
                            (Effect::SampleOffset.as_u8(), p)
                        }
                        3 => {
                            let misc = [
                                0_u8,
                                Effect::PortaUp.as_u8(),
                                Effect::Vibrato.as_u8(),
                                Effect::Extended.as_u8(),
                            ];
                            let e = misc
                                .get(usize::try_from(next_u64_seed(rng) % 4).unwrap_or(0))
                                .copied()
                                .unwrap_or(0);
                            let p = u8::try_from(next_u64_seed(rng) & 0xff).unwrap_or(0);
                            (e, p)
                        }
                        4 => {
                            let p = 0x50 + u8::try_from(next_u64_seed(rng) % 16).unwrap_or(4);
                            (Effect::Extended.as_u8(), p)
                        }
                        _ => (0_u8, 0_u8),
                    };
                    put_cell(&mut cells, ch_usize, r, c, [note, inst, 0, eff, param]);
                }
            }
            patterns.push(Pattern::new(rows, channels, cells.into_boxed_slice())?);
        }

        let ord_len = 2 + usize::try_from(next_u64_seed(rng) % 3).unwrap_or(0);
        let mut ord_tail = Vec::with_capacity(ord_len - 1);
        let head =
            u8::try_from(next_u64_seed(rng) % u64::try_from(pat_count).unwrap_or(1)).unwrap_or(0);
        for _ in 1..ord_len {
            ord_tail.push(
                u8::try_from(next_u64_seed(rng) % u64::try_from(pat_count).unwrap_or(1))
                    .unwrap_or(0),
            );
        }
        let orders = NonEmptyVec::from_head_and_tail(head, ord_tail);

        let smp_count = 1 + usize::try_from(next_u64_seed(rng) % 2).unwrap_or(0);
        let mut instruments = Vec::with_capacity(smp_count);
        for _ in 0..smp_count {
            let len = 32 + usize::try_from(next_u64_seed(rng) % 300).unwrap_or(32);
            let kind_roll = next_u64_seed(rng) % 3;
            let loop_spec = if kind_roll == 0 {
                SampleLoop::None
            } else {
                let start_u32 =
                    u32::try_from(next_u64_seed(rng) % u64::try_from(len - 2).unwrap_or(1))
                        .unwrap_or(0);
                let max_span = u32::try_from(len)
                    .unwrap_or(4)
                    .saturating_sub(start_u32 + 1)
                    .max(2);
                let span_u32 =
                    2 + (u32::try_from(next_u64_seed(rng)).unwrap_or(0) % (max_span - 1).max(1));
                let nz = NonZeroU32::new(span_u32.min(u32::try_from(len).unwrap_or(4) - start_u32))
                    .ok_or("nz")?;
                if kind_roll == 1 {
                    SampleLoop::Forward(LoopSpan::new(start_u32, nz)?)
                } else {
                    SampleLoop::PingPong(LoopSpan::new(start_u32, nz)?)
                }
            };
            let c4_rate = MiddleCRate::new(f64::from(MIDDLE_C_RATE))?;
            let sample = Sample::new(SampleParts {
                name: Box::from("pt"),
                data: tone_data(len),
                right_data: None,
                opl: None,
                loop_: loop_spec,
                volume: SampleVolume::new(64.0)?,
                panning: None,
                tuning: Tuning::Relative {
                    relative_note: 0,
                    finetune: 0,
                },
            })?;
            let _ = c4_rate;
            instruments.push(Instrument::new(InstrumentParts {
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
            })?);
        }

        let speed_u8 = 3 + u8::try_from(next_u64_seed(rng) % 4).unwrap_or(0);
        let rules = if outside_mode {
            lighttracker_engine::outside_protracker_mode_rules()
        } else {
            lighttracker_engine::protracker_rules()
        };
        Ok(Arc::new(Module::new(ModuleParts {
            format: ModuleFormat::Mod,
            rules,
            title: Box::from("song-priv"),
            tracker: Box::from("test"),
            channels,
            channel_pans: None,
            orders,
            sequence_ends: Box::new([]),
            jump_targets: None,
            extra_orders: None,
            message: None,
            restart_order: 0,
            patterns: patterns.into_boxed_slice(),
            instruments: instruments.into_boxed_slice(),
            default_speed: NonZeroU8::new(speed_u8).ok_or("speed")?,
            default_tempo: Tempo::new(125.0)?,
            global_volume: GlobalVolume::new(64)?,
            amplification: Amplification::new(1.0)?,
        })?))
    }

    #[test]
    fn protracker_and_outside_mode_snapshot_states_glide_e5x_compare_tails_and_exact_tick_boundary_hold()
    -> TestResult {
        let _guard = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let nz32 = NonZeroU32::new(32).ok_or("nz32")?;
        let mut sine32 = Vec::with_capacity(32);
        for frame in 0..32_u8 {
            let v =
                lighttracker_engine::sin((2.0 * core::f64::consts::PI * f64::from(frame)) / 32.0);
            sine32.push(lighttracker_engine::f64_to_f32(v));
        }
        let sine_inst = {
            let sample = Sample::new(SampleParts {
                name: Box::from("sin"),
                data: sine32.into_boxed_slice(),
                right_data: None,
                opl: None,
                loop_: SampleLoop::Forward(LoopSpan::new(0, nz32)?),
                volume: SampleVolume::new(64.0)?,
                panning: None,
                tuning: Tuning::Relative {
                    relative_note: 0,
                    finetune: 0,
                },
            })?;
            Instrument::new(InstrumentParts {
                name: Box::from("inst"),
                samples: Box::from([sample]),
                keymap: [0_u8; 96],
                volume_envelope: None,
                panning_envelope: None,
                vibrato_type: VibratoType::Sine,
                vibrato_sweep: 0,
                vibrato_depth: 0,
                vibrato_rate: 0,
                fadeout: 0,
            })?
        };

        for (rules, spec_rows) in [
            (
                lighttracker_engine::outside_protracker_mode_rules(),
                vec![
                    (0_usize, [49_u8, 1, 0, Effect::Extended.as_u8(), 0x31]),
                    (1, [56, 0, 0, Effect::TonePorta.as_u8(), 0x03]),
                    (2, [0, 0, 0, Effect::TonePorta.as_u8(), 0]),
                ],
            ),
            (
                lighttracker_engine::protracker_rules(),
                vec![
                    (0, [49, 1, 0, Effect::Extended.as_u8(), 0x54]),
                    (1, [0, 0, 0, Effect::Extended.as_u8(), 0x31]),
                    (2, [56, 0, 0, Effect::TonePorta.as_u8(), 0x03]),
                    (3, [0, 0, 0, Effect::TonePorta.as_u8(), 0]),
                    (4, [0, 0, 0, Effect::TonePorta.as_u8(), 0]),
                    (5, [0, 0, 0, Effect::TonePorta.as_u8(), 0]),
                    (6, [0, 0, 0, Effect::TonePorta.as_u8(), 0]),
                    (7, [0, 0, 0, Effect::TonePorta.as_u8(), 0]),
                ],
            ),
        ] {
            let mut cells = vec![0_u8; 16 * CELL_BYTES];
            for (r, vals) in spec_rows {
                put_cell(&mut cells, 1, r, 0, vals);
            }
            let pat = Pattern::new(
                PatternRows::new(16)?,
                ChannelCount::new(1)?,
                cells.into_boxed_slice(),
            )?;
            let module = Arc::new(Module::new(ModuleParts {
                format: ModuleFormat::Mod,
                rules,
                title: Box::from("glide"),
                tracker: Box::from("test"),
                channels: ChannelCount::new(1)?,
                channel_pans: None,
                orders: NonEmptyVec::from_head_and_tail(0, Vec::new()),
                sequence_ends: Box::new([]),
                jump_targets: None,
                extra_orders: None,
                message: None,
                restart_order: 0,
                patterns: Box::from([pat]),
                instruments: Box::from([sine_inst.clone()]),
                default_speed: NonZeroU8::new(6).ok_or("speed")?,
                default_tempo: Tempo::new(125.0)?,
                global_volume: GlobalVolume::new(64)?,
                amplification: Amplification::new(1.0)?,
            })?);
            let song = Song::from_module(Arc::clone(&module));
            let pass =
                song.measure_pass_with_interval(48_000.0, SnapshotInterval::from_f64(400.0)?);
            assert!(
                pass.snapshots().iter().any(|snap| {
                    snap.channels
                        .first()
                        .is_some_and(|ch| ch.memory.sliding && ch.memory.glissando)
                }),
                "premise: snapshot holds sliding && glissando"
            );

            // Tick 1 starts at 960 frames (48 kHz, 125 BPM).
            let mut b_eng = song.engine(48_000.0, PlaybackMode::Pass, Some(&pass));
            b_eng.seek_frame(959.0);
            assert_eq!(b_eng.song_frame(), 0);
            b_eng.seek_frame(960.0);
            assert_eq!(b_eng.song_frame(), 960);
            b_eng.seek_frame(961.0);
            assert_eq!(b_eng.song_frame(), 960);

            let mut target = 3_u32 * 6 * 960;
            while target < 9 * 6 * 960 {
                let mut indexed = song.engine(48_000.0, PlaybackMode::Pass, Some(&pass));
                let mut unindexed =
                    Engine::new(Arc::clone(&module), 48_000.0, PlaybackMode::Pass, None);
                indexed.seek_frame(f64::from(target));
                unindexed.seek_frame(f64::from(target));
                let frames = 4 * 960;
                let mut il = vec![0.0_f32; frames];
                let mut ir = vec![0.0_f32; frames];
                let mut ul = vec![0.0_f32; frames];
                let mut ur = vec![0.0_f32; frames];
                indexed.render(&mut il, &mut ir, frames, 0)?;
                unindexed.render(&mut ul, &mut ur, frames, 0)?;
                assert_f32_bits_eq(&il, &ul, "glide left");
                assert_f32_bits_eq(&ir, &ur, "glide right");
                target += 1_337;
            }
        }

        let rates = [8_000.0_f64, 22_050.0, 48_000.0];
        let iv400 = SnapshotInterval::from_f64(400.0)?;
        for (outside_mode, runs) in [(false, 120_usize), (true, 200_usize)] {
            let mut rng = 0x2e1_2026_u64 ^ u64::from(u8::from(outside_mode));
            let mut gliss_count = 0_usize;
            let mut stacked_count = 0_usize;
            let mut sliding_count = 0_usize;
            let mut finetune_count = 0_usize;

            for _ in 0..runs {
                let module = gen_protracker_module(&mut rng, outside_mode)?;
                let rate = rates
                    .get(usize::try_from(next_u64_seed(&mut rng) % 3).unwrap_or(0))
                    .copied()
                    .unwrap_or(48_000.0);
                let song = Song::from_module(Arc::clone(&module));
                let pass = song.measure_pass_with_interval(rate, iv400);
                let frac = f64::from(u32::try_from(next_u64_seed(&mut rng) & 0xffff).unwrap_or(0))
                    / 65_535.0;
                let span = f64::from(u32::try_from(pass.frames()).unwrap_or(u32::MAX)).min(rate);
                let target = lighttracker_engine::round_half_up(frac * span);
                #[expect(
                    clippy::as_conversions,
                    reason = "target is a rounded non-negative frame index bounded by pass length"
                )]
                let target_u64 = target as u64;
                if let Some(landing) = pass
                    .snapshots()
                    .iter()
                    .rfind(|s| s.song_frame <= target_u64)
                {
                    if landing.channels.iter().any(|c| c.memory.glissando) {
                        gliss_count += 1;
                    }
                    if landing.channels.iter().any(|c| c.memory.stacked_offset > 0) {
                        stacked_count += 1;
                    }
                    if landing.channels.iter().any(|c| c.memory.sliding) {
                        sliding_count += 1;
                    }
                    if landing
                        .channels
                        .iter()
                        .any(|c| c.memory.note_finetune.is_some())
                    {
                        finetune_count += 1;
                    }
                }

                let mut indexed = song.engine(rate, PlaybackMode::Pass, Some(&pass));
                let mut unindexed =
                    Engine::new(Arc::clone(&module), rate, PlaybackMode::Pass, None);
                indexed.seek_frame(target);
                unindexed.seek_frame(target);
                let mut vi = lighttracker_engine::EngineView::empty(module.channels());
                let mut vu = lighttracker_engine::EngineView::empty(module.channels());
                indexed.view_into(&mut vi);
                unindexed.view_into(&mut vu);
                assert_eq!(vi, vu);

                let mut il = vec![0.0_f32; 2_000];
                let mut ir = vec![0.0_f32; 2_000];
                let mut ul = vec![0.0_f32; 2_000];
                let mut ur = vec![0.0_f32; 2_000];
                indexed.render(&mut il, &mut ir, 2_000, 0)?;
                unindexed.render(&mut ul, &mut ur, 2_000, 0)?;
                assert_f32_bits_eq(&il, &ul, "state walk left");
                assert_f32_bits_eq(&ir, &ur, "state walk right");

                compare_tails(&module, rate, PlaybackMode::Pass, target, 600)?;
            }

            assert!(gliss_count >= 20, "glissando count={gliss_count}");
            if !outside_mode {
                assert!(stacked_count >= 20, "stacked_offset count={stacked_count}");
            } else {
                assert!(sliding_count >= 20, "sliding count={sliding_count}");
                assert!(finetune_count >= 20, "note_finetune count={finetune_count}");
            }
        }
        Ok(())
    }
}
