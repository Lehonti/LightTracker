use core::f64::consts::PI;

use crate::convert::exact_f64_signed as exact;

// fdlibm k_sin.c / k_cos.c coefficients (exact bits for cross-target identity).

const S1: f64 = f64::from_bits(0xbfc5_5555_5555_5549);
const S2: f64 = f64::from_bits(0x3f81_1111_1110_f8a6);
const S3: f64 = f64::from_bits(0xbf2a_01a0_19c1_61d5);
const S4: f64 = f64::from_bits(0x3ec7_1de3_57b1_fe7d);
const S5: f64 = f64::from_bits(0xbe5a_e5e6_8a2b_9ceb);
const S6: f64 = f64::from_bits(0x3de5_d93a_5acf_d57c);

const C1: f64 = f64::from_bits(0x3fa5_5555_5555_554c);
const C2: f64 = f64::from_bits(0xbf56_c16c_16c1_5177);
const C3: f64 = f64::from_bits(0x3efa_01a0_19cb_1590);
const C4: f64 = f64::from_bits(0xbe92_7e4f_809c_52ad);
const C5: f64 = f64::from_bits(0x3e21_ee9e_bdb4_b1c4);
const C6: f64 = f64::from_bits(0xbda8_fae9_be88_38d4);

// Exact f64 integer limit for |4p| and 4q.
const MAX_QUARTER_TURNS: i64 = (1 << 53) - 1;

fn kernel_sin(x: f64) -> f64 {
    let z = x * x;
    let w = z * z;
    let r = S2 + z * (S3 + z * S4) + z * w * (S5 + z * S6);
    let v = z * x;
    x + v * (S1 + z * r)
}

fn kernel_cos(x: f64) -> f64 {
    let z = x * x;
    let w = z * z;
    let r = z * (C1 + z * (C2 + z * C3)) + w * w * (C4 + z * (C5 + z * C6));
    let hz = 0.5 * z;
    let near = 1.0 - hz;
    near + (((1.0 - near) - hz) + z * r)
}

// Returns (sin(pi*p/q), cos(pi*p/q)), or None unless q >= 1 and 4|p|, 4q < 2^53.
#[must_use]
fn sin_cos_pi(p: i64, q: i64) -> Option<(f64, f64)> {
    let quarter_p = p.checked_mul(4)?;
    let turn = q.checked_mul(4)?;
    if q < 1
        || quarter_p.unsigned_abs() > MAX_QUARTER_TURNS.unsigned_abs()
        || turn > MAX_QUARTER_TURNS
    {
        return None;
    }
    let twice = p.checked_mul(2)?.rem_euclid(turn);
    let quadrant = twice / q;
    let j = twice - quadrant * q;
    // Reduce to [0, pi/4] for fdlibm kernels; swap sin/cos above pi/4.
    let near = 2 * j <= q;
    let x = (PI * exact(if near { j } else { q - j })) / exact(2 * q);
    let (sin_phi, cos_phi) = if near {
        (kernel_sin(x), kernel_cos(x))
    } else {
        (kernel_cos(x), kernel_sin(x))
    };
    Some(match quadrant {
        0 => (sin_phi, cos_phi),
        1 => (cos_phi, -sin_phi),
        2 => (-sin_phi, -cos_phi),
        _ => (-cos_phi, sin_phi),
    })
}

#[must_use]
pub(crate) fn cos_pi(p: i64, q: i64) -> f64 {
    sin_cos_pi(p, q).map_or(f64::NAN, |(_, cos)| cos)
}

#[must_use]
pub(crate) fn sin_pi(p: i64, q: i64) -> f64 {
    sin_cos_pi(p, q).map_or(f64::NAN, |(sin, _)| sin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarter_turns_are_exact_and_the_rest_agree_with_libm_to_its_argument_rounding() {
        assert_eq!(cos_pi(0, 1).to_bits(), 1.0_f64.to_bits());
        assert_eq!(cos_pi(1, 1).to_bits(), (-1.0_f64).to_bits());
        assert_eq!(sin_pi(1, 2).to_bits(), 1.0_f64.to_bits());
        assert_eq!(sin_pi(3, 2).to_bits(), (-1.0_f64).to_bits());
        assert!(cos_pi(1, 2).abs() < f64::MIN_POSITIVE);
        for q in 1..200_i64 {
            for p in -2 * q..=2 * q {
                // Reference rounds pi*p/q so error grows with |angle|.
                let angle = PI * exact(p) / exact(q);
                let tolerance = 2.0 * f64::EPSILON * (1.0 + angle.abs());
                let (sin, cos) = sin_cos_pi(p, q).unwrap_or((f64::NAN, f64::NAN));
                assert!((sin - libm::sin(angle)).abs() <= tolerance, "sin {p}/{q}");
                assert!((cos - libm::cos(angle)).abs() <= tolerance, "cos {p}/{q}");
            }
        }
        assert!(sin_cos_pi(1, 0).is_none());
        assert!(sin_cos_pi(i64::MAX / 2, 1).is_none());
    }
}
