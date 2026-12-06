use lighttracker_encoders::ExportFormat;
use lighttracker_wav::WAV_MAX_FRAMES;
use serde::Serialize;

use crate::descriptor::{DescriptorInfo, format_descriptor};
use crate::diagnostics::{
    Diagnostic, DiagnosticId, DiagnosticLocation, ExitClass, Severity, song_warnings,
};
use crate::inspect::ctx::{InspectCtx, OutputConfirmation};
use crate::policy::open_resolved_song;
use crate::ports::{FsPort, TrashPort};
use crate::request::{CheckRequest, FailOnSeverity, Response};
use crate::suggest::format_command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckVerdict {
    Passed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckRecord {
    pub input: String,
    pub verdict: CheckVerdict,
    target: Option<&'static str>,
    descriptor: Option<DescriptorInfo>,
    pub findings: Vec<Diagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckOutcome {
    pub records: Vec<CheckRecord>,
    pub fail_on: FailOnSeverity,
    pub output_confirmation: Option<OutputConfirmation>,
}

pub type CheckReportEncoder<'a> =
    &'a dyn Fn(&[CheckRecord], FailOnSeverity, ExitClass) -> Result<Vec<u8>, String>;

#[must_use]
pub fn run_check(
    req: &CheckRequest,
    fs: &dyn FsPort,
    trash: &dyn TrashPort,
    stdin_bytes: Option<&[u8]>,
    report_encoder: Option<CheckReportEncoder<'_>>,
) -> Response<CheckOutcome> {
    let ctx = match InspectCtx::prepare(
        true,
        &req.inputs,
        req.output.as_deref(),
        req.overwrite,
        req.files_from_stdin,
        fs,
        trash,
    ) {
        Ok(c) => c,
        Err(diag) => return Response::single_err(diag),
    };
    let wav_desc = req.to.map(|format| format_descriptor(format).info);
    let target = req.to.map(ExportFormat::key);
    if let Some(format) = req.to
        && !format.accepts_rate(req.rate.get())
    {
        let rate = req.rate.get();
        let m = format!(
            "{} cannot carry {rate} Hz; it takes {}.",
            format.name(),
            format.rate_words()
        );
        return Response::single_err(Diagnostic::new(
            DiagnosticId::TargetUnsupportedRate,
            DiagnosticLocation::none(),
            m,
        ));
    }
    if req.dry_run {
        let (plan, exit_class) = ctx.build_plan(target.map(String::from), wav_desc);
        return Response::Planned { plan, exit_class };
    }
    if let Err(diag) = ctx.preflight_output() {
        return Response::single_err(diag);
    }

    let (mut records, mut exit_class) = (Vec::new(), ExitClass::Success);
    for item in &ctx.resolved {
        let (input, verdict, findings) = match open_resolved_song(
            item,
            fs,
            stdin_bytes,
            req.play_as,
            ExitClass::VerdictFailed,
        ) {
            Ok((display, song)) => {
                let mut findings = song_warnings(&display, &song);
                let mut failed = req.fail_on == FailOnSeverity::Warning
                    && findings.iter().any(|d| d.severity == Severity::Warning);
                if failed {
                    exit_class = exit_class.combine_batch(ExitClass::VerdictFailed);
                }
                if req.to == Some(ExportFormat::Wav) {
                    let pass = song.measure_pass(f64::from(req.rate.get()));
                    if pass.frames() > WAV_MAX_FRAMES {
                        failed = true;
                        let diag = wav_limit_diag(&display, pass.frames(), req.rate.get());
                        exit_class = exit_class.combine_batch(diag.exit_class);
                        findings.push(diag);
                    }
                }
                let verdict = if failed {
                    CheckVerdict::Failed
                } else {
                    CheckVerdict::Passed
                };
                (display, verdict, findings)
            }
            Err(diag) => {
                let input = diag
                    .location
                    .input
                    .clone()
                    .unwrap_or_else(|| String::from("<input>"));
                exit_class = exit_class.combine_batch(ExitClass::VerdictFailed);
                (
                    input,
                    CheckVerdict::Failed,
                    vec![diag.with_exit_class(ExitClass::VerdictFailed)],
                )
            }
        };
        records.push(CheckRecord {
            input,
            verdict,
            target,
            descriptor: wav_desc,
            findings,
        });
    }

    let mut run_warnings = Vec::new();
    let output_confirmation = match ctx.write_report(
        || report_encoder.map(|enc| enc(&records, req.fail_on, exit_class)),
        &mut run_warnings,
    ) {
        Ok(c) => c,
        Err(diag) => return Response::single_err(diag),
    };
    Response::Ok {
        value: CheckOutcome {
            records,
            fail_on: req.fail_on,
            output_confirmation,
        },
        exit_class,
        warnings: run_warnings,
    }
}

fn wav_limit_diag(input: &str, frames: u64, rate: u32) -> Diagnostic {
    let over = frames.saturating_sub(WAV_MAX_FRAMES);
    let lower = (rate / 2).max(1).to_string();
    let msg = format!(
        "Measured pass is {frames} frames at {rate} Hz, exceeding WAV limit of {WAV_MAX_FRAMES} frames."
    );
    Diagnostic::at(DiagnosticId::TargetWavFrameLimitExceeded, input, msg)
        .with_distance(format!("{over} frames over WAV limit"))
        .with_repair(vec![format_command(&["render", "--rate", &lower, input])])
}
