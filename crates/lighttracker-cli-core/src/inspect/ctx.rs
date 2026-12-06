use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::descriptor::DescriptorInfo;
use crate::diagnostics::{Diagnostic, DiagnosticId, ExitClass};
use crate::policy::{
    FREE_SPACE_RESERVE_BYTES, OccupiedDecision, PathEntryKind, PathOrigin, ResolvedInput,
    apply_occupied_decision, check_free_space, evaluate_occupied_path_for_verb,
    fs_commit_error_diagnostic, resolve_inputs,
};
use crate::ports::{FsPort, TrashPort, preserved_file_mode, same_file_identity};
use crate::request::{InputOperand, Plan, PlanCost, PlanDelta};
use crate::routing::{OutputRoute, validate_inspect_output_policy};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OutputConfirmation {
    pub verb: &'static str,
    pub output: String,
    pub bytes: u64,
    inputs: Vec<String>,
    warnings: Vec<Diagnostic>,
}

pub(super) struct InspectCtx<'a> {
    is_check: bool,
    inputs_display: Vec<String>,
    file_paths: Vec<PathBuf>,
    pub(super) resolved: Vec<ResolvedInput>,
    route: OutputRoute,
    overwrite: bool,
    fs: &'a dyn FsPort,
    trash: &'a dyn TrashPort,
}

impl<'a> InspectCtx<'a> {
    fn verb_name(&self) -> &'static str {
        if self.is_check { "check" } else { "info" }
    }

    pub(super) const fn err_exit(&self) -> ExitClass {
        if self.is_check {
            ExitClass::VerdictFailed
        } else {
            ExitClass::Failed
        }
    }

    pub(super) fn prepare(
        is_check: bool,
        inputs: &[InputOperand],
        output: Option<&Path>,
        overwrite: bool,
        files_from_stdin: bool,
        fs: &'a dyn FsPort,
        trash: &'a dyn TrashPort,
    ) -> Result<Self, Diagnostic> {
        let inputs_display: Vec<String> = inputs.iter().map(InputOperand::display).collect();
        let pos_stdin = inputs.contains(&InputOperand::StandardInput);
        let out_str = output.map(|p| p.display().to_string());
        let route = validate_inspect_output_policy(
            is_check,
            &inputs_display,
            out_str.as_deref(),
            overwrite,
            files_from_stdin,
            pos_stdin,
        )?;
        let err_exit = if is_check {
            ExitClass::VerdictFailed
        } else {
            ExitClass::Failed
        };
        if inputs.is_empty() {
            return Err(Diagnostic::at(
                DiagnosticId::InputNoModulesFound,
                "<input>",
                "No input modules were supplied.",
            )
            .with_exit_class(err_exit));
        }
        let resolved = resolve_inputs(inputs, fs, err_exit);
        let file_paths = resolved
            .iter()
            .filter_map(|r| match r {
                ResolvedInput::File { path, .. } => Some(path.clone()),
                ResolvedInput::StandardInput | ResolvedInput::Error(_) => None,
            })
            .collect();
        Ok(Self {
            is_check,
            inputs_display,
            file_paths,
            resolved,
            route,
            overwrite,
            fs,
            trash,
        })
    }

    pub(super) fn preflight_output(&self) -> Result<(), Diagnostic> {
        if let OutputRoute::SingleFile { path, .. } = &self.route {
            self.check_output_policy(Path::new(path), 0)?;
        }
        Ok(())
    }

    fn check_output_policy(
        &self,
        dest: &Path,
        needed_bytes: u64,
    ) -> Result<(OccupiedDecision, Option<u32>), Diagnostic> {
        let out_disp = dest.display().to_string();
        let io_err = |e: &_| fs_commit_error_diagnostic(&out_disp, e);
        let same = same_file_identity(self.fs, dest, &self.file_paths).map_err(|e| io_err(&e))?;
        let meta = self.fs.stat_nofollow(dest).map_err(|e| io_err(&e))?;
        let decision = evaluate_occupied_path_for_verb(
            self.verb_name(),
            &self.inputs_display,
            Some(("--output", &out_disp)),
            None,
            PathOrigin::PersonNamed,
            PathEntryKind::from_fs_kind(meta.kind),
            same,
            self.trash.is_available(),
            self.overwrite,
            &out_disp,
        );
        if let OccupiedDecision::Refuse(diag) = decision {
            return Err(diag);
        }
        if let Some(avail) = self.fs.available_space(dest).map_err(|e| io_err(&e))? {
            check_free_space(avail, needed_bytes, &out_disp)?;
        }
        Ok((decision, preserved_file_mode(meta)))
    }

    pub(super) fn write_report(
        &self,
        encode: impl FnOnce() -> Option<Result<Vec<u8>, String>>,
        warnings: &mut Vec<Diagnostic>,
    ) -> Result<Option<OutputConfirmation>, Diagnostic> {
        let OutputRoute::SingleFile { path, .. } = &self.route else {
            return Ok(None);
        };
        let encoded = match encode() {
            Some(Ok(bytes)) => bytes,
            Some(Err(msg)) => return Err(Diagnostic::at(DiagnosticId::IoWriteFailed, path, msg)),
            None => {
                return Err(Diagnostic::at(
                    DiagnosticId::InternalPanic,
                    path,
                    "Missing report encoder for --output file.",
                ));
            }
        };
        let dest = Path::new(path);
        let io_err = |e: &_| fs_commit_error_diagnostic(path, e);
        let encoded_len = u64::try_from(encoded.len()).unwrap_or(u64::MAX);
        let (decision, mode) = self.check_output_policy(dest, encoded_len)?;
        let mut stream = self
            .fs
            .begin_atomic_stream(dest, self.overwrite, mode)
            .map_err(|e| io_err(&e))?;
        let res = stream
            .write_chunk(&encoded)
            .map_err(|e| io_err(&e))
            .and_then(|()| apply_occupied_decision(&decision, dest, path, self.trash, warnings));
        if let Err(diag) = res {
            stream.abort();
            return Err(diag);
        }
        stream.commit().map_err(|e| io_err(&e))?;
        Ok(Some(OutputConfirmation {
            verb: self.verb_name(),
            output: path.clone(),
            bytes: encoded_len,
            inputs: self.inputs_display.clone(),
            warnings: warnings.clone(),
        }))
    }

    pub(super) fn build_plan(
        &self,
        target_label: Option<String>,
        descriptor: Option<DescriptorInfo>,
    ) -> (Plan, ExitClass) {
        let action = if self.is_check {
            "check_module"
        } else {
            "read_info"
        };
        let (mut refusals, mut deltas, mut exit_class) =
            (Vec::new(), Vec::new(), ExitClass::Success);
        if let OutputRoute::SingleFile { path, .. } = &self.route
            && let Err(diag) = self.check_output_policy(Path::new(path), 0)
        {
            exit_class = exit_class.combine_batch(diag.exit_class);
            refusals.push(diag);
        }
        for item in &self.resolved {
            let input_name = match item {
                ResolvedInput::Error(diag) => {
                    exit_class = exit_class.combine_batch(diag.exit_class);
                    refusals.push(diag.clone());
                    continue;
                }
                ResolvedInput::File { display, .. } => display.clone(),
                ResolvedInput::StandardInput => String::from("-"),
            };
            deltas.push(PlanDelta {
                input: input_name,
                action: String::from(action),
                target: target_label.clone(),
                bytes: None,
                frames: None,
            });
        }
        let reserve = if matches!(self.route, OutputRoute::SingleFile { .. }) {
            FREE_SPACE_RESERVE_BYTES
        } else {
            0
        };
        let cost = PlanCost {
            frames: 0,
            bytes: 0,
            free_space_reserve_bytes: reserve,
        };
        let plan = if self.is_check {
            Plan::for_check(
                self.inputs_display.clone(),
                deltas,
                refusals,
                cost,
                descriptor,
            )
        } else {
            Plan::for_info(self.inputs_display.clone(), deltas, refusals, cost)
        };
        (plan, exit_class)
    }
}
