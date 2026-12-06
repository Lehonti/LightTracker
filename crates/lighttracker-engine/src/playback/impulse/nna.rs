use crate::model::{DuplicateAction, DuplicateCheck, Module, NewNoteAction, SampleLoop};
use crate::playback::channel::Channel;
use crate::playback::impulse::notes::{Voice, instrument};
use crate::playback::impulse::state::{ImpulseVoice, VOLUME_ENVELOPE};
use crate::playback::skip::active_loop;

pub(super) struct Pool<'a> {
    pub(super) voices: &'a mut [ImpulseVoice],
    pub(super) channels: &'a mut [Channel],
}

fn holds_sample(state: &ImpulseVoice, channel: &Channel) -> bool {
    state.sample != 0 && channel.active
}

fn fade_out(state: &mut ImpulseVoice, quick: bool) {
    state.fade_volume = 0;
    state.note_fade = true;
    state.quick_ramp |= quick;
}

// Keep-priority weight: `(real_volume << 9) | volume`, halved if looping.
fn worth(state: &ImpulseVoice, channel: &Channel, module: &Module) -> u32 {
    let worth = (u32::from(state.real_volume) << 9) | u32::from(state.volume);
    let looping = channel
        .sample(module)
        .is_some_and(|sample| !matches!(active_loop(channel, sample), SampleLoop::None));
    if looping { worth / 2 } else { worth }
}

// `GetNNAChannel`: first free, else `None` if source faded, else first faded, else lowest worth < source (tie: later vol env).
fn slot(pool: &Pool<'_>, source: &ImpulseVoice, module: &Module) -> Option<usize> {
    let voices = || pool.voices.iter().zip(pool.channels.iter());
    if let Some(free) = voices().position(|(state, channel)| !holds_sample(state, channel)) {
        return Some(free);
    }
    if source.fade_volume == 0 {
        return None;
    }
    let mut least = (u32::from(source.real_volume) << 9) | u32::from(source.volume);
    let mut latest = 0;
    let mut chosen = None;
    for (index, (state, channel)) in voices().enumerate() {
        if state.fade_volume == 0 {
            return Some(index);
        }
        let worth = worth(state, channel, module);
        let position = state
            .envelopes
            .get(VOLUME_ENVELOPE)
            .map_or(0, |envelope| envelope.position);
        if worth < least || (worth == least && position > latest) {
            (least, latest, chosen) = (worth, position, Some(index));
        }
    }
    chosen
}

fn pooled<'b>(voice: &'b mut Voice<'_>, pool: &'b mut Pool<'_>, slot: usize) -> Option<Voice<'b>> {
    Some(Voice {
        module: voice.module,
        switches: voice.switches,
        state: pool.voices.get_mut(slot)?,
        channel: pool.channels.get_mut(slot)?,
        seed: &mut *voice.seed,
        frames: voice.frames,
        index: voice.index,
    })
}

fn hand_to_pool(voice: &mut Voice<'_>, pool: &mut Pool<'_>) -> Option<usize> {
    let taken = slot(pool, voice.state, voice.module)?;
    let moving = voice.moving();
    let (state, channel) = (pool.voices.get_mut(taken)?, pool.channels.get_mut(taken)?);
    *state = *voice.state;
    channel.clone_from(voice.channel);
    state.handed_off = false;
    state.vibrato_row = false;
    state.tremolo_row = false;
    state.portamento = false;
    state.panbrello_offset = 0;
    state.command = 0;
    state.master = Some(voice.index);
    voice.channel.active = false;
    voice.channel.position = 0.0;
    voice.state.handed_off = moving;
    Some(taken)
}

pub(super) fn cut_to_pool(voice: &mut Voice<'_>, pool: &mut Pool<'_>) {
    if !voice.has_length() || voice.state.disabled || voice.state.real_volume == 0 {
        return;
    }
    if let Some(taken) = hand_to_pool(voice, pool) {
        if let Some(state) = pool.voices.get_mut(taken) {
            fade_out(state, true);
        }
        // Zero channel gains so the next note ramps up from silence (matches libopenmpt).
        voice.channel.gain_left = 0.0;
        voice.channel.gain_right = 0.0;
        voice.state.quick_ramp = true;
    }
}

fn check_duplicate(voice: &mut Voice<'_>, incoming: u8, note: u8, sample: u8) {
    let Some(own) = instrument(voice.module, voice.state.instrument) else {
        return;
    };
    let parts = own.parts();
    let same = voice.state.instrument == incoming;
    let duplicate = match parts.duplicate_check {
        DuplicateCheck::Off => false,
        DuplicateCheck::Note => voice.state.note == note && same,
        DuplicateCheck::Sample => voice.state.sample == sample && same,
        DuplicateCheck::Instrument => same,
    };
    if !duplicate {
        return;
    }
    match parts.duplicate_action {
        DuplicateAction::Cut => {
            voice.key_off();
            voice.state.volume = 0;
        }
        DuplicateAction::NoteOff => voice.key_off(),
        DuplicateAction::NoteFade => voice.state.note_fade = true,
    }
    if voice.state.volume == 0 {
        fade_out(voice.state, true);
    }
}

pub(super) fn new_note_action(voice: &mut Voice<'_>, pool: &mut Pool<'_>, number: u8, note: u8) {
    if !voice.switches.instrument_mode {
        cut_to_pool(voice, pool);
        return;
    }
    let incoming = if number != 0 {
        number
    } else {
        voice.state.instrument
    };
    let sample = match instrument(voice.module, incoming) {
        Some(found) => {
            let key = found
                .parts()
                .keyboard
                .get(usize::from(note).saturating_sub(1))
                .map_or(0, |key| key.sample);
            if key == 0 {
                return;
            }
            key
        }
        None => voice.state.sample,
    };
    if voice.state.disabled {
        return;
    }
    check_duplicate(voice, incoming, note, sample);
    for slot in 0..pool.voices.len().min(pool.channels.len()) {
        if pool
            .voices
            .get(slot)
            .is_some_and(|state| state.master == Some(voice.index))
            && let Some(mut past) = pooled(voice, pool, slot)
        {
            check_duplicate(&mut past, incoming, note, sample);
        }
    }
    if !voice.moving() {
        return;
    }
    let action = voice.state.new_note_action;
    let Some(taken) = hand_to_pool(voice, pool) else {
        return;
    };
    if let Some(mut copy) = pooled(voice, pool, taken) {
        match action {
            NewNoteAction::Cut => fade_out(copy.state, false),
            NewNoteAction::Continue => {}
            NewNoteAction::NoteOff => copy.key_off(),
            NewNoteAction::NoteFade => copy.state.note_fade = true,
        }
        if copy.state.volume == 0 {
            fade_out(copy.state, true);
        }
    }
}

// `S70` cut, `S71` note off, `S72` note fade.
pub(super) fn past_notes(voice: &mut Voice<'_>, pool: &mut Pool<'_>, value: u8) {
    for slot in 0..pool.voices.len().min(pool.channels.len()) {
        if !pool
            .voices
            .get(slot)
            .is_some_and(|state| state.master == Some(voice.index))
        {
            continue;
        }
        let Some(mut past) = pooled(voice, pool, slot) else {
            continue;
        };
        match value {
            0 => fade_out(past.state, true),
            1 => past.key_off(),
            _ => past.state.note_fade = true,
        }
    }
}
