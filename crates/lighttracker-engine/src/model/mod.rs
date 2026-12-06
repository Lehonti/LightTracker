pub(crate) mod diagnostics;
pub(crate) mod formats;
pub(crate) mod impulse;
pub(crate) mod instrument;
pub(crate) mod order_list;
pub(crate) mod refusals;
pub(crate) mod rule_axes;
pub(crate) mod rules;
pub(crate) mod song;
pub(crate) mod song_views;

pub use diagnostics::{
    ClampedEnvelopePoints, DiagnosticsModelError, EnvelopeName, ExcessEnvelopePoints, FilePart,
    InstrumentPart, InvalidSampleLoopLength, InvalidVibratoTypeByte, KeymapOutOfRangeCount,
    LoopName, MAX_EXACT_F64_INT_U64, OldXmVersion, OutOfRangeGlobalVolume, OutOfRangeImpulseValue,
    OutOfRangeOrderIndex, OutOfRangePatternRows, OutOfRangeSampleCount, OutOfRangeSampleRate,
    OutOfRangeSampleVolume, OutOfRangeSpeed, OutOfRangeTempo, OversizedByteCount, ParseWarning,
    PatternCellCount, PatternPart, SampleIndex, SamplePart, ShortHeaderBytes, TrackPart,
};
pub use formats::{
    FormatDescriptor, MODULE_EXTENSIONS, MODULE_FORMATS, ModuleFormat, READ_FORMATS,
    SUPPORTED_EXTENSIONS, SUPPORTED_MEDIA_TYPES, file_input_accept, read_formats_words,
    read_trackers_words,
};
pub use impulse::{
    AutoVibrato, DuplicateAction, DuplicateCheck, FilterMacro, IMPULSE_CHANNELS, IMPULSE_NOTES,
    Impulse, ImpulseChannel, ImpulseEnvelope, ImpulseEnvelopeParts, ImpulseField, ImpulseFlags,
    ImpulseInstrument, ImpulseInstrumentParts, ImpulseMacros, ImpulseModelError, ImpulsePan,
    ImpulseParts, ImpulseSample, ImpulseSampleParts, ImpulseSong, ImpulseVibratoWave,
    KeyboardEntry, NewNoteAction, PitchEnvelopeTarget,
};
pub(crate) use instrument::OPL_MULT2;
pub use instrument::{
    ENVELOPE_MAX, Envelope, EnvelopeLoop, EnvelopePoint, EnvelopeSettings, EnvelopeValue,
    FADE_FULL, Instrument, InstrumentModelError, InstrumentParts, KEYMAP_NOTES, LoopKind, LoopSpan,
    MAX_ENVELOPE_POINTS, MIDDLE_C_RATE, MiddleCRate, NonEmptyVec, OPL_MIDDLE_C_HZ, OPL_PATCH_BYTES,
    Sample, SampleLoop, SampleParts, SampleVolume, Tuning, VibratoType, opl_wave_step,
};
pub use order_list::ExtraOrders;
pub use refusals::{
    FarError, FarField, FarRefusal, FormatRefusal, ItError, ItField, ItRefusal, ModError, ModField,
    ModRefusal, ModuleError, MtmError, MtmField, MtmRefusal, S3mError, S3mField, S3mRefusal,
    Six69Error, Six69Field, Six69Refusal, StmError, StmField, StmRefusal, UltError, UltField,
    UltRefusal, XmError, XmField, XmRefusal,
};
pub use rule_axes::{
    ArpeggioRule, ChannelFinetune, CommandsSet, DelayedSampleRule, EffectMemory, ExtendedPanRule,
    FirstTickWaves, FrequencyModel, GainRamp, GlissandoRule, ImpulseExtensions, ImpulseFilterRule,
    MiddleCNotes, MissingPatternRule, ModFilterRule, NoteOffsetRule, OffsetPastLoop, PLAY_AS,
    PLAY_AS_DEFAULT, PanLaw, PatternDelayRepeats, PeriodLimits, PlayAs, RandomWaveRule,
    RelativeNotes, RetriggerRule, SampleEndDecay, SampleFinetune, SampleLoops, SampleVolumeRule,
    SetFinetuneRule, TempoFrom, TickFrames, TonePortaOnStopped, TremoloDepth, TremorCount,
    VolumeSlideTiming,
};
pub use rules::{PlaybackRules, ScreamTrackerRuleOptions};
pub use song::{
    Amplification, CELL_BYTES, CellField, ChannelCount, ChannelPan, GlobalVolume, KEY_OFF_NOTE,
    LAST_NOTE, MAX_CHANNELS, MAX_PATTERN_ROWS, MISSING_PATTERN_ROWS, MODULE_MAX_BYTES, Module,
    ModuleParts, NOTE_NAMES, Parsed, Pattern, PatternRows, SongModelError, TICK_SECONDS_AT_ONE_BPM,
    Tempo, next_order, order_after, rows_of,
};
pub use song_views::{
    BYTE_WORD_TABLE_LEN, CellWords, EFFECT_WORD_TABLE_LEN, FormatCellWords, SongTimeline,
    song_title,
};
