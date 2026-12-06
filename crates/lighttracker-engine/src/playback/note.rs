use core::num::NonZeroU8;

use crate::convert::{f64_eq, u64_to_f64};
use crate::model::{
    CommandsSet, FADE_FULL, Instrument, KEY_OFF_NOTE, LAST_NOTE, Module, NoteOffsetRule,
    OffsetPastLoop, PlaybackRules, Sample, SampleLoop, SampleLoops, SampleVolumeRule,
    TonePortaOnStopped, Tuning,
};
use crate::playback::channel::{Channel, Direction};
use crate::playback::opl::{release_opl_voice, reset_opl_voice, trigger_opl_patch};
use crate::playback::pass_end::{
    finetune_of, has_sticky_finetune, load_named_sample, loops_after_whole_sample, offset_end,
    start_at, swaps_at_pass_end,
};
use crate::playback::periods::{NoteRules, clamp_held_period, relative_note_period, ruled_period};
use crate::playback::state::EngineState;
use crate::playback::waveforms::WAVE_KEEPS_PHASE;
use crate::tables::{Effect, Extended};

pub(super) fn tuned_note_period_parts(
    rules: &PlaybackRules,
    sample_finetunes: &[Option<u8>],
    sample: &Sample,
    instrument_number: Option<NonZeroU8>,
    note_index: i32,
    row_finetune: Option<i16>,
    rate_override: Option<u16>,
) -> f64 {
    let note_rules = NoteRules::from_rules(rules);
    if matches!(rules.commands, CommandsSet::Extended)
        && matches!(sample.tuning(), Tuning::Relative { .. })
    {
        let persisted = row_finetune.map(i32::from).or_else(|| {
            let num = usize::from(instrument_number?.get());
            sample_finetunes
                .get(num.checked_sub(1)?)
                .copied()
                .flatten()
                .map(i32::from)
        });
        if let Some(ft) = persisted {
            return relative_note_period(note_rules, note_index, 0, ft);
        }
    }
    ruled_period(
        note_rules,
        sample.tuning(),
        note_index,
        row_finetune.map(i32::from),
        rate_override.map(f64::from),
    )
}

pub(super) fn key_off(module: &Module, channel: &mut Channel) {
    channel.key_on = false;
    channel.quick_ramp = true;
    if channel.sample(module).and_then(Sample::opl).is_some() {
        release_opl_voice(&mut channel.opl);
        return;
    }
    if channel
        .instrument(module)
        .and_then(Instrument::volume_envelope)
        .is_none()
    {
        channel.volume = 0.0;
    }
}

pub(super) fn key_on(channel: &mut Channel, sample: Option<&Sample>) {
    channel.key_on = true;
    channel.quick_ramp = true;
    channel.fade = FADE_FULL;
    channel.volume_envelope_tick = 0;
    channel.panning_envelope_tick = 0;
    channel.auto_vibrato_position = 0;
    channel.auto_vibrato_ticks = 0;
    if let Some(sample) = sample {
        channel.volume = sample.volume().get();
        if let Some(pan) = sample.panning() {
            channel.pan = f64::from(pan);
        }
    }
}

// FT2 `K00` on tick 0 releases key without reloading sample, note, or OPL state.
pub(super) fn trigger_ft2_key_off_zero(
    module: &Module,
    channel: &mut Channel,
    instrument_byte: u8,
) {
    channel.key_on = false;
    channel.quick_ramp = true;
    if instrument_byte == 0
        && channel
            .instrument(module)
            .and_then(Instrument::volume_envelope)
            .is_none()
    {
        channel.volume = 0.0;
    }
}

pub(super) fn offset_step(channel: &mut Channel, parameter: u8) -> u32 {
    if parameter != 0 {
        channel.sample_offset_memory = u16::from(parameter);
    }
    u32::from(channel.sample_offset_memory) * 256
}

// UltraTracker `9xx` + `5x2`: reverse playback from `parameter * 1024` frames before sample end.
pub(super) fn reverse_sample_offset(module: &Module, channel: &mut Channel, parameter: u8) {
    let Some(sample) = channel.sample(module) else {
        return;
    };
    if sample.opl().is_some() || !channel.active {
        return;
    }
    let offset = usize::from(parameter) * 1_024;
    let data_len = sample.data().len();
    if offset >= data_len {
        channel.active = false;
        return;
    }
    let next_pos = u64::try_from(data_len - 1 - offset).unwrap_or(0);
    channel.position = u64_to_f64(next_pos);
    channel.direction = Direction::Backward;
    channel.quick_ramp = true;
}

pub(super) fn cut(channel: &mut Channel) {
    channel.volume = 0.0;
    channel.fade = 0;
    channel.quick_ramp = true;
}

pub(super) fn restart_sample(module: &Module, frames: u64, channel: &mut Channel) {
    if let Some(next) = channel.next_sample.take() {
        channel.sample_instrument = Some(next);
        channel.sample_index = Some(0);
        channel.held_loop = None;
    }
    let Some(sample) = channel.sample(module) else {
        return;
    };
    if matches!(module.rules().sample_loops, SampleLoops::ProTracker) {
        let whole_first = loops_after_whole_sample(sample);
        channel.held_loop = whole_first.then_some(SampleLoop::None);
        channel.next_sample = channel.sample_instrument.filter(|_| whole_first);
    }
    channel.quick_ramp = true;
    channel.position = 0.0;
    channel.direction = Direction::Forward;
    channel.loop_exited = false;
    channel.triggered_at = Some(frames);
    if let Some(patch) = sample.opl() {
        trigger_opl_patch(&mut channel.opl, patch);
        channel.active = channel.opl.active;
        return;
    }
    reset_opl_voice(&mut channel.opl);
    channel.active = !sample.data().is_empty();
}

fn start_volume(
    rules: &PlaybackRules,
    channel: &mut Channel,
    instrument_byte: u8,
    sample: &Sample,
) {
    let every_note = match rules.sample_volume {
        SampleVolumeRule::EveryNote => true,
        SampleVolumeRule::WithInstrument
        | SampleVolumeRule::SwapsSample
        | SampleVolumeRule::SwapsAtLoopEnd
        | SampleVolumeRule::SwapsPlayingAtLoopEnd => false,
    };
    if instrument_byte != 0 || every_note {
        key_on(channel, Some(sample));
    } else {
        match rules.commands {
            CommandsSet::FastTracker => {
                channel.quick_ramp = true;
            }
            CommandsSet::Draft | CommandsSet::Extended => {
                key_on(channel, None);
            }
        }
    }
}

// ST3/FT2/libopenmpt update the held note on tone portamento; Draft keeps the last triggered note.
const fn holds_portamento_note(commands: CommandsSet) -> bool {
    match commands {
        CommandsSet::FastTracker | CommandsSet::Extended => true,
        CommandsSet::Draft => false,
    }
}

const fn starts_on_untouched(rule: TonePortaOnStopped) -> bool {
    matches!(
        rule,
        TonePortaOnStopped::RestartsSample | TonePortaOnStopped::StartsOnUntouched
    )
}

const fn restarts_stopped_sample(rule: TonePortaOnStopped, active: bool) -> bool {
    match rule {
        TonePortaOnStopped::SlidesSilent | TonePortaOnStopped::StartsOnUntouched => false,
        TonePortaOnStopped::RestartsSample => !active,
    }
}

fn trigger_bare_instrument(
    module: &Module,
    rules: &PlaybackRules,
    channel: &mut Channel,
    instrument_byte: u8,
) {
    if instrument_byte == 0 {
        return;
    }
    if swaps_at_pass_end(rules.sample_volume) {
        if let Some(named) = channel.instrument_number {
            let revive = matches!(rules.sample_volume, SampleVolumeRule::SwapsAtLoopEnd);
            load_named_sample(module, channel, named, revive);
            channel.quick_ramp = true;
        }
        return;
    }
    let next_sample = channel
        .instrument(module)
        .and_then(|inst| inst.samples().first());
    let current_sample = channel.sample(module);
    let volume_sample = match rules.commands {
        CommandsSet::Extended => next_sample.or(current_sample),
        CommandsSet::Draft | CommandsSet::FastTracker => current_sample,
    };
    if let Some(vol_sample) = volume_sample {
        key_on(channel, Some(vol_sample));
    }
    let swaps = match rules.sample_volume {
        SampleVolumeRule::SwapsSample => true,
        SampleVolumeRule::EveryNote
        | SampleVolumeRule::WithInstrument
        | SampleVolumeRule::SwapsAtLoopEnd
        | SampleVolumeRule::SwapsPlayingAtLoopEnd => false,
    };
    if swaps && let Some(next) = next_sample {
        let previous_sample = current_sample;
        channel.sample_instrument = channel.instrument_number;
        channel.sample_index = Some(0);
        if let Some(patch) = next.opl() {
            if channel.period <= 0.0 {
                channel.active = false;
            } else if !channel.active
                || previous_sample.is_none_or(|prev| !core::ptr::eq(prev, next))
            {
                trigger_opl_patch(&mut channel.opl, patch);
                channel.active = channel.opl.active;
            }
        } else {
            reset_opl_voice(&mut channel.opl);
            let data_len = next.data().len();
            let data_len_f64 = u64_to_f64(u64::try_from(data_len).unwrap_or(u64::MAX));
            if channel.period <= 0.0 || data_len == 0 {
                channel.active = false;
            } else if !channel.active {
                channel.position = 0.0;
                channel.direction = Direction::Forward;
                channel.loop_exited = false;
                channel.active = true;
            } else if channel.position >= data_len_f64 {
                let restarts_loop = match rules.offset_past_loop {
                    OffsetPastLoop::RestartsLoop => true,
                    OffsetPastLoop::Plays | OffsetPastLoop::Stops | OffsetPastLoop::Wraps => false,
                };
                if restarts_loop && let Some(span) = next.loop_().span() {
                    channel.position = f64::from(span.start());
                    channel.direction = Direction::Forward;
                    channel.loop_exited = false;
                } else {
                    channel.active = false;
                }
            }
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "trigger requires explicit cell note/instrument/effect/parameter and portamento/high-offset row flags without defaults"
)]
pub(super) fn trigger(
    state: &mut EngineState,
    channel_idx: usize,
    note: u8,
    instrument_byte: u8,
    is_tone_porta: bool,
    effect: Option<Effect>,
    parameter: u8,
    is_high_offset_row: bool,
) {
    let module = &*state.module;
    let rules = state.rules;
    let frames = state.frames;

    let swaps_pass_end = swaps_at_pass_end(rules.sample_volume);
    let revives = matches!(rules.sample_volume, SampleVolumeRule::SwapsAtLoopEnd);
    let sticky_finetune = has_sticky_finetune(&rules);
    if let Some(inst_nz) = NonZeroU8::new(instrument_byte)
        && module
            .instruments()
            .get(usize::from(inst_nz.get()) - 1)
            .is_some()
        && let Some(channel) = state.channels.get_mut(channel_idx)
    {
        channel.instrument_number = Some(inst_nz);
        channel.rate_override = None;
        channel.frequency_adjust = 0.0;
        channel.invert_offset = 0;
        if revives {
            channel.finetune_override = finetune_of(module, inst_nz);
        }
    }

    if note == KEY_OFF_NOTE {
        if let Some(channel) = state.channels.get_mut(channel_idx) {
            key_off(module, channel);
            if matches!(rules.commands, CommandsSet::FastTracker)
                && instrument_byte != 0
                && let Some(sample) = channel.sample(module)
            {
                channel.volume = sample.volume().get();
                if let Some(pan) = sample.panning() {
                    channel.pan = f64::from(pan);
                }
            }
        }
        return;
    }

    if !(1..=LAST_NOTE).contains(&note) {
        if let Some(channel) = state.channels.get_mut(channel_idx) {
            trigger_bare_instrument(module, &rules, channel, instrument_byte);
        }
        return;
    }

    let Some(ch) = state.channels.get(channel_idx) else {
        return;
    };
    let Some(inst_nz) = ch.instrument_number else {
        return;
    };
    let (rate_override, finetune_override, ch_active, ch_period) =
        (ch.rate_override, ch.finetune_override, ch.active, ch.period);
    let Some(instrument) = module.instruments().get(usize::from(inst_nz.get()) - 1) else {
        return;
    };

    let untouched =
        !ch_active && f64_eq(ch_period, 0.0) && starts_on_untouched(rules.tone_porta_on_stopped);
    let restarts = is_tone_porta && restarts_stopped_sample(rules.tone_porta_on_stopped, ch_active);
    if is_tone_porta && !untouched {
        if restarts {
            let sample_index = instrument
                .keymap()
                .get(usize::from(note) - 1)
                .copied()
                .unwrap_or(0);
            let Some(sample) = instrument.samples().get(usize::from(sample_index)) else {
                return;
            };
            let target = tuned_note_period_parts(
                &rules,
                &state.sample_finetunes,
                sample,
                Some(inst_nz),
                i32::from(note) - 1,
                finetune_override,
                rate_override,
            );
            if let Some(channel) = state.channels.get_mut(channel_idx) {
                channel.sample_instrument = Some(inst_nz);
                channel.sample_index = Some(sample_index);
                if holds_portamento_note(rules.commands) {
                    channel.note = NonZeroU8::new(note);
                }
                channel.target_period = target;
                restart_sample(module, frames, channel);
                start_volume(&rules, channel, instrument_byte, sample);
            }
            return;
        }

        if let Some(channel) = state.channels.get_mut(channel_idx) {
            if holds_portamento_note(rules.commands) {
                channel.note = NonZeroU8::new(note);
            }
            let current_sample = channel.sample(module);
            let fallback_sample = instrument
                .keymap()
                .get(usize::from(note) - 1)
                .copied()
                .and_then(|si| instrument.samples().get(usize::from(si)));
            let target_sample = current_sample.or(fallback_sample);
            let target_inst = if current_sample.is_some() {
                channel.sample_instrument
            } else {
                channel.instrument_number
            };
            if let Some(sample) = target_sample {
                channel.target_period = tuned_note_period_parts(
                    &rules,
                    &state.sample_finetunes,
                    sample,
                    target_inst,
                    i32::from(note) - 1,
                    channel.finetune_override,
                    channel.rate_override,
                );
            }
            if instrument_byte != 0 {
                if swaps_pass_end {
                    load_named_sample(module, channel, inst_nz, revives);
                    channel.quick_ramp = true;
                } else {
                    key_on(channel, current_sample);
                }
            }
        }
        return;
    }

    let sample_index = instrument
        .keymap()
        .get(usize::from(note) - 1)
        .copied()
        .unwrap_or(0);
    let Some(sample) = instrument.samples().get(usize::from(sample_index)) else {
        return;
    };

    let is_finetuned =
        effect == Some(Effect::Extended) && (parameter >> 4) == Extended::Finetune.as_u8();
    let finetune: Option<i16> = if is_finetuned {
        let low = parameter & 0x0f;
        Some(match rules.commands {
            CommandsSet::Extended => i16::from(low) * 16,
            CommandsSet::Draft | CommandsSet::FastTracker => (i16::from(low) - 8) * 16,
        })
    } else if sticky_finetune && instrument_byte != 0 {
        let own = finetune_of(module, inst_nz);
        if let Some(ch) = state.channels.get_mut(channel_idx) {
            ch.finetune_override = own;
        }
        own
    } else if sticky_finetune {
        state
            .channels
            .get(channel_idx)
            .and_then(|ch| ch.finetune_override)
    } else {
        None
    };

    if is_finetuned
        && matches!(rules.commands, CommandsSet::Extended)
        && let Some(slot) = state
            .sample_finetunes
            .get_mut(usize::from(inst_nz.get()) - 1)
    {
        *slot = Some((parameter & 0x0f) * 16);
    }

    let period = tuned_note_period_parts(
        &rules,
        &state.sample_finetunes,
        sample,
        Some(inst_nz),
        i32::from(note) - 1,
        finetune,
        rate_override,
    );
    let clamped_period = clamp_held_period(rules.periods, rules.period_limits, period);

    let Some(channel) = state.channels.get_mut(channel_idx) else {
        return;
    };
    channel.sample_instrument = Some(inst_nz);
    channel.sample_index = Some(sample_index);
    channel.note = NonZeroU8::new(note);
    channel.note_finetune = finetune;
    channel.sliding = false;
    channel.period = clamped_period;
    channel.target_period = clamped_period;
    channel.far_port_step = 0.0;
    channel.retrig_ticks = 0;
    channel.retrig_count = 0;
    channel.next_sample = None;
    restart_sample(module, frames, channel);
    start_volume(&rules, channel, instrument_byte, sample);
    if channel.vibrato_control < WAVE_KEEPS_PHASE {
        channel.vibrato_position = 0;
    }
    if channel.tremolo_control < WAVE_KEEPS_PHASE {
        channel.tremolo_position = 0;
    }
    channel.tremor_position = 0;
    channel.tremor_muted = false;
    if sample.opl().is_some() {
        return;
    }
    match rules.note_offset {
        NoteOffsetRule::Own => {
            let offset_steps: u16 = if effect == Some(Effect::SampleOffset) {
                1
            } else if effect == Some(Effect::SampleOffsetBy1024) {
                4
            } else {
                0
            };
            if offset_steps == 0 && !is_high_offset_row {
                return;
            }
            if offset_steps != 0 && parameter != 0 {
                channel.sample_offset_memory = u16::from(parameter) * offset_steps;
            }
            let offset = if offset_steps != 0 {
                let high = if effect == Some(Effect::SampleOffset) {
                    u64::from(channel.high_sample_offset)
                } else {
                    0
                };
                high + u64::from(channel.sample_offset_memory) * 256
            } else {
                u64::from(channel.high_sample_offset)
            };
            start_at(rules.offset_past_loop, channel, sample, offset);
        }
        NoteOffsetRule::Stacked => {
            if effect != Some(Effect::SampleOffset) {
                let end = offset_end(channel, sample);
                if channel.stacked_offset > 0 && end > 0 {
                    channel.position = u64_to_f64(channel.stacked_offset.min(end - 1));
                }
                return;
            }
            let step = u64::from(offset_step(channel, parameter));
            channel.stacked_offset = channel.stacked_offset.saturating_add(step);
            start_at(
                rules.offset_past_loop,
                channel,
                sample,
                channel.stacked_offset,
            );
            channel.stacked_offset = channel.stacked_offset.saturating_add(step);
        }
    }
}
