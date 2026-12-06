use core::num::NonZeroU8;

use crate::convert::f64_to_u32_wrapping;
use crate::formats::it::patterns::{NOTE_CUT, NOTE_FADE, NOTE_OFF};
use crate::math::{fmod, min_nan, trunc};
use crate::model::{ImpulseInstrument, ImpulseSample, Module, Sample, SampleLoop, Tuning};
use crate::playback::channel::{Channel, Direction};
use crate::playback::impulse::frequency::{LAST_NOTE, note_frequency, random_swing};
use crate::playback::impulse::state::{
    FADE_FULL, ImpulseVoice, PAN_ENVELOPE, PITCH_ENVELOPE, Switches, VOLUME_ENVELOPE,
};
use crate::playback::skip::active_loop;

pub(super) struct Voice<'a> {
    pub(super) module: &'a Module,
    pub(super) switches: Switches,
    pub(super) state: &'a mut ImpulseVoice,
    pub(super) channel: &'a mut Channel,
    pub(super) seed: &'a mut u32,
    pub(super) frames: u64,
    // Pattern channel index (or master channel for a pooled voice).
    pub(super) index: u8,
}

pub(super) const fn is_real(note: u8) -> bool {
    matches!(note, 1..=LAST_NOTE)
}

pub(super) const fn is_special(note: u8) -> bool {
    matches!(note, NOTE_FADE | NOTE_CUT | NOTE_OFF)
}

pub(super) fn shared_sample(module: &Module, number: u8) -> Option<&Sample> {
    module
        .instruments()
        .get(usize::from(number).checked_sub(1)?)?
        .samples()
        .first()
}

pub(super) fn impulse_sample(module: &Module, number: u8) -> Option<&ImpulseSample> {
    module
        .impulse()?
        .samples()
        .get(usize::from(number).checked_sub(1)?)
}

pub(super) fn instrument(module: &Module, number: u8) -> Option<&ImpulseInstrument> {
    module
        .impulse()?
        .instruments()?
        .get(usize::from(number).checked_sub(1)?)?
        .as_ref()
}

fn c5_speed(sample: &Sample) -> u32 {
    match sample.tuning() {
        Tuning::MiddleC { rate } => f64_to_u32_wrapping(rate.get()),
        Tuning::Relative { .. } => 8_363,
    }
}

pub(super) fn default_volume(sample: &Sample) -> u16 {
    u16::try_from(f64_to_u32_wrapping(sample.volume().get() * 4.0)).unwrap_or(256)
}

// Empty sample slots past the module's samples default to volume 64 (256).
fn slot_volume(module: &Module, number: u8) -> u16 {
    shared_sample(module, number).map_or(256, default_volume)
}

pub(super) fn active_length(sample: &Sample, looped: SampleLoop) -> f64 {
    let frames = f64::from(u32::try_from(sample.data().len()).unwrap_or(u32::MAX));
    match looped {
        SampleLoop::None => frames,
        SampleLoop::Forward(span) | SampleLoop::PingPong(span) => min_nan(
            f64::from(span.start().saturating_add(span.length().get())),
            frames,
        ),
    }
}

impl Voice<'_> {
    pub(super) fn has_length(&self) -> bool {
        self.state.sample != 0 && self.channel.active
    }

    pub(super) fn keyed(&self, note: u8) -> bool {
        let Some(found) = instrument(self.module, self.state.instrument) else {
            return true;
        };
        usize::from(note)
            .checked_sub(1)
            .and_then(|key| found.parts().keyboard.get(key))
            .is_some_and(|key| impulse_sample(self.module, key.sample).is_some())
    }

    // Counts as moving on the row it was handed to the NNA pool (matching libopenmpt).
    pub(super) fn moving(&self) -> bool {
        self.state.handed_off
            || (self.has_length() && !self.state.stopped && self.state.frequency != 0)
    }

    fn set_sample(&mut self, number: u8) {
        self.state.sample = number;
        self.channel.sample_instrument = NonZeroU8::new(number);
        self.channel.sample_index = (number != 0).then_some(0);
        self.channel.held_loop = impulse_sample(self.module, number)
            .map(|sample| sample.parts().sustain_loop)
            .filter(|held| !matches!(held, SampleLoop::None));
    }

    // On first key-off, switch to sample loop (wrapping truncated position if past loop end) or play forward to end.
    fn release_sustain_loop(&mut self) {
        if self.channel.held_loop.take().is_none() {
            return;
        }
        let Some(sample) = shared_sample(self.module, self.state.sample) else {
            return;
        };
        let own = sample.loop_();
        if !matches!(own, SampleLoop::PingPong(_)) {
            self.channel.direction = Direction::Forward;
        }
        if let SampleLoop::Forward(span) | SampleLoop::PingPong(span) = own {
            let whole = trunc(self.channel.position);
            if whole > active_length(sample, own) {
                let (start, length) = (f64::from(span.start()), f64::from(span.length().get()));
                self.channel.position = start + fmod(whole - start, length);
            }
        }
    }

    pub(super) fn set_pan(&mut self, pan: u16) {
        self.state.pan = pan.min(256);
        self.state.surround = false;
        self.state.restore_pan = None;
        self.state.pan_swing = 0;
        self.state.panbrello_offset = 0;
        self.state.quick_ramp = true;
    }

    pub(super) fn restore_pan(&mut self) {
        if let Some((pan, surround)) = self.state.restore_pan.take() {
            self.state.pan = pan;
            self.state.surround = surround;
        }
    }

    fn apply_default_pan(&mut self, instrument: Option<&ImpulseInstrument>, sample: u8) {
        let from_instrument = instrument.and_then(|i| i.parts().pan);
        let from_sample = impulse_sample(self.module, sample).and_then(|s| s.parts().pan);
        let Some(pan) = from_sample.or(from_instrument) else {
            return;
        };
        if self.state.restore_pan.is_none() {
            self.state.restore_pan = Some((self.state.pan, self.state.surround));
        }
        self.state.pan = pan
            .position()
            .map_or(128, |position| u16::from(position) * 4);
        self.state.surround = pan.position().is_none();
    }

    fn separate_pan(&mut self, instrument: &ImpulseInstrument, pattern_note: u8) {
        let parts = instrument.parts();
        if parts.pitch_pan_separation == 0 {
            return;
        }
        if self.state.restore_pan.is_none() {
            self.state.restore_pan = Some((self.state.pan, self.state.surround));
        }
        let distance = i32::from(pattern_note) - 1 - i32::from(parts.pitch_pan_center);
        let moved =
            i32::from(self.state.pan) + distance * i32::from(parts.pitch_pan_separation) / 2;
        self.state.pan = u16::try_from(moved.clamp(0, 256)).unwrap_or(128);
    }

    pub(super) fn instrument_change(
        &mut self,
        number: u8,
        porta: bool,
        update_volume: bool,
        cell_note: u8,
    ) {
        let switches = self.switches;
        let module = self.module;
        let instrument = instrument(module, number);
        let mut sample = number;
        let old_instrument_volume = self.state.instrument_volume;
        let note = self.state.new_note;
        if note == 0 {
            return;
        }
        if let Some(found) = instrument.filter(|_| is_real(note)) {
            let key = found
                .parts()
                .keyboard
                .get(usize::from(note) - 1)
                .copied()
                .map_or(0, |key| key.sample);
            if key == 0 {
                self.state.instrument = number;
                return;
            }
            sample = key;
        } else if switches.instrument_mode {
            if is_special(note) {
                return;
            }
            self.state.instrument = 0;
            self.state.new_instrument = 0;
            return;
        }
        let instrument_number = if instrument.is_some() { number } else { 0 };
        let mut instrument_changed = instrument_number != self.state.instrument;
        let sample_changed = self.state.sample != 0 && sample != self.state.sample;
        if sample_changed && porta {
            self.state.triggered |= !switches.instrument_mode;
            if switches.compatible_gxx && self.moving() {
                sample = self.state.sample;
            }
        }
        let volume_only = switches.instrument_mode
            && !instrument_changed
            && sample_changed
            && self.moving()
            && !is_real(cell_note);
        if !self.moving() {
            instrument_changed = true;
        }
        self.state.instrument = instrument_number;
        let loaded = shared_sample(module, sample).filter(|s| !s.data().is_empty());
        if update_volume {
            self.state.volume = slot_volume(module, sample);
            self.state.quick_ramp = true;
        }
        if volume_only {
            return;
        }
        self.state.new_instrument = 0;
        if let Some(found) = instrument.filter(|_| instrument_changed) {
            self.state.new_note_action = found.parts().new_note_action;
        }
        let sample_volume = impulse_sample(module, sample).map_or(64, |s| s.parts().global_volume);
        let instrument_global = instrument.map_or(128, |i| i.parts().global_volume);
        self.state.instrument_volume =
            u8::try_from(u32::from(sample_volume) * u32::from(instrument_global) / 128)
                .unwrap_or(64);
        let reset = !self.has_length()
            || (porta && switches.compatible_gxx)
            || (!porta && (self.state.note_fade || self.state.key_off) && switches.old_effects);
        let reset_always = self.state.fade_volume == 0 || instrument_changed || self.state.key_off;
        if reset {
            self.state.quick_ramp = true;
            if let Some(found) = instrument {
                self.reset_envelopes(found, reset_always);
            }
        } else if instrument.is_some_and(|i| {
            !i.parts()
                .volume_envelope
                .as_ref()
                .is_some_and(|e| e.enabled())
        }) {
            self.state.envelopes[VOLUME_ENVELOPE].position = 0;
        }
        let Some(loaded) = loaded else {
            self.set_sample(0);
            return;
        };
        let same = sample == self.state.sample;
        if porta && same {
            if self.has_length() {
                return;
            }
            self.state.key_off = false;
            self.state.note_fade = false;
        } else {
            self.state.key_off = false;
            self.state.note_fade = false;
            if !(same && !instrument_changed) {
                self.channel.direction = Direction::Forward;
            }
            if let Some(found) = instrument {
                self.load_envelope_switches(found);
                let parts = found.parts();
                self.state.cutoff = parts.filter_cutoff.unwrap_or(self.state.cutoff);
                self.state.resonance = parts.filter_resonance.unwrap_or(self.state.resonance);
            }
        }
        if porta && !self.has_length() {
            self.state.stopped = true;
        }
        if cell_note == NOTE_OFF && switches.old_effects && sample_changed {
            self.state.instrument_volume = old_instrument_volume;
            self.state.volume = default_volume(loaded);
            // Old sample continues with new sample's default pan (libopenmpt `ResetEnvNoteOffOldFx.it`).
            self.apply_default_pan(None, sample);
            return;
        }
        self.set_sample(sample);
        self.state.c5_speed = c5_speed(loaded);
        self.state.porta_target = 0;
        self.state.auto_vibrato_depth = 0;
        self.state.auto_vibrato_position = 0;
        if self.channel.position >= active_length(loaded, active_loop(self.channel, loaded)) {
            self.channel.position = 0.0;
        }
    }

    pub(super) fn note_change(&mut self, note: u8, porta: bool, cell_instrument: u8) {
        if note == 0 {
            return;
        }
        let switches = self.switches;
        let module = self.module;
        let pattern_note = note;
        let mut sample = self.state.sample;
        let current = instrument(module, self.state.instrument);
        let mut note = note;
        if let Some(found) = current.filter(|_| is_real(note)) {
            let Some(key) = found.parts().keyboard.get(usize::from(note) - 1).copied() else {
                return;
            };
            if key.sample == 0 {
                return;
            }
            sample = key.sample;
            if key.note < LAST_NOTE {
                note = key.note + 1;
            }
        }
        if is_special(note) {
            if note == NOTE_OFF {
                self.key_off();
                if !porta && switches.old_effects && cell_instrument != 0 {
                    self.state.note_fade = false;
                    self.state.key_off = false;
                }
            } else if switches.instrument_mode {
                self.state.note_fade = true;
            }
            if note == NOTE_CUT {
                self.state.note_fade = true;
                self.state.quick_ramp = true;
                self.state.stopped = true;
                self.state.fade_volume = 0;
            }
            self.state.note = 0;
            self.state.new_note = 0;
            return;
        }
        let loaded = shared_sample(module, sample).filter(|s| !s.data().is_empty());
        if let Some(found) = loaded.filter(|_| !porta) {
            self.state.c5_speed = c5_speed(found);
        }
        let mut porta = porta && self.moving();
        self.state.note = pattern_note.clamp(1, LAST_NOTE);
        self.state.new_instrument = 0;
        let frequency = note_frequency(note.clamp(1, LAST_NOTE), self.state.c5_speed);
        self.state.panbrello_offset = 0;
        self.apply_default_pan(current, sample);
        if let Some(found) = current {
            self.separate_pan(found, pattern_note);
        }
        if !porta {
            if let Some(found) = current {
                self.state.new_note_action = found.parts().new_note_action;
                self.reset_envelopes(found, false);
                self.swing(found);
            } else {
                self.state.volume_swing = 0;
                self.state.pan_swing = 0;
            }
        }
        let Some(loaded) = loaded else {
            return;
        };
        if frequency != 0 {
            if !porta || self.state.frequency == 0 {
                self.state.frequency = frequency;
            }
            if porta {
                self.state.porta_target = frequency;
            }
            if !porta || !self.has_length() {
                self.set_sample(sample);
                self.channel.position = 0.0;
                self.channel.direction = Direction::Forward;
                self.channel.active = true;
                self.state.stopped = false;
                self.state.portamento = false;
                self.state.vibrato_position = 0;
            }
            let looped = active_loop(self.channel, loaded);
            if self.channel.position >= active_length(loaded, looped) {
                self.channel.position = match looped {
                    SampleLoop::None => 0.0,
                    SampleLoop::Forward(span) | SampleLoop::PingPong(span) => {
                        f64::from(span.start())
                    }
                };
            }
        } else {
            porta = false;
        }
        let faded = self.state.note_fade && self.state.fade_volume == 0;
        if !porta || faded || (switches.compatible_gxx && cell_instrument != 0) {
            if faded {
                if let Some(found) = current {
                    self.reset_envelopes(found, true);
                }
                self.state.note_fade = false;
                self.state.fade_volume = FADE_FULL;
            }
            if !porta || !switches.compatible_gxx || cell_instrument != 0 {
                self.state.note_fade = false;
                self.state.fade_volume = FADE_FULL;
            }
        }
        if !(porta && (!switches.compatible_gxx || cell_instrument == 0)) {
            self.state.key_off = false;
        }
        if !porta {
            self.state.triggered = true;
            self.state.auto_vibrato_depth = 0;
            self.state.auto_vibrato_position = 0;
            self.state.quick_ramp = true;
            self.channel.gain_left = 0.0;
            self.channel.gain_right = 0.0;
            self.channel.triggered_at = Some(self.frames);
            self.channel.note = NonZeroU8::new(self.state.note);
        }
    }

    fn reset_envelopes(&mut self, instrument: &ImpulseInstrument, always: bool) {
        let parts = instrument.parts();
        let envelopes = [
            parts.volume_envelope.as_ref(),
            parts.pan_envelope.as_ref(),
            parts.pitch_envelope.as_ref(),
        ];
        for (state, envelope) in self.state.envelopes.iter_mut().zip(envelopes) {
            if always || !envelope.is_some_and(|e| e.carry()) {
                state.position = 0;
            }
        }
    }

    fn load_envelope_switches(&mut self, instrument: &ImpulseInstrument) {
        let parts = instrument.parts();
        for (index, envelope) in [
            (VOLUME_ENVELOPE, parts.volume_envelope.as_ref()),
            (PAN_ENVELOPE, parts.pan_envelope.as_ref()),
            (PITCH_ENVELOPE, parts.pitch_envelope.as_ref()),
        ] {
            if let Some(state) = self.state.envelopes.get_mut(index) {
                state.on = envelope.is_some_and(|e| e.enabled());
            }
        }
    }

    // Volume swing draws RNG before pan swing (deterministic draw order matters).
    fn swing(&mut self, instrument: &ImpulseInstrument) {
        let parts = instrument.parts();
        self.state.volume_swing = 0;
        self.state.pan_swing = 0;
        if parts.volume_swing != 0 {
            let random = random_swing(self.seed);
            let scaled = random * i32::from(parts.volume_swing) / 64 + 1;
            self.state.volume_swing =
                i16::try_from(scaled * i32::from(self.state.instrument_volume) / 199).unwrap_or(0);
        }
        if parts.pan_swing != 0 {
            let random = random_swing(self.seed);
            self.state.pan_swing =
                i16::try_from(random * i32::from(parts.pan_swing) * 4 / 128).unwrap_or(0);
        }
    }

    pub(super) fn key_off(&mut self) {
        let held = !self.state.key_off;
        self.state.key_off = true;
        if held && self.has_length() {
            self.release_sustain_loop();
        }
        let current = instrument(self.module, self.state.instrument);
        let Some(found) = current else {
            return;
        };
        // Check channel switch (`S77`/`S78` override), not instrument flag (libopenmpt `KeyOff`).
        if !self.state.envelopes[VOLUME_ENVELOPE].on {
            self.state.note_fade = true;
        }
        let volume_envelope = found.parts().volume_envelope.as_ref();
        if !self.has_length() {
            return;
        }
        if volume_envelope.is_some_and(|e| e.loop_range().is_some()) && found.parts().fadeout != 0 {
            self.state.note_fade = true;
        }
    }

    pub(super) fn cut(&mut self) {
        self.state.stopped = true;
        self.state.fade_volume = 0;
        self.state.note_fade = true;
        self.state.quick_ramp = true;
    }
}
