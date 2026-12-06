use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::convert::{u32_to_usize, usize_to_u64};
use crate::formats::charset::Charset;
use crate::formats::reader::{ByteReader, Truncated};
use crate::formats::sample_data::loop_within;
use crate::formats::shared::instrument_part;
use crate::model::diagnostics::{
    ClampedEnvelopePoints, EnvelopeName, ExcessEnvelopePoints, FilePart, InstrumentPart,
    InvalidSampleLoopLength, InvalidVibratoTypeByte, KeymapOutOfRangeCount, LoopName,
    OutOfRangeSampleVolume, ParseWarning, SampleIndex, SamplePart, ShortHeaderBytes,
};
use crate::model::instrument::{
    ENVELOPE_MAX, Envelope, EnvelopePoint, EnvelopeSettings, EnvelopeValue, Instrument,
    InstrumentParts, KEYMAP_NOTES, MAX_ENVELOPE_POINTS, MAX_INSTRUMENT_SAMPLES, NonEmptyVec,
    Sample, SampleLoop, SampleParts, SampleVolume, Tuning, VibratoType,
};
use crate::model::refusals::{XmError, XmField, XmRefusal};
use crate::model::rule_axes::PlayAs;

const NAME_BYTES: usize = 22;
const SAMPLELESS_INSTRUMENT_BYTES: u32 = 29;
const INSTRUMENT_FIELD_BYTES: u32 = 241;
const COVERED_FIELD_BUF_LEN: usize = 212; // 241 - 29
const FT2_INSTRUMENT_HEADER_BYTES: u32 = 263;
const SAMPLE_HEADER_BYTES: u32 = 40;
const MIN_LOOP_FRAMES: u32 = 2;
const MAX_SAMPLE_VOLUME: u8 = 64;
const ENVELOPE_ON: u8 = 1;
const ENVELOPE_SUSTAIN: u8 = 2;
const ENVELOPE_LOOP: u8 = 4;
const SAMPLE_LOOP_TYPE_MASK: u8 = 3;
const LOOP_NONE_BITS: u8 = 0;
const LOOP_FORWARD_BITS: u8 = 1;
const SAMPLE_16_BIT: u8 = 16;

#[expect(
    clippy::panic,
    reason = "empty sample slice with zeroed keymap satisfies all Instrument invariants"
)]
#[must_use]
fn empty_instrument(name: &str) -> Instrument {
    let Ok(inst) = Instrument::new(InstrumentParts {
        name: Box::from(name),
        samples: Box::new([]),
        keymap: [0; KEYMAP_NOTES],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    }) else {
        panic!("sampleless instrument with zero keymap is valid");
    };
    inst
}

enum InstrumentFailure {
    Truncated(Truncated),
    InvalidHeader(XmField),
}

impl From<Truncated> for InstrumentFailure {
    fn from(err: Truncated) -> Self {
        Self::Truncated(err)
    }
}

pub(super) fn read_instruments(
    reader: &mut ByteReader<'_>,
    count: u16,
    (charset, play_as): (Charset, PlayAs),
    warnings: &mut Vec<ParseWarning>,
) -> Result<Box<[Instrument]>, XmError> {
    let total = usize::from(count);
    let mut instruments = Vec::with_capacity(total);
    for index in 0..total {
        let inst_part = instrument_part(index);
        let mut found = Vec::new();
        match read_instrument(reader, inst_part, (charset, play_as), &mut found) {
            Ok(inst) => {
                instruments.push(inst);
                warnings.extend(found);
            }
            Err(InstrumentFailure::InvalidHeader(field)) => {
                return Err(XmError::Refused(XmRefusal::InvalidHeader { field }));
            }
            Err(InstrumentFailure::Truncated(Truncated(what))) => {
                warnings.push(ParseWarning::Truncated { what });
                while instruments.len() < total {
                    instruments.push(empty_instrument(""));
                }
                break;
            }
        }
    }
    Ok(instruments.into_boxed_slice())
}

#[expect(
    clippy::panic,
    reason = "stated_bytes < 241 fits in ShortHeaderBytes, and covered_fields has 212 bytes covering all header reads"
)]
fn read_instrument(
    reader: &mut ByteReader<'_>,
    inst_part: InstrumentPart,
    (charset, play_as): (Charset, PlayAs),
    warnings: &mut Vec<ParseWarning>,
) -> Result<Instrument, InstrumentFailure> {
    let what = FilePart::Instrument(inst_part);
    let start = reader.at();
    let stated_bytes = reader.u32(what)?;
    let name = reader.text(NAME_BYTES, what, charset)?;
    reader.skip(1, what)?;
    let sample_count = reader.u16(what)?;
    if sample_count == 0 {
        let skip_len = u64::from(stated_bytes.max(SAMPLELESS_INSTRUMENT_BYTES));
        reader.skip_to_u64(usize_to_u64(start).saturating_add(skip_len), what)?;
        return Ok(empty_instrument(&name));
    }
    if usize::from(sample_count) > MAX_INSTRUMENT_SAMPLES {
        return Err(InstrumentFailure::InvalidHeader(
            XmField::InstrumentSamples(inst_part),
        ));
    }
    let header_bytes = if stated_bytes == 0 {
        FT2_INSTRUMENT_HEADER_BYTES
    } else {
        stated_bytes
    };
    if header_bytes < SAMPLELESS_INSTRUMENT_BYTES {
        return Err(InstrumentFailure::InvalidHeader(
            XmField::InstrumentHeaderSize(inst_part),
        ));
    }
    if stated_bytes < INSTRUMENT_FIELD_BYTES {
        let Ok(short_u16) = u16::try_from(stated_bytes) else {
            panic!("stated_bytes < 241 fits in u16");
        };
        let Ok(bytes) = ShortHeaderBytes::new(short_u16) else {
            panic!("stated_bytes < 241 satisfies ShortHeaderBytes");
        };
        warnings.push(ParseWarning::ShortHeader { what, bytes });
    }

    let mut covered_buf = [0_u8; COVERED_FIELD_BUF_LEN];
    let covered_len = u32_to_usize(
        header_bytes
            .min(INSTRUMENT_FIELD_BYTES)
            .saturating_sub(SAMPLELESS_INSTRUMENT_BYTES),
    );
    let covered_slice = reader.take_exact(covered_len, what)?;
    if let Some(dst) = covered_buf.get_mut(..covered_len) {
        dst.copy_from_slice(covered_slice);
    }

    let mut fields = ByteReader::new(&covered_buf);
    let sample_header_bytes = fields.u32(what)?;
    let keymap = read_keymap(&mut fields, sample_count, inst_part, warnings)?;
    let (volume_envelope, panning_envelope) = read_envelopes(&mut fields, inst_part, warnings)?;
    let vibrato_byte = fields.u8(what)?;
    let vibrato_type = vibrato_type_of(vibrato_byte, play_as, inst_part, warnings);
    let vibrato_sweep = fields.u8(what)?;
    let vibrato_depth = fields.u8(what)?;
    let vibrato_rate = fields.u8(what)?;
    let fadeout = fields.u16(what)?;

    reader.skip_to_u64(
        usize_to_u64(start).saturating_add(u64::from(header_bytes)),
        what,
    )?;
    let samples = read_samples(
        reader,
        sample_count,
        sample_header_bytes,
        warnings,
        (inst_part, charset),
    )?;

    let Ok(instrument) = Instrument::new(InstrumentParts {
        name: name.into_boxed_str(),
        samples,
        keymap,
        volume_envelope,
        panning_envelope,
        vibrato_type,
        vibrato_sweep,
        vibrato_depth,
        vibrato_rate,
        fadeout,
    }) else {
        panic!("sample_count <= 32 and repaired keymap < sample_count satisfy Instrument::new");
    };
    Ok(instrument)
}

#[expect(clippy::panic, reason = "byte > 3 satisfies InvalidVibratoTypeByte")]
fn vibrato_type_of(
    byte: u8,
    play_as: PlayAs,
    inst_part: InstrumentPart,
    warnings: &mut Vec<ParseWarning>,
) -> VibratoType {
    if (byte <= 3 || (matches!(play_as, PlayAs::Openmpt) && byte == 4))
        && let Some(vt) = VibratoType::from_byte(byte)
    {
        vt
    } else {
        let Ok(invalid) = InvalidVibratoTypeByte::new(byte) else {
            panic!("byte > 3 satisfies InvalidVibratoTypeByte");
        };
        warnings.push(ParseWarning::VibratoTypeOutOfRange {
            what: inst_part,
            vibrato_type: invalid,
        });
        VibratoType::Sine
    }
}

#[expect(
    clippy::panic,
    reason = "missing is in 1..=96 when non-zero, matching KeymapOutOfRangeCount"
)]
fn read_keymap(
    fields: &mut ByteReader<'_>,
    sample_count: u16,
    inst_part: InstrumentPart,
    warnings: &mut Vec<ParseWarning>,
) -> Result<[u8; KEYMAP_NOTES], Truncated> {
    let what = FilePart::Instrument(inst_part);
    let mut keymap = [0_u8; KEYMAP_NOTES];
    let mut missing = 0_u8;
    for slot in &mut keymap {
        let sample = fields.u8(what)?;
        if u16::from(sample) >= sample_count {
            missing = missing.saturating_add(1);
            *slot = 0;
        } else {
            *slot = sample;
        }
    }
    if missing > 0 {
        let Ok(notes) = KeymapOutOfRangeCount::new(missing) else {
            panic!("1..=96 satisfies KeymapOutOfRangeCount");
        };
        warnings.push(ParseWarning::KeymapOutOfRange {
            what: inst_part,
            notes,
        });
    }
    Ok(keymap)
}

fn read_raw_envelope_points(
    fields: &mut ByteReader<'_>,
    what: FilePart,
) -> Result<[(u16, u16); MAX_ENVELOPE_POINTS], Truncated> {
    let mut pts = [(0_u16, 0_u16); MAX_ENVELOPE_POINTS];
    for slot in &mut pts {
        let tick = fields.u16(what)?;
        let value = fields.u16(what)?;
        *slot = (tick, value);
    }
    Ok(pts)
}

fn read_envelope_settings(
    vol_sustain: u8,
    vol_loop_start: u8,
    vol_loop_end: u8,
    vol_count: u8,
    vol_flags: u8,
) -> EnvelopeSettings {
    EnvelopeSettings {
        point_count: vol_count,
        sustain_point: vol_sustain,
        loop_start: vol_loop_start,
        loop_end: vol_loop_end,
        flags: vol_flags,
    }
}

fn read_envelopes(
    fields: &mut ByteReader<'_>,
    inst_part: InstrumentPart,
    warnings: &mut Vec<ParseWarning>,
) -> Result<(Option<Envelope>, Option<Envelope>), Truncated> {
    let what = FilePart::Instrument(inst_part);
    let vol_points = read_raw_envelope_points(fields, what)?;
    let pan_points = read_raw_envelope_points(fields, what)?;
    let (vol_count, pan_count) = (fields.u8(what)?, fields.u8(what)?);
    let (vol_sustain, vol_ls, vol_le) = (fields.u8(what)?, fields.u8(what)?, fields.u8(what)?);
    let (pan_sustain, pan_ls, pan_le) = (fields.u8(what)?, fields.u8(what)?, fields.u8(what)?);
    let (vol_flags, pan_flags) = (fields.u8(what)?, fields.u8(what)?);
    let vol_cfg = read_envelope_settings(vol_sustain, vol_ls, vol_le, vol_count, vol_flags);
    let pan_cfg = read_envelope_settings(pan_sustain, pan_ls, pan_le, pan_count, pan_flags);
    Ok((
        envelope_of(
            &vol_points,
            vol_cfg,
            inst_part,
            EnvelopeName::Volume,
            warnings,
        ),
        envelope_of(
            &pan_points,
            pan_cfg,
            inst_part,
            EnvelopeName::Panning,
            warnings,
        ),
    ))
}

#[expect(
    clippy::panic,
    reason = "point counts, clamped values <= 64, sustain, and loop bounds are validated immediately before model construction"
)]
fn envelope_of(
    points: &[(u16, u16); MAX_ENVELOPE_POINTS],
    settings: EnvelopeSettings,
    inst_part: InstrumentPart,
    envelope: EnvelopeName,
    warnings: &mut Vec<ParseWarning>,
) -> Option<Envelope> {
    if (settings.flags & ENVELOPE_ON) == 0 || settings.point_count < 1 {
        return None;
    }
    if usize::from(settings.point_count) > MAX_ENVELOPE_POINTS {
        let points = ExcessEnvelopePoints::new(
            settings.point_count,
            u8::try_from(MAX_ENVELOPE_POINTS).unwrap_or(u8::MAX),
        )
        .unwrap_or_else(|_| panic!("point_count > 12"));
        warnings.push(ParseWarning::EnvelopePointsOutOfRange {
            what: inst_part,
            envelope,
            points,
        });
    }
    let count = usize::from(settings.point_count).min(MAX_ENVELOPE_POINTS);
    let stated = points.get(..count)?;
    let mut loud = 0_u8;
    let mut kept = Vec::with_capacity(stated.len());
    for &(tick, raw_val) in stated {
        if raw_val > u16::from(ENVELOPE_MAX) {
            loud = loud.saturating_add(1);
        }
        let clamped_u8 = u8::try_from(raw_val.min(u16::from(ENVELOPE_MAX))).unwrap_or(ENVELOPE_MAX);
        let value = EnvelopeValue::new(clamped_u8).unwrap_or_else(|_| panic!("<= 64"));
        kept.push(EnvelopePoint { tick, value });
    }
    if loud > 0 {
        let points = ClampedEnvelopePoints::new(loud).unwrap_or_else(|_| panic!("1..=12"));
        warnings.push(ParseWarning::EnvelopeValueOutOfRange {
            what: inst_part,
            envelope,
            points,
        });
    }
    let last = kept.len().checked_sub(1)?;
    let non_empty_points = NonEmptyVec::try_from_vec(kept).ok()?;

    let has_sustain = (settings.flags & ENVELOPE_SUSTAIN) != 0;
    let sustains = has_sustain && usize::from(settings.sustain_point) <= last;
    if has_sustain && !sustains {
        let sustain_point =
            NonZeroU8::new(settings.sustain_point).unwrap_or_else(|| panic!("non-zero"));
        warnings.push(ParseWarning::EnvelopeSustainOutOfRange {
            what: inst_part,
            envelope,
            sustain_point,
        });
    }

    let has_loop = (settings.flags & ENVELOPE_LOOP) != 0;
    let loops = has_loop
        && usize::from(settings.loop_start) <= last
        && usize::from(settings.loop_end) <= last
        && settings.loop_start <= settings.loop_end;
    if has_loop && !loops {
        warnings.push(ParseWarning::EnvelopeLoopOutOfRange {
            what: inst_part,
            envelope,
            loop_name: LoopName::Loop,
            loop_start: settings.loop_start,
            loop_end: settings.loop_end,
        });
    }

    Some(
        Envelope::new(
            non_empty_points,
            sustains.then_some(settings.sustain_point),
            loops.then_some((settings.loop_start, settings.loop_end)),
        )
        .unwrap_or_else(|_| panic!("validated sustain and loop bounds")),
    )
}

struct SampleHeader {
    bytes: u32,
    loop_start: u32,
    loop_length: u32,
    volume: u8,
    finetune: i8,
    type_: u8,
    panning: u8,
    relative_note: i8,
    name: String,
}

fn read_sample_header(
    reader: &mut ByteReader<'_>,
    header_bytes: u32,
    sample_part: SamplePart,
    charset: Charset,
) -> Result<SampleHeader, Truncated> {
    let what = FilePart::Sample(sample_part);
    let start = reader.at();
    let (bytes, loop_start, loop_length) =
        (reader.u32(what)?, reader.u32(what)?, reader.u32(what)?);
    let (volume, finetune, type_, panning, relative_note) = (
        reader.u8(what)?,
        reader.i8(what)?,
        reader.u8(what)?,
        reader.u8(what)?,
        reader.i8(what)?,
    );
    reader.skip(1, what)?;
    let name = reader.text(NAME_BYTES, what, charset)?;
    let end = usize_to_u64(start).saturating_add(u64::from(header_bytes.max(SAMPLE_HEADER_BYTES)));
    reader.skip_to_u64(end, what)?;
    Ok(SampleHeader {
        bytes,
        loop_start,
        loop_length,
        volume,
        finetune,
        type_,
        panning,
        relative_note,
        name,
    })
}

#[expect(
    clippy::panic,
    reason = "count in 1..=32 guarantees 1-based sample index satisfies SampleIndex::new"
)]
fn read_samples(
    reader: &mut ByteReader<'_>,
    count: u16,
    header_bytes: u32,
    warnings: &mut Vec<ParseWarning>,
    (inst_part, charset): (InstrumentPart, Charset),
) -> Result<Box<[Sample]>, Truncated> {
    let count_usize = usize::from(count);
    let mut headers = Vec::with_capacity(count_usize);
    for idx in 0..count_usize {
        let raw_s = u8::try_from(idx.saturating_add(1))
            .unwrap_or_else(|_| panic!("count <= 32 fits in u8"));
        let sample = SampleIndex::new(raw_s).unwrap_or_else(|_| panic!("1..=32 is valid"));
        let part = SamplePart {
            instrument: inst_part,
            sample,
        };
        headers.push((
            part,
            read_sample_header(reader, header_bytes, part, charset)?,
        ));
    }
    Ok(headers
        .into_iter()
        .map(|(part, hdr)| decode_sample(reader, hdr, warnings, part))
        .collect::<Vec<_>>()
        .into_boxed_slice())
}

#[expect(
    clippy::panic,
    reason = "delta PCM frames lie in [-1.0, 1.0), volume is clamped <= 64, and loop_start + loop_length <= data.len() <= u32::MAX"
)]
fn decode_sample(
    reader: &mut ByteReader<'_>,
    header: SampleHeader,
    warnings: &mut Vec<ParseWarning>,
    sample_part: SamplePart,
) -> Sample {
    let is_16_bit = (header.type_ & SAMPLE_16_BIT) != 0;
    let stored = reader.take_up_to_u32(header.bytes);
    if usize_to_u64(stored.len()) < u64::from(header.bytes) {
        warnings.push(ParseWarning::Truncated {
            what: FilePart::Sample(sample_part),
        });
    }
    let data = if is_16_bit {
        decode_deltas_16(stored)
    } else {
        decode_deltas_8(stored)
    };
    if header.volume > MAX_SAMPLE_VOLUME {
        let vol_warn = OutOfRangeSampleVolume::new(header.volume)
            .unwrap_or_else(|_| panic!("volume > 64 satisfies OutOfRangeSampleVolume"));
        warnings.push(ParseWarning::SampleVolumeOutOfRange {
            what: sample_part,
            volume: vol_warn,
        });
    }

    let bytes_per_frame: u32 = if is_16_bit { 2 } else { 1 };
    let loop_type = header.type_ & SAMPLE_LOOP_TYPE_MASK;
    let stated_frames = header.bytes / bytes_per_frame;
    let loop_start = header.loop_start / bytes_per_frame;
    let stated_loop_length = header.loop_length / bytes_per_frame;
    let end_sum = u64::from(loop_start).saturating_add(u64::from(stated_loop_length));
    if loop_type != LOOP_NONE_BITS
        && (end_sum > u64::from(stated_frames) || stated_loop_length < MIN_LOOP_FRAMES)
    {
        let raw_loop_len = InvalidSampleLoopLength::new(i64::from(header.loop_length))
            .unwrap_or_else(|_| panic!("u32 fits in InvalidSampleLoopLength"));
        warnings.push(ParseWarning::SampleLoopOutOfRange {
            what: sample_part,
            loop_name: LoopName::Loop,
            loop_start: header.loop_start,
            loop_length: raw_loop_len,
        });
    }

    let data_frames = u32::try_from(data.len()).unwrap_or(u32::MAX);
    let loop_length = stated_loop_length.min(data_frames.saturating_sub(loop_start));
    let loop_ = if loop_type == LOOP_NONE_BITS || loop_length < MIN_LOOP_FRAMES {
        SampleLoop::None
    } else {
        let end = loop_start.saturating_add(loop_length);
        loop_within(loop_start, end, end, loop_type != LOOP_FORWARD_BITS)
    };

    let volume = SampleVolume::new(f64::from(header.volume.min(MAX_SAMPLE_VOLUME)))
        .unwrap_or_else(|_| panic!("clamped volume <= 64"));
    Sample::new(SampleParts {
        name: header.name.into_boxed_str(),
        data,
        right_data: None,
        opl: None,
        loop_,
        volume,
        panning: Some(header.panning),
        tuning: Tuning::Relative {
            relative_note: header.relative_note,
            finetune: header.finetune,
        },
    })
    .unwrap_or_else(|_| panic!("decoded XM sample satisfies Sample::new"))
}

fn decode_deltas_8(stored: &[u8]) -> Box<[f32]> {
    const SCALE_8: f32 = 1.0_f32 / 128.0_f32;
    let mut frames = vec![0.0_f32; stored.len()];
    let mut level: i8 = 0;
    for (dst, &byte) in frames.iter_mut().zip(stored) {
        level = level.wrapping_add(i8::from_le_bytes([byte]));
        *dst = f32::from(level) * SCALE_8;
    }
    frames.into_boxed_slice()
}

fn decode_deltas_16(stored: &[u8]) -> Box<[f32]> {
    const SCALE_16: f32 = 1.0_f32 / 32_768.0_f32;
    let mut frames = vec![0.0_f32; stored.len() / 2];
    let mut level: i16 = 0;
    for (dst, pair) in frames.iter_mut().zip(stored.chunks_exact(2)) {
        let lo = pair.first().copied().unwrap_or(0);
        let hi = pair.get(1).copied().unwrap_or(0);
        level = level.wrapping_add(i16::from_le_bytes([lo, hi]));
        *dst = f32::from(level) * SCALE_16;
    }
    frames.into_boxed_slice()
}
