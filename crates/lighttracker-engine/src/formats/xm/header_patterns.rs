use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::convert::{u32_to_usize, usize_to_u64};
use crate::formats::charset::Charset;
use crate::formats::message::field_text;
use crate::formats::reader::{ByteReader, Truncated};
use crate::model::diagnostics::{
    FilePart, OldXmVersion, OutOfRangeSpeed, OutOfRangeTempo, ParseWarning, PatternPart,
    ShortHeaderBytes,
};
use crate::model::instrument::NonEmptyVec;
use crate::model::refusals::{XmError, XmField, XmRefusal};
use crate::model::rule_axes::FrequencyModel;
use crate::model::rules::PlaybackRules;
use crate::model::song::{CELL_BYTES, ChannelCount, Pattern, PatternRows, Tempo};

pub const XM_MAGIC: &str = "Extended Module: ";

pub(crate) const PREAMBLE_BYTES: usize = 60;
const SONG_TEXT_BYTES: usize = 20;
const MIN_VERSION: u16 = 0x0104;
const HEADER_FIELD_BYTES: u32 = 20;
const ORDER_TABLE_BYTES: u32 = 256;
const MIN_HEADER_BYTES: u32 = HEADER_FIELD_BYTES + 1;
const MAX_HEADER_BYTES: u32 = 4_096;
const PATTERN_HEADER_BYTES: u32 = 9;
const MAX_ROWS: u16 = 256;
const DEFAULT_SPEED: u8 = 6;
const DEFAULT_TEMPO: u16 = 125;
pub(super) const START_GLOBAL_VOLUME: u8 = 64;
const LINEAR_FREQUENCIES: u16 = 1;
const PACKED_CELL: u8 = 0x80;

#[must_use]
pub const fn fast_tracker_rules(periods: FrequencyModel) -> PlaybackRules {
    PlaybackRules::fast_tracker(periods)
}

#[derive(Debug, Clone, Copy)]
struct SongHeader {
    size: u32,
    song_length: u16,
    restart_order: u16,
    channels: u16,
    patterns: u16,
    instruments: u16,
    flags: u16,
    speed: u16,
    tempo: u16,
}

#[derive(Debug)]
pub(super) struct ParsedPreambleAndHeader {
    pub(super) title_bytes: [u8; SONG_TEXT_BYTES],
    pub(super) title: Box<str>,
    pub(super) tracker: Box<str>,
    pub(super) charset: Charset,
    pub(super) header_size: u32,
    pub(super) header_flags: u16,
    pub(super) periods: FrequencyModel,
    pub(super) channels: ChannelCount,
    pub(super) patterns_count: u16,
    pub(super) instruments_count: u16,
    pub(super) orders: NonEmptyVec<u8>,
    pub(super) restart_order: u16,
    pub(super) default_speed: NonZeroU8,
    pub(super) default_tempo: Tempo,
}

fn read_song_header(reader: &mut ByteReader<'_>) -> Result<SongHeader, Truncated> {
    let what = FilePart::Header;
    Ok(SongHeader {
        size: reader.u32(what)?,
        song_length: reader.u16(what)?,
        restart_order: reader.u16(what)?,
        channels: reader.u16(what)?,
        patterns: reader.u16(what)?,
        instruments: reader.u16(what)?,
        flags: reader.u16(what)?,
        speed: reader.u16(what)?,
        tempo: reader.u16(what)?,
    })
}

const fn invalid_header_field(header: &SongHeader) -> Option<XmField> {
    if header.size < MIN_HEADER_BYTES || header.size > MAX_HEADER_BYTES {
        return Some(XmField::HeaderSize);
    }
    if header.channels < 1 || header.channels > 32 {
        return Some(XmField::Channels);
    }
    if header.song_length < 1 || header.song_length > 256 {
        return Some(XmField::SongLength);
    }
    if header.patterns > 256 {
        return Some(XmField::Patterns);
    }
    if header.instruments > 128 {
        return Some(XmField::Instruments);
    }
    None
}

#[expect(
    clippy::panic,
    reason = "invalid_header_field guarantees size >= 21 and song_length >= 1, so song_length_clamped >= 1"
)]
fn read_orders(
    reader: &mut ByteReader<'_>,
    header: &SongHeader,
) -> Result<NonEmptyVec<u8>, Truncated> {
    let table_bytes = u32_to_usize(header.size.saturating_sub(HEADER_FIELD_BYTES))
        .min(u32_to_usize(ORDER_TABLE_BYTES));
    let song_length = usize::from(header.song_length).min(table_bytes);
    let mut orders = Vec::with_capacity(song_length);
    for _ in 0..song_length {
        orders.push(reader.u8(FilePart::OrderTable)?);
    }
    reader.skip(
        table_bytes.saturating_sub(song_length),
        FilePart::OrderTable,
    )?;
    let Ok(non_empty) = NonEmptyVec::try_from_vec(orders) else {
        panic!("validated XM header guarantees at least one order");
    };
    Ok(non_empty)
}

// ModPlug-saved XMs claim "FastTracker v2.00   ", so Tracker mode decodes them as CP437.
fn charset_of_tracker(tracker: &str) -> Charset {
    if tracker.starts_with("OpenMPT ") || tracker.starts_with("MadTracker") {
        Charset::Windows1252
    } else {
        Charset::Cp437
    }
}

#[expect(
    clippy::panic,
    reason = "all range-checked header values are validated immediately before constructing model types"
)]
pub(super) fn read_preamble_and_header(
    reader: &mut ByteReader<'_>,
    warnings: &mut Vec<ParseWarning>,
) -> Result<ParsedPreambleAndHeader, XmError> {
    let what = FilePart::Header;
    reader.skip(XM_MAGIC.len(), what)?;
    let title_slice = reader.take_exact(SONG_TEXT_BYTES, what)?;
    let title_bytes: [u8; SONG_TEXT_BYTES] = title_slice.try_into().unwrap_or([0; SONG_TEXT_BYTES]);
    reader.skip(1, what)?;
    let tracker = reader
        .text(SONG_TEXT_BYTES, what, Charset::Cp437)?
        .into_boxed_str();
    let charset = charset_of_tracker(&tracker);
    let title = field_text(&title_bytes, charset).into_boxed_str();
    let version = reader.u16(what)?;
    if version < MIN_VERSION {
        let Ok(old) = OldXmVersion::new(version) else {
            panic!("version < 0x0104 satisfies OldXmVersion");
        };
        return Err(XmError::Refused(XmRefusal::OldVersion { version: old }));
    }

    let header_start = reader.at();
    let header = read_song_header(reader)?;
    if let Some(field) = invalid_header_field(&header) {
        return Err(XmError::Refused(XmRefusal::InvalidHeader { field }));
    }

    let orders = read_orders(reader, &header)?;
    let header_end = usize_to_u64(header_start).saturating_add(u64::from(header.size));
    reader.skip_to_u64(header_end, what)?;

    if header.size < HEADER_FIELD_BYTES + ORDER_TABLE_BYTES {
        let Ok(short_u16) = u16::try_from(header.size) else {
            panic!("header.size < 276 fits in u16");
        };
        let Ok(bytes) = ShortHeaderBytes::new(short_u16) else {
            panic!("header.size <= 275 satisfies ShortHeaderBytes");
        };
        warnings.push(ParseWarning::ShortHeader { what, bytes });
    }

    let orders_len = orders.len().get();
    let is_restart_in_song = usize::from(header.restart_order) < orders_len;
    let is_speed_in_range = (1..=31).contains(&header.speed);
    let is_tempo_in_range = (32..=255).contains(&header.tempo);

    if !is_restart_in_song {
        warnings.push(ParseWarning::RestartOutOfRange {
            restart_order: header.restart_order,
        });
    }
    if !is_speed_in_range {
        let Ok(speed) = OutOfRangeSpeed::new(header.speed) else {
            panic!("!(1..=31) satisfies OutOfRangeSpeed");
        };
        warnings.push(ParseWarning::SpeedOutOfRange { speed });
    }
    if !is_tempo_in_range {
        let Ok(tempo) = OutOfRangeTempo::new(header.tempo) else {
            panic!("!(32..=255) satisfies OutOfRangeTempo");
        };
        warnings.push(ParseWarning::TempoOutOfRange { tempo });
    }

    let restart_order = if is_restart_in_song {
        header.restart_order
    } else {
        0
    };
    let speed_u8 = if is_speed_in_range {
        u8::try_from(header.speed).unwrap_or(DEFAULT_SPEED)
    } else {
        DEFAULT_SPEED
    };
    let Some(default_speed) = NonZeroU8::new(speed_u8) else {
        panic!("speed_u8 in 1..=31 is non-zero");
    };
    let tempo_u16 = if is_tempo_in_range {
        header.tempo
    } else {
        DEFAULT_TEMPO
    };
    let Ok(default_tempo) = Tempo::new(f64::from(tempo_u16)) else {
        panic!("tempo_u16 in 32..=255 satisfies Tempo");
    };
    let Ok(chan_u8) = u8::try_from(header.channels) else {
        panic!("header.channels in 1..=32 fits in u8");
    };
    let Ok(channels) = ChannelCount::new(chan_u8) else {
        panic!("header.channels in 1..=32 satisfies ChannelCount");
    };
    let periods = if (header.flags & LINEAR_FREQUENCIES) != 0 {
        FrequencyModel::Linear
    } else {
        FrequencyModel::Period
    };

    Ok(ParsedPreambleAndHeader {
        title_bytes,
        title,
        tracker,
        charset,
        header_size: header.size,
        header_flags: header.flags,
        periods,
        channels,
        patterns_count: header.patterns,
        instruments_count: header.instruments,
        orders,
        restart_order,
        default_speed,
        default_tempo,
    })
}

fn unpack_cells(
    reader: &mut ByteReader<'_>,
    cell_count: usize,
    packed_bytes: usize,
    what: FilePart,
) -> Result<Box<[u8]>, Truncated> {
    reader.need(packed_bytes, what)?;
    let mut cells = vec![0_u8; cell_count.saturating_mul(CELL_BYTES)];
    let end = reader.at().saturating_add(packed_bytes);
    let mut cell = 0_usize;
    while reader.at() < end && cell < cell_count {
        let first = reader.u8(what)?;
        let offset = cell.saturating_mul(CELL_BYTES);
        if (first & PACKED_CELL) != 0 {
            for field in 0..CELL_BYTES {
                if (first & (1_u8 << field)) != 0 {
                    let byte = reader.u8(what)?;
                    if let Some(slot) = cells.get_mut(offset.saturating_add(field)) {
                        *slot = byte;
                    }
                }
            }
        } else {
            if let Some(slot) = cells.get_mut(offset) {
                *slot = first;
            }
            for field in 1..CELL_BYTES {
                let byte = reader.u8(what)?;
                if let Some(slot) = cells.get_mut(offset.saturating_add(field)) {
                    *slot = byte;
                }
            }
        }
        cell = cell.saturating_add(1);
    }
    reader.skip_to(end, what)?;
    Ok(cells.into_boxed_slice())
}

#[expect(
    clippy::panic,
    reason = "count <= 256 so index fits in u8, and rows in 1..=256 satisfies PatternRows and Pattern::new"
)]
pub(super) fn read_patterns(
    reader: &mut ByteReader<'_>,
    count: u16,
    channels: ChannelCount,
) -> Result<Box<[Pattern]>, XmError> {
    let count_usize = usize::from(count);
    let mut patterns =
        Vec::with_capacity(count_usize.min(reader.left() / u32_to_usize(PATTERN_HEADER_BYTES)));
    let channels_usize = usize::from(channels.get());
    for index in 0..count_usize {
        let Ok(pat_u8) = u8::try_from(index) else {
            panic!("pattern count <= 256 keeps index in 0..=255");
        };
        let part = PatternPart(pat_u8);
        let what = FilePart::Pattern(part);
        let start = reader.at();
        let header_bytes = reader.u32(what)?;
        reader.skip(1, what)?;
        let rows_raw = reader.u16(what)?;
        let packed_bytes = reader.u16(what)?;
        if header_bytes < PATTERN_HEADER_BYTES {
            return Err(XmError::Refused(XmRefusal::InvalidHeader {
                field: XmField::PatternHeaderSize(part),
            }));
        }
        let target = usize_to_u64(start).saturating_add(u64::from(header_bytes));
        reader.skip_to_u64(target, what)?;
        if !(1..=MAX_ROWS).contains(&rows_raw) {
            return Err(XmError::Refused(XmRefusal::InvalidHeader {
                field: XmField::PatternRows(part),
            }));
        }
        let Ok(rows) = PatternRows::new(rows_raw) else {
            panic!("rows_raw in 1..=256 satisfies PatternRows");
        };
        let cell_count = usize::from(rows_raw).saturating_mul(channels_usize);
        let cells = unpack_cells(reader, cell_count, usize::from(packed_bytes), what)?;
        let Ok(pattern) = Pattern::new(rows, channels, cells) else {
            panic!("unpack_cells allocates rows * channels * CELL_BYTES");
        };
        patterns.push(pattern);
    }
    Ok(patterns.into_boxed_slice())
}
