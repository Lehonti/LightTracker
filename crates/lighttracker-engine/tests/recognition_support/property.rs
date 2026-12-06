use lighttracker_engine::{MODULE_MAX_BYTES, ModuleFormat, Recognition, recognize_module};

use super::bundle::{STM_NAMES, SplitMix64, lay_signature_beyond_cut};
use crate::{ALL_FORMATS_IN_ORDER, Counters, parse_verdict, verdict_to_recognition};

fn earliest_fixed_falsification(bytes: &[u8], expected: &[u8]) -> Option<usize> {
    for (idx, &want) in expected.iter().enumerate() {
        let actual = bytes.get(idx).copied()?;
        if actual != want {
            return Some(idx + 1);
        }
    }
    None
}

fn earliest_s3m_falsification(bytes: &[u8]) -> Option<usize> {
    let sig = b"SCRM";
    for (idx, &expected) in sig.iter().enumerate() {
        let actual = bytes.get(44 + idx).copied()?;
        if actual != expected {
            return Some(44 + idx + 1);
        }
    }
    None
}

fn earliest_stm_falsification(bytes: &[u8]) -> Option<usize> {
    for k in 1..=8_usize {
        let slice = bytes.get(20..20 + k)?;
        if !STM_NAMES.iter().any(|name| name.get(..k) == Some(slice)) {
            return Some(20 + k);
        }
    }
    let ft = bytes.get(29).copied()?;
    if ft != 2 { Some(30) } else { None }
}

fn earliest_mod_falsification(bytes: &[u8]) -> Option<usize> {
    let sigs: [&[u8; 4]; 3] = [b"M.K.", b"M!K!", b"PATT"];
    for k in 1..=4_usize {
        let slice = bytes.get(1_080..1_080 + k)?;
        if !sigs.iter().any(|sig| sig.get(..k) == Some(slice)) {
            return Some(1_080 + k);
        }
    }
    None
}

fn earliest_six69_falsification(bytes: &[u8]) -> Option<usize> {
    let magics: [&[u8; 2]; 2] = [b"if", b"JN"];
    for k in 1..=2_usize {
        let slice = bytes.get(..k)?;
        if !magics.iter().any(|m| m.get(..k) == Some(slice)) {
            return Some(k);
        }
    }
    let mut controls = 0_usize;
    for off in 2..110_usize {
        let b = bytes.get(off).copied()?;
        if b > 0 && b < 32 {
            controls += 1;
            if controls > 40 {
                return Some(off + 1);
            }
        }
    }
    if bytes.get(110).copied()? > 64 {
        return Some(111);
    }
    if bytes.get(111).copied()? > 128 {
        return Some(112);
    }
    if bytes.get(112).copied()? >= 128 {
        return Some(113);
    }
    for idx in 0..128_usize {
        let order = bytes.get(113 + idx).copied()?;
        if (128..254).contains(&order) {
            return Some(113 + idx + 1);
        }
    }
    for idx in 0..128_usize {
        let order = bytes.get(113 + idx).copied()?;
        let tempo = bytes.get(241 + idx).copied()?;
        if tempo > 15 || (order < 128 && tempo == 0) {
            return Some(241 + idx + 1);
        }
    }
    for idx in 0..128_usize {
        let brk = bytes.get(369 + idx).copied()?;
        if brk >= 64 {
            return Some(369 + idx + 1);
        }
    }
    None
}

fn expected_no_settling_cut(bytes: &[u8], total_len: Option<u64>) -> Option<usize> {
    let max_u64 = u64::try_from(MODULE_MAX_BYTES).unwrap_or(u64::MAX);
    if total_len.is_some_and(|t| t > max_u64) {
        return Some(0);
    }
    let eff_len = total_len.map_or(usize::MAX, |t| usize::try_from(t).unwrap_or(usize::MAX));
    let non_xm: [Option<usize>; 8] = [
        if eff_len < 48 {
            Some(0)
        } else {
            earliest_s3m_falsification(bytes)
        },
        if eff_len < 3 {
            Some(0)
        } else {
            earliest_fixed_falsification(bytes, b"MTM")
        },
        if eff_len < 30 {
            Some(0)
        } else {
            earliest_stm_falsification(bytes)
        },
        if eff_len < 14 {
            Some(0)
        } else {
            earliest_fixed_falsification(bytes, b"MAS_UTrack_V00")
        },
        if eff_len < 4 {
            Some(0)
        } else {
            earliest_fixed_falsification(bytes, b"FAR\xfe")
        },
        if eff_len < 4 {
            Some(0)
        } else {
            earliest_fixed_falsification(bytes, b"IMPM")
        },
        if eff_len < 1_084 {
            Some(0)
        } else {
            earliest_mod_falsification(bytes)
        },
        if eff_len < 497 {
            Some(0)
        } else {
            earliest_six69_falsification(bytes)
        },
    ];
    let mut non_xm_max: Option<usize> = Some(0);
    for cut in non_xm {
        non_xm_max = match (non_xm_max, cut) {
            (Some(a), Some(b)) => Some(a.max(b)),
            _ => None,
        };
    }

    if eff_len < 60 {
        let xm_short_block =
            (eff_len >= 17 && bytes.starts_with(b"Extended Module: ")).then_some(17);
        match (non_xm_max, xm_short_block) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    } else {
        let xm_cut = earliest_fixed_falsification(bytes, b"Extended Module: ");
        match (non_xm_max, xm_cut) {
            (Some(a), Some(b)) => Some(a.max(b)),
            _ => None,
        }
    }
}

fn expected_yes_settling_cut(
    fmt: ModuleFormat,
    bytes: &[u8],
    total_len: Option<u64>,
) -> Option<usize> {
    let total_usize = total_len.and_then(|t| usize::try_from(t).ok());
    match fmt {
        ModuleFormat::Xm => match total_usize {
            Some(l) if l >= 60 => Some(17),
            Some(_) => None,
            None => (bytes.len() >= 60).then_some(60),
        },
        ModuleFormat::S3m => (bytes.len() >= 48).then_some(48),
        ModuleFormat::Mtm => {
            if total_usize.is_some_and(|l| l < 48) {
                Some(3)
            } else {
                earliest_s3m_falsification(bytes)
            }
        }
        ModuleFormat::Stm => {
            if total_usize.is_some_and(|l| l < 48) {
                Some(30)
            } else {
                earliest_s3m_falsification(bytes)
            }
        }
        ModuleFormat::Ult => {
            if total_usize.is_some_and(|l| l < 30) {
                Some(14)
            } else if total_usize.is_some_and(|l| l < 48) {
                earliest_stm_falsification(bytes)
            } else {
                earliest_s3m_falsification(bytes)
            }
        }
        ModuleFormat::Far | ModuleFormat::It => {
            if total_usize.is_some_and(|l| l < 30) {
                Some(4)
            } else if total_usize.is_some_and(|l| l < 48) {
                earliest_stm_falsification(bytes)
            } else {
                earliest_s3m_falsification(bytes)
            }
        }
        ModuleFormat::Mod => (bytes.len() >= 1_084).then_some(1_084),
        ModuleFormat::Six69 => {
            if total_usize.is_some_and(|l| l < 1_084) {
                Some(497)
            } else {
                earliest_mod_falsification(bytes)
            }
        }
    }
}

struct SuffixTarget<'a> {
    label: &'a str,
    prefix: &'a [u8],
    cut: usize,
    ext_len: usize,
    settled: Recognition,
    mode_tag: &'a str,
}

fn check_suffix_stability(
    target: &SuffixTarget<'_>,
    rng: &mut SplitMix64,
    scratch: &mut Vec<u8>,
    counters: &mut Counters,
) {
    scratch.resize(target.ext_len, 0);
    if let Some(head) = scratch.get_mut(..target.cut) {
        head.copy_from_slice(target.prefix);
    }
    // Randomizing FAR's pattern-size table (98..869) makes parse_far allocate ~10 MB/call;
    // sample random suffixes only at cuts 98 and 497 inside that span while still testing all format signatures.
    let far_pattern_table_cut = target.settled == Recognition::Yes(ModuleFormat::Far)
        && target.cut >= 98
        && target.cut < 869;
    let run_random_suffix = !far_pattern_table_cut || target.cut == 98 || target.cut == 497;
    if run_random_suffix {
        if let Some(tail) = scratch.get_mut(target.cut..) {
            rng.fill(tail);
        }
        let rand_verdict = verdict_to_recognition(parse_verdict(scratch));
        counters.suffix_checks = counters.suffix_checks.saturating_add(1);
        if rand_verdict != target.settled {
            counters.record_mismatch(format!(
                "{}: random suffix at cut={} ({}) changed {:?} -> {rand_verdict:?}",
                target.label, target.cut, target.mode_tag, target.settled
            ));
        }
    }
    let variant = rng.next_usize(4);
    for fmt in ALL_FORMATS_IN_ORDER {
        if let Some(tail) = scratch.get_mut(target.cut..) {
            tail.fill(0);
        }
        if lay_signature_beyond_cut(scratch, target.cut, fmt, variant) {
            let adv_verdict = verdict_to_recognition(parse_verdict(scratch));
            counters.suffix_checks = counters.suffix_checks.saturating_add(1);
            if adv_verdict != target.settled {
                counters.record_mismatch(format!(
                    "{}: adversarial {fmt:?} suffix at cut={} ({}) changed {:?} -> {adv_verdict:?}",
                    target.label, target.cut, target.mode_tag, target.settled
                ));
            }
        }
    }
}

const fn is_boundary_cut(cut: usize) -> bool {
    matches!(
        cut,
        0 | 1
            | 2
            | 3
            | 4
            | 14
            | 17
            | 20
            | 21
            | 28
            | 29
            | 30
            | 44
            | 45
            | 46
            | 47
            | 48
            | 59
            | 60
            | 110
            | 111
            | 112
            | 113
            | 241
            | 369
            | 496
            | 497
            | 1_080
            | 1_081
            | 1_082
            | 1_083
            | 1_084
    )
}

pub fn verify_file_cuts(
    label: &str,
    bytes: &[u8],
    rng: &mut SplitMix64,
    scratch: &mut Vec<u8>,
    counters: &mut Counters,
    exhaustive_suffix_cuts: bool,
) {
    let whole_verdict = parse_verdict(bytes);
    let expected_whole = verdict_to_recognition(whole_verdict);
    let total_u64 = u64::try_from(bytes.len()).unwrap_or(u64::MAX);

    let whole_some = recognize_module(bytes, Some(total_u64));
    if whole_some != expected_whole {
        counters.record_mismatch(format!(
            "{label}: whole Some({}) got {whole_some:?}, expected {expected_whole:?}",
            bytes.len()
        ));
    }
    let whole_none = recognize_module(bytes, None);
    if bytes.len() >= Recognition::SETTLING_BYTES {
        if whole_none != expected_whole {
            counters.record_mismatch(format!(
                "{label}: whole None (len={}) got {whole_none:?}, expected {expected_whole:?}",
                bytes.len()
            ));
        }
    } else if whole_none != expected_whole && whole_none != Recognition::More {
        counters.record_mismatch(format!(
            "{label}: short whole None (len={}) got {whole_none:?}, expected {expected_whole:?} or More",
            bytes.len()
        ));
    }

    let max_cut = bytes.len().min(Recognition::SETTLING_BYTES);
    let mut first_settled_none: Option<usize> = None;
    let mut first_settled_some: Option<usize> = None;

    for cut in 0..=max_cut {
        let Some(prefix) = bytes.get(..cut) else {
            continue;
        };
        let r_none = recognize_module(prefix, None);
        let r_some = recognize_module(prefix, Some(total_u64));
        counters.cuts_checked = counters.cuts_checked.saturating_add(2);

        if r_none != Recognition::More {
            if r_none != expected_whole {
                counters.record_mismatch(format!(
                    "{label}: cut={cut} None got {r_none:?}, expected {expected_whole:?}"
                ));
            }
            if first_settled_none.is_none() {
                first_settled_none = Some(cut);
            }
        } else if first_settled_none.is_some() {
            counters.record_mismatch(format!(
                "{label}: non-monotonic None returned More at cut={cut} after settling at {first_settled_none:?}"
            ));
        }

        if r_some != Recognition::More {
            if r_some != expected_whole {
                counters.record_mismatch(format!(
                    "{label}: cut={cut} Some({total_u64}) got {r_some:?}, expected {expected_whole:?}"
                ));
            }
            if first_settled_some.is_none() {
                first_settled_some = Some(cut);
            }
        } else if first_settled_some.is_some() {
            counters.record_mismatch(format!(
                "{label}: non-monotonic Some returned More at cut={cut} after settling at {first_settled_some:?}"
            ));
        }

        let check_suffix_here = exhaustive_suffix_cuts
            || first_settled_none == Some(cut)
            || first_settled_some == Some(cut)
            || is_boundary_cut(cut)
            || cut == max_cut;

        if check_suffix_here && r_none != Recognition::More {
            let ext_len = cut.max(Recognition::SETTLING_BYTES) + rng.next_usize(32);
            check_suffix_stability(
                &SuffixTarget {
                    label,
                    prefix,
                    cut,
                    ext_len,
                    settled: r_none,
                    mode_tag: "None",
                },
                rng,
                scratch,
                counters,
            );
        }

        let check_some_suffix = r_some != Recognition::More
            && ((check_suffix_here && bytes.len() <= 2_048)
                || (first_settled_some == Some(cut)
                    && r_none == Recognition::More
                    && bytes.len() <= 65_536));
        if check_some_suffix {
            check_suffix_stability(
                &SuffixTarget {
                    label,
                    prefix,
                    cut,
                    ext_len: bytes.len(),
                    settled: r_some,
                    mode_tag: "Some",
                },
                rng,
                scratch,
                counters,
            );
        }
    }

    if first_settled_some.is_none() {
        counters.record_settling_violation(format!(
            "{label}: Some({total_u64}) failed to settle by cut={max_cut}"
        ));
    }
    if bytes.len() >= Recognition::SETTLING_BYTES && first_settled_none.is_none() {
        counters.record_settling_violation(format!(
            "{label}: None failed to settle by SETTLING_BYTES={}",
            Recognition::SETTLING_BYTES
        ));
    }

    let (expected_none_cut, expected_some_cut) = match whole_verdict {
        Some(fmt) => (
            expected_yes_settling_cut(fmt, bytes, None),
            expected_yes_settling_cut(fmt, bytes, Some(total_u64)),
        ),
        None => (
            expected_no_settling_cut(bytes, None),
            expected_no_settling_cut(bytes, Some(total_u64)),
        ),
    };
    if first_settled_none != expected_none_cut {
        counters.record_settling_violation(format!(
            "{label}: {whole_verdict:?} None settled at {first_settled_none:?}, expected {expected_none_cut:?}"
        ));
    }
    if first_settled_some != expected_some_cut {
        counters.record_settling_violation(format!(
            "{label}: {whole_verdict:?} Some({total_u64}) settled at {first_settled_some:?}, expected {expected_some_cut:?}"
        ));
    }
}
