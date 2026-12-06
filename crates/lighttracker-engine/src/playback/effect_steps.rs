use crate::convert::f64_to_i32_wrapping;
use crate::math::{floor, max_nan, min_nan};
use crate::tables::{Effect, RetrigVolume};

#[must_use]
pub(super) const fn is_lasting_command(effect: Effect) -> bool {
    matches!(
        effect,
        Effect::FrequencySlideUp
            | Effect::FrequencySlideDown
            | Effect::FrequencyPorta
            | Effect::FrequencyVibrato
            | Effect::BalanceSlide
            | Effect::SlotRetrig
    )
}

#[must_use]
pub(super) fn far_retrig_interval(x: u8) -> u8 {
    let interval = 6_u16 / (u16::from(x) + 1) + 1;
    u8::try_from(interval).unwrap_or(1)
}

#[must_use]
pub const fn retrig_volume_of(nibble: u8) -> RetrigVolume {
    debug_assert!(nibble < 16);
    if let Some(change) = RetrigVolume::from_nibble(nibble & 0x0f) {
        change
    } else {
        RetrigVolume::None
    }
}

// Unclamped; caller clamps to 0.0..=64.0.
#[must_use]
pub(super) fn retrig_volume(volume: f64, change: RetrigVolume) -> f64 {
    match change {
        RetrigVolume::None => volume,
        RetrigVolume::Unchanged => volume,
        RetrigVolume::Down1 => volume - 1.0,
        RetrigVolume::Down2 => volume - 2.0,
        RetrigVolume::Down4 => volume - 4.0,
        RetrigVolume::Down8 => volume - 8.0,
        RetrigVolume::Down16 => volume - 16.0,
        RetrigVolume::TwoThirds => floor((volume * 2.0) / 3.0),
        RetrigVolume::Half => f64::from(f64_to_i32_wrapping(volume) >> 1),
        RetrigVolume::Up1 => volume + 1.0,
        RetrigVolume::Up2 => volume + 2.0,
        RetrigVolume::Up4 => volume + 4.0,
        RetrigVolume::Up8 => volume + 8.0,
        RetrigVolume::Up16 => volume + 16.0,
        RetrigVolume::ThreeHalves => floor((volume * 3.0) / 2.0),
        RetrigVolume::Double => volume * 2.0,
    }
}

// Unclamped; caller clamps to 0.0..=64.0.
#[must_use]
pub(super) fn scream_retrig_volume(volume: f64, change: RetrigVolume) -> f64 {
    match change {
        RetrigVolume::TwoThirds => floor((volume * 10.0) / 16.0),
        RetrigVolume::ThreeHalves => floor((volume * 24.0) / 16.0),
        RetrigVolume::None
        | RetrigVolume::Unchanged
        | RetrigVolume::Down1
        | RetrigVolume::Down2
        | RetrigVolume::Down4
        | RetrigVolume::Down8
        | RetrigVolume::Down16
        | RetrigVolume::Half
        | RetrigVolume::Up1
        | RetrigVolume::Up2
        | RetrigVolume::Up4
        | RetrigVolume::Up8
        | RetrigVolume::Up16
        | RetrigVolume::Double => retrig_volume(volume, change),
    }
}

#[must_use]
pub(super) fn volume_slide_with_fine(
    volume: f64,
    parameter: u16,
    is_first_tick: bool,
    every_tick: bool,
) -> f64 {
    let up = parameter >> 4;
    let down = parameter & 0x0f;
    if down == 15 && up != 0 {
        return if is_first_tick {
            min_nan(64.0, volume + f64::from(up))
        } else {
            volume
        };
    }
    if up == 15 && down != 0 {
        return if is_first_tick {
            max_nan(0.0, volume - f64::from(down))
        } else {
            volume
        };
    }
    if is_first_tick && !every_tick && down != 15 && up != 15 {
        return volume;
    }
    if down != 0 {
        max_nan(0.0, volume - f64::from(down))
    } else {
        min_nan(64.0, volume + f64::from(up))
    }
}

#[must_use]
pub(super) fn porta_with_fine_step(parameter: u8, is_first_tick: bool) -> u16 {
    if parameter >= 0xf0 {
        if is_first_tick {
            u16::from(parameter & 0x0f) * 4
        } else {
            0
        }
    } else if parameter >= 0xe0 {
        if is_first_tick {
            u16::from(parameter & 0x0f)
        } else {
            0
        }
    } else if is_first_tick {
        0
    } else {
        u16::from(parameter) * 4
    }
}

#[must_use]
pub(super) fn global_volume_slide_with_fine(
    volume: f64,
    parameter: u8,
    is_first_tick: bool,
) -> f64 {
    let up = parameter >> 4;
    let down = parameter & 0x0f;
    if down == 15 && up != 0 {
        return if is_first_tick {
            min_nan(64.0, volume + f64::from(up))
        } else {
            volume
        };
    }
    if up == 15 && down != 0 {
        return if is_first_tick {
            max_nan(0.0, volume - f64::from(down))
        } else {
            volume
        };
    }
    if is_first_tick {
        return volume;
    }
    if up != 0 {
        min_nan(64.0, volume + f64::from(up))
    } else {
        max_nan(0.0, volume - f64::from(down))
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{
        far_retrig_interval, global_volume_slide_with_fine, is_lasting_command,
        porta_with_fine_step, retrig_volume, retrig_volume_of, scream_retrig_volume,
        volume_slide_with_fine,
    };
    use crate::tables::{Effect, RetrigVolume};

    #[test]
    fn retrig_slides_command_sets_and_lasting_codes_match_hand_worked_laws() {
        let from_48: [(u8, RetrigVolume, f64); 16] = [
            (0, RetrigVolume::None, 48.0),
            (1, RetrigVolume::Down1, 47.0),
            (2, RetrigVolume::Down2, 46.0),
            (3, RetrigVolume::Down4, 44.0),
            (4, RetrigVolume::Down8, 40.0),
            (5, RetrigVolume::Down16, 32.0),
            (6, RetrigVolume::TwoThirds, 32.0),
            (7, RetrigVolume::Half, 24.0),
            (8, RetrigVolume::Unchanged, 48.0),
            (9, RetrigVolume::Up1, 49.0),
            (10, RetrigVolume::Up2, 50.0),
            (11, RetrigVolume::Up4, 52.0),
            (12, RetrigVolume::Up8, 56.0),
            (13, RetrigVolume::Up16, 64.0),
            (14, RetrigVolume::ThreeHalves, 72.0),
            (15, RetrigVolume::Double, 96.0),
        ];
        for (nibble, expected_change, expected_vol) in from_48 {
            let change = retrig_volume_of(nibble);
            assert_eq!(change, expected_change);
            assert_eq!(
                retrig_volume(48.0, change).to_bits(),
                expected_vol.to_bits()
            );
            if !matches!(change, RetrigVolume::TwoThirds | RetrigVolume::ThreeHalves) {
                assert_eq!(
                    scream_retrig_volume(48.0, change).to_bits(),
                    retrig_volume(48.0, change).to_bits()
                );
            }
        }
        assert_eq!(
            retrig_volume(63.75, RetrigVolume::Half).to_bits(),
            31.0_f64.to_bits()
        );
        assert_eq!(
            scream_retrig_volume(48.0, RetrigVolume::TwoThirds).to_bits(),
            30.0_f64.to_bits()
        );
        assert_eq!(
            scream_retrig_volume(48.0, RetrigVolume::ThreeHalves).to_bits(),
            72.0_f64.to_bits()
        );
        assert_eq!(
            scream_retrig_volume(33.0, RetrigVolume::TwoThirds).to_bits(),
            20.0_f64.to_bits()
        );

        let dxy_from_32: [(u16, f64, f64, f64); 8] = [
            (0x04, 32.0, 28.0, 28.0),
            (0x40, 32.0, 36.0, 36.0),
            (0x44, 32.0, 28.0, 28.0),
            (0x0f, 17.0, 17.0, 17.0),
            (0xf0, 47.0, 47.0, 47.0),
            (0xf4, 28.0, 32.0, 28.0),
            (0x4f, 36.0, 32.0, 36.0),
            (0xff, 47.0, 32.0, 47.0),
        ];
        for (param, first, later, fast_first) in dxy_from_32 {
            assert_eq!(
                volume_slide_with_fine(32.0, param, true, false).to_bits(),
                first.to_bits()
            );
            assert_eq!(
                volume_slide_with_fine(32.0, param, false, false).to_bits(),
                later.to_bits()
            );
            assert_eq!(
                volume_slide_with_fine(32.0, param, true, true).to_bits(),
                fast_first.to_bits()
            );
            assert_eq!(
                volume_slide_with_fine(32.0, param, false, true).to_bits(),
                later.to_bits()
            );
        }
        assert_eq!(
            volume_slide_with_fine(10.0, 0x0f, false, false).to_bits(),
            0.0_f64.to_bits()
        );
        assert_eq!(
            volume_slide_with_fine(60.0, 0xf0, false, false).to_bits(),
            64.0_f64.to_bits()
        );
        assert_eq!(
            volume_slide_with_fine(-0.0, 0x00, false, false).to_bits(),
            0.0_f64.to_bits()
        );

        let porta_cases: [(u8, u16, u16); 7] = [
            (0x20, 0, 128),
            (0x01, 0, 4),
            (0xdf, 0, 0xdf * 4),
            (0xf3, 12, 0),
            (0xe3, 3, 0),
            (0xf0, 0, 0),
            (0xe0, 0, 0),
        ];
        for (param, first, later) in porta_cases {
            assert_eq!(porta_with_fine_step(param, true), first);
            assert_eq!(porta_with_fine_step(param, false), later);
        }

        let wxy_cases: [(u8, f64, f64); 6] = [
            (0x04, 32.0, 28.0),
            (0x40, 32.0, 36.0),
            (0x44, 32.0, 36.0),
            (0x4f, 36.0, 32.0),
            (0xf4, 28.0, 32.0),
            (0x0f, 32.0, 17.0),
        ];
        for (param, first, later) in wxy_cases {
            assert_eq!(
                global_volume_slide_with_fine(32.0, param, true).to_bits(),
                first.to_bits()
            );
            assert_eq!(
                global_volume_slide_with_fine(32.0, param, false).to_bits(),
                later.to_bits()
            );
        }
        assert_eq!(
            global_volume_slide_with_fine(60.0, 0x80, false).to_bits(),
            64.0_f64.to_bits()
        );
        assert_eq!(
            global_volume_slide_with_fine(3.0, 0x08, false).to_bits(),
            0.0_f64.to_bits()
        );

        let far_intervals: Vec<u8> = (0_u8..16).map(far_retrig_interval).collect();
        assert_eq!(
            far_intervals,
            [7, 4, 3, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1]
        );
        assert_eq!(far_retrig_interval(255), 1);

        let mut lasting = Vec::new();
        for byte in 0_u8..=255_u8 {
            if let Some(eff) = Effect::from_byte(byte)
                && is_lasting_command(eff)
            {
                lasting.push(eff);
            }
        }
        assert_eq!(
            lasting,
            [
                Effect::FrequencySlideUp,
                Effect::FrequencySlideDown,
                Effect::FrequencyPorta,
                Effect::FrequencyVibrato,
                Effect::BalanceSlide,
                Effect::SlotRetrig,
            ]
        );
    }
}
