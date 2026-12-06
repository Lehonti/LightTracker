// 2^(j/16) for j = 0..15, exact f64 bits for cross-target bit identity.
const SIXTEENTHS: [f64; 16] = [
    f64::from_bits(0x3ff0_0000_0000_0000),
    f64::from_bits(0x3ff0_b558_6cf9_890f),
    f64::from_bits(0x3ff1_72b8_3c7d_517b),
    f64::from_bits(0x3ff2_387a_6e75_6238),
    f64::from_bits(0x3ff3_06fe_0a31_b715),
    f64::from_bits(0x3ff3_dea6_4c12_3422),
    f64::from_bits(0x3ff4_bfda_d536_2a27),
    f64::from_bits(0x3ff5_ab07_dd48_5429),
    f64::from_bits(0x3ff6_a09e_667f_3bcd),
    f64::from_bits(0x3ff7_a114_73eb_0187),
    f64::from_bits(0x3ff8_ace5_422a_a0db),
    f64::from_bits(0x3ff9_c491_82a3_f090),
    f64::from_bits(0x3ffa_e89f_995a_d3ad),
    f64::from_bits(0x3ffc_199b_dd85_529c),
    f64::from_bits(0x3ffd_5818_dcfb_a487),
    f64::from_bits(0x3ffe_a4af_a2a4_90da),
];

const CUBE_ROOT_STEPS: usize = 8;

// Exact-bit 2^(n/16) without libm for cross-target identity.
#[must_use]
pub fn pow2_sixteenths(n: i32) -> f64 {
    let whole = n.div_euclid(16);
    let mut value = usize::try_from(n.rem_euclid(16))
        .ok()
        .and_then(|j| SIXTEENTHS.get(j).copied())
        .unwrap_or(f64::NAN);
    for _ in 0..whole {
        value *= 2.0;
    }
    for _ in whole..0 {
        value *= 0.5;
    }
    value
}

// Deterministic q^(4/3) = q * cbrt(q) via Newton from integer cbrt.
#[must_use]
pub fn pow43(q: u32) -> f64 {
    if q == 0 {
        return 0.0;
    }
    let mut root = 1_u32;
    while (root + 1) * (root + 1) * (root + 1) <= q {
        root += 1;
    }
    let q = f64::from(q);
    let mut y = f64::from(root);
    for _ in 0..CUBE_ROOT_STEPS {
        y -= (y * y * y - q) / (3.0 * y * y);
    }
    q * y
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powers_of_two_and_perfect_cubes_are_exact_and_the_rest_close() {
        assert_eq!(pow2_sixteenths(0).to_bits(), 1.0_f64.to_bits());
        assert_eq!(pow2_sixteenths(-32).to_bits(), 0.25_f64.to_bits());
        assert_eq!(pow2_sixteenths(48).to_bits(), 8.0_f64.to_bits());
        assert_eq!(pow43(8).to_bits(), 16.0_f64.to_bits());
        assert_eq!(pow43(27).to_bits(), 81.0_f64.to_bits());
        for n in -600..600 {
            let exact = libm::exp2(f64::from(n) / 16.0);
            assert!(
                (pow2_sixteenths(n) - exact).abs() <= 2.0 * f64::EPSILON * exact,
                "2^({n}/16)"
            );
        }
        // Compare against q * cbrt(q), not pow(q, 4/3) whose exponent is rounded.
        for q in 1..8207 {
            let reference = f64::from(q) * libm::cbrt(f64::from(q));
            assert!(
                (pow43(q) - reference).abs() <= 3.0 * f64::EPSILON * reference,
                "{q}^(4/3)"
            );
        }
    }
}
