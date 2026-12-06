use crate::convert::f64_eq;
use crate::math::{max_nan, min_nan};
use crate::model::{FrequencyModel, GainRamp, PlaybackRules};
use crate::playback::channel::Channel;
use crate::playback::note::cut;
use crate::playback::periods::{
    clamp_held_period, slid_period, slide_below_one_cuts, slide_cuts, slide_step,
};
use crate::tables::COMPOSER_669_SLIDE_HERTZ;

// ST3 `Txx` threshold: >= 32 sets BPM on tick 0, < 32 slides BPM (clamped to 32..=255).
pub(super) const LEAST_TEMPO: u8 = 32;
const MOST_TEMPO: f64 = 255.0;

#[must_use]
pub(super) const fn recalled(parameter: u8, memory: u8) -> u8 {
    if parameter != 0 { parameter } else { memory }
}

#[must_use]
pub(super) const fn recalled_u16(parameter: u16, memory: u16) -> u16 {
    if parameter != 0 { parameter } else { memory }
}

pub(super) fn frequency_channel_slide(rules: &PlaybackRules, channel: &mut Channel, hertz: f64) {
    if f64_eq(channel.period, 0.0) {
        return;
    }
    channel.period = clamp_held_period(rules.periods, rules.period_limits, channel.period + hertz);
}

// Composer 669 `Cx` tone portamento.
pub(super) fn frequency_porta(channel: &mut Channel, parameter: u8) {
    let step = (f64::from(parameter) * f64::from(COMPOSER_669_SLIDE_HERTZ)) / 2.0;
    if f64_eq(channel.period, 0.0) || f64_eq(step, 0.0) {
        return;
    }
    if channel.period < channel.target_period {
        channel.period = min_nan(channel.target_period, channel.period + step);
    } else if channel.period > channel.target_period {
        channel.period = max_nan(channel.target_period, channel.period - step);
    }
}

#[must_use]
pub(super) fn slid(value: f64, slide: u16, max: f64) -> f64 {
    let up = slide >> 4;
    if up != 0 {
        min_nan(max, value + f64::from(up))
    } else {
        max_nan(0.0, value - f64::from(slide & 0x0f))
    }
}

pub(super) fn slide_channel_volume(gain_ramp: GainRamp, channel: &mut Channel, volume: f64) {
    channel.volume = volume;
    match gain_ramp {
        GainRamp::QuickSlides => channel.quick_ramp = true,
        GainRamp::WholeTick | GainRamp::ByChange => {}
    }
}

// ST3 `T0x` (down) / `T1x` (up) tempo slide.
#[must_use]
pub(super) fn slid_tempo(tempo: f64, parameter: u8) -> f64 {
    let by = f64::from(parameter & 0x0f);
    if (parameter >> 4) == 1 {
        min_nan(MOST_TEMPO, tempo + by)
    } else {
        max_nan(f64::from(LEAST_TEMPO), tempo - by)
    }
}

pub(super) fn slide_channel_with_fine(rules: &PlaybackRules, channel: &mut Channel, delta: f64) {
    if f64_eq(delta, 0.0) || f64_eq(channel.period, 0.0) {
        return;
    }
    let period = slid_period(rules.periods, channel.period, delta);
    if slide_cuts(rules.periods, period) && slide_below_one_cuts(rules.period_limits) {
        channel.period = 1.0;
        cut(channel);
        return;
    }
    channel.period = clamp_held_period(rules.periods, rules.period_limits, period);
}

pub(super) fn slide_channel_to_target(periods: FrequencyModel, channel: &mut Channel) {
    channel.sliding = true;
    let speed = slide_step(periods, f64::from(u16::from(channel.tone_porta_memory) * 4));
    if channel.period > channel.target_period {
        channel.period = max_nan(channel.target_period, channel.period - speed);
    } else if channel.period < channel.target_period {
        channel.period = min_nan(channel.target_period, channel.period + speed);
    }
}
