use crate::model::{
    FrequencyModel, GlissandoRule, LAST_NOTE, PatternDelayRepeats, PlaybackRules, Sample,
};
use crate::playback::channel::Channel;
use crate::playback::fast_tracker_periods::{fast_tracker_finetune, fast_tracker_note_period};
use crate::playback::note::tuned_note_period_parts;
use crate::tables::{
    Effect, Extended, VolumeCommand, extended_of, extra_fine_of, volume_command_of,
};

#[derive(Debug, Clone, Copy)]
pub(super) struct GlissandoTick {
    pub(super) effect: Option<Effect>,
    pub(super) volume_column: u8,
    pub(super) parameter: u8,
    pub(super) row_tick: u32,
    pub(super) tick_in_row: u32,
}

fn glides(
    rule: GlissandoRule,
    repeats: PatternDelayRepeats,
    sliding: bool,
    effect: Option<Effect>,
    row_tick: u32,
    tick_in_row: u32,
) -> bool {
    match rule {
        GlissandoRule::Ignored => false,
        GlissandoRule::LaterTicks => {
            let after_first = match repeats {
                PatternDelayRepeats::ByFirstTickWaves => row_tick != 0,
                PatternDelayRepeats::HoldFirstTick => tick_in_row != 0,
            };
            after_first
                && (effect == Some(Effect::TonePorta) || effect == Some(Effect::TonePortaVolSlide))
        }
        GlissandoRule::WhileSliding | GlissandoRule::FastTracker => sliding,
    }
}

fn semitone_at_or_above_parts(
    rules: &PlaybackRules,
    sample_finetunes: &[Option<u8>],
    sample: &Sample,
    channel: &Channel,
    period: f64,
) -> f64 {
    let rises = matches!(rules.periods, FrequencyModel::Hertz);
    let mut low: i32 = 0;
    let mut high = i32::from(LAST_NOTE) - 1;
    while low < high {
        let middle = (low + high) >> 1;
        let each = tuned_note_period_parts(
            rules,
            sample_finetunes,
            sample,
            channel.sample_instrument,
            middle,
            channel.note_finetune,
            channel.rate_override,
        );
        let cond = if rises {
            each >= period
        } else {
            each <= period
        };
        if cond {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    tuned_note_period_parts(
        rules,
        sample_finetunes,
        sample,
        channel.sample_instrument,
        low,
        channel.note_finetune,
        channel.rate_override,
    )
}

// FT2 ends glissando hold when a later tick slides/waves/arpeggiates or tick 0 runs fine/extra-fine slide.
fn sets_pitch_again(rules: &PlaybackRules, tick: GlissandoTick) -> bool {
    let later = tick.tick_in_row != 0;
    let slides_or_waves = matches!(
        tick.effect,
        Some(Effect::PortaUp | Effect::PortaDown | Effect::Vibrato | Effect::VibratoVolSlide)
    );
    let arpeggio = tick.effect == Some(Effect::Arpeggio) && tick.parameter != 0;
    let volume_vibrato =
        volume_command_of(tick.volume_column, rules.commands) == Some(VolumeCommand::VibratoDepth);
    let fine = tick.effect == Some(Effect::Extended)
        && matches!(
            extended_of(tick.parameter >> 4),
            Some(Extended::FineUp | Extended::FineDown)
        );
    let extra_fine =
        tick.effect == Some(Effect::ExtraFine) && extra_fine_of(tick.parameter >> 4).is_some();
    if later {
        slides_or_waves || arpeggio || volume_vibrato
    } else {
        fine || extra_fine
    }
}

// FT2 snaps to nearest semitone and holds output period while sliding continues underneath; other rules snap at/above period.
pub(super) fn glissando_period(
    rules: &PlaybackRules,
    sample_finetunes: &[Option<u8>],
    sample: &Sample,
    channel: &mut Channel,
    period: f64,
    tick: GlissandoTick,
) -> f64 {
    if matches!(rules.glissando, GlissandoRule::FastTracker) && sets_pitch_again(rules, tick) {
        channel.sliding = false;
    }
    if !channel.glissando
        || !glides(
            rules.glissando,
            rules.pattern_delay_repeats,
            channel.sliding,
            tick.effect,
            tick.row_tick,
            tick.tick_in_row,
        )
    {
        return period;
    }
    match (rules.glissando, rules.periods) {
        (GlissandoRule::FastTracker, _)
        | (GlissandoRule::WhileSliding, FrequencyModel::Linear | FrequencyModel::Period) => {
            fast_tracker_note_period(
                rules.periods,
                period,
                fast_tracker_finetune(channel.note_finetune, sample.tuning()),
                0,
            )
        }
        (GlissandoRule::Ignored | GlissandoRule::LaterTicks | GlissandoRule::WhileSliding, _) => {
            semitone_at_or_above_parts(rules, sample_finetunes, sample, channel, period)
        }
    }
}
