use core::num::NonZeroU8;

use crate::model::SampleLoop;
use crate::model::{FADE_FULL, Instrument, Module, Sample};
use crate::playback::opl::{OplVoice, create_opl_voice};
use crate::playback::types::ChannelView;
use crate::tables::{Effect, RetrigVolume};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i8)]
pub enum Direction {
    Forward = 1,
    Backward = -1,
}

impl Direction {
    #[must_use]
    pub(super) const fn as_f64(self) -> f64 {
        match self {
            Self::Forward => 1.0,
            Self::Backward => -1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    pub instrument_number: Option<NonZeroU8>,
    pub sample_instrument: Option<NonZeroU8>,
    pub sample_index: Option<u8>,
    pub note: Option<NonZeroU8>,
    pub active: bool,
    pub position: f64,
    pub direction: Direction,
    pub step: f64,
    pub period: f64,
    pub target_period: f64,
    pub volume: f64,
    pub pan: f64,
    pub key_on: bool,
    pub fade: u16,
    pub volume_envelope_tick: u32,
    pub panning_envelope_tick: u32,
    pub auto_vibrato_position: u8,
    pub auto_vibrato_ticks: u32,
    pub vibrato_position: u8,
    pub tremolo_position: u8,
    pub vibrato_control: u8,
    pub tremolo_control: u8,
    pub vibrato_speed: u8,
    pub vibrato_depth: u8,
    pub tremolo_speed: u8,
    pub tremolo_depth: u8,
    pub porta_up_memory: u8,
    pub porta_down_memory: u8,
    pub tone_porta_memory: u8,
    pub vol_slide_memory: u16,
    pub fine_up_memory: u8,
    pub fine_down_memory: u8,
    pub fine_vol_up_memory: u8,
    pub fine_vol_down_memory: u8,
    pub extra_fine_up_memory: u8,
    pub extra_fine_down_memory: u8,
    pub sample_offset_memory: u16,
    pub high_sample_offset: u32,
    pub loop_exited: bool,
    pub pan_slide_memory: u8,
    pub retrig_memory: u8,
    pub retrig_vol_memory: RetrigVolume,
    pub retrig_counter: u32,
    pub tremor_memory: u8,
    pub tremor_position: u32,
    pub tremor_muted: bool,
    pub global_slide_memory: u8,
    pub porta_memory: u8,
    pub arpeggio_memory: u8,
    pub retrig_parameter: u8,
    pub retrig_ticks: u32,
    pub extended_memory: u8,
    pub tempo_memory: u8,
    pub rate_override: Option<u16>,
    pub loop_row: u16,
    pub loop_count: u8,
    pub finetune_override: Option<i16>,
    pub glissando: bool,
    pub sliding: bool,
    pub note_finetune: Option<i16>,
    pub stacked_offset: u64,
    pub delay_tick: Option<u8>,
    pub delay_note: u8,
    pub delay_instrument: u8,
    pub delay_volume: u8,
    pub gain_left: f64,
    pub gain_right: f64,
    pub gain_step_left: f64,
    pub gain_step_right: f64,
    pub gain_target_left: f64,
    pub gain_target_right: f64,
    pub ramp_frames: i32,
    pub quick_ramp: bool,
    pub level: f64,
    pub triggered_at: Option<u64>,
    pub muted: bool,
    pub lasting: Option<Effect>,
    pub lasting_parameter: u8,
    pub frequency_adjust: f64,
    /// Farandole `3x` note-port step in Hz/tick (`0` when inactive).
    pub far_port_step: f64,
    pub retrig_count: u32,
    pub opl_freq_hz: f64,
    pub opl_volume: f64,
    pub opl: OplVoice,
    pub filter: VoiceFilter,
    /// IT sustain loop active while note is held.
    pub held_loop: Option<SampleLoop>,
    /// IT surround: stereo render inverts right-channel gain.
    pub surround: bool,
    /// ProTracker deferred sample swap taking effect at the end of the current pass/loop.
    pub next_sample: Option<NonZeroU8>,
    /// ProTracker invert loop (`EFx`) state; `invert_offset` counts from loop start.
    pub invert_speed: u8,
    pub invert_count: u8,
    pub invert_offset: u32,
}

/// IT resonant low-pass filter (`a0`, `b0`, `b1` and per-side 2-sample output history).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceFilter {
    pub on: bool,
    pub a0: f64,
    pub b0: f64,
    pub b1: f64,
    pub left: [f64; 2],
    pub right: [f64; 2],
}

impl VoiceFilter {
    pub(super) const OFF: Self = Self {
        on: false,
        a0: 1.0,
        b0: 0.0,
        b1: 0.0,
        left: [0.0; 2],
        right: [0.0; 2],
    };

    // History clipped to [-2, 2] on read (IT spec); mono filters once for both sides.
    pub(super) fn run(&mut self, left: f64, right: Option<f64>) -> (f64, f64) {
        let (a0, b0, b1) = (self.a0, self.b0, self.b1);
        let step = |history: &mut [f64; 2], input: f64| {
            let [last, before] = *history;
            let output = a0 * input + b0 * last.clamp(-2.0, 2.0) + b1 * before.clamp(-2.0, 2.0);
            *history = [output, last];
            output
        };
        let filtered = step(&mut self.left, left);
        (
            filtered,
            right.map_or(filtered, |input| step(&mut self.right, input)),
        )
    }
}

impl Channel {
    /// Initial `pan` in `0.0..=255.0`.
    #[must_use]
    pub const fn new(pan: f64) -> Self {
        Self {
            instrument_number: None,
            sample_instrument: None,
            sample_index: None,
            note: None,
            active: false,
            position: 0.0,
            direction: Direction::Forward,
            step: 0.0,
            period: 0.0,
            target_period: 0.0,
            volume: 0.0,
            pan,
            key_on: false,
            fade: FADE_FULL,
            volume_envelope_tick: 0,
            panning_envelope_tick: 0,
            auto_vibrato_position: 0,
            auto_vibrato_ticks: 0,
            vibrato_position: 0,
            tremolo_position: 0,
            vibrato_control: 0,
            tremolo_control: 0,
            vibrato_speed: 0,
            vibrato_depth: 0,
            tremolo_speed: 0,
            tremolo_depth: 0,
            porta_up_memory: 0,
            porta_down_memory: 0,
            tone_porta_memory: 0,
            vol_slide_memory: 0,
            fine_up_memory: 0,
            fine_down_memory: 0,
            fine_vol_up_memory: 0,
            fine_vol_down_memory: 0,
            extra_fine_up_memory: 0,
            extra_fine_down_memory: 0,
            sample_offset_memory: 0,
            high_sample_offset: 0,
            loop_exited: false,
            pan_slide_memory: 0,
            retrig_memory: 0,
            retrig_vol_memory: RetrigVolume::None,
            retrig_counter: 0,
            tremor_memory: 0,
            tremor_position: 0,
            tremor_muted: false,
            global_slide_memory: 0,
            porta_memory: 0,
            arpeggio_memory: 0,
            retrig_parameter: 0,
            retrig_ticks: 0,
            extended_memory: 0,
            tempo_memory: 0,
            rate_override: None,
            loop_row: 0,
            loop_count: 0,
            finetune_override: None,
            glissando: false,
            sliding: false,
            note_finetune: None,
            stacked_offset: 0,
            delay_tick: None,
            delay_note: 0,
            delay_instrument: 0,
            delay_volume: 0,
            gain_left: 0.0,
            gain_right: 0.0,
            gain_step_left: 0.0,
            gain_step_right: 0.0,
            gain_target_left: 0.0,
            gain_target_right: 0.0,
            ramp_frames: 0,
            quick_ramp: false,
            level: 0.0,
            triggered_at: None,
            muted: false,
            lasting: None,
            lasting_parameter: 0,
            frequency_adjust: 0.0,
            far_port_step: 0.0,
            retrig_count: 0,
            opl_freq_hz: 0.0,
            opl_volume: 0.0,
            opl: create_opl_voice(),
            filter: VoiceFilter::OFF,
            held_loop: None,
            surround: false,
            next_sample: None,
            invert_speed: 0,
            invert_count: 0,
            invert_offset: 0,
        }
    }

    // Surround voices store inverted right gains for stereo; mono flips back while mixing to avoid cancellation.
    pub(super) const fn invert_right(&mut self) {
        self.gain_right = -self.gain_right;
        self.gain_step_right = -self.gain_step_right;
        self.gain_target_right = -self.gain_target_right;
    }

    pub(super) const fn clear_output(&mut self) {
        self.gain_step_left = 0.0;
        self.gain_step_right = 0.0;
        self.ramp_frames = 0;
        self.quick_ramp = false;
        self.gain_left = 0.0;
        self.gain_right = 0.0;
        self.level = 0.0;
    }

    /// Resets voice, effect memories, and OPL2 state while preserving `self.muted`.
    pub fn reset(&mut self, pan: f64) {
        let keep_muted = self.muted;
        *self = Self::new(pan);
        self.muted = keep_muted;
    }

    #[inline]
    #[must_use]
    pub fn instrument<'a>(&self, module: &'a Module) -> Option<&'a Instrument> {
        let num = usize::from(self.instrument_number?.get());
        module.instruments().get(num.checked_sub(1)?)
    }

    #[inline]
    #[must_use]
    pub fn sample<'a>(&self, module: &'a Module) -> Option<&'a Sample> {
        let inst_num = usize::from(self.sample_instrument?.get());
        let sample_idx = usize::from(self.sample_index?);
        module
            .instruments()
            .get(inst_num.checked_sub(1)?)?
            .samples()
            .get(sample_idx)
    }

    #[must_use]
    pub(super) const fn to_view(&self) -> ChannelView {
        ChannelView {
            active: self.active && !self.muted,
            instrument: self.instrument_number,
            sample_index: self.sample_index,
            position: self.position,
            step: self.step,
            level: if self.muted { 0.0 } else { self.level },
            pan: self.pan,
            note: self.note,
            triggered_at: self.triggered_at,
        }
    }
}
