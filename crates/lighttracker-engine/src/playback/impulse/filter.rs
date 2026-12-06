use core::f64::consts::PI;

use crate::math::{max_nan, min_nan, pow};
use crate::model::{CELL_BYTES, FilterMacro, ImpulseFilterRule, ImpulseInstrument};
use crate::playback::impulse::context::letter;
use crate::playback::impulse::notes::Voice;
use crate::playback::impulse::state::OPEN_CUTOFF;

const UNBENT: i64 = 256;

// IT bypasses open filter (cutoff >= 254, res == 0); ModPlug/ModPlugExtended still compute `Snd_flt.cpp` coefficients when explicitly engaged.
fn set_up(voice: &mut Voice<'_>, rate: f64, bend: i64, reset: bool, open_may_filter: bool) {
    let filter_rule = voice.module.rules().impulse_filter;
    let cutoff = i64::from(voice.state.cutoff.min(OPEN_CUTOFF));
    let resonance = i32::from(voice.state.resonance.min(OPEN_CUTOFF));
    let scaled = cutoff * (bend.clamp(-256, 256) + 256);
    let filter = &mut voice.channel.filter;
    let bypass_open = match filter_rule {
        ImpulseFilterRule::ImpulseTracker => true,
        ImpulseFilterRule::ModPlug | ImpulseFilterRule::ModPlugExtended => !open_may_filter,
    };
    if resonance == 0 && scaled / 256 >= 254 && bypass_open {
        if voice.state.triggered {
            filter.on = false;
        }
        return;
    }
    let damping = pow(10.0, f64::from(-resonance) * (24.0 / 128.0 / 20.0));
    let octave_divisor = match filter_rule {
        ImpulseFilterRule::ImpulseTracker | ImpulseFilterRule::ModPlug => 24.0 * 512.0,
        ImpulseFilterRule::ModPlugExtended => 20.0 * 512.0,
    };
    let octaves = f64::from(i32::try_from(scaled).unwrap_or(0)) / octave_divisor;
    let frequency = min_nan(
        min_nan(max_nan(110.0 * pow(2.0, 0.25 + octaves), 120.0), 20_000.0),
        rate * 0.5,
    );
    let (d, e) = match filter_rule {
        ImpulseFilterRule::ImpulseTracker => {
            let ratio = rate / (frequency * (2.0 * PI));
            (damping * ratio + damping - 1.0, ratio * ratio)
        }
        ImpulseFilterRule::ModPlug | ImpulseFilterRule::ModPlugExtended => {
            let r = (frequency * (2.0 * PI)) / rate;
            let inner = min_nan((1.0 - 2.0 * damping) * r, 2.0);
            ((2.0 * damping - inner) / r, 1.0 / (r * r))
        }
    };
    filter.a0 = 1.0 / (1.0 + d + e);
    filter.b0 = (d + e + e) / (1.0 + d + e);
    filter.b1 = -e / (1.0 + d + e);
    filter.on = true;
    if reset {
        filter.left = [0.0; 2];
        filter.right = [0.0; 2];
    }
}

fn play_macro(voice: &mut Voice<'_>, rate: f64, parameter: u8) {
    let Some(macros) = voice.module.impulse().map(|impulse| &impulse.song().macros) else {
        return;
    };
    let found = parameter.checked_sub(0x80).map_or_else(
        || {
            macros
                .parametered
                .get(usize::from(voice.state.active_macro))
        },
        |fixed| macros.fixed.get(usize::from(fixed)),
    );
    let Some(&Some(setting)) = found else {
        return;
    };
    let value = |own: Option<u8>| own.unwrap_or(parameter & 0x7f);
    match setting {
        FilterMacro::Cutoff(own) => voice.state.cutoff = value(own),
        FilterMacro::Resonance(own) => voice.state.resonance = value(own),
    }
    let reset = !voice.channel.filter.on;
    set_up(voice, rate, UNBENT, reset, true);
}

// Order matches libopenmpt `ReadNote`: new-note setup -> tick-0 `Zxx` macro -> filter envelope bend.
pub(super) fn filter_tick(
    voice: &mut Voice<'_>,
    instrument: Option<&ImpulseInstrument>,
    rate: f64,
    row_first: bool,
    cell: [u8; CELL_BYTES],
    bend: Option<i64>,
) {
    if voice.state.triggered {
        let mut has_inst_filter = false;
        if let Some(found) = instrument {
            let parts = found.parts();
            has_inst_filter = parts.filter_cutoff.is_some() || parts.filter_resonance.is_some();
            voice.state.cutoff = parts.filter_cutoff.unwrap_or(voice.state.cutoff);
            voice.state.resonance = parts.filter_resonance.unwrap_or(voice.state.resonance);
        }
        set_up(voice, rate, UNBENT, true, has_inst_filter);
    }
    let [_, _, _, command, parameter] = cell;
    if row_first && letter(command) == b'Z' {
        play_macro(voice, rate, parameter);
    }
    if let Some(bend) = bend {
        let reset = !voice.channel.filter.on;
        set_up(voice, rate, bend, reset, true);
    }
    voice.state.triggered = false;
}
