use alloc::vec::Vec;

use crate::convert::u64_to_f64;
use crate::playback::channel::Channel;
use crate::playback::impulse::follow_masters;
use crate::playback::invert_loop::InvertedLoops;
use crate::playback::opl::{restore_opl_into, snapshot_opl};
use crate::playback::pass::restart;
use crate::playback::pass_timeline::ImpulseSnapshot;
use crate::playback::pass_timeline::{
    ChannelMemorySnapshot, ChannelSnapshot, ChannelVoiceSnapshot, EngineSnapshot, PassTimeline,
};
use crate::playback::state::EngineState;

fn snapshot_channel(channel: &Channel) -> ChannelSnapshot {
    ChannelSnapshot {
        voice: ChannelVoiceSnapshot {
            instrument_number: channel.instrument_number,
            sample_instrument: channel.sample_instrument,
            sample_index: channel.sample_index,
            note: channel.note,
            active: channel.active,
            position: channel.position,
            direction: channel.direction,
            step: channel.step,
            period: channel.period,
            target_period: channel.target_period,
            volume: channel.volume,
            pan: channel.pan,
            key_on: channel.key_on,
            fade: channel.fade,
            volume_envelope_tick: channel.volume_envelope_tick,
            panning_envelope_tick: channel.panning_envelope_tick,
            auto_vibrato_position: channel.auto_vibrato_position,
            auto_vibrato_ticks: channel.auto_vibrato_ticks,
            vibrato_position: channel.vibrato_position,
            tremolo_position: channel.tremolo_position,
            vibrato_control: channel.vibrato_control,
            tremolo_control: channel.tremolo_control,
            vibrato_speed: channel.vibrato_speed,
            vibrato_depth: channel.vibrato_depth,
            tremolo_speed: channel.tremolo_speed,
            tremolo_depth: channel.tremolo_depth,
            gain_left: channel.gain_left,
            gain_right: channel.gain_right,
            gain_step_left: channel.gain_step_left,
            gain_step_right: channel.gain_step_right,
            gain_target_left: channel.gain_target_left,
            gain_target_right: channel.gain_target_right,
            ramp_frames: channel.ramp_frames,
            quick_ramp: channel.quick_ramp,
            level: channel.level,
            triggered_on_tick: channel.triggered_at.is_some(),
            opl_freq_hz: channel.opl_freq_hz,
            opl_volume: channel.opl_volume,
            filter: channel.filter,
            held_loop: channel.held_loop,
            surround: channel.surround,
            next_sample: channel.next_sample,
        },
        memory: ChannelMemorySnapshot {
            porta_up_memory: channel.porta_up_memory,
            porta_down_memory: channel.porta_down_memory,
            tone_porta_memory: channel.tone_porta_memory,
            vol_slide_memory: channel.vol_slide_memory,
            fine_up_memory: channel.fine_up_memory,
            fine_down_memory: channel.fine_down_memory,
            fine_vol_up_memory: channel.fine_vol_up_memory,
            fine_vol_down_memory: channel.fine_vol_down_memory,
            extra_fine_up_memory: channel.extra_fine_up_memory,
            extra_fine_down_memory: channel.extra_fine_down_memory,
            sample_offset_memory: channel.sample_offset_memory,
            high_sample_offset: channel.high_sample_offset,
            loop_exited: channel.loop_exited,
            pan_slide_memory: channel.pan_slide_memory,
            retrig_memory: channel.retrig_memory,
            retrig_vol_memory: channel.retrig_vol_memory,
            retrig_counter: channel.retrig_counter,
            tremor_memory: channel.tremor_memory,
            tremor_position: channel.tremor_position,
            tremor_muted: channel.tremor_muted,
            global_slide_memory: channel.global_slide_memory,
            porta_memory: channel.porta_memory,
            arpeggio_memory: channel.arpeggio_memory,
            retrig_parameter: channel.retrig_parameter,
            retrig_ticks: channel.retrig_ticks,
            extended_memory: channel.extended_memory,
            tempo_memory: channel.tempo_memory,
            rate_override: channel.rate_override,
            loop_row: channel.loop_row,
            loop_count: channel.loop_count,
            finetune_override: channel.finetune_override,
            glissando: channel.glissando,
            sliding: channel.sliding,
            note_finetune: channel.note_finetune,
            stacked_offset: channel.stacked_offset,
            delay_tick: channel.delay_tick,
            delay_note: channel.delay_note,
            delay_instrument: channel.delay_instrument,
            delay_volume: channel.delay_volume,
            lasting: channel.lasting,
            lasting_parameter: channel.lasting_parameter,
            frequency_adjust: channel.frequency_adjust,
            far_port_step: channel.far_port_step,
            retrig_count: channel.retrig_count,
            invert_speed: channel.invert_speed,
            invert_count: channel.invert_count,
            invert_offset: channel.invert_offset,
        },
        opl: snapshot_opl(&channel.opl),
    }
}

fn restore_channel_into(channel: &mut Channel, snap: &ChannelSnapshot, frames: u64) {
    let v = &snap.voice;
    let m = &snap.memory;
    channel.instrument_number = v.instrument_number;
    channel.sample_instrument = v.sample_instrument;
    channel.sample_index = v.sample_index;
    channel.note = v.note;
    channel.active = v.active;
    channel.position = v.position;
    channel.direction = v.direction;
    channel.step = v.step;
    channel.period = v.period;
    channel.target_period = v.target_period;
    channel.volume = v.volume;
    channel.pan = v.pan;
    channel.key_on = v.key_on;
    channel.fade = v.fade;
    channel.volume_envelope_tick = v.volume_envelope_tick;
    channel.panning_envelope_tick = v.panning_envelope_tick;
    channel.auto_vibrato_position = v.auto_vibrato_position;
    channel.auto_vibrato_ticks = v.auto_vibrato_ticks;
    channel.vibrato_position = v.vibrato_position;
    channel.tremolo_position = v.tremolo_position;
    channel.vibrato_control = v.vibrato_control;
    channel.tremolo_control = v.tremolo_control;
    channel.vibrato_speed = v.vibrato_speed;
    channel.vibrato_depth = v.vibrato_depth;
    channel.tremolo_speed = v.tremolo_speed;
    channel.tremolo_depth = v.tremolo_depth;

    channel.porta_up_memory = m.porta_up_memory;
    channel.porta_down_memory = m.porta_down_memory;
    channel.tone_porta_memory = m.tone_porta_memory;
    channel.vol_slide_memory = m.vol_slide_memory;
    channel.fine_up_memory = m.fine_up_memory;
    channel.fine_down_memory = m.fine_down_memory;
    channel.fine_vol_up_memory = m.fine_vol_up_memory;
    channel.fine_vol_down_memory = m.fine_vol_down_memory;
    channel.extra_fine_up_memory = m.extra_fine_up_memory;
    channel.extra_fine_down_memory = m.extra_fine_down_memory;
    channel.sample_offset_memory = m.sample_offset_memory;
    channel.high_sample_offset = m.high_sample_offset;
    channel.loop_exited = m.loop_exited;
    channel.pan_slide_memory = m.pan_slide_memory;
    channel.retrig_memory = m.retrig_memory;
    channel.retrig_vol_memory = m.retrig_vol_memory;
    channel.retrig_counter = m.retrig_counter;
    channel.tremor_memory = m.tremor_memory;
    channel.tremor_position = m.tremor_position;
    channel.tremor_muted = m.tremor_muted;
    channel.global_slide_memory = m.global_slide_memory;
    channel.porta_memory = m.porta_memory;
    channel.arpeggio_memory = m.arpeggio_memory;
    channel.retrig_parameter = m.retrig_parameter;
    channel.retrig_ticks = m.retrig_ticks;
    channel.extended_memory = m.extended_memory;
    channel.tempo_memory = m.tempo_memory;
    channel.rate_override = m.rate_override;
    channel.loop_row = m.loop_row;
    channel.loop_count = m.loop_count;
    channel.finetune_override = m.finetune_override;
    channel.glissando = m.glissando;
    channel.sliding = m.sliding;
    channel.note_finetune = m.note_finetune;
    channel.stacked_offset = m.stacked_offset;
    channel.delay_tick = m.delay_tick;
    channel.delay_note = m.delay_note;
    channel.delay_instrument = m.delay_instrument;
    channel.delay_volume = m.delay_volume;

    if channel.muted {
        channel.gain_left = 0.0;
        channel.gain_right = 0.0;
        channel.gain_step_left = 0.0;
        channel.gain_step_right = 0.0;
        channel.gain_target_left = 0.0;
        channel.gain_target_right = 0.0;
        channel.ramp_frames = 0;
    } else {
        channel.gain_left = v.gain_left;
        channel.gain_right = v.gain_right;
        channel.gain_step_left = v.gain_step_left;
        channel.gain_step_right = v.gain_step_right;
        channel.gain_target_left = v.gain_target_left;
        channel.gain_target_right = v.gain_target_right;
        channel.ramp_frames = v.ramp_frames;
    }
    channel.quick_ramp = v.quick_ramp;
    channel.level = v.level;
    channel.triggered_at = if v.triggered_on_tick {
        Some(frames)
    } else {
        None
    };
    channel.lasting = m.lasting;
    channel.lasting_parameter = m.lasting_parameter;
    channel.frequency_adjust = m.frequency_adjust;
    channel.far_port_step = m.far_port_step;
    channel.retrig_count = m.retrig_count;
    channel.invert_speed = m.invert_speed;
    channel.invert_count = m.invert_count;
    channel.invert_offset = m.invert_offset;
    channel.opl_freq_hz = v.opl_freq_hz;
    channel.opl_volume = v.opl_volume;
    {
        channel.filter = v.filter;
        channel.held_loop = v.held_loop;
        channel.surround = v.surround;
        channel.next_sample = v.next_sample;
    }
    restore_opl_into(&mut channel.opl, &snap.opl);
}

/// Captures a tick-boundary snapshot of `state`.
#[must_use]
pub fn snapshot_of(state: &EngineState) -> EngineSnapshot {
    let has_finetune = state.sample_finetunes.iter().any(Option::is_some);
    let mut channels = Vec::with_capacity(state.channels.len());
    for ch in &state.channels {
        channels.push(snapshot_channel(ch));
    }
    EngineSnapshot {
        song_frame: state.song_frame,
        order: state.order,
        row: state.row,
        tick: state.tick,
        speed: state.speed,
        tempo: state.tempo,
        global_volume: state.global_volume,
        ramped_global_volume: state.ramped_global_volume,
        global_volume_moved: state.global_volume_moved,
        led_filter: state.led_filter,
        offset_decay: state.offset_decay,
        pattern_delay: state.pattern_delay,
        tick_delay: state.tick_delay,
        sample_finetunes: if has_finetune {
            Some(state.sample_finetunes.clone())
        } else {
            None
        },
        jump_order: state.jump_order,
        jump_row: state.jump_row,
        tick_carry: state.tick_carry,
        restart_row: state.restart_row,
        fine_tempo: state.fine_tempo,
        loop_jump: state.loop_jump,
        pattern_end_order: state.pattern_end_order,
        next_pattern_row: state.next_pattern_row,
        played: state.played.clone(),
        channels: channels.into_boxed_slice(),
        impulse: state
            .impulse
            .as_ref()
            .map(|impulse| ImpulseSnapshot(impulse.clone())),
        inverted: state.inverted.as_deref().map(InvertedLoops::snapshot),
    }
}

/// Restores `snapshot` into `state` using `timeline`'s row/order start tables.
pub fn restore_snapshot(
    state: &mut EngineState,
    timeline: &PassTimeline,
    snapshot: &EngineSnapshot,
) {
    if snapshot.played.len() != state.played.len()
        || snapshot.channels.len() != state.channels.len()
        || snapshot
            .sample_finetunes
            .as_ref()
            .is_some_and(|sf| sf.len() != state.sample_finetunes.len())
    {
        restart(state);
        return;
    }

    let current_frames = state.frames;
    // Sync IT background-voice mutes from pattern channels before restoring gains so muted voices stay silent.
    if let Some(ImpulseSnapshot(saved)) = snapshot.impulse.as_ref() {
        follow_masters(
            &saved.voices,
            &mut state.channels,
            usize::from(state.module.channels().get()),
        );
    }
    for (channel, snap) in state.channels.iter_mut().zip(snapshot.channels.iter()) {
        restore_channel_into(channel, snap, current_frames);
    }

    if let Some(sf) = &snapshot.sample_finetunes {
        state.sample_finetunes.copy_from_slice(sf);
    } else {
        state.sample_finetunes.fill(None);
    }

    state.order = snapshot.order;
    state.row = snapshot.row;
    state.tick = snapshot.tick;
    state.speed = snapshot.speed;
    state.tempo = snapshot.tempo;
    state.global_volume = snapshot.global_volume;
    state.ramped_global_volume = snapshot.ramped_global_volume;
    state.global_volume_moved = snapshot.global_volume_moved;
    state.led_filter = snapshot.led_filter;
    state.offset_decay = snapshot.offset_decay;
    state.pattern_delay = snapshot.pattern_delay;
    state.tick_delay = snapshot.tick_delay;
    state.jump_order = snapshot.jump_order;
    state.jump_row = snapshot.jump_row;
    state.tick_frames_left = 0;
    state.tick_carry = snapshot.tick_carry;
    state.ended = false;
    state.restart_row = snapshot.restart_row;
    state.fine_tempo = snapshot.fine_tempo;
    state.song_frame = snapshot.song_frame;
    state.pass_elapsed_frames = snapshot.song_frame;
    state.loop_jump = snapshot.loop_jump;
    state.pattern_end_order = snapshot.pattern_end_order;
    state.next_pattern_row = snapshot.next_pattern_row;
    state.played.copy_from_slice(&snapshot.played);
    if let (Some(impulse), Some(ImpulseSnapshot(saved))) =
        (state.impulse.as_deref_mut(), snapshot.impulse.as_ref())
    {
        impulse.clone_from(saved);
    }
    if let (Some(inverted), Some(saved)) =
        (state.inverted.as_deref_mut(), snapshot.inverted.as_ref())
    {
        inverted.restore(&state.module, saved);
    }

    let target_frame = u64_to_f64(snapshot.song_frame);
    for (dst, &frame) in state.first_frame.iter_mut().zip(timeline.rows().iter()) {
        *dst = if frame >= 0.0 && frame < target_frame {
            frame
        } else {
            -1.0
        };
    }
    for (dst, &frame) in state
        .order_first_frame
        .iter_mut()
        .zip(timeline.orders().iter())
    {
        *dst = if frame >= 0.0 && frame < target_frame {
            frame
        } else {
            -1.0
        };
    }
}

/// Last snapshot in `snapshots` with `song_frame <= target` (requires ascending `song_frame`).
#[must_use]
pub fn find_snapshot(snapshots: &[EngineSnapshot], target: f64) -> Option<&EngineSnapshot> {
    let idx = snapshots.partition_point(|s| u64_to_f64(s.song_frame) <= target);
    idx.checked_sub(1).and_then(|i| snapshots.get(i))
}
