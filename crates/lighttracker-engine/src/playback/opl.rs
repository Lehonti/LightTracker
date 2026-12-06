use crate::convert::f64_to_i32_wrapping;
use crate::math::{round_half_up, trunc};
use crate::model::OPL_MULT2;
use crate::playback::opl_tables::{OPL_KSL_BASE, OplTables};

// YM3812 / YMF262 native synthesis clock (Hz).
const OPL_RATE: u32 = 49_716;

const OPL_ENV_SILENT: i32 = 511;

// Combined attenuation ceiling in 0.1875 dB steps.
const OPL_ATTEN_SILENT: i32 = 1023;

// Single-operator full-scale peak ahead of `MASTER_GAIN` (`0.352 * 0.4 = 0.1408`).
const OPL_OPERATOR_PEAK: f64 = 0.352;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum OplStage {
    Off = 0,
    Attack = 1,
    Decay = 2,
    Sustain = 3,
    Release = 4,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OplVoice {
    pub pristine: bool,
    pub active: bool,
    pub key_on: bool,
    pub mod_am: bool,
    pub mod_vib: bool,
    pub mod_egt: bool,
    pub mod_ksr: bool,
    pub mod_mult2: i32,
    pub mod_ksl: i32,
    pub mod_tl: i32,
    pub mod_ar: i32,
    pub mod_dr: i32,
    pub mod_sl: i32,
    pub mod_rr: i32,
    pub mod_ws: u8,
    pub car_am: bool,
    pub car_vib: bool,
    pub car_egt: bool,
    pub car_ksr: bool,
    pub car_mult2: i32,
    pub car_ksl: i32,
    pub car_tl: i32,
    pub car_ar: i32,
    pub car_dr: i32,
    pub car_sl: i32,
    pub car_rr: i32,
    pub car_ws: u8,
    pub fb: i32,
    pub additive: bool,
    pub mod_phase: i32,
    pub car_phase: i32,
    pub mod_env: i32,
    pub car_env: i32,
    pub mod_stage: OplStage,
    pub car_stage: OplStage,
    pub mod_counter: i32,
    pub car_counter: i32,
    pub fb0: f64,
    pub fb1: f64,
    pub lfo_counter: i32,
    pub prev_sample: f64,
    pub curr_sample: f64,
    pub resample_phase: f64,
}

impl Default for OplVoice {
    fn default() -> Self {
        create_opl_voice()
    }
}

pub type OplSnapshot = OplVoice;

const IDLE_OPL_SNAPSHOT: OplSnapshot = create_opl_voice();

#[must_use]
pub const fn create_opl_voice() -> OplVoice {
    OplVoice {
        pristine: true,
        active: false,
        key_on: false,
        mod_am: false,
        mod_vib: false,
        mod_egt: false,
        mod_ksr: false,
        mod_mult2: 2,
        mod_ksl: 0,
        mod_tl: 63,
        mod_ar: 0,
        mod_dr: 0,
        mod_sl: OPL_ENV_SILENT,
        mod_rr: 0,
        mod_ws: 0,
        car_am: false,
        car_vib: false,
        car_egt: false,
        car_ksr: false,
        car_mult2: 2,
        car_ksl: 0,
        car_tl: 63,
        car_ar: 0,
        car_dr: 0,
        car_sl: OPL_ENV_SILENT,
        car_rr: 0,
        car_ws: 0,
        fb: 0,
        additive: false,
        mod_phase: 0,
        car_phase: 0,
        mod_env: OPL_ENV_SILENT,
        car_env: OPL_ENV_SILENT,
        mod_stage: OplStage::Off,
        car_stage: OplStage::Off,
        mod_counter: 0,
        car_counter: 0,
        fb0: 0.0,
        fb1: 0.0,
        lfo_counter: 0,
        prev_sample: 0.0,
        curr_sample: 0.0,
        resample_phase: 0.0,
    }
}

pub(super) fn reset_opl_voice(voice: &mut OplVoice) {
    if voice.pristine {
        return;
    }
    *voice = create_opl_voice();
}

fn sl_target_of(sl_nibble: u8) -> i32 {
    if sl_nibble == 15 {
        496
    } else {
        i32::from(sl_nibble) << 4
    }
}

/// Loads an 11-byte ST3 AdLib patch (`D00..D0A`) into `voice` and keys it on.
pub fn trigger_opl_patch(voice: &mut OplVoice, patch: &[u8]) {
    let mod_char = patch.first().copied().unwrap_or(0);
    let car_char = patch.get(1).copied().unwrap_or(0);
    let mod_ksl_tl = patch.get(2).copied().unwrap_or(0);
    let car_ksl_tl = patch.get(3).copied().unwrap_or(0);
    let mod_ar_dr = patch.get(4).copied().unwrap_or(0);
    let car_ar_dr = patch.get(5).copied().unwrap_or(0);
    let mod_sl_rr = patch.get(6).copied().unwrap_or(0);
    let car_sl_rr = patch.get(7).copied().unwrap_or(0);
    let mod_wave = patch.get(8).copied().unwrap_or(0);
    let car_wave = patch.get(9).copied().unwrap_or(0);
    let fb_conn = patch.get(10).copied().unwrap_or(0);

    voice.pristine = false;
    voice.active = true;
    voice.key_on = true;

    voice.mod_am = (mod_char & 0x80) != 0;
    voice.mod_vib = (mod_char & 0x40) != 0;
    voice.mod_egt = (mod_char & 0x20) != 0;
    voice.mod_ksr = (mod_char & 0x10) != 0;
    voice.mod_mult2 = i32::from(
        OPL_MULT2
            .get(usize::from(mod_char & 0x0f))
            .copied()
            .unwrap_or(2),
    );
    voice.mod_ksl = i32::from((mod_ksl_tl >> 6) & 3);
    voice.mod_tl = i32::from(mod_ksl_tl & 0x3f);
    voice.mod_ar = i32::from((mod_ar_dr >> 4) & 0x0f);
    voice.mod_dr = i32::from(mod_ar_dr & 0x0f);
    voice.mod_sl = sl_target_of((mod_sl_rr >> 4) & 0x0f);
    voice.mod_rr = i32::from(mod_sl_rr & 0x0f);
    voice.mod_ws = mod_wave & 0x07;

    voice.car_am = (car_char & 0x80) != 0;
    voice.car_vib = (car_char & 0x40) != 0;
    voice.car_egt = (car_char & 0x20) != 0;
    voice.car_ksr = (car_char & 0x10) != 0;
    voice.car_mult2 = i32::from(
        OPL_MULT2
            .get(usize::from(car_char & 0x0f))
            .copied()
            .unwrap_or(2),
    );
    voice.car_ksl = i32::from((car_ksl_tl >> 6) & 3);
    voice.car_tl = i32::from(car_ksl_tl & 0x3f);
    voice.car_ar = i32::from((car_ar_dr >> 4) & 0x0f);
    voice.car_dr = i32::from(car_ar_dr & 0x0f);
    voice.car_sl = sl_target_of((car_sl_rr >> 4) & 0x0f);
    voice.car_rr = i32::from(car_sl_rr & 0x0f);
    voice.car_ws = car_wave & 0x07;

    voice.fb = i32::from((fb_conn >> 1) & 0x07);
    voice.additive = (fb_conn & 0x01) != 0;

    voice.mod_phase = 0;
    voice.car_phase = 0;
    voice.mod_env = OPL_ENV_SILENT;
    voice.car_env = OPL_ENV_SILENT;
    voice.mod_stage = OplStage::Attack;
    voice.car_stage = OplStage::Attack;
    voice.mod_counter = 0;
    voice.car_counter = 0;
    voice.fb0 = 0.0;
    voice.fb1 = 0.0;
    voice.prev_sample = 0.0;
    voice.curr_sample = 0.0;
    voice.resample_phase = 0.0;
}

pub fn release_opl_voice(voice: &mut OplVoice) {
    voice.key_on = false;
    if voice.mod_stage != OplStage::Off {
        voice.mod_stage = OplStage::Release;
    }
    if voice.car_stage != OplStage::Off {
        voice.car_stage = OplStage::Release;
    }
}

/// Snapshots `voice`, canonicalizing pristine voices to idle.
#[must_use]
pub const fn snapshot_opl(voice: &OplVoice) -> OplSnapshot {
    if voice.pristine {
        IDLE_OPL_SNAPSHOT
    } else {
        *voice
    }
}

pub fn restore_opl_into(voice: &mut OplVoice, snapshot: &OplSnapshot) {
    if snapshot.pristine {
        reset_opl_voice(voice);
        return;
    }
    *voice = *snapshot;
    voice.pristine = false;
}

fn ksl_atten_of(ksl: i32, block: i32, fnum: i32) -> i32 {
    if ksl == 0 {
        return 0;
    }
    let idx = usize::try_from((fnum >> 6) & 15).unwrap_or(0);
    let raw = OPL_KSL_BASE.get(idx).copied().unwrap_or(0) - ((8 - block) << 3);
    if raw <= 0 {
        return 0;
    }
    if ksl == 2 {
        raw
    } else if ksl == 1 {
        raw << 1
    } else {
        raw << 2
    }
}

fn effective_tl_of(raw_tl: i32, scaled_by_volume: bool, volume: f64) -> i32 {
    if !scaled_by_volume {
        return raw_tl;
    }
    if !volume.is_finite() || volume <= 0.0 {
        return 63;
    }
    let clamped = if volume > 64.0 { 64.0 } else { volume };
    let scaled = round_half_up(((63.0 - f64::from(raw_tl)) * clamped) / 64.0);
    63 - f64_to_i32_wrapping(scaled)
}

const fn vib_delta_of(fnum: i32, lfo_counter: i32) -> i32 {
    let top = (fnum >> 7) & 7;
    let step = (lfo_counter >> 10) & 7;
    let mag = match step & 3 {
        1 | 3 => top >> 1,
        2 => top,
        _ => 0,
    };
    if (step & 4) != 0 { -mag } else { mag }
}

const fn am_atten_of(lfo_counter: i32) -> i32 {
    let cycle = (lfo_counter >> 6) % 210;
    let tri = if cycle < 105 { cycle } else { 210 - cycle };
    tri >> 4
}

#[derive(Clone, Copy)]
struct OperatorEnvParams {
    ksr: bool,
    egt: bool,
    ar: i32,
    dr: i32,
    sl: i32,
    rr: i32,
}

fn shift_by_eff(eff: i32) -> i32 {
    let shift = u32::try_from((eff >> 2) & 31).unwrap_or(0);
    4_i32.wrapping_add(eff & 3).wrapping_shl(shift)
}

fn step_operator_env(
    stage: &mut OplStage,
    env: &mut i32,
    counter: &mut i32,
    key_on: bool,
    ksv: i32,
    params: OperatorEnvParams,
) {
    let rof = if params.ksr { ksv } else { ksv >> 2 };
    match *stage {
        OplStage::Off => {}
        OplStage::Attack => {
            if params.ar == 0 {
                return;
            }
            let eff = ((params.ar << 2) + rof).min(63);
            if eff >= 60 {
                *env = 0;
                *stage = if params.sl == 0 {
                    if params.egt {
                        OplStage::Sustain
                    } else {
                        OplStage::Release
                    }
                } else {
                    OplStage::Decay
                };
                return;
            }
            *counter = counter.wrapping_add(shift_by_eff(eff));
            let ticks = *counter >> 15;
            *counter &= 0x7fff;
            let mut t = 0;
            while t < ticks && *env > 0 {
                *env = (*env + ((!(*env)) >> 3)).max(0);
                t += 1;
            }
            if *env <= 0 {
                *env = 0;
                *stage = if params.sl == 0 {
                    if params.egt {
                        OplStage::Sustain
                    } else {
                        OplStage::Release
                    }
                } else {
                    OplStage::Decay
                };
            }
        }
        OplStage::Decay => {
            if *env >= params.sl {
                *env = params.sl;
                *stage = if params.egt && key_on {
                    OplStage::Sustain
                } else {
                    OplStage::Release
                };
                return;
            }
            if params.dr == 0 {
                return;
            }
            let eff = ((params.dr << 2) + rof).min(63);
            *counter = counter.wrapping_add(shift_by_eff(eff));
            let steps = *counter >> 15;
            *counter &= 0x7fff;
            *env += steps;
            if *env >= params.sl {
                *env = params.sl;
                *stage = if params.egt && key_on {
                    OplStage::Sustain
                } else {
                    OplStage::Release
                };
            }
        }
        OplStage::Sustain => {
            if !key_on {
                *stage = OplStage::Release;
            }
        }
        OplStage::Release => {
            if params.rr == 0 {
                return;
            }
            let eff = ((params.rr << 2) + rof).min(63);
            *counter = counter.wrapping_add(shift_by_eff(eff));
            let steps = *counter >> 15;
            *counter &= 0x7fff;
            *env += steps;
            if *env >= OPL_ENV_SILENT {
                *env = OPL_ENV_SILENT;
                *stage = OplStage::Off;
            }
        }
    }
}

fn step_native_opl(voice: &mut OplVoice, tables: &OplTables, block: i32, fnum: i32, volume: f64) {
    let ksv = (block << 1) | ((fnum >> 9) & 1);
    let mod_params = OperatorEnvParams {
        ksr: voice.mod_ksr,
        egt: voice.mod_egt,
        ar: voice.mod_ar,
        dr: voice.mod_dr,
        sl: voice.mod_sl,
        rr: voice.mod_rr,
    };
    step_operator_env(
        &mut voice.mod_stage,
        &mut voice.mod_env,
        &mut voice.mod_counter,
        voice.key_on,
        ksv,
        mod_params,
    );
    let car_params = OperatorEnvParams {
        ksr: voice.car_ksr,
        egt: voice.car_egt,
        ar: voice.car_ar,
        dr: voice.car_dr,
        sl: voice.car_sl,
        rr: voice.car_rr,
    };
    step_operator_env(
        &mut voice.car_stage,
        &mut voice.car_env,
        &mut voice.car_counter,
        voice.key_on,
        ksv,
        car_params,
    );
    voice.lfo_counter = (voice.lfo_counter + 1) & 0x3fffff;

    let am = am_atten_of(voice.lfo_counter);
    let vib = vib_delta_of(fnum, voice.lfo_counter);

    let mod_fnum = if voice.mod_vib {
        (fnum + vib).clamp(0, 1023)
    } else {
        fnum
    };
    let car_fnum = if voice.car_vib {
        (fnum + vib).clamp(0, 1023)
    } else {
        fnum
    };
    let block_shift = u32::try_from(block & 31).unwrap_or(0);
    voice.mod_phase =
        (voice.mod_phase + (((mod_fnum << block_shift) * voice.mod_mult2) >> 1)) & 0xfffff;
    voice.car_phase =
        (voice.car_phase + (((car_fnum << block_shift) * voice.car_mult2) >> 1)) & 0xfffff;

    let mod_tl = effective_tl_of(voice.mod_tl, voice.additive, volume);
    let mod_atten = voice.mod_env
        + (mod_tl << 2)
        + ksl_atten_of(voice.mod_ksl, block, fnum)
        + if voice.mod_am { am } else { 0 };
    let fb_offset = if voice.fb == 0 {
        0
    } else {
        let fb_shift = u32::try_from((9 - voice.fb) & 31).unwrap_or(0);
        let divisor = f64::from(1_i32 << fb_shift);
        f64_to_i32_wrapping(trunc(((voice.fb0 + voice.fb1) * 4096.0) / divisor))
    };
    let mod_idx_i32 = ((voice.mod_phase >> 10).wrapping_add(fb_offset)) & 1023;
    let mod_idx = usize::try_from(mod_idx_i32).unwrap_or(0);
    let mod_amp = if mod_atten >= OPL_ATTEN_SILENT {
        0.0
    } else {
        usize::try_from(mod_atten).map_or(0.0, |a| tables.exp2_at(a))
    };
    let mod_out = tables.wave_at(voice.mod_ws, mod_idx) * mod_amp;
    voice.fb1 = voice.fb0;
    voice.fb0 = mod_out;

    let car_tl = effective_tl_of(voice.car_tl, true, volume);
    let car_atten = voice.car_env
        + (car_tl << 2)
        + ksl_atten_of(voice.car_ksl, block, fnum)
        + if voice.car_am { am } else { 0 };
    let fm_offset = if voice.additive {
        0
    } else {
        f64_to_i32_wrapping(trunc(mod_out * 4096.0))
    };
    let car_idx_i32 = ((voice.car_phase >> 10).wrapping_add(fm_offset)) & 1023;
    let car_idx = usize::try_from(car_idx_i32).unwrap_or(0);
    let car_amp = if car_atten >= OPL_ATTEN_SILENT {
        0.0
    } else {
        usize::try_from(car_atten).map_or(0.0, |a| tables.exp2_at(a))
    };
    let car_out = tables.wave_at(voice.car_ws, car_idx) * car_amp;

    if voice.car_stage == OplStage::Off && (!voice.additive || voice.mod_stage == OplStage::Off) {
        voice.active = false;
    }

    voice.curr_sample = (if voice.additive {
        mod_out + car_out
    } else {
        car_out
    }) * OPL_OPERATOR_PEAK;
}

/// Advances `voice` one output frame at `sample_rate` Hz (`freq_hz` in Hz, `volume` in `0..=64`).
#[must_use]
pub fn step_opl_frame(
    voice: &mut OplVoice,
    tables: &OplTables,
    freq_hz: f64,
    volume: f64,
    sample_rate: f64,
) -> f64 {
    if !voice.active
        || !sample_rate.is_finite()
        || sample_rate < 1.0
        || !freq_hz.is_finite()
        || freq_hz <= 0.0
        || !volume.is_finite()
    {
        return 0.0;
    }
    let opl_rate = f64::from(OPL_RATE);
    let mut raw_fnum = (freq_hz * 1_048_576.0) / opl_rate;
    let mut block: i32 = 0;
    while raw_fnum >= 1023.5 && block < 7 {
        raw_fnum *= 0.5;
        block += 1;
    }
    let fnum = if raw_fnum <= 0.0 {
        0
    } else if raw_fnum >= 1023.0 {
        1023
    } else {
        f64_to_i32_wrapping(round_half_up(raw_fnum))
    };

    voice.resample_phase += opl_rate / sample_rate;
    while voice.resample_phase >= 1.0 {
        voice.resample_phase -= 1.0;
        voice.prev_sample = voice.curr_sample;
        step_native_opl(voice, tables, block, fnum, volume);
    }
    voice.prev_sample + (voice.curr_sample - voice.prev_sample) * voice.resample_phase
}
