use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;
#[cfg(any(test, feature = "test-api"))]
use core::fmt;
#[cfg(any(test, feature = "test-api"))]
use core::num::NonZeroU64;
#[cfg(any(test, feature = "test-api"))]
use core::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

use crate::convert::{f64_nonneg_to_u64, u32_to_usize, u64_to_f64};
#[cfg(any(test, feature = "test-api"))]
use crate::math::floor;
use crate::math::{max_nan, min_nan, round_half_up};
#[cfg(any(test, feature = "test-api"))]
use crate::model::MAX_EXACT_F64_INT_U64;
use crate::model::{CELL_BYTES, CellField, Module, rows_of};
use crate::playback::offset_decay::OffsetDecayState;
use crate::playback::opl_tables::OplTables;
use crate::playback::pass::{move_to, restart, start_pass};
use crate::playback::pass_timeline::PassTimeline;
use crate::playback::skip::skip_channels;
use crate::playback::snapshot::{find_snapshot, restore_snapshot, snapshot_of};
use crate::playback::state::{EngineState, SubsongSeed};
use crate::playback::tick::{play_tick, update_lasting};
use crate::playback::types::PlaybackMode;

const SNAPSHOT_SECONDS: f64 = 2.0;
const TWO_POW_64: f64 = 18_446_744_073_709_551_616.0;
const DISCOVERY_SAMPLE_RATE: f64 = 48_000.0;
const MAX_DISCOVERY_TICKS: usize = 4_000_000;

#[cfg(any(test, feature = "test-api"))]
static MEASURED_PASSES: AtomicUsize = AtomicUsize::new(0);

#[cfg(any(test, feature = "test-api"))]
#[must_use]
pub fn passes_measured_count() -> usize {
    MEASURED_PASSES.load(AtomicOrdering::Relaxed)
}

#[cfg(any(test, feature = "test-api"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotIntervalError {
    InvalidFrameStep,
}

#[cfg(any(test, feature = "test-api"))]
impl fmt::Display for SnapshotIntervalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFrameStep => f.write_str("snapshot step must be finite and >= 1"),
        }
    }
}

#[cfg(any(test, feature = "test-api"))]
impl core::error::Error for SnapshotIntervalError {}

#[cfg(any(test, feature = "test-api"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SnapshotInterval {
    None,
    Frames(NonZeroU64),
}

#[cfg(any(test, feature = "test-api"))]
impl SnapshotInterval {
    /// Truncates fractional frames.
    ///
    /// # Errors
    /// Returns [`SnapshotIntervalError::InvalidFrameStep`] if non-finite or `< 1.0`.
    pub fn from_f64(frames: f64) -> Result<Self, SnapshotIntervalError> {
        if !frames.is_finite() || frames < 1.0 {
            return Err(SnapshotIntervalError::InvalidFrameStep);
        }
        let floored = floor(frames);
        let step = f64_positive_step_to_u64(floored);
        let nz = NonZeroU64::new(step).unwrap_or(NonZeroU64::MIN);
        Ok(Self::Frames(nz))
    }
}

#[expect(
    clippy::as_conversions,
    reason = "value is verified finite and in [1.0, 2^64) before truncation to u64"
)]
fn f64_positive_step_to_u64(value: f64) -> u64 {
    if !value.is_finite() || value >= TWO_POW_64 {
        u64::MAX
    } else if value <= 1.0 {
        1
    } else {
        libm::trunc(value) as u64
    }
}

fn degenerate_pass_timeline(module: &Module) -> PassTimeline {
    let order_len = module.total_orders();
    let mut stride = 1_usize;
    for order in 0..order_len {
        let r = usize::from(rows_of(module, order));
        if r > stride {
            stride = r;
        }
    }
    let table_len = order_len.saturating_mul(stride);
    PassTimeline::from_parts_inner(
        0.0,
        0,
        vec![-1.0_f64; table_len].into_boxed_slice(),
        vec![-1.0_f64; order_len].into_boxed_slice(),
        Vec::new().into_boxed_slice(),
    )
}

const MAX_SNAPSHOT_PLAYED_BYTES: usize = 16 * 1024 * 1024;

fn measure_pass_with_step(
    module: Arc<Module>,
    opl_tables: Arc<OplTables>,
    sample_rate: f64,
    step: u64,
    start_order: usize,
    earlier_played: Option<(Arc<[u8]>, u8)>,
) -> PassTimeline {
    #[cfg(any(test, feature = "test-api"))]
    let _ = MEASURED_PASSES.fetch_add(1, AtomicOrdering::Relaxed);

    let mut walker = EngineState::new_for_subsong(
        module,
        opl_tables,
        sample_rate,
        PlaybackMode::Pass,
        start_order,
        SubsongSeed::Full(earlier_played),
    );
    let max_snapshots = MAX_SNAPSHOT_PLAYED_BYTES / walker.played.len().max(1);
    let mut snapshots = Vec::new();
    let step_f64 = u64_to_f64(step.max(1));
    let mut next_snapshot = step_f64;

    loop {
        let limit = min_nan(next_snapshot, walker.pass_frame_limit);
        if u64_to_f64(walker.song_frame) < limit {
            walk_until(&mut walker, limit - 1.0);
            if walker.ended {
                break;
            }
            let frames = u32::try_from(walker.tick_frames_left).unwrap_or(u32::MAX);
            skip_channels(&mut walker, frames);
            walker.tick_frames_left = 0;
            walker.song_frame = walker.song_frame.saturating_add(u64::from(frames));
            walker.pass_elapsed_frames = walker.song_frame;
            continue;
        }
        let start = walker.song_frame;
        let start_f64 = u64_to_f64(start);
        let candidate = if snapshots.len() < max_snapshots
            && start_f64 >= next_snapshot
            && start_f64 < walker.pass_frame_limit
        {
            Some(snapshot_of(&walker))
        } else {
            None
        };
        let frames = play_tick(&mut walker);
        if walker.ended {
            break;
        }
        if let Some(snap) = candidate {
            snapshots.push(snap);
            next_snapshot = start_f64 + step_f64;
        } else if snapshots.len() >= max_snapshots {
            next_snapshot = walker.pass_frame_limit;
        }
        skip_channels(&mut walker, frames);
        walker.song_frame = start.saturating_add(u64::from(frames));
        walker.pass_elapsed_frames = walker.song_frame;
    }

    PassTimeline::from_parts_inner(
        sample_rate,
        walker.song_frame,
        walker.first_frame,
        walker.order_first_frame,
        snapshots.into_boxed_slice(),
    )
}

pub(super) fn walk_subsong_visited(
    module: Arc<Module>,
    opl_tables: Arc<OplTables>,
    start_order: usize,
    subsong_index: u8,
    first_subsong: &mut [u8],
) -> bool {
    let mut walker = EngineState::new_for_subsong(
        module,
        opl_tables,
        DISCOVERY_SAMPLE_RATE,
        PlaybackMode::Pass,
        start_order,
        SubsongSeed::Discovery {
            owners: first_subsong,
            subsong_index,
        },
    );
    walker.pass_frame_limit = f64::INFINITY;
    let total_orders = walker.module.total_orders();
    for _ in 0..MAX_DISCOVERY_TICKS {
        let frames = play_tick(&mut walker);
        if walker.ended {
            return true;
        }
        if walker.tick == 0 && walker.order < total_orders {
            let key = walker
                .order
                .saturating_mul(walker.stride)
                .saturating_add(walker.row);
            if let Some(slot) = first_subsong.get_mut(key)
                && *slot == u8::MAX
            {
                *slot = subsong_index;
            }
        }
        walker.song_frame = walker.song_frame.saturating_add(u64::from(frames));
        walker.pass_elapsed_frames = walker.song_frame;
    }
    false
}

#[must_use]
pub(super) fn measure_pass_for(
    module: Arc<Module>,
    opl_tables: Arc<OplTables>,
    sample_rate: f64,
    start_order: usize,
    earlier_played: Option<(Arc<[u8]>, u8)>,
) -> PassTimeline {
    if !(sample_rate.is_finite() && sample_rate > 0.0) {
        return degenerate_pass_timeline(&module);
    }
    let step = f64_positive_step_to_u64(round_half_up(SNAPSHOT_SECONDS * sample_rate));
    measure_pass_with_step(
        module,
        opl_tables,
        sample_rate,
        step,
        start_order,
        earlier_played,
    )
}

#[must_use]
pub(super) fn measure_pass(
    module: Arc<Module>,
    opl_tables: Arc<OplTables>,
    sample_rate: f64,
) -> PassTimeline {
    measure_pass_for(module, opl_tables, sample_rate, 0, None)
}

#[cfg(any(test, feature = "test-api"))]
#[must_use]
pub fn measure_pass_with_interval(
    module: Arc<Module>,
    opl_tables: Arc<OplTables>,
    sample_rate: f64,
    interval: SnapshotInterval,
) -> PassTimeline {
    if !(sample_rate.is_finite() && sample_rate > 0.0) {
        return degenerate_pass_timeline(&module);
    }
    let step = match interval {
        SnapshotInterval::None => MAX_EXACT_F64_INT_U64,
        SnapshotInterval::Frames(nz) => nz.get(),
    };
    measure_pass_with_step(module, opl_tables, sample_rate, step, 0, None)
}

fn walk_until(state: &mut EngineState, target: f64) {
    loop {
        let start = state.song_frame;
        let frames = play_tick(state);
        state.tick_frames_left = u32_to_usize(frames);
        let start_f64 = u64_to_f64(start);
        if state.ended
            || state.song_frame != start
            || start_f64 + f64::from(frames) > target
            || start_f64 >= state.pass_frame_limit
            || state.pass_frames.is_some_and(|pf| start >= pf)
        {
            return;
        }
        skip_channels(state, frames);
        state.tick_frames_left = 0;
        state.song_frame = start.saturating_add(u64::from(frames));
        state.pass_elapsed_frames = state.song_frame;
    }
}

fn place_in_pass(state: &mut EngineState, order: usize, row: usize) {
    if !matches!(state.safe_rate.partial_cmp(&0.0), Some(Ordering::Greater)) {
        state.pass_frames = Some(state.timeline.as_ref().map_or(0, PassTimeline::frames));
        state.outside_the_pass = true;
        start_pass(state, 0);
        return;
    }

    let timeline = state.timeline.take().unwrap_or_else(|| {
        measure_pass_for(
            Arc::clone(&state.module),
            Arc::clone(&state.opl_tables),
            state.sample_rate,
            state.start_order,
            state.earlier_played.clone(),
        )
    });
    state.pass_frames = Some(timeline.frames());
    let first = if order < state.module.total_orders() {
        let idx = order.saturating_mul(state.stride).saturating_add(row);
        timeline.rows().get(idx).copied().unwrap_or(-1.0)
    } else {
        -1.0
    };
    state.outside_the_pass = first < 0.0;
    start_pass(state, f64_nonneg_to_u64(max_nan(first, 0.0)));
    if first >= 0.0 {
        for (key, &frame) in timeline.rows().iter().enumerate() {
            if frame < 0.0 || frame >= first {
                continue;
            }
            if let Some(slot) = state.played.get_mut(key) {
                *slot = 1;
            }
            if let Some(slot) = state.first_frame.get_mut(key) {
                *slot = frame;
            }
        }
        for (at, &frame) in timeline.orders().iter().enumerate() {
            if frame >= 0.0
                && frame < first
                && let Some(slot) = state.order_first_frame.get_mut(at)
            {
                *slot = frame;
            }
        }
    }
    state.timeline = Some(timeline);
}

pub(super) fn seek(state: &mut EngineState, order: usize, row: usize) {
    let max_order = state.module.total_orders().saturating_sub(1);
    let target = order.min(max_order);
    let max_row = usize::from(rows_of(&state.module, target).saturating_sub(1));
    let clamped_row = row.min(max_row);
    move_to(state, target, clamped_row);
    state.mod_filter.forget();
    state.offset_decay = OffsetDecayState::default();

    for channel in &mut state.channels {
        channel.active = false;
        channel.gain_left = 0.0;
        channel.gain_right = 0.0;
        channel.gain_step_left = 0.0;
        channel.gain_step_right = 0.0;
        channel.ramp_frames = 0;
        channel.level = 0.0;
        channel.loop_row = 0;
        channel.loop_count = 0;
        channel.lasting = None;
        channel.lasting_parameter = 0;
        channel.far_port_step = 0.0;
    }
    if let Some(impulse) = state.impulse.as_deref_mut() {
        impulse.forget_pattern_loops();
    }

    let commands = state.rules.commands;
    let cur_order = state.order;
    let cur_row = state.row;
    let chan_stride = usize::from(state.module.channels().get());
    if let Some(pat_idx) = state.module.order_pattern(cur_order)
        && let Some(pattern) = state.module.patterns().get(usize::from(pat_idx))
    {
        let cells = pattern.cells();
        for prior_row in 0..cur_row {
            let row_start = prior_row.saturating_mul(chan_stride);
            for (index, channel) in state.channels.iter_mut().enumerate() {
                let cell = row_start.saturating_add(index).saturating_mul(CELL_BYTES);
                let note = cells
                    .get(cell + CellField::Note.offset())
                    .copied()
                    .unwrap_or(0);
                let effect_byte = cells
                    .get(cell + CellField::Effect.offset())
                    .copied()
                    .unwrap_or(0);
                let parameter = cells
                    .get(cell + CellField::Parameter.offset())
                    .copied()
                    .unwrap_or(0);
                update_lasting(commands, channel, note, effect_byte, parameter);
            }
        }
    }

    place_in_pass(state, cur_order, cur_row);
    state.loop_count = 0;
}

pub(super) fn seek_frame(state: &mut EngineState, frame: f64) {
    let target = if frame > 0.0 { frame } else { 0.0 };
    state.outside_the_pass = false;
    state.mod_filter.forget();

    let maybe_timeline = state.timeline.take();
    if let Some(ref timeline) = maybe_timeline {
        state.pass_frames = Some(timeline.frames());
        if let Some(snapshot) = find_snapshot(timeline.snapshots_slice(), target) {
            #[cfg(any(test, feature = "test-api"))]
            match state.mode {
                PlaybackMode::Pass => {
                    state.snapshot_restore_counts.pass =
                        state.snapshot_restore_counts.pass.saturating_add(1);
                }
                PlaybackMode::Loop => {
                    state.snapshot_restore_counts.loop_mode =
                        state.snapshot_restore_counts.loop_mode.saturating_add(1);
                }
            }
            restore_snapshot(state, timeline, snapshot);
        } else {
            restart(state);
        }
    } else {
        restart(state);
    }
    state.timeline = maybe_timeline;

    walk_until(state, target);
    state.loop_count = 0;
    state.pass_elapsed_frames = state.song_frame;
}
