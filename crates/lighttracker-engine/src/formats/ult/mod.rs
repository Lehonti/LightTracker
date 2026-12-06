use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::formats::charset::Charset;
use crate::formats::message::decode_fixed_lines;
use crate::formats::openmpt::ult_openmpt_rules;
use crate::formats::reader::{ByteReader, Truncated};
use crate::formats::sample_data::{levels_8, levels_16, loop_within};
use crate::formats::shared::{
    SCREAM_TRACKER_CODES, instrument_part, instruments_naming, list_with_song, only_sample,
    pan_of_256, pan_of_nibble, song_of, warn_cells, warn_unstored_orders,
};
use crate::math::{pow, round};
use crate::model::diagnostics::{
    FilePart, InstrumentPart, InvalidSampleLoopLength, LoopName, OutOfRangeSampleRate,
    ParseWarning, PatternPart,
};
use crate::model::formats::ModuleFormat;
use crate::model::instrument::{
    MIDDLE_C_RATE, MiddleCRate, Sample, SampleLoop, SampleParts, SampleVolume, Tuning,
};
use crate::model::refusals::{UltError, UltField, UltRefusal};
use crate::model::rule_axes::PlayAs;
use crate::model::rules::PlaybackRules;
use crate::model::song::{
    Amplification, CELL_BYTES, ChannelCount, GlobalVolume, MODULE_MAX_BYTES, Module, ModuleParts,
    Parsed, Pattern, PatternRows, Tempo,
};

mod cells;
pub(crate) mod commands;

pub const ULT_SIGNATURE: &[u8; 14] = b"MAS_UTrack_V00";

const VERSION_AT: usize = 14;
const FIRST_VERSION: u8 = 0x31;
const LAST_VERSION: u8 = 0x34;
const VERSION_PANS: u8 = 0x33;
const VERSION_RATE: u8 = 0x34;
const HEADER_BYTES: usize = 48;
const TITLE_BYTES: usize = 32;
const MESSAGE_LINE_BYTES: usize = 32;
const SAMPLE_HDR_WITH_RATE: usize = 66;
const SAMPLE_HDR_WITHOUT_RATE: usize = 64;
const SAMPLE_NAME_BYTES: usize = 32;
const SAMPLE_SKIP_TO_LOOP: usize = 12;
const FLAG_16BIT: u8 = 4;
const FLAG_LOOP: u8 = 8;
const FLAG_PINGPONG: u8 = 16;
const FINETUNE_STEPS: f64 = 32_768.0;
const ORDER_SLOTS: usize = 256;
const MOST_CHANNELS: u16 = 32;
const PATTERN_ROWS: u16 = 64;
const PATTERN_ROWS_USIZE: usize = 64;
const REPEAT: u8 = 0xfc;
const TRACKER_VERSIONS: [&str; 4] = ["before 1.4", "1.4", "1.5", "1.6"];

const fn invalid_header(field: UltField) -> UltError {
    UltError::Refused(UltRefusal::InvalidHeader { field })
}

#[expect(
    clippy::panic,
    reason = "empty sample with volume 64 and rate 8363 satisfies Sample"
)]
fn empty_ult_sample(name: &str) -> Sample {
    let (Ok(volume), Ok(rate)) = (
        SampleVolume::new(64.0),
        MiddleCRate::new(f64::from(MIDDLE_C_RATE)),
    ) else {
        panic!("constant 64.0 and 8363.0 are valid");
    };
    let Ok(sample) = Sample::new(SampleParts {
        name: Box::from(name),
        data: Box::new([]),
        right_data: None,
        opl: None,
        loop_: SampleLoop::None,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    }) else {
        panic!("empty ULT sample satisfies Sample::new");
    };
    sample
}

struct SampleHeader {
    name: String,
    loop_start: u32,
    loop_end: u32,
    size_start: u32,
    size_end: u32,
    volume: u8,
    flags: u8,
    rate: u16,
    finetune: i16,
}

fn read_sample_header(
    reader: &mut ByteReader<'_>,
    version: u8,
    inst_part: InstrumentPart,
) -> Result<SampleHeader, UltError> {
    let has_rate = version >= VERSION_RATE;
    let size = if has_rate {
        SAMPLE_HDR_WITH_RATE
    } else {
        SAMPLE_HDR_WITHOUT_RATE
    };
    let what = FilePart::Instrument(inst_part);
    reader.need(size, what)?;
    let name = reader.text(SAMPLE_NAME_BYTES, what, Charset::Cp437)?;
    reader.skip(SAMPLE_SKIP_TO_LOOP, what)?;
    let loop_start = reader.u32(what)?;
    let loop_end = reader.u32(what)?;
    let size_start = reader.u32(what)?;
    let size_end = reader.u32(what)?;
    let volume = reader.u8(what)?;
    let flags = reader.u8(what)?;
    let rate = if has_rate {
        reader.u16(what)?
    } else {
        u16::try_from(MIDDLE_C_RATE).unwrap_or(8363)
    };
    let ft_u16 = reader.u16(what)?;
    Ok(SampleHeader {
        name,
        loop_start,
        loop_end,
        size_start,
        size_end,
        volume,
        flags,
        rate,
        finetune: i16::from_le_bytes(ft_u16.to_le_bytes()),
    })
}

#[expect(
    clippy::panic,
    reason = "ULT volume/4 <= 63.75, rate >= 1, and PCM satisfy Sample"
)]
fn sample_of(
    reader: &mut ByteReader<'_>,
    hdr: &SampleHeader,
    inst_part: InstrumentPart,
    warnings: &mut Vec<ParseWarning>,
) -> Sample {
    if hdr.size_end <= hdr.size_start {
        return empty_ult_sample(&hdr.name);
    }
    let what = only_sample(inst_part);
    let frames = hdr.size_end - hdr.size_start;
    let is_16 = (hdr.flags & FLAG_16BIT) != 0;
    let frame_bytes: u32 = if is_16 { 2 } else { 1 };
    let want_bytes = u64::from(frames) * u64::from(frame_bytes);
    let stored = reader.take_up_to_u64(want_bytes);
    if u64::try_from(stored.len()).unwrap_or(u64::MAX) < want_bytes {
        warnings.push(ParseWarning::Truncated {
            what: FilePart::Sample(what),
        });
    }
    let data = if is_16 {
        levels_16(stored, true)
    } else {
        levels_8(stored, true)
    };

    let loops = (hdr.flags & FLAG_LOOP) != 0;
    let loop_start = hdr.loop_start / frame_bytes;
    let data_frames = u32::try_from(data.len()).unwrap_or(u32::MAX);
    let loop_end = (hdr.loop_end.min(frames) / frame_bytes).min(data_frames);
    let plays = loops && loop_start < loop_end;
    if loops && (!plays || loop_end < hdr.loop_end / frame_bytes) {
        let raw_diff = i64::from(hdr.loop_end) - i64::from(hdr.loop_start);
        let Ok(loop_length) = InvalidSampleLoopLength::new(raw_diff) else {
            panic!("u32 difference fits InvalidSampleLoopLength");
        };
        warnings.push(ParseWarning::SampleLoopOutOfRange {
            what,
            loop_name: LoopName::Loop,
            loop_start: hdr.loop_start,
            loop_length,
        });
    }

    let rate_hz = if hdr.rate == 0 {
        f64::from(MIDDLE_C_RATE)
    } else {
        round(f64::from(hdr.rate) * pow(2.0, f64::from(hdr.finetune) / (12.0 * FINETUNE_STEPS)))
    };
    if hdr.rate == 0 {
        let Ok(rate) = OutOfRangeSampleRate::new(0) else {
            panic!("0 < 1024");
        };
        warnings.push(ParseWarning::SampleRateOutOfRange { what, rate });
    }

    let loop_ = if loops {
        loop_within(
            loop_start,
            loop_end,
            loop_end,
            (hdr.flags & FLAG_PINGPONG) != 0,
        )
    } else {
        SampleLoop::None
    };

    let (Ok(volume), Ok(rate)) = (
        SampleVolume::new(f64::from(hdr.volume) / 4.0),
        MiddleCRate::new(rate_hz),
    ) else {
        panic!("volume <= 63.75 and rate_hz >= 1.0");
    };
    let Ok(sample) = Sample::new(SampleParts {
        name: hdr.name.clone().into_boxed_str(),
        data: data.into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    }) else {
        panic!("validated ULT sample satisfies Sample::new");
    };
    sample
}

fn read_channel_pattern(
    reader: &mut ByteReader<'_>,
    pat_cells: &mut [cells::ReadCell],
    channels: usize,
    channel: usize,
    version: u8,
    part: FilePart,
) -> Result<(), Truncated> {
    let mut row = 0_usize;
    while row < PATTERN_ROWS_USIZE {
        let mut repeat = 1_usize;
        let mut first = reader.u8(part)?;
        if first == REPEAT {
            repeat = usize::from(reader.u8(part)?);
            first = reader.u8(part)?;
        }
        let raw = [
            first,
            reader.u8(part)?,
            reader.u8(part)?,
            reader.u8(part)?,
            reader.u8(part)?,
        ];
        let built = cells::decode_cell(raw, version);
        let count = repeat.min(PATTERN_ROWS_USIZE - row);
        if count == 0 {
            break;
        }
        for _ in 0..count {
            if let Some(slot) = pat_cells.get_mut(row * channels + channel) {
                *slot = built;
            }
            row += 1;
        }
    }
    Ok(())
}

#[expect(
    clippy::panic,
    reason = "64 * channels cells and non-zero tallies satisfy Pattern"
)]
fn read_patterns(
    reader: &mut ByteReader<'_>,
    channels: ChannelCount,
    pattern_count: usize,
    version: u8,
    warnings: &mut Vec<ParseWarning>,
) -> Vec<Pattern> {
    let ch_len = usize::from(channels.get());
    let cells_per_pat = PATTERN_ROWS_USIZE * ch_len;
    let mut flat = vec![cells::EMPTY_CELL; pattern_count * cells_per_pat];
    let mut cut = [false; 256];

    for channel in 0..ch_len {
        for pat_idx in 0..pattern_count {
            let what = PatternPart(u8::try_from(pat_idx).unwrap_or(0));
            let part = FilePart::Pattern(what);
            let start = pat_idx * cells_per_pat;
            let Some(slice) = flat.get_mut(start..start + cells_per_pat) else {
                continue;
            };
            if read_channel_pattern(reader, slice, ch_len, channel, version, part).is_err()
                && let Some(flag) = cut.get_mut(pat_idx)
                && !*flag
            {
                *flag = true;
                warnings.push(ParseWarning::Truncated { what: part });
            }
        }
    }
    cells::post_fix(&mut flat, ch_len);

    let Ok(rows) = PatternRows::new(PATTERN_ROWS) else {
        panic!("PATTERN_ROWS == 64");
    };
    let mut patterns = Vec::with_capacity(pattern_count);
    for (pat_idx, pat_cells) in flat.chunks_exact(cells_per_pat).enumerate() {
        let mut out = vec![0_u8; cells_per_pat * CELL_BYTES];
        let mut not_played = 0_u32;
        for (idx, &cell) in pat_cells.iter().enumerate() {
            not_played += cells::write_placed_cell(&mut out, idx * CELL_BYTES, cell);
        }
        let what = PatternPart(u8::try_from(pat_idx).unwrap_or(0));
        warn_cells(warnings, not_played, |cells| {
            ParseWarning::EffectNotPlayed { what, cells }
        });
        let Ok(pat) = Pattern::new(rows, channels, out.into_boxed_slice()) else {
            panic!("64 * channels * 5 satisfies Pattern::new");
        };
        patterns.push(pat);
    }
    patterns
}

/// # Errors
/// Returns [`UltError::NotUlt`] on bad signature or size, or [`UltError::Refused`] on invalid/truncated header or tables.
#[cfg(any(test, feature = "test-api"))]
pub fn parse_ult(bytes: &[u8]) -> Result<Parsed, UltError> {
    parse_ult_with(bytes, PlayAs::Tracker)
}

#[expect(
    clippy::panic,
    reason = "validated ULT header and constants satisfy Module::new"
)]
pub(crate) fn parse_ult_with(bytes: &[u8], play_as: PlayAs) -> Result<Parsed, UltError> {
    if bytes.len() > MODULE_MAX_BYTES || !bytes.starts_with(ULT_SIGNATURE) {
        return Err(UltError::NotUlt);
    }
    let mut hdr = ByteReader::new(bytes);
    hdr.need(HEADER_BYTES, FilePart::Header)?;
    hdr.skip(VERSION_AT, FilePart::Header)?;
    let version = hdr.u8(FilePart::Header)?;
    if !(FIRST_VERSION..=LAST_VERSION).contains(&version) {
        return Err(invalid_header(UltField::Version));
    }
    let title = hdr.text(TITLE_BYTES, FilePart::Header, Charset::Cp437)?;
    let message_lines = usize::from(hdr.u8(FilePart::Header)?);

    let mut reader = ByteReader::new(bytes.get(HEADER_BYTES..).unwrap_or(&[]));
    let msg_raw = reader.take_exact(message_lines * MESSAGE_LINE_BYTES, FilePart::Header)?;
    let message = decode_fixed_lines(
        msg_raw,
        MESSAGE_LINE_BYTES,
        MESSAGE_LINE_BYTES,
        Charset::Cp437,
    );
    let sample_count = usize::from(reader.u8(FilePart::Header)?);
    let sh_bytes = if version >= VERSION_RATE {
        SAMPLE_HDR_WITH_RATE
    } else {
        SAMPLE_HDR_WITHOUT_RATE
    };
    let mut sample_headers = Vec::with_capacity(sample_count.min(reader.left() / sh_bytes));
    for idx in 0..sample_count {
        sample_headers.push(read_sample_header(
            &mut reader,
            version,
            instrument_part(idx),
        )?);
    }

    let entries = reader.take_exact(ORDER_SLOTS, FilePart::OrderTable)?;
    let Some(list) = list_with_song(entries, SCREAM_TRACKER_CODES) else {
        return Err(invalid_header(UltField::Orders));
    };

    let raw_channels = u16::from(reader.u8(FilePart::Header)?) + 1;
    if raw_channels > MOST_CHANNELS {
        return Err(invalid_header(UltField::Channels));
    }
    let Ok(channels) = ChannelCount::new(u8::try_from(raw_channels).unwrap_or(1)) else {
        panic!("raw_channels in 1..=32");
    };
    let ch_len = usize::from(channels.get());
    let pattern_count = usize::from(reader.u8(FilePart::Header)?) + 1;

    let mut pans = Vec::with_capacity(ch_len);
    if version >= VERSION_PANS {
        for _ in 0..ch_len {
            let b = reader.u8(FilePart::Header)?;
            pans.push(pan_of_nibble(b));
        }
    } else {
        for ch in 0..ch_len {
            pans.push(pan_of_256(if ch & 1 == 0 { 64 } else { 192 }));
        }
    }

    let mut warnings = Vec::new();
    let patterns = read_patterns(&mut reader, channels, pattern_count, version, &mut warnings);
    let samples: Vec<Sample> = sample_headers
        .iter()
        .enumerate()
        .map(|(idx, sh)| sample_of(&mut reader, sh, instrument_part(idx), &mut warnings))
        .collect();
    let song = song_of(&list, &patterns);
    warn_unstored_orders(
        song.orders.as_slice(),
        |pattern| usize::from(pattern) < patterns.len(),
        &mut warnings,
    );

    let ver_str = TRACKER_VERSIONS
        .get(usize::from(version - FIRST_VERSION))
        .copied()
        .unwrap_or("");
    let (Some(default_speed), Ok(default_tempo), Ok(global_volume), Ok(amplification)) = (
        NonZeroU8::new(6),
        Tempo::new(125.0),
        GlobalVolume::new(64),
        Amplification::new(1.0),
    ) else {
        panic!("constant ULT settings are valid");
    };

    let instruments = instruments_naming(samples, &patterns, || empty_ult_sample(""));

    let rules = match play_as {
        PlayAs::Tracker => PlaybackRules::ULTRATRACKER,
        PlayAs::Openmpt => ult_openmpt_rules(),
    };
    let Ok(module) = Module::new(ModuleParts {
        format: ModuleFormat::Ult,
        rules,
        title: title.into_boxed_str(),
        tracker: format!("UltraTracker {ver_str}").into_boxed_str(),
        channels,
        channel_pans: Some(pans.into_boxed_slice()),
        orders: song.orders,
        sequence_ends: song.sequence_ends,
        jump_targets: song.jump_targets,
        extra_orders: song.extra_orders,
        message,
        restart_order: 0,
        patterns: patterns.into_boxed_slice(),
        instruments: instruments.into_boxed_slice(),
        default_speed,
        default_tempo,
        global_volume,
        amplification,
    }) else {
        panic!("validated ULT parts satisfy Module::new");
    };
    Ok(Parsed::new(module, warnings.into_boxed_slice()))
}
