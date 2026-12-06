#![forbid(unsafe_code)]

use std::f64::consts::PI;

use lighttracker_engine::{
    ImpulseExtensions, ImpulseFilterRule, ImpulsePan, ModuleFormat, OutOfRangeTempo, ParseWarning,
    PlayAs, Song, TICK_SECONDS_AT_ONE_BPM, f64_to_f32, parse_module_with,
};
use lighttracker_fixtures::it_families::{ItFamily, it_families};
use lighttracker_fixtures::it_writer::{
    ItBits, ItCell, ItFlags, ItInstrument, ItLoop, ItPattern, ItSample, ItSong, write_it,
};
use lighttracker_fixtures::libopenmpt::{
    COMPARE_RATE, COMPARE_RATE_F64, Comparison, PitchAgreement, compare_bytes_with_libopenmpt,
    compare_renders, compare_with_libopenmpt, engine_render, engine_render_format_bytes, level_db,
    render_tracker, rendered_frames_at,
};
use lighttracker_fixtures::primitives::{f64_to_usize_trunc, round_i32, usize_to_f64};
use lighttracker_fixtures::song::Measure;

const MOST_LEVEL_DB: f64 = 1.0;
const LEAST_CORRELATION: f64 = 0.99;
const LEAST_PITCH_AGREEMENT: f64 = 0.9;
const LEAST_SOUNDING_TICKS: usize = 20;

fn shortfalls(family: &ItFamily, measured: Comparison) -> Vec<String> {
    let mut found = Vec::new();
    for (side, measures) in [("left", measured.left), ("right", measured.right)] {
        let abs_db = measures.level_db.abs();
        if abs_db.is_nan() || abs_db > MOST_LEVEL_DB {
            found.push(format!(
                "{side} level {:.2} dB from libopenmpt's",
                measures.level_db
            ));
        }
        if family.measure != Measure::Pitch
            && (measures.correlation.is_nan() || measures.correlation < LEAST_CORRELATION)
        {
            found.push(format!(
                "{side} envelope correlation {:.4}",
                measures.correlation
            ));
        }
    }
    if family.measure != Measure::Envelope {
        let PitchAgreement { sounding, agreeing } = measured.pitch;
        if sounding < LEAST_SOUNDING_TICKS {
            found.push(format!("only {sounding} ticks sound"));
        } else if usize_to_f64(agreeing) / usize_to_f64(sounding) < LEAST_PITCH_AGREEMENT {
            found.push(format!("{agreeing} of {sounding} ticks agree in pitch"));
        }
    }
    found
}

fn find_family(name: &str) -> Result<ItFamily, String> {
    it_families()
        .into_iter()
        .find(|each| each.name == name)
        .ok_or_else(|| format!("no family is named {name}"))
}

fn assert_crafted_family(name: &str) -> Result<(), String> {
    let family = find_family(name)?;
    let bytes = write_it(&family.song);
    let measured = compare_bytes_with_libopenmpt(&bytes, ModuleFormat::It)?;
    let issues = shortfalls(&family, measured);
    assert!(issues.is_empty(), "{name}: {issues:?}");
    Ok(())
}

fn assert_flag_witness(
    flag_name: &str,
    family_name: &str,
    flip: impl FnOnce(&mut ItFlags),
) -> Result<(), String> {
    let witness = find_family(family_name)?;
    let original_bytes = write_it(&witness.song);
    let mut flipped_song = witness.song.clone();
    flip(&mut flipped_song.flags);
    assert_ne!(
        flipped_song.flags, witness.song.flags,
        "premise: {flag_name} actually flipped"
    );
    let flipped_bytes = write_it(&flipped_song);
    let measured = compare_renders(
        &engine_render_format_bytes(&flipped_bytes, ModuleFormat::It, COMPARE_RATE_F64)?,
        &render_tracker(&original_bytes, COMPARE_RATE)?,
    );
    let issues = shortfalls(&witness, measured);
    assert!(
        !issues.is_empty(),
        "flipping {flag_name} on '{family_name}' should diverge from libopenmpt"
    );
    Ok(())
}

fn assert_auto_vibrato_witness(family_name: &str) -> Result<(), String> {
    let witness = find_family(family_name)?;
    let original_bytes = write_it(&witness.song);
    let mut still_song = witness.song.clone();
    for sample in &mut still_song.samples {
        if let Some(vib) = &mut sample.vibrato {
            vib.depth = 0;
        }
    }
    let still_bytes = write_it(&still_song);
    let measured = compare_renders(
        &engine_render_format_bytes(&still_bytes, ModuleFormat::It, COMPARE_RATE_F64)?,
        &render_tracker(&original_bytes, COMPARE_RATE)?,
    );
    let issues = shortfalls(&witness, measured);
    assert!(
        !issues.is_empty(),
        "zeroing auto-vibrato depth on '{family_name}' should diverge from libopenmpt"
    );
    Ok(())
}

macro_rules! it_family_tests {
    ($($fn_name:ident => $family_name:literal),+ $(,)?) => {
        $(
            #[test]
            fn $fn_name() -> Result<(), String> {
                assert_crafted_family($family_name)
            }
        )+

        #[test]
        fn it_crafted_covers_every_family_in_it_families() {
            let expected = [$($family_name),+];
            let actual: Vec<String> = it_families().into_iter().map(|f| f.name).collect();
            assert_eq!(actual.len(), expected.len());
            assert_eq!(actual, expected);
        }
    };
}

it_family_tests! {
    it_crafted_volume_slides => "volume slides",
    it_crafted_portamento => "portamento",
    it_crafted_portamento_amiga_slides => "portamento, Amiga slides",
    it_crafted_tone_portamento => "tone portamento",
    it_crafted_tone_portamento_compatible_gxx => "tone portamento, compatible Gxx",
    it_crafted_vibrato => "vibrato",
    it_crafted_vibrato_old_effects => "vibrato, old effects",
    it_crafted_arpeggio => "arpeggio",
    it_crafted_tremor => "tremor",
    it_crafted_vibrato_and_tone_portamento_beside_volume_slides => "vibrato and tone portamento beside volume slides",
    it_crafted_channel_volume => "channel volume",
    it_crafted_sample_offset => "sample offset",
    it_crafted_panning => "panning",
    it_crafted_retrigger => "retrigger",
    it_crafted_tremolo => "tremolo",
    it_crafted_tempo_and_speed => "tempo and speed",
    it_crafted_global_volume => "global volume",
    it_crafted_note_delay_cut_pattern_delay_and_loop => "note delay, cut, pattern delay and loop",
    it_crafted_volume_column => "volume column",
    it_crafted_volume_column_pitch_slides_portamento_and_vibrato => "volume column pitch slides, portamento and vibrato",
    it_crafted_volume_envelope_sustain_note_off_and_fade => "volume envelope, sustain, note off and fade",
    it_crafted_pan_envelope_and_pitch_pan_separation => "pan envelope and pitch-pan separation",
    it_crafted_pitch_envelope => "pitch envelope",
    it_crafted_new_note_actions_duplicate_checks_and_s7x => "new note actions, duplicate checks and S7x",
    it_crafted_filter_cutoff_resonance_and_zxx => "filter: cutoff, resonance and Zxx",
    it_crafted_filter_envelope => "filter envelope",
    it_crafted_auto_vibrato => "auto-vibrato",
    it_crafted_auto_vibrato_square_and_ramp_waves => "auto-vibrato, square and ramp waves",
    it_crafted_panbrello => "panbrello",
    it_crafted_sustain_loop => "sustain loop",
    it_crafted_compressed_samples => "compressed samples",
    it_crafted_surround => "surround",
    it_crafted_64_channels => "64 channels",
    it_crafted_envelope_carry_through_pool_notes => "envelope carry through notes that send the voice to the pool",
    it_crafted_envelope_carry_note_after_cut => "envelope carry, a note after a note cut",
    it_crafted_lone_instrument_after_envelope_ended_on_0 => "a lone instrument after the envelope ended on 0",
    it_crafted_tone_portamento_after_fade_out => "tone portamento after the note faded out",
    it_crafted_retrigger_after_fade_out => "retrigger after the note faded out",
    it_crafted_retrigger_keeps_slid_pitch => "retrigger keeps a slid pitch",
    it_crafted_retrigger_keeps_envelope_going => "retrigger keeps the envelope going",
    it_crafted_retrigger_after_note_off => "retrigger after a note off",
    it_crafted_sample_offset_beside_note_on_empty_key => "sample offset beside a note on an empty key",
    it_crafted_note_after_key_on_empty_sample => "a note after a key on a sample without frames",
    it_crafted_key_past_file_samples => "a key past the samples the file holds",
    it_crafted_note_off_after_s78 => "a note off after S78 turned on an envelope the instrument leaves off",
    it_crafted_tone_portamento_to_sounding_note_beside_pitch_slide => "tone portamento to the sounding note beside a pitch slide",
    it_crafted_note_off_with_other_instrument_old_effects => "a note off with another instrument, old effects",
}

#[test]
fn it_flag_witness_linear_slides() -> Result<(), String> {
    assert_flag_witness("linearSlides", "portamento, Amiga slides", |flags| {
        flags.linear_slides = !flags.linear_slides;
    })
}

#[test]
fn it_flag_witness_old_effects() -> Result<(), String> {
    assert_flag_witness("oldEffects", "vibrato, old effects", |flags| {
        flags.old_effects = !flags.old_effects;
    })
}

#[test]
fn it_flag_witness_compatible_gxx() -> Result<(), String> {
    assert_flag_witness(
        "compatibleGxx",
        "tone portamento, compatible Gxx",
        |flags| {
            flags.compatible_gxx = !flags.compatible_gxx;
        },
    )
}

#[test]
fn it_auto_vibrato_witness_sine() -> Result<(), String> {
    assert_auto_vibrato_witness("auto-vibrato")
}

#[test]
fn it_auto_vibrato_witness_square_and_ramp() -> Result<(), String> {
    assert_auto_vibrato_witness("auto-vibrato, square and ramp waves")
}

const DECISION_ROWS: usize = 8;
const DECISION_SPEED: usize = 2;
const FADE_FRAMES: usize = 4_800;

fn sine_32_f32() -> Vec<f32> {
    (0..32_usize)
        .map(|frame| {
            let v = round_i32(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            f64_to_f32(f64::from(v) / 128.0)
        })
        .collect()
}

fn song_at_tempo(tempo: u8) -> Vec<u8> {
    write_it(&ItSong {
        speed: 2,
        tempo,
        orders: vec![0, 255],
        patterns: vec![ItPattern {
            rows: 8,
            cells: vec![vec![Some(ItCell {
                note: Some(60),
                instrument: Some(1),
                ..ItCell::default()
            })]],
        }],
        samples: vec![ItSample {
            name: Some(String::from("tone")),
            frames: sine_32_f32(),
            bits: ItBits::Eight,
            c5_speed: 8_363,
            volume: 64,
            loop_: Some(ItLoop {
                start: 0,
                end: 32,
                ping_pong: false,
            }),
            ..ItSample::default()
        }],
        ..ItSong::default()
    })
}

fn tick_frames(tempo: u8) -> usize {
    f64_to_usize_trunc((TICK_SECONDS_AT_ONE_BPM * COMPARE_RATE_F64) / f64::from(tempo))
}

fn played(bytes: &[u8], play_as: PlayAs) -> Result<(usize, Vec<ParseWarning>), String> {
    let song = Song::open_with(bytes, play_as)
        .map_err(|err| format!("the written song is refused: {err:?}"))?;
    let frames =
        usize::try_from(song.measure_pass(COMPARE_RATE_F64).frames()).map_err(|e| e.to_string())?;
    Ok((frames, song.warnings().to_vec()))
}

#[test]
fn it_decision_header_tempo_20_plays_at_20_where_libopenmpt_plays_31() -> Result<(), String> {
    let bytes = song_at_tempo(20);
    let (ours_frames, ours_warnings) = played(&bytes, PlayAs::Tracker)?;
    assert!(ours_warnings.is_empty());
    assert_eq!(
        ours_frames,
        DECISION_ROWS * DECISION_SPEED * tick_frames(20)
    );

    let theirs_frames = rendered_frames_at(&bytes, COMPARE_RATE)?
        .checked_sub(FADE_FRAMES)
        .ok_or_else(|| String::from("short libopenmpt render"))?;
    assert_eq!(
        theirs_frames,
        DECISION_ROWS * DECISION_SPEED * tick_frames(31)
    );

    let (openmpt_frames, openmpt_warnings) = played(&bytes, PlayAs::Openmpt)?;
    assert!(openmpt_warnings.is_empty());
    assert_eq!(
        openmpt_frames,
        DECISION_ROWS * DECISION_SPEED * tick_frames(31)
    );
    Ok(())
}

#[test]
fn it_decision_header_tempo_0_plays_at_125_warned_where_libopenmpt_plays_31_unwarned()
-> Result<(), String> {
    let bytes = song_at_tempo(0);
    let (ours_frames, ours_warnings) = played(&bytes, PlayAs::Tracker)?;
    assert_eq!(
        ours_warnings,
        [ParseWarning::TempoOutOfRange {
            tempo: OutOfRangeTempo::new(0).map_err(|e| e.to_string())?,
        }]
    );
    assert_eq!(
        ours_frames,
        DECISION_ROWS * DECISION_SPEED * tick_frames(125)
    );

    let theirs_frames = rendered_frames_at(&bytes, COMPARE_RATE)?
        .checked_sub(FADE_FRAMES)
        .ok_or_else(|| String::from("short libopenmpt render"))?;
    assert_eq!(
        theirs_frames,
        DECISION_ROWS * DECISION_SPEED * tick_frames(31)
    );

    let (openmpt_frames, openmpt_warnings) = played(&bytes, PlayAs::Openmpt)?;
    assert!(openmpt_warnings.is_empty());
    assert_eq!(
        openmpt_frames,
        DECISION_ROWS * DECISION_SPEED * tick_frames(31)
    );
    Ok(())
}

#[test]
fn it_decision_openmpt_mode_default_pan_100_hard_right_on_sample_and_center_on_instrument()
-> Result<(), String> {
    let sine = sine_32_f32();
    let sample_pan_bytes = write_it(&ItSong {
        speed: 6,
        tempo: 125,
        orders: vec![0, 255],
        patterns: vec![ItPattern {
            rows: 8,
            cells: vec![vec![Some(ItCell {
                note: Some(60),
                instrument: Some(1),
                ..ItCell::default()
            })]],
        }],
        samples: vec![ItSample {
            name: Some(String::from("pan100")),
            frames: sine.clone(),
            bits: ItBits::Eight,
            c5_speed: 8_363,
            volume: 64,
            pan: Some(100),
            loop_: Some(ItLoop {
                start: 0,
                end: 32,
                ping_pong: false,
            }),
            ..ItSample::default()
        }],
        ..ItSong::default()
    });
    let inst_pan_bytes = write_it(&ItSong {
        flags: ItFlags {
            stereo: true,
            instruments: true,
            linear_slides: true,
            ..ItFlags::default()
        },
        speed: 6,
        tempo: 125,
        orders: vec![0, 255],
        patterns: vec![ItPattern {
            rows: 8,
            cells: vec![vec![Some(ItCell {
                note: Some(60),
                instrument: Some(1),
                ..ItCell::default()
            })]],
        }],
        samples: vec![ItSample {
            name: Some(String::from("tone")),
            frames: sine,
            bits: ItBits::Eight,
            c5_speed: 8_363,
            volume: 64,
            loop_: Some(ItLoop {
                start: 0,
                end: 32,
                ping_pong: false,
            }),
            ..ItSample::default()
        }],
        instruments: vec![ItInstrument {
            name: Some(String::from("pan100")),
            pan: Some(100),
            ..ItInstrument::default()
        }],
        ..ItSong::default()
    });

    let smp_openmpt =
        parse_module_with(&sample_pan_bytes, PlayAs::Openmpt).map_err(|e| format!("{e:?}"))?;
    let inst_openmpt =
        parse_module_with(&inst_pan_bytes, PlayAs::Openmpt).map_err(|e| format!("{e:?}"))?;
    let smp_mod = smp_openmpt.module();
    let inst_mod = inst_openmpt.module();

    let smp_imp = smp_mod
        .impulse()
        .ok_or_else(|| String::from("missing sample impulse parts"))?;
    assert_eq!(
        smp_imp
            .samples()
            .first()
            .and_then(|s| s.parts().pan)
            .map(ImpulsePan::get),
        Some(64)
    );
    let inst_imp = inst_mod
        .impulse()
        .ok_or_else(|| String::from("missing instrument impulse parts"))?;
    let inst_pan = inst_imp
        .instruments()
        .and_then(<[_]>::first)
        .and_then(Option::as_ref)
        .and_then(|inst| inst.parts().pan)
        .map(ImpulsePan::get);
    assert_eq!(inst_pan, Some(32));

    let smp_pcm = engine_render(smp_mod, COMPARE_RATE_F64)?;
    let their_smp = render_tracker(&sample_pan_bytes, COMPARE_RATE)?;
    assert!(
        level_db(&smp_pcm.right) - level_db(&smp_pcm.left) > 20.0
            && level_db(&their_smp.right) - level_db(&their_smp.left) > 20.0,
        "sample pan 100 is hard right"
    );

    let inst_cmp = compare_with_libopenmpt(&inst_pan_bytes, inst_mod)?;
    assert!(
        inst_cmp.left.correlation >= 0.99 && inst_cmp.right.correlation >= 0.99,
        "inst pan 100 corr {}/{}",
        inst_cmp.left.correlation,
        inst_cmp.right.correlation
    );
    assert!(
        inst_cmp.left.level_db.abs() <= 1.0 && inst_cmp.right.level_db.abs() <= 1.0,
        "inst pan 100 level {}/{}",
        inst_cmp.left.level_db,
        inst_cmp.right.level_db
    );
    Ok(())
}

#[test]
fn it_decision_openmpt_mode_s9e_s9f_play_forward_and_backward_unwarned() -> Result<(), String> {
    let ramp: Vec<f32> = (0..4_000_usize)
        .map(|i| {
            let idx = usize_to_f64(i);
            f64_to_f32(((idx / 3_999.0) * ((2.0 * PI * idx) / 16.0).sin()) * 0.8)
        })
        .collect();
    let bytes = write_it(&ItSong {
        speed: 6,
        tempo: 125,
        orders: vec![0, 255],
        patterns: vec![ItPattern {
            rows: 16,
            cells: vec![
                vec![Some(ItCell {
                    note: Some(60),
                    instrument: Some(1),
                    command: Some(('S', 0x9f)),
                    ..ItCell::default()
                })],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                vec![Some(ItCell {
                    command: Some(('S', 0x9e)),
                    ..ItCell::default()
                })],
            ],
        }],
        samples: vec![ItSample {
            name: Some(String::from("ramp")),
            frames: ramp,
            bits: ItBits::Eight,
            c5_speed: 8_363,
            volume: 64,
            ..ItSample::default()
        }],
        ..ItSong::default()
    });

    let tracker_read = parse_module_with(&bytes, PlayAs::Tracker).map_err(|e| format!("{e:?}"))?;
    let openmpt_read = parse_module_with(&bytes, PlayAs::Openmpt).map_err(|e| format!("{e:?}"))?;
    assert!(
        tracker_read
            .warnings()
            .iter()
            .any(|w| matches!(w, ParseWarning::EffectNotPlayed { .. }))
    );
    assert!(
        openmpt_read.warnings().is_empty(),
        "unexpected warnings: {:?}",
        openmpt_read.warnings()
    );
    assert_eq!(
        openmpt_read.module().rules().impulse_extensions,
        ImpulseExtensions::Openmpt
    );

    let cmp = compare_with_libopenmpt(&bytes, openmpt_read.module())?;
    assert!(
        cmp.left.correlation >= 0.99 && cmp.right.correlation >= 0.99,
        "S9F/S9E corr {}/{}",
        cmp.left.correlation,
        cmp.right.correlation
    );
    assert!(
        cmp.left.level_db.abs() <= 1.0 && cmp.right.level_db.abs() <= 1.0,
        "S9F/S9E level {}/{}",
        cmp.left.level_db,
        cmp.right.level_db
    );
    Ok(())
}

#[test]
fn it_decision_openmpt_mode_modplug_marked_filtered_it_uses_modplug_filter() -> Result<(), String> {
    let saw: Vec<f32> = (0..64_usize)
        .map(|i| f64_to_f32(((usize_to_f64(i) / 32.0) - 1.0) * 0.75))
        .collect();
    let mut bytes = write_it(&ItSong {
        flags: ItFlags {
            stereo: true,
            instruments: true,
            linear_slides: true,
            ..ItFlags::default()
        },
        speed: 6,
        tempo: 125,
        mix_volume: 48,
        orders: vec![0, 255],
        patterns: vec![ItPattern {
            rows: 8,
            cells: vec![vec![Some(ItCell {
                note: Some(60),
                instrument: Some(1),
                ..ItCell::default()
            })]],
        }],
        samples: vec![ItSample {
            name: Some(String::from("saw")),
            frames: saw,
            bits: ItBits::Eight,
            c5_speed: 8_363,
            volume: 64,
            loop_: Some(ItLoop {
                start: 0,
                end: 64,
                ping_pong: false,
            }),
            ..ItSample::default()
        }],
        instruments: vec![ItInstrument {
            name: Some(String::from("filt")),
            filter_cutoff: Some(64),
            filter_resonance: Some(96),
            ..ItInstrument::default()
        }],
        ..ItSong::default()
    });
    let cmwt = bytes
        .get_mut(42..44)
        .ok_or_else(|| String::from("cmwt offset out of bounds"))?;
    cmwt.copy_from_slice(&[0x02, 0x02]);

    let tracker_read = parse_module_with(&bytes, PlayAs::Tracker).map_err(|e| format!("{e:?}"))?;
    let openmpt_read = parse_module_with(&bytes, PlayAs::Openmpt).map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        tracker_read.module().rules().impulse_filter,
        ImpulseFilterRule::ImpulseTracker
    );
    assert_eq!(
        openmpt_read.module().rules().impulse_filter,
        ImpulseFilterRule::ModPlug
    );

    let cmp = compare_with_libopenmpt(&bytes, openmpt_read.module())?;
    assert!(
        cmp.left.correlation >= 0.99 && cmp.right.correlation >= 0.99,
        "ModPlug IT corr {}/{}",
        cmp.left.correlation,
        cmp.right.correlation
    );
    assert!(
        cmp.left.level_db.abs() <= 1.0 && cmp.right.level_db.abs() <= 1.0,
        "ModPlug IT level {}/{}",
        cmp.left.level_db,
        cmp.right.level_db
    );
    Ok(())
}
