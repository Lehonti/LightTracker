use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::convert::usize_to_u64;
use crate::formats::message::field_text;
use crate::formats::openmpt::xm_openmpt_profile;
use crate::formats::reader::ByteReader;
use crate::formats::shared::warn_unstored_orders;
use crate::model::diagnostics::OversizedByteCount;
use crate::model::formats::ModuleFormat;
use crate::model::refusals::XmError;
use crate::model::rule_axes::PlayAs;
use crate::model::song::{
    Amplification, GlobalVolume, MODULE_MAX_BYTES, Module, ModuleParts, Parsed,
};

pub(crate) mod header_patterns;
mod instruments;

#[cfg(any(test, feature = "test-api"))]
pub use header_patterns::{XM_MAGIC, fast_tracker_rules};

use header_patterns::{
    PREAMBLE_BYTES, START_GLOBAL_VOLUME, XM_MAGIC as HEADER_XM_MAGIC,
    fast_tracker_rules as build_fast_tracker_rules, read_patterns, read_preamble_and_header,
};
use instruments::read_instruments;

/// # Errors
/// Returns [`XmError::TooLarge`], [`XmError::NotXm`], or [`XmError::Refused`].
#[cfg(any(test, feature = "test-api"))]
pub fn parse_xm(bytes: &[u8]) -> Result<Parsed, XmError> {
    parse_xm_with(bytes, PlayAs::Tracker)
}

#[expect(
    clippy::panic,
    reason = "all order indices < 256, global volume 64, finite positive amplification, and patterns/instruments satisfy Module::new"
)]
pub(crate) fn parse_xm_with(bytes: &[u8], play_as: PlayAs) -> Result<Parsed, XmError> {
    if bytes.len() > MODULE_MAX_BYTES {
        let Ok(oversized) = OversizedByteCount::new(usize_to_u64(bytes.len())) else {
            panic!("bytes.len() > MODULE_MAX_BYTES satisfies OversizedByteCount");
        };
        return Err(XmError::TooLarge { bytes: oversized });
    }
    if bytes.len() < PREAMBLE_BYTES
        || bytes.get(..HEADER_XM_MAGIC.len()) != Some(HEADER_XM_MAGIC.as_bytes())
    {
        return Err(XmError::NotXm);
    }

    let mut reader = ByteReader::new(bytes);
    let mut warnings = Vec::new();
    let head = read_preamble_and_header(&mut reader, &mut warnings)?;
    let patterns = read_patterns(&mut reader, head.patterns_count, head.channels)?;
    let (rules, amp_value, charset, title) = match play_as {
        PlayAs::Tracker => (
            build_fast_tracker_rules(head.periods),
            1.0,
            head.charset,
            head.title,
        ),
        PlayAs::Openmpt => {
            let profile = xm_openmpt_profile(
                bytes,
                head.channels.get(),
                head.periods,
                head.header_size,
                head.header_flags,
                reader.at(),
                head.instruments_count,
            );
            let title = if profile.charset == head.charset {
                head.title
            } else {
                field_text(&head.title_bytes, profile.charset).into_boxed_str()
            };
            (profile.rules, profile.amplification, profile.charset, title)
        }
    };
    let instruments = read_instruments(
        &mut reader,
        head.instruments_count,
        (charset, play_as),
        &mut warnings,
    )?;

    warn_unstored_orders(
        head.orders.as_slice(),
        |pattern| usize::from(pattern) < patterns.len(),
        &mut warnings,
    );

    let (Ok(global_volume), Ok(amplification)) = (
        GlobalVolume::new(START_GLOBAL_VOLUME),
        Amplification::new(amp_value),
    ) else {
        panic!("constant global volume 64 and positive finite amplification are valid");
    };
    let Ok(module) = Module::new(ModuleParts {
        format: ModuleFormat::Xm,
        rules,
        title,
        tracker: head.tracker,
        channels: head.channels,
        channel_pans: None,
        orders: head.orders,
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: head.restart_order,
        patterns,
        instruments,
        default_speed: head.default_speed,
        default_tempo: head.default_tempo,
        global_volume,
        amplification,
    }) else {
        panic!("validated XM parts satisfy Module::new");
    };

    Ok(Parsed::new(module, warnings.into_boxed_slice()))
}
