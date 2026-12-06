use alloc::sync::Arc;
use core::cmp::Ordering;

use crate::convert::{f64_eq, u32_to_usize, usize_to_u64};
use crate::model::Module;
use crate::playback::mixer::{mix, mix_mono};
use crate::playback::mod_filter::ModFilter;
use crate::playback::opl_tables::OplTables;
use crate::playback::pass::{advance_song_frame, restart};
use crate::playback::pass_timeline::PassTimeline;
use crate::playback::sample_read::InterpolationMode;
use crate::playback::seek::{seek, seek_frame};
use crate::playback::snapshot::restore_snapshot;
use crate::playback::state::{EngineState, SubsongSeed};
#[cfg(any(test, feature = "test-api"))]
use crate::playback::state::{MixObserver, SkipWayCounts, SnapshotRestoreCounts};
#[cfg(any(test, feature = "test-api"))]
use crate::playback::stereo::FinishObserver;
use crate::playback::subsongs::SubsongSpec;
use crate::playback::tick::play_tick;
use crate::playback::types::{
    EngineView, GainError, PlaybackMode, RenderError, StereoSeparationError,
};

#[derive(Debug, Clone)]
pub struct Engine {
    state: EngineState,
}

impl Engine {
    #[must_use]
    pub fn new(
        module: Arc<Module>,
        sample_rate: f64,
        mode: PlaybackMode,
        pass: Option<&PassTimeline>,
    ) -> Self {
        Self::from_parts_inner(module, Arc::new(OplTables::new()), sample_rate, mode, pass)
    }

    fn from_state(mut state: EngineState, pass: Option<&PassTimeline>) -> Self {
        if let Some(p) = pass
            && f64_eq(p.sample_rate(), state.safe_rate)
            && p.rows().len() == state.first_frame.len()
            && p.orders().len() == state.order_first_frame.len()
        {
            state.timeline = Some(p.clone());
            state.pass_frames = Some(p.frames());
            if let Some(last) = p.snapshots_slice().last() {
                restore_snapshot(&mut state, p, last);
            }
            restart(&mut state);
        }
        Self { state }
    }

    pub(super) fn from_parts_inner(
        module: Arc<Module>,
        opl_tables: Arc<OplTables>,
        sample_rate: f64,
        mode: PlaybackMode,
        pass: Option<&PassTimeline>,
    ) -> Self {
        Self::from_state(
            EngineState::new(module, opl_tables, sample_rate, mode),
            pass,
        )
    }

    pub(super) fn from_subsong_inner(
        module: Arc<Module>,
        opl_tables: Arc<OplTables>,
        spec: &SubsongSpec,
        sample_rate: f64,
        mode: PlaybackMode,
        pass: Option<&PassTimeline>,
    ) -> Self {
        Self::from_state(
            EngineState::new_for_subsong(
                module,
                opl_tables,
                sample_rate,
                mode,
                spec.start_order,
                SubsongSeed::Full(spec.earlier_played.clone()),
            ),
            pass,
        )
    }

    #[cfg(any(test, feature = "test-api"))]
    #[must_use]
    pub fn from_parts(
        module: Arc<Module>,
        opl_tables: Arc<OplTables>,
        sample_rate: f64,
        mode: PlaybackMode,
        pass: Option<&PassTimeline>,
    ) -> Self {
        Self::from_parts_inner(module, opl_tables, sample_rate, mode, pass)
    }

    #[must_use]
    pub const fn mode(&self) -> PlaybackMode {
        self.state.mode
    }

    /// Clamps `song_frame` to `pass_frames` when entering [`PlaybackMode::Loop`] past pass 1.
    pub fn set_mode(&mut self, mode: PlaybackMode) {
        self.state.set_mode(mode);
    }

    /// Percent in `0.0..=200.0` (`100.0` default).
    #[must_use]
    pub const fn stereo_separation(&self) -> f64 {
        self.state.stereo_separation
    }

    /// Clamps `percent` into `0.0..=200.0`.
    ///
    /// # Errors
    /// Returns [`StereoSeparationError::NotANumber`] on `NaN`, leaving state unchanged.
    pub fn set_stereo_separation(&mut self, percent: f64) -> Result<(), StereoSeparationError> {
        self.state.set_stereo_separation(percent)
    }

    #[must_use]
    pub const fn interpolation(&self) -> InterpolationMode {
        self.state.interpolation
    }

    pub const fn set_interpolation(&mut self, mode: InterpolationMode) {
        self.state.interpolation = mode;
    }

    #[must_use]
    pub const fn mod_filter(&self) -> ModFilter {
        self.state.mod_filter.model()
    }

    /// Applies to MOD songs from the next rendered frame (settling clicklessly); no-op on other formats or same model.
    pub fn set_mod_filter(&mut self, model: ModFilter) {
        self.state.set_mod_filter(model);
    }

    /// Decibels in `-40.0..=20.0` (`0.0` default).
    #[must_use]
    pub const fn gain_db(&self) -> f64 {
        self.state.gain_db
    }

    /// Clamps `db` into `-40.0..=20.0`, taking effect from the next rendered frame.
    ///
    /// # Errors
    /// Returns [`GainError::NotANumber`] on `NaN`, leaving state unchanged.
    pub fn set_gain_db(&mut self, db: f64) -> Result<(), GainError> {
        self.state.set_gain_db(db)
    }

    #[must_use]
    pub const fn ended(&self) -> bool {
        self.state.ended
    }

    /// Current output-frame clock along the active pass.
    #[must_use]
    pub const fn song_frame(&self) -> u64 {
        self.state.song_frame
    }

    /// Completed pass-end loop wraps since start or last seek.
    #[must_use]
    pub const fn loop_count(&self) -> u64 {
        self.state.loop_count
    }

    /// Ignores out-of-range channel indices.
    pub fn set_muted(&mut self, channel: usize, muted: bool) {
        self.state.set_muted(channel, muted);
    }

    /// Clamps `(order, row)`, silences channels (preserving mutes/memories), and resets the MOD filter state.
    pub fn seek(&mut self, order: usize, row: usize) {
        seek(&mut self.state, order, row);
    }

    /// Seeks to the tick boundary at or before `frame` on pass 1 (zero allocations), resetting the MOD filter state.
    pub fn seek_frame(&mut self, frame: f64) {
        seek_frame(&mut self.state, frame);
    }

    /// Writes the current snapshot into `out` with zero allocations.
    pub fn view_into(&self, out: &mut EngineView) {
        self.state.write_view_into(out);
    }

    /// Renders `frames` stereo frames into `left`/`right` at `offset`.
    ///
    /// # Errors
    /// Returns [`RenderError::StereoSliceOutOfBounds`] when `offset + frames` exceeds either slice.
    pub fn render(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        frames: usize,
        offset: usize,
    ) -> Result<(), RenderError> {
        let Some(end) = offset.checked_add(frames) else {
            return Err(RenderError::StereoSliceOutOfBounds {
                offset,
                frames,
                left_len: left.len(),
                right_len: right.len(),
            });
        };
        if end > left.len() || end > right.len() {
            return Err(RenderError::StereoSliceOutOfBounds {
                offset,
                frames,
                left_len: left.len(),
                right_len: right.len(),
            });
        }
        if frames == 0
            || !matches!(
                self.state.safe_rate.partial_cmp(&0.0),
                Some(Ordering::Greater)
            )
        {
            if let Some(sub) = left.get_mut(offset..end) {
                sub.fill(0.0);
            }
            if let Some(sub) = right.get_mut(offset..end) {
                sub.fill(0.0);
            }
            return Ok(());
        }

        let mut done = 0_usize;
        while done < frames {
            if self.state.tick_frames_left == 0 {
                if self.state.ended {
                    let remaining = frames - done;
                    let cur = offset + done;
                    if let Some(sub) = left.get_mut(cur..end) {
                        sub.fill(0.0);
                    }
                    if let Some(sub) = right.get_mut(cur..end) {
                        sub.fill(0.0);
                    }
                    self.state.frames = self.state.frames.saturating_add(usize_to_u64(remaining));
                    return Ok(());
                }
                self.state.tick_frames_left = u32_to_usize(play_tick(&mut self.state));
            }
            let count = (frames - done).min(self.state.tick_frames_left);
            mix(&mut self.state, left, right, offset + done, count);
            self.state.tick_frames_left -= count;
            let count_u64 = usize_to_u64(count);
            self.state.frames = self.state.frames.saturating_add(count_u64);
            if !self.state.ended {
                advance_song_frame(&mut self.state, count_u64);
            }
            done += count;
        }
        Ok(())
    }

    /// Renders `frames` mono frames at `offset`, matching `render(mono, mono, frames, offset)`.
    ///
    /// # Errors
    /// Returns [`RenderError::MonoSliceOutOfBounds`] when `offset + frames` exceeds `mono.len()`.
    pub fn render_mono(
        &mut self,
        mono: &mut [f32],
        frames: usize,
        offset: usize,
    ) -> Result<(), RenderError> {
        let Some(end) = offset.checked_add(frames) else {
            return Err(RenderError::MonoSliceOutOfBounds {
                offset,
                frames,
                len: mono.len(),
            });
        };
        if end > mono.len() {
            return Err(RenderError::MonoSliceOutOfBounds {
                offset,
                frames,
                len: mono.len(),
            });
        }
        if frames == 0
            || !matches!(
                self.state.safe_rate.partial_cmp(&0.0),
                Some(Ordering::Greater)
            )
        {
            if let Some(sub) = mono.get_mut(offset..end) {
                sub.fill(0.0);
            }
            return Ok(());
        }

        let mut done = 0_usize;
        while done < frames {
            if self.state.tick_frames_left == 0 {
                if self.state.ended {
                    let remaining = frames - done;
                    let cur = offset + done;
                    if let Some(sub) = mono.get_mut(cur..end) {
                        sub.fill(0.0);
                    }
                    self.state.frames = self.state.frames.saturating_add(usize_to_u64(remaining));
                    return Ok(());
                }
                self.state.tick_frames_left = u32_to_usize(play_tick(&mut self.state));
            }
            let count = (frames - done).min(self.state.tick_frames_left);
            mix_mono(&mut self.state, mono, offset + done, count);
            self.state.tick_frames_left -= count;
            let count_u64 = usize_to_u64(count);
            self.state.frames = self.state.frames.saturating_add(count_u64);
            if !self.state.ended {
                advance_song_frame(&mut self.state, count_u64);
            }
            done += count;
        }
        Ok(())
    }

    #[cfg(any(test, feature = "test-api"))]
    pub fn advance_tick(&mut self) -> u32 {
        let frames = play_tick(&mut self.state);
        if !self.state.ended {
            advance_song_frame(&mut self.state, u64::from(frames));
        }
        frames
    }

    #[cfg(any(test, feature = "test-api"))]
    pub fn set_mix_observer(&mut self, observer: Option<MixObserver>) {
        self.state.mix_observer = observer;
    }

    #[cfg(any(test, feature = "test-api"))]
    pub fn set_finish_observer(&mut self, observer: Option<FinishObserver>) {
        self.state.finish_observer = observer;
    }

    #[cfg(any(test, feature = "test-api"))]
    #[must_use]
    pub const fn skip_way_counts(&self) -> SkipWayCounts {
        self.state.skip_way_counts
    }

    #[cfg(any(test, feature = "test-api"))]
    #[must_use]
    pub const fn snapshot_restore_counts(&self) -> SnapshotRestoreCounts {
        self.state.snapshot_restore_counts
    }

    #[cfg(any(test, feature = "test-api"))]
    #[must_use]
    pub const fn state(&self) -> &EngineState {
        &self.state
    }

    #[cfg(any(test, feature = "test-api"))]
    pub const fn state_mut(&mut self) -> &mut EngineState {
        &mut self.state
    }
}
