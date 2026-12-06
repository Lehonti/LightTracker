use std::sync::Arc;

use lighttracker_engine::{
    EngineView, InterpolationMode, ModFilter, ModuleError, PlayAs, PlaybackMode, round_half_up,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputSampleFormat {
    F32,
    I16,
    U16,
    I32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioStreamConfig {
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: OutputSampleFormat,
}

/// Frames between periodic `View` reports (matches `web/src/scripts/worklet.ts`).
pub const REPORT_FRAMES: usize = 1_024;

/// Rounds `seconds * sample_rate` to nearest frame, ties toward `+Infinity`.
#[must_use]
pub fn seek_seconds_to_frame(seconds: f64, sample_rate: f64) -> f64 {
    round_half_up(seconds * sample_rate)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SequenceSettings {
    /// Stereo separation percentage (`0.0..=200.0`).
    pub stereo_separation: f64,
    pub interpolation: InterpolationMode,
    pub mod_filter: ModFilter,
    /// 0-based subsong index; out-of-range falls back to `0`.
    pub song: usize,
}

#[derive(Debug, Clone)]
pub enum ToTransport {
    /// Immediately unloads any active song, parses off-audio, and cues subsong `song` (0-based; out-of-range falls back to `0`).
    Load {
        id: u64,
        bytes: Arc<[u8]>,
        mode: PlaybackMode,
        song: usize,
        play_as: PlayAs,
    },
    Unload,
    Play,
    /// Pauses and emits an immediate `View` report if loaded.
    Pause,
    /// Seeks to `(order, row)`, clears end-of-pass state, and emits a `View` report if loaded.
    Seek {
        order: usize,
        row: usize,
    },
    /// Seeks to the nearest tick at or before `seconds`, clears end-of-pass state, and emits a `View` report.
    SeekTime {
        seconds: f64,
    },
    /// Does not emit a report.
    Mute {
        channel: usize,
        muted: bool,
    },
    /// Does not emit a report.
    Mode {
        mode: PlaybackMode,
    },
    /// Sticky percentage (`0.0..=200.0`); applies to active and future engines.
    StereoSeparation {
        percent: f64,
    },
    /// Sticky; applies to active and future engines.
    Interpolation {
        mode: InterpolationMode,
    },
    /// Sticky; applies to active and future engines.
    ModFilter {
        model: ModFilter,
    },
    /// Sticky gain (`0.0..=1.0`; `1.0` is bit-exact bypass).
    Volume {
        gain: f32,
    },
    /// Tears down any failed stream and retries opening the default device.
    ReopenOutput,
}

/// FIFO reports emitted over the single wait-free report ring.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CallbackReport {
    /// Installed and cued (not yet playing).
    Loaded { id: u64, view: EngineView },
    /// Periodic every `REPORT_FRAMES` while playing, or immediate after `Pause`/`Seek`/`SeekTime`.
    View { id: u64, view: EngineView },
    /// Pass ended in `PlaybackMode::Pass`; playback stopped.
    Ended { id: u64, view: EngineView },
    /// Load failed; emitted in FIFO order on the same ring.
    Refused { id: u64, error: ModuleError },
}

pub type TransportReport = CallbackReport;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputEvent {
    Available {
        sample_rate: u32,
        channels: u16,
    },
    Absent {
        reason: String,
    },
    Lost {
        reason: String,
    },
    /// Reopened after absence or loss; rate or channels may have changed.
    Restored {
        sample_rate: u32,
        channels: u16,
    },
}

pub(crate) trait OutputSample: Copy {
    const SILENCE: Self;
    fn from_f32(sample: f32) -> Self;
}

impl OutputSample for f32 {
    const SILENCE: Self = 0.0;
    #[inline]
    fn from_f32(s: f32) -> Self {
        if s.is_finite() { s } else { 0.0 }
    }
}

impl OutputSample for i16 {
    const SILENCE: Self = 0;
    #[expect(
        clippy::as_conversions,
        reason = "finite sample clamped to [-1.0, 1.0] and scaled within i16::MIN..=i16::MAX"
    )]
    #[inline]
    fn from_f32(s: f32) -> Self {
        if !s.is_finite() {
            return 0;
        }
        ((f64::from(s).clamp(-1.0, 1.0) * 32_768.0).clamp(-32_768.0, 32_767.0)) as Self
    }
}

impl OutputSample for u16 {
    const SILENCE: Self = 32_768;
    #[inline]
    fn from_f32(s: f32) -> Self {
        u16::try_from(i32::from(i16::from_f32(s)).saturating_add(32_768)).unwrap_or(Self::SILENCE)
    }
}

impl OutputSample for i32 {
    const SILENCE: Self = 0;
    #[expect(
        clippy::as_conversions,
        reason = "finite sample clamped to [-1.0, 1.0] and scaled within i32::MIN..=i32::MAX"
    )]
    #[inline]
    fn from_f32(s: f32) -> Self {
        if !s.is_finite() {
            return 0;
        }
        ((f64::from(s).clamp(-1.0, 1.0) * 2_147_483_648.0).clamp(-2_147_483_648.0, 2_147_483_647.0))
            as Self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seek_seconds_to_frame_ties_toward_plus_infinity() {
        assert_eq!(seek_seconds_to_frame(0.5, 1.0).to_bits(), 1.0_f64.to_bits());
        assert_eq!(
            seek_seconds_to_frame(-0.5, 1.0).to_bits(),
            (-0.0_f64).to_bits()
        );
        assert!(seek_seconds_to_frame(f64::NAN, 48_000.0).is_nan());
        assert_eq!(
            seek_seconds_to_frame(2_879.6 / 48_000.0, 48_000.0).to_bits(),
            2_880.0_f64.to_bits()
        );
    }
}
