use crate::model::rule_axes::{
    ArpeggioRule, ChannelFinetune, CommandsSet, DelayedSampleRule, EffectMemory, ExtendedPanRule,
    FirstTickWaves, FrequencyModel, GainRamp, GlissandoRule, ImpulseExtensions, ImpulseFilterRule,
    MiddleCNotes, MissingPatternRule, ModFilterRule, NoteOffsetRule, OffsetPastLoop, PanLaw,
    PatternDelayRepeats, PeriodLimits, RandomWaveRule, RelativeNotes, RetriggerRule,
    SampleEndDecay, SampleFinetune, SampleLoops, SampleVolumeRule, SetFinetuneRule, TempoFrom,
    TickFrames, TonePortaOnStopped, TremoloDepth, TremorCount, VolumeSlideTiming,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScreamTrackerRuleOptions {
    /// Enforces Amiga `452..=3424` period limits (`MOD_RANGE_LIMITS` flag).
    pub mod_range_limits: bool,
    /// Runs volume slides on tick 0 as well (`FAST_SLIDES` flag or `ST3.00`).
    pub fast_slides: bool,
    /// Shares effect parameter memory across commands (`playsAsScreamTracker`).
    pub shared_memory: bool,
    /// Swaps sample on instrument-only cells (`PCM-driver ST3` or `Impulse Tracker`).
    pub swaps_sample: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlaybackRules {
    pub commands: CommandsSet,
    pub periods: FrequencyModel,
    pub period_limits: PeriodLimits,
    pub effect_memory: EffectMemory,
    pub volume_slides: VolumeSlideTiming,
    pub first_tick_waves: FirstTickWaves,
    pub tremolo_depth: TremoloDepth,
    pub pan_law: PanLaw,
    pub tick_frames: TickFrames,
    pub tempo_from: TempoFrom,
    pub retrigger: RetriggerRule,
    pub delayed_sample: DelayedSampleRule,
    pub sample_volume: SampleVolumeRule,
    pub offset_past_loop: OffsetPastLoop,
    pub gain_ramp: GainRamp,
    pub tremor_count: TremorCount,
    pub glissando: GlissandoRule,
    pub note_offset: NoteOffsetRule,
    pub middle_c_notes: MiddleCNotes,
    pub relative_notes: RelativeNotes,
    pub tone_porta_on_stopped: TonePortaOnStopped,
    pub sample_finetune: SampleFinetune,
    pub sample_loops: SampleLoops,
    pub arpeggio: ArpeggioRule,
    pub extended_pan: ExtendedPanRule,
    pub random_wave: RandomWaveRule,
    pub pattern_delay_repeats: PatternDelayRepeats,
    pub channel_finetune: ChannelFinetune,
    pub set_finetune: SetFinetuneRule,
    pub missing_pattern: MissingPatternRule,
    pub sample_end_decay: SampleEndDecay,
    pub mod_filter: ModFilterRule,
    pub impulse_filter: ImpulseFilterRule,
    pub impulse_extensions: ImpulseExtensions,
}

impl PlaybackRules {
    pub const MULTITRACKER: Self = Self {
        effect_memory: EffectMemory::Shared,
        relative_notes: RelativeNotes::FastTrackerTable,
        ..Self::SCREAM_TRACKER_2
    };

    pub const SCREAM_TRACKER_2: Self = Self {
        commands: CommandsSet::Extended,
        periods: FrequencyModel::Period,
        period_limits: PeriodLimits::Least64,
        effect_memory: EffectMemory::None,
        volume_slides: VolumeSlideTiming::LaterTicks,
        first_tick_waves: FirstTickWaves::Hold,
        tremolo_depth: TremoloDepth::Half,
        pan_law: PanLaw::Linear,
        tick_frames: TickFrames::Truncated,
        tempo_from: TempoFrom::FirstTick,
        retrigger: RetriggerRule::LaterTicks,
        delayed_sample: DelayedSampleRule::WithNote,
        sample_volume: SampleVolumeRule::WithInstrument,
        offset_past_loop: OffsetPastLoop::Wraps,
        gain_ramp: GainRamp::ByChange,
        tremor_count: TremorCount::Wraps,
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
    };

    pub const ULTRATRACKER: Self = Self {
        period_limits: PeriodLimits::ScreamTracker,
        effect_memory: EffectMemory::PerEffect,
        sample_volume: SampleVolumeRule::SwapsSample,
        offset_past_loop: OffsetPastLoop::RestartsLoop,
        middle_c_notes: MiddleCNotes::WholeHertz,
        ..Self::SCREAM_TRACKER_2
    };

    pub const COMPOSER_669: Self = Self {
        commands: CommandsSet::Extended,
        periods: FrequencyModel::Hertz,
        period_limits: PeriodLimits::Composer669,
        effect_memory: EffectMemory::PerEffect,
        volume_slides: VolumeSlideTiming::LaterTicks,
        first_tick_waves: FirstTickWaves::Advance,
        tremolo_depth: TremoloDepth::Full,
        pan_law: PanLaw::Linear,
        tick_frames: TickFrames::Truncated,
        tempo_from: TempoFrom::FirstTick,
        retrigger: RetriggerRule::LaterTicks,
        delayed_sample: DelayedSampleRule::WithNote,
        sample_volume: SampleVolumeRule::EveryNote,
        offset_past_loop: OffsetPastLoop::Plays,
        gain_ramp: GainRamp::ByChange,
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
    };

    pub const FARANDOLE: Self = Self {
        period_limits: PeriodLimits::Farandole,
        first_tick_waves: FirstTickWaves::Hold,
        retrigger: RetriggerRule::Farandole,
        tone_porta_on_stopped: TonePortaOnStopped::RestartsSample,
        ..Self::COMPOSER_669
    };

    pub(crate) const PROTRACKER: Self = Self {
        commands: CommandsSet::FastTracker,
        periods: FrequencyModel::ProTracker,
        period_limits: PeriodLimits::ModRange,
        effect_memory: EffectMemory::PerEffect,
        volume_slides: VolumeSlideTiming::LaterTicks,
        first_tick_waves: FirstTickWaves::Skip,
        tremolo_depth: TremoloDepth::Full,
        pan_law: PanLaw::Linear,
        tick_frames: TickFrames::Truncated,
        tempo_from: TempoFrom::SecondTick,
        retrigger: RetriggerRule::WithoutNote,
        delayed_sample: DelayedSampleRule::FirstTick,
        sample_volume: SampleVolumeRule::SwapsAtLoopEnd,
        offset_past_loop: OffsetPastLoop::RestartsLoop,
        gain_ramp: GainRamp::QuickSlides,
        tremor_count: TremorCount::Modulo,
        glissando: GlissandoRule::LaterTicks,
        note_offset: NoteOffsetRule::Stacked,
        middle_c_notes: MiddleCNotes::Model,
        relative_notes: RelativeNotes::Exact,
        tone_porta_on_stopped: TonePortaOnStopped::SlidesSilent,
        sample_finetune: SampleFinetune::FastTracker,
        sample_loops: SampleLoops::ProTracker,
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
    };

    // MOD files outside ProTracker's 3-octave range or with a 0-length loop (e.g. FT2-saved MODs).
    pub(crate) const OUTSIDE_PROTRACKER_MODE: Self = Self {
        period_limits: PeriodLimits::FastTracker,
        first_tick_waves: FirstTickWaves::Hold,
        tempo_from: TempoFrom::FirstTick,
        delayed_sample: DelayedSampleRule::WithNote,
        glissando: GlissandoRule::WhileSliding,
        note_offset: NoteOffsetRule::Own,
        sample_volume: SampleVolumeRule::WithInstrument,
        sample_loops: SampleLoops::Invertible,
        ..Self::PROTRACKER
    };

    #[must_use]
    pub const fn fast_tracker(periods: FrequencyModel) -> Self {
        Self {
            commands: CommandsSet::FastTracker,
            periods,
            period_limits: PeriodLimits::FastTracker,
            effect_memory: EffectMemory::PerEffect,
            volume_slides: VolumeSlideTiming::LaterTicks,
            first_tick_waves: FirstTickWaves::Hold,
            tremolo_depth: TremoloDepth::Full,
            pan_law: PanLaw::Ft2,
            tick_frames: TickFrames::Carried,
            tempo_from: TempoFrom::FirstTick,
            retrigger: RetriggerRule::LaterTicks,
            delayed_sample: DelayedSampleRule::WithNote,
            sample_volume: SampleVolumeRule::WithInstrument,
            offset_past_loop: OffsetPastLoop::Stops,
            gain_ramp: GainRamp::ByChange,
            tremor_count: TremorCount::Modulo,
            glissando: GlissandoRule::FastTracker,
            note_offset: NoteOffsetRule::Own,
            middle_c_notes: MiddleCNotes::Model,
            relative_notes: match periods {
                FrequencyModel::Period => RelativeNotes::FastTrackerSixteenths,
                FrequencyModel::Linear | FrequencyModel::Hertz | FrequencyModel::ProTracker => {
                    RelativeNotes::Exact
                }
            },
            tone_porta_on_stopped: TonePortaOnStopped::SlidesSilent,
            sample_finetune: SampleFinetune::FastTracker,
            sample_loops: SampleLoops::Plain,
            arpeggio: ArpeggioRule::FastTracker,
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

    #[must_use]
    pub const fn scream_tracker(options: ScreamTrackerRuleOptions) -> Self {
        Self {
            period_limits: if options.mod_range_limits {
                PeriodLimits::ModRange
            } else {
                PeriodLimits::ScreamTracker
            },
            effect_memory: if options.shared_memory {
                EffectMemory::Shared
            } else {
                EffectMemory::PerEffect
            },
            volume_slides: if options.fast_slides {
                VolumeSlideTiming::EveryTick
            } else {
                VolumeSlideTiming::LaterTicks
            },
            sample_volume: if options.swaps_sample {
                SampleVolumeRule::SwapsSample
            } else {
                SampleVolumeRule::WithInstrument
            },
            ..Self::SCREAM_TRACKER_2
        }
    }
}
