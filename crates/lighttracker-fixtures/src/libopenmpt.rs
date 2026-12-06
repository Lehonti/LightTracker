use std::fs;
use std::process::Command;

use lighttracker_engine::{
    CELL_BYTES, CellField, Effect, Extended, LAST_NOTE, Module, ModuleFormat, PlayAs, PlaybackMode,
    Song, St3Extended, TonePortaOnStopped, parse_far, parse_it, parse_mod, parse_module_with,
    parse_mtm, parse_s3m, parse_six69, parse_stm, parse_ult, parse_xm,
};

use crate::primitives::{TempDir, usize_to_f64};

pub const COMPARE_RATE: u32 = 48_000;
pub const COMPARE_RATE_F64: f64 = 48_000.0;
/// 50 ms at 48 kHz.
pub const ENVELOPE_FRAMES: usize = 2_400;
/// 20 ms tick at 125 BPM, 48 kHz.
pub const TICK_FRAMES: usize = 960;
pub const PITCH_CENTS: f64 = 5.0;
pub const STEPS_A_CYCLE: usize = 64;

const MOST_SECONDS: usize = 600;
const LEAST_CROSSINGS: usize = 100;
const LEAST_BRIEF_CROSSINGS: usize = 10;
const PITCH_MARGIN: usize = 2_000;
const TICK_MARGIN: usize = 120;

#[derive(Debug, Clone)]
pub struct StereoPcm {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

#[derive(Debug, Clone, Copy)]
pub struct SideMeasures {
    pub level_db: f64,
    pub correlation: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct FrameCounts {
    pub ours: usize,
    pub libopenmpt: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct PitchAgreement {
    pub sounding: usize,
    pub agreeing: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct Comparison {
    pub left: SideMeasures,
    pub right: SideMeasures,
    pub frames: FrameCounts,
    pub pitch: PitchAgreement,
}

fn decode_f32le_stereo(raw: &[u8]) -> Result<StereoPcm, String> {
    if !raw.len().is_multiple_of(8) {
        return Err(format!(
            "renderer returned {} bytes, not whole stereo f32 frames",
            raw.len()
        ));
    }
    let frames = raw.len() / 8;
    let mut left = Vec::with_capacity(frames);
    let mut right = Vec::with_capacity(frames);
    for chunk in raw.chunks_exact(8) {
        let l: [u8; 4] = chunk
            .get(0..4)
            .and_then(|s| s.try_into().ok())
            .ok_or_else(|| String::from("short left f32"))?;
        let r: [u8; 4] = chunk
            .get(4..8)
            .and_then(|s| s.try_into().ok())
            .ok_or_else(|| String::from("short right f32"))?;
        left.push(f32::from_le_bytes(l));
        right.push(f32::from_le_bytes(r));
    }
    Ok(StereoPcm { left, right })
}

fn run_ffmpeg_libopenmpt(
    bytes: &[u8],
    args_before_input: &[String],
    args_after_input: &[String],
) -> Result<StereoPcm, String> {
    let dir = TempDir::new("lighttracker-module-")?;
    let file = dir.path().join("module");
    fs::write(&file, bytes).map_err(|e| format!("write temp module: {e}"))?;
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-f", "libopenmpt"]);
    cmd.args(args_before_input);
    cmd.arg("-i").arg(&file);
    cmd.args(args_after_input);
    cmd.args(["-ac", "2", "-f", "f32le", "-"]);
    let output = cmd
        .output()
        .map_err(|e| format!("ffmpeg did not start: {e}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() || !stderr.is_empty() {
        return Err(format!(
            "ffmpeg libopenmpt exited {:?}: {stderr}",
            output.status.code()
        ));
    }
    decode_f32le_stereo(&output.stdout)
}

/// Renders via `ffmpeg -f libopenmpt`, resampled to `sample_rate` (`-ar`).
///
/// # Errors
/// Fails if `ffmpeg` fails or writes to stderr.
pub fn render_tracker(bytes: &[u8], sample_rate: u32) -> Result<StereoPcm, String> {
    run_ffmpeg_libopenmpt(bytes, &[], &[String::from("-ar"), sample_rate.to_string()])
}

/// Renders via `ffmpeg -f libopenmpt` natively at `sample_rate` (`-sample_rate`).
///
/// # Errors
/// Fails if `ffmpeg` fails or writes to stderr.
pub fn render_tracker_at(bytes: &[u8], sample_rate: u32) -> Result<StereoPcm, String> {
    run_ffmpeg_libopenmpt(
        bytes,
        &[String::from("-sample_rate"), sample_rate.to_string()],
        &[],
    )
}

/// Native `libopenmpt` frame count at `sample_rate`.
///
/// # Errors
/// Fails if `ffmpeg` fails.
pub fn rendered_frames_at(bytes: &[u8], sample_rate: u32) -> Result<usize, String> {
    Ok(render_tracker_at(bytes, sample_rate)?.left.len())
}

/// Truncated to `engine.song_frame()`, capped at 600 s.
///
/// # Errors
/// Fails if engine rendering fails.
pub fn render_song_pass(song: &Song, sample_rate: f64) -> Result<StereoPcm, String> {
    let mut engine = song.engine(sample_rate, PlaybackMode::Pass, None);
    let block = 4_096_usize;
    let max_frames = MOST_SECONDS.saturating_mul(
        usize::try_from(crate::primitives::round_i32(sample_rate)).unwrap_or(48_000),
    );
    let mut left_all = Vec::new();
    let mut right_all = Vec::new();
    let mut left_buf = vec![0.0_f32; block];
    let mut right_buf = vec![0.0_f32; block];
    while !engine.ended() && left_all.len() < max_frames {
        left_buf.fill(0.0);
        right_buf.fill(0.0);
        engine
            .render(&mut left_buf, &mut right_buf, block, 0)
            .map_err(|e| format!("engine render failed: {e}"))?;
        left_all.extend_from_slice(&left_buf);
        right_all.extend_from_slice(&right_buf);
    }
    let song_frames = usize::try_from(engine.song_frame()).unwrap_or(left_all.len());
    let frames = song_frames.min(left_all.len());
    left_all.truncate(frames);
    right_all.truncate(frames);
    Ok(StereoPcm {
        left: left_all,
        right: right_all,
    })
}

/// # Errors
/// Fails if engine rendering fails.
pub fn engine_render(module: &Module, sample_rate: f64) -> Result<StereoPcm, String> {
    let song = Song::from_module(std::sync::Arc::new(module.clone()));
    render_song_pass(&song, sample_rate)
}

/// # Errors
/// Fails if parsing or rendering fails.
pub fn engine_render_format_bytes(
    bytes: &[u8],
    format: ModuleFormat,
    sample_rate: f64,
) -> Result<StereoPcm, String> {
    let parsed = match format {
        ModuleFormat::Xm => parse_xm(bytes).map_err(|e| format!("{e:?}"))?,
        ModuleFormat::S3m => parse_s3m(bytes).map_err(|e| format!("{e:?}"))?,
        ModuleFormat::Mtm => parse_mtm(bytes).map_err(|e| format!("{e:?}"))?,
        ModuleFormat::Stm => parse_stm(bytes).map_err(|e| format!("{e:?}"))?,
        ModuleFormat::Ult => parse_ult(bytes).map_err(|e| format!("{e:?}"))?,
        ModuleFormat::Six69 => parse_six69(bytes).map_err(|e| format!("{e:?}"))?,
        ModuleFormat::Far => parse_far(bytes).map_err(|e| format!("{e:?}"))?,
        ModuleFormat::Mod => parse_mod(bytes).map_err(|e| format!("{e:?}"))?,
        ModuleFormat::It => parse_it(bytes).map_err(|e| format!("{e:?}"))?,
    };
    engine_render(parsed.module(), sample_rate)
}

/// # Errors
/// Fails if parsing or rendering fails.
pub fn engine_render_bytes_with(
    bytes: &[u8],
    play_as: PlayAs,
    sample_rate: f64,
) -> Result<StereoPcm, String> {
    let song = Song::open_with(bytes, play_as).map_err(|e| format!("{e:?}"))?;
    render_song_pass(&song, sample_rate)
}

/// # Errors
/// Fails if rendering fails.
pub fn compare_with_libopenmpt(bytes: &[u8], module: &Module) -> Result<Comparison, String> {
    let ours = engine_render(module, COMPARE_RATE_F64)?;
    let theirs = render_tracker(bytes, COMPARE_RATE)?;
    Ok(compare_renders(&ours, &theirs))
}

/// # Errors
/// Fails if parsing or rendering fails.
pub fn compare_bytes_with_libopenmpt(
    bytes: &[u8],
    format: ModuleFormat,
) -> Result<Comparison, String> {
    let ours = engine_render_format_bytes(bytes, format, COMPARE_RATE_F64)?;
    let theirs = render_tracker(bytes, COMPARE_RATE)?;
    Ok(compare_renders(&ours, &theirs))
}

#[must_use]
pub fn compare_renders(ours: &StereoPcm, theirs: &StereoPcm) -> Comparison {
    let shared = ours.left.len().min(theirs.left.len());
    let ours_l = ours.left.get(..shared).unwrap_or(&[]);
    let ours_r = ours.right.get(..shared).unwrap_or(&[]);
    let theirs_l = theirs.left.get(..shared).unwrap_or(&[]);
    let theirs_r = theirs.right.get(..shared).unwrap_or(&[]);

    let side = |a: &[f32], b: &[f32]| SideMeasures {
        level_db: level_db(a) - level_db(b),
        correlation: correlation(&envelope(a, ENVELOPE_FRAMES), &envelope(b, ENVELOPE_FRAMES)),
    };
    let mono_ours: Vec<f32> = ours_l
        .iter()
        .zip(ours_r.iter())
        .map(|(&l, &r)| l + r)
        .collect();
    let mono_theirs: Vec<f32> = theirs_l
        .iter()
        .zip(theirs_r.iter())
        .map(|(&l, &r)| l + r)
        .collect();
    Comparison {
        left: side(ours_l, theirs_l),
        right: side(ours_r, theirs_r),
        frames: FrameCounts {
            ours: ours.left.len(),
            libopenmpt: theirs.left.len(),
        },
        pitch: pitch_agreement(
            &pitch_track(&mono_ours, TICK_FRAMES),
            &pitch_track(&mono_theirs, TICK_FRAMES),
        ),
    }
}

/// RMS in dBFS.
#[must_use]
pub fn level_db(samples: &[f32]) -> f64 {
    let sum: f64 = samples
        .iter()
        .map(|&s| {
            let v = f64::from(s);
            v * v
        })
        .sum();
    10.0 * (sum / usize_to_f64(samples.len())).log10()
}

/// Windowed RMS; drops any trailing partial window.
#[must_use]
pub fn envelope(samples: &[f32], frames: usize) -> Vec<f64> {
    if frames == 0 {
        return Vec::new();
    }
    let windows = samples.len() / frames;
    let denom = usize_to_f64(frames);
    (0..windows)
        .map(|w| {
            let start = w * frames;
            let slice = samples.get(start..start + frames).unwrap_or(&[]);
            let sum: f64 = slice
                .iter()
                .map(|&s| {
                    let v = f64::from(s);
                    v * v
                })
                .sum();
            (sum / denom).sqrt()
        })
        .collect()
}

/// Pearson correlation over shared prefix length.
#[must_use]
pub fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let len = a.len().min(b.len());
    let len_f = usize_to_f64(len);
    let a_slice = a.get(..len).unwrap_or(&[]);
    let b_slice = b.get(..len).unwrap_or(&[]);
    let mean_a: f64 = a_slice.iter().sum::<f64>() / len_f;
    let mean_b: f64 = b_slice.iter().sum::<f64>() / len_f;
    let mut product = 0.0_f64;
    let mut sq_a = 0.0_f64;
    let mut sq_b = 0.0_f64;
    for (&av, &bv) in a_slice.iter().zip(b_slice.iter()) {
        let x = av - mean_a;
        let y = bv - mean_b;
        product += x * y;
        sq_a += x * x;
        sq_b += y * y;
    }
    product / (sq_a * sq_b).sqrt()
}

/// Rising zero-crossing Hz per window at [`COMPARE_RATE`].
#[must_use]
pub fn pitch_track(samples: &[f32], frames: usize) -> Vec<Option<f64>> {
    if frames == 0 {
        return Vec::new();
    }
    let windows = samples.len() / frames;
    (0..windows)
        .map(|w| {
            let start = w * frames;
            let end = start + frames;
            let mut crossings = Vec::new();
            for frame in (start + 1)..end {
                let before = f64::from(samples.get(frame - 1).copied().unwrap_or(0.0));
                let after = f64::from(samples.get(frame).copied().unwrap_or(0.0));
                if before <= 0.0 && after > 0.0 {
                    crossings.push(usize_to_f64(frame - 1) + before / (before - after));
                }
            }
            if crossings.len() < 3 {
                return None;
            }
            let first = crossings.first().copied()?;
            let last = crossings.last().copied()?;
            Some((usize_to_f64(crossings.len() - 1) * COMPARE_RATE_F64) / (last - first))
        })
        .collect()
}

fn pitch_agreement(ours: &[Option<f64>], theirs: &[Option<f64>]) -> PitchAgreement {
    let mut sounding = 0_usize;
    let mut agreeing = 0_usize;
    for (&a, &b) in ours.iter().zip(theirs.iter()) {
        if let (Some(fa), Some(fb)) = (a, b) {
            sounding += 1;
            if (1200.0 * (fa / fb).log2()).abs() <= PITCH_CENTS {
                agreeing += 1;
            }
        }
    }
    PitchAgreement { sounding, agreeing }
}

fn crossing_frequency(
    samples: &[f32],
    start: usize,
    end: usize,
    rate: f64,
    least_crossings: usize,
) -> Result<f64, String> {
    let mut crossings = Vec::new();
    for frame in (start + 1)..end {
        let before = f64::from(samples.get(frame - 1).copied().unwrap_or(0.0));
        let after = f64::from(samples.get(frame).copied().unwrap_or(0.0));
        if before <= 0.0 && after > 0.0 {
            crossings.push(usize_to_f64(frame - 1) + before / (before - after));
        }
    }
    let (Some(&first), Some(&last)) = (crossings.first(), crossings.last()) else {
        return Err(format!("no steady tone in [{start}, {end})"));
    };
    if crossings.len() < least_crossings {
        return Err(format!(
            "no steady tone in [{start}, {end}) ({} crossings)",
            crossings.len()
        ));
    }
    Ok((usize_to_f64(crossings.len() - 1) * rate) / (last - first))
}

/// Hz in `samples[start..end]` via rising zero crossings (requires `>= 100`).
///
/// # Errors
/// Fails with fewer than 100 rising zero crossings.
pub fn tone_frequency(samples: &[f32], start: usize, end: usize, rate: f64) -> Result<f64, String> {
    crossing_frequency(samples, start, end, rate, LEAST_CROSSINGS)
}

/// Hz in `samples[start..end]` via rising zero crossings (requires `>= 10`).
///
/// # Errors
/// Fails with fewer than 10 rising zero crossings.
pub fn brief_tone_frequency(
    samples: &[f32],
    start: usize,
    end: usize,
    rate: f64,
) -> Result<f64, String> {
    crossing_frequency(samples, start, end, rate, LEAST_BRIEF_CROSSINGS)
}

/// Hz per held note at [`COMPARE_RATE`] (trims 2,000-frame edges).
///
/// # Errors
/// Fails if any note span lacks a steady tone.
pub fn held_pitches(
    samples: &[f32],
    notes: usize,
    rows_a_note: usize,
    row_frames: usize,
) -> Result<Vec<f64>, String> {
    let mut out = Vec::with_capacity(notes);
    for index in 0..notes {
        let start = index * rows_a_note * row_frames + PITCH_MARGIN;
        let end = (index + 1) * rows_a_note * row_frames - PITCH_MARGIN;
        out.push(tone_frequency(samples, start, end, COMPARE_RATE_F64)?);
    }
    Ok(out)
}

#[must_use]
pub fn cents_above(higher: f64, lower: f64) -> f64 {
    1200.0 * (higher / lower).log2()
}

/// `theirs` above `ours` in cents for ticks `[first, last)` at [`COMPARE_RATE`].
///
/// # Errors
/// Fails if any tick lacks a steady tone.
pub fn cents_apart_by_tick(
    ours: &[f32],
    theirs: &[f32],
    first: usize,
    last: usize,
    tick_frames: usize,
) -> Result<Vec<f64>, String> {
    let mut out = Vec::with_capacity(last.saturating_sub(first));
    for tick in first..last {
        let start = tick * tick_frames + TICK_MARGIN;
        let end = (tick + 1) * tick_frames - TICK_MARGIN;
        let f_theirs = brief_tone_frequency(theirs, start, end, COMPARE_RATE_F64)?;
        let f_ours = brief_tone_frequency(ours, start, end, COMPARE_RATE_F64)?;
        out.push(cents_above(f_theirs, f_ours));
    }
    Ok(out)
}

/// Cents above `reference_hz` for ticks `[first, last)` at [`COMPARE_RATE`].
///
/// # Errors
/// Fails if any tick lacks a steady tone.
pub fn cents_by_tick(
    samples: &[f32],
    first: usize,
    last: usize,
    tick_frames: usize,
    reference_hz: f64,
) -> Result<Vec<f64>, String> {
    let mut out = Vec::with_capacity(last.saturating_sub(first));
    for tick in first..last {
        let start = tick * tick_frames + TICK_MARGIN;
        let end = (tick + 1) * tick_frames - TICK_MARGIN;
        let f = brief_tone_frequency(samples, start, end, COMPARE_RATE_F64)?;
        out.push(cents_above(f, reference_hz));
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaveKind {
    Vibrato,
    Tremolo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaveRun {
    pub shapes: Vec<u8>,
    pub most_steps: usize,
}

/// Traces wave control shapes and max step run on `channel` in order 0.
///
/// # Errors
/// Fails if order 0's pattern is missing.
pub fn wave_run(module: &Module, channel: usize, kind: WaveKind) -> Result<WaveRun, String> {
    let first_pat_idx = usize::from(module.orders().first().copied().unwrap_or(0));
    let pattern = module
        .patterns()
        .get(first_pat_idx)
        .ok_or_else(|| String::from("the song has no first pattern"))?;
    let later = usize::from(module.default_speed().get().saturating_sub(1));
    let effect_code = match kind {
        WaveKind::Vibrato => Effect::Vibrato.as_u8(),
        WaveKind::Tremolo => Effect::Tremolo.as_u8(),
    };
    let ft_control = match kind {
        WaveKind::Vibrato => Extended::VibratoWave.as_u8(),
        WaveKind::Tremolo => Extended::TremoloWave.as_u8(),
    };
    let st3_control = match kind {
        WaveKind::Vibrato => St3Extended::VibratoWave.as_u8(),
        WaveKind::Tremolo => St3Extended::TremoloWave.as_u8(),
    };
    let channels = usize::from(module.channels().get());
    let mut shapes: Vec<u8> = Vec::new();
    let mut control = 0_u8;
    let mut speed = 0_usize;
    let mut steps = 0_usize;
    let mut most_steps = 0_usize;
    for row in 0..usize::from(pattern.rows().get()) {
        let at = (row * channels + channel) * CELL_BYTES;
        let cell_note = pattern
            .cells()
            .get(at + CellField::Note.offset())
            .copied()
            .unwrap_or(0);
        let cell_effect = pattern
            .cells()
            .get(at + CellField::Effect.offset())
            .copied()
            .unwrap_or(0);
        let param = pattern
            .cells()
            .get(at + CellField::Parameter.offset())
            .copied()
            .unwrap_or(0);
        if cell_effect == Effect::PatternBreak.as_u8() {
            break;
        }
        let is_control = (cell_effect == Effect::Extended.as_u8() && (param >> 4) == ft_control)
            || (cell_effect == Effect::ExtendedSt3.as_u8() && (param >> 4) == st3_control);
        if is_control {
            control = param & 15;
        }
        if (1..=LAST_NOTE).contains(&cell_note) && (control & 4) == 0 {
            steps = 0;
        }
        if cell_effect == effect_code {
            if (param >> 4) != 0 {
                speed = usize::from(param >> 4);
            }
            let shape = control & 3;
            if shapes.last().copied() != Some(shape) {
                shapes.push(shape);
            }
            steps = steps.saturating_add(speed.saturating_mul(later));
            most_steps = most_steps.max(steps);
        }
    }
    Ok(WaveRun { shapes, most_steps })
}

/// Swing span: cents for vibrato, dB for tremolo.
#[must_use]
pub fn wave_span(pcm: &StereoPcm, kind: WaveKind) -> f64 {
    let mono: Vec<f32> = pcm
        .left
        .iter()
        .zip(pcm.right.iter())
        .map(|(&l, &r)| l + r)
        .collect();
    match kind {
        WaveKind::Vibrato => {
            let pitches: Vec<f64> = pitch_track(&mono, TICK_FRAMES)
                .into_iter()
                .flatten()
                .collect();
            let min = pitches.iter().copied().fold(f64::INFINITY, f64::min);
            let max = pitches.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            1200.0 * (max / min).log2()
        }
        WaveKind::Tremolo => {
            let levels: Vec<f64> = envelope(&mono, TICK_FRAMES)
                .into_iter()
                .filter(|&level| level > 1e-3)
                .collect();
            let min = levels.iter().copied().fold(f64::INFINITY, f64::min);
            let max = levels.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            20.0 * (max / min).log10()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibopenmptModFilter {
    Off,
    Unfiltered,
    A500,
    A1200,
}

impl LibopenmptModFilter {
    const fn cli_arg(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Unfiltered => "unfiltered",
            Self::A500 => "a500",
            Self::A1200 => "a1200",
        }
    }
}

const MOD_FILTER_RENDERER_C: &str = r#"#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef void (*log_fn)(const char *, void *);
typedef int (*error_fn)(int, void *);
typedef void *(*create_fn)(const void *, size_t, log_fn, void *, error_fn, void *, int *, const char **, const void *);
typedef int (*set_boolean_fn)(void *, const char *, int);
typedef int (*set_text_fn)(void *, const char *, const char *);
typedef size_t (*read_fn)(void *, int32_t, size_t, float *);
typedef void (*destroy_fn)(void *);
typedef uint32_t (*version_fn)(void);

int main(int argc, char **argv) {
    if (argc != 4) return 2;
    void *lib = dlopen("libopenmpt.so.0", RTLD_NOW);
    if (lib == NULL) { fprintf(stderr, "%s\n", dlerror()); return 3; }
    create_fn create = (create_fn)dlsym(lib, "openmpt_module_create_from_memory2");
    set_boolean_fn set_boolean = (set_boolean_fn)dlsym(lib, "openmpt_module_ctl_set_boolean");
    set_text_fn set_text = (set_text_fn)dlsym(lib, "openmpt_module_ctl_set_text");
    read_fn read_stereo = (read_fn)dlsym(lib, "openmpt_module_read_interleaved_float_stereo");
    destroy_fn destroy = (destroy_fn)dlsym(lib, "openmpt_module_destroy");
    log_fn silent = (log_fn)dlsym(lib, "openmpt_log_func_silent");
    version_fn version = (version_fn)dlsym(lib, "openmpt_get_library_version");
    if (!create || !set_boolean || !set_text || !read_stereo || !destroy || !silent || !version) return 4;
    if (version() != 0x00070003u) { fprintf(stderr, "libopenmpt %08x, not 0.7.3\n", (unsigned)version()); return 5; }

    FILE *file = fopen(argv[1], "rb");
    if (file == NULL) return 6;
    if (fseek(file, 0, SEEK_END) != 0) return 6;
    long size = ftell(file);
    if (size <= 0 || fseek(file, 0, SEEK_SET) != 0) return 6;
    unsigned char *bytes = malloc((size_t)size);
    if (bytes == NULL || fread(bytes, 1, (size_t)size, file) != (size_t)size) return 6;
    fclose(file);

    int error = 0;
    void *mod = create(bytes, (size_t)size, silent, NULL, NULL, NULL, &error, NULL, NULL);
    if (mod == NULL) { fprintf(stderr, "libopenmpt refused the module (%d)\n", error); return 7; }
    if (strcmp(argv[2], "off") != 0) {
        if (set_text(mod, "render.resampler.emulate_amiga_type", argv[2]) != 1) return 8;
        if (set_boolean(mod, "render.resampler.emulate_amiga", 1) != 1) return 8;
    }
    int32_t rate = (int32_t)strtol(argv[3], NULL, 10);
    float buffer[2 * 4096];
    for (;;) {
        size_t frames = read_stereo(mod, rate, 4096, buffer);
        if (frames == 0) break;
        if (fwrite(buffer, sizeof(float) * 2, frames, stdout) != frames) return 9;
    }
    destroy(mod);
    free(bytes);
    return fflush(stdout) == 0 ? 0 : 9;
}
"#;

/// Compiles and runs a C helper against `libopenmpt.so.0` (requires 0.7.3).
#[derive(Debug)]
pub struct LibopenmptModFilterRenderer {
    dir: TempDir,
}

impl LibopenmptModFilterRenderer {
    /// # Errors
    /// Fails if temp dir creation or `cc` fails.
    pub fn build() -> Result<Self, String> {
        let dir = TempDir::new("lighttracker-openmpt-mod-filter-")?;
        let source = dir.path().join("render.c");
        let binary = dir.path().join("render");
        fs::write(&source, MOD_FILTER_RENDERER_C).map_err(|e| format!("write render.c: {e}"))?;
        let built = Command::new("cc")
            .args(["-std=c99", "-O2", "-Wall", "-Werror", "-o"])
            .arg(&binary)
            .arg(&source)
            .arg("-ldl")
            .output()
            .map_err(|e| format!("failed to launch cc: {e}"))?;
        if !built.status.success() {
            return Err(format!(
                "cc failed to build libopenmpt renderer: {}",
                String::from_utf8_lossy(&built.stderr)
            ));
        }
        Ok(Self { dir })
    }

    /// # Errors
    /// Fails if writing the temp module or running the helper fails.
    pub fn render(
        &self,
        bytes: &[u8],
        emulation: LibopenmptModFilter,
        sample_rate: u32,
    ) -> Result<StereoPcm, String> {
        let file = self.dir.path().join("module.mod");
        fs::write(&file, bytes).map_err(|e| format!("write module.mod: {e}"))?;
        let binary = self.dir.path().join("render");
        let run = Command::new(&binary)
            .arg(&file)
            .arg(emulation.cli_arg())
            .arg(sample_rate.to_string())
            .output()
            .map_err(|e| format!("launch libopenmpt renderer: {e}"))?;
        if !run.status.success() {
            return Err(format!(
                "libopenmpt renderer exited {:?}: {}",
                run.status.code(),
                String::from_utf8_lossy(&run.stderr)
            ));
        }
        decode_f32le_stereo(&run.stdout)
    }
}

/// 400-frame ±80/128 square wave (exact 8-bit PCM).
#[must_use]
pub fn short_square_wave() -> Vec<f32> {
    (0..400_usize)
        .map(|frame| {
            if frame % 20 < 10 {
                80.0_f32 / 128.0_f32
            } else {
                -80.0_f32 / 128.0_f32
            }
        })
        .collect()
}

/// Peak abs across both channels in `[start, end)`.
#[must_use]
pub fn peak(pcm: &StereoPcm, start: usize, end: usize) -> f64 {
    let mut loudest = 0.0_f64;
    for frame in start..end {
        let l = f64::from(pcm.left.get(frame).copied().unwrap_or(0.0)).abs();
        let r = f64::from(pcm.right.get(frame).copied().unwrap_or(0.0)).abs();
        loudest = loudest.max(l).max(r);
    }
    loudest
}

#[derive(Debug, Clone, Copy)]
pub struct AfterTheEnd {
    pub ours: f64,
    pub openmpt: f64,
    pub theirs: f64,
}

/// Checks the first note ends before halfway, then returns peaks after the second note.
///
/// # Errors
/// Fails on parse, render, or premise failure.
pub fn peaks_after_the_end(bytes: &[u8]) -> Result<AfterTheEnd, String> {
    let parsed = parse_module_with(bytes, PlayAs::Tracker).map_err(|e| format!("{e:?}"))?;
    if !parsed.warnings().is_empty() {
        return Err(format!(
            "unexpected tracker warnings: {:?}",
            parsed.warnings()
        ));
    }
    let openmpt_parsed = parse_module_with(bytes, PlayAs::Openmpt).map_err(|e| format!("{e:?}"))?;
    if openmpt_parsed.module().rules().tone_porta_on_stopped != TonePortaOnStopped::RestartsSample {
        return Err(String::from(
            "expected openmpt tone_porta_on_stopped == RestartsSample",
        ));
    }
    let ours = engine_render(parsed.module(), COMPARE_RATE_F64)?;
    let openmpt = engine_render(openmpt_parsed.module(), COMPARE_RATE_F64)?;
    let theirs = render_tracker(bytes, COMPARE_RATE)?;
    let half = ours.left.len() / 2;
    if !(peak(&ours, 0, 2_000) > 0.05
        && peak(&openmpt, 0, 2_000) > 0.05
        && peak(&theirs, 0, 2_000) > 0.05)
    {
        return Err(String::from("premise failed: the first note did not sound"));
    }
    if peak(&ours, half - 2_000, half).to_bits() != 0.0_f64.to_bits() {
        return Err(String::from("premise failed: our first note did not end"));
    }
    let openmpt_tail = peak(&openmpt, half - 2_000, half);
    if openmpt_tail >= 0.001 || openmpt_tail.is_nan() {
        return Err(String::from(
            "premise failed: openmpt first note did not end",
        ));
    }
    let theirs_tail = peak(&theirs, half - 2_000, half);
    if theirs_tail >= 0.001 || theirs_tail.is_nan() {
        return Err(String::from(
            "premise failed: libopenmpt first note did not end",
        ));
    }
    Ok(AfterTheEnd {
        ours: peak(&ours, half, half + 2_000),
        openmpt: peak(&openmpt, half, half + 2_000),
        theirs: peak(&theirs, half, half + 2_000),
    })
}
