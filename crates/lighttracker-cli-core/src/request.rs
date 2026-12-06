use std::path::PathBuf;

use serde::Serialize;

use crate::descriptor::DescriptorInfo;
use crate::diagnostics::{Diagnostic, ExitClass};
use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{InterpolationMode, ModFilter, PlayAs};

use crate::options::{
    ChannelNumber, DitherSeed, JobCount, SampleRate, SongNumber, StereoSeparation,
};
use crate::schema::{Reach, VerbId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailOnSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputFormat {
    Plain,
    Json,
    Jsonl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorChoice {
    Auto,
    Always,
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputOperand {
    Path(PathBuf),
    StandardInput,
}

impl InputOperand {
    #[must_use]
    pub fn display(&self) -> String {
        match self {
            Self::Path(p) => p.display().to_string(),
            Self::StandardInput => String::from("-"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoRequest {
    pub inputs: Vec<InputOperand>,
    pub output: Option<PathBuf>,
    pub overwrite: bool,
    pub dry_run: bool,
    pub play_as: PlayAs,
    pub jobs: JobCount,
    pub files_from_stdin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRequest {
    pub inputs: Vec<InputOperand>,
    pub fail_on: FailOnSeverity,
    pub to: Option<ExportFormat>,
    pub rate: SampleRate,
    pub output: Option<PathBuf>,
    pub overwrite: bool,
    pub dry_run: bool,
    pub play_as: PlayAs,
    pub jobs: JobCount,
    pub files_from_stdin: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderRequest {
    pub inputs: Vec<InputOperand>,
    pub output: Option<PathBuf>,
    pub into: Option<PathBuf>,
    pub overwrite: bool,
    pub dry_run: bool,
    pub rate: SampleRate,
    pub muted: Vec<ChannelNumber>,
    pub stereo_separation: StereoSeparation,
    pub song: SongNumber,
    pub interpolation: InterpolationMode,
    pub mod_filter: ModFilter,
    pub play_as: PlayAs,
    pub seed: DitherSeed,
    /// True if `--seed` was passed (refused for undithered formats).
    pub explicit_seed: bool,
    /// Explicit `--to` format; `None` infers from `--output` extension, else WAV.
    pub to: Option<ExportFormat>,
    pub explicit_format_non_plain: bool,
    pub jobs: JobCount,
    pub files_from_stdin: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayRequest {
    pub inputs: Vec<InputOperand>,
    pub dry_run: bool,
    pub muted: Vec<ChannelNumber>,
    pub stereo_separation: StereoSeparation,
    pub song: SongNumber,
    pub interpolation: InterpolationMode,
    pub mod_filter: ModFilter,
    pub play_as: PlayAs,
    pub files_from_stdin: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Operation {
    Info(InfoRequest),
    Check(CheckRequest),
    Render(RenderRequest),
    Play(PlayRequest),
    Help { words: Vec<String>, dry_run: bool },
    Explain { id: String, dry_run: bool },
    Describe { dry_run: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct PlanCost {
    pub(crate) frames: u64,
    pub bytes: u64,
    pub free_space_reserve_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanDelta {
    pub input: String,
    pub(crate) action: String,
    pub target: Option<String>,
    pub(crate) bytes: Option<u64>,
    pub(crate) frames: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub verb: &'static str,
    reach: Reach,
    dry_run: bool,
    pub(crate) inputs: Vec<String>,
    pub delta: Vec<PlanDelta>,
    pub losses: Vec<String>,
    pub refusals: Vec<Diagnostic>,
    pub cost: PlanCost,
    pub inverse: Vec<String>,
    pub(crate) descriptor: Option<DescriptorInfo>,
}

impl Plan {
    #[must_use]
    pub(crate) fn for_info(
        inputs: Vec<String>,
        delta: Vec<PlanDelta>,
        refusals: Vec<Diagnostic>,
        cost: PlanCost,
    ) -> Self {
        Self::build(
            VerbId::Info,
            Reach::Read,
            inputs,
            delta,
            Vec::new(),
            refusals,
            cost,
            Vec::new(),
            None,
        )
    }

    #[must_use]
    pub(crate) fn for_check(
        inputs: Vec<String>,
        delta: Vec<PlanDelta>,
        refusals: Vec<Diagnostic>,
        cost: PlanCost,
        descriptor: Option<DescriptorInfo>,
    ) -> Self {
        Self::build(
            VerbId::Check,
            Reach::Read,
            inputs,
            delta,
            Vec::new(),
            refusals,
            cost,
            Vec::new(),
            descriptor,
        )
    }

    #[must_use]
    pub(crate) fn for_render(
        inputs: Vec<String>,
        delta: Vec<PlanDelta>,
        losses: Vec<String>,
        refusals: Vec<Diagnostic>,
        cost: PlanCost,
        inverse: Vec<String>,
        descriptor: DescriptorInfo,
    ) -> Self {
        Self::build(
            VerbId::Render,
            Reach::Run,
            inputs,
            delta,
            losses,
            refusals,
            cost,
            inverse,
            Some(descriptor),
        )
    }

    #[must_use]
    pub(crate) fn for_play(
        inputs: Vec<String>,
        delta: Vec<PlanDelta>,
        refusals: Vec<Diagnostic>,
    ) -> Self {
        Self::build(
            VerbId::Play,
            Reach::Run,
            inputs,
            delta,
            Vec::new(),
            refusals,
            PlanCost::default(),
            vec![String::from(
                "none (real-time audio playback cannot be reversed)",
            )],
            None,
        )
    }

    #[must_use]
    pub(crate) fn for_meta(verb: VerbId, inputs: Vec<String>, delta: Vec<PlanDelta>) -> Self {
        Self::build(
            verb,
            Reach::Read,
            inputs,
            delta,
            Vec::new(),
            Vec::new(),
            PlanCost::default(),
            Vec::new(),
            None,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal helper assembling all structured fields of Plan in one place"
    )]
    fn build(
        verb: VerbId,
        reach: Reach,
        inputs: Vec<String>,
        delta: Vec<PlanDelta>,
        losses: Vec<String>,
        refusals: Vec<Diagnostic>,
        cost: PlanCost,
        inverse: Vec<String>,
        descriptor: Option<DescriptorInfo>,
    ) -> Self {
        Self {
            verb: verb.as_str(),
            reach,
            dry_run: true,
            inputs,
            delta,
            losses,
            refusals,
            cost,
            inverse,
            descriptor,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlayRecord {
    pub input: String,
    pub rate: u32,
    pub channels: u16,
    pub frames: u64,
    pub(crate) stereo_separation: f64,
    /// 1-based song number.
    pub song: usize,
    pub interpolation: &'static str,
    pub mod_filter: &'static str,
    pub play_as: &'static str,
    pub(crate) muted: Vec<u8>,
    pub(crate) warnings: Vec<Diagnostic>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Response<T> {
    Ok {
        value: T,
        exit_class: ExitClass,
        warnings: Vec<Diagnostic>,
    },
    Planned {
        plan: Plan,
        exit_class: ExitClass,
    },
    Err {
        diagnostics: Vec<Diagnostic>,
        exit_class: ExitClass,
    },
}

impl<T> Response<T> {
    #[must_use]
    pub fn single_err(diag: Diagnostic) -> Self {
        Self::Err {
            exit_class: diag.exit_class,
            diagnostics: vec![diag],
        }
    }

    #[must_use]
    pub const fn exit_class(&self) -> ExitClass {
        match self {
            Self::Ok { exit_class, .. }
            | Self::Planned { exit_class, .. }
            | Self::Err { exit_class, .. } => *exit_class,
        }
    }
}
