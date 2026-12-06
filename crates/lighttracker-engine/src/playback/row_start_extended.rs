use crate::convert::{f64_eq, u64_to_f64};
use crate::formats::protracker::commands::LED_FILTER_SUB_COMMAND;
use crate::math::{max_nan, min_nan};
use crate::model::{
    CommandsSet, EffectMemory, ExtendedPanRule, GlissandoRule, RetriggerRule, SetFinetuneRule,
};
use crate::playback::channel::Direction;
use crate::playback::note::tuned_note_period_parts;
use crate::playback::periods::{clamp_held_period, finetune_rate, slid_period};
use crate::playback::retrig::retrig_ft2_channel_note;
use crate::playback::slides::slide_channel_volume;
use crate::playback::state::EngineState;
use crate::tables::{
    Extended, ExtraFine, PAN64_FIRST, St3Extended, VolumeCommand, extended_of, extra_fine_of,
    st3_extended_of,
};

fn song_loop(state: &mut EngineState, value: u8) {
    let row = state.row;
    let order = state.order;
    let target_row = {
        let Some(looper) = state.channels.first_mut() else {
            return;
        };
        if value == 0 {
            looper.loop_row = u16::try_from(row).unwrap_or(u16::MAX);
            return;
        }
        if looper.loop_count > 0 {
            looper.loop_count -= 1;
            if looper.loop_count == 0 {
                looper.loop_row = u16::try_from(row.saturating_add(1)).unwrap_or(u16::MAX);
                return;
            }
        } else {
            looper.loop_count = value;
        }
        usize::from(looper.loop_row)
    };
    state.jump_row = Some(target_row);
    state.jump_order = Some(order);
    state.loop_jump = true;
}

// `parameter` must already have `S00` memory recalled.
pub(super) fn start_st3_extended(state: &mut EngineState, channel_idx: usize, parameter: u8) {
    let value = parameter & 0x0f;
    match st3_extended_of(parameter >> 4) {
        Some(St3Extended::Glissando)
        | Some(St3Extended::HighOffset | St3Extended::Cut | St3Extended::Delay)
        | None => {}
        Some(St3Extended::Finetune) => {
            let rate = finetune_rate(value);
            let rules = state.rules;
            let module = &*state.module;
            let sample_finetunes = &state.sample_finetunes;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.rate_override = Some(rate);
                if matches!(rules.set_finetune, SetFinetuneRule::RetunesPlaying)
                    && channel.active
                    && let Some(note) = channel.note
                    && let Some(sample) = channel.sample(module)
                {
                    let period = tuned_note_period_parts(
                        &rules,
                        sample_finetunes,
                        sample,
                        channel.sample_instrument,
                        i32::from(note.get()) - 1,
                        channel.note_finetune,
                        Some(rate),
                    );
                    channel.period = clamp_held_period(rules.periods, rules.period_limits, period);
                }
            }
        }
        Some(St3Extended::VibratoWave) => {
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.vibrato_control = value & 3;
            }
        }
        Some(St3Extended::TremoloWave) => {
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.tremolo_control = value & 3;
            }
        }
        Some(St3Extended::Pan) => {
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.pan = f64::from(u16::from(value) * 17);
                channel.quick_ramp = true;
            }
        }
        Some(St3Extended::TickDelay) => {
            state.tick_delay = state.tick_delay.saturating_add(u16::from(value));
        }
        Some(St3Extended::SoundControl) => {
            let module = &*state.module;
            if value == 0x0f
                && let Some(channel) = state.channels.get_mut(channel_idx)
                && channel.active
                && let Some(sample) = channel.sample(module)
                && sample.opl().is_none()
            {
                if f64_eq(channel.position, 0.0) {
                    let end = if !channel.loop_exited
                        && let Some(span) = sample.loop_().span()
                    {
                        u64::from(span.end())
                    } else {
                        u64::try_from(sample.data().len()).unwrap_or(u64::MAX)
                    };
                    channel.position = max_nan(0.0, u64_to_f64(end) - 1.0);
                }
                channel.direction = Direction::Backward;
                channel.quick_ramp = true;
            }
        }
        Some(St3Extended::Loop) => {
            song_loop(state, value);
        }
        Some(St3Extended::PatternDelay) => {
            if state.pattern_delay == 0 {
                state.pattern_delay = value;
            }
        }
    }
}

pub(super) fn start_volume_column(
    state: &mut EngineState,
    channel_idx: usize,
    command: Option<VolumeCommand>,
    byte: u8,
) {
    match command {
        Some(VolumeCommand::SetVolume) => {
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.volume = f64::from(byte.saturating_sub(VolumeCommand::SetVolume.as_u8()));
                channel.quick_ramp = true;
            }
        }
        Some(VolumeCommand::FineDown) => {
            let value = f64::from(byte & 0x0f);
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.volume = max_nan(0.0, channel.volume - value);
            }
        }
        Some(VolumeCommand::FineUp) => {
            let value = f64::from(byte & 0x0f);
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.volume = min_nan(64.0, channel.volume + value);
            }
        }
        Some(VolumeCommand::VibratoSpeed) => {
            let value = byte & 0x0f;
            if value != 0
                && let Some(channel) = state.channels.get_mut(channel_idx)
            {
                channel.vibrato_speed = value;
            }
        }
        Some(VolumeCommand::VibratoDepth) => {
            let value = byte & 0x0f;
            if value != 0
                && let Some(channel) = state.channels.get_mut(channel_idx)
            {
                channel.vibrato_depth = value;
            }
        }
        Some(VolumeCommand::SetPan) => {
            let value = byte & 0x0f;
            let pan = match state.rules.commands {
                CommandsSet::FastTracker => value << 4,
                CommandsSet::Draft | CommandsSet::Extended => value * 17,
            };
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.pan = f64::from(pan);
                channel.quick_ramp = true;
            }
        }
        Some(VolumeCommand::SetPan64) => {
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.pan = (f64::from(byte.saturating_sub(PAN64_FIRST)) * 255.0) / 64.0;
                channel.quick_ramp = true;
            }
        }
        Some(VolumeCommand::TonePorta) => {
            let value = byte & 0x0f;
            if value != 0
                && let Some(channel) = state.channels.get_mut(channel_idx)
            {
                channel.tone_porta_memory = value * 16;
            }
        }
        Some(
            VolumeCommand::SlideDown
            | VolumeCommand::SlideUp
            | VolumeCommand::PanSlideLeft
            | VolumeCommand::PanSlideRight,
        )
        | None => {}
    }
}

// `E0x` writes bit 0 to CIA-A LED port: bit 0 == 0 enables the MOD LED filter (`E00` on, `E01` off).
pub(super) fn start_extended(
    state: &mut EngineState,
    channel_idx: usize,
    command: u8,
    value: u8,
    note: u8,
) {
    if command == LED_FILTER_SUB_COMMAND {
        state.led_filter = value & 1 == 0;
        return;
    }
    match extended_of(command) {
        Some(Extended::FineUp) => {
            if value == 0 && matches!(state.rules.effect_memory, EffectMemory::Shared) {
                return;
            }
            let rules = state.rules;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                if value != 0 {
                    channel.fine_up_memory = value;
                }
                let delta = -f64::from(u16::from(channel.fine_up_memory) * 4);
                let slid = slid_period(rules.periods, channel.period, delta);
                channel.period = clamp_held_period(rules.periods, rules.period_limits, slid);
            }
        }
        Some(Extended::FineDown) => {
            if value == 0 && matches!(state.rules.effect_memory, EffectMemory::Shared) {
                return;
            }
            let rules = state.rules;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                if value != 0 {
                    channel.fine_down_memory = value;
                }
                let delta = f64::from(u16::from(channel.fine_down_memory) * 4);
                let slid = slid_period(rules.periods, channel.period, delta);
                channel.period = clamp_held_period(rules.periods, rules.period_limits, slid);
            }
        }
        Some(Extended::Glissando) => match state.rules.glissando {
            GlissandoRule::Ignored => {}
            GlissandoRule::LaterTicks
            | GlissandoRule::WhileSliding
            | GlissandoRule::FastTracker => {
                if let Some(channel) = state.channels.get_mut(channel_idx) {
                    channel.glissando = value != 0;
                }
            }
        },
        Some(Extended::Finetune) => match state.rules.commands {
            CommandsSet::Draft | CommandsSet::FastTracker => {
                if let Some(channel) = state.channels.get_mut(channel_idx) {
                    channel.finetune_override = Some((i16::from(value) - 8) * 16);
                }
            }
            CommandsSet::Extended => {}
        },
        Some(Extended::Loop) => {
            let row = state.row;
            let order = state.order;
            let commands = state.rules.commands;
            let loop_target = if let Some(channel) = state.channels.get_mut(channel_idx) {
                if value == 0 {
                    channel.loop_row = u16::try_from(row).unwrap_or(u16::MAX);
                    None
                } else {
                    channel.loop_count = if channel.loop_count == 0 {
                        value
                    } else {
                        channel.loop_count - 1
                    };
                    if channel.loop_count > 0 {
                        Some(usize::from(channel.loop_row))
                    } else {
                        None
                    }
                }
            } else {
                None
            };
            if let Some(target_row) = loop_target {
                state.jump_row = Some(target_row);
                state.jump_order = Some(order);
                state.loop_jump = true;
                if matches!(commands, CommandsSet::FastTracker) {
                    state.next_pattern_row = Some(target_row);
                }
            }
        }
        Some(Extended::VibratoWave) => {
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.vibrato_control = value & 7;
            }
        }
        Some(Extended::TremoloWave) => {
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.tremolo_control = value & 7;
            }
        }
        Some(Extended::Pan) => match state.rules.extended_pan {
            ExtendedPanRule::ByCommands => match state.rules.commands {
                CommandsSet::FastTracker => {}
                CommandsSet::Draft | CommandsSet::Extended => {
                    if let Some(channel) = state.channels.get_mut(channel_idx) {
                        channel.pan = f64::from(u16::from(value) * 17);
                        channel.quick_ramp = true;
                    }
                }
            },
            ExtendedPanRule::S3m15 => {
                if let Some(channel) = state.channels.get_mut(channel_idx) {
                    channel.pan = f64::from(((u16::from(value) * 256 + 8) / 15).min(255));
                    channel.quick_ramp = true;
                }
            }
        },
        Some(Extended::Retrig) => match state.rules.commands {
            CommandsSet::FastTracker => {
                let module = &*state.module;
                let frames = state.frames;
                let retrigger = state.rules.retrigger;
                if let Some(channel) = state.channels.get_mut(channel_idx) {
                    let fires = match retrigger {
                        RetriggerRule::LaterTicks | RetriggerRule::Farandole => value == 0,
                        RetriggerRule::WithoutNote => value != 0 && note == 0,
                    };
                    if fires {
                        retrig_ft2_channel_note(module, frames, channel);
                    }
                }
            }
            CommandsSet::Draft | CommandsSet::Extended => {}
        },
        Some(Extended::FineVolUp) => {
            if value == 0 && matches!(state.rules.effect_memory, EffectMemory::Shared) {
                return;
            }
            let gain_ramp = state.rules.gain_ramp;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                if value != 0 {
                    channel.fine_vol_up_memory = value;
                }
                let next = min_nan(64.0, channel.volume + f64::from(channel.fine_vol_up_memory));
                slide_channel_volume(gain_ramp, channel, next);
            }
        }
        Some(Extended::FineVolDown) => {
            if value == 0 && matches!(state.rules.effect_memory, EffectMemory::Shared) {
                return;
            }
            let gain_ramp = state.rules.gain_ramp;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                if value != 0 {
                    channel.fine_vol_down_memory = value;
                }
                let next = max_nan(
                    0.0,
                    channel.volume - f64::from(channel.fine_vol_down_memory),
                );
                slide_channel_volume(gain_ramp, channel, next);
            }
        }
        Some(Extended::Cut) => {
            if value == 0
                && let Some(channel) = state.channels.get_mut(channel_idx)
            {
                channel.volume = 0.0;
                channel.quick_ramp = true;
            }
        }
        Some(Extended::PatternDelay) => {
            if state.pattern_delay == 0 {
                state.pattern_delay = value;
            }
        }
        Some(Extended::InvertLoop) => {
            // `EFx` speed holds until next `EFx`; steps once on tick 0 here, then every subsequent tick in `tick.rs`.
            let EngineState {
                ref mut inverted,
                ref mut channels,
                ..
            } = *state;
            if let (Some(inverted), Some(channel)) =
                (inverted.as_deref_mut(), channels.get_mut(channel_idx))
            {
                channel.invert_speed = value;
                inverted.step(channel);
            }
        }
        Some(Extended::Delay) | None => {}
    }
}

pub(super) fn start_extra_fine(
    state: &mut EngineState,
    channel_idx: usize,
    command: u8,
    value: u8,
) {
    let rules = state.rules;
    match extra_fine_of(command) {
        Some(ExtraFine::Up) => {
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                if value != 0 {
                    channel.extra_fine_up_memory = value;
                }
                let delta = -f64::from(channel.extra_fine_up_memory);
                let slid = slid_period(rules.periods, channel.period, delta);
                channel.period = clamp_held_period(rules.periods, rules.period_limits, slid);
            }
        }
        Some(ExtraFine::Down) => {
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                if value != 0 {
                    channel.extra_fine_down_memory = value;
                }
                let delta = f64::from(channel.extra_fine_down_memory);
                let slid = slid_period(rules.periods, channel.period, delta);
                channel.period = clamp_held_period(rules.periods, rules.period_limits, slid);
            }
        }
        None => {}
    }
}
