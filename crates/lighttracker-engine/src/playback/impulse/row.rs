use crate::model::Module;
use crate::playback::impulse::context::{Song, Tick, letter, volume_byte};
use crate::playback::impulse::effects::{effect_column, volume_column_slides};
use crate::playback::impulse::nna::{Pool, new_note_action};
use crate::playback::impulse::notes::{
    Voice, default_volume, instrument, is_real, is_special, shared_sample,
};
use crate::playback::impulse::state::FADE_FULL;

fn is_porta(command: u8, volume: Option<u8>) -> bool {
    matches!(letter(command), b'G' | b'L') || matches!(volume, Some(193..=202))
}

fn mapped_sample(module: &Module, instrument_mode: bool, number: u8, note: u8) -> u8 {
    if !instrument_mode {
        return number;
    }
    instrument(module, number)
        .and_then(|found| {
            found
                .parts()
                .keyboard
                .get(usize::from(note).checked_sub(1)?)
        })
        .map_or(0, |key| key.sample)
}

fn trigger(voice: &mut Voice<'_>, pool: &mut Pool<'_>, cell: [u8; 5], porta: bool) {
    let [cell_note, cell_instrument, _, _, _] = cell;
    let switches = voice.switches;
    let module = voice.module;
    let mut note = cell_note;
    let mut number = cell_instrument;
    if number != 0 {
        voice.state.new_instrument = number;
    }
    if switches.instrument_mode && (note == 0 || is_real(note)) {
        let named = if number != 0 {
            number
        } else {
            voice.state.old_instrument
        };
        if named != 0 && instrument(module, named).is_none() {
            note = 0;
            number = 0;
        }
    }
    let lone = note == 0 && number != 0;
    if lone {
        let current = if switches.instrument_mode {
            voice.state.sample
        } else {
            number
        };
        if let Some(volume) = shared_sample(module, current).map(default_volume) {
            voice.state.volume = volume;
            voice.state.quick_ramp = true;
        }
    }
    if switches.instrument_mode
        && number != 0
        && !is_real(note)
        && ((porta && switches.compatible_gxx) || (!porta && switches.old_effects))
    {
        for envelope in &mut voice.state.envelopes {
            envelope.position = 0;
        }
        voice.state.fade_volume = FADE_FULL;
        voice.state.quick_ramp = true;
    }
    if lone {
        let ended = !voice.moving();
        let changed = if switches.instrument_mode {
            voice.state.instrument != number
        } else {
            voice.state.sample != number
        };
        if changed || ended {
            note = voice.state.note;
        }
    }
    if is_special(note) {
        if number != 0 {
            let sample = mapped_sample(
                module,
                switches.instrument_mode,
                number,
                voice.state.last_note,
            );
            if let Some(volume) = shared_sample(module, sample).map(default_volume) {
                voice.state.volume = volume;
            }
        }
        if !switches.old_effects {
            number = 0;
        }
    }
    if is_real(note) {
        voice.state.new_note = note;
        voice.state.last_note = note;
        if !porta {
            new_note_action(voice, pool, number, note);
        }
        voice.restore_pan();
    }
    if number != 0 {
        let before = voice.state.sample;
        voice.instrument_change(number, porta, true, cell_note);
        if is_real(note) {
            voice.state.new_instrument = 0;
            if voice.state.sample != before {
                voice.channel.position = 0.0;
            }
        }
    }
    if note != 0 {
        if number == 0 && voice.state.new_instrument != 0 && is_real(note) {
            let pending = voice.state.new_instrument;
            let update_volume = voice.state.sample == 0 && voice.state.instrument == 0;
            voice.instrument_change(pending, porta, update_volume, cell_note);
            voice.state.new_instrument = 0;
        }
        voice.note_change(note, porta, cell_instrument);
    }
}

fn volume_column_set(voice: &mut Voice<'_>, volume: Option<u8>) {
    match volume {
        Some(byte @ 0..=64) => {
            voice.state.volume = u16::from(byte) * 4;
            voice.state.quick_ramp = true;
        }
        Some(byte @ 128..=192) => {
            voice.set_pan(u16::from(byte - 128) * 4);
        }
        _ => {}
    }
}

pub(super) fn play_cell(voice: &mut Voice<'_>, song: &mut Song<'_>, cell: [u8; 5], tick: Tick) {
    let [cell_note, cell_instrument, volume_word, command, stated] = cell;
    let volume = volume_byte(volume_word);
    let porta = is_porta(command, volume);
    let mut parameter = stated;
    let mut delay = 0_u32;
    if letter(command) == b'S' {
        if parameter == 0 {
            parameter = voice.state.extended;
        } else {
            voice.state.extended = parameter;
        }
        match parameter >> 4 {
            0xd => {
                delay = u32::from(parameter & 0x0f).max(1);
                if parameter & 0x0f != 0 && delay >= tick.span {
                    if cell_instrument != 0 {
                        voice.state.new_instrument = cell_instrument;
                    }
                    return;
                }
            }
            0xe if tick.row_first() && !*song.pattern_delay_set => {
                *song.pattern_delay = parameter & 0x0f;
                *song.pattern_delay_set = true;
            }
            _ => {}
        }
    }
    let channel_first = tick.within == delay;
    let triggers = tick.absolute == delay || (delay > 0 && tick.within == delay);
    if triggers {
        trigger(
            voice,
            &mut song.pool,
            [cell_note, cell_instrument, volume_word, command, parameter],
            porta,
        );
        volume_column_set(voice, volume);
    }
    if tick.absolute >= delay {
        volume_column_slides(voice, volume, channel_first, tick.absolute == delay);
    }
    effect_column(
        voice,
        song,
        [cell_note, cell_instrument, volume_word, command, parameter],
        tick,
        channel_first,
        triggers,
    );
    if cell_instrument != 0 {
        voice.state.old_instrument = cell_instrument;
    }
}
