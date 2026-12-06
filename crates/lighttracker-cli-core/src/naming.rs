use core::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use lighttracker_engine::MODULE_EXTENSIONS;
#[cfg(test)]
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

const MAX_OUTPUT_STEM_CHARS: usize = 120;
const MAX_OUTPUT_FILENAME_BYTES: usize = 255;

#[derive(Debug, Default)]
pub(crate) struct OutputNameTable {
    taken: BTreeSet<String>,
    next_suffix: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DerivedOutputName {
    pub filename: String,
    pub used_content_id_fallback: bool,
}

/// `true` if `name` has a non-empty stem and ASCII case-insensitive supported module extension.
#[must_use]
pub fn is_module_name(name: &str) -> bool {
    let base = basename_of(name);
    let lower = base.to_ascii_lowercase();
    MODULE_EXTENSIONS
        .iter()
        .any(|ext| lower.ends_with(ext) && lower.len() > ext.len())
}

/// Locale/OS-independent natural order (`track 2` < `track 10`), NFC case-insensitive with deterministic tie-breaker.
#[must_use]
pub fn by_reading_order(a: &str, b: &str) -> Ordering {
    let (na_owned, nb_owned);
    let (na, nb): (&str, &str) = if a.is_ascii() && b.is_ascii() {
        (a, b)
    } else {
        na_owned = a.nfc().collect::<String>();
        nb_owned = b.nfc().collect::<String>();
        (na_owned.as_str(), nb_owned.as_str())
    };
    let mut ai = na.chars().peekable();
    let mut bi = nb.chars().peekable();

    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => break,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let da = take_ascii_digits(&mut ai);
                let db = take_ascii_digits(&mut bi);
                let ord = compare_numeric_runs(&da, &db);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(_), Some(_)) => {
                let ca = ai.next().unwrap_or('\0');
                let cb = bi.next().unwrap_or('\0');
                let ord = ca.to_lowercase().cmp(cb.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
    na.cmp(nb).then_with(|| a.cmp(b))
}

fn take_ascii_digits(iter: &mut core::iter::Peekable<core::str::Chars<'_>>) -> String {
    let mut out = String::new();
    while let Some(&ch) = iter.peek() {
        if ch.is_ascii_digit() {
            out.push(ch);
            let _ = iter.next();
        } else {
            break;
        }
    }
    out
}

fn compare_numeric_runs(a: &str, b: &str) -> Ordering {
    let ta = a.trim_start_matches('0');
    let tb = b.trim_start_matches('0');
    ta.len()
        .cmp(&tb.len())
        .then_with(|| ta.cmp(tb))
        .then_with(|| a.len().cmp(&b.len()))
}

#[must_use]
fn basename_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn stem_of(basename: &str) -> &str {
    match basename.rfind('.') {
        Some(dot) if dot > 0 => basename.get(..dot).unwrap_or(basename),
        Some(_) | None => basename,
    }
}

#[must_use]
fn is_safe_output_stem(nfc_stem: &str) -> bool {
    if nfc_stem.is_empty() || nfc_stem.chars().count() > MAX_OUTPUT_STEM_CHARS {
        return false;
    }
    if nfc_stem.starts_with('.') || nfc_stem.starts_with('-') {
        return false;
    }
    if nfc_stem.ends_with('.') || nfc_stem.ends_with(' ') {
        return false;
    }
    if !nfc_stem.chars().all(is_allowed_filename_char) {
        return false;
    }
    if is_windows_reserved_device(nfc_stem) {
        return false;
    }
    true
}

fn is_allowed_filename_char(c: char) -> bool {
    if c.is_control() {
        return false;
    }
    c.is_alphabetic()
        || c.is_numeric()
        || unicode_normalization::char::is_combining_mark(c)
        || matches!(c, ' ' | '-' | '_' | '.' | ',' | '+' | '(' | ')' | '\'')
}

fn is_windows_reserved_device(stem: &str) -> bool {
    let head = stem.split('.').next().unwrap_or(stem).trim_end_matches(' ');
    let upper = head.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    if let Some(rest) = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
    {
        let mut chars = rest.chars();
        if let (Some(d), None) = (chars.next(), chars.next()) {
            return matches!(d, '0'..='9' | '\u{00b9}' | '\u{00b2}' | '\u{00b3}');
        }
    }
    false
}

#[cfg(test)]
fn content_id_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use core::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

// Normalize to NFC after folding so canonically equivalent folded strings (e.g. İ+U+0323 vs ị+U+0307) share one key.
fn casefold_nfc_key(s: &str) -> String {
    let mut folded = String::with_capacity(s.len());
    for ch in s.nfc() {
        match ch {
            '\u{03c2}' => folded.push('\u{03c3}'),
            '\u{00df}' | '\u{1e9e}' => folded.push_str("ss"),
            _ => {
                for lower in ch.to_lowercase() {
                    folded.push(lower);
                }
            }
        }
    }
    folded.nfc().collect()
}

pub(crate) fn derive_output_name_with_digest(
    input_display: &str,
    content_digest_hex: &str,
    extension_with_dot: &str,
    table: &mut OutputNameTable,
) -> DerivedOutputName {
    let base = basename_of(input_display);
    let raw_stem = stem_of(base);
    let nfc_stem: String = raw_stem.nfc().collect();

    if is_safe_output_stem(&nfc_stem) {
        let candidate = format!("{nfc_stem}{extension_with_dot}");
        if candidate.len() <= MAX_OUTPUT_FILENAME_BYTES {
            let key = casefold_nfc_key(&candidate);
            if table.taken.insert(key) {
                return DerivedOutputName {
                    filename: candidate,
                    used_content_id_fallback: false,
                };
            }
        }
    }

    let base_candidate = format!("{content_digest_hex}{extension_with_dot}");
    let base_key = casefold_nfc_key(&base_candidate);
    if table.taken.insert(base_key.clone()) {
        return DerivedOutputName {
            filename: base_candidate,
            used_content_id_fallback: true,
        };
    }
    let next = table.next_suffix.entry(base_key).or_insert(2);
    loop {
        let suffix = *next;
        *next = suffix.saturating_add(1);
        let candidate = format!("{content_digest_hex}-{suffix}{extension_with_dot}");
        let key = casefold_nfc_key(&candidate);
        if table.taken.insert(key) {
            return DerivedOutputName {
                filename: candidate,
                used_content_id_fallback: true,
            };
        }
    }
}

#[cfg(test)]
fn derive_output_name(
    input_display: &str,
    input_bytes: &[u8],
    extension_with_dot: &str,
    table: &mut OutputNameTable,
) -> DerivedOutputName {
    let digest = content_id_hex(input_bytes);
    derive_output_name_with_digest(input_display, &digest, extension_with_dot, table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_module_name_accepts_all_8_extensions_case_insensitively_and_rejects_bare_ext() {
        for ext in MODULE_EXTENSIONS {
            assert!(is_module_name(&format!("song{ext}")));
            assert!(is_module_name(&format!(
                "dir/SONG{}",
                ext.to_ascii_uppercase()
            )));
            assert!(!is_module_name(ext));
        }
        assert!(!is_module_name("readme.txt"));
        assert!(!is_module_name("song.wav"));
    }

    #[test]
    fn by_reading_order_sorts_numerically_and_deterministically() {
        let mut names = vec!["track10.xm", "track2.xm", "track1.xm", "Track2.xm"];
        names.sort_by(|a, b| by_reading_order(a, b));
        assert_eq!(
            names,
            vec!["track1.xm", "Track2.xm", "track2.xm", "track10.xm"]
        );

        let mut unicode = vec![
            "cafe\u{0301} 10.xm",
            "caf\u{00e9} 2.xm",
            "cafe\u{0301} 1.xm",
        ];
        unicode.sort_by(|a, b| by_reading_order(a, b));
        assert_eq!(
            unicode,
            vec![
                "cafe\u{0301} 1.xm",
                "caf\u{00e9} 2.xm",
                "cafe\u{0301} 10.xm"
            ]
        );
    }

    #[test]
    fn derive_output_name_preserves_nfc_unicode_and_falls_back_on_hazards_and_collisions() {
        let mut taken = OutputNameTable::default();
        let nfd_input = "fotos/an\u{0303}o nuevo.xm";
        let kept = derive_output_name(nfd_input, b"abc", ".wav", &mut taken);
        assert!(!kept.used_content_id_fallback);
        assert_eq!(kept.filename, "a\u{00f1}o nuevo.wav");

        let collided = derive_output_name("A\u{00d1}O NUEVO.XM", b"def", ".wav", &mut taken);
        assert!(collided.used_content_id_fallback);
        assert!(collided.filename.ends_with(".wav"));
        assert_eq!(collided.filename.len(), 68);

        // İ+U+0323 vs ị+U+0307, ΟΣ vs Οσ, ß vs SS
        let i_first = derive_output_name("\u{0130}\u{0323}.xm", b"i1", ".wav", &mut taken);
        let i_second = derive_output_name("\u{1ecb}\u{0307}.xm", b"i2", ".wav", &mut taken);
        assert!(!i_first.used_content_id_fallback);
        assert!(i_second.used_content_id_fallback);

        let sigma_first = derive_output_name("\u{039f}\u{03a3}.xm", b"s1", ".wav", &mut taken);
        let sigma_second = derive_output_name("\u{039f}\u{03c2}.xm", b"s2", ".wav", &mut taken);
        assert!(!sigma_first.used_content_id_fallback);
        assert!(sigma_second.used_content_id_fallback);

        let sharp_first = derive_output_name("stra\u{00df}e.xm", b"b1", ".wav", &mut taken);
        let sharp_second = derive_output_name("STRASSE.xm", b"b2", ".wav", &mut taken);
        assert!(!sharp_first.used_content_id_fallback);
        assert!(sharp_second.used_content_id_fallback);

        // 100 CJK chars = 300 UTF-8 bytes > 255 NAME_MAX
        let long_cjk = format!("{}.xm", "\u{6f22}".repeat(100));
        let cjk_res = derive_output_name(&long_cjk, b"cjk", ".wav", &mut taken);
        assert!(cjk_res.used_content_id_fallback);
        assert!(cjk_res.filename.len() <= MAX_OUTPUT_FILENAME_BYTES);

        for expected in 0..4_u32 {
            let res = derive_output_name(".dup.xm", b"same-bytes", ".wav", &mut taken);
            assert!(res.used_content_id_fallback);
            if expected == 0 {
                assert!(!res.filename.contains('-'));
            } else {
                assert!(res.filename.ends_with(&format!("-{}.wav", expected + 1)));
            }
        }

        let quoted = derive_output_name("demo '01'.xm", b"q01", ".wav", &mut taken);
        assert!(!quoted.used_content_id_fallback);
        assert_eq!(quoted.filename, "demo '01'.wav");

        for bad in [
            ".hidden.xm",
            "-flag.xm",
            "trailing .xm",
            "bidi\u{202e}name.xm",
            "CON.xm",
            "CON .foo.xm",
            "COM0.xm",
            "LPT\u{00b2}.xm",
            "nul.test.xm",
            "bad:name.xm",
        ] {
            let res = derive_output_name(bad, bad.as_bytes(), ".wav", &mut taken);
            assert!(
                res.used_content_id_fallback,
                "expected fallback for {bad:?}"
            );
        }
    }
}
