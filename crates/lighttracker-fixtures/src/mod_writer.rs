use lighttracker_engine::{
    CELL_BYTES, CellField, Instrument, LoopKind, Module, PROTRACKER_FIRST_NOTE, PROTRACKER_PERIODS,
    Pattern, Sample, SampleLoop, Tuning, outside_protracker_mode_rules,
};

use crate::charsets::{Charset, encode_text};
use crate::commands::{MOD_SIGNATURES, mod_file_command_of};
use crate::primitives::{low_u8_usize, low_u16_usize, round_u8_wrap, trunc_i32};
use crate::song::verify_written_module;

const CHANNELS: usize = 4;
const ORDER_SLOTS: usize = 128;
const PATTERN_ROWS: usize = 64;
const SAMPLE_NAME_BYTES: usize = 22;
const SAMPLE_SLOTS: usize = 31;
const TITLE_BYTES: usize = 20;

const PROTRACKER_RESTART: u8 = 0x7f;
// 'M.K.' covers 0..64 patterns; >64 requires 'M!K!'.
const MOST_MK_PATTERNS: usize = 64;
const STEPS: f64 = 128.0;

/// Serializes and round-trip verifies a ProTracker MOD (`'M.K.'`, or `'M!K!'` past 64 patterns).
///
/// # Errors
/// Fails if `parse_module` rejects, warns on, or differs from `module`.
pub fn write_mod(module: &Module) -> Result<Vec<u8>, String> {
    let bytes = lay_out(module);
    verify_written_module("writeMod", "MOD", &bytes, module, &[])?;
    Ok(bytes)
}

fn word_usize(value: usize) -> [u8; 2] {
    low_u16_usize(value).to_be_bytes()
}

fn word_u32(value: u32) -> [u8; 2] {
    u16::try_from(value & 0xffff).unwrap_or(0).to_be_bytes()
}

fn text_bytes(text: &str, length: usize) -> Vec<u8> {
    encode_text(text, length, Charset::ProTrackerLatin1)
}

fn lay_out(module: &Module) -> Vec<u8> {
    let mut out = Vec::with_capacity(1084 + module.patterns().len() * PATTERN_ROWS * CHANNELS * 4);
    out.extend_from_slice(&text_bytes(module.title(), TITLE_BYTES));

    let samples: Vec<Vec<u8>> = module.instruments().iter().map(sample_data).collect();
    let zero_loop_slot = if module.rules() == outside_protracker_mode_rules() {
        zero_loop_slot_of(module)
    } else {
        None
    };

    for slot in 0..SAMPLE_SLOTS {
        if let Some(instrument) = module.instruments().get(slot) {
            out.extend_from_slice(&sample_header(instrument, zero_loop_slot == Some(slot)));
        } else {
            out.resize(out.len().saturating_add(30), 0);
        }
    }

    out.push(low_u8_usize(module.orders().len()));
    let restart = if module.restart_order() == 0 {
        PROTRACKER_RESTART
    } else {
        u8::try_from(module.restart_order() & 0xff).unwrap_or(0)
    };
    out.push(restart);

    // Slot past song_length names the last pattern so unreferenced patterns are still parsed.
    let order_count = module.orders().len();
    let last_pattern = low_u8_usize(module.patterns().len().wrapping_sub(1));
    for slot in 0..ORDER_SLOTS {
        let entry = module
            .orders()
            .get(slot)
            .copied()
            .unwrap_or(if slot == order_count { last_pattern } else { 0 });
        out.push(entry);
    }

    let signature = if module.patterns().len() > MOST_MK_PATTERNS {
        MOD_SIGNATURES.get(1).copied().unwrap_or("M!K!")
    } else {
        MOD_SIGNATURES.first().copied().unwrap_or("M.K.")
    };
    out.extend_from_slice(&text_bytes(signature, signature.len()));

    let mod_channels = usize::from(module.channels().get());
    for pattern in module.patterns() {
        out.extend_from_slice(&pattern_bytes(pattern, mod_channels));
    }
    for data in &samples {
        out.extend_from_slice(data);
    }
    out
}

fn pattern_bytes(pattern: &Pattern, channels: usize) -> Vec<u8> {
    let mut out = vec![0_u8; PATTERN_ROWS * CHANNELS * 4];
    let rows = usize::from(pattern.rows().get()).min(PATTERN_ROWS);
    let ch_limit = channels.min(CHANNELS);
    let cells = pattern.cells();

    for row in 0..rows {
        for channel in 0..ch_limit {
            let at = (row * channels + channel) * CELL_BYTES;
            let note = cells
                .get(at + CellField::Note.offset())
                .copied()
                .unwrap_or(0);
            let instrument = cells
                .get(at + CellField::Instrument.offset())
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

            let period = if note == 0 {
                0_u16
            } else {
                note.checked_sub(PROTRACKER_FIRST_NOTE)
                    .and_then(|idx| PROTRACKER_PERIODS.get(usize::from(idx)).copied())
                    .unwrap_or(0)
            };
            let (nibble, stored_param) = if effect == 0 && parameter == 0 {
                (0_u8, 0_u8)
            } else {
                mod_file_command_of(effect, parameter).unwrap_or((0, parameter))
            };

            let cell = (row * CHANNELS + channel) * 4;
            if let Some(slot) = out.get_mut(cell..cell + 4) {
                let hi_period = u8::try_from((period >> 8) & 0x0f).unwrap_or(0);
                let lo_period = u8::try_from(period & 0xff).unwrap_or(0);
                slot.copy_from_slice(&[
                    (instrument & 0x10) | hi_period,
                    lo_period,
                    ((instrument & 0x0f) << 4) | nibble,
                    stored_param,
                ]);
            }
        }
    }
    out
}

// Signed 8-bit PCM; odd counts padded with one zero byte to whole words.
fn sample_data(instrument: &Instrument) -> Vec<u8> {
    let data: &[f32] = instrument.samples().first().map_or(&[], Sample::data);
    let mut levels: Vec<u8> = data
        .iter()
        .map(|&level| round_u8_wrap(f64::from(level) * STEPS))
        .collect();
    if !levels.len().is_multiple_of(2) {
        levels.push(0);
    }
    levels
}

// Loop length 1 word = no loop in ProTracker (0 triggers non-ProTracker mode).
fn sample_header(instrument: &Instrument, states_zero_loop: bool) -> Vec<u8> {
    let sample = instrument.samples().first();
    let (loop_start_words, loop_len_words) = match sample.map(Sample::loop_) {
        Some(SampleLoop::Forward(span) | SampleLoop::PingPong(span)) => {
            (span.start() / 2, span.length().get() / 2)
        }
        Some(SampleLoop::None) | None => (0, if states_zero_loop { 0 } else { 1 }),
    };
    let eighths = match sample.map(Sample::tuning) {
        Some(Tuning::Relative {
            relative_note,
            finetune,
        }) => trunc_i32(f64::from(relative_note) * 8.0 + f64::from(finetune) / 16.0),
        Some(Tuning::MiddleC { .. }) | None => 0,
    };
    let finetune_nibble = u8::try_from(eighths.rem_euclid(16)).unwrap_or(0);
    let volume = sample.map_or(0_u8, |s| {
        u8::try_from(trunc_i32(s.volume().get()).rem_euclid(256)).unwrap_or(0)
    });
    let words = sample.map_or(0, |s| s.data().len().div_ceil(2));
    // Empty sample with zero loop declares 1 word (reads as empty, 0 PCM bytes) to trigger non-ProTracker mode.
    let stated_words = if states_zero_loop && words == 0 {
        1
    } else {
        words
    };

    let mut header = Vec::with_capacity(30);
    header.extend_from_slice(&text_bytes(instrument.name(), SAMPLE_NAME_BYTES));
    header.extend_from_slice(&word_usize(stated_words));
    header.push(finetune_nibble);
    header.push(volume);
    header.extend_from_slice(&word_u32(loop_start_words));
    header.extend_from_slice(&word_u32(loop_len_words));
    header
}

// First unlooped non-empty sample (else first empty) gets loop_len=0 to signal non-ProTracker mode.
fn zero_loop_slot_of(module: &Module) -> Option<usize> {
    let with_frames = module.instruments().iter().position(|inst| {
        inst.samples()
            .first()
            .is_some_and(|s| s.loop_().kind() == LoopKind::None && !s.data().is_empty())
    });
    if with_frames.is_some() {
        return with_frames;
    }
    module
        .instruments()
        .iter()
        .position(|inst| inst.samples().first().is_none_or(|s| s.data().is_empty()))
}
