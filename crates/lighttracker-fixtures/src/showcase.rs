use std::collections::{BTreeMap, HashSet};
use std::f64::consts::PI;
use std::fs;
use std::num::NonZeroU8;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use lighttracker_engine::{
    Amplification, CELL_BYTES, CellField, ChannelCount, Effect, EngineView, Extended,
    FrequencyModel, GlobalVolume, Instrument, KEY_OFF_NOTE, LoopKind, MIDDLE_C_RATE, MiddleCRate,
    Module, ModuleFormat, NonEmptyVec, Pattern, PlaybackMode, Sample, SampleLoop, SampleParts,
    SampleVolume, ScreamTrackerRuleOptions, Song, St3Extended, Tempo, Tuning, VibratoType,
    f64_to_f32, fast_tracker_rules, instrument_of_sample, next_order, parse_module, rows_of,
    scream_tracker_rules,
};

use crate::far_families::far_families;
use crate::far_writer::{FarFile, FarPattern, lay_out_far};
use crate::it_writer::{ItBits, ItCell, ItPattern, ItSample, ItSong, write_it};
use crate::mod_families::mod_families;
use crate::mod_raw::{RawModFile, RawModSample, raw_mod};
use crate::mod_song::{ModSong, mod_instrument_of, mod_song_of};
use crate::mod_writer::write_mod;
use crate::mtm_raw::{RawMtmFile, raw_mtm};
use crate::mtm_song::{MtmSong, mtm_instrument_of, mtm_song_of};
use crate::mtm_writer::write_mtm;
use crate::order_lists::{
    END, Layout, MARKER, STM_END, jump_from, list_of, s3m_file, stm_file_of, xm_file,
};
use crate::primitives::{
    ByteWriter, XorShift32, low_u8_usize, low_u16_usize, low_u32_usize, round_i32, usize_to_f64,
};
use crate::s3m_song::{
    S3mSong, note as s3m_note, s3m_instrument_of, s3m_song_of, volume_of as s3m_volume_of,
};
use crate::s3m_writer::{S3M_TRACKERS, write_s3m};
use crate::six69_families::six69_families;
use crate::six69_writer::{Six69File, Six69Magic, Six69Pattern, Six69Sample, lay_out_six69};
use crate::song::{
    CellAt, envelope_of, instrument_of, pattern_of, sample_of, song_of, tone,
    with_instrument_parts, with_module_parts, with_sample_parts,
};
use crate::stm_song::{StmSong, stm_instrument_of, stm_song_of};
use crate::stm_writer::write_stm;
use crate::ult_raw::{RawUltFile, raw_ult};
use crate::ult_song::{UltSong, ult_instrument_of, ult_song_of};
use crate::ult_writer::write_ult;
use crate::xm_families::space_pad_ft2_header;
use crate::xm_writer::write_xm;

pub const SHOWCASE_XM: [&str; 2] = ["showcase-lead.xm", "showcase-wide.xm"];

pub const SHOWCASE_S3M: [&str; 2] = ["showcase-stereo.s3m", "showcase-mono.s3m"];

pub const S3M_ORDER_END: u8 = 255;

pub const MULTI_SONG_ORDERS: [u8; 8] = [0, 1, S3M_ORDER_END, 2, S3M_ORDER_END, 3, 4, 5];

pub const MULTI_SONG_ROWS: u16 = 32;

pub const MULTI_SONG_PATTERNS: [&[u8]; 3] = [&[0, 1], &[2], &[3, 4, 5]];

pub const MULTI_SONG_TITLE: &str = "Three songs";

pub const MOD_FILTER_ID_END: &str = "-the-mod-filter";

pub const PLAY_AS_XM_TITLE: &str = "Play as";

const S3M_HEADER_BYTES: usize = 96;
const S3M_AT_TRACKER: usize = 40;
const S3M_AT_MASTER_VOLUME: usize = 51;
const S3M_AT_PAN_TABLE: usize = 53;

const MOD_ORDERS_AT: usize = 20 + 31 * 30 + 2;
const MOD_PATTERNS_AT: usize = MOD_ORDERS_AT + 128 + 4;
const MOD_PATTERN_BYTES: usize = 64 * 4 * 4;
const MOD_FILTER_FAMILY: &str = "the MOD filter";

const XM_TRACKER_AT: usize = 38;
const FT2_TRACKER_PADDED: &[u8; 20] = b"FastTracker v2.00   ";

const LARGE_SONG_MIN_BYTES: usize = 20 * 1024 * 1024;
// 336 header + 19 pattern + 263 inst + 40 sample + 21_200_000 PCM.
const LARGE_20MB_EXPECTED_LEN: u64 = 21_200_658;

const ORDER_WALK_MAGIC: &[u8; 5] = b"LTOW\x01";
const ORDER_WALK_SEED: u32 = 2026_1118;
const ORDER_WALK_MAIN_COUNT: usize = 600;
const ORDER_WALK_LATER_COUNT: usize = 300;
const ORDER_WALK_MOST_TICKS: usize = 12 * 64 * 6;
const ORDER_WALK_RATE: f64 = 48_000.0;

static ATOMIC_SEQ: AtomicU64 = AtomicU64::new(0);

// 8-bit PCM (+0, never -0) for exact round-trip.
fn wave(length: usize, mut f: impl FnMut(f64, usize) -> f64) -> Vec<f32> {
    let len_f = usize_to_f64(length);
    (0..length)
        .map(|i| {
            let raw = f((usize_to_f64(i) / len_f) * 2.0 * PI, i);
            let clamped = raw.clamp(-1.0, 127.0 / 128.0);
            let level = round_i32(clamped * 128.0);
            if level == 0 {
                0.0_f32
            } else {
                f64_to_f32(f64::from(level) / 128.0)
            }
        })
        .collect()
}

fn saw_sample(length: usize, harmonics: u32) -> Vec<f32> {
    wave(length, |p, _| {
        let mut sum = 0.0_f64;
        for k in 1..=harmonics {
            let kf = f64::from(k);
            sum += (kf * p).sin() / kf;
        }
        0.45 * sum
    })
}

fn square_sample(length: usize) -> Vec<f32> {
    wave(length, |p, _| if p.sin() >= 0.0 { 0.55 } else { -0.55 })
}

fn pluck_sample(length: usize) -> Vec<f32> {
    let len_f = usize_to_f64(length);
    wave(length, |p, i| {
        let env = ((-4.0 * usize_to_f64(i)) / len_f).exp();
        0.7 * env * ((p * 12.0).sin() + 0.4 * (p * 24.0).sin())
    })
}

fn noise_sample(length: usize) -> Vec<f32> {
    let len_f = usize_to_f64(length);
    let mut s = 0x1234_5678_u32;
    wave(length, |_, i| {
        s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let env = ((-5.0 * usize_to_f64(i)) / len_f).exp();
        0.55 * env * ((f64::from(s >> 16) / 32_768.0) - 1.0)
    })
}

// 16-bit PCM (+0, never -0) for exact write_xm round-trip.
fn quantized_tone(length: usize) -> Vec<f32> {
    (0..length)
        .map(|frame| {
            let raw = 0.5 * ((usize_to_f64(frame) + 1.0) / 3.0).sin();
            let q = round_i32(raw * 32_768.0).clamp(-32_768, 32_767);
            if q == 0 {
                0.0_f32
            } else {
                f64_to_f32(f64::from(q) / 32_768.0)
            }
        })
        .collect()
}

fn build_showcase_lead_xm() -> Result<Vec<u8>, String> {
    const CHANNELS: u8 = 12;
    let saw = saw_sample(256, 5);
    let detune = saw_sample(256, 3);
    let pad = wave(512, |p, _| 0.5 * (p * 2.0).sin() + 0.25 * (p * 5.0).sin());
    let pluck = pluck_sample(1024);
    let bell = wave(512, |p, i| {
        0.6 * ((-2.0 * usize_to_f64(i)) / 512.0).exp() * ((p * 8.0).sin() + 0.5 * (p * 20.0).sin())
    });
    let kick = wave(1023, |_, i| {
        let fi = usize_to_f64(i);
        0.75 * ((-6.0 * fi) / 1023.0).exp()
            * (2.0 * PI * (120.0 * ((-5.0 * fi) / 1023.0).exp() * (fi / 1023.0))).sin()
    });
    let snare = noise_sample(1024);

    let lead_sample_1 = with_sample_parts(
        &sample_of(&saw, LoopKind::Forward, 0, low_u32_usize(saw.len()))?,
        |p| {
            p.name = Box::from("Saw Lead");
            p.panning = Some(40);
        },
    )?;
    let lead_sample_2 = with_sample_parts(
        &sample_of(&detune, LoopKind::Forward, 0, low_u32_usize(detune.len()))?,
        |p| {
            p.name = Box::from("Detune Saw");
            p.panning = Some(215);
            p.tuning = Tuning::Relative {
                relative_note: 0,
                finetune: 16,
            };
        },
    )?;
    let lead_vol_env = envelope_of(
        &[(0, 64), (12, 52), (28, 40), (48, 0)],
        Some(1),
        Some((1, 2)),
    )?;
    let lead_pan_env = envelope_of(&[(0, 20), (16, 44), (32, 20)], None, Some((0, 2)))?;
    let lead_inst =
        with_instrument_parts(&instrument_of(vec![lead_sample_1, lead_sample_2])?, |p| {
            p.name = Box::from("Lead Synth");
            p.keymap = std::array::from_fn(|n| if n >= 48 { 1 } else { 0 });
            p.volume_envelope = Some(lead_vol_env);
            p.panning_envelope = Some(lead_pan_env);
            p.vibrato_type = VibratoType::Sine;
            p.vibrato_sweep = 8;
            p.vibrato_depth = 12;
            p.vibrato_rate = 20;
            p.fadeout = 256;
        })?;

    let pad_sample = with_sample_parts(&sample_of(&pad, LoopKind::PingPong, 32, 384)?, |p| {
        p.name = Box::from("Warm Pad");
        p.panning = Some(200);
    })?;
    let pad_env = envelope_of(&[(0, 12), (16, 56), (40, 48), (64, 0)], Some(2), None)?;
    let pad_inst = with_instrument_parts(&instrument_of(vec![pad_sample])?, |p| {
        p.name = Box::from("Pingpong Pad");
        p.volume_envelope = Some(pad_env);
        p.fadeout = 192;
    })?;

    let bass_sample = with_sample_parts(&sample_of(&pluck, LoopKind::None, 0, 0)?, |p| {
        p.name = Box::from("Dry Pluck");
        p.panning = Some(128);
    })?;
    let bass_inst = with_instrument_parts(&instrument_of(vec![bass_sample])?, |p| {
        p.name = Box::from("Pluck Bass");
    })?;

    let blank_inst = instrument_of(Vec::new())?;

    let bell_sample = with_sample_parts(&sample_of(&bell, LoopKind::Forward, 64, 256)?, |p| {
        p.name = Box::from("Left Bell");
        p.panning = Some(16);
    })?;
    let bell_inst = with_instrument_parts(&instrument_of(vec![bell_sample])?, |p| {
        p.name = Box::from("Wide Bell");
    })?;

    let choir_sample = with_sample_parts(
        &sample_of(&pad, LoopKind::Forward, 0, low_u32_usize(pad.len()))?,
        |p| {
            p.name = Box::from("Right Choir");
            p.panning = Some(240);
        },
    )?;
    let choir_inst = with_instrument_parts(&instrument_of(vec![choir_sample])?, |p| {
        p.name = Box::from("Wide Choir");
    })?;

    let kick_sample = with_sample_parts(&sample_of(&kick, LoopKind::None, 0, 0)?, |p| {
        p.name = Box::from("Kick");
        p.panning = Some(128);
    })?;
    let kick_inst = with_instrument_parts(&instrument_of(vec![kick_sample])?, |p| {
        p.name = Box::from("Drum Hit");
    })?;

    let snare_sample = with_sample_parts(&sample_of(&snare, LoopKind::None, 0, 0)?, |p| {
        p.name = Box::from("Snare");
        p.panning = Some(160);
    })?;
    let snare_inst = with_instrument_parts(&instrument_of(vec![snare_sample])?, |p| {
        p.name = Box::from("FX Tail");
    })?;

    let trailing_1 = instrument_of(Vec::new())?;
    let trailing_2 = instrument_of(Vec::new())?;

    const MELODY: [u8; 8] = [49, 53, 56, 61, 56, 53, 51, 56];
    const BASS: [u8; 8] = [25, 25, 32, 32, 29, 29, 34, 34];

    let make_pattern = |variant: usize| -> Result<Pattern, String> {
        let mut cells: Vec<CellAt> = Vec::new();
        for row in 0_usize..64 {
            let row_u16 = low_u16_usize(row);
            if row % 8 == 0 {
                let idx = (row / 8 + variant) % MELODY.len();
                let note_val =
                    MELODY.get(idx).copied().unwrap_or(49) + if variant % 2 == 1 { 2 } else { 0 };
                let bass_val = BASS.get(idx).copied().unwrap_or(25);
                cells.push((row_u16, 0, note_val, 1, 0x48, Effect::Vibrato.as_u8(), 0x44));
                cells.push((
                    row_u16,
                    1,
                    note_val.saturating_sub(12),
                    2,
                    0x38,
                    Effect::SetPan.as_u8(),
                    210,
                ));
                cells.push((
                    row_u16,
                    2,
                    bass_val,
                    3,
                    0x4c,
                    Effect::VolSlide.as_u8(),
                    0x02,
                ));
            } else if row % 8 == 4 {
                cells.push((row_u16, 0, 0, 0, 0, Effect::Vibrato.as_u8(), 0x00));
                cells.push((row_u16, 1, 56 + low_u8_usize(variant % 3), 0, 0, 0, 0));
                cells.push((row_u16, 3, 61 + low_u8_usize(variant % 4), 5, 0, 0, 0));
                cells.push((row_u16, 4, 56 + low_u8_usize(variant % 3), 6, 0x34, 0, 0));
            }
            if row % 4 == 0 {
                let drum_inst = if row % 8 == 0 { 7 } else { 8 };
                cells.push((row_u16, 5, 37, drum_inst, 0x40, 0, 0));
            }
            if row % 16 == 2 {
                let ch = low_u8_usize(6 + ((row / 16 + variant) % 6));
                cells.push((
                    row_u16,
                    ch,
                    49 + low_u8_usize(variant * 2),
                    low_u8_usize((variant % 2) + 5),
                    0x36,
                    Effect::Arpeggio.as_u8(),
                    0x37,
                ));
            }
        }
        if variant == 0 {
            cells.push((63, CHANNELS - 1, 49, 1, 0x40, 0, 0));
        }
        pattern_of(64, CHANNELS, &cells)
    };

    let patterns = vec![
        make_pattern(0)?,
        make_pattern(1)?,
        make_pattern(2)?,
        make_pattern(3)?,
    ];
    let orders = vec![0, 1, 2, 3, 0, 2, 1, 3];
    let base = song_of(
        CHANNELS,
        patterns,
        orders,
        vec![
            lead_inst, pad_inst, bass_inst, blank_inst, bell_inst, choir_inst, kick_inst,
            snare_inst, trailing_1, trailing_2,
        ],
    )?;
    let speed = NonZeroU8::new(4).ok_or_else(|| String::from("speed 4 non-zero"))?;
    let tempo = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base, |p| {
        p.rules = fast_tracker_rules(FrequencyModel::Linear);
        p.title = Box::from("Showcase Lead");
        p.tracker = Box::from("FastTracker v2.00");
        p.default_speed = speed;
        p.default_tempo = tempo;
    })?;
    Ok(space_pad_ft2_header(&write_xm(&module)?))
}

fn build_showcase_wide_xm() -> Result<Vec<u8>, String> {
    const CHANNELS: u8 = 30;
    const CHANNELS_USIZE: usize = 30;
    let saw = saw_sample(256, 4);
    let sq = square_sample(256);
    let pluck = pluck_sample(512);
    let pad = wave(256, |p, _| 0.45 * p.sin() + 0.25 * (p * 3.0).sin());

    let inst_saw = with_instrument_parts(
        &instrument_of(vec![with_sample_parts(
            &sample_of(&saw, LoopKind::Forward, 0, low_u32_usize(saw.len()))?,
            |p| {
                p.name = Box::from("Wide Saw");
                p.panning = Some(32);
            },
        )?])?,
        |p| p.name = Box::from("Wide Saw"),
    )?;
    let inst_sq = with_instrument_parts(
        &instrument_of(vec![with_sample_parts(
            &sample_of(&sq, LoopKind::PingPong, 16, 200)?,
            |p| {
                p.name = Box::from("Wide Square");
                p.panning = Some(224);
            },
        )?])?,
        |p| p.name = Box::from("Wide Square"),
    )?;
    let inst_pluck = with_instrument_parts(
        &instrument_of(vec![with_sample_parts(
            &sample_of(&pluck, LoopKind::None, 0, 0)?,
            |p| {
                p.name = Box::from("Wide Pluck");
                p.panning = Some(96);
            },
        )?])?,
        |p| p.name = Box::from("Wide Pluck"),
    )?;
    let inst_pad = with_instrument_parts(
        &instrument_of(vec![with_sample_parts(
            &sample_of(&pad, LoopKind::Forward, 0, low_u32_usize(pad.len()))?,
            |p| {
                p.name = Box::from("Wide Pad");
                p.panning = Some(160);
            },
        )?])?,
        |p| p.name = Box::from("Wide Pad"),
    )?;

    const NOTES: [u8; 8] = [37, 41, 44, 49, 53, 56, 61, 65];
    let make_pattern = |variant: usize| -> Result<Pattern, String> {
        let mut cells: Vec<CellAt> = Vec::new();
        for row in (0_usize..64).step_by(4) {
            let row_u16 = low_u16_usize(row);
            let step = row / 4;
            let ch_a = (step + variant * 3) % CHANNELS_USIZE;
            let ch_b = (ch_a + 15) % CHANNELS_USIZE;
            let inst_a = low_u8_usize((step % 4) + 1);
            let inst_b = low_u8_usize(((step + 2) % 4) + 1);
            let note_a = NOTES
                .get((step + variant) % NOTES.len())
                .copied()
                .unwrap_or(49);
            let note_b = NOTES
                .get((step + variant + 3) % NOTES.len())
                .copied()
                .unwrap_or(53);
            cells.push((
                row_u16,
                low_u8_usize(ch_a),
                note_a,
                inst_a,
                0x3c,
                Effect::Vibrato.as_u8(),
                0x33,
            ));
            cells.push((row_u16, low_u8_usize(ch_b), note_b, inst_b, 0x34, 0, 0));
            if row == 8 {
                let note_c = NOTES
                    .get((step + variant + 4) % NOTES.len())
                    .copied()
                    .unwrap_or(56);
                cells.push((row_u16 + 2, low_u8_usize(ch_b), note_c, 0, 0, 0, 0));
            }
        }
        pattern_of(64, CHANNELS, &cells)
    };

    let patterns = vec![
        make_pattern(0)?,
        make_pattern(1)?,
        make_pattern(2)?,
        make_pattern(3)?,
    ];
    let orders = vec![0, 1, 2, 3, 1, 2, 3, 0, 2, 3, 0, 1, 3, 0, 1, 2];
    let base = song_of(
        CHANNELS,
        patterns,
        orders,
        vec![inst_saw, inst_sq, inst_pluck, inst_pad],
    )?;
    let speed = NonZeroU8::new(4).ok_or_else(|| String::from("speed 4 non-zero"))?;
    let tempo = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base, |p| {
        p.rules = fast_tracker_rules(FrequencyModel::Period);
        p.title = Box::from("Showcase Wide");
        p.tracker = Box::from("FastTracker v2.00");
        p.restart_order = 4;
        p.default_speed = speed;
        p.default_tempo = tempo;
    })?;
    Ok(space_pad_ft2_header(&write_xm(&module)?))
}

fn build_showcase_stereo_s3m() -> Result<Vec<u8>, String> {
    let pans = vec![
        34.0, 221.0, 68.0, 187.0, 102.0, 153.0, 119.0, 153.0, 85.0, 187.0, 51.0, 221.0,
    ];
    let saw = saw_sample(128, 4);
    let sq = square_sample(128);
    let pluck = pluck_sample(256);
    let snare = noise_sample(256);
    let mid_c = f64::from(MIDDLE_C_RATE);

    let instruments = vec![
        s3m_instrument_of("Showcase Lead", &saw, true, 16_726.0)?,
        s3m_instrument_of("", &sq, true, mid_c)?,
        s3m_instrument_of("Time: 0:54", &saw, true, mid_c)?,
        s3m_instrument_of("Bass Saw", &sq, true, 8_363.0)?,
        s3m_instrument_of("Arp Pulse", &sq, true, 16_726.0)?,
        s3m_instrument_of("Pad Tri", &saw, true, 11_025.0)?,
        s3m_instrument_of("Snare Noise", &snare, false, 16_726.0)?,
        s3m_instrument_of("Hat Tick", &pluck, false, 22_050.0)?,
        s3m_instrument_of("", &[], false, mid_c)?,
    ];

    const SCALE: [u8; 8] = [0, 3, 5, 7, 10, 12, 7, 5];
    let ch_count = low_u8_usize(pans.len());
    let make_pattern = |variant: usize| -> Result<Pattern, String> {
        let mut cells: Vec<CellAt> = Vec::new();
        for row in (0_usize..16).step_by(2) {
            let row_u16 = low_u16_usize(row);
            let semi = SCALE
                .get((row / 2 + variant) % SCALE.len())
                .copied()
                .unwrap_or(0);
            cells.push((
                row_u16,
                0,
                s3m_note(4, semi % 12),
                1,
                s3m_volume_of(48),
                Effect::Vibrato.as_u8(),
                0x33,
            ));
            cells.push((
                row_u16,
                1,
                s3m_note(3, (semi + 7) % 12),
                4,
                s3m_volume_of(42),
                0,
                0,
            ));
            if row % 4 == 0 {
                cells.push((
                    row_u16,
                    low_u8_usize(2 + (variant % 4)),
                    s3m_note(4, (semi + 4) % 12),
                    5,
                    s3m_volume_of(36),
                    Effect::Tremolo.as_u8(),
                    0x33,
                ));
                let drum = if row % 8 == 0 { 7 } else { 8 };
                cells.push((
                    row_u16,
                    low_u8_usize(6 + (variant % 6)),
                    s3m_note(4, 0),
                    drum,
                    s3m_volume_of(40),
                    0,
                    0,
                ));
            }
        }
        cells.push((15, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0));
        pattern_of(64, ch_count, &cells)
    };

    let mut patterns = Vec::with_capacity(6);
    for i in 0..6 {
        patterns.push(make_pattern(i)?);
    }
    let orders: Vec<u8> = (0_usize..42).map(|i| low_u8_usize(i % 6)).collect();
    let base = s3m_song_of(S3mSong {
        patterns,
        orders,
        instruments,
        pans,
        speed: 4,
        tempo: 125.0,
    })?;
    let amp = Amplification::new(64.0 / 48.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base, |p| {
        p.title = Box::from("Showcase Stereo");
        p.tracker = Box::from(S3M_TRACKERS.per_effect);
        p.rules = scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: false,
            swaps_sample: false,
        });
        p.amplification = amp;
    })?;
    write_s3m(&module)
}

fn build_showcase_mono_s3m() -> Result<Vec<u8>, String> {
    let pans = vec![119.0, 136.0, 119.0, 136.0];
    let sq = square_sample(64);
    let saw = saw_sample(64, 3);
    let pluck = pluck_sample(128);

    let instruments = vec![
        s3m_instrument_of("Chip Square", &sq, true, 8_363.0)?,
        s3m_instrument_of("Chip Bass", &saw, true, 8_363.0)?,
        s3m_instrument_of("Chip Arp", &pluck, false, 11_025.0)?,
    ];

    let ch_count = low_u8_usize(pans.len());
    let make_pattern = |variant: usize| -> Result<Pattern, String> {
        let mut cells: Vec<CellAt> = Vec::new();
        for row in 0_usize..64 {
            let row_u16 = low_u16_usize(row);
            if row % 2 == 0 {
                let semi = low_u8_usize(((row / 2) * 3 + variant * 2) % 12);
                cells.push((row_u16, 0, s3m_note(4, semi), 1, s3m_volume_of(52), 0, 0));
                cells.push((
                    row_u16,
                    1,
                    s3m_note(3, (semi + 5) % 12),
                    2,
                    s3m_volume_of(44),
                    0,
                    0,
                ));
                if row % 4 == 0 {
                    cells.push((
                        row_u16,
                        2,
                        s3m_note(5, (semi + 7) % 12),
                        3,
                        s3m_volume_of(40),
                        0,
                        0,
                    ));
                }
            } else {
                cells.push((row_u16, 0, KEY_OFF_NOTE, 0, 0, 0, 0));
            }
        }
        pattern_of(64, ch_count, &cells)
    };

    let patterns = vec![
        make_pattern(0)?,
        make_pattern(1)?,
        make_pattern(2)?,
        make_pattern(3)?,
    ];
    let orders: Vec<u8> = (0_usize..24).map(|i| low_u8_usize(i % 4)).collect();
    let base = s3m_song_of(S3mSong {
        patterns,
        orders,
        instruments,
        pans,
        speed: 3,
        tempo: 122.0,
    })?;
    let gvol = GlobalVolume::new(48).map_err(|e| e.to_string())?;
    let amp = Amplification::new(32.0 / 48.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base, |p| {
        p.title = Box::from("Showcase Mono");
        p.tracker = Box::from(S3M_TRACKERS.shared);
        p.global_volume = gvol;
        p.amplification = amp;
    })?;
    let mut bytes = write_s3m(&module)?;
    // ST3.01 (0x1301), mono master volume (0x20), pan table disabled.
    let tracker_slot = bytes
        .get_mut(S3M_AT_TRACKER..S3M_AT_TRACKER + 2)
        .ok_or_else(|| String::from("showcase-mono.s3m header too short for tracker"))?;
    tracker_slot.copy_from_slice(&0x1301_u16.to_le_bytes());
    if let Some(slot) = bytes.get_mut(S3M_AT_MASTER_VOLUME) {
        *slot = 0x20;
    }
    if let Some(slot) = bytes.get_mut(S3M_AT_PAN_TABLE) {
        *slot = 0x00;
    }
    Ok(bytes)
}

/// # Errors
/// Fails for an unknown name or if building the module fails.
pub fn showcase_module(name: &str) -> Result<Vec<u8>, String> {
    match name {
        "showcase-lead.xm" => build_showcase_lead_xm(),
        "showcase-wide.xm" => build_showcase_wide_xm(),
        "showcase-stereo.s3m" => build_showcase_stereo_s3m(),
        "showcase-mono.s3m" => build_showcase_mono_s3m(),
        _ => Err(format!("unknown showcase module '{name}'")),
    }
}

fn multi_song_saw() -> Vec<f32> {
    (0..32_usize)
        .map(|frame| {
            let level = round_i32(((2.0 * usize_to_f64(frame)) / 32.0 - 1.0) * 127.0);
            if level == 0 {
                0.0_f32
            } else {
                f64_to_f32(f64::from(level) / 128.0)
            }
        })
        .collect()
}

/// # Errors
/// Fails if building or writing the S3M fails.
pub fn multi_song_s3m() -> Result<Vec<u8>, String> {
    songs_s3m(&MULTI_SONG_ORDERS)
}

/// Six-pattern multi-song S3M with patched order list (`orders` may include end codes).
///
/// # Errors
/// Fails if building, writing, or patching the order list fails.
pub fn songs_s3m(orders: &[u8]) -> Result<Vec<u8>, String> {
    const SEMITONES: [u8; 6] = [0, 4, 7, 2, 5, 9];
    let mut patterns = Vec::with_capacity(SEMITONES.len());
    for semitone in SEMITONES {
        patterns.push(pattern_of(
            64,
            1,
            &[
                (0, 0, s3m_note(4, semitone), 1, 0, 0, 0),
                (
                    MULTI_SONG_ROWS - 1,
                    0,
                    0,
                    0,
                    0,
                    Effect::PatternBreak.as_u8(),
                    0,
                ),
            ],
        )?);
    }
    let placeholder_orders: Vec<u8> = orders
        .iter()
        .enumerate()
        .map(|(index, &pattern)| {
            if pattern == S3M_ORDER_END {
                index
                    .checked_sub(1)
                    .and_then(|prev| orders.get(prev).copied())
                    .unwrap_or(0)
            } else {
                pattern
            }
        })
        .collect();
    let saw = multi_song_saw();
    let base = s3m_song_of(S3mSong {
        patterns,
        orders: placeholder_orders,
        instruments: vec![s3m_instrument_of(
            "saw",
            &saw,
            true,
            f64::from(MIDDLE_C_RATE),
        )?],
        pans: vec![119.0],
        speed: 6,
        tempo: 150.0,
    })?;
    let module = with_module_parts(&base, |p| {
        p.title = Box::from(MULTI_SONG_TITLE);
    })?;
    let mut written = write_s3m(&module)?;
    let end = S3M_HEADER_BYTES
        .checked_add(orders.len())
        .ok_or_else(|| String::from("songs_s3m order patch overflow"))?;
    let slot = written
        .get_mut(S3M_HEADER_BYTES..end)
        .ok_or_else(|| String::from("songs_s3m order table out of bounds"))?;
    slot.copy_from_slice(orders);
    Ok(written)
}

/// # Errors
/// Fails if building `mod_families` fails or the filter family is missing.
pub fn mod_filter_module() -> Result<Module, String> {
    mod_families()?
        .into_iter()
        .find(|family| family.name == MOD_FILTER_FAMILY)
        .map(|family| family.module)
        .ok_or_else(|| format!("mod_families holds no family named '{MOD_FILTER_FAMILY}'"))
}

/// # Errors
/// Fails if building or writing the MOD fails.
pub fn mod_filter_song() -> Result<Vec<u8>, String> {
    write_mod(&mod_filter_module()?)
}

/// Replaces every `E00` with `E01` in a 4-channel `'M.K.'` MOD.
///
/// # Errors
/// Fails if `bytes` is shorter than a MOD header or contains no `E00`.
pub fn led_kept_dark(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = bytes.to_vec();
    let order_slice = out
        .get(MOD_ORDERS_AT..MOD_ORDERS_AT + 128)
        .ok_or_else(|| String::from("MOD bytes shorter than header"))?;
    let max_pattern = order_slice.iter().copied().max().unwrap_or(0);
    let patterns = usize::from(max_pattern) + 1;
    let end = (MOD_PATTERNS_AT + patterns * MOD_PATTERN_BYTES).min(out.len());
    let mut lit = 0_usize;
    if let Some(region) = out.get_mut(MOD_PATTERNS_AT..end) {
        for cell in region.chunks_exact_mut(4) {
            if let [_, _, third, fourth] = cell
                && (*third & 0x0f) == 0x0e
                && *fourth == 0x00
            {
                *fourth = 0x01;
                lit += 1;
            }
        }
    }
    if lit == 0 {
        return Err(String::from("the file holds no E00"));
    }
    Ok(out)
}

/// Space-padded FT2 tracker + NUL-padded title so Tracker and OpenMPT modes differ in level and length.
///
/// # Errors
/// Fails if building or patching the XM fails.
pub fn play_as_xm() -> Result<Vec<u8>, String> {
    let data: Vec<f32> = tone(4000)
        .into_iter()
        .map(|level| {
            let q = round_i32(f64::from(level) * 128.0);
            if q == 0 {
                0.0_f32
            } else {
                f64_to_f32(f64::from(q) / 128.0)
            }
        })
        .collect();
    let sample = sample_of(&data, LoopKind::Forward, 0, 4000)?;
    let base = song_of(
        1,
        vec![pattern_of(8, 1, &[(0, 0, 49, 1, 0, 0, 0)])?],
        vec![0],
        vec![instrument_of(vec![sample])?],
    )?;
    let speed = NonZeroU8::new(1).ok_or_else(|| String::from("speed 1 non-zero"))?;
    let tempo = Tempo::new(122.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base, |p| {
        p.title = Box::from(PLAY_AS_XM_TITLE);
        p.default_speed = speed;
        p.default_tempo = tempo;
    })?;
    let mut bytes = write_xm(&module)?;
    let tracker_slot = bytes
        .get_mut(XM_TRACKER_AT..XM_TRACKER_AT + FT2_TRACKER_PADDED.len())
        .ok_or_else(|| String::from("play-as.xm too short for tracker patch"))?;
    tracker_slot.copy_from_slice(FT2_TRACKER_PADDED);
    Ok(bytes)
}

/// 30-channel, 43-order XM derived from `showcase-lead.xm`.
///
/// # Errors
/// Fails if building, parsing, or writing the expanded XM fails.
pub fn smoke_lead_xm() -> Result<Vec<u8>, String> {
    const CHANNELS_U8: u8 = 30;
    const CHANNELS: usize = 30;
    let lead_bytes = showcase_module("showcase-lead.xm")?;
    let parsed =
        parse_module(&lead_bytes).map_err(|e| format!("showcase-lead.xm refused: {e:?}"))?;
    let base = parsed.module();
    let base_channels = usize::from(base.channels().get());
    let cc = ChannelCount::new(CHANNELS_U8).map_err(|e| e.to_string())?;

    let mut patterns = Vec::with_capacity(base.patterns().len());
    for pat in base.patterns() {
        let rows = usize::from(pat.rows().get());
        let mut cells = vec![0_u8; rows * CHANNELS * CELL_BYTES];
        let src_cells = pat.cells();
        for row in 0..rows {
            let src_off = row * base_channels * CELL_BYTES;
            let dst_off = row * CHANNELS * CELL_BYTES;
            let row_bytes = base_channels * CELL_BYTES;
            if let (Some(src), Some(dst)) = (
                src_cells.get(src_off..src_off + row_bytes),
                cells.get_mut(dst_off..dst_off + row_bytes),
            ) {
                dst.copy_from_slice(src);
            }
            if row % 2 == 0 {
                let ch = 12 + ((row / 2) % 18);
                let at = dst_off + ch * CELL_BYTES;
                if let Some(slot) = cells.get_mut(at..at + 3) {
                    slot.copy_from_slice(&[
                        49 + low_u8_usize(ch % 12),
                        low_u8_usize((ch % 2) + 5),
                        0x38,
                    ]);
                }
            }
        }
        patterns.push(
            Pattern::new(pat.rows(), cc, cells.into_boxed_slice()).map_err(|e| e.to_string())?,
        );
    }
    let pat_count = patterns.len();
    let order_vec: Vec<u8> = (0_usize..43)
        .map(|index| low_u8_usize(index % pat_count))
        .collect();
    let orders = NonEmptyVec::try_from_vec(order_vec).map_err(|e| e.to_string())?;
    let speed = NonZeroU8::new(6).ok_or_else(|| String::from("speed 6 non-zero"))?;
    let tempo = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let expanded = with_module_parts(base, |p| {
        p.channels = cc;
        p.patterns = patterns.into_boxed_slice();
        p.orders = orders;
        p.default_speed = speed;
        p.default_tempo = tempo;
    })?;
    Ok(space_pad_ft2_header(&write_xm(&expanded)?))
}

fn e2e_tone_wave() -> Vec<f32> {
    (0..32_usize)
        .map(|frame| {
            let level = round_i32(127.0 * ((2.0 * PI * usize_to_f64(frame)) / 32.0).sin());
            if level == 0 {
                0.0_f32
            } else {
                f64_to_f32(f64::from(level) / 128.0)
            }
        })
        .collect()
}

fn e2e_cells_of(channels: u8, first: CellAt) -> Vec<CellAt> {
    let melody = [
        s3m_note(4, 0),
        s3m_note(4, 4),
        s3m_note(4, 7),
        s3m_note(5, 0),
    ];
    let mut cells = Vec::with_capacity(17);
    cells.push(first);
    for step in 0_usize..15 {
        let note_val = melody
            .get((step + 1) % melody.len())
            .copied()
            .unwrap_or_else(|| s3m_note(4, 0));
        cells.push((low_u16_usize((step + 1) * 4), 0, note_val, 1, 0, 0, 0));
    }
    cells.push((0, channels.saturating_sub(1), s3m_note(3, 7), 1, 0, 0, 0));
    cells
}

fn build_e2e_crafted_songs() -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let tone_wave = e2e_tone_wave();

    let mod_base = mod_song_of(ModSong {
        patterns: vec![pattern_of(
            64,
            4,
            &e2e_cells_of(
                4,
                (0, 0, s3m_note(4, 0), 1, 0, Effect::Extended.as_u8(), 0x5b),
            ),
        )?],
        orders: vec![0],
        instruments: vec![mod_instrument_of("tone", &tone_wave, true, 0)?],
    })?;
    let mod_song = with_module_parts(&mod_base, |p| p.title = Box::from("MOD crafted"))?;

    let mtm_base = mtm_song_of(MtmSong {
        patterns: vec![pattern_of(
            64,
            2,
            &e2e_cells_of(
                2,
                (
                    0,
                    0,
                    s3m_note(4, 0),
                    1,
                    0,
                    Effect::VibratoHalfDepth.as_u8(),
                    0x48,
                ),
            ),
        )?],
        orders: vec![0],
        instruments: vec![mtm_instrument_of("tone", &tone_wave, true, 0)?],
        pans: vec![3, 12],
    })?;
    let mtm_song = with_module_parts(&mtm_base, |p| p.title = Box::from("MTM crafted"))?;

    let stm_base = stm_song_of(StmSong {
        patterns: vec![pattern_of(
            64,
            4,
            &e2e_cells_of(
                4,
                (
                    0,
                    0,
                    s3m_note(4, 0),
                    1,
                    0x50,
                    Effect::ArpeggioByNote.as_u8(),
                    0x37,
                ),
            ),
        )?],
        orders: vec![0],
        instruments: vec![stm_instrument_of("tone", &tone_wave, true, 8363.0)?],
        tempo: 0x60,
        global_volume: 64,
    })?;
    let stm_song = with_module_parts(&stm_base, |p| p.title = Box::from("STM crafted"))?;

    let ult_base = ult_song_of(UltSong {
        patterns: vec![pattern_of(
            64,
            2,
            &e2e_cells_of(
                2,
                (
                    0,
                    0,
                    s3m_note(4, 0),
                    1,
                    0,
                    Effect::SetVolumeOf256.as_u8(),
                    0x80,
                ),
            ),
        )?],
        orders: vec![0],
        instruments: vec![ult_instrument_of(
            "tone",
            &tone_wave,
            LoopKind::Forward,
            8363.0,
        )?],
        pans: vec![3, 12],
    })?;
    let ult_song = with_module_parts(&ult_base, |p| p.title = Box::from("ULT crafted"))?;

    let mut six69_file = six69_families()
        .into_iter()
        .find(|family| family.name == "slides, lasting on later rows")
        .ok_or_else(|| String::from("crafted 669 family missing"))?
        .file;
    six69_file.title = String::from("Crafted 669");
    six69_file.orders = vec![0, 0, 0, 0];

    let mut far_file = far_families()
        .into_iter()
        .find(|family| family.name == "vibrato")
        .ok_or_else(|| String::from("crafted FAR family missing"))?
        .file;
    far_file.title = String::from("Crafted FAR");
    far_file.orders = vec![0, 0, 0, 0];

    Ok(vec![
        ("crafted.mod", write_mod(&mod_song)?),
        ("crafted.mtm", write_mtm(&mtm_song)?),
        ("crafted.stm", write_stm(&stm_song)?),
        ("crafted.ult", write_ult(&ult_song)?),
        ("crafted.669", lay_out_six69(&six69_file)),
        ("crafted.far", lay_out_far(&far_file)),
    ])
}

fn build_render_edge_xm() -> Result<Vec<u8>, String> {
    let base = song_of(
        1,
        vec![pattern_of(
            4,
            1,
            &[(0, 0, 49, 1, 0, 0, 0), (1, 0, 49, 1, 0, 0, 0)],
        )?],
        vec![0],
        vec![instrument_of(vec![sample_of(
            &quantized_tone(100),
            LoopKind::None,
            0,
            0,
        )?])?],
    )?;
    let speed = NonZeroU8::new(1).ok_or_else(|| String::from("speed 1 non-zero"))?;
    let tempo = Tempo::new(131.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base, |p| {
        p.default_speed = speed;
        p.default_tempo = tempo;
    })?;
    write_xm(&module)
}

fn build_render_band_xm() -> Result<Vec<u8>, String> {
    const C4: u8 = 49;
    let cells: [CellAt; 8] = [
        (0, 0, C4, 1, 0x40, 0, 0),
        (0, 1, C4 + 7, 2, 0x30, 0, 0),
        (2, 2, C4 - 12, 3, 0x40, Effect::VolSlide.as_u8(), 0x04),
        (4, 3, C4 + 4, 1, 0, Effect::Vibrato.as_u8(), 0x46),
        (6, 0, C4 + 12, 2, 0x20, 0, 0),
        (9, 1, C4 + 2, 3, 0, Effect::PortaUp.as_u8(), 0x08),
        (12, 2, C4 - 5, 1, 0x40, 0, 0),
        (15, 3, C4, 2, 0x10, Effect::VolSlide.as_u8(), 0x20),
    ];
    let second: Vec<CellAt> = cells
        .iter()
        .map(|&(row, ch, note, inst, vol, eff, param)| (15 - row, ch, note, inst, vol, eff, param))
        .collect();
    let instruments = vec![
        instrument_of(vec![sample_of(&quantized_tone(700), LoopKind::None, 0, 0)?])?,
        instrument_of(vec![sample_of(
            &quantized_tone(400),
            LoopKind::Forward,
            100,
            250,
        )?])?,
        instrument_of(vec![sample_of(
            &quantized_tone(600),
            LoopKind::PingPong,
            200,
            300,
        )?])?,
    ];
    let base = song_of(
        4,
        vec![pattern_of(16, 4, &cells)?, pattern_of(16, 4, &second)?],
        vec![0, 1, 0],
        instruments,
    )?;
    let speed = NonZeroU8::new(3).ok_or_else(|| String::from("speed 3 non-zero"))?;
    let tempo = Tempo::new(131.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base, |p| {
        p.default_speed = speed;
        p.default_tempo = tempo;
    })?;
    write_xm(&module)
}

fn build_render_duet_xm() -> Result<Vec<u8>, String> {
    const C4: u8 = 49;
    let cells: [CellAt; 2] = [(0, 0, C4, 1, 0x40, 0, 0), (0, 1, C4 + 7, 2, 0x40, 0, 0)];
    let instruments = vec![
        instrument_of(vec![sample_of(
            &quantized_tone(400),
            LoopKind::Forward,
            0,
            400,
        )?])?,
        instrument_of(vec![sample_of(
            &quantized_tone(250),
            LoopKind::Forward,
            0,
            250,
        )?])?,
    ];
    let base = song_of(2, vec![pattern_of(8, 2, &cells)?], vec![0], instruments)?;
    let speed = NonZeroU8::new(3).ok_or_else(|| String::from("speed 3 non-zero"))?;
    let tempo = Tempo::new(131.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base, |p| {
        p.default_speed = speed;
        p.default_tempo = tempo;
    })?;
    write_xm(&module)
}

fn build_zip_short_xm(note: u8) -> Result<Vec<u8>, String> {
    let cells: [CellAt; 4] = [
        (0, 0, note, 1, 0x40, 0, 0),
        (4, 1, note + 7, 2, 0x30, 0, 0),
        (8, 0, note + 12, 1, 0x20, 0, 0),
        (12, 1, note - 5, 2, 0x40, 0, 0),
    ];
    let instruments = vec![
        instrument_of(vec![sample_of(&quantized_tone(700), LoopKind::None, 0, 0)?])?,
        instrument_of(vec![sample_of(
            &quantized_tone(400),
            LoopKind::Forward,
            100,
            250,
        )?])?,
    ];
    let base = song_of(2, vec![pattern_of(16, 2, &cells)?], vec![0], instruments)?;
    let speed = NonZeroU8::new(3).ok_or_else(|| String::from("speed 3 non-zero"))?;
    let tempo = Tempo::new(131.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base, |p| {
        p.default_speed = speed;
        p.default_tempo = tempo;
    })?;
    write_xm(&module)
}

fn build_worklet_song_xm() -> Result<Vec<u8>, String> {
    let base = song_of(
        1,
        vec![pattern_of(8, 1, &[(0, 0, 49, 1, 0, 0, 0)])?],
        vec![0],
        vec![instrument_of(vec![sample_of(
            &quantized_tone(4096),
            LoopKind::Forward,
            0,
            4096,
        )?])?],
    )?;
    let speed = NonZeroU8::new(1).ok_or_else(|| String::from("speed 1 non-zero"))?;
    let module = with_module_parts(&base, |p| {
        p.default_speed = speed;
    })?;
    write_xm(&module)
}

fn build_worklet_stereo_xm(speed_val: u8) -> Result<Vec<u8>, String> {
    let left = with_sample_parts(
        &sample_of(&quantized_tone(4096), LoopKind::Forward, 0, 4096)?,
        |p| p.panning = Some(0),
    )?;
    let right = with_sample_parts(
        &sample_of(&quantized_tone(2048), LoopKind::Forward, 0, 2048)?,
        |p| p.panning = Some(255),
    )?;
    let base = song_of(
        2,
        vec![pattern_of(
            16,
            2,
            &[(0, 0, 49, 1, 0, 0, 0), (0, 1, 56, 2, 0, 0, 0)],
        )?],
        vec![0],
        vec![instrument_of(vec![left])?, instrument_of(vec![right])?],
    )?;
    let speed = NonZeroU8::new(speed_val).ok_or_else(|| String::from("speed must be non-zero"))?;
    let module = with_module_parts(&base, |p| {
        p.default_speed = speed;
    })?;
    write_xm(&module)
}

fn build_worklet_brief_xm() -> Result<Vec<u8>, String> {
    let base = song_of(1, vec![pattern_of(1, 1, &[])?], vec![0], Vec::new())?;
    let speed = NonZeroU8::new(1).ok_or_else(|| String::from("speed 1 non-zero"))?;
    let tempo = Tempo::new(250.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base, |p| {
        p.title = Box::from("brief");
        p.tracker = Box::from("FastTracker v2.00");
        p.default_speed = speed;
        p.default_tempo = tempo;
    })?;
    write_xm(&module)
}

fn build_inspect_stereo_opl_s3m() -> Result<Vec<u8>, String> {
    let vol = SampleVolume::new(64.0).map_err(|e| e.to_string())?;
    let rate = MiddleCRate::new(8363.0).map_err(|e| e.to_string())?;
    let stereo_sample = Sample::new(SampleParts {
        name: Box::from("stereo"),
        data: vec![0.0_f32, 0.25, 0.5, -0.5].into_boxed_slice(),
        right_data: Some(vec![-0.25_f32, 0.5, -0.5, 0.25].into_boxed_slice()),
        opl: None,
        loop_: SampleLoop::None,
        volume: vol,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    })
    .map_err(|e| e.to_string())?;
    let opl_sample = Sample::new(SampleParts {
        name: Box::from("opl"),
        data: Box::new([]),
        right_data: None,
        opl: Some([
            0x21, 0x21, 0x18, 0x00, 0xf4, 0xf4, 0x26, 0x26, 0x00, 0x00, 0x00,
        ]),
        loop_: SampleLoop::None,
        volume: vol,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    })
    .map_err(|e| e.to_string())?;
    let stereo: Instrument = instrument_of_sample("stereo", stereo_sample);
    let opl: Instrument = instrument_of_sample("opl", opl_sample);
    let pattern = pattern_of(64, 2, &[(0, 0, 0, 0, 0, Effect::SetSpeed.as_u8(), 6)])?;
    let song = s3m_song_of(S3mSong {
        patterns: vec![pattern],
        orders: vec![0],
        instruments: vec![stereo, opl],
        pans: vec![51.0, 204.0],
        speed: 6,
        tempo: 125.0,
    })?;
    write_s3m(&song)
}

fn minimal_it_sample() -> ItSample {
    ItSample {
        frames: vec![0.0_f32; 2],
        bits: ItBits::Eight,
        c5_speed: 8_363,
        volume: 64,
        ..ItSample::default()
    }
}

fn note_it_cell(note: u8) -> ItCell {
    ItCell {
        note: Some(note),
        ..ItCell::default()
    }
}

fn build_cells_impulse_it() -> Vec<u8> {
    write_it(&ItSong {
        orders: vec![0],
        patterns: vec![ItPattern {
            rows: 2,
            cells: vec![
                vec![Some(ItCell {
                    note: Some(60),
                    instrument: Some(1),
                    volume: Some(64),
                    command: Some(('A', 6)),
                })],
                vec![Some(note_it_cell(60))],
            ],
        }],
        samples: vec![minimal_it_sample()],
        ..ItSong::default()
    })
}

fn build_draw_64ch_it() -> Vec<u8> {
    let mut row = vec![None; 64];
    if let Some(last) = row.get_mut(63) {
        *last = Some(note_it_cell(60));
    }
    write_it(&ItSong {
        orders: vec![0],
        patterns: vec![ItPattern {
            rows: 1,
            cells: vec![row],
        }],
        samples: vec![minimal_it_sample()],
        ..ItSong::default()
    })
}

fn build_draw_narrow_it() -> Vec<u8> {
    write_it(&ItSong {
        orders: vec![0],
        patterns: vec![ItPattern {
            rows: 1,
            cells: vec![vec![
                Some(note_it_cell(60)),
                None,
                None,
                Some(note_it_cell(60)),
            ]],
        }],
        samples: vec![minimal_it_sample()],
        ..ItSong::default()
    })
}

fn build_draw_30ch_it() -> Vec<u8> {
    write_it(&ItSong {
        orders: vec![0],
        patterns: vec![ItPattern {
            rows: 1,
            cells: vec![vec![Some(note_it_cell(60)); 30]],
        }],
        samples: vec![minimal_it_sample()],
        ..ItSong::default()
    })
}

fn build_draw_contrast_it() -> Vec<u8> {
    write_it(&ItSong {
        orders: vec![0],
        patterns: vec![ItPattern {
            rows: 4,
            cells: vec![
                vec![Some(note_it_cell(60)), Some(note_it_cell(60))],
                vec![Some(note_it_cell(62)), Some(note_it_cell(62))],
                vec![Some(note_it_cell(64)), Some(note_it_cell(64))],
                vec![Some(note_it_cell(65)), Some(note_it_cell(65))],
            ],
        }],
        samples: vec![minimal_it_sample()],
        ..ItSong::default()
    })
}

fn build_ten_min_xm() -> Result<Vec<u8>, String> {
    let vibrato = Effect::Vibrato.as_u8();
    let cells: Vec<CellAt> = (0_u8..32)
        .map(|ch| (0, ch, 49 + (ch % 12), 1, 0, vibrato, 0x42))
        .collect();
    let pattern = pattern_of(64, 32, &cells)?;
    let voice = instrument_of(vec![sample_of(
        &quantized_tone(256),
        LoopKind::Forward,
        0,
        256,
    )?])?;
    let base = song_of(32, vec![pattern], vec![0; 80], vec![voice])?;
    let speed = NonZeroU8::new(6).ok_or_else(|| String::from("speed 6 non-zero"))?;
    let tempo = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base, |p| {
        p.title = Box::from("ten-minute-32ch");
        p.default_speed = speed;
        p.default_tempo = tempo;
    })?;
    write_xm(&module)
}

fn build_large_20mb_xm() -> Result<Vec<u8>, String> {
    const SAMPLE_FRAMES: usize = 10_600_000;
    let mut pcm = vec![0.0_f32; SAMPLE_FRAMES];
    for (i, slot) in pcm.iter_mut().enumerate().take(4096) {
        let q = round_i32(0.35 * (usize_to_f64(i) * 0.05).sin() * 32_768.0).clamp(-32_768, 32_767);
        *slot = if q == 0 {
            0.0_f32
        } else {
            f64_to_f32(f64::from(q) / 32_768.0)
        };
    }
    let base = song_of(
        1,
        vec![pattern_of(8, 1, &[(0, 0, 49, 1, 0, 0, 0)])?],
        vec![0],
        vec![instrument_of(vec![sample_of(&pcm, LoopKind::None, 0, 0)?])?],
    )?;
    let speed = NonZeroU8::new(1).ok_or_else(|| String::from("speed 1 non-zero"))?;
    let tempo = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let module = with_module_parts(&base, |p| {
        p.title = Box::from("twenty-mb-reclaim");
        p.default_speed = speed;
        p.default_tempo = tempo;
    })?;
    let bytes = write_xm(&module)?;
    if bytes.len() < LARGE_SONG_MIN_BYTES {
        return Err(format!(
            "large-20mb.xm must be >= {LARGE_SONG_MIN_BYTES} bytes, got {}",
            bytes.len()
        ));
    }
    Ok(bytes)
}

fn rand_range(rng: &mut XorShift32, min: usize, max_inclusive: usize) -> usize {
    if max_inclusive <= min {
        return min;
    }
    min + rng.next_usize(max_inclusive - min + 1)
}

fn gen_s3m_entry(rng: &mut XorShift32, patterns: usize) -> u8 {
    if rng.next_bool() {
        low_u8_usize(rng.next_usize(patterns))
    } else {
        match rng.next_bounded(3) {
            0 => 9,
            1 => END,
            _ => MARKER,
        }
    }
}

fn gen_s3m_layout(rng: &mut XorShift32) -> Layout {
    let patterns = rand_range(rng, 1, 3);
    let lead_len = rng.next_usize(3);
    let lead: Vec<u8> = (0..lead_len)
        .map(|_| if rng.next_bool() { END } else { MARKER })
        .collect();
    let before_len = rand_range(rng, 1, 3);
    let before: Vec<u8> = (0..before_len)
        .map(|_| gen_s3m_entry(rng, patterns))
        .collect();
    let middle_len = rand_range(rng, 1, 2);
    let mid_min = 1_usize.min(patterns - 1);
    let middle: Vec<u8> = (0..middle_len)
        .map(|_| {
            if rng.next_bool() {
                low_u8_usize(rand_range(rng, mid_min, patterns - 1))
            } else {
                9
            }
        })
        .collect();
    let after_len = rand_range(rng, 1, 3);
    let after: Vec<u8> = (0..after_len)
        .map(|_| gen_s3m_entry(rng, patterns))
        .collect();
    let across = rng.next_bool();
    let across_seed = usize::try_from(rng.next_u32()).unwrap_or(0);
    let jump_count = rng.next_usize(3);
    let mut raw_jumps = Vec::with_capacity(jump_count);
    for _ in 0..jump_count {
        let pat = rng.next_usize(patterns);
        let target = low_u8_usize(rng.next_usize(13));
        raw_jumps.push((pat, target));
    }

    let mut entries =
        Vec::with_capacity(lead.len() + before.len() + 1 + middle.len() + 1 + after.len());
    entries.extend_from_slice(&lead);
    entries.extend_from_slice(&before);
    entries.push(END);
    entries.extend_from_slice(&middle);
    entries.push(END);
    entries.extend_from_slice(&after);

    let mut jumps = BTreeMap::new();
    if across {
        let across_target =
            low_u8_usize(lead.len() + before.len() + 1 + (across_seed % middle.len()));
        jumps.insert(0, across_target);
        for (pat, target) in raw_jumps {
            if pat != 0 {
                jumps.insert(pat, target);
            }
        }
    } else {
        for (pat, target) in raw_jumps {
            jumps.insert(pat, target);
        }
    }
    Layout {
        entries,
        patterns,
        jumps,
    }
}

fn gen_s3m_back_layout(rng: &mut XorShift32) -> Layout {
    let lead_len = rng.next_usize(2);
    let lead: Vec<u8> = (0..lead_len)
        .map(|_| if rng.next_bool() { END } else { MARKER })
        .collect();
    let first_rest_len = rng.next_usize(3);
    let first_rest: Vec<u8> = (0..first_rest_len)
        .map(|_| if rng.next_bool() { 1 } else { 9 })
        .collect();
    let second_rest_len = rng.next_usize(3);
    let second_rest: Vec<u8> = (0..second_rest_len)
        .map(|_| if rng.next_bool() { 1 } else { 9 })
        .collect();
    let after_len = rng.next_usize(3);
    const AFTER_POOL: [u8; 5] = [0, 1, 2, 9, END];
    let after: Vec<u8> = (0..after_len)
        .map(|_| {
            let idx = rng.next_usize(AFTER_POOL.len());
            AFTER_POOL.get(idx).copied().unwrap_or(0)
        })
        .collect();

    let mut entries = Vec::with_capacity(
        lead.len() + 2 + first_rest.len() + 1 + 1 + second_rest.len() + 1 + after.len(),
    );
    entries.extend_from_slice(&lead);
    entries.push(0);
    entries.push(1);
    entries.extend_from_slice(&first_rest);
    entries.push(END);
    entries.push(2);
    entries.extend_from_slice(&second_rest);
    entries.push(END);
    entries.extend_from_slice(&after);

    let second = low_u8_usize(lead.len() + 2 + first_rest.len() + 1);
    let back = low_u8_usize(lead.len() + 1);
    let jumps = BTreeMap::from([(0, second), (2, back)]);
    Layout {
        entries,
        patterns: 3,
        jumps,
    }
}

fn gen_xm_layout(rng: &mut XorShift32) -> (Layout, u16) {
    let patterns = rand_range(rng, 1, 3);
    let rest_len = rand_range(rng, 2, 4);
    let upper = (patterns - 1).max(1);
    let mut entries = Vec::with_capacity(1 + rest_len);
    entries.push(0);
    for _ in 0..rest_len {
        let entry = if rng.next_bool() {
            low_u8_usize(rand_range(rng, 1, upper))
        } else {
            9
        };
        entries.push(entry);
    }
    let jump_seed = usize::try_from(rng.next_u32()).unwrap_or(0);
    let restart_seed = usize::try_from(rng.next_u32()).unwrap_or(0);
    let tail = entries.len() - 1;
    let jump_target = low_u8_usize(2 + (jump_seed % tail));
    let restart = low_u16_usize(1 + (restart_seed % tail));
    let layout = Layout {
        entries,
        patterns,
        jumps: jump_from(0, jump_target),
    };
    (layout, restart)
}

fn gen_stm_file(rng: &mut XorShift32) -> Result<Vec<u8>, String> {
    let before_len = rand_range(rng, 1, 3);
    let before: Vec<u8> = (0..before_len)
        .map(|_| low_u8_usize(rng.next_usize(3)))
        .collect();
    let after_len = rand_range(rng, 1, 3);
    let after: Vec<u8> = (0..after_len)
        .map(|_| low_u8_usize(rng.next_usize(3)))
        .collect();
    let mut patterns = Vec::with_capacity(3);
    for _ in 0..3 {
        if rng.next_bool() {
            let row = low_u16_usize(rng.next_usize(64));
            let target = low_u8_usize(rng.next_usize(9));
            patterns.push(pattern_of(
                64,
                4,
                &[(row, 0, 0, 0, 0, Effect::JumpAtPatternEnd.as_u8(), target)],
            )?);
        } else {
            patterns.push(pattern_of(64, 4, &[])?);
        }
    }
    let mut entries = Vec::with_capacity(before.len() + 1 + after.len());
    entries.extend_from_slice(&before);
    entries.push(STM_END);
    entries.extend_from_slice(&after);
    stm_file_of(&patterns, &entries)
}

fn moves_play(effect: u8, parameter: u8) -> bool {
    effect == Effect::Jump.as_u8()
        || effect == Effect::JumpAtPatternEnd.as_u8()
        || effect == Effect::PatternBreak.as_u8()
        || (effect == Effect::Extended.as_u8() && (parameter >> 4) == Extended::Loop.as_u8())
        || (effect == Effect::ExtendedSt3.as_u8() && (parameter >> 4) == St3Extended::Loop.as_u8())
}

fn jumps_at(module: &Module, order: u16, row: u16) -> bool {
    let Some(pat_idx) = module.order_pattern(usize::from(order)) else {
        return false;
    };
    let Some(pattern) = module.patterns().get(usize::from(pat_idx)) else {
        return false;
    };
    let channels = usize::from(module.channels().get());
    let rows = usize::from(pattern.rows().get());
    let row_usize = usize::from(row);
    let cells = pattern.cells();
    for channel in 0..channels {
        let at = (row_usize * channels + channel) * CELL_BYTES;
        let eff = cells
            .get(at + CellField::Effect.offset())
            .copied()
            .unwrap_or(0);
        let param = cells
            .get(at + CellField::Parameter.offset())
            .copied()
            .unwrap_or(0);
        if moves_play(eff, param) {
            return true;
        }
    }
    if row_usize + 1 != rows {
        return false;
    }
    for cell in cells.chunks_exact(CELL_BYTES) {
        if cell.get(CellField::Effect.offset()).copied() == Some(Effect::JumpAtPatternEnd.as_u8()) {
            return true;
        }
    }
    false
}

fn walked_next(
    module: &Module,
    order: u16,
    row: u16,
    loops: bool,
    restart: usize,
) -> Option<(u16, u16)> {
    let end = module.total_orders();
    let mut at_order = usize::from(order);
    let mut at_row = usize::from(row) + 1;
    let mut guard = 0_usize;
    while at_row >= usize::from(rows_of(module, at_order)) {
        at_row -= usize::from(rows_of(module, at_order));
        let next = next_order(module, at_order);
        let leaves = next >= end;
        if leaves && !loops {
            return None;
        }
        at_order = if leaves { restart } else { next };
        guard += 1;
        if guard > end.saturating_add(4) {
            return None;
        }
    }
    Some((low_u16_usize(at_order), low_u16_usize(at_row)))
}

fn rows_played(
    song: &Song,
    mode: PlaybackMode,
    from: Option<(u16, u16)>,
    subsong: usize,
) -> Result<(Vec<(u16, u16)>, bool), String> {
    let mut engine = song
        .engine_for_subsong(subsong, ORDER_WALK_RATE, mode, None)
        .map_err(|err| format!("engine_for_subsong({subsong}): {err}"))?;
    if let Some((order, row)) = from {
        engine.seek(usize::from(order), usize::from(row));
    }
    let mut view = EngineView::empty(song.module().channels());
    let mut rows = Vec::new();
    for _ in 0..ORDER_WALK_MOST_TICKS {
        if engine.ended() {
            break;
        }
        engine.advance_tick();
        engine.view_into(&mut view);
        if view.tick == 0 && !engine.ended() {
            rows.push((low_u16_usize(view.order), low_u16_usize(view.row)));
        }
    }
    Ok((rows, engine.ended()))
}

fn write_row_steps(out: &mut ByteWriter, rows: &[(u16, u16)]) {
    out.u32_le(low_u32_usize(rows.len()));
    for &(order, row) in rows {
        out.u16_le(order);
        out.u16_le(row);
    }
}

fn build_order_walk_cases() -> Result<Vec<u8>, String> {
    let mut rng = XorShift32::new(ORDER_WALK_SEED);
    let mut out = ByteWriter::cp437();
    out.raw(ORDER_WALK_MAGIC);

    out.u32_le(low_u32_usize(ORDER_WALK_MAIN_COUNT));
    let mut end_inside = 0_usize;
    let mut leading_end = 0_usize;
    let mut unwritten = 0_usize;
    let mut goes_on_after_leaving = 0_usize;
    let mut seek_outside_the_pass = 0_usize;
    let mut scream_tracker_2 = 0_usize;

    for _ in 0..ORDER_WALK_MAIN_COUNT {
        let (bytes, leading) = match rng.next_bounded(3) {
            0 => {
                let layout = if rng.next_bool() {
                    gen_s3m_layout(&mut rng)
                } else {
                    gen_s3m_back_layout(&mut rng)
                };
                let is_leading = layout
                    .entries
                    .first()
                    .is_some_and(|&entry| entry == END || entry == MARKER);
                (s3m_file(&layout)?, is_leading)
            }
            1 => {
                let (layout, restart) = gen_xm_layout(&mut rng);
                (xm_file(&layout, restart)?, false)
            }
            _ => (gen_stm_file(&mut rng)?, false),
        };

        out.u8(u8::from(leading));
        out.u32_le(low_u32_usize(bytes.len()));
        out.raw(&bytes);

        match Song::open(&bytes) {
            Err(_) => {
                out.u8(0);
            }
            Ok(song) => {
                out.u8(1);
                let module = song.module();
                if module.format() == ModuleFormat::Stm {
                    scream_tracker_2 += 1;
                }
                if !module.sequence_ends().is_empty() {
                    end_inside += 1;
                }
                if leading {
                    leading_end += 1;
                }
                if module
                    .orders()
                    .iter()
                    .any(|&pattern| usize::from(pattern) >= module.patterns().len())
                {
                    unwritten += 1;
                }

                let (loop_rows, _) = rows_played(&song, PlaybackMode::Loop, None, 0)?;
                write_row_steps(&mut out, &loop_rows);

                let (pass_rows, pass_ended) = rows_played(&song, PlaybackMode::Pass, None, 0)?;
                out.u8(u8::from(pass_ended));
                write_row_steps(&mut out, &pass_rows);

                let restart = usize::from(module.restart_order());
                for at in 0..pass_rows.len().saturating_sub(1) {
                    if let Some(&(ord, row)) = pass_rows.get(at) {
                        if jumps_at(module, ord, row) {
                            continue;
                        }
                        if walked_next(module, ord, row, false, restart).is_none() {
                            if at + 2 < pass_rows.len() {
                                goes_on_after_leaving += 1;
                            }
                            break;
                        }
                    }
                }

                let own: HashSet<(u16, u16)> = pass_rows.iter().copied().collect();
                let mut outside: Option<(u16, u16)> = None;
                'find_outside: for order in 0..module.orders().len() {
                    let ord_u16 = low_u16_usize(order);
                    let row_count = rows_of(module, order);
                    for row in 0..row_count {
                        if !own.contains(&(ord_u16, row)) {
                            outside = Some((ord_u16, row));
                            break 'find_outside;
                        }
                    }
                }

                if let Some((out_ord, out_row)) = outside {
                    seek_outside_the_pass += 1;
                    let (out_rows, out_ended) =
                        rows_played(&song, PlaybackMode::Pass, Some((out_ord, out_row)), 0)?;
                    out.u8(1);
                    out.u16_le(out_ord);
                    out.u16_le(out_row);
                    out.u8(u8::from(out_ended));
                    write_row_steps(&mut out, &out_rows);
                } else {
                    out.u8(0);
                }
            }
        }
    }

    for &(label, count) in &[
        ("endInside", end_inside),
        ("leadingEnd", leading_end),
        ("unwritten", unwritten),
        ("goesOnAfterLeaving", goes_on_after_leaving),
        ("seekOutsideThePass", seek_outside_the_pass),
        ("screamTracker2", scream_tracker_2),
    ] {
        if count <= 10 {
            return Err(format!(
                "order-walk main premise counter '{label}' is only {count} (must exceed 10)"
            ));
        }
    }

    out.u32_le(low_u32_usize(ORDER_WALK_LATER_COUNT));
    let mut later_songs = 0_usize;
    let mut wraps = 0_usize;
    let mut extra_orders = 0_usize;
    let mut into_earlier_song = 0_usize;

    for _ in 0..ORDER_WALK_LATER_COUNT {
        let layout = if rng.next_bool() {
            gen_s3m_layout(&mut rng)
        } else {
            gen_s3m_back_layout(&mut rng)
        };
        let bytes = s3m_file(&layout)?;
        out.u32_le(low_u32_usize(bytes.len()));
        out.raw(&bytes);

        match Song::open(&bytes) {
            Err(_) => {
                out.u8(0);
            }
            Ok(song) => {
                out.u8(1);
                let module = song.module();
                if module.extra_orders().is_some() {
                    extra_orders += 1;
                }
                let song_count = song.song_count();
                out.u16_le(low_u16_usize(song_count));

                let mut earlier: HashSet<(u16, u16)> = HashSet::new();
                let mut prev_pass: Vec<(u16, u16)> = Vec::new();
                for subsong in 0..song_count {
                    let (p_rows, _) = rows_played(&song, PlaybackMode::Pass, None, subsong)?;
                    let (l_rows, _) = rows_played(&song, PlaybackMode::Loop, None, subsong)?;
                    write_row_steps(&mut out, &p_rows);
                    write_row_steps(&mut out, &l_rows);

                    if subsong > 0 {
                        later_songs += 1;
                        earlier.extend(prev_pass.iter().copied());
                        if let Some(&(start_ord, _)) = l_rows.first() {
                            let span_restart = usize::from(start_ord);
                            for at in 0..l_rows.len().saturating_sub(1) {
                                if let Some(&(from_ord, from_row)) = l_rows.get(at) {
                                    if jumps_at(module, from_ord, from_row) {
                                        continue;
                                    }
                                    let next = l_rows.get(at + 1).copied();
                                    let walk =
                                        walked_next(module, from_ord, from_row, true, span_restart);
                                    if let Some(step) = walk
                                        && earlier.contains(&step)
                                    {
                                        into_earlier_song += 1;
                                        continue;
                                    }
                                    if next == Some((start_ord, 0)) && from_ord != start_ord {
                                        wraps += 1;
                                    }
                                }
                            }
                        }
                    }
                    prev_pass = p_rows;
                }
            }
        }
    }

    for &(label, count) in &[
        ("laterSongs", later_songs),
        ("wraps", wraps),
        ("extraOrders", extra_orders),
        ("intoEarlierSong", into_earlier_song),
    ] {
        if count <= 10 {
            return Err(format!(
                "order-walk later-song premise counter '{label}' is only {count} (must exceed 10)"
            ));
        }
    }

    let edge_bytes = [
        xm_file(&list_of(&[0, 1, 2], 3, jump_from(0, 2)), 1)?,
        xm_file(&list_of(&[0, 1, 2], 3, jump_from(0, 3)), 1)?,
        s3m_file(&list_of(&[0, END, 1, 2], 3, jump_from(0, 2)))?,
    ];
    out.u32_le(low_u32_usize(edge_bytes.len()));
    for bytes in &edge_bytes {
        let song = Song::open(bytes)
            .map_err(|err| format!("order-walk edge case refused by Song::open: {err:?}"))?;
        let (pass_rows, _) = rows_played(&song, PlaybackMode::Pass, None, 0)?;
        out.u32_le(low_u32_usize(bytes.len()));
        out.raw(bytes);
        write_row_steps(&mut out, &pass_rows);
    }

    Ok(out.into_bytes())
}

fn write_atomic_if_changed(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Ok(existing) = fs::read(path)
        && existing == bytes
    {
        return Ok(());
    }
    let parent = path
        .parent()
        .ok_or_else(|| format!("fixture path '{}' has no parent directory", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|err| format!("failed to create directory '{}': {err}", parent.display()))?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("fixture");
    let pid = std::process::id();
    let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.{pid}.{seq}.tmp"));
    fs::write(&tmp, bytes)
        .map_err(|err| format!("failed to write temp file '{}': {err}", tmp.display()))?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "failed to rename '{}' to '{}': {err}",
            tmp.display(),
            path.display()
        ));
    }
    Ok(())
}

fn write_ascii_patch(target: &mut [u8], offset: usize, text: &str) {
    for (idx, byte) in text.bytes().enumerate() {
        if let Some(slot) = target.get_mut(offset + idx) {
            *slot = byte;
        }
    }
}

fn build_features_multi_s3m() -> Result<Vec<u8>, String> {
    let wave = multi_song_saw();
    let pat0 = pattern_of(
        64,
        2,
        &[
            (0, 0, s3m_note(4, 0), 1, 0, 0, 0),
            (3, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
        ],
    )?;
    let pat1 = pattern_of(
        64,
        2,
        &[
            (0, 1, s3m_note(5, 0), 1, 0, 0, 0),
            (7, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
        ],
    )?;
    let module = s3m_song_of(S3mSong {
        patterns: vec![pat0, pat1],
        orders: vec![0, 0, 1, 1],
        instruments: vec![s3m_instrument_of(
            "saw",
            &wave,
            true,
            f64::from(MIDDLE_C_RATE),
        )?],
        pans: vec![51.0, 204.0],
        speed: 3,
        tempo: 150.0,
    })?;
    let mut bytes = write_s3m(&module)?;
    if let Some(slot) = bytes.get_mut(96..100) {
        slot.copy_from_slice(&[0, 0xff, 1, 0xff]);
    }
    Ok(bytes)
}

fn build_features_short_s3m() -> Result<Vec<u8>, String> {
    let wave = multi_song_saw();
    let pat = pattern_of(
        64,
        1,
        &[
            (0, 0, s3m_note(4, 0), 1, 0, 0, 0),
            (1, 0, 0, 0, 0, Effect::PatternBreak.as_u8(), 0),
        ],
    )?;
    let module = s3m_song_of(S3mSong {
        patterns: vec![pat],
        orders: vec![0],
        instruments: vec![s3m_instrument_of(
            "saw",
            &wave,
            true,
            f64::from(MIDDLE_C_RATE),
        )?],
        pans: vec![119.0],
        speed: 2,
        tempo: 200.0,
    })?;
    write_s3m(&module)
}

fn build_features_noise_mod() -> Vec<u8> {
    let mut seed: u32 = 0x2026_1201;
    let mut data = Vec::with_capacity(4096);
    for _ in 0..4096 {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        data.push(u8::try_from(seed & 0xff).unwrap_or(0));
    }
    raw_mod(&RawModFile {
        title: String::new(),
        samples: vec![RawModSample {
            name: String::new(),
            length: 2048,
            finetune: 0,
            volume: 64,
            loop_start: 0,
            loop_length: 2048,
            data,
        }],
        song_length: 1,
        restart: 0x7f,
        orders: vec![0],
        signature: String::from("M.K."),
        patterns: vec![vec![
            (0, 0, 214, 1, 0, 0),
            (16, 3, 0, 0, 0x0e, 0x00),
            (32, 3, 0, 0, 0x0e, 0x01),
        ]],
        pattern_bytes: None,
    })
}

fn build_features_msg_669() -> Vec<u8> {
    let mut bytes = lay_out_six69(&Six69File {
        magic: Six69Magic::Composer,
        title: String::from("Line One Title"),
        samples: vec![Six69Sample {
            name: String::from("s"),
            frames: vec![128, 192, 64, 128],
            loop_start: 0,
            loop_end: 0,
        }],
        patterns: vec![Six69Pattern {
            cells: Vec::new(),
            speed: 4,
            break_row: 63,
        }],
        orders: vec![0],
        restart: 0,
    });
    write_ascii_patch(&mut bytes, 2 + 36, "Second Line");
    write_ascii_patch(&mut bytes, 2 + 72, "Third Line");
    bytes
}

fn build_features_msg_mtm() -> Vec<u8> {
    let mut bytes = raw_mtm(&RawMtmFile {
        version: 0x10,
        title: String::from("mtm-msg"),
        last_order: 0,
        orders: vec![0],
        rows: 64,
        channels: 1,
        pans: vec![7],
        tracks: Vec::new(),
        patterns: vec![vec![0]],
        comment_bytes: 80,
        samples: Vec::new(),
    });
    let comment_offset = bytes.len().saturating_sub(80);
    if let Some(region) = bytes.get_mut(comment_offset..) {
        region.fill(0);
    }
    write_ascii_patch(&mut bytes, comment_offset, "MTM Comment 1");
    write_ascii_patch(&mut bytes, comment_offset + 40, "MTM Comment 2");
    bytes
}

fn build_features_msg_ult() -> Vec<u8> {
    let mut bytes = raw_ult(&RawUltFile {
        version: 0x34,
        title: String::from("ult-msg"),
        message_lines: 2,
        samples: Vec::new(),
        orders: vec![0],
        channels: 1,
        patterns: 1,
        pans: vec![7],
        events: Vec::new(),
    });
    if let Some(region) = bytes.get_mut(48..48 + 64) {
        region.fill(0x20);
    }
    write_ascii_patch(&mut bytes, 48, "ULT Line A");
    write_ascii_patch(&mut bytes, 48 + 32, "ULT Line B");
    bytes
}

fn build_features_msg_far() -> Result<Vec<u8>, String> {
    let base = lay_out_far(&FarFile {
        title: String::from("far-msg"),
        speed: 6,
        pans: vec![7; 16],
        channels_on: vec![true; 16],
        patterns: vec![FarPattern {
            rows: 1,
            cells: Vec::new(),
            break_row: 0,
        }],
        orders: vec![0],
        restart: 0,
        samples: Vec::new(),
    });
    let mut msg_bytes = vec![0x20_u8; 132];
    write_ascii_patch(&mut msg_bytes, 0, "FAR Note");
    let head = base
        .get(..98)
        .ok_or_else(|| String::from("far base shorter than 98"))?;
    let tail = base
        .get(98..)
        .ok_or_else(|| String::from("far base tail missing"))?;
    let mut out = Vec::with_capacity(base.len() + msg_bytes.len());
    out.extend_from_slice(head);
    out.extend_from_slice(&msg_bytes);
    out.extend_from_slice(tail);
    let old_header_len = out
        .get(47..49)
        .and_then(|s| <[u8; 2]>::try_from(s).ok())
        .map(u16::from_le_bytes)
        .ok_or_else(|| String::from("far header length slice missing"))?;
    let msg_len_u16 = low_u16_usize(msg_bytes.len());
    if let Some(slot) = out.get_mut(47..49) {
        slot.copy_from_slice(&old_header_len.wrapping_add(msg_len_u16).to_le_bytes());
    }
    if let Some(slot) = out.get_mut(96..98) {
        slot.copy_from_slice(&msg_len_u16.to_le_bytes());
    }
    Ok(out)
}

/// Atomically writes all 41 special fixtures under `dir` (and `dir/e2e-crafted`) when missing or changed.
///
/// # Errors
/// Fails on directory creation, synthesis, or file I/O error.
pub fn write_special_fixtures(dir: &Path) -> Result<usize, String> {
    let e2e_dir = dir.join("e2e-crafted");
    fs::create_dir_all(&e2e_dir)
        .map_err(|err| format!("failed to create '{}': {err}", e2e_dir.display()))?;

    let mut count = 0_usize;

    for name in SHOWCASE_XM.iter().chain(SHOWCASE_S3M.iter()) {
        let bytes = showcase_module(name)?;
        write_atomic_if_changed(&dir.join(name), &bytes)?;
        count += 1;
    }

    let core_specials: [(&str, Vec<u8>); 5] = [
        ("multi-song.s3m", multi_song_s3m()?),
        (
            "multi-song-reordered.s3m",
            songs_s3m(&[0, 1, S3M_ORDER_END, 4, S3M_ORDER_END, 5, 2, 3])?,
        ),
        ("mod-filter.mod", mod_filter_song()?),
        ("play-as.xm", play_as_xm()?),
        ("smoke-lead.xm", smoke_lead_xm()?),
    ];
    for (name, bytes) in core_specials {
        write_atomic_if_changed(&dir.join(name), &bytes)?;
        count += 1;
    }

    for (name, bytes) in build_e2e_crafted_songs()? {
        write_atomic_if_changed(&e2e_dir.join(name), &bytes)?;
        count += 1;
    }

    let extra_fixtures: [(&str, Vec<u8>); 25] = [
        ("render-edge.xm", build_render_edge_xm()?),
        ("render-band.xm", build_render_band_xm()?),
        ("render-duet.xm", build_render_duet_xm()?),
        ("zip-short-49.xm", build_zip_short_xm(49)?),
        ("zip-short-52.xm", build_zip_short_xm(52)?),
        ("zip-short-44.xm", build_zip_short_xm(44)?),
        ("worklet-song.xm", build_worklet_song_xm()?),
        ("worklet-stereo.xm", build_worklet_stereo_xm(1)?),
        ("worklet-stereo-speed2.xm", build_worklet_stereo_xm(2)?),
        ("worklet-brief.xm", build_worklet_brief_xm()?),
        ("inspect-stereo-opl.s3m", build_inspect_stereo_opl_s3m()?),
        ("cells-impulse.it", build_cells_impulse_it()),
        ("draw-64ch.it", build_draw_64ch_it()),
        ("draw-narrow.it", build_draw_narrow_it()),
        ("draw-30ch.it", build_draw_30ch_it()),
        ("draw-contrast.it", build_draw_contrast_it()),
        ("ten-min.xm", build_ten_min_xm()?),
        ("order-walk-cases.bin", build_order_walk_cases()?),
        ("features-multi.s3m", build_features_multi_s3m()?),
        ("features-short.s3m", build_features_short_s3m()?),
        ("features-noise.mod", build_features_noise_mod()),
        ("features-msg.669", build_features_msg_669()),
        ("features-msg.mtm", build_features_msg_mtm()),
        ("features-msg.ult", build_features_msg_ult()),
        ("features-msg.far", build_features_msg_far()?),
    ];
    for (name, bytes) in extra_fixtures {
        write_atomic_if_changed(&dir.join(name), &bytes)?;
        count += 1;
    }

    let large_path = dir.join("large-20mb.xm");
    let large_up_to_date = fs::metadata(&large_path)
        .ok()
        .is_some_and(|meta| meta.len() == LARGE_20MB_EXPECTED_LEN);
    if !large_up_to_date {
        let bytes = build_large_20mb_xm()?;
        write_atomic_if_changed(&large_path, &bytes)?;
    }
    count += 1;

    Ok(count)
}
