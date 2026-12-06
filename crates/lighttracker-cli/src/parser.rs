use std::path::PathBuf;

use crate::audio_options::{audio_options, export_format, parse_num_opt, play_as_option};
use crate::prescan::{parse_color_str, parse_format_str, prescan};
use clap::builder::PossibleValuesParser;
use clap::error::{ContextKind, ErrorKind};
use clap::{Arg, ArgAction, ArgMatches, Command};
use lighttracker_cli_core::diagnostics::{Diagnostic, DiagnosticId, DiagnosticLocation};
use lighttracker_cli_core::options::{DitherSeed, JobCount, SampleRate, StereoSeparation};
use lighttracker_cli_core::request::{
    CheckRequest, ColorChoice, FailOnSeverity, InfoRequest, InputOperand, Operation, OutputFormat,
    PlayRequest, RenderRequest,
};
use lighttracker_cli_core::schema::{
    MAX_EXPORT_RATE, OptionSpec, RepeatMode, TOOL_ABOUT, TOOL_NAME, VerbId, all_options, all_verbs,
};
use lighttracker_cli_core::suggest::{
    format_command, unknown_option_diagnostic, unknown_verb_diagnostic,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentationOptions {
    pub format: OutputFormat,
    explicit_format: bool,
    pub(crate) color: ColorChoice,
    pub(crate) quiet: bool,
    pub(crate) progress: bool,
}

impl Default for PresentationOptions {
    fn default() -> Self {
        let (format, color) = (OutputFormat::Plain, ColorChoice::Auto);
        Self {
            format,
            explicit_format: false,
            color,
            quiet: false,
            progress: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesFromSpec {
    pub(crate) path: PathBuf,
    pub(crate) null_delimited: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CliAction {
    ShowTopHelp(PresentationOptions),
    ShowVerbHelp {
        verb: VerbId,
        presentation: PresentationOptions,
    },
    ShowVersion(PresentationOptions),
    Run {
        op: Operation,
        presentation: PresentationOptions,
        files_from: Option<FilesFromSpec>,
        raw_args: Vec<String>,
    },
    UsageError {
        diag: Diagnostic,
        presentation: PresentationOptions,
    },
}

fn usage(id: DiagnosticId, msg: impl Into<String>) -> Diagnostic {
    Diagnostic::new(id, DiagnosticLocation::none(), msg)
}

fn opt_str<'a>(m: &'a ArgMatches, key: &str) -> Option<&'a str> {
    m.get_one::<String>(key).map(String::as_str)
}

fn build_arg(spec: &OptionSpec, is_global: bool) -> Arg {
    let key = spec.long.trim_start_matches("--");
    let mut arg = Arg::new(key)
        .long(key)
        .help(spec.summary.clone())
        .global(is_global);
    if let Some(ch) = spec.short {
        arg = arg.short(ch);
    }
    if let Some(vname) = spec.value_name {
        arg = arg.value_name(vname);
        if !spec.choices.is_empty() {
            arg = arg.value_parser(PossibleValuesParser::new(spec.choices));
        }
    }
    arg = match (spec.value_name.is_some(), spec.repeat) {
        (true, RepeatMode::Accumulate) => arg.action(ArgAction::Append),
        (true, RepeatMode::Once | RepeatMode::Count) => arg.action(ArgAction::Set),
        (false, RepeatMode::Count) => arg.action(ArgAction::Count),
        (false, RepeatMode::Once | RepeatMode::Accumulate) => arg.action(ArgAction::SetTrue),
    };
    if spec.allow_negative_numbers {
        arg = arg.allow_negative_numbers(true);
    }
    arg
}

#[must_use]
pub(crate) fn build_clap_command() -> Command {
    let all_n = all_verbs().len();
    let mut root = Command::new(TOOL_NAME)
        .version(env!("CARGO_PKG_VERSION"))
        .about(TOOL_ABOUT)
        .disable_help_flag(true)
        .disable_help_subcommand(true)
        .disable_version_flag(true);
    for opt in all_options().iter().filter(|o| o.verbs.len() == all_n) {
        root = root.arg(build_arg(opt, true));
    }
    let make_pos = |id, vn, many| {
        let a = Arg::new(id).value_name(vn);
        if many {
            a.num_args(0..).action(ArgAction::Append)
        } else {
            a.num_args(0..=1)
        }
    };
    for verb in all_verbs() {
        let mut sub = Command::new(verb.name)
            .about(verb.summary)
            .disable_help_flag(true)
            .disable_version_flag(true);
        for opt in all_options()
            .iter()
            .filter(|o| o.verbs.len() < all_n && o.verbs.contains(&verb.id))
        {
            sub = sub.arg(build_arg(opt, false));
        }
        sub = match verb.id {
            VerbId::Info | VerbId::Check | VerbId::Render | VerbId::Play => {
                sub.arg(make_pos("input", "INPUT", true))
            }
            VerbId::Help => sub.arg(make_pos("words", "WORDS", true)),
            VerbId::Explain => sub.arg(make_pos("diagnostic_id", "DIAGNOSTIC_ID", false)),
            VerbId::Describe => sub,
        };
        root = root.subcommand(sub);
    }
    root
}

/// Parses `argv` (including `argv[0]`) without exiting.
#[must_use]
pub fn parse_args(argv: &[String]) -> CliAction {
    let tail = argv.get(1..).unwrap_or(&[]);
    let scanned = prescan(tail);
    let pres = PresentationOptions {
        format: scanned.format,
        explicit_format: scanned.explicit_format,
        color: scanned.color,
        ..PresentationOptions::default()
    };
    let err = |diag| CliAction::UsageError {
        diag,
        presentation: pres,
    };
    if scanned.version || scanned.help {
        if let Some(diag) = scanned.error_diag.or(scanned.reflex_diag) {
            return err(diag);
        }
        if scanned.version {
            return CliAction::ShowVersion(pres);
        }
        return scanned
            .verb
            .map_or(CliAction::ShowTopHelp(pres), |v| CliAction::ShowVerbHelp {
                verb: v,
                presentation: pres,
            });
    }
    if let Some(diag) = scanned.reflex_diag {
        return err(diag);
    }
    if tail.is_empty() {
        let msg =
            "Missing command. Choose one of: info, check, render, play, help, explain, describe.";
        let rep = vec![format_command(&["--help"]), format_command(&["describe"])];
        return err(usage(DiagnosticId::UsageMissingOperand, msg).with_repair(rep));
    }
    match build_clap_command()
        .try_get_matches_from(argv)
        .map_err(|e| translate_clap_error(&e, tail, scanned.verb))
        .and_then(|matches| extract_operation(&matches))
    {
        Ok((op, presentation, files_from)) => CliAction::Run {
            op,
            presentation,
            files_from,
            raw_args: tail.to_vec(),
        },
        Err(diag) => err(diag),
    }
}

fn translate_clap_error(err: &clap::Error, tail: &[String], verb: Option<VerbId>) -> Diagnostic {
    let get = |k| err.get(k).map(ToString::to_string).unwrap_or_default();
    let arg = get(ContextKind::InvalidArg);
    let sub = get(ContextKind::InvalidSubcommand);
    let val = get(ContextKind::InvalidValue);
    match err.kind() {
        ErrorKind::InvalidSubcommand => {
            let typed = if sub.is_empty() {
                tail.first().map_or("", String::as_str)
            } else {
                &sub
            };
            unknown_verb_diagnostic(typed, tail)
        }
        ErrorKind::UnknownArgument => unknown_option_diagnostic(&arg, tail, verb),
        ErrorKind::NoEquals | ErrorKind::TooFewValues => usage(
            DiagnosticId::UsageMissingValue,
            format!("Option {arg} requires a value."),
        ),
        ErrorKind::InvalidValue if val.is_empty() => usage(
            DiagnosticId::UsageMissingValue,
            format!("Option {arg} requires a value."),
        ),
        ErrorKind::InvalidValue | ErrorKind::ValueValidation | ErrorKind::TooManyValues => {
            let c = get(ContextKind::ValidValue);
            let tail_m = if c.is_empty() {
                String::new()
            } else {
                format!(": valid choices are {c}")
            };
            usage(
                DiagnosticId::UsageInvalidValue,
                format!("Invalid value '{val}' for {arg}{tail_m}."),
            )
        }
        ErrorKind::MissingRequiredArgument | ErrorKind::MissingSubcommand => usage(
            DiagnosticId::UsageMissingOperand,
            format!("Missing required operand {arg}."),
        )
        .with_repair(vec![format_command(&["--help"])]),
        ErrorKind::ArgumentConflict => usage(
            DiagnosticId::UsageConflictingOptions,
            format!("Conflicting option: {arg}."),
        ),
        ErrorKind::WrongNumberOfValues
        | ErrorKind::InvalidUtf8
        | ErrorKind::DisplayHelp
        | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
        | ErrorKind::DisplayVersion
        | ErrorKind::Io
        | ErrorKind::Format
        | _ => usage(
            DiagnosticId::UsageInvalidValue,
            err.to_string().lines().next().unwrap_or("Invalid usage."),
        ),
    }
}

fn bad_val(flag: &str, v: &str) -> Diagnostic {
    usage(
        DiagnosticId::UsageInvalidValue,
        format!("Invalid --{flag} '{v}'."),
    )
}

fn extract_operation(
    root: &ArgMatches,
) -> Result<(Operation, PresentationOptions, Option<FilesFromSpec>), Diagnostic> {
    let Some((sub_name, sub)) = root.subcommand() else {
        return Err(usage(DiagnosticId::UsageMissingOperand, "Missing command.")
            .with_repair(vec![format_command(&["--help"])]));
    };
    let verb = VerbId::parse(sub_name).ok_or_else(|| {
        usage(
            DiagnosticId::UsageUnknownVerb,
            format!("Unknown command '{sub_name}'."),
        )
    })?;
    let any_str = |k| opt_str(sub, k).or_else(|| opt_str(root, k));
    let fmt_raw = any_str("format");
    let format = fmt_raw.map_or(Ok(OutputFormat::Plain), |s| {
        parse_format_str(s).ok_or_else(|| bad_val("format", s))
    })?;
    let color = any_str("color").map_or(Ok(ColorChoice::Auto), |s| {
        parse_color_str(s).ok_or_else(|| bad_val("color", s))
    })?;
    let (verbose, quiet) = (
        sub.get_count("verbose").max(root.get_count("verbose")),
        sub.get_flag("quiet") || root.get_flag("quiet"),
    );
    if verbose > 0 && quiet {
        return Err(usage(
            DiagnosticId::UsageConflictingOptions,
            "Cannot combine '--verbose' (-v) with '--quiet' (-q).",
        ));
    }
    let dry_run = sub.get_flag("dry-run") || root.get_flag("dry-run");
    let is_mod = matches!(
        verb,
        VerbId::Info | VerbId::Check | VerbId::Render | VerbId::Play
    );
    let pres = PresentationOptions {
        format,
        explicit_format: fmt_raw.is_some(),
        color,
        quiet,
        progress: is_mod && sub.get_flag("progress"),
    };
    match verb {
        VerbId::Help => {
            let words = sub
                .get_many::<String>("words")
                .into_iter()
                .flatten()
                .cloned()
                .collect();
            Ok((Operation::Help { words, dry_run }, pres, None))
        }
        VerbId::Describe => Ok((Operation::Describe { dry_run }, pres, None)),
        VerbId::Explain => {
            let id = opt_str(sub, "diagnostic_id").ok_or_else(|| {
                usage(DiagnosticId::UsageMissingOperand, "Missing diagnostic ID.").with_repair(
                    vec![
                        format_command(&["explain", "output.path_occupied"]),
                        format_command(&["describe"]),
                    ],
                )
            })?;
            Ok((
                Operation::Explain {
                    id: id.to_owned(),
                    dry_run,
                },
                pres,
                None,
            ))
        }
        VerbId::Info | VerbId::Check | VerbId::Render | VerbId::Play => {
            extract_module_op(verb, sub, dry_run, pres)
        }
    }
}

fn extract_module_op(
    verb: VerbId,
    sub: &ArgMatches,
    dry_run: bool,
    pres: PresentationOptions,
) -> Result<(Operation, PresentationOptions, Option<FilesFromSpec>), Diagnostic> {
    let inputs: Vec<InputOperand> = sub
        .get_many::<String>("input")
        .into_iter()
        .flatten()
        .map(|s| {
            if s == "-" {
                InputOperand::StandardInput
            } else {
                InputOperand::Path(PathBuf::from(s))
            }
        })
        .collect();
    let null_delimited = sub.get_flag("null");
    let files_from = opt_str(sub, "files-from").map(|p| FilesFromSpec {
        path: PathBuf::from(p),
        null_delimited,
    });
    let v = verb.as_str();
    if null_delimited && files_from.is_none() {
        return Err(usage(
            DiagnosticId::UsageInapplicableOption,
            "'--null' requires '--files-from <PATH>'.",
        )
        .with_repair(vec![format_command(&[v, "--files-from", "-", "--null"])]));
    }
    if inputs.is_empty() && files_from.is_none() {
        let msg = format!("'{v}' requires at least one <INPUT> or '--files-from <PATH>'.");
        let rep = vec![
            format_command(&[v, "song.xm"]),
            format_command(&[v, "--files-from", "-"]),
        ];
        return Err(usage(DiagnosticId::UsageMissingOperand, msg).with_repair(rep));
    }
    let files_from_stdin = files_from
        .as_ref()
        .is_some_and(|ff| ff.path.as_os_str() == "-");
    if files_from_stdin && inputs.contains(&InputOperand::StandardInput) {
        return Err(usage(
            DiagnosticId::UsageConflictingOptions,
            "Cannot read both module bytes ('-') and '--files-from -' from standard input.",
        ));
    }
    let output = || opt_str(sub, "output").map(PathBuf::from);
    let overwrite = || sub.get_flag("overwrite");
    let (r_msg, s_msg) = (
        format!("1..={MAX_EXPORT_RATE}"),
        format!("1..={}", u32::MAX),
    );
    let jobs = || parse_num_opt(sub, "jobs", JobCount::ONE, "integer >= 1", JobCount::new);
    let rate = || parse_num_opt(sub, "rate", SampleRate::DEFAULT, &r_msg, SampleRate::new);
    let seed = || {
        parse_num_opt(
            sub,
            "seed",
            DitherSeed::default_seed(),
            &s_msg,
            DitherSeed::new,
        )
    };
    let play_as = play_as_option(sub)?;
    let op = match verb {
        VerbId::Info => Operation::Info(InfoRequest {
            inputs,
            output: output(),
            overwrite: overwrite(),
            dry_run,
            play_as,
            jobs: jobs()?,
            files_from_stdin,
        }),
        VerbId::Check => {
            let fail_on = match opt_str(sub, "fail-on") {
                None | Some("error") => FailOnSeverity::Error,
                Some("warning") => FailOnSeverity::Warning,
                Some(o) => return Err(bad_val("fail-on", o)),
            };
            let to = export_format(sub)?;
            if opt_str(sub, "rate").is_some() && to.is_none() {
                return Err(usage(
                    DiagnosticId::UsageInapplicableOption,
                    "'--rate' on 'check' requires '--to FORMAT'.",
                ));
            }
            Operation::Check(CheckRequest {
                inputs,
                fail_on,
                to,
                rate: rate()?,
                output: output(),
                overwrite: overwrite(),
                dry_run,
                play_as,
                jobs: jobs()?,
                files_from_stdin,
            })
        }
        VerbId::Render => {
            let audio = audio_options(sub, StereoSeparation::RENDER_DEFAULT)?;
            Operation::Render(RenderRequest {
                inputs,
                output: output(),
                into: opt_str(sub, "into").map(PathBuf::from),
                overwrite: overwrite(),
                dry_run,
                rate: rate()?,
                muted: audio.muted,
                stereo_separation: audio.stereo_separation,
                song: audio.song,
                interpolation: audio.interpolation,
                mod_filter: audio.mod_filter,
                play_as,
                seed: seed()?,
                explicit_seed: opt_str(sub, "seed").is_some(),
                to: export_format(sub)?,
                explicit_format_non_plain: pres.explicit_format
                    && pres.format != OutputFormat::Plain,
                jobs: jobs()?,
                files_from_stdin,
            })
        }
        VerbId::Play => {
            let audio = audio_options(sub, StereoSeparation::PLAY_DEFAULT)?;
            Operation::Play(PlayRequest {
                inputs,
                dry_run,
                muted: audio.muted,
                stereo_separation: audio.stereo_separation,
                song: audio.song,
                interpolation: audio.interpolation,
                mod_filter: audio.mod_filter,
                play_as,
                files_from_stdin,
            })
        }
        VerbId::Help | VerbId::Explain | VerbId::Describe => {
            return Err(usage(DiagnosticId::InternalPanic, "Unreachable verb."));
        }
    };
    Ok((op, pres, files_from))
}
