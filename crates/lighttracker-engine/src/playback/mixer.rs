use crate::convert::{f64_to_f32, f64_to_i32_wrapping, u32_to_usize, u64_to_f64, usize_to_u64};
use crate::math::fmod;
use crate::model::{GainRamp, LoopKind, Module, Sample, SampleEndDecay};
use crate::playback::channel::{Channel, Direction};
use crate::playback::filter::mix_filtered;
use crate::playback::invert_loop::InvertedLoops;
use crate::playback::mix_frame::{MixTarget, interpolate_sample, run_target_loop};
use crate::playback::offset_decay::OffsetDecayState;
use crate::playback::opl::step_opl_frame;
use crate::playback::opl_tables::OplTables;
use crate::playback::pass_end::{PassWalk, hand_to_next_sample, pass_end, walk_to_pass_end};
use crate::playback::sample_read::{InterpolationMode, read_sample_cubic, read_sample_none};
use crate::playback::skip::{LoopSpec, active_loop, advance_loop_position};
use crate::playback::state::EngineState;

/// Mixes `frames` stereo frames from `start` and runs output finishing (MOD filter, gain, separation, soft clip).
pub fn mix(
    state: &mut EngineState,
    left: &mut [f32],
    right: &mut [f32],
    start: usize,
    frames: usize,
) {
    let mut target = MixTarget::Stereo { left, right };
    mix_into(state, &mut target, start, frames);
}

/// Mono equivalent of `mix(state, out, out, start, frames)`.
pub fn mix_mono(state: &mut EngineState, mono: &mut [f32], start: usize, frames: usize) {
    let mut target = MixTarget::Mono(mono);
    mix_into(state, &mut target, start, frames);
}

fn mix_into(state: &mut EngineState, target: &mut MixTarget<'_>, start: usize, frames: usize) {
    let decay_on = matches!(state.rules.sample_end_decay, SampleEndDecay::OffsetDecay);
    target.zero_range(start, frames);
    if decay_on {
        state.offset_decay.fill(frames, |offset, l, r| {
            if let Some(at) = start.checked_add(offset) {
                target.add_frame(at, l, r);
            }
        });
    }
    {
        let EngineState {
            ref module,
            ref opl_tables,
            ref inverted,
            sample_rate,
            rules,
            interpolation,
            ref mut offset_decay,
            ref mut channels,
            ..
        } = *state;
        for channel in channels.iter_mut() {
            let Some(sample) = channel.sample(module).filter(|_| channel.active) else {
                channel.gain_left = channel.gain_target_left;
                channel.gain_right = channel.gain_target_right;
                channel.ramp_frames = 0;
                continue;
            };
            let flipped = channel.surround && matches!(target, MixTarget::Mono(_));
            if flipped {
                channel.invert_right();
            }
            let od = decay_on.then_some(&mut *offset_decay);
            let filtered = channel.filter.on;
            if filtered {
                mix_filtered(
                    channel,
                    sample,
                    target,
                    start,
                    frames,
                    rules.gain_ramp,
                    interpolation,
                    od,
                );
            } else if sample.opl().is_some() {
                mix_opl_channel(
                    channel,
                    opl_tables,
                    target,
                    start,
                    frames,
                    rules.gain_ramp,
                    sample_rate,
                );
            } else {
                let pcm = PcmMix {
                    ramp: rules.gain_ramp,
                    interpolation,
                    inverted: inverted.as_deref(),
                };
                if channel.next_sample.is_some() {
                    mix_across_pass_end(channel, module, target, start, frames, pcm, od);
                } else {
                    pcm.mix(channel, sample, target, start, frames, od);
                }
            }
            if flipped {
                channel.invert_right();
            }
        }
    }
    target.finish(state, start, frames);
}

#[derive(Clone, Copy)]
struct PcmMix<'a> {
    ramp: GainRamp,
    interpolation: InterpolationMode,
    inverted: Option<&'a InvertedLoops>,
}

impl PcmMix<'_> {
    fn mix(
        self,
        channel: &mut Channel,
        sample: &Sample,
        target: &mut MixTarget<'_>,
        start: usize,
        frames: usize,
        offset_decay: Option<&mut OffsetDecayState>,
    ) {
        let data = self
            .inverted
            .and_then(|inverted| {
                inverted.frames_of(channel.sample_instrument, channel.sample_index)
            })
            .unwrap_or_else(|| sample.data());
        match self.interpolation {
            InterpolationMode::Linear => {
                mix_channel_linear(
                    channel,
                    sample,
                    data,
                    target,
                    start,
                    frames,
                    self.ramp,
                    offset_decay,
                );
            }
            InterpolationMode::None | InterpolationMode::Cubic => {
                mix_channel_sampled(
                    channel,
                    sample,
                    data,
                    target,
                    start,
                    frames,
                    self.ramp,
                    self.interpolation,
                    offset_decay,
                );
            }
        }
    }
}

// ProTracker deferred sample swap: split mixing at the pass boundary before switching to `next_sample`.
fn mix_across_pass_end(
    channel: &mut Channel,
    module: &Module,
    target: &mut MixTarget<'_>,
    start: usize,
    frames: usize,
    pcm: PcmMix<'_>,
    mut offset_decay: Option<&mut OffsetDecayState>,
) {
    let (mut at, mut left) = (start, frames);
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
        if let Some(PassWalk::Ends { frames, overshoot }) = walk {
            pcm.mix(
                channel,
                sample,
                target,
                at,
                frames,
                offset_decay.as_deref_mut(),
            );
            hand_to_next_sample(module, channel, overshoot);
            at += frames;
            left -= frames;
        } else {
            pcm.mix(channel, sample, target, at, left, offset_decay);
            return;
        }
    }
}

fn mix_opl_channel(
    channel: &mut Channel,
    opl_tables: &OplTables,
    target: &mut MixTarget<'_>,
    start: usize,
    frames: usize,
    ramp: GainRamp,
    sample_rate: f64,
) {
    let steps_every_frame = ramp == GainRamp::WholeTick;
    let (freq_hz, volume, step) = (channel.opl_freq_hz, channel.opl_volume, channel.step);
    let (gsl, gsr) = (channel.gain_step_left, channel.gain_step_right);
    let (tl, tr) = (channel.gain_target_left, channel.gain_target_right);
    let (mut position, mut gl, mut gr) = (channel.position, channel.gain_left, channel.gain_right);
    let (mut ramp_frames, mut active) = (channel.ramp_frames, channel.active);

    run_target_loop(target, start, frames, || {
        let value = step_opl_frame(&mut channel.opl, opl_tables, freq_hz, volume, sample_rate);
        if steps_every_frame || ramp_frames > 0 {
            gl += gsl;
            gr += gsr;
            ramp_frames = ramp_frames.wrapping_sub(1);
        }
        let (ld, rd) = (value * gl, value * gr);
        position += step;
        if !channel.opl.active {
            (active, gl, gr, ramp_frames) = (false, tl, tr, 0);
            return (ld, rd, true);
        }
        (ld, rd, false)
    });

    channel.active = active;
    channel.position = position;
    channel.gain_left = gl;
    channel.gain_right = gr;
    channel.ramp_frames = ramp_frames;
}

#[expect(
    clippy::as_conversions,
    reason = "caller proves finite pos in [0.0, i32::MAX] where f64 as u32 equals wrapping i32 truncation"
)]
#[inline]
fn lerp_interior(data: &[f32], pos: f64) -> f64 {
    let whole = pos as u32;
    let frac = pos - f64::from(whole);
    if let Some(&[cur, nxt]) = data
        .get(u32_to_usize(whole)..)
        .and_then(<[f32]>::first_chunk::<2>)
    {
        let c = f64::from(cur);
        c + (f64::from(nxt) - c) * frac
    } else {
        0.0
    }
}

fn mix_channel_interior_stereo(
    channel: &mut Channel,
    data: &[f32],
    sub_l: &mut [f32],
    sub_r: &mut [f32],
    signed_step: f64,
    steps_every_frame: bool,
) {
    let mut pos = channel.position;
    let (mut gl, mut gr, mut rf) = (channel.gain_left, channel.gain_right, channel.ramp_frames);
    let ramp_count = if steps_every_frame {
        sub_l.len()
    } else {
        usize::try_from(rf).unwrap_or(0).min(sub_l.len())
    };
    if let (Some((rl, cl)), Some((rr, cr))) = (
        sub_l.split_at_mut_checked(ramp_count),
        sub_r.split_at_mut_checked(ramp_count),
    ) {
        if !rl.is_empty() {
            let (gsl, gsr) = (channel.gain_step_left, channel.gain_step_right);
            for (slot_l, slot_r) in rl.iter_mut().zip(rr.iter_mut()) {
                let sample_val = lerp_interior(data, pos);
                gl += gsl;
                gr += gsr;
                rf = rf.wrapping_sub(1);
                *slot_l = f64_to_f32(f64::from(*slot_l) + sample_val * gl);
                *slot_r = f64_to_f32(f64::from(*slot_r) + sample_val * gr);
                pos += signed_step;
            }
        }
        for (slot_l, slot_r) in cl.iter_mut().zip(cr.iter_mut()) {
            let sample_val = lerp_interior(data, pos);
            *slot_l = f64_to_f32(f64::from(*slot_l) + sample_val * gl);
            *slot_r = f64_to_f32(f64::from(*slot_r) + sample_val * gr);
            pos += signed_step;
        }
    }
    channel.position = pos;
    channel.gain_left = gl;
    channel.gain_right = gr;
    channel.ramp_frames = rf;
}

#[derive(Clone, Copy)]
struct ForwardLoopGeom {
    step: f64,
    end_usize: usize,
    start: f64,
    length: f64,
    end: f64,
    start_val: f64,
}

#[expect(
    clippy::as_conversions,
    reason = "caller proves finite pos in [0.0, i32::MAX] where f64 as u32 equals wrapping i32 truncation"
)]
#[inline(always)]
fn lerp_forward_loop(data: &[f32], pos: &mut f64, g: ForwardLoopGeom) -> f64 {
    let cur_pos = *pos;
    let whole = cur_pos as u32;
    let idx = u32_to_usize(whole);
    let cur = data.get(idx).copied().map_or(0.0, f64::from);
    let nxt = if idx + 1 >= g.end_usize {
        g.start_val
    } else {
        data.get(idx + 1).copied().map_or(cur, f64::from)
    };
    let val = cur + (nxt - cur) * (cur_pos - f64::from(whole));
    let next_pos = cur_pos + g.step;
    *pos = if next_pos >= g.end {
        let over = next_pos - g.end;
        let rem = if over < g.length {
            over
        } else {
            fmod(over, g.length)
        };
        g.start + rem
    } else {
        next_pos
    };
    val
}

fn mix_channel_forward_loop_stereo(
    channel: &mut Channel,
    data: &[f32],
    sub_l: &mut [f32],
    sub_r: &mut [f32],
    geom: ForwardLoopGeom,
    steps_every_frame: bool,
) {
    let mut pos = channel.position;
    let (mut gl, mut gr, mut rf) = (channel.gain_left, channel.gain_right, channel.ramp_frames);
    let ramp_count = if steps_every_frame {
        sub_l.len()
    } else {
        usize::try_from(rf).unwrap_or(0).min(sub_l.len())
    };
    if let (Some((rl, cl)), Some((rr, cr))) = (
        sub_l.split_at_mut_checked(ramp_count),
        sub_r.split_at_mut_checked(ramp_count),
    ) {
        if !rl.is_empty() {
            let (gsl, gsr) = (channel.gain_step_left, channel.gain_step_right);
            for (slot_l, slot_r) in rl.iter_mut().zip(rr.iter_mut()) {
                let sample_val = lerp_forward_loop(data, &mut pos, geom);
                gl += gsl;
                gr += gsr;
                rf = rf.wrapping_sub(1);
                *slot_l = f64_to_f32(f64::from(*slot_l) + sample_val * gl);
                *slot_r = f64_to_f32(f64::from(*slot_r) + sample_val * gr);
            }
        }
        for (slot_l, slot_r) in cl.iter_mut().zip(cr.iter_mut()) {
            let sample_val = lerp_forward_loop(data, &mut pos, geom);
            *slot_l = f64_to_f32(f64::from(*slot_l) + sample_val * gl);
            *slot_r = f64_to_f32(f64::from(*slot_r) + sample_val * gr);
        }
    }
    channel.position = pos;
    channel.gain_left = gl;
    channel.gain_right = gr;
    channel.ramp_frames = rf;
}

#[expect(
    clippy::too_many_arguments,
    reason = "voice, sample and data slice, target span, ramp, and optional click-removal decay state"
)]
fn mix_channel_linear(
    channel: &mut Channel,
    sample: &Sample,
    data: &[f32],
    target: &mut MixTarget<'_>,
    start: usize,
    frames: usize,
    ramp: GainRamp,
    offset_decay: Option<&mut OffsetDecayState>,
) {
    let steps_every_frame = ramp == GainRamp::WholeTick;
    let right_data = sample.right_data();
    let active_loop = active_loop(channel, sample);
    let loop_kind = active_loop.kind();
    let (ls_u32, ll_u32) = active_loop
        .span()
        .map_or((0, 0), |s| (s.start(), s.length().get()));
    let loop_start = f64::from(ls_u32);
    let (step, mut position, mut direction) = (channel.step, channel.position, channel.direction);

    if right_data.is_none()
        && frames <= 65_536
        && step.is_finite()
        && step >= 0.0
        && position.is_finite()
        && position >= 0.0
        && let MixTarget::Stereo { left, right } = target
        && let Some(end) = start.checked_add(frames)
        && let (Some(sub_l), Some(sub_r)) = (left.get_mut(start..end), right.get_mut(start..end))
    {
        let loop_end_usize = u32_to_usize(ls_u32).saturating_add(u32_to_usize(ll_u32));
        let safe_limit = match loop_kind {
            LoopKind::None => data.len(),
            LoopKind::Forward | LoopKind::PingPong => data.len().min(loop_end_usize),
        };
        let max_i32_usize = u32_to_usize(i32::MAX.cast_unsigned());
        if safe_limit >= 2 && safe_limit <= max_i32_usize {
            let safe_upper = u64_to_f64(usize_to_u64(safe_limit - 1));
            let dist = step * u64_to_f64(usize_to_u64(frames));
            let min_b = if loop_kind == LoopKind::None {
                0.0
            } else {
                loop_start
            };
            let stays_interior = match direction {
                Direction::Forward => position + dist + 1.0 < safe_upper,
                Direction::Backward => position < safe_upper && position - dist - 1.0 >= min_b,
            };
            if stays_interior {
                let sstep = step * direction.as_f64();
                mix_channel_interior_stereo(channel, data, sub_l, sub_r, sstep, steps_every_frame);
                return;
            }
        }
        if loop_kind == LoopKind::Forward
            && direction == Direction::Forward
            && ll_u32 > 0
            && step < 1_000_000_000.0
            && loop_end_usize <= data.len()
            && loop_end_usize < max_i32_usize
            && position < loop_start + f64::from(ll_u32)
        {
            let loop_length = f64::from(ll_u32);
            let start_val = data
                .get(u32_to_usize(ls_u32))
                .copied()
                .map_or(0.0, f64::from);
            let geom = ForwardLoopGeom {
                step,
                end_usize: loop_end_usize,
                start: loop_start,
                length: loop_length,
                end: loop_start + loop_length,
                start_val,
            };
            mix_channel_forward_loop_stereo(channel, data, sub_l, sub_r, geom, steps_every_frame);
            return;
        }
    }

    let spec = LoopSpec::of(sample, active_loop);
    let (gsl, gsr) = (channel.gain_step_left, channel.gain_step_right);
    let (tl, tr) = (channel.gain_target_left, channel.gain_target_right);
    let (mut gl, mut gr) = (channel.gain_left, channel.gain_right);
    let (mut rf, mut active) = (channel.ramp_frames, channel.active);

    let ended = run_target_loop(target, start, frames, || {
        let whole = f64_to_i32_wrapping(position);
        let whole_next = i64::from(whole) + 1;
        let frac = position - f64::from(whole);
        let wraps = spec.kind == LoopKind::Forward
            && match direction {
                Direction::Forward => whole_next >= spec.end_i64,
                Direction::Backward => i64::from(whole) == spec.end_i64 - 1,
            };
        let lv = interpolate_sample(data, whole, whole_next, frac, wraps, spec.start_usize);
        let rv = right_data.map_or(lv, |rd| {
            interpolate_sample(rd, whole, whole_next, frac, wraps, spec.start_usize)
        });
        if steps_every_frame || rf > 0 {
            gl += gsl;
            gr += gsr;
            rf = rf.wrapping_sub(1);
        }
        let (ld, rd) = (lv * gl, rv * gr);
        position += step * direction.as_f64();
        if advance_loop_position(&spec, &mut position, &mut direction) {
            (active, gl, gr, rf) = (false, tl, tr, 0);
            return (ld, rd, true);
        }
        (ld, rd, false)
    });
    if let (Some(od), Some((ef, ld, rd))) = (offset_decay, ended) {
        od.end_voice(frames, ef, (ld, rd), |offset, l, r| {
            if let Some(at) = start.checked_add(offset) {
                target.add_frame(at, l, r);
            }
        });
    }

    channel.active = active;
    channel.position = position;
    channel.direction = direction;
    channel.gain_left = gl;
    channel.gain_right = gr;
    channel.ramp_frames = rf;
}

#[cold]
#[inline(never)]
#[expect(
    clippy::too_many_arguments,
    reason = "the voice, its sample and the frames it reads, the target span, the ramp and the interpolation are each the call's own"
)]
fn mix_channel_sampled(
    channel: &mut Channel,
    sample: &Sample,
    data: &[f32],
    target: &mut MixTarget<'_>,
    start: usize,
    frames: usize,
    ramp: GainRamp,
    mode: InterpolationMode,
    offset_decay: Option<&mut OffsetDecayState>,
) {
    let steps_every_frame = ramp == GainRamp::WholeTick;
    let right_data = sample.right_data();
    let active_loop = active_loop(channel, sample);
    let spec = LoopSpec::of(sample, active_loop);
    let (step, mut position, mut direction) = (channel.step, channel.position, channel.direction);
    let (gsl, gsr) = (channel.gain_step_left, channel.gain_step_right);
    let (tl, tr) = (channel.gain_target_left, channel.gain_target_right);
    let (mut gl, mut gr) = (channel.gain_left, channel.gain_right);
    let (mut rf, mut active) = (channel.ramp_frames, channel.active);
    let is_cubic = mode == InterpolationMode::Cubic;

    let ended = run_target_loop(target, start, frames, || {
        let (lv, rv) = if is_cubic {
            let l = read_sample_cubic(data, active_loop, direction, position);
            let r = right_data.map_or(l, |rd| {
                read_sample_cubic(rd, active_loop, direction, position)
            });
            (l, r)
        } else {
            let l = read_sample_none(data, active_loop, direction, position);
            let r = right_data.map_or(l, |rd| {
                read_sample_none(rd, active_loop, direction, position)
            });
            (l, r)
        };
        if steps_every_frame || rf > 0 {
            gl += gsl;
            gr += gsr;
            rf = rf.wrapping_sub(1);
        }
        let (ld, rd) = (lv * gl, rv * gr);
        position += step * direction.as_f64();
        if advance_loop_position(&spec, &mut position, &mut direction) {
            (active, gl, gr, rf) = (false, tl, tr, 0);
            return (ld, rd, true);
        }
        (ld, rd, false)
    });
    if let (Some(od), Some((ef, ld, rd))) = (offset_decay, ended) {
        od.end_voice(frames, ef, (ld, rd), |offset, l, r| {
            if let Some(at) = start.checked_add(offset) {
                target.add_frame(at, l, r);
            }
        });
    }

    channel.active = active;
    channel.position = position;
    channel.direction = direction;
    channel.gain_left = gl;
    channel.gain_right = gr;
    channel.ramp_frames = rf;
}
