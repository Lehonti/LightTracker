use crate::convert::f64_eq;
use crate::math::{max_nan, min_nan};
use crate::model::LAST_NOTE;
use crate::playback::channel::Channel;

// FAR coarse tempo maps to engine speed at BPM 80 (32 ticks/s); fine tempo scales 128/coarse ticks/s.
const FAR_TEMPO: f64 = 80.0;
const MOST_FINE_TEMPO: i16 = 100;
// A tick is 2.5 / tempo s, so 1/8 s = tempo / 20 ticks.
const EIGHTHS_TICKS_DIVISOR: f64 = 20.0;

fn ticks_a_second(coarse: u32) -> Option<i16> {
    if (1..=15).contains(&coarse) {
        i16::try_from(128 / coarse).ok()
    } else {
        None
    }
}

// FAR Dx/Ex fine tempo: D0/E0 reset to 0; <=0 total resets fine to 0; >=100 total sets fine to 100.
pub(super) fn slid_fine_tempo(fine: i16, coarse: u32, parameter: u8) -> i16 {
    let x = i16::from(parameter & 0x0f);
    let Some(ticks) = ticks_a_second(coarse) else {
        return fine;
    };
    if x == 0 {
        0
    } else if parameter >> 4 == 0x0e {
        let slid = fine.saturating_add(x);
        if ticks.saturating_add(slid) >= MOST_FINE_TEMPO {
            MOST_FINE_TEMPO
        } else {
            slid
        }
    } else {
        let slid = fine.saturating_sub(x);
        if ticks.saturating_add(slid) <= 0 {
            0
        } else {
            slid
        }
    }
}

pub(super) fn far_tempo(coarse: u32, fine: i16) -> Option<f64> {
    let ticks = ticks_a_second(coarse)?;
    let with_fine = ticks.saturating_add(fine);
    (with_fine > 0).then(|| FAR_TEMPO * f64::from(with_fine) / f64::from(ticks))
}

// FAR 3x note-port reaches target in max(1, x) eighths of a second.
pub(super) fn start_note_port(channel: &mut Channel, parameter: u8, tempo: f64) {
    let eighths = f64::from((parameter & 0x0f).max(1));
    let ticks = max_nan(1.0, eighths * tempo / EIGHTHS_TICKS_DIVISOR);
    channel.far_port_step = (channel.target_period - channel.period).abs() / ticks;
}

pub(super) fn slide_note_port(channel: &mut Channel) {
    let step = channel.far_port_step;
    if f64_eq(step, 0.0) {
        return;
    }
    channel.period = if channel.period < channel.target_period {
        min_nan(channel.target_period, channel.period + step)
    } else {
        max_nan(channel.target_period, channel.period - step)
    };
    if f64_eq(channel.period, channel.target_period) {
        channel.far_port_step = 0.0;
    }
}

// FAR 4x retrigger (libxmp_far_retrigger_delay new-tempo mode scaled from 4 FAR interrupts/row to `coarse` ticks/row).
pub(super) fn far_retrig_fires(
    coarse: u32,
    fine: i16,
    parameter: u8,
    note: u8,
    tick_in_row: u32,
) -> bool {
    if tick_in_row == 0 || note == 0 || note > LAST_NOTE {
        return false;
    }
    let x = parameter & 0x0f;
    if x <= 1 {
        return false;
    }
    let Some(ticks) = ticks_a_second(coarse) else {
        return false;
    };
    let total = ticks.saturating_add(fine);
    if total <= 0 {
        return false;
    }
    let raw = total / i16::from(x);
    let delay_far = ((raw >> 2) + 1) >> 1;
    if !(0..=4).contains(&delay_far) {
        return false;
    }
    let interval = ((u32::try_from(delay_far).unwrap_or(0) * coarse + 2) / 4).max(1);
    tick_in_row.is_multiple_of(interval) && tick_in_row / interval < u32::from(x)
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{far_retrig_fires, far_tempo, slid_fine_tempo};

    fn fired_ticks(coarse: u32, fine: i16, param: u8, note: u8) -> Vec<u32> {
        (0..coarse)
            .filter(|&tick| far_retrig_fires(coarse, fine, param, note, tick))
            .collect()
    }

    #[test]
    fn retrigger_needs_a_note_and_param_above_one_and_spaces_within_the_row() {
        assert_eq!(fired_ticks(4, 0, 2, 0), []);
        assert_eq!(fired_ticks(4, 0, 0, 49), []);
        assert_eq!(fired_ticks(4, 0, 1, 49), []);
        assert_eq!(fired_ticks(4, 0, 2, 49), [2]);
        assert_eq!(fired_ticks(4, 0, 3, 49), [1, 2]);
        assert_eq!(fired_ticks(4, 0, 4, 49), [1, 2, 3]);
        assert_eq!(fired_ticks(4, 0, 15, 49), [1, 2, 3]);
        assert_eq!(fired_ticks(2, 0, 4, 49), [1]);
        assert_eq!(
            fired_ticks(2, 0, 2, 49),
            [2].into_iter().filter(|&t| t < 2).collect::<Vec<_>>()
        );
        assert_eq!(fired_ticks(3, 0, 2, 49), [2]);
    }

    #[test]
    fn a_fine_tempo_of_0_keeps_the_tempo_of_80_at_every_coarse_tempo() {
        for coarse in 1..=15 {
            assert_eq!(far_tempo(coarse, 0), Some(80.0));
        }
        assert_eq!(far_tempo(0, 0), None);
        assert_eq!(far_tempo(16, 0), None);
    }

    #[test]
    fn the_fine_tempo_scales_the_ticks_a_second() {
        assert_eq!(far_tempo(4, 8), Some(100.0));
        assert_eq!(far_tempo(1, -127), Some(80.0 / 128.0));
        assert_eq!(far_tempo(4, -32), None);
    }

    #[test]
    fn slides_follow_farandole_composers_bounds() {
        assert_eq!(slid_fine_tempo(0, 4, 0xd3), -3);
        assert_eq!(slid_fine_tempo(-3, 4, 0xe5), 2);
        assert_eq!(slid_fine_tempo(7, 4, 0xd0), 0);
        assert_eq!(slid_fine_tempo(7, 4, 0xe0), 0);
        assert_eq!(slid_fine_tempo(-30, 4, 0xd2), 0);
        assert_eq!(slid_fine_tempo(-29, 4, 0xd2), -31);
        assert_eq!(slid_fine_tempo(60, 4, 0xe8), 100);
        assert_eq!(slid_fine_tempo(60, 4, 0xe7), 67);
        assert_eq!(slid_fine_tempo(5, 16, 0xe1), 5);
    }
}
