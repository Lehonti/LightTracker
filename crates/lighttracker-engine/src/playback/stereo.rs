#[cfg(any(test, feature = "test-api"))]
use alloc::sync::Arc;
#[cfg(any(test, feature = "test-api"))]
use core::fmt;

#[cfg(any(test, feature = "test-api"))]
use crate::convert::usize_to_u64;
use crate::convert::{f64_eq, f64_to_f32};
#[cfg(any(test, feature = "test-api"))]
use crate::math::record_tanh_calls;
use crate::math::{tanh, tanh_raw};
use crate::playback::types::{GAIN_DB_NEUTRAL, STEREO_SEPARATION_NEUTRAL};

#[cfg(any(test, feature = "test-api"))]
type FinishObserverFn = dyn Fn(f64, f64, f64, f64) + Send + Sync;

/// Observes `(after_gain_l, after_gain_r, pre_clip_l, pre_clip_r)` per rendered frame.
#[cfg(any(test, feature = "test-api"))]
#[derive(Clone)]
pub struct FinishObserver(Arc<FinishObserverFn>);

#[cfg(any(test, feature = "test-api"))]
impl FinishObserver {
    #[must_use]
    pub fn new<F>(callback: F) -> Self
    where
        F: Fn(f64, f64, f64, f64) + Send + Sync + 'static,
    {
        Self(Arc::new(callback))
    }

    fn observe(&self, after_gain_l: f64, after_gain_r: f64, pre_clip_l: f64, pre_clip_r: f64) {
        (self.0)(after_gain_l, after_gain_r, pre_clip_l, pre_clip_r);
    }
}

#[cfg(any(test, feature = "test-api"))]
impl fmt::Debug for FinishObserver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FinishObserver(..)")
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct FinishParams<'a> {
    separation: f64,
    gain_db: f64,
    gain_factor: f64,
    #[cfg(any(test, feature = "test-api"))]
    observer: Option<&'a FinishObserver>,
    #[cfg(not(any(test, feature = "test-api")))]
    _marker: core::marker::PhantomData<&'a ()>,
}

impl<'a> FinishParams<'a> {
    #[must_use]
    pub(super) const fn new(
        separation: f64,
        gain_db: f64,
        gain_factor: f64,
        #[cfg(any(test, feature = "test-api"))] observer: Option<&'a FinishObserver>,
    ) -> Self {
        Self {
            separation,
            gain_db,
            gain_factor,
            #[cfg(any(test, feature = "test-api"))]
            observer,
            #[cfg(not(any(test, feature = "test-api")))]
            _marker: core::marker::PhantomData,
        }
    }
}

#[cfg(any(test, feature = "test-api"))]
pub fn finish_frames(
    left: &mut [f32],
    right: &mut [f32],
    start: usize,
    frames: usize,
    separation: f64,
) {
    let params = FinishParams::new(
        separation,
        GAIN_DB_NEUTRAL,
        1.0,
        #[cfg(any(test, feature = "test-api"))]
        None,
    );
    finish_frames_with_gain(left, right, start, frames, params);
}

#[inline]
fn finish_stereo_pair(
    mixed_left: f64,
    mixed_right: f64,
    apply_gain: bool,
    gain_factor: f64,
    neutral_sep: bool,
    scale: f64,
    #[cfg(any(test, feature = "test-api"))] observer: Option<&FinishObserver>,
) -> (f64, f64) {
    let (after_l, after_r) = if apply_gain {
        (mixed_left * gain_factor, mixed_right * gain_factor)
    } else {
        (mixed_left, mixed_right)
    };
    let (pre_l, pre_r) = if neutral_sep {
        (after_l, after_r)
    } else {
        let mid = (after_l + after_r) / 2.0;
        let side = (after_l - after_r) / 2.0;
        (mid + side * scale, mid - side * scale)
    };
    #[cfg(any(test, feature = "test-api"))]
    if let Some(obs) = observer {
        obs.observe(after_l, after_r, pre_l, pre_r);
    }
    (pre_l, pre_r)
}

// Gain multiplication is bypassed at +/-0.0 dB before the loop.
pub(super) fn finish_frames_with_gain(
    left: &mut [f32],
    right: &mut [f32],
    start: usize,
    frames: usize,
    params: FinishParams<'_>,
) {
    let apply_gain = !f64_eq(params.gain_db, GAIN_DB_NEUTRAL);
    let neutral_sep = f64_eq(params.separation, STEREO_SEPARATION_NEUTRAL);
    let scale = params.separation / STEREO_SEPARATION_NEUTRAL;
    let gain_factor = params.gain_factor;
    #[cfg(any(test, feature = "test-api"))]
    let observer = params.observer;

    if let Some(end) = start.checked_add(frames)
        && let (Some(sub_l), Some(sub_r)) = (left.get_mut(start..end), right.get_mut(start..end))
    {
        #[cfg(any(test, feature = "test-api"))]
        record_tanh_calls(usize_to_u64(sub_l.len()).saturating_mul(2));
        #[cfg(any(test, feature = "test-api"))]
        if let Some(obs) = observer {
            for (slot_l, slot_r) in sub_l.iter_mut().zip(sub_r.iter_mut()) {
                let (pre_l, pre_r) = finish_stereo_pair(
                    f64::from(*slot_l),
                    f64::from(*slot_r),
                    apply_gain,
                    gain_factor,
                    neutral_sep,
                    scale,
                    Some(obs),
                );
                *slot_l = f64_to_f32(tanh_raw(pre_l));
                *slot_r = f64_to_f32(tanh_raw(pre_r));
            }
            return;
        }
        match (apply_gain, neutral_sep) {
            (false, true) => {
                for (slot_l, slot_r) in sub_l.iter_mut().zip(sub_r.iter_mut()) {
                    *slot_l = f64_to_f32(tanh_raw(f64::from(*slot_l)));
                    *slot_r = f64_to_f32(tanh_raw(f64::from(*slot_r)));
                }
            }
            (false, false) => {
                for (slot_l, slot_r) in sub_l.iter_mut().zip(sub_r.iter_mut()) {
                    let l = f64::from(*slot_l);
                    let r = f64::from(*slot_r);
                    let mid = (l + r) / 2.0;
                    let side = (l - r) / 2.0;
                    *slot_l = f64_to_f32(tanh_raw(mid + side * scale));
                    *slot_r = f64_to_f32(tanh_raw(mid - side * scale));
                }
            }
            (true, true) => {
                for (slot_l, slot_r) in sub_l.iter_mut().zip(sub_r.iter_mut()) {
                    *slot_l = f64_to_f32(tanh_raw(f64::from(*slot_l) * gain_factor));
                    *slot_r = f64_to_f32(tanh_raw(f64::from(*slot_r) * gain_factor));
                }
            }
            (true, false) => {
                for (slot_l, slot_r) in sub_l.iter_mut().zip(sub_r.iter_mut()) {
                    let l = f64::from(*slot_l) * gain_factor;
                    let r = f64::from(*slot_r) * gain_factor;
                    let mid = (l + r) / 2.0;
                    let side = (l - r) / 2.0;
                    *slot_l = f64_to_f32(tanh_raw(mid + side * scale));
                    *slot_r = f64_to_f32(tanh_raw(mid - side * scale));
                }
            }
        }
        return;
    }

    for frame in 0..frames {
        let Some(at) = start.checked_add(frame) else {
            break;
        };
        let mixed_left = left.get(at).copied().map_or(0.0, f64::from);
        let mixed_right = right.get(at).copied().map_or(0.0, f64::from);
        let (pre_l, pre_r) = finish_stereo_pair(
            mixed_left,
            mixed_right,
            apply_gain,
            gain_factor,
            neutral_sep,
            scale,
            #[cfg(any(test, feature = "test-api"))]
            observer,
        );
        let clipped_l = f64_to_f32(tanh(pre_l));
        let clipped_r = f64_to_f32(tanh(pre_r));
        if let Some(slot) = left.get_mut(at) {
            *slot = clipped_l;
        }
        if let Some(slot) = right.get_mut(at) {
            *slot = clipped_r;
        }
    }
}

#[cfg(any(test, feature = "test-api"))]
pub fn finish_frames_mono(mono: &mut [f32], start: usize, frames: usize, separation: f64) {
    let params = FinishParams::new(
        separation,
        GAIN_DB_NEUTRAL,
        1.0,
        #[cfg(any(test, feature = "test-api"))]
        None,
    );
    finish_frames_mono_with_gain(mono, start, frames, params);
}

// Gain multiplication is bypassed at +/-0.0 dB before the loop; applies tanh twice to match render(mono, mono, ...).
pub(super) fn finish_frames_mono_with_gain(
    mono: &mut [f32],
    start: usize,
    frames: usize,
    params: FinishParams<'_>,
) {
    let apply_gain = !f64_eq(params.gain_db, GAIN_DB_NEUTRAL);
    let gain_factor = params.gain_factor;
    #[cfg(any(test, feature = "test-api"))]
    let observer = params.observer;
    if let Some(end) = start.checked_add(frames)
        && let Some(sub) = mono.get_mut(start..end)
    {
        #[cfg(any(test, feature = "test-api"))]
        record_tanh_calls(usize_to_u64(sub.len()).saturating_mul(2));
        #[cfg(any(test, feature = "test-api"))]
        if let Some(obs) = observer {
            for slot in sub {
                let cur = f64::from(*slot);
                let scaled = if apply_gain { cur * gain_factor } else { cur };
                obs.observe(scaled, scaled, scaled, scaled);
                let after_left = f64_to_f32(tanh_raw(scaled));
                *slot = f64_to_f32(tanh_raw(f64::from(after_left)));
            }
            return;
        }
        if !apply_gain {
            for slot in sub {
                let after_left = f64_to_f32(tanh_raw(f64::from(*slot)));
                *slot = f64_to_f32(tanh_raw(f64::from(after_left)));
            }
        } else {
            for slot in sub {
                let after_left = f64_to_f32(tanh_raw(f64::from(*slot) * gain_factor));
                *slot = f64_to_f32(tanh_raw(f64::from(after_left)));
            }
        }
        return;
    }
    for frame in 0..frames {
        let Some(at) = start.checked_add(frame) else {
            break;
        };
        let cur = mono.get(at).copied().map_or(0.0, f64::from);
        let scaled = if apply_gain { cur * gain_factor } else { cur };
        #[cfg(any(test, feature = "test-api"))]
        if let Some(obs) = observer {
            obs.observe(scaled, scaled, scaled, scaled);
        }
        let after_left = f64_to_f32(tanh(scaled));
        let after_right = f64_to_f32(tanh(f64::from(after_left)));
        if let Some(slot) = mono.get_mut(at) {
            *slot = after_right;
        }
    }
}
