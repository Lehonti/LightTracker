use crate::convert::usize_to_u64;
use crate::formats::far::{FAR_SIGNATURE, parse_far_with};
use crate::formats::it::{IT_SIGNATURE, is_it, parse_it_with};
use crate::formats::mtm::{MTM_SIGNATURE, parse_mtm_with};
use crate::formats::protracker::{mod_signature_of, parse_mod_with};
use crate::formats::s3m::{S3M_SIGNATURE, S3M_SIGNATURE_AT, parse_s3m_with};
use crate::formats::six69::{is_six69, parse_six69_with};
use crate::formats::stm::{is_stm, parse_stm_with};
use crate::formats::ult::{ULT_SIGNATURE, parse_ult_with};
use crate::formats::xm::header_patterns::XM_MAGIC;
use crate::formats::xm::parse_xm_with;
use crate::model::diagnostics::OversizedByteCount;
use crate::model::formats::ModuleFormat;
use crate::model::refusals::ModuleError;
use crate::model::rule_axes::PlayAs;
use crate::model::song::{MODULE_MAX_BYTES, Parsed};

/// Matches format signatures in [`crate::READ_FORMATS`] precedence order.
#[must_use]
pub fn format_of(bytes: &[u8]) -> Option<ModuleFormat> {
    if bytes.starts_with(XM_MAGIC.as_bytes()) {
        return Some(ModuleFormat::Xm);
    }
    if bytes.get(S3M_SIGNATURE_AT..S3M_SIGNATURE_AT + S3M_SIGNATURE.len())
        == Some(S3M_SIGNATURE.as_slice())
    {
        return Some(ModuleFormat::S3m);
    }
    if bytes.starts_with(MTM_SIGNATURE) {
        return Some(ModuleFormat::Mtm);
    }
    if is_stm(bytes) {
        return Some(ModuleFormat::Stm);
    }
    if bytes.starts_with(ULT_SIGNATURE) {
        return Some(ModuleFormat::Ult);
    }
    if bytes.starts_with(FAR_SIGNATURE) {
        return Some(ModuleFormat::Far);
    }
    if is_it(bytes) {
        return Some(ModuleFormat::It);
    }
    if mod_signature_of(bytes).is_some() {
        return Some(ModuleFormat::Mod);
    }
    if is_six69(bytes) {
        return Some(ModuleFormat::Six69);
    }
    None
}

#[expect(
    clippy::panic,
    reason = "bytes.len() > MODULE_MAX_BYTES on valid host buffers satisfies OversizedByteCount"
)]
fn check_max_bytes(bytes: &[u8]) -> Result<(), ModuleError> {
    if bytes.len() > MODULE_MAX_BYTES {
        let Ok(oversized) = OversizedByteCount::new(usize_to_u64(bytes.len())) else {
            panic!("bytes.len() > MODULE_MAX_BYTES satisfies OversizedByteCount");
        };
        return Err(ModuleError::TooLarge { bytes: oversized });
    }
    Ok(())
}

fn dispatch_format(
    format: ModuleFormat,
    bytes: &[u8],
    play_as: PlayAs,
) -> Result<Parsed, ModuleError> {
    match format {
        ModuleFormat::Xm => parse_xm_with(bytes, play_as).map_err(ModuleError::from),
        ModuleFormat::S3m => parse_s3m_with(bytes, play_as).map_err(ModuleError::from),
        ModuleFormat::Mtm => parse_mtm_with(bytes, play_as).map_err(ModuleError::from),
        ModuleFormat::Stm => parse_stm_with(bytes, play_as).map_err(ModuleError::from),
        ModuleFormat::Ult => parse_ult_with(bytes, play_as).map_err(ModuleError::from),
        ModuleFormat::Far => parse_far_with(bytes, play_as).map_err(ModuleError::from),
        ModuleFormat::Mod => parse_mod_with(bytes, play_as).map_err(ModuleError::from),
        ModuleFormat::Six69 => parse_six69_with(bytes, play_as).map_err(ModuleError::from),
        ModuleFormat::It => parse_it_with(bytes, play_as).map_err(ModuleError::from),
    }
}

#[cfg(any(test, feature = "test-api"))]
pub(crate) fn parse_format_module(
    format: ModuleFormat,
    bytes: &[u8],
) -> Result<Parsed, ModuleError> {
    check_max_bytes(bytes)?;
    dispatch_format(format, bytes, PlayAs::Tracker)
}

/// Enforces [`MODULE_MAX_BYTES`] before inspecting signatures.
///
/// # Errors
/// Returns [`ModuleError::TooLarge`], [`ModuleError::UnknownFormat`] (including an incomplete XM preamble), or [`ModuleError::Refused`].
pub fn parse_module_with(bytes: &[u8], play_as: PlayAs) -> Result<Parsed, ModuleError> {
    check_max_bytes(bytes)?;
    let Some(fmt) = format_of(bytes) else {
        return Err(ModuleError::UnknownFormat);
    };
    dispatch_format(fmt, bytes, play_as)
}

/// Parses under [`PlayAs::Tracker`].
///
/// # Errors
/// Returns [`ModuleError::TooLarge`], [`ModuleError::UnknownFormat`], or [`ModuleError::Refused`].
pub fn parse_module(bytes: &[u8]) -> Result<Parsed, ModuleError> {
    parse_module_with(bytes, PlayAs::Tracker)
}

use crate::formats::protracker::{MOD_SIGNATURE_AT, MOD_SIGNATURES};
use crate::formats::six69::{
    AT_BREAKS, AT_MESSAGE, AT_ORDERS, AT_PATTERNS, AT_RESTART, AT_SAMPLES, AT_TEMPOS,
    HEADER_BYTES as SIX69_HEADER_BYTES, LIST_ENTRIES as SIX69_LIST_ENTRIES,
    MAX_MESSAGE_CONTROLS as SIX69_MAX_MESSAGE_CONTROLS, MAX_PATTERNS as SIX69_MAX_PATTERNS,
    MAX_SAMPLES as SIX69_MAX_SAMPLES, MAX_TEMPO as SIX69_MAX_TEMPO,
    MESSAGE_CONTROL_HIGH_EXCL as SIX69_CONTROL_HIGH_EXCL,
    MESSAGE_CONTROL_LOW_EXCL as SIX69_CONTROL_LOW_EXCL, ORDER_MARKER as SIX69_ORDER_MARKER,
    PATTERN_ROWS as SIX69_PATTERN_ROWS, SIX69_MAGIC_COMPOSER, SIX69_MAGIC_UNIS,
};
use crate::formats::stm::{
    FILE_TYPE as STM_FILE_TYPE, FILE_TYPE_AT as STM_FILE_TYPE_AT, STM_TRACKER_NAMES,
    TRACKER_AT as STM_TRACKER_AT, TRACKER_BYTES as STM_TRACKER_BYTES,
};
use crate::formats::xm::header_patterns::PREAMBLE_BYTES as XM_PREAMBLE_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Recognition {
    /// Settled: no trailing bytes can change the matched format.
    Yes(ModuleFormat),
    /// Settled: unrecognized or exceeds [`MODULE_MAX_BYTES`] regardless of trailing bytes.
    No,
    More,
}

impl Recognition {
    /// Minimum leading bytes from offset `0` guaranteed to settle [`recognize_module`].
    pub const SETTLING_BYTES: usize = {
        let [first_mod_sig, ..] = MOD_SIGNATURES;
        let mut remaining: &[usize] = &[
            XM_PREAMBLE_BYTES,
            S3M_SIGNATURE_AT + S3M_SIGNATURE.len(),
            MTM_SIGNATURE.len(),
            STM_FILE_TYPE_AT + 1,
            ULT_SIGNATURE.len(),
            FAR_SIGNATURE.len(),
            MOD_SIGNATURE_AT + first_mod_sig.len(),
            SIX69_HEADER_BYTES,
        ];
        let mut best = 0;
        while let [head, rest @ ..] = remaining {
            if *head > best {
                best = *head;
            }
            remaining = rest;
        }
        best
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FormatStatus {
    Matched,
    Undecided,
    Impossible,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XmStatus {
    Matched,
    RejectedByShortPreamble,
    Undecided,
    UndecidedBlockOnly,
    Impossible,
}

#[inline]
const fn total_below(total_len: Option<u64>, min_len: usize) -> bool {
    match total_len {
        Some(total) => total < usize_to_u64(min_len),
        None => false,
    }
}

#[inline]
fn classify_fixed_bytes(
    prefix: &[u8],
    total_len: Option<u64>,
    offset: usize,
    expected: &[u8],
) -> FormatStatus {
    let end = offset + expected.len();
    if total_below(total_len, end) {
        return FormatStatus::Impossible;
    }
    let available_end = prefix.len().min(end);
    if available_end > offset {
        let check_len = available_end - offset;
        if prefix.get(offset..available_end) != expected.get(..check_len) {
            return FormatStatus::Impossible;
        }
        if check_len == expected.len() {
            return FormatStatus::Matched;
        }
    }
    FormatStatus::Undecided
}

#[inline]
fn classify_xm(prefix: &[u8], total_len: Option<u64>) -> XmStatus {
    let preamble_u64 = usize_to_u64(XM_PREAMBLE_BYTES);
    match classify_fixed_bytes(prefix, total_len, 0, XM_MAGIC.as_bytes()) {
        FormatStatus::Impossible => XmStatus::Impossible,
        FormatStatus::Matched => {
            if prefix.len() >= XM_PREAMBLE_BYTES || total_len.is_some_and(|l| l >= preamble_u64) {
                XmStatus::Matched
            } else if total_len.is_some_and(|l| l < preamble_u64) {
                XmStatus::RejectedByShortPreamble
            } else {
                XmStatus::Undecided
            }
        }
        FormatStatus::Undecided => {
            if total_len.is_some_and(|l| l < preamble_u64) {
                XmStatus::UndecidedBlockOnly
            } else {
                XmStatus::Undecided
            }
        }
    }
}

#[inline]
fn classify_stm(prefix: &[u8], total_len: Option<u64>) -> FormatStatus {
    let min_len = STM_FILE_TYPE_AT + 1;
    if total_below(total_len, min_len) {
        return FormatStatus::Impossible;
    }
    if let Some(&file_type) = prefix.get(STM_FILE_TYPE_AT)
        && file_type != STM_FILE_TYPE
    {
        return FormatStatus::Impossible;
    }
    let tracker_end = STM_TRACKER_AT + STM_TRACKER_BYTES;
    if prefix.len() > STM_TRACKER_AT {
        let available_end = prefix.len().min(tracker_end);
        let check_len = available_end - STM_TRACKER_AT;
        let Some(slice) = prefix.get(STM_TRACKER_AT..available_end) else {
            return FormatStatus::Impossible;
        };
        let matches_any = STM_TRACKER_NAMES
            .iter()
            .any(|name| name.get(..check_len) == Some(slice));
        if !matches_any {
            return FormatStatus::Impossible;
        }
    }
    if prefix.len() >= min_len {
        FormatStatus::Matched
    } else {
        FormatStatus::Undecided
    }
}

#[inline]
fn classify_mod(prefix: &[u8], total_len: Option<u64>) -> FormatStatus {
    let mut any_undecided = false;
    for sig in MOD_SIGNATURES {
        match classify_fixed_bytes(prefix, total_len, MOD_SIGNATURE_AT, sig.as_bytes()) {
            FormatStatus::Matched => return FormatStatus::Matched,
            FormatStatus::Undecided => any_undecided = true,
            FormatStatus::Impossible => {}
        }
    }
    if any_undecided {
        FormatStatus::Undecided
    } else {
        FormatStatus::Impossible
    }
}

#[inline]
fn classify_six69(prefix: &[u8], total_len: Option<u64>) -> FormatStatus {
    if total_below(total_len, SIX69_HEADER_BYTES) {
        return FormatStatus::Impossible;
    }
    let composer = classify_fixed_bytes(prefix, total_len, 0, SIX69_MAGIC_COMPOSER);
    let unis = classify_fixed_bytes(prefix, total_len, 0, SIX69_MAGIC_UNIS);
    if matches!(composer, FormatStatus::Impossible) && matches!(unis, FormatStatus::Impossible) {
        return FormatStatus::Impossible;
    }
    if prefix.len() > AT_MESSAGE {
        let msg_end = prefix.len().min(AT_SAMPLES);
        let controls = prefix
            .get(AT_MESSAGE..msg_end)
            .unwrap_or(&[])
            .iter()
            .filter(|&&b| b > SIX69_CONTROL_LOW_EXCL && b < SIX69_CONTROL_HIGH_EXCL)
            .count();
        if controls > SIX69_MAX_MESSAGE_CONTROLS {
            return FormatStatus::Impossible;
        }
    }
    if prefix
        .get(AT_SAMPLES)
        .is_some_and(|&s| s > SIX69_MAX_SAMPLES)
        || prefix
            .get(AT_PATTERNS)
            .is_some_and(|&p| p > SIX69_MAX_PATTERNS)
        || prefix
            .get(AT_RESTART)
            .is_some_and(|&r| usize::from(r) >= SIX69_LIST_ENTRIES)
    {
        return FormatStatus::Impossible;
    }
    let orders_avail = prefix
        .len()
        .saturating_sub(AT_ORDERS)
        .min(SIX69_LIST_ENTRIES);
    for index in 0..orders_avail {
        if let Some(&order) = prefix.get(AT_ORDERS + index)
            && usize::from(order) >= SIX69_LIST_ENTRIES
            && order < SIX69_ORDER_MARKER
        {
            return FormatStatus::Impossible;
        }
    }
    let tempos_avail = prefix
        .len()
        .saturating_sub(AT_TEMPOS)
        .min(SIX69_LIST_ENTRIES);
    for index in 0..tempos_avail {
        if let (Some(&order), Some(&tempo)) =
            (prefix.get(AT_ORDERS + index), prefix.get(AT_TEMPOS + index))
            && (tempo > SIX69_MAX_TEMPO || (usize::from(order) < SIX69_LIST_ENTRIES && tempo == 0))
        {
            return FormatStatus::Impossible;
        }
    }
    let breaks_avail = prefix
        .len()
        .saturating_sub(AT_BREAKS)
        .min(SIX69_LIST_ENTRIES);
    for index in 0..breaks_avail {
        if let Some(&brk) = prefix.get(AT_BREAKS + index)
            && usize::from(brk) >= SIX69_PATTERN_ROWS
        {
            return FormatStatus::Impossible;
        }
    }
    if prefix.len() >= SIX69_HEADER_BYTES {
        FormatStatus::Matched
    } else {
        FormatStatus::Undecided
    }
}

/// Zero-allocating prefix recognition matching [`parse_module`]'s format decision.
///
/// Exceeding [`MODULE_MAX_BYTES`] returns [`Recognition::No`] immediately. When `total_len` is
/// `Some(len)` and `len < prefix.len()`, only `prefix[..len]` is inspected.
#[inline]
#[must_use]
pub fn recognize_module(prefix: &[u8], total_len: Option<u64>) -> Recognition {
    let effective = match total_len {
        Some(total) => {
            if total > usize_to_u64(MODULE_MAX_BYTES) {
                return Recognition::No;
            }
            let limit = usize::try_from(total).unwrap_or(prefix.len());
            prefix.get(..limit).unwrap_or(prefix)
        }
        None => {
            if prefix.len() > MODULE_MAX_BYTES {
                return Recognition::No;
            }
            prefix
        }
    };

    let xm_status = classify_xm(effective, total_len);
    match xm_status {
        XmStatus::Matched => return Recognition::Yes(ModuleFormat::Xm),
        XmStatus::RejectedByShortPreamble => return Recognition::No,
        XmStatus::Undecided => return Recognition::More,
        XmStatus::UndecidedBlockOnly | XmStatus::Impossible => {}
    }

    let lower_ranks: [(ModuleFormat, FormatStatus); 8] = [
        (
            ModuleFormat::S3m,
            classify_fixed_bytes(effective, total_len, S3M_SIGNATURE_AT, S3M_SIGNATURE),
        ),
        (
            ModuleFormat::Mtm,
            classify_fixed_bytes(effective, total_len, 0, MTM_SIGNATURE),
        ),
        (ModuleFormat::Stm, classify_stm(effective, total_len)),
        (
            ModuleFormat::Ult,
            classify_fixed_bytes(effective, total_len, 0, ULT_SIGNATURE),
        ),
        (
            ModuleFormat::Far,
            classify_fixed_bytes(effective, total_len, 0, FAR_SIGNATURE),
        ),
        (
            ModuleFormat::It,
            classify_fixed_bytes(effective, total_len, 0, IT_SIGNATURE),
        ),
        (ModuleFormat::Mod, classify_mod(effective, total_len)),
        (ModuleFormat::Six69, classify_six69(effective, total_len)),
    ];

    if matches!(xm_status, XmStatus::UndecidedBlockOnly) {
        let any_lower_reachable = lower_ranks
            .iter()
            .any(|&(_, status)| !matches!(status, FormatStatus::Impossible));
        return if any_lower_reachable {
            Recognition::More
        } else {
            Recognition::No
        };
    }

    for (fmt, status) in lower_ranks {
        match status {
            FormatStatus::Matched => return Recognition::Yes(fmt),
            FormatStatus::Undecided => return Recognition::More,
            FormatStatus::Impossible => {}
        }
    }
    Recognition::No
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::{format_of, parse_module};
    use crate::model::formats::ModuleFormat;
    use crate::model::refusals::ModuleError;
    use crate::model::song::MODULE_MAX_BYTES;

    fn valid_six69_header(buf: &mut [u8]) {
        if let Some(m) = buf.get_mut(..2) {
            m.copy_from_slice(b"if");
        }
        if let Some(s) = buf.get_mut(110) {
            *s = 1;
        }
        if let Some(p) = buf.get_mut(111) {
            *p = 1;
        }
        if let Some(r) = buf.get_mut(112) {
            *r = 0;
        }
        if let Some(orders) = buf.get_mut(113..241) {
            orders.fill(0xff);
            if let Some(first) = orders.first_mut() {
                *first = 0;
            }
        }
        if let Some(tempos) = buf.get_mut(241..369) {
            tempos.fill(4);
        }
        if let Some(breaks) = buf.get_mut(369..497) {
            breaks.fill(63);
        }
    }

    #[test]
    fn format_of_obeys_read_formats_signature_precedence() {
        assert_eq!(format_of(&[]), None);
        assert!(matches!(parse_module(&[]), Err(ModuleError::UnknownFormat)));

        let mut buf = vec![0_u8; 1_100];
        valid_six69_header(&mut buf);
        assert_eq!(format_of(&buf), Some(ModuleFormat::Six69));

        if let Some(mod_sig) = buf.get_mut(1080..1084) {
            mod_sig.copy_from_slice(b"M.K.");
        }
        assert_eq!(format_of(&buf), Some(ModuleFormat::Mod));

        if let Some(it_sig) = buf.get_mut(..4) {
            it_sig.copy_from_slice(b"IMPM");
        }
        assert_eq!(format_of(&buf), Some(ModuleFormat::It));

        if let Some(far_sig) = buf.get_mut(..4) {
            far_sig.copy_from_slice(b"FAR\xfe");
        }
        assert_eq!(format_of(&buf), Some(ModuleFormat::Far));

        if let Some(ult_sig) = buf.get_mut(..14) {
            ult_sig.copy_from_slice(b"MAS_UTrack_V00");
        }
        assert_eq!(format_of(&buf), Some(ModuleFormat::Ult));

        if let Some(stm_name) = buf.get_mut(20..28) {
            stm_name.copy_from_slice(b"!Scream!");
        }
        if let Some(stm_ft) = buf.get_mut(29) {
            *stm_ft = 2;
        }
        assert_eq!(format_of(&buf), Some(ModuleFormat::Stm));

        if let Some(mtm_sig) = buf.get_mut(..3) {
            mtm_sig.copy_from_slice(b"MTM");
        }
        assert_eq!(format_of(&buf), Some(ModuleFormat::Mtm));

        if let Some(s3m_sig) = buf.get_mut(44..48) {
            s3m_sig.copy_from_slice(b"SCRM");
        }
        assert_eq!(format_of(&buf), Some(ModuleFormat::S3m));

        if let Some(xm_sig) = buf.get_mut(..17) {
            xm_sig.copy_from_slice(b"Extended Module: ");
        }
        assert_eq!(format_of(&buf), Some(ModuleFormat::Xm));
    }

    #[test]
    fn parse_module_rejects_oversized_before_signature_check() {
        let mut huge = vec![0_u8; MODULE_MAX_BYTES + 1];
        assert_eq!(format_of(&huge), None);
        assert!(
            matches!(parse_module(&huge), Err(ModuleError::TooLarge { bytes }) if bytes.get() == 67_108_865)
        );

        if let Some(s3m_sig) = huge.get_mut(44..48) {
            s3m_sig.copy_from_slice(b"SCRM");
        }
        if let Some(mod_sig) = huge.get_mut(1080..1084) {
            mod_sig.copy_from_slice(b"M.K.");
        }
        assert_eq!(format_of(&huge), Some(ModuleFormat::S3m));
        assert!(
            matches!(parse_module(&huge), Err(ModuleError::TooLarge { bytes }) if bytes.get() == 67_108_865)
        );

        if let Some(xm_sig) = huge.get_mut(..17) {
            xm_sig.copy_from_slice(b"Extended Module: ");
        }
        assert_eq!(format_of(&huge), Some(ModuleFormat::Xm));
        assert!(
            matches!(parse_module(&huge), Err(ModuleError::TooLarge { bytes }) if bytes.get() == 67_108_865)
        );
    }
}
