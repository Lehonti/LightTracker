use alloc::vec;
use alloc::vec::Vec;

use crate::formats::reader::{ByteReader, Truncated};
use crate::formats::s3m::commands::command_of_code;
use crate::formats::shared::{put, warn_cells};
use crate::model::diagnostics::{FilePart, ParseWarning, PatternPart};
use crate::model::song::{
    CELL_BYTES, CellField, ChannelCount, KEY_OFF_NOTE, LAST_NOTE, Pattern, PatternRows,
};
use crate::tables::effect_codes::{Effect, PAN64_FIRST, UNPLAYED_LETTER_BASE};

const PATTERN_ROWS: u16 = 64;
pub(super) const CHANNEL_SLOTS: usize = 32;
pub(super) const CHANNEL_UNUSED: u8 = 0xff;
pub(super) const CHANNEL_MUTED: u8 = 0x80;
pub(super) const CHANNEL_RIGHT: u8 = 8;
pub(super) const FIRST_OPL_TYPE: u8 = 16;
pub(super) const ST3_20: u16 = 0x1320;
const ST3_01: u16 = 0x1301;
const CELL_CHANNEL_MASK: u8 = 0x1f;
const CELL_NOTE: u8 = 0x20;
const CELL_VOLUME: u8 = 0x40;
const CELL_EFFECT: u8 = 0x80;
const NOTE_CUT: u8 = 254;
const NOTE_NONE: u8 = 255;
const VOLUME_PAN: u8 = 128;
const MAX_VOLUME: u8 = 64;
const OLD_STEREO: u8 = 0xa0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MuteMode {
    None,
    Notes,
    All,
}

pub(super) struct S3mPatternContext<'a> {
    pub(super) what: PatternPart,
    pub(super) channels: ChannelCount,
    pub(super) muted: &'a [MuteMode],
    pub(super) is_scream_tracker_3: bool,
    pub(super) tracker: u16,
    pub(super) channel_settings: &'a [u8; CHANNEL_SLOTS],
    pub(super) uses_gus: bool,
    pub(super) drop_sd0: bool,
}

#[expect(
    clippy::panic,
    reason = "CHANNEL_SLOTS == 32 so last + 1 is in 1..=32 (or 4), satisfying ChannelCount"
)]
pub(super) fn channel_count_of(settings: &[u8; CHANNEL_SLOTS]) -> ChannelCount {
    let raw = settings
        .iter()
        .rposition(|&s| s != CHANNEL_UNUSED)
        .map_or(4_u8, |last| {
            u8::try_from(last.saturating_add(1)).unwrap_or(32)
        });
    let Ok(count) = ChannelCount::new(raw) else {
        panic!("1..=32 satisfies ChannelCount");
    };
    count
}

pub(super) fn muted_channels(
    settings: &[u8; CHANNEL_SLOTS],
    channels: ChannelCount,
    plays_as_scream_tracker: bool,
) -> Vec<MuteMode> {
    let count = usize::from(channels.get());
    let mut out = Vec::with_capacity(count);
    for channel in 0..count {
        let setting = settings.get(channel).copied().unwrap_or(CHANNEL_UNUSED);
        let mode = if setting == CHANNEL_UNUSED || (setting & CHANNEL_MUTED) == 0 {
            MuteMode::None
        } else if plays_as_scream_tracker {
            MuteMode::All
        } else {
            MuteMode::Notes
        };
        out.push(mode);
    }
    out
}

#[derive(Default)]
struct CellWarningCounts {
    notes: u32,
    volumes: u32,
    effects: u32,
}

#[expect(
    clippy::panic,
    reason = "PATTERN_ROWS == 64 satisfies PatternRows, and each cell warning consumes >= 2 bytes from <= 64 MiB input (<= 33_554_432)"
)]
pub(super) fn pattern_at(
    bytes: &[u8],
    offset: usize,
    context: &S3mPatternContext<'_>,
    warnings: &mut Vec<ParseWarning>,
) -> Pattern {
    let Ok(rows) = PatternRows::new(PATTERN_ROWS) else {
        panic!("PATTERN_ROWS == 64 satisfies PatternRows");
    };
    let channels_usize = usize::from(context.channels.get());
    let mut cells = vec![0_u8; usize::from(PATTERN_ROWS) * channels_usize * CELL_BYTES];
    if offset == 0 {
        let Ok(empty) = Pattern::new(rows, context.channels, cells.into_boxed_slice()) else {
            panic!("64 * channels * 5 satisfies Pattern::new");
        };
        return empty;
    }

    let mut counts = CellWarningCounts::default();
    let start = offset.min(bytes.len());
    // S3M packed pattern length is u16, so a pattern cannot exceed 2 + 65,535 bytes.
    let end = start
        .saturating_add(2 + usize::from(u16::MAX))
        .min(bytes.len());
    let mut reader = ByteReader::new(bytes.get(start..end).unwrap_or(&[]));
    if let Err(Truncated(what)) =
        decode_pattern_stream(&mut reader, &mut cells, context, &mut counts)
    {
        warnings.push(ParseWarning::Truncated { what });
    }

    warn_cells(warnings, counts.notes, |cells| {
        ParseWarning::NoteOutOfRange {
            what: context.what,
            cells,
        }
    });
    warn_cells(warnings, counts.volumes, |cells| {
        ParseWarning::VolumeOutOfRange {
            what: context.what,
            cells,
        }
    });
    warn_cells(warnings, counts.effects, |cells| {
        ParseWarning::EffectNotPlayed {
            what: context.what,
            cells,
        }
    });

    let Ok(pattern) = Pattern::new(rows, context.channels, cells.into_boxed_slice()) else {
        panic!("64 * channels * 5 satisfies Pattern::new");
    };
    pattern
}

fn decode_pattern_stream(
    reader: &mut ByteReader<'_>,
    cells: &mut [u8],
    context: &S3mPatternContext<'_>,
    counts: &mut CellWarningCounts,
) -> Result<(), Truncated> {
    let what = FilePart::Pattern(context.what);
    reader.skip(2, what)?;
    let mut row = 0_usize;
    while row < usize::from(PATTERN_ROWS) {
        let info = reader.u8(what)?;
        if info == 0 {
            row = row.saturating_add(1);
            continue;
        }
        read_cell(reader, info, cells, row, context, counts)?;
    }
    Ok(())
}

fn read_cell(
    reader: &mut ByteReader<'_>,
    info: u8,
    cells: &mut [u8],
    row: usize,
    context: &S3mPatternContext<'_>,
    counts: &mut CellWarningCounts,
) -> Result<(), Truncated> {
    let what = FilePart::Pattern(context.what);
    let channel = usize::from(info & CELL_CHANNEL_MASK);
    let muted = context.muted.get(channel).copied().unwrap_or(MuteMode::All);
    let channels_usize = usize::from(context.channels.get());
    let at =
        (row.saturating_mul(channels_usize).saturating_add(channel)).saturating_mul(CELL_BYTES);
    let keeps = channel < channels_usize;

    if (info & CELL_NOTE) != 0 {
        let note_byte = reader.u8(what)?;
        let instrument = reader.u8(what)?;
        let note = note_of(note_byte);
        if note.is_none() {
            counts.notes = counts.notes.saturating_add(1);
        }
        if keeps && muted == MuteMode::None {
            put(cells, at, CellField::Note, note.unwrap_or(0));
            put(cells, at, CellField::Instrument, instrument);
        }
    }

    if (info & CELL_VOLUME) != 0 {
        let (vol_byte, repaired) = volume_column_of(reader.u8(what)?);
        if repaired {
            counts.volumes = counts.volumes.saturating_add(1);
        }
        if keeps && muted == MuteMode::None {
            put(cells, at, CellField::Volume, vol_byte);
        }
    }

    if (info & CELL_EFFECT) != 0 {
        let code = reader.u8(what)?;
        let stated = reader.u8(what)?;
        let command = command_of_code(code);
        if context.drop_sd0 && command == Some(Effect::ExtendedSt3) && stated == 0xd0 {
            return Ok(());
        }
        let is_offset_without_memory = command == Some(Effect::SampleOffset)
            && stated == 0
            && context.is_scream_tracker_3
            && context.tracker <= ST3_01;
        let parameter = if command == Some(Effect::ExtendedSt3)
            && (stated & 0xf0) == OLD_STEREO
            && context.tracker < ST3_20
        {
            let setting = context
                .channel_settings
                .get(channel)
                .copied()
                .unwrap_or(CHANNEL_UNUSED);
            old_stereo_as_pan(stated, setting, context)
        } else {
            Some(stated)
        };
        let played = match (command, parameter) {
            (Some(cmd), Some(param)) if !is_offset_without_memory => Some((cmd.as_u8(), param)),
            _ => None,
        };
        // ST3.01 O00 was a no-op there too, so do not warn EffectNotPlayed.
        if played.is_none() && code != 0 && !is_offset_without_memory {
            counts.effects = counts.effects.saturating_add(1);
        }
        // Keep unplayed letter for notation and nonzero param for ST3 shared memory.
        let stored = played.or_else(|| unplayed(code, stated));
        if keeps
            && muted != MuteMode::All
            && let Some((cmd, param)) = stored
        {
            put(cells, at, CellField::Effect, cmd);
            put(cells, at, CellField::Parameter, param);
        }
    }
    Ok(())
}

const fn unplayed(code: u8, parameter: u8) -> Option<(u8, u8)> {
    if code >= 1 && code <= 26 {
        Some((UNPLAYED_LETTER_BASE + code, parameter))
    } else if parameter != 0 {
        Some((Effect::ParameterOnly.as_u8(), parameter))
    } else {
        None
    }
}

const fn old_stereo_as_pan(
    parameter: u8,
    setting: u8,
    context: &S3mPatternContext<'_>,
) -> Option<u8> {
    let chan_type = setting & !CHANNEL_MUTED;
    if context.tracker >= ST3_20 || context.uses_gus || chan_type >= FIRST_OPL_TYPE {
        return None;
    }
    let is_right = (chan_type & CHANNEL_RIGHT) != 0;
    let own = if is_right { 0x8c } else { 0x83 };
    let other = if is_right { 0x83 } else { 0x8c };
    match parameter {
        0xa0 | 0xa2 => Some(own),
        0xa1 | 0xa3 => Some(other),
        0xa4..=0xa7 => Some(0x88),
        _ => None,
    }
}

fn note_of(byte: u8) -> Option<u8> {
    if byte == NOTE_NONE {
        return Some(0);
    }
    if byte == NOTE_CUT {
        return Some(KEY_OFF_NOTE);
    }
    let note = u16::from(byte >> 4) * 12 + u16::from(byte & 15) + 1;
    if note <= u16::from(LAST_NOTE) {
        u8::try_from(note).ok()
    } else {
        None
    }
}

const fn volume_column_of(byte: u8) -> (u8, bool) {
    if byte <= MAX_VOLUME {
        (0x10 + byte, false)
    } else if byte >= VOLUME_PAN && byte <= VOLUME_PAN + MAX_VOLUME {
        (PAN64_FIRST + (byte - VOLUME_PAN), false)
    } else {
        (0x10 + MAX_VOLUME, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::song::ChannelCount;

    #[test]
    fn pattern_stream_stops_at_16_bit_packed_length_ceiling() {
        let mut bytes = alloc::vec![0_u8; 16];
        bytes.extend_from_slice(&0_u16.to_le_bytes());
        bytes.extend(core::iter::repeat_n(0x01_u8, 70_000));
        bytes.extend(core::iter::repeat_n(0x00_u8, 64));

        let channels_res = ChannelCount::new(1);
        assert!(channels_res.is_ok());
        if let Ok(channels) = channels_res {
            let muted = [MuteMode::None];
            let settings = [0_u8; CHANNEL_SLOTS];
            let ctx = S3mPatternContext {
                what: PatternPart(0),
                channels,
                muted: &muted,
                is_scream_tracker_3: true,
                tracker: 0x1320,
                channel_settings: &settings,
                uses_gus: false,
                drop_sd0: false,
            };
            let mut warnings = Vec::new();
            let _ = pattern_at(&bytes, 16, &ctx, &mut warnings);
            assert!(
                warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::Truncated { .. })),
                "expected pattern decoder to stop at 65,535-byte ceiling instead of scanning past it"
            );
        }
    }
}
