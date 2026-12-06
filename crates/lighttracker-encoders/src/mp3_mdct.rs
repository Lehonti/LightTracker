use crate::mp3_tables::{ALIAS_C, SUBBAND_SAMPLES, SUBBANDS};
use crate::trig::{cos_pi, sin_pi};

const WINDOW_LENGTH: usize = 2 * SUBBAND_SAMPLES;

fn at(values: &[f64], index: usize) -> f64 {
    values.get(index).copied().unwrap_or(0.0)
}

#[derive(Debug)]
pub(crate) struct MdctTables {
    // sin(pi/36 * (n + 0.5)) / 9; index 1 (odd subbands) negates odd samples.
    windows: [[f64; WINDOW_LENGTH]; 2],
    // cos(pi/72 * (2n + 19)(2k + 1)) at k * 18 + m (n = m for m < 9, else m + 9).
    cosine: [f64; SUBBAND_SAMPLES * SUBBAND_SAMPLES],
    alias_cs: [f64; 8],
    alias_ca: [f64; 8],
}

impl Default for MdctTables {
    fn default() -> Self {
        let window = |odd: bool| -> [f64; WINDOW_LENGTH] {
            core::array::from_fn(|n| {
                let sign = if odd && n % 2 == 1 { -1.0 } else { 1.0 };
                let twice = i64::try_from(2 * n + 1).unwrap_or(0);
                (sign * sin_pi(twice, 72)) / 9.0
            })
        };
        let cosine = core::array::from_fn(|slot| {
            let (k, m) = (slot / SUBBAND_SAMPLES, slot % SUBBAND_SAMPLES);
            let n = if m < 9 { m } else { m + 9 };
            cos_pi(i64::try_from((2 * n + 19) * (2 * k + 1)).unwrap_or(0), 72)
        });
        let root = |c: f64| libm::sqrt(1.0 + c * c);
        Self {
            windows: [window(false), window(true)],
            cosine,
            alias_cs: ALIAS_C.map(|c| 1.0 / root(c)),
            alias_ca: ALIAS_C.map(|c| c / root(c)),
        }
    }
}

// ISO 11172-3 long-block MDCT + inverse alias reduction; subbands holds 36 samples/subband (prev 18 + curr 18).
pub(crate) fn mdct_granule(tables: &MdctTables, subbands: &[f64], out: &mut [f64]) {
    for subband in 0..SUBBANDS {
        let window = tables
            .windows
            .get(subband % 2)
            .map_or(&[0.0; WINDOW_LENGTH], |window| window);
        let input = subbands
            .get(subband * WINDOW_LENGTH..(subband + 1) * WINDOW_LENGTH)
            .unwrap_or_default();
        let windowed = |n: usize| at(window, n) * at(input, n);
        let folded: [f64; SUBBAND_SAMPLES] = core::array::from_fn(|u| {
            if u < 9 {
                windowed(u) - windowed(17 - u)
            } else {
                windowed(u + 9) + windowed(44 - u)
            }
        });
        for k in 0..SUBBAND_SAMPLES {
            let row = tables
                .cosine
                .get(k * SUBBAND_SAMPLES..(k + 1) * SUBBAND_SAMPLES)
                .unwrap_or_default();
            let first = at(row, 0) * at(&folded, 0);
            let line = row
                .iter()
                .zip(&folded)
                .skip(1)
                .fold(first, |sum, (&c, &u)| sum + c * u);
            if let Some(slot) = out.get_mut(subband * SUBBAND_SAMPLES + k) {
                *slot = line;
            }
        }
    }
    // Transpose (inverse) of decoder alias-reduction rotation [[cs, -ca], [ca, cs]].
    for subband in 1..SUBBANDS {
        let boundary = subband * SUBBAND_SAMPLES;
        for (i, (&cs, &ca)) in tables.alias_cs.iter().zip(&tables.alias_ca).enumerate() {
            let lower = at(out, boundary - 1 - i);
            let upper = at(out, boundary + i);
            if let Some(slot) = out.get_mut(boundary - 1 - i) {
                *slot = lower * cs + upper * ca;
            }
            if let Some(slot) = out.get_mut(boundary + i) {
                *slot = upper * cs - lower * ca;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;
    use core::f64::consts::PI;

    fn decoder_inverse(
        tables: &MdctTables,
        spectrum: &[f64],
        overlap: &mut [f64],
        out: &mut [f64],
    ) {
        let mut lines = spectrum.to_vec();
        for subband in 1..SUBBANDS {
            let boundary = subband * SUBBAND_SAMPLES;
            for (i, (&cs, &ca)) in tables.alias_cs.iter().zip(&tables.alias_ca).enumerate() {
                let bu = at(&lines, boundary - 1 - i);
                let bd = at(&lines, boundary + i);
                if let Some(slot) = lines.get_mut(boundary - 1 - i) {
                    *slot = bu * cs - bd * ca;
                }
                if let Some(slot) = lines.get_mut(boundary + i) {
                    *slot = bd * cs + bu * ca;
                }
            }
        }
        for subband in 0..SUBBANDS {
            for i in 0..WINDOW_LENGTH {
                let mut x = 0.0;
                for k in 0..SUBBAND_SAMPLES {
                    let angle = PI / 72.0
                        * f64::from(u32::try_from((2 * i + 1 + 18) * (2 * k + 1)).unwrap_or(0));
                    x += at(&lines, subband * SUBBAND_SAMPLES + k) * libm::cos(angle);
                }
                let z = x * libm::sin(PI / 36.0 * (f64::from(u32::try_from(i).unwrap_or(0)) + 0.5));
                if i < SUBBAND_SAMPLES {
                    let sample = z + at(overlap, subband * SUBBAND_SAMPLES + i);
                    if let Some(slot) = out.get_mut(subband * SUBBAND_SAMPLES + i) {
                        *slot = if subband % 2 == 1 && i % 2 == 1 {
                            -sample
                        } else {
                            sample
                        };
                    }
                } else if let Some(slot) =
                    overlap.get_mut(subband * SUBBAND_SAMPLES + i - SUBBAND_SAMPLES)
                {
                    *slot = z;
                }
            }
        }
    }

    #[test]
    fn decoder_inverse_returns_each_granule_one_granule_later() {
        let tables = MdctTables::default();
        for seed in 1_u32..=20 {
            let mut state = seed.wrapping_mul(2654435761);
            let mut input: Vec<Vec<f64>> = Vec::new();
            for _ in 0..4 {
                let g: Vec<f64> = (0..576)
                    .map(|_| {
                        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                        f64::from(state) / 4_294_967_296.0 - 0.5
                    })
                    .collect();
                input.push(g);
            }
            let mut subbands = vec![0.0; SUBBANDS * WINDOW_LENGTH];
            let mut spectrum = vec![0.0; 576];
            let mut overlap = vec![0.0; 576];
            let mut decoded = vec![0.0; 576];
            let zeros = vec![0.0; 576];
            for granule in 0..4 {
                let samples = input.get(granule).map_or(zeros.as_slice(), Vec::as_slice);
                for subband in 0..SUBBANDS {
                    for t in 0..SUBBAND_SAMPLES {
                        let prev_val = at(&subbands, WINDOW_LENGTH * subband + SUBBAND_SAMPLES + t);
                        if let Some(dst) = subbands.get_mut(WINDOW_LENGTH * subband + t) {
                            *dst = prev_val;
                        }
                        if let Some(dst) =
                            subbands.get_mut(WINDOW_LENGTH * subband + SUBBAND_SAMPLES + t)
                        {
                            *dst = at(samples, SUBBAND_SAMPLES * subband + t);
                        }
                    }
                }
                mdct_granule(&tables, &subbands, &mut spectrum);
                decoder_inverse(&tables, &spectrum, &mut overlap, &mut decoded);
                let previous = if granule == 0 {
                    zeros.as_slice()
                } else {
                    input
                        .get(granule - 1)
                        .map_or(zeros.as_slice(), Vec::as_slice)
                };
                for line in 0..576 {
                    assert!(
                        (at(&decoded, line) - at(previous, line)).abs() < 1e-12,
                        "seed {seed}, granule {granule}, line {line}"
                    );
                }
            }
        }
    }

    #[test]
    fn cosine_on_one_mdct_basis_function_lands_on_that_line() {
        let tables = MdctTables::default();
        let k = 9_usize;
        let mut subbands = vec![0.0; SUBBANDS * WINDOW_LENGTH];
        let mut expected = 0.0;
        for n in 0..WINDOW_LENGTH {
            let basis = libm::cos(
                (PI / 72.0) * f64::from(u32::try_from((2 * n + 19) * (2 * k + 1)).unwrap_or(0)),
            );
            if let Some(slot) = subbands.get_mut(n) {
                *slot = basis;
            }
            expected += libm::sin((PI / 36.0) * (f64::from(u32::try_from(n).unwrap_or(0)) + 0.5))
                * basis
                * basis
                / 9.0;
        }
        let mut spectrum = vec![0.0; 576];
        mdct_granule(&tables, &subbands, &mut spectrum);
        assert!((at(&spectrum, k) - expected).abs() < 1e-12);
        for line in 0..SUBBAND_SAMPLES {
            if line != k {
                assert!(at(&spectrum, line).abs() < 0.2 * expected);
            }
        }
    }
}
