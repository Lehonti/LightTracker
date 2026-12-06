use std::fs;
use std::io::Write;
use std::num::{NonZeroU8, NonZeroU32};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use lighttracker_engine::{
    Amplification, CELL_BYTES, ChannelCount, ChannelPan, Engine, EngineView, Envelope,
    EnvelopePoint, EnvelopeValue, GlobalVolume, Instrument, InstrumentParts, KEYMAP_NOTES,
    LoopSpan, MiddleCRate, Module, ModuleFormat, ModuleParts, NonEmptyVec, Pattern, PatternRows,
    PlaybackMode, PlaybackRules, RenderError, Sample, SampleLoop, SampleParts, SampleVolume,
    SeekError, Song, StereoSeparationError, Tempo, Tuning, VibratoType, clamp_seek_target,
};

const MIN_TOTAL_INPUTS: usize = 20_000;
const TARGET_RENDERED_PER_FORMAT: usize = 1_010;
const MIN_RENDERED_PER_FORMAT: usize = 1_000;
const MIN_LONGEST_ROW_FRAMES: u64 = 2_200_000_000;
const RENDER_BLOCK_FRAMES: usize = 4_096;
const LONG_ROW_BLOCK_FRAMES: usize = 65_536;
const EXTENDED_ST3_EFFECT: u8 = 48;

const SAMPLE_RATES: [f64; 8] = [
    8_000.0, 8_000.0, 11_025.0, 16_000.0, 22_050.0, 44_100.0, 48_000.0, 8_000.0,
];

#[derive(Debug)]
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        let Ok(bound_u64) = u64::try_from(bound) else {
            return 0;
        };
        usize::try_from(self.next_u64() % bound_u64).unwrap_or(0)
    }

    fn next_u8(&mut self) -> u8 {
        u8::try_from(self.next_u64() & 0xff).unwrap_or(0)
    }
}

#[derive(Debug, Default)]
struct FormatCounts {
    xm: usize,
    s3m: usize,
    mtm: usize,
    stm: usize,
    ult: usize,
    far: usize,
    mod_: usize,
    six69: usize,
    it: usize,
}

impl FormatCounts {
    fn inc(&mut self, format: ModuleFormat) {
        match format {
            ModuleFormat::Xm => self.xm += 1,
            ModuleFormat::S3m => self.s3m += 1,
            ModuleFormat::Mtm => self.mtm += 1,
            ModuleFormat::Stm => self.stm += 1,
            ModuleFormat::Ult => self.ult += 1,
            ModuleFormat::Far => self.far += 1,
            ModuleFormat::Mod => self.mod_ += 1,
            ModuleFormat::Six69 => self.six69 += 1,
            ModuleFormat::It => self.it += 1,
        }
    }

    fn get(&self, format: ModuleFormat) -> usize {
        match format {
            ModuleFormat::Xm => self.xm,
            ModuleFormat::S3m => self.s3m,
            ModuleFormat::Mtm => self.mtm,
            ModuleFormat::Stm => self.stm,
            ModuleFormat::Ult => self.ult,
            ModuleFormat::Far => self.far,
            ModuleFormat::Mod => self.mod_,
            ModuleFormat::Six69 => self.six69,
            ModuleFormat::It => self.it,
        }
    }

    const fn all_meet_min(&self, min_count: usize) -> bool {
        self.xm >= min_count
            && self.s3m >= min_count
            && self.mtm >= min_count
            && self.stm >= min_count
            && self.ult >= min_count
            && self.far >= min_count
            && self.it >= min_count
            && self.mod_ >= min_count
            && self.six69 >= min_count
    }
}

#[expect(
    clippy::as_conversions,
    reason = "u64 frame counts up to 2^53 convert losslessly to IEEE-754 f64"
)]
const fn u64_to_f64(v: u64) -> f64 {
    v as f64
}

#[expect(
    clippy::as_conversions,
    reason = "small positive sample rate product fits cleanly in usize"
)]
fn two_seconds_frames(rate: f64) -> usize {
    let f = (rate * 2.0).clamp(0.0, 500_000.0);
    f as usize
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load_corpus_by_format(dir: &Path) -> Result<[Vec<Vec<u8>>; 9], String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    let mut names = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("dir entry error: {e}"))?;
        if entry
            .file_type()
            .map_err(|e| format!("file_type error: {e}"))?
            .is_file()
        {
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| String::from("non-UTF-8 corpus filename"))?;
            names.push(name);
        }
    }
    names.sort_unstable();
    let mut buckets: [Vec<Vec<u8>>; 9] = Default::default();
    for name in names {
        let bytes = fs::read(dir.join(&name)).map_err(|e| format!("read {name}: {e}"))?;
        let song = Song::open(&bytes).map_err(|e| format!("corpus {name}: {e}"))?;
        let idx = format_index(song.module().format());
        if let Some(bucket) = buckets.get_mut(idx) {
            bucket.push(bytes);
        }
    }
    Ok(buckets)
}

fn format_index(format: ModuleFormat) -> usize {
    match format {
        ModuleFormat::Xm => 0,
        ModuleFormat::S3m => 1,
        ModuleFormat::Mtm => 2,
        ModuleFormat::Stm => 3,
        ModuleFormat::Ult => 4,
        ModuleFormat::Far => 5,
        ModuleFormat::It => 6,
        ModuleFormat::Mod => 7,
        ModuleFormat::Six69 => 8,
    }
}

const ALL_FORMATS: [ModuleFormat; 9] = [
    ModuleFormat::Xm,
    ModuleFormat::S3m,
    ModuleFormat::Mtm,
    ModuleFormat::Stm,
    ModuleFormat::Ult,
    ModuleFormat::Far,
    ModuleFormat::It,
    ModuleFormat::Mod,
    ModuleFormat::Six69,
];

fn mutate_bytes(
    rng: &mut SplitMix64,
    src: &[u8],
    peer: Option<&[u8]>,
    kind: usize,
    out: &mut Vec<u8>,
) {
    out.clear();
    out.extend_from_slice(src);
    let len = out.len();
    if len == 0 {
        return;
    }
    match kind % 5 {
        0 => {
            // Biased past signature header so most mutations still open.
            let start = if len > 64 { 32 } else { 0 };
            let pos = start + rng.next_usize(len.saturating_sub(start));
            if let Some(b) = out.get_mut(pos) {
                *b ^= 1_u8 << (rng.next_u8() & 7);
            }
        }
        1 => {
            let flips = 1 + rng.next_usize(3);
            for _ in 0..flips {
                let pos = rng.next_usize(len);
                if let Some(b) = out.get_mut(pos) {
                    *b = rng.next_u8();
                }
            }
        }
        2 => {
            let keep = (len / 2).saturating_add(rng.next_usize(len.saturating_sub(len / 2) + 1));
            out.truncate(keep.max(1));
        }
        3 => {
            if let Some(other) = peer
                && other.len() > 16
                && len > 16
            {
                let cut_a = 16 + rng.next_usize(len.saturating_sub(16));
                let cut_b = rng.next_usize(other.len());
                out.truncate(cut_a);
                if let Some(tail) = other.get(cut_b..) {
                    out.extend_from_slice(tail);
                }
            } else {
                let pos = rng.next_usize(len);
                if let Some(b) = out.get_mut(pos) {
                    *b = b.wrapping_add(1);
                }
            }
        }
        _ => {
            let half = len / 2;
            let pos = half + rng.next_usize(len.saturating_sub(half));
            if let Some(b) = out.get_mut(pos) {
                *b = rng.next_u8();
            }
        }
    }
}

fn fill_header_seeded_random(rng: &mut SplitMix64, fmt_idx: usize, out: &mut Vec<u8>) {
    let target_len = match fmt_idx {
        7 => 1_100 + rng.next_usize(2_048),
        _ => 16 + rng.next_usize(4_096),
    };
    out.clear();
    out.resize(target_len, 0);
    for b in out.iter_mut() {
        *b = rng.next_u8();
    }
    match fmt_idx {
        0 => copy_at(out, 0, b"Extended Module: "),
        1 => copy_at(out, 44, b"SCRM"),
        2 => copy_at(out, 0, b"MTM"),
        3 => copy_at(out, 20, b"!Scream!"),
        4 => copy_at(out, 0, b"MAS_UTrack_V004"),
        5 => copy_at(out, 0, b"FAR\xfe"),
        6 => copy_at(out, 0, b"IMPM"),
        7 => copy_at(out, 1080, b"M.K."),
        _ => copy_at(out, 0, b"if"),
    }
}

fn copy_at(buf: &mut [u8], offset: usize, src: &[u8]) {
    let Some(end) = offset.checked_add(src.len()) else {
        return;
    };
    if let Some(dst) = buf.get_mut(offset..end) {
        dst.copy_from_slice(src);
    }
}

fn exercise_opened_song(
    song: &Song,
    rate: f64,
    rng: &mut SplitMix64,
    left: &mut [f32],
    right: &mut [f32],
) -> Result<(), String> {
    let pass = song.measure_pass(rate);
    let mut engine = song.engine(rate, PlaybackMode::Pass, Some(&pass));
    let mut view = EngineView::empty(song.module().channels());

    let mut remaining = two_seconds_frames(rate);
    while remaining > 0 {
        let chunk = remaining.min(RENDER_BLOCK_FRAMES);
        engine
            .render(left, right, chunk, 0)
            .map_err(|e| format!("render failed: {e}"))?;
        remaining -= chunk;
    }

    let max_order = song.module().orders().len().saturating_sub(1);
    let ord = if max_order == 0 {
        0
    } else {
        rng.next_usize(max_order + 1)
    };
    let row = rng.next_usize(64);
    engine.seek(ord, row);
    engine.view_into(&mut view);

    let mid = u64_to_f64(pass.frames() / 2);
    engine.seek_frame(mid);
    engine
        .render(left, right, 128, 0)
        .map_err(|e| format!("post-mid-seek render failed: {e}"))?;

    let past_end = u64_to_f64(pass.frames().saturating_add(48_000));
    engine.seek_frame(past_end);
    engine
        .render(left, right, 128, 0)
        .map_err(|e| format!("post-end-seek render failed: {e}"))?;
    engine.view_into(&mut view);
    Ok(())
}

fn check_external_model_refusals() -> Result<usize, String> {
    let mut refusals = 0_usize;

    let valid_vol = SampleVolume::new(64.0).map_err(|e| format!("valid vol: {e}"))?;
    let valid_rate = MiddleCRate::new(8_363.0).map_err(|e| format!("valid rate: {e}"))?;
    let valid_sample = Sample::new(SampleParts {
        name: Box::from("ok"),
        data: vec![0.0_f32; 8].into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: SampleLoop::None,
        volume: valid_vol,
        panning: None,
        tuning: Tuning::MiddleC { rate: valid_rate },
    })
    .map_err(|e| format!("valid sample: {e}"))?;

    if Sample::new(SampleParts {
        name: Box::from("nan"),
        data: vec![f32::NAN].into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: SampleLoop::None,
        volume: valid_vol,
        panning: None,
        tuning: Tuning::MiddleC { rate: valid_rate },
    })
    .is_err()
    {
        refusals += 1;
    }

    if Sample::new(SampleParts {
        name: Box::from("inf"),
        data: vec![f32::INFINITY].into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: SampleLoop::None,
        volume: valid_vol,
        panning: None,
        tuning: Tuning::MiddleC { rate: valid_rate },
    })
    .is_err()
    {
        refusals += 1;
    }

    if Sample::new(SampleParts {
        name: Box::from("out_of_scale"),
        data: vec![1.5_f32].into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: SampleLoop::None,
        volume: valid_vol,
        panning: None,
        tuning: Tuning::MiddleC { rate: valid_rate },
    })
    .is_err()
    {
        refusals += 1;
    }

    if Sample::new(SampleParts {
        name: Box::from("stereo_mismatch"),
        data: vec![0.0_f32; 4].into_boxed_slice(),
        right_data: Some(vec![0.0_f32; 2].into_boxed_slice()),
        opl: None,
        loop_: SampleLoop::None,
        volume: valid_vol,
        panning: None,
        tuning: Tuning::MiddleC { rate: valid_rate },
    })
    .is_err()
    {
        refusals += 1;
    }

    if LoopSpan::new(u32::MAX, NonZeroU32::MIN).is_err() {
        refusals += 1;
    }
    if MiddleCRate::new(0.0).is_err() {
        refusals += 1;
    }
    if MiddleCRate::new(f64::NAN).is_err() {
        refusals += 1;
    }
    if SampleVolume::new(65.0).is_err() {
        refusals += 1;
    }
    if SampleVolume::new(f64::NAN).is_err() {
        refusals += 1;
    }
    if EnvelopeValue::new(65).is_err() {
        refusals += 1;
    }
    let pt = EnvelopePoint {
        tick: 0,
        value: EnvelopeValue::new(64).map_err(|e| format!("env val: {e}"))?,
    };
    if Envelope::new(
        NonEmptyVec::from_head_and_tail(pt, Vec::new()),
        Some(1),
        None,
    )
    .is_err()
    {
        refusals += 1;
    }
    if Envelope::new(
        NonEmptyVec::from_head_and_tail(pt, Vec::new()),
        None,
        Some((1, 0)),
    )
    .is_err()
    {
        refusals += 1;
    }
    if Instrument::new(InstrumentParts {
        name: Box::from("bad_keymap"),
        samples: vec![valid_sample.clone()].into_boxed_slice(),
        keymap: [1_u8; KEYMAP_NOTES],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    })
    .is_err()
    {
        refusals += 1;
    }

    if ChannelCount::new(0).is_err() {
        refusals += 1;
    }
    if ChannelCount::new(65).is_err() {
        refusals += 1;
    }
    if PatternRows::new(0).is_err() {
        refusals += 1;
    }
    if PatternRows::new(1_024).is_err() {
        refusals += 1;
    }
    let ch1 = ChannelCount::new(1).map_err(|e| format!("ch1: {e}"))?;
    let ch2 = ChannelCount::new(2).map_err(|e| format!("ch2: {e}"))?;
    let rows2 = PatternRows::new(2).map_err(|e| format!("rows2: {e}"))?;
    if Pattern::new(rows2, ch1, vec![0_u8; 3].into_boxed_slice()).is_err() {
        refusals += 1;
    }
    if ChannelPan::new(-1.0).is_err() {
        refusals += 1;
    }
    if Tempo::new(0.0).is_err() {
        refusals += 1;
    }
    if Tempo::new(f64::NAN).is_err() {
        refusals += 1;
    }
    if GlobalVolume::new(65).is_err() {
        refusals += 1;
    }
    if Amplification::new(0.0).is_err() {
        refusals += 1;
    }

    let pat1 = Pattern::new(rows2, ch1, vec![0_u8; 2 * CELL_BYTES].into_boxed_slice())
        .map_err(|e| format!("pat1: {e}"))?;
    let pat2 = Pattern::new(rows2, ch2, vec![0_u8; 4 * CELL_BYTES].into_boxed_slice())
        .map_err(|e| format!("pat2: {e}"))?;
    let tempo_ok = Tempo::new(125.0).map_err(|e| format!("tempo: {e}"))?;
    let gv_ok = GlobalVolume::new(64).map_err(|e| format!("gv: {e}"))?;
    let amp_ok = Amplification::new(1.0).map_err(|e| format!("amp: {e}"))?;
    let speed_ok = NonZeroU8::new(6).ok_or_else(|| String::from("speed"))?;
    let orders_ok = NonEmptyVec::try_from_vec(vec![0_u8]).map_err(|e| format!("orders: {e}"))?;

    if Module::new(ModuleParts {
        format: ModuleFormat::Xm,
        rules: PlaybackRules::SCREAM_TRACKER_2,
        title: Box::from("bad_pat_ch"),
        tracker: Box::from(""),
        channels: ch1,
        channel_pans: None,
        orders: orders_ok.clone(),
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: vec![pat2].into_boxed_slice(),
        instruments: Box::new([]),
        default_speed: speed_ok,
        default_tempo: tempo_ok,
        global_volume: gv_ok,
        amplification: amp_ok,
    })
    .is_err()
    {
        refusals += 1;
    }

    let valid_mod = Module::new(ModuleParts {
        format: ModuleFormat::Xm,
        rules: PlaybackRules::SCREAM_TRACKER_2,
        title: Box::from("ok"),
        tracker: Box::from(""),
        channels: ch1,
        channel_pans: None,
        orders: orders_ok,
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: vec![pat1].into_boxed_slice(),
        instruments: Box::new([]),
        default_speed: speed_ok,
        default_tempo: tempo_ok,
        global_volume: gv_ok,
        amplification: amp_ok,
    })
    .map_err(|e| format!("valid_mod: {e}"))?;

    if matches!(
        clamp_seek_target(&valid_mod, f64::NAN, 0.0),
        Err(SeekError::NaNCoordinate)
    ) {
        refusals += 1;
    }
    let mut eng = Engine::new(Arc::new(valid_mod), 48_000.0, PlaybackMode::Pass, None);
    if matches!(
        eng.set_stereo_separation(f64::NAN),
        Err(StereoSeparationError::NotANumber)
    ) {
        refusals += 1;
    }
    let mut small = [0.0_f32; 4];
    let mut small_r = [0.0_f32; 4];
    if matches!(
        eng.render(&mut small, &mut small_r, 8, 0),
        Err(RenderError::StereoSliceOutOfBounds { .. })
    ) {
        refusals += 1;
    }
    if matches!(
        eng.render_mono(&mut small, 8, 0),
        Err(RenderError::MonoSliceOutOfBounds { .. })
    ) {
        refusals += 1;
    }

    const EXPECTED_EXTERNAL_REFUSALS: usize = 28;
    if refusals != EXPECTED_EXTERNAL_REFUSALS {
        return Err(format!(
            "expected {EXPECTED_EXTERNAL_REFUSALS} external refusals, got {refusals}"
        ));
    }
    Ok(refusals)
}

fn run_longest_row_192khz() -> Result<u64, String> {
    let ch2 = ChannelCount::new(2).map_err(|e| format!("ch2: {e}"))?;
    let rows2 = PatternRows::new(2).map_err(|e| format!("rows2: {e}"))?;
    let mut cells = vec![0_u8; 2 * 2 * CELL_BYTES];
    // S6F (tickDelay = 15)
    copy_at(&mut cells, 0, &[0, 0, 0, EXTENDED_ST3_EFFECT, 0x6f]);
    // SEF (patternDelay = 15)
    copy_at(
        &mut cells,
        CELL_BYTES,
        &[0, 0, 0, EXTENDED_ST3_EFFECT, 0xef],
    );
    // C-4 inst 1
    copy_at(&mut cells, 2 * CELL_BYTES, &[49, 1, 0, 0, 0]);
    let pattern = Pattern::new(rows2, ch2, cells.into_boxed_slice())
        .map_err(|e| format!("longest row pattern: {e}"))?;

    let mut wave = vec![0.0_f32; 64];
    for (i, slot) in wave.iter_mut().enumerate() {
        *slot = if i < 32 { 0.5_f32 } else { -0.5_f32 };
    }
    let sample = Sample::new(SampleParts {
        name: Box::from("tone"),
        data: wave.into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_: SampleLoop::forward(0, NonZeroU32::new(64).ok_or_else(|| String::from("nz64"))?)
            .map_err(|e| format!("loop: {e}"))?,
        volume: SampleVolume::new(64.0).map_err(|e| format!("vol: {e}"))?,
        panning: None,
        tuning: Tuning::MiddleC {
            rate: MiddleCRate::new(8_363.0).map_err(|e| format!("rate: {e}"))?,
        },
    })
    .map_err(|e| format!("sample: {e}"))?;
    let inst = Instrument::new(InstrumentParts {
        name: Box::from("tone"),
        samples: vec![sample].into_boxed_slice(),
        keymap: [0_u8; KEYMAP_NOTES],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    })
    .map_err(|e| format!("inst: {e}"))?;

    let module = Module::new(ModuleParts {
        format: ModuleFormat::Stm,
        rules: PlaybackRules::SCREAM_TRACKER_2,
        title: Box::from("longest-row-192khz"),
        tracker: Box::from(""),
        channels: ch2,
        channel_pans: None,
        orders: NonEmptyVec::try_from_vec(vec![0_u8]).map_err(|e| format!("orders: {e}"))?,
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: vec![pattern].into_boxed_slice(),
        instruments: vec![inst].into_boxed_slice(),
        default_speed: NonZeroU8::new(255).ok_or_else(|| String::from("speed 255"))?,
        default_tempo: Tempo::new(0.9144).map_err(|e| format!("tempo 0.9144: {e}"))?,
        global_volume: GlobalVolume::new(64).map_err(|e| format!("gv: {e}"))?,
        amplification: Amplification::new(1.0).map_err(|e| format!("amp: {e}"))?,
    })
    .map_err(|e| format!("module: {e}"))?;

    let mut engine = Engine::new(Arc::new(module), 192_000.0, PlaybackMode::Loop, None);
    let mut view = EngineView::empty(ch2);
    let mut left = vec![0.0_f32; LONG_ROW_BLOCK_FRAMES];
    let mut right = vec![0.0_f32; LONG_ROW_BLOCK_FRAMES];
    let mut rendered_frames = 0_u64;

    loop {
        engine
            .render(&mut left, &mut right, LONG_ROW_BLOCK_FRAMES, 0)
            .map_err(|e| format!("192kHz render failed: {e}"))?;
        rendered_frames = rendered_frames.saturating_add(
            u64::try_from(LONG_ROW_BLOCK_FRAMES).map_err(|_| String::from("u64 overflow"))?,
        );
        engine.view_into(&mut view);
        if view.row >= 1 || view.ended {
            break;
        }
        if rendered_frames > 3_000_000_000 {
            return Err(String::from(
                "192kHz longest row exceeded 3e9 frames safety cap",
            ));
        }
    }

    engine
        .render(&mut left, &mut right, LONG_ROW_BLOCK_FRAMES, 0)
        .map_err(|e| format!("192kHz row-1 render failed: {e}"))?;
    let mut after_view = EngineView::empty(ch2);
    engine.view_into(&mut after_view);
    let audible = left.iter().any(|&s| s.abs() > 1e-4) || right.iter().any(|&s| s.abs() > 1e-4);
    if !audible {
        return Err(format!(
            "192kHz row-1 note was silent (rendered_frames={rendered_frames}, row={}, ended={}, ch0={:?})",
            after_view.row,
            after_view.ended,
            after_view.channels().first(),
        ));
    }

    Ok(rendered_frames)
}

fn run_suite() -> Result<(usize, FormatCounts, u64, usize), String> {
    let buckets = load_corpus_by_format(&repo_root().join("target/corpus"))?;
    for (idx, bucket) in buckets.iter().enumerate() {
        if bucket.is_empty() {
            return Err(format!("empty corpus bucket for format index {idx}"));
        }
    }

    let mut rng = SplitMix64::new(0x2026_0307_9e37_79b9);
    let mut counts = FormatCounts::default();
    let mut total_inputs = 0_usize;
    let mut scratch_input = Vec::with_capacity(65_536);
    let mut left = vec![0.0_f32; RENDER_BLOCK_FRAMES];
    let mut right = vec![0.0_f32; RENDER_BLOCK_FRAMES];

    for (fmt_idx, fmt) in ALL_FORMATS.iter().copied().enumerate() {
        let Some(bucket) = buckets.get(fmt_idx) else {
            return Err(format!("missing bucket {fmt_idx}"));
        };
        let mut attempts = 0_usize;
        while counts.get(fmt) < TARGET_RENDERED_PER_FORMAT && attempts < 4_000 {
            let pick_a = rng.next_usize(bucket.len());
            let pick_b = rng.next_usize(bucket.len());
            let Some(src) = bucket.get(pick_a) else {
                break;
            };
            let peer = bucket.get(pick_b).map(Vec::as_slice);
            mutate_bytes(&mut rng, src, peer, attempts, &mut scratch_input);
            total_inputs += 1;
            attempts += 1;
            if let Ok(song) = Song::open(&scratch_input) {
                let rate = SAMPLE_RATES
                    .get(total_inputs % SAMPLE_RATES.len())
                    .copied()
                    .unwrap_or(48_000.0);
                exercise_opened_song(&song, rate, &mut rng, &mut left, &mut right)?;
                counts.inc(song.module().format());
            }
        }
        if counts.get(fmt) < MIN_RENDERED_PER_FORMAT {
            return Err(format!(
                "format {fmt:?} only rendered {} inputs (need >= {MIN_RENDERED_PER_FORMAT})",
                counts.get(fmt)
            ));
        }
    }

    let target_random = MIN_TOTAL_INPUTS.saturating_sub(total_inputs).max(11_000);
    let pure_random_count = target_random / 2;
    let seeded_random_count = target_random - pure_random_count;

    for _ in 0..pure_random_count {
        let len = rng.next_usize(4_096);
        scratch_input.clear();
        scratch_input.resize(len, 0);
        for b in &mut scratch_input {
            *b = rng.next_u8();
        }
        total_inputs += 1;
        if let Ok(song) = Song::open(&scratch_input) {
            let rate = SAMPLE_RATES
                .get(total_inputs % SAMPLE_RATES.len())
                .copied()
                .unwrap_or(48_000.0);
            exercise_opened_song(&song, rate, &mut rng, &mut left, &mut right)?;
            counts.inc(song.module().format());
        }
    }

    for i in 0..seeded_random_count {
        fill_header_seeded_random(&mut rng, i % ALL_FORMATS.len(), &mut scratch_input);
        total_inputs += 1;
        if let Ok(song) = Song::open(&scratch_input) {
            let rate = SAMPLE_RATES
                .get(total_inputs % SAMPLE_RATES.len())
                .copied()
                .unwrap_or(48_000.0);
            exercise_opened_song(&song, rate, &mut rng, &mut left, &mut right)?;
            counts.inc(song.module().format());
        }
    }

    let external_refusals = check_external_model_refusals()?;
    let longest_row_frames = run_longest_row_192khz()?;

    Ok((total_inputs, counts, longest_row_frames, external_refusals))
}

fn main() -> ExitCode {
    let mut out = std::io::stdout().lock();
    match run_suite() {
        Ok((total, counts, longest_row_frames, external_refusals)) => {
            let _ = writeln!(
                out,
                "PANIC_TOTALITY panics=0 total={total} xm={} s3m={} mtm={} stm={} ult={} far={} it={} mod={} 669={} longest_row_frames={longest_row_frames} external_refusals={external_refusals}",
                counts.xm,
                counts.s3m,
                counts.mtm,
                counts.stm,
                counts.ult,
                counts.far,
                counts.it,
                counts.mod_,
                counts.six69,
            );
            if total >= MIN_TOTAL_INPUTS
                && counts.all_meet_min(MIN_RENDERED_PER_FORMAT)
                && longest_row_frames >= MIN_LONGEST_ROW_FRAMES
                && external_refusals > 0
            {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            let _ = writeln!(out, "PANIC_TOTALITY_ERROR {err}");
            ExitCode::FAILURE
        }
    }
}
