use crate::model::{IMPULSE_CHANNELS, Module, NewNoteAction};
use crate::playback::types::MAX_ENGINE_CHANNELS;

pub(crate) const BACKGROUND_VOICES: usize = 64;
const VOICES: usize = MAX_ENGINE_CHANNELS + BACKGROUND_VOICES;

pub(super) const FADE_FULL: u32 = 65_536;
pub(super) const PAN_CENTER: u16 = 128;
pub(super) const OPEN_CUTOFF: u8 = 127;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct EnvelopeState {
    pub(super) on: bool,
    // 1 past the last evaluated tick; 0 before first evaluation.
    pub(super) position: u32,
}

pub(super) const VOLUME_ENVELOPE: usize = 0;
pub(super) const PAN_ENVELOPE: usize = 1;
pub(super) const PITCH_ENVELOPE: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ImpulseVoice {
    // Last pattern note (1..=120); 0 after note off/cut/fade (`nNote`).
    pub(super) note: u8,
    // Note replayed by `Qxy` retrigger (`nNewNote`).
    pub(super) new_note: u8,
    // Last real note, used for instrument-beside-note-off volume (`nLastNote`).
    pub(super) last_note: u8,
    // Pending instrument waiting for next note (`nNewIns`).
    pub(super) new_instrument: u8,
    // Last non-zero instrument column byte (`nOldIns`).
    pub(super) old_instrument: u8,
    // 1-based; 0 for none.
    pub(super) instrument: u8,
    pub(super) sample: u8,
    pub(super) c5_speed: u32,
    // Hz; 0 stops voice.
    pub(super) frequency: i64,
    pub(super) porta_target: i64,
    // 0..=256.
    pub(super) volume: u16,
    // `Mxx`, 0..=64.
    pub(super) channel_volume: u8,
    // `sample_gvol * inst_gvol / 128` (`0..=64`).
    pub(super) instrument_volume: u8,
    // 0..=256.
    pub(super) pan: u16,
    pub(super) surround: bool,
    // Saved `(pan, surround)` before default/pitch-pan override; restored on next note.
    pub(super) restore_pan: Option<(u16, bool)>,
    pub(super) key_off: bool,
    // Previous tick's `key_off` (`dwOldFlags`): note-off reaches envelope sustain loops 1 tick late.
    pub(super) released: bool,
    pub(super) note_fade: bool,
    // 0..=65536.
    pub(super) fade_volume: u32,
    pub(super) stopped: bool,
    // Voice was moving when handed to NNA pool; stays "moving" until tick mixes (matches libopenmpt).
    pub(super) handed_off: bool,
    // Header channel mute: effects still run, notes stay silent.
    pub(super) disabled: bool,
    // Owner pattern channel for pooled voices; `None` for pattern channels.
    pub(super) master: Option<u8>,
    // Last tick's 14-bit mix volume (`nRealVolume`), used for NNA voice stealing.
    pub(super) real_volume: u16,
    pub(super) new_note_action: NewNoteAction,
    // Added to `instrument_volume` (`-64..=64`).
    pub(super) volume_swing: i16,
    // Added to `pan` (`-256..=256`).
    pub(super) pan_swing: i16,
    pub(super) envelopes: [EnvelopeState; 3],
    // 0..=127.
    pub(super) cutoff: u8,
    pub(super) resonance: u8,
    // `SFx` macro index for `Z00..Z7F`.
    pub(super) active_macro: u8,
    // Note started this tick; resets filter.
    pub(super) triggered: bool,
    // `-128..=128` on `0..=256` pan scale; held on rows without `Y`.
    pub(super) panbrello_offset: i16,
    // `G`/`L`/`g` slid this note (enables glissando rounding).
    pub(super) portamento: bool,
    pub(super) glissando: bool,
    // Per-tick command (`I` tremor, `J` arpeggio, `Y` panbrello); 0 for none.
    pub(super) command: u8,
    pub(super) vibrato_row: bool,
    pub(super) tremolo_row: bool,
    pub(super) quick_ramp: bool,
    pub(super) volume_slide: u8,
    // Shared by `E`/`F`, and `G` without Compatible Gxx.
    pub(super) porta: u8,
    pub(super) porta_slide: u8,
    pub(super) vibrato_speed: u8,
    pub(super) vibrato_depth: u8,
    pub(super) tremolo_speed: u8,
    pub(super) tremolo_depth: u8,
    pub(super) panbrello_speed: u8,
    pub(super) panbrello_depth: u8,
    pub(super) volume_column: u8,
    pub(super) channel_volume_slide: u8,
    pub(super) pan_slide: u8,
    pub(super) global_volume_slide: u8,
    pub(super) tempo: u8,
    // `Oxx << 8`.
    pub(super) offset: u32,
    pub(super) high_offset: u8,
    pub(super) extended: u8,
    pub(super) retrig: u8,
    pub(super) retrig_count: u8,
    pub(super) tremor: u8,
    pub(super) tremor_count: u8,
    pub(super) arpeggio: u8,
    pub(super) vibrato_wave: u8,
    pub(super) vibrato_position: u8,
    pub(super) tremolo_wave: u8,
    pub(super) tremolo_position: u8,
    pub(super) panbrello_wave: u8,
    pub(super) panbrello_position: u8,
    // Held until panbrello position wraps (`nPanbrelloRandomMemory`).
    pub(super) panbrello_random: i8,
    // 256ths, incremented by sample vibrato rate each tick.
    pub(super) auto_vibrato_depth: u16,
    pub(super) auto_vibrato_position: u8,
    pub(super) loop_row: u16,
    pub(super) loop_count: u8,
}

impl ImpulseVoice {
    const fn new(pan: u16, surround: bool, channel_volume: u8, disabled: bool) -> Self {
        Self {
            note: 1,
            new_note: 1,
            last_note: 0,
            new_instrument: 0,
            old_instrument: 0,
            instrument: 0,
            sample: 0,
            c5_speed: 0,
            frequency: 0,
            porta_target: 0,
            volume: 0,
            channel_volume,
            instrument_volume: 64,
            pan,
            surround,
            restore_pan: None,
            key_off: true,
            released: false,
            note_fade: true,
            fade_volume: 0,
            stopped: false,
            handed_off: false,
            disabled,
            master: None,
            real_volume: 0,
            new_note_action: NewNoteAction::Cut,
            volume_swing: 0,
            pan_swing: 0,
            envelopes: [EnvelopeState {
                on: false,
                position: 0,
            }; 3],
            cutoff: OPEN_CUTOFF,
            resonance: 0,
            active_macro: 0,
            triggered: false,
            panbrello_offset: 0,
            portamento: false,
            glissando: false,
            command: 0,
            vibrato_row: false,
            tremolo_row: false,
            quick_ramp: false,
            volume_slide: 0,
            porta: 0,
            porta_slide: 0,
            vibrato_speed: 0,
            vibrato_depth: 0,
            tremolo_speed: 0,
            tremolo_depth: 0,
            panbrello_speed: 0,
            panbrello_depth: 0,
            volume_column: 0,
            channel_volume_slide: 0,
            pan_slide: 0,
            global_volume_slide: 0,
            tempo: 0,
            offset: 0,
            high_offset: 0,
            extended: 0,
            retrig: 1,
            retrig_count: 0,
            tremor: 0,
            tremor_count: 0,
            arpeggio: 0,
            vibrato_wave: 0,
            vibrato_position: 0,
            tremolo_wave: 0,
            tremolo_position: 0,
            panbrello_wave: 0,
            panbrello_position: 0,
            panbrello_random: 0,
            auto_vibrato_depth: 0,
            auto_vibrato_position: 0,
            loop_row: 0,
            loop_count: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Navigation {
    pub(super) order: Option<u8>,
    pub(super) row: Option<u8>,
    pub(super) loop_row: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Switches {
    pub(super) instrument_mode: bool,
    pub(super) old_effects: bool,
    pub(super) compatible_gxx: bool,
    pub(super) linear_slides: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpulseState {
    pub(super) switches: Switches,
    // 0..=128.
    pub(super) mix_volume: u8,
    // 0..=256.
    pub(super) global_volume: u16,
    pub(super) seed: u32,
    pub(super) navigation: Navigation,
    pub(super) pattern_delay_set: bool,
    // Pattern channels followed by `BACKGROUND_VOICES` pooled slots.
    pub(crate) voices: [ImpulseVoice; VOICES],
}

const SEED: u32 = 0x2b99_2ddf;

impl ImpulseState {
    pub(crate) fn of(module: &Module) -> Option<Self> {
        let impulse = module.impulse()?;
        let song = impulse.song();
        let mut voices = [ImpulseVoice::new(PAN_CENTER, false, 64, false); VOICES];
        for (voice, channel) in voices.iter_mut().zip(song.channels).take(IMPULSE_CHANNELS) {
            let (pan, surround) = channel
                .pan
                .position()
                .map_or((PAN_CENTER, true), |position| {
                    (u16::from(position) * 4, false)
                });
            *voice = ImpulseVoice::new(pan, surround, channel.volume, !channel.enabled);
        }
        Some(Self {
            switches: Switches {
                instrument_mode: impulse.instruments().is_some(),
                old_effects: song.flags.old_effects,
                compatible_gxx: song.flags.compatible_gxx,
                linear_slides: song.flags.linear_slides,
            },
            mix_volume: song.mix_volume,
            global_volume: u16::from(song.global_volume) * 2,
            seed: SEED,
            navigation: Navigation::default(),
            pattern_delay_set: false,
            voices,
        })
    }

    pub(crate) fn restart(&mut self, module: &Module) {
        if let Some(start) = Self::of(module) {
            *self = start;
        }
    }

    pub(crate) fn forget_pattern_loops(&mut self) {
        for voice in &mut self.voices {
            voice.loop_row = 0;
            voice.loop_count = 0;
        }
    }

    pub(crate) fn engine_global_volume(&self) -> f64 {
        f64::from(self.global_volume) / 4.0
    }
}
