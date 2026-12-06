#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashSet};

use lighttracker_engine::{
    CELL_BYTES, CellField, Effect, Extended, LoopKind, Module, ModuleFormat, NonEmptyVec, Tempo,
    Tuning, extended_of, parse_mtm,
};
use lighttracker_fixtures::charsets::{Charset, printable};
use lighttracker_fixtures::commands::protracker_cmd;
use lighttracker_fixtures::mtm_raw::{RawMtmCell, RawMtmFile, RawMtmSample, raw_mtm};
use lighttracker_fixtures::mtm_song::{MtmSong, mtm_instrument_of, mtm_song_of};
use lighttracker_fixtures::mtm_writer::write_mtm;
use lighttracker_fixtures::primitives::{XorShift32, low_u8_usize, low_u16_usize, low_u32_usize};
use lighttracker_fixtures::song::{
    channel_pans_of, first_module_difference, pattern_of, with_module_parts,
};

const SEED: u32 = 20_261_114;
const RUNS: usize = 150;
const VERSION_1_0: u8 = 0x10;
const TRACK_ROWS: u16 = 64;
const TRACK_ROWS_U32: u32 = 64;

const MTM_PLAIN_NIBBLES: [u8; 14] = [
    protracker_cmd::ARPEGGIO,
    protracker_cmd::PORTA_UP,
    protracker_cmd::PORTA_DOWN,
    protracker_cmd::TONE_PORTA,
    protracker_cmd::VIBRATO,
    protracker_cmd::TONE_PORTA_VOLUME_SLIDE,
    protracker_cmd::VIBRATO_VOLUME_SLIDE,
    protracker_cmd::TREMOLO,
    protracker_cmd::SAMPLE_OFFSET,
    protracker_cmd::VOLUME_SLIDE,
    protracker_cmd::JUMP,
    protracker_cmd::SET_VOLUME,
    protracker_cmd::PATTERN_BREAK,
    protracker_cmd::SPEED_TEMPO,
];

const MTM_SUB_COMMANDS: [u8; 10] = [
    Extended::FineUp.as_u8(),
    Extended::FineDown.as_u8(),
    Extended::Finetune.as_u8(),
    Extended::Pan.as_u8(),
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

fn generate_sample(rng: &mut XorShift32, chars: &[char]) -> RawMtmSample {
    let sixteen = rng.next_bool();
    let frames = if rng.next_bool() {
        0_usize
    } else {
        3 + rng.next_usize(38)
    };
    let looped = rng.next_bool();
    let frame_bytes = if sixteen { 2_usize } else { 1_usize };
    let length = frames * frame_bytes;
    let least = if sixteen { 3_usize } else { 5_usize };
    let (loop_start, loop_end) = if looped && frames >= least {
        let start = rng.next_usize(frames - least + 1);
        let end = start + least + rng.next_usize(frames - (start + least) + 1);
        (
            low_u32_usize(start * frame_bytes),
            low_u32_usize(end * frame_bytes + 1),
        )
    } else {
        (0, 0)
    };
    let mut data = Vec::with_capacity(length);
    for _ in 0..length {
        data.push(u8::try_from(rng.next_bounded(256)).unwrap_or(0));
    }
    let finetune =
        i8::try_from(i32::try_from(rng.next_bounded(256)).unwrap_or(0) - 128).unwrap_or(0);
    RawMtmSample {
        name: random_text(rng, chars, 22),
        length: low_u32_usize(length),
        loop_start,
        loop_end,
        finetune,
        volume: u8::try_from(rng.next_bounded(65)).unwrap_or(0),
        attribute: u8::from(sixteen),
        data,
    }
}

fn generate_command(rng: &mut XorShift32) -> (u8, u8) {
    if rng.next_bool() {
        let nibble_idx = rng.next_usize(MTM_PLAIN_NIBBLES.len());
        let nibble = MTM_PLAIN_NIBBLES.get(nibble_idx).copied().unwrap_or(0);
        let param = if nibble == protracker_cmd::SPEED_TEMPO && rng.next_bounded(4) == 0 {
            u8::try_from(rng.next_bounded(0x20)).unwrap_or(0)
        } else {
            u8::try_from(rng.next_bounded(256)).unwrap_or(0)
        };
        (nibble, param)
    } else {
        let sub_idx = rng.next_usize(MTM_SUB_COMMANDS.len());
        let sub = MTM_SUB_COMMANDS.get(sub_idx).copied().unwrap_or(1);
        let value = u8::try_from(rng.next_bounded(16)).unwrap_or(0);
        (protracker_cmd::EXTENDED, (sub << 4) | value)
    }
}

fn generate_track(rng: &mut XorShift32, instruments: usize) -> Vec<RawMtmCell> {
    let cell_count = rng.next_usize(17);
    let max_inst = instruments.saturating_add(2).min(63);
    let mut cells = Vec::with_capacity(cell_count);
    for _ in 0..cell_count {
        let row = u8::try_from(rng.next_bounded(TRACK_ROWS_U32)).unwrap_or(0);
        let pitch = if rng.next_bool() {
            0
        } else {
            u8::try_from(1 + rng.next_bounded(63)).unwrap_or(1)
        };
        let instrument = low_u8_usize(rng.next_usize(max_inst.saturating_add(1)));
        let (nibble, parameter) = generate_command(rng);
        cells.push((row, pitch, instrument, nibble, parameter));
    }
    cells
}

fn generate_raw_mtm(rng: &mut XorShift32, chars: &[char]) -> RawMtmFile {
    let channels = 1 + rng.next_usize(8);
    let pattern_count = 1 + rng.next_usize(3);
    let track_count = rng.next_usize(7);
    let sample_count = rng.next_usize(5);
    let mut samples = Vec::with_capacity(sample_count);
    for _ in 0..sample_count {
        samples.push(generate_sample(rng, chars));
    }
    let title = random_text(rng, chars, 20);
    let comment_bytes = if rng.next_bool() {
        0
    } else {
        u16::try_from(1 + rng.next_bounded(80)).unwrap_or(1)
    };
    let rows = if rng.next_bool() {
        low_u8_usize(usize::from(TRACK_ROWS))
    } else {
        u8::try_from(1 + rng.next_bounded(TRACK_ROWS_U32)).unwrap_or(1)
    };
    let order_len = 1 + rng.next_usize(24);
    let mut orders = Vec::with_capacity(order_len);
    for _ in 0..order_len {
        orders.push(low_u8_usize(rng.next_usize(pattern_count)));
    }
    let mut pans = Vec::with_capacity(channels);
    for _ in 0..channels {
        pans.push(u8::try_from(rng.next_bounded(16)).unwrap_or(0));
    }
    let mut tracks = Vec::with_capacity(track_count);
    for _ in 0..track_count {
        tracks.push(generate_track(rng, samples.len()));
    }
    let mut patterns = Vec::with_capacity(pattern_count);
    for _ in 0..pattern_count {
        let mut pat = Vec::with_capacity(channels);
        for _ in 0..channels {
            pat.push(low_u16_usize(rng.next_usize(track_count.saturating_add(1))));
        }
        patterns.push(pat);
    }
    RawMtmFile {
        version: VERSION_1_0,
        title,
        last_order: low_u8_usize(order_len - 1),
        orders,
        rows,
        channels: low_u8_usize(channels),
        pans,
        tracks,
        patterns,
        comment_bytes,
        samples,
    }
}

fn effect_label(code: u8) -> String {
    match Effect::from_byte(code) {
        Some(Effect::Arpeggio) => String::from("arpeggio"),
        Some(Effect::PortaUpWithFine) => String::from("portaUpWithFine"),
        Some(Effect::PortaDownWithFine) => String::from("portaDownWithFine"),
        Some(Effect::TonePorta) => String::from("tonePorta"),
        Some(Effect::VibratoHalfDepth) => String::from("vibratoHalfDepth"),
        Some(Effect::TonePortaVolumeSlideFromFirstTick) => {
            String::from("tonePortaVolumeSlideFromFirstTick")
        }
        Some(Effect::VibratoHalfDepthVolumeSlide) => String::from("vibratoHalfDepthVolumeSlide"),
        Some(Effect::Tremolo) => String::from("tremolo"),
        Some(Effect::SampleOffset) => String::from("sampleOffset"),
        Some(Effect::VolumeSlideWithFine) => String::from("volumeSlideWithFine"),
        Some(Effect::Jump) => String::from("jump"),
        Some(Effect::SetVolume) => String::from("setVolume"),
        Some(Effect::PatternBreak) => String::from("patternBreak"),
        Some(Effect::Extended) => String::from("extended"),
        Some(Effect::RetrigOnce) => String::from("retrigOnce"),
        Some(Effect::DelayAsRetrig) => String::from("delayAsRetrig"),
        Some(Effect::SpeedTempo) => String::from("speedTempo"),
        Some(Effect::SpeedTempoResetting) => String::from("speedTempoResetting"),
        Some(
            Effect::PortaUp
            | Effect::PortaDown
            | Effect::Vibrato
            | Effect::TonePortaVolSlide
            | Effect::VibratoVolSlide
            | Effect::SetPan
            | Effect::VolSlide
            | Effect::GlobalVolume
            | Effect::GlobalVolSlide
            | Effect::KeyOff
            | Effect::EnvelopePosition
            | Effect::PanSlide
            | Effect::MultiRetrig
            | Effect::Tremor
            | Effect::ExtraFine
            | Effect::SetSpeed
            | Effect::SetTempo
            | Effect::ArpeggioWithMemory
            | Effect::VibratoVolumeSlideWithFine
            | Effect::TonePortaVolumeSlideWithFine
            | Effect::RetrigFromNote
            | Effect::FineVibrato
            | Effect::GlobalVolumeSlideWithFine
            | Effect::SetPanTo80
            | Effect::ExtendedSt3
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

fn census(generated: &RawMtmFile, module: &Module, cases: &mut BTreeMap<String, usize>) {
    let named: Vec<u16> = generated
        .patterns
        .iter()
        .flatten()
        .copied()
        .filter(|&track| track != 0)
        .collect();
    let unique: HashSet<u16> = named.iter().copied().collect();
    if unique.len() < named.len() {
        bump(cases, "a track two channels share");
    }
    if generated.comment_bytes > 0 {
        bump(cases, "a message");
    }
    if u16::from(generated.rows) < TRACK_ROWS {
        bump(cases, "patterns shorter than 64 rows");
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
            } else if sample.data().iter().any(|&frame| {
                let scaled = f64::from(frame) * 128.0;
                scaled.trunc().to_bits() != scaled.to_bits()
            }) {
                bump(cases, "a sample of 16-bit frames");
            } else {
                bump(cases, "a sample of 8-bit frames");
            }
            bump(
                cases,
                format!("a {} loop", loop_kind_label(sample.loop_().kind())),
            );
            if let Tuning::Relative { relative_note, .. } = sample.tuning()
                && relative_note != 0
                && relative_note != -1
            {
                bump(cases, "a finetune past a semitone");
            }
        }
    }
}

fn base_module() -> Result<Module, String> {
    let base = mtm_song_of(MtmSong {
        patterns: vec![pattern_of(TRACK_ROWS, 1, &[(0, 0, 49, 1, 0, 0, 0)])?],
        orders: vec![0],
        instruments: vec![mtm_instrument_of(
            "square",
            &[0.5, 0.5, 0.5, -0.5, -0.5, -0.5],
            true,
            0,
        )?],
        pans: vec![7],
    })?;
    with_module_parts(&base, |parts| {
        parts.title = Box::from("demo");
    })
}

fn with_cell(volume: u8, effect: u8, parameter: u8) -> Result<Module, String> {
    let base = base_module()?;
    let pattern = pattern_of(TRACK_ROWS, 1, &[(0, 0, 49, 1, volume, effect, parameter)])?;
    with_module_parts(&base, |parts| {
        parts.patterns = Box::new([pattern]);
    })
}

fn assert_refused(module: &Module, named: &str) -> Result<(), String> {
    let err = match write_mtm(module) {
        Ok(_) => {
            return Err(format!(
                "expected write_mtm to refuse module naming '{named}'"
            ));
        }
        Err(err) => err,
    };
    assert!(
        err.starts_with("writeMtm: ") && err.contains(named),
        "expected error starting with 'writeMtm: ' and containing '{named}', got: {err}"
    );
    Ok(())
}

#[test]
fn write_mtm_writes_every_module_a_generated_file_reads_as_with_no_warning() -> Result<(), String> {
    let chars = printable(Charset::Cp437);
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
        let generated = generate_raw_mtm(&mut rng, &chars);
        let parsed = parse_mtm(&raw_mtm(&generated))
            .map_err(|err| format!("a generated file is refused: {err:?}"))?;
        if !parsed.warnings().is_empty() {
            skipped += 1;
            continue;
        }
        passed += 1;
        census(&generated, parsed.module(), &mut cases);
        let bytes = write_mtm(parsed.module())?;
        let again = parse_mtm(&bytes).map_err(|err| format!("refused: {err:?}"))?;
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
        "a track two channels share",
        "a message",
        "patterns shorter than 64 rows",
        "a note without an instrument",
        "an instrument past the samples",
        "effect arpeggio",
        "effect portaUpWithFine",
        "effect portaDownWithFine",
        "effect tonePorta",
        "effect vibratoHalfDepth",
        "effect tonePortaVolumeSlideFromFirstTick",
        "effect vibratoHalfDepthVolumeSlide",
        "effect tremolo",
        "effect sampleOffset",
        "effect volumeSlideWithFine",
        "effect jump",
        "effect setVolume",
        "effect patternBreak",
        "effect extended",
        "effect retrigOnce",
        "effect delayAsRetrig",
        "effect speedTempo",
        "effect speedTempoResetting",
        "E sub-command fineUp",
        "E sub-command fineDown",
        "E sub-command finetune",
        "E sub-command pan",
        "E sub-command fineVolUp",
        "E sub-command fineVolDown",
        "E sub-command cut",
        "E sub-command patternDelay",
        "an empty sample",
        "a sample of 8-bit frames",
        "a sample of 16-bit frames",
        "a none loop",
        "a forward loop",
        "a finetune past a semitone",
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
    let bytes = write_mtm(&base)?;
    let read = parse_mtm(&bytes).map_err(|err| format!("refused: {err:?}"))?;
    assert_eq!(first_module_difference(read.module(), &base), None);
    Ok(())
}

#[test]
fn refused_another_format() -> Result<(), String> {
    let module = with_module_parts(&base_module()?, |parts| {
        parts.format = ModuleFormat::Ult;
    })?;
    assert_refused(&module, "format")
}

#[test]
fn refused_pan_between_two_of_multitrackers_sixteen_steps() -> Result<(), String> {
    let pans = channel_pans_of(&[100.0])?;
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
    let module = with_cell(0x30, 0, 0)?;
    assert_refused(
        &module,
        &format!("patterns[0].cells[{}]", CellField::Volume.offset()),
    )
}

#[test]
fn refused_command_multitracker_lacks() -> Result<(), String> {
    let module = with_cell(0, Effect::RetrigFromNote.as_u8(), 0x11)?;
    assert_refused(
        &module,
        &format!("patterns[0].cells[{}]", CellField::Effect.offset()),
    )
}

#[test]
fn refused_jump_table() -> Result<(), String> {
    let module = with_module_parts(&base_module()?, |parts| {
        parts.jump_targets = Some(Box::new([1]));
    })?;
    assert_refused(&module, "jumpTargets")
}

#[test]
fn refused_end_code_between_two_orders() -> Result<(), String> {
    let orders = NonEmptyVec::try_from_vec(vec![0, 0]).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base_module()?, |parts| {
        parts.orders = orders;
        parts.sequence_ends = Box::new([0]);
    })?;
    assert_refused(&module, "sequenceEnds")
}
