use crate::model::ImpulseExtensions;
use crate::playback::impulse::context::{Song, Tick, letter};
use crate::playback::impulse::effects_s::extended;
use crate::playback::impulse::frequency::{LAST_NOTE, Slid, slide};
use crate::playback::impulse::nna::{Pool, cut_to_pool};
use crate::playback::impulse::notes::{Voice, active_length, is_real};
use crate::playback::impulse::tables::VOLUME_COLUMN_PORTA;
use crate::playback::skip::active_loop;

const MOST_TEMPO: f64 = 255.0;
const LEAST_TEMPO: f64 = 32.0;

fn slide_frequency(voice: &mut Voice<'_>, amount: i32) {
    match slide(voice.state.frequency, amount, voice.switches.linear_slides) {
        Slid::To(frequency) => voice.state.frequency = frequency,
        Slid::PastTop => {
            voice.state.frequency = 0;
            voice.cut();
        }
    }
}

fn recalled(memory: &mut u8, parameter: u8) -> u8 {
    if parameter == 0 {
        *memory
    } else {
        *memory = parameter;
        parameter
    }
}

fn volume_slide(voice: &mut Voice<'_>, parameter: u8, channel_first: bool) {
    let parameter = recalled(&mut voice.state.volume_slide, parameter);
    // `D0F` and `DF0` slide every tick (including tick 0), unlike `N`/`P`/`W`.
    let step = match parameter {
        0x0f => -15,
        0xf0 => 15,
        _ => row_slide(parameter, channel_first),
    };
    if step != 0 {
        let moved = i32::from(voice.state.volume) + step * 4;
        voice.state.volume = u16::try_from(moved.clamp(0, 256)).unwrap_or(0);
    }
}

fn portamento(voice: &mut Voice<'_>, parameter: u8, channel_first: bool, up: bool) {
    let parameter = recalled(&mut voice.state.porta, parameter);
    let sign = if up { 1 } else { -1 };
    let fine = i32::from(parameter & 0x0f);
    match parameter {
        0xf1..=0xff if channel_first && voice.state.frequency != 0 => {
            slide_frequency(voice, sign * 4 * fine);
        }
        0xe1..=0xef if channel_first && voice.state.frequency != 0 => {
            slide_frequency(voice, sign * fine);
        }
        0xe0..=0xff => {}
        _ if !channel_first => slide_frequency(voice, sign * 4 * i32::from(parameter)),
        _ => {}
    }
}

fn tone_portamento(voice: &mut Voice<'_>, parameter: u8, channel_first: bool) {
    voice.state.portamento = true;
    let mut speed = parameter;
    if !voice.switches.compatible_gxx {
        speed = recalled(&mut voice.state.porta, speed);
    }
    let speed = recalled(&mut voice.state.porta_slide, speed);
    let (frequency, target) = (voice.state.frequency, voice.state.porta_target);
    if channel_first || frequency == 0 || target == 0 {
        // Clear `porta_target` on any tick (including tick 0) if already at target (libopenmpt `TonePortamento`).
        if frequency == target {
            voice.state.porta_target = 0;
        }
        return;
    }
    let amount = 4 * i32::from(speed);
    if frequency < target {
        voice.state.frequency = match slide(frequency, amount, voice.switches.linear_slides) {
            Slid::To(slid) => slid.min(target),
            Slid::PastTop => target,
        };
    } else if frequency > target {
        voice.state.frequency = match slide(frequency, -amount, voice.switches.linear_slides) {
            Slid::To(slid) => slid.max(target),
            Slid::PastTop => target,
        };
    }
    if voice.state.frequency == target {
        voice.state.porta_target = 0;
    }
}

fn vibrato(voice: &mut Voice<'_>, parameter: u8, fine: bool) {
    let (speed, depth) = (parameter >> 4, parameter & 0x0f);
    if speed != 0 {
        voice.state.vibrato_speed = speed;
    }
    if depth != 0 {
        voice.state.vibrato_depth = if fine { depth } else { depth * 4 };
    }
    voice.state.vibrato_row = true;
}

fn row_slide(parameter: u8, row_first: bool) -> i32 {
    let (up, down) = (i32::from(parameter >> 4), i32::from(parameter & 0x0f));
    match (up, down) {
        (1..=15, 15) => i32::from(row_first) * up,
        (15, 1..=15) => -i32::from(row_first) * down,
        (1..=15, 1..=15) => 0,
        (0, _) => -i32::from(!row_first) * down,
        _ => i32::from(!row_first) * up,
    }
}

fn retrigger(voice: &mut Voice<'_>, pool: &mut Pool<'_>, parameter: u8, tick: Tick, cell: [u8; 5]) {
    let stored = recalled(&mut voice.state.retrig, parameter);
    let interval = stored & 0x0f;
    if tick.absolute == 0 && cell[0] != 0 {
        voice.state.retrig_count = interval;
        return;
    }
    if voice.state.retrig_count > 1 {
        voice.state.retrig_count -= 1;
        return;
    }
    voice.state.retrig_count = interval;
    if !voice.has_length() {
        return;
    }
    let volume = i32::from(voice.state.volume);
    let changed = match stored >> 4 {
        change @ 1..=5 => volume - (1 << (change - 1)) * 4,
        6 => volume * 10 / 16,
        7 => volume / 2,
        change @ 9..=13 => volume + (1 << (change - 9)) * 4,
        14 => volume * 24 / 16,
        15 => volume * 2,
        _ => volume,
    };
    // Move playing voice to NNA pool and re-enter via portamento to preserve pitch/envelopes/fade (libopenmpt `RetrigNote`).
    let note = voice.state.new_note;
    if is_real(note) {
        cut_to_pool(voice, pool);
    }
    voice.state.volume = u16::try_from(changed.clamp(0, 256)).unwrap_or(0);
    voice.state.quick_ramp |= stored >> 4 != 0;
    voice.channel.position = 0.0;
    voice.channel.direction = crate::playback::channel::Direction::Forward;
    voice.note_change(note, true, cell[1]);
    voice.channel.triggered_at = Some(voice.frames);
}

// `Oxx` + `SAx`: no-op beside an unkeyed/empty note (libopenmpt `empty_sample_offset.it`).
fn sample_offset(voice: &mut Voice<'_>, parameter: u8, cell_note: u8) {
    if parameter != 0 {
        voice.state.offset = u32::from(parameter) << 8;
    }
    if !is_real(cell_note) || !voice.has_length() || !voice.keyed(cell_note) {
        return;
    }
    let offset = f64::from(voice.state.offset) + f64::from(voice.state.high_offset) * 65_536.0;
    let length = voice.channel.sample(voice.module).map_or(0.0, |sample| {
        active_length(sample, active_loop(voice.channel, sample))
    });
    voice.channel.position = if offset < length {
        offset
    } else if voice.switches.old_effects {
        length
    } else {
        0.0
    };
}

// IT `CommandT` bounds each slide one-sided (down >= 32, up <= 255); OpenMPT clamps both sides.
fn tempo(voice: &mut Voice<'_>, song: &mut Song<'_>, parameter: u8, row_first: bool) {
    let parameter = recalled(&mut voice.state.tempo, parameter);
    let openmpt = matches!(
        voice.module.rules().impulse_extensions,
        ImpulseExtensions::Openmpt
    );
    match parameter {
        0x20..=0xff if row_first => *song.tempo = f64::from(parameter),
        0x00..=0x0f if !row_first => {
            let slid = *song.tempo - f64::from(parameter);
            *song.tempo = if openmpt {
                slid.clamp(LEAST_TEMPO, MOST_TEMPO)
            } else {
                slid.max(LEAST_TEMPO)
            };
        }
        0x10..=0x1f if !row_first => {
            let slid = *song.tempo + f64::from(parameter & 0x0f);
            *song.tempo = if openmpt {
                slid.clamp(LEAST_TEMPO, MOST_TEMPO)
            } else {
                slid.min(MOST_TEMPO)
            };
        }
        _ => {}
    }
}

// `once` gates `a`/`b` fine volume slides so pattern-delay repetitions do not re-apply them.
pub(super) fn volume_column_slides(
    voice: &mut Voice<'_>,
    volume: Option<u8>,
    channel_first: bool,
    once: bool,
) {
    let Some(byte) = volume else {
        return;
    };
    let fine = |voice: &mut Voice<'_>, base: u8, sign: i32| {
        let amount = recalled(&mut voice.state.volume_column, byte - base);
        if channel_first {
            let moved = i32::from(voice.state.volume) + sign * i32::from(amount) * 4;
            voice.state.volume = u16::try_from(moved.clamp(0, 256)).unwrap_or(0);
        }
    };
    match byte {
        65..=74 if once => fine(voice, 65, 1),
        75..=84 if once => fine(voice, 75, -1),
        85..=104 => {
            let (base, up) = if byte < 95 { (85, true) } else { (95, false) };
            let amount = recalled(&mut voice.state.volume_column, byte - base);
            if amount != 0 {
                volume_slide(voice, if up { amount << 4 } else { amount }, channel_first);
            }
        }
        105..=124 => {
            let (base, up) = if byte < 115 {
                (105, false)
            } else {
                (115, true)
            };
            let amount = byte - base;
            let slid = if amount == 0 {
                voice.state.porta
            } else {
                voice.state.porta = amount * 4;
                amount * 4
            };
            if !channel_first {
                let sign = if up { 1 } else { -1 };
                slide_frequency(voice, sign * 4 * i32::from(slid));
            }
        }
        193..=202 => {
            let speed = VOLUME_COLUMN_PORTA
                .get(usize::from(byte - 193))
                .copied()
                .unwrap_or(0);
            tone_portamento(voice, speed, channel_first);
        }
        203..=212 => {
            if byte > 203 {
                voice.state.vibrato_depth = (byte - 203) * 4;
            }
            voice.state.vibrato_row = true;
        }
        _ => {}
    }
}

pub(super) fn effect_column(
    voice: &mut Voice<'_>,
    song: &mut Song<'_>,
    cell: [u8; 5],
    tick: Tick,
    channel_first: bool,
    triggers: bool,
) {
    let [cell_note, _, _, command, parameter] = cell;
    let row_first = tick.row_first();
    match letter(command) {
        b'A' if row_first && parameter != 0 => *song.speed = u32::from(parameter),
        b'B' if row_first => {
            song.navigation.order = Some(parameter);
            song.navigation.loop_row = None;
        }
        b'C' if row_first => song.navigation.row = Some(parameter),
        b'D' => volume_slide(voice, parameter, channel_first),
        b'E' => portamento(voice, parameter, channel_first, false),
        b'F' => portamento(voice, parameter, channel_first, true),
        b'G' => tone_portamento(voice, parameter, channel_first),
        b'H' => vibrato(voice, parameter, false),
        b'I' => {
            if row_first && parameter != 0 {
                voice.state.tremor = if voice.switches.old_effects {
                    parameter
                } else {
                    ((parameter >> 4).saturating_sub(1) << 4) | (parameter & 0x0f).saturating_sub(1)
                };
            }
            if row_first {
                voice.state.tremor_count |= 0x80;
            }
            voice.state.command = command;
        }
        b'J' => {
            if tick.absolute == 0 && parameter != 0 {
                voice.state.arpeggio = parameter;
            }
            voice.state.command = command;
        }
        b'K' => {
            vibrato(voice, 0, false);
            volume_slide(voice, parameter, channel_first);
        }
        b'L' => {
            tone_portamento(voice, 0, channel_first);
            volume_slide(voice, parameter, channel_first);
        }
        b'M' if row_first && parameter <= 0x40 => {
            voice.state.channel_volume = parameter;
            voice.state.quick_ramp = true;
        }
        b'N' => {
            let parameter = recalled(&mut voice.state.channel_volume_slide, parameter);
            let moved = i32::from(voice.state.channel_volume) + row_slide(parameter, row_first);
            voice.state.channel_volume = u8::try_from(moved.clamp(0, 64)).unwrap_or(0);
        }
        b'O' if triggers => sample_offset(voice, parameter, cell_note),
        b'P' => {
            let parameter = recalled(&mut voice.state.pan_slide, parameter);
            let step = -row_slide(parameter, row_first);
            if step != 0 {
                let moved = i32::from(voice.state.pan) + step * 4;
                voice.state.pan = u16::try_from(moved.clamp(0, 256)).unwrap_or(128);
                voice.state.restore_pan = None;
            }
        }
        b'Q' => retrigger(voice, &mut song.pool, parameter, tick, cell),
        b'R' => {
            let (speed, depth) = (parameter >> 4, parameter & 0x0f);
            if speed != 0 {
                voice.state.tremolo_speed = speed;
            }
            if depth != 0 {
                voice.state.tremolo_depth = depth * 4;
            }
            voice.state.tremolo_row = true;
        }
        b'S' => extended(voice, song, parameter, tick),
        b'T' => tempo(voice, song, parameter, row_first),
        b'U' => vibrato(voice, parameter, true),
        b'V' if row_first && parameter <= 0x80 => *song.global_volume = u16::from(parameter) * 2,
        b'W' => {
            let parameter = recalled(&mut voice.state.global_volume_slide, parameter);
            let moved = i32::from(*song.global_volume) + row_slide(parameter, row_first) * 2;
            *song.global_volume = u16::try_from(moved.clamp(0, 256)).unwrap_or(0);
        }
        b'X' if row_first => voice.set_pan(u16::from(parameter)),
        b'Y' => {
            let (speed, depth) = (parameter >> 4, parameter & 0x0f);
            if speed != 0 {
                voice.state.panbrello_speed = speed;
            }
            if depth != 0 {
                voice.state.panbrello_depth = depth;
            }
            voice.state.command = command;
        }
        _ => {}
    }
}

pub(super) fn glissando_frequency(frequency: i64, c5_speed: u32) -> i64 {
    (1..=LAST_NOTE)
        .map(|note| crate::playback::impulse::frequency::note_frequency(note, c5_speed))
        .find(|&note_frequency| note_frequency >= frequency)
        .unwrap_or(frequency)
}
