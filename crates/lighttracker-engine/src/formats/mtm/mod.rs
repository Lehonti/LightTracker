use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::num::{NonZeroU8, NonZeroU16};

use crate::convert::u32_to_usize;
use crate::formats::charset::Charset;
use crate::formats::message::decode_fixed_lines;
use crate::formats::openmpt::mtm_openmpt_rules;
use crate::formats::reader::{ByteReader, Truncated};
use crate::formats::sample_data::{levels_8, levels_16, loop_within};
use crate::formats::shared::{
    SCREAM_TRACKER_CODES, instrument_part, instruments_naming, list_with_song, only_sample,
    pan_of_nibble, put, song_of, warn_cells, warn_unstored_orders,
};
use crate::model::diagnostics::{
    FilePart, InstrumentPart, InvalidSampleLoopLength, LoopName, OutOfRangeSampleVolume,
    ParseWarning, PatternPart, SamplePart, TrackPart,
};
use crate::model::formats::ModuleFormat;
use crate::model::instrument::{Sample, SampleLoop, SampleParts, SampleVolume, Tuning};
use crate::model::refusals::{MtmError, MtmField, MtmRefusal};
use crate::model::rule_axes::PlayAs;
use crate::model::rules::PlaybackRules;
use crate::model::song::{
    Amplification, CELL_BYTES, CellField, ChannelCount, ChannelPan, GlobalVolume, MODULE_MAX_BYTES,
    Module, ModuleParts, Parsed, Pattern, PatternRows, Tempo,
};

pub(crate) mod commands;

use commands::{MtmCommand as Cmd, MtmSpeedTempo as SpeedTempo, mtm_command_of as command_of};

pub(crate) const MTM_SIGNATURE: &[u8; 3] = b"MTM";

const HEADER_BYTES: usize = 66;
const CHANNEL_SLOTS: usize = 32;
// Header pan table holds 32 channels.
const MOST_CHANNELS: u8 = 32;
const LAST_VERSION: u8 = 0x1f;
const LAST_ORDER: u8 = 127;
const ORDER_SLOTS: usize = 128;
const SAMPLE_HEADER_BYTES: usize = 37;
const LEAST_LENGTH: u32 = 2;
const LEAST_LOOP_BYTES: u64 = 4;
const LEAST_LOOP_END: u32 = 2;
const TRACK_ROWS: usize = 64;
const TRACK_BYTES: usize = TRACK_ROWS * 3;
const PATTERN_BYTES: usize = CHANNEL_SLOTS * 2;
const NOTE_OF_PITCH: u8 = 25;
const MAX_VOLUME: u8 = 64;
const FIRST_TEMPO: u8 = 0x20;

const fn invalid_header(field: MtmField) -> MtmError {
    MtmError::Refused(MtmRefusal::InvalidHeader { field })
}

struct Header {
    version: u8,
    title: String,
    track_count: u16,
    last_pattern: u8,
    last_order: u8,
    comment_bytes: u16,
    sample_count: u8,
    rows: u8,
    channels: u8,
    pans: [u8; CHANNEL_SLOTS],
}

fn read_header(bytes: &[u8]) -> Result<Header, Truncated> {
    let what = FilePart::Header;
    ByteReader::new(bytes).need(HEADER_BYTES, what)?;
    let at = |off: usize| ByteReader::new(bytes.get(off..).unwrap_or(&[]));
    let mut pans = [0_u8; CHANNEL_SLOTS];
    if let Some(src) = bytes.get(34..34 + CHANNEL_SLOTS) {
        pans.copy_from_slice(src);
    }
    Ok(Header {
        version: at(3).u8(what)?,
        title: at(4).text(20, what, Charset::Cp437)?,
        track_count: at(24).u16(what)?,
        last_pattern: at(26).u8(what)?,
        last_order: at(27).u8(what)?,
        comment_bytes: at(28).u16(what)?,
        sample_count: at(30).u8(what)?,
        rows: at(32).u8(what)?,
        channels: at(33).u8(what)?,
        pans,
    })
}

struct SampleHeader {
    name: String,
    length: u32,
    loop_start: u32,
    loop_end: u32,
    finetune: i8,
    volume: u8,
    attribute: u8,
}

fn read_sample_header(
    reader: &mut ByteReader<'_>,
    inst_part: InstrumentPart,
) -> Result<SampleHeader, Truncated> {
    let what = FilePart::Instrument(inst_part);
    reader.need(SAMPLE_HEADER_BYTES, what)?;
    Ok(SampleHeader {
        name: reader.text(22, what, Charset::Cp437)?,
        length: reader.u32(what)?,
        loop_start: reader.u32(what)?,
        loop_end: reader.u32(what)?,
        finetune: reader.i8(what)?,
        volume: reader.u8(what)?,
        attribute: reader.u8(what)?,
    })
}

#[derive(Clone, Copy, Default)]
struct TrackCell {
    pitch: u8,
    instrument: u8,
    nibble: u8,
    parameter: u8,
}

fn read_track(
    reader: &mut ByteReader<'_>,
    track_part: TrackPart,
) -> Result<[TrackCell; TRACK_ROWS], Truncated> {
    let what = FilePart::Track(track_part);
    reader.need(TRACK_BYTES, what)?;
    let mut cells = [TrackCell::default(); TRACK_ROWS];
    for slot in &mut cells {
        let first = reader.u8(what)?;
        let second = reader.u8(what)?;
        let parameter = reader.u8(what)?;
        *slot = TrackCell {
            pitch: first >> 2,
            instrument: ((first & 3) << 4) | (second >> 4),
            nibble: second & 0x0f,
            parameter,
        };
    }
    Ok(cells)
}

struct TrackBank {
    tracks: Vec<[TrackCell; TRACK_ROWS]>,
    pattern_tracks: Vec<[u16; CHANNEL_SLOTS]>,
}

impl TrackBank {
    fn get(&self, pattern: usize, channel: usize) -> Option<&[TrackCell; TRACK_ROWS]> {
        let num = self
            .pattern_tracks
            .get(pattern)
            .and_then(|r| r.get(channel))
            .copied()
            .unwrap_or(0);
        usize::from(num)
            .checked_sub(1)
            .and_then(|idx| self.tracks.get(idx))
    }
}

fn speed_tempo_of(bank: &TrackBank, channels: usize, rows: usize) -> SpeedTempo {
    let (mut speeds, mut tempos) = (false, false);
    for pat in 0..bank.pattern_tracks.len() {
        for row in 0..rows {
            let (mut speed, mut tempo) = (false, false);
            for ch in 0..channels {
                let Some(cell) = bank.get(pat, ch).and_then(|t| t.get(row)) else {
                    continue;
                };
                if cell.nibble == Cmd::SpeedTempo.as_u8() {
                    if cell.parameter < FIRST_TEMPO {
                        speed = true;
                    } else {
                        tempo = true;
                    }
                }
            }
            if speed && tempo {
                return SpeedTempo::ProTracker;
            }
            speeds |= speed;
            tempos |= tempo;
        }
    }
    if speeds && tempos {
        SpeedTempo::MultiTracker
    } else {
        SpeedTempo::ProTracker
    }
}

#[expect(clippy::panic, reason = "clamped MTM sample satisfies Sample::new")]
fn build_mtm_sample(
    name: &str,
    data: Box<[f32]>,
    loop_: SampleLoop,
    vol: f64,
    relative_note: i8,
    finetune: i8,
) -> Sample {
    let Ok(volume) = SampleVolume::new(vol) else {
        panic!("vol <= 64 satisfies SampleVolume");
    };
    let Ok(sample) = Sample::new(SampleParts {
        name: Box::from(name),
        data,
        right_data: None,
        opl: None,
        loop_,
        volume,
        panning: None,
        tuning: Tuning::Relative {
            relative_note,
            finetune,
        },
    }) else {
        panic!("decoded MTM sample satisfies Sample::new");
    };
    sample
}

#[expect(clippy::panic, reason = "clamped volume and u32 loop fit SampleLoop")]
fn sample_of(
    reader: &mut ByteReader<'_>,
    header: &SampleHeader,
    what: SamplePart,
    warnings: &mut Vec<ParseWarning>,
) -> Sample {
    let clamped_vol = header.volume.min(MAX_VOLUME);
    if clamped_vol != header.volume {
        let Ok(vol_warn) = OutOfRangeSampleVolume::new(header.volume) else {
            panic!("header.volume > 64");
        };
        warnings.push(ParseWarning::SampleVolumeOutOfRange {
            what,
            volume: vol_warn,
        });
    }
    let is_16_bit = (header.attribute & 1) != 0;
    let holds = header.length > LEAST_LENGTH;
    let frame_bytes: u32 = if is_16_bit { 2 } else { 1 };
    let needed_bytes = if holds {
        (header.length / frame_bytes) * frame_bytes
    } else {
        0
    };
    let stored = reader.take_up_to_u32(needed_bytes);
    if stored.len() < u32_to_usize(needed_bytes) {
        warnings.push(ParseWarning::Truncated {
            what: FilePart::Sample(what),
        });
    }
    let data = if is_16_bit {
        levels_16(stored, false)
    } else {
        levels_8(stored, false)
    };

    let raw_end_minus_one = header.loop_end.max(1) - 1;
    let loop_end = raw_end_minus_one.min(if holds { header.length } else { 0 });
    let loops = loop_end > LEAST_LOOP_END
        && u64::from(header.loop_start) + LEAST_LOOP_BYTES < u64::from(loop_end);
    if header.loop_end > LEAST_LOOP_END + 1 && (!loops || loop_end != header.loop_end - 1) {
        let diff = i64::from(header.loop_end) - 1 - i64::from(header.loop_start);
        let Ok(loop_length) = InvalidSampleLoopLength::new(diff) else {
            panic!("u32 difference fits in InvalidSampleLoopLength");
        };
        warnings.push(ParseWarning::SampleLoopOutOfRange {
            what,
            loop_name: LoopName::Loop,
            loop_start: header.loop_start,
            loop_length,
        });
    }

    let frames = u32::try_from(data.len()).unwrap_or(u32::MAX);
    let loop_ = if loops {
        loop_within(
            header.loop_start / frame_bytes,
            loop_end / frame_bytes,
            frames,
            false,
        )
    } else {
        SampleLoop::None
    };

    let eighths = header.finetune;
    build_mtm_sample(
        &header.name,
        data.into_boxed_slice(),
        loop_,
        f64::from(clamped_vol),
        eighths.div_euclid(8),
        eighths.rem_euclid(8) * 16,
    )
}

const fn parameter_of(cell: TrackCell) -> u8 {
    if cell.nibble != Cmd::VolumeSlide.as_u8() {
        return cell.parameter;
    }
    if (cell.parameter & 0xf0) != 0 {
        cell.parameter & 0xf0
    } else {
        cell.parameter & 0x0f
    }
}

#[expect(clippy::panic, reason = "rows in 1..=64 satisfy Pattern invariants")]
fn pattern_of(
    what: PatternPart,
    channels: ChannelCount,
    rows: usize,
    speed_tempo: SpeedTempo,
    bank: &TrackBank,
    pattern_idx: usize,
    warnings: &mut Vec<ParseWarning>,
) -> Pattern {
    let ch_count = usize::from(channels.get());
    let mut cells = vec![0_u8; rows * ch_count * CELL_BYTES];
    let mut not_played = 0_u32;
    for ch in 0..ch_count {
        let Some(track) = bank.get(pattern_idx, ch) else {
            continue;
        };
        for (row, &cell) in track.iter().take(rows).enumerate() {
            let c = (row * ch_count + ch) * CELL_BYTES;
            let note = if cell.pitch == 0 {
                0
            } else {
                cell.pitch + NOTE_OF_PITCH
            };
            put(&mut cells, c, CellField::Note, note);
            put(&mut cells, c, CellField::Instrument, cell.instrument);
            if cell.nibble == Cmd::Arpeggio.as_u8() && cell.parameter == 0 {
                continue;
            }
            let param = parameter_of(cell);
            let Some(command) = command_of(cell.nibble, param, speed_tempo) else {
                not_played += 1;
                continue;
            };
            put(&mut cells, c, CellField::Effect, command.as_u8());
            put(&mut cells, c, CellField::Parameter, param);
        }
    }
    warn_cells(warnings, not_played, |cells| {
        ParseWarning::EffectNotPlayed { what, cells }
    });
    let Ok(rows_nz) = PatternRows::new(u16::try_from(rows).unwrap_or(64)) else {
        panic!("rows in 1..=64 satisfies PatternRows");
    };
    let Ok(pattern) = Pattern::new(rows_nz, channels, cells.into_boxed_slice()) else {
        panic!("rows * channels * 5 satisfies Pattern::new");
    };
    pattern
}

/// # Errors
/// Returns [`MtmError::NotMtm`] on bad signature or size, or [`MtmError::Refused`] on invalid header or truncated data.
#[cfg(any(test, feature = "test-api"))]
pub fn parse_mtm(bytes: &[u8]) -> Result<Parsed, MtmError> {
    parse_mtm_with(bytes, PlayAs::Tracker)
}

#[expect(clippy::panic, reason = "validated MTM counts satisfy Module::new")]
pub(crate) fn parse_mtm_with(bytes: &[u8], play_as: PlayAs) -> Result<Parsed, MtmError> {
    if bytes.len() > MODULE_MAX_BYTES || bytes.get(..MTM_SIGNATURE.len()) != Some(MTM_SIGNATURE) {
        return Err(MtmError::NotMtm);
    }
    let header = read_header(bytes)?;
    if header.version > LAST_VERSION {
        return Err(invalid_header(MtmField::Version));
    }
    if header.last_order > LAST_ORDER {
        return Err(invalid_header(MtmField::Orders));
    }
    if usize::from(header.rows) > TRACK_ROWS {
        return Err(invalid_header(MtmField::Rows));
    }
    if header.channels > MOST_CHANNELS {
        return Err(invalid_header(MtmField::Channels));
    }
    let Ok(channels) = ChannelCount::new(header.channels) else {
        return Err(invalid_header(MtmField::Channels));
    };

    let mut reader = ByteReader::new(bytes.get(HEADER_BYTES..).unwrap_or(&[]));
    let sample_count = usize::from(header.sample_count);
    let mut sample_headers =
        Vec::with_capacity(sample_count.min(reader.left() / SAMPLE_HEADER_BYTES));
    for idx in 0..sample_count {
        sample_headers.push(read_sample_header(&mut reader, instrument_part(idx))?);
    }

    let order_slice = reader.take_exact(ORDER_SLOTS, FilePart::OrderTable)?;
    let entries = order_slice
        .get(..=usize::from(header.last_order))
        .unwrap_or(&[]);
    let Some(list) = list_with_song(entries, SCREAM_TRACKER_CODES) else {
        return Err(invalid_header(MtmField::Orders));
    };

    let track_count = usize::from(header.track_count);
    let mut tracks = Vec::with_capacity(track_count.min(reader.left() / TRACK_BYTES));
    for idx in 0..track_count {
        let Some(trk_nz) = NonZeroU16::new(u16::try_from(idx + 1).unwrap_or(1)) else {
            panic!("idx + 1 >= 1");
        };
        tracks.push(read_track(&mut reader, TrackPart(trk_nz))?);
    }

    let pattern_count = usize::from(header.last_pattern) + 1;
    let mut pattern_tracks = Vec::with_capacity(pattern_count.min(reader.left() / PATTERN_BYTES));
    for idx in 0..pattern_count {
        let what = FilePart::Pattern(PatternPart(u8::try_from(idx).unwrap_or(0)));
        reader.need(PATTERN_BYTES, what)?;
        let mut slots = [0_u16; CHANNEL_SLOTS];
        for slot in &mut slots {
            *slot = reader.u16(what)?;
        }
        pattern_tracks.push(slots);
    }
    let comment_bytes = reader.take_up_to(usize::from(header.comment_bytes));
    let message = decode_fixed_lines(comment_bytes, 40, 39, Charset::Cp437);

    let bank = TrackBank {
        tracks,
        pattern_tracks,
    };
    let mut warnings = Vec::new();
    let rows = if header.rows == 0 {
        TRACK_ROWS
    } else {
        usize::from(header.rows)
    };
    let ch_count = usize::from(channels.get());
    let st = speed_tempo_of(&bank, ch_count, rows);

    let samples: Vec<Sample> = sample_headers
        .iter()
        .enumerate()
        .map(|(idx, sh)| {
            sample_of(
                &mut reader,
                sh,
                only_sample(instrument_part(idx)),
                &mut warnings,
            )
        })
        .collect();

    let patterns: Vec<Pattern> = (0..pattern_count)
        .map(|idx| {
            let part = PatternPart(u8::try_from(idx).unwrap_or(0));
            pattern_of(part, channels, rows, st, &bank, idx, &mut warnings)
        })
        .collect();

    let song = song_of(&list, &patterns);
    warn_unstored_orders(
        song.orders.as_slice(),
        |pattern| usize::from(pattern) < patterns.len(),
        &mut warnings,
    );

    let pans: Vec<ChannelPan> = header
        .pans
        .get(..ch_count)
        .unwrap_or(&[])
        .iter()
        .map(|&p| pan_of_nibble(p))
        .collect();
    let instruments = instruments_naming(samples, &patterns, || {
        build_mtm_sample("", Box::new([]), SampleLoop::None, 0.0, 0, 0)
    });
    let ver = header.version;
    let tracker = format!("MultiTracker {}.{}", ver >> 4, ver & 15);
    let (Some(default_speed), Ok(default_tempo), Ok(global_volume), Ok(amplification)) = (
        NonZeroU8::new(6),
        Tempo::new(125.0),
        GlobalVolume::new(MAX_VOLUME),
        Amplification::new(1.0),
    ) else {
        panic!("constant MTM settings are valid");
    };

    let rules = match play_as {
        PlayAs::Tracker => PlaybackRules::MULTITRACKER,
        PlayAs::Openmpt => mtm_openmpt_rules(),
    };
    let Ok(module) = Module::new(ModuleParts {
        format: ModuleFormat::Mtm,
        rules,
        title: header.title.into_boxed_str(),
        tracker: tracker.into_boxed_str(),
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
        panic!("validated MTM parts satisfy Module::new");
    };

    Ok(Parsed::new(module, warnings.into_boxed_slice()))
}
