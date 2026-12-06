use crate::math::{max_nan, min_nan};
use crate::model::{CommandsSet, PatternDelayRepeats, RetriggerRule, VolumeSlideTiming};
use crate::playback::channel::Channel;
use crate::playback::effect_steps::{
    far_retrig_interval, global_volume_slide_with_fine, porta_with_fine_step,
    volume_slide_with_fine,
};
use crate::playback::farandole::far_retrig_fires;
use crate::playback::note::{cut, key_off, restart_sample, reverse_sample_offset, trigger};
use crate::playback::periods::{clamp_held_period, slid_period};
use crate::playback::retrig::{
    counted_retrig_channel, multi_retrig_channel, restart_channel_note, retrig_channel_from_note,
    retrig_ft2_channel_note,
};
use crate::playback::row_start_extended::start_volume_column;
use crate::playback::slides::{
    LEAST_TEMPO, frequency_channel_slide, frequency_porta, recalled, slid, slid_tempo,
    slide_channel_to_target, slide_channel_volume, slide_channel_with_fine,
};
use crate::playback::state::EngineState;
use crate::tables::{
    COMPOSER_669_SLIDE_HERTZ, Effect, Extended, St3Extended, VolumeCommand, effect_of, extended_of,
    st3_extended_of, volume_command_of,
};

fn continue_st3_extended(
    channel: &mut Channel,
    parameter: u8,
    tick_in_row: u32,
    volume_column: u8,
) {
    let value = parameter & 0x0f;
    match st3_extended_of(parameter >> 4) {
        Some(St3Extended::Cut) => {
            if value != 0 && tick_in_row == u32::from(value) {
                cut(channel);
            }
        }
        Some(
            St3Extended::Glissando
            | St3Extended::Finetune
            | St3Extended::VibratoWave
            | St3Extended::TremoloWave
            | St3Extended::TickDelay
            | St3Extended::Pan
            | St3Extended::SoundControl
            | St3Extended::HighOffset
            | St3Extended::Loop
            | St3Extended::PatternDelay,
        )
        | None => {}
        Some(St3Extended::Delay) => {
            if tick_in_row == 0 && value > 0 {
                channel.delay_tick = Some(value);
                channel.delay_volume = volume_column;
            }
        }
    }
}

fn continue_volume_column(
    state: &mut EngineState,
    channel_idx: usize,
    command: Option<VolumeCommand>,
    byte: u8,
) {
    match command {
        Some(
            VolumeCommand::SetVolume
            | VolumeCommand::FineDown
            | VolumeCommand::FineUp
            | VolumeCommand::VibratoSpeed
            | VolumeCommand::VibratoDepth
            | VolumeCommand::SetPan
            | VolumeCommand::SetPan64,
        )
        | None => {}
        Some(VolumeCommand::SlideDown) => {
            let value = f64::from(byte & 0x0f);
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.volume = max_nan(0.0, channel.volume - value);
            }
        }
        Some(VolumeCommand::SlideUp) => {
            let value = f64::from(byte & 0x0f);
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.volume = min_nan(64.0, channel.volume + value);
            }
        }
        Some(VolumeCommand::PanSlideLeft) => {
            let value = f64::from(byte & 0x0f);
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.pan = max_nan(0.0, channel.pan - value);
            }
        }
        Some(VolumeCommand::PanSlideRight) => {
            let value = f64::from(byte & 0x0f);
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.pan = min_nan(255.0, channel.pan + value);
            }
        }
        Some(VolumeCommand::TonePorta) => {
            let periods = state.rules.periods;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                slide_channel_to_target(periods, channel);
            }
        }
    }
}

fn continue_extended(
    state: &mut EngineState,
    channel_idx: usize,
    command: u8,
    value: u8,
    tick_in_row: u32,
    note: u8,
) {
    match extended_of(command) {
        Some(Extended::Retrig) => {
            let skips_repeat_start = matches!(state.rules.retrigger, RetriggerRule::WithoutNote)
                && tick_in_row == 0
                && note != 0;
            if value != 0 && tick_in_row.is_multiple_of(u32::from(value)) && !skips_repeat_start {
                let module = &*state.module;
                let frames = state.frames;
                let commands = state.rules.commands;
                if let Some(channel) = state.channels.get_mut(channel_idx) {
                    match commands {
                        CommandsSet::FastTracker => {
                            retrig_ft2_channel_note(module, frames, channel);
                        }
                        CommandsSet::Draft | CommandsSet::Extended => {
                            restart_sample(module, frames, channel);
                        }
                    }
                }
            }
        }
        Some(Extended::Cut) => {
            if tick_in_row == u32::from(value)
                && let Some(channel) = state.channels.get_mut(channel_idx)
            {
                channel.volume = 0.0;
                channel.quick_ramp = true;
            }
        }
        Some(
            Extended::FineUp
            | Extended::FineDown
            | Extended::Glissando
            | Extended::VibratoWave
            | Extended::Finetune
            | Extended::Loop
            | Extended::TremoloWave
            | Extended::Pan
            | Extended::FineVolUp
            | Extended::FineVolDown
            | Extended::Delay
            | Extended::PatternDelay
            | Extended::InvertLoop,
        )
        | None => {}
    }
}

pub(super) fn continue_row(
    state: &mut EngineState,
    channel_idx: usize,
    note: u8,
    volume_column: u8,
    effect_byte: u8,
    parameter: u8,
    tick_in_row: u32,
) {
    let commands = state.rules.commands;
    let effect = effect_of(effect_byte, commands);
    let high = parameter >> 4;
    let low = parameter & 0x0f;
    let is_repeat_start = tick_in_row == 0;
    let holds_repeat_start = is_repeat_start
        && matches!(
            state.rules.pattern_delay_repeats,
            PatternDelayRepeats::HoldFirstTick
        );

    let delayed = state.channels.get_mut(channel_idx).and_then(|channel| {
        if channel.delay_tick.map(u32::from) == Some(tick_in_row) {
            channel.delay_tick = None;
            Some((
                channel.delay_note,
                channel.delay_instrument,
                channel.delay_volume,
            ))
        } else {
            None
        }
    });
    if let Some((delay_note, delay_instrument, delay_volume)) = delayed {
        trigger(
            state,
            channel_idx,
            delay_note,
            delay_instrument,
            false,
            effect,
            parameter,
            false,
        );
        if delay_volume != 0 {
            start_volume_column(
                state,
                channel_idx,
                volume_command_of(delay_volume, commands),
                delay_volume,
            );
        }
        if let Some(channel) = state.channels.get_mut(channel_idx) {
            channel.delay_volume = 0;
        }
    }

    if !holds_repeat_start {
        continue_volume_column(
            state,
            channel_idx,
            volume_command_of(volume_column, commands),
            volume_column,
        );
    }

    match effect {
        Some(
            Effect::Arpeggio
            | Effect::Vibrato
            | Effect::Tremolo
            | Effect::Tremor
            | Effect::SetPan
            | Effect::SampleOffset
            | Effect::Jump
            | Effect::SetVolume
            | Effect::PatternBreak
            | Effect::SpeedTempo
            | Effect::GlobalVolume
            | Effect::EnvelopePosition
            | Effect::ExtraFine
            | Effect::SetSpeed
            | Effect::ArpeggioWithMemory
            | Effect::FineVibrato
            | Effect::SetPanTo80
            | Effect::VibratoHalfDepth
            | Effect::SpeedTempoResetting
            | Effect::TempoByte
            | Effect::JumpAtPatternEnd
            | Effect::ArpeggioByNote
            | Effect::VibratoLeading
            | Effect::TremoloAcrossNotes
            | Effect::SetVolumeOf256
            | Effect::SampleOffsetBy1024
            | Effect::ExitLoop
            | Effect::FrequencyVibrato
            | Effect::FarVibratoSpeed
            | Effect::FarSustainedVibrato
            | Effect::FrequencyAdjust
            | Effect::BalanceSlide
            | Effect::EndsLasting
            | Effect::ParameterOnly
            | Effect::FarNotePort
            | Effect::FarFineTempo,
        )
        | None => {}
        Some(Effect::PortaUp) if !holds_repeat_start => {
            let rules = state.rules;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                let delta = -f64::from(u16::from(channel.porta_up_memory) * 4);
                let slid = slid_period(rules.periods, channel.period, delta);
                channel.period = clamp_held_period(rules.periods, rules.period_limits, slid);
            }
        }
        Some(Effect::PortaDown) if !holds_repeat_start => {
            let rules = state.rules;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                let delta = f64::from(u16::from(channel.porta_down_memory) * 4);
                let slid = slid_period(rules.periods, channel.period, delta);
                channel.period = clamp_held_period(rules.periods, rules.period_limits, slid);
            }
        }
        Some(Effect::TonePorta) if !holds_repeat_start => {
            let periods = state.rules.periods;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                slide_channel_to_target(periods, channel);
            }
        }
        Some(Effect::TonePortaVolSlide) if !holds_repeat_start => {
            let periods = state.rules.periods;
            let gain_ramp = state.rules.gain_ramp;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                slide_channel_to_target(periods, channel);
                let next = slid(channel.volume, channel.vol_slide_memory, 64.0);
                slide_channel_volume(gain_ramp, channel, next);
            }
        }
        Some(Effect::VibratoVolSlide | Effect::VolSlide) if !holds_repeat_start => {
            let gain_ramp = state.rules.gain_ramp;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                let next = slid(channel.volume, channel.vol_slide_memory, 64.0);
                slide_channel_volume(gain_ramp, channel, next);
            }
        }
        Some(
            Effect::PortaUp
            | Effect::PortaDown
            | Effect::TonePorta
            | Effect::TonePortaVolSlide
            | Effect::VibratoVolSlide
            | Effect::VolSlide,
        ) => {}
        Some(
            Effect::VolumeSlideWithFine
            | Effect::TonePortaVolumeSlideFromFirstTick
            | Effect::VibratoHalfDepthVolumeSlide
            | Effect::VibratoLeadingVolumeSlide
            | Effect::FarVolumeSlideUp,
        ) => {
            let periods = state.rules.periods;
            let every_tick = matches!(state.rules.volume_slides, VolumeSlideTiming::EveryTick);
            let gain_ramp = state.rules.gain_ramp;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                if effect == Some(Effect::TonePortaVolumeSlideFromFirstTick) {
                    slide_channel_to_target(periods, channel);
                }
                let next = volume_slide_with_fine(
                    channel.volume,
                    channel.vol_slide_memory,
                    is_repeat_start,
                    every_tick,
                );
                slide_channel_volume(gain_ramp, channel, next);
            }
        }
        Some(Effect::VibratoVolumeSlideWithFine) => {
            if !is_repeat_start {
                let gain_ramp = state.rules.gain_ramp;
                if let Some(channel) = state.channels.get_mut(channel_idx) {
                    let next = volume_slide_with_fine(
                        channel.volume,
                        channel.vol_slide_memory,
                        false,
                        false,
                    );
                    slide_channel_volume(gain_ramp, channel, next);
                }
            }
        }
        Some(Effect::TonePortaVolumeSlideWithFine) => {
            let periods = state.rules.periods;
            let gain_ramp = state.rules.gain_ramp;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                slide_channel_to_target(periods, channel);
                if !is_repeat_start {
                    let next = volume_slide_with_fine(
                        channel.volume,
                        channel.vol_slide_memory,
                        false,
                        false,
                    );
                    slide_channel_volume(gain_ramp, channel, next);
                }
            }
        }
        Some(Effect::PortaDownWithFine) => {
            let rules = state.rules;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                let delta = f64::from(porta_with_fine_step(channel.porta_memory, is_repeat_start));
                slide_channel_with_fine(&rules, channel, delta);
            }
        }
        Some(Effect::PortaUpWithFine) => {
            let rules = state.rules;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                let delta = -f64::from(porta_with_fine_step(channel.porta_memory, is_repeat_start));
                slide_channel_with_fine(&rules, channel, delta);
            }
        }
        Some(Effect::SetTempo) => {
            let mem = state
                .channels
                .get(channel_idx)
                .map_or(0, |ch| ch.tempo_memory);
            let tempo = recalled(parameter, mem);
            if tempo < LEAST_TEMPO {
                state.tempo = slid_tempo(state.tempo, tempo);
            }
        }
        Some(Effect::Extended) => {
            continue_extended(state, channel_idx, high, low, tick_in_row, note);
        }
        Some(Effect::ExtendedSt3) => {
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                let recalled_param = recalled(parameter, channel.extended_memory);
                continue_st3_extended(channel, recalled_param, tick_in_row, volume_column);
            }
        }
        Some(Effect::GlobalVolSlide) => {
            if !holds_repeat_start
                && let Some(mem) = state
                    .channels
                    .get(channel_idx)
                    .map(|ch| ch.global_slide_memory)
            {
                state.global_volume = slid(state.global_volume, u16::from(mem), 64.0);
            }
        }
        Some(Effect::GlobalVolumeSlideWithFine) => {
            if let Some(mem) = state
                .channels
                .get(channel_idx)
                .map(|ch| ch.global_slide_memory)
            {
                state.global_volume =
                    global_volume_slide_with_fine(state.global_volume, mem, is_repeat_start);
            }
        }
        Some(Effect::KeyOff) => {
            if u32::from(parameter) == tick_in_row {
                let module = &*state.module;
                if let Some(channel) = state.channels.get_mut(channel_idx) {
                    key_off(module, channel);
                }
            }
        }
        Some(Effect::PanSlide) => {
            if !holds_repeat_start && let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.pan = slid(channel.pan, u16::from(channel.pan_slide_memory), 255.0);
            }
        }
        Some(Effect::MultiRetrig) => {
            let module = &*state.module;
            let commands = state.rules.commands;
            let frames = state.frames;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                multi_retrig_channel(
                    module,
                    commands,
                    frames,
                    channel,
                    volume_column,
                    tick_in_row,
                );
            }
        }
        Some(Effect::RetrigFromNote) => {
            let module = &*state.module;
            let frames = state.frames;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                retrig_channel_from_note(module, frames, channel);
            }
        }
        Some(Effect::RetrigOnce | Effect::DelayAsRetrig) => {
            if low != 0 && state.tick == u32::from(low) {
                let module = &*state.module;
                let rules = state.rules;
                let sample_finetunes = &state.sample_finetunes;
                let frames = state.frames;
                if let Some(channel) = state.channels.get_mut(channel_idx) {
                    restart_channel_note(module, &rules, sample_finetunes, frames, channel);
                }
            }
        }
        Some(Effect::ReverseSampleOffset) => {
            let module = &*state.module;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                reverse_sample_offset(module, channel, parameter);
            }
        }
        Some(Effect::FrequencySlideUp) => {
            let rules = state.rules;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                let hz = f64::from(u32::from(parameter) * COMPOSER_669_SLIDE_HERTZ);
                frequency_channel_slide(&rules, channel, hz);
            }
        }
        Some(Effect::FrequencySlideDown) => {
            let rules = state.rules;
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                let hz = -f64::from(u32::from(parameter) * COMPOSER_669_SLIDE_HERTZ);
                frequency_channel_slide(&rules, channel, hz);
            }
        }
        Some(Effect::FrequencyPorta) => {
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                frequency_porta(channel, parameter);
            }
        }
        Some(Effect::FarRetrig) if matches!(state.rules.retrigger, RetriggerRule::Farandole) => {
            if far_retrig_fires(state.speed, state.fine_tempo, parameter, note, tick_in_row) {
                let module = &*state.module;
                let frames = state.frames;
                if let Some(channel) = state.channels.get_mut(channel_idx) {
                    restart_sample(module, frames, channel);
                }
            }
        }
        Some(Effect::SlotRetrig | Effect::FarRetrig) => {
            let module = &*state.module;
            let rules = state.rules;
            let sample_finetunes = &state.sample_finetunes;
            let frames = state.frames;
            let interval = if effect == Some(Effect::FarRetrig) {
                far_retrig_interval(parameter)
            } else {
                parameter
            };
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                counted_retrig_channel(
                    module,
                    &rules,
                    sample_finetunes,
                    frames,
                    channel,
                    interval,
                    tick_in_row,
                );
            }
        }
    }
}
