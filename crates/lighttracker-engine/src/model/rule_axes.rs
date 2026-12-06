/// Playback compatibility mode: native tracker rules vs `libopenmpt 0.7.3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum PlayAs {
    /// Native format rules regardless of saving tracker (default).
    #[default]
    Tracker = 0,
    /// `libopenmpt 0.7.3` behavior including saving-tracker heuristics.
    Openmpt = 1,
}

pub const PLAY_AS: [PlayAs; 2] = [PlayAs::Tracker, PlayAs::Openmpt];

pub const PLAY_AS_DEFAULT: PlayAs = PlayAs::Tracker;

impl PlayAs {
    #[must_use]
    pub const fn from_u8(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Tracker),
            1 => Some(Self::Openmpt),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Tracker => 0,
            Self::Openmpt => 1,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Tracker => "tracker",
            Self::Openmpt => "openmpt",
        }
    }
}

/// Command vocabulary recognized in a cell's effect column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommandsSet {
    /// Simplified FastTracker 2 baseline effect set.
    Draft,
    /// Full FastTracker 2 effect set (`0..=35`).
    FastTracker,
    /// Extended multi-tracker effect set including Scream Tracker, MultiTracker, UltraTracker, 669, and FAR codes.
    Extended,
}

/// Mapping from note periods to playback rates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrequencyModel {
    /// FastTracker 2 linear period table.
    Linear,
    /// Inverse period scale (`1712` at C-4).
    Period,
    /// Direct rate in hertz (`Composer 669`, `Farandole Composer`, `Impulse Tracker`-saved S3M).
    Hertz,
    /// ProTracker tuned period table at the PAL hardware clock.
    ProTracker,
}

/// Clamping and note-cut bounds applied to held and played channel periods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PeriodLimits {
    /// Frequency model's native FastTracker 2 bounds.
    FastTracker,
    /// Scream Tracker 3 held `1..=32767` (cut `< 1`), played `>= 64`.
    ScreamTracker,
    /// Standard 3-octave MOD hardware bounds `452..=3424`.
    ModRange,
    /// MultiTracker and Scream Tracker 2 `64..=32767` without slide cut.
    Least64,
    /// Composer 669 held `>= 1` Hz, played `>= 112` Hz.
    Composer669,
    /// Farandole Composer held `>= 1` Hz, played `>= 16` Hz.
    Farandole,
    /// `libopenmpt` non-ProTracker `MOD` bounds `56..=13696` (`14 * 4 ..= 3424 * 4`).
    OpenmptMod,
    /// `libopenmpt` `Impulse Tracker` / `Schism Tracker`-saved S3M bounds (`>= 1` Hz, no slide cut).
    ImpulseTracker,
}

/// Parameter-memory sharing rule across channel effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectMemory {
    /// Each effect recalls its own last nonzero parameter.
    PerEffect,
    /// Scream Tracker shared parameter memory.
    Shared,
    /// No parameter is remembered: tremor and vibrato play the parameter beside them, a zero included (Scream
    /// Tracker 2, whose reader leaves out any other command written with parameter `0x00`).
    None,
}

/// Tick timing of standard volume slides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VolumeSlideTiming {
    /// Slides act on ticks `1..speed`.
    LaterTicks,
    /// Slides act on tick `0` as well (`Scream Tracker 3.00` fast slides).
    EveryTick,
}

/// Waveform phase advancement on a row's first tick (`tick 0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FirstTickWaves {
    /// Applies waveform modulation on tick 0 and advances phase.
    Advance,
    /// Applies waveform modulation on tick 0 without advancing phase.
    Hold,
    /// Applies no modulation on the row's first tick and holds phase (`ProTracker`).
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TremoloDepth {
    /// Full FastTracker 2 / ProTracker tremolo depth.
    Full,
    /// Half depth (`Scream Tracker`, `MultiTracker`, `UltraTracker`).
    Half,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanLaw {
    /// Equal-power sine/cosine panning over `0..=255`.
    EqualPower,
    /// FastTracker 2 square-root panning over `0..=256`.
    Ft2,
    /// Linear panning (`libopenmpt`).
    Linear,
}

/// Fractional frame rounding per engine tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TickFrames {
    /// Carries sub-frame remainder into the next tick.
    Carried,
    /// Truncates each tick's length to whole frames.
    Truncated,
}

/// Tick at which a row's initial tempo command takes effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TempoFrom {
    /// Applies from tick 0 of the current row.
    FirstTick,
    /// Applies from tick 1 (or the next row when `speed == 1`, `ProTracker`).
    SecondTick,
}

/// FastTracker 2 / ProTracker `E9x` and Farandole Composer `4x` retrigger schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RetriggerRule {
    /// Retriggers on later ticks (`E90` on tick 0; FAR `4x` at libopenmpt's `6 / (x + 1) + 1` ticks across rows).
    LaterTicks,
    /// ProTracker `E9x`: counts from tick 0, fires on tick 0 only without a note, `E90` is a no-op.
    WithoutNote,
    /// Farandole Composer `4x`: retriggers only a note in its own cell, `x` times in the row (`x >= 2`, `x - 1`
    /// retriggers) at Farandole Composer's tempo-derived interval; `40`, `41`, and `4x` without a note play nothing.
    Farandole,
}

/// Sample volume application on an `EDx`-delayed cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DelayedSampleRule {
    /// Applies instrument/sample volume only when the delayed note fires.
    WithNote,
    /// Also resets a playing voice's volume on tick 0 (`ProTracker`).
    FirstTick,
}

/// When note/instrument cells update channel volume, pan, and sample binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleVolumeRule {
    /// Updates on every triggered note regardless of instrument column.
    EveryNote,
    /// Updates volume/pan when an instrument number is present without swapping sample on note-less cells.
    WithInstrument,
    /// Also swaps the active sample on instrument-only cells (`PCM-driver S3M`, `IT`, `ULT`).
    SwapsSample,
    /// ProTracker lone-sample swap: sets volume and finetune at once, hands playing pass at its end, and revives a
    /// played-out voice into the named sample's loop.
    SwapsAtLoopEnd,
    /// `libopenmpt` `MOD` lone-sample swap: sets volume (keeping `E5x` finetune until the next note), hands a playing
    /// voice at its pass end, and leaves a played-out voice silent.
    SwapsPlayingAtLoopEnd,
}

/// Behavior when a `9xx`/`Oxx` sample offset lands at or past a loop end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OffsetPastLoop {
    /// Plays from the offset up to sample end.
    Plays,
    /// Stops the voice immediately (`FastTracker 2`).
    Stops,
    /// Wraps into the active loop (`Scream Tracker 3`).
    Wraps,
    /// Starts from `loop.start` (`UltraTracker`, `ProTracker`).
    RestartsLoop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GainRamp {
    /// Ramps across the entire tick.
    WholeTick,
    /// Uses sub-millisecond quick ramps on note/volume/pan/cut/silence transitions and tick ramps on slides.
    ByChange,
    /// Also uses sub-millisecond quick ramps on volume slides (`ProTracker`).
    QuickSlides,
}

/// Tremor tick-counter behavior when timing parameters change mid-note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TremorCount {
    /// Reads elapsed note ticks modulo the active cycle.
    Modulo,
    /// Wraps counter each time it reaches the cycle end (`Scream Tracker 3`).
    Wraps,
}

/// Glissando (`E3x` / `S1x`) quantization rule during tone portamento.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GlissandoRule {
    /// `E3x` is ignored; portamento slides continuously.
    Ignored,
    /// Quantizes on the ticks of `3xx`/`5xy` rows after the row's first (`ProTracker` mode).
    LaterTicks,
    /// Quantizes on every tick while sliding (`MOD` outside ProTracker mode, `libopenmpt` XM).
    WhileSliding,
    /// Sets the nearest semitone on each tick a tone portamento slides and holds it until the pitch is set again
    /// (`FastTracker 2`).
    FastTracker,
}

/// Sample-offset accumulation rule across rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoteOffsetRule {
    /// Each `9xx` applies solely to its own note.
    Own,
    /// ProTracker stacked offset rule.
    Stacked,
}

/// Note period calculation for `Tuning::MiddleC` samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MiddleCNotes {
    /// Uses the frequency model's own formula/table.
    Model,
    /// Computes period from whole-hertz note rate (`UltraTracker`).
    WholeHertz,
}

/// Note period calculation for `Tuning::Relative` samples under Amiga periods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RelativeNotes {
    /// Exact `1712 * 2^(-(n + f) / 12)` formula.
    Exact,
    /// FastTracker 2's eighths of a semitone, interpolated by sixteenths of an eighth (`MultiTracker`), extending into
    /// the next octave past the table's end.
    FastTrackerTable,
    /// FastTracker 2's own Amiga table, a period for each sixteenth of a semitone (`XM`).
    FastTrackerSixteenths,
    /// `libopenmpt` `XMPeriodTable` reading: interpolated eighths with indices clamped to the table's last entry.
    FastTrackerTableClamped,
}

/// Tone-portamento behavior when the channel voice is currently stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TonePortaOnStopped {
    /// Updates target period without starting sample playback.
    SlidesSilent,
    /// Starts the new sample from frame 0 at the held period and slides toward the target (`Farandole`, `libopenmpt`
    /// `ULT`/`MTM`/`STM`/`669`), or plays plainly on an untouched channel (`period == 0`).
    RestartsSample,
    /// Plays plainly when the channel has never played (`period == 0`), staying silent on a played-out voice
    /// (`libopenmpt` `MOD`).
    StartsOnUntouched,
}

/// Precision of `Tuning::Relative.finetune` when computing a note period.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleFinetune {
    /// Uses all 8 bits (`1/128` semitone).
    AllBits,
    /// Drops the low 3 bits via arithmetic shift `finetune >> 3` (`FastTracker 2` / `ProTracker`).
    FastTracker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleLoops {
    /// A loop repeats from the note's first pass, and `EFx` plays nothing.
    Plain,
    /// As [`Self::Plain`], and `EFx` inverts the playing sample's loop frame by frame (`ProTracker`'s invert loop).
    Invertible,
    /// As [`Self::Invertible`], and a loop that starts at the sample's first frame and ends before its last waits for
    /// the note's first pass to play the whole sample (`ProTracker`).
    ProTracker,
}

/// Which step of an arpeggio (`0xy`, Scream Tracker 3's `Jxy`) each tick of its row plays and how each step is derived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArpeggioRule {
    /// Tick `k` of the row plays step `k mod 3` from the held period (`ProTracker`, `Scream Tracker 3`, `MTM`).
    RowTicks,
    /// FastTracker 2 tick-timer countdown and `period2NotePeriod` relocation (`XM`).
    FastTracker,
    /// Tick `k` plays step `k mod 3` from the channel's held note via the note table, ignoring prior pitch slides
    /// (`libopenmpt` `MTM`).
    FromChannelNote,
}

/// How extended panning `E8x` is interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExtendedPanRule {
    /// Follows `commands`: ignored under `FastTracker`, `x * 17` under `Draft` and `Extended`.
    ByCommands,
    /// `libopenmpt` 4-bit pan `((x * 256 + 8) / 15).min(255)` (for `XM` and panning `MOD` in OpenMPT mode).
    S3m15,
}

/// How vibrato and tremolo waveform 3 (`E43`/`E73`, `S33`/`S43`) is evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RandomWaveRule {
    /// Follows `commands`: sine under `Draft`, square under `FastTracker`, `MOD_RANDOM_TABLE` under `Extended`.
    ByCommands,
    /// Always reads `libopenmpt`'s 64-entry `MOD_RANDOM_TABLE`.
    Table,
}

/// Whether the first tick of a pattern delay (`EEx`) repeat runs later-tick effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PatternDelayRepeats {
    /// Follows `first_tick_waves`: repeats run later-tick effects when `FirstTickWaves::Skip` (`ProTracker`).
    ByFirstTickWaves,
    /// Always holds effects on each repeat's first tick (`libopenmpt` `MOD`).
    HoldFirstTick,
}

/// Whether `E5x` channel finetune persists to subsequent notes without a sample number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelFinetune {
    /// Follows `sample_volume`: sticky under ProTracker swap rules, per-note otherwise.
    BySampleVolume,
    /// Always keeps `E5x` finetune on subsequent notes without a sample number (`libopenmpt` non-PT `MOD`).
    Sticky,
}

/// Whether Scream Tracker `S2x` retunes a currently playing note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SetFinetuneRule {
    /// Updates the channel rate for subsequent notes without retuning the playing note (`Scream Tracker 3.21`).
    NextNote,
    /// Also retunes the playing note immediately from the channel's held note (`libopenmpt` `S3M`).
    RetunesPlaying,
}

/// How an order naming an unstored pattern is played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MissingPatternRule {
    /// Plays 64 blank rows at the active speed and tempo (trackers' rule).
    Blank,
    /// Passes over the order without playing rows, keeping order indices intact (`libopenmpt`).
    Skip,
}

/// What the mixer does when a non-looped PCM voice finishes above silence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleEndDecay {
    /// Stops cleanly at the sample's last frame.
    Stop,
    /// Adds the voice's final output into a per-side offset decaying by `1/256` per output frame (`libopenmpt`
    /// click removal, `OFSDECAYSHIFT = 8`).
    OffsetDecay,
}

/// Whether the listener's Amiga output filter option applies to this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModFilterRule {
    /// Applies to Amiga formats (`MOD`), unfiltered for PC formats.
    ByFormat,
    /// Forces unfiltered output (`libopenmpt` `MOD` without `SONG_ISAMIGA`).
    Off,
}

/// Resonant filter coefficients and cutoff range used by the Impulse Tracker replayer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImpulseFilterRule {
    /// Impulse Tracker 2.14 coefficients (`d = dmp*r + dmp - 1`, `e = r^2`, 24-semitone divisor).
    ImpulseTracker,
    /// ModPlug Tracker filter coefficients (`Snd_flt.cpp`, `LimitMax(d, 2.0)`, 24-semitone divisor).
    ModPlug,
    /// ModPlug Tracker filter coefficients with `SONG_EXFILTERRANGE` (20-semitone divisor).
    ModPlugExtended,
}

/// OpenMPT-specific Impulse Tracker command extensions (`S9E`/`S9F` play direction and `T0x`/`T1x` `32..=255` clamp).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImpulseExtensions {
    /// Impulse Tracker 2.14 behavior: `S9E`/`S9F` ignored, `T1x` slides up from tempos below 32.
    ImpulseTracker,
    /// OpenMPT behavior: `S9E`/`S9F` switch playback direction, `T0x`/`T1x` clamp to `32..=255`.
    Openmpt,
}
