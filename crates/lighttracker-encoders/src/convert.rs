#[expect(
    clippy::as_conversions,
    reason = "callers pass counts and sums below 2^53, which f64 holds exactly"
)]
#[must_use]
pub(crate) const fn exact_f64(value: u64) -> f64 {
    value as f64
}

#[must_use]
pub(crate) const fn exact_f64_signed(value: i64) -> f64 {
    let magnitude = exact_f64(value.unsigned_abs());
    if value < 0 { -magnitude } else { magnitude }
}

#[expect(
    clippy::as_conversions,
    reason = "the value is a whole number; `as` saturates and maps NaN to 0"
)]
#[must_use]
pub(crate) const fn whole_i64(value: f64) -> i64 {
    value as i64
}

// `x >= 1`; returns 0 out of range.
#[must_use]
pub(crate) fn floor_log2_index(x: f64) -> u32 {
    u32::try_from(whole_i64(libm::floor(libm::log2(x)))).unwrap_or(0)
}

#[must_use]
pub(crate) fn max_nan(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if b > a {
        b
    } else {
        a
    }
}

#[must_use]
pub(crate) fn min_nan(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if b < a {
        b
    } else {
        a
    }
}
