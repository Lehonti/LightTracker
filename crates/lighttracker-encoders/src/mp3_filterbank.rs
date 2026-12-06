use alloc::boxed::Box;
use alloc::vec;

use crate::mp3_tables::{SUBBANDS, SYNTHESIS_WINDOW_Q16};
use crate::trig::cos_pi;

const TAPS: usize = 512;
const SLACK: usize = 32 * 64;

fn at(values: &[f64], index: usize) -> f64 {
    values.get(index).copied().unwrap_or(0.0)
}

// Left-to-right accumulation starting from `first` for bit-exact FP rounding.
fn sum_onto(first: f64, weights: &[f64], values: &[f64]) -> f64 {
    weights
        .iter()
        .zip(values)
        .fold(first, |sum, (&w, &v)| sum + w * v)
}

fn dot(weights: &[f64], values: &[f64]) -> f64 {
    let first = at(weights, 0) * at(values, 0);
    sum_onto(
        first,
        weights.get(1..).unwrap_or_default(),
        values.get(1..).unwrap_or_default(),
    )
}

#[derive(Debug)]
pub(crate) struct FilterbankTables {
    window: Box<[f64]>,
    // cos((2i+1)(4r)pi/64) at i * 8 + r.
    even_even: [f64; 64],
    // cos((2i+1)(4r+2)pi/64) at i * 8 + r.
    even_odd: [f64; 64],
    // cos((2i+1)(2q+1)pi/64) at i * 16 + q.
    odd: [f64; 256],
}

impl Default for FilterbankTables {
    fn default() -> Self {
        let mut even_even = [0.0; 64];
        let mut even_odd = [0.0; 64];
        let mut odd = [0.0; 256];
        for i in 0..8_i64 {
            for r in 0..8_i64 {
                let slot = usize::try_from(i * 8 + r).unwrap_or(0);
                if let Some(cell) = even_even.get_mut(slot) {
                    *cell = cos_pi((2 * i + 1) * (4 * r), 64);
                }
                if let Some(cell) = even_odd.get_mut(slot) {
                    *cell = cos_pi((2 * i + 1) * (4 * r + 2), 64);
                }
            }
        }
        for i in 0..16_i64 {
            for q in 0..16_i64 {
                if let Some(cell) = odd.get_mut(usize::try_from(i * 16 + q).unwrap_or(0)) {
                    *cell = cos_pi((2 * i + 1) * (2 * q + 1), 64);
                }
            }
        }
        Self {
            window: SYNTHESIS_WINDOW_Q16
                .iter()
                .map(|&d| f64::from(d) / 65536.0 / 32.0)
                .collect(),
            even_even,
            even_odd,
            odd,
        }
    }
}

#[derive(Debug)]
pub(crate) struct AnalysisFilterbank {
    // Time order; ISO 11172-3 X_i (newest X_0) is history[end - 1 - i].
    history: Box<[f64]>,
    end: usize,
}

impl Default for AnalysisFilterbank {
    fn default() -> Self {
        Self {
            history: vec![0.0; TAPS + SLACK].into_boxed_slice(),
            end: TAPS,
        }
    }
}

impl AnalysisFilterbank {
    // Consumes input[..32] -> out[out_offset + i * stride].
    pub fn analyze(
        &mut self,
        tables: &FilterbankTables,
        input: &[f64],
        out: &mut [f64],
        out_offset: usize,
        stride: usize,
    ) {
        if self.end + SUBBANDS > self.history.len() {
            self.history.copy_within(self.end - TAPS..self.end, 0);
            self.end = TAPS;
        }
        for (slot, &sample) in self
            .history
            .iter_mut()
            .skip(self.end)
            .zip(input.iter().take(SUBBANDS))
        {
            *slot = sample;
        }
        self.end += SUBBANDS;

        let newest = self.end - 1;
        let history = &self.history;
        let window = &tables.window;
        let mut partial = [0.0; 64];
        for (k, slot) in partial.iter_mut().enumerate() {
            let p = newest - k;
            let mut sum = at(window, k) * at(history, p);
            for j in 1..8 {
                sum += at(window, k + 64 * j) * at(history, p - 64 * j);
            }
            *slot = sum;
        }
        let mut folded = [0.0; SUBBANDS];
        if let Some(first) = folded.first_mut() {
            *first = at(&partial, 16);
        }
        for (m, slot) in folded.iter_mut().enumerate().skip(1) {
            *slot = if m <= 16 {
                at(&partial, 16 + m) + at(&partial, 16 - m)
            } else {
                at(&partial, 16 + m) - at(&partial, 80 - m)
            };
        }

        let quarter: [f64; 8] = core::array::from_fn(|r| at(&folded, 4 * r));
        let half: [f64; 8] = core::array::from_fn(|r| at(&folded, 4 * r + 2));
        let mut even = [0.0; 16];
        for i in 0..8 {
            let row = tables.even_even.get(i * 8..i * 8 + 8).unwrap_or_default();
            let ee = sum_onto(
                at(&quarter, 0),
                row.get(1..).unwrap_or_default(),
                quarter.get(1..).unwrap_or_default(),
            );
            let eo = dot(
                tables.even_odd.get(i * 8..i * 8 + 8).unwrap_or_default(),
                &half,
            );
            if let Some(slot) = even.get_mut(i) {
                *slot = ee + eo;
            }
            if let Some(slot) = even.get_mut(15 - i) {
                *slot = ee - eo;
            }
        }

        let odds: [f64; 16] = core::array::from_fn(|q| at(&folded, 2 * q + 1));
        for i in 0..16 {
            let odd = dot(
                tables.odd.get(i * 16..i * 16 + 16).unwrap_or_default(),
                &odds,
            );
            let e = at(&even, i);
            if let Some(slot) = out.get_mut(out_offset + i * stride) {
                *slot = e + odd;
            }
            if let Some(slot) = out.get_mut(out_offset + (31 - i) * stride) {
                *slot = e - odd;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;
    use core::f64::consts::PI;

    fn synthesis_step(
        v: &mut [f64; 1024],
        u: &mut [f64; 512],
        window: &[f64; 512],
        subbands: &[f64; 32],
        out: &mut [f64],
        offset: usize,
    ) {
        v.copy_within(0..960, 64);
        for (i, slot) in v.iter_mut().take(64).enumerate() {
            let mut sum = 0.0;
            for (k, &s) in subbands.iter().enumerate() {
                let angle =
                    f64::from(u32::try_from((16 + i) * (2 * k + 1)).unwrap_or(0)) * PI / 64.0;
                sum += libm::cos(angle) * s;
            }
            *slot = sum;
        }
        for i in 0..8 {
            for j in 0..32 {
                if let Some(dst) = u.get_mut(64 * i + j) {
                    *dst = at(v, 128 * i + j);
                }
                if let Some(dst) = u.get_mut(64 * i + 32 + j) {
                    *dst = at(v, 128 * i + 96 + j);
                }
            }
        }
        for j in 0..32 {
            let mut sum = 0.0;
            for i in 0..16 {
                sum += at(u, j + 32 * i) * at(window, j + 32 * i);
            }
            if let Some(dst) = out.get_mut(offset + j) {
                *dst = sum;
            }
        }
    }

    #[test]
    fn analysis_then_standard_synthesis_returns_signal_481_samples_late() {
        let tables = FilterbankTables::default();
        let mut analysis = AnalysisFilterbank::default();
        let synth_window: [f64; 512] = core::array::from_fn(|i| {
            f64::from(SYNTHESIS_WINDOW_Q16.get(i).copied().unwrap_or(0)) / 65536.0
        });
        let mut state = 7_u32;
        let signal: Vec<f64> = (0..32 * 2000_u32)
            .map(|n| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                0.4 * libm::sin(f64::from(n) / 30.0)
                    + 0.3 * (f64::from(state) / 4_294_967_296.0 - 0.5)
            })
            .collect();
        let mut v = [0.0; 1024];
        let mut u = [0.0; 512];
        let mut subbands = [0.0; 32];
        let mut out = vec![0.0; signal.len()];
        for offset in (0..signal.len()).step_by(32) {
            let chunk = signal.get(offset..offset + 32).unwrap_or_default();
            analysis.analyze(&tables, chunk, &mut subbands, 0, 1);
            synthesis_step(&mut v, &mut u, &synth_window, &subbands, &mut out, offset);
        }
        let delay = 481;
        let mut energy = 0.0;
        let mut error = 0.0;
        for n in 1000..signal.len().saturating_sub(delay) {
            let x = at(&signal, n);
            let diff = x - at(&out, n + delay);
            energy += x * x;
            error += diff * diff;
        }
        let snr = 10.0 * libm::log10(energy / error);
        assert!(snr > 80.0, "reconstruction SNR {snr:.1} dB");
    }

    #[test]
    fn tone_at_center_of_subband_k_comes_out_of_subband_k() {
        let tables = FilterbankTables::default();
        for k in [0_usize, 1, 7, 16, 30, 31] {
            let mut analysis = AnalysisFilterbank::default();
            let frequency = (f64::from(u32::try_from(k).unwrap_or(0)) + 0.5) * PI / 32.0;
            let signal: Vec<f64> = (0..32 * 200_u32)
                .map(|n| libm::cos(frequency * f64::from(n)))
                .collect();
            let mut subbands = [0.0; 32];
            let mut energies = [0.0; 32];
            for offset in (0..signal.len()).step_by(32) {
                let chunk = signal.get(offset..offset + 32).unwrap_or_default();
                analysis.analyze(&tables, chunk, &mut subbands, 0, 1);
                if offset >= 32 * 50 {
                    for (e, &s) in energies.iter_mut().zip(&subbands) {
                        *e += s * s;
                    }
                }
            }
            let total: f64 = energies.iter().sum();
            assert!(at(&energies, k) / total > 1.0 - 1e-7, "subband {k}");
        }
    }
}
