use crate::model::{CommandsSet, Envelope};

#[must_use]
pub(super) fn envelope_value(envelope: &Envelope, tick: u32) -> f64 {
    let points = envelope.points();
    let Some(first) = points.first() else {
        return 0.0;
    };
    if tick <= u32::from(first.tick) {
        return f64::from(first.value.get());
    }
    for pair in points.windows(2) {
        if let [from, to] = pair
            && tick <= u32::from(to.tick)
        {
            let span = i32::from(to.tick) - i32::from(from.tick);
            if span <= 0 {
                return f64::from(to.value.get());
            }
            return f64::from(from.value.get())
                + ((f64::from(to.value.get()) - f64::from(from.value.get()))
                    * (f64::from(tick) - f64::from(from.tick)))
                    / f64::from(span);
        }
    }
    let last = points.last().unwrap_or(first);
    f64::from(last.value.get())
}

fn wraps_after_release(envelope: &Envelope, key_on: bool, commands: CommandsSet) -> bool {
    match commands {
        CommandsSet::Draft => true,
        CommandsSet::FastTracker | CommandsSet::Extended => {
            key_on || envelope.sustain_point() != envelope.loop_end()
        }
    }
}

#[must_use]
pub(super) fn envelope_next_tick(
    envelope: &Envelope,
    tick: u32,
    key_on: bool,
    commands: CommandsSet,
) -> u32 {
    let points = envelope.points();
    let Some(first) = points.first() else {
        return 0;
    };
    let last = points.last().unwrap_or(first);
    if key_on
        && let Some(sustain_index) = envelope.sustain_point()
        && let Some(sustain) = points.get(usize::from(sustain_index))
        && tick == u32::from(sustain.tick)
    {
        return tick;
    }
    let mut next = tick.saturating_add(1);
    if let Some(loop_range) = envelope.loop_range()
        && wraps_after_release(envelope, key_on, commands)
        && let Some(loop_end) = points.get(usize::from(loop_range.end()))
        && let Some(loop_start) = points.get(usize::from(loop_range.start()))
        && next == u32::from(loop_end.tick)
    {
        next = u32::from(loop_start.tick);
    }
    let last_tick = u32::from(last.tick);
    if next > last_tick {
        next = last_tick;
    }
    next
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::{envelope_next_tick, envelope_value};
    use crate::model::{
        CommandsSet, ENVELOPE_MAX, Envelope, EnvelopePoint, EnvelopeValue, InstrumentModelError,
        NonEmptyVec,
    };

    #[test]
    fn envelope_value_and_next_tick_match_clamp_interpolation_sustain_and_loop_laws()
    -> Result<(), InstrumentModelError> {
        let v48 = EnvelopeValue::new(48)?;
        let single = Envelope::new(
            NonEmptyVec::from_head_and_tail(
                EnvelopePoint {
                    tick: 4,
                    value: v48,
                },
                vec![],
            ),
            None,
            None,
        )?;
        assert_eq!(envelope_value(&single, 0).to_bits(), 48.0_f64.to_bits());
        assert_eq!(envelope_value(&single, 4).to_bits(), 48.0_f64.to_bits());
        assert_eq!(envelope_value(&single, 20).to_bits(), 48.0_f64.to_bits());

        let v16 = EnvelopeValue::new(16)?;
        let v64 = EnvelopeValue::new(ENVELOPE_MAX)?;
        let v8 = EnvelopeValue::new(8)?;
        let v0 = EnvelopeValue::new(0)?;
        let v32 = EnvelopeValue::new(32)?;
        let pts = NonEmptyVec::from_head_and_tail(
            EnvelopePoint {
                tick: 2,
                value: v16,
            },
            vec![
                EnvelopePoint {
                    tick: 6,
                    value: v64,
                },
                EnvelopePoint { tick: 6, value: v8 },
                EnvelopePoint {
                    tick: 10,
                    value: v0,
                },
            ],
        );
        let env = Envelope::new(pts, Some(2), Some((1, 2)))?;
        assert_eq!(envelope_value(&env, 0).to_bits(), 16.0_f64.to_bits());
        assert_eq!(envelope_value(&env, 2).to_bits(), 16.0_f64.to_bits());
        assert_eq!(envelope_value(&env, 4).to_bits(), 40.0_f64.to_bits());
        assert_eq!(
            envelope_value(&env, 6).to_bits(),
            f64::from(ENVELOPE_MAX).to_bits()
        );
        assert_eq!(envelope_value(&env, 8).to_bits(), 4.0_f64.to_bits());
        assert_eq!(envelope_value(&env, 10).to_bits(), 0.0_f64.to_bits());
        assert_eq!(envelope_value(&env, 99).to_bits(), 0.0_f64.to_bits());
        assert_eq!(
            envelope_next_tick(&env, u32::MAX, false, CommandsSet::FastTracker),
            10
        );

        let loop_pts = NonEmptyVec::from_head_and_tail(
            EnvelopePoint {
                tick: 0,
                value: v64,
            },
            vec![
                EnvelopePoint {
                    tick: 3,
                    value: v32,
                },
                EnvelopePoint {
                    tick: 5,
                    value: v48,
                },
                EnvelopePoint { tick: 8, value: v0 },
            ],
        );
        let sustain_one = Envelope::new(loop_pts.clone(), Some(1), Some((1, 2)))?;
        assert_eq!(
            envelope_next_tick(&sustain_one, 2, true, CommandsSet::FastTracker),
            3
        );
        assert_eq!(
            envelope_next_tick(&sustain_one, 3, true, CommandsSet::FastTracker),
            3
        );
        assert_eq!(
            envelope_next_tick(&sustain_one, 3, false, CommandsSet::FastTracker),
            4
        );
        assert_eq!(
            envelope_next_tick(&sustain_one, 4, false, CommandsSet::FastTracker),
            3
        );

        let shared_end = Envelope::new(loop_pts.clone(), Some(2), Some((1, 2)))?;
        assert_eq!(
            envelope_next_tick(&shared_end, 4, true, CommandsSet::FastTracker),
            3
        );
        assert_eq!(
            envelope_next_tick(&shared_end, 4, false, CommandsSet::Draft),
            3
        );
        assert_eq!(
            envelope_next_tick(&shared_end, 4, false, CommandsSet::FastTracker),
            5
        );
        assert_eq!(
            envelope_next_tick(&shared_end, 4, false, CommandsSet::Extended),
            5
        );

        let unlooped = Envelope::new(loop_pts, Some(1), None)?;
        assert_eq!(
            envelope_next_tick(&unlooped, 7, false, CommandsSet::FastTracker),
            8
        );
        assert_eq!(
            envelope_next_tick(&unlooped, 8, false, CommandsSet::FastTracker),
            8
        );
        Ok(())
    }
}
