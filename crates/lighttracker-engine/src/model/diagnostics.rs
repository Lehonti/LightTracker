use core::fmt;
use core::num::{NonZeroU8, NonZeroU16, NonZeroU32};

use crate::model::impulse::{ImpulseField, MAX_IMPULSE_ENVELOPE_NODES};

pub const MAX_EXACT_F64_INT_U64: u64 = 9_007_199_254_740_991;
const MAX_SHORT_HEADER_BYTES: u16 = 275;
const MAX_ORDER_OUT_OF_RANGE: u16 = 65_534;
const MAX_OLD_XM_VERSION: u16 = 0x0103;
const MAX_PATTERN_CELL_COUNT: u32 = 33_554_432;
const MAX_ABS_SAMPLE_LOOP_LENGTH: i64 = 4_294_967_295;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticsModelError {
    SampleIndexOutOfRange(u8),
    ShortHeaderBytesAboveMax(u16),
    OrderIndexNotOutOfRange(u16),
    SpeedNotOutOfRange(u16),
    TempoNotOutOfRange(u16),
    GlobalVolumeNotOutOfRange(u8),
    KeymapCountOutOfRange(u8),
    VibratoTypeByteValid(u8),
    EnvelopePointsNotAboveMax(u8),
    ClampedEnvelopePointsOutOfRange(u8),
    SampleVolumeNotOutOfRange(u8),
    SampleLoopLengthOutOfBounds(i64),
    SampleRateNotOutOfRange(u32),
    PatternCellCountOutOfBounds(u32),
    OversizedBytesOutOfBounds(u64),
    XmVersionNotOld(u16),
    ImpulseValueNotOutOfRange(i32),
    SampleCountNotOutOfRange(u16),
    PatternRowsNotOutOfRange(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InstrumentPart(pub NonZeroU8);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SampleIndex(NonZeroU8);
impl SampleIndex {
    pub const ONE: Self = Self(NonZeroU8::MIN);
    /// # Errors
    /// Returns [`DiagnosticsModelError::SampleIndexOutOfRange`] when `raw == 0` or `raw > 32`.
    pub fn new(raw: u8) -> Result<Self, DiagnosticsModelError> {
        NonZeroU8::new(raw)
            .filter(|_| raw <= 32)
            .map(Self)
            .ok_or(DiagnosticsModelError::SampleIndexOutOfRange(raw))
    }
    pub const fn get(self) -> NonZeroU8 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SamplePart {
    pub instrument: InstrumentPart,
    pub sample: SampleIndex,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PatternPart(pub u8);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TrackPart(pub NonZeroU16);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilePart {
    Header,
    OrderTable,
    Pattern(PatternPart),
    Instrument(InstrumentPart),
    Sample(SamplePart),
    Track(TrackPart),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnvelopeName {
    Volume,
    Panning,
    /// IT pitch or filter-cutoff envelope.
    Pitch,
}

impl EnvelopeName {
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Volume => "volume",
            Self::Panning => "panning",
            Self::Pitch => "pitch",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoopName {
    Loop,
    Sustain,
}

impl LoopName {
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Loop => "loop",
            Self::Sustain => "sustain loop",
        }
    }
}

macro_rules! impl_plain_range {
    ($name:ident($inner:ty), |$v:ident| $cond:expr => $err:ident) => {
        impl $name {
            /// # Errors
            /// Returns [`DiagnosticsModelError`] when `$v` lies outside this diagnostic's valid domain.
            pub const fn new($v: $inner) -> Result<Self, DiagnosticsModelError> {
                if $cond {
                    Ok(Self($v))
                } else {
                    Err(DiagnosticsModelError::$err($v))
                }
            }
            pub const fn get(self) -> $inner {
                self.0
            }
        }
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShortHeaderBytes(u16);
impl_plain_range!(ShortHeaderBytes(u16), |v| v <= MAX_SHORT_HEADER_BYTES => ShortHeaderBytesAboveMax);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutOfRangeOrderIndex(u16);
impl_plain_range!(OutOfRangeOrderIndex(u16), |v| v <= MAX_ORDER_OUT_OF_RANGE => OrderIndexNotOutOfRange);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutOfRangeSpeed(u16);
impl_plain_range!(OutOfRangeSpeed(u16), |v| v == 0 || v > 31 => SpeedNotOutOfRange);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutOfRangeTempo(u16);
impl_plain_range!(OutOfRangeTempo(u16), |v| v < 33 || v > 255 => TempoNotOutOfRange);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutOfRangeGlobalVolume(u8);
impl_plain_range!(OutOfRangeGlobalVolume(u8), |v| v == 0 || v > 64 => GlobalVolumeNotOutOfRange);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeymapOutOfRangeCount(NonZeroU8);
impl KeymapOutOfRangeCount {
    /// # Errors
    /// Returns [`DiagnosticsModelError::KeymapCountOutOfRange`] when `notes == 0` or `notes > 96`.
    pub fn new(notes: u8) -> Result<Self, DiagnosticsModelError> {
        NonZeroU8::new(notes)
            .filter(|_| notes <= 96)
            .map(Self)
            .ok_or(DiagnosticsModelError::KeymapCountOutOfRange(notes))
    }
    pub const fn get(self) -> NonZeroU8 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InvalidVibratoTypeByte(u8);
impl_plain_range!(InvalidVibratoTypeByte(u8), |v| v > 3 => VibratoTypeByteValid);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExcessEnvelopePoints {
    stated: u8,
    kept: NonZeroU8,
}
impl ExcessEnvelopePoints {
    /// # Errors
    /// Returns [`DiagnosticsModelError::EnvelopePointsNotAboveMax`] if `kept == 0` or `stated <= kept`.
    pub fn new(stated: u8, kept: u8) -> Result<Self, DiagnosticsModelError> {
        NonZeroU8::new(kept)
            .filter(|most| stated > most.get())
            .map(|most| Self { stated, kept: most })
            .ok_or(DiagnosticsModelError::EnvelopePointsNotAboveMax(stated))
    }
    /// Header-declared point count.
    pub const fn get(self) -> u8 {
        self.stated
    }
    /// Format cap kept by the reader.
    pub const fn kept(self) -> NonZeroU8 {
        self.kept
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClampedEnvelopePoints(NonZeroU8);
impl ClampedEnvelopePoints {
    /// # Errors
    /// Returns [`DiagnosticsModelError::ClampedEnvelopePointsOutOfRange`] if `points == 0` or `points > 25`.
    pub fn new(points: u8) -> Result<Self, DiagnosticsModelError> {
        NonZeroU8::new(points)
            .filter(|_| usize::from(points) <= MAX_IMPULSE_ENVELOPE_NODES)
            .map(Self)
            .ok_or(DiagnosticsModelError::ClampedEnvelopePointsOutOfRange(
                points,
            ))
    }
    pub const fn get(self) -> NonZeroU8 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutOfRangeSampleVolume(u8);
impl_plain_range!(OutOfRangeSampleVolume(u8), |v| v > 16 => SampleVolumeNotOutOfRange);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InvalidSampleLoopLength(i64);
impl_plain_range!(
    InvalidSampleLoopLength(i64),
    |v| v >= -MAX_ABS_SAMPLE_LOOP_LENGTH && v <= MAX_ABS_SAMPLE_LOOP_LENGTH => SampleLoopLengthOutOfBounds
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutOfRangeSampleRate(u32);
impl_plain_range!(OutOfRangeSampleRate(u32), |v| v < 1_024 || v > 65_535 => SampleRateNotOutOfRange);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PatternCellCount(NonZeroU32);
impl PatternCellCount {
    /// # Errors
    /// Returns [`DiagnosticsModelError::PatternCellCountOutOfBounds`] when `cells == 0` or `cells > 33_554_432`.
    pub fn new(cells: u32) -> Result<Self, DiagnosticsModelError> {
        NonZeroU32::new(cells)
            .filter(|_| cells <= MAX_PATTERN_CELL_COUNT)
            .map(Self)
            .ok_or(DiagnosticsModelError::PatternCellCountOutOfBounds(cells))
    }
    pub const fn get(self) -> NonZeroU32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OversizedByteCount(u64);
impl_plain_range!(
    OversizedByteCount(u64),
    |v| v > 67_108_864 && v <= MAX_EXACT_F64_INT_U64 => OversizedBytesOutOfBounds
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OldXmVersion(u16);
impl_plain_range!(OldXmVersion(u16), |v| v <= MAX_OLD_XM_VERSION => XmVersionNotOld);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutOfRangeImpulseValue {
    field: ImpulseField,
    stated: i32,
}
impl OutOfRangeImpulseValue {
    /// # Errors
    /// Returns [`DiagnosticsModelError::ImpulseValueNotOutOfRange`] when `stated` lies within `field`'s range.
    pub fn new(field: ImpulseField, stated: i32) -> Result<Self, DiagnosticsModelError> {
        let (least, most) = field.range();
        if (least..=most).contains(&stated) {
            Err(DiagnosticsModelError::ImpulseValueNotOutOfRange(stated))
        } else {
            Ok(Self { field, stated })
        }
    }
    pub const fn field(self) -> ImpulseField {
        self.field
    }
    pub const fn stated(self) -> i32 {
        self.stated
    }
    /// Nearest endpoint of `self.field().range()`.
    pub const fn played(self) -> i32 {
        let (least, most) = self.field.range();
        if self.stated < least { least } else { most }
    }
}

/// IT sample count exceeding `255`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutOfRangeSampleCount(u16);
impl_plain_range!(OutOfRangeSampleCount(u16), |v| v > 255 => SampleCountNotOutOfRange);

/// IT pattern row count outside `1..=1024`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutOfRangePatternRows(u16);
impl_plain_range!(OutOfRangePatternRows(u16), |v| v == 0 || v > 1024 => PatternRowsNotOutOfRange);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseWarning {
    Truncated {
        what: FilePart,
    },
    ShortHeader {
        what: FilePart,
        bytes: ShortHeaderBytes,
    },
    OrderOutOfRange {
        order: OutOfRangeOrderIndex,
        pattern: u8,
    },
    RestartOutOfRange {
        restart_order: u16,
    },
    SpeedOutOfRange {
        speed: OutOfRangeSpeed,
    },
    TempoOutOfRange {
        tempo: OutOfRangeTempo,
    },
    GlobalVolumeOutOfRange {
        global_volume: OutOfRangeGlobalVolume,
    },
    KeymapOutOfRange {
        what: InstrumentPart,
        notes: KeymapOutOfRangeCount,
    },
    VibratoTypeOutOfRange {
        what: InstrumentPart,
        vibrato_type: InvalidVibratoTypeByte,
    },
    EnvelopePointsOutOfRange {
        what: InstrumentPart,
        envelope: EnvelopeName,
        points: ExcessEnvelopePoints,
    },
    EnvelopeValueOutOfRange {
        what: InstrumentPart,
        envelope: EnvelopeName,
        points: ClampedEnvelopePoints,
    },
    EnvelopeSustainOutOfRange {
        what: InstrumentPart,
        envelope: EnvelopeName,
        sustain_point: NonZeroU8,
    },
    EnvelopeLoopOutOfRange {
        what: InstrumentPart,
        envelope: EnvelopeName,
        loop_name: LoopName,
        loop_start: u8,
        loop_end: u8,
    },
    SampleVolumeOutOfRange {
        what: SamplePart,
        volume: OutOfRangeSampleVolume,
    },
    SampleLoopOutOfRange {
        what: SamplePart,
        loop_name: LoopName,
        loop_start: u32,
        loop_length: InvalidSampleLoopLength,
    },
    SampleRateOutOfRange {
        what: SamplePart,
        rate: OutOfRangeSampleRate,
    },
    /// Unreadable sample (S3M packed or OpenMPT IT FM patch); plays silent.
    SamplePacked {
        what: SamplePart,
    },
    /// Undefined S3M instrument type (> 7); plays silent.
    OplSilent {
        what: InstrumentPart,
    },
    NoteOutOfRange {
        what: PatternPart,
        cells: PatternCellCount,
    },
    NotePastModRange {
        what: PatternPart,
        cells: PatternCellCount,
    },
    VolumeOutOfRange {
        what: PatternPart,
        cells: PatternCellCount,
    },
    EffectNotPlayed {
        what: PatternPart,
        cells: PatternCellCount,
    },
    VolumeNotPlayed {
        what: PatternPart,
        cells: PatternCellCount,
    },
    /// IT field value clamped to its valid range.
    ImpulseValueOutOfRange {
        what: FilePart,
        value: OutOfRangeImpulseValue,
    },
    /// IT envelope loop or sustain loop truncated to existing nodes.
    EnvelopeLoopCut {
        what: InstrumentPart,
        envelope: EnvelopeName,
        loop_name: LoopName,
    },
    /// IT header declares more than 255 samples; excess dropped.
    SampleCountOutOfRange {
        samples: OutOfRangeSampleCount,
    },
    /// IT pattern rows outside `1..=1024`; plays as 64 empty rows.
    PatternRowsOutOfRange {
        what: PatternPart,
        rows: OutOfRangePatternRows,
    },
    /// 1024-row IT pattern truncated to the 1023-row model limit.
    PatternRowLeftOut {
        what: PatternPart,
    },
    /// IT pattern cells past channel 64; ignored.
    CellsPastLastChannel {
        what: PatternPart,
        cells: PatternCellCount,
    },
}

impl ParseWarning {
    /// `true` if the reader repaired or clamped data; `false` if data was dropped or silenced.
    #[must_use]
    pub const fn is_repair(self) -> bool {
        match self {
            Self::Truncated { .. }
            | Self::ShortHeader { .. }
            | Self::OrderOutOfRange { .. }
            | Self::RestartOutOfRange { .. }
            | Self::SpeedOutOfRange { .. }
            | Self::TempoOutOfRange { .. }
            | Self::GlobalVolumeOutOfRange { .. }
            | Self::KeymapOutOfRange { .. }
            | Self::VibratoTypeOutOfRange { .. }
            | Self::EnvelopePointsOutOfRange { .. }
            | Self::EnvelopeValueOutOfRange { .. }
            | Self::SampleVolumeOutOfRange { .. }
            | Self::SampleLoopOutOfRange { .. }
            | Self::SampleRateOutOfRange { .. }
            | Self::NotePastModRange { .. }
            | Self::VolumeOutOfRange { .. }
            | Self::ImpulseValueOutOfRange { .. }
            | Self::EnvelopeLoopCut { .. }
            | Self::PatternRowsOutOfRange { .. } => true,
            Self::EnvelopeSustainOutOfRange { .. }
            | Self::EnvelopeLoopOutOfRange { .. }
            | Self::SampleCountOutOfRange { .. }
            | Self::PatternRowLeftOut { .. }
            | Self::CellsPastLastChannel { .. }
            | Self::SamplePacked { .. }
            | Self::OplSilent { .. }
            | Self::NoteOutOfRange { .. }
            | Self::EffectNotPlayed { .. }
            | Self::VolumeNotPlayed { .. } => false,
        }
    }
}

impl fmt::Display for DiagnosticsModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl core::error::Error for DiagnosticsModelError {}
