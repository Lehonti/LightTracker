use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::model::diagnostics::{
    InstrumentPart, OutOfRangeOrderIndex, ParseWarning, PatternCellCount, SampleIndex, SamplePart,
};
use crate::model::instrument::{
    FADE_FULL, Instrument, InstrumentParts, KEYMAP_NOTES, MIDDLE_C_RATE, MiddleCRate, NonEmptyVec,
    Sample, SampleLoop, SampleParts, SampleVolume, Tuning, VibratoType,
};
use crate::model::order_list::ExtraOrders;
use crate::model::song::{CELL_BYTES, CellField, ChannelPan, MAX_ORDERS, Pattern};
use crate::tables::effect_codes::Effect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderCodes {
    pub(super) ends: &'static [u8],
    pub(super) marker: Option<u8>,
}

pub const SCREAM_TRACKER_CODES: OrderCodes = OrderCodes {
    ends: &[255],
    marker: Some(254),
};

fn names_pattern(entry: u8, codes: OrderCodes) -> bool {
    if let Some(marker) = codes.marker
        && entry == marker
    {
        return false;
    }
    !codes.ends.contains(&entry)
}

fn is_end_entry(entry: Option<u8>, codes: OrderCodes) -> bool {
    entry.is_none_or(|byte| codes.ends.contains(&byte))
}

/// Validated order table (`<= MAX_ORDERS`) with at least one pattern-naming entry.
#[derive(Debug, Clone, Copy)]
pub struct ListWithSong<'a> {
    entries: &'a [u8],
    codes: OrderCodes,
    start: usize,
}

/// Returns `None` if `entries.len() > MAX_ORDERS` or no entry names a pattern.
#[must_use]
pub fn list_with_song(entries: &[u8], codes: OrderCodes) -> Option<ListWithSong<'_>> {
    if entries.len() > MAX_ORDERS {
        return None;
    }
    let start = entries
        .iter()
        .position(|&entry| names_pattern(entry, codes))?;
    Some(ListWithSong {
        entries,
        codes,
        start,
    })
}

#[derive(Debug, Clone)]
pub struct SongOrders {
    pub orders: NonEmptyVec<u8>,
    /// Strictly ascending order indices (`< orders.len() - 1`) followed by an end code.
    pub sequence_ends: Box<[u16]>,
    /// File-order -> kept-order map (`orders.len()` = end of list); `None` when identity.
    pub jump_targets: Option<Box<[u16]>>,
    pub(super) extra_orders: Option<Box<ExtraOrders>>,
}

#[expect(
    clippy::panic,
    reason = "entries.len() <= 65_535 and validated primary orders satisfy ExtraOrders::new"
)]
pub(super) fn build_extra_orders(
    entries: &[u8],
    codes: OrderCodes,
    kept: &[bool],
    first_len: usize,
    order_at: &[u16],
) -> Option<Box<ExtraOrders>> {
    if first_len == 0 || entries.len() > MAX_ORDERS {
        return None;
    }
    let mut extra_vec = Vec::new();
    let mut unified_at = order_at.to_vec();
    for (at, &entry) in entries.iter().enumerate() {
        let is_kept = kept.get(at).copied().unwrap_or(false);
        if !is_kept && names_pattern(entry, codes) {
            let unified = first_len.saturating_add(extra_vec.len());
            let ord_u16 =
                u16::try_from(unified).unwrap_or_else(|_| panic!("unified order exceeds u16"));
            extra_vec.push(entry);
            if let Some(slot) = unified_at.get_mut(at) {
                *slot = ord_u16;
            }
        }
    }
    if extra_vec.is_empty() {
        return None;
    }

    let total_orders = first_len.saturating_add(extra_vec.len());
    let total_u16 =
        u16::try_from(total_orders).unwrap_or_else(|_| panic!("total_orders exceeds u16"));
    let mut file_scan_order = Vec::with_capacity(total_orders);
    for &ord in &unified_at {
        if ord != u16::MAX {
            file_scan_order.push(ord);
        }
    }

    let mut next_order = vec![total_u16; total_orders];
    let mut all_jump_targets = vec![total_u16; entries.len()];
    let mut next_non_marker = entries.len();
    for at in (0..entries.len()).rev() {
        let ord = unified_at.get(at).copied().unwrap_or(u16::MAX);
        if ord != u16::MAX {
            let succ = unified_at
                .get(next_non_marker)
                .copied()
                .filter(|&target| target != u16::MAX)
                .unwrap_or(total_u16);
            if let Some(slot) = next_order.get_mut(usize::from(ord)) {
                *slot = succ;
            }
        }
        if entries.get(at).copied() != codes.marker {
            next_non_marker = at;
        }
        let target = unified_at
            .get(next_non_marker)
            .copied()
            .filter(|&t| t != u16::MAX)
            .unwrap_or(total_u16);
        if let Some(slot) = all_jump_targets.get_mut(at) {
            *slot = target;
        }
    }

    let Ok(extra) = ExtraOrders::new(
        first_len,
        extra_vec.into_boxed_slice(),
        next_order.into_boxed_slice(),
        all_jump_targets.into_boxed_slice(),
        file_scan_order.into_boxed_slice(),
    ) else {
        panic!("constructed ExtraOrders satisfies all structural invariants");
    };
    Some(Box::new(extra))
}

fn collect_new_jumps(
    pattern: Option<&Pattern>,
    jumps: &impl Fn(u8) -> bool,
    seen_jump: &mut [bool; 256],
    pending: &mut Vec<usize>,
) {
    let Some(pat) = pattern else {
        return;
    };
    for cell in pat.cells().chunks_exact(CELL_BYTES) {
        let effect = cell.get(CellField::Effect.offset()).copied().unwrap_or(0);
        if jumps(effect) {
            let param = usize::from(
                cell.get(CellField::Parameter.offset())
                    .copied()
                    .unwrap_or(0),
            );
            if let Some(slot) = seen_jump.get_mut(param)
                && !*slot
            {
                *slot = true;
                pending.push(param);
            }
        }
    }
}

/// Reachable order list, `sequence_ends`, and `jump_targets` using shared effect jump codes.
#[must_use]
pub fn song_of(list: &ListWithSong<'_>, patterns: &[Pattern]) -> SongOrders {
    song_jumping_by(list, patterns, |effect| {
        matches!(
            Effect::from_byte(effect),
            Some(Effect::Jump | Effect::JumpAtPatternEnd)
        )
    })
}

// O(entries.len() + total pattern cells): each pattern scanned once, marker runs resolved in one reverse pass.
#[expect(
    clippy::panic,
    reason = "ListWithSong guarantees entries.len() <= 65_535 and start names a kept pattern, so orders is non-empty and indices fit in u16"
)]
#[must_use]
pub(super) fn song_jumping_by(
    list: &ListWithSong<'_>,
    patterns: &[Pattern],
    jumps: impl Fn(u8) -> bool,
) -> SongOrders {
    let entries = list.entries;
    let codes = list.codes;
    let mut kept = vec![false; entries.len()];
    let mut scanned = [false; 256];
    let mut seen_jump = [false; 256];
    let mut pending = Vec::with_capacity(16);
    if let Some(slot) = seen_jump.get_mut(list.start) {
        *slot = true;
    }
    pending.push(list.start);

    while let Some(mut at) = pending.pop() {
        while let Some(&entry) = entries.get(at) {
            if is_end_entry(Some(entry), codes) {
                break;
            }
            if kept.get(at).copied().unwrap_or(true) {
                break;
            }
            if names_pattern(entry, codes) {
                if let Some(flag) = kept.get_mut(at) {
                    *flag = true;
                }
                if let Some(seen) = scanned.get_mut(usize::from(entry))
                    && !*seen
                {
                    *seen = true;
                    collect_new_jumps(
                        patterns.get(usize::from(entry)),
                        &jumps,
                        &mut seen_jump,
                        &mut pending,
                    );
                }
            }
            at = at.saturating_add(1);
        }
    }

    let mut orders_vec = Vec::new();
    // u16::MAX sentinel for unkept entries (valid indices are 0..=65_534).
    let mut order_at = vec![u16::MAX; entries.len()];
    for (at, (&entry, &is_kept)) in entries.iter().zip(kept.iter()).enumerate() {
        if is_kept {
            let ord_idx = u16::try_from(orders_vec.len())
                .unwrap_or_else(|_| panic!("kept order index exceeds u16"));
            orders_vec.push(entry);
            if let Some(slot) = order_at.get_mut(at) {
                *slot = ord_idx;
            }
        }
    }

    let orders_len = orders_vec.len();
    let orders_len_u16 =
        u16::try_from(orders_len).unwrap_or_else(|_| panic!("orders.len() exceeds u16"));
    let Ok(orders) = NonEmptyVec::try_from_vec(orders_vec) else {
        panic!("ListWithSong.start is always kept");
    };

    let mut sequence_ends_rev = Vec::new();
    let mut jump_targets = vec![orders_len_u16; entries.len()];
    let mut next_non_marker = entries.len();

    for at in (0..entries.len()).rev() {
        let ord = order_at.get(at).copied().unwrap_or(u16::MAX);
        if ord != u16::MAX
            && usize::from(ord).saturating_add(1) < orders_len
            && is_end_entry(entries.get(next_non_marker).copied(), codes)
        {
            sequence_ends_rev.push(ord);
        }
        let entry = entries.get(at).copied();
        if entry != codes.marker {
            next_non_marker = at;
        }
        let target_ord = order_at.get(next_non_marker).copied().unwrap_or(u16::MAX);
        if let Some(slot) = jump_targets.get_mut(at) {
            *slot = if target_ord == u16::MAX {
                orders_len_u16
            } else {
                target_ord
            };
        }
    }
    sequence_ends_rev.reverse();

    let is_identity = jump_targets
        .iter()
        .enumerate()
        .all(|(number, &target)| usize::from(target) == number || target == orders_len_u16);

    let extra_orders = build_extra_orders(entries, codes, &kept, orders_len, &order_at);

    SongOrders {
        orders,
        sequence_ends: sequence_ends_rev.into_boxed_slice(),
        jump_targets: (!is_identity).then(|| jump_targets.into_boxed_slice()),
        extra_orders,
    }
}

pub(super) fn put(cells: &mut [u8], base: usize, field: CellField, value: u8) {
    if let Some(slot) = cells.get_mut(base.saturating_add(field.offset())) {
        *slot = value;
    }
}

pub(super) fn warn_cells(
    warnings: &mut Vec<ParseWarning>,
    cells: u32,
    warning: impl FnOnce(PatternCellCount) -> ParseWarning,
) {
    if let Ok(cells) = PatternCellCount::new(cells) {
        warnings.push(warning(cells));
    }
}

pub(super) fn warn_unstored_orders(
    orders: &[u8],
    stored: impl Fn(u8) -> bool,
    warnings: &mut Vec<ParseWarning>,
) {
    for (at, &pattern) in orders.iter().enumerate() {
        if !stored(pattern)
            && let Some(order) = u16::try_from(at)
                .ok()
                .and_then(|at| OutOfRangeOrderIndex::new(at).ok())
        {
            warnings.push(ParseWarning::OrderOutOfRange { order, pattern });
        }
    }
}

pub(super) fn instrument_part(index: usize) -> InstrumentPart {
    InstrumentPart(
        u8::try_from(index.saturating_add(1))
            .ok()
            .and_then(NonZeroU8::new)
            .unwrap_or(NonZeroU8::MIN),
    )
}

pub(super) const fn only_sample(instrument: InstrumentPart) -> SamplePart {
    SamplePart {
        instrument,
        sample: SampleIndex::ONE,
    }
}

#[expect(clippy::panic, reason = "a 256th of 0..=255 lies in 0.0..=255.0")]
pub(super) fn pan_of_256(position: u8) -> ChannelPan {
    let Ok(pan) = ChannelPan::new((f64::from(position) * 255.0) / 256.0) else {
        panic!("a 256th of 0..=255 is a channel pan");
    };
    pan
}

// Center of each 1/16 stereo slice.
pub(super) fn pan_of_nibble(nibble: u8) -> ChannelPan {
    pan_of_256(((nibble & 15) << 4) + 8)
}

pub(super) fn instruments_naming(
    samples: Vec<Sample>,
    patterns: &[Pattern],
    empty: impl Fn() -> Sample,
) -> Vec<Instrument> {
    let named = samples.len().max(highest_instrument(patterns));
    let mut out = Vec::with_capacity(named);
    for sample in samples {
        let name = String::from(sample.name());
        out.push(instrument_of_sample(&name, sample));
    }
    out.resize_with(named, || instrument_of_sample("", empty()));
    out
}

pub(super) fn highest_instrument(patterns: &[Pattern]) -> usize {
    patterns
        .iter()
        .flat_map(|pattern| pattern.cells().chunks_exact(CELL_BYTES))
        .map(|cell| {
            usize::from(
                cell.get(CellField::Instrument.offset())
                    .copied()
                    .unwrap_or(0),
            )
        })
        .max()
        .unwrap_or(0)
}

/// Single-sample [`Instrument`] with `fadeout = FADE_FULL`.
///
/// # Panics
/// Never panics (single-sample zero keymap satisfies [`Instrument::new`]).
#[expect(
    clippy::panic,
    reason = "1 sample <= 32 and all-zero keymap maps every note to sample 0"
)]
#[must_use]
pub fn instrument_of_sample(name: &str, sample: Sample) -> Instrument {
    let Ok(inst) = Instrument::new(InstrumentParts {
        name: Box::from(name),
        samples: Box::new([sample]),
        keymap: [0; KEYMAP_NOTES],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: FADE_FULL,
    }) else {
        panic!("single-sample instrument with zero keymap is valid by construction");
    };
    inst
}

#[expect(
    clippy::panic,
    reason = "empty sample with volume 0.0 and rate 8363.0 satisfies all Sample invariants"
)]
#[must_use]
pub(super) fn silent_instrument(name: &str) -> Instrument {
    let (Ok(volume), Ok(rate)) = (
        SampleVolume::new(0.0),
        MiddleCRate::new(f64::from(MIDDLE_C_RATE)),
    ) else {
        panic!("constant volume 0.0 and rate 8363.0 are valid");
    };
    let Ok(sample) = Sample::new(SampleParts {
        name: Box::from(name),
        data: Box::new([]),
        right_data: None,
        opl: None,
        loop_: SampleLoop::None,
        volume,
        panning: None,
        tuning: Tuning::MiddleC { rate },
    }) else {
        panic!("empty mono sample is valid");
    };
    instrument_of_sample(name, sample)
}
