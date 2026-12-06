use crate::math::{max_nan, min_nan};
use crate::model::{CommandsSet, Module, PlaybackRules};
use crate::playback::channel::Channel;
use crate::playback::effect_steps::{retrig_volume, retrig_volume_of, scream_retrig_volume};
use crate::playback::note::{key_on, restart_sample, tuned_note_period_parts};
use crate::playback::periods::clamp_held_period;
use crate::playback::waveforms::WAVE_KEEPS_PHASE;

pub(super) fn counted_retrig_channel(
    module: &Module,
    rules: &PlaybackRules,
    sample_finetunes: &[Option<u8>],
    frames: u64,
    channel: &mut Channel,
    interval: u8,
    tick_in_row: u32,
) {
    if interval == 0 {
        return;
    }
    channel.retrig_count = channel.retrig_count.saturating_add(1);
    let iv = u32::from(interval);
    if !tick_in_row.is_multiple_of(iv) && channel.retrig_count < iv {
        return;
    }
    channel.retrig_count = 0;
    let Some(sample) = channel.sample(module) else {
        return;
    };
    let Some(note_nz) = channel.note else {
        return;
    };
    channel.period = clamp_held_period(
        rules.periods,
        rules.period_limits,
        tuned_note_period_parts(
            rules,
            sample_finetunes,
            sample,
            channel.sample_instrument,
            i32::from(note_nz.get()) - 1,
            None,
            channel.rate_override,
        ),
    );
    if channel.vibrato_control < WAVE_KEEPS_PHASE {
        channel.vibrato_position = 0;
    }
    restart_sample(module, frames, channel);
}

pub(super) fn retrig_channel_from_note(module: &Module, frames: u64, channel: &mut Channel) {
    let parameter = channel.retrig_parameter;
    let interval = u32::from((parameter & 0x0f).max(1));
    if channel.retrig_ticks != 0 && channel.retrig_ticks.is_multiple_of(interval) {
        restart_sample(module, frames, channel);
        let next = scream_retrig_volume(channel.volume, retrig_volume_of(parameter >> 4));
        channel.volume = max_nan(0.0, min_nan(64.0, next));
    }
    channel.retrig_ticks = channel.retrig_ticks.saturating_add(1);
}

pub(super) fn ft2_multi_retrig_channel(
    module: &Module,
    frames: u64,
    channel: &mut Channel,
    volume_column: u8,
) {
    let interval = u32::from(channel.retrig_memory);
    if channel.retrig_counter >= interval {
        channel.retrig_counter = 0;
        if interval > 0 {
            restart_sample(module, frames, channel);
            if (0x10..=0x50).contains(&volume_column) {
                channel.volume = f64::from(volume_column - 0x10);
            } else if (0xc0..=0xcf).contains(&volume_column) {
                channel.pan = f64::from((volume_column & 0x0f) << 4);
                channel.quick_ramp = true;
            } else {
                let next = scream_retrig_volume(channel.volume, channel.retrig_vol_memory);
                channel.volume = max_nan(0.0, min_nan(64.0, next));
            }
        }
    }
    channel.retrig_counter = channel.retrig_counter.saturating_add(1);
}

pub(super) fn multi_retrig_channel(
    module: &Module,
    commands: CommandsSet,
    frames: u64,
    channel: &mut Channel,
    volume_column: u8,
    tick_in_row: u32,
) {
    match commands {
        CommandsSet::FastTracker => {
            ft2_multi_retrig_channel(module, frames, channel, volume_column);
        }
        CommandsSet::Draft | CommandsSet::Extended => {
            let interval = u32::from(channel.retrig_memory);
            if interval == 0 || !tick_in_row.is_multiple_of(interval) {
                return;
            }
            restart_sample(module, frames, channel);
            let next = retrig_volume(channel.volume, channel.retrig_vol_memory);
            channel.volume = max_nan(0.0, min_nan(64.0, next));
        }
    }
}

pub(super) fn retrig_ft2_channel_note(module: &Module, frames: u64, channel: &mut Channel) {
    restart_sample(module, frames, channel);
    key_on(channel, None);
    if channel.vibrato_control < WAVE_KEEPS_PHASE {
        channel.vibrato_position = 0;
    }
    if channel.tremolo_control < WAVE_KEEPS_PHASE {
        channel.tremolo_position = 0;
    }
}

pub(super) fn restart_channel_note(
    module: &Module,
    rules: &PlaybackRules,
    sample_finetunes: &[Option<u8>],
    frames: u64,
    channel: &mut Channel,
) {
    let Some(sample) = channel.sample(module) else {
        return;
    };
    let Some(note_nz) = channel.note else {
        return;
    };
    if channel.fade == 0 {
        return;
    }
    let period = clamp_held_period(
        rules.periods,
        rules.period_limits,
        tuned_note_period_parts(
            rules,
            sample_finetunes,
            sample,
            channel.sample_instrument,
            i32::from(note_nz.get()) - 1,
            None,
            channel.rate_override,
        ),
    );
    channel.period = period;
    channel.target_period = period;
    channel.retrig_ticks = 0;
    channel.tremor_position = 0;
    if channel.vibrato_control < WAVE_KEEPS_PHASE {
        channel.vibrato_position = 0;
    }
    if channel.tremolo_control < WAVE_KEEPS_PHASE {
        channel.tremolo_position = 0;
    }
    restart_sample(module, frames, channel);
}
