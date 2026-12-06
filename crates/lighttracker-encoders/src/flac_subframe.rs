use alloc::boxed::Box;
use alloc::vec;
use core::cmp::Ordering;

use lighttracker_wav::round_half_up;

use crate::convert::{max_nan, min_nan, whole_i64};
use crate::flac_rice::{RiceCoding, RiceSearch};
use crate::trig::cos_pi;

pub(crate) const BLOCK: usize = 4096;
const MAX_FIXED_ORDER: usize = 4;
const MAX_LPC_ORDER: usize = 8;
// 12-bit LPC precision: with 17-bit side and 8 taps, |sum| <= 8 * 2^11 * 2^16 = 2^30 (fits i32).
pub(crate) const LPC_PRECISION: u32 = 12;
const SUBFRAME_HEADER_BITS: i64 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubframeKind {
    Constant,
    Verbatim,
    Fixed,
    Lpc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SubframePlan {
    pub kind: SubframeKind,
    pub order: usize,
    pub shift: i32,
    // Coefficient j weighs sample j + 1 frames back.
    pub coefficients: [i32; MAX_LPC_ORDER],
    pub rice: RiceCoding,
    pub bits: i64,
}

impl Default for SubframePlan {
    fn default() -> Self {
        Self {
            kind: SubframeKind::Verbatim,
            order: 0,
            shift: 0,
            coefficients: [0; MAX_LPC_ORDER],
            rice: RiceCoding::default(),
            bits: 0,
        }
    }
}

fn whole(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

const fn fold(residual: i32) -> u32 {
    ((residual << 1) ^ (residual >> 31)).cast_unsigned()
}

// RFC 9639 9.2.5 fixed polynomial residual.
fn fold_fixed(folded: &mut [u32], x: &[i32], order: usize) {
    let targets = folded.iter_mut().skip(order);
    match order {
        0 => targets.zip(x).for_each(|(slot, &a)| *slot = fold(a)),
        1 => targets.zip(x.windows(2)).for_each(|(slot, w)| {
            if let [b, a] = *w {
                *slot = fold(a - b);
            }
        }),
        2 => targets.zip(x.windows(3)).for_each(|(slot, w)| {
            if let [c, b, a] = *w {
                *slot = fold(a - 2 * b + c);
            }
        }),
        3 => targets.zip(x.windows(4)).for_each(|(slot, w)| {
            if let [d, c, b, a] = *w {
                *slot = fold(a - 3 * b + 3 * c - d);
            }
        }),
        _ => targets.zip(x.windows(5)).for_each(|(slot, w)| {
            if let [e, d, c, b, a] = *w {
                *slot = fold(a - 4 * b + 6 * c - 4 * d + e);
            }
        }),
    }
}

// RFC 9639 9.2.6 quantized linear predictor residual.
fn fold_lpc(
    folded: &mut [u32],
    x: &[i32],
    order: usize,
    coefficients: &[i32; MAX_LPC_ORDER],
    shift: i32,
) {
    let taps = coefficients.get(..order).unwrap_or_default();
    for (slot, window) in folded.iter_mut().skip(order).zip(x.windows(order + 1)) {
        let (history, current) = window.split_at(order);
        let sum: i32 = history
            .iter()
            .rev()
            .zip(taps)
            .map(|(&sample, &tap)| tap * sample)
            .sum();
        if let Some(&x0) = current.first() {
            *slot = fold(x0 - (sum >> shift));
        }
    }
}

fn is_positive(value: f64) -> bool {
    matches!(value.partial_cmp(&0.0), Some(Ordering::Greater))
}

#[derive(Debug)]
pub(crate) struct SubframeAnalyzer {
    folded: Box<[u32]>,
    window: Box<[f64]>,
    window_length: usize,
    windowed: Box<[f64]>,
    autocorrelation: [f64; MAX_LPC_ORDER + 1],
    levinson: [f64; MAX_LPC_ORDER],
    // Row order - 1 holds the predictor of that order.
    predictors: [f64; MAX_LPC_ORDER * MAX_LPC_ORDER],
    quantized: [i32; MAX_LPC_ORDER],
    rice: Box<RiceSearch>,
}

impl Default for SubframeAnalyzer {
    fn default() -> Self {
        Self {
            folded: vec![0; BLOCK].into_boxed_slice(),
            window: vec![0.0; BLOCK].into_boxed_slice(),
            window_length: 0,
            windowed: vec![0.0; BLOCK].into_boxed_slice(),
            autocorrelation: [0.0; MAX_LPC_ORDER + 1],
            levinson: [0.0; MAX_LPC_ORDER],
            predictors: [0.0; MAX_LPC_ORDER * MAX_LPC_ORDER],
            quantized: [0; MAX_LPC_ORDER],
            rice: Box::default(),
        }
    }
}

impl SubframeAnalyzer {
    pub fn analyze(&mut self, samples: &[i32], bits: u32, plan: &mut SubframePlan) {
        let length = samples.len();
        let bits = i64::from(bits);
        if samples.windows(2).all(|pair| pair.first() == pair.last()) {
            plan.kind = SubframeKind::Constant;
            plan.bits = SUBFRAME_HEADER_BITS + bits;
            return;
        }
        plan.kind = SubframeKind::Verbatim;
        plan.bits = SUBFRAME_HEADER_BITS + whole(length) * bits;

        for order in 0..=MAX_FIXED_ORDER.min(length - 1) {
            let overhead = SUBFRAME_HEADER_BITS + whole(order) * bits;
            fold_fixed(&mut self.folded, samples, order);
            if !self
                .rice
                .choose(&self.folded, order, length, plan.bits - overhead)
            {
                continue;
            }
            plan.kind = SubframeKind::Fixed;
            plan.order = order;
            plan.rice = *self.rice.trial();
            plan.bits = overhead + whole_u64(self.rice.trial().bits);
        }

        // Highest order first to prune weaker orders early.
        for order in (1..=self.compute_predictors(samples)).rev() {
            let Some(shift) = self.quantize(order) else {
                continue;
            };
            let overhead = SUBFRAME_HEADER_BITS
                + whole(order) * bits
                + 4
                + 5
                + whole(order) * i64::from(LPC_PRECISION);
            fold_lpc(&mut self.folded, samples, order, &self.quantized, shift);
            if !self
                .rice
                .choose(&self.folded, order, length, plan.bits - overhead)
            {
                continue;
            }
            plan.kind = SubframeKind::Lpc;
            plan.order = order;
            plan.shift = shift;
            plan.coefficients = self.quantized;
            plan.rice = *self.rice.trial();
            plan.bits = overhead + whole_u64(self.rice.trial().bits);
        }
    }

    pub fn residual(&mut self, samples: &[i32], plan: &SubframePlan) -> &[u32] {
        if plan.kind == SubframeKind::Lpc {
            fold_lpc(
                &mut self.folded,
                samples,
                plan.order,
                &plan.coefficients,
                plan.shift,
            );
        } else {
            fold_fixed(&mut self.folded, samples, plan.order);
        }
        &self.folded
    }

    // Levinson-Durbin on Tukey(0.5)-windowed autocorrelation (libFLAC).
    fn compute_predictors(&mut self, x: &[i32]) -> usize {
        let length = x.len();
        let max_order = MAX_LPC_ORDER.min(length.saturating_sub(1));
        if max_order < 1 {
            return 0;
        }
        if self.window_length != length {
            self.make_window(length);
        }
        for ((windowed, &sample), &weight) in
            self.windowed.iter_mut().zip(x).zip(self.window.iter())
        {
            *windowed = f64::from(sample) * weight;
        }
        let windowed = self.windowed.get(..length).unwrap_or_default();
        for (lag, slot) in self
            .autocorrelation
            .iter_mut()
            .enumerate()
            .take(max_order + 1)
        {
            let later = windowed.get(lag..).unwrap_or_default();
            *slot = later
                .iter()
                .zip(windowed)
                .fold(0.0, |sum, (&a, &b)| sum + a * b);
        }
        let mut error = self.autocorrelation[0];
        if matches!(error.partial_cmp(&0.0), Some(Ordering::Equal)) {
            return 0;
        }
        let autocorrelation = self.autocorrelation;
        let lpc = &mut self.levinson;
        let at = |values: &[f64], index: usize| values.get(index).copied().unwrap_or(0.0);
        for i in 0..max_order {
            let mut reflection = -at(&autocorrelation, i + 1);
            for j in 0..i {
                reflection -= at(lpc, j) * at(&autocorrelation, i - j);
            }
            reflection /= error;
            if let Some(slot) = lpc.get_mut(i) {
                *slot = reflection;
            }
            let mut j = 0;
            while j < i >> 1 {
                let kept = at(lpc, j);
                let mirrored = at(lpc, i - 1 - j);
                if let Some(slot) = lpc.get_mut(j) {
                    *slot = kept + reflection * mirrored;
                }
                if let Some(slot) = lpc.get_mut(i - 1 - j) {
                    *slot = mirrored + reflection * kept;
                }
                j += 1;
            }
            if i & 1 != 0 {
                let middle = at(lpc, j);
                if let Some(slot) = lpc.get_mut(j) {
                    *slot = middle + middle * reflection;
                }
            }
            error *= 1.0 - reflection * reflection;
            let row = self
                .predictors
                .iter_mut()
                .skip(i * MAX_LPC_ORDER)
                .take(i + 1);
            for (predictor, &coefficient) in row.zip(lpc.iter()) {
                *predictor = -coefficient; // FIR to predictor
            }
            if !is_positive(error) {
                return i + 1; // a perfect (or numerically spent) fit: higher orders add nothing
            }
        }
        max_order
    }

    fn make_window(&mut self, length: usize) {
        if let Some(window) = self.window.get_mut(..length) {
            window.fill(1.0);
        }
        // libFLAC's tukey(0.5): Hann tapers over a quarter each side.
        let taper = whole(length / 4) - 1;
        for n in 0..=taper {
            let first = usize::try_from(n).unwrap_or(usize::MAX);
            let last = length.saturating_sub(usize::try_from(taper + 1 - n).unwrap_or(usize::MAX));
            if let Some(slot) = self.window.get_mut(first) {
                *slot = 0.5 - 0.5 * cos_pi(n, taper);
            }
            if let Some(slot) = self.window.get_mut(last) {
                *slot = 0.5 - 0.5 * cos_pi(n + taper, taper);
            }
        }
        self.window_length = length;
    }

    // Quantize with error feedback (libFLAC).
    fn quantize(&mut self, order: usize) -> Option<i32> {
        let row = self
            .predictors
            .get((order - 1) * MAX_LPC_ORDER..)?
            .get(..order)?;
        let largest = row
            .iter()
            .fold(0.0, |largest, &value| max_nan(largest, value.abs()));
        if !is_positive(largest) || !largest.is_finite() {
            return None;
        }
        let magnitude_bits = f64::from(LPC_PRECISION - 1);
        let shift = min_nan(
            15.0,
            magnitude_bits - libm::floor(libm::log2(largest)) - 1.0,
        );
        if shift < 0.0 {
            return None; // Negative shift invalid (RFC 9639 9.2.6).
        }
        let shift = i32::try_from(whole_i64(shift)).ok()?;
        let scale = f64::from(1_u32 << shift);
        let most = f64::from((1 << (LPC_PRECISION - 1)) - 1);
        let least = -f64::from(1 << (LPC_PRECISION - 1));
        let mut carried = 0.0;
        for (slot, &predictor) in self.quantized.iter_mut().zip(row) {
            carried += predictor * scale;
            let q = min_nan(most, max_nan(least, round_half_up(carried)));
            carried -= q;
            *slot = i32::try_from(whole_i64(q)).unwrap_or(0);
        }
        Some(shift)
    }
}

fn whole_u64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn residuals_fold_to_zigzag_and_predict_exactly() {
        assert_eq!(
            [fold(0), fold(-1), fold(1), fold(-2), fold(i32::MIN)],
            [0, 1, 2, 3, u32::MAX]
        );
        let ramp: [i32; 8] = [3, 5, 7, 9, 11, 13, 15, 17];
        let mut folded = [0_u32; 8];
        fold_fixed(&mut folded, &ramp, 2);
        assert_eq!(
            folded.get(2..),
            Some(&[0_u32; 6][..]),
            "a line is exact at order 2"
        );
        let mut coefficients = [0; MAX_LPC_ORDER];
        coefficients[0] = 2;
        coefficients[1] = -1;
        fold_lpc(&mut folded, &ramp, 2, &coefficients, 0);
        assert_eq!(
            folded.get(2..),
            Some(&[0_u32; 6][..]),
            "2x[n-1] - x[n-2] is the same line"
        );
    }

    #[test]
    fn the_window_tapers_a_quarter_each_side_and_holds_one_between() {
        let mut analyzer = SubframeAnalyzer::default();
        analyzer.make_window(4096);
        let window = analyzer.window.get(..4096).unwrap_or_default();
        assert_eq!(window.first().map(|w| w.to_bits()), Some(0.0_f64.to_bits()));
        assert_eq!(
            window.get(1023).map(|w| w.to_bits()),
            Some(1.0_f64.to_bits())
        );
        assert!(
            window
                .get(1024..3072)
                .unwrap_or_default()
                .iter()
                .all(|&w| w.to_bits() == 1.0_f64.to_bits())
        );
        assert_eq!(
            window.get(3072).map(|w| w.to_bits()),
            Some(1.0_f64.to_bits())
        );
        assert_eq!(window.last().map(|w| w.to_bits()), Some(0.0_f64.to_bits()));
    }
}
