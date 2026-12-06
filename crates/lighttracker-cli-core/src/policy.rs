use std::path::{Path, PathBuf};

use lighttracker_engine::{MODULE_MAX_BYTES, PlayAs, Song};

use crate::diagnostics::{
    Diagnostic, DiagnosticId, DiagnosticLocation, ExitClass, OccupiedPathReason, RepairKind,
    module_error_to_diagnostic,
};
use crate::ports::{
    BoundedRead, ExpandedOperand, FsEntryKind, FsError, FsPort, TrashPort, expand_path_operands,
    read_input_bounded,
};
use crate::request::InputOperand;
use crate::suggest::{format_alt_output_repair, format_overwrite_repair};

pub const FREE_SPACE_RESERVE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathOrigin {
    /// Explicitly named via `--output`.
    PersonNamed,
    /// Derived in working directory for single-file terminal `render`.
    DerivedDefault,
    /// Derived beneath `--into`.
    DerivedInto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathEntryKind {
    Missing,
    RegularFile,
    Symlink,
    Directory,
}

impl PathEntryKind {
    #[must_use]
    pub(crate) const fn from_fs_kind(kind: FsEntryKind) -> Self {
        match kind {
            FsEntryKind::Missing => Self::Missing,
            FsEntryKind::RegularFile | FsEntryKind::Other => Self::RegularFile,
            FsEntryKind::Symlink => Self::Symlink,
            FsEntryKind::Directory => Self::Directory,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OccupiedDecision {
    WriteFresh,
    TrashThenWrite,
    ReplaceInPlaceAtomic,
    Refuse(Diagnostic),
}

#[expect(
    clippy::too_many_arguments,
    reason = "policy decision combines path origin, entry kind, same-file check, trash availability, overwrite flag, display path, and repair context"
)]
#[must_use]
pub fn decide_occupied_path(
    origin: PathOrigin,
    entry: PathEntryKind,
    same_as_input: bool,
    trash_available: bool,
    overwrite: bool,
    display_path: &str,
    retry_overwrite_cmd: &str,
    alt_output_cmd: Option<&str>,
) -> OccupiedDecision {
    if same_as_input {
        let repairs = alt_output_cmd
            .map(|a| vec![a.to_owned()])
            .unwrap_or_default();
        return OccupiedDecision::Refuse(
            Diagnostic::new(
                DiagnosticId::UsageOutputIsInput,
                DiagnosticLocation::input(display_path),
                format!("Destination '{display_path}' resolves to the same file as an input."),
            )
            .with_repair(repairs),
        );
    }

    match entry {
        PathEntryKind::Missing => OccupiedDecision::WriteFresh,
        PathEntryKind::Directory => OccupiedDecision::Refuse(Diagnostic::new(
            DiagnosticId::OutputPathIsDirectory,
            DiagnosticLocation::input(display_path),
            format!("Destination '{display_path}' is an existing directory, not a file."),
        )),
        PathEntryKind::RegularFile | PathEntryKind::Symlink => match origin {
            PathOrigin::PersonNamed if trash_available => OccupiedDecision::TrashThenWrite,
            PathOrigin::PersonNamed if overwrite => OccupiedDecision::ReplaceInPlaceAtomic,
            PathOrigin::PersonNamed => refuse_occupied(
                display_path,
                OccupiedPathReason::NoSystemTrash,
                "Destination already exists and no system trash is available",
                retry_overwrite_cmd,
                alt_output_cmd,
            ),
            PathOrigin::DerivedDefault | PathOrigin::DerivedInto if !overwrite => {
                let (occupied_reason, kind) = if origin == PathOrigin::DerivedDefault {
                    (
                        OccupiedPathReason::DefaultOutputPath,
                        "the default output path",
                    )
                } else {
                    (
                        OccupiedPathReason::DerivedIntoPath,
                        "a derived --into output path",
                    )
                };
                refuse_occupied(
                    display_path,
                    occupied_reason,
                    &format!("Destination already exists at {kind}; no output index is kept"),
                    retry_overwrite_cmd,
                    alt_output_cmd,
                )
            }
            PathOrigin::DerivedDefault | PathOrigin::DerivedInto if trash_available => {
                OccupiedDecision::TrashThenWrite
            }
            PathOrigin::DerivedDefault | PathOrigin::DerivedInto => {
                OccupiedDecision::ReplaceInPlaceAtomic
            }
        },
    }
}

fn refuse_occupied(
    display_path: &str,
    occupied_reason: OccupiedPathReason,
    reason: &str,
    retry_overwrite_cmd: &str,
    alt_output_cmd: Option<&str>,
) -> OccupiedDecision {
    let mut repairs = vec![retry_overwrite_cmd.to_owned()];
    let mut repair_kinds = vec![RepairKind::Overwrite];
    if let Some(alt) = alt_output_cmd {
        repairs.push(alt.to_owned());
        repair_kinds.push(RepairKind::AlternateOutput);
    }
    OccupiedDecision::Refuse(
        Diagnostic::new(
            DiagnosticId::OutputPathOccupied,
            DiagnosticLocation::input(display_path),
            format!("{reason}: {display_path}."),
        )
        .with_occupied_reason(occupied_reason)
        .with_repair(repairs)
        .with_repair_kinds(repair_kinds),
    )
}

/// Checks that `available_bytes >= needed_bytes + FREE_SPACE_RESERVE_BYTES`.
///
/// # Errors
/// Returns `io.insufficient_space` if below the reserve.
pub fn check_free_space(
    available_bytes: u64,
    needed_bytes: u64,
    path_display: &str,
) -> Result<(), Diagnostic> {
    let required = needed_bytes.saturating_add(FREE_SPACE_RESERVE_BYTES);
    if available_bytes >= required {
        Ok(())
    } else {
        let shortfall = required.saturating_sub(available_bytes);
        Err(Diagnostic::new(
            DiagnosticId::IoInsufficientSpace,
            DiagnosticLocation::input(path_display),
            format!(
                "Insufficient free space for '{path_display}': need {required} bytes (including 64 MiB reserve), have {available_bytes}."
            ),
        )
        .with_distance(format!("{shortfall} bytes short")))
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "forwards occupied-path parameters and builds paste-safe overwrite and alternate-output repair commands"
)]
#[must_use]
pub(crate) fn evaluate_occupied_path_for_verb(
    verb_name: &str,
    inputs_display: &[String],
    dest_flag: Option<(&str, &str)>,
    alt_path_suggestion: Option<&str>,
    origin: PathOrigin,
    entry: PathEntryKind,
    same_as_input: bool,
    trash_available: bool,
    overwrite: bool,
    display_path: &str,
) -> OccupiedDecision {
    let retry = format_overwrite_repair(verb_name, inputs_display, dest_flag);
    let alt = alt_path_suggestion.and_then(|a| {
        inputs_display
            .first()
            .map(|first| format_alt_output_repair(verb_name, first, a))
    });
    decide_occupied_path(
        origin,
        entry,
        same_as_input,
        trash_available,
        overwrite,
        display_path,
        &retry,
        alt.as_deref(),
    )
}

#[must_use]
fn fs_error_to_input_diagnostic(input: &str, err: &FsError, exit_class: ExitClass) -> Diagnostic {
    let id = match err {
        FsError::NotFound(_) => DiagnosticId::InputNotFound,
        FsError::PermissionDenied(_)
        | FsError::IsDirectory(_)
        | FsError::AlreadyExists(_)
        | FsError::NoSpace(_)
        | FsError::Io(_) => DiagnosticId::InputUnreadable,
    };
    Diagnostic::new(id, DiagnosticLocation::input(input), err.to_string())
        .with_exit_class(exit_class)
}

pub(crate) enum ResolvedInput {
    File { display: String, path: PathBuf },
    StandardInput,
    Error(Diagnostic),
}

pub(crate) fn resolve_inputs(
    operands: &[InputOperand],
    fs: &dyn FsPort,
    exit_class: ExitClass,
) -> Vec<ResolvedInput> {
    let paths = operands.iter().map(|op| match op {
        InputOperand::Path(p) => Some(p.as_path()),
        InputOperand::StandardInput => None,
    });
    let refused = |id, d: &str, m: String| {
        ResolvedInput::Error(Diagnostic::at(id, d, m).with_exit_class(exit_class))
    };
    expand_path_operands(fs, paths)
        .into_iter()
        .map(|item| match item {
            ExpandedOperand::StandardInput => ResolvedInput::StandardInput,
            ExpandedOperand::File { display, path } => ResolvedInput::File { display, path },
            ExpandedOperand::EmptyDir(d) => {
                let m = format!("No supported tracker modules found under '{d}'.");
                refused(DiagnosticId::InputNoModulesFound, &d, m)
            }
            ExpandedOperand::Missing(d) => refused(
                DiagnosticId::InputNotFound,
                &d,
                format!("Input not found: {d}."),
            ),
            ExpandedOperand::Error { display, err } => {
                ResolvedInput::Error(fs_error_to_input_diagnostic(&display, &err, exit_class))
            }
        })
        .collect()
}

pub(crate) fn read_resolved_bytes(
    item: &ResolvedInput,
    fs: &dyn FsPort,
    stdin_bytes: Option<&[u8]>,
    err_exit: ExitClass,
) -> Result<(String, Vec<u8>), Diagnostic> {
    let (display, path) = match item {
        ResolvedInput::Error(diag) => return Err(diag.clone()),
        ResolvedInput::StandardInput => (String::from("-"), None),
        ResolvedInput::File { display, path } => (display.clone(), Some(path.as_path())),
    };
    let bytes = match read_input_bounded(fs, path, stdin_bytes, MODULE_MAX_BYTES) {
        Ok(BoundedRead::Bytes(bytes)) => bytes,
        Ok(BoundedRead::TooLarge { bytes }) => {
            return Err(Diagnostic::at(
                DiagnosticId::InputTooLarge,
                &display,
                format!("Input is {bytes} bytes, exceeding the 64 MiB cap."),
            )
            .with_exit_class(err_exit));
        }
        Err(err) => return Err(fs_error_to_input_diagnostic(&display, &err, err_exit)),
    };
    Ok((display, bytes))
}

pub(crate) fn open_resolved_song(
    item: &ResolvedInput,
    fs: &dyn FsPort,
    stdin_bytes: Option<&[u8]>,
    play_as: PlayAs,
    err_exit: ExitClass,
) -> Result<(String, Song), Diagnostic> {
    let (display, bytes) = read_resolved_bytes(item, fs, stdin_bytes, err_exit)?;
    Song::open_with(&bytes, play_as)
        .map(|song| (display.clone(), song))
        .map_err(|err| module_error_to_diagnostic(&display, err, err_exit))
}

pub(crate) fn apply_occupied_decision(
    decision: &OccupiedDecision,
    dest: &Path,
    display: &str,
    trash: &dyn TrashPort,
    warnings: &mut Vec<Diagnostic>,
) -> Result<(), Diagnostic> {
    match decision {
        OccupiedDecision::WriteFresh => Ok(()),
        OccupiedDecision::TrashThenWrite => match trash.move_to_trash(dest) {
            Ok(loc) => {
                warnings.push(Diagnostic::new(
                    DiagnosticId::OutputTrashedExisting,
                    DiagnosticLocation::input(display),
                    format!(
                        "Moved existing '{display}' to system trash at '{}'.",
                        loc.path
                    ),
                ));
                Ok(())
            }
            Err(err) => Err(Diagnostic::new(
                DiagnosticId::IoTrashFailed,
                DiagnosticLocation::input(display),
                err.to_string(),
            )),
        },
        OccupiedDecision::ReplaceInPlaceAtomic => {
            warnings.push(Diagnostic::new(
                DiagnosticId::OutputReplacedExisting,
                DiagnosticLocation::input(display),
                format!("Replaced existing '{display}' atomically (no system trash available)."),
            ));
            Ok(())
        }
        OccupiedDecision::Refuse(diag) => Err(diag.clone()),
    }
}

#[must_use]
pub fn fs_commit_error_diagnostic(display: &str, err: &FsError) -> Diagnostic {
    let id = match err {
        FsError::AlreadyExists(_) => DiagnosticId::OutputPathOccupied,
        FsError::NoSpace(_) => DiagnosticId::IoInsufficientSpace,
        FsError::NotFound(_)
        | FsError::PermissionDenied(_)
        | FsError::IsDirectory(_)
        | FsError::Io(_) => DiagnosticId::IoWriteFailed,
    };
    Diagnostic::new(id, DiagnosticLocation::input(display), err.to_string())
}
