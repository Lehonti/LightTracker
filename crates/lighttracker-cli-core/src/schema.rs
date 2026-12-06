use std::sync::OnceLock;

use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{
    INTERPOLATION_DEFAULT, INTERPOLATION_MODES, MAX_CHANNELS, MOD_FILTER_DEFAULT, MOD_FILTERS,
    MODULE_MAX_BYTES, PLAY_AS, PLAY_AS_DEFAULT, READ_FORMATS, STEREO_SEPARATION_LEAST,
    STEREO_SEPARATION_MOST, STEREO_SEPARATION_NEUTRAL,
};
use lighttracker_wav::{DITHER_SEED, EXPORT_RATE, WAV_MAX_FRAMES, WAV_MAX_SAMPLE_RATE};
use serde::Serialize;

use crate::descriptor::{self, DescriptorInfo, all_descriptor_infos};
use crate::diagnostics::{
    DIAGNOSTIC_CATALOG, DiagnosticGroup, DiagnosticId, DiagnosticSpec, ExitClass, Severity,
    diagnostic_spec,
};

pub const TOOL_NAME: &str = "lighttracker";
pub const TOOL_ABOUT: &str = "Inspect, check, render and play tracker music files.";
pub const SCHEMA_VERSION: &str = "lighttracker.cli@1";
pub const STEREO_SEPARATION_MIN: f64 = STEREO_SEPARATION_LEAST;
pub const STEREO_SEPARATION_MAX: f64 = STEREO_SEPARATION_MOST;
pub const STEREO_SEPARATION_RENDER_DEFAULT: f64 = STEREO_SEPARATION_NEUTRAL;
pub const STEREO_SEPARATION_PLAY_DEFAULT: f64 = STEREO_SEPARATION_NEUTRAL;
pub const MAX_CHANNEL_NUMBER: u8 = MAX_CHANNELS;
pub const DEFAULT_EXPORT_RATE: u32 = EXPORT_RATE;
pub const MAX_EXPORT_RATE: u32 = WAV_MAX_SAMPLE_RATE;
pub const DEFAULT_DITHER_SEED: u32 = DITHER_SEED;
pub const MAX_WAV_FRAMES: u64 = WAV_MAX_FRAMES;
pub const MAX_MODULE_BYTES: usize = MODULE_MAX_BYTES;
const INTERPOLATION_NAMES: [&str; INTERPOLATION_MODES.len()] = interpolation_names();
const MOD_FILTER_NAMES: [&str; MOD_FILTERS.len()] = mod_filter_names();
const PLAY_AS_NAMES: [&str; PLAY_AS.len()] = play_as_names();
const EXPORT_FORMAT_KEYS: [&str; available_format_count()] = export_format_keys();

#[expect(
    clippy::indexing_slicing,
    reason = "const evaluation indexes the formats strictly below their length"
)]
const fn available_format_count() -> usize {
    let (mut count, mut at) = (0_usize, 0_usize);
    while at < ExportFormat::ALL.len() {
        if ExportFormat::ALL[at].is_available() {
            count = count.saturating_add(1);
        }
        at = at.saturating_add(1);
    }
    count
}

#[expect(
    clippy::indexing_slicing,
    reason = "const evaluation reads below the formats' length and writes below the count of those available"
)]
const fn export_format_keys() -> [&'static str; available_format_count()] {
    let mut keys = [""; available_format_count()];
    let (mut next, mut at) = (0_usize, 0_usize);
    while at < ExportFormat::ALL.len() {
        let format = ExportFormat::ALL[at];
        if format.is_available() {
            keys[next] = format.key();
            next = next.saturating_add(1);
        }
        at = at.saturating_add(1);
    }
    keys
}

macro_rules! const_names {
    ($fn_name:ident, $table:ident) => {
        #[expect(
            clippy::indexing_slicing,
            reason = "const evaluation indexes both arrays strictly below their shared length"
        )]
        const fn $fn_name() -> [&'static str; $table.len()] {
            let mut names = [""; $table.len()];
            let mut at = 0;
            while at < $table.len() {
                names[at] = $table[at].name();
                at = at.saturating_add(1);
            }
            names
        }
    };
}

const_names!(interpolation_names, INTERPOLATION_MODES);
const_names!(mod_filter_names, MOD_FILTERS);
const_names!(play_as_names, PLAY_AS);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reach {
    Read,
    Run,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerbId {
    Info,
    Check,
    Render,
    Play,
    Help,
    Explain,
    Describe,
}

impl VerbId {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        verb_spec(self).name
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        VERBS
            .iter()
            .find(|verb| verb.name == raw)
            .map(|verb| verb.id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
enum OptionClass {
    Scope,
    Policy,
    Presentation,
    Io,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    Once,
    Count,
    Accumulate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionId {
    Help,
    Version,
    DryRun,
    Format,
    Color,
    Verbose,
    Quiet,
    Progress,
    FilesFrom,
    Null,
    Jobs,
    FailOn,
    To,
    Output,
    Into,
    Overwrite,
    Rate,
    Mute,
    StereoSeparation,
    Song,
    Interpolation,
    ModFilter,
    PlayAs,
    Seed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VerbSpec {
    pub id: VerbId,
    pub name: &'static str,
    pub(crate) reach: Reach,
    pub(crate) is_verdict: bool,
    pub(crate) operands: &'static str,
    pub(crate) accepts_files_from: bool,
    pub summary: &'static str,
    #[serde(skip)]
    pub(crate) help_summary: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OptionSpec {
    pub id: OptionId,
    pub long: &'static str,
    pub short: Option<char>,
    class: OptionClass,
    pub value_name: Option<&'static str>,
    pub choices: &'static [&'static str],
    pub default_display: Option<String>,
    pub repeat: RepeatMode,
    pub allow_negative_numbers: bool,
    pub verbs: &'static [VerbId],
    pub summary: String,
    #[serde(skip)]
    pub(crate) top_help: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ReflexSpec {
    pub(crate) spelling: &'static str,
    pub aliases: &'static [&'static str],
    pub(crate) diagnostic_id: DiagnosticId,
    replacement_hint: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VerbDiagnosticRule {
    pub id: DiagnosticId,
    severity: Severity,
    exit_class: ExitClass,
    #[serde(skip_serializing_if = "Option::is_none")]
    fail_on_warning_exit_class: Option<ExitClass>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TrackerKindSpec {
    pub tracker_kind: &'static str,
    pub(crate) tracker_display: &'static str,
    pub extension: &'static str,
}

const ALL_V: &[VerbId] = &[
    VerbId::Info,
    VerbId::Check,
    VerbId::Render,
    VerbId::Play,
    VerbId::Help,
    VerbId::Explain,
    VerbId::Describe,
];
const MOD_V: &[VerbId] = &[VerbId::Info, VerbId::Check, VerbId::Render, VerbId::Play];
const OUT_V: &[VerbId] = &[VerbId::Info, VerbId::Check, VerbId::Render];
const AUD_V: &[VerbId] = &[VerbId::Render, VerbId::Play];
const EXPORT_V: &[VerbId] = &[VerbId::Check, VerbId::Render];

macro_rules! define_verbs {
    ($( $id:ident => ($name:literal, $reach:ident, $verd:literal, $ops:literal, $ff:literal, $sum:expr, $hsum:expr) ),+ $(,)?) => {
        static VERBS: &[VerbSpec] = &[
            $( VerbSpec { id: VerbId::$id, name: $name, reach: Reach::$reach, is_verdict: $verd, operands: $ops, accepts_files_from: $ff, summary: $sum, help_summary: $hsum } ),+
        ];
        #[must_use]
        pub const fn verb_spec(id: VerbId) -> &'static VerbSpec {
            match id {
                $( VerbId::$id => &VerbSpec { id: VerbId::$id, name: $name, reach: Reach::$reach, is_verdict: $verd, operands: $ops, accepts_files_from: $ff, summary: $sum, help_summary: $hsum }, )+
            }
        }
    };
}

macro_rules! define_reflexes {
    ($( ($sp:literal, $al:expr, $id:ident, $hint:literal) ),+ $(,)?) => {
        static REFLEXES: &[ReflexSpec] = &[
            $( ReflexSpec { spelling: $sp, aliases: $al, diagnostic_id: DiagnosticId::$id, replacement_hint: $hint } ),+
        ];
    };
}

define_verbs! {
    Info => ("info", Read, false, "[INPUT]...", true, "Show a song's title, length, channels, instruments, warnings", "Show a song's title, length, channels, instruments, warnings"),
    Check => ("check", Read, true, "[INPUT]...", true, "Check module files for errors (and an export, with --to)", "Check module files for errors (and an export, with --to)"),
    Render => ("render", Run, false, "[INPUT]...", true, descriptor::RENDER_SUMMARY, descriptor::RENDER_HELP_SUMMARY),
    Play => ("play", Run, false, "[INPUT]...", true, "Play each module once (no looping) through your default audio output", "Play each module once (no looping) through your default audio output"),
    Help => ("help", Read, false, "[WORDS]...", false, "Show help or search commands and diagnostic IDs by keyword", "Search commands and diagnostic IDs (help <words>)"),
    Explain => ("explain", Read, false, "<DIAGNOSTIC_ID>", false, "Explain one diagnostic ID and how to fix it", "Explain one diagnostic ID (explain <id>)"),
    Describe => ("describe", Read, false, "", false, "Print this overview (or full machine schema with --format json)", "List supported module kinds, exit codes, and machine schema"),
}

pub(crate) fn format_bound_f64(value: f64) -> String {
    if matches!(
        value.fract().partial_cmp(&0.0),
        Some(core::cmp::Ordering::Equal)
    ) {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

macro_rules! option_table {
    ($( $id:ident => ($long:literal, $short:expr, $cls:ident, $val:expr, $ch:expr, $def:expr, $rep:ident, $neg:literal, $verbs:expr, $sum:expr, $th:expr) ),+ $(,)?) => {
        [
            $( OptionSpec {
                id: OptionId::$id,
                long: $long,
                short: $short,
                class: OptionClass::$cls,
                value_name: $val,
                choices: $ch,
                default_display: $def,
                repeat: RepeatMode::$rep,
                allow_negative_numbers: $neg,
                verbs: $verbs,
                summary: String::from($sum),
                top_help: $th,
            } ),+
        ]
    };
}

static OPTIONS: OnceLock<[OptionSpec; 24]> = OnceLock::new();

fn build_options() -> [OptionSpec; 24] {
    let s = |v: &str| Some(v.to_owned());
    let sep_min = format_bound_f64(STEREO_SEPARATION_MIN);
    let sep_max = format_bound_f64(STEREO_SEPARATION_MAX);
    let sep_default = format_bound_f64(STEREO_SEPARATION_RENDER_DEFAULT);

    option_table! {
        Help => ("--help", Some('h'), Presentation, None, &[], s("false"), Once, false, ALL_V, "Print help for the tool or a command", Some("Print help for the tool or a command")),
        Version => ("--version", None, Presentation, None, &[], s("false"), Once, false, ALL_V, "Print tool version, schema version, and build info", Some("Print tool version, schema version, and build info")),
        DryRun => ("--dry-run", Some('n'), Policy, None, &[], s("false"), Once, false, ALL_V, "Show what would happen without writing or playing", Some("Show what would happen without writing or playing")),
        Format => ("--format", None, Presentation, Some("KIND"), &["plain", "json", "jsonl"], s("plain"), Once, false, ALL_V, "Output format: plain|json|jsonl", Some("Output format: plain|json|jsonl (default: plain)")),
        Color => ("--color", None, Presentation, Some("WHEN"), &["auto", "always", "never"], s("auto"), Once, false, ALL_V, "Color: auto|always|never (honors NO_COLOR)", Some("Color: auto|always|never (default: auto; NO_COLOR)")),
        Verbose => ("--verbose", Some('v'), Presentation, None, &[], s("0"), Count, false, ALL_V, "Show extra detail on diagnostic stream (conflicts with -q)", Some("Show extra detail on stderr (repeatable)")),
        Quiet => ("--quiet", Some('q'), Presentation, None, &[], s("false"), Once, false, ALL_V, "Hide progress chatter (conflicts with -v)", Some("Hide progress chatter on stderr")),
        Progress => ("--progress", None, Presentation, None, &[], s("false"), Once, false, MOD_V, "Emit progress updates even when not attached to a terminal", None),
        FilesFrom => ("--files-from", None, Scope, Some("PATH"), &[], None, Once, false, MOD_V, "Read input paths from file or '-' (newline or NUL with --null)", None),
        Null => ("--null", None, Io, None, &[], s("false"), Once, false, MOD_V, "Split --files-from entries on NUL bytes", None),
        Jobs => ("--jobs", None, Policy, Some("N"), &[], s("1"), Once, true, OUT_V, "Parallel worker jobs (>= 1; output keeps input order)", None),
        FailOn => ("--fail-on", None, Policy, Some("SEVERITY"), &["error", "warning"], s("error"), Once, false, &[VerbId::Check], "Minimum finding severity that fails check: error|warning", None),
        To => ("--to", None, Scope, Some("FORMAT"), &EXPORT_FORMAT_KEYS, None, Once, false, EXPORT_V, format!("Export format: {} (render: from --output, else wav)", EXPORT_FORMAT_KEYS.join("|")), None),
        Output => ("--output", Some('o'), Io, Some("PATH"), &[], None, Once, false, OUT_V, "Write output to PATH or '-' (conflicts with --into)", None),
        Into => ("--into", None, Io, Some("DIR"), &[], None, Once, false, &[VerbId::Render], "Directory receiving one audio file per input (conflicts with --output)", None),
        Overwrite => ("--overwrite", None, Policy, None, &[], s("false"), Once, false, OUT_V, "Allow displacing an occupied output file (trashed if available)", None),
        Rate => ("--rate", None, Scope, Some("HZ"), &[], Some(DEFAULT_EXPORT_RATE.to_string()), Once, true, EXPORT_V, format!("Sample rate in Hz (1..={MAX_EXPORT_RATE}, as the format allows; default {DEFAULT_EXPORT_RATE})"), None),
        Mute => ("--mute", None, Scope, Some("CHANNEL"), &[], None, Accumulate, true, AUD_V, format!("Silence 1-based channel number (1..={MAX_CHANNEL_NUMBER}; repeatable)"), None),
        StereoSeparation => ("--stereo-separation", None, Scope, Some("PERCENT"), &[], Some(sep_default.clone()), Once, true, AUD_V, format!("Stereo separation percentage in {sep_min}..={sep_max} (default {sep_default})"), None),
        Song => ("--song", None, Scope, Some("N"), &[], s("1"), Once, true, AUD_V, "Song of each file, counted from 1 (a file may hold several)", None),
        Interpolation => ("--interpolation", None, Scope, Some("MODE"), &INTERPOLATION_NAMES, s(INTERPOLATION_DEFAULT.name()), Once, false, AUD_V, format!("How samples are read: {}", INTERPOLATION_NAMES.join("|")), None),
        ModFilter => ("--mod-filter", None, Scope, Some("MODEL"), &MOD_FILTER_NAMES, s(MOD_FILTER_DEFAULT.name()), Once, false, AUD_V, format!("MOD output filter: {}", MOD_FILTER_NAMES.join("|")), None),
        PlayAs => ("--play-as", None, Scope, Some("MODE"), &PLAY_AS_NAMES, s(PLAY_AS_DEFAULT.name()), Once, false, MOD_V, format!("Compatibility rules when reading files: {}", PLAY_AS_NAMES.join("|")), None),
        Seed => ("--seed", None, Scope, Some("U32"), &[], Some(DEFAULT_DITHER_SEED.to_string()), Once, true, &[VerbId::Render], format!("TPDF dither seed of WAV and FLAC (1..={})", u32::MAX), None),
    }
}

/// Returns `None` if `id` does not apply to `verb` or has no default.
#[must_use]
pub fn option_default_for_verb(id: OptionId, verb: VerbId) -> Option<String> {
    let spec = all_options().iter().find(|spec| spec.id == id)?;
    if !spec.verbs.contains(&verb) {
        return None;
    }
    if id == OptionId::StereoSeparation {
        return match verb {
            VerbId::Render => Some(format_bound_f64(STEREO_SEPARATION_RENDER_DEFAULT)),
            VerbId::Play => Some(format_bound_f64(STEREO_SEPARATION_PLAY_DEFAULT)),
            VerbId::Info | VerbId::Check | VerbId::Help | VerbId::Explain | VerbId::Describe => {
                None
            }
        };
    }
    spec.default_display.clone()
}

define_reflexes! {
    ("-f", &["-f", "--force"], UsageIncumbentReflexForce, "--overwrite"),
    ("-y", &["-y", "--yes"], UsageIncumbentReflexYes, ""),
    ("-i", &["-i", "--in-place"], UsageIncumbentReflexInPlace, "--output"),
    ("-r", &["-r", "-R", "--recursive"], UsageIncumbentReflexRecursive, ""),
    ("-0", &["-0"], UsageIncumbentReflexZero, "--null"),
    ("-V", &["-V"], UsageIncumbentReflexVersionShort, "--version"),
    ("--no-color", &["--no-color"], UsageIncumbentReflexNoColor, "--color never"),
}

#[must_use]
pub const fn all_verbs() -> &'static [VerbSpec] {
    VERBS
}

#[must_use]
pub fn all_options() -> &'static [OptionSpec] {
    OPTIONS.get_or_init(build_options).as_slice()
}

#[must_use]
pub const fn all_reflexes() -> &'static [ReflexSpec] {
    REFLEXES
}

#[must_use]
pub(crate) const fn all_diagnostics() -> &'static [DiagnosticSpec] {
    DIAGNOSTIC_CATALOG
}

#[must_use]
pub fn schema_descriptors() -> Vec<DescriptorInfo> {
    all_descriptor_infos()
}

#[must_use]
pub fn supported_trackers() -> Vec<TrackerKindSpec> {
    READ_FORMATS
        .iter()
        .map(|desc| TrackerKindSpec {
            tracker_kind: desc.short_name(),
            tracker_display: desc.tracker_name(),
            extension: desc.extension(),
        })
        .collect()
}

#[must_use]
pub fn verb_diagnostics(verb: VerbId) -> Vec<VerbDiagnosticRule> {
    DIAGNOSTIC_CATALOG
        .iter()
        .filter_map(|spec| diagnostic_rule_for_verb(verb, spec.id))
        .collect()
}

fn rule_default(id: DiagnosticId) -> VerbDiagnosticRule {
    let s = diagnostic_spec(id);
    VerbDiagnosticRule {
        id,
        severity: s.default_severity,
        exit_class: s.default_exit_class,
        fail_on_warning_exit_class: None,
    }
}

fn diagnostic_rule_for_verb(verb: VerbId, id: DiagnosticId) -> Option<VerbDiagnosticRule> {
    use DiagnosticGroup as G;
    let s = diagnostic_spec(id);
    if s.group == G::CommonRuntime {
        return Some(rule_default(id));
    }
    match (verb, s.group) {
        (
            VerbId::Info,
            G::MissingOperand | G::InputOrModuleError | G::ModuleWarning | G::FileWrite,
        )
        | (VerbId::Check, G::MissingOperand | G::ExportTarget | G::FileWrite)
        | (
            VerbId::Render,
            G::MissingOperand
            | G::InputOrModuleError
            | G::ModuleWarning
            | G::FileWrite
            | G::ExportTarget
            | G::RenderOnly
            | G::AudioOption,
        )
        | (
            VerbId::Play,
            G::MissingOperand
            | G::InputOrModuleError
            | G::ModuleWarning
            | G::AudioOption
            | G::PlayAudioEnv,
        )
        | (VerbId::Explain, G::MissingOperand | G::ExplainUnknown) => Some(rule_default(id)),
        (VerbId::Check, G::InputOrModuleError) => Some(VerbDiagnosticRule {
            id,
            severity: s.default_severity,
            exit_class: ExitClass::VerdictFailed,
            fail_on_warning_exit_class: None,
        }),
        (VerbId::Check, G::ModuleWarning) => Some(VerbDiagnosticRule {
            id,
            severity: s.default_severity,
            exit_class: ExitClass::Success,
            fail_on_warning_exit_class: Some(ExitClass::VerdictFailed),
        }),
        (
            VerbId::Info
            | VerbId::Check
            | VerbId::Render
            | VerbId::Play
            | VerbId::Help
            | VerbId::Explain
            | VerbId::Describe,
            G::CommonRuntime
            | G::MissingOperand
            | G::ExplainUnknown
            | G::InputOrModuleError
            | G::ModuleWarning
            | G::FileWrite
            | G::ExportTarget
            | G::RenderOnly
            | G::AudioOption
            | G::PlayAudioEnv,
        ) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verb_defaults_respect_applicability() {
        assert_eq!(
            option_default_for_verb(OptionId::StereoSeparation, VerbId::Info),
            None
        );
        assert_eq!(option_default_for_verb(OptionId::Rate, VerbId::Play), None);
        assert_eq!(
            option_default_for_verb(OptionId::Rate, VerbId::Render).as_deref(),
            Some(DEFAULT_EXPORT_RATE.to_string().as_str())
        );
    }
}
