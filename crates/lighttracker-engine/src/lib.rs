//! Pure tracker module parser and playback engine (`#![no_std]` with `alloc`).
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod convert;
mod formats;
mod math;
mod model;
mod notation;
mod parse;
mod playback;
mod tables;

pub use model::{
    Amplification, ArpeggioRule, AutoVibrato, BYTE_WORD_TABLE_LEN, CELL_BYTES, CellField,
    CellWords, ChannelCount, ChannelFinetune, ChannelPan, ClampedEnvelopePoints, CommandsSet,
    DelayedSampleRule, DiagnosticsModelError, DuplicateAction, DuplicateCheck,
    EFFECT_WORD_TABLE_LEN, ENVELOPE_MAX, EffectMemory, Envelope, EnvelopeLoop, EnvelopeName,
    EnvelopePoint, EnvelopeSettings, EnvelopeValue, ExcessEnvelopePoints, ExtendedPanRule,
    ExtraOrders, FADE_FULL, FarError, FarField, FarRefusal, FilePart, FilterMacro, FirstTickWaves,
    FormatCellWords, FormatDescriptor, FormatRefusal, FrequencyModel, GainRamp, GlissandoRule,
    GlobalVolume, IMPULSE_CHANNELS, IMPULSE_NOTES, Impulse, ImpulseChannel, ImpulseEnvelope,
    ImpulseEnvelopeParts, ImpulseExtensions, ImpulseField, ImpulseFilterRule, ImpulseFlags,
    ImpulseInstrument, ImpulseInstrumentParts, ImpulseMacros, ImpulseModelError, ImpulsePan,
    ImpulseParts, ImpulseSample, ImpulseSampleParts, ImpulseSong, ImpulseVibratoWave, Instrument,
    InstrumentModelError, InstrumentPart, InstrumentParts, InvalidSampleLoopLength,
    InvalidVibratoTypeByte, ItError, ItField, ItRefusal, KEY_OFF_NOTE, KEYMAP_NOTES, KeyboardEntry,
    KeymapOutOfRangeCount, LAST_NOTE, LoopKind, LoopName, LoopSpan, MAX_CHANNELS,
    MAX_ENVELOPE_POINTS, MAX_EXACT_F64_INT_U64, MAX_PATTERN_ROWS, MIDDLE_C_RATE,
    MISSING_PATTERN_ROWS, MODULE_EXTENSIONS, MODULE_FORMATS, MODULE_MAX_BYTES, MiddleCNotes,
    MiddleCRate, MissingPatternRule, ModError, ModField, ModFilterRule, ModRefusal, Module,
    ModuleError, ModuleFormat, ModuleParts, MtmError, MtmField, MtmRefusal, NOTE_NAMES,
    NewNoteAction, NonEmptyVec, NoteOffsetRule, OPL_MIDDLE_C_HZ, OPL_PATCH_BYTES, OffsetPastLoop,
    OldXmVersion, OutOfRangeGlobalVolume, OutOfRangeImpulseValue, OutOfRangeOrderIndex,
    OutOfRangePatternRows, OutOfRangeSampleCount, OutOfRangeSampleRate, OutOfRangeSampleVolume,
    OutOfRangeSpeed, OutOfRangeTempo, OversizedByteCount, PLAY_AS, PLAY_AS_DEFAULT, PanLaw,
    ParseWarning, Parsed, Pattern, PatternCellCount, PatternDelayRepeats, PatternPart, PatternRows,
    PeriodLimits, PitchEnvelopeTarget, PlayAs, PlaybackRules, READ_FORMATS, RandomWaveRule,
    RelativeNotes, RetriggerRule, S3mError, S3mField, S3mRefusal, SUPPORTED_EXTENSIONS,
    SUPPORTED_MEDIA_TYPES, Sample, SampleEndDecay, SampleFinetune, SampleIndex, SampleLoop,
    SampleLoops, SamplePart, SampleParts, SampleVolume, SampleVolumeRule, ScreamTrackerRuleOptions,
    SetFinetuneRule, ShortHeaderBytes, Six69Error, Six69Field, Six69Refusal, SongModelError,
    SongTimeline, StmError, StmField, StmRefusal, TICK_SECONDS_AT_ONE_BPM, Tempo, TempoFrom,
    TickFrames, TonePortaOnStopped, TrackPart, TremoloDepth, TremorCount, Tuning, UltError,
    UltField, UltRefusal, VibratoType, VolumeSlideTiming, XmError, XmField, XmRefusal,
    file_input_accept, next_order, opl_wave_step, order_after, read_formats_words,
    read_trackers_words, rows_of, song_title,
};
pub use notation::cell_words;
pub use parse::{Recognition, format_of, parse_module, parse_module_with, recognize_module};
pub use playback::{
    ChannelView, Engine, EngineView, GAIN_DB_LEAST, GAIN_DB_MOST, GAIN_DB_NEUTRAL, GainError,
    INTERPOLATION_DEFAULT, INTERPOLATION_MODES, InterpolationMode, MOD_FILTER_DEFAULT, MOD_FILTERS,
    ModFilter, PassTimeline, PlaybackMode, RenderError, STEREO_SEPARATION_LEAST,
    STEREO_SEPARATION_MOST, STEREO_SEPARATION_NEUTRAL, SeekError, Song, StereoSeparationError,
    SubsongError, clamp_gain_db, clamp_seek_target, clamp_stereo_separation,
};

pub use math::round_half_up;

#[cfg(any(test, feature = "test-api"))]
pub use convert::f64_to_f32;

#[cfg(any(test, feature = "test-api"))]
pub use formats::{
    S3M_SIGNATURE, SCREAM_TRACKER_CODES, ULT_SIGNATURE, XM_MAGIC, fast_tracker_rules,
    instrument_of_sample, list_with_song, outside_protracker_mode_rules, parse_far, parse_it,
    parse_mod, parse_mtm, parse_s3m, parse_six69, parse_stm, parse_ult, parse_xm, protracker_rules,
    scream_tracker_rules, song_of,
};

#[cfg(any(test, feature = "test-api"))]
pub use math::{floor, log2, math_call_counts, pow, set_math_call_counting, sin, sqrt, tanh};

#[cfg(any(test, feature = "test-api"))]
pub use notation::format_cell_words;

#[cfg(any(test, feature = "test-api"))]
pub use playback::{
    Channel, Direction, EngineSnapshot, EngineState, FinishObserver, MixObserver, NoteRules,
    OplStage, OplTables, OplVoice, SnapshotInterval, SnapshotIntervalError, SnapshotRestoreCounts,
    VibratoShare, VoiceFilter, advance_song_frame, arpeggio_period, clamp_held_period,
    clamp_played_period, create_opl_voice, find_snapshot, finetune_rate, finish_frames,
    finish_frames_mono, has_played, mark_row, measure_pass_with_interval, measure_song,
    middle_c_period, mix, mix_mono, move_to, note_period, passes_measured_count, pattern_at,
    period_frequency, play_tick, release_opl_voice, restart, restore_opl_into, restore_snapshot,
    retrig_volume_of, ruled_period, skip_channels, skip_frames, slid_period, slide_cuts,
    slide_step, snapshot_of, snapshot_opl, start_pass, starting_pan, step_opl_frame, strike,
    trigger_opl_patch, vibrato_period,
};

#[cfg(any(test, feature = "test-api"))]
pub use tables::{
    COMPOSER_669_BALANCE_STEP, Effect, Extended, ExtraFine, PAN64_FIRST, PAN64_LAST,
    PROTRACKER_FIRST_NOTE, PROTRACKER_PERIODS, RetrigVolume, SCREAM_TRACKER_PERIODS, St3Extended,
    UNPLAYED_LETTER_BASE, VolumeCommand, effect_of, extended_of, extra_fine_of,
    speed_of_tempo_byte, st3_extended_of, tempo_of_tempo_byte, volume_command_of,
};
