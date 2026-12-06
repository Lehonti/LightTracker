use crate::model::{FrequencyModel, Tuning};
use crate::tables::FAST_TRACKER_PERIODS;

const EIGHTHS_AN_OCTAVE: i64 = 96;
// FAST_TRACKER_PERIODS holds octave 5; octave 0 is 32x higher.
const OCTAVE_ZERO_SCALE: i64 = 32;
// Shift bounds keeping doubled periods within i32.
const LOWEST_OCTAVE: i64 = -16;
const HIGHEST_OCTAVE: i64 = 30;
const SIXTEENTHS: i64 = 16;
// FT2 relocation range C-0..=B-7 in 1/16 semitones.
const RELOCATED_SPAN: i64 = 8 * 12 * 16;
const LINEAR_ENTRIES: i64 = 1936;

// Octave-scaled FT2 eighth period (halves round down).
fn eighth_period(eighth: i64) -> i64 {
    let octave = eighth
        .div_euclid(EIGHTHS_AN_OCTAVE)
        .clamp(LOWEST_OCTAVE, HIGHEST_OCTAVE);
    let within = usize::try_from(eighth.rem_euclid(EIGHTHS_AN_OCTAVE)).unwrap_or(0);
    let entry = FAST_TRACKER_PERIODS.get(within).copied().unwrap_or(907);
    let scaled = i64::from(entry) * OCTAVE_ZERO_SCALE;
    if octave <= 0 {
        scaled << -octave
    } else {
        (scaled + (1_i64 << (octave - 1)) - 1) >> octave
    }
}

// Bit-exact with ft2-clone `amigaPeriodLUT` for indices 0..1919 (1919..1935 are below Amiga's min period 50).
fn mod_filter_entry(index: i64) -> i64 {
    let eighth = index.div_euclid(2);
    if index.rem_euclid(2) == 0 {
        eighth_period(eighth)
    } else {
        (eighth_period(eighth) + eighth_period(eighth + 1)) >> 1
    }
}

fn period_of(entry: i64) -> f64 {
    let held = entry.clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    f64::from(i32::try_from(held).unwrap_or(i32::MAX))
}

pub(super) fn fast_tracker_sixteenth_period(note: i64, finetune: i64) -> f64 {
    period_of(mod_filter_entry(
        note * SIXTEENTHS + finetune.div_euclid(8) + SIXTEENTHS,
    ))
}

fn entry(model: FrequencyModel, index: i64) -> Option<f64> {
    match model {
        FrequencyModel::Period => Some(period_of(mod_filter_entry(index))),
        FrequencyModel::Linear => Some(period_of((LINEAR_ENTRIES - index) * 4)),
        FrequencyModel::Hertz | FrequencyModel::ProTracker => None,
    }
}

pub(super) fn fast_tracker_finetune(note_finetune: Option<i16>, tuning: Tuning) -> i64 {
    note_finetune.map_or_else(
        || match tuning {
            Tuning::Relative { finetune, .. } => i64::from(finetune),
            Tuning::MiddleC { .. } => 0,
        },
        i64::from,
    )
}

// FT2 `period2NotePeriod`: nearest note in C-0..=B-7 at finetune (exact midpoint -> lower note) + offset semitones,
// clamping indices >= RELOCATED_SPAN + 14 to RELOCATED_SPAN + 15.
pub(super) fn fast_tracker_note_period(
    model: FrequencyModel,
    period: f64,
    finetune: i64,
    offset: i64,
) -> f64 {
    if entry(model, 0).is_none() {
        return period;
    }
    let fine = finetune.div_euclid(8) + SIXTEENTHS;
    let mut low = 0_i64;
    let mut high = RELOCATED_SPAN;
    for _ in 0..8 {
        let probe = (((low + high) >> 1) & !15) + fine;
        let half_below = entry(model, (probe - 8).max(0)).unwrap_or(0.0);
        if period >= half_below {
            high = (probe - fine) & !15;
        } else {
            low = (probe - fine) & !15;
        }
    }
    let mut index = low + fine + offset * SIXTEENTHS;
    if index >= RELOCATED_SPAN + 15 - 1 {
        index = RELOCATED_SPAN + SIXTEENTHS - 1;
    }
    entry(model, index).unwrap_or(period)
}

#[cfg(test)]
mod tests {
    use super::{fast_tracker_note_period, fast_tracker_sixteenth_period, mod_filter_entry};
    use crate::model::FrequencyModel;

    // Reference entries from ft2-clone `amigaPeriodLUT`.
    const FAST_TRACKER_ENTRIES: [(i64, i64); 25] = [
        (0, 29_024),
        (1, 28_912),
        (15, 27_488),
        (16, 27_392),
        (207, 13_744),
        (768, 1_814),
        (769, 1_807),
        (784, 1_712),
        (785, 1_706),
        (1_152, 453),
        (1_153, 451),
        (1_159, 441),
        (1_167, 429),
        (1_168, 428),
        (1_344, 227),
        (1_345, 226),
        (1_355, 218),
        (1_500, 129),
        (1_501, 128),
        (1_700, 63),
        (1_701, 62),
        (1_810, 42),
        (1_811, 42),
        (1_917, 29),
        (1_918, 29),
    ];

    #[test]
    fn the_rule_builds_fast_tracker_2s_period_table_where_its_octaves_halves_and_roundings_show() {
        for (index, period) in FAST_TRACKER_ENTRIES {
            assert_eq!(mod_filter_entry(index), period, "entry {index}");
        }
        assert_eq!(mod_filter_entry(1_919), 28);
        assert_eq!(
            fast_tracker_sixteenth_period(48, 0).to_bits(),
            1_712.0_f64.to_bits()
        );
        assert_eq!(
            fast_tracker_sixteenth_period(48, -128).to_bits(),
            1_814.0_f64.to_bits()
        );
        assert_eq!(
            fast_tracker_sixteenth_period(48, 127).to_bits(),
            1_622.0_f64.to_bits()
        );
        assert!(
            fast_tracker_sixteenth_period(i64::from(i32::MIN), i64::from(i32::MIN)).is_finite()
        );
        assert_eq!(
            fast_tracker_sixteenth_period(i64::from(i32::MAX), 0).to_bits(),
            0.0_f64.to_bits()
        );
    }

    #[test]
    fn a_period_relocates_to_the_nearest_note_of_its_finetune_and_steps_from_it() {
        let amiga = FrequencyModel::Period;
        assert_eq!(
            fast_tracker_note_period(amiga, 1_712.0, 0, 0).to_bits(),
            1_712.0_f64.to_bits()
        );
        assert_eq!(
            fast_tracker_note_period(amiga, 1_665.0, 0, 0).to_bits(),
            1_712.0_f64.to_bits()
        );
        assert_eq!(
            fast_tracker_note_period(amiga, 1_664.0, 0, 0).to_bits(),
            1_712.0_f64.to_bits()
        );
        assert_eq!(
            fast_tracker_note_period(amiga, 1_663.0, 0, 0).to_bits(),
            1_616.0_f64.to_bits()
        );
        assert_eq!(
            fast_tracker_note_period(amiga, 1_700.0, 0, 4).to_bits(),
            1_356.0_f64.to_bits()
        );
        let linear = FrequencyModel::Linear;
        assert_eq!(
            fast_tracker_note_period(linear, 4_577.0, 0, 0).to_bits(),
            4_608.0_f64.to_bits()
        );
        assert_eq!(
            fast_tracker_note_period(linear, 4_576.0, 0, 0).to_bits(),
            4_608.0_f64.to_bits()
        );
        assert_eq!(
            fast_tracker_note_period(linear, 4_575.0, 0, 0).to_bits(),
            4_544.0_f64.to_bits()
        );
        assert_eq!(
            fast_tracker_note_period(linear, 4_630.0, -64, 0).to_bits(),
            4_640.0_f64.to_bits()
        );
        assert_eq!(
            fast_tracker_note_period(linear, 1.0, 0, 0).to_bits(),
            1_600.0_f64.to_bits()
        );
        assert_eq!(
            fast_tracker_note_period(FrequencyModel::Hertz, 8_000.5, 0, 0).to_bits(),
            8_000.5_f64.to_bits()
        );
    }
}
