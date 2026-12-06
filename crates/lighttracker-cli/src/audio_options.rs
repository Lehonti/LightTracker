use std::str::FromStr;

use clap::ArgMatches;
use lighttracker_cli_core::diagnostics::{Diagnostic, DiagnosticId, DiagnosticLocation};
use lighttracker_cli_core::options::{
    ChannelNumber, SongNumber, StereoSeparation, parse_interpolation, parse_mod_filter,
    parse_play_as,
};
use lighttracker_cli_core::schema::MAX_CHANNEL_NUMBER;
use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{
    INTERPOLATION_DEFAULT, InterpolationMode, MOD_FILTER_DEFAULT, ModFilter, PLAY_AS_DEFAULT,
    PlayAs,
};

pub(crate) struct AudioOptions {
    pub(crate) muted: Vec<ChannelNumber>,
    pub(crate) stereo_separation: StereoSeparation,
    pub(crate) song: SongNumber,
    pub(crate) interpolation: InterpolationMode,
    pub(crate) mod_filter: ModFilter,
}

pub(crate) fn play_as_option(sub: &ArgMatches) -> Result<PlayAs, Diagnostic> {
    sub.get_one::<String>("play-as")
        .map(String::as_str)
        .map_or(Ok(PLAY_AS_DEFAULT), parse_play_as)
}

fn invalid(message: String) -> Diagnostic {
    Diagnostic::new(
        DiagnosticId::UsageInvalidValue,
        DiagnosticLocation::none(),
        message,
    )
}

pub(crate) fn export_format(sub: &ArgMatches) -> Result<Option<ExportFormat>, Diagnostic> {
    sub.get_one::<String>("to")
        .map(String::as_str)
        .map(|key| {
            ExportFormat::from_key(key).ok_or_else(|| invalid(format!("Invalid --to '{key}'.")))
        })
        .transpose()
}

pub(crate) fn parse_num_opt<N: FromStr, T>(
    sub: &ArgMatches,
    key: &str,
    default: T,
    expected: &str,
    wrap: impl FnOnce(N) -> Result<T, Diagnostic>,
) -> Result<T, Diagnostic> {
    let Some(raw) = sub.get_one::<String>(key).map(String::as_str) else {
        return Ok(default);
    };
    let msg = format!("Invalid --{key} '{raw}': expected {expected}.");
    wrap(raw.trim().parse::<N>().map_err(|_| invalid(msg))?)
}

pub(crate) fn audio_options(
    sub: &ArgMatches,
    stereo_default: StereoSeparation,
) -> Result<AudioOptions, Diagnostic> {
    let value = |key: &str| sub.get_one::<String>(key).map(String::as_str);
    let mut muted = Vec::new();
    for raw in sub.get_many::<String>("mute").into_iter().flatten() {
        let channel = raw.trim().parse::<u8>().map_err(|_| {
            invalid(format!(
                "Invalid --mute '{raw}': expected 1..={MAX_CHANNEL_NUMBER}."
            ))
        })?;
        muted.push(ChannelNumber::new(channel)?);
    }
    let stereo_separation =
        value("stereo-separation").map_or(Ok(stereo_default), StereoSeparation::parse)?;
    let song = parse_num_opt(
        sub,
        "song",
        SongNumber::FIRST,
        "an integer >= 1 (songs count from 1)",
        SongNumber::new,
    )?;
    let interpolation =
        value("interpolation").map_or(Ok(INTERPOLATION_DEFAULT), parse_interpolation)?;
    let mod_filter = value("mod-filter").map_or(Ok(MOD_FILTER_DEFAULT), parse_mod_filter)?;
    Ok(AudioOptions {
        muted,
        stereo_separation,
        song,
        interpolation,
        mod_filter,
    })
}
