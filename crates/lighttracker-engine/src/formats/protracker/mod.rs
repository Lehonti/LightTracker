use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::convert::u32_to_usize;
use crate::formats::charset::Charset;
use crate::formats::openmpt::mod_openmpt_profile;
use crate::formats::reader::ByteReader;
use crate::formats::sample_data::{levels_8, loop_within};
use crate::formats::shared::{
    highest_instrument, instrument_of_sample, instrument_part, only_sample, pan_of_256, put,
    warn_cells, warn_unstored_orders,
};
use crate::model::diagnostics::{
    FilePart, InvalidSampleLoopLength, LoopName, OutOfRangeSampleVolume, ParseWarning, PatternPart,
    SamplePart,
};
use crate::model::formats::ModuleFormat;
use crate::model::instrument::{
    Instrument, NonEmptyVec, Sample, SampleLoop, SampleParts, SampleVolume, Tuning,
};
use crate::model::refusals::{ModError, ModField, ModRefusal};
use crate::model::rule_axes::PlayAs;
use crate::model::rules::PlaybackRules;
use crate::model::song::{
    Amplification, CELL_BYTES, CellField, ChannelCount, GlobalVolume, MODULE_MAX_BYTES, Module,
    ModuleParts, Parsed, Pattern, PatternRows, Tempo,
};
use crate::tables::effect_codes::Effect;
use crate::tables::period_tables::{PROTRACKER_FIRST_NOTE, PROTRACKER_PERIODS};

pub(crate) mod commands;

use commands::{
    ModCommandOutcome as DecodedCmd, census_of, mod_command_of_with as decode_cmd_with,
};

// M.K. (standard), M!K! (> 64 patterns), PATT (ProTracker 3.6).
pub(crate) const MOD_SIGNATURES: [&str; 3] = ["M.K.", "M!K!", "PATT"];
pub(crate) const MOD_SIGNATURE_AT: usize = 1080;

const CHANNELS: u8 = 4;
const CHANNELS_USIZE: usize = 4;
const TITLE_BYTES: usize = 20;
const SAMPLES_AT: usize = 20;
const SAMPLE_SLOTS: usize = 31;
const SAMPLE_HEADER_BYTES: usize = 30;
const SAMPLE_NAME_BYTES: usize = 22;
const SONG_LENGTH_AT: usize = 950;
const RESTART_AT: usize = 951;
const ORDERS_AT: usize = 952;
const ORDER_SLOTS: usize = 128;
const PATTERNS_AT: usize = 1084;
const PATTERN_ROWS: u16 = 64;
const PATTERN_ROWS_USIZE: usize = 64;
const FILE_CELL_BYTES: usize = 4;
const PATTERN_BYTES: usize = PATTERN_ROWS_USIZE * CHANNELS_USIZE * FILE_CELL_BYTES;
const PATTERN_LIMIT: u8 = 128;
const MAX_VOLUME: u8 = 64;
const MOST_INVALID_FIELDS: usize = 40;
const NOISETRACKER_TEMPO: u8 = 0x78;
const PROTRACKER_RESTART: u8 = 0x7f;
const FIRST_MOD_NOTE: u8 = PROTRACKER_FIRST_NOTE + 24;
const LAST_MOD_NOTE: u8 = PROTRACKER_FIRST_NOTE + 59;
const NO_PERIOD: u16 = 0x0fff;
// Below 0x30 in ProTracker mode, 8xx values are demo sync markers, not panning.
const PANNING_FROM: u8 = 0x30;
const LEAST_LOOP_BYTES: usize = 4;
const LEAST_LEADING_LOOP_END: usize = 8;

#[cfg(any(test, feature = "test-api"))]
#[must_use]
pub const fn protracker_rules() -> PlaybackRules {
    PlaybackRules::PROTRACKER
}

#[cfg(any(test, feature = "test-api"))]
#[must_use]
pub const fn outside_protracker_mode_rules() -> PlaybackRules {
    PlaybackRules::OUTSIDE_PROTRACKER_MODE
}

#[must_use]
pub(crate) fn mod_signature_of(bytes: &[u8]) -> Option<&'static str> {
    match bytes.get(MOD_SIGNATURE_AT..MOD_SIGNATURE_AT + 4)? {
        b"M.K." => Some(MOD_SIGNATURES[0]),
        b"M!K!" => Some(MOD_SIGNATURES[1]),
        b"PATT" => Some(MOD_SIGNATURES[2]),
        _ => None,
    }
}

const fn invalid_header(field: ModField) -> ModError {
    ModError::Refused(ModRefusal::InvalidHeader { field })
}

fn be_u16(bytes: &[u8], at: usize) -> u16 {
    let hi = bytes.get(at).copied().unwrap_or(0);
    let lo = bytes.get(at + 1).copied().unwrap_or(0);
    u16::from_be_bytes([hi, lo])
}

struct SampleHeader {
    name: String,
    length: u32,
    finetune: u8,
    volume: u8,
    loop_start: u32,
    loop_length: u32,
}

fn read_sample_header(bytes: &[u8], slot: usize) -> Result<SampleHeader, ModError> {
    let at = SAMPLES_AT + slot * SAMPLE_HEADER_BYTES;
    let name = ByteReader::new(bytes.get(at..).unwrap_or(&[])).text(
        SAMPLE_NAME_BYTES,
        FilePart::Header,
        Charset::ProTrackerLatin1,
    )?;
    Ok(SampleHeader {
        name,
        length: u32::from(be_u16(bytes, at + 22)) * 2,
        finetune: bytes.get(at + 24).copied().unwrap_or(0),
        volume: bytes.get(at + 25).copied().unwrap_or(0),
        loop_start: u32::from(be_u16(bytes, at + 26)) * 2,
        loop_length: u32::from(be_u16(bytes, at + 28)) * 2,
    })
}

fn invalid_fields(hdr: &SampleHeader) -> usize {
    usize::from(hdr.volume > MAX_VOLUME)
        + usize::from(hdr.finetune > 15)
        + usize::from(hdr.loop_start > hdr.length * 2)
}

fn loop_of(hdr: &SampleHeader, length: usize) -> Option<(usize, usize)> {
    if length == 0 || hdr.loop_length <= 2 {
        return None;
    }
    let ls = u32_to_usize(hdr.loop_start);
    let ll = u32_to_usize(hdr.loop_length);
    let start = if ls + ll > length && (ls / 2) + ll <= length {
        ls / 2
    } else {
        ls
    };
    let from = start.min(length - 1);
    let end = start + ll;
    if from > end || end < LEAST_LOOP_BYTES || end - from < LEAST_LOOP_BYTES {
        return None;
    }
    if end <= LEAST_LEADING_LOOP_END && from == 0 && length > end {
        return None;
    }
    Some((from, end - from))
}

#[expect(
    clippy::panic,
    reason = "clamped MOD volume, loop, and 8-bit PCM satisfy Sample"
)]
fn sample_of(
    reader: &mut ByteReader<'_>,
    hdr: &SampleHeader,
    what: SamplePart,
    warnings: &mut Vec<ParseWarning>,
) -> Sample {
    let clamped_vol = hdr.volume.min(MAX_VOLUME);
    if clamped_vol != hdr.volume {
        let Ok(volume) = OutOfRangeSampleVolume::new(hdr.volume) else {
            panic!("hdr.volume > 64 > 16");
        };
        warnings.push(ParseWarning::SampleVolumeOutOfRange { what, volume });
    }
    let length = if hdr.length == 2 {
        0
    } else {
        u32_to_usize(hdr.length)
    };
    let stored = reader.take_up_to(length);
    if stored.len() < length {
        warnings.push(ParseWarning::Truncated {
            what: FilePart::Sample(what),
        });
    }
    let data = levels_8(stored, true);
    let frames = u32::try_from(data.len()).unwrap_or(u32::MAX);
    let played = loop_of(hdr, length).map_or(SampleLoop::None, |(start, length)| {
        let (start, end) = (start, start + length);
        let [start, end] = [start, end].map(|at| u32::try_from(at).unwrap_or(u32::MAX));
        loop_within(start, end, frames, false)
    });

    let as_stated = matches!(
        played,
        SampleLoop::Forward(span)
            if span.start() == hdr.loop_start && span.length().get() == hdr.loop_length
    );
    if hdr.loop_length > 2 && !as_stated {
        let Ok(loop_length) = InvalidSampleLoopLength::new(i64::from(hdr.loop_length)) else {
            panic!("hdr.loop_length <= 131070 fits InvalidSampleLoopLength");
        };
        warnings.push(ParseWarning::SampleLoopOutOfRange {
            what,
            loop_name: LoopName::Loop,
            loop_start: hdr.loop_start,
            loop_length,
        });
    }

    let nibble = i8::try_from(hdr.finetune & 0x0f).unwrap_or(0);
    let eighths = if nibble < 8 { nibble } else { nibble - 16 };
    let Ok(volume) = SampleVolume::new(f64::from(clamped_vol)) else {
        panic!("clamped_vol <= 64");
    };
    let Ok(sample) = Sample::new(SampleParts {
        name: hdr.name.clone().into_boxed_str(),
        data: data.into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: played,
        volume,
        panning: None,
        tuning: Tuning::Relative {
            relative_note: 0,
            finetune: eighths * 16,
        },
    }) else {
        panic!("validated MOD sample satisfies Sample::new");
    };
    sample
}

fn note_of_period(period: u16) -> u8 {
    let Some(index) = PROTRACKER_PERIODS.iter().position(|&each| period >= each) else {
        return PROTRACKER_FIRST_NOTE + u8::try_from(PROTRACKER_PERIODS.len() - 1).unwrap_or(83);
    };
    let idx_u8 = u8::try_from(index).unwrap_or(0);
    if let Some(prev_idx) = index.checked_sub(1) {
        let above = PROTRACKER_PERIODS.get(prev_idx).copied().unwrap_or(period);
        let at = PROTRACKER_PERIODS.get(index).copied().unwrap_or(period);
        if period != at && (above - period) < (period - at) {
            return PROTRACKER_FIRST_NOTE + idx_u8 - 1;
        }
    }
    PROTRACKER_FIRST_NOTE + idx_u8
}

fn past_mod_range(period: u16) -> bool {
    period != 0
        && period != NO_PERIOD
        && !(FIRST_MOD_NOTE..=LAST_MOD_NOTE).contains(&note_of_period(period))
}

#[derive(Clone, Copy)]
struct PanOptions {
    pans: bool,
    allow_e8x: bool,
    fix_7bit: bool,
}

#[expect(
    clippy::panic,
    reason = "64 * 4 cells and non-zero tallies satisfy Pattern and PatternCellCount"
)]
fn pattern_of(
    raw_pattern: &[u8],
    what: PatternPart,
    channels: ChannelCount,
    pan: PanOptions,
    warnings: &mut Vec<ParseWarning>,
) -> Pattern {
    let mut cells = vec![0_u8; PATTERN_ROWS_USIZE * CHANNELS_USIZE * CELL_BYTES];
    let mut past_mod_range = 0_u32;
    let mut not_played = 0_u32;

    for (idx, chunk) in raw_pattern.chunks_exact(FILE_CELL_BYTES).enumerate() {
        let b0 = chunk.first().copied().unwrap_or(0);
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let b3 = chunk.get(3).copied().unwrap_or(0);
        let period = (u16::from(b0 & 0x0f) << 8) | u16::from(b1);
        let instrument = (b0 & 0x10) | (b2 >> 4);
        let nibble = b2 & 0x0f;
        let base = idx * CELL_BYTES;

        if period != 0 && period != NO_PERIOD {
            let note = note_of_period(period);
            if !(FIRST_MOD_NOTE..=LAST_MOD_NOTE).contains(&note) {
                past_mod_range += 1;
            }
            put(&mut cells, base, CellField::Note, note);
        }
        put(&mut cells, base, CellField::Instrument, instrument);
        match decode_cmd_with(nibble, b3, pan.allow_e8x) {
            DecodedCmd::None => {}
            DecodedCmd::NotPlayed => not_played += 1,
            DecodedCmd::Played {
                effect: Effect::SetPan,
                ..
            } if !pan.pans => not_played += 1,
            DecodedCmd::Played { effect, parameter } => {
                let param = if pan.fix_7bit && effect == Effect::SetPan {
                    if parameter == 0xa4 {
                        128
                    } else {
                        parameter.saturating_mul(2)
                    }
                } else {
                    parameter
                };
                put(&mut cells, base, CellField::Effect, effect.as_u8());
                put(&mut cells, base, CellField::Parameter, param);
            }
        }
    }

    warn_cells(warnings, past_mod_range, |cells| {
        ParseWarning::NotePastModRange { what, cells }
    });
    warn_cells(warnings, not_played, |cells| {
        ParseWarning::EffectNotPlayed { what, cells }
    });

    let Ok(rows) = PatternRows::new(PATTERN_ROWS) else {
        panic!("PATTERN_ROWS == 64");
    };
    let Ok(pattern) = Pattern::new(rows, channels, cells.into_boxed_slice()) else {
        panic!("64 * 4 * 5 satisfies Pattern::new");
    };
    pattern
}

fn instruments_of(
    samples: Vec<Sample>,
    headers: &[SampleHeader],
    patterns: &[Pattern],
) -> Box<[Instrument]> {
    let named = headers
        .iter()
        .rposition(|h| h.length > 0 || !h.name.is_empty())
        .map_or(0, |idx| idx + 1)
        .max(highest_instrument(patterns));
    samples
        .into_iter()
        .take(named)
        .map(|sample| {
            let name = String::from(sample.name());
            instrument_of_sample(&name, sample)
        })
        .collect::<Vec<_>>()
        .into_boxed_slice()
}

/// # Errors
/// Returns [`ModError::NotMod`] or [`ModError::Refused`].
#[cfg(any(test, feature = "test-api"))]
pub fn parse_mod(bytes: &[u8]) -> Result<Parsed, ModError> {
    parse_mod_with(bytes, PlayAs::Tracker)
}

#[expect(
    clippy::panic,
    reason = "validated MOD header and constants satisfy Module::new"
)]
pub(crate) fn parse_mod_with(bytes: &[u8], play_as: PlayAs) -> Result<Parsed, ModError> {
    if bytes.len() > MODULE_MAX_BYTES {
        return Err(ModError::NotMod);
    }
    let Some(signature) = mod_signature_of(bytes) else {
        return Err(ModError::NotMod);
    };

    let mut headers = Vec::with_capacity(SAMPLE_SLOTS);
    let mut bad_fields = 0_usize;
    for slot in 0..SAMPLE_SLOTS {
        let hdr = read_sample_header(bytes, slot)?;
        bad_fields += invalid_fields(&hdr);
        headers.push(hdr);
    }
    if bad_fields > MOST_INVALID_FIELDS {
        return Err(invalid_header(ModField::Samples));
    }

    let song_length = bytes.get(SONG_LENGTH_AT).copied().unwrap_or(0);
    if song_length == 0 || usize::from(song_length) > ORDER_SLOTS {
        return Err(invalid_header(ModField::Orders));
    }
    let entries = bytes.get(ORDERS_AT..ORDERS_AT + ORDER_SLOTS).unwrap_or(&[]);
    let pattern_count = entries
        .iter()
        .copied()
        .filter(|&e| e < PATTERN_LIMIT)
        .max()
        .map_or(0, |m| usize::from(m) + 1);

    let mut reader = ByteReader::new(bytes.get(PATTERNS_AT..).unwrap_or(&[]));
    let mut pattern_slices = Vec::with_capacity(pattern_count.min(reader.left() / PATTERN_BYTES));
    for idx in 0..pattern_count {
        let what = FilePart::Pattern(PatternPart(u8::try_from(idx).unwrap_or(0)));
        pattern_slices.push(reader.take_exact(PATTERN_BYTES, what)?);
    }

    let Ok(channels) = ChannelCount::new(CHANNELS) else {
        panic!("CHANNELS == 4");
    };
    let census = census_of(&pattern_slices, past_mod_range);
    let has_loop_zero = headers.iter().any(|h| h.length > 0 && h.loop_length == 0);
    let protracker_mode = !census.past_mod_range && !has_loop_zero;
    let restart = bytes.get(RESTART_AT).copied().unwrap_or(0);
    let (pan_options, rules) = match play_as {
        PlayAs::Tracker => {
            let pans = !protracker_mode || census.most_pan.is_some_and(|most| most >= PANNING_FROM);
            let rules = if protracker_mode {
                PlaybackRules::PROTRACKER
            } else {
                PlaybackRules::OUTSIDE_PROTRACKER_MODE
            };
            (
                PanOptions {
                    pans,
                    allow_e8x: false,
                    fix_7bit: false,
                },
                rules,
            )
        }
        PlayAs::Openmpt => {
            let p = mod_openmpt_profile(
                protracker_mode,
                restart,
                census.past_mod_range,
                census.led_transitions,
                census.most_pan_with_e8x,
                census.left_panning,
                census.extended_panning,
                census.has_four_swaps,
            );
            (
                PanOptions {
                    pans: p.pans,
                    allow_e8x: p.pans,
                    fix_7bit: p.fix_7bit_panning,
                },
                p.rules,
            )
        }
    };
    let mut warnings = Vec::new();
    let samples: Vec<Sample> = headers
        .iter()
        .enumerate()
        .map(|(slot, hdr)| {
            sample_of(
                &mut reader,
                hdr,
                only_sample(instrument_part(slot)),
                &mut warnings,
            )
        })
        .collect();
    let patterns: Vec<Pattern> = pattern_slices
        .iter()
        .enumerate()
        .map(|(idx, &raw)| {
            pattern_of(
                raw,
                PatternPart(u8::try_from(idx).unwrap_or(0)),
                channels,
                pan_options,
                &mut warnings,
            )
        })
        .collect();

    let order_slice = entries.get(..usize::from(song_length)).unwrap_or(&[]);
    warn_unstored_orders(
        order_slice,
        |pattern| usize::from(pattern) < patterns.len(),
        &mut warnings,
    );
    let Ok(orders) = NonEmptyVec::try_from_vec(order_slice.to_vec()) else {
        panic!("song_length >= 1");
    };

    let restart_order = if restart < song_length && restart != NOISETRACKER_TEMPO {
        u16::from(restart)
    } else {
        0
    };
    if restart >= song_length && restart != NOISETRACKER_TEMPO && restart != PROTRACKER_RESTART {
        warnings.push(ParseWarning::RestartOutOfRange {
            restart_order: u16::from(restart),
        });
    }

    let title =
        ByteReader::new(bytes).text(TITLE_BYTES, FilePart::Header, Charset::ProTrackerLatin1)?;
    let (pan_l, pan_r) = (pan_of_256(64), pan_of_256(192));
    let (Some(default_speed), Ok(default_tempo), Ok(global_volume), Ok(amplification)) = (
        NonZeroU8::new(6),
        Tempo::new(125.0),
        GlobalVolume::new(MAX_VOLUME),
        Amplification::new(1.28),
    ) else {
        panic!("constant MOD settings are valid");
    };
    let instruments = instruments_of(samples, &headers, &patterns);

    let Ok(module) = Module::new(ModuleParts {
        format: ModuleFormat::Mod,
        rules,
        title: title.into_boxed_str(),
        tracker: format!("ProTracker ({signature})").into_boxed_str(),
        channels,
        channel_pans: Some(Box::new([pan_l, pan_r, pan_r, pan_l])),
        orders,
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order,
        patterns: patterns.into_boxed_slice(),
        instruments,
        default_speed,
        default_tempo,
        global_volume,
        amplification,
    }) else {
        panic!("validated MOD parts satisfy Module::new");
    };
    Ok(Parsed::new(module, warnings.into_boxed_slice()))
}

#[cfg(test)]
mod tests {
    use super::note_of_period;

    #[test]
    fn period_reads_as_nearest_protracker_table_note_and_tie_as_higher_note() {
        // 428 is C-4 (49), 404 is C#4 (50), 416 lies 12 from each.
        let anchors: [(u16, u8); 11] = [
            (428, 49),
            (427, 49),
            (417, 49),
            (416, 50),
            (404, 50),
            (856, 37),
            (113, 72),
            (3424, 13),
            (4000, 13),
            (28, 96),
            (1, 96),
        ];
        for (period, expected_note) in anchors {
            assert_eq!(note_of_period(period), expected_note, "period {period}");
        }
    }
}
