use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::convert::{u32_to_usize, usize_to_u64};
use crate::formats::charset::Charset;
use crate::formats::message::field_text;
use crate::formats::reader::ByteReader;
use crate::formats::sample_data::{
    adpcm_levels, levels_8, levels_16, loop_within, sample_frame_budget,
};
use crate::formats::shared::{instrument_of_sample, only_sample, silent_instrument};
use crate::model::diagnostics::{
    FilePart, InstrumentPart, InvalidSampleLoopLength, LoopName, OutOfRangeSampleRate,
    OutOfRangeSampleVolume, ParseWarning, SamplePart,
};
use crate::model::instrument::{
    Instrument, MIDDLE_C_RATE, MiddleCRate, OPL_PATCH_BYTES, Sample, SampleLoop, SampleParts,
    SampleVolume, Tuning,
};

pub(super) const PARAGRAPH: usize = 16;
const INSTRUMENT_HEADER_BYTES: usize = 80;
const INSTRUMENT_NAME_BYTES: usize = 28;
const INSTRUMENT_TYPE_EMPTY: u8 = 0;
pub(super) const INSTRUMENT_TYPE_SAMPLE: u8 = 1;
const INSTRUMENT_TYPE_OPL_MELODY: u8 = 2;
// ST3 AdLib drum types 3..=7 are silent in ST3.21 (silenced without OplSilent warning).
const INSTRUMENT_TYPES_OPL_DRUM: core::ops::RangeInclusive<u8> = 3..=7;
const SAMPLE_LOOP_FLAG: u8 = 1;
const SAMPLE_STEREO_FLAG: u8 = 2;
const SAMPLE_16_BIT_FLAG: u8 = 4;
const PACK_ADPCM: u8 = 4;
const ADPCM_TABLE_BYTES: usize = 16;
const MAX_VOLUME: u8 = 64;
const LEAST_RATE: u32 = 1_024;
const MOST_RATE: u32 = 0xffff;

#[derive(Debug, Clone, Copy)]
pub(super) struct SampleDecodeOptions {
    pub(super) signed: bool,
    pub(super) is_scream_tracker_3: bool,
    pub(super) charset: Charset,
}

#[derive(Debug, Clone)]
pub(super) struct InstrumentHeader {
    pub(super) type_: u8,
    data_at: usize,
    opl: Option<[u8; OPL_PATCH_BYTES]>,
    pub(super) length: u32,
    loop_start: u32,
    loop_end: u32,
    volume: u8,
    pack: u8,
    flags: u8,
    rate: u32,
    pub(super) gus: u16,
    name: [u8; INSTRUMENT_NAME_BYTES],
}

pub(super) fn instrument_header_at(
    bytes: &[u8],
    offset: usize,
    inst_part: InstrumentPart,
) -> Option<InstrumentHeader> {
    let end = offset.checked_add(INSTRUMENT_HEADER_BYTES)?;
    let window = bytes.get(offset..end)?;
    let what = FilePart::Instrument(inst_part);
    let at = |field_off: usize| -> ByteReader<'_> {
        ByteReader::new(window.get(field_off..).unwrap_or(&[]))
    };

    let type_ = at(0).u8(what).ok()?;
    let mut ptr_reader = at(13);
    let high = ptr_reader.u8(what).ok()?;
    let low = ptr_reader.u16(what).ok()?;
    let data_at = u32_to_usize(((u32::from(high) << 16) | u32::from(low)) * 16);

    let opl = if type_ == INSTRUMENT_TYPE_OPL_MELODY {
        let patch_slice = window.get(16..16 + OPL_PATCH_BYTES)?;
        let patch: [u8; OPL_PATCH_BYTES] = patch_slice.try_into().ok()?;
        Some(patch)
    } else {
        None
    };

    Some(InstrumentHeader {
        type_,
        data_at,
        opl,
        length: at(16).u32(what).ok()?,
        loop_start: at(20).u32(what).ok()?,
        loop_end: at(24).u32(what).ok()?,
        volume: at(28).u8(what).ok()?,
        pack: at(30).u8(what).ok()?,
        flags: at(31).u8(what).ok()?,
        rate: at(32).u32(what).ok()?,
        gus: at(40).u16(what).ok()?,
        name: window
            .get(48..48 + INSTRUMENT_NAME_BYTES)?
            .try_into()
            .ok()?,
    })
}

const fn rate_of(stated: u32, is_scream_tracker_3: bool) -> u32 {
    if stated == 0 {
        return MIDDLE_C_RATE;
    }
    let capped = if is_scream_tracker_3 && stated > MOST_RATE {
        MOST_RATE
    } else {
        stated
    };
    if capped < LEAST_RATE {
        LEAST_RATE
    } else {
        capped
    }
}

pub(super) fn decode_instruments(
    bytes: &[u8],
    headers: &[(InstrumentPart, Option<InstrumentHeader>)],
    options: SampleDecodeOptions,
    warnings: &mut Vec<ParseWarning>,
) -> Vec<Instrument> {
    let mut budget = sample_frame_budget(bytes.len());
    let mut instruments = Vec::with_capacity(headers.len());
    for (inst_part, maybe_hdr) in headers {
        let inst = match maybe_hdr {
            None => {
                warnings.push(ParseWarning::Truncated {
                    what: FilePart::Instrument(*inst_part),
                });
                silent_instrument("")
            }
            Some(hdr) => instrument_of(bytes, hdr, *inst_part, options, &mut budget, warnings),
        };
        instruments.push(inst);
    }
    instruments
}

#[expect(
    clippy::panic,
    reason = "clamped volume <= 64, rate >= 1024, stereo lengths match, and PCM frames lie in [-1.0, 1.0)"
)]
fn instrument_of(
    bytes: &[u8],
    header: &InstrumentHeader,
    inst_part: InstrumentPart,
    options: SampleDecodeOptions,
    budget: &mut usize,
    warnings: &mut Vec<ParseWarning>,
) -> Instrument {
    let sample_part = only_sample(inst_part);
    let name = field_text(&header.name, options.charset);
    if INSTRUMENT_TYPES_OPL_DRUM.contains(&header.type_) {
        return silent_instrument(&name);
    }
    if header.type_ != INSTRUMENT_TYPE_EMPTY
        && header.type_ != INSTRUMENT_TYPE_SAMPLE
        && header.type_ != INSTRUMENT_TYPE_OPL_MELODY
    {
        warnings.push(ParseWarning::OplSilent { what: inst_part });
        return silent_instrument(&name);
    }

    let clamped_vol = header.volume.min(MAX_VOLUME);
    if clamped_vol != header.volume {
        let Ok(vol_warn) = OutOfRangeSampleVolume::new(header.volume) else {
            panic!("header.volume > 64 > 16 satisfies OutOfRangeSampleVolume");
        };
        warnings.push(ParseWarning::SampleVolumeOutOfRange {
            what: sample_part,
            volume: vol_warn,
        });
    }

    let rate_u32 = rate_of(header.rate, options.is_scream_tracker_3);
    if rate_u32 != header.rate {
        let Ok(rate_warn) = OutOfRangeSampleRate::new(header.rate) else {
            panic!("rate != header.rate iff rate < 1024 or rate > 65535");
        };
        warnings.push(ParseWarning::SampleRateOutOfRange {
            what: sample_part,
            rate: rate_warn,
        });
    }

    let (Ok(volume), Ok(rate)) = (
        SampleVolume::new(f64::from(clamped_vol)),
        MiddleCRate::new(f64::from(rate_u32)),
    ) else {
        panic!("clamped_vol <= 64 and rate_u32 >= 1024 satisfy model invariants");
    };

    if header.type_ == INSTRUMENT_TYPE_OPL_MELODY {
        let Ok(sample) = Sample::new(SampleParts {
            name: Box::from(name.as_str()),
            data: Box::new([]),
            right_data: None,
            opl: header.opl,
            loop_: SampleLoop::None,
            volume,
            panning: None,
            tuning: Tuning::MiddleC { rate },
        }) else {
            panic!("OPL melody sample satisfies Sample::new");
        };
        return instrument_of_sample(&name, sample);
    }

    let is_sample = header.type_ == INSTRUMENT_TYPE_SAMPLE;
    let (data, right_data) = if is_sample && header.length > 0 {
        sample_data(bytes, header, sample_part, options.signed, budget, warnings)
    } else {
        (Box::<[f32]>::default(), None)
    };
    let loop_ = if is_sample {
        loop_of(header, data.len(), sample_part, warnings)
    } else {
        SampleLoop::None
    };

    let Ok(sample) = Sample::new(SampleParts {
        name: Box::from(name.as_str()),
        data,
        right_data,
        opl: None,
        loop_,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    }) else {
        panic!("decoded S3M sample satisfies Sample::new");
    };
    instrument_of_sample(&name, sample)
}

#[expect(
    clippy::panic,
    reason = "loop_end - loop_start on u32 operands fits in -4_294_967_295..=4_294_967_295, and plays guarantees loop_end <= u32::MAX"
)]
fn loop_of(
    header: &InstrumentHeader,
    frames: usize,
    sample_part: SamplePart,
    warnings: &mut Vec<ParseWarning>,
) -> SampleLoop {
    if (header.flags & SAMPLE_LOOP_FLAG) == 0 {
        return SampleLoop::None;
    }
    let frames_u32 = u32::try_from(frames).unwrap_or(u32::MAX);
    let loop_end = header.loop_end.min(frames_u32);
    let loop_start = header.loop_start.min(frames_u32.saturating_sub(1));
    let plays = loop_end >= 2 && loop_start < loop_end;
    if !plays || loop_end != header.loop_end || loop_start != header.loop_start {
        let raw_diff = i64::from(header.loop_end) - i64::from(header.loop_start);
        let Ok(loop_length) = InvalidSampleLoopLength::new(raw_diff) else {
            panic!("u32 difference lies within InvalidSampleLoopLength");
        };
        warnings.push(ParseWarning::SampleLoopOutOfRange {
            what: sample_part,
            loop_name: LoopName::Loop,
            loop_start: header.loop_start,
            loop_length,
        });
    }
    if plays {
        loop_within(loop_start, loop_end, loop_end, false)
    } else {
        SampleLoop::None
    }
}

fn sample_data(
    bytes: &[u8],
    header: &InstrumentHeader,
    sample_part: SamplePart,
    signed: bool,
    budget: &mut usize,
    warnings: &mut Vec<ParseWarning>,
) -> (Box<[f32]>, Option<Box<[f32]>>) {
    let is_16_bit = (header.flags & SAMPLE_16_BIT_FLAG) != 0;
    let is_stereo = (header.flags & SAMPLE_STEREO_FLAG) != 0;
    if header.pack == PACK_ADPCM && !is_16_bit && !is_stereo {
        return (
            adpcm_data(bytes, header, sample_part, budget, warnings),
            None,
        );
    }
    if header.pack != 0 {
        warnings.push(ParseWarning::SamplePacked { what: sample_part });
        return (Box::new([]), None);
    }
    let frame_bytes: usize = if is_16_bit { 2 } else { 1 };
    let channels: usize = if is_stereo { 2 } else { 1 };
    let needed = u64::from(header.length)
        .saturating_mul(usize_to_u64(frame_bytes))
        .saturating_mul(usize_to_u64(channels));

    let start = header.data_at.min(bytes.len());
    let mut reader = ByteReader::new(bytes.get(start..).unwrap_or(&[]));
    let stored = reader.take_up_to_u64(needed);

    let length = u32_to_usize(header.length);
    let frames = length
        .min(stored.len() / frame_bytes)
        .min(*budget / channels);
    *budget = budget.saturating_sub(frames.saturating_mul(channels));
    if usize_to_u64(stored.len()) < needed || frames < length {
        warnings.push(ParseWarning::Truncated {
            what: FilePart::Sample(sample_part),
        });
    }
    if frames == 0 {
        return (Box::new([]), None);
    }
    let levels = |from: usize| {
        let at = |frame: usize| frame.saturating_mul(frame_bytes).min(stored.len());
        let held = stored
            .get(at(from)..at(from.saturating_add(frames)))
            .unwrap_or(&[]);
        let mut levels = if is_16_bit {
            levels_16(held, signed)
        } else {
            levels_8(held, signed)
        };
        levels.resize(frames, 0.0);
        levels.into_boxed_slice()
    };
    (levels(0), is_stereo.then(|| levels(length)))
}

fn adpcm_data(
    bytes: &[u8],
    header: &InstrumentHeader,
    sample_part: SamplePart,
    budget: &mut usize,
    warnings: &mut Vec<ParseWarning>,
) -> Box<[f32]> {
    let length = u32_to_usize(header.length);
    let needed =
        usize_to_u64(ADPCM_TABLE_BYTES).saturating_add(u64::from(header.length).div_ceil(2));
    let start = header.data_at.min(bytes.len());
    let mut reader = ByteReader::new(bytes.get(start..).unwrap_or(&[]));
    let allowed = length.min(*budget);
    if usize_to_u64(reader.left()) < needed || allowed < length {
        warnings.push(ParseWarning::Truncated {
            what: FilePart::Sample(sample_part),
        });
    }
    let data = adpcm_levels(&mut reader, allowed);
    *budget = budget.saturating_sub(data.len());
    data.into_boxed_slice()
}
