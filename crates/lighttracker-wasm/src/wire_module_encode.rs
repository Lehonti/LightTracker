use lighttracker_engine::{
    ArpeggioRule, ChannelFinetune, CommandsSet, DelayedSampleRule, EffectMemory, Envelope,
    ExtendedPanRule, FirstTickWaves, FrequencyModel, GainRamp, GlissandoRule, ImpulseExtensions,
    ImpulseFilterRule, Instrument, MiddleCNotes, MissingPatternRule, ModFilterRule, Module,
    ModuleFormat, NoteOffsetRule, OffsetPastLoop, PanLaw, PatternDelayRepeats, PeriodLimits,
    PlaybackRules, RandomWaveRule, RelativeNotes, RetriggerRule, Sample, SampleEndDecay,
    SampleFinetune, SampleLoops, SampleVolumeRule, SetFinetuneRule, TempoFrom, TickFrames,
    TonePortaOnStopped, TremoloDepth, TremorCount, Tuning, VolumeSlideTiming,
};

use crate::wire_impulse::encode_impulse;
use crate::wire_module_extra::encode_module_extra;
use crate::wire_sample_loop::encode_sample_loop;
use crate::wire_tags::{OPT_NONE, OPT_SOME, TUNING_MIDDLE_C, TUNING_RELATIVE, WireWriter};

pub(crate) const fn format_tag(format: ModuleFormat) -> u8 {
    match format {
        ModuleFormat::Xm => 0,
        ModuleFormat::S3m => 1,
        ModuleFormat::Mtm => 2,
        ModuleFormat::Six69 => 3,
        ModuleFormat::Stm => 4,
        ModuleFormat::Ult => 5,
        ModuleFormat::Far => 6,
        ModuleFormat::Mod => 7,
        ModuleFormat::It => 8,
    }
}

fn encode_playback_rules(writer: &mut WireWriter, rules: PlaybackRules) {
    writer.put_u8(match rules.commands {
        CommandsSet::Draft => 0,
        CommandsSet::FastTracker => 1,
        CommandsSet::Extended => 2,
    });
    writer.put_u8(match rules.periods {
        FrequencyModel::Linear => 0,
        FrequencyModel::Period => 1,
        FrequencyModel::Hertz => 2,
        FrequencyModel::ProTracker => 3,
    });
    writer.put_u8(match rules.period_limits {
        PeriodLimits::FastTracker => 0,
        PeriodLimits::ScreamTracker => 1,
        PeriodLimits::ModRange => 2,
        PeriodLimits::Least64 => 3,
        PeriodLimits::Composer669 => 4,
        PeriodLimits::Farandole => 5,
        PeriodLimits::OpenmptMod => 6,
        PeriodLimits::ImpulseTracker => 7,
    });
    writer.put_u8(match rules.effect_memory {
        EffectMemory::PerEffect => 0,
        EffectMemory::Shared => 1,
        EffectMemory::None => 2,
    });
    writer.put_u8(match rules.volume_slides {
        VolumeSlideTiming::LaterTicks => 0,
        VolumeSlideTiming::EveryTick => 1,
    });
    writer.put_u8(match rules.first_tick_waves {
        FirstTickWaves::Advance => 0,
        FirstTickWaves::Hold => 1,
        FirstTickWaves::Skip => 2,
    });
    writer.put_u8(match rules.tremolo_depth {
        TremoloDepth::Full => 0,
        TremoloDepth::Half => 1,
    });
    writer.put_u8(match rules.pan_law {
        PanLaw::EqualPower => 0,
        PanLaw::Ft2 => 1,
        PanLaw::Linear => 2,
    });
    writer.put_u8(match rules.tick_frames {
        TickFrames::Carried => 0,
        TickFrames::Truncated => 1,
    });
    writer.put_u8(match rules.tempo_from {
        TempoFrom::FirstTick => 0,
        TempoFrom::SecondTick => 1,
    });
    writer.put_u8(match rules.retrigger {
        RetriggerRule::LaterTicks => 0,
        RetriggerRule::WithoutNote => 1,
        RetriggerRule::Farandole => 2,
    });
    writer.put_u8(match rules.delayed_sample {
        DelayedSampleRule::WithNote => 0,
        DelayedSampleRule::FirstTick => 1,
    });
    writer.put_u8(match rules.sample_volume {
        SampleVolumeRule::EveryNote => 0,
        SampleVolumeRule::WithInstrument => 1,
        SampleVolumeRule::SwapsSample => 2,
        SampleVolumeRule::SwapsAtLoopEnd => 3,
        SampleVolumeRule::SwapsPlayingAtLoopEnd => 4,
    });
    writer.put_u8(match rules.offset_past_loop {
        OffsetPastLoop::Plays => 0,
        OffsetPastLoop::Stops => 1,
        OffsetPastLoop::Wraps => 2,
        OffsetPastLoop::RestartsLoop => 3,
    });
    writer.put_u8(match rules.gain_ramp {
        GainRamp::WholeTick => 0,
        GainRamp::ByChange => 1,
        GainRamp::QuickSlides => 2,
    });
    writer.put_u8(match rules.tremor_count {
        TremorCount::Modulo => 0,
        TremorCount::Wraps => 1,
    });
    writer.put_u8(match rules.glissando {
        GlissandoRule::Ignored => 0,
        GlissandoRule::LaterTicks => 1,
        GlissandoRule::WhileSliding => 2,
        GlissandoRule::FastTracker => 3,
    });
    writer.put_u8(match rules.note_offset {
        NoteOffsetRule::Own => 0,
        NoteOffsetRule::Stacked => 1,
    });
    writer.put_u8(match rules.middle_c_notes {
        MiddleCNotes::Model => 0,
        MiddleCNotes::WholeHertz => 1,
    });
    writer.put_u8(match rules.relative_notes {
        RelativeNotes::Exact => 0,
        RelativeNotes::FastTrackerTable => 1,
        RelativeNotes::FastTrackerSixteenths => 2,
        RelativeNotes::FastTrackerTableClamped => 3,
    });
    writer.put_u8(match rules.tone_porta_on_stopped {
        TonePortaOnStopped::SlidesSilent => 0,
        TonePortaOnStopped::RestartsSample => 1,
        TonePortaOnStopped::StartsOnUntouched => 2,
    });
    writer.put_u8(match rules.sample_finetune {
        SampleFinetune::AllBits => 0,
        SampleFinetune::FastTracker => 1,
    });
    writer.put_u8(match rules.sample_loops {
        SampleLoops::Plain => 0,
        SampleLoops::Invertible => 1,
        SampleLoops::ProTracker => 2,
    });
    writer.put_u8(match rules.arpeggio {
        ArpeggioRule::RowTicks => 0,
        ArpeggioRule::FastTracker => 1,
        ArpeggioRule::FromChannelNote => 2,
    });
    writer.put_u8(match rules.extended_pan {
        ExtendedPanRule::ByCommands => 0,
        ExtendedPanRule::S3m15 => 1,
    });
    writer.put_u8(match rules.random_wave {
        RandomWaveRule::ByCommands => 0,
        RandomWaveRule::Table => 1,
    });
    writer.put_u8(match rules.pattern_delay_repeats {
        PatternDelayRepeats::ByFirstTickWaves => 0,
        PatternDelayRepeats::HoldFirstTick => 1,
    });
    writer.put_u8(match rules.channel_finetune {
        ChannelFinetune::BySampleVolume => 0,
        ChannelFinetune::Sticky => 1,
    });
    writer.put_u8(match rules.set_finetune {
        SetFinetuneRule::NextNote => 0,
        SetFinetuneRule::RetunesPlaying => 1,
    });
    writer.put_u8(match rules.missing_pattern {
        MissingPatternRule::Blank => 0,
        MissingPatternRule::Skip => 1,
    });
    writer.put_u8(match rules.sample_end_decay {
        SampleEndDecay::Stop => 0,
        SampleEndDecay::OffsetDecay => 1,
    });
    writer.put_u8(match rules.mod_filter {
        ModFilterRule::ByFormat => 0,
        ModFilterRule::Off => 1,
    });
    writer.put_u8(match rules.impulse_filter {
        ImpulseFilterRule::ImpulseTracker => 0,
        ImpulseFilterRule::ModPlug => 1,
        ImpulseFilterRule::ModPlugExtended => 2,
    });
    writer.put_u8(match rules.impulse_extensions {
        ImpulseExtensions::ImpulseTracker => 0,
        ImpulseExtensions::Openmpt => 1,
    });
}

fn encode_sample(writer: &mut WireWriter, sample: &Sample) {
    writer.put_str(sample.name());
    writer.put_f32_slice(sample.data());
    match sample.right_data() {
        None => writer.put_u8(OPT_NONE),
        Some(right) => {
            writer.put_u8(OPT_SOME);
            writer.put_f32_slice(right);
        }
    }
    match sample.opl() {
        None => writer.put_u8(OPT_NONE),
        Some(patch) => {
            writer.put_u8(OPT_SOME);
            writer.put_usize_as_u32(patch.len());
            writer.put_bytes(patch);
        }
    }
    encode_sample_loop(writer, sample.loop_());
    writer.put_f64_bits(sample.volume().get());
    match sample.panning() {
        None => writer.put_u8(OPT_NONE),
        Some(pan) => {
            writer.put_u8(OPT_SOME);
            writer.put_f64_bits(f64::from(pan));
        }
    }
    match sample.tuning() {
        Tuning::Relative {
            relative_note,
            finetune,
        } => {
            writer.put_u8(TUNING_RELATIVE);
            writer.put_f64_bits(f64::from(relative_note));
            writer.put_f64_bits(f64::from(finetune));
        }
        Tuning::MiddleC { rate } => {
            writer.put_u8(TUNING_MIDDLE_C);
            writer.put_f64_bits(rate.get());
        }
    }
}

fn encode_envelope(writer: &mut WireWriter, env: Option<&Envelope>) {
    let Some(envelope) = env else {
        writer.put_u8(OPT_NONE);
        return;
    };
    writer.put_u8(OPT_SOME);
    writer.put_usize_as_u32(envelope.points().len());
    for point in envelope.points() {
        writer.put_f64_bits(f64::from(point.tick));
        writer.put_f64_bits(f64::from(point.value.get()));
    }
    match envelope.sustain_point() {
        None => writer.put_u8(OPT_NONE),
        Some(sustain) => {
            writer.put_u8(OPT_SOME);
            writer.put_f64_bits(f64::from(sustain));
        }
    }
    match envelope.loop_range() {
        None => {
            writer.put_u8(OPT_NONE);
            writer.put_u8(OPT_NONE);
        }
        Some(range) => {
            writer.put_u8(OPT_SOME);
            writer.put_f64_bits(f64::from(range.start()));
            writer.put_u8(OPT_SOME);
            writer.put_f64_bits(f64::from(range.end()));
        }
    }
}

fn encode_instrument(writer: &mut WireWriter, inst: &Instrument) {
    writer.put_str(inst.name());
    writer.put_usize_as_u32(inst.samples().len());
    for sample in inst.samples() {
        encode_sample(writer, sample);
    }
    writer.put_usize_as_u32(inst.keymap().len());
    writer.put_bytes(inst.keymap());
    encode_envelope(writer, inst.volume_envelope());
    encode_envelope(writer, inst.panning_envelope());
    writer.put_f64_bits(f64::from(inst.vibrato_type().as_u8()));
    writer.put_f64_bits(f64::from(inst.vibrato_sweep()));
    writer.put_f64_bits(f64::from(inst.vibrato_depth()));
    writer.put_f64_bits(f64::from(inst.vibrato_rate()));
    writer.put_f64_bits(f64::from(inst.fadeout()));
}

pub(crate) fn encode_module_body(writer: &mut WireWriter, module: &Module) {
    writer.put_u8(format_tag(module.format()));
    encode_playback_rules(writer, module.rules());
    writer.put_str(module.title());
    writer.put_str(module.tracker());
    writer.put_f64_bits(f64::from(module.channels().get()));
    match module.channel_pans() {
        None => writer.put_u8(OPT_NONE),
        Some(pans) => {
            writer.put_u8(OPT_SOME);
            writer.put_usize_as_u32(pans.len());
            for pan in pans {
                writer.put_f64_bits(pan.get());
            }
        }
    }
    writer.put_f64_slice_from(module.orders());
    writer.put_f64_slice_from(module.sequence_ends());
    match module.jump_targets() {
        None => writer.put_u8(OPT_NONE),
        Some(targets) => {
            writer.put_u8(OPT_SOME);
            writer.put_f64_slice_from(targets);
        }
    }
    writer.put_f64_bits(f64::from(module.restart_order()));
    writer.put_usize_as_u32(module.patterns().len());
    for pattern in module.patterns() {
        writer.put_f64_bits(f64::from(pattern.rows().get()));
        writer.put_usize_as_u32(pattern.cells().len());
        writer.put_bytes(pattern.cells());
    }
    writer.put_usize_as_u32(module.instruments().len());
    for inst in module.instruments() {
        encode_instrument(writer, inst);
    }
    writer.put_f64_bits(f64::from(module.default_speed().get()));
    writer.put_f64_bits(module.default_tempo().get());
    writer.put_f64_bits(f64::from(module.global_volume().get()));
    writer.put_f64_bits(module.amplification().get());
    encode_module_extra(writer, module);
    encode_impulse(writer, module.impulse());
}
