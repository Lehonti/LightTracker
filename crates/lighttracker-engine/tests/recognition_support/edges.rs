use lighttracker_engine::{MODULE_MAX_BYTES, ModuleFormat, Recognition, recognize_module};

use super::bundle::{
    fill_valid_six69_header, lay_signature_beyond_cut, make_minimal_format_header,
};
use crate::{ALL_FORMATS_IN_ORDER, Counters, parse_verdict, verdict_to_recognition};

fn expect_eq(counters: &mut Counters, name: &str, got: Recognition, want: Recognition) {
    if got != want {
        counters.record_mismatch(format!("edge {name}: got {got:?}, expected {want:?}"));
    }
}

fn check_settle_at(
    counters: &mut Counters,
    name: &str,
    buf: &[u8],
    total_len: Option<u64>,
    cut: usize,
    want: Recognition,
) {
    if let Some(before) = buf.get(..cut.saturating_sub(1)) {
        expect_eq(
            counters,
            name,
            recognize_module(before, total_len),
            Recognition::More,
        );
    }
    if let Some(at) = buf.get(..cut) {
        expect_eq(counters, name, recognize_module(at, total_len), want);
    }
}

fn verify_xm_and_overlaps(counters: &mut Counters) {
    expect_eq(
        counters,
        "empty_len2",
        recognize_module(b"", Some(2)),
        Recognition::No,
    );
    expect_eq(
        counters,
        "empty_len3",
        recognize_module(b"", Some(3)),
        Recognition::More,
    );
    expect_eq(
        counters,
        "E_len20",
        recognize_module(b"E", Some(20)),
        Recognition::No,
    );
    expect_eq(
        counters,
        "E_len29",
        recognize_module(b"E", Some(29)),
        Recognition::No,
    );
    expect_eq(
        counters,
        "E_len30",
        recognize_module(b"E", Some(30)),
        Recognition::More,
    );
    expect_eq(
        counters,
        "E_len48",
        recognize_module(b"E", Some(48)),
        Recognition::More,
    );
    expect_eq(
        counters,
        "E_len60",
        recognize_module(b"E", Some(60)),
        Recognition::More,
    );
    expect_eq(
        counters,
        "xm_magic_none",
        recognize_module(b"Extended Module: ", None),
        Recognition::More,
    );
    expect_eq(
        counters,
        "xm_magic_len59",
        recognize_module(b"Extended Module: ", Some(59)),
        Recognition::No,
    );
    expect_eq(
        counters,
        "xm_magic_len60",
        recognize_module(b"Extended Module: ", Some(60)),
        Recognition::Yes(ModuleFormat::Xm),
    );

    let mut xm59 = [0_u8; 59];
    if let Some(m) = xm59.get_mut(..17) {
        m.copy_from_slice(b"Extended Module: ");
    }
    expect_eq(
        counters,
        "xm59_none",
        recognize_module(&xm59, None),
        Recognition::More,
    );
    expect_eq(
        counters,
        "xm59_some59",
        recognize_module(&xm59, Some(59)),
        Recognition::No,
    );

    let mut xm60 = [0_u8; 60];
    if let Some(m) = xm60.get_mut(..17) {
        m.copy_from_slice(b"Extended Module: ");
    }
    expect_eq(
        counters,
        "xm60_none",
        recognize_module(&xm60, None),
        Recognition::Yes(ModuleFormat::Xm),
    );

    let mut xm_s3m_short = [0_u8; 50];
    if let Some(m) = xm_s3m_short.get_mut(..17) {
        m.copy_from_slice(b"Extended Module: ");
    }
    if let Some(s) = xm_s3m_short.get_mut(44..48) {
        s.copy_from_slice(b"SCRM");
    }
    expect_eq(
        counters,
        "xm_s3m_short_50",
        recognize_module(&xm_s3m_short, Some(50)),
        Recognition::No,
    );
    expect_eq(
        counters,
        "xm_s3m_short_parse",
        verdict_to_recognition(parse_verdict(&xm_s3m_short)),
        Recognition::No,
    );

    let mut xm_stm_short = [0_u8; 40];
    if let Some(m) = xm_stm_short.get_mut(..17) {
        m.copy_from_slice(b"Extended Module: ");
    }
    if let Some(s) = xm_stm_short.get_mut(20..28) {
        s.copy_from_slice(b"!Scream!");
    }
    if let Some(ft) = xm_stm_short.get_mut(29) {
        *ft = 2;
    }
    expect_eq(
        counters,
        "xm_stm_short_40",
        recognize_module(&xm_stm_short, Some(40)),
        Recognition::No,
    );
    expect_eq(
        counters,
        "xm_stm_short_parse",
        verdict_to_recognition(parse_verdict(&xm_stm_short)),
        Recognition::No,
    );

    let offset_formats = [ModuleFormat::S3m, ModuleFormat::Stm, ModuleFormat::Mod];
    for (hi_idx, &hi) in ALL_FORMATS_IN_ORDER.iter().enumerate() {
        for &lo in ALL_FORMATS_IN_ORDER.iter().skip(hi_idx + 1) {
            if !offset_formats.contains(&hi) && !offset_formats.contains(&lo) {
                continue;
            }
            let mut combined = make_minimal_format_header(lo, 0);
            lay_signature_beyond_cut(&mut combined, 0, hi, 0);
            let expected = verdict_to_recognition(parse_verdict(&combined));
            if expected != Recognition::Yes(hi) {
                counters.record_mismatch(format!(
                    "overlap pair ({hi:?}, {lo:?}): parse_module returned {expected:?}, expected Yes({hi:?})"
                ));
            }
            expect_eq(
                counters,
                "overlap_full",
                recognize_module(&combined, Some(u64::try_from(combined.len()).unwrap_or(0))),
                Recognition::Yes(hi),
            );
            expect_eq(
                counters,
                "overlap_none",
                recognize_module(&combined, None),
                Recognition::Yes(hi),
            );
        }
    }
}

fn verify_earliest_falsification(counters: &mut Counters) {
    for (mismatch_at, prefix_bytes) in [
        (45_usize, &b"XAAA"[..]),
        (46_usize, &b"SXAA"[..]),
        (47_usize, &b"SCXA"[..]),
        (48_usize, &b"SCRX"[..]),
    ] {
        let mut buf = [0_u8; 64];
        if let Some(m) = buf.get_mut(..3) {
            m.copy_from_slice(b"MTM");
        }
        if let Some(s) = buf.get_mut(44..48) {
            s.copy_from_slice(prefix_bytes);
        }
        check_settle_at(
            counters,
            "s3m_falsify",
            &buf,
            None,
            mismatch_at,
            Recognition::Yes(ModuleFormat::Mtm),
        );
        let mut non_mod = [0_u8; 64];
        if let Some(s) = non_mod.get_mut(44..48) {
            s.copy_from_slice(prefix_bytes);
        }
        check_settle_at(
            counters,
            "no_s3m_falsify",
            &non_mod,
            Some(600),
            mismatch_at,
            Recognition::No,
        );
    }

    for (mismatch_at, tracker_bytes, ft_byte) in [
        (21_usize, b"Xxxxxxxx", 2_u8),
        (22_usize, b"!Xxxxxxx", 2_u8),
        (28_usize, b"!ScreamX", 2_u8),
        (30_usize, b"!Scream!", 0_u8),
        (30_usize, b"BMOD2STM", 1_u8),
        (30_usize, b"WUZAMOD!", 3_u8),
        (30_usize, b"SWavePro", 9_u8),
    ] {
        let mut buf = [0_u8; 40];
        if let Some(u) = buf.get_mut(..14) {
            u.copy_from_slice(b"MAS_UTrack_V00");
        }
        if let Some(t) = buf.get_mut(20..28) {
            t.copy_from_slice(tracker_bytes);
        }
        if let Some(ft) = buf.get_mut(29) {
            *ft = ft_byte;
        }
        check_settle_at(
            counters,
            "stm_falsify",
            &buf,
            Some(40),
            mismatch_at,
            Recognition::Yes(ModuleFormat::Ult),
        );
        let mut non_mod = [0_u8; 40];
        if let Some(t) = non_mod.get_mut(20..28) {
            t.copy_from_slice(tracker_bytes);
        }
        if let Some(ft) = non_mod.get_mut(29) {
            *ft = ft_byte;
        }
        check_settle_at(
            counters,
            "no_stm_falsify",
            &non_mod,
            Some(40),
            mismatch_at,
            Recognition::No,
        );
    }

    for (mismatch_at, mod_bytes) in [
        (1_081_usize, b"X.K."),
        (1_082_usize, b"MXK."),
        (1_083_usize, b"M.X."),
        (1_084_usize, b"M.KX"),
        (1_084_usize, b"M!KX"),
        (1_084_usize, b"M.K!"),
        (1_084_usize, b"M!K."),
    ] {
        let mut buf = make_minimal_format_header(ModuleFormat::Six69, 0);
        if let Some(m) = buf.get_mut(1_080..1_084) {
            m.copy_from_slice(mod_bytes);
        }
        check_settle_at(
            counters,
            "mod_falsify",
            &buf,
            None,
            mismatch_at,
            Recognition::Yes(ModuleFormat::Six69),
        );
        let mut non_mod = [0_u8; 1_084];
        if let Some(m) = non_mod.get_mut(1_080..1_084) {
            m.copy_from_slice(mod_bytes);
        }
        check_settle_at(
            counters,
            "no_mod_falsify",
            &non_mod,
            None,
            mismatch_at,
            Recognition::No,
        );
    }
}

fn verify_six69_early_rejection(counters: &mut Counters) {
    // Region 1 (0..2): 1st/2nd-byte mismatch still More early (Stm/S3m reachable), No at byte 45.
    expect_eq(
        counters,
        "669_bad_b0",
        recognize_module(b"x", Some(600)),
        Recognition::More,
    );
    for bad_magic in [b"x0", b"iX", b"JX"] {
        let mut buf = [0_u8; 48];
        if let Some(m) = buf.get_mut(..2) {
            m.copy_from_slice(bad_magic);
        }
        check_settle_at(
            counters,
            "669_bad_magic",
            &buf,
            Some(600),
            45,
            Recognition::No,
        );
    }

    // Region 2 (2..110): 40 control bytes stays More; NUL is excluded; 41st triggers No.
    let mut s69_ctrl = [0x20_u8; 600];
    fill_valid_six69_header(&mut s69_ctrl, b"if");
    if let Some(c) = s69_ctrl.get_mut(50..90) {
        c.fill(1);
    }
    if let Some(b) = s69_ctrl.get_mut(90) {
        *b = 0;
    }
    if let Some(b) = s69_ctrl.get_mut(91) {
        *b = 31;
    }
    if let Some(s) = s69_ctrl.get(..90) {
        expect_eq(
            counters,
            "669_40_ctrls",
            recognize_module(s, Some(600)),
            Recognition::More,
        );
    }
    check_settle_at(
        counters,
        "669_41_ctrls",
        &s69_ctrl,
        Some(600),
        92,
        Recognition::No,
    );

    // Region 3 (110..=112): samples > 64, patterns > 128, restart >= 128.
    for (offset, bad_val) in [(110_usize, 65_u8), (111_usize, 129_u8), (112_usize, 128_u8)] {
        let mut buf = [0x20_u8; 600];
        fill_valid_six69_header(&mut buf, b"JN");
        if let Some(slot) = buf.get_mut(offset) {
            *slot = bad_val;
        }
        check_settle_at(
            counters,
            "669_r3",
            &buf,
            Some(600),
            offset + 1,
            Recognition::No,
        );
    }

    // Region 4 (113..241): orders 128..=253 rejected, 254/255 accepted.
    for bad_order in [128_u8, 253_u8] {
        let mut buf = [0x20_u8; 600];
        fill_valid_six69_header(&mut buf, b"if");
        if let Some(slot) = buf.get_mut(113 + 5) {
            *slot = bad_order;
        }
        check_settle_at(
            counters,
            "669_r4",
            &buf,
            Some(600),
            113 + 6,
            Recognition::No,
        );
    }
    {
        let mut buf = [0x20_u8; 600];
        fill_valid_six69_header(&mut buf, b"if");
        if let Some(slot) = buf.get_mut(113 + 5) {
            *slot = 254;
        }
        if let Some(slot) = buf.get_mut(241 + 5) {
            *slot = 0;
        }
        if let Some(at) = buf.get(..497) {
            expect_eq(
                counters,
                "669_r5_marker_tempo0_ok",
                recognize_module(at, Some(600)),
                Recognition::Yes(ModuleFormat::Six69),
            );
        }
    }

    // Region 5 (241..369): coupled order < 128 && tempo == 0, and tempo > 15.
    for (order_val, tempo_val) in [(0_u8, 0_u8), (255_u8, 16_u8)] {
        let mut buf = [0x20_u8; 600];
        fill_valid_six69_header(&mut buf, b"if");
        if let Some(o) = buf.get_mut(113 + 7) {
            *o = order_val;
        }
        if let Some(t) = buf.get_mut(241 + 7) {
            *t = tempo_val;
        }
        check_settle_at(
            counters,
            "669_r5",
            &buf,
            Some(600),
            241 + 8,
            Recognition::No,
        );
    }

    // Region 6 (369..497): break >= 64 rejected immediately.
    let mut buf = [0x20_u8; 600];
    fill_valid_six69_header(&mut buf, b"if");
    if let Some(b) = buf.get_mut(369 + 9) {
        *b = 64;
    }
    check_settle_at(
        counters,
        "669_r6",
        &buf,
        Some(600),
        369 + 10,
        Recognition::No,
    );
}

fn verify_oversized_and_clamping(counters: &mut Counters) -> bool {
    let max_u64 = u64::try_from(MODULE_MAX_BYTES).unwrap_or(u64::MAX);
    let over_u64 = max_u64.saturating_add(1);
    let mut oversized_ok = recognize_module(b"", Some(over_u64)) == Recognition::No
        && recognize_module(b"", Some(u64::MAX)) == Recognition::No;

    for (idx, &fmt) in ALL_FORMATS_IN_ORDER.iter().enumerate() {
        let hdr = make_minimal_format_header(fmt, idx);
        let at_1084 = hdr.get(..1_084).unwrap_or(&hdr);
        if recognize_module(at_1084, Some(over_u64)) != Recognition::No
            || recognize_module(at_1084, Some(u64::MAX)) != Recognition::No
            || recognize_module(at_1084, Some(max_u64)) != Recognition::Yes(fmt)
            || recognize_module(at_1084, None) != Recognition::Yes(fmt)
        {
            oversized_ok = false;
            counters.record_mismatch(format!("oversized total_len check failed for {fmt:?}"));
        }
    }

    let mut huge = vec![0_u8; MODULE_MAX_BYTES + 1];
    if let Some(m) = huge.get_mut(..17) {
        m.copy_from_slice(b"Extended Module: ");
    }
    if recognize_module(&huge, None) != Recognition::No
        || recognize_module(&huge, Some(over_u64)) != Recognition::No
    {
        oversized_ok = false;
        counters.record_mismatch(String::from("huge raw buffer failed oversized check"));
    }
    if let Some(p60) = huge.get(..60)
        && (recognize_module(p60, None) != Recognition::Yes(ModuleFormat::Xm)
            || recognize_module(p60, Some(over_u64)) != Recognition::No)
    {
        oversized_ok = false;
        counters.record_mismatch(String::from("huge prefix withheld/given mismatch"));
    }

    let xm_full = make_minimal_format_header(ModuleFormat::Xm, 0);
    expect_eq(
        counters,
        "clamp_xm_59",
        recognize_module(&xm_full, Some(59)),
        Recognition::No,
    );
    expect_eq(
        counters,
        "clamp_xm_60",
        recognize_module(&xm_full, Some(60)),
        Recognition::Yes(ModuleFormat::Xm),
    );
    let mod_full = make_minimal_format_header(ModuleFormat::Mod, 0);
    expect_eq(
        counters,
        "clamp_mod_1083",
        recognize_module(&mod_full, Some(1_083)),
        Recognition::No,
    );
    expect_eq(
        counters,
        "clamp_mod_1084",
        recognize_module(&mod_full, Some(1_084)),
        Recognition::Yes(ModuleFormat::Mod),
    );
    let mut mtm_with_s3m = make_minimal_format_header(ModuleFormat::Mtm, 0);
    lay_signature_beyond_cut(&mut mtm_with_s3m, 0, ModuleFormat::S3m, 0);
    expect_eq(
        counters,
        "clamp_mtm_s3m_48",
        recognize_module(&mtm_with_s3m, Some(48)),
        Recognition::Yes(ModuleFormat::S3m),
    );
    expect_eq(
        counters,
        "clamp_mtm_s3m_47",
        recognize_module(&mtm_with_s3m, Some(47)),
        Recognition::Yes(ModuleFormat::Mtm),
    );
    expect_eq(
        counters,
        "clamp_mtm_s3m_2",
        recognize_module(&mtm_with_s3m, Some(2)),
        Recognition::No,
    );
    expect_eq(
        counters,
        "clamp_zero",
        recognize_module(&mtm_with_s3m, Some(0)),
        Recognition::No,
    );

    oversized_ok
}

pub fn verify_explicit_edges(counters: &mut Counters) -> bool {
    verify_xm_and_overlaps(counters);
    verify_earliest_falsification(counters);
    verify_six69_early_rejection(counters);
    verify_oversized_and_clamping(counters)
}
