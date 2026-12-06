#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::num::NonZeroU8;

use lighttracker_engine::{
    Amplification, CELL_BYTES, CellField, ChannelCount, Effect, EffectMemory, FrequencyModel,
    GlobalVolume, Instrument, InstrumentParts, KEY_OFF_NOTE, LAST_NOTE, LoopKind, MiddleCRate,
    Module, ModuleFormat, ModuleParts, NonEmptyVec, OPL_PATCH_BYTES, PAN64_FIRST, PAN64_LAST,
    Pattern, PatternRows, PeriodLimits, Sample, SampleLoop, SampleParts, SampleVolume,
    ScreamTrackerRuleOptions, Tempo, Tuning, VolumeSlideTiming, f64_to_f32, fast_tracker_rules,
    instrument_of_sample, parse_module, parse_s3m, scream_tracker_rules,
};
use lighttracker_fixtures::charsets::{Charset, printable};
use lighttracker_fixtures::commands::{S3M_LETTERS, s3m_command_of_letter, s3m_letter_of};
use lighttracker_fixtures::primitives::{XorShift32, fits_signed_8_bit, low_u8_usize};
use lighttracker_fixtures::s3m_song::{S3mSong, note, s3m_instrument_of, s3m_song_of, volume_of};
use lighttracker_fixtures::s3m_writer::{S3M_TRACKERS, write_s3m};
use lighttracker_fixtures::showcase::showcase_module;
use lighttracker_fixtures::song::{
    channel_pans_of, envelope_of, first_module_difference, pattern_of, sample_loop,
    with_instrument_parts, with_module_parts, with_sample_parts,
};

const SEED: u32 = 20_261_114;
const RUNS: usize = 200;
const TITLE_BYTES: usize = 28;
const INSTRUMENT_NAME_BYTES: usize = 28;
const PATTERN_ROWS: u16 = 64;
const PATTERN_ROWS_USIZE: usize = 64;
const STEPS_8: i32 = 128;
const STEPS_16: i32 = 32_768;

const S3M_AT_TRACKER: usize = 40;
const S3M_AT_MASTER_VOLUME: usize = 51;
const S3M_AT_PAN_TABLE: usize = 53;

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

fn gen_loop(rng: &mut XorShift32, length: usize) -> Result<SampleLoop, String> {
    if length < 2 || rng.next_bool() {
        return Ok(SampleLoop::None);
    }
    let start = rng.next_usize(length);
    let min_len = 2_usize.saturating_sub(start).max(1);
    let max_len = length.saturating_sub(start);
    let span = max_len.saturating_sub(min_len).saturating_add(1);
    let loop_len = min_len.saturating_add(rng.next_usize(span));
    let start_u32 = u32::try_from(start).map_err(|_| String::from("start fits u32"))?;
    let len_u32 = u32::try_from(loop_len).map_err(|_| String::from("len fits u32"))?;
    sample_loop(LoopKind::Forward, start_u32, len_u32)
}

fn gen_pcm_frames(rng: &mut XorShift32, length: usize, steps: i32) -> Result<Vec<f32>, String> {
    let range = u32::try_from(steps.saturating_mul(2)).map_err(|_| String::from("steps range"))?;
    let mut data = Vec::with_capacity(length);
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
    Ok(data)
}

fn gen_pcm_instrument(rng: &mut XorShift32, chars: &[char]) -> Result<Instrument, String> {
    let is_16 = rng.next_bool();
    let steps = if is_16 { STEPS_16 } else { STEPS_8 };
    let length = if rng.next_bounded(10) == 0 {
        0
    } else {
        rng.next_usize(41)
    };
    let stereo = rng.next_bool();
    let name = gen_text(rng, chars, INSTRUMENT_NAME_BYTES);
    let data = gen_pcm_frames(rng, length, steps)?;
    let right_data = if stereo && length > 0 {
        Some(gen_pcm_frames(rng, length, steps)?.into_boxed_slice())
    } else {
        None
    };
    let loop_ = gen_loop(rng, length)?;
    let volume = SampleVolume::new(f64::from(rng.next_bounded(65))).map_err(|e| e.to_string())?;
    let rate_raw = 1_024_u32.saturating_add(rng.next_bounded(65_536 - 1_024));
    let rate = MiddleCRate::new(f64::from(rate_raw)).map_err(|e| e.to_string())?;
    let sample = Sample::new(SampleParts {
        name: Box::from(name.as_str()),
        data: data.into_boxed_slice(),
        right_data,
        opl: None,
        loop_,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    })
    .map_err(|e| e.to_string())?;
    Ok(instrument_of_sample(&name, sample))
}

fn gen_opl_instrument(rng: &mut XorShift32, chars: &[char]) -> Result<Instrument, String> {
    let name = gen_text(rng, chars, INSTRUMENT_NAME_BYTES);
    let mut patch = [0_u8; OPL_PATCH_BYTES];
    for slot in &mut patch {
        *slot = gen_byte(rng);
    }
    let volume = SampleVolume::new(f64::from(rng.next_bounded(65))).map_err(|e| e.to_string())?;
    let rate_raw = 1_024_u32.saturating_add(rng.next_bounded(65_536 - 1_024));
    let rate = MiddleCRate::new(f64::from(rate_raw)).map_err(|e| e.to_string())?;
    let sample = Sample::new(SampleParts {
        name: Box::from(name.as_str()),
        data: Box::new([]),
        right_data: None,
        opl: Some(patch),
        loop_: SampleLoop::None,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    })
    .map_err(|e| e.to_string())?;
    Ok(instrument_of_sample(&name, sample))
}

fn gen_instrument(rng: &mut XorShift32, chars: &[char]) -> Result<Instrument, String> {
    if rng.next_bounded(5) == 0 {
        gen_opl_instrument(rng, chars)
    } else {
        gen_pcm_instrument(rng, chars)
    }
}

fn gen_cell(rng: &mut XorShift32) -> [u8; CELL_BYTES] {
    let note_byte = match rng.next_bounded(3) {
        0 => 0,
        1 => low_u8_usize(1_usize.saturating_add(rng.next_usize(usize::from(LAST_NOTE)))),
        _ => KEY_OFF_NOTE,
    };
    let inst_byte = if rng.next_bool() {
        0
    } else {
        low_u8_usize(1_usize.saturating_add(rng.next_usize(255)))
    };
    let vol_byte = match rng.next_bounded(3) {
        0 => 0,
        1 => low_u8_usize(0x10_usize.saturating_add(rng.next_usize(65))),
        _ => {
            let span = usize::from(PAN64_LAST - PAN64_FIRST).saturating_add(1);
            PAN64_FIRST.saturating_add(low_u8_usize(rng.next_usize(span)))
        }
    };
    let (effect_byte, param_byte) = if rng.next_bool() {
        (0, 0)
    } else {
        let pick = rng.next_usize(S3M_LETTERS.len());
        let letter = S3M_LETTERS.get(pick).copied().unwrap_or('A');
        let eff = s3m_command_of_letter(letter).map_or(0, Effect::as_u8);
        let param = if letter == 'S' && rng.next_bounded(8) == 0 {
            0xa0 | low_u8_usize(rng.next_usize(16))
        } else {
            gen_byte(rng)
        };
        (eff, param)
    };
    [note_byte, inst_byte, vol_byte, effect_byte, param_byte]
}

fn gen_pattern(rng: &mut XorShift32, channels: u8) -> Result<Pattern, String> {
    let ch_usize = usize::from(channels);
    let total_cells = PATTERN_ROWS_USIZE.saturating_mul(ch_usize);
    let mut cells = vec![0_u8; total_cells.saturating_mul(CELL_BYTES)];
    let placed_count = if rng.next_bounded(10) == 0 {
        0
    } else {
        rng.next_usize(49)
    };
    for _ in 0..placed_count {
        let at_cell = rng.next_usize(total_cells);
        let fields = gen_cell(rng);
        let offset = at_cell.saturating_mul(CELL_BYTES);
        if let Some(slot) = cells.get_mut(offset..offset.saturating_add(CELL_BYTES)) {
            slot.copy_from_slice(&fields);
        }
    }
    let pr = PatternRows::new(PATTERN_ROWS).map_err(|e| e.to_string())?;
    let cc = ChannelCount::new(channels).map_err(|e| e.to_string())?;
    Pattern::new(pr, cc, cells.into_boxed_slice()).map_err(|e| e.to_string())
}

fn gen_module(rng: &mut XorShift32, chars: &[char]) -> Result<Module, String> {
    let channels = low_u8_usize(1_usize.saturating_add(rng.next_usize(32)));
    let pattern_count = 1_usize.saturating_add(rng.next_usize(3));
    let is_shared = rng.next_bool();
    let mod_range_limits = rng.next_bool();
    let fast_slides = rng.next_bool();
    let title = gen_text(rng, chars, TITLE_BYTES);

    let ch_usize = usize::from(channels);
    let mut pans = Vec::with_capacity(ch_usize);
    for _ in 0..ch_usize {
        let step = rng.next_bounded(16);
        pans.push(f64::from(step.saturating_mul(17)));
    }
    let order_len = 1_usize.saturating_add(rng.next_usize(64));
    let mut orders = Vec::with_capacity(order_len);
    for _ in 0..order_len {
        orders.push(low_u8_usize(rng.next_usize(pattern_count)));
    }
    let mut patterns = Vec::with_capacity(pattern_count);
    for _ in 0..pattern_count {
        patterns.push(gen_pattern(rng, channels)?);
    }
    let inst_count = rng.next_usize(5);
    let mut instruments = Vec::with_capacity(inst_count);
    for _ in 0..inst_count {
        instruments.push(gen_instrument(rng, chars)?);
    }
    let speed_raw = low_u8_usize(1_usize.saturating_add(rng.next_usize(254)));
    let tempo_raw = 33_u32.saturating_add(rng.next_bounded(256 - 33));
    let gvol_raw = low_u8_usize(rng.next_usize(65));
    let master_vol = 16_u32.saturating_add(rng.next_bounded(128 - 16));

    let cc = ChannelCount::new(channels).map_err(|e| e.to_string())?;
    let channel_pans = Some(channel_pans_of(&pans)?);
    let ord = NonEmptyVec::try_from_vec(orders).map_err(|e| e.to_string())?;
    let default_speed =
        NonZeroU8::new(speed_raw).ok_or_else(|| String::from("speed is non-zero"))?;
    let default_tempo = Tempo::new(f64::from(tempo_raw)).map_err(|e| e.to_string())?;
    let global_volume = GlobalVolume::new(gvol_raw).map_err(|e| e.to_string())?;
    let amplification =
        Amplification::new(f64::from(master_vol) / 48.0).map_err(|e| e.to_string())?;

    Module::new(ModuleParts {
        format: ModuleFormat::S3m,
        rules: scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits,
            fast_slides,
            shared_memory: is_shared,
            swaps_sample: is_shared,
        }),
        title: title.into_boxed_str(),
        tracker: Box::from(if is_shared {
            S3M_TRACKERS.shared
        } else {
            S3M_TRACKERS.per_effect
        }),
        channels: cc,
        channel_pans,
        orders: ord,
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: patterns.into_boxed_slice(),
        instruments: instruments.into_boxed_slice(),
        default_speed,
        default_tempo,
        global_volume,
        amplification,
    })
    .map_err(|e| e.to_string())
}

fn bump(cases: &mut BTreeMap<String, usize>, name: impl Into<String>) {
    let entry = cases.entry(name.into()).or_insert(0);
    *entry = entry.saturating_add(1);
}

fn census(module: &Module, cases: &mut BTreeMap<String, usize>) {
    match module.rules().effect_memory {
        EffectMemory::Shared => bump(cases, "shared memory"),
        EffectMemory::PerEffect => bump(cases, "perEffect memory"),
        EffectMemory::None => bump(cases, "none memory"),
    }
    if module.rules().period_limits == PeriodLimits::ModRange {
        bump(cases, "MOD range limits");
    }
    if module.rules().volume_slides == VolumeSlideTiming::EveryTick {
        bump(cases, "fast slides");
    }
    if let Some(pans) = module.channel_pans() {
        for pan in pans {
            if pan.to_bits() == 0.0_f64.to_bits() || pan.to_bits() == 255.0_f64.to_bits() {
                bump(cases, "a pan at an end");
            }
        }
    }
    for pattern in module.patterns() {
        if pattern.cells().iter().all(|&value| value == 0) {
            bump(cases, "a pattern of empty cells");
        }
        for cell in pattern.cells().chunks_exact(CELL_BYTES) {
            let played = cell.get(CellField::Note.offset()).copied().unwrap_or(0);
            let inst_num = cell
                .get(CellField::Instrument.offset())
                .copied()
                .unwrap_or(0);
            let volume = cell.get(CellField::Volume.offset()).copied().unwrap_or(0);
            let effect = cell.get(CellField::Effect.offset()).copied().unwrap_or(0);
            let parameter = cell
                .get(CellField::Parameter.offset())
                .copied()
                .unwrap_or(0);
            if played == KEY_OFF_NOTE {
                bump(cases, "a note cut");
            }
            if played != 0 && played != KEY_OFF_NOTE && inst_num == 0 {
                bump(cases, "a note without an instrument");
            }
            if played == 0 && inst_num != 0 {
                bump(cases, "an instrument without a note");
            }
            if (0x10..=0x50).contains(&volume) {
                bump(cases, "a volume");
            }
            if (PAN64_FIRST..=PAN64_LAST).contains(&volume) {
                bump(cases, "a pan in the volume column");
            }
            if let Some(letter) = s3m_letter_of(effect) {
                bump(cases, format!("command {letter}"));
                if played != 0 && inst_num != 0 && volume != 0 {
                    bump(cases, "a cell of every field");
                }
            }
            if effect == Effect::ExtendedSt3.as_u8() && (parameter >> 4) == 0x0a {
                bump(cases, "command SAx");
            }
        }
    }
    for instrument in module.instruments() {
        for sample in instrument.samples() {
            if sample.opl().is_some() {
                bump(cases, "an AdLib melody patch");
            } else if sample.data().is_empty() {
                bump(cases, "an empty slot");
            } else {
                if sample.right_data().is_some() {
                    bump(cases, "a stereo sample");
                }
                if sample.data().iter().any(|&f| !fits_signed_8_bit(f)) {
                    bump(cases, "a sample of 16-bit frames");
                } else {
                    bump(cases, "a sample of 8-bit frames");
                }
            }
            match sample.loop_().kind() {
                LoopKind::None => bump(cases, "a none loop"),
                LoopKind::Forward => bump(cases, "a forward loop"),
                LoopKind::PingPong => bump(cases, "a pingpong loop"),
            }
        }
    }
}

#[test]
fn parse_s3m_reads_every_written_module_back_exactly_with_no_warning() -> Result<(), String> {
    let chars = printable(Charset::Cp437);
    let mut rng = XorShift32::new(SEED);
    let mut cases = BTreeMap::new();

    for run in 0..RUNS {
        let generated = gen_module(&mut rng, &chars)?;
        census(&generated, &mut cases);
        let written = write_s3m(&generated)?;
        let read = parse_s3m(&written).map_err(|e| format!("run {run}: refused: {e:?}"))?;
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

    let mut required: Vec<String> = vec![
        String::from("shared memory"),
        String::from("perEffect memory"),
        String::from("MOD range limits"),
        String::from("fast slides"),
        String::from("a pan at an end"),
        String::from("a pattern of empty cells"),
        String::from("a note cut"),
        String::from("a note without an instrument"),
        String::from("an instrument without a note"),
        String::from("a volume"),
        String::from("a pan in the volume column"),
        String::from("command SAx"),
        String::from("a cell of every field"),
        String::from("an empty slot"),
        String::from("an AdLib melody patch"),
        String::from("a stereo sample"),
        String::from("a sample of 8-bit frames"),
        String::from("a sample of 16-bit frames"),
        String::from("a none loop"),
        String::from("a forward loop"),
    ];
    for letter in S3M_LETTERS {
        required.push(format!("command {letter}"));
    }
    for name in required {
        assert!(
            cases.get(&name).copied().unwrap_or(0) > 0,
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

fn packed_patterns(bytes: &[u8]) -> Result<Vec<&[u8]>, String> {
    let order_count = usize::from(read_u16_le(bytes, 32)?);
    let inst_count = usize::from(read_u16_le(bytes, 34)?);
    let pat_count = usize::from(read_u16_le(bytes, 36)?);
    let tables = 96_usize
        .saturating_add(order_count)
        .saturating_add(2_usize.saturating_mul(inst_count));
    let mut out = Vec::with_capacity(pat_count);
    for index in 0..pat_count {
        let offset = usize::from(read_u16_le(
            bytes,
            tables.saturating_add(2_usize.saturating_mul(index)),
        )?)
        .saturating_mul(16);
        let packed_len = usize::from(read_u16_le(bytes, offset)?);
        let slice = bytes
            .get(offset..offset.saturating_add(packed_len))
            .ok_or_else(|| format!("pattern {index} out of bounds"))?;
        out.push(slice);
    }
    Ok(out)
}

fn held_parts(bytes: &[u8]) -> Result<Vec<(String, usize, usize)>, String> {
    let order_count = usize::from(read_u16_le(bytes, 32)?);
    let inst_count = usize::from(read_u16_le(bytes, 34)?);
    let pat_count = usize::from(read_u16_le(bytes, 36)?);
    let tables_end = 96_usize
        .saturating_add(order_count)
        .saturating_add(2_usize.saturating_mul(inst_count.saturating_add(pat_count)))
        .saturating_add(32);
    let mut parts = vec![
        (String::from("the header"), 0_usize, 64_usize),
        (
            String::from("the order list, the parapointers and the pan table"),
            96_usize,
            tables_end,
        ),
    ];
    for pattern in 0..pat_count {
        let ptr_at = 96_usize
            .saturating_add(order_count)
            .saturating_add(2_usize.saturating_mul(inst_count.saturating_add(pattern)));
        let offset = usize::from(read_u16_le(bytes, ptr_at)?).saturating_mul(16);
        let len = usize::from(read_u16_le(bytes, offset)?);
        parts.push((
            format!("pattern {pattern}"),
            offset,
            offset.saturating_add(len),
        ));
    }
    for instrument in 0..inst_count {
        let ptr_at = 96_usize
            .saturating_add(order_count)
            .saturating_add(2_usize.saturating_mul(instrument));
        let header = usize::from(read_u16_le(bytes, ptr_at)?).saturating_mul(16);
        parts.push((
            format!("instrument {}'s name", instrument.saturating_add(1)),
            header.saturating_add(48),
            header.saturating_add(80),
        ));
        let hi = usize::from(bytes.get(header.saturating_add(13)).copied().unwrap_or(0));
        let lo = usize::from(read_u16_le(bytes, header.saturating_add(14))?);
        let data_at = ((hi << 16) | lo).saturating_mul(16);
        let flags = bytes.get(header.saturating_add(31)).copied().unwrap_or(0);
        let frame_bytes = if (flags & 4) == 0 { 1_usize } else { 2_usize };
        let inst_type = bytes.get(header).copied().unwrap_or(0);
        if inst_type == 1 {
            let frames = usize::try_from(read_u32_le(bytes, header.saturating_add(16))?)
                .map_err(|_| String::from("sample frames"))?;
            parts.push((
                format!("instrument {}'s data", instrument.saturating_add(1)),
                data_at,
                data_at.saturating_add(frames.saturating_mul(frame_bytes)),
            ));
        }
    }
    Ok(parts)
}

#[test]
fn showcase_stereo_s3m_reads_back_unchanged_laid_out_identically() -> Result<(), String> {
    let original = showcase_module("showcase-stereo.s3m")?;
    let parsed = parse_module(&original).map_err(|e| format!("refused: {e:?}"))?;
    let written = write_s3m(parsed.module())?;
    assert_eq!(
        written.len(),
        original.len(),
        "the file is as long as the original"
    );
    let parts = held_parts(&original)?;
    assert_eq!(
        parts
            .iter()
            .filter(|(part, _, _)| part.starts_with("pattern "))
            .count(),
        6
    );
    assert_eq!(
        parts
            .iter()
            .filter(|(part, _, _)| part.ends_with("'s data"))
            .count(),
        8
    );
    for (part, from, to) in parts {
        assert_eq!(
            written.get(from..to),
            original.get(from..to),
            "{part} (bytes {from} to {to}) round-trips byte for byte"
        );
    }
    Ok(())
}

#[test]
fn showcase_mono_s3m_with_st301_sax_preserves_packed_patterns_except_sax_as_s8x()
-> Result<(), String> {
    let mono_bytes = showcase_module("showcase-mono.s3m")?;
    let base_parsed = parse_module(&mono_bytes).map_err(|e| format!("refused: {e:?}"))?;
    let base = base_parsed.module();
    let first_pat = base
        .patterns()
        .first()
        .ok_or_else(|| String::from("showcase-mono has no first pattern"))?;
    let mut patched_cells = first_pat.cells().to_vec();
    let ch_usize = usize::from(base.channels().get());
    let set_fx = |cells: &mut [u8], row: usize, ch: usize, param: u8| {
        let at = row
            .saturating_mul(ch_usize)
            .saturating_add(ch)
            .saturating_mul(CELL_BYTES);
        if let Some(slot) = cells.get_mut(at.saturating_add(CellField::Effect.offset())) {
            *slot = Effect::ExtendedSt3.as_u8();
        }
        if let Some(slot) = cells.get_mut(at.saturating_add(CellField::Parameter.offset())) {
            *slot = param;
        }
    };
    set_fx(&mut patched_cells, 0, 0, 0x82);
    set_fx(&mut patched_cells, 0, 1, 0x8d);

    let patched_first = Pattern::new(
        first_pat.rows(),
        first_pat.channels(),
        patched_cells.into_boxed_slice(),
    )
    .map_err(|e| e.to_string())?;
    let mut new_patterns = Vec::with_capacity(base.patterns().len());
    new_patterns.push(patched_first);
    if let Some(rest) = base.patterns().get(1..) {
        new_patterns.extend_from_slice(rest);
    }
    let center_pans = channel_pans_of(&vec![7.0 * 17.0; ch_usize])?;
    let amp = Amplification::new(32.0 / 48.0).map_err(|e| e.to_string())?;
    let with_pan_mod = with_module_parts(base, |p| {
        p.tracker = Box::from(S3M_TRACKERS.shared);
        p.channel_pans = Some(center_pans);
        p.amplification = amp;
        p.patterns = new_patterns.into_boxed_slice();
    })?;
    let mut original = write_s3m(&with_pan_mod)?;
    let tracker_slot = original
        .get_mut(S3M_AT_TRACKER..S3M_AT_TRACKER + 2)
        .ok_or_else(|| String::from("tracker offset out of bounds"))?;
    tracker_slot.copy_from_slice(&0x1301_u16.to_le_bytes());
    if let Some(slot) = original.get_mut(S3M_AT_MASTER_VOLUME) {
        *slot = 0x20;
    }
    if let Some(slot) = original.get_mut(S3M_AT_PAN_TABLE) {
        *slot = 0x00;
    }
    for i in 96..original.len().saturating_sub(1) {
        let cur = original.get(i).copied().unwrap_or(0);
        let next = original.get(i.saturating_add(1)).copied().unwrap_or(0);
        if cur == 19
            && next == 0x82
            && let Some(slot) = original.get_mut(i.saturating_add(1))
        {
            *slot = 0xa0;
        } else if cur == 19
            && next == 0x8d
            && let Some(slot) = original.get_mut(i.saturating_add(1))
        {
            *slot = 0xa1;
        }
    }

    let parsed = parse_module(&original).map_err(|e| format!("patched refused: {e:?}"))?;
    let module = parsed.module();
    let re_pans = channel_pans_of(&vec![7.0 * 17.0; usize::from(module.channels().get())])?;
    let rewritten_mod = with_module_parts(module, |p| {
        p.tracker = Box::from(S3M_TRACKERS.shared);
        p.channel_pans = Some(re_pans);
    })?;
    let written = write_s3m(&rewritten_mod)?;

    let before = packed_patterns(&original)?;
    let after = packed_patterns(&written)?;
    assert_eq!(after.len(), before.len());
    let mut rewritten = 0_usize;
    for (index, (&pat, &other)) in before.iter().zip(after.iter()).enumerate() {
        assert_eq!(other.len(), pat.len(), "pattern {index}'s size");
        for (at, &value) in pat.iter().enumerate() {
            let other_byte = other.get(at).copied().unwrap_or(0);
            if other_byte == value {
                continue;
            }
            let prev = at
                .checked_sub(1)
                .and_then(|p| pat.get(p).copied())
                .unwrap_or(0);
            assert!(
                prev == 19 && (value >> 4) == 0x0a && (other_byte >> 4) == 0x08,
                "pattern {index}, byte {at}: {value}, written {other_byte}"
            );
            rewritten = rewritten.saturating_add(1);
        }
    }
    assert!(
        rewritten > 0,
        "premise: the song holds SAx, which the parser rewrites"
    );
    Ok(())
}

fn frames8(levels: &[i32]) -> Vec<f32> {
    levels
        .iter()
        .map(|&level| f64_to_f32(f64::from(level) / f64::from(STEPS_8)))
        .collect()
}

fn base_module() -> Result<Module, String> {
    let base = s3m_song_of(S3mSong {
        patterns: vec![pattern_of(
            PATTERN_ROWS,
            1,
            &[(0, 0, note(4, 0), 1, volume_of(64), 0, 0)],
        )?],
        orders: vec![0],
        instruments: vec![s3m_instrument_of(
            "square",
            &frames8(&[64, 64, -64, -64]),
            true,
            8363.0,
        )?],
        pans: vec![51.0],
        speed: 6,
        tempo: 125.0,
    })?;
    with_module_parts(&base, |p| p.title = Box::from("demo"))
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
    let updated = with_sample_parts(only, edit)?;
    with_first_instrument(base, |p| {
        p.samples = Box::new([updated]);
    })
}

fn with_cell(base: &Module, volume: u8, effect: u8, parameter: u8) -> Result<Module, String> {
    let pat = pattern_of(
        PATTERN_ROWS,
        1,
        &[(0, 0, note(4, 0), 1, volume, effect, parameter)],
    )?;
    with_module_parts(base, |p| {
        p.patterns = Box::new([pat]);
    })
}

fn assert_write_s3m_refused(what: &str, module: &Module, named: &str) -> Result<(), String> {
    match write_s3m(module) {
        Ok(_) => Err(format!(
            "expected write_s3m to refuse ({what}), but it succeeded"
        )),
        Err(msg) => {
            assert!(
                msg.starts_with("writeS3m: "),
                "{what}: expected 'writeS3m: ' prefix, got: {msg}"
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
    let read = parse_s3m(&write_s3m(&base)?).map_err(|e| format!("base refused: {e:?}"))?;
    assert!(
        read.warnings().is_empty(),
        "unexpected base warnings: {:?}",
        read.warnings()
    );
    assert_eq!(first_module_difference(read.module(), &base), None);

    assert_write_s3m_refused(
        "another format",
        &with_module_parts(&base, |p| p.format = ModuleFormat::Mtm)?,
        "format:",
    )?;
    assert_write_s3m_refused(
        "FastTracker 2's rules",
        &with_module_parts(&base, |p| {
            p.rules = fast_tracker_rules(FrequencyModel::Linear)
        })?,
        "rules:",
    )?;
    assert_write_s3m_refused(
        "a tracker no written file names",
        &with_module_parts(&base, |p| p.tracker = Box::from("LightTracker"))?,
        "tracker:",
    )?;
    assert_write_s3m_refused(
        "a title longer than its field",
        &with_module_parts(&base, |p| {
            p.title = Box::from("a title of twenty-nine chars.");
        })?,
        "title:",
    )?;
    assert_write_s3m_refused(
        "no channel pans",
        &with_module_parts(&base, |p| p.channel_pans = None)?,
        "channelPans:",
    )?;
    let odd_pan = channel_pans_of(&[50.0])?;
    assert_write_s3m_refused(
        "a pan between two of Scream Tracker's sixteen steps",
        &with_module_parts(&base, |p| p.channel_pans = Some(odd_pan))?,
        "channelPans:",
    )?;
    assert!(with_module_parts(&base, |p| p.jump_targets = Some(Box::new([0]))).is_err());
    assert_write_s3m_refused(
        "a jump table",
        &with_module_parts(&base, |p| p.jump_targets = Some(Box::new([1])))?,
        "jumpTargets:",
    )?;
    let two_orders = NonEmptyVec::try_from_vec(vec![0, 0]).map_err(|e| e.to_string())?;
    assert_write_s3m_refused(
        "an end code between two orders",
        &with_module_parts(&base, |p| {
            p.orders = two_orders;
            p.sequence_ends = Box::new([0]);
        })?,
        "sequenceEnds:",
    )?;
    let two_orders_restart = NonEmptyVec::try_from_vec(vec![0, 0]).map_err(|e| e.to_string())?;
    assert_write_s3m_refused(
        "a restart order",
        &with_module_parts(&base, |p| {
            p.orders = two_orders_restart;
            p.restart_order = 1;
        })?,
        "restartOrder:",
    )?;
    let tempo_32 = Tempo::new(32.0).map_err(|e| e.to_string())?;
    assert_write_s3m_refused(
        "a tempo Scream Tracker 3 would repair",
        &with_module_parts(&base, |p| p.default_tempo = tempo_32)?,
        "TempoOutOfRange",
    )?;
    let amp_mid = Amplification::new(24.5 / 48.0).map_err(|e| e.to_string())?;
    assert_write_s3m_refused(
        "an amplification between two 48ths",
        &with_module_parts(&base, |p| p.amplification = amp_mid)?,
        "amplification:",
    )?;
    let amp_low = Amplification::new(15.0 / 48.0).map_err(|e| e.to_string())?;
    assert_write_s3m_refused(
        "an amplification below 16/48, the least a master volume holds",
        &with_module_parts(&base, |p| p.amplification = amp_low)?,
        "amplification:",
    )?;
    let pat65 = pattern_of(65, 1, &[])?;
    assert_write_s3m_refused(
        "a pattern of 65 rows",
        &with_module_parts(&base, |p| p.patterns = Box::new([pat65]))?,
        "patterns[0].rows:",
    )?;
    let eff_field = format!("patterns[0].cells[{}]:", CellField::Effect.offset());
    assert_write_s3m_refused(
        "a command of FastTracker 2 alone (1xx)",
        &with_cell(&base, volume_of(64), Effect::PortaUp.as_u8(), 1)?,
        &eff_field,
    )?;
    let vol_field = format!("patterns[0].cells[{}]:", CellField::Volume.offset());
    assert_write_s3m_refused(
        "a volume-column slide",
        &with_cell(&base, 0x61, 0, 0)?,
        &vol_field,
    )?;
    let first_sample = base
        .instruments()
        .first()
        .and_then(|i| i.samples().first())
        .cloned()
        .ok_or_else(|| String::from("missing base sample"))?;
    assert_write_s3m_refused(
        "an instrument of two samples",
        &with_first_instrument(&base, |p| {
            p.samples = Box::new([first_sample.clone(), first_sample]);
        })?,
        "instruments[0].samples.len:",
    )?;
    assert_write_s3m_refused(
        "an instrument named apart from its sample",
        &with_first_instrument(&base, |p| p.name = Box::from("other"))?,
        "instruments[0].samples[0].name:",
    )?;
    let vol_env = envelope_of(&[(0, 64)], None, None)?;
    assert_write_s3m_refused(
        "a volume envelope",
        &with_first_instrument(&base, |p| p.volume_envelope = Some(vol_env))?,
        "instruments[0].volumeEnvelope",
    )?;
    assert_write_s3m_refused(
        "a fade other than a cut",
        &with_first_instrument(&base, |p| p.fadeout = 256)?,
        "instruments[0].fadeout:",
    )?;
    assert_write_s3m_refused(
        "a sample with a pan of its own",
        &with_first_sample(&base, |p| p.panning = Some(128))?,
        "instruments[0].samples[0].panning:",
    )?;
    let ping_pong = sample_loop(LoopKind::PingPong, 0, 4)?;
    assert_write_s3m_refused(
        "a ping-pong loop",
        &with_first_sample(&base, |p| p.loop_ = ping_pong)?,
        "instruments[0].samples[0].loop:",
    )?;
    assert_write_s3m_refused(
        "a sample tuned by relative note and finetune",
        &with_first_sample(&base, |p| {
            p.tuning = Tuning::Relative {
                relative_note: 0,
                finetune: 0,
            };
        })?,
        "SampleRateOutOfRange",
    )?;
    let low_rate = MiddleCRate::new(1000.0).map_err(|e| e.to_string())?;
    assert_write_s3m_refused(
        "a middle-C rate below 1024 Hz",
        &with_first_sample(&base, |p| p.tuning = Tuning::MiddleC { rate: low_rate })?,
        "SampleRateOutOfRange",
    )?;
    Ok(())
}
