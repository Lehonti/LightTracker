use crate::convert::u64_to_f64;
use crate::playback::offset_decay::OffsetDecayState;
use crate::playback::state::{EngineState, first_playable_order, starting_pan};
use crate::playback::types::PlaybackMode;

/// Advances `song_frame` (clamped to `pass_frames` in `Loop`) and `pass_elapsed_frames`.
pub fn advance_song_frame(state: &mut EngineState, frames: u64) {
    let next = state.song_frame.saturating_add(frames);
    state.song_frame = if state.mode == PlaybackMode::Loop
        && let Some(pf) = state.pass_frames
    {
        next.min(pf)
    } else {
        next
    };
    state.pass_elapsed_frames = state.pass_elapsed_frames.saturating_add(frames);
}

pub(super) fn reset_subsong_playback(state: &mut EngineState) {
    for (idx, channel) in state.channels.iter_mut().enumerate() {
        channel.reset(starting_pan(&state.module, idx));
    }
    let initial = first_playable_order(
        &state.module,
        state.rules.missing_pattern,
        state.start_order,
    );
    move_to(state, initial, 0);
    if initial >= state.module.total_orders() {
        state.ended = true;
    }
    state.tick = 0;
    state.speed = u32::from(state.module.default_speed().get());
    state.tempo = state.module.default_tempo().get();
    state.fine_tempo = 0;
    let global_vol = match state.impulse.as_deref_mut() {
        Some(impulse) => {
            impulse.restart(&state.module);
            impulse.engine_global_volume()
        }
        None => f64::from(state.module.global_volume().get()),
    };
    state.global_volume = global_vol;
    state.ramped_global_volume = global_vol;
    state.global_volume_moved = false;
    state.led_filter = false;
    state.offset_decay = OffsetDecayState::default();
    state.tick_carry = 0.0;
    state.sample_finetunes.fill(None);
    if let Some(inverted) = state.inverted.as_deref_mut() {
        inverted.reset(&state.module);
    }
    start_pass(state, 0);
}

/// Resets playback to start, preserving mutes, mode, sound options, and `frames`.
pub fn restart(state: &mut EngineState) {
    state.loop_count = 0;
    reset_subsong_playback(state);
}

/// Positions playback at `(order, row)` with pending jumps and delays cleared.
pub fn move_to(state: &mut EngineState, order: usize, row: usize) {
    state.order = order;
    state.row = row;
    state.jump_order = None;
    state.jump_row = None;
    state.loop_jump = false;
    state.pattern_end_order = None;
    state.next_pattern_row = None;
    state.pattern_delay = 0;
    state.tick_delay = 0;
    state.tick_frames_left = 0;
    state.ended = false;
    state.restart_row = true;
}

/// Starts a pass at `song_frame`, clearing self-visits while re-seeding earlier-subsong barriers.
pub fn start_pass(state: &mut EngineState, song_frame: u64) {
    state.song_frame = song_frame;
    state.pass_elapsed_frames = song_frame;
    if let Some((ref owners, subsong_index)) = state.earlier_played {
        for (dst, &owner) in state.played.iter_mut().zip(owners.iter()) {
            *dst = if owner < subsong_index { 2 } else { 0 };
        }
    } else {
        state.played.fill(0);
    }
    state.first_frame.fill(-1.0);
    state.order_first_frame.fill(-1.0);
}

/// Marks `(order, row)` visited in this pass and latches its first frame.
pub fn mark_row(state: &mut EngineState) {
    if state.order >= state.module.total_orders() {
        return;
    }
    let key = state
        .order
        .saturating_mul(state.stride)
        .saturating_add(state.row);
    if let Some(slot) = state.played.get_mut(key) {
        *slot = 1;
    }
    let sf = u64_to_f64(state.song_frame);
    if let Some(ff) = state.first_frame.get_mut(key)
        && *ff < 0.0
    {
        *ff = sf;
    }
    if let Some(of) = state.order_first_frame.get_mut(state.order)
        && *of < 0.0
    {
        *of = sf;
    }
}

// 0 = unplayed, 1 = played in this pass, 2 = played by an earlier subsong.
#[must_use]
pub(super) fn row_play_state(state: &EngineState, order: usize, row: usize) -> u8 {
    if order >= state.module.total_orders() {
        return 0;
    }
    state
        .played
        .get(order.saturating_mul(state.stride).saturating_add(row))
        .copied()
        .unwrap_or(0)
}

/// Whether `(order, row)` was visited in this pass or an earlier subsong.
#[cfg(any(test, feature = "test-api"))]
#[must_use]
pub fn has_played(state: &EngineState, order: usize, row: usize) -> bool {
    row_play_state(state, order, row) != 0
}

/// Clears `played` flags for rows `from..=to` of `order` on a pattern-loop jump back.
pub fn strike(state: &mut EngineState, order: usize, from: usize, to: usize) {
    for row in from..=to {
        let key = order.saturating_mul(state.stride).saturating_add(row);
        if let Some(slot) = state.played.get_mut(key) {
            *slot = 0;
        }
    }
}
