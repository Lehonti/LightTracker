use alloc::boxed::Box;
use alloc::vec;

use crate::convert::u32_to_usize;
use crate::math::{pow, sin};
use crate::model::opl_wave_step;

// 0.1875 dB attenuation steps (32 steps = 6 dB).
const OPL_EXP2_LEN: usize = 1024;

const OPL_WAVEFORMS: usize = 8;

const OPL_WAVE_STEPS: usize = 1024;

const OPL_WAVE_TABLE_LEN: usize = OPL_WAVEFORMS * OPL_WAVE_STEPS;

// YMF262 base KSL attenuation in 0.1875 dB steps (1.5 dB/oct), indexed by `fnum >> 6`.
pub(super) const OPL_KSL_BASE: [i32; 16] = [
    0, 32, 40, 45, 48, 51, 53, 55, 56, 58, 59, 60, 61, 62, 63, 64,
];

#[derive(Debug, Clone)]
pub struct OplTables {
    exp2: Box<[f64]>,
    waves: Box<[f64]>,
}

impl OplTables {
    #[must_use]
    pub fn new() -> Self {
        let mut exp2 = vec![0.0_f64; OPL_EXP2_LEN];
        for (a, slot) in exp2.iter_mut().enumerate() {
            let a_u16 = u16::try_from(a).unwrap_or(0);
            *slot = pow(2.0, -f64::from(a_u16) / 32.0);
        }

        let mut waves = vec![0.0_f64; OPL_WAVE_TABLE_LEN];
        for ws in 0_u8..8_u8 {
            let ws_base = u32_to_usize(u32::from(ws) << 10);
            for step in 0_u16..1024_u16 {
                let idx = ws_base | u32_to_usize(u32::from(step));
                if let Some(slot) = waves.get_mut(idx) {
                    *slot = opl_wave_step(ws, step, sin, pow);
                }
            }
        }

        Self {
            exp2: exp2.into_boxed_slice(),
            waves: waves.into_boxed_slice(),
        }
    }

    /// `1,024`-entry `2^(-a / 32)` attenuation table (`a = 0..1024`).
    #[cfg(any(test, feature = "test-api"))]
    #[must_use]
    pub fn exp2_table(&self) -> &[f64] {
        &self.exp2
    }

    #[must_use]
    pub(super) fn exp2_at(&self, atten: usize) -> f64 {
        self.exp2.get(atten).copied().unwrap_or(0.0)
    }

    #[must_use]
    pub(super) fn wave_at(&self, waveform: u8, step: usize) -> f64 {
        let idx = (usize::from(waveform & 7) << 10) | (step & 1023);
        self.waves.get(idx).copied().unwrap_or(0.0)
    }
}

impl Default for OplTables {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{OPL_EXP2_LEN, OPL_KSL_BASE, OPL_WAVE_TABLE_LEN, OplTables};

    #[test]
    fn opl_tables_build_exact_lengths_and_octave_anchors() {
        let tables = OplTables::default();
        assert_eq!(tables.exp2_table().len(), OPL_EXP2_LEN);
        assert_eq!(tables.waves.len(), OPL_WAVE_TABLE_LEN);
        assert_eq!(OPL_KSL_BASE.len(), 16);

        assert_eq!(tables.exp2_at(0).to_bits(), 1.0_f64.to_bits());
        assert_eq!(tables.exp2_at(32).to_bits(), 0.5_f64.to_bits());
        assert_eq!(tables.exp2_at(64).to_bits(), 0.25_f64.to_bits());
        assert_eq!(tables.exp2_at(OPL_EXP2_LEN).to_bits(), 0.0_f64.to_bits());

        assert_eq!(tables.wave_at(1, 512).to_bits(), 0.0_f64.to_bits());
        assert_eq!(tables.wave_at(6, 0).to_bits(), 1.0_f64.to_bits());
        assert_eq!(tables.wave_at(6, 512).to_bits(), (-1.0_f64).to_bits());
        assert_eq!(tables.wave_at(7, 0).to_bits(), 1.0_f64.to_bits());
        assert_eq!(tables.wave_at(7, 1023).to_bits(), (-1.0_f64).to_bits());
    }
}
