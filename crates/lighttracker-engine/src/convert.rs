const TWO_POW_32: f64 = 4_294_967_296.0;
const TWO_POW_64: f64 = 18_446_744_073_709_551_616.0;

#[inline]
#[must_use]
pub(crate) fn f64_eq(left: f64, right: f64) -> bool {
    matches!(left.partial_cmp(&right), Some(core::cmp::Ordering::Equal))
}

#[cold]
#[expect(
    clippy::as_conversions,
    reason = "wrapped is proven finite and an exact integer in [0.0, 2^32 - 1.0] before u32 conversion"
)]
fn f64_to_u32_slow(x: f64) -> u32 {
    if !x.is_finite() || f64_eq(x, 0.0) {
        return 0;
    }
    let truncated = libm::trunc(x);
    if f64_eq(truncated, 0.0) {
        return 0;
    }
    let int_mod = libm::fmod(truncated, TWO_POW_32);
    let wrapped = if int_mod < 0.0 {
        int_mod + TWO_POW_32
    } else {
        int_mod
    };
    if wrapped >= TWO_POW_32 || f64_eq(wrapped, 0.0) {
        0
    } else {
        wrapped as u32
    }
}

#[expect(
    clippy::as_conversions,
    reason = "for finite x in [0.0, 2^32), trunc(x) lies in 0..=u32::MAX"
)]
#[inline]
#[must_use]
pub(crate) fn f64_to_u32_wrapping(x: f64) -> u32 {
    if (0.0..TWO_POW_32).contains(&x) {
        x as u32
    } else {
        f64_to_u32_slow(x)
    }
}

#[expect(
    clippy::as_conversions,
    reason = "for finite x in (-2^31 - 1.0, 2^31), trunc(x) lies in i32::MIN..=i32::MAX"
)]
#[inline]
#[must_use]
pub(crate) fn f64_to_i32_wrapping(x: f64) -> i32 {
    if x > -2_147_483_649.0 && x < 2_147_483_648.0 {
        x as i32
    } else {
        f64_to_u32_slow(x).cast_signed()
    }
}

#[expect(
    clippy::as_conversions,
    reason = "value is verified finite and in [0.0, 2^64) before truncation to u64"
)]
#[must_use]
pub(crate) fn f64_nonneg_to_u64(value: f64) -> u64 {
    if !value.is_finite() || value <= 0.0 {
        0
    } else if value >= TWO_POW_64 {
        u64::MAX
    } else {
        libm::trunc(value) as u64
    }
}

#[expect(
    clippy::as_conversions,
    reason = "u64 song and engine frame counts convert cleanly to IEEE-754 f64"
)]
#[must_use]
pub(crate) const fn u64_to_f64(value: u64) -> f64 {
    value as f64
}

#[expect(
    clippy::as_conversions,
    reason = "Rust f64 as f32 implements IEEE-754 round-to-nearest-even narrowing"
)]
#[inline]
#[must_use]
pub fn f64_to_f32(x: f64) -> f32 {
    x as f32
}

#[expect(
    clippy::as_conversions,
    reason = "all supported targets are 32-bit wasm32 or 64-bit hosts where u32 widens losslessly to usize"
)]
#[must_use]
pub(crate) const fn u32_to_usize(value: u32) -> usize {
    const {
        assert!(usize::BITS >= u32::BITS);
    }
    value as usize
}

#[expect(
    clippy::as_conversions,
    reason = "all supported targets are 32-bit wasm32 or 64-bit hosts where usize widens losslessly to u64"
)]
#[must_use]
pub(crate) const fn usize_to_u64(value: usize) -> u64 {
    const {
        assert!(usize::BITS <= u64::BITS);
    }
    value as u64
}

#[cfg(test)]
mod tests {
    use super::{
        f64_eq, f64_to_f32, f64_to_i32_wrapping, f64_to_u32_wrapping, u32_to_usize, usize_to_u64,
    };

    #[test]
    fn numeric_conversions_preserve_ieee_and_wrapping_edge_cases() {
        assert!(f64_eq(-0.0, 0.0));
        assert!(!f64_eq(f64::NAN, f64::NAN));
        assert_eq!(f64_to_i32_wrapping(4_503_599_627_370_495.5), -1);
        assert_eq!(f64_to_i32_wrapping(f64::NAN), 0);
        assert_eq!(f64_to_i32_wrapping(f64::INFINITY), 0);
        assert_eq!(f64_to_i32_wrapping(-0.0), 0);
        assert_eq!(f64_to_u32_wrapping(-1.5), 4_294_967_295);
        assert_eq!(f64_to_f32(-0.0).to_bits(), (-0.0_f32).to_bits());
        assert_eq!(u32_to_usize(65_536), 65_536_usize);
        assert_eq!(usize_to_u64(65_536_usize), 65_536_u64);
    }
}
