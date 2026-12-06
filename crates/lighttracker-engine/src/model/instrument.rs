use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;
use core::num::{NonZeroU32, NonZeroUsize};

pub const ENVELOPE_MAX: u8 = 64;
pub const MAX_ENVELOPE_POINTS: usize = 12;
pub const FADE_FULL: u16 = 32_768;
pub const OPL_PATCH_BYTES: usize = 11;
pub(crate) const MAX_INSTRUMENT_SAMPLES: usize = 32;
pub const KEYMAP_NOTES: usize = 96;
pub const MIDDLE_C_RATE: u32 = 8_363;
pub const OPL_MIDDLE_C_HZ: f64 = 261.625_565_3;
pub(crate) const OPL_MULT2: [u8; 16] = [1, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 20, 24, 24, 30, 30];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstrumentModelError {
    EmptyList,
    LoopEndOverflow(u32, u32),
    InvalidMiddleCRate(u64),
    SampleVolumeOutOfBounds(u64),
    NonFiniteOrOutOfScaleSampleFrame(usize, u32),
    StereoSampleLengthMismatch(usize, usize),
    EnvelopeValueAboveMax(u8),
    TooManyEnvelopePoints(usize),
    EnvelopeSustainPastEnd(u8, usize),
    EnvelopeLoopInvalid(u8, u8, usize),
    TooManySamples(usize),
    KeymapSampleOutOfRange(usize, u8, usize),
}

impl fmt::Display for InstrumentModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl core::error::Error for InstrumentModelError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NonEmptyVec<T> {
    items: Box<[T]>,
}

impl<T> NonEmptyVec<T> {
    #[must_use]
    pub fn from_head_and_tail(first: T, rest: Vec<T>) -> Self {
        let mut vec = Vec::with_capacity(rest.len().saturating_add(1));
        vec.push(first);
        vec.extend(rest);
        Self {
            items: vec.into_boxed_slice(),
        }
    }
    /// # Errors
    /// Returns [`InstrumentModelError::EmptyList`] when `items` is empty.
    pub fn try_from_vec(items: Vec<T>) -> Result<Self, InstrumentModelError> {
        (!items.is_empty())
            .then(|| Self {
                items: items.into_boxed_slice(),
            })
            .ok_or(InstrumentModelError::EmptyList)
    }
    #[expect(
        clippy::panic,
        clippy::missing_panics_doc,
        reason = "NonEmptyVec constructors enforce items.len() >= 1"
    )]
    pub fn first(&self) -> &T {
        let Some(head) = self.items.first() else {
            panic!("NonEmptyVec empty")
        };
        head
    }
    #[expect(
        clippy::panic,
        clippy::missing_panics_doc,
        reason = "NonEmptyVec constructors enforce items.len() >= 1"
    )]
    pub fn len(&self) -> NonZeroUsize {
        let Some(len) = NonZeroUsize::new(self.items.len()) else {
            panic!("NonEmptyVec empty")
        };
        len
    }
    pub fn as_slice(&self) -> &[T] {
        &self.items
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoopKind {
    None,
    Forward,
    PingPong,
}

/// Half-open loop span `[start, start + length)` with `start + length <= u32::MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LoopSpan {
    start: u32,
    length: NonZeroU32,
}

impl LoopSpan {
    /// # Errors
    /// Returns [`InstrumentModelError::LoopEndOverflow`] when `start + length` overflows `u32`.
    pub fn new(start: u32, length: NonZeroU32) -> Result<Self, InstrumentModelError> {
        start
            .checked_add(length.get())
            .map(|_| Self { start, length })
            .ok_or(InstrumentModelError::LoopEndOverflow(start, length.get()))
    }
    pub const fn start(self) -> u32 {
        self.start
    }
    pub const fn length(self) -> NonZeroU32 {
        self.length
    }
    pub const fn end(self) -> u32 {
        self.start.saturating_add(self.length.get())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleLoop {
    None,
    Forward(LoopSpan),
    PingPong(LoopSpan),
}

impl SampleLoop {
    /// # Errors
    /// Returns [`InstrumentModelError::LoopEndOverflow`] when `start + length` overflows `u32`.
    pub fn forward(start: u32, length: NonZeroU32) -> Result<Self, InstrumentModelError> {
        Ok(Self::Forward(LoopSpan::new(start, length)?))
    }
    /// # Errors
    /// Returns [`InstrumentModelError::LoopEndOverflow`] when `start + length` overflows `u32`.
    pub fn ping_pong(start: u32, length: NonZeroU32) -> Result<Self, InstrumentModelError> {
        Ok(Self::PingPong(LoopSpan::new(start, length)?))
    }
    pub const fn kind(self) -> LoopKind {
        match self {
            Self::None => LoopKind::None,
            Self::Forward(_) => LoopKind::Forward,
            Self::PingPong(_) => LoopKind::PingPong,
        }
    }
    pub const fn span(self) -> Option<LoopSpan> {
        match self {
            Self::None => None,
            Self::Forward(span) | Self::PingPong(span) => Some(span),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MiddleCRate(f64);
impl MiddleCRate {
    /// # Errors
    /// Returns [`InstrumentModelError::InvalidMiddleCRate`] when `rate` is non-finite or `<= 0.0`.
    pub fn new(rate: f64) -> Result<Self, InstrumentModelError> {
        (rate.is_finite() && rate > 0.0)
            .then_some(Self(rate))
            .ok_or(InstrumentModelError::InvalidMiddleCRate(rate.to_bits()))
    }
    pub const fn get(self) -> f64 {
        self.0
    }
    pub const fn to_bits(self) -> u64 {
        self.0.to_bits()
    }
    const fn bit_eq(self, other: Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Tuning {
    Relative { relative_note: i8, finetune: i8 },
    MiddleC { rate: MiddleCRate },
}

impl Tuning {
    pub const fn bit_eq(self, other: Self) -> bool {
        match (self, other) {
            (
                Self::Relative {
                    relative_note: r1,
                    finetune: f1,
                },
                Self::Relative {
                    relative_note: r2,
                    finetune: f2,
                },
            ) => r1 == r2 && f1 == f2,
            (Self::MiddleC { rate: a }, Self::MiddleC { rate: b }) => a.bit_eq(b),
            (Self::Relative { .. }, Self::MiddleC { .. })
            | (Self::MiddleC { .. }, Self::Relative { .. }) => false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SampleVolume(f64);
impl SampleVolume {
    /// # Errors
    /// Returns [`InstrumentModelError::SampleVolumeOutOfBounds`] when `value` is non-finite or outside `0.0..=64.0`.
    pub fn new(value: f64) -> Result<Self, InstrumentModelError> {
        (value.is_finite() && (0.0..=64.0).contains(&value))
            .then_some(Self(value))
            .ok_or(InstrumentModelError::SampleVolumeOutOfBounds(
                value.to_bits(),
            ))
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

#[derive(Debug, Clone)]
pub struct SampleParts {
    pub name: Box<str>,
    pub data: Box<[f32]>,
    pub right_data: Option<Box<[f32]>>,
    pub opl: Option<[u8; OPL_PATCH_BYTES]>,
    pub loop_: SampleLoop,
    pub volume: SampleVolume,
    pub panning: Option<u8>,
    pub tuning: Tuning,
}

#[derive(Debug, Clone)]
pub struct Sample {
    inner: SampleParts,
}

fn validate_frames(frames: &[f32]) -> Result<(), InstrumentModelError> {
    let mut any_bad = false;
    let chunks = frames.chunks_exact(4);
    let rem = chunks.remainder();
    for chunk in chunks {
        let [a, b, c, d] = *chunk else { continue };
        any_bad |= ((a.to_bits() & 0x7fff_ffff) > 0x3f80_0000)
            | ((b.to_bits() & 0x7fff_ffff) > 0x3f80_0000)
            | ((c.to_bits() & 0x7fff_ffff) > 0x3f80_0000)
            | ((d.to_bits() & 0x7fff_ffff) > 0x3f80_0000);
    }
    for &f in rem {
        any_bad |= (f.to_bits() & 0x7fff_ffff) > 0x3f80_0000;
    }
    if !any_bad {
        return Ok(());
    }
    for (index, &frame) in frames.iter().enumerate() {
        if (frame.to_bits() & 0x7fff_ffff) > 0x3f80_0000 {
            return Err(InstrumentModelError::NonFiniteOrOutOfScaleSampleFrame(
                index,
                frame.to_bits(),
            ));
        }
    }
    Ok(())
}

fn frames_bit_eq(left: &[f32], right: &[f32]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right.iter())
            .all(|(a, b)| a.to_bits() == b.to_bits())
}

impl Sample {
    /// # Errors
    /// Returns [`InstrumentModelError`] if any frame is non-finite or outside `-1.0..=1.0`, or stereo lengths differ.
    pub fn new(parts: SampleParts) -> Result<Self, InstrumentModelError> {
        validate_frames(&parts.data)?;
        if let Some(ref right) = parts.right_data {
            if right.len() != parts.data.len() {
                return Err(InstrumentModelError::StereoSampleLengthMismatch(
                    parts.data.len(),
                    right.len(),
                ));
            }
            validate_frames(right)?;
        }
        Ok(Self { inner: parts })
    }
    pub fn name(&self) -> &str {
        &self.inner.name
    }
    pub fn data(&self) -> &[f32] {
        &self.inner.data
    }
    pub fn right_data(&self) -> Option<&[f32]> {
        self.inner.right_data.as_deref()
    }
    pub const fn opl(&self) -> Option<&[u8; OPL_PATCH_BYTES]> {
        self.inner.opl.as_ref()
    }
    pub const fn loop_(&self) -> SampleLoop {
        self.inner.loop_
    }
    pub const fn volume(&self) -> SampleVolume {
        self.inner.volume
    }
    pub const fn panning(&self) -> Option<u8> {
        self.inner.panning
    }
    pub const fn tuning(&self) -> Tuning {
        self.inner.tuning
    }
    pub fn bit_eq(&self, other: &Self) -> bool {
        let right_eq = match (self.right_data(), other.right_data()) {
            (None, None) => true,
            (Some(a), Some(b)) => frames_bit_eq(a, b),
            (None, Some(_)) | (Some(_), None) => false,
        };
        self.name() == other.name()
            && frames_bit_eq(self.data(), other.data())
            && right_eq
            && self.opl() == other.opl()
            && self.loop_() == other.loop_()
            && self.volume().bit_eq(other.volume())
            && self.panning() == other.panning()
            && self.tuning().bit_eq(other.tuning())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EnvelopeValue(u8);
impl EnvelopeValue {
    /// # Errors
    /// Returns [`InstrumentModelError::EnvelopeValueAboveMax`] when `value > 64`.
    pub fn new(value: u8) -> Result<Self, InstrumentModelError> {
        (value <= ENVELOPE_MAX)
            .then_some(Self(value))
            .ok_or(InstrumentModelError::EnvelopeValueAboveMax(value))
    }
    pub const fn get(self) -> u8 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EnvelopePoint {
    pub tick: u16,
    pub value: EnvelopeValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EnvelopeLoop {
    start: u8,
    end: u8,
}
impl EnvelopeLoop {
    pub(super) fn new(start: u8, end: u8, nodes: usize) -> Result<Self, InstrumentModelError> {
        (start <= end && usize::from(end) < nodes)
            .then_some(Self { start, end })
            .ok_or(InstrumentModelError::EnvelopeLoopInvalid(start, end, nodes))
    }
    pub const fn start(self) -> u8 {
        self.start
    }
    pub const fn end(self) -> u8 {
        self.end
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    points: NonEmptyVec<EnvelopePoint>,
    sustain_point: Option<u8>,
    loop_range: Option<EnvelopeLoop>,
}

impl Envelope {
    /// # Errors
    /// Returns [`InstrumentModelError`] if `points.len() > 12`, `sustain_point >= points.len()`, or `loop_bounds` is invalid.
    pub fn new(
        points: NonEmptyVec<EnvelopePoint>,
        sustain_point: Option<u8>,
        loop_bounds: Option<(u8, u8)>,
    ) -> Result<Self, InstrumentModelError> {
        let count = points.len().get();
        if count > MAX_ENVELOPE_POINTS {
            return Err(InstrumentModelError::TooManyEnvelopePoints(count));
        }
        if let Some(sustain) = sustain_point
            && usize::from(sustain) >= count
        {
            return Err(InstrumentModelError::EnvelopeSustainPastEnd(sustain, count));
        }
        let loop_range = loop_bounds
            .map(|(start, end)| EnvelopeLoop::new(start, end, count))
            .transpose()?;
        Ok(Self {
            points,
            sustain_point,
            loop_range,
        })
    }
    pub fn points(&self) -> &[EnvelopePoint] {
        self.points.as_slice()
    }
    pub const fn sustain_point(&self) -> Option<u8> {
        self.sustain_point
    }
    pub const fn loop_range(&self) -> Option<EnvelopeLoop> {
        self.loop_range
    }
    pub fn loop_start(&self) -> Option<u8> {
        self.loop_range.map(EnvelopeLoop::start)
    }
    pub fn loop_end(&self) -> Option<u8> {
        self.loop_range.map(EnvelopeLoop::end)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VibratoType {
    Sine = 0,
    Square = 1,
    RampDown = 2,
    RampUp = 3,
    Random = 4,
}

impl VibratoType {
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Sine),
            1 => Some(Self::Square),
            2 => Some(Self::RampDown),
            3 => Some(Self::RampUp),
            4 => Some(Self::Random),
            _ => None,
        }
    }
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Sine => 0,
            Self::Square => 1,
            Self::RampDown => 2,
            Self::RampUp => 3,
            Self::Random => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvelopeSettings {
    pub point_count: u8,
    pub sustain_point: u8,
    pub loop_start: u8,
    pub loop_end: u8,
    pub flags: u8,
}

#[derive(Debug, Clone)]
pub struct InstrumentParts {
    pub name: Box<str>,
    pub samples: Box<[Sample]>,
    pub keymap: [u8; KEYMAP_NOTES],
    pub volume_envelope: Option<Envelope>,
    pub panning_envelope: Option<Envelope>,
    pub vibrato_type: VibratoType,
    pub vibrato_sweep: u8,
    pub vibrato_depth: u8,
    pub vibrato_rate: u8,
    pub fadeout: u16,
}

#[derive(Debug, Clone)]
pub struct Instrument {
    inner: InstrumentParts,
}

impl Instrument {
    /// # Errors
    /// Returns [`InstrumentModelError`] if `samples.len() > 32` or any `keymap` entry is out of range.
    pub fn new(parts: InstrumentParts) -> Result<Self, InstrumentModelError> {
        let sample_count = parts.samples.len();
        if sample_count > MAX_INSTRUMENT_SAMPLES {
            return Err(InstrumentModelError::TooManySamples(sample_count));
        }
        for (note_index, &sample_index) in parts.keymap.iter().enumerate() {
            let invalid = if sample_count == 0 {
                sample_index != 0
            } else {
                usize::from(sample_index) >= sample_count
            };
            if invalid {
                return Err(InstrumentModelError::KeymapSampleOutOfRange(
                    note_index,
                    sample_index,
                    sample_count,
                ));
            }
        }
        Ok(Self { inner: parts })
    }
    pub fn name(&self) -> &str {
        &self.inner.name
    }
    pub fn samples(&self) -> &[Sample] {
        &self.inner.samples
    }
    pub const fn keymap(&self) -> &[u8; KEYMAP_NOTES] {
        &self.inner.keymap
    }
    pub const fn volume_envelope(&self) -> Option<&Envelope> {
        self.inner.volume_envelope.as_ref()
    }
    pub const fn panning_envelope(&self) -> Option<&Envelope> {
        self.inner.panning_envelope.as_ref()
    }
    pub const fn vibrato_type(&self) -> VibratoType {
        self.inner.vibrato_type
    }
    pub const fn vibrato_sweep(&self) -> u8 {
        self.inner.vibrato_sweep
    }
    pub const fn vibrato_depth(&self) -> u8 {
        self.inner.vibrato_depth
    }
    pub const fn vibrato_rate(&self) -> u8 {
        self.inner.vibrato_rate
    }
    pub const fn fadeout(&self) -> u16 {
        self.inner.fadeout
    }
    pub fn bit_eq(&self, other: &Self) -> bool {
        self.name() == other.name()
            && self.samples().len() == other.samples().len()
            && self
                .samples()
                .iter()
                .zip(other.samples().iter())
                .all(|(a, b)| a.bit_eq(b))
            && self.keymap() == other.keymap()
            && self.volume_envelope() == other.volume_envelope()
            && self.panning_envelope() == other.panning_envelope()
            && self.vibrato_type() == other.vibrato_type()
            && self.vibrato_sweep() == other.vibrato_sweep()
            && self.vibrato_depth() == other.vibrato_depth()
            && self.vibrato_rate() == other.vibrato_rate()
            && self.fadeout() == other.fadeout()
    }
}

#[must_use]
pub fn opl_wave_step(
    waveform: u8,
    step: u16,
    sin: fn(f64) -> f64,
    pow: fn(f64, f64) -> f64,
) -> f64 {
    let i = step & 1023;
    let theta = ((f64::from(i) + 0.5) * 2.0 * core::f64::consts::PI) / 1024.0;
    match waveform & 7 {
        0 => sin(theta),
        1 if i < 512 => sin(theta),
        2 => sin(theta).abs(),
        3 if (i & 256) == 0 => sin(theta).abs(),
        4 if i < 512 => sin(theta * 2.0),
        5 if i < 512 => sin(theta * 2.0).abs(),
        1 | 3 | 4 | 5 => 0.0,
        6 if i < 512 => 1.0,
        6 => -1.0,
        _ if i < 512 => pow(2.0, -f64::from(i) / 64.0),
        _ => -pow(2.0, -f64::from(1023 - i) / 64.0),
    }
}
