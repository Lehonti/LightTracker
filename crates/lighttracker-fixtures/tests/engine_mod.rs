#![forbid(unsafe_code)]

use std::f64::consts::{PI, SQRT_2};
use std::num::NonZeroU8;

use lighttracker_engine::{
    CELL_BYTES, Effect, Extended, ExtendedPanRule, FilePart, FormatRefusal, FrequencyModel,
    GlissandoRule, InstrumentPart, LoopKind, MOD_FILTERS, ModError, ModField, ModFilter,
    ModRefusal, Module, ModuleError, ModuleFormat, OutOfRangeOrderIndex, OutOfRangeSampleVolume,
    ParseWarning, PatternCellCount, PatternPart, PlayAs, PlaybackMode, PlaybackRules, SampleIndex,
    SampleLoop, SampleLoops, SamplePart, SampleVolumeRule, Song, Tuning, fast_tracker_rules,
    format_of, parse_mod, parse_module, parse_module_with, protracker_rules,
};
use lighttracker_fixtures::commands::{LED_FILTER_SUB_COMMAND, protracker_cmd};
use lighttracker_fixtures::libopenmpt::{
    COMPARE_RATE, COMPARE_RATE_F64, Comparison, LibopenmptModFilter, LibopenmptModFilterRenderer,
    STEPS_A_CYCLE, StereoPcm, WaveKind, compare_bytes_with_libopenmpt, compare_renders,
    compare_with_libopenmpt, engine_render, engine_render_bytes_with, engine_render_format_bytes,
    pitch_track, render_tracker, wave_run, wave_span,
};
use lighttracker_fixtures::mod_families::{mod_families, mod_families_outside_corpus};
use lighttracker_fixtures::mod_raw::{RawModCell, RawModFile, RawModSample, raw_mod};
use lighttracker_fixtures::mod_writer::write_mod;
use lighttracker_fixtures::primitives::{
    XorShift32, low_u16_usize, round_u8_wrap, trunc_i32, usize_to_f64,
};
use lighttracker_fixtures::song::{
    Family, Measure, first_module_difference, sample_loop, with_module_parts,
};

const MOST_LEVEL_DB: f64 = 1.0;
const LEAST_CORRELATION: f64 = 0.99;
const LEAST_PITCH_AGREEMENT: f64 = 0.9;
const LEAST_SOUNDING_TICKS: usize = 20;

const FIRST_PATTERN_AT: usize = 1_084;
const ROWS_BYTES: usize = 4 * 4;
const PT_C2: u16 = 428;
const WAVE_RAMP_DOWN: u8 = 1;

const DECISION_RATE: u32 = 48_000;
const DECISION_RATE_F64: f64 = 48_000.0;
const ROW_FRAMES: usize = 5_760;
const DECISION_TICK_FRAMES: usize = 960;

const FILTER_SPAN: usize = 65_536;
const FILTER_BANDS: [f64; 9] = [
    63.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
];
const FILTER_TOLERANCE_DB: [f64; 9] = [0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.25, 0.75];

fn sample_part(inst: u8) -> Result<SamplePart, String> {
    let nz = NonZeroU8::new(inst).ok_or_else(|| String::from("instrument index must be >= 1"))?;
    Ok(SamplePart {
        instrument: InstrumentPart(nz),
        sample: SampleIndex::ONE,
    })
}

fn cell_of(module: &Module, pattern: usize, row: usize, channel: usize) -> Vec<u8> {
    let channels = usize::from(module.channels().get());
    let at = (row * channels + channel) * CELL_BYTES;
    module
        .patterns()
        .get(pattern)
        .and_then(|pat| pat.cells().get(at..at + CELL_BYTES))
        .map_or_else(Vec::new, <[u8]>::to_vec)
}

fn plain_sample() -> RawModSample {
    RawModSample {
        name: String::from("plain"),
        length: 3,
        finetune: 1,
        volume: 48,
        loop_start: 0,
        loop_length: 1,
        data: vec![0x00, 0x40, 0x00, 0xc0, 0x00, 0x00],
    }
}

fn long_sample() -> RawModSample {
    RawModSample {
        length: 10,
        data: vec![0_u8; 20],
        ..plain_sample()
    }
}

fn raw_base() -> RawModFile {
    RawModFile {
        title: String::from("raw"),
        samples: vec![plain_sample()],
        song_length: 1,
        restart: 0x7f,
        orders: vec![0],
        signature: String::from("M.K."),
        patterns: vec![vec![(0, 0, 428, 1, 0, 0), (1, 1, 0, 0, 0xa, 0x04)]],
        pattern_bytes: None,
    }
}

fn all_mod_families() -> Result<Vec<Family>, String> {
    let mut all = mod_families()?;
    all.extend(mod_families_outside_corpus()?);
    Ok(all)
}

fn family_by_name(name: &str) -> Result<Family, String> {
    all_mod_families()?
        .into_iter()
        .find(|each| each.name == name)
        .ok_or_else(|| format!("no MOD family is named '{name}'"))
}

fn written_family(family: &Family) -> Result<(Vec<u8>, Module), String> {
    let bytes = write_mod(&family.module)?;
    let parsed = parse_module(&bytes)
        .map_err(|err| format!("{}: the written song is refused: {err:?}", family.name))?;
    Ok((bytes, parsed.into_parts().0))
}

fn shortfalls(family: &Family, measured: &Comparison) -> Vec<String> {
    let mut found = Vec::new();
    let check_envelope = matches!(
        family.measure,
        Measure::Envelope | Measure::EnvelopeAndPitch
    );
    let check_pitch = matches!(family.measure, Measure::Pitch | Measure::EnvelopeAndPitch);
    for (side, measures) in [("left", measured.left), ("right", measured.right)] {
        if measures.level_db.is_nan() || measures.level_db.abs() > MOST_LEVEL_DB {
            found.push(format!(
                "{side} level {:.2} dB from libopenmpt's",
                measures.level_db
            ));
        }
        if check_envelope
            && (measures.correlation.is_nan() || measures.correlation < LEAST_CORRELATION)
        {
            found.push(format!(
                "{side} envelope correlation {:.4}",
                measures.correlation
            ));
        }
    }
    if check_pitch {
        let sounding = measured.pitch.sounding;
        let agreeing = measured.pitch.agreeing;
        if sounding < LEAST_SOUNDING_TICKS {
            found.push(format!("only {sounding} ticks sound"));
        } else if usize_to_f64(agreeing) / usize_to_f64(sounding) < LEAST_PITCH_AGREEMENT {
            found.push(format!("{agreeing} of {sounding} ticks agree in pitch"));
        }
    }
    found
}

fn is_extended(sub: u8) -> impl Fn(u8, u8) -> bool {
    move |nibble, parameter| nibble == protracker_cmd::EXTENDED && (parameter >> 4) == sub
}

fn without_commands(bytes: &[u8], drop_cmd: impl Fn(u8, u8) -> bool) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let end = (FIRST_PATTERN_AT + 64 * ROWS_BYTES).min(out.len());
    if let Some(region) = out.get_mut(FIRST_PATTERN_AT..end) {
        for cell in region.chunks_exact_mut(4) {
            if let [_, _, third, fourth] = cell
                && drop_cmd(*third & 0x0f, *fourth)
            {
                *third &= 0xf0;
                *fourth = 0;
            }
        }
    }
    out
}

fn outside_protracker_mode(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = bytes.to_vec();
    let at = FIRST_PATTERN_AT + 63 * ROWS_BYTES + 2 * 4;
    let b0 = out
        .get(at)
        .copied()
        .ok_or_else(|| String::from("MOD shorter than pattern 0 row 63"))?;
    let b1 = out
        .get(at + 1)
        .copied()
        .ok_or_else(|| String::from("MOD shorter than pattern 0 row 63"))?;
    if b0 != 0 || b1 != 0 {
        return Err(String::from("row 63 of channel 3 holds a note"));
    }
    if let Some(slot) = out.get_mut(at) {
        *slot |= 0x06;
    }
    if let Some(slot) = out.get_mut(at + 1) {
        *slot = 0xb0;
    }
    Ok(out)
}

fn with_loop_length_zero(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = bytes.to_vec();
    let at = 20 + 28;
    let hi = out
        .get(at)
        .copied()
        .ok_or_else(|| String::from("MOD shorter than sample 1 header"))?;
    let lo = out
        .get(at + 1)
        .copied()
        .ok_or_else(|| String::from("MOD shorter than sample 1 header"))?;
    if hi != 0 || lo != 1 {
        return Err(String::from("sample 1 states a loop"));
    }
    if let Some(slot) = out.get_mut(at + 1) {
        *slot = 0;
    }
    Ok(out)
}

fn largest_difference(a: &StereoPcm, b: &StereoPcm) -> f64 {
    let shared = a.left.len().min(b.left.len());
    let mut most = 0.0_f64;
    for frame in 0..shared {
        let dl = (f64::from(a.left.get(frame).copied().unwrap_or(0.0))
            - f64::from(b.left.get(frame).copied().unwrap_or(0.0)))
        .abs();
        let dr = (f64::from(a.right.get(frame).copied().unwrap_or(0.0))
            - f64::from(b.right.get(frame).copied().unwrap_or(0.0)))
        .abs();
        most = most.max(dl).max(dr);
    }
    most
}

fn sine_bytes(cycle: usize, frames: usize) -> Vec<u8> {
    let cycle_f = usize_to_f64(cycle);
    (0..frames)
        .map(|frame| round_u8_wrap(127.0 * ((2.0 * PI * usize_to_f64(frame)) / cycle_f).sin()))
        .collect()
}

fn pluck_bytes(frames: usize) -> Vec<u8> {
    (0..frames)
        .map(|frame| {
            let f = usize_to_f64(frame);
            round_u8_wrap(127.0 * (-f / 1_500.0).exp() * ((2.0 * PI * f) / 16.0).sin())
        })
        .collect()
}

fn looped_sample(data: Vec<u8>, loop_start: usize, loop_length: usize) -> RawModSample {
    RawModSample {
        name: String::new(),
        length: low_u16_usize(data.len() / 2),
        finetune: 0,
        volume: 64,
        loop_start: low_u16_usize(loop_start / 2),
        loop_length: low_u16_usize(loop_length / 2),
        data,
    }
}

fn raw_sample_of(
    data: Vec<u8>,
    looped: bool,
    finetune: u8,
    loop_start: usize,
    loop_length: usize,
) -> RawModSample {
    RawModSample {
        name: String::new(),
        length: low_u16_usize(data.len() / 2),
        finetune,
        volume: 64,
        loop_start: if looped {
            low_u16_usize(loop_start / 2)
        } else {
            0
        },
        loop_length: if looped {
            low_u16_usize(loop_length / 2)
        } else {
            1
        },
        data,
    }
}

fn raw_song(
    samples: Vec<RawModSample>,
    cells: &[RawModCell],
    last_row: u8,
    restart: u8,
) -> Vec<u8> {
    let mut pat = Vec::with_capacity(cells.len() + 1);
    pat.extend_from_slice(cells);
    pat.push((last_row, 3, 0, 0, protracker_cmd::PATTERN_BREAK, 0));
    raw_mod(&RawModFile {
        title: String::new(),
        samples,
        song_length: 1,
        restart,
        orders: vec![0],
        signature: String::from("M.K."),
        patterns: vec![pat],
        pattern_bytes: None,
    })
}

fn one_shot_loop_bytes(restart: u8) -> Vec<u8> {
    raw_mod(&RawModFile {
        title: String::new(),
        samples: vec![looped_sample(pluck_bytes(6_000), 0, 1_000)],
        song_length: 1,
        restart,
        orders: vec![0],
        signature: String::from("M.K."),
        patterns: vec![vec![
            (0, 0, PT_C2, 1, 0, 0),
            (12, 0, PT_C2, 1, 0, 0),
            (24, 3, 0, 0, 0xd, 0),
        ]],
        pattern_bytes: None,
    })
}

fn pan_cells(scale: f64) -> Vec<RawModCell> {
    const BASE: [(u8, u8); 6] = [
        (0, 0x00),
        (2, 0x40),
        (4, 0x80),
        (6, 0xc0),
        (8, 0xff),
        (10, 0x20),
    ];
    BASE.iter()
        .enumerate()
        .map(|(index, &(row, parameter))| {
            let scaled = (f64::from(parameter) * scale).floor();
            let param_byte = u8::try_from(trunc_i32(scaled).clamp(0, 255)).unwrap_or(0);
            if index == 0 {
                (row, 0, PT_C2, 1, 0x8, param_byte)
            } else {
                (row, 0, 0, 0, 0x8, param_byte)
            }
        })
        .collect()
}

fn cents_ratio(a: f64, b: f64) -> f64 {
    1_200.0 * (a / b).log2()
}

fn cents_between(a: Option<f64>, b: Option<f64>) -> Result<f64, String> {
    let (Some(fa), Some(fb)) = (a, b) else {
        return Err(String::from("a tick sounds no pitch"));
    };
    Ok(cents_ratio(fa, fb))
}

fn parts_by_envelope(measured: &Comparison) -> bool {
    [measured.left, measured.right].iter().any(|measures| {
        measures.level_db.is_nan()
            || measures.level_db.abs() > 1.0
            || measures.correlation.is_nan()
            || measures.correlation < 0.99
    })
}

fn first_row_mod(command: u8) -> Vec<u8> {
    let data: Vec<u8> = (0..2_000_usize)
        .map(|frame| round_u8_wrap(80.0 * (usize_to_f64(frame) / 3.0).sin()))
        .collect();
    let sample = looped_sample(data, 0, 2_000);
    raw_mod(&RawModFile {
        title: String::new(),
        samples: vec![sample],
        song_length: 1,
        restart: 0,
        orders: vec![0],
        signature: String::from("M.K."),
        patterns: vec![vec![(0, 0, PT_C2, 1, command, 0xff)]],
        pattern_bytes: None,
    })
}

fn engine_peak(bytes: &[u8], play_as: PlayAs) -> Result<f64, String> {
    let song = Song::open_with(bytes, play_as).map_err(|err| format!("{err:?}"))?;
    assert!(
        song.warnings().is_empty(),
        "expected no warnings, got {:?}",
        song.warnings()
    );
    let mut engine = song.engine(DECISION_RATE_F64, PlaybackMode::Pass, None);
    let half_second = usize::try_from(DECISION_RATE / 2).unwrap_or(24_000);
    let mut left = vec![0.0_f32; half_second];
    let mut right = vec![0.0_f32; half_second];
    engine
        .render(&mut left, &mut right, half_second, 0)
        .map_err(|err| format!("{err}"))?;
    let mut loudest = 0.0_f64;
    for (&l, &r) in left.iter().zip(right.iter()) {
        loudest = loudest.max(f64::from(l).abs()).max(f64::from(r).abs());
    }
    Ok(loudest)
}

fn peak_of_rows(pcm: &StereoPcm, from: usize, to: usize) -> f64 {
    let start = from * ROW_FRAMES;
    let end = to * ROW_FRAMES;
    let mut loudest = 0.0_f64;
    for frame in start..end {
        let l = f64::from(pcm.left.get(frame).copied().unwrap_or(0.0)).abs();
        let r = f64::from(pcm.right.get(frame).copied().unwrap_or(0.0)).abs();
        loudest = loudest.max(l).max(r);
    }
    loudest
}

fn pitch_by_tick(pcm: &StereoPcm) -> Vec<Option<f64>> {
    pitch_track(&pcm.left, DECISION_TICK_FRAMES)
}

fn compare_openmpt(bytes: &[u8]) -> Result<Comparison, String> {
    let parsed = parse_module_with(bytes, PlayAs::Openmpt).map_err(|err| format!("{err:?}"))?;
    compare_with_libopenmpt(bytes, parsed.module())
}

fn glissando_with_lone_number(named: u8) -> Vec<u8> {
    let tone = sine_bytes(32, 32);
    let samples = vec![
        raw_sample_of(tone.clone(), true, 0, 0, 32),
        raw_sample_of(tone, true, 0xc, 0, 32),
    ];
    let cells = [
        (0, 0, PT_C2, 1, 0xe, 0x5c),
        (1, 0, 0, 0, 0xe, 0x31),
        (2, 0, 285, 0, 0x3, 0x03),
        (3, 0, 0, 0, 0x3, 0x00),
        (4, 0, 0, 0, 0x3, 0x00),
        (5, 0, 0, named, 0x3, 0x00),
        (6, 0, 0, 0, 0x3, 0x00),
        (7, 0, 0, 0, 0x3, 0x00),
        (8, 0, PT_C2, 0, 0x3, 0x02),
        (9, 0, 0, 0, 0x3, 0x00),
        (10, 0, 0, 0, 0x3, 0x00),
        (11, 0, 0, 0, 0x3, 0x00),
        (12, 0, 0, 0, 0x3, 0x00),
        (13, 0, 0, 0, 0x3, 0x00),
    ];
    raw_song(samples, &cells, 15, 0x7f)
}

fn under_pattern_delay(period: u16, nibble: u8, parameter: u8, glissando: bool) -> Vec<u8> {
    let first: RawModCell = if glissando {
        (0, 0, PT_C2, 1, 0xe, 0x31)
    } else {
        (0, 0, PT_C2, 1, 0, 0)
    };
    let cells = [
        first,
        (2, 0, period, 0, nibble, parameter),
        (2, 1, 0, 0, 0xe, 0xe2),
        (3, 0, 0, 0, nibble, 0),
    ];
    raw_song(
        vec![raw_sample_of(sine_bytes(32, 32), true, 0, 0, 32)],
        &cells,
        5,
        0x7f,
    )
}

fn noise_mod(period: u16, switches: &[(u8, u8)]) -> Vec<u8> {
    let mut rng = XorShift32::new(0x2026_1201);
    let mut data = Vec::with_capacity(4_096);
    for _ in 0..4_096_usize {
        data.push(u8::try_from(rng.next_u32() & 0xff).unwrap_or(0));
    }
    let mut cells: Vec<RawModCell> = Vec::with_capacity(switches.len() + 1);
    cells.push((0, 0, period, 1, 0, 0));
    for &(row, parameter) in switches {
        cells.push((row, 3, 0, 0, 0xe, parameter));
    }
    raw_mod(&RawModFile {
        title: String::new(),
        samples: vec![RawModSample {
            name: String::new(),
            length: low_u16_usize(data.len() / 2),
            finetune: 0,
            volume: 24,
            loop_start: 0,
            loop_length: low_u16_usize(data.len() / 2),
            data,
        }],
        song_length: 1,
        restart: 0x7f,
        orders: vec![0],
        signature: String::from("M.K."),
        patterns: vec![cells],
        pattern_bytes: None,
    })
}

fn engine_left_with_mod_filter(bytes: &[u8], model: ModFilter) -> Result<Vec<f32>, String> {
    let song = Song::open_format(ModuleFormat::Mod, bytes)
        .map_err(|err| format!("the module is refused: {err:?}"))?;
    let mut engine = song.engine(COMPARE_RATE_F64, PlaybackMode::Pass, None);
    engine.set_mod_filter(model);
    let block = 4_096_usize;
    let mut left_all = Vec::new();
    let mut left_buf = vec![0.0_f32; block];
    let mut right_buf = vec![0.0_f32; block];
    while !engine.ended() {
        left_buf.fill(0.0);
        right_buf.fill(0.0);
        engine
            .render(&mut left_buf, &mut right_buf, block, 0)
            .map_err(|err| format!("{err}"))?;
        left_all.extend_from_slice(&left_buf);
    }
    let song_frames = usize::try_from(engine.song_frame()).unwrap_or(left_all.len());
    left_all.truncate(song_frames.min(left_all.len()));
    Ok(left_all)
}

fn fft_forward(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let mut j = 0_usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let half = n / 2;
    let n_f64 = usize_to_f64(n);
    let cosines: Vec<f64> = (0..half)
        .map(|k| ((2.0 * PI * usize_to_f64(k)) / n_f64).cos())
        .collect();
    let sines: Vec<f64> = (0..half)
        .map(|k| -((2.0 * PI * usize_to_f64(k)) / n_f64).sin())
        .collect();
    let mut size = 2_usize;
    while size <= n {
        let stride = n / size;
        let half_size = size / 2;
        let mut start = 0_usize;
        while start < n {
            for k in 0..half_size {
                let wr = cosines.get(k * stride).copied().unwrap_or(0.0);
                let wi = sines.get(k * stride).copied().unwrap_or(0.0);
                let a = start + k;
                let b = a + half_size;
                let ar = re.get(a).copied().unwrap_or(0.0);
                let ai = im.get(a).copied().unwrap_or(0.0);
                let br = re.get(b).copied().unwrap_or(0.0);
                let bi = im.get(b).copied().unwrap_or(0.0);
                let tr = br * wr - bi * wi;
                let ti = br * wi + bi * wr;
                if let Some(slot) = re.get_mut(b) {
                    *slot = ar - tr;
                }
                if let Some(slot) = im.get_mut(b) {
                    *slot = ai - ti;
                }
                if let Some(slot) = re.get_mut(a) {
                    *slot = ar + tr;
                }
                if let Some(slot) = im.get_mut(a) {
                    *slot = ai + ti;
                }
            }
            start += size;
        }
        size <<= 1;
    }
}

fn band_levels(samples: &[f32], from: usize) -> [f64; 9] {
    let mut re = vec![0.0_f64; FILTER_SPAN];
    let mut im = vec![0.0_f64; FILTER_SPAN];
    let span_f = usize_to_f64(FILTER_SPAN);
    for (n, slot) in re.iter_mut().enumerate() {
        let sample = f64::from(samples.get(from + n).copied().unwrap_or(0.0));
        *slot = sample * (0.5 - 0.5 * ((2.0 * PI * usize_to_f64(n)) / span_f).cos());
    }
    fft_forward(&mut re, &mut im);
    let mut out = [0.0_f64; 9];
    for (slot, &center) in out.iter_mut().zip(FILTER_BANDS.iter()) {
        let lo = center / SQRT_2;
        let hi = center * SQRT_2;
        let mut power = 0.0_f64;
        for bin in 1..(FILTER_SPAN / 2) {
            let hz = (usize_to_f64(bin) * COMPARE_RATE_F64) / span_f;
            if hz >= lo && hz < hi {
                let r = re.get(bin).copied().unwrap_or(0.0);
                let i = im.get(bin).copied().unwrap_or(0.0);
                power += r * r + i * i;
            }
        }
        *slot = 10.0 * power.log10();
    }
    out
}

#[test]
fn parse_raw_file_reads_with_no_warning() -> Result<(), String> {
    let parsed = parse_mod(&raw_mod(&raw_base())).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let module = parsed.module();
    assert_eq!(module.format(), ModuleFormat::Mod);
    assert_eq!(module.title(), "raw");
    assert_eq!(module.tracker(), "ProTracker (M.K.)");
    assert_eq!(module.rules(), protracker_rules());
    assert_eq!(module.channels().get(), 4);
    let pans: Vec<u64> = module
        .channel_pans()
        .map_or_else(Vec::new, |s| s.iter().map(|p| p.to_bits()).collect());
    assert_eq!(
        pans,
        [
            (64.0 * 255.0) / 256.0,
            (192.0 * 255.0) / 256.0,
            (192.0 * 255.0) / 256.0,
            (64.0 * 255.0) / 256.0,
        ]
        .map(f64::to_bits)
    );
    assert_eq!(module.default_speed().get(), 6);
    assert_eq!(module.default_tempo().to_bits(), 125.0_f64.to_bits());
    assert_eq!(module.global_volume().get(), 64);
    assert_eq!(module.restart_order(), 0);
    assert_eq!(module.orders(), &[0]);
    assert_eq!(cell_of(module, 0, 0, 0), [49, 1, 0, 0, 0]);
    assert_eq!(
        cell_of(module, 0, 1, 1),
        [0, 0, 0, Effect::VolSlide.as_u8(), 0x04]
    );
    assert_eq!(module.instruments().len(), 1);
    let inst = module
        .instruments()
        .first()
        .ok_or_else(|| String::from("missing instrument 0"))?;
    assert_eq!(inst.name(), "plain");
    let sample = inst
        .samples()
        .first()
        .ok_or_else(|| String::from("missing sample 0"))?;
    let data_bits: Vec<u32> = sample.data().iter().copied().map(f32::to_bits).collect();
    assert_eq!(
        data_bits,
        [0.0_f32, 0.5, 0.0, -0.5, 0.0, 0.0].map(f32::to_bits)
    );
    assert_eq!(sample.loop_(), SampleLoop::None);
    assert_eq!(sample.volume().to_bits(), 48.0_f64.to_bits());
    assert!(sample.tuning().bit_eq(Tuning::Relative {
        relative_note: 0,
        finetune: 16,
    }));
    Ok(())
}

#[test]
fn parse_m_bang_k_signature_reads_as_mk() -> Result<(), String> {
    let mut raw = raw_base();
    raw.signature = String::from("M!K!");
    let parsed = parse_mod(&raw_mod(&raw)).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    assert_eq!(parsed.module().tracker(), "ProTracker (M!K!)");
    Ok(())
}

#[test]
fn parse_patt_signature_reads_as_mk() -> Result<(), String> {
    let mut raw = raw_base();
    raw.signature = String::from("PATT");
    let parsed = parse_mod(&raw_mod(&raw)).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    assert_eq!(parsed.module().tracker(), "ProTracker (PATT)");
    let base_parsed = parse_mod(&raw_mod(&raw_base())).map_err(|err| format!("{err:?}"))?;
    let a = with_module_parts(parsed.module(), |p| p.tracker = Box::from(""))?;
    let b = with_module_parts(base_parsed.module(), |p| p.tracker = Box::from(""))?;
    assert_eq!(first_module_difference(&a, &b), None);
    Ok(())
}

#[test]
fn parse_door_finds_mod_only_by_recognized_signatures() -> Result<(), String> {
    let base = raw_base();
    assert_eq!(format_of(&raw_mod(&base)), Some(ModuleFormat::Mod));
    let mut mk_bang = raw_base();
    mk_bang.signature = String::from("M!K!");
    assert_eq!(format_of(&raw_mod(&mk_bang)), Some(ModuleFormat::Mod));
    let mut patt = raw_base();
    patt.signature = String::from("PATT");
    assert_eq!(format_of(&raw_mod(&patt)), Some(ModuleFormat::Mod));

    for signature in ["FLT4", "4CHN", "8CHN", "M&K!", "m.k."] {
        let mut other = raw_base();
        other.signature = String::from(signature);
        let bytes = raw_mod(&other);
        assert_eq!(format_of(&bytes), None, "{signature}");
        assert_eq!(
            parse_module(&bytes).err(),
            Some(ModuleError::UnknownFormat),
            "{signature}"
        );
    }

    let raw_bytes = raw_mod(&base);
    let short = raw_bytes
        .get(..1_083)
        .ok_or_else(|| String::from("raw MOD shorter than 1083 bytes"))?;
    assert_eq!(format_of(short), None);
    Ok(())
}

#[test]
fn parse_refusing_no_signature() {
    assert_eq!(parse_mod(&[0_u8; 2_000]).err(), Some(ModError::NotMod));
}

#[test]
fn parse_refusing_song_of_no_orders() {
    let mut raw = raw_base();
    raw.song_length = 0;
    assert_eq!(
        parse_mod(&raw_mod(&raw)).err(),
        Some(ModError::Refused(ModRefusal::InvalidHeader {
            field: ModField::Orders,
        }))
    );
}

#[test]
fn parse_refusing_song_of_129_orders() {
    let mut raw = raw_base();
    raw.song_length = 129;
    assert_eq!(
        parse_mod(&raw_mod(&raw)).err(),
        Some(ModError::Refused(ModRefusal::InvalidHeader {
            field: ModField::Orders,
        }))
    );
}

#[test]
fn parse_refusing_more_than_40_impossible_sample_fields() {
    let mut bad = plain_sample();
    bad.volume = 65;
    bad.finetune = 16;
    let mut raw = raw_base();
    raw.samples = vec![bad; 31];
    assert_eq!(
        parse_mod(&raw_mod(&raw)).err(),
        Some(ModError::Refused(ModRefusal::InvalidHeader {
            field: ModField::Samples,
        }))
    );
}

#[test]
fn parse_refusing_file_cut_inside_pattern() {
    let mut raw = raw_base();
    raw.pattern_bytes = Some(500);
    assert_eq!(
        parse_mod(&raw_mod(&raw)).err(),
        Some(ModError::Refused(ModRefusal::Truncated {
            what: FilePart::Pattern(PatternPart(0)),
        }))
    );
}

#[test]
fn parse_door_states_refusal_with_format_named() {
    let mut raw = raw_base();
    raw.song_length = 0;
    assert_eq!(
        parse_module(&raw_mod(&raw)).err(),
        Some(ModuleError::Refused(FormatRefusal::Mod(
            ModRefusal::InvalidHeader {
                field: ModField::Orders,
            }
        )))
    );
}

#[test]
fn parse_40_impossible_fields_still_read() -> Result<(), String> {
    let mut bad = plain_sample();
    bad.volume = 65;
    bad.finetune = 16;
    let mut raw = raw_base();
    raw.samples = vec![bad; 20];
    let parsed = parse_mod(&raw_mod(&raw)).map_err(|err| format!("{err:?}"))?;
    let count = parsed
        .warnings()
        .iter()
        .filter(|warning| matches!(warning, ParseWarning::SampleVolumeOutOfRange { .. }))
        .count();
    assert_eq!(count, 20);
    Ok(())
}

#[test]
fn parse_note_outside_three_octaves_reads_and_is_counted() -> Result<(), String> {
    let mut raw = raw_base();
    raw.patterns = vec![vec![
        (0, 0, 1_712, 1, 0, 0),
        (1, 0, 107, 1, 0, 0),
        (2, 0, 856, 1, 0, 0),
        (3, 0, 113, 1, 0, 0),
    ]];
    let parsed = parse_mod(&raw_mod(&raw)).map_err(|err| format!("{err:?}"))?;
    assert_eq!(
        parsed.warnings(),
        &[ParseWarning::NotePastModRange {
            what: PatternPart(0),
            cells: PatternCellCount::new(2).map_err(|e| e.to_string())?,
        }]
    );
    assert_eq!(cell_of(parsed.module(), 0, 0, 0).first().copied(), Some(25));
    assert_eq!(cell_of(parsed.module(), 0, 1, 0).first().copied(), Some(73));
    Ok(())
}

#[test]
fn parse_sample_numbers_take_five_bits() -> Result<(), String> {
    let mut raw = raw_base();
    raw.samples = vec![plain_sample(); 17];
    raw.patterns = vec![vec![(0, 0, 428, 17, 0, 0)]];
    let parsed = parse_mod(&raw_mod(&raw)).map_err(|err| format!("{err:?}"))?;
    assert_eq!(cell_of(parsed.module(), 0, 0, 0), [49, 17, 0, 0, 0]);
    Ok(())
}

#[test]
fn parse_protracker_commands_zero_params_and_e5x_signed_finetune() -> Result<(), String> {
    let cells: [RawModCell; 16] = [
        (0, 0, 0, 0, 0x0, 0x37),
        (1, 0, 0, 0, 0x0, 0x00),
        (2, 0, 0, 0, 0x1, 0x00),
        (3, 0, 0, 0, 0x2, 0x05),
        (4, 0, 0, 0, 0xa, 0x00),
        (5, 0, 0, 0, 0x5, 0x00),
        (6, 0, 0, 0, 0x6, 0x00),
        (7, 0, 0, 0, 0x5, 0x12),
        (8, 0, 0, 0, 0xe, 0x53),
        (9, 0, 0, 0, 0xe, 0x5c),
        (10, 0, 0, 0, 0xd, 0x12),
        (11, 0, 0, 0, 0xf, 0x7d),
        (12, 0, 0, 0, 0xe, 0x93),
        (13, 0, 0, 0, 0xe, 0x10),
        (14, 0, 0, 0, 0xe, 0x20),
        (15, 0, 0, 0, 0xe, 0xa0),
    ];
    let mut raw = raw_base();
    raw.patterns = vec![cells.to_vec()];
    let parsed = parse_mod(&raw_mod(&raw)).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let commands: Vec<Vec<u8>> = cells
        .iter()
        .map(|&(row, ..)| {
            cell_of(parsed.module(), 0, usize::from(row), 0)
                .get(3..)
                .map_or_else(Vec::new, <[u8]>::to_vec)
        })
        .collect();
    let expected: [[u8; 2]; 16] = [
        [Effect::Arpeggio.as_u8(), 0x37],
        [0, 0],
        [0, 0],
        [Effect::PortaDown.as_u8(), 0x05],
        [0, 0],
        [Effect::TonePorta.as_u8(), 0x00],
        [Effect::Vibrato.as_u8(), 0x00],
        [Effect::TonePortaVolSlide.as_u8(), 0x12],
        [
            Effect::Extended.as_u8(),
            (Extended::Finetune.as_u8() << 4) | 0x0b,
        ],
        [
            Effect::Extended.as_u8(),
            (Extended::Finetune.as_u8() << 4) | 0x04,
        ],
        [Effect::PatternBreak.as_u8(), 0x12],
        [Effect::SpeedTempo.as_u8(), 0x7d],
        [
            Effect::Extended.as_u8(),
            (Extended::Retrig.as_u8() << 4) | 0x03,
        ],
        [0, 0],
        [0, 0],
        [Effect::Extended.as_u8(), Extended::FineVolUp.as_u8() << 4],
    ];
    assert_eq!(commands, expected);
    Ok(())
}

#[test]
fn parse_unplayed_commands_left_out_and_counted() -> Result<(), String> {
    let mut raw = raw_base();
    raw.patterns = vec![vec![(0, 0, 428, 1, 0x8, 0x2f), (3, 0, 0, 0, 0xe, 0x8f)]];
    let parsed = parse_mod(&raw_mod(&raw)).map_err(|err| format!("{err:?}"))?;
    assert_eq!(
        parsed.warnings(),
        &[ParseWarning::EffectNotPlayed {
            what: PatternPart(0),
            cells: PatternCellCount::new(2).map_err(|e| e.to_string())?,
        }]
    );
    assert_eq!(cell_of(parsed.module(), 0, 0, 0), [49, 1, 0, 0, 0]);
    Ok(())
}

#[test]
fn parse_8xx_pans_reaching_0x30_or_outside_protracker_mode_and_efx() -> Result<(), String> {
    let mut raw = raw_base();
    raw.patterns = vec![vec![
        (0, 0, 428, 1, 0x8, 0x30),
        (1, 0, 0, 0, 0x8, 0x00),
        (4, 0, 0, 0, 0xe, 0xf4),
    ]];
    let reaching = parse_mod(&raw_mod(&raw)).map_err(|err| format!("{err:?}"))?;
    assert!(reaching.warnings().is_empty());
    assert_eq!(reaching.module().rules(), protracker_rules());
    let rows: Vec<Vec<u8>> = [0_usize, 1, 4]
        .iter()
        .map(|&row| {
            cell_of(reaching.module(), 0, row, 0)
                .get(3..)
                .map_or_else(Vec::new, <[u8]>::to_vec)
        })
        .collect();
    assert_eq!(
        rows,
        [
            [Effect::SetPan.as_u8(), 0x30],
            [Effect::SetPan.as_u8(), 0x00],
            [
                Effect::Extended.as_u8(),
                (Extended::InvertLoop.as_u8() << 4) | 0x04,
            ],
        ]
    );

    let mut outside_raw = raw_base();
    outside_raw.patterns = vec![vec![(0, 0, 428, 1, 0x8, 0x10), (1, 0, 1_712, 1, 0, 0)]];
    let outside = parse_mod(&raw_mod(&outside_raw)).map_err(|err| format!("{err:?}"))?;
    assert_eq!(
        outside.module().rules().sample_volume,
        SampleVolumeRule::WithInstrument
    );
    assert_eq!(
        cell_of(outside.module(), 0, 0, 0)
            .get(3..)
            .map_or_else(Vec::new, <[u8]>::to_vec),
        [Effect::SetPan.as_u8(), 0x10]
    );
    Ok(())
}

#[test]
fn parse_e0x_and_e3x_read_as_extended() -> Result<(), String> {
    let mut raw = raw_base();
    raw.patterns = vec![vec![
        (1, 0, 0, 0, 0xe, 0x01),
        (2, 0, 0, 0, 0xe, 0x31),
        (3, 0, 0, 0, 0xe, 0x00),
        (4, 0, 0, 0, 0xe, 0x30),
    ]];
    let parsed = parse_mod(&raw_mod(&raw)).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let rows: Vec<Vec<u8>> = (1..=4_usize)
        .map(|row| cell_of(parsed.module(), 0, row, 0))
        .collect();
    assert_eq!(
        rows,
        [
            [0, 0, 0, Effect::Extended.as_u8(), 0x01],
            [0, 0, 0, Effect::Extended.as_u8(), 0x31],
            [0, 0, 0, Effect::Extended.as_u8(), 0x00],
            [0, 0, 0, Effect::Extended.as_u8(), 0x30],
        ]
    );
    Ok(())
}

#[test]
fn parse_order_table_names_patterns_past_song_length() -> Result<(), String> {
    let mut raw = raw_base();
    raw.song_length = 1;
    raw.orders = vec![0, 2];
    raw.patterns = vec![Vec::new(), Vec::new(), vec![(0, 0, 428, 1, 0, 0)]];
    let parsed = parse_mod(&raw_mod(&raw)).map_err(|err| format!("{err:?}"))?;
    assert!(parsed.warnings().is_empty());
    let module = parsed.module();
    assert_eq!(module.orders(), &[0]);
    assert_eq!(module.patterns().len(), 3);
    assert_eq!(cell_of(module, 2, 0, 0), [49, 1, 0, 0, 0]);
    let data_bits: Vec<u32> = module
        .instruments()
        .first()
        .and_then(|inst| inst.samples().first())
        .map_or_else(Vec::new, |s| {
            s.data().iter().copied().map(f32::to_bits).collect()
        });
    assert_eq!(
        data_bits,
        [0.0_f32, 0.5, 0.0, -0.5, 0.0, 0.0].map(f32::to_bits)
    );
    Ok(())
}

#[test]
fn parse_restart_order_conventions_and_warnings() -> Result<(), String> {
    let mut twice = raw_base();
    twice.song_length = 2;
    twice.orders = vec![0, 0];

    let mut r1 = twice.clone();
    r1.restart = 1;
    assert_eq!(
        parse_mod(&raw_mod(&r1))
            .map_err(|err| format!("{err:?}"))?
            .module()
            .restart_order(),
        1
    );

    for restart in [0x78_u8, 0x7f] {
        let mut r = twice.clone();
        r.restart = restart;
        let parsed = parse_mod(&raw_mod(&r)).map_err(|err| format!("{err:?}"))?;
        assert!(parsed.warnings().is_empty(), "restart {restart}");
    }

    let mut long = raw_base();
    long.song_length = 0x7a;
    long.orders = vec![0_u8; 0x7a];

    let mut r79 = long.clone();
    r79.restart = 0x79;
    assert_eq!(
        parse_mod(&raw_mod(&r79))
            .map_err(|err| format!("{err:?}"))?
            .module()
            .restart_order(),
        0x79
    );

    let mut r78 = long;
    r78.restart = 0x78;
    assert_eq!(
        parse_mod(&raw_mod(&r78))
            .map_err(|err| format!("{err:?}"))?
            .module()
            .restart_order(),
        0
    );

    for restart in [2_u8, 5] {
        let mut r = twice.clone();
        r.restart = restart;
        let parsed = parse_mod(&raw_mod(&r)).map_err(|err| format!("{err:?}"))?;
        assert_eq!(parsed.module().restart_order(), 0, "restart {restart}");
        assert_eq!(
            parsed.warnings(),
            &[ParseWarning::RestartOutOfRange {
                restart_order: u16::from(restart),
            }],
            "restart {restart}"
        );
    }
    Ok(())
}

#[test]
fn parse_order_past_patterns_warns() -> Result<(), String> {
    let mut raw = raw_base();
    raw.song_length = 2;
    raw.orders = vec![0, 200];
    let parsed = parse_mod(&raw_mod(&raw)).map_err(|err| format!("{err:?}"))?;
    assert_eq!(
        parsed.warnings(),
        &[ParseWarning::OrderOutOfRange {
            order: OutOfRangeOrderIndex::new(1).map_err(|e| e.to_string())?,
            pattern: 200,
        }]
    );
    Ok(())
}

#[test]
fn parse_sample_fields_volume_finetune_one_word_and_truncated() -> Result<(), String> {
    let mut loud_sample = plain_sample();
    loud_sample.volume = 70;
    let mut loud_raw = raw_base();
    loud_raw.samples = vec![loud_sample];
    let loud = parse_mod(&raw_mod(&loud_raw)).map_err(|err| format!("{err:?}"))?;
    let loud_vol = loud
        .module()
        .instruments()
        .first()
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing loud sample"))?
        .volume();
    assert_eq!(loud_vol.to_bits(), 64.0_f64.to_bits());
    assert_eq!(
        loud.warnings(),
        &[ParseWarning::SampleVolumeOutOfRange {
            what: sample_part(1)?,
            volume: OutOfRangeSampleVolume::new(70).map_err(|e| e.to_string())?,
        }]
    );

    let mut down_sample = plain_sample();
    down_sample.finetune = 0x0d;
    let mut down_raw = raw_base();
    down_raw.samples = vec![down_sample];
    let down = parse_mod(&raw_mod(&down_raw)).map_err(|err| format!("{err:?}"))?;
    let down_tuning = down
        .module()
        .instruments()
        .first()
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing down sample"))?
        .tuning();
    assert!(down_tuning.bit_eq(Tuning::Relative {
        relative_note: 0,
        finetune: -48,
    }));

    let mut word_sample = plain_sample();
    word_sample.length = 1;
    word_sample.data = vec![0x40, 0x40];
    let mut word_raw = raw_base();
    word_raw.samples = vec![word_sample];
    let word = parse_mod(&raw_mod(&word_raw)).map_err(|err| format!("{err:?}"))?;
    let word_len = word
        .module()
        .instruments()
        .first()
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing word sample"))?
        .data()
        .len();
    assert_eq!(word_len, 0);
    assert!(word.warnings().is_empty());

    let full = raw_mod(&raw_base());
    let cut = full
        .get(..1_084 + 1_024 + 4)
        .ok_or_else(|| String::from("raw MOD shorter than 2112 bytes"))?;
    let short = parse_mod(cut).map_err(|err| format!("{err:?}"))?;
    let short_bits: Vec<u32> = short
        .module()
        .instruments()
        .first()
        .and_then(|i| i.samples().first())
        .ok_or_else(|| String::from("missing short sample"))?
        .data()
        .iter()
        .copied()
        .map(f32::to_bits)
        .collect();
    assert_eq!(short_bits, [0.0_f32, 0.5, 0.0, -0.5].map(f32::to_bits));
    assert_eq!(
        short.warnings(),
        &[ParseWarning::Truncated {
            what: FilePart::Sample(sample_part(1)?),
        }]
    );
    Ok(())
}

#[test]
fn parse_sample_loops_as_libopenmpt_reads_protracker() -> Result<(), String> {
    let loop_of = |loop_start: u16, loop_length: u16| -> Result<(SampleLoop, bool), String> {
        let mut s = long_sample();
        s.loop_start = loop_start;
        s.loop_length = loop_length;
        let mut raw = raw_base();
        raw.samples = vec![s];
        let parsed = parse_mod(&raw_mod(&raw)).map_err(|err| format!("{err:?}"))?;
        let lp = parsed
            .module()
            .instruments()
            .first()
            .and_then(|i| i.samples().first())
            .ok_or_else(|| String::from("missing sample"))?
            .loop_();
        let warned = parsed
            .warnings()
            .iter()
            .any(|w| matches!(w, ParseWarning::SampleLoopOutOfRange { .. }));
        Ok((lp, warned))
    };

    assert_eq!(
        loop_of(2, 6)?,
        (sample_loop(LoopKind::Forward, 4, 12)?, false)
    );
    assert_eq!(
        loop_of(0, 10)?,
        (sample_loop(LoopKind::Forward, 0, 20)?, false)
    );
    assert_eq!(loop_of(0, 0)?, (SampleLoop::None, false));
    assert_eq!(loop_of(0, 1)?, (SampleLoop::None, false));
    assert_eq!(
        loop_of(8, 6)?,
        (sample_loop(LoopKind::Forward, 8, 12)?, true)
    );
    assert_eq!(
        loop_of(8, 8)?,
        (sample_loop(LoopKind::Forward, 16, 4)?, true)
    );
    assert_eq!(loop_of(0, 4)?, (SampleLoop::None, true));
    Ok(())
}

macro_rules! mod_crafted_family_test {
    ($test_name:ident, $family_name:expr) => {
        #[test]
        fn $test_name() -> Result<(), String> {
            let fam = family_by_name($family_name)?;
            let (bytes, module) = written_family(&fam)?;
            let measured = compare_with_libopenmpt(&bytes, &module)?;
            assert_eq!(shortfalls(&fam, &measured), Vec::<String>::new());
            Ok(())
        }
    };
}

mod_crafted_family_test!(crafted_family_volume_slides, "volume slides");
mod_crafted_family_test!(
    crafted_family_fine_volume_and_cut,
    "fine volume slides and the cut"
);
mod_crafted_family_test!(crafted_family_portamento, "portamento");
mod_crafted_family_test!(crafted_family_vibrato, "vibrato");
mod_crafted_family_test!(crafted_family_vibrato_waves, "vibrato waves");
mod_crafted_family_test!(crafted_family_tone_portamento, "tone portamento");
mod_crafted_family_test!(
    crafted_family_combined_slides,
    "volume slides of 5xy and 6xy"
);
mod_crafted_family_test!(crafted_family_arpeggio, "arpeggio");
mod_crafted_family_test!(crafted_family_tremolo, "tremolo");
mod_crafted_family_test!(crafted_family_retrigger_and_delay, "retrigger and delay");
mod_crafted_family_test!(
    crafted_family_delayed_sample,
    "a delayed note's sample number"
);
mod_crafted_family_test!(
    crafted_family_notes_without_instrument,
    "notes without an instrument"
);
mod_crafted_family_test!(crafted_family_sample_offset, "sample offset");
mod_crafted_family_test!(
    crafted_family_sample_offset_past_loop,
    "sample offset past the loop"
);
mod_crafted_family_test!(crafted_family_speed, "speed");
mod_crafted_family_test!(crafted_family_tempo, "tempo");
mod_crafted_family_test!(crafted_family_pattern_delay, "pattern delay");
mod_crafted_family_test!(crafted_family_pattern_loop, "pattern loop");
mod_crafted_family_test!(crafted_family_period_limits, "period limits");
mod_crafted_family_test!(crafted_family_three_octaves, "three octaves");
mod_crafted_family_test!(crafted_family_finetune_up, "finetune up");
mod_crafted_family_test!(crafted_family_finetune_down, "finetune down");
mod_crafted_family_test!(crafted_family_finetune_e5x, "finetune of E5x");
mod_crafted_family_test!(crafted_family_ramp_vibrato, "ramp vibrato");
mod_crafted_family_test!(crafted_family_ramp_tremolo, "ramp tremolo");
mod_crafted_family_test!(crafted_family_mod_filter, "the MOD filter");
mod_crafted_family_test!(crafted_family_glissando, "glissando");
mod_crafted_family_test!(
    crafted_family_stacked_sample_offset,
    "stacked sample offset"
);
mod_crafted_family_test!(crafted_family_glissando_after_e5x, "glissando after E5x");
mod_crafted_family_test!(crafted_family_glissando_at_speed_3, "glissando at speed 3");
mod_crafted_family_test!(
    crafted_family_glissando_reaching,
    "glissando reaching its notes"
);
mod_crafted_family_test!(
    crafted_family_glissando_finetune_up,
    "glissando, finetune up"
);
mod_crafted_family_test!(
    crafted_family_glissando_finetune_down,
    "glissando, finetune down"
);
mod_crafted_family_test!(
    crafted_family_offset_without_note,
    "a sample offset without a note"
);
mod_crafted_family_test!(
    crafted_family_glissando_then_note_and_porta,
    "glissando, then a note and portamento"
);
mod_crafted_family_test!(
    crafted_family_outside_lone_sample_numbers,
    "lone sample numbers"
);
mod_crafted_family_test!(crafted_family_outside_invert_loop, "invert loop");
mod_crafted_family_test!(crafted_family_outside_notes_after_e5x, "notes after E5x");

#[test]
fn crafted_mod_family_census_covers_every_family() -> Result<(), String> {
    assert_eq!(mod_families()?.len(), 35);
    assert_eq!(mod_families_outside_corpus()?.len(), 3);
    Ok(())
}

#[test]
fn crafted_premise_ramp_vibrato() -> Result<(), String> {
    let (bytes, module) = written_family(&family_by_name("ramp vibrato")?)?;
    let run = wave_run(&module, 0, WaveKind::Vibrato)?;
    assert_eq!(run.shapes, [WAVE_RAMP_DOWN]);
    assert!(
        run.most_steps > STEPS_A_CYCLE,
        "the wave runs {} steps from a note",
        run.most_steps
    );
    let span = wave_span(&render_tracker(&bytes, COMPARE_RATE)?, WaveKind::Vibrato);
    assert!(
        span >= 50.0,
        "libopenmpt's vibrato spans {span:.1}, under 50"
    );
    Ok(())
}

#[test]
fn crafted_premise_ramp_tremolo() -> Result<(), String> {
    let (bytes, module) = written_family(&family_by_name("ramp tremolo")?)?;
    let run = wave_run(&module, 0, WaveKind::Tremolo)?;
    assert_eq!(run.shapes, [WAVE_RAMP_DOWN]);
    assert!(
        run.most_steps > STEPS_A_CYCLE,
        "the wave runs {} steps from a note",
        run.most_steps
    );
    let span = wave_span(&render_tracker(&bytes, COMPARE_RATE)?, WaveKind::Tremolo);
    assert!(span >= 6.0, "libopenmpt's tremolo spans {span:.1}, under 6");
    Ok(())
}

#[test]
fn crafted_premise_mod_filter_bit_for_bit_without_e0x() -> Result<(), String> {
    let (bytes, _) = written_family(&family_by_name("the MOD filter")?)?;
    let without = without_commands(&bytes, is_extended(LED_FILTER_SUB_COMMAND));
    assert_ne!(without, bytes, "premise: the file holds E0x");
    let diff = largest_difference(
        &render_tracker(&bytes, COMPARE_RATE)?,
        &render_tracker(&without, COMPARE_RATE)?,
    );
    assert_eq!(diff.to_bits(), 0.0_f64.to_bits());
    Ok(())
}

#[test]
fn crafted_premise_glissando_protracker_mode_and_command() -> Result<(), String> {
    let (bytes, _) = written_family(&family_by_name("glissando")?)?;
    let heard = render_tracker(&bytes, COMPARE_RATE)?;
    assert!(
        largest_difference(
            &heard,
            &render_tracker(&outside_protracker_mode(&bytes)?, COMPARE_RATE)?
        ) > 0.1,
        "the file plays alike outside ProTracker mode"
    );
    assert!(
        largest_difference(
            &heard,
            &render_tracker(
                &without_commands(&bytes, is_extended(Extended::Glissando.as_u8())),
                COMPARE_RATE
            )?
        ) > 0.1,
        "the command is not heard"
    );
    Ok(())
}

#[test]
fn crafted_premise_stacked_offset_protracker_mode_and_command() -> Result<(), String> {
    let (bytes, _) = written_family(&family_by_name("stacked sample offset")?)?;
    let heard = render_tracker(&bytes, COMPARE_RATE)?;
    assert!(
        largest_difference(
            &heard,
            &render_tracker(&outside_protracker_mode(&bytes)?, COMPARE_RATE)?
        ) > 0.1,
        "the file plays alike outside ProTracker mode"
    );
    assert!(
        largest_difference(
            &heard,
            &render_tracker(
                &without_commands(&bytes, |nibble, _| nibble == protracker_cmd::SAMPLE_OFFSET),
                COMPARE_RATE
            )?
        ) > 0.1,
        "the command is not heard"
    );
    Ok(())
}

fn check_outside_pt_stacked_offset(twin: &[u8], original: &[u8]) -> Result<(), String> {
    let witness = family_by_name("stacked sample offset")?;
    let heard = render_tracker(twin, COMPARE_RATE)?;
    assert!(
        largest_difference(&heard, &render_tracker(original, COMPARE_RATE)?) > 0.1,
        "premise: libopenmpt plays the twin otherwise than in the mode"
    );
    let parsed = parse_module(twin).map_err(|err| format!("refused: {err:?}"))?;
    let module = parsed.module();
    assert_eq!(
        shortfalls(
            &witness,
            &compare_renders(&engine_render(module, COMPARE_RATE_F64)?, &heard)
        ),
        Vec::<String>::new()
    );
    let forced = with_module_parts(module, |p| p.rules = protracker_rules())?;
    assert!(
        !shortfalls(
            &witness,
            &compare_renders(&engine_render(&forced, COMPARE_RATE_F64)?, &heard)
        )
        .is_empty()
    );
    Ok(())
}

#[test]
fn crafted_outside_pt_note_past_octaves_stacked_offset() -> Result<(), String> {
    let (bytes, _) = written_family(&family_by_name("stacked sample offset")?)?;
    let twin = outside_protracker_mode(&bytes)?;
    check_outside_pt_stacked_offset(&twin, &bytes)
}

#[test]
fn crafted_outside_pt_loop_length_zero_stacked_offset() -> Result<(), String> {
    let (bytes, _) = written_family(&family_by_name("stacked sample offset")?)?;
    let twin = with_loop_length_zero(&bytes)?;
    check_outside_pt_stacked_offset(&twin, &bytes)
}

#[test]
fn crafted_patt_signature_plays_as_mk_in_protracker_mode() -> Result<(), String> {
    let (bytes, _) = written_family(&family_by_name("glissando")?)?;
    let mut patt = bytes.clone();
    let sig = patt
        .get_mut(1_080..1_084)
        .ok_or_else(|| String::from("MOD shorter than signature"))?;
    sig.copy_from_slice(b"PATT");
    let read_patt = parse_module(&patt).map_err(|err| format!("refused: {err:?}"))?;
    let read_mk =
        parse_module(&bytes).map_err(|err| format!("the M.K. file is refused: {err:?}"))?;
    assert_eq!(
        largest_difference(
            &engine_render(read_patt.module(), COMPARE_RATE_F64)?,
            &engine_render(read_mk.module(), COMPARE_RATE_F64)?
        )
        .to_bits(),
        0.0_f64.to_bits()
    );
    assert_eq!(
        largest_difference(
            &render_tracker(&patt, COMPARE_RATE)?,
            &render_tracker(&bytes, COMPARE_RATE)?
        )
        .to_bits(),
        0.0_f64.to_bits(),
        "libopenmpt plays PATT otherwise"
    );
    Ok(())
}

#[test]
fn crafted_outside_pt_glissando() -> Result<(), String> {
    let witness = family_by_name("glissando")?;
    let (bytes, _) = written_family(&witness)?;
    let twin = outside_protracker_mode(&bytes)?;
    let parsed = parse_module(&twin).map_err(|err| format!("refused: {err:?}"))?;
    let heard = render_tracker(&twin, COMPARE_RATE)?;
    assert_eq!(
        shortfalls(
            &witness,
            &compare_renders(&engine_render(parsed.module(), COMPARE_RATE_F64)?, &heard)
        ),
        Vec::<String>::new()
    );
    let forced = with_module_parts(parsed.module(), |p| p.rules = protracker_rules())?;
    assert!(
        !shortfalls(
            &witness,
            &compare_renders(&engine_render(&forced, COMPARE_RATE_F64)?, &heard)
        )
        .is_empty()
    );
    Ok(())
}

#[test]
fn crafted_outside_pt_stopped_glissando_stops_rounding() -> Result<(), String> {
    let witness = family_by_name("glissando, then a note and portamento")?;
    let (bytes, _) = written_family(&witness)?;
    let twin = outside_protracker_mode(&bytes)?;
    let parsed = parse_module(&twin).map_err(|err| format!("refused: {err:?}"))?;
    assert_eq!(
        parsed.module().rules().glissando,
        GlissandoRule::WhileSliding,
        "premise: the twin plays outside ProTracker mode"
    );
    let heard = render_tracker(&twin, COMPARE_RATE)?;
    assert!(
        largest_difference(
            &heard,
            &render_tracker(
                &without_commands(&twin, is_extended(Extended::Glissando.as_u8())),
                COMPARE_RATE
            )?
        ) > 0.1,
        "glissando is not heard"
    );
    assert_eq!(
        shortfalls(
            &witness,
            &compare_renders(&engine_render(parsed.module(), COMPARE_RATE_F64)?, &heard)
        ),
        Vec::<String>::new()
    );
    Ok(())
}

macro_rules! mod_outside_pt_family_test {
    ($test_name:ident, $family_name:expr) => {
        #[test]
        fn $test_name() -> Result<(), String> {
            let fam = family_by_name($family_name)?;
            let (bytes, _) = written_family(&fam)?;
            let twin = outside_protracker_mode(&bytes)?;
            let parsed = parse_module(&twin).map_err(|err| format!("refused: {err:?}"))?;
            assert_eq!(
                parsed.module().rules().sample_volume,
                SampleVolumeRule::WithInstrument,
                "premise: the twin plays outside ProTracker mode"
            );
            let measured = compare_with_libopenmpt(&twin, parsed.module())?;
            assert_eq!(shortfalls(&fam, &measured), Vec::<String>::new());
            Ok(())
        }
    };
}

mod_outside_pt_family_test!(crafted_outside_pt_volume_slides, "volume slides");
mod_outside_pt_family_test!(
    crafted_outside_pt_fine_volume_and_cut,
    "fine volume slides and the cut"
);
mod_outside_pt_family_test!(crafted_outside_pt_portamento, "portamento");
mod_outside_pt_family_test!(crafted_outside_pt_vibrato, "vibrato");
mod_outside_pt_family_test!(crafted_outside_pt_vibrato_waves, "vibrato waves");
mod_outside_pt_family_test!(crafted_outside_pt_tone_portamento, "tone portamento");
mod_outside_pt_family_test!(
    crafted_outside_pt_combined_slides,
    "volume slides of 5xy and 6xy"
);
mod_outside_pt_family_test!(crafted_outside_pt_arpeggio, "arpeggio");
mod_outside_pt_family_test!(crafted_outside_pt_tremolo, "tremolo");
mod_outside_pt_family_test!(
    crafted_outside_pt_retrigger_and_delay,
    "retrigger and delay"
);
mod_outside_pt_family_test!(
    crafted_outside_pt_delayed_sample,
    "a delayed note's sample number"
);
mod_outside_pt_family_test!(
    crafted_outside_pt_notes_without_instrument,
    "notes without an instrument"
);
mod_outside_pt_family_test!(crafted_outside_pt_sample_offset, "sample offset");
mod_outside_pt_family_test!(
    crafted_outside_pt_sample_offset_past_loop,
    "sample offset past the loop"
);
mod_outside_pt_family_test!(crafted_outside_pt_speed, "speed");
mod_outside_pt_family_test!(crafted_outside_pt_tempo, "tempo");
mod_outside_pt_family_test!(crafted_outside_pt_pattern_delay, "pattern delay");
mod_outside_pt_family_test!(crafted_outside_pt_pattern_loop, "pattern loop");
mod_outside_pt_family_test!(crafted_outside_pt_three_octaves, "three octaves");
mod_outside_pt_family_test!(crafted_outside_pt_finetune_up, "finetune up");
mod_outside_pt_family_test!(crafted_outside_pt_finetune_down, "finetune down");
mod_outside_pt_family_test!(crafted_outside_pt_finetune_e5x, "finetune of E5x");
mod_outside_pt_family_test!(crafted_outside_pt_ramp_vibrato, "ramp vibrato");
mod_outside_pt_family_test!(crafted_outside_pt_ramp_tremolo, "ramp tremolo");
mod_outside_pt_family_test!(crafted_outside_pt_mod_filter, "the MOD filter");
mod_outside_pt_family_test!(
    crafted_outside_pt_glissando_after_e5x,
    "glissando after E5x"
);
mod_outside_pt_family_test!(
    crafted_outside_pt_glissando_at_speed_3,
    "glissando at speed 3"
);
mod_outside_pt_family_test!(
    crafted_outside_pt_glissando_reaching,
    "glissando reaching its notes"
);
mod_outside_pt_family_test!(
    crafted_outside_pt_glissando_finetune_up,
    "glissando, finetune up"
);
mod_outside_pt_family_test!(
    crafted_outside_pt_glissando_finetune_down,
    "glissando, finetune down"
);
mod_outside_pt_family_test!(
    crafted_outside_pt_offset_without_note,
    "a sample offset without a note"
);

macro_rules! mod_outside_rule_witness_test {
    ($test_name:ident, $field:ident, $family_name:expr) => {
        #[test]
        fn $test_name() -> Result<(), String> {
            let witness = family_by_name($family_name)?;
            let (bytes, _) = written_family(&witness)?;
            let twin = outside_protracker_mode(&bytes)?;
            let parsed = parse_module(&twin).map_err(|err| format!("refused: {err:?}"))?;
            let module = parsed.module();
            let ft = fast_tracker_rules(FrequencyModel::Period);
            let pt = protracker_rules();
            assert_eq!(
                module.rules().$field,
                ft.$field,
                "premise: the twin plays FastTracker 2's value of {}",
                stringify!($field)
            );
            assert_ne!(
                module.rules().$field,
                pt.$field,
                "premise: ProTracker mode plays another value of {}",
                stringify!($field)
            );
            let flipped = with_module_parts(module, |parts| {
                parts.rules.$field = pt.$field;
            })?;
            assert!(
                !shortfalls(&witness, &compare_with_libopenmpt(&twin, &flipped)?).is_empty(),
                "expected ProTracker's {} to part from libopenmpt on '{}'",
                stringify!($field),
                $family_name
            );
            Ok(())
        }
    };
}

mod_outside_rule_witness_test!(
    crafted_outside_rule_witness_first_tick_waves,
    first_tick_waves,
    "tremolo"
);
mod_outside_rule_witness_test!(crafted_outside_rule_witness_tempo_from, tempo_from, "tempo");
mod_outside_rule_witness_test!(
    crafted_outside_rule_witness_delayed_sample,
    delayed_sample,
    "a delayed note's sample number"
);
mod_outside_rule_witness_test!(
    crafted_outside_rule_witness_period_limits,
    period_limits,
    "finetune up"
);

macro_rules! mod_rule_witness_test {
    ($test_name:ident, $field:ident, $family_name:expr) => {
        #[test]
        fn $test_name() -> Result<(), String> {
            let witness = family_by_name($family_name)?;
            let (bytes, module) = written_family(&witness)?;
            let ft = fast_tracker_rules(FrequencyModel::Period);
            assert_ne!(
                module.rules().$field,
                ft.$field,
                "premise: ProTracker's modules play another value of {}",
                stringify!($field)
            );
            let flipped = with_module_parts(&module, |parts| {
                parts.rules.$field = ft.$field;
            })?;
            assert!(
                !shortfalls(&witness, &compare_with_libopenmpt(&bytes, &flipped)?).is_empty(),
                "expected FastTracker 2's {} to part from libopenmpt on '{}'",
                stringify!($field),
                $family_name
            );
            Ok(())
        }
    };
}

mod_rule_witness_test!(crafted_rule_witness_periods, periods, "three octaves");
mod_rule_witness_test!(
    crafted_rule_witness_period_limits,
    period_limits,
    "period limits"
);
mod_rule_witness_test!(
    crafted_rule_witness_first_tick_waves,
    first_tick_waves,
    "tremolo"
);
mod_rule_witness_test!(crafted_rule_witness_pan_law, pan_law, "volume slides");
mod_rule_witness_test!(crafted_rule_witness_tempo_from, tempo_from, "tempo");
mod_rule_witness_test!(
    crafted_rule_witness_retrigger,
    retrigger,
    "retrigger and delay"
);
mod_rule_witness_test!(
    crafted_rule_witness_delayed_sample,
    delayed_sample,
    "a delayed note's sample number"
);
mod_rule_witness_test!(
    crafted_rule_witness_offset_past_loop,
    offset_past_loop,
    "sample offset past the loop"
);
mod_rule_witness_test!(crafted_rule_witness_gain_ramp, gain_ramp, "volume slides");
mod_rule_witness_test!(crafted_rule_witness_glissando, glissando, "glissando");
mod_rule_witness_test!(
    crafted_rule_witness_note_offset,
    note_offset,
    "stacked sample offset"
);
mod_rule_witness_test!(
    crafted_rule_witness_sample_volume,
    sample_volume,
    "lone sample numbers"
);
mod_rule_witness_test!(
    crafted_rule_witness_sample_loops,
    sample_loops,
    "invert loop"
);
mod_rule_witness_test!(crafted_rule_witness_arpeggio, arpeggio, "arpeggio");

fn differing_rule_fields(a: PlaybackRules, b: PlaybackRules) -> Vec<&'static str> {
    let PlaybackRules {
        commands,
        periods,
        period_limits,
        effect_memory,
        volume_slides,
        first_tick_waves,
        tremolo_depth,
        pan_law,
        tick_frames,
        tempo_from,
        retrigger,
        delayed_sample,
        sample_volume,
        offset_past_loop,
        gain_ramp,
        tremor_count,
        glissando,
        note_offset,
        middle_c_notes,
        relative_notes,
        tone_porta_on_stopped,
        sample_finetune,
        sample_loops,
        arpeggio,
        extended_pan,
        random_wave,
        pattern_delay_repeats,
        channel_finetune,
        set_finetune,
        missing_pattern,
        sample_end_decay,
        mod_filter,
        impulse_filter,
        impulse_extensions,
    } = a;
    let mut diffs = Vec::new();
    if commands != b.commands {
        diffs.push("commands");
    }
    if periods != b.periods {
        diffs.push("periods");
    }
    if period_limits != b.period_limits {
        diffs.push("period_limits");
    }
    if effect_memory != b.effect_memory {
        diffs.push("effect_memory");
    }
    if volume_slides != b.volume_slides {
        diffs.push("volume_slides");
    }
    if first_tick_waves != b.first_tick_waves {
        diffs.push("first_tick_waves");
    }
    if tremolo_depth != b.tremolo_depth {
        diffs.push("tremolo_depth");
    }
    if pan_law != b.pan_law {
        diffs.push("pan_law");
    }
    if tick_frames != b.tick_frames {
        diffs.push("tick_frames");
    }
    if tempo_from != b.tempo_from {
        diffs.push("tempo_from");
    }
    if retrigger != b.retrigger {
        diffs.push("retrigger");
    }
    if delayed_sample != b.delayed_sample {
        diffs.push("delayed_sample");
    }
    if sample_volume != b.sample_volume {
        diffs.push("sample_volume");
    }
    if offset_past_loop != b.offset_past_loop {
        diffs.push("offset_past_loop");
    }
    if gain_ramp != b.gain_ramp {
        diffs.push("gain_ramp");
    }
    if tremor_count != b.tremor_count {
        diffs.push("tremor_count");
    }
    if glissando != b.glissando {
        diffs.push("glissando");
    }
    if note_offset != b.note_offset {
        diffs.push("note_offset");
    }
    if middle_c_notes != b.middle_c_notes {
        diffs.push("middle_c_notes");
    }
    if relative_notes != b.relative_notes {
        diffs.push("relative_notes");
    }
    if tone_porta_on_stopped != b.tone_porta_on_stopped {
        diffs.push("tone_porta_on_stopped");
    }
    if sample_finetune != b.sample_finetune {
        diffs.push("sample_finetune");
    }
    if sample_loops != b.sample_loops {
        diffs.push("sample_loops");
    }
    if arpeggio != b.arpeggio {
        diffs.push("arpeggio");
    }
    if extended_pan != b.extended_pan {
        diffs.push("extended_pan");
    }
    if random_wave != b.random_wave {
        diffs.push("random_wave");
    }
    if pattern_delay_repeats != b.pattern_delay_repeats {
        diffs.push("pattern_delay_repeats");
    }
    if channel_finetune != b.channel_finetune {
        diffs.push("channel_finetune");
    }
    if set_finetune != b.set_finetune {
        diffs.push("set_finetune");
    }
    if missing_pattern != b.missing_pattern {
        diffs.push("missing_pattern");
    }
    if sample_end_decay != b.sample_end_decay {
        diffs.push("sample_end_decay");
    }
    if mod_filter != b.mod_filter {
        diffs.push("mod_filter");
    }
    if impulse_filter != b.impulse_filter {
        diffs.push("impulse_filter");
    }
    if impulse_extensions != b.impulse_extensions {
        diffs.push("impulse_extensions");
    }
    diffs
}

#[test]
fn crafted_every_rule_protracker_plays_otherwise_than_ft2_has_a_witness() -> Result<(), String> {
    let (_, module) = written_family(&family_by_name("volume slides")?)?;
    let ft = fast_tracker_rules(FrequencyModel::Period);
    let mut differing = differing_rule_fields(module.rules(), ft);
    differing.sort_unstable();
    let mut expected = [
        "periods",
        "period_limits",
        "first_tick_waves",
        "pan_law",
        "tempo_from",
        "retrigger",
        "delayed_sample",
        "offset_past_loop",
        "gain_ramp",
        "glissando",
        "note_offset",
        "sample_volume",
        "sample_loops",
        "arpeggio",
        "tick_frames",
        "relative_notes",
    ];
    expected.sort_unstable();
    assert_eq!(differing, expected);

    let read = with_module_parts(&module, |p| p.rules.relative_notes = ft.relative_notes)?;
    assert_ne!(module.rules().relative_notes, ft.relative_notes);
    let pcm_a = engine_render(&read, COMPARE_RATE_F64)?;
    let pcm_b = engine_render(&module, COMPARE_RATE_F64)?;
    assert_eq!(
        pcm_a
            .left
            .iter()
            .copied()
            .map(f32::to_bits)
            .collect::<Vec<_>>(),
        pcm_b
            .left
            .iter()
            .copied()
            .map(f32::to_bits)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        pcm_a
            .right
            .iter()
            .copied()
            .map(f32::to_bits)
            .collect::<Vec<_>>(),
        pcm_b
            .right
            .iter()
            .copied()
            .map(f32::to_bits)
            .collect::<Vec<_>>()
    );
    Ok(())
}

fn check_played_as_protracker(name: &str, bytes: &[u8], measure: Measure) -> Result<(), String> {
    let parsed = parse_module(bytes).map_err(|err| format!("refused: {err:?}"))?;
    let fam = Family {
        name: String::from(name),
        module: parsed.module().clone(),
        measure,
    };
    let measured = compare_with_libopenmpt(bytes, parsed.module())?;
    assert_eq!(shortfalls(&fam, &measured), Vec::<String>::new());
    Ok(())
}

#[test]
fn crafted_played_as_protracker_lone_sample_number() -> Result<(), String> {
    let bytes = raw_song(
        vec![
            looped_sample(sine_bytes(32, 32), 0, 32),
            looped_sample(sine_bytes(16, 32), 0, 32),
        ],
        &[
            (0, 0, PT_C2, 1, 0, 0),
            (3, 0, 0, 2, 0, 0),
            (6, 0, 0, 1, 0, 0),
            (9, 0, PT_C2, 2, 0, 0),
            (11, 0, 0, 1, 0xc, 0x20),
        ],
        14,
        0x7f,
    );
    check_played_as_protracker(
        "a lone sample number takes the voice at the playing loop's end",
        &bytes,
        Measure::Pitch,
    )
}

#[test]
fn crafted_played_as_protracker_one_shot_loop() -> Result<(), String> {
    let bytes = one_shot_loop_bytes(0);
    check_played_as_protracker(
        "a loop from the start plays the whole sample first (one-shot loop)",
        &bytes,
        Measure::Envelope,
    )
}

#[test]
fn crafted_played_as_protracker_8xx_reaching_0x30() -> Result<(), String> {
    let bytes = raw_song(
        vec![looped_sample(sine_bytes(32, 32), 0, 32)],
        &pan_cells(1.0),
        12,
        0x7f,
    );
    check_played_as_protracker("8xx pans once one reaches 0x30", &bytes, Measure::Envelope)
}

#[test]
fn crafted_played_as_protracker_efx_invert_loop() -> Result<(), String> {
    let bytes = raw_song(
        vec![looped_sample(sine_bytes(32, 64), 0, 64)],
        &[
            (0, 0, PT_C2, 1, 0xe, 0xf8),
            (4, 0, 0, 0, 0xe, 0xff),
            (8, 0, PT_C2, 1, 0, 0),
            (10, 0, 0, 0, 0xe, 0xf0),
        ],
        14,
        0x7f,
    );
    check_played_as_protracker("EFx inverts the loop", &bytes, Measure::Pitch)
}

#[test]
fn crafted_one_shot_loop_witness() -> Result<(), String> {
    let bytes = one_shot_loop_bytes(0);
    let parsed = parse_module(&bytes).map_err(|err| format!("refused: {err:?}"))?;
    let module = parsed.module();
    assert_eq!(module.rules().sample_loops, SampleLoops::ProTracker);
    let flipped = with_module_parts(module, |p| p.rules.sample_loops = SampleLoops::Invertible)?;
    let fam = Family {
        name: String::from("one-shot"),
        module: module.clone(),
        measure: Measure::Envelope,
    };
    assert!(!shortfalls(&fam, &compare_with_libopenmpt(&bytes, &flipped)?).is_empty());
    Ok(())
}

#[test]
fn crafted_channel_finetune_witness() -> Result<(), String> {
    let witness = family_by_name("notes after E5x")?;
    let (bytes, module) = written_family(&witness)?;
    assert_eq!(
        module.rules().sample_volume,
        SampleVolumeRule::SwapsAtLoopEnd
    );
    let flipped = with_module_parts(&module, |p| {
        p.rules.sample_volume = SampleVolumeRule::WithInstrument;
    })?;
    assert!(!shortfalls(&witness, &compare_with_libopenmpt(&bytes, &flipped)?).is_empty());
    Ok(())
}

#[test]
fn crafted_delayed_note_plays_sample_finetune_from_first_tick() -> Result<(), String> {
    let tone = looped_sample(sine_bytes(32, 32), 0, 32);
    let mut tuned = tone.clone();
    tuned.finetune = 7;
    let bytes = raw_song(
        vec![tone, tuned],
        &[
            (0, 0, PT_C2, 1, 0, 0),
            (2, 0, PT_C2, 2, protracker_cmd::EXTENDED, 0xd3),
        ],
        4,
        0x7f,
    );
    let parsed = parse_module(&bytes).map_err(|err| format!("refused: {err:?}"))?;
    let tick_frames = usize::try_from(COMPARE_RATE / 50).unwrap_or(960);
    let settled = usize::try_from(COMPARE_RATE / 1_000).unwrap_or(48);
    let pitch_of_tick = |pcm: &StereoPcm, tick: usize| -> Result<f64, String> {
        let slice = pcm
            .left
            .get((tick * tick_frames + settled)..((tick + 1) * tick_frames))
            .ok_or_else(|| format!("tick {tick} out of bounds"))?;
        pitch_track(slice, tick_frames - settled)
            .first()
            .copied()
            .flatten()
            .ok_or_else(|| format!("tick {tick} sounds no pitch"))
    };
    let delayed_tick = 2 * 6 + 3;
    let ours = engine_render(parsed.module(), COMPARE_RATE_F64)?;
    let theirs = render_tracker(&bytes, COMPARE_RATE)?;
    assert!(
        cents_ratio(
            pitch_of_tick(&ours, delayed_tick)?,
            pitch_of_tick(&ours, delayed_tick - 1)?
        ) > 80.0,
        "premise: the delayed note sounds its own tuning"
    );
    assert!(
        cents_ratio(
            pitch_of_tick(&ours, delayed_tick)?,
            pitch_of_tick(&theirs, delayed_tick)?
        )
        .abs()
            <= 1.0
    );
    Ok(())
}

#[test]
fn crafted_8xx_all_under_0x30_play_nothing_and_warn() -> Result<(), String> {
    let bytes = raw_song(
        vec![looped_sample(sine_bytes(32, 32), 0, 32)],
        &pan_cells(48.0 / 256.0),
        12,
        0x7f,
    );
    let parsed = parse_module(&bytes).map_err(|err| format!("refused: {err:?}"))?;
    assert_eq!(
        parsed.warnings(),
        &[ParseWarning::EffectNotPlayed {
            what: PatternPart(0),
            cells: PatternCellCount::new(6).map_err(|e| e.to_string())?,
        }]
    );
    let fam = Family {
        name: String::from("marks"),
        module: parsed.module().clone(),
        measure: Measure::Envelope,
    };
    assert_eq!(
        shortfalls(&fam, &compare_with_libopenmpt(&bytes, parsed.module())?),
        Vec::<String>::new()
    );
    let panning = raw_song(
        vec![looped_sample(sine_bytes(32, 32), 0, 32)],
        &pan_cells(1.0),
        12,
        0x7f,
    );
    assert!(
        largest_difference(
            &render_tracker(&bytes, COMPARE_RATE)?,
            &render_tracker(&panning, COMPARE_RATE)?
        ) > 0.1
    );
    Ok(())
}

#[test]
fn crafted_protracker_arpeggio_steps_through_integer_period_table() -> Result<(), String> {
    let tone = looped_sample(sine_bytes(16, 16), 0, 16);
    let bytes = raw_song(
        vec![tone],
        &[
            (0, 0, PT_C2, 1, protracker_cmd::ARPEGGIO, 0x47),
            (1, 0, 0, 0, protracker_cmd::ARPEGGIO, 0x47),
        ],
        3,
        0x7f,
    );
    let parsed = parse_module(&bytes).map_err(|err| format!("refused: {err:?}"))?;
    let tick_frames = usize::try_from(COMPARE_RATE / 50).unwrap_or(960);
    let settled = usize::try_from(COMPARE_RATE / 1_000).unwrap_or(48);
    let pitch_of = |pcm: &StereoPcm, tick: usize| -> Result<f64, String> {
        let slice = pcm
            .left
            .get((tick * tick_frames + settled)..((tick + 1) * tick_frames))
            .ok_or_else(|| format!("tick {tick} out of bounds"))?;
        pitch_track(slice, tick_frames - settled)
            .first()
            .copied()
            .flatten()
            .ok_or_else(|| format!("tick {tick} sounds no pitch"))
    };
    let ours = engine_render(parsed.module(), COMPARE_RATE_F64)?;
    let theirs = render_tracker(&bytes, COMPARE_RATE)?;
    let base = pitch_of(&ours, 0)?;
    let step1 = cents_ratio(pitch_of(&ours, 1)?, base);
    let step2 = cents_ratio(pitch_of(&ours, 2)?, base);
    assert!(step1 > 402.5 && step1 < 404.5, "step 1: {step1:.2} cents");
    assert!(step2 > 703.0 && step2 < 705.0, "step 2: {step2:.2} cents");
    assert!(cents_ratio(pitch_of(&ours, 1)?, pitch_of(&theirs, 1)?).abs() < 0.5);
    assert!(cents_ratio(pitch_of(&ours, 2)?, pitch_of(&theirs, 2)?).abs() < 0.5);
    Ok(())
}

#[test]
fn decision_note_beside_tone_porta_on_silent_channel_stays_silent() -> Result<(), String> {
    assert!(
        engine_peak(
            &first_row_mod(protracker_cmd::VOLUME_SLIDE),
            PlayAs::Tracker
        )? > 0.05
    );
    let porta_bytes = first_row_mod(protracker_cmd::TONE_PORTA);
    let loudest = engine_peak(&porta_bytes, PlayAs::Tracker)?;
    assert_eq!(
        loudest.to_bits(),
        0.0_f64.to_bits(),
        "the channel sounds, at a peak of {loudest}"
    );
    let theirs = render_tracker(&porta_bytes, DECISION_RATE)?;
    let half_second = usize::try_from(DECISION_RATE / 2).unwrap_or(24_000);
    let their_peak = theirs
        .left
        .get(..half_second)
        .unwrap_or(&[])
        .iter()
        .fold(0.0_f64, |acc, &v| acc.max(f64::from(v).abs()));
    assert!(their_peak > 0.05);
    assert!(engine_peak(&porta_bytes, PlayAs::Openmpt)? > 0.05);
    Ok(())
}

#[test]
fn decision_lone_sample_number_on_played_out_voice_starts_loop() -> Result<(), String> {
    let bytes = raw_song(
        vec![
            raw_sample_of(pluck_bytes(2_000), false, 0, 0, 2_000),
            raw_sample_of(sine_bytes(32, 32), true, 0, 0, 32),
        ],
        &[(0, 0, PT_C2, 1, 0, 0), (4, 0, 0, 2, 0, 0)],
        8,
        0x7f,
    );
    let ours = engine_render_format_bytes(&bytes, ModuleFormat::Mod, COMPARE_RATE_F64)?;
    assert!(
        peak_of_rows(&ours, 0, 1) > 0.05,
        "premise: the pluck sounds"
    );
    assert!(
        peak_of_rows(&ours, 3, 4) < 1e-6,
        "premise: the pluck has played out before row 4"
    );
    let looped = peak_of_rows(&ours, 5, 8);
    assert!(
        looped > 0.05,
        "the named loop sounds from row 4, at a peak of {looped}"
    );
    let theirs = render_tracker(&bytes, COMPARE_RATE)?;
    assert!(
        peak_of_rows(&theirs, 0, 1) > 0.05,
        "premise: libopenmpt plays the pluck"
    );
    assert!(
        peak_of_rows(&theirs, 5, 8) < 1e-3,
        "libopenmpt sounds after the lone number"
    );
    let openmpt = engine_render_bytes_with(&bytes, PlayAs::Openmpt, COMPARE_RATE_F64)?;
    assert!(
        peak_of_rows(&openmpt, 0, 1) > 0.05,
        "openmpt plays the pluck"
    );
    assert!(
        peak_of_rows(&openmpt, 5, 8) < 1e-3,
        "openmpt keeps played-out voice silent"
    );
    Ok(())
}

#[test]
fn decision_one_shot_loop_under_restart_0x7f() -> Result<(), String> {
    let cells = [(0, 0, PT_C2, 1, 0, 0), (12, 0, PT_C2, 1, 0, 0)];
    let sample = raw_sample_of(pluck_bytes(6_000), true, 0, 0, 1_000);
    let protracker = raw_song(vec![sample.clone()], &cells, 24, 0x7f);
    let other = raw_song(vec![sample], &cells, 24, 0);
    assert_eq!(
        largest_difference(
            &engine_render_format_bytes(&protracker, ModuleFormat::Mod, COMPARE_RATE_F64)?,
            &engine_render_format_bytes(&other, ModuleFormat::Mod, COMPARE_RATE_F64)?
        )
        .to_bits(),
        0.0_f64.to_bits(),
        "the restart byte changes what the engine plays"
    );
    assert!(
        largest_difference(
            &render_tracker(&protracker, COMPARE_RATE)?,
            &render_tracker(&other, COMPARE_RATE)?
        ) > 0.1
    );
    assert!(parts_by_envelope(&compare_bytes_with_libopenmpt(
        &protracker,
        ModuleFormat::Mod
    )?));
    assert!(!parts_by_envelope(&compare_openmpt(&protracker)?));
    Ok(())
}

#[test]
fn decision_lone_sample_number_sets_channel_finetune_at_once() -> Result<(), String> {
    let reset = glissando_with_lone_number(1);
    let kept = glissando_with_lone_number(2);
    let zero = glissando_with_lone_number(0);
    assert!(
        largest_difference(
            &engine_render_format_bytes(&reset, ModuleFormat::Mod, COMPARE_RATE_F64)?,
            &engine_render_format_bytes(&kept, ModuleFormat::Mod, COMPARE_RATE_F64)?
        ) > 0.1,
        "the named sample's finetune is not taken"
    );
    assert!(
        largest_difference(
            &engine_render_format_bytes(&kept, ModuleFormat::Mod, COMPARE_RATE_F64)?,
            &engine_render_format_bytes(&zero, ModuleFormat::Mod, COMPARE_RATE_F64)?
        ) < 1e-6,
        "a sample tuned as E5C leaves the slide as no number does"
    );
    let untouched = render_tracker(&zero, COMPARE_RATE)?;
    assert_eq!(
        largest_difference(&render_tracker(&reset, COMPARE_RATE)?, &untouched).to_bits(),
        0.0_f64.to_bits()
    );
    assert!(largest_difference(&render_tracker(&kept, COMPARE_RATE)?, &untouched) < 0.01);
    let openmpt_untouched = engine_render_bytes_with(&zero, PlayAs::Openmpt, COMPARE_RATE_F64)?;
    assert_eq!(
        largest_difference(
            &engine_render_bytes_with(&reset, PlayAs::Openmpt, COMPARE_RATE_F64)?,
            &openmpt_untouched
        )
        .to_bits(),
        0.0_f64.to_bits()
    );
    assert!(
        largest_difference(
            &engine_render_bytes_with(&kept, PlayAs::Openmpt, COMPARE_RATE_F64)?,
            &openmpt_untouched
        ) < 0.01
    );
    Ok(())
}

#[test]
fn decision_tone_porta_under_pattern_delay_slides_on_repeat_first_tick() -> Result<(), String> {
    let bytes = under_pattern_delay(285, protracker_cmd::TONE_PORTA, 0x04, false);
    let ours = pitch_by_tick(&engine_render_format_bytes(
        &bytes,
        ModuleFormat::Mod,
        COMPARE_RATE_F64,
    )?);
    let openmpt = pitch_by_tick(&engine_render_bytes_with(
        &bytes,
        PlayAs::Openmpt,
        COMPARE_RATE_F64,
    )?);
    let theirs = pitch_by_tick(&render_tracker(&bytes, COMPARE_RATE)?);
    for tick in [18_usize, 24] {
        assert!(
            cents_between(
                ours.get(tick).copied().flatten(),
                ours.get(tick - 1).copied().flatten()
            )? > 10.0,
            "the engine holds the slide on tick {tick}"
        );
        assert!(
            cents_between(
                theirs.get(tick).copied().flatten(),
                theirs.get(tick - 1).copied().flatten()
            )?
            .abs()
                < 1.0,
            "libopenmpt slides on tick {tick}"
        );
        assert!(
            cents_between(
                openmpt.get(tick).copied().flatten(),
                openmpt.get(tick - 1).copied().flatten()
            )?
            .abs()
                < 1.0,
            "openmpt slides on tick {tick}"
        );
    }
    Ok(())
}

#[test]
fn decision_glissando_under_pattern_delay_rounds_on_repeat_first_tick() -> Result<(), String> {
    let bytes = under_pattern_delay(285, protracker_cmd::TONE_PORTA, 0x03, true);
    let ours = pitch_by_tick(&engine_render_format_bytes(
        &bytes,
        ModuleFormat::Mod,
        COMPARE_RATE_F64,
    )?);
    let openmpt = pitch_by_tick(&engine_render_bytes_with(
        &bytes,
        PlayAs::Openmpt,
        COMPARE_RATE_F64,
    )?);
    let theirs = pitch_by_tick(&render_tracker(&bytes, COMPARE_RATE)?);
    for tick in [18_usize, 24] {
        assert!(
            cents_between(
                ours.get(tick).copied().flatten(),
                ours.get(tick - 1).copied().flatten()
            )?
            .abs()
                < 1.0,
            "the engine sounds another note on tick {tick}"
        );
        assert!(
            cents_between(
                theirs.get(tick).copied().flatten(),
                theirs.get(tick - 1).copied().flatten()
            )? < -20.0,
            "libopenmpt rounds on tick {tick}"
        );
        assert!(
            cents_between(
                openmpt.get(tick).copied().flatten(),
                openmpt.get(tick - 1).copied().flatten()
            )? < -20.0,
            "openmpt rounds on tick {tick}"
        );
    }
    Ok(())
}

#[test]
fn decision_vibrato_under_pattern_delay_plays_on_repeat_first_tick() -> Result<(), String> {
    let bytes = under_pattern_delay(0, protracker_cmd::VIBRATO, 0x48, false);
    let ours = pitch_by_tick(&engine_render_format_bytes(
        &bytes,
        ModuleFormat::Mod,
        COMPARE_RATE_F64,
    )?);
    let openmpt = pitch_by_tick(&engine_render_bytes_with(
        &bytes,
        PlayAs::Openmpt,
        COMPARE_RATE_F64,
    )?);
    let theirs = pitch_by_tick(&render_tracker(&bytes, COMPARE_RATE)?);
    assert!(
        cents_between(
            ours.get(12).copied().flatten(),
            ours.get(11).copied().flatten()
        )?
        .abs()
            < 1.0,
        "premise: the row's first tick plays the note's pitch"
    );
    for tick in [18_usize, 24] {
        assert!(
            cents_between(
                ours.get(tick).copied().flatten(),
                ours.get(11).copied().flatten()
            )?
            .abs()
                > 10.0,
            "the engine plays no vibrato on tick {tick}"
        );
        assert!(
            cents_between(
                theirs.get(tick).copied().flatten(),
                theirs.get(11).copied().flatten()
            )?
            .abs()
                < 1.0,
            "libopenmpt plays a vibrato on tick {tick}"
        );
        assert!(
            cents_between(
                openmpt.get(tick).copied().flatten(),
                openmpt.get(11).copied().flatten()
            )?
            .abs()
                < 1.0,
            "openmpt plays a vibrato on tick {tick}"
        );
    }
    Ok(())
}

#[test]
fn decision_outside_protracker_mode_note_without_sample_after_e5x() -> Result<(), String> {
    let tone = raw_sample_of(sine_bytes(32, 32), true, 0, 0, 32);
    let outside_mod_range: RawModCell = (63, 3, 1_712, 0, 0, 0);
    let make = |tuning: u8| {
        raw_song(
            vec![tone.clone()],
            &[
                (0, 0, PT_C2, 1, protracker_cmd::EXTENDED, tuning),
                (2, 0, 404, 0, 0, 0),
                outside_mod_range,
            ],
            4,
            0x7f,
        )
    };
    let tuned = make(0x57);
    let untuned = make(0x50);
    let tuned_pcm = engine_render_format_bytes(&tuned, ModuleFormat::Mod, COMPARE_RATE_F64)?;
    let untuned_pcm = engine_render_format_bytes(&untuned, ModuleFormat::Mod, COMPARE_RATE_F64)?;
    assert!(
        largest_difference(&tuned_pcm, &untuned_pcm) > 0.1,
        "premise: E57 tunes its own note"
    );
    let rows_slice = |pcm: &StereoPcm| StereoPcm {
        left: pcm
            .left
            .get((2 * ROW_FRAMES)..(4 * ROW_FRAMES))
            .map_or_else(Vec::new, <[f32]>::to_vec),
        right: pcm
            .right
            .get((2 * ROW_FRAMES)..(4 * ROW_FRAMES))
            .map_or_else(Vec::new, <[f32]>::to_vec),
    };
    assert_eq!(
        largest_difference(&rows_slice(&tuned_pcm), &rows_slice(&untuned_pcm)).to_bits(),
        0.0_f64.to_bits(),
        "the note without a sample number keeps E57's tuning"
    );

    let theirs = pitch_by_tick(&render_tracker(&tuned, COMPARE_RATE)?);
    let theirs_untuned = pitch_by_tick(&render_tracker(&untuned, COMPARE_RATE)?);
    assert!(
        cents_between(
            theirs.get(15).copied().flatten(),
            theirs_untuned.get(15).copied().flatten()
        )? > 80.0
    );
    let openmpt = pitch_by_tick(&engine_render_bytes_with(
        &tuned,
        PlayAs::Openmpt,
        COMPARE_RATE_F64,
    )?);
    let openmpt_untuned = pitch_by_tick(&engine_render_bytes_with(
        &untuned,
        PlayAs::Openmpt,
        COMPARE_RATE_F64,
    )?);
    assert!(
        cents_between(
            openmpt.get(15).copied().flatten(),
            openmpt_untuned.get(15).copied().flatten()
        )? > 80.0
    );
    Ok(())
}

#[test]
fn decision_outside_protracker_mode_slide_ends_at_model_bounds() -> Result<(), String> {
    let outside_mod_range: RawModCell = (63, 3, 1_712, 0, 0, 0);
    let bytes = raw_song(
        vec![raw_sample_of(sine_bytes(32, 32), true, 0, 0, 32)],
        &[
            (0, 0, 127, 1, protracker_cmd::PORTA_UP, 0x20),
            (1, 0, 0, 0, protracker_cmd::PORTA_UP, 0x20),
            (2, 0, 0, 0, protracker_cmd::PORTA_UP, 0x20),
            outside_mod_range,
        ],
        3,
        0x7f,
    );
    let top = |pitches: &[Option<f64>]| -> Result<f64, String> {
        pitches
            .get(16)
            .copied()
            .flatten()
            .ok_or_else(|| String::from("tick 16 sounds no pitch"))
    };
    let ours_top = top(&pitch_by_tick(&engine_render_format_bytes(
        &bytes,
        ModuleFormat::Mod,
        COMPARE_RATE_F64,
    )?))?;
    let theirs_top = top(&pitch_by_tick(&render_tracker(&bytes, COMPARE_RATE)?))?;
    let openmpt_top = top(&pitch_by_tick(&engine_render_bytes_with(
        &bytes,
        PlayAs::Openmpt,
        COMPARE_RATE_F64,
    )?))?;
    assert!((ours_top - 8_867.0).abs() < 10.0, "ours_top={ours_top}");
    assert!(
        (theirs_top - 7_917.0).abs() < 10.0,
        "theirs_top={theirs_top}"
    );
    assert!(
        (openmpt_top - 7_917.0).abs() < 10.0,
        "openmpt_top={openmpt_top}"
    );
    Ok(())
}

#[test]
fn decision_openmpt_mode_scales_7bit_8xx_and_plays_e8x() -> Result<(), String> {
    let tone = raw_sample_of(sine_bytes(32, 32), true, 0, 0, 32);
    let bytes = raw_song(
        vec![tone],
        &[
            (0, 0, PT_C2, 1, protracker_cmd::SET_PAN, 0x80),
            (2, 0, 0, 0, protracker_cmd::SET_PAN, 0x00),
            (4, 0, 0, 0, protracker_cmd::EXTENDED, 0x8f),
        ],
        6,
        0x7f,
    );
    assert!(
        parts_by_envelope(&compare_bytes_with_libopenmpt(&bytes, ModuleFormat::Mod)?),
        "premise: Tracker mode parts from libopenmpt on 7-bit 8xx + E8x"
    );
    let openmpt = parse_module_with(&bytes, PlayAs::Openmpt).map_err(|err| format!("{err:?}"))?;
    assert!(openmpt.warnings().is_empty());
    assert_eq!(
        openmpt.module().rules().extended_pan,
        ExtendedPanRule::S3m15
    );
    assert!(!parts_by_envelope(&compare_with_libopenmpt(
        &bytes,
        openmpt.module()
    )?));
    Ok(())
}

fn check_mod_filter_family(bytes: &[u8], spans: &[(&str, usize)]) -> Result<(), String> {
    let renderer = LibopenmptModFilterRenderer::build()?;
    let engine_off = engine_left_with_mod_filter(bytes, ModFilter::Off)?;
    let openmpt_off = renderer
        .render(bytes, LibopenmptModFilter::Unfiltered, COMPARE_RATE)?
        .left;
    let mut found: Vec<String> = Vec::new();
    for model in MOD_FILTERS {
        let beside = match model {
            ModFilter::Off => continue,
            ModFilter::A500 => LibopenmptModFilter::A500,
            ModFilter::A1200 => LibopenmptModFilter::A1200,
        };
        let engine_on = engine_left_with_mod_filter(bytes, model)?;
        let openmpt_on = renderer.render(bytes, beside, COMPARE_RATE)?.left;
        for &(span_name, row) in spans {
            let from = row * ROW_FRAMES;
            let engine_filtered = band_levels(&engine_on, from);
            let engine_open = band_levels(&engine_off, from);
            let openmpt_filtered = band_levels(&openmpt_on, from);
            let openmpt_open = band_levels(&openmpt_off, from);
            let openmpt_at_8k = openmpt_filtered.get(7).copied().unwrap_or(0.0)
                - openmpt_open.get(7).copied().unwrap_or(0.0);
            if matches!(model, ModFilter::A500) {
                assert!(
                    openmpt_at_8k < -5.0,
                    "{span_name}: libopenmpt's A500 changes 8 kHz by {openmpt_at_8k:.2} dB"
                );
            }
            for (band, &center) in FILTER_BANDS.iter().enumerate() {
                let ours = engine_filtered.get(band).copied().unwrap_or(0.0)
                    - engine_open.get(band).copied().unwrap_or(0.0);
                let theirs = openmpt_filtered.get(band).copied().unwrap_or(0.0)
                    - openmpt_open.get(band).copied().unwrap_or(0.0);
                let tol = FILTER_TOLERANCE_DB.get(band).copied().unwrap_or(0.0);
                let diff = (ours - theirs).abs();
                if diff.is_nan() || diff > tol {
                    found.push(format!(
                        "{}, {span_name}, {center} Hz: {ours:.2} dB against libopenmpt's {theirs:.2} dB",
                        model.name()
                    ));
                }
            }
        }
    }
    assert_eq!(found, Vec::<String>::new());
    Ok(())
}

#[test]
fn mod_filter_noise_at_b3_with_e00_and_e01() -> Result<(), String> {
    let bytes = noise_mod(113, &[(24, 0x00), (48, 0x01)]);
    check_mod_filter_family(
        &bytes,
        &[
            ("the LED filter off", 4),
            ("the LED filter on after E00", 26),
            ("the LED filter off again after E01", 50),
        ],
    )
}

#[test]
fn mod_filter_noise_at_d3_with_no_e0x() -> Result<(), String> {
    let bytes = noise_mod(190, &[]);
    check_mod_filter_family(
        &bytes,
        &[("the LED filter off", 4), ("the LED filter still off", 40)],
    )
}
