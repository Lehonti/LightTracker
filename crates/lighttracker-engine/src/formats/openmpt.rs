use alloc::vec::Vec;

use crate::convert::u32_to_usize;
use crate::formats::charset::Charset;
use crate::formats::reader::ByteReader;
use crate::model::diagnostics::{FilePart, OutOfRangeTempo, ParseWarning};
use crate::model::rule_axes::{
    ArpeggioRule, ChannelFinetune, EffectMemory, ExtendedPanRule, FrequencyModel, GlissandoRule,
    ImpulseExtensions, ImpulseFilterRule, MiddleCNotes, MissingPatternRule, ModFilterRule,
    OffsetPastLoop, PanLaw, PatternDelayRepeats, PeriodLimits, PlayAs, RandomWaveRule,
    RelativeNotes, RetriggerRule, SampleEndDecay, SampleLoops, SampleVolumeRule, SetFinetuneRule,
    TickFrames, TonePortaOnStopped,
};
use crate::model::rules::{PlaybackRules, ScreamTrackerRuleOptions};

// libopenmpt Sndmix.cpp PreAmpTable[16] (MixLevels::Original).
const PRE_AMP_TABLE: [u32; 16] = [
    0x60, 0x60, 0x60, 0x70, 0x80, 0x88, 0x90, 0x98, 0xa0, 0xa4, 0xa8, 0xac, 0xb0, 0xb4, 0xb8, 0xbc,
];

// MixLevels::Original / Compatible ratio; sample_pre_amp is 48 (XM) or mix_volume.min(128) (IT).
#[must_use]
pub(super) fn modplug_original_mix_scale(channels: u8, sample_pre_amp: u8) -> f64 {
    if sample_pre_amp == 0 {
        return 1.0;
    }
    let clamped_channels = usize::from(channels.clamp(1, 31));
    let attenuation = PRE_AMP_TABLE
        .get(clamped_channels / 2)
        .copied()
        .unwrap_or(0x60);
    let pre_amp = u32::from(sample_pre_amp);
    let master_vol = (pre_amp * 2 * 128) / attenuation;
    f64::from(master_vol) / f64::from(pre_amp * 4)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct XmOpenmptProfile {
    pub(super) rules: PlaybackRules,
    pub(super) amplification: f64,
    pub(super) charset: Charset,
}

const XM_TRACKER_FT2: &[u8; 20] = b"FastTracker v2.00   ";
const XM_TRACKER_OLD_MPT: &[u8; 20] = b"FastTracker v 2.00  ";
const XM_TRACKER_FT2_CLONE: &[u8; 20] = b"Fasttracker II clone";
const XM_TRACKER_OPENMPT_PREFIX: &[u8; 8] = b"OpenMPT ";
const XM_TRACKER_MILKY_PREFIX: &[u8; 12] = b"MilkyTracker";
const XM_TRACKER_MADTRACKER: &[u8; 15] = b"MadTracker 2.0\0";
const XM_TRACKER_SKALE_A: &[u8; 14] = b"Skale Tracker\0";
const XM_TRACKER_SKALE_B: &[u8; 14] = b"Sk@le Tracker\0";
const XM_EXFILTERRANGE: u16 = 0x1000;
const XM_SAMPLELESS_BYTES: u32 = 29;
const XM_FT2_INST_BYTES: u32 = 263;
const XM_SAMPLE_HDR_BYTES: u32 = 40;

const VER_OLD_MODPLUG: u16 = 1 << 0;
const VER_NEW_MODPLUG: u16 = 1 << 1;
const VER_MODPLUG_109: u16 = 1 << 2;
const VER_OPENMPT: u16 = 1 << 3;
const VER_CONFIRMED: u16 = 1 << 4;
const VER_FT2_GENERIC: u16 = 1 << 5;
const VER_FT2_CLONE: u16 = 1 << 6;

fn parse_openmpt_version(rest: &[u8]) -> u32 {
    let mut parts = [0_u32; 4];
    let mut part_idx = 0_usize;
    let mut saw_digit = false;
    for &b in rest {
        if b.is_ascii_digit() {
            saw_digit = true;
            if let Some(slot) = parts.get_mut(part_idx) {
                *slot = slot.saturating_mul(10).saturating_add(u32::from(b - b'0'));
            }
        } else if b == b'.' && part_idx < 3 {
            part_idx += 1;
        } else {
            break;
        }
    }
    if !saw_digit {
        return 0;
    }
    let [a, b, c, d] = parts;
    ((a.min(255)) << 24) | ((b.min(255)) << 16) | ((c.min(255)) << 8) | d.min(255)
}

// Matches libopenmpt Load_xm.cpp saving-program heuristics.
#[must_use]
pub(super) fn xm_openmpt_profile(
    bytes: &[u8],
    channels: u8,
    periods: FrequencyModel,
    header_size: u32,
    header_flags: u16,
    inst_start: usize,
    instruments_count: u16,
) -> XmOpenmptProfile {
    let title_bytes = bytes.get(17..37).unwrap_or(&[]);
    let tracker_bytes = bytes.get(38..58).unwrap_or(&[]);
    let title_has_nul = title_bytes.contains(&0);

    let mut made_with: u16;
    let mut is_madtracker = false;
    let mut is_skale = false;
    let mut milky_ft2_pan = false;
    let mut openmpt_ver: u32 = 0;
    let mut saved_modplug = false;

    if tracker_bytes == XM_TRACKER_FT2.as_slice() && header_size == 276 {
        if title_has_nul {
            made_with = VER_FT2_CLONE | VER_NEW_MODPLUG;
        } else {
            made_with = VER_FT2_GENERIC | VER_NEW_MODPLUG;
        }
    } else if tracker_bytes == XM_TRACKER_OLD_MPT.as_slice() {
        made_with = VER_OLD_MODPLUG;
    } else {
        made_with = VER_CONFIRMED;
        if tracker_bytes.starts_with(XM_TRACKER_OPENMPT_PREFIX) {
            made_with = VER_OPENMPT | VER_CONFIRMED;
            openmpt_ver = parse_openmpt_version(tracker_bytes.get(8..).unwrap_or(&[]));
        } else if tracker_bytes.starts_with(XM_TRACKER_MILKY_PREFIX) {
            if tracker_bytes
                .get(12..20)
                .is_some_and(|rest| rest.iter().any(|&b| b != b' ' && b != 0))
            {
                milky_ft2_pan = true;
            }
        } else if tracker_bytes == XM_TRACKER_FT2_CLONE.as_slice() {
            made_with = VER_FT2_GENERIC | VER_CONFIRMED;
        } else if tracker_bytes.starts_with(XM_TRACKER_MADTRACKER) {
            is_madtracker = true;
        } else if tracker_bytes.starts_with(XM_TRACKER_SKALE_A)
            || tracker_bytes.starts_with(XM_TRACKER_SKALE_B)
        {
            is_skale = true;
        }
    }

    if (header_flags & XM_EXFILTERRANGE) != 0 && made_with == (VER_FT2_GENERIC | VER_NEW_MODPLUG) {
        made_with = VER_FT2_CLONE | VER_NEW_MODPLUG | VER_CONFIRMED;
    }

    let mut reader = ByteReader::new(bytes.get(inst_start..).unwrap_or(&[]));
    let mut sample_reserved: u8 = 0;
    let mut first_inst_type: Option<u8> = None;

    for _ in 0..instruments_count {
        let start = reader.at();
        let Ok(stated_size) = reader.u32(FilePart::Header) else {
            break;
        };
        if reader.skip(22, FilePart::Header).is_err() {
            break;
        }
        let Ok(inst_type) = reader.u8(FilePart::Header) else {
            break;
        };
        let Ok(num_samples) = reader.u16(FilePart::Header) else {
            break;
        };
        let sample_hdr_size = if stated_size >= 33 {
            reader.u32(FilePart::Header).unwrap_or(0)
        } else {
            0
        };

        if made_with == VER_OLD_MODPLUG {
            made_with |= VER_CONFIRMED;
            if stated_size == 245 || stated_size == 263 {
                saved_modplug = true;
            } else {
                made_with = VER_CONFIRMED;
            }
        } else if num_samples == 0 {
            if stated_size == 263 && sample_hdr_size == 0 && (made_with & VER_NEW_MODPLUG) != 0 {
                made_with |= VER_CONFIRMED;
            } else if (made_with & (VER_FT2_CLONE | VER_FT2_GENERIC)) != 0 && stated_size != 33 {
                made_with = 0;
            }
        }

        match first_inst_type {
            None => first_inst_type = Some(inst_type),
            Some(prev) if prev != inst_type && (made_with & VER_FT2_GENERIC) != 0 => {
                made_with &= !VER_FT2_GENERIC;
                made_with |= VER_FT2_CLONE;
            }
            Some(_) => {}
        }

        let hdr_len = if num_samples != 0 && stated_size == 0 {
            XM_FT2_INST_BYTES
        } else {
            stated_size.max(XM_SAMPLELESS_BYTES)
        };
        if num_samples > 0 && hdr_len >= 247 {
            let abs_start = inst_start.saturating_add(start);
            if bytes
                .get(abs_start + 241..abs_start + 247)
                .is_some_and(|midi| midi.iter().any(|&b| b != 0))
            {
                made_with &= !(VER_OLD_MODPLUG | VER_NEW_MODPLUG);
            }
        }

        let next_pos = start.saturating_add(u32_to_usize(hdr_len));
        if reader.skip_to(next_pos, FilePart::Header).is_err() {
            break;
        }
        if num_samples == 0 {
            continue;
        }

        let sh_step = u32_to_usize(sample_hdr_size.max(XM_SAMPLE_HDR_BYTES));
        let mut total_sample_bytes = 0_usize;
        for _ in 0..num_samples {
            let s_start = reader.at();
            let Ok(s_len) = reader.u32(FilePart::Header) else {
                break;
            };
            total_sample_bytes = total_sample_bytes.saturating_add(u32_to_usize(s_len));
            let abs_s = inst_start.saturating_add(s_start);
            if let Some(&flags) = bytes.get(abs_s + 14)
                && (flags & 3) == 3
                && (made_with & VER_NEW_MODPLUG) != 0
            {
                made_with |= VER_MODPLUG_109;
            }
            if let Some(&res) = bytes.get(abs_s + 17) {
                sample_reserved |= res;
            }
            if reader
                .skip_to(s_start.saturating_add(sh_step), FilePart::Header)
                .is_err()
            {
                break;
            }
        }
        if reader.skip(total_sample_bytes, FilePart::Header).is_err() {
            break;
        }
    }

    if sample_reserved == 0 && (made_with & VER_NEW_MODPLUG) != 0 && title_has_nul {
        made_with |= VER_CONFIRMED;
    }

    let tail = bytes
        .get(inst_start.saturating_add(reader.at())..)
        .unwrap_or(&[]);
    if tail.starts_with(b"text")
        || tail.starts_with(b"MIDI")
        || tail.starts_with(b"PNAM")
        || tail.starts_with(b"CNAM")
        || tail.starts_with(b"FX")
        || tail.starts_with(b"XTPM")
        || tail.starts_with(b"STPM")
    {
        made_with |= VER_CONFIRMED;
    }

    if (made_with & VER_CONFIRMED) != 0
        && ((made_with & VER_MODPLUG_109) != 0 || (made_with & VER_NEW_MODPLUG) != 0)
    {
        saved_modplug = true;
    }

    let is_openmpt = (made_with & VER_OPENMPT) != 0;
    let is_modplug = saved_modplug && !is_openmpt;
    let is_ft2_generic = (made_with & VER_FT2_GENERIC) != 0;
    let openmpt_ft2_pan = is_openmpt && openmpt_ver >= 0x01_16_07_13; // 1.22.07.19

    let pan_law = if !is_modplug && (is_ft2_generic || openmpt_ft2_pan || milky_ft2_pan) {
        PanLaw::Ft2
    } else {
        PanLaw::Linear
    };
    let amplification = if is_modplug {
        modplug_original_mix_scale(channels, 48)
    } else {
        1.0
    };
    let charset = if is_modplug || is_openmpt || is_madtracker {
        Charset::Windows1252
    } else {
        Charset::Cp437
    };

    let mut rules = with_openmpt_defaults(PlaybackRules::fast_tracker(periods));
    rules.pan_law = pan_law;
    rules.tick_frames = TickFrames::Truncated;
    rules.extended_pan = ExtendedPanRule::S3m15;
    rules.random_wave = RandomWaveRule::Table;
    rules.glissando = GlissandoRule::WhileSliding;
    if matches!(periods, FrequencyModel::Period) {
        rules.relative_notes = RelativeNotes::FastTrackerTableClamped;
    }
    if is_madtracker || is_skale {
        rules.arpeggio = ArpeggioRule::RowTicks;
    }
    if is_skale {
        rules.offset_past_loop = OffsetPastLoop::Plays;
    }

    XmOpenmptProfile {
        rules,
        amplification,
        charset,
    }
}

const fn with_openmpt_defaults(mut rules: PlaybackRules) -> PlaybackRules {
    rules.missing_pattern = MissingPatternRule::Skip;
    rules.sample_end_decay = SampleEndDecay::OffsetDecay;
    rules
}

const fn with_restart_porta(mut rules: PlaybackRules) -> PlaybackRules {
    rules.tone_porta_on_stopped = TonePortaOnStopped::RestartsSample;
    with_openmpt_defaults(rules)
}

// libopenmpt Load_s3m.cpp:251.
#[must_use]
pub(super) const fn s3m_is_openmpt_modplug(
    tracker: u16,
    special: u16,
    order_count: u16,
    ultra_click: u8,
    flags: u16,
) -> bool {
    tracker == 0x1320
        && special == 0
        && (order_count & 0x0f) == 0
        && ultra_click == 0
        && (flags & !0x50) == 0
}

// libopenmpt Load_s3m.cpp.
#[must_use]
pub(super) const fn s3m_openmpt_rules(
    tracker: u16,
    flags: u16,
    is_modplug: bool,
    is_st3: bool,
    uses_gus: bool,
) -> PlaybackRules {
    let family = tracker >> 12;
    let is_it = family == 0x3;
    let is_orpheus = family == 0x2;
    let is_schism = family == 0x4;
    let non_compat = is_modplug || is_orpheus || is_it || is_schism;
    let mut rules = PlaybackRules::scream_tracker(ScreamTrackerRuleOptions {
        mod_range_limits: (flags & 0x10) != 0,
        fast_slides: (flags & 0x40) != 0 || tracker == 0x1300,
        shared_memory: !non_compat,
        swaps_sample: (is_st3 && !uses_gus) || is_it,
    });
    if is_it {
        rules.middle_c_notes = MiddleCNotes::WholeHertz;
        rules.period_limits = PeriodLimits::ImpulseTracker;
    } else if non_compat && !is_modplug && tracker != 0x4100 && (flags & 0x10) == 0 {
        rules.period_limits = PeriodLimits::ImpulseTracker;
    }
    rules.set_finetune = SetFinetuneRule::RetunesPlaying;
    with_openmpt_defaults(rules)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ModOpenmptProfile {
    pub(super) rules: PlaybackRules,
    pub(super) pans: bool,
    pub(super) fix_7bit_panning: bool,
}

// libopenmpt Load_mod.cpp.
#[expect(
    clippy::too_many_arguments,
    reason = "each flag is an independent heuristic measured from the MOD header and pattern census"
)]
#[must_use]
pub(super) const fn mod_openmpt_profile(
    protracker_mode: bool,
    restart: u8,
    past_mod_range: bool,
    led_transitions: u32,
    max_pan: u8,
    left_panning: bool,
    extended_panning: bool,
    has_four_swaps: bool,
) -> ModOpenmptProfile {
    let ignore_panning = protracker_mode && max_pan < 0x30;
    let pans = !ignore_panning;
    let fix_7bit_panning = left_panning && !extended_panning && max_pan >= 0x30;
    let mut rules = if protracker_mode {
        PlaybackRules::PROTRACKER
    } else {
        PlaybackRules::OUTSIDE_PROTRACKER_MODE
    };
    rules.tone_porta_on_stopped = TonePortaOnStopped::StartsOnUntouched;
    rules.sample_volume = if protracker_mode || has_four_swaps {
        SampleVolumeRule::SwapsPlayingAtLoopEnd
    } else {
        SampleVolumeRule::WithInstrument
    };
    rules.sample_loops = if protracker_mode && max_pan < 0x30 && restart != 0x7f {
        SampleLoops::ProTracker
    } else {
        SampleLoops::Plain
    };
    rules.extended_pan = if pans {
        ExtendedPanRule::S3m15
    } else {
        ExtendedPanRule::ByCommands
    };
    rules.pattern_delay_repeats = PatternDelayRepeats::HoldFirstTick;
    rules.channel_finetune = ChannelFinetune::Sticky;
    rules.period_limits = if protracker_mode {
        PeriodLimits::ModRange
    } else {
        PeriodLimits::OpenmptMod
    };
    rules.random_wave = RandomWaveRule::Table;
    rules.mod_filter = if !past_mod_range && led_transitions < 7 {
        ModFilterRule::ByFormat
    } else {
        ModFilterRule::Off
    };
    ModOpenmptProfile {
        rules: with_openmpt_defaults(rules),
        pans,
        fix_7bit_panning,
    }
}

// libopenmpt Load_it.cpp:537 clamps < 31 to 31 unwarned; Tracker defaults only 0 -> 125 with warning.
pub(super) fn it_header_tempo(stated: u8, play_as: PlayAs, warnings: &mut Vec<ParseWarning>) -> u8 {
    match play_as {
        PlayAs::Tracker => {
            if stated == 0 {
                warnings.extend(
                    OutOfRangeTempo::new(0)
                        .ok()
                        .map(|tempo| ParseWarning::TempoOutOfRange { tempo }),
                );
                125
            } else {
                stated
            }
        }
        PlayAs::Openmpt => stated.max(31),
    }
}

// libopenmpt Load_it.cpp interpretModPlugMade.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument corresponds to a distinct IT header field inspected by Load_it.cpp"
)]
#[must_use]
pub(super) fn it_is_openmpt_modplug(
    created_with: u16,
    compatible_with: u16,
    reserved: u32,
    orders_len: usize,
    separation: u8,
    pitch_wheel_depth: u8,
    highlights: [u8; 2],
    first_pat: u32,
    first_smp: u32,
) -> bool {
    let ompt_magic = u32::from_le_bytes(*b"OMPT");
    if (created_with & 0xf000) == 0x5000 && reserved == ompt_magic {
        return true;
    }
    if compatible_with == 0x0888 || created_with == 0x0888 {
        return true;
    }
    if reserved != 0 {
        return false;
    }
    if created_with == 0x0214 && compatible_with == 0x0202 {
        return true;
    }
    if created_with == 0x0217 && compatible_with == 0x0200 {
        return true;
    }
    if created_with == 0x0300
        && compatible_with == 0x0300
        && orders_len == 256
        && separation == 128
        && pitch_wheel_depth == 0
    {
        return true;
    }
    if created_with == 0x0202
        && compatible_with == 0x0200
        && highlights == [0, 0]
        && first_pat != 0
        && first_smp != 0
        && first_pat < first_smp
    {
        return true;
    }
    created_with == 0x0214 && compatible_with == 0x0200 && highlights == [0, 0]
}

#[must_use]
pub(super) const fn it_openmpt_rules(flags: u16, is_modplug: bool) -> PlaybackRules {
    let mut rules = PlaybackRules::scream_tracker(ScreamTrackerRuleOptions {
        mod_range_limits: false,
        fast_slides: false,
        shared_memory: false,
        swaps_sample: true,
    });
    rules.impulse_filter = if is_modplug {
        if (flags & 0x1000) != 0 {
            ImpulseFilterRule::ModPlugExtended
        } else {
            ImpulseFilterRule::ModPlug
        }
    } else {
        ImpulseFilterRule::ImpulseTracker
    };
    rules.impulse_extensions = ImpulseExtensions::Openmpt;
    with_openmpt_defaults(rules)
}

#[must_use]
pub(super) const fn far_openmpt_rules() -> PlaybackRules {
    let mut rules = PlaybackRules::FARANDOLE;
    rules.retrigger = RetriggerRule::LaterTicks;
    with_openmpt_defaults(rules)
}

#[must_use]
pub(super) const fn stm_openmpt_rules() -> PlaybackRules {
    let mut rules = PlaybackRules::SCREAM_TRACKER_2;
    rules.effect_memory = EffectMemory::Shared;
    with_restart_porta(rules)
}

#[must_use]
pub(super) const fn mtm_openmpt_rules() -> PlaybackRules {
    let mut rules = PlaybackRules::MULTITRACKER;
    rules.arpeggio = ArpeggioRule::FromChannelNote;
    with_restart_porta(rules)
}

#[must_use]
pub(super) const fn ult_openmpt_rules() -> PlaybackRules {
    with_restart_porta(PlaybackRules::ULTRATRACKER)
}

#[must_use]
pub(super) const fn six69_openmpt_rules() -> PlaybackRules {
    with_restart_porta(PlaybackRules::COMPOSER_669)
}
