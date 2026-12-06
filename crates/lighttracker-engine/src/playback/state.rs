use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
#[cfg(any(test, feature = "test-api"))]
use core::fmt;

use crate::convert::{f64_eq, f64_to_i32_wrapping, u64_to_f64};
use crate::math::{pow, round_half_up};
use crate::model::{MissingPatternRule, Module, PanLaw, PlaybackRules, next_order, rows_of};
use crate::playback::channel::Channel;
use crate::playback::impulse::{BACKGROUND_VOICES, ImpulseState};
use crate::playback::invert_loop::InvertedLoops;
use crate::playback::mod_filter::{ModFilter, ModFilterStage};
use crate::playback::offset_decay::OffsetDecayState;
use crate::playback::opl_tables::OplTables;
use crate::playback::pass_timeline::PassTimeline;
use crate::playback::sample_read::{INTERPOLATION_DEFAULT, InterpolationMode};
#[cfg(any(test, feature = "test-api"))]
use crate::playback::stereo::FinishObserver;
use crate::playback::types::{
    ChannelView, EngineView, GAIN_DB_NEUTRAL, GainError, MAX_ENGINE_CHANNELS, PlaybackMode,
    STEREO_SEPARATION_NEUTRAL, StereoSeparationError, clamp_gain_db, clamp_stereo_separation,
};

// Base mix gain ahead of soft clip at module amplification 1.0.
pub(super) const MASTER_GAIN: f64 = 0.4;

const QUICK_RAMP_UP_SECONDS: f64 = 363e-6;

const QUICK_RAMP_DOWN_SECONDS: f64 = 952e-6;

// Max per-tick gain ramp under `ByChange` and `QuickSlides`.
pub(super) const LONGEST_RAMP_FRAMES: i32 = 2048;

const MAX_PASS_SECONDS: f64 = 3600.0;

/// Initial channel pan (`0.0..=255.0`) at song start or `restart`.
#[must_use]
pub fn starting_pan(module: &Module, channel: usize) -> f64 {
    if let Some(pans) = module.channel_pans() {
        pans.get(channel).map_or(128.0, |p| p.get())
    } else if matches!(module.rules().pan_law, PanLaw::Ft2) {
        128.0
    } else if channel.is_multiple_of(4) || channel % 4 == 3 {
        64.0
    } else {
        192.0
    }
}

#[cfg(any(test, feature = "test-api"))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkipWayCounts {
    pub opl: u64,
    pub mixer_ping_pong: u64,
    pub closed_form: u64,
}

#[cfg(any(test, feature = "test-api"))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SnapshotRestoreCounts {
    pub pass: u64,
    pub loop_mode: u64,
}

#[cfg(any(test, feature = "test-api"))]
type MixObserverFn = dyn Fn(&[f32], &[f32], usize, usize) + Send + Sync;

/// Test callback observing mixed stereo frames before `finish_frames`.
#[cfg(any(test, feature = "test-api"))]
#[derive(Clone)]
pub struct MixObserver(Arc<MixObserverFn>);

#[cfg(any(test, feature = "test-api"))]
impl MixObserver {
    #[must_use]
    pub fn new<F>(callback: F) -> Self
    where
        F: Fn(&[f32], &[f32], usize, usize) + Send + Sync + 'static,
    {
        Self(Arc::new(callback))
    }

    pub(super) fn observe(&self, left: &[f32], right: &[f32], start: usize, frames: usize) {
        (self.0)(left, right, start, frames);
    }
}

#[cfg(any(test, feature = "test-api"))]
impl fmt::Debug for MixObserver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MixObserver(..)")
    }
}

#[derive(Debug, Clone)]
pub struct EngineState {
    pub module: Arc<Module>,
    pub opl_tables: Arc<OplTables>,
    pub sample_rate: f64,
    pub safe_rate: f64,
    pub mode: PlaybackMode,
    pub rules: PlaybackRules,
    pub gain: f64,
    pub quick_ramp_up_frames: i32,
    pub quick_ramp_down_frames: i32,
    pub channels: Box<[Channel]>,
    pub order: usize,
    pub row: usize,
    pub tick: u32,
    pub speed: u32,
    pub tempo: f64,
    pub global_volume: f64,
    pub ramped_global_volume: f64,
    pub global_volume_moved: bool,
    pub pattern_delay: u8,
    pub tick_delay: u16,
    pub sample_finetunes: Box<[Option<u8>]>,
    pub jump_order: Option<usize>,
    pub jump_row: Option<usize>,
    pub frames: u64,
    pub tick_frames_left: usize,
    pub tick_carry: f64,
    pub ended: bool,
    pub outside_the_pass: bool,
    pub restart_row: bool,
    /// Farandole Composer fine tempo (ticks/sec added to coarse tempo; 0 in other formats).
    pub fine_tempo: i16,
    pub song_frame: u64,
    pub pass_elapsed_frames: u64,
    pub loop_count: u64,
    pub stride: usize,
    pub played: Box<[u8]>,
    pub first_frame: Box<[f64]>,
    pub order_first_frame: Box<[f64]>,
    pub loop_jump: bool,
    pub pattern_end_order: Option<usize>,
    pub next_pattern_row: Option<usize>,
    pub pass_frame_limit: f64,
    pub pass_frames: Option<u64>,
    pub timeline: Option<PassTimeline>,
    pub stereo_separation: f64,
    pub interpolation: InterpolationMode,
    pub gain_db: f64,
    pub gain_factor: f64,
    pub mod_filter: ModFilterStage,
    /// ProTracker `E0x` LED filter state (off at start, snapshotted).
    pub led_filter: bool,
    pub offset_decay: OffsetDecayState,
    pub start_order: usize,
    pub earlier_played: Option<(Arc<[u8]>, u8)>,
    pub linear_freq_cache: [(u64, f64); MAX_ENGINE_CHANNELS],
    pub impulse: Option<Box<ImpulseState>>,
    pub inverted: Option<Box<InvertedLoops>>,
    #[cfg(any(test, feature = "test-api"))]
    pub mix_observer: Option<MixObserver>,
    #[cfg(any(test, feature = "test-api"))]
    pub finish_observer: Option<FinishObserver>,
    #[cfg(any(test, feature = "test-api"))]
    pub skip_way_counts: SkipWayCounts,
    #[cfg(any(test, feature = "test-api"))]
    pub snapshot_restore_counts: SnapshotRestoreCounts,
}

pub(super) enum SubsongSeed<'a> {
    Full(Option<(Arc<[u8]>, u8)>),
    Discovery { owners: &'a [u8], subsong_index: u8 },
}

impl EngineState {
    #[must_use]
    pub fn new(
        module: Arc<Module>,
        opl_tables: Arc<OplTables>,
        sample_rate: f64,
        mode: PlaybackMode,
    ) -> Self {
        Self::new_for_subsong(
            module,
            opl_tables,
            sample_rate,
            mode,
            0,
            SubsongSeed::Full(None),
        )
    }

    #[must_use]
    pub(super) fn new_for_subsong(
        module: Arc<Module>,
        opl_tables: Arc<OplTables>,
        sample_rate: f64,
        mode: PlaybackMode,
        start_order: usize,
        seed: SubsongSeed<'_>,
    ) -> Self {
        let safe_rate = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            0.0
        };
        let rules = module.rules();
        let gain = MASTER_GAIN * module.amplification().get();
        let quick_ramp_up_frames =
            f64_to_i32_wrapping(round_half_up(safe_rate * QUICK_RAMP_UP_SECONDS)).max(1);
        let quick_ramp_down_frames =
            f64_to_i32_wrapping(round_half_up(safe_rate * QUICK_RAMP_DOWN_SECONDS)).max(1);

        let chan_len = usize::from(module.channels().get());
        let mut channels = Vec::with_capacity(chan_len);
        for idx in 0..chan_len {
            channels.push(Channel::new(starting_pan(&module, idx)));
        }

        let order_len = module.total_orders();
        let mut stride = 1_usize;
        for order in 0..order_len {
            let r = usize::from(rows_of(&module, order));
            if r > stride {
                stride = r;
            }
        }
        let table_len = order_len.saturating_mul(stride);
        let mut played = vec![0_u8; table_len];
        let (earlier_played, record_first_frames) = match seed {
            SubsongSeed::Full(earlier) => {
                if let Some((ref owners, subsong_index)) = earlier {
                    for (dst, &owner) in played.iter_mut().zip(owners.iter()) {
                        if owner < subsong_index {
                            *dst = 2;
                        }
                    }
                }
                (earlier, true)
            }
            SubsongSeed::Discovery {
                owners,
                subsong_index,
            } => {
                for (dst, &owner) in played.iter_mut().zip(owners.iter()) {
                    if owner < subsong_index {
                        *dst = 2;
                    }
                }
                (None, false)
            }
        };
        let impulse = ImpulseState::of(&module).map(Box::new);
        if impulse.is_some() {
            let voices = chan_len..chan_len + BACKGROUND_VOICES;
            channels.extend(voices.map(|idx| Channel::new(starting_pan(&module, idx))));
        }
        let global_vol = impulse.as_deref().map_or_else(
            || f64::from(module.global_volume().get()),
            ImpulseState::engine_global_volume,
        );

        let initial_order = first_playable_order(&module, rules.missing_pattern, start_order);
        Self {
            order: initial_order,
            row: 0,
            tick: 0,
            speed: u32::from(module.default_speed().get()),
            tempo: module.default_tempo().get(),
            global_volume: global_vol,
            ramped_global_volume: global_vol,
            global_volume_moved: false,
            pattern_delay: 0,
            tick_delay: 0,
            sample_finetunes: vec![None; module.instruments().len()].into_boxed_slice(),
            jump_order: None,
            jump_row: None,
            frames: 0,
            tick_frames_left: 0,
            tick_carry: 0.0,
            ended: initial_order >= order_len,
            outside_the_pass: false,
            restart_row: true,
            fine_tempo: 0,
            song_frame: 0,
            pass_elapsed_frames: 0,
            loop_count: 0,
            stride,
            played: played.into_boxed_slice(),
            first_frame: if record_first_frames {
                vec![-1.0_f64; table_len].into_boxed_slice()
            } else {
                Box::new([])
            },
            order_first_frame: if record_first_frames {
                vec![-1.0_f64; order_len].into_boxed_slice()
            } else {
                Box::new([])
            },
            loop_jump: false,
            pattern_end_order: None,
            next_pattern_row: None,
            pass_frame_limit: MAX_PASS_SECONDS * safe_rate,
            pass_frames: None,
            timeline: None,
            stereo_separation: STEREO_SEPARATION_NEUTRAL,
            interpolation: INTERPOLATION_DEFAULT,
            gain_db: GAIN_DB_NEUTRAL,
            gain_factor: 1.0,
            mod_filter: ModFilterStage::OFF,
            led_filter: false,
            offset_decay: OffsetDecayState::default(),
            start_order,
            earlier_played,
            linear_freq_cache: [(u64::MAX, 0.0); MAX_ENGINE_CHANNELS],
            impulse,
            inverted: InvertedLoops::of(&module).map(Box::new),
            #[cfg(any(test, feature = "test-api"))]
            mix_observer: None,
            #[cfg(any(test, feature = "test-api"))]
            finish_observer: None,
            #[cfg(any(test, feature = "test-api"))]
            skip_way_counts: SkipWayCounts::default(),
            #[cfg(any(test, feature = "test-api"))]
            snapshot_restore_counts: SnapshotRestoreCounts::default(),
            channels: channels.into_boxed_slice(),
            module,
            opl_tables,
            sample_rate,
            safe_rate,
            mode,
            rules,
            gain,
            quick_ramp_up_frames,
            quick_ramp_down_frames,
        }
    }

    // Resolves raw file `Bxx` / pattern-end order to unified order (`total_orders()` means out of list).
    #[must_use]
    pub(super) fn jump_target_of(module: &Module, raw_order: u8) -> usize {
        let idx = usize::from(raw_order);
        if let Some(extra) = module.extra_orders() {
            extra
                .jump_targets()
                .get(idx)
                .map_or_else(|| module.total_orders(), |&t| usize::from(t))
        } else {
            module.jump_targets().map_or(idx, |targets| {
                targets
                    .get(idx)
                    .map_or_else(|| module.orders().len(), |&t| usize::from(t))
            })
        }
    }

    #[must_use]
    pub(super) fn is_earlier_played(&self, order: usize, row: usize) -> bool {
        let Some((ref owners, subsong_index)) = self.earlier_played else {
            return false;
        };
        if order >= self.module.total_orders() {
            return false;
        }
        let key = order.saturating_mul(self.stride).saturating_add(row);
        owners.get(key).is_some_and(|&owner| owner < subsong_index)
    }

    /// Updates `mode`, clamping `song_frame` to `pass_frames` when entering `Loop` past pass 1.
    pub fn set_mode(&mut self, next: PlaybackMode) {
        self.mode = next;
        if next == PlaybackMode::Loop
            && let Some(pf) = self.pass_frames
            && self.song_frame > pf
        {
            self.song_frame = pf;
        }
    }

    /// Validates and clamps `stereo_separation` (`0.0..=200.0`).
    ///
    /// # Errors
    /// Returns [`StereoSeparationError::NotANumber`] on `NaN`, leaving state unchanged.
    pub fn set_stereo_separation(&mut self, percent: f64) -> Result<(), StereoSeparationError> {
        self.stereo_separation = clamp_stereo_separation(percent)?;
        Ok(())
    }

    pub(super) fn set_gain_db(&mut self, db: f64) -> Result<(), GainError> {
        let clamped = clamp_gain_db(db)?;
        self.gain_db = clamped;
        self.gain_factor = if f64_eq(clamped, GAIN_DB_NEUTRAL) {
            1.0
        } else {
            pow(10.0, clamped / 20.0)
        };
        Ok(())
    }

    pub(super) fn set_mod_filter(&mut self, model: ModFilter) {
        if model != self.mod_filter.model() {
            self.mod_filter = ModFilterStage::new(
                model,
                self.safe_rate,
                self.module.format(),
                self.rules.mod_filter,
            );
        }
    }

    /// Sets channel mute; ignores out-of-range indices.
    pub fn set_muted(&mut self, channel: usize, muted: bool) {
        if let Some(target) = self.channels.get_mut(channel) {
            target.muted = muted;
        }
    }

    /// Overwrites `out` in place (0 allocs), resetting inactive trailing slots `channel_count..32`.
    pub fn write_view_into(&self, out: &mut EngineView) {
        out.order = self.order;
        out.pattern = self.module.order_pattern(self.order).unwrap_or(0);
        out.row = self.row;
        out.rows = rows_of(&self.module, self.order);
        out.tick = self.tick;
        out.speed = self.speed;
        out.tempo = self.tempo;
        out.global_volume = self.global_volume;
        out.frames = self.frames;
        out.seconds = if self.safe_rate > 0.0 {
            u64_to_f64(self.song_frame) / self.safe_rate
        } else {
            0.0
        };
        out.ended = self.ended;
        out.loop_count = self.loop_count;

        let mut views = [ChannelView::INACTIVE; MAX_ENGINE_CHANNELS];
        for (slot, channel) in views.iter_mut().zip(self.channels.iter()) {
            *slot = channel.to_view();
        }
        let count = self.module.channels();
        let slice = views.get(..usize::from(count.get())).unwrap_or(&[]);
        out.overwrite_channels(count, slice);
    }
}

#[must_use]
pub(super) fn order_is_playable(module: &Module, order: usize) -> bool {
    module
        .order_pattern(order)
        .is_some_and(|pat| usize::from(pat) < module.patterns().len())
}

#[must_use]
pub(super) fn first_playable_order(
    module: &Module,
    rule: MissingPatternRule,
    from: usize,
) -> usize {
    let total = module.total_orders();
    if !matches!(rule, MissingPatternRule::Skip) || from >= total {
        return from;
    }
    let mut cur = from;
    let mut steps = 0_usize;
    while cur < total && steps < total {
        if order_is_playable(module, cur) {
            return cur;
        }
        cur = next_order(module, cur);
        steps += 1;
    }
    total
}
