use crate::convert::f64_eq;
use crate::math::min_nan;
use crate::model::{CELL_BYTES, ImpulseInstrument, ImpulseVibratoWave};
use crate::playback::impulse::context::{letter, volume_byte};
use crate::playback::impulse::effects::glissando_frequency;
use crate::playback::impulse::envelopes::{Shaped, shape};
use crate::playback::impulse::filter::filter_tick;
use crate::playback::impulse::frequency::{RANDOM_WAVE, Slid, slide, wave};
use crate::playback::impulse::notes::{Voice, impulse_sample, instrument};
use crate::playback::impulse::state::PAN_CENTER;
use crate::playback::impulse::tables::{
    FINE_LINEAR_SLIDE_DOWN, FINE_LINEAR_SLIDE_UP, LINEAR_SLIDE_DOWN, LINEAR_SLIDE_UP,
};
use crate::playback::voice::{RampContext, ramp_frames_of};

#[derive(Debug, Clone, Copy)]
pub(super) struct Mix {
    pub(super) sample_rate: f64,
    pub(super) row_first: bool,
    pub(super) within: u32,
    // 0..=256.
    pub(super) global_volume: u16,
    pub(super) mix_volume: u8,
    pub(super) gain: f64,
    pub(super) frames: u32,
    pub(super) ramp: RampContext,
}

fn arpeggio(frequency: i64, parameter: u8, within: u32) -> i64 {
    let semitones = match within % 3 {
        1 => parameter >> 4,
        2 => parameter & 0x0f,
        _ => return frequency,
    };
    let up = LINEAR_SLIDE_UP
        .get(usize::from(semitones) * 16)
        .copied()
        .map_or(65_536, i64::from);
    frequency.saturating_mul(up).saturating_add(32_768) / 65_536
}

// Advances vibrato position before evaluating wave.
fn vibrato(voice: &mut Voice<'_>, frequency: i64, row_first: bool) -> i64 {
    let advance = !row_first || !voice.switches.old_effects;
    if advance {
        voice.state.vibrato_position = voice
            .state
            .vibrato_position
            .wrapping_add(voice.state.vibrato_speed.wrapping_mul(4));
    }
    let shape = wave(
        voice.state.vibrato_wave,
        voice.state.vibrato_position,
        voice.seed,
    );
    let depth = i32::from(voice.state.vibrato_depth);
    let amount = if voice.switches.old_effects {
        -shape * depth / 32
    } else {
        shape * depth / 64
    };
    match slide(frequency, amount, voice.switches.linear_slides) {
        Slid::To(bent) => bent,
        Slid::PastTop => {
            voice.state.frequency = 0;
            voice.cut();
            0
        }
    }
}

fn tremor_mutes(voice: &mut Voice<'_>) -> bool {
    let (on, off) = (voice.state.tremor >> 4, voice.state.tremor & 0x0f);
    let count = voice.state.tremor_count;
    voice.state.tremor_count = match count {
        0x80 => 0xc0 | on,
        0xc0 => 0x80 | off,
        _ => count.wrapping_sub(1),
    };
    voice.state.tremor_count & 0xc0 == 0x80
}

fn fade(voice: &mut Voice<'_>, instrument: Option<&ImpulseInstrument>, level: i64) -> i64 {
    if !voice.state.note_fade {
        return level;
    }
    let Some(found) = instrument else {
        voice.state.fade_volume = 0;
        return 0;
    };
    let step = u32::from(found.parts().fadeout) * 64;
    if step != 0 {
        voice.state.fade_volume = voice.state.fade_volume.saturating_sub(step);
        level * i64::from(voice.state.fade_volume) / 65_536
    } else if voice.state.fade_volume == 0 {
        0
    } else {
        level
    }
}

// IT runs vibrato twice per tick when volume-column `hx` meets `H`/`K`/`U`.
fn doubled_vibrato(cell: [u8; CELL_BYTES]) -> Option<u8> {
    let [_, _, volume_word, command, _] = cell;
    match (volume_byte(volume_word), letter(command)) {
        (Some(byte @ 203..=212), b'H' | b'K' | b'U') => Some(byte - 203),
        _ => None,
    }
}

// `bend` in 16ths of a semitone (truncated).
fn bent(frequency: i64, bend: i64) -> i64 {
    let steps = usize::try_from(bend.unsigned_abs().min(255)).unwrap_or(255);
    let table = if bend < 0 {
        &LINEAR_SLIDE_DOWN
    } else {
        &LINEAR_SLIDE_UP
    };
    let ratio = table.get(steps).copied().map_or(65_536, i64::from);
    frequency.saturating_mul(ratio) / 65_536
}

// Returns 14-bit volume (`0..=16384`) after tremolo, tremor, envelope, and fade.
fn volume_of(
    voice: &mut Voice<'_>,
    instrument: Option<&ImpulseInstrument>,
    shaped: Shaped,
    row_first: bool,
) -> i64 {
    let mut volume = i64::from(voice.state.volume);
    if voice.state.tremolo_row {
        let shape = wave(
            voice.state.tremolo_wave,
            voice.state.tremolo_position,
            voice.seed,
        );
        volume += i64::from(shape * i32::from(voice.state.tremolo_depth) / 32);
        if !(row_first && voice.switches.old_effects) {
            voice.state.tremolo_position = voice
                .state
                .tremolo_position
                .wrapping_add(voice.state.tremolo_speed.wrapping_mul(4));
        }
    }
    if letter(voice.state.command) == b'I' && tremor_mutes(voice) {
        volume = 0;
        voice.state.quick_ramp = true;
    }
    let mut level = if shaped.cut {
        0
    } else {
        volume.clamp(0, 256) * 64
    };
    if let Some(factor) = shaped.volume {
        level = level * factor.clamp(0, 512) / 256;
    }
    fade(voice, instrument, level)
}

fn panbrello(voice: &mut Voice<'_>, pan: i64) -> i64 {
    let mut offset = i32::from(voice.state.panbrello_offset);
    if letter(voice.state.command) == b'Y' {
        let position = voice.state.panbrello_position;
        offset = wave(voice.state.panbrello_wave, position, voice.seed);
        if voice.state.panbrello_wave == RANDOM_WAVE {
            if position == 0 || position >= voice.state.panbrello_speed {
                voice.state.panbrello_position = 0;
                voice.state.panbrello_random = i8::try_from(offset).unwrap_or(0);
            }
            voice.state.panbrello_position = voice.state.panbrello_position.wrapping_add(1);
            offset = i32::from(voice.state.panbrello_random);
        } else {
            voice.state.panbrello_position = position.wrapping_add(voice.state.panbrello_speed);
        }
        voice.state.panbrello_offset = i16::try_from(offset).unwrap_or(0);
    }
    if offset == 0 {
        return pan;
    }
    let moved = (offset * i32::from(voice.state.panbrello_depth) + 2) / 8;
    (pan + i64::from(moved)).clamp(0, 256)
}

fn pan_of(voice: &mut Voice<'_>, shaped: Shaped) -> i64 {
    let pan = (i64::from(voice.state.pan) + i64::from(voice.state.pan_swing)).clamp(0, 256);
    let pan = shaped.pan.map_or(pan, |swing| {
        let room = if pan >= 128 { 256 - pan } else { pan };
        (pan + swing * room / 32).clamp(0, 256)
    });
    let pan = panbrello(voice, pan);
    if voice.state.surround {
        i64::from(PAN_CENTER)
    } else {
        pan
    }
}

// `steps` in 64ths of a semitone; returns frequency in 16ths of a Hz (matching libopenmpt).
fn finely_bent(frequency: i64, steps: i32) -> i64 {
    let scaled = frequency.saturating_mul(256);
    let size = usize::try_from(steps.unsigned_abs()).unwrap_or(0);
    let (coarse, fine) = if steps < 0 {
        (&LINEAR_SLIDE_DOWN, &FINE_LINEAR_SLIDE_DOWN)
    } else {
        (&LINEAR_SLIDE_UP, &FINE_LINEAR_SLIDE_UP)
    };
    let part = |ratio: Option<&u32>| {
        scaled.saturating_mul(ratio.copied().map_or(65_536, i64::from)) / 65_536 - scaled
    };
    let mut delta = part(coarse.get(size / 4));
    if size % 4 != 0 {
        delta += part(fine.get(size % 4));
    }
    (scaled + delta) / 16
}

// Returns frequency in 16ths of a Hz.
fn auto_vibrato(voice: &mut Voice<'_>, frequency: i64) -> i64 {
    let Some(vibrato) = impulse_sample(voice.module, voice.state.sample)
        .map(|sample| sample.parts().auto_vibrato)
        .filter(|vibrato| vibrato.depth != 0 && vibrato.speed != 0)
    else {
        return frequency.saturating_mul(16);
    };
    let position = voice.state.auto_vibrato_position;
    let depth = (u32::from(voice.state.auto_vibrato_depth) + u32::from(vibrato.rate))
        .min(u32::from(vibrato.depth) * 256);
    voice.state.auto_vibrato_depth = u16::try_from(depth).unwrap_or(u16::MAX);
    voice.state.auto_vibrato_position = position.wrapping_add(vibrato.speed);
    let shape = match vibrato.wave {
        ImpulseVibratoWave::Sine => wave(0, position, voice.seed),
        ImpulseVibratoWave::RampDown => wave(1, position, voice.seed),
        ImpulseVibratoWave::Square => wave(2, position, voice.seed),
        ImpulseVibratoWave::Random => wave(RANDOM_WAVE, position, voice.seed),
        ImpulseVibratoWave::RampUp => (i32::from(position) + 1) / 2 - 64,
    };
    finely_bent(
        frequency,
        shape * i32::try_from(depth / 256).unwrap_or(0) / 64,
    )
}

fn frequency_of(voice: &mut Voice<'_>, mix: Mix, shaped: Shaped, cell: [u8; CELL_BYTES]) -> i64 {
    let mut frequency = voice.state.frequency;
    if voice.state.glissando && voice.state.portamento {
        frequency = glissando_frequency(frequency, voice.state.c5_speed);
    }
    if letter(voice.state.command) == b'J' {
        frequency = arpeggio(frequency, voice.state.arpeggio, mix.within);
    }
    if let Some(bend) = shaped.pitch {
        frequency = bent(frequency, bend);
    }
    if let Some(depth) = doubled_vibrato(cell) {
        if depth != 0 {
            voice.state.vibrato_depth = depth * 4;
        }
        voice.state.vibrato_row = true;
        frequency = vibrato(voice, frequency, mix.row_first);
    }
    if voice.state.vibrato_row {
        frequency = vibrato(voice, frequency, mix.row_first);
    }
    frequency
}

pub(super) fn update(voice: &mut Voice<'_>, mix: Mix, cell: [u8; CELL_BYTES]) {
    voice.state.handed_off = false;
    let current = instrument(voice.module, voice.state.instrument);
    // Check target gains + `ramp_frames` rather than current gain, since ramp steps may not sum to exact 0.0.
    let silent = f64_eq(voice.channel.gain_target_left, 0.0)
        && f64_eq(voice.channel.gain_target_right, 0.0)
        && voice.channel.ramp_frames <= 0;
    if voice.state.note_fade && voice.state.fade_volume == 0 && silent {
        voice.channel.active = false;
    }
    let playing = voice.moving();
    let shaped = current
        .filter(|_| playing)
        .map_or_else(Shaped::default, |found| shape(voice, found));
    let (level, pan) = if playing {
        let level = volume_of(voice, current, shaped, mix.row_first);
        (level, pan_of(voice, shaped))
    } else {
        (0, i64::from(PAN_CENTER))
    };
    filter_tick(
        voice,
        current,
        mix.sample_rate,
        mix.row_first,
        cell,
        shaped.filter,
    );
    let frequency = frequency_of(voice, mix, shaped, cell);
    let sixteenths = if voice.moving() {
        auto_vibrato(voice, frequency)
    } else {
        frequency.saturating_mul(16)
    };
    let moving = voice.moving() && frequency > 0;
    voice.channel.step = if moving && mix.sample_rate > 0.0 {
        f64::from(u32::try_from(sixteenths).unwrap_or(u32::MAX)) / 16.0 / mix.sample_rate
    } else {
        0.0
    };
    let instrument_volume = (i64::from(voice.state.instrument_volume)
        + i64::from(voice.state.volume_swing))
    .clamp(0, 64);
    let real = if moving && !voice.state.disabled {
        level * 256 * i64::from(voice.state.channel_volume) * instrument_volume / (1 << 20)
    } else {
        0
    };
    voice.state.real_volume = u16::try_from(real).unwrap_or(u16::MAX);
    let unit = f64::from(u32::try_from(real).unwrap_or(0)) / 16_384.0;
    let gain = if voice.channel.muted {
        0.0
    } else {
        unit * f64::from(mix.mix_volume) / 128.0 * f64::from(mix.global_volume) / 256.0 * mix.gain
    };
    let right_share = f64::from(u32::try_from(pan).unwrap_or(128)) / 256.0;
    let left = gain * (1.0 - right_share);
    let right = if voice.state.surround {
        -gain * right_share
    } else {
        gain * right_share
    };
    voice.channel.surround = voice.state.surround;
    voice.channel.level = unit;
    voice.channel.pan = min_nan(f64::from(u32::try_from(pan).unwrap_or(128)), 255.0);
    voice.channel.quick_ramp = voice.state.quick_ramp;
    voice.state.quick_ramp = false;
    let ramp_frames = ramp_frames_of(mix.ramp, voice.channel, left, right, mix.frames);
    let frames = f64::from(ramp_frames);
    voice.channel.gain_step_left = (left - voice.channel.gain_left) / frames;
    voice.channel.gain_step_right = (right - voice.channel.gain_right) / frames;
    voice.channel.ramp_frames = ramp_frames;
    voice.channel.gain_target_left = left;
    voice.channel.gain_target_right = right;
    voice.channel.quick_ramp = false;
    voice.state.released = voice.state.key_off;
}
