use std::path::{Path, PathBuf};

use lighttracker_encoders::ExportFormat;
use serde::Serialize;

use crate::descriptor::{DescriptorInfo, format_descriptor};
use crate::diagnostics::{Diagnostic, DiagnosticId, DiagnosticLocation, ExitClass};
use crate::naming::{OutputNameTable, derive_output_name_with_digest};
use crate::policy::{
    FREE_SPACE_RESERVE_BYTES, OccupiedDecision, PathEntryKind, PathOrigin, ResolvedInput,
    apply_occupied_decision, check_free_space, evaluate_occupied_path_for_verb,
    fs_commit_error_diagnostic, resolve_inputs,
};
use crate::ports::{
    FsError, FsPort, InputIdentitySet, TrashPort, preserved_file_mode, same_file_identity,
};
use crate::render_song::{PreparedSong, RenderSink, prepare_song, render_blocks, song_extension};
use crate::request::{InputOperand, Plan, PlanCost, PlanDelta, RenderRequest, Response};
use crate::routing::{OutputRoute, render_format, validate_render_route_policy};
use crate::suggest::format_command;

const MID_WRITE_SPACE_CHECK_INTERVAL: u64 = 1024 * 1024;

pub type BinaryChunkSink<'a> = &'a mut dyn FnMut(&[u8]) -> Result<(), FsError>;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RenderRecord {
    pub input: String,
    pub output: String,
    export_format: &'static str,
    pub rate: u32,
    pub frames: u64,
    pub bytes: u64,
    stereo_separation: f64,
    song: usize,
    interpolation: &'static str,
    pub mod_filter: &'static str,
    pub play_as: &'static str,
    seed: Option<u32>,
    muted: Vec<u8>,
    descriptor: DescriptorInfo,
    warnings: Vec<Diagnostic>,
}

struct RenderCtx<'a> {
    req: &'a RenderRequest,
    format: ExportFormat,
    route: OutputRoute,
    raw_inputs: Vec<String>,
    input_identities: InputIdentitySet,
    fs: &'a dyn FsPort,
    trash: &'a dyn TrashPort,
    stdin_bytes: Option<&'a [u8]>,
}

fn push_diag(ec: &mut ExitClass, out: &mut Vec<Diagnostic>, diag: Diagnostic) {
    *ec = ec.combine_batch(diag.exit_class);
    out.push(diag);
}

fn check_port_space(fs: &dyn FsPort, path: &Path, need: u64, disp: &str) -> Result<(), Diagnostic> {
    fs.available_space(path)
        .map_err(|e| fs_commit_error_diagnostic(disp, &e))?
        .map_or(Ok(()), |avail| check_free_space(avail, need, disp))
}

fn make_record(
    req: &RenderRequest,
    format: ExportFormat,
    p: PreparedSong,
    (output, bytes): (String, u64),
    ws: Vec<Diagnostic>,
) -> RenderRecord {
    RenderRecord {
        input: p.display,
        output,
        export_format: format.key(),
        rate: req.rate.get(),
        frames: p.pass.frames(),
        bytes,
        stereo_separation: req.stereo_separation.get(),
        song: req.song.get(),
        interpolation: req.interpolation.name(),
        mod_filter: req.mod_filter.name(),
        play_as: req.play_as.name(),
        seed: format.is_dithered().then(|| req.seed.get()),
        muted: req.muted.iter().map(|c| c.get()).collect(),
        descriptor: format_descriptor(format).info,
        warnings: ws,
    }
}

fn refuse_format_options(req: &RenderRequest, format: ExportFormat) -> Result<(), Diagnostic> {
    let rate = req.rate.get();
    let mut repair = vec!["render"];
    let inputs: Vec<String> = req.inputs.iter().map(InputOperand::display).collect();
    repair.extend(inputs.iter().map(String::as_str));
    repair.extend(["--to", format.key()]);
    let (output, into) = (
        req.output.as_ref().map(|p| p.display().to_string()),
        req.into.as_ref().map(|p| p.display().to_string()),
    );
    if let Some(output) = output.as_deref() {
        repair.extend(["--output", output]);
    }
    if let Some(into) = into.as_deref() {
        repair.extend(["--into", into]);
    }
    if !format.accepts_rate(rate) {
        let m = format!(
            "{} cannot carry {rate} Hz; it takes {}.",
            format.name(),
            format.rate_words()
        );
        let default = lighttracker_wav::EXPORT_RATE.to_string();
        repair.extend(["--rate", &default]);
        return Err(Diagnostic::new(
            DiagnosticId::TargetUnsupportedRate,
            DiagnosticLocation::none(),
            m,
        )
        .with_repair(vec![format_command(&repair)]));
    }
    if req.explicit_seed && !format.is_dithered() {
        let m = format!(
            "'--seed' starts the dither of WAV and FLAC; {} codes the samples undithered.",
            format.name()
        );
        return Err(Diagnostic::new(
            DiagnosticId::UsageInapplicableOption,
            DiagnosticLocation::none(),
            m,
        )
        .with_repair(vec![format_command(&repair)]));
    }
    Ok(())
}

/// Renders one pre-planned `--into` input to `target` with [`PathOrigin::DerivedInto`] occupied-path rules.
#[must_use]
pub fn run_render_into_target(
    req: &RenderRequest,
    input: &Path,
    target: &Path,
    fs: &dyn FsPort,
    trash: &dyn TrashPort,
) -> Response<RenderRecord> {
    let (in_d, dst_d) = (input.display().to_string(), target.display().to_string());
    let dir = target
        .parent()
        .map_or_else(String::new, |p| p.display().to_string());
    let route = OutputRoute::IntoDirectory { dir };
    let (raw_inputs, input_paths) = (vec![in_d.clone()], vec![input.to_path_buf()]);
    let format = req.to.unwrap_or(ExportFormat::Wav);
    let ctx = RenderCtx {
        req,
        format,
        route,
        raw_inputs,
        input_identities: InputIdentitySet::new(input_paths),
        fs,
        trash,
        stdin_bytes: None,
    };
    let step = || -> Result<RenderRecord, Diagnostic> {
        let p = prepare_song(
            req,
            format,
            fs,
            None,
            &ResolvedInput::File {
                display: in_d,
                path: input.to_path_buf(),
            },
        )?;
        let mut ws = p.warnings.clone();
        let bytes = ctx.write_file(&p, target, &dst_d, PathOrigin::DerivedInto, &mut ws)?;
        Ok(make_record(req, format, p, (dst_d, bytes), ws))
    };
    match step() {
        Ok(value) => {
            let warnings = value.warnings.clone();
            Response::Ok {
                value,
                exit_class: ExitClass::Success,
                warnings,
            }
        }
        Err(d) => Response::single_err(d),
    }
}

#[must_use]
pub fn run_render(
    req: &RenderRequest,
    fs: &dyn FsPort,
    trash: &dyn TrashPort,
    stdin_bytes: Option<&[u8]>,
    stdout_is_terminal: bool,
    mut binary_sink: Option<BinaryChunkSink<'_>>,
) -> Response<Vec<RenderRecord>> {
    if req.inputs.is_empty() {
        let id = DiagnosticId::InputNoModulesFound;
        return Response::single_err(Diagnostic::at(
            id,
            "<input>",
            "No input modules were supplied.",
        ));
    }
    let raw_inputs: Vec<String> = req.inputs.iter().map(InputOperand::display).collect();
    let resolved = resolve_inputs(&req.inputs, fs, ExitClass::Failed);
    let input_paths: Vec<PathBuf> = resolved
        .iter()
        .filter_map(|i| match i {
            ResolvedInput::File { path, .. } => Some(path.clone()),
            ResolvedInput::StandardInput | ResolvedInput::Error(_) => None,
        })
        .collect();
    let (out_s, into_s) = (
        req.output.as_ref().map(|p| p.display().to_string()),
        req.into.as_ref().map(|p| p.display().to_string()),
    );
    let single_in =
        resolved.len() == 1 && matches!(resolved.first(), Some(ResolvedInput::StandardInput));
    if req.into.is_none()
        && resolved.len() == 1
        && let Some(p) = req.output.as_deref().filter(|&p| p != Path::new("-"))
    {
        let d = p.display().to_string();
        match same_file_identity(fs, p, &input_paths) {
            Ok(true) => {
                let ext = render_format(req.to, Some(p))
                    .unwrap_or(ExportFormat::Wav)
                    .extension();
                let alt = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(|s| format!("{s}-2{ext}"));
                let rep = alt
                    .as_deref()
                    .zip(raw_inputs.first())
                    .map(|(a, i)| vec![format_command(&["render", i, "--output", a])])
                    .unwrap_or_default();
                let m = format!("Destination '{d}' resolves to the same file as an input.");
                let diag = Diagnostic::at(DiagnosticId::UsageOutputIsInput, &d, m).with_repair(rep);
                return Response::single_err(diag);
            }
            Err(e) if !req.dry_run => {
                return Response::single_err(fs_commit_error_diagnostic(&d, &e));
            }
            Ok(false) | Err(_) => {}
        }
    }
    let route = match validate_render_route_policy(
        resolved.len(),
        single_in,
        &raw_inputs,
        out_s.as_deref(),
        into_s.as_deref(),
        req.overwrite,
        req.explicit_format_non_plain,
        req.to,
        req.dry_run,
        stdout_is_terminal,
        req.files_from_stdin,
        req.inputs.contains(&InputOperand::StandardInput),
    ) {
        Ok(r) => r,
        Err(d) => return Response::single_err(d),
    };
    let format = match render_format(req.to, req.output.as_deref())
        .and_then(|format| refuse_format_options(req, format).map(|()| format))
    {
        Ok(format) => format,
        Err(d) => return Response::single_err(d),
    };
    let ctx = RenderCtx {
        req,
        format,
        route,
        raw_inputs,
        input_identities: InputIdentitySet::new(input_paths),
        fs,
        trash,
        stdin_bytes,
    };
    let (mut prepared_list, mut errors, mut exit_class) =
        (Vec::new(), Vec::new(), ExitClass::Success);
    for item in &resolved {
        match prepare_song(req, format, fs, ctx.stdin_bytes, item) {
            Ok(p) => prepared_list.push(p),
            Err(d) => push_diag(&mut exit_class, &mut errors, d),
        }
    }
    if req.dry_run {
        return ctx.build_plan(prepared_list, errors, exit_class);
    }
    if prepared_list.is_empty() {
        return Response::Err {
            diagnostics: errors,
            exit_class,
        };
    }
    if let OutputRoute::IntoDirectory { ref dir } = ctx.route {
        let total = prepared_list
            .iter()
            .fold(0_u64, |a, p| a.saturating_add(p.max_bytes));
        let pre = check_port_space(fs, Path::new(dir), total, dir).and_then(|()| {
            fs.ensure_dir(Path::new(dir))
                .map_err(|e| fs_commit_error_diagnostic(dir, &e))
        });
        if let Err(d) = pre {
            return Response::single_err(d);
        }
    }
    let (mut records, mut all_warnings, mut taken) =
        (Vec::new(), Vec::new(), OutputNameTable::default());
    for prepared in prepared_list {
        let mut ws = prepared.warnings.clone();
        let res = match ctx.resolve_dest(&prepared, &mut taken) {
            None => match binary_sink.as_deref_mut() {
                None => Err(Diagnostic::at(
                    DiagnosticId::IoWriteFailed,
                    "-",
                    "Binary sink unavailable.",
                )),
                Some(sink) => {
                    let mut write =
                        |c: &[u8]| sink(c).map_err(|e| fs_commit_error_diagnostic("-", &e));
                    let out = RenderSink {
                        write: &mut write,
                        write_head: None,
                    };
                    render_blocks(&prepared, req, format, "-", out).map(|n| (String::from("-"), n))
                }
            },
            Some((path, disp, orig)) => ctx
                .write_file(&prepared, &path, &disp, orig, &mut ws)
                .map(|n| (disp, n)),
        };
        match res {
            Ok(written) => {
                all_warnings.extend(ws.iter().cloned());
                records.push(make_record(req, format, prepared, written, ws));
            }
            Err(d) => push_diag(&mut exit_class, &mut errors, d),
        }
    }
    if records.is_empty() && !errors.is_empty() {
        return Response::Err {
            diagnostics: errors,
            exit_class,
        };
    }
    all_warnings.extend(errors);
    Response::Ok {
        value: records,
        exit_class,
        warnings: all_warnings,
    }
}

impl RenderCtx<'_> {
    fn build_plan(
        &self,
        prepared: Vec<PreparedSong>,
        mut refusals: Vec<Diagnostic>,
        mut exit_class: ExitClass,
    ) -> Response<Vec<RenderRecord>> {
        let (mut deltas, mut inverses, mut taken) =
            (Vec::new(), Vec::new(), OutputNameTable::default());
        let (mut total_frames, mut total_bytes) = (0_u64, 0_u64);
        if prepared.is_empty()
            && let OutputRoute::SingleFile { path, origin } = &self.route
            && let Err(d) = self.eval_file_dest(Path::new(path), path, *origin, 0)
        {
            push_diag(&mut exit_class, &mut refusals, d);
        }
        for p in prepared {
            let frames = p.pass.frames();
            let key = self.format.key();
            let (action, target, inverse) = match self.resolve_dest(&p, &mut taken) {
                None => (
                    format!("stream_{key}"),
                    String::from("-"),
                    String::from("none (streamed to stdout)"),
                ),
                Some((path, disp, orig)) => {
                    let dec = match self.eval_file_dest(&path, &disp, orig, p.max_bytes) {
                        Ok((d, _)) => d,
                        Err(d) => {
                            push_diag(&mut exit_class, &mut refusals, d);
                            continue;
                        }
                    };
                    let inv = match dec {
                        OccupiedDecision::WriteFresh => format!("delete {disp}"),
                        OccupiedDecision::TrashThenWrite => {
                            format!("delete {disp} and restore previous file from system trash")
                        }
                        OccupiedDecision::ReplaceInPlaceAtomic => {
                            format!("none (existing file {disp} replaced without trash)")
                        }
                        OccupiedDecision::Refuse(_) => String::from("none"),
                    };
                    (format!("write_{key}"), disp, inv)
                }
            };
            total_frames = total_frames.saturating_add(frames);
            total_bytes = total_bytes.saturating_add(p.max_bytes);
            inverses.push(inverse);
            deltas.push(PlanDelta {
                input: p.display,
                action,
                target: Some(target),
                bytes: Some(p.max_bytes),
                frames: Some(frames),
            });
        }
        if let OutputRoute::IntoDirectory { ref dir } = self.route
            && total_bytes > 0
            && let Err(d) = check_port_space(self.fs, Path::new(dir), total_bytes, dir)
        {
            push_diag(&mut exit_class, &mut refusals, d);
        }
        let cost = PlanCost {
            frames: total_frames,
            bytes: total_bytes,
            free_space_reserve_bytes: u64::from(self.route.writes_to_disk())
                .saturating_mul(FREE_SPACE_RESERVE_BYTES),
        };
        let descriptor = format_descriptor(self.format);
        let losses = descriptor
            .loss_lines
            .iter()
            .map(|&s| s.to_owned())
            .collect();
        let plan = Plan::for_render(
            self.raw_inputs.clone(),
            deltas,
            losses,
            refusals,
            cost,
            inverses,
            descriptor.info,
        );
        Response::Planned { plan, exit_class }
    }

    fn eval_file_dest(
        &self,
        dest: &Path,
        display: &str,
        origin: PathOrigin,
        needed_bytes: u64,
    ) -> Result<(OccupiedDecision, Option<u32>), Diagnostic> {
        let io_err = |e: &FsError| fs_commit_error_diagnostic(display, e);
        let same = self
            .input_identities
            .contains_same_file(self.fs, dest)
            .map_err(|e| io_err(&e))?;
        let meta = self.fs.stat_nofollow(dest).map_err(|e| io_err(&e))?;
        let alt = (origin != PathOrigin::DerivedInto)
            .then(|| {
                let ext = self.format.extension();
                dest.file_stem()?.to_str().map(|s| format!("{s}-2{ext}"))
            })
            .flatten();
        let decision = evaluate_occupied_path_for_verb(
            "render",
            &self.raw_inputs,
            self.route.dest_flag(),
            alt.as_deref(),
            origin,
            PathEntryKind::from_fs_kind(meta.kind),
            same,
            self.trash.is_available(),
            self.req.overwrite,
            display,
        );
        if let OccupiedDecision::Refuse(diag) = decision {
            return Err(diag);
        }
        check_port_space(self.fs, dest, needed_bytes, display)?;
        Ok((decision, preserved_file_mode(meta)))
    }

    fn write_file(
        &self,
        prepared: &PreparedSong,
        dest: &Path,
        display: &str,
        origin: PathOrigin,
        warnings: &mut Vec<Diagnostic>,
    ) -> Result<u64, Diagnostic> {
        let (decision, mode) = self.eval_file_dest(dest, display, origin, prepared.max_bytes)?;
        let io_err = |e: FsError| fs_commit_error_diagnostic(display, &e);
        let stream = std::cell::RefCell::new(
            self.fs
                .begin_atomic_stream(dest, self.req.overwrite, mode)
                .map_err(io_err)?,
        );
        let (mut written, mut next_check) = (0_u64, MID_WRITE_SPACE_CHECK_INTERVAL);
        let mut write = |chunk: &[u8]| {
            stream.borrow_mut().write_chunk(chunk).map_err(io_err)?;
            written = written.saturating_add(u64::try_from(chunk.len()).unwrap_or(0));
            if written >= next_check {
                next_check = written.saturating_add(MID_WRITE_SPACE_CHECK_INTERVAL);
                let rem = prepared.max_bytes.saturating_sub(written);
                check_port_space(self.fs, dest, rem, display)?;
            }
            Ok(())
        };
        let mut write_head = |head: &[u8]| stream.borrow_mut().write_head(head).map_err(io_err);
        let sink = RenderSink {
            write: &mut write,
            write_head: Some(&mut write_head),
        };
        let res = render_blocks(prepared, self.req, self.format, display, sink).and_then(|n| {
            apply_occupied_decision(&decision, dest, display, self.trash, warnings).map(|()| n)
        });
        let stream = stream.into_inner();
        match res {
            Ok(n) => stream.commit().map(|()| n).map_err(io_err),
            Err(diag) => {
                stream.abort();
                Err(diag)
            }
        }
    }

    fn resolve_dest(
        &self,
        p: &PreparedSong,
        taken: &mut OutputNameTable,
    ) -> Option<(PathBuf, String, PathOrigin)> {
        let extension = song_extension(self.req.song, self.format);
        let mut derive = || {
            derive_output_name_with_digest(&p.display, &p.content_digest, &extension, taken)
                .filename
        };
        let (path, origin) = match &self.route {
            OutputRoute::StandardOutputBinary
            | OutputRoute::StandardOutputText
            | OutputRoute::AudioDevice => return None,
            OutputRoute::SingleFile { path, origin } => (PathBuf::from(path), *origin),
            OutputRoute::DerivedWorkingDirFile => (
                PathBuf::from(format!("./{}", derive())),
                PathOrigin::DerivedDefault,
            ),
            OutputRoute::IntoDirectory { dir } => {
                (Path::new(dir).join(derive()), PathOrigin::DerivedInto)
            }
        };
        Some((path.clone(), path.display().to_string(), origin))
    }
}
