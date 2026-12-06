use crate::convert::{f64_eq, u32_to_usize};
use crate::math::floor;
use crate::model::SampleLoop;
use crate::playback::channel::Direction;

/// PCM sample interpolation mode during mixing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum InterpolationMode {
    /// Nearest preceding frame (`floor(position)`).
    None = 0,
    /// Two-point linear interpolation (default).
    #[default]
    Linear = 1,
    /// Four-point Catmull-Rom cubic interpolation.
    Cubic = 2,
}

/// All [`InterpolationMode`] variants in numeric code order.
pub const INTERPOLATION_MODES: [InterpolationMode; 3] = [
    InterpolationMode::None,
    InterpolationMode::Linear,
    InterpolationMode::Cubic,
];

pub const INTERPOLATION_DEFAULT: InterpolationMode = InterpolationMode::Linear;

impl InterpolationMode {
    /// Decodes a stable numeric code (`0` = `None`, `1` = `Linear`, `2` = `Cubic`).
    #[must_use]
    pub const fn from_u8(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::None),
            1 => Some(Self::Linear),
            2 => Some(Self::Cubic),
            _ => None,
        }
    }

    /// Stable numeric code (`0`, `1`, or `2`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Linear => 1,
            Self::Cubic => 2,
        }
    }

    /// Stable lowercase name (`"none"`, `"linear"`, or `"cubic"`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Linear => "linear",
            Self::Cubic => "cubic",
        }
    }
}

#[expect(
    clippy::as_conversions,
    reason = "bounded finite integer-valued f64 in [-9e15, 9e15] converts losslessly to i64 and back"
)]
#[inline]
fn floor_position_i64(position: f64) -> Option<(i64, f64)> {
    if position > 0.0 && position < 9_007_199_254_740_992.0 {
        let base = position as i64;
        let frac = position - (base as f64);
        return Some((base, frac));
    }
    if !position.is_finite() {
        return None;
    }
    let floored = floor(position);
    if !floored.is_finite() {
        return None;
    }
    let frac = position - floored;
    let base = if floored <= -9_007_199_254_740_992.0 {
        i64::MIN
    } else if floored >= 9_007_199_254_740_992.0 {
        i64::MAX
    } else {
        floored as i64
    };
    Some((base, frac))
}

#[inline]
fn loop_bounds_usize(len: usize, start: u32, length: u32) -> (usize, usize) {
    let s = u32_to_usize(start).min(len - 1);
    let e = s.saturating_add(u32_to_usize(length)).min(len).max(s + 1);
    (s, e)
}

#[cold]
#[inline(never)]
fn resolve_base_oob_i128(len: usize, loop_: SampleLoop, direction: Direction, base: i64) -> usize {
    let len_i128 = i128::try_from(len).unwrap_or(i128::MAX);
    let max_idx = len_i128 - 1;
    let base_i128 = i128::from(base);
    let idx = match loop_ {
        SampleLoop::None => base_i128.clamp(0, max_idx),
        SampleLoop::Forward(span) => {
            let s = i128::from(span.start()).min(max_idx);
            let e = (s + i128::from(span.length().get()))
                .min(len_i128)
                .max(s + 1);
            let l = e - s;
            match direction {
                Direction::Forward => {
                    if base_i128 < 0 {
                        0
                    } else if base_i128 >= e {
                        s + (base_i128 - e).rem_euclid(l)
                    } else {
                        base_i128
                    }
                }
                Direction::Backward => {
                    if base_i128 < s {
                        e - 1 - (s - 1 - base_i128).rem_euclid(l)
                    } else if base_i128 >= e {
                        s + (base_i128 - e).rem_euclid(l)
                    } else {
                        base_i128
                    }
                }
            }
        }
        SampleLoop::PingPong(span) => {
            let s = i128::from(span.start()).min(max_idx);
            let e = (s + i128::from(span.length().get()))
                .min(len_i128)
                .max(s + 1);
            let l = e - s;
            if direction == Direction::Forward && base_i128 < s {
                base_i128.max(0)
            } else {
                let period = 2 * l - 1;
                let phase = match direction {
                    Direction::Forward => base_i128 - s,
                    Direction::Backward => l + (e - 1 - base_i128),
                };
                let cycle = phase.rem_euclid(period);
                if cycle < l {
                    s + cycle
                } else {
                    e - 1 - (cycle - l)
                }
            }
        }
    };
    usize::try_from(idx.clamp(0, max_idx)).unwrap_or(0)
}

// Edge-safe stencil index for `None` (`offset = 0`) and `Cubic` (`offset ∈ {-1, 0, +1, +2}`); `Linear` uses its own path.
#[inline]
#[must_use]
fn sample_frame_index(
    len: usize,
    loop_: SampleLoop,
    direction: Direction,
    base: i64,
    offset: i8,
) -> usize {
    if len == 0 {
        return 0;
    }
    let max_idx = len - 1;
    let (idx, bounds) = match loop_ {
        SampleLoop::None => {
            let i = if base <= 0 {
                0
            } else if let Ok(b) = usize::try_from(base)
                && b < len
            {
                b
            } else {
                max_idx
            };
            (i, (0, len))
        }
        SampleLoop::Forward(span) | SampleLoop::PingPong(span) => {
            let (s, e) = loop_bounds_usize(len, span.start(), span.length().get());
            let i = if let Ok(b) = usize::try_from(base)
                && b < e
                && (direction == Direction::Forward || b >= s)
            {
                b
            } else {
                resolve_base_oob_i128(len, loop_, direction, base)
            };
            (i, (s, e))
        }
    };

    if offset == 0 {
        return idx;
    }
    let (s, e) = bounds;
    if offset < 0 {
        return match direction {
            Direction::Forward => idx.saturating_sub(1),
            Direction::Backward => match loop_ {
                SampleLoop::None => idx.saturating_sub(1),
                SampleLoop::Forward(_) => {
                    if idx <= s {
                        e - 1
                    } else {
                        idx - 1
                    }
                }
                SampleLoop::PingPong(_) => {
                    if idx <= s {
                        if e - s == 1 { s } else { s + 1 }
                    } else {
                        idx - 1
                    }
                }
            },
        };
    }

    match loop_ {
        SampleLoop::None => idx
            .saturating_add(usize::from(offset.unsigned_abs()))
            .min(max_idx),
        SampleLoop::Forward(_) => {
            let mut cur = idx;
            for _ in 0..offset {
                cur = if cur + 1 >= e { s } else { cur + 1 };
            }
            cur
        }
        SampleLoop::PingPong(_) => {
            let mut cur = idx;
            let mut step_forward = true;
            for _ in 0..offset {
                if step_forward {
                    if cur + 1 < e {
                        cur += 1;
                    } else {
                        cur = e - 1;
                        step_forward = false;
                    }
                } else if cur > s {
                    cur -= 1;
                } else {
                    cur = if e - s == 1 { s } else { s + 1 };
                    step_forward = true;
                }
            }
            cur
        }
    }
}

// Second-difference Catmull-Rom: bit-exact on `t == 0.0`, constant spans (incl. `-0.0`), and straight lines (`b + t * (c - b)`).
#[inline]
#[must_use]
fn catmull_rom(a: f64, b: f64, c: f64, d: f64, t: f64) -> f64 {
    if f64_eq(t, 0.0) {
        return b;
    }
    let d0 = b - a;
    let d1 = c - b;
    let d2 = d - c;
    let d2_b = d1 - d0;
    let d2_c = d2 - d1;
    let corr = -0.5 * t * (1.0 - t) * ((1.0 - t) * d2_b + t * d2_c);
    if f64_eq(corr, 0.0) {
        if a.to_bits() == b.to_bits() && b.to_bits() == c.to_bits() && c.to_bits() == d.to_bits() {
            b
        } else {
            b + t * d1
        }
    } else {
        (b + t * d1) + corr
    }
}

#[inline]
#[must_use]
pub(super) fn read_sample_none(
    data: &[f32],
    loop_: SampleLoop,
    direction: Direction,
    position: f64,
) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let Some((base, _)) = floor_position_i64(position) else {
        return 0.0;
    };
    let idx = sample_frame_index(data.len(), loop_, direction, base, 0);
    data.get(idx).copied().map_or(0.0, f64::from)
}

#[inline]
#[must_use]
pub(super) fn read_sample_cubic(
    data: &[f32],
    loop_: SampleLoop,
    direction: Direction,
    position: f64,
) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let Some((base, frac)) = floor_position_i64(position) else {
        return 0.0;
    };
    let len = data.len();
    let a_idx = sample_frame_index(len, loop_, direction, base, -1);
    let b_idx = sample_frame_index(len, loop_, direction, base, 0);
    let c_idx = sample_frame_index(len, loop_, direction, base, 1);
    let d_idx = sample_frame_index(len, loop_, direction, base, 2);
    let a = data.get(a_idx).copied().map_or(0.0, f64::from);
    let b = data.get(b_idx).copied().map_or(0.0, f64::from);
    let c = data.get(c_idx).copied().map_or(0.0, f64::from);
    let d = data.get(d_idx).copied().map_or(0.0, f64::from);
    catmull_rom(a, b, c, d, frac)
}

#[cfg(test)]
mod tests {
    use super::{
        INTERPOLATION_DEFAULT, INTERPOLATION_MODES, InterpolationMode, catmull_rom,
        floor_position_i64, read_sample_cubic, read_sample_none, resolve_base_oob_i128,
        sample_frame_index,
    };
    use crate::math::floor;
    use crate::model::{LoopSpan, SampleLoop};
    use crate::playback::channel::Direction;
    use core::num::NonZeroU32;

    fn fwd(start: u32, len: u32) -> SampleLoop {
        let nz = NonZeroU32::new(len).unwrap_or(NonZeroU32::MIN);
        SampleLoop::Forward(LoopSpan::new(start, nz).unwrap_or_else(|_| unreachable!()))
    }

    fn pp(start: u32, len: u32) -> SampleLoop {
        let nz = NonZeroU32::new(len).unwrap_or(NonZeroU32::MIN);
        SampleLoop::PingPong(LoopSpan::new(start, nz).unwrap_or_else(|_| unreachable!()))
    }

    fn stencil(len: usize, loop_: SampleLoop, dir: Direction, base: i64) -> (usize, [usize; 4]) {
        let n = sample_frame_index(len, loop_, dir, base, 0);
        let a = sample_frame_index(len, loop_, dir, base, -1);
        let b = sample_frame_index(len, loop_, dir, base, 0);
        let c = sample_frame_index(len, loop_, dir, base, 1);
        let d = sample_frame_index(len, loop_, dir, base, 2);
        assert_eq!(n, b, "None index must equal Cubic.b");
        (n, [a, b, c, d])
    }

    #[test]
    fn interpolation_mode_metadata_and_round_trips() {
        assert_eq!(INTERPOLATION_DEFAULT, InterpolationMode::Linear);
        assert_eq!(InterpolationMode::default(), InterpolationMode::Linear);
        assert_eq!(
            INTERPOLATION_MODES,
            [
                InterpolationMode::None,
                InterpolationMode::Linear,
                InterpolationMode::Cubic,
            ]
        );
        for (i, mode) in INTERPOLATION_MODES.iter().copied().enumerate() {
            let code = u8::try_from(i).unwrap_or(u8::MAX);
            assert_eq!(mode.as_u8(), code);
            assert_eq!(InterpolationMode::from_u8(code), Some(mode));
        }
        assert_eq!(InterpolationMode::from_u8(3), None);
        assert_eq!(InterpolationMode::None.name(), "none");
        assert_eq!(InterpolationMode::Linear.name(), "linear");
        assert_eq!(InterpolationMode::Cubic.name(), "cubic");
    }

    #[test]
    fn all_thirty_edge_read_table_rows_and_extreme_bases_match() {
        type EdgeCase = (usize, SampleLoop, Direction, i64, usize, [usize; 4]);
        let cases: &[EdgeCase] = &[
            (8, SampleLoop::None, Direction::Forward, -1, 0, [0, 0, 1, 2]),
            (8, SampleLoop::None, Direction::Forward, 0, 0, [0, 0, 1, 2]),
            (8, SampleLoop::None, Direction::Forward, 7, 7, [6, 7, 7, 7]),
            (8, SampleLoop::None, Direction::Forward, 6, 6, [5, 6, 7, 7]),
            (8, SampleLoop::None, Direction::Forward, 9, 7, [6, 7, 7, 7]),
            (10, fwd(4, 4), Direction::Forward, 7, 7, [6, 7, 4, 5]),
            (10, fwd(4, 4), Direction::Forward, 6, 6, [5, 6, 7, 4]),
            (10, fwd(4, 4), Direction::Forward, 4, 4, [3, 4, 5, 6]),
            (8, fwd(0, 4), Direction::Forward, 0, 0, [0, 0, 1, 2]),
            (10, fwd(4, 4), Direction::Backward, 4, 4, [7, 4, 5, 6]),
            (10, pp(4, 4), Direction::Forward, 7, 7, [6, 7, 7, 6]),
            (10, pp(4, 4), Direction::Forward, 6, 6, [5, 6, 7, 7]),
            (10, pp(4, 4), Direction::Backward, 4, 4, [5, 4, 5, 6]),
            (10, pp(4, 4), Direction::Forward, 4, 4, [3, 4, 5, 6]),
            (8, pp(0, 4), Direction::Forward, 0, 0, [0, 0, 1, 2]),
            (8, fwd(4, 1), Direction::Forward, 4, 4, [3, 4, 4, 4]),
            (8, pp(4, 1), Direction::Forward, 4, 4, [3, 4, 4, 4]),
            (8, fwd(0, 1), Direction::Forward, 0, 0, [0, 0, 0, 0]),
            (8, pp(0, 1), Direction::Forward, 0, 0, [0, 0, 0, 0]),
            (8, fwd(4, 1), Direction::Backward, 4, 4, [4, 4, 4, 4]),
            (8, pp(4, 1), Direction::Backward, 4, 4, [4, 4, 4, 4]),
            (8, fwd(4, 2), Direction::Forward, 5, 5, [4, 5, 4, 5]),
            (8, fwd(4, 2), Direction::Backward, 4, 4, [5, 4, 5, 4]),
            (8, pp(4, 2), Direction::Forward, 5, 5, [4, 5, 5, 4]),
            (8, pp(4, 2), Direction::Backward, 4, 4, [5, 4, 5, 5]),
            (8, fwd(4, 2), Direction::Forward, 9, 5, [4, 5, 4, 5]),
            (8, fwd(4, 2), Direction::Backward, 1, 5, [4, 5, 4, 5]),
            (8, pp(4, 2), Direction::Forward, 9, 5, [4, 5, 5, 4]),
            (8, pp(4, 2), Direction::Backward, 1, 4, [5, 4, 5, 5]),
            (8, pp(0, 1), Direction::Backward, -1, 0, [0, 0, 0, 0]),
        ];
        assert_eq!(cases.len(), 30);
        for (row_idx, &(len, lp, dir, base, exp_none, exp_cubic)) in cases.iter().enumerate() {
            let (got_none, got_cubic) = stencil(len, lp, dir, base);
            assert_eq!(got_none, exp_none, "row {row_idx} None mismatch");
            assert_eq!(got_cubic, exp_cubic, "row {row_idx} Cubic mismatch");
        }

        let lo_b = [i64::MIN, i64::MIN + 1, -1_000_000, -1];
        let hi_b = [0, 1_000_000, i64::MAX - 1, i64::MAX];
        for base in lo_b.into_iter().chain(hi_b) {
            for lp in [SampleLoop::None, fwd(0, 1), fwd(4, 3), pp(0, 1), pp(4, 3)] {
                for dir in [Direction::Forward, Direction::Backward] {
                    let (n, c) = stencil(10, lp, dir, base);
                    assert!(n < 10 && c.iter().all(|&i| i < 10));
                }
            }
        }
        let f_lo = [SampleLoop::None, fwd(0, 1), fwd(0, 4)];
        let f_hi = [fwd(4, 1), fwd(4, 2), fwd(4, 4)];
        let p_all = [pp(0, 1), pp(0, 4), pp(4, 1), pp(4, 2), pp(4, 4)];
        for base in -25_i64..=25 {
            for len in [1_usize, 2, 3, 8, 10] {
                for lp in f_lo.into_iter().chain(f_hi).chain(p_all) {
                    for dir in [Direction::Forward, Direction::Backward] {
                        assert_eq!(
                            sample_frame_index(len, lp, dir, base, 0),
                            resolve_base_oob_i128(len, lp, dir, base),
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn catmull_rom_impulse_constant_and_straight_line_laws_hold() {
        for &t in &[0.0_f64, 0.25, 0.5, 0.75, 1.0 / 3.0, 0.123_456_789] {
            let w0 = catmull_rom(1.0, 0.0, 0.0, 0.0, t);
            let w1 = catmull_rom(0.0, 1.0, 0.0, 0.0, t);
            let w2 = catmull_rom(0.0, 0.0, 1.0, 0.0, t);
            let w3 = catmull_rom(0.0, 0.0, 0.0, 1.0, t);
            let e0 = -0.5 * t * (1.0 - t) * (1.0 - t);
            let e1 = 1.0 - 2.5 * t * t + 1.5 * t * t * t;
            let e2 = 0.5 * t * (1.0 + 4.0 * t - 3.0 * t * t);
            let e3 = -0.5 * t * t * (1.0 - t);
            assert!((w0 - e0).abs() <= f64::EPSILON && (w1 - e1).abs() <= f64::EPSILON);
            assert!((w2 - e2).abs() <= f64::EPSILON && (w3 - e3).abs() <= f64::EPSILON);
            assert!(((w0 + w1 + w2 + w3) - 1.0).abs() <= f64::EPSILON);
        }

        let c_vals = [-0.0_f64, 0.0, -1.0, 1.0, 0.125, -0.375];
        for v in c_vals.into_iter().chain([f64::from(f32::MIN_POSITIVE)]) {
            for t in [0.0_f64, 0.1, 0.25, 0.5, 0.75, 0.999_999] {
                assert_eq!(catmull_rom(v, v, v, v, t).to_bits(), v.to_bits());
            }
        }

        for base_i in -100_i16..=100 {
            for step_i in -16_i16..=16 {
                let a = f64::from(f32::from(base_i) / 32_768.0_f32);
                let b = f64::from(f32::from(base_i + step_i) / 32_768.0_f32);
                let c = f64::from(f32::from(base_i + 2 * step_i) / 32_768.0_f32);
                let d = f64::from(f32::from(base_i + 3 * step_i) / 32_768.0_f32);
                for t in [0.0_f64, 0.125, 0.333_333_333, 0.5, 0.875] {
                    let exp = if t.to_bits() == 0.0_f64.to_bits() {
                        b
                    } else {
                        b + t * (c - b)
                    };
                    assert_eq!(catmull_rom(a, b, c, d, t).to_bits(), exp.to_bits());
                }
            }
        }
    }

    #[test]
    fn read_sample_none_and_cubic_clamp_non_looping_out_of_bounds() {
        let constant = [0.5_f32; 8];
        let plateaus = [0.125_f32, 0.125, 0.125, 0.125, 0.5, 0.5, 0.5, 0.5];
        let p_lo = [(-1_i32, 0.125_f64), (0, 0.125)];
        let p_hi = [(6_i32, 0.5_f64), (7, 0.5), (9, 0.5)];
        for dir in [Direction::Forward, Direction::Backward] {
            for (base, pl_exp) in p_lo.into_iter().chain(p_hi) {
                for frac in [0.0_f64, 0.25, 0.5, 0.75] {
                    let pos = f64::from(base) + frac;
                    let cn = read_sample_none(&constant, SampleLoop::None, dir, pos);
                    let cc = read_sample_cubic(&constant, SampleLoop::None, dir, pos);
                    assert_eq!(cn.to_bits(), 0.5_f64.to_bits(), "const none {dir:?} {pos}");
                    assert_eq!(cc.to_bits(), 0.5_f64.to_bits(), "const cubic {dir:?} {pos}");
                    let pn = read_sample_none(&plateaus, SampleLoop::None, dir, pos);
                    let pc = read_sample_cubic(&plateaus, SampleLoop::None, dir, pos);
                    assert_eq!(pn.to_bits(), pl_exp.to_bits(), "pl none {dir:?} {pos}");
                    assert_eq!(pc.to_bits(), pl_exp.to_bits(), "pl cubic {dir:?} {pos}");
                }
            }
        }
    }

    #[test]
    fn floor_position_and_negative_loop_reads_match_floor() {
        let neg_p = [-2.75_f64, -1.5, -1.0, -0.75, -0.5, -0.25];
        let neg_b = [-3_i64, -2, -1, -1, -1, -1];
        let mid_p = [-f64::MIN_POSITIVE, -0.0, 0.0, 0.25, 0.5, 1.5];
        let mid_b = [-1_i64, 0, 0, 0, 0, 1];
        let lim = 9_007_199_254_740_992.0_f64;
        let big_p = [lim, -lim, 1e20, -1e20];
        let big_b = [i64::MAX, i64::MIN, i64::MAX, i64::MIN];
        let finite = neg_p
            .into_iter()
            .zip(neg_b)
            .chain(mid_p.into_iter().zip(mid_b))
            .chain(big_p.into_iter().zip(big_b));
        for (pos, exp_base) in finite {
            let floored = floor(pos);
            let exp_frac = pos - floored;
            let got = floor_position_i64(pos);
            assert!(got.is_some(), "expected Some for {pos}");
            if let Some((base, frac)) = got {
                assert_eq!(base, exp_base, "base {pos}");
                assert_eq!(frac.to_bits(), exp_frac.to_bits(), "frac {pos}");
                if exp_base != i64::MIN && exp_base != i64::MAX {
                    let exp_fl = if pos.to_bits() == (-0.0_f64).to_bits() {
                        -0.0
                    } else {
                        f64::from(i32::try_from(exp_base).unwrap_or(0))
                    };
                    assert_eq!(floored.to_bits(), exp_fl.to_bits());
                }
            }
        }
        for pos in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(floor_position_i64(pos), None);
        }

        let data = [0.4_f32, -0.4, 0.2, -0.2];
        let at = |i: usize| data.get(i).copied().map_or(0.0, f64::from);
        for lp in [pp(0, 2), fwd(0, 4)] {
            let (_, [ai, bi, ci, di]) = stencil(data.len(), lp, Direction::Backward, -1);
            for (pos, frac) in [(-0.75_f64, 0.25_f64), (-0.5, 0.5), (-0.25, 0.75)] {
                let got_n = read_sample_none(&data, lp, Direction::Backward, pos);
                let got_c = read_sample_cubic(&data, lp, Direction::Backward, pos);
                let exp_c = catmull_rom(at(ai), at(bi), at(ci), at(di), frac);
                assert_eq!(got_n.to_bits(), at(bi).to_bits(), "none {lp:?} {pos}");
                assert_eq!(got_c.to_bits(), exp_c.to_bits(), "cubic {lp:?} {pos}");
            }
        }
    }
}
