use std::path::Path;

use lighttracker_encoders::ExportFormat;

use crate::diagnostics::{Diagnostic, DiagnosticId, DiagnosticLocation};
use crate::policy::PathOrigin;
use crate::schema::VerbId;
use crate::suggest::format_command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputRoute {
    StandardOutputText,
    StandardOutputBinary,
    SingleFile { path: String, origin: PathOrigin },
    DerivedWorkingDirFile,
    IntoDirectory { dir: String },
    AudioDevice,
}

#[derive(Debug, Clone)]
pub struct RoutingInput<'a> {
    pub verb: VerbId,
    pub input_count: usize,
    pub input_is_single_stdin: bool,
    pub inputs_display: &'a [String],
    pub output: Option<&'a str>,
    pub into: Option<&'a str>,
    pub overwrite: bool,
    pub explicit_format_non_plain: bool,
    pub to: Option<ExportFormat>,
    pub dry_run: bool,
    pub stdout_is_terminal: bool,
    pub files_from_stdin: bool,
    pub positional_stdin: bool,
}

fn usage_diag(id: DiagnosticId, msg: impl Into<String>) -> Diagnostic {
    Diagnostic::new(id, DiagnosticLocation::none(), msg)
}

/// Validates verb routing and option combinations before any I/O.
///
/// # Errors
/// Returns a usage or target-refused [`Diagnostic`] on invalid combinations.
pub fn validate_routing(input: &RoutingInput<'_>) -> Result<OutputRoute, Diagnostic> {
    if input.files_from_stdin && input.positional_stdin {
        return Err(usage_diag(
            DiagnosticId::UsageConflictingOptions,
            "Cannot read both module bytes ('-') and '--files-from -' from standard input.",
        ));
    }
    if let (Some(out), Some(dir)) = (input.output, input.into) {
        let v = input.verb.as_str();
        let mk = |flag, val| {
            let mut c = vec![v, flag, val];
            c.extend(input.inputs_display.iter().map(String::as_str));
            format_command(&c)
        };
        return Err(usage_diag(
            DiagnosticId::UsageConflictingOptions,
            "Cannot combine '--output' with '--into'.",
        )
        .with_repair(vec![mk("--output", out), mk("--into", dir)]));
    }
    match input.verb {
        VerbId::Help | VerbId::Explain | VerbId::Describe => {
            if input.output.is_some() || input.into.is_some() || input.overwrite {
                let v = input.verb.as_str();
                return Err(usage_diag(
                    DiagnosticId::UsageInapplicableOption,
                    format!("'{v}' does not accept --output, --into, or --overwrite."),
                )
                .with_repair(vec![format_command(&[v])]));
            }
            Ok(OutputRoute::StandardOutputText)
        }
        VerbId::Play => {
            if input.output.is_some() || input.into.is_some() || input.overwrite {
                let mut cmd = vec!["play"];
                cmd.extend(input.inputs_display.iter().map(String::as_str));
                return Err(usage_diag(
                    DiagnosticId::UsageInapplicableOption,
                    "'play' does not accept --output, --into, or --overwrite.",
                )
                .with_repair(vec![format_command(&cmd)]));
            }
            Ok(OutputRoute::AudioDevice)
        }
        VerbId::Info | VerbId::Check => {
            let name = input.verb.as_str();
            if input.into.is_some() {
                let mut cmd = vec![name];
                cmd.extend(input.inputs_display.iter().map(String::as_str));
                return Err(usage_diag(
                    DiagnosticId::UsageInapplicableOption,
                    format!("'{name}' writes one answer stream and does not accept --into."),
                )
                .with_repair(vec![format_command(&cmd)]));
            }
            match input.output {
                Some("-") | None if input.overwrite => Err(usage_diag(
                    DiagnosticId::UsageInapplicableOption,
                    format!(
                        "'--overwrite' requires a file destination; '{name}' is writing to standard output."
                    ),
                )),
                Some("-") | None => Ok(OutputRoute::StandardOutputText),
                Some(path) => Ok(OutputRoute::SingleFile {
                    path: path.to_owned(),
                    origin: PathOrigin::PersonNamed,
                }),
            }
        }
        VerbId::Render => validate_render_routing(input),
    }
}

fn validate_render_routing(input: &RoutingInput<'_>) -> Result<OutputRoute, Diagnostic> {
    if let Some(dir) = input.into {
        return Ok(OutputRoute::IntoDirectory {
            dir: dir.to_owned(),
        });
    }
    let multiple = input.input_count > 1;
    let make_into_repair = || {
        let dir = format!("{}s", input.to.unwrap_or(ExportFormat::Wav).key());
        let inputs: Vec<&str> = input.inputs_display.iter().map(String::as_str).collect();
        vec![render_command(input, &inputs, &["--into", &dir])]
    };

    if let Some(out_path) = input.output {
        if multiple {
            return Err(usage_diag(
                DiagnosticId::UsageOutputWithMultipleInputs,
                "'--output' cannot be used when rendering multiple modules.",
            )
            .with_repair(make_into_repair()));
        }
        if out_path == "-" {
            return check_binary_stream_flags(input, true);
        }
        render_format(input.to, Some(Path::new(out_path)))?;
        return Ok(OutputRoute::SingleFile {
            path: out_path.to_owned(),
            origin: PathOrigin::PersonNamed,
        });
    }

    if multiple {
        return Err(usage_diag(
            DiagnosticId::UsageRenderMultipleRequiresInto,
            "Rendering multiple modules requires '--into <DIR>'.",
        )
        .with_repair(make_into_repair()));
    }
    if input.stdout_is_terminal {
        if input.input_is_single_stdin {
            let format = input.to.unwrap_or(ExportFormat::Wav);
            let out = format!("out{}", format.extension());
            return Err(usage_diag(
                DiagnosticId::UsageBinaryStdoutTerminal,
                format!(
                    "Refused to write raw {} bytes from standard input to a terminal.",
                    format.name()
                ),
            )
            .with_repair(vec![render_command(input, &["-"], &["--output", &out])]));
        }
        return Ok(OutputRoute::DerivedWorkingDirFile);
    }
    check_binary_stream_flags(input, false)
}

fn render_command(input: &RoutingInput<'_>, inputs: &[&str], tail: &[&str]) -> String {
    let mut cmd = vec!["render"];
    cmd.extend_from_slice(inputs);
    if let Some(format) = input.to {
        cmd.extend(["--to", format.key()]);
    }
    cmd.extend_from_slice(tail);
    format_command(&cmd)
}

fn check_binary_stream_flags(
    input: &RoutingInput<'_>,
    explicit_dash: bool,
) -> Result<OutputRoute, Diagnostic> {
    let format = input.to.unwrap_or(ExportFormat::Wav);
    let (name, ext) = (format.name(), format.extension());
    let inputs: Vec<&str> = input.inputs_display.iter().map(String::as_str).collect();
    if !format.writes_head_first() {
        let file = format!("out{ext}");
        return Err(usage_diag(
            DiagnosticId::UsageInapplicableOption,
            format!(
                "{name} writes its head after the audio, so it needs a file, not standard output."
            ),
        )
        .with_repair(vec![render_command(input, &inputs, &["--output", &file])]));
    }
    if input.overwrite {
        return Err(usage_diag(
            DiagnosticId::UsageInapplicableOption,
            format!("'--overwrite' does not apply when streaming {name} bytes to standard output."),
        ));
    }
    if explicit_dash && input.stdout_is_terminal {
        let direct = if input.input_is_single_stdin {
            render_command(input, &["-"], &["--output", &format!("out{ext}")])
        } else {
            render_command(input, &inputs, &[])
        };
        let piped = format!(
            "{} > output{ext}",
            render_command(input, &inputs, &["--output", "-"])
        );
        return Err(usage_diag(
            DiagnosticId::UsageBinaryStdoutTerminal,
            format!("Refused to stream raw {name} bytes to a terminal."),
        )
        .with_repair(vec![direct, piped]));
    }
    if !input.dry_run && input.explicit_format_non_plain {
        return Err(usage_diag(
            DiagnosticId::UsageInapplicableOption,
            format!("'--format json|jsonl' cannot be combined with raw binary {name} output."),
        ));
    }
    Ok(OutputRoute::StandardOutputBinary)
}

/// Format to render: `--to`, else inferred from `output`'s extension, else WAV.
///
/// # Errors
/// Returns `target.unsupported_output_extension` for an unknown extension when `--to` is `None`.
pub fn render_format(
    to: Option<ExportFormat>,
    output: Option<&Path>,
) -> Result<ExportFormat, Diagnostic> {
    if let Some(format) = to {
        return Ok(format);
    }
    let Some(ext) = output
        .filter(|&path| path != Path::new("-"))
        .and_then(Path::extension)
        .and_then(|e| e.to_str())
    else {
        return Ok(ExportFormat::Wav);
    };
    let formats = ExportFormat::available();
    formats
        .iter()
        .copied()
        .find(|format| {
            format
                .extension()
                .strip_prefix('.')
                .is_some_and(|own| own.eq_ignore_ascii_case(ext))
        })
        .ok_or_else(|| {
            let display = output.map_or_else(String::new, |p| p.display().to_string());
            let written: Vec<&str> = formats.iter().map(|f| f.extension()).collect();
            Diagnostic::new(
                DiagnosticId::TargetUnsupportedOutputExtension,
                DiagnosticLocation::input(&display),
                format!(
                    "Output extension '.{ext}' names no format lighttracker writes ({}).",
                    written.join(", ")
                ),
            )
        })
}

/// # Errors
/// Returns a usage [`Diagnostic`] when routing is invalid.
pub fn validate_inspect_output_policy(
    is_check: bool,
    inputs_display: &[String],
    output: Option<&str>,
    overwrite: bool,
    files_from_stdin: bool,
    positional_stdin: bool,
) -> Result<OutputRoute, Diagnostic> {
    let verb = if is_check {
        VerbId::Check
    } else {
        VerbId::Info
    };
    validate_routing(&RoutingInput {
        verb,
        input_count: inputs_display.len(),
        input_is_single_stdin: inputs_display.len() == 1 && positional_stdin,
        inputs_display,
        output,
        into: None,
        overwrite,
        explicit_format_non_plain: false,
        to: None,
        dry_run: false,
        stdout_is_terminal: false,
        files_from_stdin,
        positional_stdin,
    })
}

/// # Errors
/// Returns a usage or target-refused [`Diagnostic`] when routing is invalid.
#[expect(
    clippy::too_many_arguments,
    reason = "forwards all render routing inputs into validate_routing without exposing schema::VerbId"
)]
pub fn validate_render_route_policy(
    input_count: usize,
    input_is_single_stdin: bool,
    inputs_display: &[String],
    output: Option<&str>,
    into: Option<&str>,
    overwrite: bool,
    explicit_format_non_plain: bool,
    to: Option<ExportFormat>,
    dry_run: bool,
    stdout_is_terminal: bool,
    files_from_stdin: bool,
    positional_stdin: bool,
) -> Result<OutputRoute, Diagnostic> {
    validate_routing(&RoutingInput {
        verb: VerbId::Render,
        input_count,
        input_is_single_stdin,
        inputs_display,
        output,
        into,
        overwrite,
        explicit_format_non_plain,
        to,
        dry_run,
        stdout_is_terminal,
        files_from_stdin,
        positional_stdin,
    })
}

impl OutputRoute {
    #[must_use]
    pub(crate) fn dest_flag(&self) -> Option<(&'static str, &str)> {
        match self {
            Self::SingleFile { path, .. } => Some(("--output", path.as_str())),
            Self::IntoDirectory { dir } => Some(("--into", dir.as_str())),
            Self::DerivedWorkingDirFile
            | Self::StandardOutputBinary
            | Self::StandardOutputText
            | Self::AudioDevice => None,
        }
    }

    #[must_use]
    pub(crate) const fn writes_to_disk(&self) -> bool {
        matches!(
            self,
            Self::SingleFile { .. } | Self::DerivedWorkingDirFile | Self::IntoDirectory { .. }
        )
    }
}
