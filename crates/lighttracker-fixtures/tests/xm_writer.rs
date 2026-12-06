#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::num::{NonZeroU8, NonZeroU32};

use lighttracker_engine::{
    Amplification, CELL_BYTES, CellField, ChannelCount, ENVELOPE_MAX, Envelope, EnvelopePoint,
    EnvelopeValue, FrequencyModel, GlobalVolume, Instrument, InstrumentParts, KEYMAP_NOTES,
    LoopKind, MAX_ENVELOPE_POINTS, MiddleCRate, Module, ModuleFormat, ModuleParts, NonEmptyVec,
    Pattern, PatternRows, Sample, SampleLoop, SampleParts, SampleVolume, ScreamTrackerRuleOptions,
    Tempo, Tuning, VibratoType, f64_to_f32, fast_tracker_rules, parse_xm, scream_tracker_rules,
};
use lighttracker_fixtures::charsets::{Charset, printable};
use lighttracker_fixtures::primitives::{
    XorShift32, fits_signed_8_bit, low_u8_usize, low_u16_usize,
};
use lighttracker_fixtures::showcase::{SHOWCASE_XM, showcase_module};
use lighttracker_fixtures::song::{
    channel_pans_of, empty_xm_instrument, envelope_of, first_module_difference, instrument_of,
    pattern_of, sample_loop, sample_of, song_of, with_instrument_parts, with_module_parts,
    with_sample_parts,
};
use lighttracker_fixtures::xm_writer::{STEPS_8, STEPS_16, write_xm};

const SEED: u32 = 20_261_114;
const RUNS: usize = 300;
const SONG_TEXT_BYTES: usize = 20;
const NAME_BYTES: usize = 22;
const MAX_CELLS: usize = 256;
const MAX_ROWS: usize = 256;

fn gen_text(rng: &mut XorShift32, chars: &[char], max_len: usize) -> String {
    let len = rng.next_usize(max_len.saturating_add(1));
    let mut s = String::with_capacity(len);
    for _ in 0..len {
        let pick = rng.next_usize(chars.len());
        if let Some(&ch) = chars.get(pick) {
            s.push(ch);
        }
    }
    s.trim_end().to_owned()
}

fn gen_byte(rng: &mut XorShift32) -> u8 {
    low_u8_usize(rng.next_usize(256))
}

fn gen_i8(rng: &mut XorShift32) -> i8 {
    i8::from_le_bytes([gen_byte(rng)])
}

fn gen_u16(rng: &mut XorShift32) -> u16 {
    low_u16_usize(rng.next_usize(65_536))
}

fn gen_loop(rng: &mut XorShift32, length: usize) -> Result<SampleLoop, String> {
    if length < 2 || rng.next_bool() {
        return Ok(SampleLoop::None);
    }
    let max_start = length.saturating_sub(2);
    let start = rng.next_usize(max_start.saturating_add(1));
    let max_len = length.saturating_sub(start);
    let span_len = 2_usize.saturating_add(rng.next_usize(max_len.saturating_sub(1)));
    let start_u32 = u32::try_from(start).map_err(|_| String::from("loop start fits u32"))?;
    let len_u32 = u32::try_from(span_len).map_err(|_| String::from("loop length fits u32"))?;
    let kind = if rng.next_bool() {
        LoopKind::Forward
    } else {
        LoopKind::PingPong
    };
    sample_loop(kind, start_u32, len_u32)
}

fn gen_sample(rng: &mut XorShift32, chars: &[char]) -> Result<Sample, String> {
    let is_16 = rng.next_bool();
    let steps = if is_16 { STEPS_16 } else { STEPS_8 };
    let length = rng.next_usize(41);
    let mut data = Vec::with_capacity(length);
    let range = u32::try_from(steps.saturating_mul(2)).map_err(|_| String::from("steps range"))?;
    for _ in 0..length {
        let draw =
            i32::try_from(rng.next_bounded(range)).map_err(|_| String::from("level draw"))?;
        let level = draw - steps;
        let frame = if level == 0 {
            0.0_f32
        } else {
            f64_to_f32(f64::from(level) / f64::from(steps))
        };
        data.push(frame);
    }
    let name = gen_text(rng, chars, NAME_BYTES);
    let loop_ = gen_loop(rng, length)?;
    let vol_val = f64::from(rng.next_bounded(65));
    let volume = SampleVolume::new(vol_val).map_err(|e| e.to_string())?;
    let finetune = gen_i8(rng);
    let panning = gen_byte(rng);
    let relative_note = gen_i8(rng);
    Sample::new(SampleParts {
        name: name.into_boxed_str(),
        data: data.into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_,
        volume,
        panning: Some(panning),
        tuning: Tuning::Relative {
            relative_note,
            finetune,
        },
    })
    .map_err(|e| e.to_string())
}

fn gen_envelope(rng: &mut XorShift32) -> Result<Option<Envelope>, String> {
    if rng.next_bool() {
        return Ok(None);
    }
    let count = 1_usize.saturating_add(rng.next_usize(MAX_ENVELOPE_POINTS));
    let mut points = Vec::with_capacity(count);
    for _ in 0..count {
        let tick = gen_u16(rng);
        let raw_val = low_u8_usize(rng.next_usize(usize::from(ENVELOPE_MAX).saturating_add(1)));
        let value = EnvelopeValue::new(raw_val).map_err(|e| e.to_string())?;
        points.push(EnvelopePoint { tick, value });
    }
    let sustain = if rng.next_bool() {
        Some(low_u8_usize(rng.next_usize(count)))
    } else {
        None
    };
    let loop_bounds = if rng.next_bool() {
        let start = rng.next_usize(count);
        let end = start.saturating_add(rng.next_usize(count.saturating_sub(start)));
        Some((low_u8_usize(start), low_u8_usize(end)))
    } else {
        None
    };
    let nev = NonEmptyVec::try_from_vec(points).map_err(|e| e.to_string())?;
    Envelope::new(nev, sustain, loop_bounds)
        .map(Some)
        .map_err(|e| e.to_string())
}

fn gen_instrument(rng: &mut XorShift32, chars: &[char]) -> Result<Instrument, String> {
    let count = rng.next_usize(5);
    if count == 0 {
        return empty_xm_instrument(&gen_text(rng, chars, NAME_BYTES));
    }
    let name = gen_text(rng, chars, NAME_BYTES);
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        samples.push(gen_sample(rng, chars)?);
    }
    let mut keymap = [0_u8; KEYMAP_NOTES];
    for slot in &mut keymap {
        *slot = low_u8_usize(rng.next_usize(count));
    }
    let volume_envelope = gen_envelope(rng)?;
    let panning_envelope = gen_envelope(rng)?;
    let vibrato_type = match rng.next_bounded(4) {
        0 => VibratoType::Sine,
        1 => VibratoType::Square,
        2 => VibratoType::RampDown,
        _ => VibratoType::RampUp,
    };
    Instrument::new(InstrumentParts {
        name: name.into_boxed_str(),
        samples: samples.into_boxed_slice(),
        keymap,
        volume_envelope,
        panning_envelope,
        vibrato_type,
        vibrato_sweep: gen_byte(rng),
        vibrato_depth: gen_byte(rng),
        vibrato_rate: gen_byte(rng),
        fadeout: gen_u16(rng),
    })
    .map_err(|e| e.to_string())
}

fn gen_field(rng: &mut XorShift32) -> u8 {
    if rng.next_bool() {
        0
    } else {
        low_u8_usize(1_usize.saturating_add(rng.next_usize(255)))
    }
}

fn gen_pattern(rng: &mut XorShift32, channels: u8) -> Result<Pattern, String> {
    let ch_usize = usize::from(channels);
    let max_rows = MAX_ROWS.min((MAX_CELLS / ch_usize).max(1));
    let rows = 1_usize.saturating_add(rng.next_usize(max_rows));
    let rows_u16 = u16::try_from(rows).map_err(|_| String::from("rows fit u16"))?;
    let cell_count = rows.saturating_mul(ch_usize);
    let total_bytes = cell_count.saturating_mul(CELL_BYTES);
    let is_empty = rng.next_bounded(5) == 0;
    let mut cells = vec![0_u8; total_bytes];
    if !is_empty {
        for slot in &mut cells {
            *slot = gen_field(rng);
        }
    }
    let pr = PatternRows::new(rows_u16).map_err(|e| e.to_string())?;
    let cc = ChannelCount::new(channels).map_err(|e| e.to_string())?;
    Pattern::new(pr, cc, cells.into_boxed_slice()).map_err(|e| e.to_string())
}

fn gen_module(rng: &mut XorShift32, chars: &[char]) -> Result<Module, String> {
    let channels = low_u8_usize(1_usize.saturating_add(rng.next_usize(32)));
    let pattern_count = 1_usize.saturating_add(rng.next_usize(4));
    let title = gen_text(rng, chars, SONG_TEXT_BYTES);
    let tracker = gen_text(rng, chars, SONG_TEXT_BYTES);
    let order_len = 1_usize.saturating_add(rng.next_usize(256));
    let mut orders = Vec::with_capacity(order_len);
    for _ in 0..order_len {
        orders.push(low_u8_usize(rng.next_usize(pattern_count)));
    }
    let restart_order = low_u16_usize(rng.next_usize(order_len));
    let mut patterns = Vec::with_capacity(pattern_count);
    for _ in 0..pattern_count {
        patterns.push(gen_pattern(rng, channels)?);
    }
    let inst_count = rng.next_usize(5);
    let mut instruments = Vec::with_capacity(inst_count);
    for _ in 0..inst_count {
        instruments.push(gen_instrument(rng, chars)?);
    }
    let periods = if rng.next_bool() {
        FrequencyModel::Linear
    } else {
        FrequencyModel::Period
    };
    let speed_raw = low_u8_usize(1_usize.saturating_add(rng.next_usize(31)));
    let tempo_raw = 32_u32.saturating_add(rng.next_bounded(224));

    let cc = ChannelCount::new(channels).map_err(|e| e.to_string())?;
    let ord = NonEmptyVec::try_from_vec(orders).map_err(|e| e.to_string())?;
    let default_speed =
        NonZeroU8::new(speed_raw).ok_or_else(|| String::from("speed is non-zero"))?;
    let default_tempo = Tempo::new(f64::from(tempo_raw)).map_err(|e| e.to_string())?;
    let global_volume = GlobalVolume::new(64).map_err(|e| e.to_string())?;
    let amplification = Amplification::new(1.0).map_err(|e| e.to_string())?;

    Module::new(ModuleParts {
        format: ModuleFormat::Xm,
        rules: fast_tracker_rules(periods),
        title: title.into_boxed_str(),
        tracker: tracker.into_boxed_str(),
        channels: cc,
        channel_pans: None,
        orders: ord,
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order,
        patterns: patterns.into_boxed_slice(),
        instruments: instruments.into_boxed_slice(),
        default_speed,
        default_tempo,
        global_volume,
        amplification,
    })
    .map_err(|e| e.to_string())
}

#[derive(Debug, Default)]
struct Seen {
    volume_bytes: BTreeSet<u8>,
    effect_bytes: BTreeSet<u8>,
    cases: BTreeMap<&'static str, usize>,
}

impl Seen {
    fn bump(&mut self, name: &'static str) {
        let entry = self.cases.entry(name).or_insert(0);
        *entry = entry.saturating_add(1);
    }
}

fn census(module: &Module, seen: &mut Seen) {
    match module.rules().periods {
        FrequencyModel::Linear => seen.bump("linear frequencies"),
        FrequencyModel::Period => seen.bump("period frequencies"),
        FrequencyModel::Hertz => seen.bump("hertz frequencies"),
        FrequencyModel::ProTracker => seen.bump("protracker frequencies"),
    }
    for pattern in module.patterns() {
        if pattern.cells().iter().all(|&value| value == 0) {
            seen.bump("a pattern of empty cells");
        }
        for cell in pattern.cells().chunks_exact(CELL_BYTES) {
            let note = cell.get(CellField::Note.offset()).copied().unwrap_or(0);
            let inst = cell
                .get(CellField::Instrument.offset())
                .copied()
                .unwrap_or(0);
            let vol = cell.get(CellField::Volume.offset()).copied().unwrap_or(0);
            let eff = cell.get(CellField::Effect.offset()).copied().unwrap_or(0);
            let param = cell
                .get(CellField::Parameter.offset())
                .copied()
                .unwrap_or(0);
            seen.volume_bytes.insert(vol);
            seen.effect_bytes.insert(eff);
            let four_set = note != 0 && inst != 0 && vol != 0 && eff != 0;
            if four_set {
                if note >= 0x80 {
                    seen.bump("note, instrument, volume and effect set, note 0x80 or above");
                } else {
                    seen.bump("note, instrument, volume and effect set");
                }
            }
            if (note != 0 || inst != 0 || vol != 0 || eff != 0 || param != 0) && !four_set {
                seen.bump("a cell with some fields set");
            }
        }
    }
    for instrument in module.instruments() {
        if instrument.samples().is_empty() {
            seen.bump("an instrument without samples");
        }
        let distinct_keymap: BTreeSet<u8> = instrument.keymap().iter().copied().collect();
        if distinct_keymap.len() > 1 {
            seen.bump("a keymap naming several samples");
        }
        for env in [instrument.volume_envelope(), instrument.panning_envelope()]
            .into_iter()
            .flatten()
        {
            if env.sustain_point().is_some() {
                seen.bump("an envelope with a sustain point");
            }
            if env.loop_start().is_some() {
                seen.bump("an envelope with a loop");
            }
        }
        for sample in instrument.samples() {
            match sample.loop_().kind() {
                LoopKind::None => seen.bump("a none loop"),
                LoopKind::Forward => seen.bump("a forward loop"),
                LoopKind::PingPong => seen.bump("a pingpong loop"),
            }
            if sample.data().iter().any(|&f| !fits_signed_8_bit(f)) {
                seen.bump("a sample of 16-bit frames");
            } else if !sample.data().is_empty() {
                seen.bump("a sample of 8-bit frames");
            }
        }
    }
}

#[test]
fn parse_xm_reads_every_written_module_back_exactly_with_no_warning() -> Result<(), String> {
    let chars = printable(Charset::Cp437);
    let mut rng = XorShift32::new(SEED);
    let mut seen = Seen::default();

    for run in 0..RUNS {
        let generated = gen_module(&mut rng, &chars)?;
        census(&generated, &mut seen);
        let written = write_xm(&generated)?;
        let read = parse_xm(&written).map_err(|e| format!("run {run}: refused: {e:?}"))?;
        assert!(
            read.warnings().is_empty(),
            "run {run}: unexpected warnings: {:?}",
            read.warnings()
        );
        assert_eq!(
            first_module_difference(read.module(), &generated),
            None,
            "run {run}: round-trip mismatch"
        );
    }

    let every: BTreeSet<u8> = (0_u8..=255).collect();
    assert_eq!(
        seen.volume_bytes, every,
        "every volume-column byte was written"
    );
    assert_eq!(seen.effect_bytes, every, "every effect byte was written");

    for name in [
        "linear frequencies",
        "period frequencies",
        "a pattern of empty cells",
        "note, instrument, volume and effect set",
        "note, instrument, volume and effect set, note 0x80 or above",
        "a cell with some fields set",
        "an instrument without samples",
        "a keymap naming several samples",
        "an envelope with a sustain point",
        "an envelope with a loop",
        "a none loop",
        "a forward loop",
        "a pingpong loop",
        "a sample of 8-bit frames",
        "a sample of 16-bit frames",
    ] {
        assert!(
            seen.cases.get(name).copied().unwrap_or(0) > 0,
            "the generated modules held {name}"
        );
    }
    Ok(())
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| String::from("u16 offset overflow"))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| format!("u16 at {offset} out of bounds"))?;
    let arr: [u8; 2] = slice
        .try_into()
        .map_err(|_| String::from("2 bytes for u16"))?;
    Ok(u16::from_le_bytes(arr))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| String::from("u32 offset overflow"))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| format!("u32 at {offset} out of bounds"))?;
    let arr: [u8; 4] = slice
        .try_into()
        .map_err(|_| String::from("4 bytes for u32"))?;
    Ok(u32::from_le_bytes(arr))
}

// Byte ranges of an FT2 XM that the model preserves losslessly.
fn held_parts(bytes: &[u8]) -> Result<Vec<(String, usize, usize)>, String> {
    let header_bytes =
        usize::try_from(read_u32_le(bytes, 60)?).map_err(|_| String::from("header_bytes"))?;
    let mut parts = vec![(
        String::from("the header and its order table"),
        60_usize,
        60_usize.saturating_add(header_bytes),
    )];
    let mut at = 60_usize.saturating_add(header_bytes);
    let pattern_count = usize::from(read_u16_le(bytes, 70)?);
    for pattern in 0..pattern_count {
        let pat_header =
            usize::try_from(read_u32_le(bytes, at)?).map_err(|_| String::from("pat_header"))?;
        let packed = usize::from(read_u16_le(bytes, at.saturating_add(7))?);
        let end = at.saturating_add(pat_header).saturating_add(packed);
        parts.push((format!("pattern {pattern}"), at, end));
        at = end;
    }
    let inst_count = usize::from(read_u16_le(bytes, 72)?);
    for instrument in 1..=inst_count {
        let samples = usize::from(read_u16_le(bytes, at.saturating_add(27))?);
        let sample_header_bytes = if samples == 0 {
            0
        } else {
            usize::try_from(read_u32_le(bytes, at.saturating_add(29))?)
                .map_err(|_| String::from("sample_header_bytes"))?
        };
        let inst_header =
            usize::try_from(read_u32_le(bytes, at)?).map_err(|_| String::from("inst_header"))?;
        let mut header = at.saturating_add(inst_header);
        let mut data = header.saturating_add(samples.saturating_mul(sample_header_bytes));
        for index in 1..=samples {
            // Sample header up to relative note (excludes reserved byte and name padding).
            parts.push((
                format!("instrument {instrument} sample {index} header"),
                header,
                header.saturating_add(17),
            ));
            let length = usize::try_from(read_u32_le(bytes, header)?)
                .map_err(|_| String::from("sample length"))?;
            parts.push((
                format!("instrument {instrument} sample {index} data"),
                data,
                data.saturating_add(length),
            ));
            header = header.saturating_add(sample_header_bytes);
            data = data.saturating_add(length);
        }
        at = data;
    }
    Ok(parts)
}

#[test]
fn showcase_xm_files_read_back_unchanged_every_pattern_and_sample_identical() -> Result<(), String>
{
    for name in SHOWCASE_XM {
        let original = showcase_module(name)?;
        let parsed = parse_xm(&original).map_err(|e| format!("{name}: refused: {e:?}"))?;
        let written = write_xm(parsed.module())?;
        let again = parse_xm(&written).map_err(|e| format!("{name}: rewritten refused: {e:?}"))?;
        assert!(
            again.warnings().is_empty(),
            "{name}: unexpected warnings: {:?}",
            again.warnings()
        );
        assert_eq!(
            first_module_difference(again.module(), parsed.module()),
            None,
            "{name}: module changed on round-trip"
        );
        assert_eq!(
            written.len(),
            original.len(),
            "{name}: the file is as long as FastTracker 2 made it"
        );
        let parts = held_parts(&original)?;
        assert_eq!(
            parts
                .iter()
                .filter(|(part, _, _)| part.starts_with("pattern "))
                .count(),
            parsed.module().patterns().len(),
            "{name}: pattern walk premise"
        );
        let total_samples: usize = parsed
            .module()
            .instruments()
            .iter()
            .map(|inst| inst.samples().len())
            .sum();
        assert_eq!(
            parts
                .iter()
                .filter(|(part, _, _)| part.ends_with(" data"))
                .count(),
            total_samples,
            "{name}: sample walk premise"
        );
        for (part, from, to) in parts {
            assert_eq!(
                written.get(from..to),
                original.get(from..to),
                "{name}: {part} (bytes {from} to {to}) as FastTracker 2 wrote it"
            );
        }
    }
    Ok(())
}

fn frames8(levels: &[i32]) -> Vec<f32> {
    levels
        .iter()
        .map(|&level| f64_to_f32(f64::from(level) / f64::from(STEPS_8)))
        .collect()
}

fn base_module() -> Result<Module, String> {
    let sample = sample_of(&frames8(&[64, 64, -64, -64]), LoopKind::Forward, 0, 4)?;
    let inst = with_instrument_parts(&instrument_of(vec![sample])?, |p| {
        p.name = Box::from("square");
        p.fadeout = 256;
    })?;
    let vol_env = envelope_of(&[(0, 64), (8, 32)], Some(1), None)?;
    let inst = with_instrument_parts(&inst, |p| {
        p.volume_envelope = Some(vol_env);
    })?;
    let base = song_of(
        1,
        vec![pattern_of(2, 1, &[(0, 0, 49, 1, 0x40, 0, 0)])?],
        vec![0],
        vec![inst],
    )?;
    with_module_parts(&base, |p| {
        p.title = Box::from("demo");
        p.tracker = Box::from("LightTracker");
    })
}

fn with_first_instrument(
    base: &Module,
    edit: impl FnOnce(&mut InstrumentParts),
) -> Result<Module, String> {
    let first = base
        .instruments()
        .first()
        .ok_or_else(|| String::from("the base module lost its instrument"))?;
    let updated = with_instrument_parts(first, edit)?;
    with_module_parts(base, |p| {
        p.instruments = Box::new([updated]);
    })
}

fn with_first_sample(base: &Module, edit: impl FnOnce(&mut SampleParts)) -> Result<Module, String> {
    let first = base
        .instruments()
        .first()
        .ok_or_else(|| String::from("the base module lost its instrument"))?;
    let only = first
        .samples()
        .first()
        .ok_or_else(|| String::from("the base module lost its sample"))?;
    let updated_sample = with_sample_parts(only, edit)?;
    with_first_instrument(base, |p| {
        p.samples = Box::new([updated_sample]);
    })
}

fn assert_write_xm_refused(what: &str, module: &Module, named: &str) -> Result<(), String> {
    match write_xm(module) {
        Ok(_) => Err(format!(
            "expected write_xm to refuse ({what}), but it succeeded"
        )),
        Err(msg) => {
            assert!(
                msg.starts_with("writeXm: "),
                "{what}: expected 'writeXm: ' prefix, got: {msg}"
            );
            assert!(
                msg.contains(named),
                "{what}: expected error naming '{named}', got: {msg}"
            );
            Ok(())
        }
    }
}

#[test]
fn base_module_writes_and_every_unrepresentable_variation_is_refused() -> Result<(), String> {
    let base = base_module()?;
    let read = parse_xm(&write_xm(&base)?).map_err(|e| format!("base refused: {e:?}"))?;
    assert!(
        read.warnings().is_empty(),
        "unexpected base warnings: {:?}",
        read.warnings()
    );
    assert_eq!(first_module_difference(read.module(), &base), None);

    assert_write_xm_refused(
        "a title longer than its field",
        &with_module_parts(&base, |p| p.title = Box::from("a title of twenty-one"))?,
        "title:",
    )?;
    assert_write_xm_refused(
        "a title ending in a space",
        &with_module_parts(&base, |p| p.title = Box::from("demo "))?,
        "title:",
    )?;
    assert_write_xm_refused(
        "a title holding a character code page 437 lacks",
        &with_module_parts(&base, |p| p.title = Box::from("demo ♪"))?,
        "title:",
    )?;
    let speed_32 = NonZeroU8::new(32).ok_or_else(|| String::from("32 non-zero"))?;
    assert_write_xm_refused(
        "a speed parseXm would repair",
        &with_module_parts(&base, |p| p.default_speed = speed_32)?,
        "SpeedOutOfRange",
    )?;
    let tempo_31 = Tempo::new(31.0).map_err(|e| e.to_string())?;
    assert_write_xm_refused(
        "a tempo parseXm would repair",
        &with_module_parts(&base, |p| p.default_tempo = tempo_31)?,
        "TempoOutOfRange",
    )?;
    assert_write_xm_refused(
        "a restart past the song",
        &with_module_parts(&base, |p| p.restart_order = 1)?,
        "RestartOutOfRange",
    )?;
    let ch33 = ChannelCount::new(33).map_err(|e| e.to_string())?;
    let pat33 = pattern_of(1, 33, &[])?;
    assert_write_xm_refused(
        "more channels than a file holds",
        &with_module_parts(&base, |p| {
            p.channels = ch33;
            p.patterns = Box::new([pat33]);
        })?,
        "Channels",
    )?;
    let pat257 = pattern_of(257, 1, &[])?;
    assert_write_xm_refused(
        "a pattern of more rows than a file holds",
        &with_module_parts(&base, |p| {
            p.patterns = Box::new([pat257]);
        })?,
        "PatternRows",
    )?;
    assert_write_xm_refused(
        "a frame between two 16-bit levels",
        &with_first_sample(&base, |p| {
            p.data = Box::new([0.3_f32, 0.0, 0.0, 0.0]);
        })?,
        "instruments[0].samples[0].data[0]",
    )?;
    assert_write_xm_refused(
        "a frame of -0, which no level is",
        &with_first_sample(&base, |p| {
            p.data = Box::new([0.5_f32, -0.0, 0.0, 0.0]);
        })?,
        "instruments[0].samples[0].data[1]",
    )?;
    assert_write_xm_refused(
        "a frame of full scale, past the last level",
        &with_first_sample(&base, |p| {
            p.data = Box::new([1.0_f32, 0.0, 0.0, 0.0]);
        })?,
        "instruments[0].samples[0].data[0]",
    )?;
    let loop_past =
        SampleLoop::forward(2, NonZeroU32::new(4).ok_or("4")?).map_err(|e| e.to_string())?;
    assert_write_xm_refused(
        "a loop past the sample's end",
        &with_first_sample(&base, |p| p.loop_ = loop_past)?,
        "SampleLoopOutOfRange",
    )?;
    let loop_one =
        SampleLoop::forward(0, NonZeroU32::new(1).ok_or("1")?).map_err(|e| e.to_string())?;
    assert_write_xm_refused(
        "a loop of one frame",
        &with_first_sample(&base, |p| p.loop_ = loop_one)?,
        "SampleLoopOutOfRange",
    )?;
    let single_point_env = envelope_of(&[(0, 64)], None, None)?;
    assert_write_xm_refused(
        "an instrument without samples that has an envelope",
        &with_first_instrument(&base, |p| {
            p.samples = Box::new([]);
            p.volume_envelope = Some(single_point_env);
        })?,
        "instruments[0].volumeEnvelope",
    )?;
    assert_write_xm_refused(
        "another format",
        &with_module_parts(&base, |p| p.format = ModuleFormat::S3m)?,
        "format:",
    )?;
    assert_write_xm_refused(
        "another tracker's rules",
        &with_module_parts(&base, |p| {
            p.rules = scream_tracker_rules(ScreamTrackerRuleOptions {
                mod_range_limits: false,
                fast_slides: false,
                shared_memory: true,
                swaps_sample: true,
            });
        })?,
        "rules:",
    )?;
    let pans = channel_pans_of(&[128.0])?;
    assert_write_xm_refused(
        "channel pans of its own",
        &with_module_parts(&base, |p| p.channel_pans = Some(pans))?,
        "channelPans:",
    )?;
    assert!(with_module_parts(&base, |p| p.jump_targets = Some(Box::new([0]))).is_err());
    assert_write_xm_refused(
        "a jump table",
        &with_module_parts(&base, |p| p.jump_targets = Some(Box::new([1])))?,
        "jumpTargets:",
    )?;
    let two_orders = NonEmptyVec::try_from_vec(vec![0, 0]).map_err(|e| e.to_string())?;
    assert_write_xm_refused(
        "an end code between two orders",
        &with_module_parts(&base, |p| {
            p.orders = two_orders;
            p.sequence_ends = Box::new([0]);
        })?,
        "sequenceEnds:",
    )?;
    let gvol_32 = GlobalVolume::new(32).map_err(|e| e.to_string())?;
    assert_write_xm_refused(
        "a global volume at the start other than 64",
        &with_module_parts(&base, |p| p.global_volume = gvol_32)?,
        "globalVolume:",
    )?;
    let amp_half = Amplification::new(0.5).map_err(|e| e.to_string())?;
    assert_write_xm_refused(
        "an amplification other than 1",
        &with_module_parts(&base, |p| p.amplification = amp_half)?,
        "amplification:",
    )?;
    let mid_c = MiddleCRate::new(8363.0).map_err(|e| e.to_string())?;
    assert_write_xm_refused(
        "a sample tuned by its middle-C rate",
        &with_first_sample(&base, |p| p.tuning = Tuning::MiddleC { rate: mid_c })?,
        "instruments[0].samples[0].tuning",
    )?;
    assert_write_xm_refused(
        "a sample without a pan of its own",
        &with_first_sample(&base, |p| p.panning = None)?,
        "instruments[0].samples[0].panning",
    )?;
    Ok(())
}
