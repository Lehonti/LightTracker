use alloc::boxed::Box;
use alloc::sync::Arc;

use crate::model::{CellWords, Module, ModuleError, ParseWarning, Parsed, PlayAs};
#[cfg(any(test, feature = "test-api"))]
use crate::model::{ModuleFormat, SongTimeline};
use crate::notation::cell_words;
#[cfg(any(test, feature = "test-api"))]
use crate::parse::parse_format_module;
use crate::parse::parse_module_with;
use crate::playback::engine::Engine;
use crate::playback::opl_tables::OplTables;
use crate::playback::pass_timeline::PassTimeline;
#[cfg(any(test, feature = "test-api"))]
use crate::playback::seek::{SnapshotInterval, measure_pass_with_interval};
use crate::playback::seek::{measure_pass, measure_pass_for};
use crate::playback::subsongs::{SubsongError, discover_subsongs};
use crate::playback::types::PlaybackMode;

#[derive(Debug, Clone)]
pub struct Song {
    module: Arc<Module>,
    warnings: Box<[ParseWarning]>,
    opl_tables: Arc<OplTables>,
}

impl Song {
    /// Parses `bytes` under [`PlayAs::Tracker`].
    ///
    /// # Errors
    /// Returns [`ModuleError::TooLarge`], [`ModuleError::UnknownFormat`], or [`ModuleError::Refused`].
    pub fn open(bytes: &[u8]) -> Result<Self, ModuleError> {
        Self::open_with(bytes, PlayAs::Tracker)
    }

    /// Parses `bytes` under `play_as`.
    ///
    /// # Errors
    /// Returns [`ModuleError::TooLarge`], [`ModuleError::UnknownFormat`], or [`ModuleError::Refused`].
    pub fn open_with(bytes: &[u8], play_as: PlayAs) -> Result<Self, ModuleError> {
        let parsed = parse_module_with(bytes, play_as)?;
        Ok(Self::from_parsed(parsed))
    }

    #[must_use]
    pub fn from_parsed(parsed: Parsed) -> Self {
        let (module, warnings) = parsed.into_parts();
        Self {
            module: Arc::new(module),
            warnings,
            opl_tables: Arc::new(OplTables::new()),
        }
    }

    #[cfg(any(test, feature = "test-api"))]
    #[must_use]
    pub fn from_module(module: Arc<Module>) -> Self {
        Self {
            module,
            warnings: Box::new([]),
            opl_tables: Arc::new(OplTables::new()),
        }
    }

    /// # Errors
    /// Returns [`ModuleError`] if oversized, mismatched signature, or refused.
    #[cfg(any(test, feature = "test-api"))]
    pub fn open_format(format: ModuleFormat, bytes: &[u8]) -> Result<Self, ModuleError> {
        let parsed = parse_format_module(format, bytes)?;
        Ok(Self::from_parsed(parsed))
    }

    #[must_use]
    pub const fn module(&self) -> &Arc<Module> {
        &self.module
    }

    #[must_use]
    pub fn warnings(&self) -> &[ParseWarning] {
        &self.warnings
    }

    #[must_use]
    pub fn words(&self) -> CellWords {
        cell_words(&self.module)
    }

    /// Measures pass 1 at `sample_rate` Hz with 2.0 s seek snapshots.
    #[must_use]
    pub fn measure_pass(&self, sample_rate: f64) -> PassTimeline {
        measure_pass(
            Arc::clone(&self.module),
            Arc::clone(&self.opl_tables),
            sample_rate,
        )
    }

    #[cfg(any(test, feature = "test-api"))]
    #[must_use]
    pub fn measure_pass_with_interval(
        &self,
        sample_rate: f64,
        interval: SnapshotInterval,
    ) -> PassTimeline {
        measure_pass_with_interval(
            Arc::clone(&self.module),
            Arc::clone(&self.opl_tables),
            sample_rate,
            interval,
        )
    }

    #[must_use]
    pub fn engine(
        &self,
        sample_rate: f64,
        mode: PlaybackMode,
        pass: Option<&PassTimeline>,
    ) -> Engine {
        Engine::from_parts_inner(
            Arc::clone(&self.module),
            Arc::clone(&self.opl_tables),
            sample_rate,
            mode,
            pass,
        )
    }

    /// Playable sub-song count (`>= 1`); computed on demand, not during [`Song::open`].
    #[must_use]
    pub fn song_count(&self) -> usize {
        discover_subsongs(&self.module, &self.opl_tables).count()
    }

    /// Unified starting order index (`0..module.total_orders()`) of `song_index`.
    ///
    /// # Errors
    /// Returns [`SubsongError::OutOfRange`] when `song_index >= self.song_count()`.
    pub fn subsong_start_order(&self, song_index: usize) -> Result<usize, SubsongError> {
        if song_index == 0 {
            return Ok(0);
        }
        let plan = discover_subsongs(&self.module, &self.opl_tables);
        Ok(plan.get(song_index)?.start_order)
    }

    /// Measures pass 1 of `song_index` (`0` skips sub-song discovery).
    ///
    /// # Errors
    /// Returns [`SubsongError::OutOfRange`] when `song_index >= self.song_count()`.
    pub fn measure_subsong_pass(
        &self,
        song_index: usize,
        sample_rate: f64,
    ) -> Result<PassTimeline, SubsongError> {
        if song_index == 0 {
            return Ok(self.measure_pass(sample_rate));
        }
        let plan = discover_subsongs(&self.module, &self.opl_tables);
        let spec = plan.get(song_index)?;
        Ok(measure_pass_for(
            Arc::clone(&self.module),
            Arc::clone(&self.opl_tables),
            sample_rate,
            spec.start_order,
            spec.earlier_played.clone(),
        ))
    }

    /// Builds an [`Engine`] for `song_index` (`0` skips sub-song discovery).
    ///
    /// # Errors
    /// Returns [`SubsongError::OutOfRange`] when `song_index >= self.song_count()`.
    pub fn engine_for_subsong(
        &self,
        song_index: usize,
        sample_rate: f64,
        mode: PlaybackMode,
        pass: Option<&PassTimeline>,
    ) -> Result<Engine, SubsongError> {
        if song_index == 0 {
            return Ok(self.engine(sample_rate, mode, pass));
        }
        let plan = discover_subsongs(&self.module, &self.opl_tables);
        let spec = plan.get(song_index)?;
        Ok(Engine::from_subsong_inner(
            Arc::clone(&self.module),
            Arc::clone(&self.opl_tables),
            spec,
            sample_rate,
            mode,
            pass,
        ))
    }
}

#[cfg(any(test, feature = "test-api"))]
#[must_use]
pub fn measure_song(module: Arc<Module>, sample_rate: f64) -> (SongTimeline, PassTimeline) {
    let song = Song::from_module(module);
    let pass = song.measure_pass(sample_rate);
    let timeline = pass.to_song_timeline();
    (timeline, pass)
}

#[cfg(test)]
mod tests {
    use super::Song;
    use crate::playback::subsongs::subsong_discoveries_count;
    use crate::playback::types::PlaybackMode;
    use alloc::vec;

    #[test]
    fn song_open_and_first_song_paths_never_run_subsong_discovery() {
        let mut mod_bytes = vec![0_u8; 1084 + 1024];
        if let Some(title) = mod_bytes.get_mut(..4) {
            title.copy_from_slice(b"lazy");
        }
        if let Some(slot) = mod_bytes.get_mut(950) {
            *slot = 1;
        }
        if let Some(slot) = mod_bytes.get_mut(951) {
            *slot = 127;
        }
        if let Some(sig) = mod_bytes.get_mut(1080..1084) {
            sig.copy_from_slice(b"M.K.");
        }

        let before = subsong_discoveries_count();
        let song = Song::open(&mod_bytes).unwrap_or_else(|_| unreachable!());
        let pass = song.measure_pass(48_000.0);
        let _eng = song.engine(48_000.0, PlaybackMode::Pass, Some(&pass));
        let _pass0 = song.measure_subsong_pass(0, 48_000.0);
        let _eng0 = song.engine_for_subsong(0, 48_000.0, PlaybackMode::Pass, Some(&pass));
        let _start0 = song.subsong_start_order(0);
        assert_eq!(subsong_discoveries_count(), before);
        assert_eq!(song.song_count(), 1);
        assert!(subsong_discoveries_count() > before);
    }
}
