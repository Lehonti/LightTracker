use crate::convert::f64_eq;
use crate::math::pow;

// libopenmpt `MixerLoops.cpp` `OFSDECAYSHIFT = 8`: per-frame click-removal decay factor (`1 - 2^-8`).
const DECAY: f64 = 255.0 / 256.0;
// Subnormal flush floor.
const FLOOR: f64 = 1e-12;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct OffsetDecayState {
    pub left: f64,
    pub right: f64,
}

impl OffsetDecayState {
    fn flush_floor(&mut self) {
        if self.left.abs() < FLOOR {
            self.left = 0.0;
        }
        if self.right.abs() < FLOOR {
            self.right = 0.0;
        }
    }

    pub(super) fn fill(&mut self, frames: usize, mut add: impl FnMut(usize, f64, f64)) {
        if f64_eq(self.left, 0.0) && f64_eq(self.right, 0.0) {
            return;
        }
        let (mut l, mut r) = (self.left, self.right);
        for offset in 0..frames {
            l *= DECAY;
            r *= DECAY;
            add(offset, l, r);
        }
        self.left = l;
        self.right = r;
        self.flush_floor();
    }

    pub(super) fn end_voice(
        &mut self,
        frames: usize,
        ended_frame: usize,
        (mut left, mut right): (f64, f64),
        mut add: impl FnMut(usize, f64, f64),
    ) {
        if f64_eq(left, 0.0) && f64_eq(right, 0.0) {
            return;
        }
        for offset in ended_frame.saturating_add(1)..frames {
            left *= DECAY;
            right *= DECAY;
            add(offset, left, right);
        }
        self.left += left;
        self.right += right;
        self.flush_floor();
    }

    pub(super) fn add_skipped_end(&mut self, left: f64, right: f64, remaining_frames: u32) {
        if f64_eq(left, 0.0) && f64_eq(right, 0.0) {
            return;
        }
        let factor = pow(DECAY, f64::from(remaining_frames));
        self.left += left * factor;
        self.right += right * factor;
        self.flush_floor();
    }

    pub(super) fn skip(&mut self, frames: u32) {
        if f64_eq(self.left, 0.0) && f64_eq(self.right, 0.0) {
            return;
        }
        let factor = pow(DECAY, f64::from(frames));
        self.left *= factor;
        self.right *= factor;
        self.flush_floor();
    }
}
