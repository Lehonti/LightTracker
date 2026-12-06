use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::formats::charset::Charset;
use crate::formats::message::field_text;
use crate::formats::openmpt::{s3m_is_openmpt_modplug, s3m_openmpt_rules};
use crate::formats::reader::{ByteReader, Truncated};
use crate::formats::shared::{
    SCREAM_TRACKER_CODES, instrument_part, list_with_song, song_of, warn_unstored_orders,
};
use crate::model::diagnostics::{
    FilePart, OutOfRangeGlobalVolume, OutOfRangeSpeed, OutOfRangeTempo, ParseWarning, PatternPart,
};
use crate::model::formats::ModuleFormat;
use crate::model::refusals::{S3mError, S3mField, S3mRefusal};
use crate::model::rule_axes::PlayAs;
use crate::model::rules::{PlaybackRules, ScreamTrackerRuleOptions};
use crate::model::song::{
    Amplification, ChannelCount, ChannelPan, GlobalVolume, MODULE_MAX_BYTES, Module, ModuleParts,
    Parsed, Tempo,
};

pub(crate) mod commands;
mod patterns;
mod samples;

use patterns::{
    CHANNEL_MUTED, CHANNEL_RIGHT, CHANNEL_SLOTS, CHANNEL_UNUSED, FIRST_OPL_TYPE, S3mPatternContext,
    ST3_20, channel_count_of, muted_channels, pattern_at,
};
use samples::{
    INSTRUMENT_TYPE_SAMPLE, PARAGRAPH, SampleDecodeOptions, decode_instruments,
    instrument_header_at,
};

/// 4-byte signature at offset `44`.
pub const S3M_SIGNATURE: &[u8; 4] = b"SCRM";
pub(crate) const S3M_SIGNATURE_AT: usize = 44;

const HEADER_BYTES: usize = 96;
const TITLE_BYTES: usize = 28;
const FILE_TYPE: u8 = 0x10;
const PAN_TABLE: u8 = 0xfc;
const PAN_SET: u8 = 0x20;
const SAMPLE_FORMAT_SIGNED: u16 = 1;
const SAMPLE_FORMAT_UNSIGNED: u16 = 2;
const MOD_RANGE_LIMITS: u16 = 0x10;
const FAST_SLIDES: u16 = 0x40;
const STEREO_BIT: u8 = 0x80;
const LAST_OPL_TYPE: u8 = 29;
const TRACKER_SCREAM_TRACKER: u16 = 0x1;
const TRACKER_IMAGO_ORPHEUS: u16 = 0x2;
const TRACKER_IMPULSE_TRACKER: u16 = 0x3;
const TRACKER_SCHISM_TRACKER: u16 = 0x4;
const TRACKER_OPENMPT: u16 = 0x5;
const TRACKER_BEROTRACKER: u16 = 0x6;
const TRACKER_CREAMTRACKER: u16 = 0x7;
const ST3_00: u16 = 0x1300;
const DEFAULT_SPEED: u8 = 6;
const DEFAULT_TEMPO: u8 = 125;
const LEAST_TEMPO: u8 = 33;
const MAX_VOLUME: u8 = 64;
const MASTER_VOLUME_OF_ONE: u32 = 48;
const LEAST_MASTER_VOLUME: u8 = 0x10;

#[must_use]
pub const fn scream_tracker_rules(options: ScreamTrackerRuleOptions) -> PlaybackRules {
    PlaybackRules::scream_tracker(options)
}

struct Header {
    title: [u8; TITLE_BYTES],
    file_type: u8,
    order_count: u16,
    instrument_count: u16,
    pattern_count: u16,
    flags: u16,
    tracker: u16,
    sample_format: u16,
    global_volume: u8,
    speed: u8,
    tempo: u8,
    master_volume: u8,
    ultra_click: u8,
    has_pan_table: bool,
    is_sound_club: bool,
    special: u16,
    channels: [u8; CHANNEL_SLOTS],
}

struct Tables {
    orders: Vec<u8>,
    instruments: Vec<u16>,
    patterns: Vec<u16>,
    pans: Option<[u8; CHANNEL_SLOTS]>,
}

struct Writer {
    name: String,
    charset: Charset,
    is_mod_plug: bool,
    plays_as_scream_tracker: bool,
    is_scream_tracker_3: bool,
}

fn read_header(bytes: &[u8]) -> Result<Header, Truncated> {
    let what = FilePart::Header;
    let mut reader = ByteReader::new(bytes);
    reader.need(HEADER_BYTES, what)?;
    let at =
        |offset: usize| -> ByteReader<'_> { ByteReader::new(bytes.get(offset..).unwrap_or(&[])) };
    let mut channels = [CHANNEL_UNUSED; CHANNEL_SLOTS];
    if let Some(src) = bytes.get(64..64 + CHANNEL_SLOTS) {
        channels.copy_from_slice(src);
    }
    Ok(Header {
        title: reader
            .take_exact(TITLE_BYTES, what)?
            .try_into()
            .map_err(|_| Truncated(what))?,
        file_type: at(29).u8(what)?,
        order_count: at(32).u16(what)?,
        instrument_count: at(34).u16(what)?,
        pattern_count: at(36).u16(what)?,
        flags: at(38).u16(what)?,
        tracker: at(40).u16(what)?,
        sample_format: at(42).u16(what)?,
        global_volume: at(48).u8(what)?,
        speed: at(49).u8(what)?,
        tempo: at(50).u8(what)?,
        master_volume: at(51).u8(what)?,
        ultra_click: at(52).u8(what)?,
        has_pan_table: at(53).u8(what)? == PAN_TABLE,
        is_sound_club: at(54).text(8, what, Charset::Cp437)? == "SCLUB2.0",
        special: at(62).u16(what)?,
        channels,
    })
}

fn read_tables(bytes: &[u8], header: &Header) -> Result<Tables, Truncated> {
    let what = FilePart::Header;
    let mut reader = ByteReader::new(bytes.get(HEADER_BYTES..).unwrap_or(&[]));
    let order_len = usize::from(header.order_count);
    let orders = reader.take_exact(order_len, FilePart::OrderTable)?.to_vec();

    let inst_len = usize::from(header.instrument_count);
    reader.need(inst_len.saturating_mul(2), what)?;
    let mut instruments = Vec::with_capacity(inst_len);
    for _ in 0..inst_len {
        instruments.push(reader.u16(what)?);
    }

    let pat_len = usize::from(header.pattern_count);
    reader.need(pat_len.saturating_mul(2), what)?;
    let mut patterns = Vec::with_capacity(pat_len);
    for _ in 0..pat_len {
        patterns.push(reader.u16(what)?);
    }

    let pans = if header.has_pan_table {
        let slice = reader.take_exact(CHANNEL_SLOTS, what)?;
        let arr: [u8; CHANNEL_SLOTS] = slice.try_into().map_err(|_| Truncated(what))?;
        Some(arr)
    } else {
        None
    };

    Ok(Tables {
        orders,
        instruments,
        patterns,
        pans,
    })
}

fn tracker_name(family: u16, dotted: &str, is_mod_plug: bool) -> String {
    if is_mod_plug {
        return String::from("ModPlug Tracker");
    }
    match family {
        TRACKER_SCREAM_TRACKER => format!("Scream Tracker {dotted}"),
        TRACKER_IMAGO_ORPHEUS => format!("Imago Orpheus {dotted}"),
        TRACKER_IMPULSE_TRACKER => format!("Impulse Tracker {dotted}"),
        TRACKER_SCHISM_TRACKER => String::from("Schism Tracker"),
        TRACKER_OPENMPT => format!("OpenMPT {dotted}"),
        TRACKER_BEROTRACKER => String::from("BeRoTracker"),
        TRACKER_CREAMTRACKER => format!("CreamTracker {dotted}"),
        _ => String::new(),
    }
}

fn writer_of(header: &Header, tables: &Tables, samples_in_use: &[u16], play_as: PlayAs) -> Writer {
    let family = header.tracker >> 12;
    let version = header.tracker & 0x0fff;
    let dotted = format!("{}.{:02x}", version >> 8, version & 0xff);
    let first_pat = tables.patterns.first().copied().unwrap_or(0);
    let first_inst = tables.instruments.first().copied().unwrap_or(0);
    let offsets_are_canonical =
        first_pat > first_inst && !tables.patterns.is_empty() && !tables.instruments.is_empty();

    let is_mod_plug = match play_as {
        PlayAs::Tracker => {
            header.tracker == ST3_20
                && header.special == 0
                && (header.order_count & 15) == 0
                && header.ultra_click == 0
                && (header.flags & !(MOD_RANGE_LIMITS | FAST_SLIDES)) == 0
                && header.has_pan_table
                && offsets_are_canonical
        }
        PlayAs::Openmpt => s3m_is_openmpt_modplug(
            header.tracker,
            header.special,
            header.order_count,
            header.ultra_click,
            header.flags,
        ),
    };

    let is_disguised = header.tracker == ST3_20
        && header.special == 0
        && header.ultra_click == 0
        && !header.has_pan_table
        && (header.flags == 0 || header.flags == 8);

    let gus_addresses = samples_in_use.iter().fold(0_u16, |all, &addr| all | addr);
    let claims_st3 =
        family == TRACKER_SCREAM_TRACKER && !is_mod_plug && !is_disguised && !header.is_sound_club;
    let is_scream_tracker_3 =
        claims_st3 && (gus_addresses != 0 || header.tracker == ST3_00 || samples_in_use.is_empty());
    let plays_as_scream_tracker = !is_mod_plug
        && family != TRACKER_IMAGO_ORPHEUS
        && family != TRACKER_IMPULSE_TRACKER
        && family != TRACKER_SCHISM_TRACKER;

    Writer {
        name: tracker_name(family, &dotted, is_mod_plug),
        charset: if is_mod_plug || family == TRACKER_OPENMPT {
            Charset::Windows1252
        } else {
            Charset::Cp437
        },
        is_mod_plug,
        plays_as_scream_tracker,
        is_scream_tracker_3,
    }
}

#[expect(
    clippy::panic,
    reason = "computed pan bytes lie in 0..=255 (15 * 17 == 255), satisfying ChannelPan"
)]
fn pans_of(
    header: &Header,
    table: Option<&[u8; CHANNEL_SLOTS]>,
    channels: ChannelCount,
    stereo: bool,
    is_scream_tracker_3: bool,
) -> Box<[ChannelPan]> {
    let count = usize::from(channels.get());
    let mut pans = Vec::with_capacity(count);
    for channel in 0..count {
        let setting = header
            .channels
            .get(channel)
            .copied()
            .unwrap_or(CHANNEL_UNUSED);
        let chan_type = setting & !CHANNEL_MUTED;
        let is_opl = (FIRST_OPL_TYPE..=LAST_OPL_TYPE).contains(&chan_type);
        let entry = table.and_then(|t| t.get(channel).copied()).unwrap_or(0);
        let raw_pan: u8 = if (entry & PAN_SET) != 0 && !(is_scream_tracker_3 && is_opl) {
            (entry & 15) * 17
        } else if setting == CHANNEL_UNUSED || !stereo || is_opl {
            128
        } else if (chan_type & CHANNEL_RIGHT) != 0 {
            12 * 17
        } else {
            3 * 17
        };
        let Ok(pan) = ChannelPan::new(f64::from(raw_pan)) else {
            panic!("raw_pan in 0..=255 satisfies ChannelPan");
        };
        pans.push(pan);
    }
    pans.into_boxed_slice()
}

#[expect(
    clippy::panic,
    reason = "is_repaired holds only when speed == 0 or 255, both satisfying OutOfRangeSpeed, and repaired speed is in 1..=255"
)]
fn speed_of(header: &Header, writer: &Writer, warnings: &mut Vec<ParseWarning>) -> NonZeroU8 {
    let is_repaired = header.speed == 0 || (header.speed == 0xff && writer.is_scream_tracker_3);
    if is_repaired {
        let Ok(speed_warn) = OutOfRangeSpeed::new(u16::from(header.speed)) else {
            panic!("speed 0 or 255 satisfies OutOfRangeSpeed");
        };
        warnings.push(ParseWarning::SpeedOutOfRange { speed: speed_warn });
    }
    let chosen = if is_repaired {
        DEFAULT_SPEED
    } else {
        header.speed
    };
    let Some(speed_nz) = NonZeroU8::new(chosen) else {
        panic!("chosen speed is non-zero");
    };
    speed_nz
}

#[expect(
    clippy::panic,
    reason = "when header.tempo < 33 and tempo != header.tempo, header.tempo <= 32 satisfies OutOfRangeTempo, and repaired tempo is in 32..=255"
)]
fn tempo_of(header: &Header, writer: &Writer, warnings: &mut Vec<ParseWarning>) -> Tempo {
    let chosen = if header.tempo >= LEAST_TEMPO {
        header.tempo
    } else {
        let repaired = if writer.is_scream_tracker_3 {
            DEFAULT_TEMPO
        } else {
            LEAST_TEMPO - 1
        };
        if repaired != header.tempo {
            let Ok(tempo_warn) = OutOfRangeTempo::new(u16::from(header.tempo)) else {
                panic!("header.tempo < 33 satisfies OutOfRangeTempo");
            };
            warnings.push(ParseWarning::TempoOutOfRange { tempo: tempo_warn });
        }
        repaired
    };
    let Ok(tempo) = Tempo::new(f64::from(chosen)) else {
        panic!("chosen tempo in 32..=255 satisfies Tempo");
    };
    tempo
}

#[expect(
    clippy::panic,
    reason = "repaired != header.global_volume iff global_volume == 0 or > 64, matching OutOfRangeGlobalVolume, and repaired <= 64"
)]
fn global_volume_of(header: &Header, warnings: &mut Vec<ParseWarning>) -> GlobalVolume {
    let repaired = if header.global_volume == 0 && header.tracker < ST3_20 {
        MAX_VOLUME
    } else {
        header.global_volume.min(MAX_VOLUME)
    };
    if repaired != header.global_volume {
        let Ok(gv_warn) = OutOfRangeGlobalVolume::new(header.global_volume) else {
            panic!("0 or > 64 satisfies OutOfRangeGlobalVolume");
        };
        warnings.push(ParseWarning::GlobalVolumeOutOfRange {
            global_volume: gv_warn,
        });
    }
    let Ok(gv) = GlobalVolume::new(repaired) else {
        panic!("repaired <= 64 satisfies GlobalVolume");
    };
    gv
}

#[expect(
    clippy::panic,
    reason = "stated >= 16 so mixed >= 12 > 0, satisfying Amplification::new(mixed / 48.0)"
)]
fn amplification_of(header: &Header, stereo: bool, uses_gus: bool) -> Amplification {
    let master = header.master_volume;
    let stated: u32 = if header.sample_format == SAMPLE_FORMAT_SIGNED && master < 8 {
        ((u32::from(master) + 1) * 0x10).min(0x7f)
    } else if master == 2 || master == (2 | 0x10) {
        0x20
    } else if (master & !STEREO_BIT) == 0 {
        MASTER_VOLUME_OF_ONE
    } else {
        u32::from((master & !STEREO_BIT).max(LEAST_MASTER_VOLUME))
    };
    let mixed: u32 = if uses_gus {
        MASTER_VOLUME_OF_ONE
    } else if stereo {
        stated
    } else {
        (stated * 8 + 5) / 11
    };
    let Ok(amp) = Amplification::new(f64::from(mixed) / f64::from(MASTER_VOLUME_OF_ONE)) else {
        panic!("mixed >= 12 gives positive finite amplification");
    };
    amp
}

/// # Errors
/// Returns [`S3mError::NotS3m`] or [`S3mError::Refused`].
#[cfg(any(test, feature = "test-api"))]
pub fn parse_s3m(bytes: &[u8]) -> Result<Parsed, S3mError> {
    parse_s3m_with(bytes, PlayAs::Tracker)
}

#[expect(
    clippy::panic,
    reason = "instrument count <= 255, pattern slice <= 256, and order indices <= 65_534 satisfy all model invariants"
)]
pub(crate) fn parse_s3m_with(bytes: &[u8], play_as: PlayAs) -> Result<Parsed, S3mError> {
    if bytes.len() > MODULE_MAX_BYTES
        || bytes.get(S3M_SIGNATURE_AT..S3M_SIGNATURE_AT + S3M_SIGNATURE.len())
            != Some(S3M_SIGNATURE.as_slice())
    {
        return Err(S3mError::NotS3m);
    }

    let header = read_header(bytes)?;
    if header.file_type != FILE_TYPE {
        return Err(S3mError::Refused(S3mRefusal::InvalidHeader {
            field: S3mField::FileType,
        }));
    }
    if !matches!(
        header.sample_format,
        SAMPLE_FORMAT_SIGNED | SAMPLE_FORMAT_UNSIGNED
    ) {
        return Err(S3mError::Refused(S3mRefusal::InvalidHeader {
            field: S3mField::SampleFormat,
        }));
    }
    if header.instrument_count > 0xff {
        return Err(S3mError::Refused(S3mRefusal::InvalidHeader {
            field: S3mField::Instruments,
        }));
    }

    let tables = read_tables(bytes, &header)?;
    let Some(list) = list_with_song(&tables.orders, SCREAM_TRACKER_CODES) else {
        return Err(S3mError::Refused(S3mRefusal::InvalidHeader {
            field: S3mField::Orders,
        }));
    };

    let mut warnings = Vec::new();
    let mut inst_headers = Vec::with_capacity(tables.instruments.len());
    let mut in_use = Vec::new();
    for (idx, &pointer) in tables.instruments.iter().enumerate() {
        let inst_part = instrument_part(idx);
        let parsed_hdr = instrument_header_at(bytes, usize::from(pointer) * PARAGRAPH, inst_part);
        if let Some(ref hdr) = parsed_hdr
            && hdr.type_ == INSTRUMENT_TYPE_SAMPLE
            && hdr.length > 0
        {
            in_use.push(hdr.gus);
        }
        inst_headers.push((inst_part, parsed_hdr));
    }

    let writer = writer_of(&header, &tables, &in_use, play_as);
    let channels = channel_count_of(&header.channels);
    let muted = muted_channels(&header.channels, channels, writer.plays_as_scream_tracker);
    let uses_gus =
        writer.is_scream_tracker_3 && in_use.iter().fold(0_u16, |all, &addr| all | addr) > 1;
    let stereo = (header.master_volume & STEREO_BIT) != 0
        || (header.tracker >> 12) == TRACKER_OPENMPT
        || (matches!(play_as, PlayAs::Openmpt) && writer.is_mod_plug);
    let signed = header.sample_format == SAMPLE_FORMAT_SIGNED;

    let default_speed = speed_of(&header, &writer, &mut warnings);
    let default_tempo = tempo_of(&header, &writer, &mut warnings);
    let global_volume = global_volume_of(&header, &mut warnings);

    let sample_opts = SampleDecodeOptions {
        signed,
        is_scream_tracker_3: writer.is_scream_tracker_3,
        charset: writer.charset,
    };
    let instruments = decode_instruments(bytes, &inst_headers, sample_opts, &mut warnings);

    let pat_slice = tables
        .patterns
        .get(..tables.patterns.len().min(0x100))
        .unwrap_or(&[]);
    let mut patterns = Vec::with_capacity(pat_slice.len());
    for (index, &pointer) in pat_slice.iter().enumerate() {
        let Ok(pat_u8) = u8::try_from(index) else {
            panic!("pat_slice.len() <= 256 fits in u8");
        };
        let ctx = S3mPatternContext {
            what: PatternPart(pat_u8),
            channels,
            muted: &muted,
            is_scream_tracker_3: writer.is_scream_tracker_3,
            tracker: header.tracker,
            channel_settings: &header.channels,
            uses_gus,
            drop_sd0: matches!(play_as, PlayAs::Openmpt),
        };
        patterns.push(pattern_at(
            bytes,
            usize::from(pointer) * PARAGRAPH,
            &ctx,
            &mut warnings,
        ));
    }

    let song = song_of(&list, &patterns);
    warn_unstored_orders(
        song.orders.as_slice(),
        |pattern| usize::from(pattern) < patterns.len(),
        &mut warnings,
    );

    let rules = match play_as {
        PlayAs::Tracker => scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: (header.flags & MOD_RANGE_LIMITS) != 0,
            fast_slides: (header.flags & FAST_SLIDES) != 0 || header.tracker == ST3_00,
            shared_memory: writer.plays_as_scream_tracker,
            swaps_sample: (writer.is_scream_tracker_3 && !uses_gus)
                || (header.tracker >> 12) == TRACKER_IMPULSE_TRACKER,
        }),
        PlayAs::Openmpt => s3m_openmpt_rules(
            header.tracker,
            header.flags,
            writer.is_mod_plug,
            writer.is_scream_tracker_3,
            uses_gus,
        ),
    };

    let channel_pans = Some(pans_of(
        &header,
        tables.pans.as_ref(),
        channels,
        stereo,
        writer.is_scream_tracker_3,
    ));
    let amplification = amplification_of(&header, stereo, uses_gus);
    let Ok(module) = Module::new(ModuleParts {
        format: ModuleFormat::S3m,
        rules,
        title: field_text(&header.title, writer.charset).into_boxed_str(),
        tracker: writer.name.into_boxed_str(),
        channels,
        channel_pans,
        orders: song.orders,
        sequence_ends: song.sequence_ends,
        jump_targets: song.jump_targets,
        extra_orders: song.extra_orders,
        message: None,
        restart_order: 0,
        patterns: patterns.into_boxed_slice(),
        instruments: instruments.into_boxed_slice(),
        default_speed,
        default_tempo,
        global_volume,
        amplification,
    }) else {
        panic!("validated S3M parts satisfy Module::new");
    };

    Ok(Parsed::new(module, warnings.into_boxed_slice()))
}
