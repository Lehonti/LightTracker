use alloc::boxed::Box;
use core::fmt;
use core::num::{NonZeroU8, NonZeroU16};

use crate::model::diagnostics::ParseWarning;
use crate::model::formats::ModuleFormat;
use crate::model::impulse::{Impulse, ImpulseModelError, ImpulseParts};
use crate::model::instrument::{Instrument, NonEmptyVec};
use crate::model::order_list::ExtraOrders;
use crate::model::rules::PlaybackRules;

pub const CELL_BYTES: usize = 5;
pub const LAST_NOTE: u8 = 96;
pub const KEY_OFF_NOTE: u8 = 97;
pub const MISSING_PATTERN_ROWS: u16 = 64;
pub const MAX_PATTERN_ROWS: u16 = 1_023;
pub const MAX_CHANNELS: u8 = 64;
const MAX_PATTERNS: usize = 256;
pub(crate) const MAX_INSTRUMENTS: usize = 255;
pub(crate) const MAX_ORDERS: usize = 65_535;
pub const TICK_SECONDS_AT_ONE_BPM: f64 = 2.5;
pub const MODULE_MAX_BYTES: usize = 64 * 1024 * 1024;
pub const NOTE_NAMES: [&str; 12] = [
    "C-", "C#", "D-", "D#", "E-", "F-", "F#", "G-", "G#", "A-", "A#", "B-",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CellField {
    Note = 0,
    Instrument = 1,
    Volume = 2,
    Effect = 3,
    Parameter = 4,
}

impl CellField {
    const fn as_u8(self) -> u8 {
        match self {
            Self::Note => 0,
            Self::Instrument => 1,
            Self::Volume => 2,
            Self::Effect => 3,
            Self::Parameter => 4,
        }
    }
    pub const fn offset(self) -> usize {
        match self {
            Self::Note => 0,
            Self::Instrument => 1,
            Self::Volume => 2,
            Self::Effect => 3,
            Self::Parameter => 4,
        }
    }
}

impl From<CellField> for u8 {
    fn from(field: CellField) -> Self {
        field.as_u8()
    }
}
impl From<CellField> for usize {
    fn from(field: CellField) -> Self {
        field.offset()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SongModelError {
    PatternRowsOutOfRange(u16),
    PatternCellLengthMismatch(usize, usize),
    ChannelCountOutOfRange(u8),
    ChannelPanOutOfBounds(u64),
    ChannelPanCountMismatch(usize, usize),
    TooManyOrders(usize),
    SequenceEndsNotStrictlyAscendingOrPastEnd,
    JumpTargetsInvalid,
    JumpTargetsRedundant,
    ExtraOrdersInvalid,
    TooManyPatterns(usize),
    PatternChannelsMismatch(usize),
    TooManyInstruments(usize),
    TempoOutOfBounds(u64),
    GlobalVolumeAboveMax(u8),
    AmplificationOutOfBounds(u64),
    NonFiniteOrNegativeTimelineSeconds(u64),
    InvalidEffectWordTable,
    InvalidFormatCellWordsLength,
    /// Returned by [`Module::new`] for [`ModuleFormat::It`] (use [`Module::new_impulse`]).
    ImpulsePartsMissing,
    Impulse(ImpulseModelError),
}

impl fmt::Display for SongModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl core::error::Error for SongModelError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChannelCount(NonZeroU8);
impl ChannelCount {
    /// # Errors
    /// Returns [`SongModelError::ChannelCountOutOfRange`] when `raw == 0` or `raw > 64`.
    pub fn new(raw: u8) -> Result<Self, SongModelError> {
        NonZeroU8::new(raw)
            .filter(|_| raw <= MAX_CHANNELS)
            .map(Self)
            .ok_or(SongModelError::ChannelCountOutOfRange(raw))
    }
    pub const fn get(self) -> u8 {
        self.0.get()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PatternRows(NonZeroU16);
impl PatternRows {
    /// # Errors
    /// Returns [`SongModelError::PatternRowsOutOfRange`] when `raw == 0` or `raw > 1023`.
    pub fn new(raw: u16) -> Result<Self, SongModelError> {
        NonZeroU16::new(raw)
            .filter(|_| raw <= MAX_PATTERN_ROWS)
            .map(Self)
            .ok_or(SongModelError::PatternRowsOutOfRange(raw))
    }
    pub const fn get(self) -> u16 {
        self.0.get()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    rows: PatternRows,
    channels: ChannelCount,
    cells: Box<[u8]>,
}

impl Pattern {
    /// # Errors
    /// Returns [`SongModelError::PatternCellLengthMismatch`] when `cells.len() != rows * channels * 5`.
    pub fn new(
        rows: PatternRows,
        channels: ChannelCount,
        cells: Box<[u8]>,
    ) -> Result<Self, SongModelError> {
        let expected = usize::from(rows.get())
            .saturating_mul(usize::from(channels.get()))
            .saturating_mul(CELL_BYTES);
        let actual = cells.len();
        (actual == expected)
            .then_some(Self {
                rows,
                channels,
                cells,
            })
            .ok_or(SongModelError::PatternCellLengthMismatch(expected, actual))
    }
    pub const fn rows(&self) -> PatternRows {
        self.rows
    }
    pub const fn channels(&self) -> ChannelCount {
        self.channels
    }
    pub fn cells(&self) -> &[u8] {
        &self.cells
    }
}

macro_rules! impl_f64_newtype {
    ($name:ident, |$v:ident| $cond:expr => $err:ident) => {
        impl $name {
            /// # Errors
            /// Returns [`SongModelError`] when `$v` is non-finite or outside this field's domain.
            pub fn new($v: f64) -> Result<Self, SongModelError> {
                ($cond)
                    .then_some(Self($v))
                    .ok_or(SongModelError::$err($v.to_bits()))
            }
            pub const fn get(self) -> f64 {
                self.0
            }
            pub const fn to_bits(self) -> u64 {
                self.0.to_bits()
            }
            pub const fn bit_eq(self, other: Self) -> bool {
                self.0.to_bits() == other.0.to_bits()
            }
        }
    };
}

#[derive(Debug, Clone, Copy)]
pub struct ChannelPan(f64);
impl_f64_newtype!(ChannelPan, |v| v.is_finite() && (0.0..=255.0).contains(&v) => ChannelPanOutOfBounds);

#[derive(Debug, Clone, Copy)]
pub struct Tempo(f64);
impl_f64_newtype!(Tempo, |v| v.is_finite() && v > 0.0 && v <= 255.0 => TempoOutOfBounds);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlobalVolume(u8);
impl GlobalVolume {
    /// # Errors
    /// Returns [`SongModelError::GlobalVolumeAboveMax`] when `value > 64`.
    pub fn new(value: u8) -> Result<Self, SongModelError> {
        (value <= 64)
            .then_some(Self(value))
            .ok_or(SongModelError::GlobalVolumeAboveMax(value))
    }
    pub const fn get(self) -> u8 {
        self.0
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Amplification(f64);
impl_f64_newtype!(Amplification, |v| v.is_finite() && v > 0.0 => AmplificationOutOfBounds);

#[derive(Debug, Clone)]
pub struct ModuleParts {
    pub format: ModuleFormat,
    pub rules: PlaybackRules,
    pub title: Box<str>,
    pub tracker: Box<str>,
    pub channels: ChannelCount,
    pub channel_pans: Option<Box<[ChannelPan]>>,
    pub orders: NonEmptyVec<u8>,
    pub sequence_ends: Box<[u16]>,
    pub jump_targets: Option<Box<[u16]>>,
    pub extra_orders: Option<Box<ExtraOrders>>,
    pub message: Option<Box<[Box<str>]>>,
    pub restart_order: u16,
    pub patterns: Box<[Pattern]>,
    pub instruments: Box<[Instrument]>,
    pub default_speed: NonZeroU8,
    pub default_tempo: Tempo,
    pub global_volume: GlobalVolume,
    pub amplification: Amplification,
}

#[derive(Debug, Clone)]
pub struct Module {
    inner: ModuleParts,
    impulse: Option<Box<Impulse>>,
}

impl Module {
    /// # Errors
    /// Returns [`SongModelError`] on invariant violation, or [`SongModelError::ImpulsePartsMissing`] for [`ModuleFormat::It`] (use [`Self::new_impulse`]).
    pub fn new(parts: ModuleParts) -> Result<Self, SongModelError> {
        if parts.format == ModuleFormat::It {
            return Err(SongModelError::ImpulsePartsMissing);
        }
        Ok(Self {
            inner: validated(parts)?,
            impulse: None,
        })
    }

    /// # Errors
    /// Returns [`SongModelError`] on shared-part violation, or [`SongModelError::Impulse`] if format != `It` or IT parts fail validation.
    pub fn new_impulse(parts: ModuleParts, impulse: ImpulseParts) -> Result<Self, SongModelError> {
        if parts.format != ModuleFormat::It {
            return Err(SongModelError::Impulse(
                ImpulseModelError::NotImpulseTracker(parts.format),
            ));
        }
        let inner = validated(parts)?;
        let impulse = Impulse::new(impulse, &inner.instruments).map_err(SongModelError::Impulse)?;
        Ok(Self {
            inner,
            impulse: Some(Box::new(impulse)),
        })
    }
}

fn validated(parts: ModuleParts) -> Result<ModuleParts, SongModelError> {
    let expected_channels = usize::from(parts.channels.get());
    if let Some(ref pans) = parts.channel_pans
        && pans.len() != expected_channels
    {
        return Err(SongModelError::ChannelPanCountMismatch(
            expected_channels,
            pans.len(),
        ));
    }
    let orders_len = parts.orders.len().get();
    if orders_len > MAX_ORDERS {
        return Err(SongModelError::TooManyOrders(orders_len));
    }
    let max_seq_end_exclusive = orders_len.saturating_sub(1);
    for (idx, &end_ord) in parts.sequence_ends.iter().enumerate() {
        let not_asc = idx
            .checked_sub(1)
            .and_then(|p| parts.sequence_ends.get(p))
            .is_some_and(|&prev| end_ord <= prev);
        if usize::from(end_ord) >= max_seq_end_exclusive || not_asc {
            return Err(SongModelError::SequenceEndsNotStrictlyAscendingOrPastEnd);
        }
    }
    if let Some(ref targets) = parts.jump_targets {
        if targets.is_empty()
            || targets.len() > MAX_ORDERS
            || targets.iter().any(|&t| usize::from(t) > orders_len)
        {
            return Err(SongModelError::JumpTargetsInvalid);
        }
        if targets.len() >= orders_len
            && targets
                .iter()
                .enumerate()
                .all(|(idx, &t)| usize::from(t) == if idx < orders_len { idx } else { orders_len })
        {
            return Err(SongModelError::JumpTargetsRedundant);
        }
    }
    if let Some(ref extra) = parts.extra_orders {
        let Some(total) = orders_len.checked_add(extra.orders().len()) else {
            return Err(SongModelError::TooManyOrders(usize::MAX));
        };
        if total > MAX_ORDERS {
            return Err(SongModelError::TooManyOrders(total));
        }
        if extra.next_order().len() != total || extra.file_scan_order().len() != total {
            return Err(SongModelError::ExtraOrdersInvalid);
        }
    }
    if parts.patterns.len() > MAX_PATTERNS {
        return Err(SongModelError::TooManyPatterns(parts.patterns.len()));
    }
    for (pattern_index, pattern) in parts.patterns.iter().enumerate() {
        if pattern.channels() != parts.channels {
            return Err(SongModelError::PatternChannelsMismatch(pattern_index));
        }
    }
    if parts.instruments.len() > MAX_INSTRUMENTS {
        return Err(SongModelError::TooManyInstruments(parts.instruments.len()));
    }
    let mut parts = parts;
    parts.message = parts
        .message
        .filter(|lines| lines.iter().any(|line| !line.is_empty()));
    Ok(parts)
}

impl Module {
    #[inline]
    pub const fn format(&self) -> ModuleFormat {
        self.inner.format
    }
    #[inline]
    pub const fn rules(&self) -> PlaybackRules {
        self.inner.rules
    }
    pub fn title(&self) -> &str {
        &self.inner.title
    }
    pub fn tracker(&self) -> &str {
        &self.inner.tracker
    }
    #[inline]
    pub const fn channels(&self) -> ChannelCount {
        self.inner.channels
    }
    pub fn channel_pans(&self) -> Option<&[ChannelPan]> {
        self.inner.channel_pans.as_deref()
    }
    #[inline]
    pub fn orders(&self) -> &[u8] {
        self.inner.orders.as_slice()
    }
    #[inline]
    pub fn sequence_ends(&self) -> &[u16] {
        &self.inner.sequence_ends
    }
    #[inline]
    pub fn jump_targets(&self) -> Option<&[u16]> {
        self.inner.jump_targets.as_deref()
    }
    /// Omitted post-end orders; `None` when all entries are in [`Self::orders`].
    #[inline]
    #[must_use]
    pub fn extra_orders(&self) -> Option<&ExtraOrders> {
        self.inner.extra_orders.as_deref()
    }
    /// Decoded song message lines; `None` when absent or all-blank.
    #[must_use]
    pub fn message(&self) -> Option<&[Box<str>]> {
        self.inner.message.as_deref()
    }
    /// Unified order count (`>= 1`) across [`Self::orders`] and [`Self::extra_orders`].
    #[inline]
    #[must_use]
    pub fn total_orders(&self) -> usize {
        self.inner.orders.len().get().saturating_add(
            self.inner
                .extra_orders
                .as_ref()
                .map_or(0, |e| e.orders().len()),
        )
    }
    /// Pattern number at unified index `0..total_orders()`.
    #[inline]
    #[must_use]
    pub fn order_pattern(&self, order: usize) -> Option<u8> {
        let primary = self.inner.orders.as_slice();
        if let Some(&pat) = primary.get(order) {
            return Some(pat);
        }
        let extra = self.inner.extra_orders.as_deref()?;
        order
            .checked_sub(primary.len())
            .and_then(|idx| extra.orders().get(idx))
            .copied()
    }
    #[inline]
    pub const fn restart_order(&self) -> u16 {
        self.inner.restart_order
    }
    #[inline]
    pub fn patterns(&self) -> &[Pattern] {
        &self.inner.patterns
    }
    #[inline]
    pub fn instruments(&self) -> &[Instrument] {
        &self.inner.instruments
    }
    pub const fn default_speed(&self) -> NonZeroU8 {
        self.inner.default_speed
    }
    pub const fn default_tempo(&self) -> Tempo {
        self.inner.default_tempo
    }
    pub const fn global_volume(&self) -> GlobalVolume {
        self.inner.global_volume
    }
    pub const fn amplification(&self) -> Amplification {
        self.inner.amplification
    }
    /// `Some` only for [`ModuleFormat::It`].
    pub fn impulse(&self) -> Option<&Impulse> {
        self.impulse.as_deref()
    }
    pub fn bit_eq(&self, other: &Self) -> bool {
        let pans_eq = match (self.channel_pans(), other.channel_pans()) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.bit_eq(*y))
            }
            (None, Some(_)) | (Some(_), None) => false,
        };
        self.format() == other.format()
            && self.rules() == other.rules()
            && self.title() == other.title()
            && self.tracker() == other.tracker()
            && self.channels() == other.channels()
            && pans_eq
            && self.inner.orders == other.inner.orders
            && self.sequence_ends() == other.sequence_ends()
            && self.jump_targets() == other.jump_targets()
            && self.extra_orders() == other.extra_orders()
            && self.message() == other.message()
            && self.restart_order() == other.restart_order()
            && self.patterns() == other.patterns()
            && self.instruments().len() == other.instruments().len()
            && self
                .instruments()
                .iter()
                .zip(other.instruments().iter())
                .all(|(a, b)| a.bit_eq(b))
            && self.default_speed() == other.default_speed()
            && self.default_tempo().bit_eq(other.default_tempo())
            && self.global_volume() == other.global_volume()
            && self.amplification().bit_eq(other.amplification())
            && self.impulse() == other.impulse()
    }
}

/// Row count of unified `order`; returns [`MISSING_PATTERN_ROWS`] (`64`) if missing or out of range.
#[must_use]
pub fn rows_of(module: &Module, order: usize) -> u16 {
    let Some(pattern_idx) = module.order_pattern(order) else {
        return MISSING_PATTERN_ROWS;
    };
    module
        .patterns()
        .get(usize::from(pattern_idx))
        .map_or(MISSING_PATTERN_ROWS, |pattern| pattern.rows().get())
}

#[must_use]
pub fn order_after(module: &Module, order: usize) -> usize {
    let orders_len = module.orders().len();
    let Some(next) = order.checked_add(1) else {
        return orders_len;
    };
    if next >= orders_len
        || u16::try_from(order)
            .is_ok_and(|ord_u16| module.sequence_ends().binary_search(&ord_u16).is_ok())
    {
        orders_len
    } else {
        next
    }
}

/// Sequential successor of unified `order` ([`ExtraOrders::next_order`] or [`order_after`]); returns `module.total_orders()` at list end.
#[must_use]
pub fn next_order(module: &Module, order: usize) -> usize {
    module.extra_orders().map_or_else(
        || order_after(module, order),
        |extra| {
            extra
                .next_order()
                .get(order)
                .map_or_else(|| module.total_orders(), |&next| usize::from(next))
        },
    )
}

#[derive(Debug, Clone)]
pub struct Parsed {
    module: Module,
    warnings: Box<[ParseWarning]>,
}

impl Parsed {
    #[must_use]
    pub fn new(module: Module, warnings: Box<[ParseWarning]>) -> Self {
        Self { module, warnings }
    }
    pub const fn module(&self) -> &Module {
        &self.module
    }
    pub fn warnings(&self) -> &[ParseWarning] {
        &self.warnings
    }
    pub fn into_parts(self) -> (Module, Box<[ParseWarning]>) {
        (self.module, self.warnings)
    }
    pub fn bit_eq(&self, other: &Self) -> bool {
        self.module.bit_eq(&other.module) && self.warnings == other.warnings
    }
}
