use core::num::NonZeroU8;

use crate::convert::{f64_eq, u64_to_f64, usize_to_u64};
use crate::math::fmod;
use crate::model::{
    ChannelFinetune, Module, OffsetPastLoop, PlaybackRules, Sample, SampleLoop, SampleVolumeRule,
    Tuning,
};
use crate::playback::channel::{Channel, Direction};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum PassWalk {
    Within { position: f64 },
    // `frames` is the 1-based step count crossing `end`; `overshoot` is distance past `end`.
    Ends { frames: usize, overshoot: f64 },
}

#[must_use]
pub(super) fn pass_end(sample: &Sample, active_loop: SampleLoop) -> Option<f64> {
    match active_loop {
        SampleLoop::None => Some(u64_to_f64(usize_to_u64(sample.data().len()))),
        SampleLoop::Forward(span) => Some(f64::from(span.end())),
        SampleLoop::PingPong(_) => None,
    }
}

// Steps frame-by-frame like the mixer so mixing and `skip_channels` cross pass end on the exact same frame.
#[must_use]
pub(super) fn walk_to_pass_end(channel: &Channel, end: f64, frames: usize) -> Option<PassWalk> {
    if channel.direction != Direction::Forward {
        return None;
    }
    let step = channel.step;
    let mut position = channel.position;
    for frame in 1..=frames {
        position += step;
        if position >= end {
            return Some(PassWalk::Ends {
                frames: frame,
                overshoot: position - end,
            });
        }
    }
    Some(PassWalk::Within { position })
}

fn forward_loop_of(module: &Module, instrument: NonZeroU8) -> Option<(f64, f64)> {
    match sample_of(module, instrument)?.loop_() {
        SampleLoop::Forward(span) => {
            Some((f64::from(span.start()), f64::from(span.length().get())))
        }
        SampleLoop::None | SampleLoop::PingPong(_) => None,
    }
}

pub(super) fn hand_to_next_sample(module: &Module, channel: &mut Channel, overshoot: f64) {
    let Some(next) = channel.next_sample.take() else {
        return;
    };
    channel.held_loop = None;
    channel.sample_instrument = Some(next);
    channel.sample_index = Some(0);
    channel.direction = Direction::Forward;
    if let Some((start, length)) = forward_loop_of(module, next) {
        let into = if overshoot < length {
            overshoot
        } else {
            fmod(overshoot, length)
        };
        channel.position = start + into;
        channel.loop_exited = false;
        channel.active = true;
    } else {
        channel.active = false;
    }
}

fn sample_of(module: &Module, instrument: NonZeroU8) -> Option<&Sample> {
    module
        .instruments()
        .get(usize::from(instrument.get()) - 1)?
        .samples()
        .first()
}

#[must_use]
pub(super) fn finetune_of(module: &Module, instrument: NonZeroU8) -> Option<i16> {
    match sample_of(module, instrument)?.tuning() {
        Tuning::Relative { finetune, .. } => Some(i16::from(finetune)),
        Tuning::MiddleC { .. } => None,
    }
}

#[must_use]
pub(super) const fn swaps_at_pass_end(rule: SampleVolumeRule) -> bool {
    matches!(
        rule,
        SampleVolumeRule::SwapsAtLoopEnd | SampleVolumeRule::SwapsPlayingAtLoopEnd
    )
}

// Whether `E5x` channel finetune persists across subsequent notes without a sample number.
#[must_use]
pub(super) const fn has_sticky_finetune(rules: &PlaybackRules) -> bool {
    match rules.channel_finetune {
        ChannelFinetune::BySampleVolume => swaps_at_pass_end(rules.sample_volume),
        ChannelFinetune::Sticky => true,
    }
}

// ProTracker / libopenmpt MOD bare sample: loads volume and queues swap for pass end;
// `revive_and_retune` (`SwapsAtLoopEnd`) also retunes immediately and revives silent loops.
pub(super) fn load_named_sample(
    module: &Module,
    channel: &mut Channel,
    named: NonZeroU8,
    revive_and_retune: bool,
) {
    let Some(sample) = sample_of(module, named) else {
        return;
    };
    channel.volume = sample.volume().get();
    if revive_and_retune {
        let finetune = finetune_of(module, named);
        channel.finetune_override = finetune;
        channel.note_finetune = finetune;
    }
    if channel.active {
        let plays_on = channel.sample_instrument == Some(named) && channel.held_loop.is_none();
        channel.next_sample = if plays_on { None } else { Some(named) };
    } else if revive_and_retune && !f64_eq(channel.period, 0.0) {
        start_named_loop(module, channel, named);
    }
}

fn start_named_loop(module: &Module, channel: &mut Channel, instrument: NonZeroU8) {
    let Some((start, _)) = forward_loop_of(module, instrument) else {
        return;
    };
    channel.sample_instrument = Some(instrument);
    channel.sample_index = Some(0);
    channel.held_loop = None;
    channel.next_sample = None;
    channel.position = start;
    channel.direction = Direction::Forward;
    channel.loop_exited = false;
    channel.active = true;
    channel.quick_ramp = true;
}

// ProTracker plays the entire sample on pass 1 before repeating a forward loop starting at frame 0.
#[must_use]
pub(super) fn loops_after_whole_sample(sample: &Sample) -> bool {
    match sample.loop_() {
        SampleLoop::Forward(span) => {
            span.start() == 0 && u64::from(span.end()) < usize_to_u64(sample.data().len())
        }
        SampleLoop::None | SampleLoop::PingPong(_) => false,
    }
}

#[must_use]
fn in_whole_first_pass(channel: &Channel) -> bool {
    channel.held_loop == Some(SampleLoop::None) && channel.next_sample.is_some()
}

#[must_use]
pub(super) fn offset_end(channel: &Channel, sample: &Sample) -> u64 {
    match sample.loop_().span() {
        Some(span) if !in_whole_first_pass(channel) => u64::from(span.end()),
        Some(_) | None => usize_to_u64(sample.data().len()),
    }
}

pub(super) fn start_at(
    offset_past_loop: OffsetPastLoop,
    channel: &mut Channel,
    sample: &Sample,
    offset: u64,
) {
    let data_len = usize_to_u64(sample.data().len());
    if in_whole_first_pass(channel) && offset >= data_len {
        channel.held_loop = None;
        channel.next_sample = None;
    }
    if let Some(span) = sample.loop_().span()
        && offset >= offset_end(channel, sample)
    {
        match offset_past_loop {
            OffsetPastLoop::Plays => {
                if offset >= data_len {
                    channel.active = false;
                } else {
                    channel.position = u64_to_f64(offset);
                }
            }
            OffsetPastLoop::Stops => {
                channel.position = u64_to_f64(offset);
                channel.active = false;
            }
            OffsetPastLoop::Wraps => {
                let start = u64::from(span.start());
                let length = u64::from(span.length().get());
                channel.position = u64_to_f64(start + ((offset - start) % length));
            }
            OffsetPastLoop::RestartsLoop => {
                channel.position = f64::from(span.start());
            }
        }
    } else if offset >= data_len {
        channel.active = false;
    } else {
        channel.position = u64_to_f64(offset);
    }
}
