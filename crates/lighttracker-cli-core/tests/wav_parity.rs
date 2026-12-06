use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lighttracker_engine::{PlaybackMode, Song};
use lighttracker_wav::{
    DITHER_SEED, EXPORT_BLOCK_FRAMES, QuantizeError, SeedError, Uint32Source, WavError,
    WavStreamWriter, Xorshift32, quantize, round_half_up,
};
use sha2::{Digest, Sha256};

const SAMPLE_GEN_SEED: u32 = 0x1357_9bdf;
const EDGE_CASE_F32_BITS: [u32; 22] = [
    0.0_f32.to_bits(),
    (-0.0_f32).to_bits(),
    1.0_f32.to_bits(),
    (-1.0_f32).to_bits(),
    1.5_f32.to_bits(),
    (-1.5_f32).to_bits(),
    2.0_f32.to_bits(),
    (-2.0_f32).to_bits(),
    0.5_f32.to_bits(),
    (-0.5_f32).to_bits(),
    (1.0_f32 / 32_768.0).to_bits(),
    (-1.0_f32 / 32_768.0).to_bits(),
    (0.5_f32 / 32_768.0).to_bits(),
    (-0.5_f32 / 32_768.0).to_bits(),
    (32_767.0_f32 / 32_768.0).to_bits(),
    (-32_767.0_f32 / 32_768.0).to_bits(),
    1e-7_f32.to_bits(),
    (-1e-7_f32).to_bits(),
    1e-30_f32.to_bits(),
    (-1e-30_f32).to_bits(),
    1_u32,           // smallest positive subnormal
    0x8000_0001_u32, // smallest negative subnormal
];

fn exact_half_cases() -> Vec<(u32, u32, u32, bool)> {
    const D_POS_HALF: (u32, u32) = (0xC000_0000, 0xC000_0000); // dither = +0.5
    const D_NEG_HALF: (u32, u32) = (0x4000_0000, 0x4000_0000); // dither = -0.5
    const D_ZERO: (u32, u32) = (0x8000_0000, 0x8000_0000); // dither = 0.0
    const D_POS_QTR: (u32, u32) = (0xA000_0000, 0xA000_0000); // dither = +0.25

    let scale = |m: i32| -> u32 {
        let s = f64::from(m) / 32_768.0;
        f64_to_exact_f32(s).to_bits()
    };

    vec![
        (scale(1), D_NEG_HALF.0, D_NEG_HALF.1, true),
        (scale(1), D_POS_HALF.0, D_POS_HALF.1, true),
        (scale(2), D_POS_HALF.0, D_POS_HALF.1, true),
        (scale(3), D_POS_HALF.0, D_POS_HALF.1, true),
        (scale(100), D_POS_HALF.0, D_POS_HALF.1, true),
        (scale(101), D_NEG_HALF.0, D_NEG_HALF.1, true),
        (scale(1_023), D_POS_HALF.0, D_POS_HALF.1, true),
        (scale(1_024), D_POS_HALF.0, D_POS_HALF.1, true),
        (scale(16_384), D_POS_HALF.0, D_POS_HALF.1, true),
        (scale(16_385), D_NEG_HALF.0, D_NEG_HALF.1, true),
        (scale(32_765), D_POS_HALF.0, D_POS_HALF.1, true),
        (scale(32_766), D_POS_HALF.0, D_POS_HALF.1, true),
        (scale(32_767), D_NEG_HALF.0, D_NEG_HALF.1, true),
        (scale(32_767), D_POS_HALF.0, D_POS_HALF.1, true),
        ((0.5_f32 / 32_768.0).to_bits(), D_ZERO.0, D_ZERO.1, true),
        (
            (0.25_f32 / 32_768.0).to_bits(),
            D_POS_QTR.0,
            D_POS_QTR.1,
            true,
        ),
        (scale(-1), D_POS_HALF.0, D_POS_HALF.1, false),
        (scale(-1), D_NEG_HALF.0, D_NEG_HALF.1, false),
        (scale(-2), D_POS_HALF.0, D_POS_HALF.1, false),
        (scale(-2), D_NEG_HALF.0, D_NEG_HALF.1, false),
        (scale(-3), D_NEG_HALF.0, D_NEG_HALF.1, false),
        (scale(-4), D_POS_HALF.0, D_POS_HALF.1, false),
        (scale(-100), D_NEG_HALF.0, D_NEG_HALF.1, false),
        (scale(-101), D_POS_HALF.0, D_POS_HALF.1, false),
        (scale(-1_023), D_NEG_HALF.0, D_NEG_HALF.1, false),
        (scale(-1_024), D_NEG_HALF.0, D_NEG_HALF.1, false),
        (scale(-16_384), D_NEG_HALF.0, D_NEG_HALF.1, false),
        (scale(-16_385), D_POS_HALF.0, D_POS_HALF.1, false),
        (scale(-32_766), D_NEG_HALF.0, D_NEG_HALF.1, false),
        (scale(-32_767), D_NEG_HALF.0, D_NEG_HALF.1, false),
        (scale(-32_768), D_POS_HALF.0, D_POS_HALF.1, false),
        (scale(-32_768), D_NEG_HALF.0, D_NEG_HALF.1, false),
    ]
}

#[expect(
    clippy::as_conversions,
    reason = "24-bit signed dyadic integer divided by power of two converts losslessly to IEEE-754 f32"
)]
const fn f64_to_exact_f32(v: f64) -> f32 {
    v as f32
}

fn next_deterministic_sample(sample_rng: &mut Xorshift32) -> f32 {
    let raw = sample_rng.next_u32();
    let signed = i32::from_le_bytes(raw.to_le_bytes());
    let bits24 = signed >> 8;
    f64_to_exact_f32(f64::from(bits24) / 4_194_304.0)
}

#[derive(Debug)]
struct FixedPairSource {
    pair: [u32; 2],
    idx: usize,
}

impl Uint32Source for FixedPairSource {
    fn next_u32(&mut self) -> u32 {
        let out = self.pair.get(self.idx).copied().unwrap_or(0);
        self.idx = self.idx.saturating_add(1);
        out
    }
}

#[derive(Debug)]
struct CountingSource {
    draws: usize,
}

impl Uint32Source for CountingSource {
    fn next_u32(&mut self) -> u32 {
        self.draws = self.draws.saturating_add(1);
        0x8000_0000
    }
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3).saturating_mul(4));
    let mut idx = 0_usize;
    while idx < bytes.len() {
        let b0 = bytes.get(idx).copied().unwrap_or(0);
        let b1 = bytes.get(idx.saturating_add(1)).copied();
        let b2 = bytes.get(idx.saturating_add(2)).copied();
        let n =
            (u32::from(b0) << 16) | (u32::from(b1.unwrap_or(0)) << 8) | u32::from(b2.unwrap_or(0));
        let c0 = usize::try_from((n >> 18) & 0x3f).unwrap_or(0);
        let c1 = usize::try_from((n >> 12) & 0x3f).unwrap_or(0);
        let c2 = usize::try_from((n >> 6) & 0x3f).unwrap_or(0);
        let c3 = usize::try_from(n & 0x3f).unwrap_or(0);
        if let Some(&ch) = TABLE.get(c0) {
            out.push(char::from(ch));
        }
        if let Some(&ch) = TABLE.get(c1) {
            out.push(char::from(ch));
        }
        if b1.is_some() {
            if let Some(&ch) = TABLE.get(c2) {
                out.push(char::from(ch));
            }
        } else {
            out.push('=');
        }
        if b2.is_some() {
            if let Some(&ch) = TABLE.get(c3) {
                out.push(char::from(ch));
            }
        } else {
            out.push('=');
        }
        idx = idx.saturating_add(3);
    }
    out
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().fold(String::new(), |mut acc, b| {
        use core::fmt::Write as _;
        let _ = write!(acc, "{b:02x}");
        acc
    })
}

fn run_quantizer_check(random_samples: usize, seed: u32, emit_b64: bool) -> Result<(), String> {
    if round_half_up(0.499_999_999_999_999_94_f64).to_bits() != 0.0_f64.to_bits() {
        return Err(String::from(
            "round_half_up miscomputed 0.49999999999999994",
        ));
    }
    let mut boundary_src = FixedPairSource {
        pair: [0xC000_0000, 0xC000_0000],
        idx: 0,
    };
    let neg_2_pow_neg_68 = f32::from_bits(0x9d80_0000);
    if quantize(neg_2_pow_neg_68, &mut boundary_src).map_err(|e| e.to_string())? != 0 {
        return Err(String::from(
            "quantize(-2^-68, +0.5 dither) must produce 0, not 1",
        ));
    }

    let mut sample_rng = Xorshift32::new(SAMPLE_GEN_SEED).map_err(|e| e.to_string())?;
    let mut dither_rng = Xorshift32::new(seed).map_err(|e| e.to_string())?;
    let mut random_bytes = Vec::with_capacity(random_samples.saturating_mul(2));
    for _ in 0..random_samples {
        let s = next_deterministic_sample(&mut sample_rng);
        let q = quantize(s, &mut dither_rng).map_err(|e| e.to_string())?;
        random_bytes.extend_from_slice(&q.to_le_bytes());
    }

    let mut edge_rng = Xorshift32::new(seed).map_err(|e| e.to_string())?;
    let mut edge_outputs = Vec::with_capacity(EDGE_CASE_F32_BITS.len());
    for &bits in &EDGE_CASE_F32_BITS {
        let q = quantize(f32::from_bits(bits), &mut edge_rng).map_err(|e| e.to_string())?;
        edge_outputs.push(q);
    }

    let halves = exact_half_cases();
    let mut half_outputs = Vec::with_capacity(halves.len());
    let mut pos_count = 0_usize;
    let mut neg_count = 0_usize;
    for &(bits, u1, u2, is_pos) in &halves {
        if is_pos {
            pos_count = pos_count.saturating_add(1);
        } else {
            neg_count = neg_count.saturating_add(1);
        }
        let mut src = FixedPairSource {
            pair: [u1, u2],
            idx: 0,
        };
        let q = quantize(f32::from_bits(bits), &mut src).map_err(|e| e.to_string())?;
        if src.idx != 2 {
            return Err(String::from("exact half quantize did not draw 2 values"));
        }
        half_outputs.push((bits, u1, u2, is_pos, q));
    }

    let mut neg_zero_rng = Xorshift32::new(seed).map_err(|e| e.to_string())?;
    let mut ref_rng = Xorshift32::new(seed).map_err(|e| e.to_string())?;
    let neg_zero_out = quantize(-0.0_f32, &mut neg_zero_rng).map_err(|e| e.to_string())?;
    let _ = ref_rng.next_u32();
    let _ = ref_rng.next_u32();
    let neg_zero_ok = neg_zero_out == 0 && neg_zero_rng.next_u32() == ref_rng.next_u32();

    let mut non_finite_ok = true;
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut counter = CountingSource { draws: 0 };
        if !matches!(
            quantize(bad, &mut counter),
            Err(QuantizeError::NonFiniteSample { .. })
        ) || counter.draws != 0
        {
            non_finite_ok = false;
        }
    }

    let zero_seed_ok = Xorshift32::new(0) == Err(SeedError::ZeroSeed)
        && matches!(
            WavStreamWriter::new(48_000, 0, Some(10)),
            Err(WavError::InvalidSeed(SeedError::ZeroSeed))
        );

    let mut out = std::io::stdout().lock();
    let _ = writeln!(
        out,
        "QUANTIZER_SUMMARY random_samples={random_samples} seed={seed} edge_count={} half_count={} half_pos={pos_count} half_neg={neg_count} neg_zero_ok={} non_finite_ok={} zero_seed_ok={}",
        edge_outputs.len(),
        half_outputs.len(),
        u8::from(neg_zero_ok),
        u8::from(non_finite_ok),
        u8::from(zero_seed_ok),
    );
    if emit_b64 {
        for (bits, q) in EDGE_CASE_F32_BITS.iter().zip(edge_outputs.iter()) {
            let _ = writeln!(out, "EDGE {bits:08x} {q}");
        }
        for &(bits, u1, u2, is_pos, q) in &half_outputs {
            let _ = writeln!(
                out,
                "HALF {bits:08x} {u1:08x} {u2:08x} {} {q}",
                u8::from(is_pos)
            );
        }
        let b64 = encode_base64(&random_bytes);
        let _ = writeln!(out, "RANDOM_I16_B64 {b64}");
    }
    if neg_zero_ok && non_finite_ok && zero_seed_ok {
        Ok(())
    } else {
        Err(String::from("quantizer contract check failed"))
    }
}

fn render_wav_streaming(song: &Song, rate: u32, block_frames: usize) -> Result<Vec<u8>, String> {
    let pass = song.measure_pass(f64::from(rate));
    let total_frames = pass.frames();
    let mut writer =
        WavStreamWriter::new(rate, DITHER_SEED, Some(total_frames)).map_err(|e| e.to_string())?;
    let head = writer.header().map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(
        usize::try_from(total_frames.saturating_mul(4).saturating_add(44)).unwrap_or(0),
    );
    out.extend_from_slice(&head);

    let mut engine = song.engine(f64::from(rate), PlaybackMode::Pass, Some(&pass));
    let mut left = vec![0.0_f32; block_frames];
    let mut right = vec![0.0_f32; block_frames];
    let mut rendered = 0_u64;
    let block_u64 = u64::try_from(block_frames).unwrap_or(u64::MAX);
    while rendered < total_frames {
        let count_u64 = total_frames.saturating_sub(rendered).min(block_u64);
        let count = usize::try_from(count_u64).unwrap_or(block_frames);
        engine
            .render(&mut left, &mut right, count, 0)
            .map_err(|e| e.to_string())?;
        if let (Some(sl), Some(sr)) = (left.get(..count), right.get(..count)) {
            writer
                .write_block_into(sl, sr, &mut out)
                .map_err(|e| e.to_string())?;
        }
        rendered = rendered.saturating_add(count_u64);
    }
    let finish_head = writer.finish().map_err(|e| e.to_string())?;
    if finish_head != head {
        return Err(String::from("finish header differed from streaming header"));
    }
    Ok(out)
}

fn render_wav_buffered_odd_chunks(song: &Song, rate: u32) -> Result<Vec<u8>, String> {
    const ODD_CHUNK: usize = 1_337;
    let pass = song.measure_pass(f64::from(rate));
    let total_frames = pass.frames();
    let mut writer = WavStreamWriter::new(rate, DITHER_SEED, None).map_err(|e| e.to_string())?;
    let mut pcm = Vec::with_capacity(usize::try_from(total_frames.saturating_mul(4)).unwrap_or(0));

    let mut engine = song.engine(f64::from(rate), PlaybackMode::Pass, Some(&pass));
    let mut left = vec![0.0_f32; ODD_CHUNK];
    let mut right = vec![0.0_f32; ODD_CHUNK];
    let mut rendered = 0_u64;
    let block_u64 = u64::try_from(ODD_CHUNK).unwrap_or(u64::MAX);
    while rendered < total_frames {
        let count_u64 = total_frames.saturating_sub(rendered).min(block_u64);
        let count = usize::try_from(count_u64).unwrap_or(ODD_CHUNK);
        engine
            .render(&mut left, &mut right, count, 0)
            .map_err(|e| e.to_string())?;
        if let (Some(sl), Some(sr)) = (left.get(..count), right.get(..count)) {
            writer
                .write_block_into(sl, sr, &mut pcm)
                .map_err(|e| e.to_string())?;
        }
        rendered = rendered.saturating_add(count_u64);
    }
    let head = writer.finish().map_err(|e| e.to_string())?;
    let mut full = Vec::with_capacity(head.len().saturating_add(pcm.len()));
    full.extend_from_slice(&head);
    full.extend_from_slice(&pcm);
    Ok(full)
}

fn run_corpus_wav(corpus_dir: &Path, sample_rate: u32) -> Result<(), String> {
    let entries =
        fs::read_dir(corpus_dir).map_err(|e| format!("read_dir {}: {e}", corpus_dir.display()))?;
    let mut names = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("dir entry error: {e}"))?;
        if !entry
            .file_type()
            .map_err(|e| format!("file_type error: {e}"))?
            .is_file()
        {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| String::from("non-UTF-8 filename in corpus"))?;
        names.push(name);
    }
    names.sort_unstable();

    let mut out = std::io::stdout().lock();
    for name in &names {
        let path = corpus_dir.join(name);
        let raw = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let song = Song::open(&raw).map_err(|e| format!("{name}: Song::open failed: {e}"))?;
        let streamed = render_wav_streaming(&song, sample_rate, EXPORT_BLOCK_FRAMES)?;
        let buffered = render_wav_buffered_odd_chunks(&song, sample_rate)?;
        let eq = streamed == buffered;
        let digest = sha256_hex(&streamed);
        let _ = writeln!(
            out,
            "CORPUS {name} {} {digest} {}",
            streamed.len(),
            u8::from(eq)
        );
        if !eq {
            return Err(format!(
                "{name}: header-first streaming differed from buffered chunks"
            ));
        }
    }
    Ok(())
}

fn default_self_check() -> Result<(), String> {
    run_quantizer_check(10_000, DITHER_SEED, false)?;
    let corpus_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus");
    if corpus_dir.is_dir() {
        let entries = fs::read_dir(&corpus_dir).map_err(|e| e.to_string())?;
        if let Some(Ok(first)) = entries.into_iter().next() {
            let raw = fs::read(first.path()).map_err(|e| e.to_string())?;
            let song = Song::open(&raw).map_err(|e| e.to_string())?;
            let a = render_wav_streaming(&song, 48_000, EXPORT_BLOCK_FRAMES)?;
            let b = render_wav_buffered_odd_chunks(&song, 48_000)?;
            if a != b {
                return Err(String::from("streaming vs buffered mismatch in self-check"));
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("--quantizer-check") => {
            let count = args
                .get(1)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1_000_000);
            let seed = args
                .get(2)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(DITHER_SEED);
            run_quantizer_check(count, seed, true)
        }
        Some("--corpus-wav") => {
            let dir = args.get(1).map(PathBuf::from).unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus")
            });
            let rate = args
                .get(2)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(48_000);
            run_corpus_wav(&dir, rate)
        }
        _ => default_self_check(),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let mut stderr = std::io::stderr().lock();
            let _ = writeln!(stderr, "WAV_PARITY_ERROR {err}");
            ExitCode::FAILURE
        }
    }
}
