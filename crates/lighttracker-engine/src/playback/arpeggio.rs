use crate::convert::f64_eq;
use crate::model::{ArpeggioRule, FrequencyModel, PlaybackRules, Sample};
use crate::playback::channel::Channel;
use crate::playback::fast_tracker_periods::{fast_tracker_finetune, fast_tracker_note_period};
use crate::playback::note::tuned_note_period_parts;
use crate::playback::periods::{NoteRules, arpeggio_period, clamp_held_period, notes_from_table};

// FT2 arpeggio table length; timers >= 16 read past the table (16 -> 0, >16 -> step 2).
const FAST_TRACKER_TABLE_ENTRIES: u32 = 16;

#[derive(Debug, Clone, Copy)]
pub(super) struct ArpeggioTick {
    pub(super) speed: u32,
    // Includes earlier pattern-delay repeats.
    pub(super) row_tick: u32,
    pub(super) tick_in_row: u32,
}

const fn fast_tracker_step(timer: u32) -> u32 {
    if timer < FAST_TRACKER_TABLE_ENTRIES {
        timer % 3
    } else if timer == FAST_TRACKER_TABLE_ENTRIES {
        0
    } else {
        2
    }
}

// `None` (step 0) stays distinct from `Some(0)` so FT2 snaps zero nibbles (040/004) while leaving step 0 unrounded.
pub(super) fn arpeggio_step(rule: ArpeggioRule, parameter: u8, tick: ArpeggioTick) -> Option<i32> {
    let step = match rule {
        ArpeggioRule::RowTicks | ArpeggioRule::FromChannelNote => tick.tick_in_row % 3,
        ArpeggioRule::FastTracker if tick.row_tick == 0 => 0,
        ArpeggioRule::FastTracker => fast_tracker_step(tick.speed.saturating_sub(tick.tick_in_row)),
    };
    match step {
        0 => None,
        1 => Some(i32::from(parameter >> 4)),
        _ => Some(i32::from(parameter & 0x0f)),
    }
}

// ST2 note arpeggio (`J`): overwrites channel.period with the stepped note.
pub(super) fn arpeggio_by_note_parts(
    rules: &PlaybackRules,
    sample_finetunes: &[Option<u8>],
    state_tick: u32,
    sample: &Sample,
    channel: &mut Channel,
    parameter: u8,
) -> f64 {
    let Some(note_nz) = channel.note else {
        return channel.period;
    };
    let step = state_tick % 3;
    let semitones = match step {
        0 => 0,
        1 => i32::from(parameter >> 4),
        _ => i32::from(parameter & 0x0f),
    };
    let next = clamp_held_period(
        rules.periods,
        rules.period_limits,
        tuned_note_period_parts(
            rules,
            sample_finetunes,
            sample,
            channel.sample_instrument,
            i32::from(note_nz.get()) - 1 + semitones,
            None,
            channel.rate_override,
        ),
    );
    channel.period = next;
    next
}

pub(super) fn arpeggio_step_parts(
    rules: &PlaybackRules,
    sample_finetunes: &[Option<u8>],
    sample: &Sample,
    channel: &Channel,
    period: f64,
    step: Option<i32>,
) -> f64 {
    if matches!(rules.arpeggio, ArpeggioRule::FromChannelNote) {
        let semitones = step.unwrap_or(0);
        let Some(note_nz) = channel.note else {
            return if semitones == 0 {
                period
            } else {
                arpeggio_period(rules.periods, period, semitones)
            };
        };
        return tuned_note_period_parts(
            rules,
            sample_finetunes,
            sample,
            channel.sample_instrument,
            i32::from(note_nz.get()) - 1 + semitones,
            channel.note_finetune,
            channel.rate_override,
        );
    }
    let Some(semitones) = step else {
        return period;
    };
    if matches!(rules.arpeggio, ArpeggioRule::FastTracker)
        && matches!(
            rules.periods,
            FrequencyModel::Linear | FrequencyModel::Period
        )
    {
        return fast_tracker_note_period(
            rules.periods,
            period,
            fast_tracker_finetune(channel.note_finetune, sample.tuning()),
            i64::from(semitones),
        );
    }
    if semitones == 0 {
        return period;
    }
    let note_rules = NoteRules::from_rules(rules);
    let Some(note_nz) = channel.note else {
        return arpeggio_period(rules.periods, period, semitones);
    };
    if !notes_from_table(note_rules, sample.tuning()) {
        return arpeggio_period(rules.periods, period, semitones);
    }
    let note = i32::from(note_nz.get()) - 1;
    let own = clamp_held_period(
        rules.periods,
        rules.period_limits,
        tuned_note_period_parts(
            rules,
            sample_finetunes,
            sample,
            channel.sample_instrument,
            note,
            channel.note_finetune,
            channel.rate_override,
        ),
    );
    if !f64_eq(channel.period, own) {
        return arpeggio_period(rules.periods, period, semitones);
    }
    tuned_note_period_parts(
        rules,
        sample_finetunes,
        sample,
        channel.sample_instrument,
        note + semitones,
        channel.note_finetune,
        channel.rate_override,
    )
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{ArpeggioTick, arpeggio_step};
    use crate::model::ArpeggioRule;

    fn later_steps(rule: ArpeggioRule, speed: u32) -> Vec<i32> {
        (1..speed)
            .map(|tick_in_row| {
                arpeggio_step(
                    rule,
                    0x47,
                    ArpeggioTick {
                        speed,
                        row_tick: tick_in_row,
                        tick_in_row,
                    },
                )
                .unwrap_or(0)
            })
            .collect()
    }

    #[test]
    fn row_ticks_count_up_from_the_rows_first_tick() {
        assert_eq!(later_steps(ArpeggioRule::RowTicks, 6), [4, 7, 0, 4, 7]);
        assert_eq!(later_steps(ArpeggioRule::RowTicks, 3), [4, 7]);
    }

    #[test]
    fn fast_tracker_counts_its_timer_down_from_the_speed() {
        assert_eq!(later_steps(ArpeggioRule::FastTracker, 6), [7, 4, 0, 7, 4]);
        assert_eq!(later_steps(ArpeggioRule::FastTracker, 3), [7, 4]);
        assert_eq!(later_steps(ArpeggioRule::FastTracker, 4), [0, 7, 4]);
        assert_eq!(later_steps(ArpeggioRule::FastTracker, 5), [4, 0, 7, 4]);
    }

    #[test]
    fn fast_tracker_reads_past_its_table_above_speed_16() {
        assert_eq!(
            later_steps(ArpeggioRule::FastTracker, 20),
            [7, 7, 7, 0, 0, 7, 4, 0, 7, 4, 0, 7, 4, 0, 7, 4, 0, 7, 4]
        );
        assert_eq!(
            later_steps(ArpeggioRule::FastTracker, 17),
            [0, 0, 7, 4, 0, 7, 4, 0, 7, 4, 0, 7, 4, 0, 7, 4]
        );
    }

    #[test]
    fn the_rows_first_tick_plays_the_note_and_a_repeats_first_the_step_at_the_speed() {
        for rule in [ArpeggioRule::RowTicks, ArpeggioRule::FastTracker] {
            let first = ArpeggioTick {
                speed: 5,
                row_tick: 0,
                tick_in_row: 0,
            };
            assert_eq!(arpeggio_step(rule, 0x47, first), None);
        }
        let repeat = ArpeggioTick {
            speed: 5,
            row_tick: 5,
            tick_in_row: 0,
        };
        assert_eq!(arpeggio_step(ArpeggioRule::RowTicks, 0x47, repeat), None);
        assert_eq!(
            arpeggio_step(ArpeggioRule::FastTracker, 0x47, repeat),
            Some(7)
        );
    }

    #[test]
    fn zero_nibble_step_stays_distinct_from_step_zero() {
        assert_eq!(
            arpeggio_step(
                ArpeggioRule::FastTracker,
                0x40,
                ArpeggioTick {
                    speed: 6,
                    row_tick: 1,
                    tick_in_row: 1,
                },
            ),
            Some(0)
        );
        assert_eq!(
            arpeggio_step(
                ArpeggioRule::FastTracker,
                0x40,
                ArpeggioTick {
                    speed: 6,
                    row_tick: 3,
                    tick_in_row: 3,
                },
            ),
            None
        );
    }
}
