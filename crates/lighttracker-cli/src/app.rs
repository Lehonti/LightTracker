use std::path::Path;
use std::process::ExitCode;

use lighttracker_cli_core::{
    diagnostics::{Diagnostic, DiagnosticId, DiagnosticLocation, ExitClass, Severity},
    help::{run_describe, run_explain, run_help},
    inspect::{
        CheckRecord, CheckReportEncoder, InfoRecord, InfoReportEncoder, run_check, run_info,
    },
    options::JobCount,
    play::run_play,
    policy::{check_free_space, fs_commit_error_diagnostic},
    ports::{ExpandedOperand, FsError, FsPort, TrashPort, expand_path_operands},
    render::{RenderRecord, run_render, run_render_into_target},
    request::{
        ColorChoice, InputOperand, Operation, OutputFormat, PlanDelta, RenderRequest, Response,
    },
    routing::{validate_inspect_output_policy, validate_render_route_policy},
    schema::MAX_MODULE_BYTES,
};
use lighttracker_transport::CpalAudioOutput;

use crate::exit::process_exit_code;
use crate::fs_os::{OsFs, read_files_from};
use crate::parser::{CliAction, FilesFromSpec, PresentationOptions, parse_args};
use crate::render_info::render_info_records;
use crate::render_plan::build_plan_summary;
use crate::render_view as view;
use crate::signals;
use crate::streams::{
    StreamConfig, StreamError, check_stdio_aliases, flush_stderr, flush_stdout, read_stdin_capped,
    write_stderr_str, write_stdout_bytes, write_stdout_str,
};
use crate::trash_os::OsTrash;

#[derive(Clone, Copy)]
struct RunEnv {
    pres: PresentationOptions,
    cfg: StreamConfig,
}

fn plain_diag(id: DiagnosticId, msg: impl Into<String>) -> Diagnostic {
    Diagnostic::new(id, DiagnosticLocation::none(), msg)
}

impl RunEnv {
    const fn ctx(self, exit_class: ExitClass) -> view::RenderCtx {
        view::RenderCtx {
            format: self.pres.format,
            exit_class,
            streams: self.cfg,
        }
    }

    fn emit_diags(self, diags: &[Diagnostic], nothing_changed: bool) -> Result<(), StreamError> {
        if diags.is_empty() {
            return Ok(());
        }
        let avail = OsTrash.is_available();
        let text =
            view::render_diagnostics(diags, self.pres.format, self.cfg, nothing_changed, avail)
                .map_err(|m| StreamError::Io(std::io::Error::other(m)))?;
        write_stderr_str(&text)?;
        flush_stderr()
    }

    fn err(self, diags: &[Diagnostic], ec: ExitClass) -> ExitClass {
        match self.emit_diags(diags, true) {
            Ok(()) => ec,
            Err(StreamError::BrokenPipe) => ExitClass::ClosedPipe,
            Err(StreamError::Io(_)) => ec.combine_batch(ExitClass::Failed),
        }
    }

    fn err1(self, d: Diagnostic) -> ExitClass {
        let ec = d.exit_class;
        self.err(&[d], ec)
    }

    fn emit_warnings(self, ws: &[Diagnostic]) -> ExitClass {
        let all_info = ws.iter().all(|w| w.severity == Severity::Info);
        if ws.is_empty() || (self.pres.quiet && all_info) {
            return ExitClass::Success;
        }
        match self.emit_diags(ws, false) {
            Ok(()) | Err(StreamError::BrokenPipe) => ExitClass::Success,
            Err(StreamError::Io(_)) => ExitClass::Failed,
        }
    }

    fn finish(self, res: Result<String, String>, ws: &[Diagnostic], ec: ExitClass) -> ExitClass {
        let text = match res {
            Ok(t) => t,
            Err(m) => return self.err1(plain_diag(DiagnosticId::InternalPanic, m)),
        };
        let io_ec = match write_stdout_str(&text).and_then(|()| flush_stdout()) {
            Ok(()) => ExitClass::Success,
            Err(StreamError::BrokenPipe) => return ExitClass::ClosedPipe,
            Err(StreamError::Io(e)) => {
                let d = plain_diag(DiagnosticId::IoFlushFailed, format!("Flush stdout: {e}"));
                self.err(&[d], ExitClass::Failed)
            }
        };
        ec.combine_batch(io_ec)
            .combine_batch(self.emit_warnings(ws))
    }

    fn emit_progress_jsonl(self, recs: &[RenderRecord], ec: ExitClass) -> ExitClass {
        if !(self.pres.progress && self.pres.format == OutputFormat::Jsonl && !self.pres.quiet) {
            return ec;
        }
        let prog: Vec<_> = recs
            .iter()
            .map(|r| (r.input.clone(), r.frames, r.frames))
            .collect();
        match view::format_progress_jsonl(&prog, ec) {
            Ok(ps) => match write_stderr_str(&ps).and_then(|()| flush_stderr()) {
                Ok(()) | Err(StreamError::BrokenPipe) => ec,
                Err(StreamError::Io(_)) => ec.combine_batch(ExitClass::Failed),
            },
            Err(m) => ec.combine_batch(self.err1(plain_diag(DiagnosticId::InternalPanic, m))),
        }
    }

    fn finish_render(self, recs: &[RenderRecord], ws: &[Diagnostic], ec: ExitClass) -> ExitClass {
        let done = self.finish(view::render_render_records(recs, self.ctx(ec)), ws, ec);
        if done == ExitClass::ClosedPipe {
            done
        } else {
            self.emit_progress_jsonl(recs, done)
        }
    }

    fn dispatch<T>(
        self,
        resp: Response<T>,
        f: impl FnOnce(&T, view::RenderCtx) -> Result<String, String>,
    ) -> ExitClass {
        match resp {
            Response::Ok {
                value: v,
                exit_class: c,
                warnings: w,
            } => self.finish(f(&v, self.ctx(c)), &w, c),
            Response::Planned {
                plan,
                exit_class: c,
            } => self.finish(view::render_plan(&plan, None, self.ctx(c)), &[], c),
            Response::Err {
                diagnostics: d,
                exit_class: c,
            } => self.err(&d, c),
        }
    }
}

#[must_use]
pub fn run_process() -> ExitCode {
    signals::install_panic_hook();
    let base = RunEnv {
        pres: PresentationOptions::default(),
        cfg: StreamConfig::detect(ColorChoice::Auto),
    };
    let _signal_guard = match signals::install_signal_handlers() {
        Ok(guard) => guard,
        Err(err) => {
            let m = format!("Install signal handlers: {err}");
            return process_exit_code(base.err1(plain_diag(DiagnosticId::InternalPanic, m)));
        }
    };
    let Ok(argv) = std::env::args_os()
        .map(std::ffi::OsString::into_string)
        .collect::<Result<Vec<_>, _>>()
    else {
        let d = plain_diag(
            DiagnosticId::UsageInvalidValue,
            "Argument is not valid UTF-8.",
        );
        return process_exit_code(base.err1(d));
    };
    let action = parse_args(&argv);
    let pres = match &action {
        CliAction::ShowTopHelp(p) | CliAction::ShowVersion(p) => *p,
        CliAction::ShowVerbHelp { presentation, .. }
        | CliAction::Run { presentation, .. }
        | CliAction::UsageError { presentation, .. } => *presentation,
    };
    signals::set_panic_output_format(pres.format);
    #[cfg(feature = "test-hooks")]
    maybe_trigger_test_panic();
    let (env, fmt) = (
        RunEnv {
            pres,
            cfg: StreamConfig::detect(pres.color),
        },
        pres.format,
    );
    let ec = match action {
        CliAction::ShowTopHelp(_) => {
            env.finish(view::render_top_help(fmt), &[], ExitClass::Success)
        }
        CliAction::ShowVerbHelp { verb, .. } => {
            env.finish(view::render_verb_help(verb, fmt), &[], ExitClass::Success)
        }
        CliAction::ShowVersion(_) => env.finish(view::render_version(fmt), &[], ExitClass::Success),
        CliAction::UsageError { diag, .. } => env.err1(diag),
        CliAction::Run {
            op,
            files_from: ff,
            raw_args: raw,
            ..
        } => run_op_inner(env, op, ff.as_ref(), &raw).unwrap_or_else(|d| env.err1(d)),
    };
    process_exit_code(signals::interrupted_exit_class().unwrap_or(ec))
}

#[cfg(feature = "test-hooks")]
#[expect(
    clippy::panic,
    reason = "deliberate panic trigger compiled strictly under test-hooks"
)]
fn maybe_trigger_test_panic() {
    if std::env::var_os("LIGHTTRACKER_TEST_FORCE_PANIC").is_some_and(|v| !v.is_empty()) {
        panic!("deliberate test-hooks panic");
    }
}

fn load_and_expand(
    inputs: &mut Vec<InputOperand>,
    ff: Option<&FilesFromSpec>,
    ec: ExitClass,
) -> Result<Vec<ExpandedOperand>, Diagnostic> {
    if let Some(spec) = ff {
        let d = spec.path.display().to_string();
        let ps = read_files_from(&spec.path, spec.null_delimited).map_err(|e| {
            Diagnostic::at(DiagnosticId::InputListUnreadable, &d, e.to_string()).with_exit_class(ec)
        })?;
        inputs.extend(ps.into_iter().map(InputOperand::Path));
    }
    let iter = inputs.iter().map(|op| match op {
        InputOperand::Path(p) => Some(p.as_path()),
        InputOperand::StandardInput => None,
    });
    Ok(expand_path_operands(&OsFs, iter))
}

fn finish_stdin(
    inputs: &[InputOperand],
    exp: &[ExpandedOperand],
    output: Option<&Path>,
    ec: ExitClass,
) -> Result<Option<Vec<u8>>, Diagnostic> {
    let has_in = inputs.contains(&InputOperand::StandardInput);
    check_stdio_aliases(exp, has_in, output)?;
    if !has_in {
        return Ok(None);
    }
    read_stdin_capped(MAX_MODULE_BYTES).map(Some).map_err(|e| {
        Diagnostic::at(DiagnosticId::InputUnreadable, "-", e.to_string()).with_exit_class(ec)
    })
}

fn prep_inspect(
    is_check: bool,
    inputs: &mut Vec<InputOperand>,
    ff: Option<&FilesFromSpec>,
    output: Option<&Path>,
    (overwrite, ff_stdin): (bool, bool),
) -> Result<Option<Vec<u8>>, Diagnostic> {
    let ec = if is_check {
        ExitClass::VerdictFailed
    } else {
        ExitClass::Failed
    };
    let exp = load_and_expand(inputs, ff, ec)?;
    let disp: Vec<String> = inputs.iter().map(InputOperand::display).collect();
    let out_s = output.map(|p| p.display().to_string());
    let pos_in = inputs.contains(&InputOperand::StandardInput);
    validate_inspect_output_policy(
        is_check,
        &disp,
        out_s.as_deref(),
        overwrite,
        ff_stdin,
        pos_in,
    )?;
    finish_stdin(inputs, &exp, output, ec)
}

fn run_op_inner(
    env: RunEnv,
    op: Operation,
    ff: Option<&FilesFromSpec>,
    raw: &[String],
) -> Result<ExitClass, Diagnostic> {
    let fcfg = StreamConfig::from_parts(env.pres.color, false, env.cfg.stderr_is_tty, true);
    let fctx = |ec| view::RenderCtx {
        format: env.pres.format,
        exit_class: ec,
        streams: fcfg,
    };
    Ok(match op {
        Operation::Help { words, dry_run } => {
            env.dispatch(run_help(&words, dry_run), view::render_help_doc)
        }
        Operation::Explain { id, dry_run } => {
            env.dispatch(run_explain(&id, dry_run), view::render_explain_doc)
        }
        Operation::Describe { dry_run } => {
            env.dispatch(run_describe(dry_run), view::render_describe)
        }
        Operation::Info(mut req) => {
            let f = (req.overwrite, req.files_from_stdin);
            let stdin = prep_inspect(false, &mut req.inputs, ff, req.output.as_deref(), f)?;
            let enc: InfoReportEncoder<'_> =
                &|r: &[InfoRecord], ec| render_info_records(r, fctx(ec)).map(String::into_bytes);
            let resp = run_info(&req, &OsFs, &OsTrash, stdin.as_deref(), Some(enc));
            env.dispatch(resp, |v, c| {
                v.output_confirmation.as_ref().map_or_else(
                    || render_info_records(&v.records, c),
                    |ok| view::render_output_confirmation(ok, c),
                )
            })
        }
        Operation::Check(mut req) => {
            let f = (req.overwrite, req.files_from_stdin);
            let stdin = prep_inspect(true, &mut req.inputs, ff, req.output.as_deref(), f)?;
            let enc: CheckReportEncoder<'_> = &|r: &[CheckRecord], fo, ec| {
                view::render_check_records(r, fo, fctx(ec)).map(String::into_bytes)
            };
            let resp = run_check(&req, &OsFs, &OsTrash, stdin.as_deref(), Some(enc));
            env.dispatch(resp, |v, c| {
                v.output_confirmation.as_ref().map_or_else(
                    || view::render_check_records(&v.records, v.fail_on, c),
                    |ok| view::render_output_confirmation(ok, c),
                )
            })
        }
        Operation::Render(req) => run_render_cmd(env, req, ff, raw)?,
        Operation::Play(mut req) => {
            let exp = load_and_expand(&mut req.inputs, ff, ExitClass::Failed)?;
            let stdin = finish_stdin(&req.inputs, &exp, None, ExitClass::Failed)?;
            let mut audio = CpalAudioOutput::new(signals::is_interrupted);
            let resp = run_play(&req, &OsFs, &mut audio, stdin.as_deref());
            env.dispatch(resp, |v, c| view::render_play_records(v, c))
        }
    })
}

fn prep_render(
    req: &mut RenderRequest,
    ff: Option<&FilesFromSpec>,
    stdout_tty: bool,
) -> Result<Option<Vec<u8>>, Diagnostic> {
    let exp = load_and_expand(&mut req.inputs, ff, ExitClass::Failed)?;
    if req.inputs.contains(&InputOperand::StandardInput) {
        let disp: Vec<String> = req.inputs.iter().map(InputOperand::display).collect();
        let (out_s, into_s) = (
            req.output.as_ref().map(|p| p.display().to_string()),
            req.into.as_ref().map(|p| p.display().to_string()),
        );
        let single_in =
            exp.len() == 1 && matches!(exp.first(), Some(ExpandedOperand::StandardInput));
        validate_render_route_policy(
            exp.len().max(1),
            single_in,
            &disp,
            out_s.as_deref(),
            into_s.as_deref(),
            req.overwrite,
            req.explicit_format_non_plain,
            req.to,
            req.dry_run,
            stdout_tty,
            req.files_from_stdin,
            true,
        )?;
    }
    finish_stdin(&req.inputs, &exp, req.output.as_deref(), ExitClass::Failed)
}

fn run_render_cmd(
    env: RunEnv,
    mut req: RenderRequest,
    ff: Option<&FilesFromSpec>,
    raw: &[String],
) -> Result<ExitClass, Diagnostic> {
    let stdin = prep_render(&mut req, ff, env.cfg.stdout_is_tty)?;
    let binary_stdout = req.into.is_none()
        && (req.output.as_deref() == Some(Path::new("-"))
            || (req.output.is_none() && !env.cfg.stdout_is_tty));
    let can_par = !req.dry_run
        && req.jobs.get() > 1
        && req.output.is_none()
        && !req.inputs.contains(&InputOperand::StandardInput);
    if can_par && let Some(ref dir) = req.into {
        return run_render_into_parallel(env, &req, dir);
    }
    let mut broken_pipe = false;
    let mut sink = |chunk: &[u8]| match write_stdout_bytes(chunk) {
        Ok(()) => Ok(()),
        Err(StreamError::BrokenPipe) => {
            broken_pipe = true;
            Err(FsError::Io(String::from("broken pipe")))
        }
        Err(StreamError::Io(e)) => Err(FsError::Io(e.to_string())),
    };
    let resp = run_render(
        &req,
        &OsFs,
        &OsTrash,
        stdin.as_deref(),
        env.cfg.stdout_is_tty,
        Some(&mut sink),
    );
    if broken_pipe {
        return Ok(ExitClass::ClosedPipe);
    }
    Ok(match resp {
        Response::Planned { plan, exit_class } => {
            let sum = build_plan_summary(&req, raw, stdin.as_deref());
            let out = view::render_plan(&plan, Some(&sum), env.ctx(exit_class));
            env.finish(out, &[], exit_class)
        }
        Response::Err {
            diagnostics: d,
            exit_class: c,
        } => env.err(&d, c),
        Response::Ok {
            value: v,
            exit_class: c,
            warnings: w,
        } if !binary_stdout => env.finish_render(&v, &w, c),
        Response::Ok {
            value: v,
            exit_class: c,
            warnings: w,
        } => {
            let fl = match flush_stdout() {
                Ok(()) => c,
                Err(StreamError::BrokenPipe) => return Ok(ExitClass::ClosedPipe),
                Err(StreamError::Io(e)) => {
                    return Err(plain_diag(DiagnosticId::IoFlushFailed, e.to_string()));
                }
            };
            env.emit_progress_jsonl(&v, fl)
                .combine_batch(env.emit_warnings(&w))
        }
    })
}

fn render_chunk(req: &RenderRequest, chunk: &[PlanDelta]) -> Vec<Response<RenderRecord>> {
    chunk
        .iter()
        .map(|d| match d.target.as_deref() {
            Some(dst) => {
                run_render_into_target(req, Path::new(&d.input), Path::new(dst), &OsFs, &OsTrash)
            }
            None => Response::single_err(plain_diag(
                DiagnosticId::InternalPanic,
                "Missing --into target.",
            )),
        })
        .collect()
}

fn run_render_into_parallel(
    env: RunEnv,
    req: &RenderRequest,
    into_dir: &Path,
) -> Result<ExitClass, Diagnostic> {
    let mut plan_req = req.clone();
    (plan_req.dry_run, plan_req.jobs) = (true, JobCount::ONE);
    let (plan, plan_ec) = match run_render(&plan_req, &OsFs, &OsTrash, None, false, None) {
        Response::Planned { plan, exit_class } => (plan, exit_class),
        Response::Err {
            diagnostics: d,
            exit_class: c,
        } => return Ok(env.err(&d, c)),
        Response::Ok { .. } => {
            return Err(plain_diag(
                DiagnosticId::InternalPanic,
                "Dry run returned Ok.",
            ));
        }
    };
    if plan.delta.is_empty() {
        return Ok(env.err(&plan.refusals, plan_ec));
    }
    let dir_d = into_dir.display().to_string();
    let map_e = |e: FsError| fs_commit_error_diagnostic(&dir_d, &e);
    if let Some(a) = OsFs.available_space(into_dir).map_err(map_e)? {
        check_free_space(a, plan.cost.bytes, &dir_d)?;
    }
    OsFs.ensure_dir(into_dir).map_err(map_e)?;
    let jobs = req.jobs.get().min(plan.delta.len()).max(1);
    let mut results = Vec::with_capacity(plan.delta.len());
    enum ChunkWork<'a> {
        Spawned(std::thread::ScopedJoinHandle<'a, Vec<Response<RenderRecord>>>),
        Inline(Vec<Response<RenderRecord>>),
    }
    std::thread::scope(|scope| {
        let hs: Vec<_> = plan
            .delta
            .chunks(plan.delta.len().div_ceil(jobs))
            .enumerate()
            .map(|(idx, c)| {
                match std::thread::Builder::new()
                    .name(format!("lt-render-{idx}"))
                    .spawn_scoped(scope, move || render_chunk(req, c))
                {
                    Ok(handle) => ChunkWork::Spawned(handle),
                    Err(_) => ChunkWork::Inline(render_chunk(req, c)),
                }
            })
            .collect();
        for work in hs {
            match work {
                ChunkWork::Spawned(h) => match h.join() {
                    Ok(part) => results.extend(part),
                    Err(_) => results.push(Response::single_err(plain_diag(
                        DiagnosticId::InternalPanic,
                        "Worker panicked.",
                    ))),
                },
                ChunkWork::Inline(part) => results.extend(part),
            }
        }
    });
    let (mut records, mut warnings, mut errors, mut ec) =
        (Vec::new(), Vec::new(), plan.refusals, plan_ec);
    for resp in results {
        match resp {
            Response::Ok {
                value: v,
                exit_class: c,
                warnings: w,
            } => {
                ec = ec.combine_batch(c);
                records.push(v);
                warnings.extend(w);
            }
            Response::Err {
                diagnostics: d,
                exit_class: c,
            } => {
                ec = ec.combine_batch(c);
                errors.extend(d);
            }
            Response::Planned { .. } => {}
        }
    }
    if records.is_empty() && !errors.is_empty() {
        return Ok(env.err(&errors, ec));
    }
    warnings.extend(errors);
    Ok(env.finish_render(&records, &warnings, ec))
}
