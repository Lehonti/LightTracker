use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::formats::charset::Charset;
use crate::formats::it::decompress::Compression;
use crate::formats::it::header::ItHeader;
use crate::formats::it::ranges::ranged;
use crate::formats::it::sample_frames::{Encoding, Pcm, channel, frames_held, right_channel_at};
use crate::formats::message::line_of;
use crate::formats::reader::ByteReader;
use crate::formats::sample_data::{loop_cut, sample_frame_budget};
use crate::formats::shared::{instrument_of_sample, only_sample, silent_instrument};
use crate::model::diagnostics::{
    FilePart, InstrumentPart, LoopName, OutOfRangeSampleCount, OutOfRangeSampleRate,
    OutOfRangeSampleVolume, ParseWarning,
};
use crate::model::impulse::{
    AutoVibrato, IMPULSE_PAN_MAX, IMPULSE_SURROUND, ImpulseField, ImpulsePan, ImpulseSample,
    ImpulseSampleParts, ImpulseVibratoWave,
};
use crate::model::instrument::{
    Instrument, MIDDLE_C_RATE, MiddleCRate, Sample, SampleLoop, SampleParts, SampleVolume, Tuning,
};
use crate::model::rule_axes::PlayAs;
use crate::model::song::MAX_INSTRUMENTS;

const SAMPLE_HEADER_BYTES: usize = 80;
const SAMPLE_SIGNATURE: &[u8; 4] = b"IMPS";
const NAME_AT: usize = 0x14;
const NAME_BYTES: usize = 26;
const SIXTEEN_BIT: u8 = 0x02;
const STEREO: u8 = 0x04;
const COMPRESSED: u8 = 0x08;
const LOOP: u8 = 0x10;
const SUSTAIN_LOOP: u8 = 0x20;
const PING_PONG_LOOP: u8 = 0x40;
const PING_PONG_SUSTAIN_LOOP: u8 = 0x80;
const SIGNED: u8 = 0x01;
const BIG_ENDIAN: u8 = 0x02;
const DELTA: u8 = 0x04;
const BYTE_DELTA: u8 = 0x08;
const ADPCM: u8 = 0xff;
// OpenMPT 12-byte OPL patch (not PCM frames).
const OPL_PATCH: u8 = 0x40;
// OpenMPT external file path (not embedded frames).
const EXTERNAL_SAMPLE: u8 = 0x80;
const PAN_SET: u8 = 0x80;
const MOST_VOLUME: u8 = 64;
const MOST_LENGTH: u32 = 0x1000_0000;
const LEAST_C5_SPEED: u32 = 256;
const FIRST_STEREO_VERSION: u16 = 0x0214;

struct SampleHeader {
    name: String,
    global_volume: u8,
    flags: u8,
    volume: u8,
    convert: u8,
    pan: u8,
    length: u32,
    loop_start: u32,
    loop_end: u32,
    c5_speed: u32,
    sustain_start: u32,
    sustain_end: u32,
    data_at: u32,
    vibrato_speed: u8,
    vibrato_depth: u8,
    vibrato_rate: u8,
    vibrato_wave: u8,
}

fn read_sample_header(
    bytes: &[u8],
    at: usize,
    what: FilePart,
    charset: Charset,
) -> Option<SampleHeader> {
    let window = bytes.get(at..at.checked_add(SAMPLE_HEADER_BYTES)?)?;
    let name = String::from(line_of(window.get(NAME_AT..NAME_AT + NAME_BYTES)?, charset).as_ref());
    let field = |offset: usize| ByteReader::new(window.get(offset..).unwrap_or(&[]));
    let byte = |offset: usize| window.get(offset).copied().unwrap_or(0);
    let word = |offset: usize| field(offset).u32(what).unwrap_or(0);
    if !window.starts_with(SAMPLE_SIGNATURE) {
        return Some(SampleHeader {
            name,
            ..SampleHeader::empty()
        });
    }
    Some(SampleHeader {
        name,
        global_volume: byte(0x11),
        flags: byte(0x12),
        volume: byte(0x13),
        convert: byte(0x2e),
        pan: byte(0x2f),
        length: word(0x30),
        loop_start: word(0x34),
        loop_end: word(0x38),
        c5_speed: word(0x3c),
        sustain_start: word(0x40),
        sustain_end: word(0x44),
        data_at: word(0x48),
        vibrato_speed: byte(0x4c),
        vibrato_depth: byte(0x4d),
        vibrato_rate: byte(0x4e),
        vibrato_wave: byte(0x4f),
    })
}

impl SampleHeader {
    const fn empty() -> Self {
        Self {
            name: String::new(),
            global_volume: MOST_VOLUME,
            flags: 0,
            volume: 0,
            convert: SIGNED,
            pan: 0,
            length: 0,
            loop_start: 0,
            loop_end: 0,
            c5_speed: 0,
            sustain_start: 0,
            sustain_end: 0,
            data_at: 0,
            vibrato_speed: 0,
            vibrato_depth: 0,
            vibrato_rate: 0,
            vibrato_wave: 0,
        }
    }
}

fn encoding_of(header: &SampleHeader) -> Option<Encoding> {
    if header.convert == OPL_PATCH || header.convert == EXTERNAL_SAMPLE {
        return None;
    }
    let sixteen_bit = header.flags & SIXTEEN_BIT != 0;
    if header.flags & COMPRESSED != 0 {
        return Some(Encoding::Compressed(Compression {
            sixteen_bit,
            it215: header.convert & DELTA != 0,
        }));
    }
    if !sixteen_bit && header.convert == ADPCM {
        return Some(Encoding::Adpcm);
    }
    Some(Encoding::Pcm(Pcm {
        sixteen_bit,
        signed: header.convert & SIGNED != 0,
        big_endian: header.convert & BIG_ENDIAN != 0,
        delta: header.convert & DELTA != 0,
        byte_delta: sixteen_bit && header.convert & BYTE_DELTA != 0,
    }))
}

fn pan_of(byte: u8, play_as: PlayAs) -> Option<ImpulsePan> {
    if byte & PAN_SET == 0 {
        return None;
    }
    let position = byte & !PAN_SET;
    let pan = match (position, play_as) {
        (IMPULSE_SURROUND, PlayAs::Tracker) => IMPULSE_SURROUND,
        (IMPULSE_SURROUND, PlayAs::Openmpt) => IMPULSE_PAN_MAX,
        _ => position.min(IMPULSE_PAN_MAX),
    };
    ImpulsePan::new(pan).ok()
}

#[cfg(test)]
pub(super) fn sample_at(
    bytes: &[u8],
    at: usize,
    number: NonZeroU8,
    (created_with, charset): (u16, Charset),
    budget: &mut usize,
    warnings: &mut Vec<ParseWarning>,
) -> (Instrument, ImpulseSample) {
    sample_at_with(
        bytes,
        at,
        number,
        (created_with, charset, PlayAs::Tracker),
        budget,
        warnings,
    )
}

#[expect(
    clippy::panic,
    reason = "the global volume is cut to 0..=64, which ImpulseSample::new accepts"
)]
fn sample_at_with(
    bytes: &[u8],
    at: usize,
    number: NonZeroU8,
    (created_with, charset, play_as): (u16, Charset, PlayAs),
    budget: &mut usize,
    warnings: &mut Vec<ParseWarning>,
) -> (Instrument, ImpulseSample) {
    let part = only_sample(InstrumentPart(number));
    let what = FilePart::Sample(part);
    let header = if at == 0 {
        SampleHeader::empty()
    } else if let Some(header) = read_sample_header(bytes, at, what, charset) {
        header
    } else {
        warnings.push(ParseWarning::Truncated { what });
        SampleHeader::empty()
    };
    let Ok(impulse) = ImpulseSample::new(ImpulseSampleParts {
        global_volume: ranged(
            ImpulseField::SampleGlobalVolume,
            header.global_volume,
            what,
            warnings,
        ),
        pan: pan_of(header.pan, play_as),
        sustain_loop: SampleLoop::None,
        auto_vibrato: AutoVibrato {
            wave: ImpulseVibratoWave::ORDER
                .get(usize::from(header.vibrato_wave & 7))
                .copied()
                .unwrap_or(ImpulseVibratoWave::Sine),
            speed: header.vibrato_speed,
            depth: header.vibrato_depth & 0x7f,
            rate: header.vibrato_rate,
        },
    }) else {
        panic!("a global volume in 0..=64 makes a valid ImpulseSample");
    };
    let empty = (dataless(&header), impulse);
    let Some(encoding) = encoding_of(&header) else {
        if header.convert == OPL_PATCH {
            warnings.push(ParseWarning::SamplePacked { what: part });
        }
        return empty;
    };
    let mut reader = ByteReader::new(bytes);
    let data_at = usize::try_from(header.data_at).unwrap_or(usize::MAX);
    let left = if reader.skip_to(data_at, what).is_ok() {
        reader.left()
    } else {
        0
    };
    let channels = if header.flags & STEREO != 0 && created_with >= FIRST_STEREO_VERSION {
        2
    } else {
        1
    };
    let claimed = usize::try_from(header.length.min(MOST_LENGTH)).unwrap_or(usize::MAX);
    let frames = claimed
        .min(frames_held(left, encoding, channels))
        .min(*budget / channels);
    *budget = budget.saturating_sub(frames.saturating_mul(channels));
    let cut = frames < claimed;
    if frames == 0 {
        if cut {
            warnings.push(ParseWarning::Truncated { what });
        }
        return empty;
    }
    let length = u32::try_from(frames).unwrap_or(u32::MAX);
    let (left, left_whole) = channel(&mut reader, frames, encoding);
    let (right, right_whole) = if channels == 2 {
        if let Some(at) = right_channel_at(encoding, data_at, claimed) {
            reader = ByteReader::new(bytes.get(at..).unwrap_or_default());
        }
        let (right, whole) = channel(&mut reader, frames, encoding);
        (Some(right), whole)
    } else {
        (None, true)
    };
    if cut || !(left_whole && right_whole) {
        warnings.push(ParseWarning::Truncated { what });
    }
    let [loop_, sustain_loop] = [
        (
            LoopName::Loop,
            LOOP,
            PING_PONG_LOOP,
            header.loop_start,
            header.loop_end,
        ),
        (
            LoopName::Sustain,
            SUSTAIN_LOOP,
            PING_PONG_SUSTAIN_LOOP,
            header.sustain_start,
            header.sustain_end,
        ),
    ]
    .map(|(name, on, ping_pong, start, end)| {
        if header.flags & on == 0 {
            return SampleLoop::None;
        }
        let ping_pong = header.flags & ping_pong != 0;
        loop_cut(name, (start, end), length, ping_pong, part, warnings)
    });
    let c5_speed = match header.c5_speed {
        0 => MIDDLE_C_RATE,
        speed => speed.max(LEAST_C5_SPEED),
    };
    if header.volume > MOST_VOLUME
        && let Ok(volume) = OutOfRangeSampleVolume::new(header.volume)
    {
        warnings.push(ParseWarning::SampleVolumeOutOfRange { what: part, volume });
    }
    if c5_speed != header.c5_speed
        && let Ok(rate) = OutOfRangeSampleRate::new(header.c5_speed)
    {
        warnings.push(ParseWarning::SampleRateOutOfRange { what: part, rate });
    }
    let (Ok(volume), Ok(rate)) = (
        SampleVolume::new(f64::from(header.volume.min(MOST_VOLUME))),
        MiddleCRate::new(f64::from(c5_speed)),
    ) else {
        return empty;
    };
    let Ok(sample) = Sample::new(SampleParts {
        name: Box::from(header.name.as_str()),
        data: left.into_boxed_slice(),
        right_data: right.map(Vec::into_boxed_slice),
        opl: None,
        loop_,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    }) else {
        return empty;
    };
    let Ok(impulse) = ImpulseSample::new(ImpulseSampleParts {
        sustain_loop,
        ..*impulse.parts()
    }) else {
        return empty;
    };
    (instrument_of_sample(&header.name, sample), impulse)
}

// Preserves header default volume for empty samples so channel volume updates on trigger (libopenmpt).
fn dataless(header: &SampleHeader) -> Instrument {
    let (Ok(volume), Ok(rate)) = (
        SampleVolume::new(f64::from(header.volume.min(MOST_VOLUME))),
        MiddleCRate::new(f64::from(MIDDLE_C_RATE)),
    ) else {
        return silent_instrument(&header.name);
    };
    Sample::new(SampleParts {
        name: Box::from(header.name.as_str()),
        data: Box::new([]),
        right_data: None,
        opl: None,
        loop_: SampleLoop::None,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    })
    .map_or_else(
        |_| silent_instrument(&header.name),
        |sample| instrument_of_sample(&header.name, sample),
    )
}

pub(super) fn read_samples(
    bytes: &[u8],
    header: &ItHeader,
    warnings: &mut Vec<ParseWarning>,
) -> (Vec<Instrument>, Vec<ImpulseSample>) {
    let mut budget = sample_frame_budget(bytes.len());
    if let Some(samples) = u16::try_from(header.samples.len())
        .ok()
        .and_then(|count| OutOfRangeSampleCount::new(count).ok())
    {
        warnings.push(ParseWarning::SampleCountOutOfRange { samples });
    }
    header
        .samples
        .iter()
        .zip(1..=u8::MAX)
        .take(MAX_INSTRUMENTS)
        .filter_map(|(&at, number)| {
            let number = NonZeroU8::new(number)?;
            let at = usize::try_from(at).unwrap_or(usize::MAX);
            Some(sample_at_with(
                bytes,
                at,
                number,
                (header.created_with, header.charset, header.play_as),
                &mut budget,
                warnings,
            ))
        })
        .unzip()
}
