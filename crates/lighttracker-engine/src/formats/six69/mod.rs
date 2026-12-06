use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::convert::u32_to_usize;
use crate::formats::charset::Charset;
use crate::formats::listed_song::listed_song;
use crate::formats::message::decode_fixed_lines;
use crate::formats::openmpt::six69_openmpt_rules;
use crate::formats::reader::{ByteReader, Truncated};
use crate::formats::sample_data::{levels_8, loop_cut};
use crate::formats::shared::{
    instrument_of_sample, instrument_part, only_sample, pan_of_256, put, warn_cells,
    warn_unstored_orders,
};
use crate::model::diagnostics::{
    FilePart, InstrumentPart, LoopName, ParseWarning, PatternPart, SamplePart,
};
use crate::model::formats::ModuleFormat;
use crate::model::instrument::{
    Instrument, MIDDLE_C_RATE, MiddleCRate, NonEmptyVec, Sample, SampleLoop, SampleParts,
    SampleVolume, Tuning,
};
use crate::model::refusals::{Six69Error, Six69Field, Six69Refusal};
use crate::model::rule_axes::PlayAs;
use crate::model::rules::PlaybackRules;
use crate::model::song::{
    Amplification, CELL_BYTES, CellField, ChannelCount, GlobalVolume, MODULE_MAX_BYTES, Module,
    ModuleParts, Parsed, Pattern, PatternRows, Tempo,
};
use crate::tables::effect_codes::Effect;

pub(crate) mod commands;

use commands::{
    COMMAND_NONE as CMD_NONE, six69_command_of_byte as command_of_byte, six69_volume_of as vol_of,
};

pub(crate) const SIX69_MAGIC_COMPOSER: &[u8; 2] = b"if";
pub(crate) const SIX69_MAGIC_UNIS: &[u8; 2] = b"JN";

pub(crate) const HEADER_BYTES: usize = 497;
pub(crate) const AT_MESSAGE: usize = 2;
pub(crate) const AT_SAMPLES: usize = 110;
pub(crate) const AT_PATTERNS: usize = 111;
pub(crate) const AT_RESTART: usize = 112;
pub(crate) const AT_ORDERS: usize = 113;
pub(crate) const AT_TEMPOS: usize = 241;
pub(crate) const AT_BREAKS: usize = 369;
pub(crate) const LIST_ENTRIES: usize = 128;
pub(crate) const ORDER_MARKER: u8 = 0xfe;
const SAMPLE_HEADER_BYTES: usize = 25;
const CHANNELS: u8 = 8;
const CHANNELS_USIZE: usize = 8;
pub(crate) const PATTERN_ROWS: usize = 64;
const FILE_CELL_BYTES: usize = 3;
const PATTERN_BYTES: usize = PATTERN_ROWS * CHANNELS_USIZE * FILE_CELL_BYTES;
const VOLUME_ONLY: u8 = 0xfe;
const NOTE_NONE: u8 = 0xff;
const NOTE_OFFSET: u8 = 25;
const NO_BREAK: u8 = 63;

#[must_use]
pub(crate) fn is_six69(bytes: &[u8]) -> bool {
    if bytes.len() < HEADER_BYTES {
        return false;
    }
    let Some(magic) = bytes.get(..2) else {
        return false;
    };
    if magic != SIX69_MAGIC_COMPOSER && magic != SIX69_MAGIC_UNIS {
        return false;
    }
    let samples = bytes.get(AT_SAMPLES).copied().unwrap_or(u8::MAX);
    let patterns = bytes.get(AT_PATTERNS).copied().unwrap_or(u8::MAX);
    let restart = bytes.get(AT_RESTART).copied().unwrap_or(u8::MAX);
    if samples > MAX_SAMPLES || patterns > MAX_PATTERNS || usize::from(restart) >= LIST_ENTRIES {
        return false;
    }
    let controls = bytes
        .get(AT_MESSAGE..AT_SAMPLES)
        .unwrap_or(&[])
        .iter()
        .filter(|&&b| b > MESSAGE_CONTROL_LOW_EXCL && b < MESSAGE_CONTROL_HIGH_EXCL)
        .count();
    if controls > MAX_MESSAGE_CONTROLS {
        return false;
    }
    for index in 0..LIST_ENTRIES {
        let order = bytes.get(AT_ORDERS + index).copied().unwrap_or(0);
        let tempo = bytes.get(AT_TEMPOS + index).copied().unwrap_or(0);
        let brk = bytes.get(AT_BREAKS + index).copied().unwrap_or(0);
        if usize::from(order) >= LIST_ENTRIES && order < ORDER_MARKER {
            return false;
        }
        if (usize::from(order) < LIST_ENTRIES && tempo == 0)
            || tempo > MAX_TEMPO
            || usize::from(brk) >= PATTERN_ROWS
        {
            return false;
        }
    }
    true
}

struct SampleHeader {
    name: String,
    length: u32,
    loop_start: u32,
    loop_end: u32,
}

fn read_sample_header(
    reader: &mut ByteReader<'_>,
    inst_part: InstrumentPart,
) -> Result<SampleHeader, Truncated> {
    let what = FilePart::Instrument(inst_part);
    reader.need(SAMPLE_HEADER_BYTES, what)?;
    Ok(SampleHeader {
        name: reader.text(13, what, Charset::Cp437)?,
        length: reader.u32(what)?,
        loop_start: reader.u32(what)?,
        loop_end: reader.u32(what)?,
    })
}

#[expect(clippy::panic, reason = "8-bit PCM and rate 8363 satisfy Sample")]
fn instrument_of(
    reader: &mut ByteReader<'_>,
    header: &SampleHeader,
    inst_part: InstrumentPart,
    warnings: &mut Vec<ParseWarning>,
) -> Instrument {
    let sample_part = only_sample(inst_part);
    let stored = reader.take_up_to_u32(header.length);
    if stored.len() < u32_to_usize(header.length) {
        warnings.push(ParseWarning::Truncated {
            what: FilePart::Sample(sample_part),
        });
    }
    let data = levels_8(stored, false);
    let loop_ = loop_of(header, data.len(), sample_part, warnings);
    let (Ok(volume), Ok(rate)) = (
        SampleVolume::new(64.0),
        MiddleCRate::new(f64::from(MIDDLE_C_RATE)),
    ) else {
        panic!("constant volume 64.0 and rate 8363.0 are valid");
    };
    let Ok(sample) = Sample::new(SampleParts {
        name: header.name.clone().into_boxed_str(),
        data: data.into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    }) else {
        panic!("decoded 669 sample satisfies Sample::new");
    };
    instrument_of_sample(&header.name, sample)
}

fn loop_of(
    header: &SampleHeader,
    frames: usize,
    what: SamplePart,
    warnings: &mut Vec<ParseWarning>,
) -> SampleLoop {
    if header.loop_end == 0 || (header.loop_end > header.length && header.loop_start == 0) {
        return SampleLoop::None;
    }
    let stated = (header.loop_start, header.loop_end);
    let frames = u32::try_from(frames).unwrap_or(u32::MAX);
    loop_cut(LoopName::Loop, stated, frames, false, what, warnings)
}

const fn holds_cell(effect: Effect, parameter: u8) -> bool {
    if matches!(effect, Effect::FrequencyAdjust) {
        return true;
    }
    if matches!(effect, Effect::EndsLasting) || parameter == 0 {
        return false;
    }
    !matches!(effect, Effect::BalanceSlide) || parameter == 1
}

fn taken_slots(stored: &[u8]) -> [u8; PATTERN_ROWS * CHANNELS_USIZE] {
    let mut taken = [0_u8; PATTERN_ROWS * CHANNELS_USIZE];
    let mut held = [CMD_NONE; CHANNELS_USIZE];
    for at in 0..(PATTERN_ROWS * CHANNELS_USIZE) {
        let ch = at % CHANNELS_USIZE;
        let first = stored
            .get(at * FILE_CELL_BYTES)
            .copied()
            .unwrap_or(NOTE_NONE);
        let cmd = stored
            .get(at * FILE_CELL_BYTES + 2)
            .copied()
            .unwrap_or(CMD_NONE);
        if first < VOLUME_ONLY
            && let Some(slot) = held.get_mut(ch)
        {
            *slot = CMD_NONE;
        }
        if cmd != CMD_NONE
            && let Some(slot) = held.get_mut(ch)
        {
            *slot = cmd;
        }
        let current = held.get(ch).copied().unwrap_or(CMD_NONE);
        if current == CMD_NONE {
            continue;
        }
        let (effect, parameter) = command_of_byte(current);
        if let Some(slot) = taken.get_mut(at) {
            *slot = u8::from(holds_cell(effect, parameter));
        }
        if matches!(effect, Effect::FrequencyAdjust | Effect::SetSpeed)
            && let Some(slot) = held.get_mut(ch)
        {
            *slot = CMD_NONE;
        }
    }
    taken
}

fn sets_speed(stored: &[u8], row: usize) -> bool {
    (0..CHANNELS_USIZE).any(|ch| {
        let off = (row * CHANNELS_USIZE + ch) * FILE_CELL_BYTES + 2;
        let cmd = stored.get(off).copied().unwrap_or(CMD_NONE);
        cmd != CMD_NONE && matches!(command_of_byte(cmd), (Effect::SetSpeed, p) if p != 0)
    })
}

fn place_header_command(
    taken: &mut [u8; PATTERN_ROWS * CHANNELS_USIZE],
    from_row: usize,
    stored_for_speed: Option<&[u8]>,
) -> Option<(usize, usize)> {
    for row in from_row..PATTERN_ROWS {
        if let Some(stored) = stored_for_speed
            && sets_speed(stored, row)
        {
            return None;
        }
        for channel in 0..CHANNELS_USIZE {
            let idx = row * CHANNELS_USIZE + channel;
            if taken.get(idx).copied().unwrap_or(1) == 0 {
                if let Some(slot) = taken.get_mut(idx) {
                    *slot = 1;
                }
                return Some((row, channel));
            }
        }
    }
    None
}

#[expect(clippy::panic, reason = "rows in 1..=64 satisfy Pattern invariants")]
fn pattern_of(
    stored: &[u8],
    what: PatternPart,
    channels: ChannelCount,
    speed: u8,
    break_row: u8,
    warnings: &mut Vec<ParseWarning>,
) -> Pattern {
    let mut cells = vec![0_u8; PATTERN_ROWS * CHANNELS_USIZE * CELL_BYTES];
    let mut not_played = 0_u32;
    for at in 0..(PATTERN_ROWS * CHANNELS_USIZE) {
        let base_in = at * FILE_CELL_BYTES;
        let first = stored.get(base_in).copied().unwrap_or(NOTE_NONE);
        let second = stored.get(base_in + 1).copied().unwrap_or(0);
        let command = stored.get(base_in + 2).copied().unwrap_or(CMD_NONE);
        let c = at * CELL_BYTES;
        if first < VOLUME_ONLY {
            let inst = (((first & 3) << 4) | (second >> 4)) + 1;
            put(&mut cells, c, CellField::Note, (first >> 2) + NOTE_OFFSET);
            put(&mut cells, c, CellField::Instrument, inst);
        }
        if first <= VOLUME_ONLY {
            put(
                &mut cells,
                c,
                CellField::Volume,
                0x10 + vol_of(second & 0x0f),
            );
        }
        if command == CMD_NONE {
            continue;
        }
        let (effect, parameter) = command_of_byte(command);
        if effect == Effect::EndsLasting || (effect == Effect::BalanceSlide && parameter > 1) {
            not_played += 1;
        }
        put(&mut cells, c, CellField::Effect, effect.as_u8());
        put(&mut cells, c, CellField::Parameter, parameter);
    }
    warn_cells(warnings, not_played, |cells| {
        ParseWarning::EffectNotPlayed { what, cells }
    });

    let mut taken = taken_slots(stored);
    let last_row = (break_row < NO_BREAK)
        .then(|| place_header_command(&mut taken, usize::from(break_row), None))
        .flatten();
    let rows = last_row.map_or(PATTERN_ROWS, |(r, _)| r + 1);
    if let Some((spd_row, spd_ch)) = place_header_command(&mut taken, 0, Some(stored))
        && spd_row < rows
    {
        let c = (spd_row * CHANNELS_USIZE + spd_ch) * CELL_BYTES;
        put(&mut cells, c, CellField::Effect, Effect::SetSpeed.as_u8());
        put(&mut cells, c, CellField::Parameter, speed);
    }

    cells.truncate(rows * CHANNELS_USIZE * CELL_BYTES);
    let Ok(rows_nz) = PatternRows::new(u16::try_from(rows).unwrap_or(64)) else {
        panic!("rows in 1..=64 satisfies PatternRows");
    };
    let Ok(pattern) = Pattern::new(rows_nz, channels, cells.into_boxed_slice()) else {
        panic!("rows * 8 * 5 satisfies Pattern::new");
    };
    pattern
}

/// # Errors
/// Returns [`Six69Error::NotSix69`] on invalid signature/header, or [`Six69Error::Refused`] on oversized samples, empty orders, or truncation.
#[cfg(any(test, feature = "test-api"))]
pub fn parse_six69(bytes: &[u8]) -> Result<Parsed, Six69Error> {
    parse_six69_with(bytes, PlayAs::Tracker)
}

#[expect(clippy::panic, reason = "is_six69 bounds satisfy Module::new")]
pub(crate) fn parse_six69_with(bytes: &[u8], play_as: PlayAs) -> Result<Parsed, Six69Error> {
    if bytes.len() > MODULE_MAX_BYTES || !is_six69(bytes) {
        return Err(Six69Error::NotSix69);
    }
    let sample_count = usize::from(bytes.get(AT_SAMPLES).copied().unwrap_or(0));
    let pattern_count = usize::from(bytes.get(AT_PATTERNS).copied().unwrap_or(0));
    let mut reader = ByteReader::new(bytes.get(HEADER_BYTES..).unwrap_or(&[]));

    let mut headers = Vec::with_capacity(sample_count.min(reader.left() / SAMPLE_HEADER_BYTES));
    for idx in 0..sample_count {
        headers.push(read_sample_header(&mut reader, instrument_part(idx))?);
    }
    if headers.iter().any(|hdr| hdr.length >= 0x0400_0000) {
        return Err(Six69Error::Refused(Six69Refusal::InvalidHeader {
            field: Six69Field::SampleLength,
        }));
    }

    let mut pattern_slices = Vec::with_capacity(pattern_count.min(reader.left() / PATTERN_BYTES));
    for idx in 0..pattern_count {
        let part = FilePart::Pattern(PatternPart(u8::try_from(idx).unwrap_or(0)));
        pattern_slices.push(reader.take_exact(PATTERN_BYTES, part)?);
    }

    let entries = bytes
        .get(AT_ORDERS..AT_ORDERS + LIST_ENTRIES)
        .unwrap_or(&[]);
    let restart_at = bytes.get(AT_RESTART).copied().unwrap_or(0);
    let song = listed_song(entries, restart_at, false);
    let Ok(orders) = NonEmptyVec::try_from_vec(song.orders) else {
        return Err(Six69Error::Refused(Six69Refusal::InvalidHeader {
            field: Six69Field::Orders,
        }));
    };

    let Ok(channels) = ChannelCount::new(CHANNELS) else {
        panic!("CHANNELS == 8");
    };
    let mut warnings = Vec::new();
    let instruments: Vec<Instrument> = headers
        .iter()
        .enumerate()
        .map(|(idx, hdr)| instrument_of(&mut reader, hdr, instrument_part(idx), &mut warnings))
        .collect();

    let patterns: Vec<Pattern> = pattern_slices
        .iter()
        .enumerate()
        .map(|(idx, &s)| {
            let spd = bytes.get(AT_TEMPOS + idx).copied().unwrap_or(1);
            let brk = bytes.get(AT_BREAKS + idx).copied().unwrap_or(NO_BREAK);
            let part = PatternPart(u8::try_from(idx).unwrap_or(0));
            pattern_of(s, part, channels, spd, brk, &mut warnings)
        })
        .collect();

    warn_unstored_orders(
        orders.as_slice(),
        |pattern| usize::from(pattern) < patterns.len(),
        &mut warnings,
    );
    if let Some(restart_warn) = song.restart_warning {
        warnings.push(restart_warn);
    }

    let title = ByteReader::new(bytes.get(AT_MESSAGE..).unwrap_or(&[])).text(
        36,
        FilePart::Header,
        Charset::Cp437,
    )?;
    let tracker = if bytes.get(..2) == Some(SIX69_MAGIC_UNIS) {
        "UNIS 669"
    } else {
        "Composer 669"
    };
    let (pan_l, pan_r) = (pan_of_256(48), pan_of_256(208));
    let channel_pans = Box::new([pan_l, pan_r, pan_l, pan_r, pan_l, pan_r, pan_l, pan_r]);
    let (Some(default_speed), Ok(default_tempo), Ok(global_volume), Ok(amplification)) = (
        NonZeroU8::new(4),
        Tempo::new(78.0),
        GlobalVolume::new(64),
        Amplification::new(1.0),
    ) else {
        panic!("constant 669 settings are valid");
    };

    let rules = match play_as {
        PlayAs::Tracker => PlaybackRules::COMPOSER_669,
        PlayAs::Openmpt => six69_openmpt_rules(),
    };
    let Ok(module) = Module::new(ModuleParts {
        format: ModuleFormat::Six69,
        rules,
        title: title.into_boxed_str(),
        tracker: Box::from(tracker),
        channels,
        channel_pans: Some(channel_pans),
        orders,
        sequence_ends: song.sequence_ends,
        jump_targets: None,
        extra_orders: song.extra_orders,
        message: decode_fixed_lines(
            bytes.get(AT_MESSAGE..AT_SAMPLES).unwrap_or(&[]),
            36,
            36,
            Charset::Cp437,
        ),
        restart_order: song.restart_order,
        patterns: patterns.into_boxed_slice(),
        instruments: instruments.into_boxed_slice(),
        default_speed,
        default_tempo,
        global_volume,
        amplification,
    }) else {
        panic!("validated 669 parts satisfy Module::new");
    };

    Ok(Parsed::new(module, warnings.into_boxed_slice()))
}

pub(crate) const MAX_SAMPLES: u8 = 64;
pub(crate) const MAX_PATTERNS: u8 = 128;
pub(crate) const MAX_MESSAGE_CONTROLS: usize = 40;
pub(crate) const MAX_TEMPO: u8 = 15;
pub(crate) const MESSAGE_CONTROL_LOW_EXCL: u8 = 0;
pub(crate) const MESSAGE_CONTROL_HIGH_EXCL: u8 = 32;
