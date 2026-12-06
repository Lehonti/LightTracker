use crate::playback::impulse::tables::{
    FINE_LINEAR_SLIDE_DOWN, FINE_LINEAR_SLIDE_UP, LINEAR_SLIDE_DOWN, LINEAR_SLIDE_UP, SINE,
};

pub(super) const LAST_NOTE: u8 = 120;
// Amiga clock for period slides (`1712 * 8363`).
const HARDWARE_CLOCK: i64 = 14_317_456;
// Max linear slide in 64ths of a semitone.
const MOST_LINEAR_SLIDE: u32 = 1020;

fn table(entries: &[u32], index: usize) -> i64 {
    i64::from(entries.get(index).copied().unwrap_or(65_536))
}

fn muldivr(a: i64, b: i64, c: i64) -> i64 {
    a.saturating_mul(b).saturating_add(c / 2) / c
}

// `note` is 1..=120; result in Hz, capped at `i32::MAX`.
pub(super) fn note_frequency(note: u8, c5_speed: u32) -> i64 {
    let index = u32::from(note.clamp(1, LAST_NOTE) - 1);
    let (octave, semitone) = (index / 12, index % 12);
    let up = u64::from(
        LINEAR_SLIDE_UP
            .get(usize::try_from(semitone * 16).unwrap_or(0))
            .copied()
            .unwrap_or(65_536),
    );
    let product = u64::from(c5_speed).saturating_mul(up << octave) >> 21;
    i64::try_from(product)
        .unwrap_or(i64::MAX)
        .min(i64::from(i32::MAX))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Slid {
    To(i64),
    // Amiga slide up drove period to <= 0: tone porta clamps to target, other slides cut.
    PastTop,
}

// `amount`: 64ths of a semitone (linear) or Amiga period units (non-linear); positive slides up; result >= 1 Hz.
pub(super) fn slide(frequency: i64, amount: i32, linear: bool) -> Slid {
    if frequency == 0 || amount == 0 {
        return Slid::To(frequency);
    }
    let slid = if linear {
        let steps = amount.unsigned_abs().min(MOST_LINEAR_SLIDE);
        let up = amount > 0;
        let multiplier = match (steps < 16, up) {
            (true, true) => table(&FINE_LINEAR_SLIDE_UP, usize::try_from(steps).unwrap_or(0)),
            (true, false) => table(&FINE_LINEAR_SLIDE_DOWN, usize::try_from(steps).unwrap_or(0)),
            (false, true) => table(&LINEAR_SLIDE_UP, usize::try_from(steps / 4).unwrap_or(0)),
            (false, false) => table(&LINEAR_SLIDE_DOWN, usize::try_from(steps / 4).unwrap_or(0)),
        };
        let moved = muldivr(frequency, multiplier, 65_536);
        if moved != frequency {
            moved
        } else if up {
            frequency + 1
        } else if frequency > 1 {
            frequency - 1
        } else {
            frequency
        }
    } else if amount < 0 {
        let span = frequency
            .saturating_mul(i64::from(amount.unsigned_abs()))
            .saturating_add(HARDWARE_CLOCK);
        HARDWARE_CLOCK.saturating_mul(frequency) / span
    } else {
        let divisor = HARDWARE_CLOCK - frequency.saturating_mul(i64::from(amount));
        if divisor <= 0 {
            return Slid::PastTop;
        }
        HARDWARE_CLOCK.saturating_mul(frequency) / divisor
    };
    Slid::To(slid.max(1))
}

// xorshift32: top `bits` bits centered around 0.
fn random(seed: &mut u32, bits: u32) -> i32 {
    let mut state = *seed;
    state ^= state << 13;
    state ^= state >> 17;
    state ^= state << 5;
    *seed = state;
    let top = state >> (32 - bits);
    i32::try_from(top).unwrap_or(0) - (1 << (bits - 1))
}

pub(super) fn random_swing(seed: &mut u32) -> i32 {
    random(seed, 8)
}

pub(super) const RANDOM_WAVE: u8 = 3;

// 0 sine, 1 ramp down, 2 square (0 or 64), 3 random; output in -64..=64.
pub(super) fn wave(kind: u8, position: u8, seed: &mut u32) -> i32 {
    match kind & 3 {
        0 => i32::from(SINE.get(usize::from(position)).copied().unwrap_or(0)),
        1 => 64 - (i32::from(position) + 1) / 2,
        2 => {
            if position < 128 {
                64
            } else {
                0
            }
        }
        _ => random(seed, 7),
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{Slid, note_frequency, slide, wave};
    use crate::convert::f64_to_i32_wrapping;
    use crate::math::{floor, pow, sin};
    use crate::playback::impulse::tables::{
        FINE_LINEAR_SLIDE_DOWN, FINE_LINEAR_SLIDE_UP, LINEAR_SLIDE_DOWN, LINEAR_SLIDE_UP, SINE,
    };

    fn rounded(value: f64) -> i64 {
        i64::from(f64_to_i32_wrapping(floor(value + 0.5)))
    }

    #[test]
    fn the_tables_are_their_formulas_but_for_impulse_trackers_three_fine_entries() {
        for (index, (&up, &down)) in LINEAR_SLIDE_UP.iter().zip(&LINEAR_SLIDE_DOWN).enumerate() {
            let steps = f64::from(u32::try_from(index).unwrap_or(0));
            assert_eq!(i64::from(up), rounded(65_536.0 * pow(2.0, steps / 192.0)));
            assert_eq!(
                i64::from(down),
                rounded(65_536.0 * pow(2.0, -steps / 192.0))
            );
        }
        for (index, (&up, &down)) in FINE_LINEAR_SLIDE_UP
            .iter()
            .zip(&FINE_LINEAR_SLIDE_DOWN)
            .enumerate()
        {
            let steps = f64::from(u32::try_from(index).unwrap_or(0));
            assert_eq!(i64::from(up), rounded(65_536.0 * pow(2.0, steps / 768.0)));
            let formula = rounded(65_536.0 * pow(2.0, -steps / 768.0));
            let kept = match index {
                0 => 65_535,
                11 => 64_888,
                15 => 64_645,
                _ => formula,
            };
            assert_eq!(i64::from(down), kept, "fine down {index}");
        }
        let sines: Vec<i64> = (0..256_u32)
            .map(|i| rounded(64.0 * sin(2.0 * core::f64::consts::PI * f64::from(i) / 256.0)))
            .collect();
        assert_eq!(
            SINE.iter().map(|&s| i64::from(s)).collect::<Vec<_>>(),
            sines
        );
    }

    #[test]
    fn a_note_plays_its_sample_c5_speed_scaled_by_octaves_and_semitones() {
        assert_eq!(note_frequency(61, 8_363), 8_363);
        assert_eq!(note_frequency(73, 8_363), 16_726);
        assert_eq!(note_frequency(49, 8_363), 4_181);
        assert_eq!(note_frequency(62, 44_100), 44_100 * 69_433 / 65_536);
        assert_eq!(note_frequency(1, 8_363), 261);
        assert_eq!(note_frequency(255, 4_000_000_000), i64::from(i32::MAX));
    }

    #[test]
    fn slides_move_by_the_tables_or_hardware_periods_and_never_stand_still() {
        assert_eq!(slide(8_363, 64, true), Slid::To(8_860));
        assert_eq!(slide(8_363, -64, true), Slid::To(7_894));
        assert_eq!(slide(8_363, 1, true), Slid::To(8_371));
        assert_eq!(slide(100, 1, true), Slid::To(101));
        assert_eq!(slide(1, -1, true), Slid::To(1));
        assert_eq!(slide(8_363, 0, true), Slid::To(8_363));
        assert_eq!(slide(0, 64, true), Slid::To(0));
        assert_eq!(slide(8_363, -4, false), Slid::To(8_343));
        assert_eq!(slide(8_363, 4, false), Slid::To(8_382));
        assert_eq!(slide(8_000_000, 4, false), Slid::PastTop);
        let mut seed = 1_u32;
        assert_eq!(
            (0..=255_u8)
                .map(|p| wave(2, p, &mut seed))
                .filter(|&w| w == 64)
                .count(),
            128
        );
        assert_eq!(wave(1, 0, &mut seed), 64);
        assert_eq!(wave(1, 255, &mut seed), -64);
        assert!((0..1000).all(|_| (-64..=63).contains(&wave(3, 0, &mut seed))));
    }
}
