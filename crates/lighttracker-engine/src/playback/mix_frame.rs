use crate::convert::f64_to_f32;
use crate::playback::state::EngineState;
use crate::playback::stereo::{
    FinishParams, finish_frames_mono_with_gain, finish_frames_with_gain,
};

pub(super) enum MixTarget<'a> {
    Stereo {
        left: &'a mut [f32],
        right: &'a mut [f32],
    },
    Mono(&'a mut [f32]),
}

impl MixTarget<'_> {
    pub(super) fn zero_range(&mut self, start: usize, frames: usize) {
        let zero = |buf: &mut [f32]| {
            if let Some(sub) = buf.get_mut(start..start.saturating_add(frames).min(buf.len())) {
                sub.fill(0.0);
            }
        };
        match self {
            Self::Stereo { left, right } => {
                zero(left);
                zero(right);
            }
            Self::Mono(mono) => zero(mono),
        }
    }

    pub(super) fn add_frame(&mut self, at: usize, left_delta: f64, right_delta: f64) {
        match self {
            Self::Stereo { left, right } => {
                if let Some(slot) = left.get_mut(at) {
                    *slot = f64_to_f32(f64::from(*slot) + left_delta);
                }
                if let Some(slot) = right.get_mut(at) {
                    *slot = f64_to_f32(f64::from(*slot) + right_delta);
                }
            }
            Self::Mono(mono) => {
                if let Some(slot) = mono.get_mut(at) {
                    let after_left = f64_to_f32(f64::from(*slot) + left_delta);
                    *slot = f64_to_f32(f64::from(after_left) + right_delta);
                }
            }
        }
    }

    pub(super) fn finish(&mut self, state: &mut EngineState, start: usize, frames: usize) {
        #[cfg(any(test, feature = "test-api"))]
        if let Some(ref observer) = state.mix_observer {
            match self {
                Self::Stereo { left, right } => observer.observe(left, right, start, frames),
                Self::Mono(mono) => observer.observe(mono, mono, start, frames),
            }
        }
        let led_on = state.led_filter;
        match self {
            Self::Stereo { left, right } => {
                state
                    .mod_filter
                    .run_stereo(left, right, start, frames, led_on);
            }
            Self::Mono(mono) => state.mod_filter.run_mono(mono, start, frames, led_on),
        }
        let params = FinishParams::new(
            state.stereo_separation,
            state.gain_db,
            state.gain_factor,
            #[cfg(any(test, feature = "test-api"))]
            state.finish_observer.as_ref(),
        );
        match self {
            Self::Stereo { left, right } => {
                finish_frames_with_gain(left, right, start, frames, params);
            }
            Self::Mono(mono) => finish_frames_mono_with_gain(mono, start, frames, params),
        }
    }
}

#[inline]
pub(super) fn interpolate_sample(
    data: &[f32],
    whole: i32,
    whole_next_i64: i64,
    fraction: f64,
    wraps_forward: bool,
    loop_start_usize: usize,
) -> f64 {
    let current = usize::try_from(whole)
        .ok()
        .and_then(|idx| data.get(idx))
        .copied()
        .map_or(0.0, f64::from);
    let next = if wraps_forward {
        data.get(loop_start_usize).copied().map_or(0.0, f64::from)
    } else if let Ok(next_idx) = usize::try_from(whole_next_i64)
        && let Some(&v) = data.get(next_idx)
    {
        f64::from(v)
    } else {
        current
    };
    current + (next - current) * fraction
}

#[inline(always)]
pub(super) fn run_target_loop<F>(
    target: &mut MixTarget<'_>,
    start: usize,
    frames: usize,
    mut step: F,
) -> Option<(usize, f64, f64)>
where
    F: FnMut() -> (f64, f64, bool),
{
    if let Some(end) = start.checked_add(frames) {
        if let MixTarget::Stereo { left, right } = target
            && let (Some(sub_l), Some(sub_r)) =
                (left.get_mut(start..end), right.get_mut(start..end))
        {
            for (frame, (slot_l, slot_r)) in sub_l.iter_mut().zip(sub_r.iter_mut()).enumerate() {
                let (ld, rd, ended) = step();
                *slot_l = f64_to_f32(f64::from(*slot_l) + ld);
                *slot_r = f64_to_f32(f64::from(*slot_r) + rd);
                if ended {
                    return Some((frame, ld, rd));
                }
            }
            return None;
        }
        if let MixTarget::Mono(mono) = target
            && let Some(sub) = mono.get_mut(start..end)
        {
            for (frame, slot) in sub.iter_mut().enumerate() {
                let (ld, rd, ended) = step();
                let after_l = f64_to_f32(f64::from(*slot) + ld);
                *slot = f64_to_f32(f64::from(after_l) + rd);
                if ended {
                    return Some((frame, ld, rd));
                }
            }
            return None;
        }
    }
    for frame in 0..frames {
        let (ld, rd, ended) = step();
        if let Some(at) = start.checked_add(frame) {
            target.add_frame(at, ld, rd);
        }
        if ended {
            return Some((frame, ld, rd));
        }
    }
    None
}
