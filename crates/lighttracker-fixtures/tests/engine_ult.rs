#![forbid(unsafe_code)]

use std::f64::consts::PI;
use std::num::{NonZeroU8, NonZeroU32};
use std::sync::Arc;

use lighttracker_engine::{
    CELL_BYTES, CellField, Effect, EngineView, FilePart, FormatRefusal, InstrumentPart,
    InvalidSampleLoopLength, LoopKind, LoopName, MiddleCRate, Module, ModuleError, ModuleFormat,
    OffsetPastLoop, PAN64_FIRST, ParseWarning, Parsed, Pattern, PatternCellCount, PatternPart,
    PlaybackMode, PlaybackRules, SCREAM_TRACKER_PERIODS, SampleIndex, SampleLoop, SamplePart,
    SampleVolumeRule, Song, Tuning, UltError, UltField, UltRefusal, f64_to_f32, parse_module,
    parse_ult, round_half_up,
};
use lighttracker_fixtures::commands::{alternate_ult_pan_of, pan_of_nibble};
use lighttracker_fixtures::libopenmpt::{
    AfterTheEnd, COMPARE_RATE, COMPARE_RATE_F64, Comparison, PitchAgreement, TICK_FRAMES,
    cents_above, cents_apart_by_tick, cents_by_tick, compare_with_libopenmpt, engine_render,
    held_pitches, peaks_after_the_end, render_tracker, short_square_wave, tone_frequency,
};
use lighttracker_fixtures::primitives::{low_u8_usize, round_i32, usize_to_f64};
use lighttracker_fixtures::s3m_song::note;
use lighttracker_fixtures::song::{CellAt, Family, Measure, pattern_of, with_module_parts};
use lighttracker_fixtures::ult_families::ult_families;
use lighttracker_fixtures::ult_raw::{
    NO_COMMAND, RawUltFile, RawUltSample, UltEntry, UltStored, raw_ult,
};
use lighttracker_fixtures::ult_song::{
    UltSong, ult_instrument_of, ult_instrument_of_loop, ult_song_of,
};
use lighttracker_fixtures::ult_writer::write_ult;

const ARPEGGIO_MOST_CENTS: f64 = 0.05;
const ARPEGGIO_ROWS: usize = 16;

fn sine_wave(frames: usize, cycle: f64) -> Vec<f32> {
    (0..frames)
        .map(|frame| {
            let level = round_i32(64.0 * ((2.0 * PI * usize_to_f64(frame)) / cycle).sin());
            if level == 0 {
                0.0
            } else {
                f64_to_f32(f64::from(level) / 128.0)
            }
        })
        .collect()
}

fn assert_ult_arpeggio(rate: f64, note_byte: u8, xy: u8) -> Result<(), String> {
    let sine = sine_wave(3200, 16.0);
    let mut cells: Vec<CellAt> = (0..ARPEGGIO_ROWS)
        .map(|row| {
            let row_u16 = u16::try_from(row).unwrap_or(0);
            (
                row_u16,
                0,
                if row == 0 { note_byte } else { 0 },
                if row == 0 { 1 } else { 0 },
                0,
                Effect::Arpeggio.as_u8(),
                xy,
            )
        })
        .collect();
    cells.push((
        u16::try_from(ARPEGGIO_ROWS).unwrap_or(16),
        0,
        0,
        0,
        0,
        Effect::PatternBreak.as_u8(),
        0,
    ));
    let bytes = write_ult(&ult_song_of(UltSong {
        patterns: vec![pattern_of(64, 1, &cells)?],
        orders: vec![0],
        instruments: vec![ult_instrument_of("", &sine, LoopKind::Forward, rate)?],
        pans: vec![7],
    })?)?;
    let parsed = parse_module(&bytes).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let ours = engine_render(parsed.module(), COMPARE_RATE_F64)?;
    let theirs = render_tracker(&bytes, COMPARE_RATE)?;
    let apart = cents_apart_by_tick(
        &ours.left,
        &theirs.left,
        6,
        ARPEGGIO_ROWS * 6 - 1,
        TICK_FRAMES,
    )?;
    assert!(
        apart.iter().all(|&cents| cents.abs() < ARPEGGIO_MOST_CENTS),
        "cents apart by tick: {}",
        apart
            .iter()
            .map(|c| format!("{c:.3}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(())
}

#[test]
fn ult_arpeggio_47_on_d5_at_8363_hz() -> Result<(), String> {
    assert_ult_arpeggio(8363.0, note(5, 2), 0x47)
}

#[test]
fn ult_arpeggio_37_on_cs6_at_11025_hz() -> Result<(), String> {
    assert_ult_arpeggio(11_025.0, note(6, 1), 0x37)
}

const C5_TONE: f64 = (2.0 * 8363.0) / 8.0;
const MOST_STEP_CENTS: f64 = 0.5;

fn arpeggio_held_ticks(
    cells: &[CellAt],
    first_row: usize,
    last_row: usize,
) -> Result<(Vec<f64>, Vec<f64>), String> {
    let sine = sine_wave(3200, 8.0);
    let bytes = write_ult(&ult_song_of(UltSong {
        patterns: vec![pattern_of(64, 1, cells)?],
        orders: vec![0],
        instruments: vec![ult_instrument_of("", &sine, LoopKind::Forward, 8363.0)?],
        pans: vec![7],
    })?)?;
    let parsed = parse_module(&bytes).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let ours = cents_by_tick(
        &engine_render(parsed.module(), COMPARE_RATE_F64)?.left,
        first_row * 6,
        last_row * 6,
        TICK_FRAMES,
        C5_TONE,
    )?;
    let theirs = cents_by_tick(
        &render_tracker(&bytes, COMPARE_RATE)?.left,
        first_row * 6,
        last_row * 6,
        TICK_FRAMES,
        C5_TONE,
    )?;
    Ok((ours, theirs))
}

fn format_tick_pairs(ours: &[f64], theirs: &[f64]) -> String {
    ours.iter()
        .enumerate()
        .map(|(index, &each)| {
            let other = theirs.get(index).copied().unwrap_or(f64::NAN);
            format!("{each:.1}/{other:.1}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn ult_arpeggio_after_arrived_tone_portamento_plays_slid_note_chord() -> Result<(), String> {
    let cells: [CellAt; 7] = [
        (0, 0, note(5, 0), 1, 0, 0, 0),
        (1, 0, note(5, 7), 0, 0, Effect::TonePorta.as_u8(), 0xff),
        (2, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0),
        (3, 0, 0, 0, 0, Effect::TonePorta.as_u8(), 0),
        (4, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
        (5, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
        (6, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
    ];
    let (ours, theirs) = arpeggio_held_ticks(&cells, 4, 6)?;
    let summary = format_tick_pairs(&ours, &theirs);
    let theirs0 = theirs.first().copied().unwrap_or(f64::NAN);
    let theirs1 = theirs.get(1).copied().unwrap_or(0.0);
    assert!(
        (theirs0 - 700.0).abs() < 5.0 && theirs1 > 1050.0,
        "{summary}"
    );
    assert!(
        ours.iter().enumerate().all(|(index, &cents)| {
            let other = theirs.get(index).copied().unwrap_or(f64::NAN);
            (cents - other).abs() < MOST_STEP_CENTS
        }),
        "engine/libopenmpt by tick: {summary}"
    );
    assert!(
        ours.iter()
            .enumerate()
            .filter(|(index, _)| index % 3 == 1)
            .all(|(_, &cents)| cents > 1050.0),
        "{summary}"
    );
    Ok(())
}

#[test]
fn ult_arpeggio_after_pitch_slide_steps_400_and_700_cents_above_slid_pitch() -> Result<(), String> {
    let cells: [CellAt; 6] = [
        (0, 0, note(5, 0), 1, 0, 0, 0),
        (1, 0, 0, 0, 0, Effect::PortaDownWithFine.as_u8(), 0x10),
        (2, 0, 0, 0, 0, Effect::PortaDownWithFine.as_u8(), 0x10),
        (5, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
        (6, 0, 0, 0, 0, Effect::Arpeggio.as_u8(), 0x47),
        (8, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
    ];
    let (ours, theirs) = arpeggio_held_ticks(&cells, 4, 8)?;
    let summary = format_tick_pairs(&ours, &theirs);
    let slid = ours.get(3).copied().unwrap_or(f64::NAN);
    let held_after = ours.get(18).copied().unwrap_or(f64::NAN);
    assert!(
        slid < -500.0 && (held_after - slid).abs() < 0.1,
        "{summary}"
    );
    assert!(
        ours.iter().enumerate().all(|(index, &cents)| {
            let other = theirs.get(index).copied().unwrap_or(f64::NAN);
            (cents - other).abs() < 1.0
        }),
        "engine/libopenmpt by tick: {summary}"
    );
    const STEPS: [f64; 3] = [0.0, 400.0, 700.0];
    let arpeggio_ticks = ours
        .get(6..18)
        .ok_or_else(|| String::from("fewer than 18 ticks measured"))?;
    for (index, &cents) in arpeggio_ticks.iter().enumerate() {
        let step = STEPS.get(index % 3).copied().unwrap_or(f64::NAN);
        assert!(
            (cents - slid - step).abs() < 1.0,
            "engine's arpeggio tick {index}: {cents:.1}, the slid pitch {slid:.1}: {summary}"
        );
    }
    Ok(())
}

const MOST_LEVEL_DB: f64 = 1.0;
const LEAST_CORRELATION: f64 = 0.99;
const LEAST_PITCH_AGREEMENT: f64 = 0.9;
const LEAST_SOUNDING_TICKS: usize = 20;

fn family_by_name(name: &str) -> Result<Family, String> {
    ult_families()?
        .into_iter()
        .find(|family| family.name == name)
        .ok_or_else(|| format!("no family is named {name}"))
}

fn written(family: &Family) -> Result<(Vec<u8>, Module), String> {
    let bytes = write_ult(&family.module)?;
    let parsed = parse_module(&bytes)
        .map_err(|err| format!("{}: the written song is refused: {err:?}", family.name))?;
    Ok((bytes, parsed.into_parts().0))
}

fn shortfalls(family: &Family, measured: Comparison) -> Vec<String> {
    let mut found = Vec::new();
    for (side, measures) in [("left", measured.left), ("right", measured.right)] {
        if measures.level_db.abs() > MOST_LEVEL_DB || measures.level_db.is_nan() {
            found.push(format!(
                "{side} level {:.2} dB from libopenmpt's",
                measures.level_db
            ));
        }
        if family.measure == Measure::Envelope
            && (measures.correlation < LEAST_CORRELATION || measures.correlation.is_nan())
        {
            found.push(format!(
                "{side} envelope correlation {:.4}",
                measures.correlation
            ));
        }
    }
    if family.measure == Measure::Pitch {
        let PitchAgreement { sounding, agreeing } = measured.pitch;
        if sounding < LEAST_SOUNDING_TICKS {
            found.push(format!("only {sounding} ticks sound"));
        } else if usize_to_f64(agreeing) / usize_to_f64(sounding) < LEAST_PITCH_AGREEMENT {
            found.push(format!("{agreeing} of {sounding} ticks agree in pitch"));
        }
    }
    found
}

fn assert_crafted_family(name: &str) -> Result<(), String> {
    let family = family_by_name(name)?;
    let (bytes, module) = written(&family)?;
    let issues = shortfalls(&family, compare_with_libopenmpt(&bytes, &module)?);
    assert!(
        issues.is_empty(),
        "{name}: shortfalls against libopenmpt: {issues:?}"
    );
    Ok(())
}

fn replaced(module: &Module, from: Effect, to: Effect) -> Result<(Module, usize), String> {
    let from_byte = from.as_u8();
    let to_byte = to.as_u8();
    let mut count = 0_usize;
    let mut patterns = Vec::with_capacity(module.patterns().len());
    for pattern in module.patterns() {
        let mut copy = pattern.cells().to_vec();
        for cell in copy.chunks_exact_mut(CELL_BYTES) {
            if let Some(slot) = cell.get_mut(CellField::Effect.offset())
                && *slot == from_byte
            {
                *slot = to_byte;
                count += 1;
            }
        }
        patterns.push(
            Pattern::new(pattern.rows(), pattern.channels(), copy.into_boxed_slice())
                .map_err(|err| err.to_string())?,
        );
    }
    let updated = with_module_parts(module, |parts| {
        parts.patterns = patterns.into_boxed_slice();
    })?;
    Ok((updated, count))
}

fn assert_command_witness(own: Effect, nearest: Effect, name: &str) -> Result<(), String> {
    let witness = family_by_name(name)?;
    let (bytes, module) = written(&witness)?;
    let (flipped, cells) = replaced(&module, own, nearest)?;
    assert!(cells > 0, "premise: the family holds the command");
    assert!(
        !shortfalls(&witness, compare_with_libopenmpt(&bytes, &flipped)?).is_empty(),
        "command {own:?} played as {nearest:?} in '{name}' must diverge from libopenmpt"
    );
    Ok(())
}

#[test]
fn crafted_ult_volumes_and_slides() -> Result<(), String> {
    assert_crafted_family("volumes and slides")
}

#[test]
fn crafted_ult_portamento() -> Result<(), String> {
    assert_crafted_family("portamento")
}

#[test]
fn crafted_ult_tone_portamento() -> Result<(), String> {
    assert_crafted_family("tone portamento")
}

#[test]
fn crafted_ult_vibrato() -> Result<(), String> {
    assert_crafted_family("vibrato")
}

#[test]
fn crafted_ult_vibrato_with_volume_slide() -> Result<(), String> {
    assert_crafted_family("vibrato with a volume slide")
}

#[test]
fn crafted_ult_tremolo_across_notes() -> Result<(), String> {
    assert_crafted_family("tremolo across notes")
}

#[test]
fn crafted_ult_arpeggio() -> Result<(), String> {
    assert_crafted_family("arpeggio")
}

#[test]
fn crafted_ult_retrigger() -> Result<(), String> {
    assert_crafted_family("retrigger")
}

#[test]
fn crafted_ult_note_cut_and_delay() -> Result<(), String> {
    assert_crafted_family("note cut and delay")
}

#[test]
fn crafted_ult_sample_offset() -> Result<(), String> {
    assert_crafted_family("sample offset")
}

#[test]
fn crafted_ult_sample_offset_past_loop() -> Result<(), String> {
    assert_crafted_family("sample offset past the loop")
}

#[test]
fn crafted_ult_panning() -> Result<(), String> {
    assert_crafted_family("panning")
}

#[test]
fn crafted_ult_speed_and_tempo() -> Result<(), String> {
    assert_crafted_family("speed and tempo")
}

#[test]
fn crafted_ult_two_commands_in_cell() -> Result<(), String> {
    assert_crafted_family("two commands in a cell")
}

#[test]
fn crafted_ult_16bit_pingpong_loop() -> Result<(), String> {
    assert_crafted_family("a 16-bit ping-pong loop")
}

#[test]
fn crafted_ult_loop_exit_5xc() -> Result<(), String> {
    assert_crafted_family("loop exit of 5xC")
}

#[test]
fn crafted_ult_reverse_playback_and_offset() -> Result<(), String> {
    assert_crafted_family("reverse playback and offset of 5x2 and 9xx")
}

#[test]
fn crafted_ult_tick_delay_e8x() -> Result<(), String> {
    assert_crafted_family("tick delay of E8x")
}

#[test]
fn crafted_ult_instrument_swap_without_note() -> Result<(), String> {
    assert_crafted_family("instrument swap without a note")
}

#[test]
fn ult_rule_witness_offset_past_loop() -> Result<(), String> {
    let witness = family_by_name("sample offset past the loop")?;
    let (bytes, module) = written(&witness)?;
    assert_ne!(
        module.rules().offset_past_loop,
        OffsetPastLoop::Wraps,
        "premise: the family plays another value of the rule"
    );
    let flipped = with_module_parts(&module, |parts| {
        parts.rules.offset_past_loop = OffsetPastLoop::Wraps;
    })?;
    assert!(!shortfalls(&witness, compare_with_libopenmpt(&bytes, &flipped)?).is_empty());
    Ok(())
}

#[test]
fn ult_rule_witness_sample_volume() -> Result<(), String> {
    let witness = family_by_name("instrument swap without a note")?;
    let (bytes, module) = written(&witness)?;
    assert_ne!(
        module.rules().sample_volume,
        SampleVolumeRule::WithInstrument,
        "premise: the family plays another value of the rule"
    );
    let flipped = with_module_parts(&module, |parts| {
        parts.rules.sample_volume = SampleVolumeRule::WithInstrument;
    })?;
    assert!(!shortfalls(&witness, compare_with_libopenmpt(&bytes, &flipped)?).is_empty());
    Ok(())
}

#[test]
fn ult_command_witness_vibrato_leading() -> Result<(), String> {
    assert_command_witness(Effect::VibratoLeading, Effect::Vibrato, "vibrato")
}

#[test]
fn ult_command_witness_vibrato_leading_volume_slide() -> Result<(), String> {
    assert_command_witness(
        Effect::VibratoLeadingVolumeSlide,
        Effect::VibratoVolumeSlideWithFine,
        "vibrato with a volume slide",
    )
}

#[test]
fn ult_command_witness_tremolo_across_notes() -> Result<(), String> {
    assert_command_witness(
        Effect::TremoloAcrossNotes,
        Effect::Tremolo,
        "tremolo across notes",
    )
}

#[test]
fn ult_command_witness_set_volume_of_256() -> Result<(), String> {
    assert_command_witness(
        Effect::SetVolumeOf256,
        Effect::SetVolume,
        "volumes and slides",
    )
}

#[test]
fn ult_command_witness_sample_offset_by_1024() -> Result<(), String> {
    assert_command_witness(
        Effect::SampleOffsetBy1024,
        Effect::SampleOffset,
        "sample offset",
    )
}

#[test]
fn ult_command_witness_exit_loop() -> Result<(), String> {
    assert_command_witness(Effect::ExitLoop, Effect::Arpeggio, "loop exit of 5xC")
}

#[test]
fn ult_command_witness_reverse_sample_offset() -> Result<(), String> {
    assert_command_witness(
        Effect::ReverseSampleOffset,
        Effect::SampleOffsetBy1024,
        "reverse playback and offset of 5x2 and 9xx",
    )
}

#[test]
fn ult_502_9xx502_50c_anchors_and_bidirectional_pingpong_seam_crossings() -> Result<(), String> {
    let c4 = note(4, 0);
    let ramp = |len: usize| -> Vec<f32> {
        (0..len)
            .map(|i| {
                let offset = i32::try_from(i % 128).unwrap_or(0) - 64;
                f64_to_f32(f64::from(offset) / 128.0)
            })
            .collect()
    };
    let ramp600 = ramp(600);
    let ramp2048 = ramp(2048);

    // 502 on [100, 500) starts at 499 backward: 1 frame -> 498, +400 wraps -> 498.
    let forward_song = ult_song_of(UltSong {
        patterns: vec![pattern_of(
            64,
            1,
            &[
                (0, 0, c4, 1, 0, Effect::ExtendedSt3.as_u8(), 0x9f),
                (4, 0, 0, 0, 0, Effect::ExitLoop.as_u8(), 0),
            ],
        )?],
        orders: vec![0],
        instruments: vec![ult_instrument_of_loop(
            "fwd",
            &ramp600,
            LoopKind::Forward,
            8363.0,
            400,
            100,
        )?],
        pans: vec![7],
    })?;
    let mut left = vec![0.0_f32; 2048];
    let mut right = vec![0.0_f32; 2048];
    {
        let song = Song::from_module(Arc::new(forward_song));
        let mut engine = song.engine(8363.0, PlaybackMode::Pass, None);
        let mut view = EngineView::empty(song.module().channels());
        engine
            .render(&mut left, &mut right, 1, 0)
            .map_err(|err| err.to_string())?;
        engine.view_into(&mut view);
        let pos1 = view
            .channels()
            .first()
            .ok_or_else(|| String::from("missing channel 0"))?
            .position;
        assert_eq!(pos1.to_bits(), 498.0_f64.to_bits());

        engine
            .render(&mut left, &mut right, 400, 0)
            .map_err(|err| err.to_string())?;
        engine.view_into(&mut view);
        let pos2 = view
            .channels()
            .first()
            .ok_or_else(|| String::from("missing channel 0"))?
            .position;
        assert_eq!(pos2.to_bits(), 498.0_f64.to_bits());
        assert!(
            left.get(..400)
                .is_some_and(|slice| slice.iter().any(|&sample| sample.abs() > 0.0)),
            "premise: reverse loop renders audible frames"
        );
    }

    // 901+502 starts at 1023 (1022 after 1 frame); 904+502 (4096 >= 2048) stops.
    let rev_offset_song = ult_song_of(UltSong {
        patterns: vec![pattern_of(
            64,
            1,
            &[
                (0, 0, c4, 1, 0, Effect::SetSpeed.as_u8(), 1),
                (1, 0, c4, 1, 0, Effect::ReverseSampleOffset.as_u8(), 0x01),
                (2, 0, c4, 1, 0, Effect::ReverseSampleOffset.as_u8(), 0x04),
            ],
        )?],
        orders: vec![0],
        instruments: vec![ult_instrument_of_loop(
            "rev",
            &ramp2048,
            LoopKind::Forward,
            8363.0,
            1400,
            100,
        )?],
        pans: vec![7],
    })?;
    let tick_frames: usize = (8363 * 5) / 250; // floor(8363 * 2.5 / 125) = 167
    {
        let song = Song::from_module(Arc::new(rev_offset_song));
        let mut engine = song.engine(8363.0, PlaybackMode::Pass, None);
        let mut view = EngineView::empty(song.module().channels());
        engine
            .render(&mut left, &mut right, tick_frames, 0)
            .map_err(|err| err.to_string())?;
        engine
            .render(&mut left, &mut right, 1, 0)
            .map_err(|err| err.to_string())?;
        engine.view_into(&mut view);
        let pos = view
            .channels()
            .first()
            .ok_or_else(|| String::from("missing channel 0"))?
            .position;
        assert_eq!(pos.to_bits(), 1022.0_f64.to_bits());

        engine
            .render(&mut left, &mut right, tick_frames - 1, 0)
            .map_err(|err| err.to_string())?;
        engine
            .render(&mut left, &mut right, 1, 0)
            .map_err(|err| err.to_string())?;
        engine.view_into(&mut view);
        let active = view
            .channels()
            .first()
            .ok_or_else(|| String::from("missing channel 0"))?
            .active;
        assert!(!active);
    }

    let ping_sample = |len: usize| -> Vec<f32> {
        (0..len)
            .map(|i| f64_to_f32(((2.0 * PI * usize_to_f64(i)) / 32.0).sin() * 0.5))
            .collect()
    };
    let order_a_song = ult_song_of(UltSong {
        patterns: vec![pattern_of(
            64,
            1,
            &[
                (0, 0, c4, 1, 0, Effect::SetSpeed.as_u8(), 1),
                (1, 0, c4, 1, 0, Effect::ExtendedSt3.as_u8(), 0x9f),
                (2, 0, 0, 0, 0, Effect::ExitLoop.as_u8(), 0),
            ],
        )?],
        orders: vec![0],
        instruments: vec![ult_instrument_of_loop(
            "pp",
            &ping_sample(260),
            LoopKind::PingPong,
            8363.0,
            100,
            100,
        )?],
        pans: vec![7],
    })?;
    {
        let song = Song::from_module(Arc::new(order_a_song));
        let mut engine = song.engine(8363.0, PlaybackMode::Pass, None);
        let mut view = EngineView::empty(song.module().channels());
        engine
            .render(&mut left, &mut right, tick_frames * 2, 0)
            .map_err(|err| err.to_string())?;
        engine.view_into(&mut view);
        let ch = view
            .channels()
            .first()
            .ok_or_else(|| String::from("missing channel 0"))?;
        assert_eq!(
            ch.position.to_bits(),
            168.0_f64.to_bits(),
            "Order A: 502 bounced off loopStart=100 to 168 going forward"
        );
        assert!(ch.active);
        engine
            .render(&mut left, &mut right, tick_frames, 0)
            .map_err(|err| err.to_string())?;
        engine.view_into(&mut view);
        let active = view
            .channels()
            .first()
            .ok_or_else(|| String::from("missing channel 0"))?
            .active;
        assert!(!active, "Order A: 50C exited forward past 260 and stopped");
    }

    let order_b_song = ult_song_of(UltSong {
        patterns: vec![pattern_of(
            64,
            1,
            &[
                (0, 0, c4, 1, 0, Effect::SetSpeed.as_u8(), 1),
                (1, 0, 0, 0, 0, 0, 0),
                (2, 0, 0, 0, 0, Effect::ExitLoop.as_u8(), 0),
                (3, 0, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0x9f),
                (4, 0, 0, 0, 0, 0, 0),
            ],
        )?],
        orders: vec![0],
        instruments: vec![ult_instrument_of_loop(
            "pp400",
            &ping_sample(400),
            LoopKind::PingPong,
            8363.0,
            100,
            100,
        )?],
        pans: vec![7],
    })?;
    {
        let song = Song::from_module(Arc::new(order_b_song));
        let mut engine = song.engine(8363.0, PlaybackMode::Pass, None);
        let mut view = EngineView::empty(song.module().channels());
        engine
            .render(&mut left, &mut right, tick_frames * 3, 0)
            .map_err(|err| err.to_string())?;
        engine.view_into(&mut view);
        let pos1 = view
            .channels()
            .first()
            .ok_or_else(|| String::from("missing channel 0"))?
            .position;
        assert_eq!(
            pos1.to_bits(),
            302.0_f64.to_bits(),
            "Order B: 50C let ping-pong walk past loopEnd=200 to 302"
        );
        engine
            .render(&mut left, &mut right, tick_frames, 0)
            .map_err(|err| err.to_string())?;
        engine.view_into(&mut view);
        let ch = view
            .channels()
            .first()
            .ok_or_else(|| String::from("missing channel 0"))?;
        assert_eq!(
            ch.position.to_bits(),
            135.0_f64.to_bits(),
            "Order B: 502 reversed in place from 302 to 135"
        );
        assert!(ch.active);
        engine
            .render(&mut left, &mut right, tick_frames, 0)
            .map_err(|err| err.to_string())?;
        engine.view_into(&mut view);
        let active = view
            .channels()
            .first()
            .ok_or_else(|| String::from("missing channel 0"))?
            .active;
        assert!(!active, "Order B: reverse walk past 0 terminated cleanly");
    }
    Ok(())
}

fn cell_of(module: &Module, pattern: usize, row: usize, channel: usize) -> Vec<u8> {
    let at = (row * usize::from(module.channels().get()) + channel) * CELL_BYTES;
    module
        .patterns()
        .get(pattern)
        .and_then(|pat| pat.cells().get(at..at + CELL_BYTES))
        .map_or_else(Vec::new, <[u8]>::to_vec)
}

fn plain_sample() -> RawUltSample {
    RawUltSample {
        name: String::new(),
        loop_start: 0,
        loop_end: 0,
        frames: 4,
        volume: 255,
        flags: 0,
        rate: 8363,
        finetune: 0,
        data: vec![0, 64, 0, 0xc0],
    }
}

fn base_raw() -> RawUltFile {
    RawUltFile {
        version: 0x34,
        title: String::new(),
        message_lines: 0,
        samples: vec![plain_sample()],
        orders: vec![0],
        channels: 2,
        patterns: 1,
        pans: vec![3, 12],
        events: vec![
            vec![vec![UltEntry::Single((25, 1, NO_COMMAND, NO_COMMAND))]],
            vec![Vec::new()],
        ],
    }
}

fn with_events(events: Vec<UltEntry>) -> RawUltFile {
    RawUltFile {
        events: vec![vec![events], vec![Vec::new()]],
        ..base_raw()
    }
}

fn read_ult_bytes(bytes: &[u8]) -> Result<Parsed, String> {
    parse_ult(bytes).map_err(|err| format!("refused: {err:?}"))
}

fn read_raw(file: &RawUltFile) -> Result<Parsed, String> {
    read_ult_bytes(&raw_ult(file))
}

fn sample_part(instrument: u8, sample: u8) -> Result<SamplePart, String> {
    let inst = NonZeroU8::new(instrument)
        .ok_or_else(|| String::from("instrument index must be non-zero"))?;
    let smp = SampleIndex::new(sample).map_err(|err| err.to_string())?;
    Ok(SamplePart {
        instrument: InstrumentPart(inst),
        sample: smp,
    })
}

fn assert_f32_bits_eq(actual: &[f32], expected: &[f32]) {
    let actual_bits: Vec<u32> = actual.iter().map(|&v| v.to_bits()).collect();
    let expected_bits: Vec<u32> = expected.iter().map(|&v| v.to_bits()).collect();
    assert_eq!(actual_bits, expected_bits);
}

fn assert_pan_bits_eq(module: &Module, expected: &[f64]) -> Result<(), String> {
    let pans = module
        .channel_pans()
        .ok_or_else(|| String::from("expected channel pans"))?;
    let actual_bits: Vec<u64> = pans.iter().map(|p| p.to_bits()).collect();
    let expected_bits: Vec<u64> = expected.iter().map(|v| v.to_bits()).collect();
    assert_eq!(actual_bits, expected_bits);
    Ok(())
}

#[test]
fn parse_raw_ult_reads_with_no_warning() -> Result<(), String> {
    let parsed = read_raw(&base_raw())?;
    assert!(parsed.warnings().is_empty());
    let module = parsed.module();
    assert_eq!(module.format(), ModuleFormat::Ult);
    assert_eq!(module.tracker(), "UltraTracker 1.6");
    assert_eq!(module.rules(), PlaybackRules::ULTRATRACKER);
    assert_eq!(module.channels().get(), 2);
    assert_pan_bits_eq(module, &[pan_of_nibble(3), pan_of_nibble(12)])?;
    assert_eq!(module.default_speed().get(), 6);
    assert_eq!(module.default_tempo().to_bits(), 125.0_f64.to_bits());
    assert_eq!(module.global_volume().get(), 64);
    assert_eq!(module.amplification().to_bits(), 1.0_f64.to_bits());
    assert_eq!(cell_of(module, 0, 0, 0), [49, 1, 0, 0, 0], "note 25 is C-4");

    let sample = module
        .instruments()
        .first()
        .and_then(|inst| inst.samples().first())
        .ok_or_else(|| String::from("missing sample 0"))?;
    assert_f32_bits_eq(sample.data(), &[0.0, 0.5, 0.0, -0.5]);
    assert_eq!(sample.volume().to_bits(), 63.75_f64.to_bits());
    assert_eq!(sample.loop_(), SampleLoop::None);
    let expected_rate = MiddleCRate::new(8363.0).map_err(|err| err.to_string())?;
    assert!(sample.tuning().bit_eq(Tuning::MiddleC {
        rate: expected_rate
    }));
    Ok(())
}

#[test]
fn parse_refuses_no_signature() {
    assert_eq!(parse_ult(&[0_u8; 200]).err(), Some(UltError::NotUlt));
}

#[test]
fn parse_refuses_version_0() {
    let bytes = raw_ult(&RawUltFile {
        version: 0x30,
        ..base_raw()
    });
    assert_eq!(
        parse_ult(&bytes).err(),
        Some(UltError::Refused(UltRefusal::InvalidHeader {
            field: UltField::Version
        }))
    );
}

#[test]
fn parse_refuses_version_5() {
    let bytes = raw_ult(&RawUltFile {
        version: 0x35,
        ..base_raw()
    });
    assert_eq!(
        parse_ult(&bytes).err(),
        Some(UltError::Refused(UltRefusal::InvalidHeader {
            field: UltField::Version
        }))
    );
}

#[test]
fn parse_refuses_33_channels() {
    let bytes = raw_ult(&RawUltFile {
        channels: 33,
        ..base_raw()
    });
    assert_eq!(
        parse_ult(&bytes).err(),
        Some(UltError::Refused(UltRefusal::InvalidHeader {
            field: UltField::Channels
        }))
    );
}

#[test]
fn parse_refuses_file_cut_inside_header() -> Result<(), String> {
    let full = raw_ult(&base_raw());
    let cut = full
        .get(..30)
        .ok_or_else(|| String::from("raw ULT shorter than 30 bytes"))?;
    assert_eq!(
        parse_ult(cut).err(),
        Some(UltError::Refused(UltRefusal::Truncated {
            what: FilePart::Header
        }))
    );
    Ok(())
}

#[test]
fn parse_refuses_file_cut_inside_sample_header() -> Result<(), String> {
    let full = raw_ult(&base_raw());
    let cut = full
        .get(..80)
        .ok_or_else(|| String::from("raw ULT shorter than 80 bytes"))?;
    assert_eq!(
        parse_ult(cut).err(),
        Some(UltError::Refused(UltRefusal::Truncated {
            what: FilePart::Instrument(InstrumentPart(NonZeroU8::MIN))
        }))
    );
    Ok(())
}

#[test]
fn parse_refuses_file_cut_inside_order_table() -> Result<(), String> {
    let full = raw_ult(&base_raw());
    let cut = full
        .get(..200)
        .ok_or_else(|| String::from("raw ULT shorter than 200 bytes"))?;
    assert_eq!(
        parse_ult(cut).err(),
        Some(UltError::Refused(UltRefusal::Truncated {
            what: FilePart::OrderTable
        }))
    );
    Ok(())
}

#[test]
fn parse_module_door_names_refused_ult() {
    let bytes = raw_ult(&RawUltFile {
        channels: 33,
        ..base_raw()
    });
    assert_eq!(
        parse_module(&bytes).err(),
        Some(ModuleError::Refused(FormatRefusal::Ult(
            UltRefusal::InvalidHeader {
                field: UltField::Channels
            }
        )))
    );
}

#[test]
fn parse_versions_rate_finetune_pans_and_arpeggio() -> Result<(), String> {
    let old = read_raw(&RawUltFile {
        version: 0x33,
        samples: vec![RawUltSample {
            finetune: 16_384,
            ..plain_sample()
        }],
        ..base_raw()
    })?;
    let expected_rate = MiddleCRate::new(round_half_up(8363.0 * 2.0_f64.powf(0.5 / 12.0)))
        .map_err(|err| err.to_string())?;
    let old_sample = old
        .module()
        .instruments()
        .first()
        .and_then(|inst| inst.samples().first())
        .ok_or_else(|| String::from("missing old sample"))?;
    assert!(old_sample.tuning().bit_eq(Tuning::MiddleC {
        rate: expected_rate
    }));
    assert_eq!(old.module().tracker(), "UltraTracker 1.5");

    let older = read_raw(&RawUltFile {
        version: 0x32,
        ..with_events(vec![UltEntry::Single((25, 1, (0x0, 0x37), NO_COMMAND))])
    })?;
    assert_pan_bits_eq(
        older.module(),
        &[alternate_ult_pan_of(0), alternate_ult_pan_of(1)],
    )?;
    assert_pan_bits_eq(
        older.module(),
        &[(64.0 * 255.0) / 256.0, (192.0 * 255.0) / 256.0],
    )?;
    assert_eq!(
        cell_of(older.module(), 0, 0, 0).get(3..5),
        Some([0, 0].as_slice()),
        "no arpeggio before 1.5"
    );

    let v16 = read_raw(&with_events(vec![UltEntry::Single((
        25,
        1,
        (0x0, 0x37),
        NO_COMMAND,
    ))]))?;
    assert_eq!(
        cell_of(v16.module(), 0, 0, 0).get(3..5),
        Some([Effect::Arpeggio.as_u8(), 0x37].as_slice())
    );
    Ok(())
}

#[test]
fn parse_each_command_alone_in_cell() -> Result<(), String> {
    let cases: [(UltStored, [u8; 4]); 23] = [
        ((0x1, 0x04), [0, 0, Effect::PortaUpWithFine.as_u8(), 0x04]),
        ((0xe, 0x12), [0, 0, Effect::PortaUpWithFine.as_u8(), 0xf2]),
        ((0xe, 0x23), [0, 0, Effect::PortaDownWithFine.as_u8(), 0xf3]),
        ((0x4, 0x48), [0, 0, Effect::VibratoLeading.as_u8(), 0x48]),
        ((0x5, 0x02), [0, 0, Effect::ExtendedSt3.as_u8(), 0x9f]),
        ((0x5, 0x0c), [0, 0, Effect::ExitLoop.as_u8(), 0x00]),
        (
            (0x7, 0x24),
            [0, 0, Effect::TremoloAcrossNotes.as_u8(), 0x24],
        ),
        (
            (0x9, 0x02),
            [0, 0, Effect::SampleOffsetBy1024.as_u8(), 0x02],
        ),
        (
            (0xa, 0x21),
            [0, 0, Effect::VolumeSlideWithFine.as_u8(), 0x20],
        ),
        ((0xe, 0x80), [0, 0, 0, 0]),
        ((0xe, 0x83), [0, 0, Effect::ExtendedSt3.as_u8(), 0x63]),
        (
            (0xe, 0xa3),
            [0, 0, Effect::VolumeSlideWithFine.as_u8(), 0x3f],
        ),
        (
            (0xe, 0xb4),
            [0, 0, Effect::VolumeSlideWithFine.as_u8(), 0xf4],
        ),
        ((0xb, 0x0f), [0, 0, Effect::SetPan.as_u8(), 0xff]),
        ((0xc, 0x81), [0, 0, Effect::SetVolumeOf256.as_u8(), 0x81]),
        ((0xd, 0x12), [0, 0, Effect::PatternBreak.as_u8(), 0x12]),
        ((0xe, 0x93), [0, 0, Effect::RetrigFromNote.as_u8(), 0x03]),
        ((0xe, 0xc3), [0, 0, Effect::ExtendedSt3.as_u8(), 0xc3]),
        ((0xe, 0xc0), [0, 0, Effect::Extended.as_u8(), 0xc0]),
        ((0xe, 0xd2), [0, 0, Effect::ExtendedSt3.as_u8(), 0xd2]),
        ((0xe, 0xd0), [0, 0, 0, 0]),
        ((0xf, 0x2f), [0, 0, Effect::SetSpeed.as_u8(), 0x2f]),
        ((0xf, 0x30), [0, 0, Effect::SetTempo.as_u8(), 0x30]),
    ];
    for (command, expected) in cases {
        let parsed = read_raw(&with_events(vec![UltEntry::Single((
            0, 0, command, NO_COMMAND,
        ))]))?;
        assert_eq!(
            cell_of(parsed.module(), 0, 0, 0).get(1..5),
            Some(expected.as_slice()),
            "command {:x}{:02x}",
            command.0,
            command.1
        );
        assert!(
            parsed.warnings().is_empty(),
            "command {:x}{:02x}: {:?}",
            command.0,
            command.1,
            parsed.warnings()
        );
    }
    Ok(())
}

#[test]
fn parse_two_commands_fold_into_volume_and_effect_columns() -> Result<(), String> {
    let fold = |first: UltStored, second: UltStored| -> Result<Parsed, String> {
        read_raw(&with_events(vec![UltEntry::Single((0, 0, first, second))]))
    };
    let count_one = PatternCellCount::new(1).map_err(|err| err.to_string())?;
    let expected_not_played = [ParseWarning::EffectNotPlayed {
        what: PatternPart(0),
        cells: count_one,
    }];

    assert_eq!(
        cell_of(fold((0xc, 0x80), (0x1, 0x08))?.module(), 0, 0, 0).get(2..5),
        Some([0x10 + 32, Effect::PortaUpWithFine.as_u8(), 0x08].as_slice())
    );
    assert_eq!(
        cell_of(fold((0xb, 0x04), (0x1, 0x08))?.module(), 0, 0, 0).get(2..5),
        Some([PAN64_FIRST + 17, Effect::PortaUpWithFine.as_u8(), 0x08].as_slice())
    );
    assert_eq!(
        cell_of(fold((0xb, 0x0f), (0x1, 0x08))?.module(), 0, 0, 0).get(2..5),
        Some([PAN64_FIRST + 64, Effect::PortaUpWithFine.as_u8(), 0x08].as_slice())
    );
    assert_eq!(
        cell_of(fold((0x4, 0x00), (0xa, 0x20))?.module(), 0, 0, 0).get(2..5),
        Some([0, Effect::VibratoLeadingVolumeSlide.as_u8(), 0x20].as_slice())
    );
    assert_eq!(
        cell_of(fold((0x9, 0x02), (0x5, 0x02))?.module(), 0, 0, 0).get(2..5),
        Some([0, Effect::ReverseSampleOffset.as_u8(), 0x02].as_slice())
    );
    assert_eq!(
        cell_of(fold((0x9, 0x01), (0x9, 0x02))?.module(), 0, 0, 0).get(2..5),
        Some([0, Effect::SampleOffsetBy1024.as_u8(), 0x02].as_slice())
    );
    assert_eq!(
        cell_of(fold((0x9, 0x80), (0x3, 0x10))?.module(), 0, 0, 0).get(2..5),
        Some([0xf1, Effect::SampleOffset.as_u8(), 0xff].as_slice())
    );

    let twice = fold((0x1, 0x04), (0xe, 0x12))?;
    assert_eq!(
        cell_of(twice.module(), 0, 0, 0).get(2..5),
        Some([0, Effect::PortaUpWithFine.as_u8(), 0x04].as_slice())
    );
    assert_eq!(twice.warnings(), &expected_not_played);

    let wide = fold((0x9, 0x80), (0xa, 0x01))?;
    assert_eq!(
        cell_of(wide.module(), 0, 0, 0).get(2..5),
        Some([0, Effect::SampleOffsetBy1024.as_u8(), 0x80].as_slice())
    );
    assert_eq!(wide.warnings(), &expected_not_played);

    let broken = fold((0x4, 0x48), (0xd, 0x00))?;
    assert_eq!(
        cell_of(broken.module(), 0, 0, 0).get(2..5),
        Some([0, Effect::PatternBreak.as_u8(), 0x00].as_slice())
    );
    assert_eq!(broken.warnings(), &expected_not_played);
    Ok(())
}

#[test]
fn parse_5xc_5x2_e8x_version_gates_and_wide_double_offset() -> Result<(), String> {
    let parsed = read_raw(&with_events(vec![
        UltEntry::Single((0, 0, (0x5, 0x0c), NO_COMMAND)),
        UltEntry::Single((0, 0, (0x5, 0x02), NO_COMMAND)),
        UltEntry::Single((0, 0, (0xe, 0x81), NO_COMMAND)),
        UltEntry::Single((0, 0, (0x6, 0x11), NO_COMMAND)),
    ]))?;
    assert!(parsed.warnings().is_empty());
    assert_eq!(
        cell_of(parsed.module(), 0, 0, 0).get(3..5),
        Some([Effect::ExitLoop.as_u8(), 0x00].as_slice())
    );
    assert_eq!(
        cell_of(parsed.module(), 0, 1, 0).get(3..5),
        Some([Effect::ExtendedSt3.as_u8(), 0x9f].as_slice())
    );
    assert_eq!(
        cell_of(parsed.module(), 0, 2, 0).get(3..5),
        Some([Effect::ExtendedSt3.as_u8(), 0x61].as_slice())
    );
    assert_eq!(
        cell_of(parsed.module(), 0, 3, 0),
        [0, 0, 0, 0, 0],
        "command 6 plays nothing in UltraTracker"
    );

    let v15 = read_raw(&RawUltFile {
        version: 0x33,
        ..with_events(vec![
            UltEntry::Single((0, 0, (0x5, 0x0c), NO_COMMAND)),
            UltEntry::Single((0, 0, (0xe, 0x81), NO_COMMAND)),
        ])
    })?;
    assert_eq!(
        cell_of(v15.module(), 0, 0, 0).get(3..5),
        Some([Effect::ExitLoop.as_u8(), 0x00].as_slice()),
        "5xC plays from UltraTracker 1.5"
    );
    assert_eq!(
        cell_of(v15.module(), 0, 1, 0),
        [0, 0, 0, 0, 0],
        "no E8x before UltraTracker 1.6"
    );

    let pre15 = read_raw(&RawUltFile {
        version: 0x32,
        ..with_events(vec![UltEntry::Single((0, 0, (0x5, 0x0c), NO_COMMAND))])
    })?;
    assert_eq!(
        cell_of(pre15.module(), 0, 0, 0),
        [0, 0, 0, 0, 0],
        "no 5xC before UltraTracker 1.5"
    );

    let unplayed_offset = read_raw(&with_events(vec![UltEntry::Single((
        0,
        0,
        (0x9, 0x40),
        (0x9, 0x40),
    ))]))?;
    let count_one = PatternCellCount::new(1).map_err(|err| err.to_string())?;
    assert_eq!(
        unplayed_offset.warnings(),
        &[ParseWarning::EffectNotPlayed {
            what: PatternPart(0),
            cells: count_one
        }]
    );
    Ok(())
}

#[test]
fn parse_post_fixes_tone_portamento_and_f00_reset() -> Result<(), String> {
    let porta = read_raw(&with_events(vec![
        UltEntry::Single((25, 1, NO_COMMAND, NO_COMMAND)),
        UltEntry::Single((32, 0, (0x3, 0x08), NO_COMMAND)),
        UltEntry::Single((0, 0, NO_COMMAND, NO_COMMAND)),
        UltEntry::Single((0, 0, (0xc, 0x80), NO_COMMAND)),
        UltEntry::Single((0, 0, (0x3, 0x00), NO_COMMAND)),
        UltEntry::Single((0, 0, NO_COMMAND, NO_COMMAND)),
    ]))?;
    assert_eq!(
        cell_of(porta.module(), 0, 2, 0).get(2..5),
        Some([0, Effect::TonePorta.as_u8(), 0x00].as_slice())
    );
    assert_eq!(
        cell_of(porta.module(), 0, 3, 0).get(2..5),
        Some([0xf0, Effect::SetVolumeOf256.as_u8(), 0x80].as_slice()),
        "beside a command: in the volume column"
    );
    assert_eq!(
        cell_of(porta.module(), 0, 4, 0).get(2..5),
        Some([0, 0, 0].as_slice()),
        "the file's 300 stops it"
    );
    assert_eq!(
        cell_of(porta.module(), 0, 5, 0).get(2..5),
        Some([0, 0, 0].as_slice())
    );

    let reset = read_raw(&RawUltFile {
        events: vec![
            vec![vec![UltEntry::Single((0, 0, (0xf, 0x00), NO_COMMAND))]],
            vec![vec![UltEntry::Single((0, 0, NO_COMMAND, NO_COMMAND))]],
        ],
        ..base_raw()
    })?;
    assert_eq!(
        cell_of(reset.module(), 0, 0, 0).get(3..5),
        Some([Effect::SetSpeed.as_u8(), 6].as_slice())
    );
    assert_eq!(
        cell_of(reset.module(), 0, 0, 1).get(3..5),
        Some([Effect::SetTempo.as_u8(), 125].as_slice()),
        "the next cell with no command"
    );
    Ok(())
}

#[test]
fn parse_repeated_cell_and_count_zero_ends_channel_pattern() -> Result<(), String> {
    let parsed = read_raw(&with_events(vec![
        UltEntry::Repeat(3, (25, 1, (0xc, 0x40), NO_COMMAND)),
        UltEntry::Repeat(0, (26, 1, NO_COMMAND, NO_COMMAND)),
        UltEntry::Single((27, 1, NO_COMMAND, NO_COMMAND)),
    ]))?;
    let module = parsed.module();
    for row in [0_usize, 1, 2] {
        assert_eq!(
            cell_of(module, 0, row, 0),
            [49, 1, 0, Effect::SetVolumeOf256.as_u8(), 0x40],
            "row {row}"
        );
    }
    assert_eq!(cell_of(module, 0, 3, 0), [0, 0, 0, 0, 0]);
    assert_eq!(
        cell_of(module, 0, 0, 1),
        [51, 1, 0, 0, 0],
        "the cells read on as the next channel's, as libopenmpt reads them"
    );
    Ok(())
}

#[test]
fn parse_16bit_and_pingpong_samples() -> Result<(), String> {
    let sixteen = RawUltSample {
        frames: 8,
        loop_start: 4,
        loop_end: 16,
        flags: 4 | 8,
        data: (0..16_usize)
            .map(|at| if at % 2 == 1 { 0x40 } else { 0 })
            .collect(),
        ..plain_sample()
    };
    let parsed = read_raw(&RawUltFile {
        samples: vec![sixteen],
        ..base_raw()
    })?;
    let sample = parsed
        .module()
        .instruments()
        .first()
        .and_then(|inst| inst.samples().first())
        .ok_or_else(|| String::from("missing 16-bit sample"))?;
    assert_eq!(sample.data().len(), 8);
    assert_eq!(
        sample.data().first().map(|f| f.to_bits()),
        Some(0.5_f32.to_bits())
    );
    let len2 = NonZeroU32::new(2).ok_or_else(|| String::from("2 is non-zero"))?;
    assert_eq!(
        sample.loop_(),
        SampleLoop::forward(2, len2).map_err(|err| err.to_string())?
    );
    assert_eq!(
        parsed.warnings(),
        &[ParseWarning::SampleLoopOutOfRange {
            what: sample_part(1, 1)?,
            loop_name: LoopName::Loop,
            loop_start: 4,
            loop_length: InvalidSampleLoopLength::new(12).map_err(|err| err.to_string())?,
        }]
    );

    let pp_parsed = read_raw(&RawUltFile {
        samples: vec![RawUltSample {
            loop_start: 1,
            loop_end: 3,
            flags: 8 | 16,
            ..plain_sample()
        }],
        ..base_raw()
    })?;
    let pingpong = pp_parsed
        .module()
        .instruments()
        .first()
        .and_then(|inst| inst.samples().first())
        .ok_or_else(|| String::from("missing pingpong sample"))?;
    assert_eq!(
        pingpong.loop_(),
        SampleLoop::ping_pong(1, len2).map_err(|err| err.to_string())?
    );
    Ok(())
}

#[test]
fn parse_instrument_past_samples_cut_sample_and_message_lines() -> Result<(), String> {
    let past = read_raw(&with_events(vec![UltEntry::Single((
        25, 4, NO_COMMAND, NO_COMMAND,
    ))]))?;
    assert_eq!(past.module().instruments().len(), 4);
    let fourth_len = past
        .module()
        .instruments()
        .get(3)
        .and_then(|inst| inst.samples().first())
        .map(|s| s.data().len());
    assert_eq!(fourth_len, Some(0));

    let bytes = raw_ult(&base_raw());
    let cut_slice = bytes
        .get(..bytes.len().saturating_sub(1))
        .ok_or_else(|| String::from("slice out of bounds"))?;
    let cut = read_ult_bytes(cut_slice)?;
    let data = cut
        .module()
        .instruments()
        .first()
        .and_then(|inst| inst.samples().first())
        .map(lighttracker_engine::Sample::data)
        .unwrap_or(&[]);
    assert_f32_bits_eq(data, &[0.0, 0.5, 0.0]);
    assert_eq!(
        cut.warnings(),
        &[ParseWarning::Truncated {
            what: FilePart::Sample(sample_part(1, 1)?)
        }]
    );

    let with_msg = read_raw(&RawUltFile {
        message_lines: 2,
        ..base_raw()
    })?;
    assert!(
        with_msg.warnings().is_empty(),
        "a message of two lines is passed over"
    );
    Ok(())
}

#[test]
fn ult_tone_portamento_on_stopped_voice_stays_silent_where_libopenmpt_starts_it()
-> Result<(), String> {
    let cells: [CellAt; 3] = [
        (0, 0, note(4, 0), 1, 0, 0, 0),
        (8, 0, note(4, 2), 1, 0, Effect::TonePorta.as_u8(), 0x08),
        (15, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
    ];
    let bytes = write_ult(&ult_song_of(UltSong {
        patterns: vec![pattern_of(64, 1, &cells)?],
        orders: vec![0],
        instruments: vec![ult_instrument_of(
            "",
            &short_square_wave(),
            LoopKind::None,
            8363.0,
        )?],
        pans: vec![7],
    })?)?;
    let AfterTheEnd {
        ours,
        openmpt,
        theirs,
    } = peaks_after_the_end(&bytes)?;
    assert_eq!(
        ours.to_bits(),
        0.0_f64.to_bits(),
        "the engine sounds after the note, at a peak of {ours}"
    );
    assert!(openmpt > 0.05, "openmpt's peak after the note: {openmpt}");
    assert!(theirs > 0.05, "libopenmpt's peak after the note: {theirs}");
    Ok(())
}

const RATES_MOST_CENTS: f64 = 0.05;
const ROWS_A_NOTE: usize = 8;
const ROW_FRAMES: usize = 6 * 960;
const SINE_CYCLE: u16 = 16;
const LOWEST_NOTE: u8 = 25;
const HIGHEST_NOTE: u8 = 84;

const RATE_NOTES: [u8; 14] = [
    note(4, 0),
    note(4, 1),
    note(4, 2),
    note(4, 3),
    note(4, 4),
    note(4, 5),
    note(4, 6),
    note(4, 7),
    note(4, 8),
    note(4, 9),
    note(4, 10),
    note(4, 11),
    LOWEST_NOTE,
    HIGHEST_NOTE,
];

fn patterns_of(cells: &[CellAt], rows: usize) -> Result<Vec<Pattern>, String> {
    let count = rows.div_ceil(64);
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let base_row = u16::try_from(index * 64).unwrap_or(0);
        let placed: Vec<CellAt> = cells
            .iter()
            .copied()
            .filter(|&(row, ..)| usize::from(row) / 64 == index)
            .map(|(row, ch, n, inst, vol, eff, param)| {
                (row - base_row, ch, n, inst, vol, eff, param)
            })
            .collect();
        out.push(pattern_of(64, 1, &placed)?);
    }
    Ok(out)
}

fn rate_song_of(cells: &[CellAt], rows: usize, rate: f64) -> Result<Vec<u8>, String> {
    let sine = sine_wave(3200, f64::from(SINE_CYCLE));
    let patterns = patterns_of(cells, rows)?;
    let orders: Vec<u8> = (0..patterns.len()).map(low_u8_usize).collect();
    write_ult(&ult_song_of(UltSong {
        patterns,
        orders,
        instruments: vec![ult_instrument_of("", &sine, LoopKind::Forward, rate)?],
        pans: vec![7],
    })?)
}

fn render_pair(bytes: &[u8]) -> Result<(Vec<f32>, Vec<f32>), String> {
    let parsed = parse_module(bytes).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let ours = engine_render(parsed.module(), COMPARE_RATE_F64)?.left;
    let theirs = render_tracker(bytes, COMPARE_RATE)?.left;
    Ok((ours, theirs))
}

fn scream_tracker_frequency(note_byte: u8, rate: f64) -> Result<f64, String> {
    let index = usize::from(
        note_byte
            .checked_sub(1)
            .ok_or_else(|| String::from("note_byte must be >= 1"))?,
    );
    let octave = index / 12;
    let semitone = index - octave * 12;
    let st_period = f64::from(
        SCREAM_TRACKER_PERIODS
            .get(semitone)
            .copied()
            .ok_or_else(|| String::from("semitone out of range"))?,
    );
    let octave_pow =
        2.0_f64.powi(i32::try_from(octave).map_err(|_| String::from("octave overflow"))?);
    let period = ((8363.0 * 16.0 * st_period) / (rate * octave_pow)).floor();
    Ok((8363.0 * 1712.0) / period / f64::from(SINE_CYCLE))
}

fn assert_ult_notes_at_rate(rate: f64) -> Result<(), String> {
    let cells: Vec<CellAt> = RATE_NOTES
        .iter()
        .enumerate()
        .map(|(index, &each)| {
            let row = u16::try_from(index * ROWS_A_NOTE).unwrap_or(0);
            (row, 0, each, 1, 0, 0, 0)
        })
        .collect();
    let bytes = rate_song_of(&cells, RATE_NOTES.len() * ROWS_A_NOTE, rate)?;
    let (ours, theirs) = render_pair(&bytes)?;
    let ours_at = held_pitches(&ours, RATE_NOTES.len(), ROWS_A_NOTE, ROW_FRAMES)?;
    let theirs_at = held_pitches(&theirs, RATE_NOTES.len(), ROWS_A_NOTE, ROW_FRAMES)?;

    let mut parted = 0_usize;
    for (index, &each) in RATE_NOTES.iter().enumerate() {
        let their_hz = theirs_at.get(index).copied().unwrap_or(0.0);
        if cents_above(their_hz, scream_tracker_frequency(each, rate)?).abs() > RATES_MOST_CENTS {
            parted += 1;
        }
    }
    assert!(
        parted * 2 >= RATE_NOTES.len(),
        "libopenmpt parts from Scream Tracker 3's periods on {parted} of {} notes",
        RATE_NOTES.len()
    );

    let apart: Vec<f64> = theirs_at
        .iter()
        .enumerate()
        .map(|(index, &pitch)| cents_above(pitch, ours_at.get(index).copied().unwrap_or(0.0)))
        .collect();
    assert!(
        apart.iter().all(|&cents| cents.abs() < RATES_MOST_CENTS),
        "cents apart: {}",
        apart
            .iter()
            .map(|c| format!("{c:.3}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(())
}

#[test]
fn ult_notes_at_8363_hz_play_at_whole_hertz_rates() -> Result<(), String> {
    assert_ult_notes_at_rate(8363.0)
}

#[test]
fn ult_notes_at_11025_hz_play_at_whole_hertz_rates() -> Result<(), String> {
    assert_ult_notes_at_rate(11_025.0)
}

#[test]
fn ult_notes_at_22050_hz_play_at_whole_hertz_rates() -> Result<(), String> {
    assert_ult_notes_at_rate(22_050.0)
}

#[test]
fn ult_tone_portamento_slides_to_whole_hertz_rate() -> Result<(), String> {
    let g4 = note(4, 7);
    let e4 = note(4, 4);
    let cells: [CellAt; 3] = [
        (0, 0, note(4, 0), 1, 0, 0, 0),
        (8, 0, g4, 0, 0, Effect::TonePorta.as_u8(), 0xff),
        (24, 0, e4, 0, 0, Effect::TonePorta.as_u8(), 0xff),
    ];
    let bytes = rate_song_of(&cells, 40, 8363.0)?;
    let (ours, theirs) = render_pair(&bytes)?;
    for (target, from) in [(g4, 10_usize), (e4, 26_usize)] {
        let start = from * ROW_FRAMES;
        let end = (from + 6) * ROW_FRAMES;
        let their_pitch = tone_frequency(&theirs, start, end, COMPARE_RATE_F64)?;
        assert!(
            cents_above(their_pitch, scream_tracker_frequency(target, 8363.0)?).abs()
                > RATES_MOST_CENTS,
            "note {target}: libopenmpt plays Scream Tracker 3's period"
        );
        let our_pitch = tone_frequency(&ours, start, end, COMPARE_RATE_F64)?;
        let apart = cents_above(their_pitch, our_pitch);
        assert!(
            apart.abs() < RATES_MOST_CENTS,
            "note {target}: {apart:.3} cents apart"
        );
    }
    Ok(())
}
