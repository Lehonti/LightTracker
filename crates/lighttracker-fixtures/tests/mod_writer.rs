#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::f64::consts::PI;

use lighttracker_engine::{
    CELL_BYTES, CellField, Effect, Extended, LoopKind, Module, ModuleFormat, PROTRACKER_PERIODS,
    Tempo, Tuning, extended_of, f64_to_f32, outside_protracker_mode_rules, parse_mod,
};
use lighttracker_fixtures::charsets::{Charset, printable};
use lighttracker_fixtures::commands::{LED_FILTER_SUB_COMMAND, protracker_cmd};
use lighttracker_fixtures::libopenmpt::{level_db, render_tracker};
use lighttracker_fixtures::mod_raw::{RawModCell, RawModFile, RawModSample, raw_mod};
use lighttracker_fixtures::mod_song::{ModSong, mod_instrument_of, mod_song_of};
use lighttracker_fixtures::mod_writer::write_mod;
use lighttracker_fixtures::primitives::{XorShift32, low_u8_usize, round_i32, usize_to_f64};
use lighttracker_fixtures::song::{
    channel_pans_of, first_module_difference, pattern_of, with_module_parts,
};

const SEED: u32 = 20_261_117;
const RUNS: usize = 150;
const PATTERN_ROWS: u16 = 64;
const PATTERN_ROWS_U32: u32 = 64;

const MOD_PLAIN_NIBBLES: [u8; 15] = [
    protracker_cmd::ARPEGGIO,
    protracker_cmd::PORTA_UP,
    protracker_cmd::PORTA_DOWN,
    protracker_cmd::TONE_PORTA,
    protracker_cmd::VIBRATO,
    protracker_cmd::TONE_PORTA_VOLUME_SLIDE,
    protracker_cmd::VIBRATO_VOLUME_SLIDE,
    protracker_cmd::TREMOLO,
    protracker_cmd::SET_PAN,
    protracker_cmd::SAMPLE_OFFSET,
    protracker_cmd::VOLUME_SLIDE,
    protracker_cmd::JUMP,
    protracker_cmd::SET_VOLUME,
    protracker_cmd::PATTERN_BREAK,
    protracker_cmd::SPEED_TEMPO,
];

const MOD_SUB_COMMANDS: [u8; 14] = [
    LED_FILTER_SUB_COMMAND,
    Extended::FineUp.as_u8(),
    Extended::FineDown.as_u8(),
    Extended::Glissando.as_u8(),
    Extended::VibratoWave.as_u8(),
    Extended::Finetune.as_u8(),
    Extended::Loop.as_u8(),
    Extended::TremoloWave.as_u8(),
    Extended::Retrig.as_u8(),
    Extended::FineVolUp.as_u8(),
    Extended::FineVolDown.as_u8(),
    Extended::Cut.as_u8(),
    Extended::Delay.as_u8(),
    Extended::PatternDelay.as_u8(),
];

fn random_text(rng: &mut XorShift32, chars: &[char], max_length: usize) -> String {
    let len = rng.next_usize(max_length.saturating_add(1));
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        let pick = rng.next_usize(chars.len());
        if let Some(&ch) = chars.get(pick) {
            out.push(ch);
        }
    }
    out.trim_end().to_owned()
}

fn generate_sample(rng: &mut XorShift32, chars: &[char]) -> RawModSample {
    let words: u16 = match rng.next_bounded(3) {
        0 => 0,
        1 => 1,
        _ => u16::try_from(2 + rng.next_bounded(39)).unwrap_or(2),
    };
    let looped = rng.next_bool();
    let (loop_start, loop_length) = if looped && words >= 5 {
        let start = u16::try_from(rng.next_bounded(u32::from(words - 5) + 1)).unwrap_or(0);
        let max_len = u32::from(words - start);
        let len = u16::try_from(5 + rng.next_bounded(max_len - 5 + 1)).unwrap_or(5);
        (start, len)
    } else if rng.next_bool() {
        (0, 0)
    } else {
        (0, 1)
    };
    let byte_len = usize::from(words) * 2;
    let mut data = Vec::with_capacity(byte_len);
    for _ in 0..byte_len {
        data.push(u8::try_from(rng.next_bounded(256)).unwrap_or(0));
    }
    RawModSample {
        name: random_text(rng, chars, 22),
        length: words,
        finetune: u8::try_from(rng.next_bounded(16)).unwrap_or(0),
        volume: u8::try_from(rng.next_bounded(65)).unwrap_or(0),
        loop_start,
        loop_length,
        data,
    }
}

fn generate_command(rng: &mut XorShift32) -> (u8, u8) {
    if rng.next_bool() {
        let nibble_idx = rng.next_usize(MOD_PLAIN_NIBBLES.len());
        let nibble = MOD_PLAIN_NIBBLES.get(nibble_idx).copied().unwrap_or(0);
        let param = u8::try_from(rng.next_bounded(256)).unwrap_or(0);
        (nibble, param)
    } else {
        let sub_idx = rng.next_usize(MOD_SUB_COMMANDS.len());
        let sub = MOD_SUB_COMMANDS.get(sub_idx).copied().unwrap_or(0);
        let value = u8::try_from(rng.next_bounded(16)).unwrap_or(0);
        (protracker_cmd::EXTENDED, (sub << 4) | value)
    }
}

fn generate_pattern_cells(
    rng: &mut XorShift32,
    sample_count: usize,
    hardware_periods: &[u16],
) -> Vec<RawModCell> {
    let cell_count = rng.next_usize(25);
    let mut cells = Vec::with_capacity(cell_count);
    for _ in 0..cell_count {
        let row = u8::try_from(rng.next_bounded(PATTERN_ROWS_U32)).unwrap_or(0);
        let channel = u8::try_from(rng.next_bounded(4)).unwrap_or(0);
        let period = if rng.next_bool() {
            0
        } else {
            let pick = rng.next_usize(hardware_periods.len());
            hardware_periods.get(pick).copied().unwrap_or(428)
        };
        let instrument = if rng.next_bool() {
            low_u8_usize(rng.next_usize(sample_count.saturating_add(3)))
        } else {
            u8::try_from(16 + rng.next_bounded(16)).unwrap_or(16)
        };
        let (nibble, parameter) = generate_command(rng);
        cells.push((row, channel, period, instrument, nibble, parameter));
    }
    cells
}

fn generate_raw_mod(rng: &mut XorShift32, chars: &[char], hardware_periods: &[u16]) -> RawModFile {
    let pattern_count = 1 + rng.next_usize(3);
    let sample_count = rng.next_usize(6);
    let mut samples = Vec::with_capacity(sample_count);
    for _ in 0..sample_count {
        samples.push(generate_sample(rng, chars));
    }
    let title = random_text(rng, chars, 20);
    let order_len = 1 + rng.next_usize(24);
    let mut orders = Vec::with_capacity(order_len + 1);
    for _ in 0..order_len {
        orders.push(low_u8_usize(rng.next_usize(pattern_count)));
    }
    let hidden = rng.next_bool();
    let raw_restart: u8 = if rng.next_bool() {
        0x7f
    } else {
        u8::try_from(rng.next_bounded(2)).unwrap_or(0)
    };
    let mut patterns = Vec::with_capacity(pattern_count + usize::from(hidden));
    for _ in 0..pattern_count {
        patterns.push(generate_pattern_cells(rng, samples.len(), hardware_periods));
    }
    if hidden {
        patterns.push(Vec::new());
        orders.push(low_u8_usize(patterns.len() - 1));
    }
    let song_length = low_u8_usize(order_len);
    let restart = if raw_restart < song_length {
        raw_restart
    } else {
        0x7f
    };
    RawModFile {
        title,
        samples,
        song_length,
        restart,
        orders,
        signature: String::from("M.K."),
        patterns,
        pattern_bytes: None,
    }
}

fn effect_label(code: u8) -> String {
    match Effect::from_byte(code) {
        Some(Effect::Arpeggio) => String::from("arpeggio"),
        Some(Effect::PortaUp) => String::from("portaUp"),
        Some(Effect::PortaDown) => String::from("portaDown"),
        Some(Effect::TonePorta) => String::from("tonePorta"),
        Some(Effect::Vibrato) => String::from("vibrato"),
        Some(Effect::TonePortaVolSlide) => String::from("tonePortaVolSlide"),
        Some(Effect::VibratoVolSlide) => String::from("vibratoVolSlide"),
        Some(Effect::Tremolo) => String::from("tremolo"),
        Some(Effect::SetPan) => String::from("setPan"),
        Some(Effect::SampleOffset) => String::from("sampleOffset"),
        Some(Effect::VolSlide) => String::from("volSlide"),
        Some(Effect::Jump) => String::from("jump"),
        Some(Effect::SetVolume) => String::from("setVolume"),
        Some(Effect::PatternBreak) => String::from("patternBreak"),
        Some(Effect::Extended) => String::from("extended"),
        Some(Effect::SpeedTempo) => String::from("speedTempo"),
        Some(
            Effect::GlobalVolume
            | Effect::GlobalVolSlide
            | Effect::KeyOff
            | Effect::EnvelopePosition
            | Effect::PanSlide
            | Effect::MultiRetrig
            | Effect::Tremor
            | Effect::ExtraFine
            | Effect::SetSpeed
            | Effect::SetTempo
            | Effect::VolumeSlideWithFine
            | Effect::PortaDownWithFine
            | Effect::PortaUpWithFine
            | Effect::ArpeggioWithMemory
            | Effect::VibratoVolumeSlideWithFine
            | Effect::TonePortaVolumeSlideWithFine
            | Effect::RetrigFromNote
            | Effect::FineVibrato
            | Effect::GlobalVolumeSlideWithFine
            | Effect::SetPanTo80
            | Effect::ExtendedSt3
            | Effect::VibratoHalfDepth
            | Effect::TonePortaVolumeSlideFromFirstTick
            | Effect::VibratoHalfDepthVolumeSlide
            | Effect::RetrigOnce
            | Effect::DelayAsRetrig
            | Effect::SpeedTempoResetting
            | Effect::TempoByte
            | Effect::JumpAtPatternEnd
            | Effect::ArpeggioByNote
            | Effect::VibratoLeading
            | Effect::VibratoLeadingVolumeSlide
            | Effect::TremoloAcrossNotes
            | Effect::SetVolumeOf256
            | Effect::SampleOffsetBy1024
            | Effect::ExitLoop
            | Effect::FrequencySlideUp
            | Effect::FrequencySlideDown
            | Effect::FrequencyPorta
            | Effect::FrequencyAdjust
            | Effect::FrequencyVibrato
            | Effect::BalanceSlide
            | Effect::SlotRetrig
            | Effect::EndsLasting
            | Effect::FarRetrig
            | Effect::FarVibratoSpeed
            | Effect::FarVolumeSlideUp
            | Effect::FarSustainedVibrato
            | Effect::ReverseSampleOffset
            | Effect::ParameterOnly
            | Effect::FarNotePort
            | Effect::FarFineTempo,
        )
        | None => code.to_string(),
    }
}

fn extended_label(sub: u8) -> String {
    match extended_of(sub) {
        Some(Extended::FineUp) => String::from("fineUp"),
        Some(Extended::FineDown) => String::from("fineDown"),
        Some(Extended::Glissando) => String::from("glissando"),
        Some(Extended::VibratoWave) => String::from("vibratoWave"),
        Some(Extended::Finetune) => String::from("finetune"),
        Some(Extended::Loop) => String::from("loop"),
        Some(Extended::TremoloWave) => String::from("tremoloWave"),
        Some(Extended::Pan) => String::from("pan"),
        Some(Extended::Retrig) => String::from("retrig"),
        Some(Extended::FineVolUp) => String::from("fineVolUp"),
        Some(Extended::FineVolDown) => String::from("fineVolDown"),
        Some(Extended::Cut) => String::from("cut"),
        Some(Extended::Delay) => String::from("delay"),
        Some(Extended::PatternDelay) => String::from("patternDelay"),
        Some(Extended::InvertLoop) => String::from("invertLoop"),
        None => sub.to_string(),
    }
}

fn loop_kind_label(kind: LoopKind) -> &'static str {
    match kind {
        LoopKind::None => "none",
        LoopKind::Forward => "forward",
        LoopKind::PingPong => "pingpong",
    }
}

fn bump(cases: &mut BTreeMap<String, usize>, name: impl Into<String>) {
    *cases.entry(name.into()).or_insert(0) += 1;
}

fn census(generated: &RawModFile, module: &Module, cases: &mut BTreeMap<String, usize>) {
    if generated.orders.len() > usize::from(generated.song_length) {
        bump(cases, "a pattern no order plays");
    }
    if module.restart_order() > 0 {
        bump(cases, "a restart past the first order");
    }
    if module.rules() == outside_protracker_mode_rules() {
        bump(cases, "a file outside ProTracker mode");
    }
    for pattern in module.patterns() {
        for cell in pattern.cells().chunks_exact(CELL_BYTES) {
            let played = cell.get(CellField::Note.offset()).copied().unwrap_or(0);
            let instrument = cell
                .get(CellField::Instrument.offset())
                .copied()
                .unwrap_or(0);
            let effect = cell.get(CellField::Effect.offset()).copied().unwrap_or(0);
            let parameter = cell
                .get(CellField::Parameter.offset())
                .copied()
                .unwrap_or(0);
            if played != 0 && instrument == 0 {
                bump(cases, "a note without an instrument");
            }
            if usize::from(instrument) > generated.samples.len() {
                bump(cases, "an instrument past the samples");
            }
            if instrument >= 0x10 {
                bump(cases, "an instrument of five bits");
            }
            if effect != 0 || parameter != 0 {
                bump(cases, format!("effect {}", effect_label(effect)));
            }
            if effect == Effect::Extended.as_u8() {
                bump(
                    cases,
                    format!("E sub-command {}", extended_label(parameter >> 4)),
                );
            }
        }
    }
    for instrument in module.instruments() {
        for sample in instrument.samples() {
            if sample.data().is_empty() {
                bump(cases, "an empty sample");
            } else {
                bump(cases, "a sample of 8-bit frames");
            }
            bump(
                cases,
                format!("a {} loop", loop_kind_label(sample.loop_().kind())),
            );
            if let Tuning::Relative { finetune, .. } = sample.tuning()
                && finetune < 0
            {
                bump(cases, "a finetune down");
            }
        }
    }
}

fn tone_wave() -> Vec<f32> {
    (0..32_usize)
        .map(|frame| {
            let q = round_i32(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            if q == 0 {
                0.0_f32
            } else {
                f64_to_f32(f64::from(q) / 128.0)
            }
        })
        .collect()
}

fn base_module() -> Result<Module, String> {
    let base = mod_song_of(ModSong {
        patterns: vec![pattern_of(PATTERN_ROWS, 4, &[(0, 0, 49, 1, 0, 0, 0)])?],
        orders: vec![0],
        instruments: vec![mod_instrument_of("tone", &tone_wave(), true, 0)?],
    })?;
    with_module_parts(&base, |parts| {
        parts.title = Box::from("demo");
    })
}

fn with_cell(note: u8, volume: u8, effect: u8, parameter: u8) -> Result<Module, String> {
    let base = base_module()?;
    let pattern = pattern_of(
        PATTERN_ROWS,
        4,
        &[(0, 0, note, 1, volume, effect, parameter)],
    )?;
    with_module_parts(&base, |parts| {
        parts.patterns = Box::new([pattern]);
    })
}

fn assert_refused(module: &Module, named: &str) -> Result<(), String> {
    let err = match write_mod(module) {
        Ok(_) => {
            return Err(format!(
                "expected write_mod to refuse module naming '{named}'"
            ));
        }
        Err(err) => err,
    };
    assert!(
        err.starts_with("writeMod: ") && err.contains(named),
        "expected error starting with 'writeMod: ' and containing '{named}', got: {err}"
    );
    Ok(())
}

#[test]
fn write_mod_writes_every_module_a_generated_file_reads_as_with_no_warning() -> Result<(), String> {
    let chars = printable(Charset::ProTrackerLatin1);
    let hardware_periods = PROTRACKER_PERIODS
        .get(24..60)
        .ok_or_else(|| String::from("PROTRACKER_PERIODS missing 24..60"))?;
    let mut rng = XorShift32::new(SEED);
    let mut cases: BTreeMap<String, usize> = BTreeMap::new();
    let mut passed = 0_usize;
    let mut skipped = 0_usize;
    let max_attempts = RUNS * 10;
    let mut attempts = 0_usize;

    while passed < RUNS {
        assert!(
            attempts < max_attempts,
            "exceeded {max_attempts} attempts ({passed} passed, {skipped} skipped)"
        );
        attempts += 1;
        let generated = generate_raw_mod(&mut rng, &chars, hardware_periods);
        let parsed = parse_mod(&raw_mod(&generated))
            .map_err(|err| format!("a generated file is refused: {err:?}"))?;
        if !parsed.warnings().is_empty() {
            skipped += 1;
            continue;
        }
        passed += 1;
        census(&generated, parsed.module(), &mut cases);
        let bytes = write_mod(parsed.module())?;
        let again = parse_mod(&bytes).map_err(|err| format!("refused: {err:?}"))?;
        assert!(
            again.warnings().is_empty(),
            "expected no warnings on round-trip, got {:?}",
            again.warnings()
        );
        assert_eq!(
            first_module_difference(again.module(), parsed.module()),
            None
        );
    }

    assert!(
        skipped <= RUNS / 10,
        "{skipped} generated files skipped for a warning, beside {RUNS} read with none"
    );

    let required = [
        "a pattern no order plays",
        "a restart past the first order",
        "a file outside ProTracker mode",
        "a note without an instrument",
        "an instrument past the samples",
        "an instrument of five bits",
        "effect arpeggio",
        "effect portaUp",
        "effect portaDown",
        "effect tonePorta",
        "effect vibrato",
        "effect tonePortaVolSlide",
        "effect vibratoVolSlide",
        "effect tremolo",
        "effect sampleOffset",
        "effect volSlide",
        "effect jump",
        "effect setVolume",
        "effect patternBreak",
        "effect extended",
        "effect speedTempo",
        "E sub-command 0",
        "E sub-command fineUp",
        "E sub-command fineDown",
        "E sub-command glissando",
        "E sub-command vibratoWave",
        "E sub-command finetune",
        "E sub-command loop",
        "E sub-command tremoloWave",
        "E sub-command retrig",
        "E sub-command fineVolUp",
        "E sub-command fineVolDown",
        "E sub-command cut",
        "E sub-command delay",
        "E sub-command patternDelay",
        "an empty sample",
        "a sample of 8-bit frames",
        "a none loop",
        "a forward loop",
        "a finetune down",
    ];
    for name in required {
        assert!(
            cases.get(name).copied().unwrap_or(0) > 0,
            "the generated modules held {name}"
        );
    }
    Ok(())
}

#[test]
fn base_module_writes_so_each_refusal_comes_from_its_one_change() -> Result<(), String> {
    let base = base_module()?;
    let bytes = write_mod(&base)?;
    let read = parse_mod(&bytes).map_err(|err| format!("refused: {err:?}"))?;
    assert_eq!(first_module_difference(read.module(), &base), None);
    Ok(())
}

#[test]
fn refused_another_format() -> Result<(), String> {
    let module = with_module_parts(&base_module()?, |parts| {
        parts.format = ModuleFormat::Mtm;
    })?;
    assert_refused(&module, "format")
}

#[test]
fn refused_pans_of_its_own() -> Result<(), String> {
    let pans = channel_pans_of(&[128.0, 128.0, 128.0, 128.0])?;
    let module = with_module_parts(&base_module()?, |parts| {
        parts.channel_pans = Some(pans);
    })?;
    assert_refused(&module, "channelPans")
}

#[test]
fn refused_tempo_of_its_own() -> Result<(), String> {
    let tempo = Tempo::new(140.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base_module()?, |parts| {
        parts.default_tempo = tempo;
    })?;
    assert_refused(&module, "defaultTempo")
}

#[test]
fn refused_volume_column() -> Result<(), String> {
    let module = with_cell(49, 0x30, 0, 0)?;
    assert_refused(
        &module,
        &format!("patterns[0].cells[{}]", CellField::Volume.offset()),
    )
}

#[test]
fn refused_note_protracker_table_lacks() -> Result<(), String> {
    let module = with_cell(10, 0, 0, 0)?;
    assert_refused(
        &module,
        &format!("patterns[0].cells[{}]", CellField::Note.offset()),
    )
}

#[test]
fn refused_command_protracker_lacks() -> Result<(), String> {
    let module = with_cell(49, 0, Effect::RetrigFromNote.as_u8(), 0x11)?;
    assert_refused(
        &module,
        &format!("patterns[0].cells[{}]", CellField::Effect.offset()),
    )
}

#[test]
fn refused_pan_under_0x30() -> Result<(), String> {
    let module = with_cell(49, 0, Effect::SetPan.as_u8(), 0x20)?;
    assert_refused(&module, "EffectNotPlayed")
}

#[test]
fn refused_sample_of_odd_frame_count() -> Result<(), String> {
    let tone = tone_wave();
    let odd = tone
        .get(..31)
        .ok_or_else(|| String::from("tone shorter than 31 frames"))?;
    let inst = mod_instrument_of("tone", odd, false, 0)?;
    let module = with_module_parts(&base_module()?, |parts| {
        parts.instruments = Box::new([inst]);
    })?;
    assert_refused(&module, "instruments[0].samples[0].data")
}

#[test]
fn libopenmpt_reads_written_file_and_plays_its_note() -> Result<(), String> {
    let bytes = write_mod(&base_module()?)?;
    let pcm = render_tracker(&bytes, 48_000)?;
    assert!(
        usize_to_f64(pcm.left.len()) >= 7.68 * 48_000.0,
        "premise: libopenmpt plays the whole pattern: {} frames",
        pcm.left.len()
    );
    let body = pcm
        .left
        .get(4_800..48_000)
        .ok_or_else(|| String::from("rendered left channel shorter than 48000 frames"))?;
    let db = level_db(body);
    assert!(
        db > -20.0,
        "the note sounds on the left, where channel 1 is panned: {db:.1} dB"
    );
    Ok(())
}
