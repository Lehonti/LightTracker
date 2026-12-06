use lighttracker_engine::{
    ArpeggioRule, ChannelFinetune, CommandsSet, DelayedSampleRule, EffectMemory, ExtendedPanRule,
    FirstTickWaves, FrequencyModel, GainRamp, GlissandoRule, ImpulseExtensions, ImpulseFilterRule,
    MiddleCNotes, MissingPatternRule, ModFilterRule, NoteOffsetRule, OffsetPastLoop, PanLaw,
    PatternDelayRepeats, PeriodLimits, PlaybackRules, RandomWaveRule, RelativeNotes, RetriggerRule,
    SampleEndDecay, SampleFinetune, SampleLoops, SampleVolumeRule, SetFinetuneRule, TempoFrom,
    TickFrames, TonePortaOnStopped, TremoloDepth, TremorCount, VolumeSlideTiming,
};

#[must_use]
pub const fn draft_rules(periods: FrequencyModel) -> PlaybackRules {
    PlaybackRules {
        commands: CommandsSet::Draft,
        periods,
        period_limits: PeriodLimits::FastTracker,
        effect_memory: EffectMemory::PerEffect,
        volume_slides: VolumeSlideTiming::LaterTicks,
        first_tick_waves: FirstTickWaves::Advance,
        tremolo_depth: TremoloDepth::Full,
        pan_law: PanLaw::EqualPower,
        tick_frames: TickFrames::Carried,
        tempo_from: TempoFrom::FirstTick,
        retrigger: RetriggerRule::LaterTicks,
        delayed_sample: DelayedSampleRule::WithNote,
        sample_volume: SampleVolumeRule::EveryNote,
        offset_past_loop: OffsetPastLoop::Plays,
        gain_ramp: GainRamp::WholeTick,
        tremor_count: TremorCount::Modulo,
        glissando: GlissandoRule::Ignored,
        note_offset: NoteOffsetRule::Own,
        middle_c_notes: MiddleCNotes::Model,
        relative_notes: RelativeNotes::Exact,
        tone_porta_on_stopped: TonePortaOnStopped::SlidesSilent,
        sample_finetune: SampleFinetune::AllBits,
        sample_loops: SampleLoops::Plain,
        arpeggio: ArpeggioRule::RowTicks,
        extended_pan: ExtendedPanRule::ByCommands,
        random_wave: RandomWaveRule::ByCommands,
        pattern_delay_repeats: PatternDelayRepeats::ByFirstTickWaves,
        channel_finetune: ChannelFinetune::BySampleVolume,
        set_finetune: SetFinetuneRule::NextNote,
        missing_pattern: MissingPatternRule::Blank,
        sample_end_decay: SampleEndDecay::Stop,
        mod_filter: ModFilterRule::ByFormat,
        impulse_filter: ImpulseFilterRule::ImpulseTracker,
        impulse_extensions: ImpulseExtensions::ImpulseTracker,
    }
}

pub const BASELINE_DRAFT_RULES: PlaybackRules = draft_rules(FrequencyModel::Linear);

/// Returns camelCase rule names differing from [`BASELINE_DRAFT_RULES`].
#[must_use]
pub fn rules_beyond_baseline(rules: PlaybackRules) -> Vec<&'static str> {
    let base = BASELINE_DRAFT_RULES;
    let mut diffs = Vec::new();
    let PlaybackRules {
        commands,
        periods,
        period_limits,
        effect_memory,
        volume_slides,
        first_tick_waves,
        tremolo_depth,
        pan_law,
        tick_frames,
        tempo_from,
        retrigger,
        delayed_sample,
        sample_volume,
        offset_past_loop,
        gain_ramp,
        tremor_count,
        glissando,
        note_offset,
        middle_c_notes,
        relative_notes,
        tone_porta_on_stopped,
        sample_finetune,
        sample_loops,
        arpeggio,
        extended_pan,
        random_wave,
        pattern_delay_repeats,
        channel_finetune,
        set_finetune,
        missing_pattern,
        sample_end_decay,
        mod_filter,
        impulse_filter,
        impulse_extensions,
    } = rules;
    if commands != base.commands {
        diffs.push("commands");
    }
    if periods != base.periods {
        diffs.push("periods");
    }
    if period_limits != base.period_limits {
        diffs.push("periodLimits");
    }
    if effect_memory != base.effect_memory {
        diffs.push("effectMemory");
    }
    if volume_slides != base.volume_slides {
        diffs.push("volumeSlides");
    }
    if first_tick_waves != base.first_tick_waves {
        diffs.push("firstTickWaves");
    }
    if tremolo_depth != base.tremolo_depth {
        diffs.push("tremoloDepth");
    }
    if pan_law != base.pan_law {
        diffs.push("panLaw");
    }
    if tick_frames != base.tick_frames {
        diffs.push("tickFrames");
    }
    if tempo_from != base.tempo_from {
        diffs.push("tempoFrom");
    }
    if retrigger != base.retrigger {
        diffs.push("retrigger");
    }
    if delayed_sample != base.delayed_sample {
        diffs.push("delayedSample");
    }
    if sample_volume != base.sample_volume {
        diffs.push("sampleVolume");
    }
    if offset_past_loop != base.offset_past_loop {
        diffs.push("offsetPastLoop");
    }
    if gain_ramp != base.gain_ramp {
        diffs.push("gainRamp");
    }
    if tremor_count != base.tremor_count {
        diffs.push("tremorCount");
    }
    if glissando != base.glissando {
        diffs.push("glissando");
    }
    if note_offset != base.note_offset {
        diffs.push("noteOffset");
    }
    if middle_c_notes != base.middle_c_notes {
        diffs.push("middleCNotes");
    }
    if relative_notes != base.relative_notes {
        diffs.push("relativeNotes");
    }
    if tone_porta_on_stopped != base.tone_porta_on_stopped {
        diffs.push("tonePortaOnStopped");
    }
    if sample_finetune != base.sample_finetune {
        diffs.push("sampleFinetune");
    }
    if sample_loops != base.sample_loops {
        diffs.push("sampleLoops");
    }
    if arpeggio != base.arpeggio {
        diffs.push("arpeggio");
    }
    if extended_pan != base.extended_pan {
        diffs.push("extendedPan");
    }
    if random_wave != base.random_wave {
        diffs.push("randomWave");
    }
    if pattern_delay_repeats != base.pattern_delay_repeats {
        diffs.push("patternDelayRepeats");
    }
    if channel_finetune != base.channel_finetune {
        diffs.push("channelFinetune");
    }
    if set_finetune != base.set_finetune {
        diffs.push("setFinetune");
    }
    if missing_pattern != base.missing_pattern {
        diffs.push("missingPattern");
    }
    if sample_end_decay != base.sample_end_decay {
        diffs.push("sampleEndDecay");
    }
    if mod_filter != base.mod_filter {
        diffs.push("modFilterRule");
    }
    if impulse_filter != base.impulse_filter {
        diffs.push("impulseFilter");
    }
    if impulse_extensions != base.impulse_extensions {
        diffs.push("impulseExtensions");
    }
    diffs
}
