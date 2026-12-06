use crate::convert::f64_eq;
use crate::math::max_nan;
use crate::model::{ImpulseExtensions, NewNoteAction};
use crate::playback::channel::Direction;
use crate::playback::impulse::context::{Song, Tick};
use crate::playback::impulse::frequency::note_frequency;
use crate::playback::impulse::nna::{Pool, past_notes};
use crate::playback::impulse::notes::{Voice, active_length};
use crate::playback::impulse::state::{PAN_CENTER, PAN_ENVELOPE, PITCH_ENVELOPE, VOLUME_ENVELOPE};
use crate::playback::skip::active_loop;
use crate::tables::SCREAM_TRACKER_FINETUNE_RATES;

fn instrument_control(voice: &mut Voice<'_>, pool: &mut Pool<'_>, value: u8) {
    if value <= 2 {
        past_notes(voice, pool, value);
        return;
    }
    if let Some(&action) = value
        .checked_sub(3)
        .and_then(|at| NewNoteAction::ORDER.get(usize::from(at)))
    {
        voice.state.new_note_action = action;
        return;
    }
    let (envelope, on) = match value {
        7 => (VOLUME_ENVELOPE, false),
        8 => (VOLUME_ENVELOPE, true),
        9 => (PAN_ENVELOPE, false),
        10 => (PAN_ENVELOPE, true),
        11 => (PITCH_ENVELOPE, false),
        12 => (PITCH_ENVELOPE, true),
        _ => return,
    };
    if let Some(state) = voice.state.envelopes.get_mut(envelope) {
        state.on = on;
    }
}

fn pattern_loop(voice: &mut Voice<'_>, song: &mut Song<'_>, count: u8) {
    let row = u16::try_from(song.row).unwrap_or(u16::MAX);
    if count == 0 {
        voice.state.loop_row = row;
        return;
    }
    if voice.state.loop_count > 0 {
        voice.state.loop_count -= 1;
        if voice.state.loop_count == 0 {
            voice.state.loop_row = row.saturating_add(1);
            return;
        }
    } else {
        voice.state.loop_count = count;
    }
    song.navigation.loop_row = Some(voice.state.loop_row);
    song.navigation.order = None;
}

// `parameter` must already have `S00` memory recalled.
pub(super) fn extended(voice: &mut Voice<'_>, song: &mut Song<'_>, parameter: u8, tick: Tick) {
    let row_first = tick.row_first();
    let value = parameter & 0x0f;
    match parameter >> 4 {
        0x1 => voice.state.glissando = value != 0,
        0x2 if row_first => {
            let speed = SCREAM_TRACKER_FINETUNE_RATES
                .get(usize::from(value))
                .copied()
                .map_or(8_363, u32::from);
            voice.state.c5_speed = speed;
            if voice.state.frequency != 0 {
                voice.state.frequency = note_frequency(voice.state.note, speed);
            }
        }
        0x3 => voice.state.vibrato_wave = if value < 4 { value } else { 0 },
        0x4 => voice.state.tremolo_wave = if value < 4 { value } else { 0 },
        0x5 => {
            voice.state.panbrello_wave = if value < 4 { value } else { 0 };
            voice.state.panbrello_position = 0;
        }
        0x6 if row_first && tick.absolute == 0 => {
            *song.fine_delay = song.fine_delay.saturating_add(u16::from(value));
        }
        0x7 if row_first => instrument_control(voice, &mut song.pool, value),
        0x8 if row_first => voice.set_pan((u16::from(value) * 256 + 8) / 15),
        0x9 if row_first => match value {
            0 => voice.state.surround = false,
            1 => {
                voice.state.surround = true;
                voice.state.pan = PAN_CENTER;
            }
            0x0e if matches!(
                voice.module.rules().impulse_extensions,
                ImpulseExtensions::Openmpt
            ) =>
            {
                voice.channel.direction = Direction::Forward;
                voice.state.quick_ramp = true;
            }
            0x0f if matches!(
                voice.module.rules().impulse_extensions,
                ImpulseExtensions::Openmpt
            ) =>
            {
                if voice.channel.active
                    && let Some(sample) = voice.channel.sample(voice.module)
                {
                    if f64_eq(voice.channel.position, 0.0) {
                        let end = active_length(sample, active_loop(voice.channel, sample));
                        voice.channel.position = max_nan(0.0, end - 1.0);
                    }
                    voice.channel.direction = Direction::Backward;
                    voice.state.quick_ramp = true;
                }
            }
            _ => {}
        },
        0xa if row_first => voice.state.high_offset = value,
        // Run `SBx` once per row (`tick.absolute == 0`), not on `SEx` repetitions (matches libopenmpt `SB0`/`SB1`+`SE1`).
        0xb if tick.absolute == 0 => pattern_loop(voice, song, value),
        0xc if tick.absolute == u32::from(value.max(1)) => voice.cut(),
        0xf if row_first => voice.state.active_macro = value,
        _ => {}
    }
}
