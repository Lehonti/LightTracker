#[cfg(any(test, feature = "test-api"))]
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const TWO_POW_52: f64 = 4_503_599_627_370_496.0;

#[cfg(any(test, feature = "test-api"))]
static COUNT_MATH_CALLS: AtomicBool = AtomicBool::new(false);
#[cfg(any(test, feature = "test-api"))]
static POW_CALLS: AtomicU64 = AtomicU64::new(0);
#[cfg(any(test, feature = "test-api"))]
static SIN_CALLS: AtomicU64 = AtomicU64::new(0);
#[cfg(any(test, feature = "test-api"))]
static TANH_CALLS: AtomicU64 = AtomicU64::new(0);
#[cfg(any(test, feature = "test-api"))]
static LOG2_CALLS: AtomicU64 = AtomicU64::new(0);

/// Counts calls to `pow`, `sin`, `tanh`, and `log2`.
#[cfg(any(test, feature = "test-api"))]
pub fn set_math_call_counting(enabled: bool) {
    COUNT_MATH_CALLS.store(enabled, Ordering::Relaxed);
}

#[cfg(any(test, feature = "test-api"))]
#[inline]
#[must_use]
pub(crate) fn is_math_call_counting() -> bool {
    COUNT_MATH_CALLS.load(Ordering::Relaxed)
}

/// Cumulative `[pow, sin, tanh, log2]` call counts.
#[cfg(any(test, feature = "test-api"))]
#[must_use]
pub fn math_call_counts() -> [u64; 4] {
    [
        POW_CALLS.load(Ordering::Relaxed),
        SIN_CALLS.load(Ordering::Relaxed),
        TANH_CALLS.load(Ordering::Relaxed),
        LOG2_CALLS.load(Ordering::Relaxed),
    ]
}

#[inline]
#[must_use]
fn is_ieee_zero(x: f64) -> bool {
    matches!(x.partial_cmp(&0.0), Some(core::cmp::Ordering::Equal))
}

#[inline]
#[must_use]
pub fn pow(base: f64, exponent: f64) -> f64 {
    #[cfg(any(test, feature = "test-api"))]
    if COUNT_MATH_CALLS.load(Ordering::Relaxed) {
        POW_CALLS.fetch_add(1, Ordering::Relaxed);
    }
    libm::pow(base, exponent)
}

#[inline]
#[must_use]
pub fn sin(radians: f64) -> f64 {
    #[cfg(any(test, feature = "test-api"))]
    if COUNT_MATH_CALLS.load(Ordering::Relaxed) {
        SIN_CALLS.fetch_add(1, Ordering::Relaxed);
    }
    libm::sin(radians)
}

#[cfg(any(test, feature = "test-api"))]
#[inline]
pub(crate) fn record_tanh_calls(count: u64) {
    if COUNT_MATH_CALLS.load(Ordering::Relaxed) {
        TANH_CALLS.fetch_add(count, Ordering::Relaxed);
    }
}

// Skips per-call counter overhead; hot loops batch via `record_tanh_calls`.
#[inline]
#[must_use]
pub(crate) fn tanh_raw(x: f64) -> f64 {
    if is_ieee_zero(x) {
        return x;
    }
    libm::tanh(x)
}

#[inline]
#[must_use]
pub fn tanh(x: f64) -> f64 {
    #[cfg(any(test, feature = "test-api"))]
    if COUNT_MATH_CALLS.load(Ordering::Relaxed) {
        TANH_CALLS.fetch_add(1, Ordering::Relaxed);
    }
    tanh_raw(x)
}

#[inline]
#[must_use]
pub fn log2(x: f64) -> f64 {
    #[cfg(any(test, feature = "test-api"))]
    if COUNT_MATH_CALLS.load(Ordering::Relaxed) {
        LOG2_CALLS.fetch_add(1, Ordering::Relaxed);
    }
    libm::log2(x)
}

#[must_use]
pub fn sqrt(x: f64) -> f64 {
    libm::sqrt(x)
}

#[must_use]
pub(crate) fn exp(x: f64) -> f64 {
    libm::exp(x)
}

#[must_use]
pub(crate) fn cos(radians: f64) -> f64 {
    libm::cos(radians)
}

#[must_use]
pub(crate) fn fmod(dividend: f64, divisor: f64) -> f64 {
    libm::fmod(dividend, divisor)
}

#[must_use]
pub fn floor(x: f64) -> f64 {
    if !x.is_finite() || is_ieee_zero(x) {
        return x;
    }
    libm::floor(x)
}

#[must_use]
pub(crate) fn trunc(x: f64) -> f64 {
    if !x.is_finite() || is_ieee_zero(x) {
        return x;
    }
    let r = libm::trunc(x);
    if is_ieee_zero(r) && x.is_sign_negative() {
        -0.0
    } else {
        r
    }
}

// Ties away from zero.
#[must_use]
pub(crate) fn round(x: f64) -> f64 {
    libm::round(x)
}

/// Rounds ties toward `+Infinity` (returns `-0.0` on `[-0.5, -0.0]`).
#[must_use]
pub fn round_half_up(x: f64) -> f64 {
    if !x.is_finite() || is_ieee_zero(x) {
        return x;
    }
    if (0.0..0.5).contains(&x) {
        return 0.0;
    }
    if (-0.5..0.0).contains(&x) {
        return -0.0;
    }
    if x.abs() >= TWO_POW_52 {
        return x;
    }
    let c = libm::ceil(x);
    let r = if c - 0.5 > x { c - 1.0 } else { c };
    if is_ieee_zero(r) && x.is_sign_negative() {
        -0.0
    } else {
        r
    }
}

// Propagates `NaN` and orders `+0.0 > -0.0` (unlike `f64::max`).
#[must_use]
pub(crate) fn max_nan(lhs: f64, rhs: f64) -> f64 {
    if lhs.is_nan() || rhs.is_nan() {
        f64::NAN
    } else if is_ieee_zero(lhs) && is_ieee_zero(rhs) {
        if !lhs.is_sign_negative() || !rhs.is_sign_negative() {
            0.0
        } else {
            -0.0
        }
    } else if lhs > rhs {
        lhs
    } else {
        rhs
    }
}

// Propagates `NaN` and orders `-0.0 < +0.0` (unlike `f64::min`).
#[must_use]
pub(crate) fn min_nan(lhs: f64, rhs: f64) -> f64 {
    if lhs.is_nan() || rhs.is_nan() {
        f64::NAN
    } else if is_ieee_zero(lhs) && is_ieee_zero(rhs) {
        if lhs.is_sign_negative() || rhs.is_sign_negative() {
            -0.0
        } else {
            0.0
        }
    } else if lhs < rhs {
        lhs
    } else {
        rhs
    }
}

#[cfg(test)]
mod tests {
    use super::{
        floor, fmod, log2, max_nan, min_nan, pow, round, round_half_up, sin, sqrt, tanh, trunc,
    };

    #[test]
    fn pinned_libm_math_helpers_preserve_edge_bits() {
        assert_eq!(pow(2.0, -10.0).to_bits(), (1.0_f64 / 1024.0_f64).to_bits());
        assert_eq!(log2(8.0).to_bits(), 3.0_f64.to_bits());
        assert_eq!(floor(-1.25).to_bits(), (-2.0_f64).to_bits());
        assert_eq!(floor(-0.0).to_bits(), (-0.0_f64).to_bits());
        assert_eq!(trunc(-1.75).to_bits(), (-1.0_f64).to_bits());
        assert_eq!(trunc(-0.5).to_bits(), (-0.0_f64).to_bits());
        assert_eq!(round(2.5).to_bits(), 3.0_f64.to_bits());
        assert!((sin(0.5) - 0.479_425_538_604_203).abs() < 1e-12);
        assert!((tanh(0.5) - 0.462_117_157_260_009_74).abs() < 1e-12);
        assert_eq!(fmod(-5.0, 5.0).to_bits(), (-0.0_f64).to_bits());
        assert!(fmod(5.0, 0.0).is_nan());

        assert_eq!(round_half_up(-0.5).to_bits(), (-0.0_f64).to_bits());
        assert_eq!(round_half_up(-0.25).to_bits(), (-0.0_f64).to_bits());
        assert_eq!(
            round_half_up(0.499_999_999_999_999_94).to_bits(),
            0.0_f64.to_bits()
        );
        assert_eq!(round_half_up(-1.5).to_bits(), (-1.0_f64).to_bits());
        assert_eq!(round_half_up(0.5).to_bits(), 1.0_f64.to_bits());
        assert_eq!(sqrt(-0.0).to_bits(), (-0.0_f64).to_bits());
        assert!(sqrt(-1.0).is_nan());

        assert!(max_nan(0.5, f64::NAN).is_nan());
        assert!(max_nan(f64::NAN, 0.5).is_nan());
        assert_eq!(max_nan(-0.0, 0.0).to_bits(), 0.0_f64.to_bits());
        assert_eq!(max_nan(0.0, -0.0).to_bits(), 0.0_f64.to_bits());
        assert_eq!(max_nan(-0.0, -0.0).to_bits(), (-0.0_f64).to_bits());

        assert!(min_nan(0.5, f64::NAN).is_nan());
        assert!(min_nan(f64::NAN, 0.5).is_nan());
        assert_eq!(min_nan(0.0, -0.0).to_bits(), (-0.0_f64).to_bits());
        assert_eq!(min_nan(-0.0, 0.0).to_bits(), (-0.0_f64).to_bits());
        assert_eq!(min_nan(0.0, 0.0).to_bits(), 0.0_f64.to_bits());
    }
}
