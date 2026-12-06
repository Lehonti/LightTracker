use core::num::{NonZeroU8, NonZeroU32, NonZeroUsize};

use serde::Serialize;

use lighttracker_engine::{
    INTERPOLATION_MODES, InterpolationMode, MOD_FILTERS, ModFilter, PLAY_AS, PlayAs,
};

use crate::diagnostics::{Diagnostic, DiagnosticId, DiagnosticLocation};
use crate::schema::{
    DEFAULT_DITHER_SEED, DEFAULT_EXPORT_RATE, MAX_CHANNEL_NUMBER, MAX_EXPORT_RATE,
    STEREO_SEPARATION_MAX, STEREO_SEPARATION_MIN, STEREO_SEPARATION_PLAY_DEFAULT,
    STEREO_SEPARATION_RENDER_DEFAULT,
};

/// Validated sample rate in `1..=MAX_EXPORT_RATE` Hz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct SampleRate(u32);

impl SampleRate {
    pub const DEFAULT: Self = Self(DEFAULT_EXPORT_RATE);

    /// # Errors
    /// Returns `usage.invalid_value` outside `1..=MAX_EXPORT_RATE`.
    pub fn new(raw: u32) -> Result<Self, Diagnostic> {
        if (1..=MAX_EXPORT_RATE).contains(&raw) {
            Ok(Self(raw))
        } else {
            Err(Diagnostic::new(
                DiagnosticId::UsageInvalidValue,
                DiagnosticLocation::none(),
                format!("Invalid --rate '{raw}': expected an integer in 1..={MAX_EXPORT_RATE}."),
            ))
        }
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Validated finite stereo separation percentage in `0.0..=200.0`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct StereoSeparation(f64);

impl StereoSeparation {
    pub const RENDER_DEFAULT: Self = Self(STEREO_SEPARATION_RENDER_DEFAULT);

    pub const PLAY_DEFAULT: Self = Self(STEREO_SEPARATION_PLAY_DEFAULT);

    /// Normalizes `-0.0` to `0.0`.
    ///
    /// # Errors
    /// Returns `usage.invalid_value` on non-finite or out-of-range values.
    pub fn new(raw: f64) -> Result<Self, Diagnostic> {
        if raw.is_finite() && (STEREO_SEPARATION_MIN..=STEREO_SEPARATION_MAX).contains(&raw) {
            let normalized = if matches!(raw.partial_cmp(&0.0), Some(core::cmp::Ordering::Equal)) {
                0.0
            } else {
                raw
            };
            Ok(Self(normalized))
        } else {
            Err(invalid_stereo_separation(raw))
        }
    }

    /// # Errors
    /// Returns `usage.invalid_value` on unparseable, non-finite, or out-of-range input.
    pub fn parse(raw: &str) -> Result<Self, Diagnostic> {
        let parsed = raw
            .trim()
            .parse::<f64>()
            .map_err(|_| invalid_stereo_separation(raw))?;
        Self::new(parsed)
    }

    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

fn invalid_stereo_separation(raw: impl core::fmt::Display) -> Diagnostic {
    Diagnostic::new(
        DiagnosticId::UsageInvalidValue,
        DiagnosticLocation::none(),
        format!(
            "Invalid --stereo-separation '{raw}': expected a finite number in {STEREO_SEPARATION_MIN}..={STEREO_SEPARATION_MAX}."
        ),
    )
}

/// Non-zero 32-bit TPDF dither seed (`1..=u32::MAX`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct DitherSeed(NonZeroU32);

impl DitherSeed {
    #[must_use]
    pub const fn default_seed() -> Self {
        match NonZeroU32::new(DEFAULT_DITHER_SEED) {
            Some(nz) => Self(nz),
            None => Self(NonZeroU32::MIN),
        }
    }

    /// # Errors
    /// Returns `usage.invalid_value` when `raw == 0`.
    pub fn new(raw: u32) -> Result<Self, Diagnostic> {
        NonZeroU32::new(raw).map(Self).ok_or_else(|| {
            Diagnostic::new(
                DiagnosticId::UsageInvalidValue,
                DiagnosticLocation::none(),
                "Invalid --seed '0': expected an integer in 1..=4294967295.",
            )
        })
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// 1-based channel number (`1..=MAX_CHANNEL_NUMBER`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct ChannelNumber(NonZeroU8);

impl ChannelNumber {
    /// # Errors
    /// Returns `usage.invalid_value` outside `1..=MAX_CHANNEL_NUMBER`.
    pub fn new(raw: u8) -> Result<Self, Diagnostic> {
        NonZeroU8::new(raw)
            .filter(|_| raw <= MAX_CHANNEL_NUMBER)
            .map(Self)
            .ok_or_else(|| {
                Diagnostic::new(
                    DiagnosticId::UsageInvalidValue,
                    DiagnosticLocation::none(),
                    format!(
                        "Invalid --mute '{raw}': expected a channel in 1..={MAX_CHANNEL_NUMBER}."
                    ),
                )
            })
    }

    /// 1-based channel number.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0.get()
    }

    #[must_use]
    pub(crate) fn zero_based_index(self) -> usize {
        usize::from(self.0.get().saturating_sub(1))
    }
}

/// Parallel job count (`1..=64`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct JobCount(NonZeroUsize);

impl JobCount {
    pub const ONE: Self = Self(NonZeroUsize::MIN);

    const MAX: usize = 64;

    /// # Errors
    /// Returns `usage.invalid_value` outside `1..=64`.
    pub fn new(raw: usize) -> Result<Self, Diagnostic> {
        NonZeroUsize::new(raw)
            .filter(|_| raw <= Self::MAX)
            .map(Self)
            .ok_or_else(|| {
                Diagnostic::new(
                    DiagnosticId::UsageInvalidValue,
                    DiagnosticLocation::none(),
                    format!(
                        "Invalid --jobs '{raw}': expected an integer in 1..={}.",
                        Self::MAX
                    ),
                )
            })
    }

    #[must_use]
    pub const fn get(self) -> usize {
        self.0.get()
    }
}

/// 1-based song number (`--song`); use [`Self::index`] for 0-based engine index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct SongNumber(NonZeroUsize);

impl SongNumber {
    pub const FIRST: Self = Self(NonZeroUsize::MIN);

    /// # Errors
    /// Returns `usage.invalid_value` when `raw == 0`.
    pub fn new(raw: usize) -> Result<Self, Diagnostic> {
        NonZeroUsize::new(raw).map(Self).ok_or_else(|| {
            Diagnostic::new(
                DiagnosticId::UsageInvalidValue,
                DiagnosticLocation::none(),
                "Invalid --song '0': expected an integer >= 1 (songs count from 1).",
            )
        })
    }

    /// 1-based song number.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0.get()
    }

    /// 0-based engine subsong index.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0.get().saturating_sub(1)
    }

    pub(crate) fn out_of_range(self, input: &str, count: usize) -> Diagnostic {
        let m = format!(
            "--song {} exceeds this module's {count} song(s).",
            self.get()
        );
        Diagnostic::at(DiagnosticId::RenderSongOutOfRange, input, m)
    }
}

pub(crate) fn mute_warnings<'a>(
    input: &'a str,
    muted: &'a [ChannelNumber],
    channels: u8,
) -> impl Iterator<Item = Diagnostic> + 'a {
    muted
        .iter()
        .filter(move |c| c.get() > channels)
        .map(move |c| {
            let m = format!(
                "--mute {} exceeds this module's {channels} channels.",
                c.get()
            );
            Diagnostic::at(DiagnosticId::RenderMuteOutOfRange, input, m)
        })
}

fn parse_named_option<T: Copy>(
    flag: &str,
    raw: &str,
    values: &[T],
    name_of: fn(T) -> &'static str,
) -> Result<T, Diagnostic> {
    values
        .iter()
        .copied()
        .find(|&item| name_of(item) == raw)
        .ok_or_else(|| {
            let expected: Vec<&str> = values.iter().map(|&item| name_of(item)).collect();
            Diagnostic::new(
                DiagnosticId::UsageInvalidValue,
                DiagnosticLocation::none(),
                format!("Invalid {flag} '{raw}': expected {}.", expected.join("|")),
            )
        })
}

/// # Errors
/// Returns `usage.invalid_value` for an unrecognized name.
pub fn parse_interpolation(raw: &str) -> Result<InterpolationMode, Diagnostic> {
    parse_named_option(
        "--interpolation",
        raw,
        &INTERPOLATION_MODES,
        InterpolationMode::name,
    )
}

/// # Errors
/// Returns `usage.invalid_value` for an unrecognized name.
pub fn parse_mod_filter(raw: &str) -> Result<ModFilter, Diagnostic> {
    parse_named_option("--mod-filter", raw, &MOD_FILTERS, ModFilter::name)
}

/// # Errors
/// Returns `usage.invalid_value` for an unrecognized name.
pub fn parse_play_as(raw: &str) -> Result<PlayAs, Diagnostic> {
    parse_named_option("--play-as", raw, &PLAY_AS, PlayAs::name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validated_newtypes_refuse_out_of_range_and_non_finite_values() {
        assert!(SampleRate::new(0).is_err());
        assert!(SampleRate::new(MAX_EXPORT_RATE + 1).is_err());
        assert_eq!(SampleRate::new(48_000).map(SampleRate::get), Ok(48_000));

        for bad in ["201", "-1", "wide", "nan", "inf", "-inf"] {
            let res = StereoSeparation::parse(bad);
            assert!(res.is_err(), "expected refusal for {bad}");
            if let Err(diag) = res {
                assert_eq!(diag.id, DiagnosticId::UsageInvalidValue);
                assert!(diag.message.contains("0..=200"));
            }
        }
        assert!(StereoSeparation::parse("0").is_ok());
        assert!(StereoSeparation::parse("62.5").is_ok());
        assert!(StereoSeparation::parse("200").is_ok());

        assert!(DitherSeed::new(0).is_err());
        assert!(DitherSeed::new(1).is_ok());
        assert!(ChannelNumber::new(0).is_err());
        assert!(ChannelNumber::new(65).is_err());
        assert!(ChannelNumber::new(64).is_ok());
        assert!(JobCount::new(0).is_err());
        assert!(JobCount::new(1).is_ok());
        assert!(JobCount::new(JobCount::MAX).is_ok());
        assert!(JobCount::new(JobCount::MAX + 1).is_err());
        assert!(SongNumber::new(0).is_err());
        assert_eq!(SongNumber::new(2).map(SongNumber::index), Ok(1));
        assert_eq!(SongNumber::FIRST.index(), 0);
        for mode in INTERPOLATION_MODES {
            assert_eq!(parse_interpolation(mode.name()), Ok(mode));
        }
        assert!(parse_interpolation("Cubic").is_err());
        for model in MOD_FILTERS {
            assert_eq!(parse_mod_filter(model.name()), Ok(model));
        }
        assert!(parse_mod_filter("A500").is_err());
        for mode in PLAY_AS {
            assert_eq!(parse_play_as(mode.name()), Ok(mode));
        }
        assert!(parse_play_as("OpenMPT").is_err());
    }
}
