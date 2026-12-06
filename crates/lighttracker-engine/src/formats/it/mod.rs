mod decompress;
mod header;
mod instruments;
#[cfg(test)]
mod instruments_old_tests;
#[cfg(test)]
mod instruments_tests;
mod macros;
pub(crate) mod patterns;
mod ranges;
mod sample_frames;
mod samples;
#[cfg(test)]
mod samples_tests;

pub(crate) use header::IT_SIGNATURE;
pub(crate) use header::is_it;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::num::NonZeroU8;

use crate::formats::it::header::{
    CHANNEL_SLOTS, FLAG_COMPATIBLE_GXX, FLAG_LINEAR_SLIDES, FLAG_OLD_EFFECTS, FLAG_STEREO,
    ItHeader, read_header_with,
};
use crate::formats::it::instruments::read_instruments;
use crate::formats::it::macros::read_macros;
use crate::formats::it::patterns::{COMMAND_B, read_patterns};
use crate::formats::it::samples::read_samples;
use crate::formats::openmpt::{
    it_is_openmpt_modplug, it_openmpt_rules, modplug_original_mix_scale,
};
use crate::formats::shared::{OrderCodes, list_with_song, song_jumping_by};
use crate::model::formats::ModuleFormat;
use crate::model::impulse::{
    IMPULSE_PAN_MAX, IMPULSE_SURROUND, ImpulseChannel, ImpulseFlags, ImpulseMacros, ImpulsePan,
    ImpulseParts, ImpulseSong,
};
use crate::model::refusals::{ItError, ItField, ItRefusal};
use crate::model::rule_axes::PlayAs;
use crate::model::rules::{PlaybackRules, ScreamTrackerRuleOptions};
use crate::model::song::{
    Amplification, ChannelCount, GlobalVolume, MODULE_MAX_BYTES, Module, ModuleParts, Parsed,
    Pattern, PatternRows, Tempo,
};

// IT end orders: 200..=253 and 255 (254 is skip marker).
const END_CODES: [u8; 55] = [
    200, 201, 202, 203, 204, 205, 206, 207, 208, 209, 210, 211, 212, 213, 214, 215, 216, 217, 218,
    219, 220, 221, 222, 223, 224, 225, 226, 227, 228, 229, 230, 231, 232, 233, 234, 235, 236, 237,
    238, 239, 240, 241, 242, 243, 244, 245, 246, 247, 248, 249, 250, 251, 252, 253, 255,
];

const IMPULSE_TRACKER_CODES: OrderCodes = OrderCodes {
    ends: &END_CODES,
    marker: Some(254),
};

// Scales engine master gain to 1.0 (matches libopenmpt MixLevels::Compatible).
const IMPULSE_AMPLIFICATION: f64 = 2.5;

const CHANNEL_UNTOUCHED: u8 = 0xff;
const CHANNEL_DISABLED: u8 = 0x80;
const CENTER: u8 = 32;
const FULL_CHANNEL_VOLUME: u8 = 64;

// Pan 0xFF leaves channel default (libopenmpt); bit 7 disables; 100 = surround; >64 = center.
fn impulse_song(header: &ItHeader, macros: ImpulseMacros) -> ImpulseSong {
    let center = ImpulsePan::new(CENTER).unwrap_or_else(|_| unreachable!("32 is a pan position"));
    let mut channels = [ImpulseChannel {
        pan: center,
        volume: FULL_CHANNEL_VOLUME,
        enabled: true,
    }; CHANNEL_SLOTS];
    for ((channel, &pan), &volume) in channels
        .iter_mut()
        .zip(&header.channel_pans)
        .zip(&header.channel_volumes)
    {
        if pan == CHANNEL_UNTOUCHED {
            continue;
        }
        let position = match pan & !CHANNEL_DISABLED {
            IMPULSE_SURROUND => IMPULSE_SURROUND,
            position if position > IMPULSE_PAN_MAX => CENTER,
            position => position,
        };
        *channel = ImpulseChannel {
            pan: ImpulsePan::new(position).unwrap_or(center),
            volume: volume.min(FULL_CHANNEL_VOLUME),
            enabled: pan & CHANNEL_DISABLED == 0,
        };
    }
    ImpulseSong {
        flags: ImpulseFlags {
            stereo: header.flags & FLAG_STEREO != 0,
            linear_slides: header.flags & FLAG_LINEAR_SLIDES != 0,
            old_effects: header.flags & FLAG_OLD_EFFECTS != 0,
            compatible_gxx: header.flags & FLAG_COMPATIBLE_GXX != 0,
        },
        macros,
        global_volume: header.global_volume,
        mix_volume: header.mix_volume,
        separation: header.separation,
        channels,
    }
}

/// # Errors
/// Returns [`ItError::NotIt`] or [`ItError::Refused`].
#[cfg(any(test, feature = "test-api"))]
pub fn parse_it(bytes: &[u8]) -> Result<Parsed, ItError> {
    parse_it_with(bytes, PlayAs::Tracker)
}

#[expect(
    clippy::panic,
    reason = "every part is read within the ranges Module::new_impulse accepts"
)]
pub(crate) fn parse_it_with(bytes: &[u8], play_as: PlayAs) -> Result<Parsed, ItError> {
    if bytes.len() > MODULE_MAX_BYTES {
        return Err(ItError::NotIt);
    }
    let mut warnings = Vec::new();
    let header = read_header_with(bytes, play_as, &mut warnings)?;
    let file_macros = read_macros(bytes, &header);
    let (instruments, samples) = read_samples(bytes, &header, &mut warnings);
    let impulse_instruments = read_instruments(bytes, &header, &mut warnings);
    let (read, channels) = read_patterns(bytes, &header, &file_macros.unplayed, &mut warnings);
    let Some(list) = list_with_song(&header.orders, IMPULSE_TRACKER_CODES) else {
        return Err(ItError::Refused(ItRefusal::InvalidHeader {
            field: ItField::Orders,
        }));
    };
    let Ok(channels) = ChannelCount::new(channels) else {
        panic!("patterns are read for 1..=64 channels");
    };
    let patterns: Vec<Pattern> = read
        .into_iter()
        .map(|pattern| {
            let made = PatternRows::new(pattern.rows)
                .and_then(|rows| Pattern::new(rows, channels, pattern.cells.into_boxed_slice()));
            let Ok(made) = made else {
                panic!("patterns are read with 1..=1023 rows of their channels' cells");
            };
            made
        })
        .collect();
    let song = song_jumping_by(&list, &patterns, |command| command == COMMAND_B);
    let (rules, amp_value) = match play_as {
        PlayAs::Tracker => (
            PlaybackRules::scream_tracker(ScreamTrackerRuleOptions {
                mod_range_limits: false,
                fast_slides: false,
                shared_memory: false,
                swaps_sample: true,
            }),
            IMPULSE_AMPLIFICATION,
        ),
        PlayAs::Openmpt => {
            let is_modplug = it_is_openmpt_modplug(
                header.created_with,
                header.compatible_with,
                header.reserved,
                header.orders.len(),
                header.separation,
                header.pitch_wheel_depth,
                header.highlights,
                header.patterns.first().copied().unwrap_or(0),
                header.samples.first().copied().unwrap_or(0),
            );
            let amp = if is_modplug {
                IMPULSE_AMPLIFICATION
                    * modplug_original_mix_scale(channels.get(), header.mix_volume)
            } else {
                IMPULSE_AMPLIFICATION
            };
            (it_openmpt_rules(header.flags, is_modplug), amp)
        }
    };
    let (Some(default_speed), Ok(default_tempo), Ok(global_volume), Ok(amplification)) = (
        NonZeroU8::new(header.speed),
        Tempo::new(f64::from(header.tempo)),
        GlobalVolume::new((header.global_volume / 2).min(64)),
        Amplification::new(amp_value),
    ) else {
        panic!("the header's speed, tempo and global volume are read within their ranges");
    };
    let impulse = ImpulseParts {
        song: impulse_song(&header, file_macros.macros),
        samples: samples.into_boxed_slice(),
        instruments: impulse_instruments,
    };
    let module = Module::new_impulse(
        ModuleParts {
            format: ModuleFormat::It,
            rules,
            title: Box::from(header.title.as_str()),
            tracker: Box::from(header.tracker.as_str()),
            channels,
            channel_pans: None,
            orders: song.orders,
            sequence_ends: song.sequence_ends,
            jump_targets: song.jump_targets,
            extra_orders: song.extra_orders,
            message: header.message,
            restart_order: 0,
            patterns: patterns.into_boxed_slice(),
            instruments: instruments.into_boxed_slice(),
            default_speed,
            default_tempo,
            global_volume,
            amplification,
        },
        impulse,
    );
    let Ok(module) = module else {
        panic!("validated Impulse Tracker parts satisfy Module::new_impulse");
    };
    Ok(Parsed::new(module, warnings.into_boxed_slice()))
}
