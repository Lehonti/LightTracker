use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::convert::u32_to_usize;
use crate::formats::charset::Charset;
use crate::formats::listed_song::listed_song;
use crate::formats::message::decode_fixed_lines;
use crate::formats::openmpt::far_openmpt_rules;
use crate::formats::reader::{ByteReader, Truncated};
use crate::formats::sample_data::{levels_8, levels_16, loop_cut};
use crate::formats::shared::{
    instrument_of_sample, instrument_part, only_sample, pan_of_nibble, put, warn_cells,
    warn_unstored_orders,
};
use crate::model::diagnostics::{
    FilePart, InstrumentPart, LoopName, OutOfRangeSampleVolume, OutOfRangeSpeed, ParseWarning,
    PatternPart,
};
use crate::model::formats::ModuleFormat;
use crate::model::instrument::{
    Instrument, MiddleCRate, NonEmptyVec, Sample, SampleLoop, SampleParts, SampleVolume, Tuning,
};
use crate::model::refusals::{FarError, FarField, FarRefusal};
use crate::model::rule_axes::PlayAs;
use crate::model::rules::PlaybackRules;
use crate::model::song::{
    Amplification, CELL_BYTES, CellField, ChannelCount, ChannelPan, GlobalVolume,
    MISSING_PATTERN_ROWS, MODULE_MAX_BYTES, Module, ModuleParts, Parsed, Pattern, PatternRows,
    Tempo,
};
use crate::tables::effect_codes::Effect;

pub(crate) mod commands;

use commands::{
    FarEffect as DecodedEffect, far_effect_of_with as decode_effect_with, far_volume_of as vol_of,
};

pub(crate) const FAR_SIGNATURE: &[u8; 4] = b"FAR\xfe";

const HEADER_BYTES: usize = 98;
const ORDER_HEADER_BYTES: usize = 771;
const ORDER_SLOTS: usize = 256;
const CHANNELS: u8 = 16;
const CHANNELS_USIZE: usize = 16;
const PATTERN_HEAD_BYTES: usize = 2;
const FILE_CELL_BYTES: usize = 4;
const ROW_BYTES: usize = CHANNELS_USIZE * FILE_CELL_BYTES;
const MOST_SAMPLES: usize = 64;
const SAMPLE_HEADER_BYTES: usize = 48;
const NOTE_OFFSET: u8 = 24;
const LAST_FAR_NOTE: u8 = 72;
const LAST_VOLUME: u8 = 16;
const FAR_MIDDLE_C_RATE: u32 = 16_726;

const fn invalid_header(field: FarField) -> FarError {
    FarError::Refused(FarRefusal::InvalidHeader { field })
}

#[expect(clippy::panic, reason = "64 rows * 16 channels satisfies Pattern")]
fn missing_pattern(channels: ChannelCount) -> Pattern {
    let Ok(rows) = PatternRows::new(MISSING_PATTERN_ROWS) else {
        panic!("MISSING_PATTERN_ROWS == 64 satisfies PatternRows");
    };
    let cells = vec![0_u8; usize::from(MISSING_PATTERN_ROWS) * CHANNELS_USIZE * CELL_BYTES];
    let Ok(pattern) = Pattern::new(rows, channels, cells.into_boxed_slice()) else {
        panic!("64 * 16 * 5 satisfies Pattern::new");
    };
    pattern
}

#[expect(clippy::panic, reason = "played in 1..=1023 satisfies Pattern")]
fn pattern_of(
    (stored, size): (&[u8], u16),
    what: PatternPart,
    channels: ChannelCount,
    channels_on: &[bool; CHANNELS_USIZE],
    play_as: PlayAs,
    taken: &mut Vec<u8>,
    warnings: &mut Vec<ParseWarning>,
) -> Option<Pattern> {
    let size_usize = usize::from(size);
    if stored.len() < size_usize {
        warnings.push(ParseWarning::Truncated {
            what: FilePart::Pattern(what),
        });
    }
    if size_usize < PATTERN_HEAD_BYTES + ROW_BYTES {
        return None;
    }
    let rows = (size_usize - PATTERN_HEAD_BYTES) / ROW_BYTES;
    let total_cells = rows * CHANNELS_USIZE;
    let mut cells = vec![0_u8; total_cells * CELL_BYTES];
    taken.clear();
    taken.resize(total_cells, 0);
    let (mut bad_notes, mut bad_vols, mut bad_effs) = (0_u32, 0_u32, 0_u32);

    for at in 0..total_cells {
        let offset = PATTERN_HEAD_BYTES + at * FILE_CELL_BYTES;
        let note = stored.get(offset).copied().unwrap_or(0);
        let inst = stored.get(offset + 1).copied().unwrap_or(0);
        let volume = stored.get(offset + 2).copied().unwrap_or(0);
        let raw_eff = stored.get(offset + 3).copied().unwrap_or(0);
        let decoded = decode_effect_with(raw_eff, play_as);
        // Commands occupy the break-insertion slot (libopenmpt); FarFineTempo does not, while OpenMPT Cx still does (CMD_S3MCMDEX).
        let fills_slot = matches!(
            decoded,
            DecodedEffect::Command { effect, .. } if effect != Effect::FarFineTempo
        ) || (matches!(play_as, PlayAs::Openmpt) && (raw_eff >> 4) == 0xc);
        if let Some(slot) = taken.get_mut(at) {
            *slot = u8::from(fills_slot);
        }
        // Note offset (Cx) retriggers the cell's own note; no-op without a note.
        let offset_alone = !(1..=LAST_FAR_NOTE).contains(&note)
            && matches!(
                decoded,
                DecodedEffect::Command {
                    effect: Effect::DelayAsRetrig,
                    ..
                }
            );
        let effect = if offset_alone {
            DecodedEffect::None
        } else {
            decoded
        };
        let ch_on = channels_on
            .get(at % CHANNELS_USIZE)
            .copied()
            .unwrap_or(false);
        if !ch_on {
            continue;
        }
        let c = at * CELL_BYTES;
        if note > LAST_FAR_NOTE {
            bad_notes += 1;
        } else if note > 0 {
            put(&mut cells, c, CellField::Note, note + NOTE_OFFSET);
            put(&mut cells, c, CellField::Instrument, inst.wrapping_add(1));
        }
        if volume > LAST_VOLUME {
            bad_vols += 1;
        } else if volume > 0 {
            put(&mut cells, c, CellField::Volume, 0x10 + vol_of(volume));
        }
        match effect {
            DecodedEffect::Command { effect, parameter } => {
                put(&mut cells, c, CellField::Effect, effect.as_u8());
                put(&mut cells, c, CellField::Parameter, parameter);
            }
            DecodedEffect::Volume(vol) => put(&mut cells, c, CellField::Volume, 0x10 + vol),
            DecodedEffect::NotPlayed => bad_effs += 1,
            DecodedEffect::None => {}
        }
    }

    warn_cells(warnings, bad_notes, |cells| ParseWarning::NoteOutOfRange {
        what,
        cells,
    });
    warn_cells(warnings, bad_vols, |cells| ParseWarning::VolumeNotPlayed {
        what,
        cells,
    });
    warn_cells(warnings, bad_effs, |cells| ParseWarning::EffectNotPlayed {
        what,
        cells,
    });
    let brk = stored.first().copied().unwrap_or(0);
    let played = played_rows(brk, rows, taken, channels_on);
    cells.truncate(played * CHANNELS_USIZE * CELL_BYTES);
    let Ok(rows_nz) = PatternRows::new(u16::try_from(played).unwrap_or(1_023)) else {
        panic!("played in 1..=1023 satisfies PatternRows");
    };
    let Ok(pattern) = Pattern::new(rows_nz, channels, cells.into_boxed_slice()) else {
        panic!("played * 16 * 5 satisfies Pattern::new");
    };
    Some(pattern)
}

fn played_rows(
    break_row: u8,
    rows: usize,
    taken: &[u8],
    channels_on: &[bool; CHANNELS_USIZE],
) -> usize {
    let brk = usize::from(break_row);
    if brk == 0 || brk.saturating_add(2) >= rows {
        return rows;
    }
    for row in (brk + 1)..rows {
        for ch in 0..CHANNELS_USIZE {
            if taken.get(row * CHANNELS_USIZE + ch).copied().unwrap_or(1) == 0 {
                return if channels_on.get(ch).copied().unwrap_or(false) {
                    row + 1
                } else {
                    rows
                };
            }
        }
    }
    rows
}

#[expect(clippy::panic, reason = "clamped FAR sample satisfies Sample::new")]
fn build_far_instrument(name: &str, data: Box<[f32]>, loop_: SampleLoop, vol: f64) -> Instrument {
    let (Ok(volume), Ok(rate)) = (
        SampleVolume::new(vol),
        MiddleCRate::new(f64::from(FAR_MIDDLE_C_RATE)),
    ) else {
        panic!("clamped FAR volume and rate 16726 satisfy Sample invariants");
    };
    let Ok(sample) = Sample::new(SampleParts {
        name: Box::from(name),
        data,
        right_data: None,
        opl: None,
        loop_,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    }) else {
        panic!("decoded FAR sample satisfies Sample::new");
    };
    instrument_of_sample(name, sample)
}

fn instruments_of(
    reader: &mut ByteReader<'_>,
    warnings: &mut Vec<ParseWarning>,
) -> Vec<Instrument> {
    let map = reader.take_up_to(8);
    let mut instruments = Vec::new();
    for index in 0..MOST_SAMPLES {
        if (map.get(index >> 3).copied().unwrap_or(0) & (1_u8 << (index & 7))) == 0 {
            continue;
        }
        let inst_part = instrument_part(index);
        if reader.left() < SAMPLE_HEADER_BYTES {
            warnings.push(ParseWarning::Truncated {
                what: FilePart::Instrument(inst_part),
            });
            break;
        }
        while instruments.len() < index {
            instruments.push(build_far_instrument(
                "",
                Box::new([]),
                SampleLoop::None,
                0.0,
            ));
        }
        if let Ok(inst) = instrument_of(reader, inst_part, warnings) {
            instruments.push(inst);
        }
    }
    instruments
}

#[expect(clippy::panic, reason = "stated_volume * 4 > 64 implies > 16")]
fn instrument_of(
    reader: &mut ByteReader<'_>,
    inst_part: InstrumentPart,
    warnings: &mut Vec<ParseWarning>,
) -> Result<Instrument, Truncated> {
    let what = FilePart::Instrument(inst_part);
    let sample_part = only_sample(inst_part);
    let name = reader.text(32, what, Charset::Cp437)?;
    let length = reader.u32(what)?;
    reader.skip(1, what)?;
    let stated_volume = reader.u8(what)?;
    let loop_start = reader.u32(what)?;
    let loop_end = reader.u32(what)?;
    let type_byte = reader.u8(what)?;
    let loop_byte = reader.u8(what)?;

    let is_16_bit = (type_byte & 0x01) != 0;
    let frame_bytes: u32 = if is_16_bit { 2 } else { 1 };
    let scaled_vol = u16::from(stated_volume) * 4;
    let clamped_vol = scaled_vol.min(64);
    if clamped_vol != scaled_vol {
        let Ok(vol_warn) = OutOfRangeSampleVolume::new(stated_volume) else {
            panic!("stated_volume > 16");
        };
        warnings.push(ParseWarning::SampleVolumeOutOfRange {
            what: sample_part,
            volume: vol_warn,
        });
    }

    let stored = reader.take_up_to_u32(length);
    if stored.len() < u32_to_usize(length) {
        warnings.push(ParseWarning::Truncated {
            what: FilePart::Sample(sample_part),
        });
    }
    let data = if is_16_bit {
        levels_16(stored, true)
    } else {
        levels_8(stored, true)
    };
    let (start, end) = (loop_start / frame_bytes, loop_end / frame_bytes);
    let loop_ = if (loop_byte & 0x08) != 0 && start < end {
        let frames = u32::try_from(data.len()).unwrap_or(u32::MAX);
        loop_cut(
            LoopName::Loop,
            (start, end),
            frames,
            false,
            sample_part,
            warnings,
        )
    } else {
        SampleLoop::None
    };
    Ok(build_far_instrument(
        &name,
        data.into_boxed_slice(),
        loop_,
        f64::from(clamped_vol),
    ))
}

/// # Errors
/// Returns [`FarError::NotFar`] on bad signature or size, or [`FarError::Refused`] on invalid/truncated header or order table.
#[cfg(any(test, feature = "test-api"))]
pub fn parse_far(bytes: &[u8]) -> Result<Parsed, FarError> {
    parse_far_with(bytes, PlayAs::Tracker)
}

#[expect(clippy::panic, reason = "validated FAR counts satisfy Module::new")]
pub(crate) fn parse_far_with(bytes: &[u8], play_as: PlayAs) -> Result<Parsed, FarError> {
    if bytes.len() > MODULE_MAX_BYTES || bytes.get(..FAR_SIGNATURE.len()) != Some(FAR_SIGNATURE) {
        return Err(FarError::NotFar);
    }
    ByteReader::new(bytes).need(HEADER_BYTES, FilePart::Header)?;
    if bytes.get(44..47) != Some(b"\r\n\x1a") {
        return Err(invalid_header(FarField::FileType));
    }
    let at = |off: usize| ByteReader::new(bytes.get(off..).unwrap_or(&[]));
    let header_length = at(47).u16(FilePart::Header)?;
    if usize::from(header_length) < HEADER_BYTES {
        return Err(invalid_header(FarField::HeaderLength));
    }
    if bytes.len() < usize::from(header_length) {
        return Err(FarError::Refused(FarRefusal::Truncated {
            what: FilePart::Header,
        }));
    }
    let message_length = at(96).u16(FilePart::Header)?;
    let mut channels_on = [false; CHANNELS_USIZE];
    for (ch, slot) in channels_on.iter_mut().enumerate() {
        *slot = bytes.get(50 + ch).copied().unwrap_or(0) != 0;
    }

    let order_start = HEADER_BYTES + usize::from(message_length);
    let order_table = ByteReader::new(bytes.get(order_start..).unwrap_or(&[]))
        .take_exact(ORDER_HEADER_BYTES, FilePart::OrderTable)?;
    let mut sizes = [0_u16; ORDER_SLOTS];
    let mut size_reader = ByteReader::new(order_table.get(259..).unwrap_or(&[]));
    for slot in &mut sizes {
        *slot = size_reader.u16(FilePart::OrderTable)?;
    }

    let Ok(channels) = ChannelCount::new(CHANNELS) else {
        panic!("CHANNELS == 16");
    };
    let mut warnings = Vec::new();
    let mut reader = ByteReader::new(bytes.get(usize::from(header_length)..).unwrap_or(&[]));
    let mut stored = Vec::with_capacity(ORDER_SLOTS);
    let mut was_stored = [false; ORDER_SLOTS];
    let mut taken_buf = Vec::new();
    for (idx, &sz) in sizes.iter().enumerate() {
        let pat_part = PatternPart(u8::try_from(idx).unwrap_or(0));
        let pat = (sz != 0)
            .then(|| {
                let chunk = reader.take_up_to(usize::from(sz));
                pattern_of(
                    (chunk, sz),
                    pat_part,
                    channels,
                    &channels_on,
                    play_as,
                    &mut taken_buf,
                    &mut warnings,
                )
            })
            .flatten();
        if let Some(slot) = was_stored.get_mut(idx) {
            *slot = pat.is_some();
        }
        stored.push(pat);
    }

    let pat_len = was_stored.iter().rposition(|&b| b).map_or(0, |i| i + 1);
    let patterns: Vec<Pattern> = stored
        .into_iter()
        .take(pat_len)
        .map(|entry| entry.unwrap_or_else(|| missing_pattern(channels)))
        .collect();

    let stated = usize::from(order_table.get(257).copied().unwrap_or(0));
    let restart_at = order_table.get(258).copied().unwrap_or(0);
    let song = listed_song(order_table.get(..stated).unwrap_or(&[]), restart_at, true);
    let Ok(orders) = NonEmptyVec::try_from_vec(song.orders) else {
        return Err(invalid_header(FarField::Orders));
    };
    let stored = |pattern: u8| {
        was_stored
            .get(usize::from(pattern))
            .copied()
            .unwrap_or(false)
    };
    warn_unstored_orders(orders.as_slice(), stored, &mut warnings);
    if let Some(restart_warn) = song.restart_warning {
        warnings.push(restart_warn);
    }

    let instruments = instruments_of(&mut reader, &mut warnings);
    let stated_speed = bytes.get(75).copied().unwrap_or(0);
    if stated_speed == 0 {
        let Ok(speed_warn) = OutOfRangeSpeed::new(0) else {
            panic!("0 satisfies OutOfRangeSpeed");
        };
        warnings.insert(0, ParseWarning::SpeedOutOfRange { speed: speed_warn });
    }
    let speed_byte = if stated_speed == 0 { 6 } else { stated_speed };
    let Some(default_speed) = NonZeroU8::new(speed_byte) else {
        panic!("speed_byte is non-zero");
    };
    let title = at(4).text(40, FilePart::Header, Charset::Cp437)?;
    let pans: Vec<ChannelPan> = (0..CHANNELS_USIZE)
        .map(|ch| pan_of_nibble(bytes.get(76 + ch).copied().unwrap_or(0)))
        .collect();
    let (Ok(default_tempo), Ok(global_volume), Ok(amplification)) = (
        Tempo::new(80.0),
        GlobalVolume::new(64),
        Amplification::new(32.0 / 48.0),
    ) else {
        panic!("constant FAR settings are valid");
    };

    let msg_raw = bytes.get(HEADER_BYTES..order_start).unwrap_or(&[]);
    let message = decode_fixed_lines(msg_raw, 132, 132, Charset::Cp437);
    let rules = match play_as {
        PlayAs::Tracker => PlaybackRules::FARANDOLE,
        PlayAs::Openmpt => far_openmpt_rules(),
    };
    let Ok(module) = Module::new(ModuleParts {
        format: ModuleFormat::Far,
        rules,
        title: title.into_boxed_str(),
        tracker: Box::from("Farandole Composer"),
        channels,
        channel_pans: Some(pans.into_boxed_slice()),
        orders,
        sequence_ends: song.sequence_ends,
        jump_targets: None,
        extra_orders: song.extra_orders,
        message,
        restart_order: song.restart_order,
        patterns: patterns.into_boxed_slice(),
        instruments: instruments.into_boxed_slice(),
        default_speed,
        default_tempo,
        global_volume,
        amplification,
    }) else {
        panic!("validated FAR parts satisfy Module::new");
    };
    Ok(Parsed::new(module, warnings.into_boxed_slice()))
}
