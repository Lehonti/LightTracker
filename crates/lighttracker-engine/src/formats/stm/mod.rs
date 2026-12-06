use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::formats::charset::Charset;
use crate::formats::openmpt::stm_openmpt_rules;
use crate::formats::reader::{ByteReader, Truncated};
use crate::formats::sample_data::{levels_8, loop_cut};
use crate::formats::shared::{
    OrderCodes, instrument_of_sample, instrument_part, list_with_song, only_sample, pan_of_256,
    put, song_of, warn_cells, warn_unstored_orders,
};
use crate::model::diagnostics::{
    FilePart, InstrumentPart, LoopName, OutOfRangeGlobalVolume, OutOfRangeSampleRate,
    OutOfRangeSampleVolume, OutOfRangeSpeed, ParseWarning, PatternPart,
};
use crate::model::formats::ModuleFormat;
use crate::model::instrument::{
    Instrument, MIDDLE_C_RATE, MiddleCRate, Sample, SampleLoop, SampleParts, SampleVolume, Tuning,
};
use crate::model::refusals::{StmError, StmField, StmRefusal};
use crate::model::rule_axes::PlayAs;
use crate::model::rules::PlaybackRules;
use crate::model::song::{
    Amplification, CELL_BYTES, CellField, ChannelCount, GlobalVolume, KEY_OFF_NOTE, LAST_NOTE,
    MODULE_MAX_BYTES, Module, ModuleParts, Parsed, Pattern, PatternRows, Tempo,
};
use crate::tables::effect_codes::{Effect, speed_of_tempo_byte, tempo_of_tempo_byte};

pub(crate) mod commands;

use commands::{
    StmLetter as DecodedLetter, stm_command_of_letter as cmd_of_letter,
    stm_letter_of_code as letter_of_code, stm_plays_without_parameter as plays_at_zero,
};

pub(crate) const STM_TRACKER_NAMES: [&[u8; 8]; 4] =
    [b"!Scream!", b"BMOD2STM", b"WUZAMOD!", b"SWavePro"];

pub(crate) const TRACKER_AT: usize = 20;
pub(crate) const TRACKER_BYTES: usize = 8;
pub(crate) const FILE_TYPE: u8 = 2;
pub(crate) const FILE_TYPE_AT: usize = 29;
const HEADER_BYTES: usize = 48;
const TITLE_BYTES: usize = 20;
const AT_EOF: usize = 28;
const AT_MAJOR: usize = 30;
const AT_MINOR: usize = 31;
const AT_TEMPO: usize = 32;
const AT_PATTERN_COUNT: usize = 33;
const AT_GLOBAL_VOLUME: usize = 34;
const MAJOR_VERSION: u8 = 2;
const NIBBLE_TEMPOS: u8 = 21;
const STATES_GLOBAL_VOLUME: u8 = 11;
const PLACEHOLDER_GLOBAL_VOLUME: u8 = 0x58;
const MOST_PATTERNS: u8 = 64;
const SAMPLE_SLOTS: usize = 31;
const SAMPLE_HEADER_BYTES: usize = 32;
const SAMPLE_NAME_BYTES: usize = 12;
const PARAGRAPH: usize = 16;
const NO_LOOP_END: u16 = 0xffff;
const ORDER_SLOTS_2_00: usize = 64;
const ORDER_SLOTS: usize = 128;
const STM_CODES: OrderCodes = OrderCodes {
    ends: &[99, 255],
    marker: None,
};
const CHANNELS: u8 = 4;
const CHANNELS_USIZE: usize = 4;
const PATTERN_ROWS: u16 = 64;
const PATTERN_ROWS_USIZE: usize = 64;
const CELLS_PER_PATTERN: usize = PATTERN_ROWS_USIZE * CHANNELS_USIZE;
const CELL_ZERO: u8 = 0xfb;
const CELL_EMPTY: u8 = 0xfc;
const CELL_CUT: u8 = 0xfd;
const NOTE_CUT: u8 = 0xfe;
const NO_NOTE_FROM: u8 = 0x60;
const MAX_VOLUME: u8 = 64;
const NOTE_OF_OCTAVE_0: u8 = 25;
const LEAST_LENGTH: u16 = 2;
const DEFAULT_TEMPO_BYTE: u8 = 0x60;

#[must_use]
pub(crate) fn is_stm(bytes: &[u8]) -> bool {
    if bytes.get(FILE_TYPE_AT).copied() != Some(FILE_TYPE) {
        return false;
    }
    let Some(name) = bytes.get(TRACKER_AT..TRACKER_AT + TRACKER_BYTES) else {
        return false;
    };
    STM_TRACKER_NAMES.iter().any(|&known| name == known)
}

const fn invalid_header(field: StmField) -> StmError {
    StmError::Refused(StmRefusal::InvalidHeader { field })
}

fn from_decimal(value: u8) -> u8 {
    let raw = ((u16::from(value / 10) << 4) + u16::from(value % 10)) & 0xff;
    u8::try_from(raw).unwrap_or(0)
}

const fn slide_of(parameter: u8) -> u8 {
    if (parameter & 0x0f) != 0 {
        parameter & 0x0f
    } else {
        parameter & 0xf0
    }
}

fn tempo_byte_of(minor: u8, tempo: u8) -> u8 {
    let byte = if minor < NIBBLE_TEMPOS {
        from_decimal(tempo)
    } else {
        tempo
    };
    if byte == 0 { DEFAULT_TEMPO_BYTE } else { byte }
}

struct Header {
    title: String,
    eof: u8,
    major: u8,
    minor: u8,
    tempo: u8,
    pattern_count: u8,
    global_volume: u8,
}

fn read_header(bytes: &[u8]) -> Result<Header, StmError> {
    let mut rdr = ByteReader::new(bytes);
    rdr.need(HEADER_BYTES, FilePart::Header)?;
    let title = rdr.text(TITLE_BYTES, FilePart::Header, Charset::Cp437)?;
    Ok(Header {
        title,
        eof: bytes.get(AT_EOF).copied().unwrap_or(0),
        major: bytes.get(AT_MAJOR).copied().unwrap_or(0),
        minor: bytes.get(AT_MINOR).copied().unwrap_or(0),
        tempo: bytes.get(AT_TEMPO).copied().unwrap_or(0),
        pattern_count: bytes.get(AT_PATTERN_COUNT).copied().unwrap_or(0),
        global_volume: bytes.get(AT_GLOBAL_VOLUME).copied().unwrap_or(0),
    })
}

struct SampleHeader {
    name: String,
    zero: u8,
    data_at: usize,
    length: u16,
    loop_start: u16,
    loop_end: u16,
    volume: u8,
    rate: u16,
}

fn read_sample_header(bytes: &[u8], index: usize) -> Result<SampleHeader, StmError> {
    let what = FilePart::Instrument(instrument_part(index));
    let offset = HEADER_BYTES + index * SAMPLE_HEADER_BYTES;
    let slice = bytes.get(offset.min(bytes.len())..).unwrap_or(&[]);
    let mut rdr = ByteReader::new(slice);
    rdr.need(SAMPLE_HEADER_BYTES, what)?;
    let name = rdr.text(SAMPLE_NAME_BYTES, what, Charset::Cp437)?;
    let zero = rdr.u8(what)?;
    rdr.skip(1, what)?;
    let data_para = rdr.u16(what)?;
    let length = rdr.u16(what)?;
    let loop_start = rdr.u16(what)?;
    let loop_end = rdr.u16(what)?;
    let volume = rdr.u8(what)?;
    rdr.skip(1, what)?;
    let rate = rdr.u16(what)?;
    Ok(SampleHeader {
        name,
        zero,
        data_at: usize::from(data_para) * PARAGRAPH,
        length,
        loop_start,
        loop_end,
        volume,
        rate,
    })
}

#[expect(
    clippy::panic,
    reason = "clamped STM volume, rate > 0, and 8-bit PCM satisfy Sample"
)]
fn instrument_of(
    bytes: &[u8],
    hdr: &SampleHeader,
    inst_part: InstrumentPart,
    warnings: &mut Vec<ParseWarning>,
) -> Instrument {
    let what = only_sample(inst_part);
    let clamped_vol = hdr.volume.min(MAX_VOLUME);
    if clamped_vol != hdr.volume {
        let Ok(volume) = OutOfRangeSampleVolume::new(hdr.volume) else {
            panic!("hdr.volume > 64 > 16");
        };
        warnings.push(ParseWarning::SampleVolumeOutOfRange { what, volume });
    }
    if hdr.rate == 0 {
        let Ok(rate) = OutOfRangeSampleRate::new(0) else {
            panic!("0 < 1024");
        };
        warnings.push(ParseWarning::SampleRateOutOfRange { what, rate });
    }
    let length = if hdr.length < LEAST_LENGTH {
        0
    } else {
        usize::from(hdr.length)
    };
    let read = length > 0 && clamped_vol > 0 && hdr.data_at > HEADER_BYTES;
    let stored = if read {
        let mut rdr = ByteReader::new(bytes.get(hdr.data_at.min(bytes.len())..).unwrap_or(&[]));
        rdr.take_up_to(length)
    } else {
        &[]
    };
    if read && stored.len() < length {
        warnings.push(ParseWarning::Truncated {
            what: FilePart::Sample(what),
        });
    }
    let data = levels_8(stored, true);

    let loops = usize::from(hdr.loop_start) < length
        && hdr.loop_end > hdr.loop_start
        && hdr.loop_end != NO_LOOP_END;
    let loop_ = if loops {
        let stated = (u32::from(hdr.loop_start), u32::from(hdr.loop_end));
        let frames = u32::try_from(data.len()).unwrap_or(u32::MAX);
        loop_cut(LoopName::Loop, stated, frames, false, what, warnings)
    } else {
        SampleLoop::None
    };

    let rate_hz = if hdr.rate == 0 {
        f64::from(MIDDLE_C_RATE)
    } else {
        f64::from(hdr.rate)
    };
    let (Ok(volume), Ok(rate)) = (
        SampleVolume::new(f64::from(clamped_vol)),
        MiddleCRate::new(rate_hz),
    ) else {
        panic!("clamped_vol <= 64 and rate_hz >= 1");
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
        panic!("validated STM sample satisfies Sample::new");
    };
    instrument_of_sample(&hdr.name, sample)
}

fn read_cell(
    reader: &mut ByteReader<'_>,
    cell: &mut [u8],
    part: FilePart,
    minor: u8,
    play_as: PlayAs,
) -> Result<bool, Truncated> {
    let first = reader.u8(part)?;
    if first == CELL_EMPTY {
        return Ok(true);
    }
    if first == CELL_CUT {
        put(cell, 0, CellField::Note, KEY_OFF_NOTE);
        return Ok(true);
    }
    let (note_byte, inst_vol, vol_cmd, param) = if first == CELL_ZERO {
        (0_u8, 0_u8, 0_u8, 0_u8)
    } else {
        (first, reader.u8(part)?, reader.u8(part)?, reader.u8(part)?)
    };
    let played = if note_byte < NO_NOTE_FROM {
        (note_byte >> 4) * 12 + (note_byte & 15) + NOTE_OF_OCTAVE_0
    } else {
        0
    };
    let in_range = played <= LAST_NOTE;
    let out_note = if note_byte == NOTE_CUT {
        KEY_OFF_NOTE
    } else if in_range {
        played
    } else {
        0
    };
    put(cell, 0, CellField::Note, out_note);
    put(cell, 0, CellField::Instrument, inst_vol >> 3);
    let volume = (inst_vol & 7) | ((vol_cmd & 0xf0) >> 1);
    if volume <= MAX_VOLUME {
        put(cell, 0, CellField::Volume, 0x10 + volume);
    }
    if let Some(letter) = letter_of_code(vol_cmd & 15) {
        let played_param = match letter {
            DecodedLetter::A if minor < NIBBLE_TEMPOS => from_decimal(param),
            DecodedLetter::D => slide_of(param),
            DecodedLetter::A
            | DecodedLetter::B
            | DecodedLetter::C
            | DecodedLetter::E
            | DecodedLetter::F
            | DecodedLetter::G
            | DecodedLetter::H
            | DecodedLetter::I
            | DecodedLetter::J => param,
        };
        if played_param != 0 || plays_at_zero(letter) || matches!(play_as, PlayAs::Openmpt) {
            put(cell, 0, CellField::Effect, cmd_of_letter(letter).as_u8());
            put(cell, 0, CellField::Parameter, played_param);
        }
    } else if param != 0 && matches!(play_as, PlayAs::Openmpt) {
        put(cell, 0, CellField::Effect, Effect::ParameterOnly.as_u8());
        put(cell, 0, CellField::Parameter, param);
    }
    Ok(in_range)
}

#[expect(
    clippy::panic,
    reason = "64 * 4 cells and non-zero tallies satisfy Pattern and PatternCellCount"
)]
fn pattern_of(
    reader: &mut ByteReader<'_>,
    what: PatternPart,
    minor: u8,
    channels: ChannelCount,
    play_as: PlayAs,
    warnings: &mut Vec<ParseWarning>,
) -> Pattern {
    let mut cells = vec![0_u8; CELLS_PER_PATTERN * CELL_BYTES];
    let mut notes_past_range = 0_u32;
    let part = FilePart::Pattern(what);
    for idx in 0..CELLS_PER_PATTERN {
        let base = idx * CELL_BYTES;
        let Some(slice) = cells.get_mut(base..base + CELL_BYTES) else {
            break;
        };
        match read_cell(reader, slice, part, minor, play_as) {
            Ok(true) => {}
            Ok(false) => notes_past_range += 1,
            Err(Truncated(_)) => {
                warnings.push(ParseWarning::Truncated { what: part });
                break;
            }
        }
    }
    warn_cells(warnings, notes_past_range, |cells| {
        ParseWarning::NoteOutOfRange { what, cells }
    });
    let Ok(rows) = PatternRows::new(PATTERN_ROWS) else {
        panic!("PATTERN_ROWS == 64");
    };
    let Ok(pattern) = Pattern::new(rows, channels, cells.into_boxed_slice()) else {
        panic!("64 * 4 * 5 satisfies Pattern::new");
    };
    pattern
}

/// # Errors
/// Returns [`StmError::NotStm`] on bad signature or size, or [`StmError::Refused`] on invalid/truncated header or tables.
#[cfg(any(test, feature = "test-api"))]
pub fn parse_stm(bytes: &[u8]) -> Result<Parsed, StmError> {
    parse_stm_with(bytes, PlayAs::Tracker)
}

#[expect(
    clippy::panic,
    reason = "validated STM header and constants satisfy Module::new"
)]
pub(crate) fn parse_stm_with(bytes: &[u8], play_as: PlayAs) -> Result<Parsed, StmError> {
    if bytes.len() > MODULE_MAX_BYTES || !is_stm(bytes) {
        return Err(StmError::NotStm);
    }
    let hdr = read_header(bytes)?;
    let known_ver = hdr.major == MAJOR_VERSION
        && matches!(hdr.minor, 0 | 10 | 20 | 21)
        && matches!(hdr.eof, 0x1a | 0x02);
    if !known_ver {
        return Err(invalid_header(StmField::Version));
    }
    if hdr.pattern_count > MOST_PATTERNS {
        return Err(invalid_header(StmField::Patterns));
    }
    if hdr.global_volume > MAX_VOLUME && hdr.global_volume != PLACEHOLDER_GLOBAL_VOLUME {
        return Err(invalid_header(StmField::GlobalVolume));
    }

    let mut sample_headers = Vec::with_capacity(SAMPLE_SLOTS);
    for idx in 0..SAMPLE_SLOTS {
        sample_headers.push(read_sample_header(bytes, idx)?);
    }
    if sample_headers
        .iter()
        .any(|sh| sh.zero != 0 && sh.zero != 46)
    {
        return Err(invalid_header(StmField::Instruments));
    }

    let mut reader = ByteReader::new(
        bytes
            .get(HEADER_BYTES + SAMPLE_SLOTS * SAMPLE_HEADER_BYTES..)
            .unwrap_or(&[]),
    );
    let slots = if hdr.minor == 0 {
        ORDER_SLOTS_2_00
    } else {
        ORDER_SLOTS
    };
    let entries = reader.take_exact(slots, FilePart::OrderTable)?;
    if entries
        .iter()
        .any(|&e| e != 99 && e != 255 && e >= MOST_PATTERNS)
    {
        return Err(invalid_header(StmField::Orders));
    }
    let Some(list) = list_with_song(entries, STM_CODES) else {
        return Err(invalid_header(StmField::Orders));
    };

    let mut warnings = Vec::new();
    let tempo_byte = tempo_byte_of(hdr.minor, hdr.tempo);
    if (tempo_byte >> 4) == 0 {
        let Ok(speed) = OutOfRangeSpeed::new(0) else {
            panic!("0 is out-of-range speed");
        };
        warnings.push(ParseWarning::SpeedOutOfRange { speed });
    }
    let gv_clamped = if hdr.minor >= STATES_GLOBAL_VOLUME {
        hdr.global_volume.min(MAX_VOLUME)
    } else {
        MAX_VOLUME
    };
    if hdr.minor >= STATES_GLOBAL_VOLUME && gv_clamped != hdr.global_volume {
        let Ok(global_volume) = OutOfRangeGlobalVolume::new(hdr.global_volume) else {
            panic!("hdr.global_volume > 64");
        };
        warnings.push(ParseWarning::GlobalVolumeOutOfRange { global_volume });
    }

    let Ok(channels) = ChannelCount::new(CHANNELS) else {
        panic!("CHANNELS == 4");
    };
    let instruments: Vec<Instrument> = sample_headers
        .iter()
        .enumerate()
        .map(|(idx, sh)| instrument_of(bytes, sh, instrument_part(idx), &mut warnings))
        .collect();
    let patterns: Vec<Pattern> = (0..hdr.pattern_count)
        .map(|idx| {
            pattern_of(
                &mut reader,
                PatternPart(idx),
                hdr.minor,
                channels,
                play_as,
                &mut warnings,
            )
        })
        .collect();
    let song = song_of(&list, &patterns);
    warn_unstored_orders(
        song.orders.as_slice(),
        |pattern| usize::from(pattern) < patterns.len(),
        &mut warnings,
    );

    let (pan_r, pan_l) = (pan_of_256(192), pan_of_256(64));
    let (Ok(default_tempo), Ok(global_volume), Ok(amplification)) = (
        Tempo::new(tempo_of_tempo_byte(tempo_byte)),
        GlobalVolume::new(gv_clamped),
        Amplification::new(1.0),
    ) else {
        panic!("tempo_of_tempo_byte in 0.91..=125.07 and gv_clamped <= 64");
    };

    let rules = match play_as {
        PlayAs::Tracker => PlaybackRules::SCREAM_TRACKER_2,
        PlayAs::Openmpt => stm_openmpt_rules(),
    };
    let Ok(module) = Module::new(ModuleParts {
        format: ModuleFormat::Stm,
        rules,
        title: hdr.title.into_boxed_str(),
        tracker: format!("Scream Tracker {}.{:02}", hdr.major, hdr.minor).into_boxed_str(),
        channels,
        channel_pans: Some(Box::new([pan_r, pan_l, pan_r, pan_l])),
        orders: song.orders,
        sequence_ends: song.sequence_ends,
        jump_targets: song.jump_targets,
        extra_orders: song.extra_orders,
        message: None,
        restart_order: 0,
        patterns: patterns.into_boxed_slice(),
        instruments: instruments.into_boxed_slice(),
        default_speed: speed_of_tempo_byte(tempo_byte),
        default_tempo,
        global_volume,
        amplification,
    }) else {
        panic!("validated STM parts satisfy Module::new");
    };
    Ok(Parsed::new(module, warnings.into_boxed_slice()))
}
