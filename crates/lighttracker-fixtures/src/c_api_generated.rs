use std::collections::{BTreeMap, HashSet};
use std::num::NonZeroU8;
use std::path::Path;

use lighttracker_engine::{
    Effect, FrequencyModel, LoopKind, MIDDLE_C_RATE, ModuleFormat, PlaybackMode, READ_FORMATS,
    ScreamTrackerRuleOptions, Song, Tempo, fast_tracker_rules, scream_tracker_rules,
};
use sha2::{Digest, Sha256};

use crate::commands::{SIX69_COMMAND_NONE, STM_TRACKER_NAMES};
use crate::corpus::{corpus_entries, write_bytes_atomic};
use crate::far_writer::{
    FAR_CHANNELS, FarFile, FarFrames, FarLoop, FarPattern, FarSample, lay_out_far,
    note_cell as far_note_cell,
};
use crate::it_writer::{
    ItBits, ItCell, ItEnvelope, ItFlags, ItInstrument, ItLoop, ItPattern, ItSample, ItSong,
    write_it,
};
use crate::mod_song::{ModSong, mod_instrument_of, mod_song_of};
use crate::mod_writer::write_mod;
use crate::mtm_song::{MtmSong, mtm_instrument_of, mtm_song_of};
use crate::mtm_writer::write_mtm;
use crate::primitives::{XorShift32, build_pcm_levels, latin1_label, low_u32_usize, round_i32};
use crate::s3m_song::{
    S3mSong, note as s3m_note, s3m_instrument_of, s3m_song_of, volume_of as s3m_volume_of,
};
use crate::s3m_writer::{S3M_TRACKERS, write_s3m};
use crate::six69_writer::{
    Six69File, Six69Magic, Six69Pattern, Six69Sample, lay_out_six69, note_cell as six69_note_cell,
};
use crate::song::{instrument_of, pattern_of, sample_of, song_of, with_module_parts};
use crate::stm_song::{StmSong, stm_instrument_of, stm_note, stm_song_of};
use crate::stm_writer::write_stm;
use crate::ult_song::{UltSong, ult_instrument_of, ult_song_of};
use crate::ult_writer::write_ult;
use crate::xm_writer::write_xm;

const CONTAINER_MAGIC: &[u8; 5] = b"LTCG\x01";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteCApiGeneratedOptions {
    pub per_format: usize,
    pub seed: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteCApiGeneratedSummary {
    pub total_count: usize,
    pub per_format: usize,
    pub format_counts: BTreeMap<String, usize>,
    pub distinct_sha256_count: usize,
    pub corpus_overlap_count: usize,
}

fn sha256_digest(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

fn slice_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn next_u8_in(rng: &mut XorShift32, base: u8, limit: u32) -> u8 {
    let delta = u8::try_from(rng.next_bounded(limit)).unwrap_or(0);
    base.wrapping_add(delta)
}

fn next_u16_in(rng: &mut XorShift32, base: u16, limit: u32) -> u16 {
    let delta = u16::try_from(rng.next_bounded(limit)).unwrap_or(0);
    base.wrapping_add(delta)
}

fn ensure_non_silent_sample(rng: &mut XorShift32, frame_count: usize) -> Vec<f32> {
    let mut frames = build_pcm_levels(rng, frame_count, false);
    let has_energy = frames.iter().any(|&v| v.abs() >= 0.125);
    if !has_energy && let Some([first, second, ..]) = frames.get_mut(..) {
        *first = 0.75;
        *second = -0.75;
    }
    frames
}

fn generate_xm(
    rng: &mut XorShift32,
    index: usize,
    sample_frames: &[f32],
    title_seed: &str,
) -> Result<Vec<u8>, String> {
    let channels = next_u8_in(rng, 2, 3);
    let rows = next_u16_in(rng, 8, 16);
    let second_row = next_u16_in(rng, 2, u32::from(rows.saturating_sub(2).max(1)));
    let note0 = next_u8_in(rng, 25, 36);
    let vol0 = next_u8_in(rng, 0x20, 32);
    let note1 = next_u8_in(rng, 31, 36);
    let vol1 = next_u8_in(rng, 0x28, 24);
    let pattern = pattern_of(
        rows,
        channels,
        &[
            (0, 0, note0, 1, vol0, 0, 0),
            (second_row, 1, note1, 1, vol1, 0, 0),
        ],
    )?;
    let loop_kind = if index.is_multiple_of(3) {
        LoopKind::Forward
    } else if index % 3 == 1 {
        LoopKind::PingPong
    } else {
        LoopKind::None
    };
    let (loop_start, loop_len) = match loop_kind {
        LoopKind::None => (0_u32, 0_u32),
        LoopKind::Forward | LoopKind::PingPong => (
            4_u32,
            low_u32_usize(sample_frames.len().saturating_sub(8).max(4)),
        ),
    };
    let sample = sample_of(sample_frames, loop_kind, loop_start, loop_len)?;
    let base = song_of(
        channels,
        vec![pattern],
        vec![0],
        vec![instrument_of(vec![sample])?],
    )?;
    let default_speed_u8 = next_u8_in(rng, 1, 6);
    let default_tempo_f64 = f64::from(96_u32 + rng.next_bounded(120));
    let default_speed = NonZeroU8::new(default_speed_u8)
        .ok_or_else(|| String::from("generated XM speed must be non-zero"))?;
    let default_tempo = Tempo::new(default_tempo_f64).map_err(|e| e.to_string())?;
    let freq_model = if index.is_multiple_of(2) {
        FrequencyModel::Linear
    } else {
        FrequencyModel::Period
    };
    let module = with_module_parts(&base, |parts| {
        parts.rules = fast_tracker_rules(freq_model);
        parts.title = Box::from(slice_chars(title_seed, 20));
        parts.tracker = Box::from("FastTracker v2.00");
        parts.default_speed = default_speed;
        parts.default_tempo = default_tempo;
    })?;
    write_xm(&module)
}

fn generate_s3m(
    rng: &mut XorShift32,
    index: usize,
    sample_frames: &[f32],
    title_seed: &str,
) -> Result<Vec<u8>, String> {
    let channels = next_u8_in(rng, 2, 3);
    let break_row = next_u16_in(rng, 8, 20);
    let oct0 = next_u8_in(rng, 3, 2);
    let semi0 = next_u8_in(rng, 0, 12);
    let vol0 = next_u8_in(rng, 40, 24);
    let oct1 = next_u8_in(rng, 3, 2);
    let semi1 = next_u8_in(rng, 0, 12);
    let vol1 = next_u8_in(rng, 36, 24);
    let pattern = pattern_of(
        64,
        channels,
        &[
            (0, 0, s3m_note(oct0, semi0), 1, s3m_volume_of(vol0), 0, 0),
            (4, 1, s3m_note(oct1, semi1), 1, s3m_volume_of(vol1), 0, 0),
            (break_row, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
        ],
    )?;
    let inst_name = latin1_label(rng, 10);
    let inst = s3m_instrument_of(&inst_name, sample_frames, false, f64::from(MIDDLE_C_RATE))?;
    let pans: Vec<f64> = (0..usize::from(channels))
        .map(|_| f64::from(rng.next_bounded(16) * 17))
        .collect();
    let speed = next_u8_in(rng, 1, 6);
    let tempo = f64::from(96_u32 + rng.next_bounded(120));
    let base = s3m_song_of(S3mSong {
        patterns: vec![pattern],
        orders: vec![0],
        instruments: vec![inst],
        pans,
        speed,
        tempo,
    })?;
    let mod_range_limits = rng.next_bool();
    let fast_slides = rng.next_bool();
    let shared_memory = index.is_multiple_of(2);
    let module = with_module_parts(&base, |parts| {
        parts.title = Box::from(slice_chars(title_seed, 27));
        parts.tracker = Box::from(if shared_memory {
            S3M_TRACKERS.shared
        } else {
            S3M_TRACKERS.per_effect
        });
        parts.rules = scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits,
            fast_slides,
            shared_memory,
            swaps_sample: shared_memory,
        });
    })?;
    write_s3m(&module)
}

fn generate_mtm(
    rng: &mut XorShift32,
    sample_frames: &[f32],
    title_seed: &str,
) -> Result<Vec<u8>, String> {
    let channels = next_u8_in(rng, 2, 3);
    let break_row = next_u16_in(rng, 8, 20);
    let speed_val = next_u8_in(rng, 2, 5);
    let note0 = next_u8_in(rng, 26, 36);
    let note1 = next_u8_in(rng, 32, 36);
    let pattern = pattern_of(
        64,
        channels,
        &[
            (0, 0, note0, 1, 0, Effect::SpeedTempo.as_u8(), speed_val),
            (4, 1, note1, 1, 0, 0, 0),
            (break_row, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
        ],
    )?;
    let inst_name = latin1_label(rng, 10);
    let eighths = i8::try_from(i32::try_from(rng.next_bounded(16)).unwrap_or(0) - 8).unwrap_or(0);
    let inst = mtm_instrument_of(&inst_name, sample_frames, false, eighths)?;
    let pans: Vec<u8> = (0..usize::from(channels))
        .map(|_| next_u8_in(rng, 0, 16))
        .collect();
    let base = mtm_song_of(MtmSong {
        patterns: vec![pattern],
        orders: vec![0],
        instruments: vec![inst],
        pans,
    })?;
    let module = with_module_parts(&base, |parts| {
        parts.title = Box::from(slice_chars(title_seed, 19));
    })?;
    write_mtm(&module)
}

fn generate_stm(
    rng: &mut XorShift32,
    index: usize,
    sample_frames: &[f32],
    title_seed: &str,
) -> Result<Vec<u8>, String> {
    let break_row = next_u16_in(rng, 8, 20);
    let oct0 = next_u8_in(rng, 2, 3);
    let semi0 = next_u8_in(rng, 0, 12);
    let oct1 = next_u8_in(rng, 2, 3);
    let semi1 = next_u8_in(rng, 0, 12);
    let pattern = pattern_of(
        64,
        4,
        &[
            (0, 0, stm_note(oct0, semi0), 1, 0, 0, 0),
            (4, 1, stm_note(oct1, semi1), 1, 0, 0, 0),
            (break_row, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
        ],
    )?;
    let tempo_hi = next_u8_in(rng, 2, 6);
    let tempo_lo = next_u8_in(rng, 0, 16);
    let tempo_byte = (tempo_hi << 4) | tempo_lo;
    let inst_name = latin1_label(rng, 8);
    let inst = stm_instrument_of(&inst_name, sample_frames, false, f64::from(MIDDLE_C_RATE))?;
    let global_volume = next_u8_in(rng, 16, 49);
    let base = stm_song_of(StmSong {
        patterns: vec![pattern],
        orders: vec![0],
        instruments: vec![inst],
        tempo: tempo_byte,
        global_volume,
    })?;
    let module = with_module_parts(&base, |parts| {
        parts.title = Box::from(slice_chars(title_seed, 19));
    })?;
    let mut raw = write_stm(&module)?;
    let chosen = STM_TRACKER_NAMES
        .get(index % STM_TRACKER_NAMES.len())
        .copied()
        .unwrap_or("!Scream!");
    if chosen != "!Scream!"
        && let Some(slot) = raw.get_mut(20..20 + chosen.len())
    {
        slot.copy_from_slice(chosen.as_bytes());
    }
    Ok(raw)
}

fn generate_ult(
    rng: &mut XorShift32,
    index: usize,
    sample_frames: &[f32],
    title_seed: &str,
) -> Result<Vec<u8>, String> {
    let channels = next_u8_in(rng, 2, 3);
    let break_row = next_u16_in(rng, 8, 20);
    let speed_val = next_u8_in(rng, 2, 5);
    let note0 = next_u8_in(rng, 25, 36);
    let note1 = next_u8_in(rng, 31, 36);
    let pattern = pattern_of(
        64,
        channels,
        &[
            (0, 0, note0, 1, 0, Effect::SetSpeed.as_u8(), speed_val),
            (4, 1, note1, 1, 0, 0, 0),
            (break_row, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
        ],
    )?;
    let loop_kind = if index.is_multiple_of(3) {
        LoopKind::Forward
    } else if index % 3 == 1 {
        LoopKind::PingPong
    } else {
        LoopKind::None
    };
    let inst_name = latin1_label(rng, 10);
    let inst = ult_instrument_of(
        &inst_name,
        sample_frames,
        loop_kind,
        f64::from(MIDDLE_C_RATE),
    )?;
    let pans: Vec<u8> = (0..usize::from(channels))
        .map(|_| next_u8_in(rng, 0, 16))
        .collect();
    let base = ult_song_of(UltSong {
        patterns: vec![pattern],
        orders: vec![0],
        instruments: vec![inst],
        pans,
    })?;
    let module = with_module_parts(&base, |parts| {
        parts.title = Box::from(slice_chars(title_seed, 31));
    })?;
    write_ult(&module)
}

fn generate_far(
    rng: &mut XorShift32,
    index: usize,
    sample_frames: &[f32],
    title_seed: &str,
) -> Vec<u8> {
    let rows = next_u16_in(rng, 8, 20);
    let second_row = next_u16_in(rng, 2, u32::from(rows.saturating_sub(2).max(1)));
    let sample_bytes: Vec<i8> = sample_frames
        .iter()
        .map(|&frame| {
            let rounded = round_i32(f64::from(frame) * 127.0).clamp(-128, 127);
            i8::try_from(rounded).unwrap_or(0)
        })
        .collect();
    let has_loop = index.is_multiple_of(2) && sample_bytes.len() >= 16;
    let speed = next_u8_in(rng, 1, 6);
    let pans: Vec<u8> = (0..FAR_CHANNELS).map(|_| next_u8_in(rng, 0, 16)).collect();
    let channels_on: Vec<bool> = (0..FAR_CHANNELS)
        .map(|ch| ch < 4 || rng.next_bool())
        .collect();
    let note0 = next_u8_in(rng, 20, 36);
    let vol0 = next_u8_in(rng, 12, 5);
    let note1 = next_u8_in(rng, 24, 36);
    let vol1 = next_u8_in(rng, 10, 7);
    let sample_name = latin1_label(rng, 10);
    let loop_ = if has_loop {
        Some(FarLoop {
            start: 4,
            end: low_u32_usize(sample_bytes.len() - 4),
        })
    } else {
        None
    };
    lay_out_far(&FarFile {
        title: slice_chars(title_seed, 39),
        speed,
        pans,
        channels_on,
        patterns: vec![FarPattern {
            rows,
            cells: vec![
                far_note_cell(0, 0, note0, 1, vol0, 0),
                far_note_cell(second_row, 1, note1, 1, vol1, 0),
            ],
            break_row: 0,
        }],
        orders: vec![0],
        restart: 0,
        samples: vec![Some(FarSample {
            name: sample_name,
            frames: FarFrames::I8(sample_bytes),
            volume: 15,
            loop_,
        })],
    })
}

fn generate_it(
    rng: &mut XorShift32,
    index: usize,
    sample_frames: &[f32],
    title_seed: &str,
) -> Vec<u8> {
    let rows = next_u16_in(rng, 8, 24);
    let second_row = next_u16_in(rng, 2, u32::from(rows.saturating_sub(2).max(1)));
    let note0 = next_u8_in(rng, 48, 24);
    let vol0 = next_u8_in(rng, 32, 33);
    let note1 = next_u8_in(rng, 48, 24);
    let vol1 = next_u8_in(rng, 32, 33);
    let mut cells: Vec<Vec<Option<ItCell>>> = vec![Vec::new(); usize::from(rows)];
    if let Some(first_row) = cells.first_mut() {
        *first_row = vec![Some(ItCell {
            note: Some(note0),
            instrument: Some(1),
            volume: Some(vol0),
            command: None,
        })];
    }
    if let Some(target_row) = cells.get_mut(usize::from(second_row)) {
        *target_row = vec![
            None,
            Some(ItCell {
                note: Some(note1),
                instrument: Some(1),
                volume: Some(vol1),
                command: None,
            }),
        ];
    }
    let looped = index.is_multiple_of(2);
    let instruments_enabled = index.is_multiple_of(3);
    let linear_slides = rng.next_bool();
    let speed = next_u8_in(rng, 1, 6);
    let tempo = next_u8_in(rng, 96, 120);
    let pan0 = next_u8_in(rng, 0, 65);
    let pan1 = next_u8_in(rng, 0, 65);
    let sample_name = latin1_label(rng, 10);
    let sample_loop = if looped {
        Some(ItLoop {
            start: 4,
            end: low_u32_usize(sample_frames.len() - 4),
            ping_pong: false,
        })
    } else {
        None
    };
    let instruments = if instruments_enabled {
        let fadeout = next_u16_in(rng, 256, 512);
        let mid_val = i8::try_from(32_u32 + rng.next_bounded(32)).unwrap_or(32);
        vec![ItInstrument {
            fadeout,
            volume_envelope: Some(ItEnvelope {
                nodes: vec![(64, 0), (mid_val, 8), (0, 24)],
                ..ItEnvelope::default()
            }),
            ..ItInstrument::default()
        }]
    } else {
        Vec::new()
    };
    write_it(&ItSong {
        title: Some(slice_chars(title_seed, 25)),
        flags: ItFlags {
            instruments: instruments_enabled,
            linear_slides,
            ..ItFlags::default()
        },
        speed,
        tempo,
        channel_pans: vec![pan0, pan1],
        orders: vec![0, 255],
        patterns: vec![ItPattern { rows, cells }],
        samples: vec![ItSample {
            name: Some(sample_name),
            frames: sample_frames.to_vec(),
            bits: ItBits::Eight,
            c5_speed: MIDDLE_C_RATE,
            volume: 64,
            loop_: sample_loop,
            compressed: index % 4 == 1,
            ..ItSample::default()
        }],
        instruments,
        ..ItSong::default()
    })
}

fn generate_mod(
    rng: &mut XorShift32,
    index: usize,
    sample_frames: &[f32],
    title_seed: &str,
) -> Result<Vec<u8>, String> {
    let break_row = next_u16_in(rng, 8, 20);
    let speed_val = next_u8_in(rng, 2, 5);
    let note0 = next_u8_in(rng, 37, 30);
    let note1 = next_u8_in(rng, 41, 28);
    let pattern = pattern_of(
        64,
        4,
        &[
            (0, 0, note0, 1, 0, Effect::SpeedTempo.as_u8(), speed_val),
            (4, 1, note1, 1, 0, 0, 0),
            (break_row, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
        ],
    )?;
    let inst_name = latin1_label(rng, 10);
    let eighths = i8::try_from(i32::try_from(rng.next_bounded(16)).unwrap_or(0) - 8).unwrap_or(0);
    let inst = mod_instrument_of(&inst_name, sample_frames, false, eighths)?;
    let base = mod_song_of(ModSong {
        patterns: vec![pattern],
        orders: vec![0],
        instruments: vec![inst],
    })?;
    let module = with_module_parts(&base, |parts| {
        parts.title = Box::from(slice_chars(title_seed, 19));
    })?;
    let mut raw = write_mod(&module)?;
    if !index.is_multiple_of(2)
        && let Some(sig) = raw.get_mut(1080..1084)
    {
        sig.copy_from_slice(b"M!K!");
    }
    Ok(raw)
}

fn generate_six69(
    rng: &mut XorShift32,
    index: usize,
    sample_frames: &[f32],
    title_seed: &str,
) -> Vec<u8> {
    let sample_bytes: Vec<u8> = sample_frames
        .iter()
        .map(|&frame| {
            let scaled = (round_i32(f64::from(frame) * 127.0) + 128).clamp(0, 255);
            u8::try_from(scaled).unwrap_or(0)
        })
        .collect();
    let break_row = next_u8_in(rng, 8, 20);
    let second_row = next_u8_in(rng, 2, u32::from(break_row.saturating_sub(2).max(1)));
    let has_loop = index.is_multiple_of(2) && sample_bytes.len() >= 16;
    let magic = if index.is_multiple_of(2) {
        Six69Magic::Composer
    } else {
        Six69Magic::Unis
    };
    let sample_name = latin1_label(rng, 10);
    let note0 = next_u8_in(rng, 18, 30);
    let vol0 = next_u8_in(rng, 12, 4);
    let note1 = next_u8_in(rng, 22, 30);
    let vol1 = next_u8_in(rng, 10, 6);
    let speed = next_u8_in(rng, 1, 6);
    let (loop_start, loop_end) = if has_loop {
        (4_u32, low_u32_usize(sample_bytes.len() - 4))
    } else {
        (0_u32, 0_u32)
    };
    lay_out_six69(&Six69File {
        magic,
        title: slice_chars(title_seed, 35),
        samples: vec![Six69Sample {
            name: sample_name,
            frames: sample_bytes,
            loop_start,
            loop_end,
        }],
        patterns: vec![Six69Pattern {
            cells: vec![
                six69_note_cell(0, 0, note0, 1, vol0, SIX69_COMMAND_NONE),
                six69_note_cell(second_row, 1, note1, 1, vol1, SIX69_COMMAND_NONE),
            ],
            speed,
            break_row,
        }],
        orders: vec![0],
        restart: 0,
    })
}

fn generate_playable_module(
    format: ModuleFormat,
    rng: &mut XorShift32,
    index: usize,
) -> Result<Vec<u8>, String> {
    let sample_len = 32_usize + usize::try_from(rng.next_bounded(48)).unwrap_or(0) * 2;
    let sample_frames = ensure_non_silent_sample(rng, sample_len);
    let title_seed = format!(
        "gen-{}-{index:02}-{}",
        format.short_name(),
        latin1_label(rng, 8),
    );
    match format {
        ModuleFormat::Xm => generate_xm(rng, index, &sample_frames, &title_seed),
        ModuleFormat::S3m => generate_s3m(rng, index, &sample_frames, &title_seed),
        ModuleFormat::Mtm => generate_mtm(rng, &sample_frames, &title_seed),
        ModuleFormat::Stm => generate_stm(rng, index, &sample_frames, &title_seed),
        ModuleFormat::Ult => generate_ult(rng, index, &sample_frames, &title_seed),
        ModuleFormat::Far => Ok(generate_far(rng, index, &sample_frames, &title_seed)),
        ModuleFormat::It => Ok(generate_it(rng, index, &sample_frames, &title_seed)),
        ModuleFormat::Mod => generate_mod(rng, index, &sample_frames, &title_seed),
        ModuleFormat::Six69 => Ok(generate_six69(rng, index, &sample_frames, &title_seed)),
    }
}

/// Writes `options.per_format` verified playable modules per format to an `LTCG\x01` container.
///
/// # Errors
/// Fails if `options.per_format == 0`, any module fails validation/render or duplicates a SHA-256, or I/O fails.
pub fn write_c_api_generated(
    out_path: &Path,
    options: WriteCApiGeneratedOptions,
) -> Result<WriteCApiGeneratedSummary, String> {
    if options.per_format == 0 {
        return Err(String::from("per_format must be a positive integer, got 0"));
    }

    let corpus = corpus_entries()?;
    let corpus_hashes: HashSet<[u8; 32]> = corpus
        .iter()
        .map(|entry| sha256_digest(&entry.bytes))
        .collect();
    let mut seen_hashes: HashSet<[u8; 32]> = HashSet::new();
    let mut format_counts: BTreeMap<String, usize> = BTreeMap::new();
    for desc in READ_FORMATS {
        format_counts.insert(String::from(desc.short_name()), 0);
    }

    let mut corpus_overlap_count = 0_usize;
    let mut rng = XorShift32::new(options.seed);
    let mut entries: Vec<(String, Vec<u8>)> =
        Vec::with_capacity(READ_FORMATS.len().saturating_mul(options.per_format));
    let mut check_l = vec![0.0_f32; 256];
    let mut check_r = vec![0.0_f32; 256];

    for desc in READ_FORMATS {
        let format = desc.format();
        let short = desc.short_name();
        for i in 0..options.per_format {
            let name = format!("gen-{short}-{i:02}");
            let bytes = generate_playable_module(format, &mut rng, i)?;
            let hash = sha256_digest(&bytes);
            if corpus_hashes.contains(&hash) {
                corpus_overlap_count += 1;
            }
            if !seen_hashes.insert(hash) {
                return Err(format!("duplicate generated module SHA-256 for {name}"));
            }

            let song = Song::open(&bytes)
                .map_err(|err| format!("Rust Song::open rejected {name}: {err}"))?;
            if song.module().format() != format {
                return Err(format!(
                    "format mismatch for {name}: expected {short}, got {}",
                    song.module().format().short_name(),
                ));
            }
            let pass = song.measure_pass(48_000.0);
            if pass.frames() == 0 {
                return Err(format!("generated module {name} measured zero pass frames"));
            }
            let mut engine = song.engine(48_000.0, PlaybackMode::Pass, Some(&pass));
            check_l.fill(0.0);
            check_r.fill(0.0);
            engine
                .render(&mut check_l, &mut check_r, 256, 0)
                .map_err(|err| format!("generated module {name} render failed: {err}"))?;
            let mut peak = 0.0_f32;
            for (&l, &r) in check_l.iter().zip(check_r.iter()) {
                peak = peak.max(l.abs()).max(r.abs());
            }
            if peak <= 0.0 || peak.is_nan() {
                return Err(format!(
                    "generated module {name} rendered silent audio on initial block"
                ));
            }

            if let Some(slot) = format_counts.get_mut(short) {
                *slot += 1;
            }
            entries.push((name, bytes));
        }
    }

    let payload_len: usize = entries
        .iter()
        .map(|(name, bytes)| 2 + name.len() + 4 + bytes.len())
        .sum();
    let mut out = Vec::with_capacity(CONTAINER_MAGIC.len() + 4 + payload_len);
    out.extend_from_slice(CONTAINER_MAGIC);
    let total_u32 = u32::try_from(entries.len())
        .map_err(|_| String::from("generated module count exceeds u32"))?;
    out.extend_from_slice(&total_u32.to_le_bytes());

    for (name, bytes) in &entries {
        let name_bytes = name.as_bytes();
        let name_len = u16::try_from(name_bytes.len())
            .map_err(|_| format!("generated module name too long: {name}"))?;
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(name_bytes);
        let bytes_len = u32::try_from(bytes.len())
            .map_err(|_| format!("generated module too large: {name}"))?;
        out.extend_from_slice(&bytes_len.to_le_bytes());
        out.extend_from_slice(bytes);
    }

    write_bytes_atomic(out_path, "c-api-generated", &out)?;

    Ok(WriteCApiGeneratedSummary {
        total_count: entries.len(),
        per_format: options.per_format,
        format_counts,
        distinct_sha256_count: seen_hashes.len(),
        corpus_overlap_count,
    })
}
