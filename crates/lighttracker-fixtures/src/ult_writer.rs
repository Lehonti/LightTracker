use lighttracker_engine::{
    CELL_BYTES, CellField, CommandsSet, Effect, Instrument, Module, PAN64_FIRST, Pattern, Sample,
    SampleLoop, St3Extended, Tuning, ULT_SIGNATURE, VolumeCommand, volume_command_of,
};

use crate::commands::ult_cmd;
use crate::primitives::{
    ByteWriter, f64_to_usize_trunc, fits_signed_8_bit, low_u8_usize, low_u16_usize, low_u32_usize,
    round_i32, round_u8_wrap, round_u16_wrap,
};
use crate::song::verify_written_module;

pub const ULT_TRACKER: &str = "UltraTracker 1.6";

pub const ULT_LAST_VERSION: u8 = 0x34;
pub const ULT_ORDER_SLOTS: usize = 256;
pub const ULT_PATTERN_ROWS: u16 = 64;
pub const ULT_REPEAT: u8 = 0xfc;
pub const ULT_SAMPLE_FLAG_16BIT: u8 = 4;
pub const ULT_SAMPLE_FLAG_LOOP: u8 = 8;
pub const ULT_SAMPLE_FLAG_PINGPONG: u8 = 16;
pub const ULT_SAMPLE_HEADER_BYTES_WITH_RATE: usize = 66;
pub const ULT_SAMPLE_HEADER_BYTES_WITHOUT_RATE: usize = 64;
pub const ULT_SAMPLE_NAME_BYTES: usize = 32;
pub const ULT_TITLE_BYTES: usize = 32;

// Engine note offset for ULT note 0 (C-4 = 49, ULT C-4 = 25).
const NOTE_OF_BYTE: u8 = 24;
const END_OF_ORDERS: u8 = 0xff;
const PATTERN_ROWS_USIZE: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Depth {
    Bits8,
    Bits16,
}

struct EncodedSample {
    bytes: Vec<u8>,
    depth: Depth,
}

// (nibble, parameter)
type Stored = (u8, u8);

// 300 stops a running ULT tone portamento and is dropped by the reader.
const STOP: Stored = (ult_cmd::TONE_PORTA, 0);
// ED0 occupies the effect slot without playing, stopping porta, or warning.
const NOOP_EFFECT: Stored = (ult_cmd::EXTENDED, ult_cmd::EXT_DELAY << 4);

struct Written {
    volume: u8,
    effect: u8,
    parameter: u8,
    stops: bool,
    keeps: bool,
}

/// Serializes and round-trip verifies an UltraTracker 1.6 (`V004`) file.
///
/// # Errors
/// Fails if `parse_module` rejects, warns on, or differs from `module`.
pub fn write_ult(module: &Module) -> Result<Vec<u8>, String> {
    let bytes = lay_out(module)?;
    verify_written_module("writeUlt", "ULT", &bytes, module, &[])?;
    Ok(bytes)
}

fn lay_out(module: &Module) -> Result<Vec<u8>, String> {
    let samples: Vec<EncodedSample> = module.instruments().iter().map(sample_data).collect();
    let mut writer = ByteWriter::cp437();
    writer.raw(ULT_SIGNATURE);
    writer.u8(ULT_LAST_VERSION);
    writer.text(module.title(), ULT_TITLE_BYTES);
    writer.u8(0); // message_lines
    writer.u8(low_u8_usize(module.instruments().len()));

    let mut address = 0_u32;
    for (instrument, data) in module.instruments().iter().zip(samples.iter()) {
        write_sample_header(&mut writer, instrument, data.depth, address)?;
        let frames = low_u32_usize(instrument.samples().first().map_or(0, |s| s.data().len()));
        address = address.wrapping_add(frames);
    }

    let mut orders = [END_OF_ORDERS; ULT_ORDER_SLOTS];
    for (dst, &src) in orders.iter_mut().zip(module.orders().iter()) {
        *dst = src;
    }
    writer.bytes(&orders, ULT_ORDER_SLOTS);

    let channels_u8 = module.channels().get();
    let channels = usize::from(channels_u8);
    writer.u8(channels_u8.wrapping_sub(1));
    writer.u8(low_u8_usize(module.patterns().len().wrapping_sub(1)));

    let channel_pans = module.channel_pans();
    for channel in 0..channels {
        let pan = channel_pans
            .and_then(|pans| pans.get(channel))
            .map_or(128.0, |p| p.get());
        writer.u8(pan_nibble(pan));
    }

    let events = events_of(module);
    for channel in 0..channels {
        for pattern in &events {
            let mut channel_rows = Vec::with_capacity(PATTERN_ROWS_USIZE);
            for row in 0..PATTERN_ROWS_USIZE {
                let ev = pattern
                    .get(row * channels + channel)
                    .copied()
                    .unwrap_or([0_u8; 5]);
                channel_rows.push(ev);
            }
            write_events(&mut writer, &channel_rows);
        }
    }

    for data in &samples {
        writer.raw(&data.bytes);
    }
    Ok(writer.into_bytes())
}

// Inverse of (16*x + 8) * 255 / 256.
fn pan_nibble(pan: f64) -> u8 {
    let rounded = round_i32(((pan * 256.0) / 255.0 - 8.0) / 16.0);
    u8::try_from(rounded.clamp(0, 15)).unwrap_or(0)
}

fn write_events(writer: &mut ByteWriter, events: &[[u8; 5]]) {
    let mut row = 0_usize;
    while let Some(&event) = events.get(row) {
        let mut run = 1_usize;
        while events
            .get(row.saturating_add(run))
            .is_some_and(|&next| next == event)
        {
            run += 1;
        }
        if run > 1 {
            writer.u8(ULT_REPEAT);
            writer.u8(low_u8_usize(run));
        }
        writer.raw(&event);
        row += run;
    }
}

// Inverts libopenmpt ULT postFix: blank 300 continues running porta; explicit 300 stops it.
fn porta_continues_after(
    module: &Module,
    channel: usize,
    from_pattern: usize,
    from_row: usize,
) -> bool {
    let channels = usize::from(module.channels().get());
    let patterns = module.patterns();
    for (p, pattern) in patterns.iter().enumerate().skip(from_pattern) {
        let cells = pattern.cells();
        let start_row = if p == from_pattern { from_row + 1 } else { 0 };
        for row in start_row..PATTERN_ROWS_USIZE {
            let at = (row * channels + channel) * CELL_BYTES;
            let note = cells
                .get(at + CellField::Note.offset())
                .copied()
                .unwrap_or(0);
            if note != 0 {
                return false;
            }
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
            if volume == 0 && effect == 0 && parameter == 0 {
                return false;
            }
            if effect == Effect::TonePorta.as_u8() {
                return parameter == 0;
            }
            if volume_command_of(volume, CommandsSet::Extended) == Some(VolumeCommand::TonePorta) {
                return (volume & 0x0f) == 0;
            }
        }
    }
    false
}

fn events_of(module: &Module) -> Vec<Vec<[u8; 5]>> {
    let channels = usize::from(module.channels().get());
    let mut running = vec![false; channels];
    let mut out = Vec::with_capacity(module.patterns().len());
    for (pattern_index, pattern) in module.patterns().iter().enumerate() {
        let total = PATTERN_ROWS_USIZE * channels;
        let mut pat_events = Vec::with_capacity(total);
        let cells = pattern.cells();
        for index in 0..total {
            let channel = index % channels;
            let row = index / channels;
            let at = index * CELL_BYTES;
            let note = cells
                .get(at + CellField::Note.offset())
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
            let is_effect_porta = effect == Effect::TonePorta.as_u8();
            let is_volume_porta =
                volume_command_of(volume, CommandsSet::Extended) == Some(VolumeCommand::TonePorta);
            let is_running = running.get(channel).copied().unwrap_or(false);
            if note == 0 && is_running {
                let is_max_set_volume = volume == VolumeCommand::SetVolume.as_u8() + 64
                    && effect == 0
                    && parameter == 0;
                let is_full = (volume != 0 && (effect != 0 || parameter != 0))
                    || (effect == Effect::SampleOffsetBy1024.as_u8()
                        && u16::from(parameter) * 4 > 0xff)
                    || is_max_set_volume;
                if !is_effect_porta && !is_volume_porta {
                    if is_full || porta_continues_after(module, channel, pattern_index, row) {
                        pat_events.push(event_of(
                            pattern,
                            index,
                            Written {
                                volume,
                                effect,
                                parameter,
                                stops: false,
                                keeps: true,
                            },
                        ));
                    } else {
                        if let Some(slot) = running.get_mut(channel) {
                            *slot = false;
                        }
                        pat_events.push(event_of(
                            pattern,
                            index,
                            Written {
                                volume,
                                effect,
                                parameter,
                                stops: true,
                                keeps: false,
                            },
                        ));
                    }
                    continue;
                }
                let blank_volume = is_volume_porta && (volume & 0x0f) == 0;
                let blank_effect = is_effect_porta && parameter == 0;
                let next_volume = if blank_volume { 0 } else { volume };
                let next_effect = if blank_effect { 0 } else { effect };
                let next_parameter = if blank_effect { 0 } else { parameter };
                let needs_noop_effect = blank_volume && next_effect == 0 && next_parameter == 0;
                pat_events.push(event_of(
                    pattern,
                    index,
                    Written {
                        volume: next_volume,
                        effect: next_effect,
                        parameter: next_parameter,
                        stops: false,
                        keeps: needs_noop_effect,
                    },
                ));
                continue;
            }
            if let Some(slot) = running.get_mut(channel) {
                *slot = is_effect_porta || is_volume_porta;
            }
            pat_events.push(event_of(
                pattern,
                index,
                Written {
                    volume,
                    effect,
                    parameter,
                    stops: false,
                    keeps: false,
                },
            ));
        }
        out.push(pat_events);
    }
    out
}

fn event_of(pattern: &Pattern, cell: usize, written: Written) -> [u8; 5] {
    let at = cell * CELL_BYTES;
    let cells = pattern.cells();
    let note = cells
        .get(at + CellField::Note.offset())
        .copied()
        .unwrap_or(0);
    let instrument = cells
        .get(at + CellField::Instrument.offset())
        .copied()
        .unwrap_or(0);
    let of_volume = stored_of_volume(written.volume);
    let of_effect = stored_of_effect(written.effect, written.parameter);
    let is_wide_offset = written.effect == Effect::SampleOffsetBy1024.as_u8()
        && u16::from(written.parameter) * 4 > 0xff;
    let mut commands: Vec<Stored> = Vec::with_capacity(2);
    if written.keeps && of_volume.is_empty() && of_effect.is_empty() {
        commands.push(NOOP_EFFECT);
    } else if written.volume == (VolumeCommand::TonePorta.as_u8() | 0x0f) && of_effect.len() == 1 {
        commands.extend(of_effect);
        commands.push((ult_cmd::TONE_PORTA, 0xf0));
    } else if !of_volume.is_empty() && of_effect.is_empty() {
        commands.extend(of_volume);
        commands.push(if written.stops { STOP } else { NOOP_EFFECT });
    } else if written.stops && of_volume.is_empty() {
        commands.push(STOP);
        commands.extend(of_effect);
    } else if written.keeps && !is_wide_offset && of_volume.is_empty() && of_effect.len() == 1 {
        commands.extend(of_effect);
        commands.push(NOOP_EFFECT);
    } else {
        commands.extend(of_volume);
        commands.extend(of_effect);
    }
    let first = commands.first().copied().unwrap_or((0, 0));
    let second = commands.get(1).copied().unwrap_or((0, 0));
    let note_byte = if note == 0 {
        0
    } else {
        note.wrapping_sub(NOTE_OF_BYTE)
    };
    [
        note_byte,
        instrument,
        second.0.wrapping_shl(4) | first.0,
        first.1,
        second.1,
    ]
}

fn stored_of_volume(volume: u8) -> Vec<Stored> {
    let value = volume & 0x0f;
    match volume_command_of(volume, CommandsSet::Extended) {
        Some(VolumeCommand::SetVolume) => {
            let scaled = (u16::from(volume - VolumeCommand::SetVolume.as_u8()) * 4).min(0xff);
            vec![(ult_cmd::SET_VOLUME, u8::try_from(scaled).unwrap_or(0xff))]
        }
        Some(VolumeCommand::SlideUp) => vec![(ult_cmd::VOLUME_SLIDE, value << 4)],
        Some(VolumeCommand::SlideDown) => vec![(ult_cmd::VOLUME_SLIDE, value)],
        Some(VolumeCommand::FineUp) => {
            vec![(
                ult_cmd::EXTENDED,
                (ult_cmd::EXT_FINE_VOLUME_UP << 4) | value,
            )]
        }
        Some(VolumeCommand::FineDown) => {
            vec![(
                ult_cmd::EXTENDED,
                (ult_cmd::EXT_FINE_VOLUME_DOWN << 4) | value,
            )]
        }
        Some(VolumeCommand::SetPan) => vec![(ult_cmd::PAN, value)],
        Some(VolumeCommand::SetPan64) => {
            let pan = round_i32((f64::from(volume - PAN64_FIRST) * 4.0) / 17.0).clamp(0, 15);
            vec![(ult_cmd::PAN, u8::try_from(pan).unwrap_or(0))]
        }
        Some(VolumeCommand::TonePorta) => vec![(ult_cmd::TONE_PORTA, value * 16)],
        Some(
            VolumeCommand::VibratoSpeed
            | VolumeCommand::VibratoDepth
            | VolumeCommand::PanSlideLeft
            | VolumeCommand::PanSlideRight,
        )
        | None => Vec::new(),
    }
}

// Plain 9xx (256-frame step) encodes as two ULT 9xx commands.
fn stored_of_effect(effect: u8, parameter: u8) -> Vec<Stored> {
    let nibble = |sub: u8| (sub << 4) | (parameter & 0x0f);
    match Effect::from_byte(effect) {
        Some(Effect::Arpeggio) => {
            if parameter == 0 {
                Vec::new()
            } else {
                vec![(ult_cmd::ARPEGGIO, parameter)]
            }
        }
        Some(Effect::PortaUpWithFine) => vec![(ult_cmd::PORTA_UP, parameter)],
        Some(Effect::PortaDownWithFine) => vec![(ult_cmd::PORTA_DOWN, parameter)],
        Some(Effect::TonePorta) => vec![(ult_cmd::TONE_PORTA, parameter)],
        Some(Effect::VibratoLeading) => vec![(ult_cmd::VIBRATO, parameter)],
        Some(Effect::VibratoLeadingVolumeSlide) => {
            let mut out = vec![(ult_cmd::VIBRATO, 0)];
            out.extend(stored_of_effect(
                Effect::VolumeSlideWithFine.as_u8(),
                parameter,
            ));
            out
        }
        Some(Effect::TremoloAcrossNotes) => vec![(ult_cmd::TREMOLO, parameter)],
        Some(Effect::SampleOffsetBy1024) => vec![(ult_cmd::SAMPLE_OFFSET, parameter)],
        Some(Effect::ExitLoop) => vec![(ult_cmd::SPECIAL, ult_cmd::SPECIAL_KEY_OFF)],
        Some(Effect::ReverseSampleOffset) => vec![
            (ult_cmd::SAMPLE_OFFSET, parameter),
            (ult_cmd::SPECIAL, ult_cmd::SPECIAL_BACKWARD),
        ],
        Some(Effect::SampleOffset) => {
            let both = u16::from(parameter) << 6;
            let lo = u8::try_from(both & 0xff).unwrap_or(0);
            let hi = u8::try_from(both >> 8).unwrap_or(0);
            vec![(ult_cmd::SAMPLE_OFFSET, lo), (ult_cmd::SAMPLE_OFFSET, hi)]
        }
        Some(Effect::VolumeSlideWithFine) => {
            if (parameter & 0x0f) == 0x0f && (parameter >> 4) != 0 {
                vec![(
                    ult_cmd::EXTENDED,
                    (ult_cmd::EXT_FINE_VOLUME_UP << 4) | (parameter >> 4),
                )]
            } else if (parameter >> 4) == 0x0f && (parameter & 0x0f) != 0 {
                vec![(ult_cmd::EXTENDED, nibble(ult_cmd::EXT_FINE_VOLUME_DOWN))]
            } else {
                vec![(ult_cmd::VOLUME_SLIDE, parameter)]
            }
        }
        Some(Effect::SetPan) => vec![(ult_cmd::PAN, round_u8_wrap(f64::from(parameter) / 17.0))],
        Some(Effect::SetVolumeOf256) => vec![(ult_cmd::SET_VOLUME, parameter)],
        Some(Effect::PatternBreak) => vec![(ult_cmd::PATTERN_BREAK, parameter)],
        Some(Effect::SetSpeed | Effect::SetTempo) => vec![(ult_cmd::SPEED_TEMPO, parameter)],
        Some(Effect::RetrigFromNote) => vec![(ult_cmd::EXTENDED, nibble(ult_cmd::EXT_RETRIG))],
        Some(Effect::ExtendedSt3) => {
            if parameter == 0x9f {
                vec![(ult_cmd::SPECIAL, ult_cmd::SPECIAL_BACKWARD)]
            } else if (parameter >> 4) == St3Extended::TickDelay.as_u8() {
                vec![(ult_cmd::EXTENDED, nibble(ult_cmd::EXT_TICK_DELAY))]
            } else {
                vec![(ult_cmd::EXTENDED, parameter)]
            }
        }
        Some(Effect::Extended) => vec![(ult_cmd::EXTENDED, parameter)],
        Some(_) | None => Vec::new(),
    }
}

// Signed PCM: 8-bit if all frames fit signed 8-bit (no -0), else 16-bit.
fn sample_data(instrument: &Instrument) -> EncodedSample {
    let Some(sample) = instrument.samples().first() else {
        return EncodedSample {
            bytes: Vec::new(),
            depth: Depth::Bits8,
        };
    };
    let data = sample.data();
    let fits_8 = data.iter().copied().all(fits_signed_8_bit);
    let depth = if fits_8 { Depth::Bits8 } else { Depth::Bits16 };
    match depth {
        Depth::Bits8 => {
            let mut bytes = Vec::with_capacity(data.len());
            for &level in data {
                bytes.push(round_u8_wrap(f64::from(level) * 128.0));
            }
            EncodedSample { bytes, depth }
        }
        Depth::Bits16 => {
            let mut bytes = Vec::with_capacity(data.len().saturating_mul(2));
            for &level in data {
                let stored = round_u16_wrap(f64::from(level) * 32_768.0);
                bytes.extend_from_slice(&stored.to_le_bytes());
            }
            EncodedSample { bytes, depth }
        }
    }
}

// Loop offsets are in bytes (even for 16-bit); addresses are in frames.
fn write_sample_header(
    writer: &mut ByteWriter,
    instrument: &Instrument,
    depth: Depth,
    address: u32,
) -> Result<(), String> {
    let sample = instrument.samples().first();
    let frames = low_u32_usize(sample.map_or(0, |s| s.data().len()));
    let frame_bytes: u32 = match depth {
        Depth::Bits8 => 1,
        Depth::Bits16 => 2,
    };
    let (loop_start, loop_end, loop_flags) = match sample.map(Sample::loop_) {
        Some(SampleLoop::Forward(span)) => (
            span.start().wrapping_mul(frame_bytes),
            span.end().wrapping_mul(frame_bytes),
            ULT_SAMPLE_FLAG_LOOP,
        ),
        Some(SampleLoop::PingPong(span)) => (
            span.start().wrapping_mul(frame_bytes),
            span.end().wrapping_mul(frame_bytes),
            ULT_SAMPLE_FLAG_LOOP | ULT_SAMPLE_FLAG_PINGPONG,
        ),
        Some(SampleLoop::None) | None => (0, 0, 0),
    };
    let volume = sample.map_or(64.0, |s| s.volume().get());
    let depth_flag = match depth {
        Depth::Bits8 => 0,
        Depth::Bits16 => ULT_SAMPLE_FLAG_16BIT,
    };
    let rate = match sample.map(Sample::tuning) {
        Some(Tuning::MiddleC { rate }) => low_u16_usize(f64_to_usize_trunc(rate.get())),
        Some(Tuning::Relative { .. }) | None => 0,
    };

    let mut header = ByteWriter::cp437();
    header.text(instrument.name(), ULT_SAMPLE_NAME_BYTES);
    header.zeros_to(ULT_SAMPLE_NAME_BYTES + 12)?;
    header.u32_le(loop_start);
    header.u32_le(loop_end);
    header.u32_le(address);
    header.u32_le(address.wrapping_add(frames));
    header.u8(round_u8_wrap(volume * 4.0));
    header.u8(depth_flag | loop_flags);
    header.u16_le(rate);
    header.u16_le(0);
    writer.bytes(header.as_slice(), ULT_SAMPLE_HEADER_BYTES_WITH_RATE);
    Ok(())
}
