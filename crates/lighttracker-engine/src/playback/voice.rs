use crate::convert::f64_eq;
#[cfg(any(test, feature = "test-api"))]
use crate::math::is_math_call_counting;
use crate::math::{max_nan, min_nan, sqrt};
use crate::model::{
    CommandsSet, ENVELOPE_MAX, FADE_FULL, FirstTickWaves, FrequencyModel, GainRamp, MIDDLE_C_RATE,
    OPL_MIDDLE_C_HZ, PanLaw, PatternDelayRepeats, TremoloDepth, TremorCount, VibratoType,
};
use crate::playback::arpeggio::{
    ArpeggioTick, arpeggio_by_note_parts, arpeggio_step, arpeggio_step_parts,
};
use crate::playback::channel::Channel;
use crate::playback::envelope::{envelope_next_tick, envelope_value};
use crate::playback::glissando::{GlissandoTick, glissando_period};
use crate::playback::periods::{
    VibratoShare, clamp_played_period, period_frequency, slid_period, vibrato_period_ruled,
};
use crate::playback::state::{EngineState, LONGEST_RAMP_FRAMES, MASTER_GAIN};
use crate::playback::waveforms::{auto_vibrato_value, tremolo_value_ruled};
use crate::tables::{
    COMPOSER_669_VIBRATO_HERTZ, Effect, VolumeCommand, effect_of, volume_command_of,
};

const HALF_CYCLE: u8 = 128;

#[derive(Debug, Clone, Copy)]
pub(super) struct RampContext {
    pub(super) gain_ramp: GainRamp,
    pub(super) quick_ramp_up_frames: i32,
    pub(super) quick_ramp_down_frames: i32,
    pub(super) global_volume_moved: bool,
}

fn compute_by_change_ramp(
    ctx: RampContext,
    channel: &Channel,
    target_left: f64,
    target_right: f64,
    tick_frames: i32,
) -> i32 {
    let rises = target_left > channel.gain_target_left || target_right > channel.gain_target_right;
    let quick = if rises {
        ctx.quick_ramp_up_frames
    } else {
        ctx.quick_ramp_down_frames
    };
    let was_sounding =
        !f64_eq(channel.gain_target_left, 0.0) || !f64_eq(channel.gain_target_right, 0.0);
    let sounds = !f64_eq(target_left, 0.0) || !f64_eq(target_right, 0.0);
    if channel.quick_ramp || ctx.global_volume_moved || !was_sounding || !sounds {
        quick
    } else {
        tick_frames.max(quick).min(LONGEST_RAMP_FRAMES)
    }
}

pub(super) fn ramp_frames_of(
    ctx: RampContext,
    channel: &Channel,
    target_left: f64,
    target_right: f64,
    tick_frames: u32,
) -> i32 {
    let tick_i32 = i32::try_from(tick_frames).unwrap_or(i32::MAX);
    match ctx.gain_ramp {
        GainRamp::WholeTick => tick_i32,
        GainRamp::ByChange | GainRamp::QuickSlides => {
            compute_by_change_ramp(ctx, channel, target_left, target_right, tick_i32)
        }
    }
}

#[inline]
pub(super) fn update_voice(
    state: &mut EngineState,
    channel_idx: usize,
    volume_column: u8,
    effect_byte: u8,
    parameter: u8,
    tick_frames: u32,
    tick_in_row: u32,
) {
    let module = &*state.module;
    let rules = state.rules;
    let state_tick = state.tick;
    let state_speed = state.speed;
    let sample_finetunes = &state.sample_finetunes;
    let sample_rate = state.sample_rate;
    let global_volume = state.global_volume;
    let global_volume_moved = state.global_volume_moved;
    let state_gain = state.gain;
    let quick_up = state.quick_ramp_up_frames;
    let quick_down = state.quick_ramp_down_frames;

    let Some(channel) = state.channels.get_mut(channel_idx) else {
        return;
    };
    let Some((sample, instrument)) = channel
        .active
        .then(|| channel.sample(module).zip(channel.instrument(module)))
        .flatten()
    else {
        channel.clear_output();
        return;
    };

    let model = rules.periods;
    let has_modulation = (volume_column | effect_byte | parameter) != 0;
    let effect = if has_modulation {
        effect_of(effect_byte, rules.commands)
    } else {
        None
    };
    let mut period = if effect == Some(Effect::ArpeggioByNote) {
        arpeggio_by_note_parts(
            &rules,
            sample_finetunes,
            state_tick,
            sample,
            channel,
            parameter,
        )
    } else {
        channel.period
    };
    period = glissando_period(
        &rules,
        sample_finetunes,
        sample,
        channel,
        period,
        GlissandoTick {
            effect,
            volume_column,
            parameter,
            row_tick: state_tick,
            tick_in_row,
        },
    );
    let wave_first_tick = match (rules.first_tick_waves, rules.pattern_delay_repeats) {
        (FirstTickWaves::Skip, PatternDelayRepeats::ByFirstTickWaves) => state_tick == 0,
        (FirstTickWaves::Skip, PatternDelayRepeats::HoldFirstTick)
        | (FirstTickWaves::Advance | FirstTickWaves::Hold, _) => tick_in_row == 0,
    };
    let moves_wave = !wave_first_tick
        || match rules.first_tick_waves {
            FirstTickWaves::Advance => true,
            FirstTickWaves::Hold | FirstTickWaves::Skip => false,
        };
    let plays_wave = !wave_first_tick
        || match rules.first_tick_waves {
            FirstTickWaves::Advance | FirstTickWaves::Hold => true,
            FirstTickWaves::Skip => false,
        };
    if has_modulation {
        let arpeggio = if effect == Some(Effect::Arpeggio) {
            parameter
        } else if effect == Some(Effect::ArpeggioWithMemory) {
            channel.arpeggio_memory
        } else {
            0
        };
        if arpeggio != 0 {
            let step = arpeggio_step(
                rules.arpeggio,
                arpeggio,
                ArpeggioTick {
                    speed: state_speed,
                    row_tick: state_tick,
                    tick_in_row,
                },
            );
            period = arpeggio_step_parts(&rules, sample_finetunes, sample, channel, period, step);
        }
        let is_volume_column_vibrato =
            volume_command_of(volume_column, rules.commands) == Some(VolumeCommand::VibratoDepth);
        let is_half_depth_vibrato = effect == Some(Effect::VibratoHalfDepth)
            || effect == Some(Effect::VibratoHalfDepthVolumeSlide);
        let is_leading_vibrato = effect == Some(Effect::VibratoLeading)
            || effect == Some(Effect::VibratoLeadingVolumeSlide);
        let is_vibrato = effect == Some(Effect::Vibrato)
            || effect == Some(Effect::VibratoVolSlide)
            || is_volume_column_vibrato
            || effect == Some(Effect::VibratoVolumeSlideWithFine)
            || effect == Some(Effect::FineVibrato)
            || effect == Some(Effect::FarVibratoSpeed)
            || effect == Some(Effect::FarSustainedVibrato)
            || is_half_depth_vibrato
            || is_leading_vibrato;
        if is_vibrato && plays_wave {
            if moves_wave && is_leading_vibrato {
                channel.vibrato_position = channel
                    .vibrato_position
                    .wrapping_add(channel.vibrato_speed.wrapping_mul(4));
            }
            let position = if is_half_depth_vibrato {
                channel.vibrato_position.wrapping_add(HALF_CYCLE)
            } else {
                channel.vibrato_position
            };
            let share = if effect == Some(Effect::FineVibrato) {
                VibratoShare::Quarter
            } else if is_half_depth_vibrato {
                VibratoShare::Half
            } else {
                VibratoShare::Full
            };
            period = vibrato_period_ruled(
                model,
                period,
                channel.vibrato_control,
                position,
                channel.vibrato_depth,
                share,
                rules.commands,
                rules.random_wave,
            );
            if moves_wave && !is_leading_vibrato {
                channel.vibrato_position = channel
                    .vibrato_position
                    .wrapping_add(channel.vibrato_speed.wrapping_mul(4));
            }
        }
        if effect == Some(Effect::FrequencyVibrato) && parameter != 0 {
            if (channel.vibrato_position & 1) == 1 {
                period += f64::from(u32::from(parameter) * COMPOSER_669_VIBRATO_HERTZ);
            }
            channel.vibrato_position = channel.vibrato_position.wrapping_add(1);
        }
    }

    let vib_depth = instrument.vibrato_depth();
    let vib_rate = instrument.vibrato_rate();
    if vib_depth != 0 && vib_rate != 0 {
        let sweep = instrument.vibrato_sweep();
        let depth = if sweep == 0 {
            f64::from(vib_depth)
        } else {
            min_nan(
                f64::from(vib_depth),
                (f64::from(channel.auto_vibrato_ticks) * f64::from(vib_depth)) / f64::from(sweep),
            )
        };
        channel.auto_vibrato_ticks = channel.auto_vibrato_ticks.saturating_add(1);
        match rules.commands {
            CommandsSet::FastTracker | CommandsSet::Extended => {
                channel.auto_vibrato_position =
                    channel.auto_vibrato_position.wrapping_add(vib_rate);
            }
            CommandsSet::Draft => {}
        }
        let wave = auto_vibrato_value(
            instrument.vibrato_type(),
            channel.auto_vibrato_position,
            rules.commands,
        );
        if !matches!(rules.commands, CommandsSet::Draft)
            && matches!(instrument.vibrato_type(), VibratoType::Random)
        {
            channel.auto_vibrato_position = channel.auto_vibrato_position.wrapping_add(1);
        }
        period = slid_period(model, period, (wave * depth) / 64.0);
        match rules.commands {
            CommandsSet::Draft => {
                channel.auto_vibrato_position =
                    channel.auto_vibrato_position.wrapping_add(vib_rate);
            }
            CommandsSet::FastTracker | CommandsSet::Extended => {}
        }
    }

    period = clamp_played_period(model, rules.period_limits, period);
    let base_freq_hz = if matches!(model, FrequencyModel::Linear) && period.is_finite() {
        #[cfg(any(test, feature = "test-api"))]
        let skip_cache = is_math_call_counting();
        #[cfg(not(any(test, feature = "test-api")))]
        let skip_cache = false;
        let bits = period.to_bits();
        if !skip_cache
            && let Some(&(cached_bits, cached_freq)) = state.linear_freq_cache.get(channel_idx)
            && cached_bits == bits
        {
            cached_freq
        } else {
            let computed = period_frequency(model, period);
            if let Some(slot) = state.linear_freq_cache.get_mut(channel_idx) {
                *slot = (bits, computed);
            }
            computed
        }
    } else {
        period_frequency(model, period)
    };
    let raw_rate_hz = base_freq_hz + channel.frequency_adjust;
    let sample_rate_hz = if raw_rate_hz.is_finite() && raw_rate_hz >= 0.0 {
        raw_rate_hz
    } else {
        0.0
    };
    let raw_step = if sample_rate > 0.0 {
        sample_rate_hz / sample_rate
    } else {
        0.0
    };
    channel.step = if raw_step.is_finite() && raw_step >= 0.0 {
        raw_step
    } else {
        0.0
    };

    let mut volume = channel.volume;
    if (effect == Some(Effect::Tremolo) || effect == Some(Effect::TremoloAcrossNotes)) && plays_wave
    {
        let wave = tremolo_value_ruled(
            channel.tremolo_control,
            channel.tremolo_position,
            channel.vibrato_position,
            rules.commands,
            rules.random_wave,
        );
        let divisor = match rules.tremolo_depth {
            TremoloDepth::Full => 64.0,
            TremoloDepth::Half => 128.0,
        };
        volume += (wave * f64::from(channel.tremolo_depth)) / divisor;
        if moves_wave {
            channel.tremolo_position = channel
                .tremolo_position
                .wrapping_add(channel.tremolo_speed.wrapping_mul(4));
        }
    }
    if effect == Some(Effect::Tremor) {
        let tremor = channel.tremor_memory;
        let on_ticks = u32::from(tremor >> 4) + 1;
        let off_ticks = u32::from(tremor & 0x0f) + 1;
        let cycle = on_ticks + off_ticks;
        match rules.commands {
            CommandsSet::FastTracker => {
                if tick_in_row != 0 {
                    channel.tremor_muted = (channel.tremor_position % cycle) >= on_ticks;
                    channel.tremor_position = channel.tremor_position.saturating_add(1);
                }
                if channel.tremor_muted {
                    volume = 0.0;
                }
            }
            CommandsSet::Draft | CommandsSet::Extended => {
                match rules.tremor_count {
                    TremorCount::Wraps => {
                        if channel.tremor_position >= cycle {
                            channel.tremor_position = 0;
                        }
                    }
                    TremorCount::Modulo => {}
                }
                if (channel.tremor_position % cycle) >= on_ticks {
                    volume = 0.0;
                }
                channel.tremor_position = channel.tremor_position.saturating_add(1);
            }
        }
    }
    let volume = max_nan(0.0, min_nan(64.0, volume));
    let mut envelope_volume = f64::from(ENVELOPE_MAX);
    if let Some(vol_env) = instrument.volume_envelope() {
        envelope_volume = envelope_value(vol_env, channel.volume_envelope_tick);
        channel.volume_envelope_tick = envelope_next_tick(
            vol_env,
            channel.volume_envelope_tick,
            channel.key_on,
            rules.commands,
        );
    }
    if !channel.key_on && sample.opl().is_none() {
        channel.fade = channel.fade.saturating_sub(instrument.fadeout());
    }

    let mut pan = channel.pan;
    if let Some(pan_env) = instrument.panning_envelope() {
        let half = f64::from(ENVELOPE_MAX) / 2.0;
        let env_pan = envelope_value(pan_env, channel.panning_envelope_tick);
        pan += ((env_pan - half) * (128.0 - (pan - 128.0).abs())) / half;
        channel.panning_envelope_tick = envelope_next_tick(
            pan_env,
            channel.panning_envelope_tick,
            channel.key_on,
            rules.commands,
        );
    }
    pan = max_nan(0.0, min_nan(255.0, pan));

    let level = (volume / 64.0)
        * (envelope_volume / f64::from(ENVELOPE_MAX))
        * (f64::from(channel.fade) / f64::from(FADE_FULL))
        * (global_volume / 64.0);
    channel.level = level;

    let (target_left, target_right) = if sample.opl().is_some() {
        channel.opl_freq_hz = sample_rate_hz * (OPL_MIDDLE_C_HZ / f64::from(MIDDLE_C_RATE));
        channel.opl_volume = volume;
        let opl_gain = if channel.muted {
            0.0
        } else {
            (envelope_volume / f64::from(ENVELOPE_MAX))
                * (f64::from(channel.fade) / f64::from(FADE_FULL))
                * (global_volume / 64.0)
                * MASTER_GAIN
        };
        (
            if pan <= 170.0 { opl_gain } else { 0.0 },
            if pan >= 85.0 { opl_gain } else { 0.0 },
        )
    } else {
        let gain = if channel.muted {
            0.0
        } else {
            level * state_gain
        };
        if gain.to_bits() == 0.0_f64.to_bits() {
            (0.0, 0.0)
        } else {
            let right_share = pan / 255.0;
            match rules.pan_law {
                PanLaw::EqualPower => (gain * sqrt(1.0 - right_share), gain * sqrt(right_share)),
                PanLaw::Ft2 => (gain * sqrt((256.0 - pan) / 256.0), gain * sqrt(pan / 256.0)),
                PanLaw::Linear => (gain * (1.0 - right_share), gain * right_share),
            }
        }
    };

    let ramp_frames = ramp_frames_of(
        RampContext {
            gain_ramp: rules.gain_ramp,
            quick_ramp_up_frames: quick_up,
            quick_ramp_down_frames: quick_down,
            global_volume_moved,
        },
        channel,
        target_left,
        target_right,
        tick_frames,
    );
    let ramp_f64 = f64::from(ramp_frames);
    channel.gain_step_left = (target_left - channel.gain_left) / ramp_f64;
    channel.gain_step_right = (target_right - channel.gain_right) / ramp_f64;
    channel.ramp_frames = ramp_frames;
    channel.gain_target_left = target_left;
    channel.gain_target_right = target_right;
    channel.quick_ramp = false;
}
