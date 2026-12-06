use core::fmt;
use core::num::NonZeroU8;

use crate::convert::{f64_eq, f64_to_u32_wrapping};
use crate::math::{floor, max_nan, min_nan};
use crate::model::{ChannelCount, Module, rows_of};

pub(super) const MAX_ENGINE_CHANNELS: usize = 64;

/// Percent (`0.0` = mono fold-down).
pub const STEREO_SEPARATION_LEAST: f64 = 0.0;

/// Percent (`100.0` = unscaled panning).
pub const STEREO_SEPARATION_NEUTRAL: f64 = 100.0;

/// Percent (`200.0` = doubled side width).
pub const STEREO_SEPARATION_MOST: f64 = 200.0;

pub const GAIN_DB_LEAST: f64 = -40.0;
/// Gain stage bypassed at `0.0` dB.
pub const GAIN_DB_NEUTRAL: f64 = 0.0;
pub const GAIN_DB_MOST: f64 = 20.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaybackMode {
    Loop,
    Pass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StereoSeparationError {
    NotANumber,
}

impl fmt::Display for StereoSeparationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotANumber => f.write_str("a stereo separation that is no number"),
        }
    }
}

impl core::error::Error for StereoSeparationError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GainError {
    NotANumber,
}

impl fmt::Display for GainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotANumber => f.write_str("a master gain that is no number"),
        }
    }
}

impl core::error::Error for GainError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeekError {
    NaNCoordinate,
}

impl fmt::Display for SeekError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NaNCoordinate => f.write_str("seek requires numeric order and row"),
        }
    }
}

impl core::error::Error for SeekError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderError {
    StereoSliceOutOfBounds {
        offset: usize,
        frames: usize,
        left_len: usize,
        right_len: usize,
    },
    MonoSliceOutOfBounds {
        offset: usize,
        frames: usize,
        len: usize,
    },
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StereoSliceOutOfBounds {
                offset,
                frames,
                left_len,
                right_len,
            } => write!(
                f,
                "render of {frames} frames at {offset} into outputs of {left_len} and {right_len}"
            ),
            Self::MonoSliceOutOfBounds {
                offset,
                frames,
                len,
            } => write!(
                f,
                "render of {frames} frames at {offset} into mono output of {len}"
            ),
        }
    }
}

impl core::error::Error for RenderError {}

/// Clamps `percent` into `0.0..=200.0` (`-0.0 -> +0.0`).
///
/// # Errors
/// Returns [`StereoSeparationError::NotANumber`] on `NaN`.
pub fn clamp_stereo_separation(percent: f64) -> Result<f64, StereoSeparationError> {
    if percent.is_nan() {
        return Err(StereoSeparationError::NotANumber);
    }
    Ok(min_nan(
        STEREO_SEPARATION_MOST,
        max_nan(STEREO_SEPARATION_LEAST, percent),
    ))
}

/// Clamps `db` into `-40.0..=20.0` (`-0.0 -> +0.0`).
///
/// # Errors
/// Returns [`GainError::NotANumber`] on `NaN`.
pub fn clamp_gain_db(db: f64) -> Result<f64, GainError> {
    if db.is_nan() {
        return Err(GainError::NotANumber);
    }
    let clamped = min_nan(GAIN_DB_MOST, max_nan(GAIN_DB_LEAST, db));
    if f64_eq(clamped, GAIN_DB_NEUTRAL) {
        Ok(GAIN_DB_NEUTRAL)
    } else {
        Ok(clamped)
    }
}

/// Clamps `(order, row)` into valid indices of `module`.
///
/// # Errors
/// Returns [`SeekError::NaNCoordinate`] if `order` or `row` is `NaN`.
pub fn clamp_seek_target(
    module: &Module,
    order: f64,
    row: f64,
) -> Result<(usize, usize), SeekError> {
    if order.is_nan() || row.is_nan() {
        return Err(SeekError::NaNCoordinate);
    }
    let max_order = module.total_orders().saturating_sub(1);
    let max_order_f64 = f64::from(u32::try_from(max_order).unwrap_or(u32::MAX));
    let clamped_order = if order <= 0.0 {
        0
    } else if order >= max_order_f64 {
        max_order
    } else {
        usize::try_from(f64_to_u32_wrapping(floor(order))).unwrap_or(max_order)
    };
    let max_row = usize::from(rows_of(module, clamped_order).saturating_sub(1));
    let max_row_f64 = f64::from(u32::try_from(max_row).unwrap_or(u32::MAX));
    let clamped_row = if row <= 0.0 {
        0
    } else if row >= max_row_f64 {
        max_row
    } else {
        usize::try_from(f64_to_u32_wrapping(floor(row))).unwrap_or(max_row)
    };
    Ok((clamped_order, clamped_row))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelView {
    pub active: bool,
    pub instrument: Option<NonZeroU8>,
    pub sample_index: Option<u8>,
    pub position: f64,
    pub step: f64,
    pub level: f64,
    pub pan: f64,
    pub note: Option<NonZeroU8>,
    pub triggered_at: Option<u64>,
}

impl ChannelView {
    pub(super) const INACTIVE: Self = Self {
        active: false,
        instrument: None,
        sample_index: None,
        position: 0.0,
        step: 0.0,
        level: 0.0,
        pan: 0.0,
        note: None,
        triggered_at: None,
    };
}

/// Stack-resident playback snapshot (`0` heap allocations).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineView {
    pub order: usize,
    pub pattern: u8,
    pub row: usize,
    pub rows: u16,
    pub tick: u32,
    pub speed: u32,
    pub tempo: f64,
    pub global_volume: f64,
    pub frames: u64,
    pub seconds: f64,
    pub ended: bool,
    pub loop_count: u64,
    channels: [ChannelView; MAX_ENGINE_CHANNELS],
    channel_count: ChannelCount,
}

impl EngineView {
    #[must_use]
    pub fn empty(channel_count: ChannelCount) -> Self {
        Self {
            order: 0,
            pattern: 0,
            row: 0,
            rows: 0,
            tick: 0,
            speed: 0,
            tempo: 0.0,
            global_volume: 0.0,
            frames: 0,
            seconds: 0.0,
            ended: false,
            loop_count: 0,
            channels: [ChannelView::INACTIVE; MAX_ENGINE_CHANNELS],
            channel_count,
        }
    }

    #[must_use]
    pub fn channels(&self) -> &[ChannelView] {
        let len = usize::from(self.channel_count.get());
        self.channels.get(..len).unwrap_or(&self.channels)
    }

    pub(super) fn overwrite_channels(&mut self, channel_count: ChannelCount, src: &[ChannelView]) {
        self.channel_count = channel_count;
        let active_len = usize::from(channel_count.get()).min(MAX_ENGINE_CHANNELS);
        for (idx, slot) in self.channels.iter_mut().enumerate() {
            if idx < active_len {
                *slot = src.get(idx).copied().unwrap_or(ChannelView::INACTIVE);
            } else {
                *slot = ChannelView::INACTIVE;
            }
        }
    }
}
