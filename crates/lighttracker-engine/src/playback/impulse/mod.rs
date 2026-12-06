mod context;
#[cfg(test)]
mod crafted;
mod effects;
mod effects_s;
#[cfg(test)]
mod effects_tests;
#[cfg(test)]
mod envelope_tests;
mod envelopes;
mod filter;
#[cfg(test)]
mod filter_tests;
mod frequency;
#[cfg(test)]
mod instrument_tests;
#[cfg(test)]
mod invariant_tests;
#[cfg(test)]
mod macro_tests;
mod nna;
#[cfg(test)]
mod nna_tests;
mod notes;
#[cfg(test)]
mod pitch_tests;
#[cfg(test)]
mod rich_song;
mod row;
#[cfg(test)]
mod row_tests;
#[cfg(test)]
mod sample_tests;
#[cfg(test)]
mod seek_tests;
mod state;
mod tables;
mod voice;
#[cfg(test)]
mod volume_column_tests;

pub(super) use state::{BACKGROUND_VOICES, ImpulseState};

use crate::model::{CELL_BYTES, next_order, rows_of};
use crate::playback::channel::Channel;
use crate::playback::impulse::context::{Song, Tick};
use crate::playback::impulse::nna::Pool;
use crate::playback::impulse::notes::Voice;
use crate::playback::impulse::row::play_cell;
use crate::playback::impulse::state::{ImpulseVoice, Navigation};
use crate::playback::impulse::voice::{Mix, update};
use crate::playback::state::EngineState;
use crate::playback::types::MAX_ENGINE_CHANNELS;
use crate::playback::voice::RampContext;

pub(super) fn play_cells(
    state: &mut EngineState,
    cells: &[[u8; CELL_BYTES]; MAX_ENGINE_CHANNELS],
    channels: usize,
    tick_in_row: u32,
) {
    let tick = Tick {
        absolute: state.tick,
        within: tick_in_row,
        span: state.speed.saturating_add(u32::from(state.tick_delay)),
    };
    let EngineState {
        ref module,
        channels: ref mut engine_channels,
        ref mut impulse,
        ref mut speed,
        ref mut tempo,
        ref mut tick_delay,
        ref mut pattern_delay,
        frames,
        row,
        ..
    } = *state;
    let Some(impulse) = impulse.as_deref_mut() else {
        return;
    };
    let ImpulseState {
        switches,
        ref mut global_volume,
        ref mut seed,
        ref mut navigation,
        ref mut pattern_delay_set,
        ref mut voices,
        ..
    } = *impulse;
    if tick.absolute == 0 {
        *pattern_delay_set = false;
        for voice in voices.iter_mut() {
            voice.vibrato_row = false;
            voice.tremolo_row = false;
            voice.command = 0;
        }
    }
    if tick.row_first() {
        *navigation = Navigation::default();
    }
    let (Some((pattern_voices, background_voices)), Some((pattern_channels, background_channels))) = (
        voices.split_at_mut_checked(channels),
        engine_channels.split_at_mut_checked(channels),
    ) else {
        return;
    };
    for (index, ((cell, voice_state), channel)) in (0_u8..).zip(
        cells
            .iter()
            .zip(pattern_voices.iter_mut())
            .zip(pattern_channels.iter_mut()),
    ) {
        let mut voice = Voice {
            module,
            switches,
            state: voice_state,
            channel,
            seed,
            frames,
            index,
        };
        let mut song = Song {
            speed,
            tempo,
            fine_delay: tick_delay,
            pattern_delay,
            pattern_delay_set,
            global_volume,
            navigation,
            row,
            pool: Pool {
                voices: background_voices,
                channels: background_channels,
            },
        };
        play_cell(&mut voice, &mut song, *cell, tick);
    }
    state.global_volume = impulse.engine_global_volume();
    if tick.row_first() {
        navigate(state);
    }
}

fn navigate(state: &mut EngineState) {
    let Some(navigation) = state.impulse.as_deref().map(|impulse| impulse.navigation) else {
        return;
    };
    let module = &*state.module;
    if let Some(loop_row) = navigation.loop_row {
        let row = usize::from(loop_row);
        if row < usize::from(rows_of(module, state.order)) {
            state.jump_order = Some(state.order);
            state.jump_row = Some(row);
            state.loop_jump = true;
        } else {
            state.jump_order = Some(next_order(module, state.order));
            state.jump_row = Some(0);
        }
        return;
    }
    if navigation.order.is_none() && navigation.row.is_none() {
        return;
    }
    state.jump_order = Some(navigation.order.map_or_else(
        || next_order(module, state.order),
        |order| EngineState::jump_target_of(module, order),
    ));
    state.jump_row = Some(usize::from(navigation.row.unwrap_or(0)));
}

pub(super) fn follow_masters(voices: &[ImpulseVoice], channels: &mut [Channel], pattern: usize) {
    if let (Some((_, background_voices)), Some((pattern_channels, background_channels))) = (
        voices.split_at_checked(pattern),
        channels.split_at_mut_checked(pattern),
    ) {
        for (voice_state, channel) in background_voices.iter().zip(background_channels.iter_mut()) {
            if let Some(master) = voice_state.master {
                channel.muted = pattern_channels
                    .get(usize::from(master))
                    .is_some_and(|owner| owner.muted);
            }
        }
    }
}

pub(super) fn update_voices(
    state: &mut EngineState,
    cells: &[[u8; CELL_BYTES]; MAX_ENGINE_CHANNELS],
    frames: u32,
    tick_in_row: u32,
) {
    let ramp = RampContext {
        gain_ramp: state.rules.gain_ramp,
        quick_ramp_up_frames: state.quick_ramp_up_frames,
        quick_ramp_down_frames: state.quick_ramp_down_frames,
        global_volume_moved: state.global_volume_moved,
    };
    let EngineState {
        ref module,
        channels: ref mut engine_channels,
        ref mut impulse,
        sample_rate,
        gain,
        frames: song_frames,
        ..
    } = *state;
    let Some(impulse) = impulse.as_deref_mut() else {
        return;
    };
    let switches = impulse.switches;
    let mix = Mix {
        sample_rate,
        row_first: tick_in_row == 0,
        within: tick_in_row,
        global_volume: impulse.global_volume,
        mix_volume: impulse.mix_volume,
        gain,
        frames,
        ramp,
    };
    let ImpulseState {
        ref mut seed,
        ref mut voices,
        ..
    } = *impulse;
    let pattern = usize::from(module.channels().get());
    follow_masters(voices, engine_channels, pattern);
    for (index, (voice_state, channel)) in voices
        .iter_mut()
        .zip(engine_channels.iter_mut())
        .enumerate()
    {
        let cell = cells
            .get(index)
            .filter(|_| index < pattern)
            .copied()
            .unwrap_or_default();
        let owner = voice_state
            .master
            .unwrap_or_else(|| u8::try_from(index).unwrap_or(u8::MAX));
        let mut voice = Voice {
            module,
            switches,
            state: voice_state,
            channel,
            seed,
            frames: song_frames,
            index: owner,
        };
        update(&mut voice, mix, cell);
    }
}
