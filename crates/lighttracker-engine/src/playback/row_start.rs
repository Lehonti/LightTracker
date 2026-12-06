use crate::convert::f64_eq;
use crate::math::min_nan;
use core::num::NonZeroU8;

use crate::model::{
    CommandsSet, DelayedSampleRule, EffectMemory, NoteOffsetRule, SampleVolumeRule,
    VolumeSlideTiming, next_order,
};
use crate::playback::channel::Channel;
use crate::playback::effect_steps::{
    global_volume_slide_with_fine, porta_with_fine_step, retrig_volume_of, volume_slide_with_fine,
};
use crate::playback::farandole::{far_tempo, slid_fine_tempo, start_note_port};
use crate::playback::note::{
    key_off, offset_step, reverse_sample_offset, trigger, trigger_ft2_key_off_zero,
};
use crate::playback::pass_end::{load_named_sample, swaps_at_pass_end};
use crate::playback::retrig::{ft2_multi_retrig_channel, retrig_channel_from_note};
use crate::playback::row_start_extended::{
    start_extended, start_extra_fine, start_st3_extended, start_volume_column,
};
use crate::playback::slides::{
    LEAST_TEMPO, frequency_channel_slide, frequency_porta, recalled, recalled_u16,
    slide_channel_volume, slide_channel_with_fine,
};
use crate::playback::state::EngineState;
use crate::playback::waveforms::WAVE_KEEPS_PHASE;
use crate::tables::{
    COMPOSER_669_BALANCE_STEP, COMPOSER_669_SLIDE_HERTZ, Effect, Extended, St3Extended,
    VolumeCommand, effect_of, speed_of_tempo_byte, st3_extended_of, tempo_of_tempo_byte,
    volume_command_of,
};

const MULTITRACKER_TEMPO: f64 = 125.0;
const MULTITRACKER_SPEED: u32 = 6;
const SURROUND: u8 = 0xa4;

fn share_parameter(channel: &mut Channel, parameter: u8) {
    channel.vol_slide_memory = u16::from(parameter);
    channel.porta_memory = parameter;
    channel.tremor_memory = parameter;
    channel.arpeggio_memory = parameter;
    channel.retrig_parameter = parameter;
    channel.tremolo_speed = parameter >> 4;
    channel.tremolo_depth = parameter & 0x0f;
    channel.extended_memory = parameter;
}

#[derive(Clone, Copy)]
struct RowCell {
    note: u8,
    instrument: u8,
    volume_column: u8,
    effect: Option<Effect>,
    parameter: u8,
    st3_parameter: u8,
}

fn start_effect(state: &mut EngineState, channel_idx: usize, cell: RowCell) {
    let RowCell {
        note,
        instrument,
        volume_column,
        effect,
        parameter,
        st3_parameter,
    } = cell;
    let Some(effect) = effect else {
        return;
    };
    let high = parameter >> 4;
    let low = parameter & 0x0f;
    if effect == Effect::Extended {
        start_extended(state, channel_idx, high, low, note);
        return;
    }
    if effect == Effect::ExtendedSt3 {
        start_st3_extended(state, channel_idx, st3_parameter);
        return;
    }
    if effect == Effect::ExtraFine {
        start_extra_fine(state, channel_idx, high, low);
        return;
    }

    let module = &*state.module;
    let rules = state.rules;
    let frames = state.frames;
    let Some(channel) = state.channels.get_mut(channel_idx) else {
        return;
    };
    match effect {
        Effect::Arpeggio => {}
        Effect::Extended | Effect::ExtendedSt3 | Effect::ExtraFine => {}
        Effect::Jump => {
            state.jump_order = Some(EngineState::jump_target_of(module, parameter));
            match rules.commands {
                CommandsSet::Draft => {
                    if state.jump_row.is_none() {
                        state.jump_row = Some(0);
                    }
                }
                CommandsSet::FastTracker | CommandsSet::Extended => {
                    state.jump_row = Some(0);
                    state.next_pattern_row = None;
                }
            }
        }
        Effect::PatternBreak => {
            let break_row = usize::from(high) * 10 + usize::from(low);
            state.jump_row = Some(
                if matches!(rules.commands, CommandsSet::FastTracker) && break_row > 63 {
                    0
                } else {
                    break_row.min(255)
                },
            );
            if state.jump_order.is_none() {
                state.jump_order = Some(
                    state
                        .pattern_end_order
                        .unwrap_or_else(|| next_order(module, state.order)),
                );
            }
            state.next_pattern_row = None;
        }
        Effect::SpeedTempo => {
            if parameter != 0 {
                if parameter < LEAST_TEMPO {
                    state.speed = u32::from(parameter);
                } else {
                    state.tempo = f64::from(parameter);
                }
            }
        }
        Effect::SetSpeed => {
            if parameter != 0 {
                state.speed = u32::from(parameter);
                // A FAR's coarse tempo keeps the fine tempo's ticks a second.
                if state.fine_tempo != 0
                    && let Some(tempo) = far_tempo(state.speed, state.fine_tempo)
                {
                    state.tempo = tempo;
                }
            }
        }
        Effect::SpeedTempoResetting => {
            if parameter < LEAST_TEMPO {
                if parameter != 0 {
                    state.speed = u32::from(parameter);
                }
                state.tempo = MULTITRACKER_TEMPO;
            } else {
                state.tempo = f64::from(parameter);
                state.speed = MULTITRACKER_SPEED;
            }
        }
        Effect::TempoByte => {
            if parameter != 0 {
                state.speed = u32::from(speed_of_tempo_byte(parameter).get());
                state.tempo = tempo_of_tempo_byte(parameter);
            }
        }
        Effect::JumpAtPatternEnd => {
            state.pattern_end_order = Some(EngineState::jump_target_of(module, parameter));
        }
        Effect::GlobalVolume => {
            state.global_volume = min_nan(64.0, f64::from(parameter));
        }
        Effect::PortaUp => {
            if parameter != 0 {
                channel.porta_up_memory = parameter;
            }
        }
        Effect::PortaDown => {
            if parameter != 0 {
                channel.porta_down_memory = parameter;
            }
        }
        Effect::TonePorta => {
            if parameter != 0 {
                channel.tone_porta_memory = parameter;
            }
        }
        Effect::Vibrato
        | Effect::FineVibrato
        | Effect::VibratoHalfDepth
        | Effect::VibratoLeading
        | Effect::FarSustainedVibrato => {
            let written =
                effect == Effect::Vibrato && matches!(rules.effect_memory, EffectMemory::None);
            if high != 0 || written {
                channel.vibrato_speed = high;
            }
            if low != 0 || written {
                channel.vibrato_depth = low;
            }
        }
        Effect::Tremolo | Effect::TremoloAcrossNotes => {
            if high != 0 {
                channel.tremolo_speed = high;
            }
            if low != 0 {
                channel.tremolo_depth = low;
            }
            if effect == Effect::TremoloAcrossNotes {
                channel.tremolo_control |= WAVE_KEEPS_PHASE;
            }
        }
        Effect::TonePortaVolSlide | Effect::VibratoVolSlide | Effect::VolSlide => {
            if parameter != 0 {
                channel.vol_slide_memory = u16::from(parameter);
            }
        }
        Effect::VolumeSlideWithFine
        | Effect::TonePortaVolumeSlideFromFirstTick
        | Effect::VibratoHalfDepthVolumeSlide
        | Effect::VibratoLeadingVolumeSlide
        | Effect::FarVolumeSlideUp => {
            let every_tick = matches!(rules.volume_slides, VolumeSlideTiming::EveryTick);
            let stated = if effect == Effect::FarVolumeSlideUp {
                u16::from(parameter) * 8
            } else {
                u16::from(parameter)
            };
            channel.vol_slide_memory = recalled_u16(stated, channel.vol_slide_memory);
            let next =
                volume_slide_with_fine(channel.volume, channel.vol_slide_memory, true, every_tick);
            slide_channel_volume(rules.gain_ramp, channel, next);
        }
        Effect::VibratoVolumeSlideWithFine | Effect::TonePortaVolumeSlideWithFine => {
            channel.vol_slide_memory = recalled_u16(u16::from(parameter), channel.vol_slide_memory);
        }
        Effect::SetVolume => {
            channel.volume = min_nan(64.0, f64::from(parameter));
            channel.quick_ramp = true;
        }
        Effect::SetTempo => {
            channel.tempo_memory = recalled(parameter, channel.tempo_memory);
            if channel.tempo_memory >= LEAST_TEMPO {
                state.tempo = f64::from(channel.tempo_memory);
            }
        }
        Effect::PortaDownWithFine => {
            channel.far_port_step = 0.0;
            channel.porta_memory = recalled(parameter, channel.porta_memory);
            let delta = f64::from(porta_with_fine_step(channel.porta_memory, true));
            slide_channel_with_fine(&rules, channel, delta);
        }
        Effect::PortaUpWithFine => {
            channel.far_port_step = 0.0;
            channel.porta_memory = recalled(parameter, channel.porta_memory);
            let delta = -f64::from(porta_with_fine_step(channel.porta_memory, true));
            slide_channel_with_fine(&rules, channel, delta);
        }
        Effect::ArpeggioWithMemory => {
            channel.arpeggio_memory = recalled(parameter, channel.arpeggio_memory);
        }
        Effect::GlobalVolSlide => {
            if parameter != 0 {
                channel.global_slide_memory = parameter;
            }
        }
        Effect::Tremor => {
            if parameter != 0 || matches!(rules.effect_memory, EffectMemory::None) {
                channel.tremor_memory = parameter;
            }
        }
        Effect::GlobalVolumeSlideWithFine => {
            channel.global_slide_memory = recalled(parameter, channel.global_slide_memory);
            state.global_volume = global_volume_slide_with_fine(
                state.global_volume,
                channel.global_slide_memory,
                true,
            );
        }
        Effect::SampleOffset => {
            if matches!(rules.note_offset, NoteOffsetRule::Stacked) && note == 0 {
                let step = u64::from(offset_step(channel, parameter));
                channel.stacked_offset = channel.stacked_offset.saturating_add(step);
            }
        }
        Effect::KeyOff => {
            if parameter == 0 && !matches!(rules.commands, CommandsSet::FastTracker) {
                key_off(module, channel);
            }
        }
        Effect::MultiRetrig => {
            if high != 0 {
                channel.retrig_vol_memory = retrig_volume_of(high);
            }
            if low != 0 {
                channel.retrig_memory = low;
            }
            match rules.commands {
                CommandsSet::FastTracker => {
                    let has_volume_column = (0x10..=0x50).contains(&volume_column);
                    if note != 0 {
                        channel.retrig_counter = if has_volume_column { 1 } else { 2 };
                    } else if instrument == 0 && !has_volume_column {
                        ft2_multi_retrig_channel(module, frames, channel, volume_column);
                    }
                }
                CommandsSet::Draft | CommandsSet::Extended => {}
            }
        }
        Effect::RetrigFromNote => {
            channel.retrig_parameter = recalled(parameter, channel.retrig_parameter);
            retrig_channel_from_note(module, frames, channel);
        }
        Effect::SetPan => {
            channel.pan = f64::from(parameter);
            channel.quick_ramp = true;
        }
        Effect::EnvelopePosition => {
            let tick = u32::from(parameter);
            channel.volume_envelope_tick = tick;
            channel.panning_envelope_tick = tick;
        }
        Effect::PanSlide => {
            if parameter != 0 {
                channel.pan_slide_memory = parameter;
            }
        }
        Effect::SetPanTo80 => {
            if parameter <= 0x80 {
                channel.pan = min_nan(255.0, f64::from(u16::from(parameter) * 2));
            } else if parameter == SURROUND {
                channel.pan = 128.0;
            }
            channel.quick_ramp = true;
        }
        Effect::RetrigOnce | Effect::DelayAsRetrig | Effect::ArpeggioByNote => {}
        Effect::SetVolumeOf256 => {
            channel.volume = min_nan(64.0, f64::from(parameter) / 4.0);
            channel.quick_ramp = true;
        }
        Effect::SampleOffsetBy1024 => {}
        Effect::ExitLoop => {
            channel.loop_exited = true;
        }
        Effect::ReverseSampleOffset => {
            reverse_sample_offset(module, channel, parameter);
        }
        Effect::FrequencySlideUp => {
            let hz = f64::from(u32::from(parameter) * COMPOSER_669_SLIDE_HERTZ);
            frequency_channel_slide(&rules, channel, hz);
        }
        Effect::FrequencySlideDown => {
            let hz = -f64::from(u32::from(parameter) * COMPOSER_669_SLIDE_HERTZ);
            frequency_channel_slide(&rules, channel, hz);
        }
        Effect::FrequencyPorta => {
            frequency_porta(channel, parameter);
        }
        Effect::FrequencyAdjust => {
            channel.frequency_adjust = f64::from(u32::from(parameter) * COMPOSER_669_SLIDE_HERTZ);
        }
        Effect::BalanceSlide => {
            if parameter == 1 {
                channel.pan = min_nan(255.0, channel.pan + 255.0 * COMPOSER_669_BALANCE_STEP);
            }
        }
        Effect::FarVibratoSpeed => {
            let vibrato = u16::from(parameter) * 8;
            let vib_speed = u8::try_from(vibrato >> 4).unwrap_or(0);
            let vib_depth = u8::try_from(vibrato & 0x0f).unwrap_or(0);
            if vib_speed != 0 {
                channel.vibrato_speed = vib_speed;
            }
            if vib_depth != 0 {
                channel.vibrato_depth = vib_depth;
            }
        }
        Effect::FarNotePort => {
            start_note_port(channel, parameter, state.tempo);
        }
        Effect::FarFineTempo => {
            state.fine_tempo = slid_fine_tempo(state.fine_tempo, state.speed, parameter);
            if let Some(tempo) = far_tempo(state.speed, state.fine_tempo) {
                state.tempo = tempo;
            }
        }
        Effect::FrequencyVibrato
        | Effect::SlotRetrig
        | Effect::FarRetrig
        | Effect::EndsLasting
        | Effect::ParameterOnly => {}
    }
}

pub(super) fn start_row(
    state: &mut EngineState,
    channel_idx: usize,
    note: u8,
    instrument: u8,
    volume_column: u8,
    effect_byte: u8,
    parameter: u8,
) {
    let commands = state.rules.commands;
    let effect = effect_of(effect_byte, commands);
    let volume_command = volume_command_of(volume_column, commands);
    let high = parameter >> 4;
    let low = parameter & 0x0f;

    let mut st3_parameter = 0_u8;
    let mut ch_period = 0.0_f64;
    if let Some(channel) = state.channels.get_mut(channel_idx) {
        ch_period = channel.period;
        if effect == Some(Effect::ExtendedSt3) {
            st3_parameter = recalled(parameter, channel.extended_memory);
            if st3_parameter != 0 {
                channel.extended_memory = st3_parameter;
            }
        }
        channel.delay_tick = None;
        channel.delay_volume = 0;
        match state.rules.note_offset {
            NoteOffsetRule::Stacked => {
                if instrument != 0 {
                    channel.stacked_offset = 0;
                }
            }
            NoteOffsetRule::Own => {}
        }
    }

    let st3_command = if effect == Some(Effect::ExtendedSt3) {
        st3_extended_of(st3_parameter >> 4)
    } else {
        None
    };

    if st3_command == Some(St3Extended::Delay) && (st3_parameter & 0x0f) == 0 {
        // Scream Tracker 3 plays nothing of an SD0 cell, yet keeps its parameter as the last one.
        remember(state, channel_idx, effect, parameter);
        return;
    }

    let is_st3_delay = st3_command == Some(St3Extended::Delay);
    let is_high_offset = st3_command == Some(St3Extended::HighOffset);
    if is_high_offset && let Some(channel) = state.channels.get_mut(channel_idx) {
        channel.high_sample_offset = u32::from(st3_parameter & 0x0f) * 65_536;
    }
    let is_delayed =
        (effect == Some(Effect::Extended) && high == Extended::Delay.as_u8() && low > 0)
            || is_st3_delay;

    let allows_porta = match commands {
        CommandsSet::Draft | CommandsSet::FastTracker => true,
        CommandsSet::Extended => !f64_eq(ch_period, 0.0),
    };
    let is_tone_porta = allows_porta
        && (effect == Some(Effect::TonePorta)
            || effect == Some(Effect::TonePortaVolSlide)
            || effect == Some(Effect::TonePortaVolumeSlideWithFine)
            || effect == Some(Effect::TonePortaVolumeSlideFromFirstTick)
            || effect == Some(Effect::FarNotePort)
            || volume_command == Some(VolumeCommand::TonePorta)
            || (effect == Some(Effect::FrequencyPorta) && parameter != 0));

    let delays_volume =
        is_st3_delay || (is_delayed && matches!(commands, CommandsSet::FastTracker));
    if is_delayed {
        let module = &*state.module;
        let delayed_sample = state.rules.delayed_sample;
        let swaps_at_loop_end = swaps_at_pass_end(state.rules.sample_volume);
        let revives = matches!(state.rules.sample_volume, SampleVolumeRule::SwapsAtLoopEnd);
        if let Some(channel) = state.channels.get_mut(channel_idx) {
            channel.delay_tick = Some(if is_st3_delay {
                st3_parameter & 0x0f
            } else {
                low
            });
            channel.delay_note = note;
            channel.delay_instrument = instrument;
            channel.delay_volume = if delays_volume { volume_column } else { 0 };
            match delayed_sample {
                DelayedSampleRule::FirstTick if swaps_at_loop_end => {
                    // ProTracker `EDx` loads the named sample's volume/finetune/next-pass loop on tick 0.
                    if let Some(named) = NonZeroU8::new(instrument)
                        && module
                            .instruments()
                            .get(usize::from(instrument) - 1)
                            .is_some()
                    {
                        load_named_sample(module, channel, named, revives);
                    }
                }
                DelayedSampleRule::FirstTick => {
                    if instrument != 0
                        && channel.active
                        && let Some(named) = module.instruments().get(usize::from(instrument) - 1)
                    {
                        let sample_idx = usize::from(note)
                            .checked_sub(1)
                            .and_then(|idx| named.keymap().get(idx))
                            .copied()
                            .unwrap_or(0);
                        if let Some(sample) = named.samples().get(usize::from(sample_idx)) {
                            channel.volume = sample.volume().get();
                        }
                    }
                }
                DelayedSampleRule::WithNote => {}
            }
        }
    } else if matches!(commands, CommandsSet::FastTracker)
        && effect == Some(Effect::KeyOff)
        && parameter == 0
    {
        let module = &*state.module;
        if let Some(channel) = state.channels.get_mut(channel_idx) {
            trigger_ft2_key_off_zero(module, channel, instrument);
        }
    } else {
        trigger(
            state,
            channel_idx,
            note,
            instrument,
            is_tone_porta,
            effect,
            parameter,
            is_high_offset,
        );
    }

    if !delays_volume {
        start_volume_column(state, channel_idx, volume_command, volume_column);
    }
    start_effect(
        state,
        channel_idx,
        RowCell {
            note,
            instrument,
            volume_column,
            effect,
            parameter,
            st3_parameter,
        },
    );

    remember(state, channel_idx, effect, parameter);
}

fn remember(state: &mut EngineState, channel_idx: usize, effect: Option<Effect>, parameter: u8) {
    match state.rules.effect_memory {
        EffectMemory::Shared => {
            if effect.is_some()
                && parameter != 0
                && let Some(channel) = state.channels.get_mut(channel_idx)
            {
                share_parameter(channel, parameter);
            }
        }
        EffectMemory::PerEffect | EffectMemory::None => {}
    }
}
