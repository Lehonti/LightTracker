use crate::convert::{f64_to_i32_wrapping, u32_to_usize, u64_to_f64, usize_to_u64};
use crate::math::fmod;
use crate::model::{GainRamp, LoopKind, Module, Sample, SampleEndDecay, SampleLoop};
use crate::playback::channel::VoiceFilter;
use crate::playback::channel::{Channel, Direction};
use crate::playback::mix_frame::interpolate_sample;
use crate::playback::offset_decay::OffsetDecayState;
use crate::playback::opl::step_opl_frame;
use crate::playback::pass_end::{PassWalk, hand_to_next_sample, pass_end, walk_to_pass_end};
use crate::playback::sample_read::{InterpolationMode, read_sample_cubic, read_sample_none};
use crate::playback::state::EngineState;

#[derive(Debug, Clone, Copy)]
pub(super) struct LoopSpec {
    pub(super) kind: LoopKind,
    data_len: f64,
    start: f64,
    length: f64,
    end: f64,
    pub(super) start_usize: usize,
    pub(super) end_i64: i64,
}

#[inline]
#[must_use]
pub(super) fn active_loop(channel: &Channel, sample: &Sample) -> SampleLoop {
    if channel.loop_exited {
        return SampleLoop::None;
    }
    if let Some(held) = channel.held_loop {
        return held;
    }
    sample.loop_()
}

impl LoopSpec {
    #[inline]
    #[must_use]
    pub(super) fn of(sample: &Sample, active_loop: SampleLoop) -> Self {
        let (ls_u32, ll_u32) = active_loop
            .span()
            .map_or((0, 0), |s| (s.start(), s.length().get()));
        let start = f64::from(ls_u32);
        let length = f64::from(ll_u32);
        Self {
            kind: active_loop.kind(),
            data_len: u64_to_f64(usize_to_u64(sample.data().len())),
            start,
            length,
            end: start + length,
            start_usize: u32_to_usize(ls_u32),
            end_i64: i64::from(ls_u32) + i64::from(ll_u32),
        }
    }
}

// Returns `true` when a non-looping sample ends.
#[inline(always)]
pub(super) fn advance_loop_position(
    spec: &LoopSpec,
    position: &mut f64,
    direction: &mut Direction,
) -> bool {
    match spec.kind {
        LoopKind::None => !(*position >= 0.0 && *position < spec.data_len),
        LoopKind::Forward => {
            if *direction == Direction::Forward && *position >= spec.end {
                let over = *position - spec.end;
                let rem = if over < spec.length {
                    over
                } else {
                    fmod(over, spec.length)
                };
                *position = spec.start + rem;
            } else if *direction == Direction::Backward && *position < spec.start {
                let under = spec.start - *position;
                let rem = if under < spec.length {
                    under
                } else {
                    fmod(under, spec.length)
                };
                let wrapped = spec.end - rem;
                *position = if wrapped >= spec.end {
                    spec.start
                } else {
                    wrapped
                };
            }
            false
        }
        LoopKind::PingPong => {
            if *direction == Direction::Forward {
                if *position >= spec.end {
                    let over = *position - spec.end;
                    let rem = if over < spec.length {
                        over
                    } else {
                        fmod(over, spec.length)
                    };
                    *position = spec.end - 1.0 - rem;
                    *direction = Direction::Backward;
                }
            } else if *position < spec.start {
                let under = spec.start - *position;
                let rem = if under < spec.length {
                    under
                } else {
                    fmod(under, spec.length)
                };
                *position = spec.start + rem;
                *direction = Direction::Forward;
            }
            false
        }
    }
}

/// Advances every channel in `state` across `frames` unheard output frames.
pub fn skip_channels(state: &mut EngineState, frames: u32) {
    let frames_usize = u32_to_usize(frames);
    let decay_on = matches!(state.rules.sample_end_decay, SampleEndDecay::OffsetDecay);
    if decay_on {
        state.offset_decay.skip(frames);
    }
    let EngineState {
        ref module,
        ref opl_tables,
        sample_rate,
        rules,
        ref mut offset_decay,
        ref mut channels,
        #[cfg(any(test, feature = "test-api"))]
        ref mut skip_way_counts,
        interpolation,
        ..
    } = *state;
    for channel in channels.iter_mut() {
        if let Some(sample) = channel.sample(module).filter(|_| channel.active) {
            let filtered = channel.filter.on;
            if filtered {
                skip_filtered(
                    channel,
                    sample,
                    frames,
                    rules.gain_ramp,
                    interpolation,
                    decay_on.then_some(&mut *offset_decay),
                );
            } else if sample.opl().is_some() {
                #[cfg(any(test, feature = "test-api"))]
                {
                    skip_way_counts.opl = skip_way_counts.opl.saturating_add(1);
                }
                let (freq, vol, step) = (channel.opl_freq_hz, channel.opl_volume, channel.step);
                let mut pos = channel.position;
                for _ in 0..frames_usize {
                    let _ = step_opl_frame(&mut channel.opl, opl_tables, freq, vol, sample_rate);
                    pos += step;
                    if !channel.opl.active {
                        channel.active = false;
                        break;
                    }
                }
                channel.position = pos;
            } else if channel.next_sample.is_some() {
                skip_across_pass_end(module, channel, frames);
            } else if let SampleLoop::PingPong(span) = active_loop(channel, sample)
                && {
                    let ls = f64::from(span.start());
                    let ll = f64::from(span.length().get());
                    channel.step > ll - 1.0
                        || (channel.direction == Direction::Backward
                            && (channel.position < ls || channel.position >= ls + ll))
                }
            {
                #[cfg(any(test, feature = "test-api"))]
                {
                    skip_way_counts.mixer_ping_pong =
                        skip_way_counts.mixer_ping_pong.saturating_add(1);
                }
                let spec = LoopSpec::of(sample, active_loop(channel, sample));
                let step = channel.step;
                let mut pos = channel.position;
                let mut dir = channel.direction;
                for _ in 0..frames_usize {
                    pos += step * dir.as_f64();
                    if advance_loop_position(&spec, &mut pos, &mut dir) {
                        channel.active = false;
                        break;
                    }
                }
                channel.position = pos;
                channel.direction = dir;
            } else if decay_on && matches!(active_loop(channel, sample), SampleLoop::None) && {
                let end_pos = channel.position
                    + channel.step * f64::from(frames) * channel.direction.as_f64();
                let len = u64_to_f64(usize_to_u64(sample.data().len()));
                !(end_pos >= 0.0 && end_pos < len)
            } {
                skip_ending_pcm(
                    offset_decay,
                    channel,
                    sample,
                    frames,
                    rules.gain_ramp,
                    interpolation,
                );
            } else {
                #[cfg(any(test, feature = "test-api"))]
                {
                    skip_way_counts.closed_form = skip_way_counts.closed_form.saturating_add(1);
                }
                skip_frames(channel, sample, frames);
            }
        }
        channel.gain_left = channel.gain_target_left;
        channel.gain_right = channel.gain_target_right;
        channel.ramp_frames = 0;
    }
}

fn skip_across_pass_end(module: &Module, channel: &mut Channel, frames: u32) {
    let mut left = u32_to_usize(frames);
    while left > 0 && channel.active {
        let Some(sample) = channel.sample(module) else {
            return;
        };
        let walk = if channel.next_sample.is_some() {
            pass_end(sample, active_loop(channel, sample))
                .and_then(|end| walk_to_pass_end(channel, end, left))
        } else {
            None
        };
        match walk {
            Some(PassWalk::Ends { frames, overshoot }) => {
                left -= frames;
                hand_to_next_sample(module, channel, overshoot);
            }
            Some(PassWalk::Within { position }) => {
                channel.position = position;
                return;
            }
            None => {
                skip_frames(channel, sample, u32::try_from(left).unwrap_or(u32::MAX));
                return;
            }
        }
    }
}

/// Moves `channel`'s position across `frames` output frames in closed form.
#[inline]
pub fn skip_frames(channel: &mut Channel, sample: &Sample, frames: u32) {
    let distance = channel.step * f64::from(frames);
    match active_loop(channel, sample) {
        SampleLoop::None => {
            channel.position += distance * channel.direction.as_f64();
            let len = u64_to_f64(usize_to_u64(sample.data().len()));
            if !(channel.position >= 0.0 && channel.position < len) {
                channel.active = false;
            }
        }
        SampleLoop::Forward(span) => {
            let (ls, ll) = (f64::from(span.start()), f64::from(span.length().get()));
            let le = ls + ll;
            let pos = channel.position + distance * channel.direction.as_f64();
            if channel.direction == Direction::Forward && pos >= le {
                channel.position = ls + fmod(pos - le, ll);
            } else if channel.direction == Direction::Backward && pos < ls {
                let wrapped = le - fmod(ls - pos, ll);
                channel.position = if wrapped >= le { ls } else { wrapped };
            } else {
                channel.position = pos;
            }
        }
        SampleLoop::PingPong(span) => {
            let (ls, ll) = (f64::from(span.start()), f64::from(span.length().get()));
            let le = ls + ll;
            if channel.direction == Direction::Forward && channel.position + distance < le {
                channel.position += distance;
                return;
            }
            if channel.direction == Direction::Backward
                && channel.position >= ls
                && channel.position - distance >= ls
            {
                channel.position -= distance;
                return;
            }
            let phase = match channel.direction {
                Direction::Forward => channel.position - ls,
                Direction::Backward => ll + (le - 1.0 - channel.position),
            };
            let cycle = fmod(phase + distance, 2.0 * ll - 1.0);
            if cycle < ll {
                channel.position = ls + cycle;
                channel.direction = Direction::Forward;
            } else {
                channel.position = le - 1.0 - (cycle - ll);
                channel.direction = Direction::Backward;
            }
        }
    }
}

fn linear_at(data: &[f32], spec: &LoopSpec, position: f64, direction: Direction) -> f64 {
    let whole = f64_to_i32_wrapping(position);
    let whole_next = i64::from(whole) + 1;
    let fraction = position - f64::from(whole);
    let wraps = spec.kind == LoopKind::Forward
        && match direction {
            Direction::Forward => whole_next >= spec.end_i64,
            Direction::Backward => i64::from(whole) == spec.end_i64 - 1,
        };
    interpolate_sample(data, whole, whole_next, fraction, wraps, spec.start_usize)
}

pub(super) struct FilteredVoice<'a> {
    data: &'a [f32],
    right_data: Option<&'a [f32]>,
    spec: LoopSpec,
    active_loop: SampleLoop,
    mode: InterpolationMode,
    step: f64,
    position: f64,
    direction: Direction,
    filter: VoiceFilter,
}

impl<'a> FilteredVoice<'a> {
    pub(super) fn of(channel: &Channel, sample: &'a Sample, mode: InterpolationMode) -> Self {
        let active_loop = active_loop(channel, sample);
        Self {
            data: sample.data(),
            right_data: sample.right_data(),
            spec: LoopSpec::of(sample, active_loop),
            active_loop,
            mode,
            step: channel.step,
            position: channel.position,
            direction: channel.direction,
            filter: channel.filter,
        }
    }

    fn read(&self, data: &[f32]) -> f64 {
        match self.mode {
            InterpolationMode::Linear => linear_at(data, &self.spec, self.position, self.direction),
            InterpolationMode::Cubic => {
                read_sample_cubic(data, self.active_loop, self.direction, self.position)
            }
            InterpolationMode::None => {
                read_sample_none(data, self.active_loop, self.direction, self.position)
            }
        }
    }

    // Returns `(filtered_left, filtered_right, ended)`.
    pub(super) fn frame(&mut self) -> (f64, f64, bool) {
        let left = self.read(self.data);
        let right = self.right_data.map(|right| self.read(right));
        let (lv, rv) = self.filter.run(left, right);
        self.position += self.step * self.direction.as_f64();
        let ended = advance_loop_position(&self.spec, &mut self.position, &mut self.direction);
        (lv, rv, ended)
    }

    pub(super) fn store(&self, channel: &mut Channel) {
        channel.filter = self.filter;
        channel.position = self.position;
        channel.direction = self.direction;
    }
}

fn skip_filtered(
    channel: &mut Channel,
    sample: &Sample,
    frames: u32,
    ramp: GainRamp,
    mode: InterpolationMode,
    offset_decay: Option<&mut OffsetDecayState>,
) {
    let mut voice = FilteredVoice::of(channel, sample, mode);
    let steps_every_frame = ramp == GainRamp::WholeTick;
    let (mut gl, mut gr, mut rf) = (channel.gain_left, channel.gain_right, channel.ramp_frames);
    let (gsl, gsr) = (channel.gain_step_left, channel.gain_step_right);
    for frame in 0..frames {
        let (lv, rv, ended) = voice.frame();
        if steps_every_frame || rf > 0 {
            gl += gsl;
            gr += gsr;
            rf = rf.wrapping_sub(1);
        }
        if ended {
            channel.active = false;
            if let Some(od) = offset_decay {
                od.add_skipped_end(lv * gl, rv * gr, frames.saturating_sub(frame + 1));
            }
            break;
        }
    }
    voice.store(channel);
}

fn skip_ending_pcm(
    decay: &mut OffsetDecayState,
    channel: &mut Channel,
    sample: &Sample,
    frames: u32,
    ramp: GainRamp,
    mode: InterpolationMode,
) {
    let data = sample.data();
    let right_data = sample.right_data();
    let spec = LoopSpec::of(sample, SampleLoop::None);
    let steps_every_frame = ramp == GainRamp::WholeTick;
    let (step, mut pos, mut dir) = (channel.step, channel.position, channel.direction);
    let (mut gl, mut gr, mut rf) = (channel.gain_left, channel.gain_right, channel.ramp_frames);
    let (gsl, gsr) = (channel.gain_step_left, channel.gain_step_right);
    for frame in 0..frames {
        let (lv, rv) = match mode {
            InterpolationMode::Linear => {
                let whole = f64_to_i32_wrapping(pos);
                let next = i64::from(whole) + 1;
                let frac = pos - f64::from(whole);
                let l = interpolate_sample(data, whole, next, frac, false, 0);
                let r =
                    right_data.map_or(l, |rd| interpolate_sample(rd, whole, next, frac, false, 0));
                (l, r)
            }
            InterpolationMode::Cubic => {
                let l = read_sample_cubic(data, SampleLoop::None, dir, pos);
                let r =
                    right_data.map_or(l, |rd| read_sample_cubic(rd, SampleLoop::None, dir, pos));
                (l, r)
            }
            InterpolationMode::None => {
                let l = read_sample_none(data, SampleLoop::None, dir, pos);
                let r = right_data.map_or(l, |rd| read_sample_none(rd, SampleLoop::None, dir, pos));
                (l, r)
            }
        };
        if steps_every_frame || rf > 0 {
            gl += gsl;
            gr += gsr;
            rf = rf.wrapping_sub(1);
        }
        let (ld, rd) = (lv * gl, rv * gr);
        pos += step * dir.as_f64();
        if advance_loop_position(&spec, &mut pos, &mut dir) {
            channel.active = false;
            channel.position = pos;
            channel.direction = dir;
            decay.add_skipped_end(ld, rd, frames.saturating_sub(frame + 1));
            return;
        }
    }
    channel.position = pos;
    channel.direction = dir;
}
