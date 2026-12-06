use std::cell::RefCell;
use std::fmt;
use std::sync::Arc;

use lighttracker_encoders::StreamEncoder;
use lighttracker_engine::{
    Engine, EngineView, InterpolationMode, Module, PassTimeline, PlaybackMode, Song,
};

use crate::shipped_encode::{VIEW_CHANNEL_STRIDE_F64S, VIEW_HEADER_F64S};

const INITIAL_WORKLET_QUANTUM_FRAMES: usize = 128;
pub(crate) const INVALID_U32: u32 = u32::MAX;
pub(crate) const MODE_PASS: u32 = 0;
const MODE_LOOP: u32 = 1;
const MAX_CACHED_PASSES: usize = 8;

#[derive(Debug)]
pub(crate) struct SongSlot {
    pub(crate) id: u32,
    pub(crate) song: Song,
    pub(crate) song_count: Option<u32>,
    pub(crate) passes: Vec<(usize, PassTimeline)>,
}

#[derive(Debug)]
pub(crate) struct EngineSlot {
    pub(crate) id: u32,
    pub(crate) module: Arc<Module>,
    pub(crate) engine: Engine,
    pub(crate) view: EngineView,
    pub(crate) out_left: Vec<f32>,
    pub(crate) out_right: Vec<f32>,
    pub(crate) view_buf: Vec<f64>,
    #[cfg(feature = "test-trap")]
    pub(crate) trap_probe: crate::test_trap::TrapProbe,
}

pub(crate) struct EncoderSlot {
    pub(crate) id: u32,
    pub(crate) encoder: Box<dyn StreamEncoder>,
    pub(crate) in_left: Vec<f32>,
    pub(crate) in_right: Vec<f32>,
    pub(crate) head_buf: Vec<u8>,
    pub(crate) out_buf: Vec<u8>,
}

impl fmt::Debug for EncoderSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncoderSlot")
            .field("id", &self.id)
            .field("in_frames", &self.in_left.len())
            .field("head_bytes", &self.head_buf.len())
            .field("out_bytes", &self.out_buf.len())
            .finish()
    }
}

#[derive(Debug)]
pub(crate) struct ShippedState {
    next_id: u32,
    pub(crate) input_buf: Vec<u8>,
    pub(crate) out_buf: Vec<u8>,
    pub(crate) songs: Vec<SongSlot>,
    pub(crate) engines: Vec<EngineSlot>,
    pub(crate) encoders: Vec<EncoderSlot>,
}

impl ShippedState {
    const fn new() -> Self {
        Self {
            next_id: 1,
            input_buf: Vec::new(),
            out_buf: Vec::new(),
            songs: Vec::new(),
            engines: Vec::new(),
            encoders: Vec::new(),
        }
    }

    pub(crate) fn alloc_id(&mut self) -> Option<u32> {
        let id = self.next_id;
        self.next_id = id.checked_add(1)?;
        Some(id)
    }

    pub(crate) fn song_mut(&mut self, handle: u32) -> Option<&mut SongSlot> {
        self.songs.iter_mut().find(|slot| slot.id == handle)
    }

    pub(crate) fn song(&self, handle: u32) -> Option<&SongSlot> {
        self.songs.iter().find(|slot| slot.id == handle)
    }

    pub(crate) fn engine_mut(&mut self, handle: u32) -> Option<&mut EngineSlot> {
        self.engines.iter_mut().find(|slot| slot.id == handle)
    }

    pub(crate) fn engine(&self, handle: u32) -> Option<&EngineSlot> {
        self.engines.iter().find(|slot| slot.id == handle)
    }

    pub(crate) fn encoder_mut(&mut self, handle: u32) -> Option<&mut EncoderSlot> {
        self.encoders.iter_mut().find(|slot| slot.id == handle)
    }

    pub(crate) fn encoder(&self, handle: u32) -> Option<&EncoderSlot> {
        self.encoders.iter().find(|slot| slot.id == handle)
    }

    pub(crate) fn release_scratch_if_idle(&mut self) {
        if self.songs.is_empty() && self.engines.is_empty() && self.encoders.is_empty() {
            self.input_buf = Vec::new();
            self.out_buf = Vec::new();
        }
    }
}

thread_local! {
    pub(crate) static STATE: RefCell<ShippedState> = const { RefCell::new(ShippedState::new()) };
}

pub(crate) fn ptr_to_u32<T>(ptr: *const T) -> u32 {
    u32::try_from(ptr.addr()).unwrap_or(0)
}

pub(crate) const fn decode_mode(mode: u32) -> Option<PlaybackMode> {
    match mode {
        MODE_PASS => Some(PlaybackMode::Pass),
        MODE_LOOP => Some(PlaybackMode::Loop),
        _ => None,
    }
}

pub(crate) const fn encode_mode(mode: PlaybackMode) -> u32 {
    match mode {
        PlaybackMode::Pass => MODE_PASS,
        PlaybackMode::Loop => MODE_LOOP,
    }
}

pub(crate) fn decode_interpolation(mode: u32) -> Option<InterpolationMode> {
    u8::try_from(mode).ok().and_then(InterpolationMode::from_u8)
}

pub(crate) fn encode_interpolation(mode: InterpolationMode) -> u32 {
    u32::from(mode.as_u8())
}

// Song 0 calls `Song::measure_pass` directly to avoid sub-song discovery.
pub(crate) fn resolve_pass_for_song<'a>(
    song: &Song,
    passes: &'a mut Vec<(usize, PassTimeline)>,
    song_index: usize,
    sample_rate: f64,
) -> Option<&'a PassTimeline> {
    let requested_bits = sample_rate.to_bits();
    if let Some(pos) = passes.iter().position(|(idx, existing)| {
        *idx == song_index && existing.sample_rate().to_bits() == requested_bits
    }) {
        return passes.get(pos).map(|(_, pass)| pass);
    }
    let measured = if song_index == 0 {
        song.measure_pass(sample_rate)
    } else {
        song.measure_subsong_pass(song_index, sample_rate).ok()?
    };
    let canonical_bits = measured.sample_rate().to_bits();
    if let Some(pos) = passes.iter().position(|(idx, existing)| {
        *idx == song_index && existing.sample_rate().to_bits() == canonical_bits
    }) {
        return passes.get(pos).map(|(_, pass)| pass);
    }
    if passes.len() >= MAX_CACHED_PASSES {
        let _ = passes.remove(0);
    }
    passes.push((song_index, measured));
    passes.last().map(|(_, pass)| pass)
}

pub(crate) fn create_engine_slot(song: u32, song_index: u32, sample_rate: f64, mode: u32) -> u32 {
    let Some(playback_mode) = decode_mode(mode) else {
        return 0;
    };
    let Ok(song_idx) = usize::try_from(song_index) else {
        return 0;
    };
    STATE.with_borrow_mut(|state| {
        let Some(slot) = state.song_mut(song) else {
            return 0;
        };
        let Some(pass) = resolve_pass_for_song(&slot.song, &mut slot.passes, song_idx, sample_rate)
        else {
            return 0;
        };
        let engine = if song_idx == 0 {
            slot.song
                .engine(pass.sample_rate(), playback_mode, Some(pass))
        } else {
            let Ok(sub_eng) = slot.song.engine_for_subsong(
                song_idx,
                pass.sample_rate(),
                playback_mode,
                Some(pass),
            ) else {
                return 0;
            };
            sub_eng
        };
        let module = Arc::clone(slot.song.module());
        let channels = module.channels();
        let ch_count = usize::from(channels.get());
        let Some(id) = state.alloc_id() else {
            return 0;
        };
        state.engines.push(EngineSlot {
            id,
            #[cfg(feature = "test-trap")]
            trap_probe: crate::test_trap::TrapProbe::for_title(module.title()),
            module,
            engine,
            view: EngineView::empty(channels),
            out_left: vec![0.0_f32; INITIAL_WORKLET_QUANTUM_FRAMES],
            out_right: vec![0.0_f32; INITIAL_WORKLET_QUANTUM_FRAMES],
            view_buf: vec![0.0_f64; VIEW_HEADER_F64S + ch_count * VIEW_CHANNEL_STRIDE_F64S],
        });
        id
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_mod() -> Vec<u8> {
        let mut bytes = vec![0_u8; 1_084 + 64 * 4 * 4 + 128];
        if let Some(slot) = bytes.get_mut(950) {
            *slot = 1;
        }
        if let Some(tag) = bytes.get_mut(1_080..1_084) {
            tag.copy_from_slice(b"M.K.");
        }
        if let Some(len) = bytes.get_mut(42..44) {
            len.copy_from_slice(&64_u16.to_be_bytes());
        }
        if let Some(vol) = bytes.get_mut(45) {
            *vol = 64;
        }
        if let Some(fx) = bytes.get_mut(1_086) {
            *fx = 0x0D;
        }
        bytes
    }

    #[test]
    fn pass_cache_evicts_oldest_entries_at_cap() -> Result<(), String> {
        let bytes = minimal_mod();
        let song = Song::open(&bytes).map_err(|err| format!("Song::open: {err:?}"))?;
        let mut passes = Vec::new();
        for i in 0_u32..16 {
            let rate = f64::from(44_100 + i * 1_000);
            let resolved = resolve_pass_for_song(&song, &mut passes, 0, rate);
            assert!(resolved.is_some());
            assert!(
                passes.len() <= MAX_CACHED_PASSES,
                "pass cache exceeded cap: {}",
                passes.len()
            );
        }
        let retained: Vec<(usize, u64)> = passes
            .iter()
            .map(|(song_index, pass)| (*song_index, pass.sample_rate().to_bits()))
            .collect();
        let start = u32::try_from(16_usize.saturating_sub(MAX_CACHED_PASSES))
            .map_err(|err| format!("MAX_CACHED_PASSES overflow: {err}"))?;
        let expected: Vec<(usize, u64)> = (start..16)
            .map(|i| (0_usize, f64::from(44_100 + i * 1_000).to_bits()))
            .collect();
        assert_eq!(retained, expected);
        Ok(())
    }
}
