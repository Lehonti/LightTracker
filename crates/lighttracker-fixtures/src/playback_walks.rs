use std::cmp::Ordering;
use std::num::NonZeroU8;
use std::path::Path;

use lighttracker_engine::{
    Amplification, Effect, EngineView, FrequencyModel, GlobalVolume, LoopKind, MIDDLE_C_RATE,
    MiddleCRate, ModuleFormat, OPL_PATCH_BYTES, PlaybackMode, Sample, SampleLoop, SampleParts,
    SampleVolume, ScreamTrackerRuleOptions, Song, Tempo, Tuning, clamp_seek_target,
    fast_tracker_rules, instrument_of_sample, scream_tracker_rules,
};
use sha2::{Digest, Sha256};

use crate::corpus::{corpus_entries, write_bytes_atomic};
use crate::primitives::{f64_to_usize_trunc, low_u8_usize, u64_to_f64, usize_to_f64};
use crate::s3m_song::{S3mSong, s3m_song_of};
use crate::s3m_writer::write_s3m;
use crate::song::{pattern_of, sample_loop, song_of, with_module_parts};
use crate::xm_writer::write_xm;

const MAX_STEP_BUFFER_FRAMES: usize = 8_320;
const WALK_FILE_MAGIC: &[u8; 5] = b"LTWK\x01";
const SUITE_SAMPLE_RATES: [f64; 6] = [8_000.0, 22_050.0, 44_100.0, 48_000.0, 96_000.0, 192_000.0];
const OPL_TEST_PATCH: [u8; OPL_PATCH_BYTES] = [
    0x21, 0x21, 0x08, 0x00, 0xf2, 0xf2, 0x34, 0x34, 0x01, 0x00, 0x06,
];
const STEREO_SEPARATION_CHOICES: [f64; 6] = [0.0, 50.0, 73.25, 100.0, 150.0, 200.0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WritePlaybackWalksOptions {
    pub count: usize,
    pub seed: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WritePlaybackWalksSummary {
    pub walk_count: usize,
    pub mixer_ping_pong_seek_count: usize,
}

#[derive(Debug, Clone, Copy)]
struct WalkOp {
    op_kind: u8,
    arg_a: f64,
    arg_b: f64,
}

#[derive(Debug, Clone, Copy)]
struct WalkRng {
    state: u32,
}

impl WalkRng {
    const fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 1 } else { seed },
        }
    }

    const fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        x
    }

    fn pick(&mut self, items: &[f64]) -> Result<f64, String> {
        let len_u32 = u32::try_from(items.len())
            .map_err(|_| String::from("pick slice length exceeds u32"))?;
        if len_u32 == 0 {
            return Err(String::from("cannot pick from empty array"));
        }
        let idx = usize::try_from(self.next_u32() % len_u32).unwrap_or(0);
        items
            .get(idx)
            .copied()
            .ok_or_else(|| String::from("pick index out of bounds"))
    }
}

fn f64_to_usize_nonneg(v: f64) -> Option<usize> {
    if !v.is_finite() || !(0.0..=1_048_576.0).contains(&v) {
        return None;
    }
    Some(f64_to_usize_trunc(v))
}

fn update_u8(h: &mut Sha256, v: u8) {
    h.update([v]);
}

fn update_u32_le(h: &mut Sha256, v: u32) {
    h.update(v.to_le_bytes());
}

fn update_f64_le(h: &mut Sha256, v: f64) {
    h.update(v.to_le_bytes());
}

fn hash_f32_slice(h: &mut Sha256, samples: &[f32], scratch: &mut Vec<u8>) {
    scratch.clear();
    scratch.reserve(samples.len().saturating_mul(4));
    for &sample in samples {
        scratch.extend_from_slice(&sample.to_bits().to_le_bytes());
    }
    h.update(scratch.as_slice());
}

fn hash_engine_state_and_view(
    h: &mut Sha256,
    song_frame: u64,
    ended: bool,
    mode: PlaybackMode,
    stereo_separation: f64,
    view: &EngineView,
) {
    update_f64_le(h, u64_to_f64(song_frame));
    update_u8(h, u8::from(ended));
    update_u8(
        h,
        match mode {
            PlaybackMode::Loop => 0,
            PlaybackMode::Pass => 1,
        },
    );
    update_f64_le(h, stereo_separation);

    update_f64_le(h, usize_to_f64(view.order));
    update_f64_le(h, f64::from(view.pattern));
    update_f64_le(h, usize_to_f64(view.row));
    update_f64_le(h, f64::from(view.rows));
    update_f64_le(h, f64::from(view.tick));
    update_f64_le(h, f64::from(view.speed));
    update_f64_le(h, view.tempo);
    update_f64_le(h, view.global_volume);
    update_f64_le(h, u64_to_f64(view.frames));
    update_f64_le(h, view.seconds);
    update_u8(h, u8::from(view.ended));

    for ch in view.channels() {
        update_u8(h, u8::from(ch.active));
        update_f64_le(h, ch.instrument.map_or(-1.0, |n| f64::from(n.get())));
        update_f64_le(h, ch.sample_index.map_or(-1.0, f64::from));
        update_f64_le(h, ch.position);
        update_f64_le(h, ch.step);
        update_f64_le(h, ch.level);
        update_f64_le(h, ch.pan);
        update_f64_le(h, ch.note.map_or(-1.0, |n| f64::from(n.get())));
        update_f64_le(h, ch.triggered_at.map_or(-1.0, u64_to_f64));
    }
}

#[derive(Debug)]
struct WalkScratch {
    left: Vec<f32>,
    right: Vec<f32>,
    audio_bytes: Vec<u8>,
}

impl WalkScratch {
    fn new() -> Self {
        Self {
            left: vec![0.0_f32; MAX_STEP_BUFFER_FRAMES],
            right: vec![0.0_f32; MAX_STEP_BUFFER_FRAMES],
            audio_bytes: Vec::with_capacity(MAX_STEP_BUFFER_FRAMES * 4),
        }
    }
}

fn hash_walk_native(
    idx: usize,
    mod_bytes: &[u8],
    sample_rate: f64,
    initial_mode: PlaybackMode,
    ops: &[WalkOp],
    scratch: &mut WalkScratch,
) -> Result<([u8; 32], bool), String> {
    let song = Song::open(mod_bytes).map_err(|e| format!("walk {idx}: Song::open: {e}"))?;
    let pass = song.measure_pass(sample_rate);
    let timeline = pass.to_song_timeline();
    let snap_frames = pass.snapshot_frames();
    let mut engine = song.engine(sample_rate, initial_mode, Some(&pass));
    let mut view = EngineView::empty(song.module().channels());

    let mut h = Sha256::new();
    update_f64_le(&mut h, pass.sample_rate());
    update_f64_le(&mut h, u64_to_f64(pass.frames()));
    update_f64_le(&mut h, pass.seconds());
    update_u32_le(
        &mut h,
        u32::try_from(pass.rows().len()).map_err(|_| format!("walk {idx}: rows len overflow"))?,
    );
    for &r in pass.rows() {
        update_f64_le(&mut h, r);
    }
    update_u32_le(
        &mut h,
        u32::try_from(pass.orders().len())
            .map_err(|_| format!("walk {idx}: orders len overflow"))?,
    );
    for &o in pass.orders() {
        update_f64_le(&mut h, o);
    }
    update_u32_le(
        &mut h,
        u32::try_from(snap_frames.len())
            .map_err(|_| format!("walk {idx}: snapshot_frames len overflow"))?,
    );
    for &sf in &snap_frames {
        update_f64_le(&mut h, sf);
    }
    update_u32_le(
        &mut h,
        u32::try_from(timeline.order_starts().len())
            .map_err(|_| format!("walk {idx}: order_starts len overflow"))?,
    );
    for &opt in timeline.order_starts() {
        update_f64_le(&mut h, opt.unwrap_or(-1.0));
    }

    for &op in ops {
        match op.op_kind {
            0 => {
                let frames = f64_to_usize_nonneg(op.arg_a)
                    .ok_or_else(|| format!("walk {idx}: invalid frames"))?;
                let offset = f64_to_usize_nonneg(op.arg_b)
                    .ok_or_else(|| format!("walk {idx}: invalid offset"))?;
                let end = offset
                    .checked_add(frames)
                    .ok_or_else(|| format!("walk {idx}: end overflow"))?;
                if end > scratch.left.len() {
                    scratch.left.resize(end, 0.0);
                    scratch.right.resize(end, 0.0);
                }
                if let Some(sub) = scratch.left.get_mut(..end) {
                    sub.fill(0.0);
                }
                if let Some(sub) = scratch.right.get_mut(..end) {
                    sub.fill(0.0);
                }
                engine
                    .render(&mut scratch.left, &mut scratch.right, frames, offset)
                    .map_err(|e| format!("walk {idx}: render: {e}"))?;
                let l_slice = scratch
                    .left
                    .get(offset..end)
                    .ok_or_else(|| format!("walk {idx}: left slice oob"))?;
                let r_slice = scratch
                    .right
                    .get(offset..end)
                    .ok_or_else(|| format!("walk {idx}: right slice oob"))?;
                hash_f32_slice(&mut h, l_slice, &mut scratch.audio_bytes);
                hash_f32_slice(&mut h, r_slice, &mut scratch.audio_bytes);
            }
            1 => {
                let frames = f64_to_usize_nonneg(op.arg_a)
                    .ok_or_else(|| format!("walk {idx}: invalid mono frames"))?;
                let offset = f64_to_usize_nonneg(op.arg_b)
                    .ok_or_else(|| format!("walk {idx}: invalid mono offset"))?;
                let end = offset
                    .checked_add(frames)
                    .ok_or_else(|| format!("walk {idx}: mono end overflow"))?;
                if end > scratch.left.len() {
                    scratch.left.resize(end, 0.0);
                    scratch.right.resize(end, 0.0);
                }
                if let Some(sub) = scratch.left.get_mut(..end) {
                    sub.fill(0.0);
                }
                engine
                    .render_mono(&mut scratch.left, frames, offset)
                    .map_err(|e| format!("walk {idx}: render_mono: {e}"))?;
                let m_slice = scratch
                    .left
                    .get(offset..end)
                    .ok_or_else(|| format!("walk {idx}: mono slice oob"))?;
                hash_f32_slice(&mut h, m_slice, &mut scratch.audio_bytes);
            }
            2 => {
                let (ord, row) = clamp_seek_target(song.module(), op.arg_a, op.arg_b)
                    .map_err(|e| format!("walk {idx}: clamp_seek_target: {e}"))?;
                engine.seek(ord, row);
            }
            3 => {
                engine.seek_frame(op.arg_a);
            }
            4 => {
                if let Some(ch) = f64_to_usize_nonneg(op.arg_a) {
                    let muted = op.arg_b.partial_cmp(&0.0) != Some(Ordering::Equal);
                    engine.set_muted(ch, muted);
                }
            }
            5 => {
                let mode = if op.arg_a.partial_cmp(&0.0) == Some(Ordering::Equal) {
                    PlaybackMode::Loop
                } else {
                    PlaybackMode::Pass
                };
                engine.set_mode(mode);
            }
            6 => {
                engine
                    .set_stereo_separation(op.arg_a)
                    .map_err(|e| format!("walk {idx}: set_stereo_separation: {e}"))?;
            }
            other => {
                return Err(format!("walk {idx}: unknown op_kind {other}"));
            }
        }
        engine.view_into(&mut view);
        hash_engine_state_and_view(
            &mut h,
            engine.song_frame(),
            engine.ended(),
            engine.mode(),
            engine.stereo_separation(),
            &view,
        );
    }

    let has_mixer_pp = engine.skip_way_counts().mixer_ping_pong > 0;
    let digest: [u8; 32] = h.finalize().into();
    Ok((digest, has_mixer_pp))
}

fn build_ping_pong_xm_walk_bytes(variant: usize) -> Result<Vec<u8>, String> {
    let frames = [0.5_f32, -0.5, 0.25, -0.25, 0.75, -0.75, 0.125, -0.125];
    let name = format!("pp{variant}");
    let volume = SampleVolume::new(64.0).map_err(|e| e.to_string())?;
    let sample = Sample::new(SampleParts {
        name: Box::from(name.as_str()),
        data: frames.into(),
        right_data: None,
        opl: None,
        loop_: sample_loop(LoopKind::PingPong, 2, 4)?,
        volume,
        panning: Some(128),
        tuning: Tuning::Relative {
            relative_note: 24,
            finetune: 0,
        },
    })
    .map_err(|e| e.to_string())?;
    let inst = instrument_of_sample(&name, sample);
    let pat = pattern_of(
        8,
        2,
        &[
            (
                0,
                0,
                73_u8.wrapping_add(low_u8_usize(variant % 6)),
                1,
                0,
                0,
                0,
            ),
            (0, 1, 61, 1, 0, Effect::Arpeggio.as_u8(), 0x37),
            (2, 0, 76, 1, 0, Effect::VolSlide.as_u8(), 0x02),
        ],
    )?;
    let base = song_of(2, vec![pat], vec![0], vec![inst])?;
    let speed = NonZeroU8::new(4).ok_or_else(|| String::from("speed 4 non-zero"))?;
    let tempo = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let gvol = GlobalVolume::new(64).map_err(|e| e.to_string())?;
    let amp = Amplification::new(1.0).map_err(|e| e.to_string())?;
    let xm_mod = with_module_parts(&base, |parts| {
        parts.format = ModuleFormat::Xm;
        parts.title = Box::from(format!("walk-pp-{variant}"));
        parts.tracker = Box::from("FastTracker v2.00");
        parts.rules = fast_tracker_rules(FrequencyModel::Linear);
        parts.default_speed = speed;
        parts.default_tempo = tempo;
        parts.global_volume = gvol;
        parts.amplification = amp;
    })?;
    write_xm(&xm_mod)
}

fn build_opl_s3m_walk_bytes(variant: usize) -> Result<Vec<u8>, String> {
    let name = format!("adl{variant}");
    let volume = SampleVolume::new(64.0).map_err(|e| e.to_string())?;
    let rate = MiddleCRate::new(f64::from(MIDDLE_C_RATE)).map_err(|e| e.to_string())?;
    let sample = Sample::new(SampleParts {
        name: Box::from(name.as_str()),
        data: Box::new([]),
        right_data: None,
        opl: Some(OPL_TEST_PATCH),
        loop_: SampleLoop::None,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    })
    .map_err(|e| e.to_string())?;
    let inst_opl = instrument_of_sample(&name, sample);
    let pat = pattern_of(
        64,
        2,
        &[
            (
                0,
                0,
                49_u8.wrapping_add(low_u8_usize(variant % 12)),
                1,
                0,
                Effect::SetSpeed.as_u8(),
                3,
            ),
            (2, 1, 54, 1, 0, 0, 0),
        ],
    )?;
    let base = s3m_song_of(S3mSong {
        patterns: vec![pat],
        orders: vec![0],
        instruments: vec![inst_opl],
        pans: vec![51.0, 204.0],
        speed: 3,
        tempo: 125.0,
    })?;
    let amp = Amplification::new(32.0 / 48.0).map_err(|e| e.to_string())?;
    let s3m_mod = with_module_parts(&base, |parts| {
        parts.title = Box::from(format!("walk-adl-{variant}"));
        parts.tracker = Box::from("Scream Tracker 3.20");
        parts.rules = scream_tracker_rules(ScreamTrackerRuleOptions {
            mod_range_limits: false,
            fast_slides: false,
            shared_memory: true,
            swaps_sample: true,
        });
        parts.amplification = amp;
    })?;
    write_s3m(&s3m_mod)
}

/// Writes `options.count` walks (`0..40` ping-pong XM @ 8 kHz, `40..64` OPL S3M, `64..` corpus)
/// with native SHA-256 digests to an `LTWK\x01` container.
///
/// # Errors
/// Fails if corpus/walk construction, engine execution, container bounds, or file I/O fails.
pub fn write_playback_walks(
    out_path: &Path,
    options: WritePlaybackWalksOptions,
) -> Result<WritePlaybackWalksSummary, String> {
    let corpus = corpus_entries()?;
    if corpus.is_empty() {
        return Err(String::from("empty corpus"));
    }

    let mut pp_modules = Vec::with_capacity(16);
    for idx in 0..16 {
        pp_modules.push(build_ping_pong_xm_walk_bytes(idx)?);
    }
    let mut adl_modules = Vec::with_capacity(8);
    for idx in 0..8 {
        adl_modules.push(build_opl_s3m_walk_bytes(idx)?);
    }

    let mut rng = WalkRng::new(options.seed);
    let mut out = Vec::with_capacity(WALK_FILE_MAGIC.len() + 4 + options.count * 256);
    out.extend_from_slice(WALK_FILE_MAGIC);
    let count_u32 =
        u32::try_from(options.count).map_err(|_| String::from("walk count exceeds u32"))?;
    out.extend_from_slice(&count_u32.to_le_bytes());

    let mut scratch = WalkScratch::new();
    let mut mixer_ping_pong_seek_count = 0_usize;

    for i in 0..options.count {
        let (module_bytes, sample_rate): (&[u8], f64) = if i < 40 {
            let bytes = pp_modules
                .get(i % pp_modules.len())
                .ok_or_else(|| String::from("empty ping-pong walk templates"))?;
            (bytes.as_slice(), 8_000.0)
        } else if i < 64 {
            let bytes = adl_modules
                .get(i % adl_modules.len())
                .ok_or_else(|| String::from("empty OPL walk templates"))?;
            let rate = SUITE_SAMPLE_RATES.get(i % 4).copied().unwrap_or(44_100.0);
            (bytes.as_slice(), rate)
        } else {
            let entry = corpus
                .get((i - 64) % corpus.len())
                .ok_or_else(|| String::from("empty corpus"))?;
            let rate = SUITE_SAMPLE_RATES.get(i % 4).copied().unwrap_or(48_000.0);
            (entry.bytes.as_slice(), rate)
        };

        let initial_mode = if i.is_multiple_of(2) {
            PlaybackMode::Pass
        } else {
            PlaybackMode::Loop
        };
        let step_count = 12_usize;
        let mut ops = Vec::with_capacity(step_count);

        ops.push(WalkOp {
            op_kind: 0,
            arg_a: 128.0,
            arg_b: 0.0,
        });
        let seek_a = 512_u32 + (rng.next_u32() % 2048);
        ops.push(WalkOp {
            op_kind: 3,
            arg_a: f64::from(seek_a),
            arg_b: 0.0,
        });
        let render_a = 64_u32 + (rng.next_u32() % 129);
        let render_b = rng.next_u32() % 5;
        ops.push(WalkOp {
            op_kind: 0,
            arg_a: f64::from(render_a),
            arg_b: f64::from(render_b),
        });

        while ops.len() < step_count {
            let roll = rng.next_u32() % 7;
            let op = if roll == 0 {
                let a = 32_u32 + (rng.next_u32() % 257);
                let b = rng.next_u32() % 4;
                WalkOp {
                    op_kind: 0,
                    arg_a: f64::from(a),
                    arg_b: f64::from(b),
                }
            } else if roll == 1 {
                let a = 32_u32 + (rng.next_u32() % 193);
                let b = rng.next_u32() % 4;
                WalkOp {
                    op_kind: 1,
                    arg_a: f64::from(a),
                    arg_b: f64::from(b),
                }
            } else if roll == 2 {
                let a = rng.next_u32() % 3;
                let b = rng.next_u32() % 8;
                WalkOp {
                    op_kind: 2,
                    arg_a: f64::from(a),
                    arg_b: f64::from(b),
                }
            } else if roll == 3 {
                let a = rng.next_u32() % 4096;
                WalkOp {
                    op_kind: 3,
                    arg_a: f64::from(a),
                    arg_b: 0.0,
                }
            } else if roll == 4 {
                let a = rng.next_u32() % 4;
                let b = rng.next_u32() & 1;
                WalkOp {
                    op_kind: 4,
                    arg_a: f64::from(a),
                    arg_b: f64::from(b),
                }
            } else if roll == 5 {
                let a = rng.next_u32() & 1;
                WalkOp {
                    op_kind: 5,
                    arg_a: f64::from(a),
                    arg_b: 0.0,
                }
            } else {
                let a = rng.pick(&STEREO_SEPARATION_CHOICES)?;
                WalkOp {
                    op_kind: 6,
                    arg_a: a,
                    arg_b: 0.0,
                }
            };
            ops.push(op);
        }

        let (sha256, has_mixer_pp) = hash_walk_native(
            i,
            module_bytes,
            sample_rate,
            initial_mode,
            &ops,
            &mut scratch,
        )?;
        if has_mixer_pp {
            mixer_ping_pong_seek_count += 1;
        }

        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.push(match initial_mode {
            PlaybackMode::Loop => 0,
            PlaybackMode::Pass => 1,
        });
        out.push(u8::from(has_mixer_pp));
        let mod_len = u32::try_from(module_bytes.len())
            .map_err(|_| format!("walk {i}: module len exceeds u32"))?;
        out.extend_from_slice(&mod_len.to_le_bytes());
        out.extend_from_slice(module_bytes);
        let ops_len =
            u32::try_from(ops.len()).map_err(|_| format!("walk {i}: ops len exceeds u32"))?;
        out.extend_from_slice(&ops_len.to_le_bytes());
        for op in &ops {
            out.push(op.op_kind);
            out.extend_from_slice(&op.arg_a.to_le_bytes());
            out.extend_from_slice(&op.arg_b.to_le_bytes());
        }
        out.extend_from_slice(&sha256);
    }

    write_bytes_atomic(out_path, "playback-walks", &out)?;

    Ok(WritePlaybackWalksSummary {
        walk_count: options.count,
        mixer_ping_pong_seek_count,
    })
}
