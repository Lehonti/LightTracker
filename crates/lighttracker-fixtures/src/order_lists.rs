use std::collections::BTreeMap;

use lighttracker_engine::{Effect, LoopKind, Pattern, XM_MAGIC};

use crate::mod_raw::{RawModFile, RawModSample, raw_mod};
use crate::mtm_raw::{RawMtmCell, RawMtmFile, RawMtmSample, raw_mtm};
use crate::primitives::{low_u8_usize, low_u16_usize};
use crate::s3m_song::{S3mSong, s3m_instrument_of, s3m_song_of};
use crate::s3m_writer::write_s3m;
use crate::song::{CellAt, instrument_of, pattern_of, sample_of, song_of, with_module_parts};
use crate::stm_song::{StmSong, stm_instrument_of, stm_song_of};
use crate::stm_writer::{STM_HEADER_BYTES, STM_SAMPLE_HEADER_BYTES, STM_SAMPLE_SLOTS, write_stm};
use crate::ult_raw::{NO_COMMAND, RawUltFile, RawUltSample, UltEntry, raw_ult_with};
use crate::xm_writer::write_xm;

/// S3M/MTM/ULT order-list end marker.
pub const END: u8 = 0xff;
/// S3M/MTM/ULT order-list skip marker.
pub const MARKER: u8 = 0xfe;
pub const STM_END: u8 = 99;

const S3M_ORDER_TABLE_AT: usize = 96;
const XM_SONG_TEXT_BYTES: usize = 20;
const XM_HEADER_FIELD_BYTES: usize = 20;
const XM_ORDER_TABLE_AT: usize =
    XM_MAGIC.len() + XM_SONG_TEXT_BYTES + 1 + XM_SONG_TEXT_BYTES + 2 + XM_HEADER_FIELD_BYTES;
const STM_ORDER_TABLE_AT: usize = STM_HEADER_BYTES + STM_SAMPLE_SLOTS * STM_SAMPLE_HEADER_BYTES;

/// Order table entries, stored pattern count, and row-63 jumps (`pattern_index -> order_entry`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub entries: Vec<u8>,
    pub patterns: usize,
    pub jumps: BTreeMap<usize, u8>,
}

#[must_use]
pub fn no_jumps() -> BTreeMap<usize, u8> {
    BTreeMap::new()
}

#[must_use]
pub fn jump_from(pattern: usize, entry: u8) -> BTreeMap<usize, u8> {
    BTreeMap::from([(pattern, entry)])
}

#[must_use]
pub fn list_of(entries: &[u8], patterns: usize, jumps: BTreeMap<usize, u8>) -> Layout {
    Layout {
        entries: entries.to_vec(),
        patterns,
        jumps,
    }
}

// ±64/128 square wave (exact in 8-bit writers).
fn wave() -> [f32; 64] {
    std::array::from_fn(|frame| if frame % 16 < 8 { 0.5_f32 } else { -0.5_f32 })
}

fn patterns_of(
    layout: &Layout,
    channels: u8,
    notes: bool,
    jump_effect: u8,
) -> Result<Vec<Pattern>, String> {
    let mut patterns = Vec::with_capacity(layout.patterns);
    for index in 0..layout.patterns {
        let mut cells: Vec<CellAt> = Vec::with_capacity(2);
        if notes {
            cells.push((0, 0, 49, 1, 0, 0, 0));
        }
        if let Some(&jump) = layout.jumps.get(&index) {
            cells.push((63, 0, 0, 0, 0, jump_effect, jump));
        }
        patterns.push(pattern_of(64, channels, &cells)?);
    }
    Ok(patterns)
}

fn patched(mut bytes: Vec<u8>, table_at: usize, entries: &[u8]) -> Result<Vec<u8>, String> {
    let end = table_at
        .checked_add(entries.len())
        .ok_or_else(|| String::from("order table patch offset overflow"))?;
    let slot = bytes
        .get_mut(table_at..end)
        .ok_or_else(|| format!("order table patch {table_at}..{end} out of bounds"))?;
    slot.copy_from_slice(entries);
    Ok(bytes)
}

/// 1-channel S3M (speed 6, tempo 125) with patched order table.
///
/// # Errors
/// Fails if building, serializing, or patching the order table fails.
pub fn s3m_file(layout: &Layout) -> Result<Vec<u8>, String> {
    let tone = wave();
    let module = s3m_song_of(S3mSong {
        patterns: patterns_of(layout, 1, true, Effect::Jump.as_u8())?,
        orders: vec![0; layout.entries.len()],
        instruments: vec![s3m_instrument_of("tone", &tone, true, 8363.0)?],
        pans: vec![51.0],
        speed: 6,
        tempo: 125.0,
    })?;
    patched(write_s3m(&module)?, S3M_ORDER_TABLE_AT, &layout.entries)
}

/// 1-channel XM (speed 6, tempo 125) with patched order table.
///
/// # Errors
/// Fails if building, serializing, or patching the order table fails.
pub fn xm_file(layout: &Layout, restart_order: u16) -> Result<Vec<u8>, String> {
    let tone = wave();
    let tone_len = u32::try_from(tone.len()).unwrap_or(64);
    let sample = sample_of(&tone, LoopKind::Forward, 0, tone_len)?;
    let base = song_of(
        1,
        patterns_of(layout, 1, true, Effect::Jump.as_u8())?,
        vec![0; layout.entries.len()],
        vec![instrument_of(vec![sample])?],
    )?;
    let module = with_module_parts(&base, |parts| {
        parts.restart_order = restart_order;
    })?;
    patched(write_xm(&module)?, XM_ORDER_TABLE_AT, &layout.entries)
}

/// 4-channel STM (tempo byte `0x60`) with patched order table.
///
/// # Errors
/// Fails if building, serializing, or patching the order table fails.
pub fn stm_file(layout: &Layout) -> Result<Vec<u8>, String> {
    let tone = wave();
    let module = stm_song_of(StmSong {
        patterns: patterns_of(layout, 4, true, Effect::JumpAtPatternEnd.as_u8())?,
        orders: vec![0; layout.entries.len()],
        instruments: vec![stm_instrument_of("tone", &tone, true, 8363.0)?],
        tempo: 0x60,
        global_volume: 64,
    })?;
    patched(write_stm(&module)?, STM_ORDER_TABLE_AT, &layout.entries)
}

/// 2-channel MTM 1.0; patterns with jumps place them on track 2.
#[must_use]
pub fn mtm_file(layout: &Layout) -> Vec<u8> {
    let sample = RawMtmSample {
        name: String::new(),
        length: 6,
        loop_start: 0,
        loop_end: 0,
        finetune: 0,
        volume: 64,
        attribute: 0,
        data: vec![0x80, 0xc0, 0x80, 0x40, 0x80, 0x80],
    };
    let mut tracks: Vec<Vec<RawMtmCell>> = Vec::with_capacity(1 + layout.jumps.len());
    tracks.push(vec![(0, 24, 1, 0, 0)]);
    let mut jumpers: Vec<usize> = Vec::with_capacity(layout.jumps.len());
    for (&pattern, &entry) in &layout.jumps {
        jumpers.push(pattern);
        tracks.push(vec![(63, 0, 0, 0x0b, entry)]);
    }
    let patterns: Vec<Vec<u16>> = (0..layout.patterns)
        .map(|index| {
            jumpers
                .iter()
                .position(|&jumper| jumper == index)
                .map_or_else(|| vec![1], |pos| vec![1, low_u16_usize(2 + pos)])
        })
        .collect();
    raw_mtm(&RawMtmFile {
        version: 0x10,
        title: String::new(),
        last_order: low_u8_usize(layout.entries.len().wrapping_sub(1)),
        orders: layout.entries.clone(),
        rows: 64,
        channels: 2,
        pans: vec![3, 12],
        tracks,
        patterns,
        comment_bytes: 0,
        samples: vec![sample],
    })
}

/// 1-channel S3M from `patterns` with patched order table.
///
/// # Errors
/// Fails if building, serializing, or patching the order table fails.
pub fn s3m_file_of(patterns: &[Pattern], entries: &[u8]) -> Result<Vec<u8>, String> {
    let module = s3m_song_of(S3mSong {
        patterns: patterns.to_vec(),
        orders: vec![0; entries.len()],
        instruments: Vec::new(),
        pans: vec![51.0],
        speed: 6,
        tempo: 125.0,
    })?;
    patched(write_s3m(&module)?, S3M_ORDER_TABLE_AT, entries)
}

/// 1-channel XM from `patterns` with patched order table.
///
/// # Errors
/// Fails if building, serializing, or patching the order table fails.
pub fn xm_file_of(
    patterns: &[Pattern],
    entries: &[u8],
    restart_order: u16,
) -> Result<Vec<u8>, String> {
    let base = song_of(1, patterns.to_vec(), vec![0; entries.len()], Vec::new())?;
    let module = with_module_parts(&base, |parts| {
        parts.restart_order = restart_order;
    })?;
    patched(write_xm(&module)?, XM_ORDER_TABLE_AT, entries)
}

/// 4-channel STM from `patterns` with patched order table.
///
/// # Errors
/// Fails if building, serializing, or patching the order table fails.
pub fn stm_file_of(patterns: &[Pattern], entries: &[u8]) -> Result<Vec<u8>, String> {
    let module = stm_song_of(StmSong {
        patterns: patterns.to_vec(),
        orders: vec![0; entries.len()],
        instruments: Vec::new(),
        tempo: 0x60,
        global_volume: 64,
    })?;
    patched(write_stm(&module)?, STM_ORDER_TABLE_AT, entries)
}

/// 2-channel ULT 1.6 with a row-0 note per pattern.
///
/// # Errors
/// Fails if `layout.jumps` is non-empty (ULT has no position jump).
pub fn ult_file(layout: &Layout) -> Result<Vec<u8>, String> {
    if !layout.jumps.is_empty() {
        return Err(String::from(
            "ultFile: UltraTracker has no position jump to lay out",
        ));
    }
    let sample = RawUltSample {
        name: String::new(),
        loop_start: 0,
        loop_end: 0,
        frames: 6,
        volume: 64,
        flags: 0,
        rate: 8363,
        finetune: 0,
        data: vec![0, 64, 0, 192, 0, 0],
    };
    let file = RawUltFile {
        version: 0x34,
        title: String::new(),
        message_lines: 0,
        samples: vec![sample],
        orders: layout.entries.clone(),
        channels: 2,
        patterns: low_u16_usize(layout.patterns),
        pans: vec![3, 12],
        events: Vec::new(),
    };
    Ok(raw_ult_with(&file, |channel, _pattern| {
        if channel == 0 {
            vec![UltEntry::Single((25, 1, NO_COMMAND, NO_COMMAND))]
        } else {
            Vec::new()
        }
    }))
}

/// 1-pattern `'M.K.'` MOD; entries `>= 128` name unstored patterns.
#[must_use]
pub fn mod_file(entries: &[u8]) -> Vec<u8> {
    let sample = RawModSample {
        name: String::from("plain"),
        length: 3,
        finetune: 0,
        volume: 48,
        loop_start: 0,
        loop_length: 1,
        data: vec![0x00, 0x40, 0x00, 0xc0, 0x00, 0x00],
    };
    raw_mod(&RawModFile {
        title: String::from("raw"),
        samples: vec![sample],
        song_length: low_u8_usize(entries.len()),
        restart: 0x7f,
        orders: entries.to_vec(),
        signature: String::from("M.K."),
        patterns: vec![vec![(0, 0, 428, 1, 0, 0)]],
        pattern_bytes: None,
    })
}
