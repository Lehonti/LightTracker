use core::f64::consts::PI;

use crate::convert::f64_to_f32;
use crate::math::{cos, exp, pow, sin, sqrt};
use crate::model::{ModFilterRule, ModuleFormat};

/// Amiga analog output filter model for ProTracker MOD playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum ModFilter {
    /// Bypassed (default).
    #[default]
    Off = 0,
    /// Amiga 500: 4,900 Hz one-pole RC low-pass, plus 3,275 Hz LED filter while `E0x` enables it.
    A500 = 1,
    /// Amiga 1200: 32,000 Hz one-pole RC low-pass, plus 3,275 Hz LED filter while `E0x` enables it.
    A1200 = 2,
}

/// All [`ModFilter`] variants in numeric code order.
pub const MOD_FILTERS: [ModFilter; 3] = [ModFilter::Off, ModFilter::A500, ModFilter::A1200];

pub const MOD_FILTER_DEFAULT: ModFilter = ModFilter::Off;

impl ModFilter {
    /// Decodes a stable numeric code (`0` = `Off`, `1` = `A500`, `2` = `A1200`).
    #[must_use]
    pub const fn from_u8(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Off),
            1 => Some(Self::A500),
            2 => Some(Self::A1200),
            _ => None,
        }
    }

    /// Stable numeric code (`0`, `1`, or `2`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::A500 => 1,
            Self::A1200 => 2,
        }
    }

    /// Stable lowercase name (`"off"`, `"a500"`, or `"a1200"`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::A500 => "a500",
            Self::A1200 => "a1200",
        }
    }

    const fn fixed_corner_hz(self) -> Option<f64> {
        match self {
            Self::Off => None,
            Self::A500 => Some(A500_CORNER_HZ),
            Self::A1200 => Some(A1200_CORNER_HZ),
        }
    }
}

// Analog corner fits from libopenmpt 0.7.3 (`soundlib/Paula.cpp`, `BlepTables::InitTables`).
pub(super) const A500_CORNER_HZ: f64 = 4_900.0;
pub(super) const A1200_CORNER_HZ: f64 = 32_000.0;
pub(super) const LED_CORNER_HZ: f64 = 3_275.0;
// LED prototype `1 / ((s/w0)^2 + k*s/w0 + 1)` scales Butterworth `k = sqrt(2)` by `10^(0.70/20)` (Q ~= 0.652).
const LED_RESONANCE_DB: f64 = -0.70;

pub(super) fn led_damping() -> f64 {
    sqrt(2.0) * pow(10.0, -LED_RESONANCE_DB / 20.0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct OnePole {
    b0: f64,
    b1: f64,
    a1: f64,
}

impl OnePole {
    const PASS: Self = Self {
        b0: 1.0,
        b1: 0.0,
        a1: 0.0,
    };

    // Impulse-invariant pole + zero fitted at DC (1) and Nyquist; handles super-Nyquist corners (A1200) without bilinear warping.
    fn rc(corner_hz: f64, rate: f64) -> Self {
        let pole = exp(-2.0 * PI * corner_hz / rate);
        let span = rate / (2.0 * corner_hz);
        let at_nyquist = 1.0 / sqrt(1.0 + span * span);
        let low = 1.0 - pole;
        let high = (1.0 + pole) * at_nyquist;
        Self {
            b0: (low + high) / 2.0,
            b1: (low - high) / 2.0,
            a1: -pole,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct TwoPole {
    b0: f64,
    b1: f64,
    a1: f64,
    a2: f64,
}

impl TwoPole {
    const PASS: Self = Self {
        b0: 1.0,
        b1: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    // Matched 2nd-order LP (Vicanek 2016): impulse-invariant poles, numerator fitted at DC and w0
    // (avoids 8-11 dB bilinear warping at 16 kHz); falls back to DC-only gain below ~6 kHz.
    fn led(rate: f64) -> Self {
        let damping = led_damping();
        let zeta = damping / 2.0;
        let w0 = 2.0 * PI * LED_CORNER_HZ / rate;
        let decay = exp(-zeta * w0);
        let a1 = -2.0 * decay * cos(sqrt(1.0 - zeta * zeta) * w0);
        let a2 = decay * decay;
        let at_dc = 1.0 + a1 + a2;
        let at_nyquist = 1.0 - a1 + a2;
        let half = sin(w0 / 2.0);
        let high = half * half;
        let low = 1.0 - high;
        // Fit |H(e^{jw})|^2 at w0 to 1/k^2 using low = cos^2(w0/2), high = sin^2(w0/2) with B0 = A0 (DC = 1).
        let denominator =
            at_dc * at_dc * low + at_nyquist * at_nyquist * high - 16.0 * a2 * low * high;
        let numerator_high = (denominator / (damping * damping) - at_dc * at_dc * low) / high;
        if numerator_high.is_finite() && numerator_high >= 0.0 {
            let b0 = (at_dc + sqrt(numerator_high)) / 2.0;
            Self {
                b0,
                b1: at_dc - b0,
                a1,
                a2,
            }
        } else {
            Self {
                b0: at_dc,
                b1: 0.0,
                a1,
                a2,
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SideMemory {
    fixed_in: f64,
    fixed_out: f64,
    led_in: f64,
    led_out: f64,
    led_out_before: f64,
    settled: bool,
}

impl SideMemory {
    const FRESH: Self = Self::held(0.0, false);

    // Steady-state memory for a constant DC level (both stages have unit DC gain), preventing mid-song clicks.
    const fn held(level: f64, settled: bool) -> Self {
        Self {
            fixed_in: level,
            fixed_out: level,
            led_in: level,
            led_out: level,
            led_out_before: level,
            settled,
        }
    }

    // LED filter runs even when bypassed (matching Amiga hardware) so toggling E0x avoids state discontinuity.
    #[inline]
    fn step(&mut self, x: f64, fixed: &OnePole, led: &TwoPole, led_on: bool) -> f64 {
        let fixed_y = fixed.b0 * x + fixed.b1 * self.fixed_in - fixed.a1 * self.fixed_out;
        self.fixed_in = x;
        self.fixed_out = fixed_y;
        let led_y = led.b0 * fixed_y + led.b1 * self.led_in
            - led.a1 * self.led_out
            - led.a2 * self.led_out_before;
        self.led_in = fixed_y;
        self.led_out_before = self.led_out;
        self.led_out = led_y;
        if led_on { led_y } else { fixed_y }
    }

    fn run(
        &mut self,
        side: &mut [f32],
        start: usize,
        frames: usize,
        filters: (&OnePole, &TwoPole),
        led_on: bool,
    ) {
        let end = start.saturating_add(frames).min(side.len());
        let Some(range) = side.get_mut(start.min(end)..end) else {
            return;
        };
        if !self.settled
            && let Some(&first) = range.first()
        {
            *self = Self::held(f64::from(first), true);
        }
        for slot in range {
            *slot = f64_to_f32(self.step(f64::from(*slot), filters.0, filters.1, led_on));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModFilterStage {
    model: ModFilter,
    acts: bool,
    fixed: OnePole,
    led: TwoPole,
    left: SideMemory,
    right: SideMemory,
}

impl ModFilterStage {
    pub(super) const OFF: Self = Self {
        model: ModFilter::Off,
        acts: false,
        fixed: OnePole::PASS,
        led: TwoPole::PASS,
        left: SideMemory::FRESH,
        right: SideMemory::FRESH,
    };

    pub(super) fn new(
        model: ModFilter,
        rate: f64,
        format: ModuleFormat,
        filter_rule: ModFilterRule,
    ) -> Self {
        let Some(corner_hz) = model.fixed_corner_hz() else {
            return Self::OFF;
        };
        // Only ProTracker MOD comes from Amiga hardware; every other format is from a PC tracker.
        if !(matches!(format, ModuleFormat::Mod)
            && matches!(filter_rule, ModFilterRule::ByFormat)
            && rate.is_finite()
            && rate > 0.0)
        {
            return Self { model, ..Self::OFF };
        }
        Self {
            model,
            acts: true,
            fixed: OnePole::rc(corner_hz, rate),
            led: TwoPole::led(rate),
            left: SideMemory::FRESH,
            right: SideMemory::FRESH,
        }
    }

    pub(super) const fn model(&self) -> ModFilter {
        self.model
    }

    #[cfg(test)]
    pub(super) const fn acts(&self) -> bool {
        self.acts
    }

    pub(super) const fn forget(&mut self) {
        self.left = SideMemory::FRESH;
        self.right = SideMemory::FRESH;
    }

    pub(super) fn run_stereo(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        start: usize,
        frames: usize,
        led_on: bool,
    ) {
        if !self.acts {
            return;
        }
        let filters = (&self.fixed, &self.led);
        self.left.run(left, start, frames, filters, led_on);
        self.right.run(right, start, frames, filters, led_on);
    }

    pub(super) fn run_mono(&mut self, mono: &mut [f32], start: usize, frames: usize, led_on: bool) {
        if !self.acts {
            return;
        }
        let filters = (&self.fixed, &self.led);
        self.left.run(mono, start, frames, filters, led_on);
    }
}
