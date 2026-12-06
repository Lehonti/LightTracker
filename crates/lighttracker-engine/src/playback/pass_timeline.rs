use alloc::boxed::Box;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::convert::u64_to_f64;
use crate::model::SampleLoop;
use crate::model::SongTimeline;
use crate::playback::channel::Direction;
use crate::playback::channel::VoiceFilter;
use crate::playback::impulse::ImpulseState;
use crate::playback::invert_loop::InvertedFrames;
use crate::playback::offset_decay::OffsetDecayState;
use crate::playback::opl::OplSnapshot;
use crate::tables::effect_codes::{Effect, RetrigVolume};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ChannelVoiceSnapshot {
    pub(super) instrument_number: Option<NonZeroU8>,
    pub(super) sample_instrument: Option<NonZeroU8>,
    pub(super) sample_index: Option<u8>,
    pub(super) note: Option<NonZeroU8>,
    pub(super) active: bool,
    pub(super) position: f64,
    pub(super) direction: Direction,
    pub(super) step: f64,
    pub(super) period: f64,
    pub(super) target_period: f64,
    pub(super) volume: f64,
    pub(super) pan: f64,
    pub(super) key_on: bool,
    pub(super) fade: u16,
    pub(super) volume_envelope_tick: u32,
    pub(super) panning_envelope_tick: u32,
    pub(super) auto_vibrato_position: u8,
    pub(super) auto_vibrato_ticks: u32,
    pub(super) vibrato_position: u8,
    pub(super) tremolo_position: u8,
    pub(super) vibrato_control: u8,
    pub(super) tremolo_control: u8,
    pub(super) vibrato_speed: u8,
    pub(super) vibrato_depth: u8,
    pub(super) tremolo_speed: u8,
    pub(super) tremolo_depth: u8,
    pub(super) gain_left: f64,
    pub(super) gain_right: f64,
    pub(super) gain_step_left: f64,
    pub(super) gain_step_right: f64,
    pub(super) gain_target_left: f64,
    pub(super) gain_target_right: f64,
    pub(super) ramp_frames: i32,
    pub(super) quick_ramp: bool,
    pub(super) level: f64,
    pub(super) triggered_on_tick: bool,
    pub(super) opl_freq_hz: f64,
    pub(super) opl_volume: f64,
    pub(super) filter: VoiceFilter,
    pub(super) held_loop: Option<SampleLoop>,
    pub(super) surround: bool,
    pub(super) next_sample: Option<NonZeroU8>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelMemorySnapshot {
    pub(super) porta_up_memory: u8,
    pub(super) porta_down_memory: u8,
    pub(super) tone_porta_memory: u8,
    pub(super) vol_slide_memory: u16,
    pub(super) fine_up_memory: u8,
    pub(super) fine_down_memory: u8,
    pub(super) fine_vol_up_memory: u8,
    pub(super) fine_vol_down_memory: u8,
    pub(super) extra_fine_up_memory: u8,
    pub(super) extra_fine_down_memory: u8,
    pub(super) sample_offset_memory: u16,
    pub(super) high_sample_offset: u32,
    pub(super) loop_exited: bool,
    pub(super) pan_slide_memory: u8,
    pub(super) retrig_memory: u8,
    pub(super) retrig_vol_memory: RetrigVolume,
    pub(super) retrig_counter: u32,
    pub(super) tremor_memory: u8,
    pub(super) tremor_position: u32,
    pub(super) tremor_muted: bool,
    pub(super) global_slide_memory: u8,
    pub(super) porta_memory: u8,
    pub(super) arpeggio_memory: u8,
    pub(super) retrig_parameter: u8,
    pub(super) retrig_ticks: u32,
    pub(super) extended_memory: u8,
    pub(super) tempo_memory: u8,
    pub(super) rate_override: Option<u16>,
    pub(super) loop_row: u16,
    pub(super) loop_count: u8,
    pub(super) finetune_override: Option<i16>,
    pub glissando: bool,
    pub sliding: bool,
    pub note_finetune: Option<i16>,
    pub stacked_offset: u64,
    pub(super) delay_tick: Option<u8>,
    pub(super) delay_note: u8,
    pub(super) delay_instrument: u8,
    pub(super) delay_volume: u8,
    pub(super) lasting: Option<Effect>,
    pub(super) lasting_parameter: u8,
    pub(super) frequency_adjust: f64,
    pub(super) far_port_step: f64,
    pub(super) retrig_count: u32,
    pub(super) invert_speed: u8,
    pub(super) invert_count: u8,
    pub(super) invert_offset: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelSnapshot {
    pub(super) voice: ChannelVoiceSnapshot,
    pub memory: ChannelMemorySnapshot,
    pub(super) opl: OplSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ImpulseSnapshot(pub(super) Box<ImpulseState>);

#[derive(Debug, Clone, PartialEq)]
pub struct EngineSnapshot {
    pub song_frame: u64,
    pub(super) order: usize,
    pub(super) row: usize,
    pub(super) tick: u32,
    pub(super) speed: u32,
    pub(super) tempo: f64,
    pub(super) global_volume: f64,
    pub(super) ramped_global_volume: f64,
    pub(super) global_volume_moved: bool,
    pub(super) led_filter: bool,
    pub(super) offset_decay: OffsetDecayState,
    pub(super) pattern_delay: u8,
    pub(super) tick_delay: u16,
    pub sample_finetunes: Option<Box<[Option<u8>]>>,
    pub(super) jump_order: Option<usize>,
    pub(super) jump_row: Option<usize>,
    pub(super) tick_carry: f64,
    pub(super) restart_row: bool,
    pub(super) fine_tempo: i16,
    pub(super) loop_jump: bool,
    pub(super) pattern_end_order: Option<usize>,
    pub(super) next_pattern_row: Option<usize>,
    pub played: Box<[u8]>,
    pub channels: Box<[ChannelSnapshot]>,
    pub(super) impulse: Option<ImpulseSnapshot>,
    pub(super) inverted: Option<InvertedFrames>,
}

#[derive(Debug, Clone)]
pub struct PassTimeline {
    sample_rate: f64,
    frames: u64,
    rows: Box<[f64]>,
    orders: Box<[f64]>,
    snapshots: Box<[EngineSnapshot]>,
}

impl PassTimeline {
    pub(super) fn from_parts_inner(
        sample_rate: f64,
        frames: u64,
        rows: Box<[f64]>,
        orders: Box<[f64]>,
        snapshots: Box<[EngineSnapshot]>,
    ) -> Self {
        Self {
            sample_rate,
            frames,
            rows,
            orders,
            snapshots,
        }
    }

    #[cfg(any(test, feature = "test-api"))]
    #[must_use]
    pub fn from_parts(
        sample_rate: f64,
        frames: u64,
        rows: Box<[f64]>,
        orders: Box<[f64]>,
        snapshots: Box<[EngineSnapshot]>,
    ) -> Self {
        Self::from_parts_inner(sample_rate, frames, rows, orders, snapshots)
    }

    /// Sample rate in Hz (`0.0` for degenerate rates).
    #[must_use]
    pub const fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    #[must_use]
    pub const fn frames(&self) -> u64 {
        self.frames
    }

    /// Pass 1 duration in seconds (`0.0` when `!(sample_rate > 0.0)`).
    #[must_use]
    pub fn seconds(&self) -> f64 {
        if self.sample_rate > 0.0 {
            let raw = u64_to_f64(self.frames) / self.sample_rate;
            if raw.is_finite() && raw >= 0.0 {
                raw
            } else {
                0.0
            }
        } else {
            0.0
        }
    }

    /// First frame of each `order * stride + row` (`-1.0` if unreached).
    #[must_use]
    pub fn rows(&self) -> &[f64] {
        &self.rows
    }

    /// First frame of each order (`-1.0` if unreached).
    #[must_use]
    pub fn orders(&self) -> &[f64] {
        &self.orders
    }

    #[must_use]
    pub fn snapshot_frames(&self) -> Box<[f64]> {
        let mut out = Vec::with_capacity(self.snapshots.len());
        for snap in &self.snapshots {
            out.push(u64_to_f64(snap.song_frame));
        }
        out.into_boxed_slice()
    }

    /// # Panics
    /// Never panics; all projected times are guarded finite and non-negative.
    #[expect(
        clippy::panic,
        reason = "seconds and order_starts are guarded to finite non-negative f64 values before SongTimeline::new"
    )]
    #[must_use]
    pub fn to_song_timeline(&self) -> SongTimeline {
        let secs = self.seconds();
        let mut starts = Vec::with_capacity(self.orders.len());
        for &frame in &self.orders {
            if frame >= 0.0 && self.sample_rate > 0.0 {
                let raw = frame / self.sample_rate;
                if raw.is_finite() && raw >= 0.0 {
                    starts.push(Some(raw));
                } else {
                    starts.push(None);
                }
            } else {
                starts.push(None);
            }
        }
        let Ok(timeline) = SongTimeline::new(secs, starts.into_boxed_slice()) else {
            panic!(
                "guarded finite non-negative seconds and order_starts satisfy SongTimeline::new"
            );
        };
        timeline
    }

    pub(super) fn snapshots_slice(&self) -> &[EngineSnapshot] {
        &self.snapshots
    }

    #[cfg(any(test, feature = "test-api"))]
    #[must_use]
    pub fn snapshots(&self) -> &[EngineSnapshot] {
        &self.snapshots
    }
}
