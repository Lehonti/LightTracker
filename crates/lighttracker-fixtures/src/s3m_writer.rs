use lighttracker_engine::{
    CELL_BYTES, CellField, CommandsSet, Effect, Instrument, KEY_OFF_NOTE, Module, OPL_PATCH_BYTES,
    PAN64_FIRST, ParseWarning, Pattern, PeriodLimits, S3M_SIGNATURE, Sample, SampleLoop, Tuning,
    UNPLAYED_LETTER_BASE, VolumeCommand, VolumeSlideTiming, volume_command_of,
};

use crate::commands::{letter_code, s3m_letter_of};
pub use crate::primitives::ByteWriter;
use crate::primitives::{
    f64_to_usize_trunc, low_u8_usize, low_u16_usize, low_u32_usize, round_i32, round_u8_wrap,
    trunc_i32,
};
use crate::song::verify_written_module;

pub const S3M_TRACKER_SHARED: &str = "Scream Tracker 3.20";
pub const S3M_TRACKER_PER_EFFECT: &str = "Imago Orpheus 1.00";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct S3mTrackers {
    pub shared: &'static str,
    pub per_effect: &'static str,
}

pub const S3M_TRACKERS: S3mTrackers = S3mTrackers {
    shared: S3M_TRACKER_SHARED,
    per_effect: S3M_TRACKER_PER_EFFECT,
};

const SIGNATURE_AT: usize = 44;
const HEADER_BYTES: usize = 96;
const TITLE_BYTES: usize = 28;
const AT_ORDER_COUNT: usize = 32;
const AT_CHANNELS: usize = 64;
const FILE_TYPE: u8 = 0x10;
const CHANNEL_SLOTS: usize = 32;
const PARAGRAPH: usize = 16;
const PAN_TABLE: u8 = 0xfc;
const PAN_SET: u8 = 0x20;
const SAMPLE_FORMAT_UNSIGNED: u16 = 2;
const MOD_RANGE_LIMITS: u16 = 0x10;
const FAST_SLIDES: u16 = 0x40;
const STEREO: u8 = 0x80;
const CHANNEL_UNUSED: u8 = 0xff;
const ORDER_END: u8 = 255;
const INSTRUMENT_HEADER_BYTES: usize = 80;
const INST_AT_DATA: usize = 13;
const INST_AT_OPL: usize = 16;
const INST_AT_VOLUME: usize = 28;
const INST_AT_FLAGS: usize = 31;
const INST_AT_RATE: usize = 32;
const INST_AT_GUS: usize = 40;
const INST_AT_NAME: usize = 48;
const INSTRUMENT_NAME_BYTES: usize = 28;
const INSTRUMENT_TYPE_EMPTY: u8 = 0;
const INSTRUMENT_TYPE_SAMPLE: u8 = 1;
const INSTRUMENT_TYPE_OPL_MELODY: u8 = 2;
const INSTRUMENT_SIGNATURE: &str = "SCRS";
const OPL_SIGNATURE: &str = "SCRI";
const SAMPLE_LOOP: u8 = 1;
const SAMPLE_STEREO: u8 = 2;
const SAMPLE_16_BIT: u8 = 4;
const PATTERN_ROWS: usize = 64;
const CELL_CHANNEL: u8 = 0x1f;
const CELL_NOTE: u8 = 0x20;
const CELL_VOLUME: u8 = 0x40;
const CELL_EFFECT: u8 = 0x80;
const NOTE_CUT: u8 = 254;
const NOTE_NONE: u8 = 255;
const ST3_20: u16 = 0x1320;
const IMAGO_ORPHEUS: u16 = 0x2100;

// ST3.20 writes 16/24/32; 0 signals ModPlug Tracker rules.
const ULTRA_CLICK: u8 = 16;
// Master volume 48 = amplification 1.0.
const MASTER_VOLUME_OF_ONE: f64 = 48.0;
const UNSIGNED_ZERO_8: i32 = 0x80;
const UNSIGNED_ZERO_16: i32 = 0x8000;
const STEPS_8: i32 = 128;
const STEPS_16: i32 = 32_768;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Depth {
    Bits8,
    Bits16,
}

struct EncodedSample {
    bytes: Vec<u8>,
    depth: Depth,
    is_stereo: bool,
}

/// Serializes and round-trip verifies an S3M file with zero warnings.
///
/// # Errors
/// Fails if `parse_module` rejects, warns on, or differs from `module`.
pub fn write_s3m(module: &Module) -> Result<Vec<u8>, String> {
    write_s3m_with_warnings(module, &[])
}

/// Serializes and round-trip verifies an S3M file expecting exactly `warned`.
///
/// # Errors
/// Fails if `parse_module` rejects, warnings mismatch, or fields differ from `module`.
pub fn write_s3m_with_warnings(
    module: &Module,
    warned: &[ParseWarning],
) -> Result<Vec<u8>, String> {
    let bytes = lay_out_s3m(module)?;
    verify_written_module("writeS3m", "S3M", &bytes, module, warned)?;
    Ok(bytes)
}

/// Serializes S3M bytes without round-trip verification.
///
/// # Errors
/// Fails if internal section offsets fall out of order.
pub fn lay_out_s3m(module: &Module) -> Result<Vec<u8>, String> {
    let mut writer = ByteWriter::cp437();
    // ST3 order list ends with 0xFF and is padded to even length.
    let mut orders = module.orders().to_vec();
    orders.push(ORDER_END);
    if !orders.len().is_multiple_of(2) {
        orders.push(ORDER_END);
    }

    let tables_at = HEADER_BYTES;
    let instruments_at = paragraph_after(
        tables_at
            + orders.len()
            + 2 * (module.instruments().len() + module.patterns().len())
            + CHANNEL_SLOTS,
    );
    let patterns_at = instruments_at + module.instruments().len() * INSTRUMENT_HEADER_BYTES;
    let packed: Vec<Vec<u8>> = module
        .patterns()
        .iter()
        .map(|pattern| pack_pattern(pattern, module.channels().get()))
        .collect();
    let mut pattern_offsets = Vec::with_capacity(packed.len());
    let mut at = patterns_at;
    for pattern in &packed {
        pattern_offsets.push(at);
        at = paragraph_after(at + pattern.len());
    }
    let samples: Vec<EncodedSample> = module.instruments().iter().map(sample_data).collect();
    let mut data_offsets = Vec::with_capacity(samples.len());
    for data in &samples {
        data_offsets.push(at);
        at = paragraph_after(at + data.bytes.len());
    }

    write_header(&mut writer, module, orders.len())?;
    writer.bytes(&orders, orders.len());
    for index in 0..module.instruments().len() {
        writer.u16_le(low_u16_usize(
            (instruments_at + index * INSTRUMENT_HEADER_BYTES) / PARAGRAPH,
        ));
    }
    for &offset in &pattern_offsets {
        writer.u16_le(low_u16_usize(offset / PARAGRAPH));
    }
    let pans = pan_table(module);
    writer.bytes(&pans, CHANNEL_SLOTS);
    writer.zeros_to(instruments_at)?;
    for (index, instrument) in module.instruments().iter().enumerate() {
        let data = samples
            .get(index)
            .ok_or_else(|| String::from("every instrument has its data"))?;
        let data_at = data_offsets.get(index).copied().unwrap_or(0);
        write_instrument_header(&mut writer, instrument, data, data_at)?;
    }
    for (index, pattern) in packed.iter().enumerate() {
        let offset = pattern_offsets.get(index).copied().unwrap_or(0);
        writer.zeros_to(offset)?;
        writer.bytes(pattern, pattern.len());
    }
    for (index, data) in samples.iter().enumerate() {
        let offset = data_offsets.get(index).copied().unwrap_or(0);
        writer.zeros_to(offset)?;
        writer.bytes(&data.bytes, data.bytes.len());
    }
    Ok(writer.into_bytes())
}

const fn paragraph_after(offset: usize) -> usize {
    offset.div_ceil(PARAGRAPH) * PARAGRAPH
}

fn trunc_u8_wrap(value: f64) -> u8 {
    u8::try_from(trunc_i32(value).rem_euclid(256)).unwrap_or(0)
}

fn write_header(
    writer: &mut ByteWriter,
    module: &Module,
    order_count: usize,
) -> Result<(), String> {
    let mut header = ByteWriter::cp437();
    header.text(module.title(), TITLE_BYTES);
    header.u8(0x1a);
    header.u8(FILE_TYPE);
    header.zeros_to(AT_ORDER_COUNT)?;
    header.u16_le(low_u16_usize(order_count));
    header.u16_le(low_u16_usize(module.instruments().len()));
    header.u16_le(low_u16_usize(module.patterns().len()));
    let flags = (if module.rules().period_limits == PeriodLimits::ModRange {
        MOD_RANGE_LIMITS
    } else {
        0
    }) | (if module.rules().volume_slides == VolumeSlideTiming::EveryTick {
        FAST_SLIDES
    } else {
        0
    });
    header.u16_le(flags);
    header.u16_le(if module.tracker() == S3M_TRACKERS.per_effect {
        IMAGO_ORPHEUS
    } else {
        ST3_20
    });
    header.u16_le(SAMPLE_FORMAT_UNSIGNED);
    header.zeros_to(SIGNATURE_AT)?;
    header.raw(S3M_SIGNATURE);
    header.u8(module.global_volume().get());
    header.u8(module.default_speed().get());
    header.u8(trunc_u8_wrap(module.default_tempo().get()));
    let master = round_u8_wrap(module.amplification().get() * MASTER_VOLUME_OF_ONE) | STEREO;
    header.u8(master);
    header.u8(ULTRA_CLICK);
    header.u8(PAN_TABLE);
    header.zeros_to(AT_CHANNELS)?;
    // Channel settings encode L (0..7) or R (8..15); pan table overrides them.
    let mut settings = [CHANNEL_UNUSED; CHANNEL_SLOTS];
    let channel_count = usize::from(module.channels().get());
    let pans = module.channel_pans();
    for (channel, slot) in settings.iter_mut().enumerate().take(channel_count) {
        let pan_val = pans.and_then(|p| p.get(channel)).map_or(0.0, |p| p.get());
        let side: u8 = if pan_val >= 128.0 { 8 } else { 0 };
        *slot = side + low_u8_usize(channel % 8);
    }
    header.bytes(&settings, CHANNEL_SLOTS);
    writer.bytes(header.as_slice(), HEADER_BYTES);
    Ok(())
}

fn pan_table(module: &Module) -> [u8; CHANNEL_SLOTS] {
    let mut table = [0_u8; CHANNEL_SLOTS];
    let Some(pans) = module.channel_pans() else {
        return table;
    };
    for (slot, pan) in table.iter_mut().zip(pans.iter()) {
        let step = f64_to_usize_trunc((pan.get() / 17.0).floor()).min(15);
        *slot = PAN_SET | low_u8_usize(step);
    }
    table
}

fn is_8_bit_frame(frame: f32) -> bool {
    if frame.to_bits() == (-0.0_f32).to_bits() {
        return false;
    }
    let scaled = f64::from(frame) * f64::from(STEPS_8);
    scaled.is_finite() && scaled.fract().to_bits() == 0.0_f64.to_bits()
}

// Unsigned PCM: 8-bit if all frames fit 8-bit (no -0), else 16-bit.
fn sample_data(instrument: &Instrument) -> EncodedSample {
    let sample = instrument.samples().first();
    if sample.and_then(Sample::opl).is_some() {
        return EncodedSample {
            bytes: Vec::new(),
            depth: Depth::Bits8,
            is_stereo: false,
        };
    }
    let data: &[f32] = sample.map_or(&[], Sample::data);
    let right_data = sample.and_then(Sample::right_data);
    let is_stereo = right_data.is_some_and(|r| r.len() == data.len() && !data.is_empty());
    let fits_8 = data.iter().copied().all(is_8_bit_frame)
        && right_data.is_none_or(|r| r.iter().copied().all(is_8_bit_frame));
    let depth = if fits_8 { Depth::Bits8 } else { Depth::Bits16 };
    let mut out = ByteWriter::cp437();
    let write_channel = |writer: &mut ByteWriter, frames: &[f32]| {
        for &level in frames {
            match depth {
                Depth::Bits8 => {
                    let stored = round_i32(f64::from(level) * f64::from(STEPS_8))
                        .wrapping_add(UNSIGNED_ZERO_8);
                    writer.u8(u8::try_from(stored.rem_euclid(256)).unwrap_or(0));
                }
                Depth::Bits16 => {
                    let stored = round_i32(f64::from(level) * f64::from(STEPS_16))
                        .wrapping_add(UNSIGNED_ZERO_16);
                    writer.u16_le(u16::try_from(stored.rem_euclid(65_536)).unwrap_or(0));
                }
            }
        }
    };
    write_channel(&mut out, data);
    if is_stereo && let Some(right) = right_data {
        write_channel(&mut out, right);
    }
    EncodedSample {
        bytes: out.into_bytes(),
        depth,
        is_stereo,
    }
}

fn middle_c_rate_u32(sample: &Sample) -> u32 {
    match sample.tuning() {
        Tuning::MiddleC { rate } => low_u32_usize(f64_to_usize_trunc(rate.get())),
        Tuning::Relative { .. } => 0,
    }
}

fn write_instrument_header(
    writer: &mut ByteWriter,
    instrument: &Instrument,
    data: &EncodedSample,
    data_at: usize,
) -> Result<(), String> {
    let sample = instrument.samples().first();
    let mut header = ByteWriter::cp437();
    if let Some(sample) = sample
        && let Some(opl) = sample.opl()
        && sample.data().is_empty()
        && sample.right_data().is_none()
        && sample.loop_() == SampleLoop::None
    {
        header.u8(INSTRUMENT_TYPE_OPL_MELODY);
        header.zeros_to(INST_AT_OPL)?;
        header.bytes(opl, OPL_PATCH_BYTES);
        header.zeros_to(INST_AT_VOLUME)?;
        header.u8(trunc_u8_wrap(sample.volume().get()));
        header.zeros_to(INST_AT_RATE)?;
        header.u32_le(middle_c_rate_u32(sample));
        header.zeros_to(INST_AT_NAME)?;
        header.text(instrument.name(), INSTRUMENT_NAME_BYTES);
        header.text(OPL_SIGNATURE, OPL_SIGNATURE.len());
        writer.bytes(header.as_slice(), INSTRUMENT_HEADER_BYTES);
        return Ok(());
    }
    let frames = sample.map_or(0, |s| s.data().len());
    header.u8(if frames > 0 {
        INSTRUMENT_TYPE_SAMPLE
    } else {
        INSTRUMENT_TYPE_EMPTY
    });
    header.zeros_to(INST_AT_DATA)?;
    let paragraph = data_at / PARAGRAPH;
    header.u8(low_u8_usize(paragraph >> 16));
    header.u16_le(low_u16_usize(paragraph & 0xffff));
    let (loops, loop_start, loop_length) = match sample.map(Sample::loop_) {
        Some(SampleLoop::Forward(span) | SampleLoop::PingPong(span)) => {
            (true, span.start(), span.length().get())
        }
        Some(SampleLoop::None) | None => (false, 0_u32, 0_u32),
    };
    header.u32_le(low_u32_usize(frames));
    header.u32_le(loop_start);
    header.u32_le(loop_start.wrapping_add(loop_length));
    header.u8(sample.map_or(0, |s| trunc_u8_wrap(s.volume().get())));
    header.zeros_to(INST_AT_FLAGS)?;
    let depth_flag = match data.depth {
        Depth::Bits8 => 0,
        Depth::Bits16 => SAMPLE_16_BIT,
    };
    header.u8((if loops { SAMPLE_LOOP } else { 0 })
        | (if data.is_stereo { SAMPLE_STEREO } else { 0 })
        | depth_flag);
    header.u32_le(sample.map_or(0, middle_c_rate_u32));
    header.zeros_to(INST_AT_GUS)?;
    // ST3 PCM driver marks in-use samples with GUS address 1.
    header.u16_le(if frames > 0 { 1 } else { 0 });
    header.zeros_to(INST_AT_NAME)?;
    header.text(instrument.name(), INSTRUMENT_NAME_BYTES);
    header.text(INSTRUMENT_SIGNATURE, INSTRUMENT_SIGNATURE.len());
    writer.bytes(header.as_slice(), INSTRUMENT_HEADER_BYTES);
    Ok(())
}

fn pack_pattern(pattern: &Pattern, channels: u8) -> Vec<u8> {
    let mut body = ByteWriter::cp437();
    let rows = usize::from(pattern.rows().get()).min(PATTERN_ROWS);
    let chan_usize = usize::from(channels);
    let cells = pattern.cells();
    for row in 0..rows {
        for channel in 0..chan_usize {
            let at =
                (row.saturating_mul(chan_usize).saturating_add(channel)).saturating_mul(CELL_BYTES);
            let note = cells
                .get(at + CellField::Note.offset())
                .copied()
                .unwrap_or(0);
            let instrument = cells
                .get(at + CellField::Instrument.offset())
                .copied()
                .unwrap_or(0);
            let volume = cells
                .get(at + CellField::Volume.offset())
                .copied()
                .unwrap_or(0);
            let effect = cells
                .get(at + CellField::Effect.offset())
                .copied()
                .unwrap_or(0);
            let parameter = cells
                .get(at + CellField::Parameter.offset())
                .copied()
                .unwrap_or(0);
            // ParameterOnly -> command byte 0; unplayed letters -> 1..=26.
            let code: Option<u8> = if let Some(letter) = s3m_letter_of(effect) {
                Some(letter_code(letter))
            } else if effect == Effect::ParameterOnly.as_u8() {
                Some(0)
            } else if effect > UNPLAYED_LETTER_BASE && effect <= UNPLAYED_LETTER_BASE + 26 {
                Some(effect - UNPLAYED_LETTER_BASE)
            } else {
                None
            };
            let has_note = note != 0 || instrument != 0;
            let has_volume = volume != 0;
            let has_effect = code.is_some();
            if !has_note && !has_volume && !has_effect {
                continue;
            }
            let info = (low_u8_usize(channel) & CELL_CHANNEL)
                | (if has_note { CELL_NOTE } else { 0 })
                | (if has_volume { CELL_VOLUME } else { 0 })
                | (if has_effect { CELL_EFFECT } else { 0 });
            body.u8(info);
            if has_note {
                let encoded_note = if note == 0 {
                    NOTE_NONE
                } else if note == KEY_OFF_NOTE {
                    NOTE_CUT
                } else {
                    let zero_based = note - 1;
                    ((zero_based / 12).wrapping_shl(4)) | (zero_based % 12)
                };
                body.u8(encoded_note);
                body.u8(instrument);
            }
            if has_volume {
                body.u8(volume_byte(volume));
            }
            if let Some(effect_code) = code {
                body.u8(effect_code);
                body.u8(parameter);
            }
        }
        body.u8(0);
    }
    let body_bytes = body.into_bytes();
    let mut packed = ByteWriter::cp437();
    packed.u16_le(low_u16_usize(body_bytes.len().saturating_add(2)));
    packed.raw(&body_bytes);
    packed.into_bytes()
}

// 0..=64 volume, or 128..=192 OpenMPT 65-step pan.
fn volume_byte(volume: u8) -> u8 {
    match volume_command_of(volume, CommandsSet::Extended) {
        Some(VolumeCommand::SetVolume) => volume.wrapping_sub(VolumeCommand::SetVolume.as_u8()),
        Some(VolumeCommand::SetPan64) => 128_u8.wrapping_add(volume.wrapping_sub(PAN64_FIRST)),
        Some(
            VolumeCommand::SlideDown
            | VolumeCommand::SlideUp
            | VolumeCommand::FineDown
            | VolumeCommand::FineUp
            | VolumeCommand::VibratoSpeed
            | VolumeCommand::VibratoDepth
            | VolumeCommand::SetPan
            | VolumeCommand::PanSlideLeft
            | VolumeCommand::PanSlideRight
            | VolumeCommand::TonePorta,
        )
        | None => 128_u8.wrapping_add(volume & 63),
    }
}
