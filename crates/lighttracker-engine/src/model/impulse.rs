use alloc::boxed::Box;
use core::fmt;

use crate::model::formats::ModuleFormat;
use crate::model::instrument::{EnvelopeLoop, EnvelopePoint, Instrument, NonEmptyVec, SampleLoop};

/// C-0 to B-9.
pub const IMPULSE_NOTES: usize = 120;
pub(crate) const IMPULSE_PAN_MAX: u8 = 64;
pub(crate) const IMPULSE_SURROUND: u8 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImpulseModelError {
    OutOfRange(ImpulseField, i32),
    /// Neither `0..=64` nor surround (`100`).
    PanOutOfRange(u8),
    /// `(impulse_samples, module_instruments)` count mismatch.
    SampleCountMismatch(usize, usize),
    /// Exceeds 25 nodes.
    TooManyEnvelopeNodes(usize),
    /// Node index (`0` if first tick != 0, or first decreasing tick).
    EnvelopeTicksOutOfOrder(usize),
    /// `(start, end, node_count)` out of order or past end.
    EnvelopeLoopInvalid(u8, u8, usize),
    /// `(start, end, node_count)` out of order or past end.
    EnvelopeSustainInvalid(u8, u8, usize),
    /// `(channel_index, volume)` with `volume > 64`.
    ChannelVolumeOutOfRange(usize, u8),
    NotImpulseTracker(ModuleFormat),
    /// `(instrument_index, sample_count)`: each IT sample must be a 1-sample instrument.
    NotSingleSample(usize, usize),
    /// Exceeds 255 instrument slots.
    TooManyInstruments(usize),
    /// Empty table or trailing `None` slot (libopenmpt trims to the last present instrument).
    LastInstrumentMissing,
}

impl fmt::Display for ImpulseModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl core::error::Error for ImpulseModelError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImpulseField {
    SongGlobalVolume,
    MixVolume,
    Separation,
    SampleGlobalVolume,
    InstrumentGlobalVolume,
    Fadeout,
    PitchPanSeparation,
    PitchPanCenter,
    VolumeSwing,
    PanSwing,
    FilterCutoff,
    FilterResonance,
}

impl ImpulseField {
    /// Warning display label (all three global-volume fields return `"global volume"`).
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::SongGlobalVolume | Self::SampleGlobalVolume | Self::InstrumentGlobalVolume => {
                "global volume"
            }
            Self::MixVolume => "mix volume",
            Self::Separation => "stereo separation",
            Self::Fadeout => "fadeout",
            Self::PitchPanSeparation => "pitch-pan separation",
            Self::PitchPanCenter => "pitch-pan center",
            Self::VolumeSwing => "volume swing",
            Self::PanSwing => "pan swing",
            Self::FilterCutoff => "filter cutoff",
            Self::FilterResonance => "filter resonance",
        }
    }

    #[must_use]
    pub(super) const fn range(self) -> (i32, i32) {
        match self {
            Self::SampleGlobalVolume | Self::PanSwing => (0, 64),
            Self::SongGlobalVolume
            | Self::MixVolume
            | Self::Separation
            | Self::InstrumentGlobalVolume => (0, 128),
            Self::Fadeout => (0, 1024),
            Self::PitchPanSeparation => (-32, 32),
            Self::PitchPanCenter => (0, 119),
            Self::VolumeSwing => (0, 100),
            Self::FilterCutoff | Self::FilterResonance => (0, 127),
        }
    }

    fn check(self, value: impl Into<i32>) -> Result<(), ImpulseModelError> {
        let value = value.into();
        let (least, most) = self.range();
        if (least..=most).contains(&value) {
            Ok(())
        } else {
            Err(ImpulseModelError::OutOfRange(self, value))
        }
    }
}

/// `0..=64` (left..center=32..right) or `100` (surround).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImpulsePan(u8);

impl ImpulsePan {
    /// # Errors
    /// Returns [`ImpulseModelError::PanOutOfRange`] unless `raw` is `0..=64` or `100`.
    pub fn new(raw: u8) -> Result<Self, ImpulseModelError> {
        (raw <= IMPULSE_PAN_MAX || raw == IMPULSE_SURROUND)
            .then_some(Self(raw))
            .ok_or(ImpulseModelError::PanOutOfRange(raw))
    }
    /// `0..=64`, or `None` for surround.
    pub const fn position(self) -> Option<u8> {
        if self.0 == IMPULSE_SURROUND {
            None
        } else {
            Some(self.0)
        }
    }
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// Auto-vibrato waveform (`ViT`; `RampUp` = 4 is OpenMPT's extension).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImpulseVibratoWave {
    Sine,
    RampDown,
    Square,
    Random,
    RampUp,
}

impl ImpulseVibratoWave {
    // File byte order.
    pub(crate) const ORDER: [Self; 5] = [
        Self::Sine,
        Self::RampDown,
        Self::Square,
        Self::Random,
        Self::RampUp,
    ];
}

/// Phase advances by `speed` (`ViS`)/tick; depth grows by `rate` (`ViR`)/256 per tick up to `depth` (`ViD`); active only if `speed > 0 && depth > 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AutoVibrato {
    pub wave: ImpulseVibratoWave,
    pub speed: u8,
    pub depth: u8,
    pub rate: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImpulseSampleParts {
    /// `GvL` (`0..=64`).
    pub global_volume: u8,
    /// `DfP` when bit 7 is set; `None` keeps channel pan.
    pub pan: Option<ImpulsePan>,
    /// Active while held, before the shared loop.
    pub sustain_loop: SampleLoop,
    pub auto_vibrato: AutoVibrato,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImpulseSample {
    inner: ImpulseSampleParts,
}

impl ImpulseSample {
    /// # Errors
    /// Returns [`ImpulseModelError::OutOfRange`] when `global_volume > 64`.
    pub fn new(parts: ImpulseSampleParts) -> Result<Self, ImpulseModelError> {
        ImpulseField::SampleGlobalVolume.check(parts.global_volume)?;
        Ok(Self { inner: parts })
    }
    pub const fn parts(&self) -> &ImpulseSampleParts {
        &self.inner
    }
}

pub(crate) const MAX_IMPULSE_ENVELOPE_NODES: usize = 25;

/// Action on active voices when a channel triggers a new note (`NNA`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NewNoteAction {
    Cut,
    Continue,
    NoteOff,
    NoteFade,
}

impl NewNoteAction {
    // File byte order.
    pub(crate) const ORDER: [Self; 4] = [Self::Cut, Self::Continue, Self::NoteOff, Self::NoteFade];
}

/// Duplicate-voice criterion (`DCT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DuplicateCheck {
    Off,
    Note,
    Sample,
    Instrument,
}

impl DuplicateCheck {
    // File byte order.
    pub(crate) const ORDER: [Self; 4] = [Self::Off, Self::Note, Self::Sample, Self::Instrument];
}

/// Action on matched duplicate voices (`DCA`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DuplicateAction {
    Cut,
    NoteOff,
    NoteFade,
}

impl DuplicateAction {
    // File byte order.
    pub(crate) const ORDER: [Self; 3] = [Self::Cut, Self::NoteOff, Self::NoteFade];
}

/// Pitch (half-semitones centered on 32) or resonant filter cutoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PitchEnvelopeTarget {
    Pitch,
    FilterCutoff,
}

/// `note` (`0..=119`, C-0..B-9; larger bytes pass through) and 1-based `sample` into `Module::instruments` (`0` or out-of-range = silent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyboardEntry {
    pub note: u8,
    pub sample: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpulseEnvelopeParts {
    /// Monotonic ticks starting at 0; values `0..=64` (pan/pitch centered on 32).
    pub nodes: NonEmptyVec<EnvelopePoint>,
    /// Starts active on note trigger; `S77`..`S7C` can still toggle a disabled envelope.
    pub enabled: bool,
    pub loop_nodes: Option<(u8, u8)>,
    /// Repeats while held.
    pub sustain_nodes: Option<(u8, u8)>,
    /// Continues from the voice's previous envelope position on a new note.
    pub carry: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpulseEnvelope {
    nodes: NonEmptyVec<EnvelopePoint>,
    enabled: bool,
    loop_range: Option<EnvelopeLoop>,
    sustain_loop: Option<EnvelopeLoop>,
    carry: bool,
}

impl ImpulseEnvelope {
    /// # Errors
    /// Returns [`ImpulseModelError`] if `nodes > 25`, ticks are not monotonic from `0`, or a loop is invalid.
    pub fn new(parts: ImpulseEnvelopeParts) -> Result<Self, ImpulseModelError> {
        let nodes = parts.nodes.as_slice();
        let count = nodes.len();
        if count > MAX_IMPULSE_ENVELOPE_NODES {
            return Err(ImpulseModelError::TooManyEnvelopeNodes(count));
        }
        let late_start = (parts.nodes.first().tick != 0).then_some(0);
        let falling = nodes
            .iter()
            .zip(nodes.iter().skip(1))
            .position(|(earlier, later)| later.tick < earlier.tick)
            .map(|index| index.saturating_add(1));
        if let Some(index) = late_start.or(falling) {
            return Err(ImpulseModelError::EnvelopeTicksOutOfOrder(index));
        }
        let span = |bounds: Option<(u8, u8)>, refused: fn(u8, u8, usize) -> ImpulseModelError| {
            bounds
                .map(|(start, end)| {
                    EnvelopeLoop::new(start, end, count).map_err(|_| refused(start, end, count))
                })
                .transpose()
        };
        Ok(Self {
            loop_range: span(parts.loop_nodes, ImpulseModelError::EnvelopeLoopInvalid)?,
            sustain_loop: span(
                parts.sustain_nodes,
                ImpulseModelError::EnvelopeSustainInvalid,
            )?,
            nodes: parts.nodes,
            enabled: parts.enabled,
            carry: parts.carry,
        })
    }
    pub fn nodes(&self) -> &[EnvelopePoint] {
        self.nodes.as_slice()
    }
    pub const fn enabled(&self) -> bool {
        self.enabled
    }
    pub const fn loop_range(&self) -> Option<EnvelopeLoop> {
        self.loop_range
    }
    pub const fn sustain_loop(&self) -> Option<EnvelopeLoop> {
        self.sustain_loop
    }
    pub const fn carry(&self) -> bool {
        self.carry
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpulseInstrumentParts {
    pub name: Box<str>,
    pub new_note_action: NewNoteAction,
    pub duplicate_check: DuplicateCheck,
    pub duplicate_action: DuplicateAction,
    /// Subtracted from 1024 per tick when fading (`0..=1024`; `0` never fades).
    pub fadeout: u16,
    /// Pan eighths per semitone from `pitch_pan_center` (`-32..=32`).
    pub pitch_pan_separation: i8,
    /// Reference note (`0..=119`).
    pub pitch_pan_center: u8,
    /// `0..=128`.
    pub global_volume: u8,
    /// `None` keeps channel pan.
    pub pan: Option<ImpulsePan>,
    /// Random volume range in percent (`0..=100`).
    pub volume_swing: u8,
    /// Random pan range in pan steps (`0..=64`).
    pub pan_swing: u8,
    /// Initial cutoff (`0..=127`).
    pub filter_cutoff: Option<u8>,
    /// Initial resonance (`0..=127`).
    pub filter_resonance: Option<u8>,
    pub keyboard: [KeyboardEntry; IMPULSE_NOTES],
    pub volume_envelope: Option<ImpulseEnvelope>,
    pub pan_envelope: Option<ImpulseEnvelope>,
    pub pitch_envelope: Option<ImpulseEnvelope>,
    pub pitch_envelope_target: PitchEnvelopeTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpulseInstrument {
    inner: ImpulseInstrumentParts,
}

impl ImpulseInstrument {
    /// # Errors
    /// Returns [`ImpulseModelError::OutOfRange`] for the first out-of-range [`ImpulseField`].
    pub fn new(parts: ImpulseInstrumentParts) -> Result<Self, ImpulseModelError> {
        ImpulseField::Fadeout.check(parts.fadeout)?;
        ImpulseField::PitchPanSeparation.check(parts.pitch_pan_separation)?;
        ImpulseField::PitchPanCenter.check(parts.pitch_pan_center)?;
        ImpulseField::InstrumentGlobalVolume.check(parts.global_volume)?;
        ImpulseField::VolumeSwing.check(parts.volume_swing)?;
        ImpulseField::PanSwing.check(parts.pan_swing)?;
        for (field, value) in [
            (ImpulseField::FilterCutoff, parts.filter_cutoff),
            (ImpulseField::FilterResonance, parts.filter_resonance),
        ] {
            value.map_or(Ok(()), |value| field.check(value))?;
        }
        Ok(Self { inner: parts })
    }
    pub const fn parts(&self) -> &ImpulseInstrumentParts {
        &self.inner
    }
}

pub const IMPULSE_CHANNELS: usize = 64;
const IMPULSE_CHANNEL_VOLUME_MAX: u8 = 64;

/// Header `Flags` bits; instrument mode is encoded by `ImpulseParts::instruments.is_some()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImpulseFlags {
    pub stereo: bool,
    pub linear_slides: bool,
    pub old_effects: bool,
    /// `Gxx` shares memory with `E` and `F`.
    pub compatible_gxx: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImpulseChannel {
    pub pan: ImpulsePan,
    /// `0..=64`.
    pub volume: u8,
    /// Disabled channels run effects silently.
    pub enabled: bool,
}

/// Filter macro target (`0..=127`, or `None` to use the `Zxx` parameter `z`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterMacro {
    /// `F0F000z` / `F0F000xx`.
    Cutoff(Option<u8>),
    /// `F0F001z` / `F0F001xx`.
    Resonance(Option<u8>),
}

/// Resonant-filter MIDI macros (`None` = no-op).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImpulseMacros {
    /// `SF0`..`SFF` (invoked by `Z00`..`Z7F`).
    pub parametered: [Option<FilterMacro>; 16],
    /// `Z80`..`ZFF`.
    pub fixed: [Option<FilterMacro>; 128],
}

impl ImpulseMacros {
    /// All no-ops (pre-IT 2.14 behavior).
    pub const NONE: Self = Self {
        parametered: [None; 16],
        fixed: [None; 128],
    };

    fn values(&self) -> impl Iterator<Item = (ImpulseField, u8)> + '_ {
        self.parametered
            .iter()
            .chain(&self.fixed)
            .filter_map(|found| match (*found)? {
                FilterMacro::Cutoff(value) => Some((ImpulseField::FilterCutoff, value?)),
                FilterMacro::Resonance(value) => Some((ImpulseField::FilterResonance, value?)),
            })
    }
}

impl Default for ImpulseMacros {
    // IT default: SF0 = parameterized cutoff, Z80..Z8F = resonance in steps of 8.
    fn default() -> Self {
        Self {
            parametered: core::array::from_fn(|index| {
                (index == 0).then_some(FilterMacro::Cutoff(None))
            }),
            fixed: core::array::from_fn(|index| {
                u8::try_from(index)
                    .ok()
                    .filter(|&step| step < 16)
                    .map(|step| FilterMacro::Resonance(Some(step * 8)))
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImpulseSong {
    pub flags: ImpulseFlags,
    pub macros: ImpulseMacros,
    /// `GV` (`0..=128`).
    pub global_volume: u8,
    /// `MV` (`0..=128`).
    pub mix_volume: u8,
    /// `Sep` (`0..=128`).
    pub separation: u8,
    pub channels: [ImpulseChannel; IMPULSE_CHANNELS],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpulseParts {
    pub song: ImpulseSong,
    /// Parallel to `Module::instruments` (one per sample).
    pub samples: Box<[ImpulseSample]>,
    /// `Some` in instrument mode (slots up to last present instrument, sparse `None` gaps allowed); `None` in sample mode.
    pub instruments: Option<Box<[Option<ImpulseInstrument>]>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Impulse {
    inner: ImpulseParts,
}

impl Impulse {
    // Keyboards may reference out-of-range sample indices (IT treats empty slots as silence).
    pub(super) fn new(
        parts: ImpulseParts,
        instruments: &[Instrument],
    ) -> Result<Self, ImpulseModelError> {
        let samples = instruments.len();
        let song = parts.song;
        ImpulseField::SongGlobalVolume.check(song.global_volume)?;
        ImpulseField::MixVolume.check(song.mix_volume)?;
        ImpulseField::Separation.check(song.separation)?;
        if let Some((channel, volume)) = song
            .channels
            .iter()
            .map(|channel| channel.volume)
            .enumerate()
            .find(|&(_, volume)| volume > IMPULSE_CHANNEL_VOLUME_MAX)
        {
            return Err(ImpulseModelError::ChannelVolumeOutOfRange(channel, volume));
        }
        for (field, value) in song.macros.values() {
            field.check(value)?;
        }
        if parts.samples.len() != samples {
            return Err(ImpulseModelError::SampleCountMismatch(
                parts.samples.len(),
                samples,
            ));
        }
        if let Some((index, held)) = instruments
            .iter()
            .map(|instrument| instrument.samples().len())
            .enumerate()
            .find(|&(_, held)| held != 1)
        {
            return Err(ImpulseModelError::NotSingleSample(index, held));
        }
        if let Some(slots) = &parts.instruments {
            if slots.len() > usize::from(u8::MAX) {
                return Err(ImpulseModelError::TooManyInstruments(slots.len()));
            }
            if !matches!(slots.last(), Some(Some(_))) {
                return Err(ImpulseModelError::LastInstrumentMissing);
            }
        }
        Ok(Self { inner: parts })
    }
    pub const fn song(&self) -> &ImpulseSong {
        &self.inner.song
    }
    pub fn samples(&self) -> &[ImpulseSample] {
        &self.inner.samples
    }
    /// `None` in sample mode; inner `None` entries are empty slots.
    pub fn instruments(&self) -> Option<&[Option<ImpulseInstrument>]> {
        self.inner.instruments.as_deref()
    }
}
