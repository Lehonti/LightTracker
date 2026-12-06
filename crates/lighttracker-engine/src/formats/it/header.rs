use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::formats::charset::Charset;
use crate::formats::it::ranges::ranged;
use crate::formats::message::{decode_text_lines, line_of};
use crate::formats::openmpt::it_header_tempo;
use crate::formats::reader::{ByteReader, Truncated};
#[cfg(test)]
use crate::model::diagnostics::OutOfRangeTempo;
use crate::model::diagnostics::{FilePart, OutOfRangeSpeed, ParseWarning};
use crate::model::impulse::ImpulseField;
use crate::model::refusals::{ItError, ItField, ItRefusal};
use crate::model::rule_axes::PlayAs;

pub(crate) const IT_SIGNATURE: &[u8; 4] = b"IMPM";

#[must_use]
pub(crate) fn is_it(bytes: &[u8]) -> bool {
    bytes.starts_with(IT_SIGNATURE)
}

pub(super) const HEADER_BYTES: usize = 192;
pub(super) const CHANNEL_SLOTS: usize = 64;
pub(super) const FLAG_STEREO: u16 = 0x0001;
pub(super) const FLAG_INSTRUMENTS: u16 = 0x0004;
pub(super) const FLAG_LINEAR_SLIDES: u16 = 0x0008;
pub(super) const FLAG_OLD_EFFECTS: u16 = 0x0010;
pub(super) const FLAG_COMPATIBLE_GXX: u16 = 0x0020;

const TITLE_BYTES: usize = 26;
const MOST_INSTRUMENTS: u16 = 255;
const MOST_SAMPLES: u16 = 3999;
const DEFAULT_SPEED: u8 = 6;
pub(super) const SPECIAL_MESSAGE: u16 = 0x0001;
const OPENMPT_MARK: u16 = 0x0888;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ItHeader {
    pub(super) title: String,
    pub(super) charset: Charset,
    pub(super) created_with: u16,
    // Cmwt < 0x200 uses the old instrument format.
    pub(super) compatible_with: u16,
    pub(super) flags: u16,
    pub(super) global_volume: u8,
    pub(super) mix_volume: u8,
    pub(super) speed: u8,
    pub(super) tempo: u8,
    pub(super) separation: u8,
    // 0..=64 pan, 100 surround, bit 7 disabled, 0xFF untouched (libopenmpt).
    pub(super) channel_pans: [u8; CHANNEL_SLOTS],
    pub(super) channel_volumes: [u8; CHANNEL_SLOTS],
    pub(super) orders: Vec<u8>,
    pub(super) instruments: Vec<u32>,
    pub(super) samples: Vec<u32>,
    pub(super) patterns: Vec<u32>,
    pub(super) message: Option<Box<[Box<str>]>>,
    pub(super) tracker: String,
    // Bit 0: message, bit 1: edit history, bit 3: MIDI configuration.
    pub(super) special: u16,
    pub(super) message_offset: u32,
    pub(super) reserved: u32,
    pub(super) pitch_wheel_depth: u8,
    pub(super) highlights: [u8; 2],
    pub(super) play_as: PlayAs,
}

#[cfg(test)]
impl ItHeader {
    pub(super) fn for_tests() -> Self {
        Self {
            title: String::new(),
            charset: Charset::Cp437,
            created_with: 0x0214,
            compatible_with: 0x0214,
            flags: FLAG_STEREO | FLAG_LINEAR_SLIDES,
            global_volume: 128,
            mix_volume: 48,
            speed: 6,
            tempo: 125,
            separation: 128,
            channel_pans: [32; CHANNEL_SLOTS],
            channel_volumes: [64; CHANNEL_SLOTS],
            orders: alloc::vec![0],
            instruments: Vec::new(),
            samples: Vec::new(),
            patterns: Vec::new(),
            message: None,
            tracker: String::new(),
            special: 0,
            message_offset: 0,
            reserved: 0,
            pitch_wheel_depth: 0,
            highlights: [0; 2],
            play_as: PlayAs::Tracker,
        }
    }
}

struct Fixed {
    title: [u8; TITLE_BYTES],
    orders: u16,
    instruments: u16,
    samples: u16,
    patterns: u16,
    created_with: u16,
    compatible_with: u16,
    flags: u16,
    special: u16,
    global_volume: u8,
    mix_volume: u8,
    speed: u8,
    tempo: u8,
    separation: u8,
    message_length: u16,
    message_offset: u32,
    reserved: u32,
    pitch_wheel_depth: u8,
    highlights: [u8; 2],
    channel_pans: [u8; CHANNEL_SLOTS],
    channel_volumes: [u8; CHANNEL_SLOTS],
}

fn read_fixed(reader: &mut ByteReader<'_>) -> Result<Fixed, Truncated> {
    let what = FilePart::Header;
    reader.need(HEADER_BYTES, what)?;
    reader.skip(IT_SIGNATURE.len(), what)?;
    let title: [u8; TITLE_BYTES] = reader
        .take_exact(TITLE_BYTES, what)?
        .try_into()
        .map_err(|_| Truncated(what))?;
    let highlights = [reader.u8(what)?, reader.u8(what)?];
    let orders = reader.u16(what)?;
    let instruments = reader.u16(what)?;
    let samples = reader.u16(what)?;
    let patterns = reader.u16(what)?;
    let created_with = reader.u16(what)?;
    let compatible_with = reader.u16(what)?;
    let flags = reader.u16(what)?;
    let special = reader.u16(what)?;
    let global_volume = reader.u8(what)?;
    let mix_volume = reader.u8(what)?;
    let speed = reader.u8(what)?;
    let tempo = reader.u8(what)?;
    let separation = reader.u8(what)?;
    let pitch_wheel_depth = reader.u8(what)?;
    let message_length = reader.u16(what)?;
    let message_offset = reader.u32(what)?;
    let reserved = reader.u32(what)?;
    let mut slots = || {
        reader
            .take_exact(CHANNEL_SLOTS, what)
            .map(|table| table.try_into().unwrap_or([0; CHANNEL_SLOTS]))
    };
    let channel_pans = slots()?;
    let channel_volumes = slots()?;
    Ok(Fixed {
        title,
        orders,
        instruments,
        samples,
        patterns,
        created_with,
        compatible_with,
        flags,
        special,
        global_volume,
        mix_volume,
        speed,
        tempo,
        separation,
        message_length,
        message_offset,
        reserved,
        pitch_wheel_depth,
        highlights,
        channel_pans,
        channel_volumes,
    })
}

fn pointers(reader: &mut ByteReader<'_>, count: u16) -> Result<Vec<u32>, Truncated> {
    (0..count).map(|_| reader.u32(FilePart::Header)).collect()
}

fn message_of(bytes: &[u8], fixed: &Fixed, charset: Charset) -> Option<Box<[Box<str>]>> {
    if fixed.special & SPECIAL_MESSAGE == 0 || fixed.message_length == 0 {
        return None;
    }
    let start = usize::try_from(fixed.message_offset).ok()?;
    let mut reader = ByteReader::new(bytes);
    reader.skip_to(start, FilePart::Header).ok()?;
    decode_text_lines(
        reader.take_up_to(usize::from(fixed.message_length)),
        charset,
    )
}

const fn is_mod_plug(created_with: u16, compatible_with: u16, reserved: u32) -> bool {
    reserved == 0
        && matches!(
            (created_with, compatible_with),
            (0x0214, 0x0202) | (0x0217, 0x0200)
        )
}

const fn is_open_mpt(created_with: u16, compatible_with: u16) -> bool {
    created_with == OPENMPT_MARK || compatible_with == OPENMPT_MARK || created_with >> 12 == 5
}

const fn charset_of(created_with: u16, compatible_with: u16, reserved: u32) -> Charset {
    if is_mod_plug(created_with, compatible_with, reserved)
        || is_open_mpt(created_with, compatible_with)
    {
        Charset::Windows1252
    } else {
        Charset::Cp437
    }
}

// Mirrors libopenmpt writer detection from Cwt/v, Cmwt, and reserved.
fn tracker_of(created_with: u16, compatible_with: u16, reserved: u32) -> String {
    if is_mod_plug(created_with, compatible_with, reserved) {
        return String::from("ModPlug Tracker");
    }
    if created_with == OPENMPT_MARK || compatible_with == OPENMPT_MARK {
        return String::from("OpenMPT");
    }
    match created_with >> 12 {
        0 if compatible_with > 0x0214 => String::from("Impulse Tracker 2.15"),
        0 if (0x0215..=0x0217).contains(&created_with) => {
            format!("Impulse Tracker 2.14p{}", created_with - 0x0214)
        }
        0 => format!(
            "Impulse Tracker {:x}.{:02x}",
            (created_with >> 8) & 0x0f,
            created_with & 0xff
        ),
        1 => String::from("Schism Tracker"),
        5 => String::from("OpenMPT"),
        _ => String::new(),
    }
}

#[cfg(test)]
fn read_header(bytes: &[u8], warnings: &mut Vec<ParseWarning>) -> Result<ItHeader, ItError> {
    read_header_with(bytes, PlayAs::Tracker, warnings)
}

pub(super) fn read_header_with(
    bytes: &[u8],
    play_as: PlayAs,
    warnings: &mut Vec<ParseWarning>,
) -> Result<ItHeader, ItError> {
    if !is_it(bytes) {
        return Err(ItError::NotIt);
    }
    let mut reader = ByteReader::new(bytes);
    let fixed = read_fixed(&mut reader)?;
    for (count, most, field) in [
        (fixed.instruments, MOST_INSTRUMENTS, ItField::Instruments),
        (fixed.samples, MOST_SAMPLES, ItField::Samples),
    ] {
        if count > most {
            return Err(ItError::Refused(ItRefusal::InvalidHeader { field }));
        }
    }
    let orders = reader
        .take_exact(usize::from(fixed.orders), FilePart::OrderTable)?
        .to_vec();
    let instruments = pointers(&mut reader, fixed.instruments)?;
    let samples = pointers(&mut reader, fixed.samples)?;
    let patterns = pointers(&mut reader, fixed.patterns)?;
    let charset = charset_of(fixed.created_with, fixed.compatible_with, fixed.reserved);
    let message = message_of(bytes, &fixed, charset);
    let what = FilePart::Header;
    let global_volume = ranged(
        ImpulseField::SongGlobalVolume,
        fixed.global_volume,
        what,
        warnings,
    );
    let mix_volume = ranged(ImpulseField::MixVolume, fixed.mix_volume, what, warnings);
    let speed = if fixed.speed == 0 {
        warnings.extend(
            OutOfRangeSpeed::new(0)
                .ok()
                .map(|speed| ParseWarning::SpeedOutOfRange { speed }),
        );
        DEFAULT_SPEED
    } else {
        fixed.speed
    };
    let tempo = it_header_tempo(fixed.tempo, play_as, warnings);
    let separation = ranged(ImpulseField::Separation, fixed.separation, what, warnings);
    Ok(ItHeader {
        tracker: tracker_of(fixed.created_with, fixed.compatible_with, fixed.reserved),
        title: String::from(line_of(&fixed.title, charset).as_ref()),
        charset,
        created_with: fixed.created_with,
        compatible_with: fixed.compatible_with,
        flags: fixed.flags,
        global_volume,
        mix_volume,
        speed,
        tempo,
        separation,
        channel_pans: fixed.channel_pans,
        channel_volumes: fixed.channel_volumes,
        orders,
        instruments,
        samples,
        patterns,
        message,
        special: fixed.special,
        message_offset: fixed.message_offset,
        reserved: fixed.reserved,
        pitch_wheel_depth: fixed.pitch_wheel_depth,
        highlights: fixed.highlights,
        play_as,
    })
}

#[cfg(test)]
mod tests {
    use alloc::string::ToString;
    use alloc::vec;

    use super::*;
    use crate::model::diagnostics::OutOfRangeImpulseValue;

    fn header_of(orders: u16, instruments: u16, samples: u16, patterns: u16) -> Vec<u8> {
        let mut bytes = vec![0_u8; HEADER_BYTES];
        let mut put = |offset: usize, value: &[u8]| {
            for (slot, &byte) in bytes.iter_mut().skip(offset).zip(value) {
                *slot = byte;
            }
        };
        put(0, b"IMPM");
        put(4, b"\0Pulse");
        put(0x20, &orders.to_le_bytes());
        put(0x22, &instruments.to_le_bytes());
        put(0x24, &samples.to_le_bytes());
        put(0x26, &patterns.to_le_bytes());
        put(0x28, &0x0214_u16.to_le_bytes());
        put(0x2a, &0x0214_u16.to_le_bytes());
        put(0x2c, &(FLAG_STEREO | FLAG_LINEAR_SLIDES).to_le_bytes());
        put(0x30, &[128, 48, 6, 125, 128]);
        put(0x40, &[32; CHANNEL_SLOTS]);
        put(0x80, &[64; CHANNEL_SLOTS]);
        let tables = usize::from(orders)
            + 4 * (usize::from(instruments) + usize::from(samples) + usize::from(patterns));
        bytes.resize(HEADER_BYTES + tables, 0);
        bytes
    }

    fn set(bytes: &mut [u8], offset: usize, value: &[u8]) {
        for (slot, &byte) in bytes.iter_mut().skip(offset).zip(value) {
            *slot = byte;
        }
    }

    #[test]
    fn a_header_reads_its_fields_tables_and_bounds() -> Result<(), String> {
        let mut bytes = header_of(3, 1, 2, 1);
        set(&mut bytes, HEADER_BYTES, &[0, 254, 255]);
        set(&mut bytes, HEADER_BYTES + 3, &0x1000_u32.to_le_bytes());
        set(&mut bytes, HEADER_BYTES + 7, &0x2000_u32.to_le_bytes());
        set(&mut bytes, HEADER_BYTES + 11, &0x3000_u32.to_le_bytes());
        set(&mut bytes, HEADER_BYTES + 15, &0x4000_u32.to_le_bytes());
        set(&mut bytes, 0x40, &[0, 64, 100, 0x80 | 16]);
        let mut quiet = Vec::new();
        let header = read_header(&bytes, &mut quiet).map_err(|err| format!("{err:?}"))?;
        assert_eq!(quiet, []);
        assert_eq!(header.title, " Pulse");
        assert_eq!(header.orders, [0, 254, 255]);
        assert_eq!(
            (header.instruments, header.samples, header.patterns),
            (vec![0x1000], vec![0x2000, 0x3000], vec![0x4000])
        );
        assert_eq!(header.flags, FLAG_STEREO | FLAG_LINEAR_SLIDES);
        assert_eq!(
            (
                header.global_volume,
                header.mix_volume,
                header.speed,
                header.tempo
            ),
            (128, 48, 6, 125)
        );
        assert_eq!(
            header.channel_pans.get(..5),
            Some(&[0, 64, 100, 0x90, 32][..])
        );
        assert_eq!(header.channel_volumes, [64; CHANNEL_SLOTS]);
        assert_eq!(header.tracker, "Impulse Tracker 2.14");
        assert_eq!(header.message, None);

        set(&mut bytes, 0x30, &[200, 255, 0, 20, 200]);
        let mut warnings = Vec::new();
        let clamped = read_header(&bytes, &mut warnings).map_err(|err| format!("{err:?}"))?;
        assert_eq!(
            (
                clamped.global_volume,
                clamped.mix_volume,
                clamped.speed,
                clamped.tempo,
                clamped.separation
            ),
            (128, 128, 6, 20, 128),
            "a tempo below the 31 Impulse Tracker's editor sets plays as the file states it"
        );
        let past = |field, stated| {
            OutOfRangeImpulseValue::new(field, stated).map(|value| {
                ParseWarning::ImpulseValueOutOfRange {
                    what: FilePart::Header,
                    value,
                }
            })
        };
        assert_eq!(
            warnings,
            [
                past(ImpulseField::SongGlobalVolume, 200).map_err(|err| format!("{err:?}"))?,
                past(ImpulseField::MixVolume, 255).map_err(|err| format!("{err:?}"))?,
                ParseWarning::SpeedOutOfRange {
                    speed: OutOfRangeSpeed::new(0).map_err(|err| format!("{err:?}"))?
                },
                past(ImpulseField::Separation, 200).map_err(|err| format!("{err:?}"))?,
            ]
        );
        Ok(())
    }

    #[test]
    fn a_tempo_of_0_plays_at_impulse_trackers_default_with_a_warning() -> Result<(), String> {
        let mut bytes = header_of(1, 0, 0, 0);
        for (stated, played) in [(1, 1), (30, 30), (31, 31), (255, 255)] {
            set(&mut bytes, 0x33, &[stated]);
            let mut warnings = Vec::new();
            let header = read_header(&bytes, &mut warnings).map_err(|err| format!("{err:?}"))?;
            assert_eq!((header.tempo, warnings), (played, Vec::new()), "{stated}");
        }
        set(&mut bytes, 0x32, &[0, 0]);
        let mut warnings = Vec::new();
        let header = read_header(&bytes, &mut warnings).map_err(|err| format!("{err:?}"))?;
        assert_eq!((header.speed, header.tempo), (6, 125));
        assert_eq!(
            warnings,
            [
                ParseWarning::SpeedOutOfRange {
                    speed: OutOfRangeSpeed::new(0).map_err(|err| format!("{err:?}"))?
                },
                ParseWarning::TempoOutOfRange {
                    tempo: OutOfRangeTempo::new(0).map_err(|err| format!("{err:?}"))?
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn a_header_is_refused_past_impulse_trackers_counts_or_the_files_end() {
        assert_eq!(read_header(b"IMPN", &mut Vec::new()), Err(ItError::NotIt));
        assert_eq!(
            read_header(b"IMPM", &mut Vec::new()),
            Err(ItError::Refused(ItRefusal::Truncated {
                what: FilePart::Header
            }))
        );
        assert!(read_header(&header_of(1, 255, 3999, 0), &mut Vec::new()).is_ok());
        for (bytes, field) in [
            (header_of(1, 256, 0, 0), ItField::Instruments),
            (header_of(1, 0, 4000, 0), ItField::Samples),
        ] {
            assert_eq!(
                read_header(&bytes, &mut Vec::new()),
                Err(ItError::Refused(ItRefusal::InvalidHeader { field }))
            );
        }
        let mut short = header_of(4, 0, 0, 1);
        short.truncate(HEADER_BYTES + 3);
        assert_eq!(
            read_header(&short, &mut Vec::new()),
            Err(ItError::Refused(ItRefusal::Truncated {
                what: FilePart::OrderTable
            }))
        );
        let mut no_pointers = header_of(4, 0, 0, 1);
        no_pointers.truncate(HEADER_BYTES + 6);
        assert_eq!(
            read_header(&no_pointers, &mut Vec::new()),
            Err(ItError::Refused(ItRefusal::Truncated {
                what: FilePart::Header
            }))
        );
    }

    #[test]
    fn the_message_reads_its_lines_with_nuls_as_spaces_to_the_files_end() -> Result<(), String> {
        let with_message = |text: &[u8], length: u16, special: u16| -> Result<ItHeader, String> {
            let mut bytes = header_of(1, 0, 0, 0);
            let offset = u32::try_from(bytes.len()).map_err(|err| err.to_string())?;
            bytes.extend_from_slice(text);
            set(&mut bytes, 0x2e, &special.to_le_bytes());
            set(&mut bytes, 0x36, &length.to_le_bytes());
            set(&mut bytes, 0x38, &offset.to_le_bytes());
            read_header(&bytes, &mut Vec::new()).map_err(|err| format!("{err:?}"))
        };
        let lines = |header: &ItHeader| -> Vec<String> {
            header
                .message
                .iter()
                .flatten()
                .map(|line| String::from(line.as_ref()))
                .collect()
        };
        let cr = with_message(b"Greets to\rall  \r\r", 17, 1)?;
        assert_eq!(lines(&cr), ["Greets to", "all"]);
        let crlf = with_message(b"one\r\ntwo\nthree\0shown\0", 21, 1)?;
        assert_eq!(lines(&crlf), ["one", "two", "three shown"]);
        let past_end = with_message(b"cut short", 400, 1)?;
        assert_eq!(lines(&past_end), ["cut short"]);
        assert_eq!(with_message(b"unflagged", 9, 0)?.message, None);
        assert_eq!(with_message(b"\r \r", 3, 1)?.message, None);
        Ok(())
    }

    #[test]
    fn the_tracker_is_named_from_the_version_words() {
        for (created_with, compatible_with, reserved, name) in [
            (0x0214, 0x0214, 1, "Impulse Tracker 2.14"),
            (0x0217, 0x0214, 1, "Impulse Tracker 2.14p3"),
            (0x0216, 0x0215, 1, "Impulse Tracker 2.15"),
            (0x0213, 0x0200, 1, "Impulse Tracker 2.13"),
            (0x0217, 0x0100, 1, "Impulse Tracker 2.14p3"),
            (0x0214, 0x0202, 0, "ModPlug Tracker"),
            (0x0217, 0x0200, 0, "ModPlug Tracker"),
            (0x0888, 0x0888, 0, "OpenMPT"),
            (0x5130, 0x0214, 0, "OpenMPT"),
            (0x1050, 0x0214, 0, "Schism Tracker"),
            (0x7fff, 0x0215, 0, ""),
        ] {
            assert_eq!(
                tracker_of(created_with, compatible_with, reserved),
                name,
                "{created_with:04x}/{compatible_with:04x}"
            );
        }
    }
}
