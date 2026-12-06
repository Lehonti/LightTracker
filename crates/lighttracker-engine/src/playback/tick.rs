use crate::convert::{f64_eq, f64_nonneg_to_u64, f64_to_u32_wrapping, u64_to_f64};
use crate::math::{floor, max_nan};
#[cfg(any(test, feature = "test-api"))]
use crate::model::Pattern;
use crate::model::{
    CELL_BYTES, CellField, CommandsSet, Module, TICK_SECONDS_AT_ONE_BPM, TempoFrom, TickFrames,
    next_order, rows_of,
};
use crate::playback::channel::Channel;
use crate::playback::effect_steps::is_lasting_command;
use crate::playback::farandole::slide_note_port;
use crate::playback::pass::{mark_row, reset_subsong_playback, row_play_state, start_pass, strike};
use crate::playback::row_continue::continue_row;
use crate::playback::row_start::start_row;
use crate::playback::state::{EngineState, first_playable_order, order_is_playable};
use crate::playback::types::{MAX_ENGINE_CHANNELS, PlaybackMode};
use crate::playback::voice::update_voice;
use crate::tables::effect_of;

const fn effective_command(ch: &Channel, stated: u8, stated_param: u8) -> (u8, u8) {
    if stated == 0
        && stated_param == 0
        && let Some(lasting) = ch.lasting
    {
        (lasting.as_u8(), ch.lasting_parameter)
    } else {
        (stated, stated_param)
    }
}

#[cfg(any(test, feature = "test-api"))]
#[must_use]
pub fn pattern_at(state: &EngineState, order: usize) -> Option<&Pattern> {
    let pat_idx = state.module.order_pattern(order)?;
    state.module.patterns().get(usize::from(pat_idx))
}

#[inline]
fn load_row_cells(
    module: &Module,
    order: usize,
    row: usize,
    channel_count: usize,
    out: &mut [[u8; CELL_BYTES]; MAX_ENGINE_CHANNELS],
) {
    let Some(pat_idx) = module.order_pattern(order) else {
        return;
    };
    let Some(pattern) = module.patterns().get(usize::from(pat_idx)) else {
        return;
    };
    let row_bytes = channel_count.saturating_mul(CELL_BYTES);
    let base = row.saturating_mul(row_bytes);
    let cells = pattern.cells();
    if let Some(row_slice) = cells.get(base..base.saturating_add(row_bytes)) {
        for (dst, chunk) in out
            .iter_mut()
            .take(channel_count)
            .zip(row_slice.chunks_exact(CELL_BYTES))
        {
            if let &[n, i, v, e, p] = chunk {
                *dst = [n, i, v, e, p];
            }
        }
        return;
    }
    for (ch_idx, dst) in out.iter_mut().take(channel_count).enumerate() {
        let off = base.saturating_add(ch_idx.saturating_mul(CELL_BYTES));
        *dst = [
            cells
                .get(off + CellField::Note.offset())
                .copied()
                .unwrap_or(0),
            cells
                .get(off + CellField::Instrument.offset())
                .copied()
                .unwrap_or(0),
            cells
                .get(off + CellField::Volume.offset())
                .copied()
                .unwrap_or(0),
            cells
                .get(off + CellField::Effect.offset())
                .copied()
                .unwrap_or(0),
            cells
                .get(off + CellField::Parameter.offset())
                .copied()
                .unwrap_or(0),
        ];
    }
}

// Composer 669 lasting-command state at tick 0.
pub(super) fn update_lasting(
    commands: CommandsSet,
    channel: &mut Channel,
    note: u8,
    effect_byte: u8,
    parameter: u8,
) {
    if effect_byte != 0 || parameter != 0 {
        let effect = effect_of(effect_byte, commands);
        channel.lasting = effect.filter(|&eff| is_lasting_command(eff));
        channel.lasting_parameter = parameter;
    } else if note != 0 {
        channel.lasting = None;
    }
}

fn tick_in_row_of(state: &EngineState) -> u32 {
    let repeat_ticks = state.speed.saturating_add(u32::from(state.tick_delay));
    if repeat_ticks > 0 {
        state.tick % repeat_ticks
    } else {
        0
    }
}

fn advance_row(state: &mut EngineState) {
    let loop_jump = state.loop_jump;
    state.loop_jump = false;
    let mut wrapped_this_row = false;
    if u64_to_f64(state.pass_elapsed_frames) >= state.pass_frame_limit {
        if state.pass_frames.is_none() {
            state.pass_frames = Some(state.song_frame);
        }
        if state.mode == PlaybackMode::Pass {
            state.ended = true;
            return;
        }
        state.loop_count = state.loop_count.saturating_add(1);
        wrapped_this_row = true;
        if state.earlier_played.is_some() {
            reset_subsong_playback(state);
            state.restart_row = false;
            state.outside_the_pass = false;
            return;
        }
        state.pass_elapsed_frames = 0;
    }

    let mut order = state.order;
    let mut row = state.row.saturating_add(1);
    if state.jump_order.is_some() || state.jump_row.is_some() {
        order = state
            .jump_order
            .unwrap_or_else(|| next_order(&state.module, state.order));
        row = state.jump_row.unwrap_or(0);
        state.jump_order = None;
        state.jump_row = None;
        if !loop_jump {
            state.next_pattern_row = None;
        }
    } else if row >= usize::from(rows_of(&state.module, order)) {
        order = state
            .pattern_end_order
            .unwrap_or_else(|| next_order(&state.module, order));
        row = state.next_pattern_row.unwrap_or(0);
        state.next_pattern_row = None;
    }

    if !loop_jump && (order != state.order || row <= state.row) {
        state.pattern_end_order = None;
    }

    let orders_len = state.module.total_orders();
    if order < orders_len && !order_is_playable(&state.module, order) {
        let next = first_playable_order(&state.module, state.rules.missing_pattern, order);
        if next != order {
            order = next;
        }
    }
    if order >= orders_len {
        let restart_order = first_playable_order(
            &state.module,
            state.rules.missing_pattern,
            usize::from(state.module.restart_order()),
        );
        let restarts_outside = restart_order >= orders_len;
        if state.outside_the_pass || restarts_outside {
            if state.pass_frames.is_none() {
                state.pass_frames = Some(state.song_frame);
            }
            if state.mode == PlaybackMode::Pass {
                state.ended = true;
                return;
            }
            if !wrapped_this_row {
                state.loop_count = state.loop_count.saturating_add(1);
                wrapped_this_row = true;
            }
            if state.earlier_played.is_some() {
                reset_subsong_playback(state);
                state.restart_row = false;
                state.outside_the_pass = false;
                return;
            }
            state.outside_the_pass = false;
            state.pass_elapsed_frames = 0;
        }
        order = restart_order;
        if restarts_outside || matches!(state.rules.commands, CommandsSet::Draft) {
            row = 0;
        }
    }

    if row >= usize::from(rows_of(&state.module, order)) {
        row = 0;
    }

    if loop_jump && order == state.order && row <= state.row {
        strike(state, order, row, state.row);
    }

    let row_state = row_play_state(state, order, row);
    if row_state != 0 {
        if state.pass_frames.is_none() {
            state.pass_frames = Some(state.song_frame);
        }
        if state.mode == PlaybackMode::Pass {
            state.ended = true;
            return;
        }
        if !wrapped_this_row {
            state.loop_count = state.loop_count.saturating_add(1);
        }
        if row_state == 2 || state.is_earlier_played(order, row) {
            reset_subsong_playback(state);
            state.restart_row = false;
            state.outside_the_pass = false;
            return;
        }
        let key = order.saturating_mul(state.stride).saturating_add(row);
        let first_sf = state
            .first_frame
            .get(key)
            .copied()
            .map_or(0, f64_nonneg_to_u64);
        start_pass(state, first_sf);
    }

    if order != state.order {
        for channel in &mut state.channels {
            channel.loop_row = 0;
            channel.loop_count = 0;
        }
    }
    if order != state.order || row == 0 {
        for channel in &mut state.channels {
            channel.lasting = None;
        }
    }
    state.order = order;
    state.row = row;
}

fn invert_loops(state: &mut EngineState, channel_count: usize) {
    let EngineState {
        ref mut inverted,
        ref mut channels,
        ..
    } = *state;
    if let Some(inverted) = inverted.as_deref_mut() {
        for channel in channels.iter_mut().take(channel_count) {
            inverted.step(channel);
        }
    }
}

/// Steps one tick without rendering audio; returns tick length in output frames (`>= 1`).
#[must_use]
pub fn play_tick(state: &mut EngineState) -> u32 {
    if state.restart_row {
        state.restart_row = false;
        state.tick = 0;
    } else {
        state.tick = state.tick.saturating_add(1);
        let row_ticks = (u64::from(state.speed) + u64::from(state.tick_delay))
            * (u64::from(state.pattern_delay) + 1);
        if u64::from(state.tick) >= row_ticks {
            state.tick = 0;
            state.pattern_delay = 0;
            state.tick_delay = 0;
            advance_row(state);
        }
    }

    if state.ended || state.order >= state.module.total_orders() {
        state.ended = true;
        return 1;
    }

    let is_row_start = state.tick == 0;
    let tick_in_row = tick_in_row_of(state);
    let tick_tempo = match state.rules.tempo_from {
        TempoFrom::SecondTick if is_row_start => Some(state.tempo),
        TempoFrom::FirstTick | TempoFrom::SecondTick => None,
    };
    if is_row_start {
        mark_row(state);
    }

    // Read only the module's pattern channels; IT background voices follow them.
    let channel_count = usize::from(state.module.channels().get()).min(MAX_ENGINE_CHANNELS);
    let mut row_cells = [[0_u8; CELL_BYTES]; MAX_ENGINE_CHANNELS];
    load_row_cells(
        &state.module,
        state.order,
        state.row,
        channel_count,
        &mut row_cells,
    );
    let impulse = state.impulse.is_some();
    if impulse {
        crate::playback::impulse::play_cells(state, &row_cells, channel_count, tick_in_row);
    }
    for (index, &[note, instrument, volume, stated, stated_param]) in row_cells
        .iter()
        .take(if impulse { 0 } else { channel_count })
        .enumerate()
    {
        if is_row_start {
            let commands = state.rules.commands;
            let Some(ch) = state.channels.get_mut(index) else {
                continue;
            };
            update_lasting(commands, ch, note, stated, stated_param);
            let (effect, parameter) = effective_command(ch, stated, stated_param);
            if (note | instrument | volume | effect | parameter) == 0 {
                ch.delay_tick = None;
                ch.delay_volume = 0;
                continue;
            }
            start_row(state, index, note, instrument, volume, effect, parameter);
        } else {
            let Some(ch) = state.channels.get(index) else {
                continue;
            };
            let (effect, parameter) = effective_command(ch, stated, stated_param);
            let has_delay = ch.delay_tick.is_some();
            if has_delay || (volume | effect | parameter) != 0 {
                continue_row(state, index, note, volume, effect, parameter, tick_in_row);
            }
        }
    }
    // FAR note-port slides every tick (including tick 0), regardless of cell contents.
    if !impulse {
        for channel in state.channels.iter_mut().take(channel_count) {
            slide_note_port(channel);
        }
    }

    let tempo = tick_tempo.unwrap_or(state.tempo);
    if tempo > 0.0 {
        state.tick_carry += (state.safe_rate * TICK_SECONDS_AT_ONE_BPM) / tempo;
    }
    let frames_f64 = max_nan(1.0, floor(state.tick_carry));
    match state.rules.tick_frames {
        TickFrames::Carried => state.tick_carry -= frames_f64,
        TickFrames::Truncated => state.tick_carry = 0.0,
    }
    state.global_volume_moved = !f64_eq(state.global_volume, state.ramped_global_volume);
    state.ramped_global_volume = state.global_volume;
    let frames = f64_to_u32_wrapping(frames_f64).max(1);

    if !is_row_start {
        invert_loops(state, channel_count);
    }
    if impulse {
        crate::playback::impulse::update_voices(state, &row_cells, frames, tick_in_row);
    }
    for (index, &[_, _, volume, stated, stated_param]) in row_cells
        .iter()
        .take(if impulse { 0 } else { channel_count })
        .enumerate()
    {
        let (effect, parameter) = match state.channels.get_mut(index) {
            Some(ch) if ch.active => effective_command(ch, stated, stated_param),
            Some(ch) => {
                ch.clear_output();
                continue;
            }
            None => continue,
        };
        update_voice(state, index, volume, effect, parameter, frames, tick_in_row);
    }

    frames
}
