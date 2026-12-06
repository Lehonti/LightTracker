use core::mem::MaybeUninit;

use lighttracker_engine::{
    Engine, EngineView, GAIN_DB_NEUTRAL, INTERPOLATION_DEFAULT, InterpolationMode, Module,
    PassTimeline, PlaybackMode, Song, clamp_gain_db, clamp_stereo_separation, rows_of,
};
use lighttracker_wav::{EXPORT_BLOCK_FRAMES, Xorshift32, quantize};

#[cfg(feature = "test-fault")]
use crate::codes::TEST_FAULT_SENTINEL;
#[cfg(feature = "test-overflow")]
use crate::codes::TEST_OVERFLOW_ARM_SENTINEL;
use crate::codes::{
    LT_ERR_INVALID_ARG, LT_ERR_INVALID_RATE, LT_ERR_NOT_STARTED, LT_ERR_OUT_OF_RANGE, LT_OK,
    interp_from_c, mod_filter_from_c, mode_from_c, u32_to_usize, u64_to_f64, usize_to_u32,
};

/// Opaque decoder handle allocated by `lt_open` and freed by `lt_close`.
#[expect(
    non_camel_case_types,
    reason = "C99 opaque handle type name specified by the C header"
)]
#[derive(Debug)]
pub struct lt_module {
    song: Song,
    song_count: Option<u32>,
    cached_pass: Option<((u32, u32), PassTimeline)>,
    state: HandleState,
}

#[derive(Debug)]
enum HandleState {
    Opened,
    Started(Box<StartedState>),
    Faulted,
}

#[derive(Debug)]
struct StartedState {
    engine: Engine,
    view: EngineView,
    quantizer: Xorshift32,
    scratch_left: Box<[f32]>,
    scratch_right: Box<[f32]>,
    #[cfg(feature = "test-overflow")]
    arm_overflow_write: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PositionSnapshot {
    pub(crate) frame: u64,
    pub(crate) ended: u32,
    pub(crate) order: u32,
    pub(crate) pattern: u32,
    pub(crate) row: u32,
    pub(crate) speed: u32,
    pub(crate) tempo: f64,
    pub(crate) loops: u64,
}

// Compile-time Send check so handles can move across threads between calls.
const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<lt_module>();
};

#[cfg(feature = "test-fault")]
#[expect(
    clippy::panic,
    reason = "intentional test-only unwind under feature test-fault to verify C boundary catching"
)]
pub(crate) fn trigger_test_fault() -> ! {
    panic!("injected boundary fault");
}

impl lt_module {
    pub(crate) const fn new(song: Song) -> Self {
        Self {
            song,
            song_count: None,
            cached_pass: None,
            state: HandleState::Opened,
        }
    }

    pub(crate) const fn is_faulted(&self) -> bool {
        matches!(self.state, HandleState::Faulted)
    }

    pub(crate) fn mark_faulted(&mut self) {
        self.state = HandleState::Faulted;
    }

    pub(crate) fn module(&self) -> &Module {
        self.song.module()
    }

    pub(crate) fn warnings_len(&self) -> usize {
        self.song.warnings().len()
    }

    pub(crate) fn song_count(&mut self) -> Result<u32, i32> {
        if let Some(count) = self.song_count {
            return Ok(count);
        }
        let count = usize_to_u32(self.song.song_count())?;
        self.song_count = Some(count);
        Ok(count)
    }

    pub(crate) fn measure_song_pass_frames(
        &mut self,
        song_index: u32,
        sample_rate: u32,
    ) -> Result<u64, i32> {
        if sample_rate == 0 {
            return Err(LT_ERR_INVALID_RATE);
        }
        let idx = u32_to_usize(song_index)?;
        let cache_key = (song_index, sample_rate);
        if let Some((cached_key, ref pass)) = self.cached_pass
            && cached_key == cache_key
        {
            return Ok(pass.frames());
        }
        let pass = self
            .song
            .measure_subsong_pass(idx, f64::from(sample_rate))
            .map_err(|_| LT_ERR_OUT_OF_RANGE)?;
        let frames = pass.frames();
        self.cached_pass = Some((cache_key, pass));
        Ok(frames)
    }

    pub(crate) fn start(&mut self, sample_rate: u32, mode_c: u32, stereo_separation: f64) -> i32 {
        let interp = Ok(INTERPOLATION_DEFAULT);
        self.start_song(
            0,
            sample_rate,
            mode_c,
            stereo_separation,
            interp,
            GAIN_DB_NEUTRAL,
        )
    }

    // Validates all arguments (rate, mode, separation, interp, gain, song_index) before mutating state.
    pub(crate) fn start_song(
        &mut self,
        song_index: u32,
        sample_rate: u32,
        mode_c: u32,
        stereo_separation: f64,
        interp: Result<InterpolationMode, i32>,
        gain_db: f64,
    ) -> i32 {
        if sample_rate == 0 {
            return LT_ERR_INVALID_RATE;
        }
        let Ok(mode) = mode_from_c(mode_c) else {
            return LT_ERR_INVALID_ARG;
        };
        let Ok(clamped_sep) = clamp_stereo_separation(stereo_separation) else {
            return LT_ERR_INVALID_ARG;
        };
        let Ok(interp) = interp else {
            return LT_ERR_INVALID_ARG;
        };
        let Ok(clamped_gain) = clamp_gain_db(gain_db) else {
            return LT_ERR_INVALID_ARG;
        };
        let Ok(idx) = u32_to_usize(song_index) else {
            return LT_ERR_OUT_OF_RANGE;
        };
        let cache_key = (song_index, sample_rate);
        let measured_now = match self.cached_pass {
            Some((cached_key, _)) if cached_key == cache_key => None,
            _ => match self.song.measure_subsong_pass(idx, f64::from(sample_rate)) {
                Ok(pass) => Some(pass),
                Err(_) => return LT_ERR_OUT_OF_RANGE,
            },
        };
        let pass_ref = measured_now
            .as_ref()
            .or_else(|| self.cached_pass.as_ref().map(|(_, pass)| pass));
        let Ok(mut engine) =
            self.song
                .engine_for_subsong(idx, f64::from(sample_rate), mode, pass_ref)
        else {
            return LT_ERR_OUT_OF_RANGE;
        };
        if engine.set_stereo_separation(clamped_sep).is_err() {
            return LT_ERR_INVALID_ARG;
        }
        engine.set_interpolation(interp);
        if engine.set_gain_db(clamped_gain).is_err() {
            return LT_ERR_INVALID_ARG;
        }
        if let Some(pass) = measured_now {
            self.cached_pass = Some((cache_key, pass));
        }
        let started = StartedState {
            engine,
            view: EngineView::empty(self.song.module().channels()),
            quantizer: Xorshift32::default_seed(),
            scratch_left: vec![0.0_f32; EXPORT_BLOCK_FRAMES].into_boxed_slice(),
            scratch_right: vec![0.0_f32; EXPORT_BLOCK_FRAMES].into_boxed_slice(),
            #[cfg(feature = "test-overflow")]
            arm_overflow_write: false,
        };
        self.state = HandleState::Started(Box::new(started));
        LT_OK
    }

    pub(crate) fn set_mode(&mut self, mode_c: u32) -> i32 {
        let HandleState::Started(ref mut started) = self.state else {
            return LT_ERR_NOT_STARTED;
        };
        #[cfg(feature = "test-fault")]
        if mode_c == TEST_FAULT_SENTINEL {
            trigger_test_fault();
        }
        #[cfg(feature = "test-overflow")]
        if mode_c == TEST_OVERFLOW_ARM_SENTINEL {
            started.arm_overflow_write = true;
            return LT_OK;
        }
        let Ok(mode) = mode_from_c(mode_c) else {
            return LT_ERR_INVALID_ARG;
        };
        started.engine.set_mode(mode);
        LT_OK
    }

    #[cfg(feature = "test-overflow")]
    pub(crate) fn take_overflow_armed(&mut self) -> bool {
        let HandleState::Started(ref mut started) = self.state else {
            return false;
        };
        core::mem::replace(&mut started.arm_overflow_write, false)
    }

    pub(crate) fn set_muted(&mut self, channel: u32, muted: u32) -> i32 {
        let HandleState::Started(ref mut started) = self.state else {
            return LT_ERR_NOT_STARTED;
        };
        let channel_count = u32::from(self.song.module().channels().get());
        if channel >= channel_count {
            return LT_ERR_OUT_OF_RANGE;
        }
        let Ok(ch_idx) = u32_to_usize(channel) else {
            return LT_ERR_OUT_OF_RANGE;
        };
        started.engine.set_muted(ch_idx, muted != 0);
        LT_OK
    }

    pub(crate) fn set_stereo_separation(&mut self, percent: f64) -> i32 {
        let HandleState::Started(ref mut started) = self.state else {
            return LT_ERR_NOT_STARTED;
        };
        if started.engine.set_stereo_separation(percent).is_err() {
            return LT_ERR_INVALID_ARG;
        }
        LT_OK
    }

    pub(crate) fn set_interpolation(&mut self, mode_c: u32) -> i32 {
        let HandleState::Started(ref mut started) = self.state else {
            return LT_ERR_NOT_STARTED;
        };
        let Ok(interp) = interp_from_c(mode_c) else {
            return LT_ERR_INVALID_ARG;
        };
        started.engine.set_interpolation(interp);
        LT_OK
    }

    pub(crate) fn set_mod_filter(&mut self, model_c: u32) -> i32 {
        let HandleState::Started(ref mut started) = self.state else {
            return LT_ERR_NOT_STARTED;
        };
        let Ok(model) = mod_filter_from_c(model_c) else {
            return LT_ERR_INVALID_ARG;
        };
        started.engine.set_mod_filter(model);
        LT_OK
    }

    pub(crate) fn set_gain_db(&mut self, db: f64) -> i32 {
        let HandleState::Started(ref mut started) = self.state else {
            return LT_ERR_NOT_STARTED;
        };
        if started.engine.set_gain_db(db).is_err() {
            return LT_ERR_INVALID_ARG;
        }
        LT_OK
    }

    pub(crate) fn read_f32(
        &mut self,
        dst: &mut [MaybeUninit<f32>],
        frames: usize,
    ) -> Result<usize, i32> {
        self.read_frames(dst, frames, |sample, _| Ok(sample))
    }

    pub(crate) fn read_i16(
        &mut self,
        dst: &mut [MaybeUninit<i16>],
        frames: usize,
    ) -> Result<usize, i32> {
        self.read_frames(dst, frames, |sample, quantizer| {
            quantize(sample, quantizer).map_err(|_| LT_ERR_INVALID_ARG)
        })
    }

    // Zero-alloc chunked stereo render (left before right); stops at pass end in LT_MODE_ONCE.
    fn read_frames<T>(
        &mut self,
        dst: &mut [MaybeUninit<T>],
        frames: usize,
        mut sample: impl FnMut(f32, &mut Xorshift32) -> Result<T, i32>,
    ) -> Result<usize, i32> {
        let HandleState::Started(ref mut started) = self.state else {
            return Err(LT_ERR_NOT_STARTED);
        };
        let StartedState {
            engine,
            quantizer,
            scratch_left,
            scratch_right,
            ..
        } = &mut **started;
        if frames == 0 {
            return Ok(0);
        }
        let is_once = engine.mode() == PlaybackMode::Pass;
        if is_once && engine.ended() {
            return Ok(0);
        }
        let mut written = 0_usize;
        while written < frames {
            let chunk = (frames - written).min(EXPORT_BLOCK_FRAMES);
            let before_sf = engine.song_frame();
            if engine
                .render(scratch_left, scratch_right, chunk, 0)
                .is_err()
            {
                return Err(LT_ERR_OUT_OF_RANGE);
            }
            let ended_now = is_once && engine.ended();
            let produced = if ended_now {
                let delta = engine.song_frame().saturating_sub(before_sf);
                usize::try_from(delta).unwrap_or(chunk).min(chunk)
            } else {
                chunk
            };
            let (Some(src_l), Some(src_r)) =
                (scratch_left.get(..produced), scratch_right.get(..produced))
            else {
                return Err(LT_ERR_OUT_OF_RANGE);
            };
            let dst_start = written.saturating_mul(2);
            let dst_end = dst_start.saturating_add(produced.saturating_mul(2));
            let Some(dst_chunk) = dst.get_mut(dst_start..dst_end) else {
                return Err(LT_ERR_OUT_OF_RANGE);
            };
            for ((&sl, &sr), pair) in src_l.iter().zip(src_r).zip(dst_chunk.chunks_exact_mut(2)) {
                let (l, r) = (sample(sl, quantizer)?, sample(sr, quantizer)?);
                if let [out_l, out_r] = pair {
                    out_l.write(l);
                    out_r.write(r);
                }
            }
            written = written.saturating_add(produced);
            if ended_now {
                break;
            }
        }
        Ok(written)
    }

    pub(crate) fn seek_frame(&mut self, frame: u64) -> i32 {
        let HandleState::Started(ref mut started) = self.state else {
            return LT_ERR_NOT_STARTED;
        };
        started.engine.seek_frame(u64_to_f64(frame));
        LT_OK
    }

    pub(crate) fn seek_order_row(&mut self, order: u32, row: u32) -> i32 {
        let HandleState::Started(ref mut started) = self.state else {
            return LT_ERR_NOT_STARTED;
        };
        let module = self.song.module();
        let Ok(ord_idx) = u32_to_usize(order) else {
            return LT_ERR_OUT_OF_RANGE;
        };
        if ord_idx >= module.total_orders() {
            return LT_ERR_OUT_OF_RANGE;
        }
        let order_rows = u32::from(rows_of(module, ord_idx));
        if row >= order_rows {
            return LT_ERR_OUT_OF_RANGE;
        }
        let Ok(row_idx) = u32_to_usize(row) else {
            return LT_ERR_OUT_OF_RANGE;
        };
        started.engine.seek(ord_idx, row_idx);
        LT_OK
    }

    pub(crate) fn position(&mut self) -> Result<PositionSnapshot, i32> {
        let HandleState::Started(ref mut started) = self.state else {
            return Err(LT_ERR_NOT_STARTED);
        };
        started.engine.view_into(&mut started.view);
        let view = &started.view;
        Ok(PositionSnapshot {
            frame: started.engine.song_frame(),
            ended: u32::from(view.ended),
            order: usize_to_u32(view.order)?,
            pattern: u32::from(view.pattern),
            row: usize_to_u32(view.row)?,
            speed: view.speed,
            tempo: view.tempo,
            loops: view.loop_count,
        })
    }
}
