use core::cmp::Ordering;
use core::fmt;

pub const DITHER_SEED: u32 = 0x2f6b_9e1d;

const PCM16_SCALE: f64 = 32_768.0;
const TWO_TO_32: f64 = 4_294_967_296.0;

pub trait Uint32Source {
    fn next_u32(&mut self) -> u32;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedError {
    /// Zero is a fixed point of xorshift32.
    ZeroSeed,
}

impl fmt::Display for SeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroSeed => f.write_str("xorshift32 seed must be in 1..=4294967295 (got 0)"),
        }
    }
}

impl core::error::Error for SeedError {}

/// Marsaglia's xorshift32 generator (2003), period `2^32 - 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Xorshift32 {
    state: u32,
}

impl Xorshift32 {
    /// # Errors
    /// Returns [`SeedError::ZeroSeed`] when `seed == 0`.
    pub const fn new(seed: u32) -> Result<Self, SeedError> {
        if seed == 0 {
            Err(SeedError::ZeroSeed)
        } else {
            Ok(Self { state: seed })
        }
    }

    #[must_use]
    pub const fn default_seed() -> Self {
        Self { state: DITHER_SEED }
    }

    #[must_use]
    pub const fn state(&self) -> u32 {
        self.state
    }

    #[inline]
    fn next_u32(&mut self) -> u32 {
        let mut s = self.state;
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        self.state = s;
        s
    }
}

impl Uint32Source for Xorshift32 {
    #[inline]
    fn next_u32(&mut self) -> u32 {
        Self::next_u32(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuantizeError {
    NonFiniteSample {
        /// Raw IEEE-754 `f32` bits.
        bits: u32,
    },
    SliceBoundsMismatch {
        left_len: usize,
        right_len: usize,
        from: usize,
        count: usize,
        into_left_len: usize,
        into_right_len: usize,
        at: usize,
    },
    InterleaveBoundsMismatch {
        left_len: usize,
        right_len: usize,
        count: usize,
        into_len: usize,
        at: usize,
    },
}

impl fmt::Display for QuantizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonFiniteSample { bits } => {
                write!(f, "sample with bit pattern 0x{bits:08x} is not finite")
            }
            Self::SliceBoundsMismatch {
                left_len,
                right_len,
                from,
                count,
                into_left_len,
                into_right_len,
                at,
            } => write!(
                f,
                "quantize_stereo bounds mismatch: from={from} count={count} in ({left_len}, {right_len}) -> at={at} in ({into_left_len}, {into_right_len})"
            ),
            Self::InterleaveBoundsMismatch {
                left_len,
                right_len,
                count,
                into_len,
                at,
            } => write!(
                f,
                "interleave_little_endian bounds mismatch: count={count} from ({left_len}, {right_len}) -> at={at} in {into_len} bytes"
            ),
        }
    }
}

impl core::error::Error for QuantizeError {}

#[inline]
#[must_use]
fn is_ieee_zero(x: f64) -> bool {
    matches!(x.partial_cmp(&0.0), Some(Ordering::Equal))
}

/// Ties toward `+Infinity`; returns `-0.0` on `[-0.5, -0.0]`.
#[must_use]
pub fn round_half_up(x: f64) -> f64 {
    const TWO_POW_52: f64 = 4_503_599_627_370_496.0;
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

#[expect(
    clippy::as_conversions,
    reason = "rounded is finite and explicitly clamped within i16::MIN..=i16::MAX before integer conversion"
)]
#[inline]
fn clamped_rounded_to_i16(rounded: f64) -> i16 {
    if rounded >= 32_767.0 {
        i16::MAX
    } else if rounded <= -32_768.0 {
        i16::MIN
    } else {
        rounded as i16
    }
}

/// Quantizes one `f32` sample to 16-bit PCM with TPDF dither.
///
/// Draws two `u32` values for every finite sample, then returns `0` undithered for `±0.0`.
///
/// # Errors
/// Returns [`QuantizeError::NonFiniteSample`] for non-finite input without drawing from `random`.
#[inline]
pub fn quantize(sample: f32, random: &mut impl Uint32Source) -> Result<i16, QuantizeError> {
    if !sample.is_finite() {
        return Err(QuantizeError::NonFiniteSample {
            bits: sample.to_bits(),
        });
    }
    let u1 = f64::from(random.next_u32());
    let u2 = f64::from(random.next_u32());
    let dither = (u1 + u2) / TWO_TO_32 - 1.0;
    let s = f64::from(sample);
    if is_ieee_zero(s) {
        return Ok(0);
    }
    let rounded = round_half_up(s * PCM16_SCALE + dither);
    Ok(clamped_rounded_to_i16(rounded))
}

/// Quantizes `count` stereo frames (`from..from + count` -> `at..at + count`), drawing left before right.
///
/// # Errors
/// Returns [`QuantizeError::SliceBoundsMismatch`] on out-of-bounds/overflowing ranges, or
/// [`QuantizeError::NonFiniteSample`] on non-finite input.
#[expect(
    clippy::too_many_arguments,
    reason = "matches the stereo planar source, offset, count, RNG, and destination planar slices contract"
)]
pub fn quantize_stereo(
    left: &[f32],
    right: &[f32],
    from: usize,
    count: usize,
    random: &mut impl Uint32Source,
    into_left: &mut [i16],
    into_right: &mut [i16],
    at: usize,
) -> Result<(), QuantizeError> {
    let bounds_err = QuantizeError::SliceBoundsMismatch {
        left_len: left.len(),
        right_len: right.len(),
        from,
        count,
        into_left_len: into_left.len(),
        into_right_len: into_right.len(),
        at,
    };
    let src_end = from.checked_add(count).ok_or(bounds_err)?;
    let dst_end = at.checked_add(count).ok_or(bounds_err)?;
    let src_l = left.get(from..src_end).ok_or(bounds_err)?;
    let src_r = right.get(from..src_end).ok_or(bounds_err)?;
    let dst_l = into_left.get_mut(at..dst_end).ok_or(bounds_err)?;
    let dst_r = into_right.get_mut(at..dst_end).ok_or(bounds_err)?;

    for (((&sl, &sr), dl), dr) in src_l
        .iter()
        .zip(src_r.iter())
        .zip(dst_l.iter_mut())
        .zip(dst_r.iter_mut())
    {
        *dl = quantize(sl, random)?;
        *dr = quantize(sr, random)?;
    }
    Ok(())
}

/// Interleaves `count` planar 16-bit `(L, R)` frames into `into[at..at + 4 * count]` little-endian.
///
/// # Errors
/// Returns [`QuantizeError::InterleaveBoundsMismatch`] on short slices or `at + 4 * count` overflow.
pub fn interleave_little_endian(
    left: &[i16],
    right: &[i16],
    count: usize,
    into: &mut [u8],
    at: usize,
) -> Result<(), QuantizeError> {
    let bounds_err = QuantizeError::InterleaveBoundsMismatch {
        left_len: left.len(),
        right_len: right.len(),
        count,
        into_len: into.len(),
        at,
    };
    let byte_len = count.checked_mul(4).ok_or(bounds_err)?;
    let dst_end = at.checked_add(byte_len).ok_or(bounds_err)?;
    let src_l = left.get(..count).ok_or(bounds_err)?;
    let src_r = right.get(..count).ok_or(bounds_err)?;
    let dst = into.get_mut(at..dst_end).ok_or(bounds_err)?;

    for ((&l, &r), frame_bytes) in src_l.iter().zip(src_r.iter()).zip(dst.chunks_exact_mut(4)) {
        let lb = l.to_le_bytes();
        let rb = r.to_le_bytes();
        if let [b0, b1, b2, b3] = frame_bytes {
            *b0 = lb[0];
            *b1 = lb[1];
            *b2 = rb[0];
            *b3 = rb[1];
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedPair {
        values: [u32; 2],
        index: usize,
    }

    impl FixedPair {
        const fn new(a: u32, b: u32) -> Self {
            Self {
                values: [a, b],
                index: 0,
            }
        }
    }

    impl Uint32Source for FixedPair {
        fn next_u32(&mut self) -> u32 {
            let v = self.values.get(self.index).copied().unwrap_or(0);
            self.index = self.index.saturating_add(1);
            v
        }
    }

    #[test]
    fn xorshift32_rejects_zero_and_matches_known_draws() -> Result<(), SeedError> {
        assert_eq!(Xorshift32::new(0), Err(SeedError::ZeroSeed));
        let mut rng = Xorshift32::new(DITHER_SEED)?;
        assert_eq!(rng.next_u32(), 3_383_368_041);
        assert_eq!(rng.next_u32(), 3_664_312_682);
        Ok(())
    }

    #[test]
    fn round_half_up_handles_halves_negative_zero_and_predecessor_of_half() {
        assert_eq!(
            round_half_up(0.499_999_999_999_999_94_f64).to_bits(),
            0.0_f64.to_bits()
        );
        assert_eq!(round_half_up(0.5).to_bits(), 1.0_f64.to_bits());
        assert_eq!(round_half_up(-0.5).to_bits(), (-0.0_f64).to_bits());
        assert_eq!(
            round_half_up(-0.500_000_000_000_000_1_f64).to_bits(),
            (-1.0_f64).to_bits()
        );
        assert_eq!(round_half_up(-1.5).to_bits(), (-1.0_f64).to_bits());
        assert_eq!(round_half_up(1.5).to_bits(), 2.0_f64.to_bits());
        assert_eq!(round_half_up(-0.0).to_bits(), (-0.0_f64).to_bits());
        assert_eq!(round_half_up(0.0).to_bits(), 0.0_f64.to_bits());
    }

    #[test]
    fn quantize_negative_zero_advances_rng_by_two_and_returns_zero() -> Result<(), QuantizeError> {
        let mut rng_neg = Xorshift32::default_seed();
        let mut rng_ref = Xorshift32::default_seed();
        assert_eq!(quantize(-0.0_f32, &mut rng_neg)?, 0);
        let _ = rng_ref.next_u32();
        let _ = rng_ref.next_u32();
        assert_eq!(rng_neg.state(), rng_ref.state());
        Ok(())
    }

    #[test]
    fn quantize_refuses_non_finite_without_drawing() {
        let mut rng = Xorshift32::default_seed();
        let before = rng.state();
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(
                quantize(bad, &mut rng),
                Err(QuantizeError::NonFiniteSample {
                    bits: bad.to_bits()
                })
            );
            assert_eq!(rng.state(), before);
        }
    }

    #[test]
    fn quantize_exact_half_ties_toward_positive_infinity() -> Result<(), QuantizeError> {
        let mut pair_zero = FixedPair::new(0x8000_0000, 0x8000_0000);
        let mut pair_neg_half = FixedPair::new(0x4000_0000, 0x4000_0000);
        let mut pair_pos_half = FixedPair::new(0xC000_0000, 0xC000_0000);
        assert_eq!(quantize(-1.0_f32 / 32_768.0_f32, &mut pair_neg_half)?, -1);
        assert_eq!(quantize(-1.0_f32 / 32_768.0_f32, &mut pair_pos_half)?, 0);
        assert_eq!(quantize(-0.5_f32 / 32_768.0_f32, &mut pair_zero)?, 0);
        let mut pair_zero2 = FixedPair::new(0x8000_0000, 0x8000_0000);
        assert_eq!(quantize(0.5_f32 / 32_768.0_f32, &mut pair_zero2)?, 1);
        Ok(())
    }

    #[test]
    fn xorshift32_matches_marsaglia_2003_and_quantize_clips_full_scale()
    -> Result<(), alloc::string::String> {
        let mut marsaglia =
            Xorshift32::new(2_463_534_242).map_err(|err| alloc::format!("seed: {err}"))?;
        assert_eq!(marsaglia.next_u32(), 723_471_715);

        let mut rng = Xorshift32::default_seed();
        let mut saw_min = false;
        let mut saw_min_plus_one = false;
        for _ in 0..1_000 {
            let pos =
                quantize(1.0_f32, &mut rng).map_err(|err| alloc::format!("quantize: {err}"))?;
            assert_eq!(pos, i16::MAX);
            let neg =
                quantize(-1.0_f32, &mut rng).map_err(|err| alloc::format!("quantize: {err}"))?;
            assert!(neg == i16::MIN || neg == i16::MIN + 1);
            saw_min |= neg == i16::MIN;
            saw_min_plus_one |= neg == i16::MIN + 1;
        }
        assert!(saw_min && saw_min_plus_one);
        Ok(())
    }

    #[test]
    fn tpdf_dither_is_unbiased_with_quarter_lsb_squared_variance() -> Result<(), QuantizeError> {
        let mut rng = Xorshift32::default_seed();
        let level = 0.3_f32 / 32_768.0_f32;
        let count = 200_000_u32;
        let mut sum = 0.0_f64;
        let mut squares = 0.0_f64;
        for _ in 0..count {
            let error = f64::from(quantize(level, &mut rng)?) - 0.3;
            sum += error;
            squares += error * error;
        }
        let n = f64::from(count);
        let mean = sum / n;
        let variance = squares / n - mean * mean;
        assert!(mean.abs() < 0.006, "mean error {mean}");
        assert!((variance - 0.25).abs() < 0.004, "error variance {variance}");
        Ok(())
    }

    #[test]
    fn quantize_stereo_and_interleave_are_chunk_invariant_and_little_endian()
    -> Result<(), QuantizeError> {
        let left = [-1.0_f32, -0.5, 0.0, 0.25, 0.75, 1.0];
        let right = [0.5_f32, 0.25, -0.0, -0.25, -0.75, -1.0];
        let mut whole_l = [0_i16; 6];
        let mut whole_r = [0_i16; 6];
        quantize_stereo(
            &left,
            &right,
            0,
            6,
            &mut Xorshift32::default_seed(),
            &mut whole_l,
            &mut whole_r,
            0,
        )?;
        for cut in 0..=6 {
            let mut split_l = [0_i16; 6];
            let mut split_r = [0_i16; 6];
            let mut rng = Xorshift32::default_seed();
            quantize_stereo(
                &left,
                &right,
                0,
                cut,
                &mut rng,
                &mut split_l,
                &mut split_r,
                0,
            )?;
            quantize_stereo(
                &left,
                &right,
                cut,
                6 - cut,
                &mut rng,
                &mut split_l,
                &mut split_r,
                cut,
            )?;
            assert_eq!(split_l, whole_l);
            assert_eq!(split_r, whole_r);
        }
        let mut bytes = [0_u8; 8];
        interleave_little_endian(&[-2, 32_767], &[1, -32_768], 2, &mut bytes, 0)?;
        assert_eq!(bytes, [0xfe, 0xff, 0x01, 0x00, 0xff, 0x7f, 0x00, 0x80]);
        Ok(())
    }
}
