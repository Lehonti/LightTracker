mod recognition_support;

use std::env;
use std::io::Write;
use std::num::NonZeroUsize;
use std::path::Path;
use std::process::ExitCode;
use std::thread;

use lighttracker_engine::{
    FormatRefusal, ModuleError, ModuleFormat, READ_FORMATS, Recognition, SUPPORTED_EXTENSIONS,
    SUPPORTED_MEDIA_TYPES, parse_module,
};

use crate::recognition_support::bundle::{
    LoadedInputs, SplitMix64, make_minimal_format_header, read_bundle, read_sorted_corpus,
    repo_root,
};
use crate::recognition_support::edges::verify_explicit_edges;
use crate::recognition_support::property::verify_file_cuts;

const RANDOM_BUFFER_COUNT: usize = 500;

pub const ALL_FORMATS_IN_ORDER: [ModuleFormat; 9] = [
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

#[derive(Debug)]
pub(crate) struct Counters {
    pub mismatches: usize,
    pub settling_violations: usize,
    pub cuts_checked: usize,
    pub suffix_checks: usize,
    pub first_error: Option<String>,
}

impl Counters {
    const fn new() -> Self {
        Self {
            mismatches: 0,
            settling_violations: 0,
            cuts_checked: 0,
            suffix_checks: 0,
            first_error: None,
        }
    }

    pub fn record_mismatch(&mut self, msg: String) {
        self.mismatches = self.mismatches.saturating_add(1);
        if self.first_error.is_none() {
            self.first_error = Some(msg);
        }
    }

    pub fn record_settling_violation(&mut self, msg: String) {
        self.settling_violations = self.settling_violations.saturating_add(1);
        if self.first_error.is_none() {
            self.first_error = Some(msg);
        }
    }

    pub fn merge(&mut self, other: Self) {
        self.mismatches = self.mismatches.saturating_add(other.mismatches);
        self.settling_violations = self
            .settling_violations
            .saturating_add(other.settling_violations);
        self.cuts_checked = self.cuts_checked.saturating_add(other.cuts_checked);
        self.suffix_checks = self.suffix_checks.saturating_add(other.suffix_checks);
        if self.first_error.is_none() {
            self.first_error = other.first_error;
        }
    }
}

const fn format_of_refusal(refusal: &FormatRefusal) -> ModuleFormat {
    match refusal {
        FormatRefusal::Xm(_) => ModuleFormat::Xm,
        FormatRefusal::S3m(_) => ModuleFormat::S3m,
        FormatRefusal::Mtm(_) => ModuleFormat::Mtm,
        FormatRefusal::Stm(_) => ModuleFormat::Stm,
        FormatRefusal::Ult(_) => ModuleFormat::Ult,
        FormatRefusal::Far(_) => ModuleFormat::Far,
        FormatRefusal::Mod(_) => ModuleFormat::Mod,
        FormatRefusal::Six69(_) => ModuleFormat::Six69,
        FormatRefusal::It(_) => ModuleFormat::It,
    }
}

pub fn parse_verdict(bytes: &[u8]) -> Option<ModuleFormat> {
    match parse_module(bytes) {
        Ok(parsed) => Some(parsed.module().format()),
        Err(ModuleError::Refused(refusal)) => Some(format_of_refusal(&refusal)),
        Err(ModuleError::UnknownFormat | ModuleError::TooLarge { .. }) => None,
    }
}

pub const fn verdict_to_recognition(verdict: Option<ModuleFormat>) -> Recognition {
    match verdict {
        Some(fmt) => Recognition::Yes(fmt),
        None => Recognition::No,
    }
}

fn format_index(fmt: ModuleFormat) -> usize {
    match fmt {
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

fn dump_formats(out: &mut impl Write) -> Result<(), String> {
    writeln!(out, "SETTLING_BYTES={}", Recognition::SETTLING_BYTES)
        .map_err(|e| format!("write error: {e}"))?;
    writeln!(
        out,
        "SUPPORTED_EXTENSIONS={}",
        SUPPORTED_EXTENSIONS.join(",")
    )
    .map_err(|e| format!("write error: {e}"))?;
    writeln!(
        out,
        "SUPPORTED_MEDIA_TYPES={}",
        SUPPORTED_MEDIA_TYPES.join(",")
    )
    .map_err(|e| format!("write error: {e}"))?;
    for desc in &READ_FORMATS {
        writeln!(
            out,
            "FORMAT\t{}\t{}\t{}\t{}\t{}",
            desc.short_name(),
            desc.tracker_name(),
            desc.extension(),
            desc.primary_media_type(),
            desc.media_types().join(",")
        )
        .map_err(|e| format!("write error: {e}"))?;
    }
    Ok(())
}

fn join_worker(stage: &str, handle: thread::ScopedJoinHandle<'_, Counters>) -> Counters {
    match handle.join() {
        Ok(partial) => partial,
        Err(_) => {
            let mut failed = Counters::new();
            failed.record_mismatch(format!("{stage}: worker thread panicked"));
            failed
        }
    }
}

fn run_suite() -> Result<String, String> {
    let loaded = match env::var("LIGHTTRACKER_RECOGNITION_BUNDLE") {
        Ok(bundle_path) if !bundle_path.is_empty() => read_bundle(Path::new(&bundle_path))?,
        _ => {
            let corpus = read_sorted_corpus(&repo_root().join("target/corpus"))?
                .into_iter()
                .map(|bytes| (None, bytes))
                .collect();
            let mut generated = Vec::new();
            for &fmt in &ALL_FORMATS_IN_ORDER {
                for variant in 0..4_usize {
                    generated.push((fmt, make_minimal_format_header(fmt, variant)));
                }
            }
            LoadedInputs {
                seed: 20_261_126,
                generated_per_format: 4,
                corpus,
                generated,
            }
        }
    };

    // Cap worker threads so parallel test runners stay within host CPU budgets.
    let workers = thread::available_parallelism()
        .map(NonZeroUsize::get)
        .unwrap_or(1)
        .min(2);

    let mut counters = Counters::new();

    let corpus_slice = loaded.corpus.as_slice();
    let corpus_results: Vec<Counters> = thread::scope(|scope| {
        let mut handles = Vec::new();
        for worker_idx in 0..workers {
            let base_seed = loaded.seed;
            handles.push(scope.spawn(move || {
                let mut local = Counters::new();
                let mut scratch = Vec::with_capacity(2_048);
                let mut idx = worker_idx;
                while let Some((expected_fmt, bytes)) = corpus_slice.get(idx) {
                    if let Some(fmt) = expected_fmt {
                        let whole_verdict = parse_verdict(bytes);
                        if whole_verdict != Some(*fmt) {
                            local.record_mismatch(format!(
                                "corpus[{idx}] expected {fmt:?}, parse_module gave {whole_verdict:?}"
                            ));
                        }
                    }
                    let item_seed = base_seed
                        ^ 0x1111_2222_3333_4444_u64
                        ^ u64::try_from(idx).unwrap_or(0).wrapping_mul(0x9e37_79b9);
                    let mut rng = SplitMix64::new(item_seed);
                    let label = format!("corpus[{idx}]");
                    verify_file_cuts(&label, bytes, &mut rng, &mut scratch, &mut local, true);
                    idx += workers;
                }
                local
            }));
        }
        handles
            .into_iter()
            .map(|h| join_worker("corpus", h))
            .collect()
    });
    for partial in corpus_results {
        counters.merge(partial);
    }

    let mut per_fmt_counts = [0_usize; 9];
    for &(expected_fmt, _) in &loaded.generated {
        let slot_idx = format_index(expected_fmt);
        if let Some(slot) = per_fmt_counts.get_mut(slot_idx) {
            *slot = slot.saturating_add(1);
        }
    }
    let gen_slice = loaded.generated.as_slice();
    let gen_results: Vec<Counters> = thread::scope(|scope| {
        let mut handles = Vec::new();
        for worker_idx in 0..workers {
            let base_seed = loaded.seed;
            handles.push(scope.spawn(move || {
                let mut local = Counters::new();
                let mut scratch = Vec::with_capacity(2_048);
                let mut idx = worker_idx;
                while let Some((expected_fmt, bytes)) = gen_slice.get(idx) {
                    let whole_verdict = parse_verdict(bytes);
                    if whole_verdict != Some(*expected_fmt) {
                        local.record_mismatch(format!(
                            "generated[{idx}] expected {expected_fmt:?}, parse_module gave {whole_verdict:?}"
                        ));
                    }
                    let item_seed = base_seed
                        ^ 0x5555_6666_7777_8888_u64
                        ^ u64::try_from(idx).unwrap_or(0).wrapping_mul(0x9e37_79b9);
                    let mut rng = SplitMix64::new(item_seed);
                    let exhaustive = idx % 25 == 0;
                    let label = format!("gen[{idx}:{expected_fmt:?}]");
                    verify_file_cuts(
                        &label,
                        bytes,
                        &mut rng,
                        &mut scratch,
                        &mut local,
                        exhaustive,
                    );
                    idx += workers;
                }
                local
            }));
        }
        handles
            .into_iter()
            .map(|h| join_worker("generated", h))
            .collect()
    });
    for partial in gen_results {
        counters.merge(partial);
    }

    let edge_lengths: [usize; 22] = [
        0, 1, 2, 3, 4, 14, 17, 20, 29, 30, 44, 47, 48, 59, 60, 110, 496, 497, 1_080, 1_083, 1_084,
        1_200,
    ];
    let rand_chunk = RANDOM_BUFFER_COUNT.div_ceil(workers).max(1);
    let rand_results: Vec<Counters> = thread::scope(|scope| {
        let mut handles = Vec::new();
        for worker_idx in 0..workers {
            let start = worker_idx * rand_chunk;
            let end = (start + rand_chunk).min(RANDOM_BUFFER_COUNT);
            if start >= end {
                continue;
            }
            let base_seed = loaded.seed;
            handles.push(scope.spawn(move || {
                let mut local = Counters::new();
                let mut scratch = Vec::with_capacity(2_048);
                for idx in start..end {
                    let item_seed = base_seed
                        ^ 0x9999_aaaa_bbbb_cccc_u64
                        ^ u64::try_from(idx).unwrap_or(0).wrapping_mul(0x9e37_79b9);
                    let mut rng = SplitMix64::new(item_seed);
                    let len = edge_lengths
                        .get(idx)
                        .copied()
                        .unwrap_or_else(|| rng.next_usize(1_401));
                    let mut buf = vec![0_u8; len];
                    rng.fill(&mut buf);
                    if idx % 10 == 1
                        && let Some(first) = buf.first_mut()
                    {
                        *first = b'E';
                    } else if idx % 10 == 2
                        && let Some(first) = buf.get_mut(..2)
                    {
                        first.copy_from_slice(b"if");
                    } else if idx % 10 == 3
                        && let Some(first) = buf.first_mut()
                    {
                        *first = b'M';
                    }
                    let exhaustive = idx < 40;
                    let label = format!("rand[{idx}:len={len}]");
                    verify_file_cuts(&label, &buf, &mut rng, &mut scratch, &mut local, exhaustive);
                }
                local
            }));
        }
        handles
            .into_iter()
            .map(|h| join_worker("random", h))
            .collect()
    });
    for partial in rand_results {
        counters.merge(partial);
    }

    let oversized_ok = verify_explicit_edges(&mut counters);

    let min_per_fmt = per_fmt_counts.iter().copied().min().unwrap_or(0);
    let formats_checked = per_fmt_counts
        .iter()
        .filter(|&&c| c >= loaded.generated_per_format)
        .count();

    let summary = format!(
        "RECOGNITION_PROPERTY corpus={} generated_per_format={} formats={} random={} settling_bytes={} cuts={} suffix_checks={} mismatches={} settling_violations={} oversized_ok={}",
        loaded.corpus.len(),
        min_per_fmt,
        formats_checked,
        RANDOM_BUFFER_COUNT,
        Recognition::SETTLING_BYTES,
        counters.cuts_checked,
        counters.suffix_checks,
        counters.mismatches,
        counters.settling_violations,
        if oversized_ok { 1 } else { 0 }
    );

    if counters.mismatches != 0
        || counters.settling_violations != 0
        || !oversized_ok
        || formats_checked != READ_FORMATS.len()
        || min_per_fmt < loaded.generated_per_format
    {
        return Err(format!(
            "{summary} first_error={}",
            counters
                .first_error
                .unwrap_or_else(|| String::from("threshold not met"))
        ));
    }

    Ok(summary)
}

fn main() -> ExitCode {
    let mut out = std::io::stdout().lock();
    if env::args().any(|arg| arg == "--dump-formats") {
        return match dump_formats(&mut out) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                let _ = writeln!(out, "RECOGNITION_DUMP_ERROR {err}");
                ExitCode::FAILURE
            }
        };
    }

    match run_suite() {
        Ok(line) => {
            let _ = writeln!(out, "{line}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            let _ = writeln!(out, "RECOGNITION_PROPERTY_ERROR {err}");
            ExitCode::FAILURE
        }
    }
}
