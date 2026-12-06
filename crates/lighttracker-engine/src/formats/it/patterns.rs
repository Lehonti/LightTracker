use alloc::vec;
use alloc::vec::Vec;

use crate::formats::it::header::ItHeader;
use crate::formats::it::macros::UnplayedMacros;
use crate::formats::reader::ByteReader;
use crate::model::diagnostics::{
    FilePart, OutOfRangePatternRows, ParseWarning, PatternCellCount, PatternPart,
};
use crate::model::rule_axes::PlayAs;
use crate::model::song::{
    CELL_BYTES, CellField, MAX_CHANNELS, MAX_PATTERN_ROWS, MISSING_PATTERN_ROWS,
};

// File bytes 120..=252 map to fade.
pub(crate) const NOTE_FADE: u8 = 0xfd;
pub(crate) const NOTE_CUT: u8 = 0xfe;
pub(crate) const NOTE_OFF: u8 = 0xff;
// Orders >= 200 are end codes.
const MOST_PATTERNS: usize = 200;
// OpenMPT writes up to 127 pattern channels.
const CHANNEL_SLOTS: usize = 127;
const NOTE_BYTE: u8 = 0x01;
const INSTRUMENT_BYTE: u8 = 0x02;
const VOLUME_BYTE: u8 = 0x04;
const COMMAND_BYTES: u8 = 0x08;
const LAST_NOTE: u8 = 0x10;
const LAST_INSTRUMENT: u8 = 0x20;
const LAST_VOLUME: u8 = 0x40;
const LAST_COMMAND: u8 = 0x80;
const NEW_MASK: u8 = 0x80;
const PATTERN_HEADER_BYTES: usize = 8;
const COMMAND_Z: u8 = 26;
const COMMAND_S: u8 = 19;
// OpenMPT S9E/S9F.
const PLAY_FORWARD: u8 = 0x9e;
const PLAY_BACKWARD: u8 = 0x9f;
const CHOOSE_MACRO: u8 = 0xf0;
pub(super) const COMMAND_B: u8 = 2;

pub(super) struct ReadPattern {
    pub(super) rows: u16,
    pub(super) cells: Vec<u8>,
}

struct Unpacked {
    cells: Vec<u8>,
    // Highest channel with fresh data + 1 (libopenmpt).
    used: usize,
    // OpenMPT volume-column offset (223..=232), unplayed.
    volumes_not_played: u32,
    past_last_channel: u32,
}

#[derive(Clone, Copy)]
struct Packed<'a> {
    data: &'a [u8],
    rows: u16,
}

#[derive(Clone, Copy)]
enum StatedRows {
    Held,
    OutOfRange(OutOfRangePatternRows),
    LastLeftOut,
}

#[derive(Clone, Copy)]
struct Located<'a> {
    packed: Option<Packed<'a>>,
    cut: bool,
    rows: StatedRows,
}

const fn note_of(byte: u8) -> u8 {
    match byte {
        0..=119 => byte + 1,
        253 => 0,
        254 => NOTE_CUT,
        255 => NOTE_OFF,
        _ => NOTE_FADE,
    }
}

#[derive(Clone, Copy)]
enum VolumeByte {
    // Raw IT volume byte + 1.
    Word(u8),
    // OpenMPT 223..=232 (unplayed).
    Offset,
    Nothing,
}

const fn volume_of(byte: u8) -> VolumeByte {
    match byte {
        0..=124 | 128..=212 => VolumeByte::Word(byte + 1),
        223..=232 => VolumeByte::Offset,
        _ => VolumeByte::Nothing,
    }
}

const fn field(cell: &[u8; CELL_BYTES], which: CellField) -> u8 {
    let [note, instrument, volume, effect, parameter] = *cell;
    match which {
        CellField::Note => note,
        CellField::Instrument => instrument,
        CellField::Volume => volume,
        CellField::Effect => effect,
        CellField::Parameter => parameter,
    }
}

fn set(cell: &mut [u8; CELL_BYTES], which: CellField, value: u8) {
    if let Some(slot) = cell.get_mut(which.offset()) {
        *slot = value;
    }
}

fn copy(cell: &mut [u8; CELL_BYTES], from: &[u8; CELL_BYTES], fields: &[CellField]) {
    for &which in fields {
        set(cell, which, field(from, which));
    }
}

// High mask bits recall prior fields before low bits read fresh ones; later writes on the same channel in a row win.
fn unpack(packed: Packed<'_>, channels: usize) -> Unpacked {
    let what = FilePart::Header;
    let rows = usize::from(packed.rows);
    let mut cells = vec![0_u8; rows * channels * CELL_BYTES];
    let mut masks = [0_u8; CHANNEL_SLOTS];
    let mut last = [[0_u8; CELL_BYTES]; CHANNEL_SLOTS];
    let mut used = 0_usize;
    let mut volumes_not_played = 0_u32;
    // Per-row bitmask of channels with OpenMPT offset volume.
    let mut offsets = 0_u64;
    let mut last_offset = [false; CHANNEL_SLOTS];
    // Per-row bitmask of non-empty channels >= kept.
    let mut past = 0_u128;
    let mut past_last_channel = 0_u32;
    let mut reader = ByteReader::new(packed.data);
    let mut row = 0_usize;
    while row < rows && reader.left() > 0 {
        let byte = reader.u8(what).unwrap_or(0);
        if byte == 0 {
            volumes_not_played = volumes_not_played.saturating_add(offsets.count_ones());
            past_last_channel = past_last_channel.saturating_add(past.count_ones());
            offsets = 0;
            past = 0;
            row += 1;
            continue;
        }
        let channel = usize::from(byte & 0x7f).saturating_sub(1);
        if byte & NEW_MASK != 0
            && let Some(mask) = masks.get_mut(channel)
        {
            *mask = reader.u8(what).unwrap_or(0);
        }
        let mask = masks.get(channel).copied().unwrap_or(0);
        if mask & 0x0f != 0 {
            used = used.max(channel + 1);
        }
        let Some(memory) = last.get_mut(channel) else {
            continue;
        };
        let at = (row * channels + channel) * CELL_BYTES;
        let bit = (channel < channels)
            .then(|| {
                u32::try_from(channel)
                    .ok()
                    .and_then(|shift| 1_u64.checked_shl(shift))
            })
            .flatten()
            .unwrap_or(0);
        let kept = (channel < channels)
            .then(|| cells.get(at..at + CELL_BYTES))
            .flatten();
        let mut written = kept
            .and_then(|stored| <[u8; CELL_BYTES]>::try_from(stored).ok())
            .unwrap_or([0_u8; CELL_BYTES]);
        let cell = &mut written;
        let mut offset = offsets & bit != 0;
        if mask & LAST_NOTE != 0 {
            copy(cell, memory, &[CellField::Note]);
        }
        if mask & LAST_INSTRUMENT != 0 {
            copy(cell, memory, &[CellField::Instrument]);
        }
        if mask & LAST_VOLUME != 0 {
            copy(cell, memory, &[CellField::Volume]);
            offset = last_offset.get(channel).copied().unwrap_or(false);
        }
        if mask & LAST_COMMAND != 0 {
            copy(cell, memory, &[CellField::Effect, CellField::Parameter]);
        }
        if mask & NOTE_BYTE != 0 {
            set(cell, CellField::Note, note_of(reader.u8(what).unwrap_or(0)));
            copy(memory, cell, &[CellField::Note]);
        }
        if mask & INSTRUMENT_BYTE != 0 {
            set(cell, CellField::Instrument, reader.u8(what).unwrap_or(0));
            copy(memory, cell, &[CellField::Instrument]);
        }
        if mask & VOLUME_BYTE != 0 {
            match volume_of(reader.u8(what).unwrap_or(0)) {
                VolumeByte::Word(volume) => {
                    set(cell, CellField::Volume, volume);
                    offset = false;
                }
                VolumeByte::Offset => {
                    set(cell, CellField::Volume, 0);
                    offset = true;
                }
                VolumeByte::Nothing => {}
            }
            copy(memory, cell, &[CellField::Volume]);
            if let Some(slot) = last_offset.get_mut(channel) {
                *slot = offset;
            }
        }
        offsets = if offset {
            offsets | bit
        } else {
            offsets & !bit
        };
        if mask & COMMAND_BYTES != 0 {
            let (command, parameter) = if reader.left() >= 2 {
                (reader.u8(what).unwrap_or(0), reader.u8(what).unwrap_or(0))
            } else {
                (0, 0)
            };
            set(cell, CellField::Effect, command);
            set(cell, CellField::Parameter, parameter);
            copy(memory, cell, &[CellField::Effect, CellField::Parameter]);
        }
        if channel >= channels && (written != [0_u8; CELL_BYTES] || offset) {
            past |= u32::try_from(channel)
                .ok()
                .and_then(|shift| 1_u128.checked_shl(shift))
                .unwrap_or(0);
        }
        if let Some(stored) = (channel < channels)
            .then(|| cells.get_mut(at..at + CELL_BYTES))
            .flatten()
        {
            stored.copy_from_slice(&written);
        }
    }
    Unpacked {
        cells,
        used,
        volumes_not_played: volumes_not_played.saturating_add(offsets.count_ones()),
        past_last_channel: past_last_channel.saturating_add(past.count_ones()),
    }
}

// IT plays command & 31 (1..=26, e.g. BeRoTracker 0x32/0x33/0x72/0x73); libopenmpt adds OpenMPT 0x1B..=0x1F / 0x5B..=0x5F.
const fn played_elsewhere(command: u8) -> bool {
    matches!(command & 0x1f, 1..=26) || matches!(command & !0x40, 0x1b..=0x1f)
}

fn command_of(cell: &[u8]) -> (u8, u8) {
    let byte = |field: CellField| cell.get(field.offset()).copied().unwrap_or(0);
    (byte(CellField::Effect), byte(CellField::Parameter))
}

// Bit x = SFx selected on channel; SF0 (bit 0) starts active.
fn macros_chosen<'a>(patterns: impl Iterator<Item = &'a [u8]>, channels: usize) -> Vec<u16> {
    let mut chosen = vec![1_u16; channels];
    for cells in patterns {
        for (cell, slot) in cells.chunks_exact(CELL_BYTES).zip((0..channels).cycle()) {
            let (command, parameter) = command_of(cell);
            if command == COMMAND_S
                && parameter & 0xf0 == CHOOSE_MACRO
                && let Some(bits) = chosen.get_mut(slot)
            {
                *bits |= 1 << (parameter & 0x0f);
            }
        }
    }
    chosen
}

fn effects_not_played(
    cells: &[u8],
    chosen: &[u16],
    unplayed: &UnplayedMacros,
    play_as: PlayAs,
) -> u32 {
    let channels = chosen.len().max(1);
    let count = cells
        .chunks_exact(CELL_BYTES)
        .zip((0..channels).cycle())
        .filter(|&(cell, slot)| match command_of(cell) {
            (COMMAND_Z, parameter) => {
                unplayed.reached_by(parameter, chosen.get(slot).copied().unwrap_or(1))
            }
            (COMMAND_S, PLAY_FORWARD | PLAY_BACKWARD) => matches!(play_as, PlayAs::Tracker),
            (command, _) => command > COMMAND_Z && played_elsewhere(command),
        })
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

fn packed_at(bytes: &[u8], at: usize) -> Located<'_> {
    let missing = |cut| Located {
        packed: None,
        cut,
        rows: StatedRows::Held,
    };
    if at == 0 {
        return missing(false);
    }
    let Some(header) = at
        .checked_add(PATTERN_HEADER_BYTES)
        .and_then(|end| bytes.get(at..end))
    else {
        return missing(true);
    };
    let mut reader = ByteReader::new(header);
    let length = usize::from(reader.u16(FilePart::Header).unwrap_or(0));
    let stated = reader.u16(FilePart::Header).unwrap_or(0);
    if let Ok(rows) = OutOfRangePatternRows::new(stated) {
        return Located {
            rows: StatedRows::OutOfRange(rows),
            ..missing(false)
        };
    }
    let data = bytes
        .get(at.saturating_add(PATTERN_HEADER_BYTES)..)
        .unwrap_or_default();
    let packed = Packed {
        data: data.get(..length).unwrap_or(data),
        rows: stated.min(MAX_PATTERN_ROWS),
    };
    Located {
        packed: Some(packed),
        cut: data.len() < length,
        rows: if stated > MAX_PATTERN_ROWS {
            StatedRows::LastLeftOut
        } else {
            StatedRows::Held
        },
    }
}

// Two-pass read (libopenmpt): pass 1 finds max used channels (clamped 1..=64); pass 2 unpacks.
pub(super) fn read_patterns(
    bytes: &[u8],
    header: &ItHeader,
    unplayed: &UnplayedMacros,
    warnings: &mut Vec<ParseWarning>,
) -> (Vec<ReadPattern>, u8) {
    let located: Vec<Located<'_>> = header
        .patterns
        .iter()
        .take(MOST_PATTERNS)
        .map(|&at| packed_at(bytes, usize::try_from(at).unwrap_or(usize::MAX)))
        .collect();
    let used = located
        .iter()
        .filter_map(|pattern| pattern.packed)
        .map(|pattern| unpack(pattern, 0).used)
        .max()
        .unwrap_or(0);
    let channels = u8::try_from(used.clamp(1, usize::from(MAX_CHANNELS))).unwrap_or(MAX_CHANNELS);
    let unpacked: Vec<(Located<'_>, Option<(u16, Unpacked)>)> = located
        .into_iter()
        .map(|pattern| {
            let read = pattern
                .packed
                .map(|packed| (packed.rows, unpack(packed, usize::from(channels))));
            (pattern, read)
        })
        .collect();
    let chosen = macros_chosen(
        unpacked
            .iter()
            .filter_map(|(_, read)| read.as_ref().map(|(_, pattern)| pattern.cells.as_slice())),
        usize::from(channels),
    );
    let mut patterns = Vec::with_capacity(unpacked.len());
    for (at, (located, pattern)) in unpacked.into_iter().enumerate() {
        let what = PatternPart(u8::try_from(at).unwrap_or(u8::MAX));
        if located.cut {
            warnings.push(ParseWarning::Truncated {
                what: FilePart::Pattern(what),
            });
        }
        match located.rows {
            StatedRows::Held => {}
            StatedRows::OutOfRange(rows) => {
                warnings.push(ParseWarning::PatternRowsOutOfRange { what, rows });
            }
            StatedRows::LastLeftOut => warnings.push(ParseWarning::PatternRowLeftOut { what }),
        }
        let Some((rows, unpacked)) = pattern else {
            patterns.push(ReadPattern {
                rows: MISSING_PATTERN_ROWS,
                cells: vec![
                    0_u8;
                    usize::from(MISSING_PATTERN_ROWS) * usize::from(channels) * CELL_BYTES
                ],
            });
            continue;
        };
        if let Ok(cells) = PatternCellCount::new(unpacked.past_last_channel) {
            warnings.push(ParseWarning::CellsPastLastChannel { what, cells });
        }
        if let Ok(cells) = PatternCellCount::new(unpacked.volumes_not_played) {
            warnings.push(ParseWarning::VolumeNotPlayed { what, cells });
        }
        let not_played = effects_not_played(&unpacked.cells, &chosen, unplayed, header.play_as);
        if let Ok(cells) = PatternCellCount::new(not_played) {
            warnings.push(ParseWarning::EffectNotPlayed { what, cells });
        }
        patterns.push(ReadPattern {
            rows,
            cells: unpacked.cells,
        });
    }
    (patterns, channels)
}
