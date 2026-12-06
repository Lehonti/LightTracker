use std::error::Error;
use std::num::{NonZeroU8, NonZeroU32};
use std::sync::Mutex;

static SERIAL: Mutex<()> = Mutex::new(());

use lighttracker_engine::{
    Amplification, CELL_BYTES, ChannelCount, FrequencyModel, GAIN_DB_LEAST, GAIN_DB_MOST,
    GAIN_DB_NEUTRAL, GainError, GlobalVolume, INTERPOLATION_DEFAULT, Instrument, InstrumentParts,
    InterpolationMode, LoopSpan, MiddleCRate, Module, ModuleFormat, ModuleParts, NonEmptyVec,
    Parsed, Pattern, PatternRows, PlaybackMode, PlaybackRules, Sample, SampleLoop, SampleParts,
    SampleVolume, ScreamTrackerRuleOptions, Song, Tempo, Tuning, VibratoType, clamp_gain_db,
};

type TestResult = Result<(), Box<dyn Error>>;

fn build_pcm_song() -> Result<Song, Box<dyn Error>> {
    let mut data = Vec::with_capacity(64);
    for i in 0..64_u32 {
        let phase = f64::from(i) / 64.0 * core::f64::consts::TAU;
        #[expect(clippy::as_conversions, reason = "test PCM waveform table cast")]
        let s = (phase.sin() * 0.75 + (phase * 3.0).cos() * 0.2) as f32;
        data.push(s);
    }
    let nz64 = NonZeroU32::new(64).ok_or("nz64")?;
    let sample = Sample::new(SampleParts {
        name: Box::from("pcm"),
        data: data.into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: SampleLoop::Forward(LoopSpan::new(0, nz64)?),
        volume: SampleVolume::new(64.0)?,
        panning: Some(40),
        tuning: Tuning::Relative {
            relative_note: 0,
            finetune: 0,
        },
    })?;
    let inst = Instrument::new(InstrumentParts {
        name: Box::from("pcm-inst"),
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
    let channels = ChannelCount::new(2)?;
    let rows = PatternRows::new(32)?;
    let mut cells = vec![0_u8; 32 * 2 * CELL_BYTES];
    // Row 0: C-4 (pan 32) on ch 0, G-4 (pan 224) on ch 1.
    if let Some(c0) = cells.get_mut(0..CELL_BYTES) {
        c0.copy_from_slice(&[49, 1, 0, 0x08, 32]);
    }
    if let Some(c1) = cells.get_mut(CELL_BYTES..2 * CELL_BYTES) {
        c1.copy_from_slice(&[56, 1, 0, 0x08, 224]);
    }
    let pat = Pattern::new(rows, channels, cells.into_boxed_slice())?;
    let module = Module::new(ModuleParts {
        format: ModuleFormat::Xm,
        rules: PlaybackRules::fast_tracker(FrequencyModel::Linear),
        title: Box::from("gain-pcm"),
        tracker: Box::from("FastTracker v2.00"),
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

fn build_opl_song() -> Result<Song, Box<dyn Error>> {
    let sample = Sample::new(SampleParts {
        name: Box::from("opl"),
        data: Box::new([]),
        right_data: None,
        opl: Some([
            0x21, 0x21, 0x10, 0x00, 0xf2, 0xf2, 0x11, 0x11, 0x00, 0x00, 0x04,
        ]),
        loop_: SampleLoop::None,
        volume: SampleVolume::new(64.0)?,
        panning: None,
        tuning: Tuning::MiddleC {
            rate: MiddleCRate::new(8_363.0)?,
        },
    })?;
    let inst = Instrument::new(InstrumentParts {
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
    })?;
    let channels = ChannelCount::new(2)?;
    let rows = PatternRows::new(32)?;
    let mut cells = vec![0_u8; 32 * 2 * CELL_BYTES];
    if let Some(c0) = cells.get_mut(0..CELL_BYTES) {
        c0.copy_from_slice(&[49, 1, 0, 0, 0]);
    }
    if let Some(c1) = cells.get_mut(CELL_BYTES..2 * CELL_BYTES) {
        c1.copy_from_slice(&[53, 1, 0, 0, 0]);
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
        title: Box::from("gain-opl"),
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
fn gain_bounds_clamping_nan_refusal_and_negative_zero_bypass() -> TestResult {
    let _guard = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(GAIN_DB_LEAST.to_bits(), (-40.0_f64).to_bits());
    assert_eq!(GAIN_DB_NEUTRAL.to_bits(), 0.0_f64.to_bits());
    assert_eq!(GAIN_DB_MOST.to_bits(), 20.0_f64.to_bits());

    assert_eq!(clamp_gain_db(f64::NAN), Err(GainError::NotANumber));
    assert_eq!(
        clamp_gain_db(f64::NEG_INFINITY)?.to_bits(),
        (-40.0_f64).to_bits()
    );
    assert_eq!(clamp_gain_db(-100.0)?.to_bits(), (-40.0_f64).to_bits());
    assert_eq!(clamp_gain_db(-40.0)?.to_bits(), (-40.0_f64).to_bits());
    assert_eq!(clamp_gain_db(-0.0)?.to_bits(), 0.0_f64.to_bits());
    assert_eq!(clamp_gain_db(0.0)?.to_bits(), 0.0_f64.to_bits());
    assert_eq!(clamp_gain_db(20.0)?.to_bits(), 20.0_f64.to_bits());
    assert_eq!(clamp_gain_db(100.0)?.to_bits(), 20.0_f64.to_bits());
    assert_eq!(clamp_gain_db(f64::INFINITY)?.to_bits(), 20.0_f64.to_bits());

    let song = build_pcm_song()?;
    let mut eng = song.engine(48_000.0, PlaybackMode::Pass, None);
    assert_eq!(eng.gain_db().to_bits(), 0.0_f64.to_bits());

    eng.set_gain_db(-9.5)?;
    assert_eq!(eng.gain_db().to_bits(), (-9.5_f64).to_bits());
    assert_eq!(eng.set_gain_db(f64::NAN), Err(GainError::NotANumber));
    assert_eq!(eng.gain_db().to_bits(), (-9.5_f64).to_bits());

    eng.set_gain_db(f64::NEG_INFINITY)?;
    assert_eq!(eng.gain_db().to_bits(), (-40.0_f64).to_bits());
    eng.set_gain_db(f64::INFINITY)?;
    assert_eq!(eng.gain_db().to_bits(), 20.0_f64.to_bits());

    for sep in [0.0_f64, 50.0, 100.0, 165.0, 200.0] {
        let mut a = song.engine(48_000.0, PlaybackMode::Pass, None);
        let mut b = song.engine(48_000.0, PlaybackMode::Pass, None);
        a.set_stereo_separation(sep)?;
        b.set_stereo_separation(sep)?;
        b.set_gain_db(-0.0)?;
        assert_eq!(b.gain_db().to_bits(), 0.0_f64.to_bits());
        let mut al = [0.0_f32; 512];
        let mut ar = [0.0_f32; 512];
        let mut bl = [0.0_f32; 512];
        let mut br = [0.0_f32; 512];
        a.render(&mut al, &mut ar, 512, 0)?;
        b.render(&mut bl, &mut br, 512, 0)?;
        for (&x, &y) in al.iter().zip(bl.iter()) {
            assert_eq!(x.to_bits(), y.to_bits());
        }
        for (&x, &y) in ar.iter().zip(br.iter()) {
            assert_eq!(x.to_bits(), y.to_bits());
        }

        let mut ma = song.engine(48_000.0, PlaybackMode::Pass, None);
        let mut mb = song.engine(48_000.0, PlaybackMode::Pass, None);
        ma.set_stereo_separation(sep)?;
        mb.set_stereo_separation(sep)?;
        mb.set_gain_db(-0.0)?;
        let mut am = [0.0_f32; 512];
        let mut bm = [0.0_f32; 512];
        ma.render_mono(&mut am, 512, 0)?;
        mb.render_mono(&mut bm, 512, 0)?;
        for (&x, &y) in am.iter().zip(bm.iter()) {
            assert_eq!(x.to_bits(), y.to_bits());
        }
    }
    Ok(())
}

#[test]
fn mid_song_gain_change_matches_constant_gain_from_frame_k_onward() -> TestResult {
    let _guard = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for song in [build_pcm_song()?, build_opl_song()?] {
        let k = 731_usize;
        let m = 1_269_usize;
        for (sep, target_db) in [(100.0_f64, 6.0_f64), (45.0, -11.25), (170.0, 14.5)] {
            let mut switched = song.engine(48_000.0, PlaybackMode::Pass, None);
            let mut constant = song.engine(48_000.0, PlaybackMode::Pass, None);
            switched.set_stereo_separation(sep)?;
            constant.set_stereo_separation(sep)?;
            constant.set_gain_db(target_db)?;

            let mut sl = vec![0.0_f32; k + m];
            let mut sr = vec![0.0_f32; k + m];
            switched.render(&mut sl, &mut sr, k, 0)?;
            switched.set_gain_db(target_db)?;
            switched.render(&mut sl, &mut sr, m, k)?;

            let mut cl = vec![0.0_f32; k + m];
            let mut cr = vec![0.0_f32; k + m];
            constant.render(&mut cl, &mut cr, k + m, 0)?;

            for idx in k..(k + m) {
                assert_eq!(
                    sl.get(idx).copied().map(f32::to_bits),
                    cl.get(idx).copied().map(f32::to_bits),
                    "stereo left mismatch at frame {idx} (sep={sep}, db={target_db})"
                );
                assert_eq!(
                    sr.get(idx).copied().map(f32::to_bits),
                    cr.get(idx).copied().map(f32::to_bits),
                    "stereo right mismatch at frame {idx} (sep={sep}, db={target_db})"
                );
            }

            let mut m_sw = song.engine(48_000.0, PlaybackMode::Pass, None);
            let mut m_co = song.engine(48_000.0, PlaybackMode::Pass, None);
            m_sw.set_stereo_separation(sep)?;
            m_co.set_stereo_separation(sep)?;
            m_co.set_gain_db(target_db)?;
            let mut sm = vec![0.0_f32; k + m];
            let mut cm = vec![0.0_f32; k + m];
            m_sw.render_mono(&mut sm, k, 0)?;
            m_sw.set_gain_db(target_db)?;
            m_sw.render_mono(&mut sm, m, k)?;
            m_co.render_mono(&mut cm, k + m, 0)?;
            for idx in k..(k + m) {
                assert_eq!(
                    sm.get(idx).copied().map(f32::to_bits),
                    cm.get(idx).copied().map(f32::to_bits),
                    "mono mismatch at frame {idx} (sep={sep}, db={target_db})"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn explicit_default_options_match_default_engine_across_stereo_separations() -> TestResult {
    let _guard = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let songs = [("pcm", build_pcm_song()?), ("opl", build_opl_song()?)];
    let seps = [0.0_f64, 37.5, 100.0, 155.0, 200.0];
    let frames = 2_048_usize;

    for (label, song) in &songs {
        for &sep in &seps {
            for gain_arg in [GAIN_DB_NEUTRAL, -0.0_f64] {
                let mut base = song.engine(48_000.0, PlaybackMode::Pass, None);
                base.set_stereo_separation(sep)?;
                let mut named = song.engine_for_subsong(0, 48_000.0, PlaybackMode::Pass, None)?;
                named.set_stereo_separation(sep)?;
                named.set_gain_db(gain_arg)?;
                named.set_interpolation(INTERPOLATION_DEFAULT);
                assert_eq!(named.interpolation(), InterpolationMode::Linear);

                let mut bl = vec![0.0_f32; frames];
                let mut br = vec![0.0_f32; frames];
                let mut nl = vec![0.0_f32; frames];
                let mut nr = vec![0.0_f32; frames];
                base.render(&mut bl, &mut br, frames, 0)?;
                named.render(&mut nl, &mut nr, frames, 0)?;
                assert!(
                    bl.iter().any(|&v| v != 0.0) || br.iter().any(|&v| v != 0.0),
                    "{label} sep={sep}: premise requires non-zero audio"
                );
                for i in 0..frames {
                    assert_eq!(
                        bl.get(i).map(|v| v.to_bits()),
                        nl.get(i).map(|v| v.to_bits()),
                        "{label} sep={sep} gain={gain_arg} stereo L frame {i}"
                    );
                    assert_eq!(
                        br.get(i).map(|v| v.to_bits()),
                        nr.get(i).map(|v| v.to_bits()),
                        "{label} sep={sep} gain={gain_arg} stereo R frame {i}"
                    );
                }

                let mut bm_eng = song.engine(48_000.0, PlaybackMode::Pass, None);
                bm_eng.set_stereo_separation(sep)?;
                let mut nm_eng = song.engine_for_subsong(0, 48_000.0, PlaybackMode::Pass, None)?;
                nm_eng.set_stereo_separation(sep)?;
                nm_eng.set_gain_db(gain_arg)?;
                nm_eng.set_interpolation(InterpolationMode::Linear);
                let mut bm = vec![0.0_f32; frames];
                let mut nm = vec![0.0_f32; frames];
                bm_eng.render_mono(&mut bm, frames, 0)?;
                nm_eng.render_mono(&mut nm, frames, 0)?;
                for i in 0..frames {
                    assert_eq!(
                        bm.get(i).map(|v| v.to_bits()),
                        nm.get(i).map(|v| v.to_bits()),
                        "{label} sep={sep} gain={gain_arg} mono frame {i}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(feature = "test-api")]
mod observer_checks {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use lighttracker_engine::{
        FinishObserver, PassTimeline, SnapshotRestoreCounts, math_call_counts, pow,
        set_math_call_counting,
    };

    type Observed = Vec<(f64, f64, f64, f64)>;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn record_finish(
        song: &Song,
        pass: Option<&PassTimeline>,
        mode: PlaybackMode,
        sep: f64,
        db: f64,
        frames: usize,
        seek_to_frame: Option<f64>,
    ) -> Result<(Observed, SnapshotRestoreCounts, f64), Box<dyn Error>> {
        let mut eng = song.engine(48_000.0, mode, pass);
        eng.set_stereo_separation(sep)?;
        eng.set_gain_db(db)?;
        if let Some(target) = seek_to_frame {
            eng.seek_frame(target);
        }
        let restores = eng.snapshot_restore_counts();
        let gain_after = eng.gain_db();
        let log: Arc<Mutex<Observed>> = Arc::new(Mutex::new(Vec::with_capacity(frames)));
        let log_c = Arc::clone(&log);
        eng.set_finish_observer(Some(FinishObserver::new(move |al, ar, pl, pr| {
            if let Ok(mut g) = log_c.lock() {
                g.push((al, ar, pl, pr));
            }
        })));
        let mut l = vec![0.0_f32; frames];
        let mut r = vec![0.0_f32; frames];
        eng.render(&mut l, &mut r, frames, 0)?;
        let out = log.lock().map_err(|_| "lock")?.clone();
        Ok((out, restores, gain_after))
    }

    #[test]
    fn post_gain_and_post_stereo_pre_clip_are_bit_exact_on_pcm_opl_mid_song_and_seeks() -> TestResult
    {
        let _guard = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let songs = [("pcm", build_pcm_song()?), ("opl", build_opl_song()?)];
        let dbs = [-40.0_f64, -12.5, -6.0, 6.0, 20.0];
        let seps = [0.0_f64, 37.5, 100.0, 155.0, 200.0];
        let frames = 600_usize;

        for (label, song) in &songs {
            let pass = song.measure_pass(48_000.0);
            assert!(
                !pass.snapshots().is_empty(),
                "{label}: 32-row pass at 48 kHz must capture at least one periodic snapshot"
            );
            assert!(
                pass.snapshots().iter().any(|s| s.song_frame <= 100_000),
                "{label}: pass must hold a snapshot at or before frame 100_000"
            );

            for &sep in &seps {
                let scale = sep / 100.0;
                for seek_opt in [None, Some(2_400.0_f64), Some(100_000.0_f64)] {
                    let (base, base_restores, _) = record_finish(
                        song,
                        Some(&pass),
                        PlaybackMode::Pass,
                        sep,
                        0.0,
                        frames,
                        seek_opt,
                    )?;
                    if seek_opt == Some(100_000.0_f64) {
                        assert!(
                            base_restores.pass >= 1,
                            "{label} sep={sep}: seek_frame(100_000.0) must restore a periodic snapshot"
                        );
                    }
                    assert_eq!(base.len(), frames);
                    assert!(
                        base.iter().any(|&(al, ar, _, _)| al != 0.0 || ar != 0.0),
                        "{label} seek={seek_opt:?}: premise requires non-zero audio"
                    );
                    for &db in &dbs {
                        let factor = pow(10.0, db / 20.0);
                        let (got, got_restores, gain_after) = record_finish(
                            song,
                            Some(&pass),
                            PlaybackMode::Pass,
                            sep,
                            db,
                            frames,
                            seek_opt,
                        )?;
                        assert_eq!(gain_after.to_bits(), db.to_bits());
                        if seek_opt == Some(100_000.0_f64) {
                            assert!(
                                got_restores.pass >= 1,
                                "{label} sep={sep} db={db}: seek_frame(100_000.0) must restore a periodic snapshot"
                            );
                        }
                        assert_eq!(got.len(), frames);
                        for (idx, (&(bl, br, _, _), &(al, ar, pl, pr))) in
                            base.iter().zip(got.iter()).enumerate()
                        {
                            let exp_al = bl * factor;
                            let exp_ar = br * factor;
                            assert_eq!(
                                al.to_bits(),
                                exp_al.to_bits(),
                                "{label} sep={sep} db={db} seek={seek_opt:?} frame {idx}: after_gain_l mismatch"
                            );
                            assert_eq!(
                                ar.to_bits(),
                                exp_ar.to_bits(),
                                "{label} sep={sep} db={db} seek={seek_opt:?} frame {idx}: after_gain_r mismatch"
                            );
                            let (exp_pl, exp_pr) = if sep.to_bits() == 100.0_f64.to_bits() {
                                (exp_al, exp_ar)
                            } else {
                                let mid = (exp_al + exp_ar) / 2.0;
                                let side = (exp_al - exp_ar) / 2.0;
                                (mid + side * scale, mid - side * scale)
                            };
                            assert_eq!(
                                pl.to_bits(),
                                exp_pl.to_bits(),
                                "{label} sep={sep} db={db} seek={seek_opt:?} frame {idx}: pre_clip_l mismatch"
                            );
                            assert_eq!(
                                pr.to_bits(),
                                exp_pr.to_bits(),
                                "{label} sep={sep} db={db} seek={seek_opt:?} frame {idx}: pre_clip_r mismatch"
                            );
                        }
                    }
                }
            }

            for mode in [PlaybackMode::Pass, PlaybackMode::Loop] {
                let (with_snap, snap_counts, snap_gain) = record_finish(
                    song,
                    Some(&pass),
                    mode,
                    37.5,
                    -7.25,
                    frames,
                    Some(100_000.0),
                )?;
                let (without_snap, no_snap_counts, no_snap_gain) =
                    record_finish(song, None, mode, 37.5, -7.25, frames, Some(100_000.0))?;
                match mode {
                    PlaybackMode::Pass => assert!(snap_counts.pass >= 1),
                    PlaybackMode::Loop => assert!(snap_counts.loop_mode >= 1),
                }
                assert_eq!(no_snap_counts, SnapshotRestoreCounts::default());
                assert_eq!(snap_gain.to_bits(), (-7.25_f64).to_bits());
                assert_eq!(no_snap_gain.to_bits(), (-7.25_f64).to_bits());
                for (idx, (&(al1, ar1, pl1, pr1), &(al2, ar2, pl2, pr2))) in
                    with_snap.iter().zip(without_snap.iter()).enumerate()
                {
                    assert_eq!(al1.to_bits(), al2.to_bits(), "{label} {mode:?} al {idx}");
                    assert_eq!(ar1.to_bits(), ar2.to_bits(), "{label} {mode:?} ar {idx}");
                    assert_eq!(pl1.to_bits(), pl2.to_bits(), "{label} {mode:?} pl {idx}");
                    assert_eq!(pr1.to_bits(), pr2.to_bits(), "{label} {mode:?} pr {idx}");
                }
            }

            let mut eng = song.engine(48_000.0, PlaybackMode::Pass, None);
            let mut l = vec![0.0_f32; 400];
            let mut r = vec![0.0_f32; 400];
            eng.render(&mut l, &mut r, 200, 0)?;
            eng.set_gain_db(-7.25)?;
            let log: Arc<Mutex<Observed>> = Arc::new(Mutex::new(Vec::new()));
            let log_c = Arc::clone(&log);
            eng.set_finish_observer(Some(FinishObserver::new(move |al, ar, pl, pr| {
                if let Ok(mut g) = log_c.lock() {
                    g.push((al, ar, pl, pr));
                }
            })));
            eng.render(&mut l, &mut r, 200, 200)?;
            let mid_got = log.lock().map_err(|_| "lock")?.clone();
            let (base400, _, _) =
                record_finish(song, Some(&pass), PlaybackMode::Pass, 100.0, 0.0, 400, None)?;
            let factor = pow(10.0, -7.25 / 20.0);
            for (idx, (&(bl, br, _, _), &(al, ar, pl, pr))) in
                base400.iter().skip(200).zip(mid_got.iter()).enumerate()
            {
                assert_eq!(al.to_bits(), (bl * factor).to_bits(), "{label} mid {idx}");
                assert_eq!(ar.to_bits(), (br * factor).to_bits(), "{label} mid {idx}");
                assert_eq!(pl.to_bits(), (bl * factor).to_bits(), "{label} mid {idx}");
                assert_eq!(pr.to_bits(), (br * factor).to_bits(), "{label} mid {idx}");
            }

            eng.seek(0, 1);
            assert_eq!(eng.gain_db().to_bits(), (-7.25_f64).to_bits());
        }
        Ok(())
    }

    #[test]
    fn corpus_frame_witness_proves_gain_precedes_stereo_separation() -> TestResult {
        let _guard = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let corpus_dir = repo_root().join("target/corpus");
        let mut names: Vec<String> = fs::read_dir(&corpus_dir)?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort_unstable();
        let ref_name = names
            .iter()
            .find(|n| n.contains("showcase-stereo") || n.contains("showcase-lead"))
            .or_else(|| names.first())
            .ok_or("empty target/corpus")?;
        let bytes = fs::read(corpus_dir.join(ref_name))?;
        let song = Song::open(&bytes)?;
        let pass = song.measure_pass(48_000.0);

        let db = -7.3_f64;
        let sep = 37.0_f64;
        let scale = sep / 100.0;
        let factor = pow(10.0, db / 20.0);
        let frames = 4_096_usize;

        let (base, _, _) = record_finish(
            &song,
            Some(&pass),
            PlaybackMode::Pass,
            100.0,
            0.0,
            frames,
            None,
        )?;
        let (actual, _, _) = record_finish(
            &song,
            Some(&pass),
            PlaybackMode::Pass,
            sep,
            db,
            frames,
            None,
        )?;

        let mut witness_count = 0_usize;
        for (&(bl, br, _, _), &(al, ar, pl, pr)) in base.iter().zip(actual.iter()) {
            let gain_first_l = bl * factor;
            let gain_first_r = br * factor;
            let mid_g = (gain_first_l + gain_first_r) / 2.0;
            let side_g = (gain_first_l - gain_first_r) / 2.0;
            let pre_gain_first_l = mid_g + side_g * scale;
            let pre_gain_first_r = mid_g - side_g * scale;

            assert_eq!(al.to_bits(), gain_first_l.to_bits());
            assert_eq!(ar.to_bits(), gain_first_r.to_bits());
            assert_eq!(pl.to_bits(), pre_gain_first_l.to_bits());
            assert_eq!(pr.to_bits(), pre_gain_first_r.to_bits());

            let mid_s = (bl + br) / 2.0;
            let side_s = (bl - br) / 2.0;
            let pre_stereo_first_l = (mid_s + side_s * scale) * factor;
            let pre_stereo_first_r = (mid_s - side_s * scale) * factor;
            if pre_gain_first_l.to_bits() != pre_stereo_first_l.to_bits()
                || pre_gain_first_r.to_bits() != pre_stereo_first_r.to_bits()
            {
                witness_count += 1;
            }
        }
        assert!(
            witness_count > 0,
            "corpus {ref_name}: expected at least one frame where gain-then-stereo and stereo-then-gain differ in IEEE-754 bits"
        );
        Ok(())
    }

    #[test]
    fn pow_is_computed_once_on_set_gain_db_and_skipped_at_zero() -> TestResult {
        let _guard = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // After row 0 triggers, S3M Amiga-period OPL2 playback makes zero pow calls.
        let opl_song = build_opl_song()?;
        let mut eng = opl_song.engine(48_000.0, PlaybackMode::Pass, None);
        let mut warm_l = [0.0_f32; 16];
        let mut warm_r = [0.0_f32; 16];
        eng.render(&mut warm_l, &mut warm_r, 16, 0)?;

        set_math_call_counting(true);

        let [p0, _, _, _] = math_call_counts();
        eng.set_gain_db(0.0)?;
        eng.set_gain_db(-0.0)?;
        let [p1, _, _, _] = math_call_counts();

        eng.set_gain_db(6.0)?;
        let [p2, _, _, _] = math_call_counts();

        let mut l = [0.0_f32; 1_024];
        let mut r = [0.0_f32; 1_024];
        eng.render(&mut l, &mut r, 1_024, 0)?;
        let [p3, _, _, _] = math_call_counts();

        let mut mono = [0.0_f32; 1_024];
        eng.render_mono(&mut mono, 1_024, 0)?;
        let [p4, _, _, _] = math_call_counts();

        set_math_call_counting(false);

        assert_eq!(p1, p0, "0.0 and -0.0 must not call pow");
        assert_eq!(p2, p1 + 1, "non-zero set_gain_db must call pow once");
        assert!(
            l.iter().any(|&v| v != 0.0),
            "premise: stereo render at non-zero gain produced non-zero OPL2 audio"
        );
        assert!(
            mono.iter().any(|&v| v != 0.0),
            "premise: mono render at non-zero gain produced non-zero OPL2 audio"
        );
        assert_eq!(
            p3, p2,
            "rendering frames at non-zero gain must not call pow"
        );
        assert_eq!(
            p4, p2,
            "rendering mono frames at non-zero gain must not call pow"
        );

        // Mono applies gain factor once (not squared).
        let song = build_pcm_song()?;
        let mut m0 = song.engine(48_000.0, PlaybackMode::Pass, None);
        let mut m6 = song.engine(48_000.0, PlaybackMode::Pass, None);
        m6.set_gain_db(6.0)?;
        let b0: Arc<Mutex<Vec<f64>>> = Arc::new(Mutex::new(Vec::new()));
        let b6: Arc<Mutex<Vec<f64>>> = Arc::new(Mutex::new(Vec::new()));
        let b0c = Arc::clone(&b0);
        let b6c = Arc::clone(&b6);
        m0.set_finish_observer(Some(FinishObserver::new(move |al, _, _, _| {
            if let Ok(mut g) = b0c.lock() {
                g.push(al);
            }
        })));
        m6.set_finish_observer(Some(FinishObserver::new(move |al, _, _, _| {
            if let Ok(mut g) = b6c.lock() {
                g.push(al);
            }
        })));
        let mut out0 = [0.0_f32; 256];
        let mut out6 = [0.0_f32; 256];
        m0.render_mono(&mut out0, 256, 0)?;
        m6.render_mono(&mut out6, 256, 0)?;
        let factor = pow(10.0, 6.0 / 20.0);
        let v0 = b0.lock().map_err(|_| "lock")?.clone();
        let v6 = b6.lock().map_err(|_| "lock")?.clone();
        assert_eq!(v0.len(), 256);
        assert_eq!(v6.len(), 256);
        assert!(v0.iter().any(|&v| v != 0.0));
        for (&a, &b) in v0.iter().zip(v6.iter()) {
            assert_eq!(b.to_bits(), (a * factor).to_bits());
        }
        Ok(())
    }
}
