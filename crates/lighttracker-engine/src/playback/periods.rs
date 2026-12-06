use crate::math::{floor, log2, max_nan, min_nan, pow, trunc};
use crate::model::{
    CommandsSet, FrequencyModel, MIDDLE_C_RATE, MiddleCNotes, PeriodLimits, PlaybackRules,
    RandomWaveRule, RelativeNotes, SampleFinetune, Tuning,
};
use crate::playback::fast_tracker_periods::fast_tracker_sixteenth_period;
use crate::playback::waveforms::{table_wave_value_ruled, wave_value_ruled};
use crate::tables::{
    FAST_TRACKER_PERIODS, PROTRACKER_PERIODS, PROTRACKER_TUNED_PERIODS,
    SCREAM_TRACKER_FINETUNE_RATES, SCREAM_TRACKER_PERIODS,
};

// 16.16 fixed-point semitone ratios (`round(65536 * 2^(s / 12))`) for hertz-model note pitches.
const SEMITONE_RATIOS: [u32; 12] = [
    65_536, 69_433, 73_562, 77_936, 82_570, 87_480, 92_682, 98_193, 104_032, 110_218, 116_772,
    123_715,
];

const FAST_TRACKER_C: i64 = 8;
const FAST_TRACKER_OCTAVE: i64 = 96;
const PAL_CLOCK_TIMES_4: f64 = 14_187_580.0;
const HERTZ_PER_UNIT: f64 = 36_318.0;
const HERTZ_UNIT_DIVISOR: f64 = 1024.0;

#[derive(Clone, Copy)]
struct PeriodBounds {
    min: f64,
    max: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NoteRules {
    pub periods: FrequencyModel,
    pub middle_c_notes: MiddleCNotes,
    pub relative_notes: RelativeNotes,
    pub sample_finetune: SampleFinetune,
}

impl NoteRules {
    #[must_use]
    pub(super) const fn from_rules(rules: &PlaybackRules) -> Self {
        Self {
            periods: rules.periods,
            middle_c_notes: rules.middle_c_notes,
            relative_notes: rules.relative_notes,
            sample_finetune: rules.sample_finetune,
        }
    }
}

/// Vibrato depth scale relative to standard `Hxy` (`Full` = 1x, `Half` = 1/2x, `Quarter` = 1/4x).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VibratoShare {
    Full,
    Half,
    Quarter,
}

impl VibratoShare {
    const fn quarters(self) -> f64 {
        match self {
            Self::Full => 4.0,
            Self::Half => 2.0,
            Self::Quarter => 1.0,
        }
    }
}

#[expect(
    clippy::as_conversions,
    reason = "bounded i64 note/octave/finetune sums stay well inside IEEE-754 53-bit exact integer range"
)]
const fn exact_i64_to_f64(value: i64) -> f64 {
    value as f64
}

fn fast_tracker_entry(index: i64) -> f64 {
    if let Ok(k) = usize::try_from(index)
        && let Some(&within) = FAST_TRACKER_PERIODS.get(k)
    {
        return f64::from(within);
    }
    let shifted = index - FAST_TRACKER_C;
    let octaves = shifted.div_euclid(FAST_TRACKER_OCTAVE);
    let folded =
        usize::try_from(shifted.rem_euclid(FAST_TRACKER_OCTAVE) + FAST_TRACKER_C).unwrap_or(8);
    let entry = FAST_TRACKER_PERIODS.get(folded).copied().unwrap_or(856);
    f64::from(entry) / pow(2.0, exact_i64_to_f64(octaves))
}

fn fast_tracker_table_period(note: i64, finetune: i64, clamped: bool) -> f64 {
    let octave = note.div_euclid(12);
    let semi = note.rem_euclid(12);
    let index = semi * 8 + (finetune / 16) + FAST_TRACKER_C;
    let next = if finetune < 0 { index - 1 } else { index + 1 };
    let weight_u64 = finetune.unsigned_abs() % 16;
    let weight = f64::from(u8::try_from(weight_u64).unwrap_or(0));
    let entry = |idx: i64| {
        if clamped {
            let last = i64::try_from(FAST_TRACKER_PERIODS.len().saturating_sub(1)).unwrap_or(0);
            let k = usize::try_from(idx.clamp(0, last)).unwrap_or(0);
            f64::from(FAST_TRACKER_PERIODS.get(k).copied().unwrap_or(856))
        } else {
            fast_tracker_entry(idx)
        }
    };
    let weighed = entry(index) * (16.0 - weight) + entry(next) * weight;
    floor((weighed * 2.0) / pow(2.0, exact_i64_to_f64(octave)))
}

fn pro_tracker_period(note: i64, finetune: i64) -> f64 {
    let row = usize::try_from(finetune.div_euclid(16) & 15).unwrap_or(0);
    let counted = (note + 12).max(0);
    if row == 0
        && let Ok(idx) = usize::try_from(counted - 24)
        && let Some(&plain) = PROTRACKER_PERIODS.get(idx)
    {
        return f64::from(u32::from(plain) * 4);
    }
    let semi = usize::try_from(counted.rem_euclid(12)).unwrap_or(0);
    let tuned = PROTRACKER_TUNED_PERIODS
        .get(row)
        .and_then(|r| r.get(semi))
        .copied()
        .unwrap_or(1712);
    let oct = counted / 12;
    floor((f64::from(tuned) * 32.0) / pow(2.0, exact_i64_to_f64(oct)))
}

fn note_period_i64(model: FrequencyModel, note: i64, finetune: i64) -> f64 {
    let note_f64 = exact_i64_to_f64(note);
    let finetune_f64 = exact_i64_to_f64(finetune);
    match model {
        FrequencyModel::Linear => (7680.0 - note_f64 * 64.0) - finetune_f64 / 2.0,
        FrequencyModel::Period => {
            1712.0 * pow(2.0, -((note_f64 - 48.0) + finetune_f64 / 128.0) / 12.0)
        }
        FrequencyModel::ProTracker => pro_tracker_period(note, finetune),
        FrequencyModel::Hertz => {
            f64::from(MIDDLE_C_RATE) * pow(2.0, ((note_f64 - 48.0) + finetune_f64 / 128.0) / 12.0)
        }
    }
}

/// Computes the period of `note` (semitones from C-0, C-4 = 48) at `finetune` (`1/128` semitones).
#[must_use]
pub fn note_period(model: FrequencyModel, note: i32, finetune: i32) -> f64 {
    note_period_i64(model, i64::from(note), i64::from(finetune))
}

fn hertz_of_note(note: i32, rate: f64) -> f64 {
    let note_i64 = i64::from(note);
    let octave = note_i64.div_euclid(12);
    let semi = usize::try_from(note_i64.rem_euclid(12)).unwrap_or(0);
    let ratio = SEMITONE_RATIOS.get(semi).copied().unwrap_or(65_536);
    floor((rate * f64::from(ratio) * pow(2.0, exact_i64_to_f64(octave + 1))) / pow(2.0, 21.0))
}

/// Period of `note` for a sample whose C-4 plays at `rate` Hz.
#[must_use]
pub fn middle_c_period(model: FrequencyModel, note: i32, rate: f64) -> f64 {
    match model {
        FrequencyModel::Linear => {
            note_period(FrequencyModel::Linear, note, 0)
                - 768.0 * log2(rate / f64::from(MIDDLE_C_RATE))
        }
        FrequencyModel::Period => {
            let note_i64 = i64::from(note);
            let octave = note_i64.div_euclid(12);
            let semi = usize::try_from(note_i64.rem_euclid(12)).unwrap_or(0);
            let semitone = SCREAM_TRACKER_PERIODS.get(semi).copied().unwrap_or(1712);
            floor(
                (f64::from(MIDDLE_C_RATE) * 16.0 * f64::from(semitone))
                    / (rate * pow(2.0, exact_i64_to_f64(octave))),
            )
        }
        FrequencyModel::ProTracker => {
            PAL_CLOCK_TIMES_4 / (rate * pow(2.0, (f64::from(note) - 48.0) / 12.0))
        }
        FrequencyModel::Hertz => hertz_of_note(note, rate),
    }
}

/// Returns `period` after a pitch slide of `units` (positive lowers pitch).
#[must_use]
pub fn slid_period(model: FrequencyModel, period: f64, units: f64) -> f64 {
    match model {
        FrequencyModel::Linear | FrequencyModel::Period | FrequencyModel::ProTracker => {
            period + units
        }
        FrequencyModel::Hertz => period - slide_step(model, units),
    }
}

/// Returns `period` modulated by vibrato at `position` (`0..=255`), `depth`, and `share`.
#[cfg(any(test, feature = "test-api"))]
#[must_use]
pub fn vibrato_period(
    model: FrequencyModel,
    period: f64,
    control: u8,
    position: u8,
    depth: u8,
    share: VibratoShare,
    commands: CommandsSet,
) -> f64 {
    vibrato_period_ruled(
        model,
        period,
        control,
        position,
        depth,
        share,
        commands,
        RandomWaveRule::ByCommands,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "matches vibrato_period with the closed RandomWaveRule axis"
)]
#[must_use]
pub(super) fn vibrato_period_ruled(
    model: FrequencyModel,
    period: f64,
    control: u8,
    position: u8,
    depth: u8,
    share: VibratoShare,
    commands: CommandsSet,
    random_wave: RandomWaveRule,
) -> f64 {
    let quarters = share.quarters();
    match model {
        FrequencyModel::Linear | FrequencyModel::Period | FrequencyModel::ProTracker => {
            period
                + (wave_value_ruled(control, position, commands, random_wave)
                    * f64::from(depth)
                    * quarters)
                    / 128.0
        }
        FrequencyModel::Hertz => {
            let raised = trunc(
                (-table_wave_value_ruled(control, position, commands, random_wave)
                    * f64::from(depth)
                    * quarters)
                    / 64.0,
            );
            slid_period(model, period, -raised)
        }
    }
}

/// Whether an ST3 slide leaving `period` cuts the voice (`period < 1.0` outside `Hertz`).
#[must_use]
pub fn slide_cuts(model: FrequencyModel, period: f64) -> bool {
    match model {
        FrequencyModel::Linear | FrequencyModel::Period | FrequencyModel::ProTracker => {
            period < 1.0
        }
        FrequencyModel::Hertz => false,
    }
}

/// Converts slide `units` into model period/Hz step units.
#[must_use]
pub fn slide_step(model: FrequencyModel, units: f64) -> f64 {
    match model {
        FrequencyModel::Linear | FrequencyModel::Period | FrequencyModel::ProTracker => units,
        FrequencyModel::Hertz => trunc((units * HERTZ_PER_UNIT) / HERTZ_UNIT_DIVISOR),
    }
}

/// ST3 middle-C rate (Hz) for `S2x` finetune nibble `nibble & 0x0f`.
#[must_use]
pub fn finetune_rate(nibble: u8) -> u16 {
    SCREAM_TRACKER_FINETUNE_RATES
        .get(usize::from(nibble & 0x0f))
        .copied()
        .unwrap_or(8_363)
}

/// Playback sample rate (Hz) for `period` under `model`.
#[must_use]
pub fn period_frequency(model: FrequencyModel, period: f64) -> f64 {
    match model {
        FrequencyModel::Linear => 8363.0 * pow(2.0, (4608.0 - period) / 768.0),
        FrequencyModel::Period => (8363.0 * 1712.0) / max_nan(period, 1.0),
        FrequencyModel::ProTracker => PAL_CLOCK_TIMES_4 / max_nan(period, 1.0),
        FrequencyModel::Hertz => period,
    }
}

fn period_of_rate(model: FrequencyModel, rate: f64) -> f64 {
    match model {
        FrequencyModel::Linear => 4608.0 - 768.0 * log2(rate / f64::from(MIDDLE_C_RATE)),
        FrequencyModel::Period => (f64::from(MIDDLE_C_RATE) * 1712.0) / rate,
        FrequencyModel::ProTracker => PAL_CLOCK_TIMES_4 / rate,
        FrequencyModel::Hertz => rate,
    }
}

fn sample_finetune_of(rule: SampleFinetune, finetune: i32) -> i64 {
    let ft = i64::from(finetune);
    match rule {
        SampleFinetune::AllBits => ft,
        SampleFinetune::FastTracker => ft.div_euclid(8) * 8,
    }
}

fn relative_note_period_i64(rules: NoteRules, note: i64, relative_note: i64, finetune: i64) -> f64 {
    if !matches!(rules.periods, FrequencyModel::Period) {
        return note_period_i64(rules.periods, note + relative_note, finetune);
    }
    match rules.relative_notes {
        RelativeNotes::Exact => note_period_i64(rules.periods, note + relative_note, finetune),
        RelativeNotes::FastTrackerTable => {
            fast_tracker_table_period(note, relative_note * 128 + finetune, false)
        }
        RelativeNotes::FastTrackerSixteenths => {
            fast_tracker_sixteenth_period(note + relative_note, finetune)
        }
        RelativeNotes::FastTrackerTableClamped => {
            fast_tracker_table_period(note + relative_note, finetune, true)
        }
    }
}

#[must_use]
pub(super) fn relative_note_period(
    rules: NoteRules,
    note: i32,
    relative_note: i32,
    finetune: i32,
) -> f64 {
    relative_note_period_i64(
        rules,
        i64::from(note),
        i64::from(relative_note),
        i64::from(finetune),
    )
}

/// Note period under `rules` and `tuning`, with optional `E5x` `finetune` or `S2x` `rate` override.
#[must_use]
pub fn ruled_period(
    rules: NoteRules,
    tuning: Tuning,
    note: i32,
    finetune: Option<i32>,
    rate: Option<f64>,
) -> f64 {
    match tuning {
        Tuning::Relative {
            relative_note,
            finetune: sample_finetune,
        } => {
            let effective_ft = finetune.map_or_else(
                || sample_finetune_of(rules.sample_finetune, i32::from(sample_finetune)),
                i64::from,
            );
            relative_note_period_i64(
                rules,
                i64::from(note),
                i64::from(relative_note),
                effective_ft,
            )
        }
        Tuning::MiddleC { rate: sample_rate } => {
            let rate = rate.unwrap_or_else(|| sample_rate.get());
            match rules.middle_c_notes {
                MiddleCNotes::Model => middle_c_period(rules.periods, note, rate),
                MiddleCNotes::WholeHertz => {
                    period_of_rate(rules.periods, hertz_of_note(note, rate))
                }
            }
        }
    }
}

#[must_use]
pub(super) const fn notes_from_table(rules: NoteRules, tuning: Tuning) -> bool {
    match tuning {
        Tuning::Relative { .. } => {
            matches!(rules.periods, FrequencyModel::ProTracker)
                || (matches!(
                    rules.relative_notes,
                    RelativeNotes::FastTrackerTable
                        | RelativeNotes::FastTrackerSixteenths
                        | RelativeNotes::FastTrackerTableClamped
                ) && matches!(rules.periods, FrequencyModel::Period))
        }
        Tuning::MiddleC { .. } => matches!(rules.middle_c_notes, MiddleCNotes::WholeHertz),
    }
}

#[must_use]
pub fn arpeggio_period(model: FrequencyModel, period: f64, semitones: i32) -> f64 {
    match model {
        FrequencyModel::Linear => period - f64::from(semitones) * 64.0,
        FrequencyModel::Period | FrequencyModel::ProTracker => {
            period / pow(2.0, f64::from(semitones) / 12.0)
        }
        FrequencyModel::Hertz => period * pow(2.0, f64::from(semitones) / 12.0),
    }
}

const fn fast_tracker_bounds(model: FrequencyModel) -> PeriodBounds {
    match model {
        FrequencyModel::Linear => PeriodBounds {
            min: 0.0,
            max: 9212.0,
        },
        FrequencyModel::Period | FrequencyModel::ProTracker => PeriodBounds {
            min: 50.0,
            max: 32_000.0,
        },
        FrequencyModel::Hertz => PeriodBounds {
            min: f64::NEG_INFINITY,
            max: f64::INFINITY,
        },
    }
}

const fn held_bounds(model: FrequencyModel, limits: PeriodLimits) -> PeriodBounds {
    match limits {
        PeriodLimits::FastTracker => fast_tracker_bounds(model),
        PeriodLimits::ScreamTracker => PeriodBounds {
            min: 1.0,
            max: 32_767.0,
        },
        PeriodLimits::ModRange => PeriodBounds {
            min: 452.0,
            max: 3424.0,
        },
        PeriodLimits::Least64 => PeriodBounds {
            min: 64.0,
            max: 32_767.0,
        },
        PeriodLimits::OpenmptMod => PeriodBounds {
            min: 56.0,
            max: 13_696.0,
        },
        PeriodLimits::Composer669 | PeriodLimits::Farandole | PeriodLimits::ImpulseTracker => {
            PeriodBounds {
                min: 1.0,
                max: f64::INFINITY,
            }
        }
    }
}

const fn played_bounds(model: FrequencyModel, limits: PeriodLimits) -> PeriodBounds {
    match limits {
        PeriodLimits::FastTracker => fast_tracker_bounds(model),
        PeriodLimits::ScreamTracker | PeriodLimits::Least64 => PeriodBounds {
            min: 64.0,
            max: 32_767.0,
        },
        PeriodLimits::ModRange => PeriodBounds {
            min: 452.0,
            max: 3424.0,
        },
        PeriodLimits::OpenmptMod => PeriodBounds {
            min: 56.0,
            max: 13_696.0,
        },
        PeriodLimits::Composer669 => PeriodBounds {
            min: 112.0,
            max: f64::INFINITY,
        },
        PeriodLimits::Farandole => PeriodBounds {
            min: 16.0,
            max: f64::INFINITY,
        },
        PeriodLimits::ImpulseTracker => PeriodBounds {
            min: 1.0,
            max: f64::INFINITY,
        },
    }
}

#[must_use]
pub(super) const fn slide_below_one_cuts(limits: PeriodLimits) -> bool {
    match limits {
        PeriodLimits::FastTracker | PeriodLimits::ScreamTracker | PeriodLimits::ModRange => true,
        PeriodLimits::Least64
        | PeriodLimits::Composer669
        | PeriodLimits::Farandole
        | PeriodLimits::OpenmptMod
        | PeriodLimits::ImpulseTracker => false,
    }
}

#[must_use]
pub fn clamp_held_period(model: FrequencyModel, limits: PeriodLimits, period: f64) -> f64 {
    let bounds = held_bounds(model, limits);
    max_nan(bounds.min, min_nan(bounds.max, period))
}

#[must_use]
pub fn clamp_played_period(model: FrequencyModel, limits: PeriodLimits, period: f64) -> f64 {
    let bounds = played_bounds(model, limits);
    max_nan(bounds.min, min_nan(bounds.max, period))
}

#[cfg(test)]
mod tests {
    use super::{
        NoteRules, SEMITONE_RATIOS, clamp_held_period, clamp_played_period, finetune_rate,
        middle_c_period, note_period, period_frequency, relative_note_period,
    };
    use crate::math::{pow, round_half_up};
    use crate::model::{FrequencyModel, MiddleCNotes, PeriodLimits, RelativeNotes, SampleFinetune};

    #[test]
    fn semitone_ratios_match_libm_pow_and_extreme_i32_inputs_do_not_overflow() {
        for (semitone, &entry) in SEMITONE_RATIOS.iter().enumerate() {
            let semi_u8 = u8::try_from(semitone).unwrap_or(0);
            let expected = round_half_up(65_536.0 * pow(2.0, f64::from(semi_u8) / 12.0));
            assert_eq!(f64::from(entry).to_bits(), expected.to_bits());
        }

        let rules = NoteRules {
            periods: FrequencyModel::Period,
            middle_c_notes: MiddleCNotes::Model,
            relative_notes: RelativeNotes::FastTrackerTable,
            sample_finetune: SampleFinetune::FastTracker,
        };
        let _ = relative_note_period(rules, i32::MIN, i32::MIN, i32::MIN);
        let _ = relative_note_period(rules, i32::MAX, i32::MAX, i32::MAX);
        let _ = note_period(FrequencyModel::ProTracker, i32::MIN, i32::MIN);
        let _ = note_period(FrequencyModel::ProTracker, i32::MAX, i32::MAX);
        let _ = middle_c_period(FrequencyModel::Hertz, i32::MAX, 8363.0);
        assert!(period_frequency(FrequencyModel::Period, f64::NAN).is_nan());
        assert_eq!(finetune_rate(8), 8363);
        assert_eq!(
            clamp_held_period(FrequencyModel::Period, PeriodLimits::ScreamTracker, 30.0).to_bits(),
            30.0_f64.to_bits()
        );
        assert_eq!(
            clamp_played_period(FrequencyModel::Period, PeriodLimits::ScreamTracker, 30.0)
                .to_bits(),
            64.0_f64.to_bits()
        );
    }
}
