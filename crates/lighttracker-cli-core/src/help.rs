use core::fmt::Write as _;

use serde::Serialize;

use crate::descriptor::{DescriptorInfo, all_descriptor_infos};
use crate::diagnostics::{
    ALL_EXIT_CLASSES, DIAGNOSTIC_CATALOG, Diagnostic, DiagnosticId, DiagnosticLocation,
    DiagnosticSpec, ExitClass, Severity, diagnostic_spec,
};
use crate::request::{Plan, PlanDelta, Response};
use crate::schema::{
    DEFAULT_EXPORT_RATE, OptionSpec, Reach, ReflexSpec, SCHEMA_VERSION, TOOL_ABOUT, TOOL_NAME,
    TrackerKindSpec, VerbDiagnosticRule, VerbId, VerbSpec, all_diagnostics, all_options,
    all_reflexes, all_verbs, supported_trackers, verb_diagnostics, verb_spec,
};
use crate::suggest::{format_command, suggest_diagnostic_id};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HelpEntry {
    pub kind: &'static str,
    pub name: String,
    pub summary: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HelpDocument {
    pub query: Vec<String>,
    pub verb: Option<VerbSpec>,
    pub matches: Vec<HelpEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExplainDocument {
    id: DiagnosticId,
    pub code: &'static str,
    pub severity: Severity,
    pub default_exit_class: ExitClass,
    pub summary: &'static str,
    pub guidance: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DescribeVerb {
    id: VerbId,
    name: &'static str,
    reach: Reach,
    is_verdict: bool,
    operands: &'static str,
    accepts_files_from: bool,
    summary: &'static str,
    options: Vec<&'static str>,
    diagnostics: Vec<VerbDiagnosticRule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DescribeDocument {
    tool: &'static str,
    version: &'static str,
    schema_version: &'static str,
    pub verbs: Vec<DescribeVerb>,
    pub options: Vec<OptionSpec>,
    reflexes: Vec<ReflexSpec>,
    pub exit_classes: Vec<ExitClass>,
    pub diagnostics: Vec<DiagnosticSpec>,
    pub format_descriptors: Vec<DescriptorInfo>,
    supported_trackers: Vec<TrackerKindSpec>,
}

fn planned_meta<T>(verb: VerbId, inputs: Vec<String>, input: String, action: &str) -> Response<T> {
    Response::Planned {
        plan: Plan::for_meta(
            verb,
            inputs,
            vec![PlanDelta {
                input,
                action: action.to_owned(),
                target: None,
                bytes: None,
                frames: None,
            }],
        ),
        exit_class: ExitClass::Success,
    }
}

fn verb_entry(v: &VerbSpec) -> HelpEntry {
    HelpEntry {
        kind: "verb",
        name: v.name.to_owned(),
        summary: v.summary.to_owned(),
        command: format_command(&[v.name, "--help"]),
    }
}

#[must_use]
pub fn run_help(words: &[String], dry_run: bool) -> Response<HelpDocument> {
    if dry_run {
        return planned_meta(VerbId::Help, words.to_vec(), words.join(" "), "search_help");
    }
    if words.is_empty() {
        return Response::Ok {
            value: HelpDocument {
                query: Vec::new(),
                verb: None,
                matches: all_verbs().iter().map(verb_entry).collect(),
            },
            exit_class: ExitClass::Success,
            warnings: Vec::new(),
        };
    }

    if let [single] = words
        && let Some(vid) = VerbId::parse(&single.to_ascii_lowercase())
    {
        let spec = *verb_spec(vid);
        let matches = all_options()
            .iter()
            .filter(|o| o.verbs.contains(&vid))
            .map(|o| HelpEntry {
                kind: "option",
                name: o.long.to_owned(),
                summary: o.summary.clone(),
                command: format_command(&[spec.name, "--help"]),
            })
            .collect();
        return Response::Ok {
            value: HelpDocument {
                query: words.to_vec(),
                verb: Some(spec),
                matches,
            },
            exit_class: ExitClass::Success,
            warnings: Vec::new(),
        };
    }

    let needles: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let mut matches: Vec<HelpEntry> = all_verbs()
        .iter()
        .filter(|v| {
            let hay = format!("{} {}", v.name, v.summary).to_lowercase();
            needles.iter().all(|n| hay.contains(n))
        })
        .map(verb_entry)
        .collect();
    for d in DIAGNOSTIC_CATALOG {
        let hay = format!("{} {} {}", d.code, d.summary, d.guidance).to_lowercase();
        if needles.iter().all(|n| hay.contains(n)) {
            matches.push(HelpEntry {
                kind: "diagnostic",
                name: d.code.to_owned(),
                summary: d.summary.to_owned(),
                command: format_command(&["explain", d.code]),
            });
        }
    }

    Response::Ok {
        value: HelpDocument {
            query: words.to_vec(),
            verb: None,
            matches,
        },
        exit_class: ExitClass::Success,
        warnings: Vec::new(),
    }
}

#[must_use]
pub fn run_explain(id: &str, dry_run: bool) -> Response<ExplainDocument> {
    if dry_run {
        return planned_meta(
            VerbId::Explain,
            vec![id.to_owned()],
            id.to_owned(),
            "explain_diagnostic",
        );
    }

    if let Some(parsed) = DiagnosticId::parse(id) {
        let spec = diagnostic_spec(parsed);
        return Response::Ok {
            value: ExplainDocument {
                id: spec.id,
                code: spec.code,
                severity: spec.default_severity,
                default_exit_class: spec.default_exit_class,
                summary: spec.summary,
                guidance: spec.guidance,
            },
            exit_class: ExitClass::Success,
            warnings: Vec::new(),
        };
    }

    let mut repairs: Vec<String> = suggest_diagnostic_id(id)
        .into_iter()
        .map(|cand| format_command(&["explain", cand]))
        .collect();
    repairs.push(format_command(&["describe"]));

    let diag = Diagnostic::new(
        DiagnosticId::UsageUnknownDiagnostic,
        DiagnosticLocation::input(id),
        format!("Unknown diagnostic identifier '{id}'."),
    )
    .with_repair(repairs);

    Response::Err {
        exit_class: diag.exit_class,
        diagnostics: vec![diag],
    }
}

#[must_use]
pub fn run_describe(dry_run: bool) -> Response<DescribeDocument> {
    if dry_run {
        return planned_meta(
            VerbId::Describe,
            Vec::new(),
            String::new(),
            "describe_schema",
        );
    }

    let verbs: Vec<DescribeVerb> = all_verbs()
        .iter()
        .map(|v| {
            let options = all_options()
                .iter()
                .filter(|o| o.verbs.contains(&v.id))
                .map(|o| o.long)
                .collect();
            DescribeVerb {
                id: v.id,
                name: v.name,
                reach: v.reach,
                is_verdict: v.is_verdict,
                operands: v.operands,
                accepts_files_from: v.accepts_files_from,
                summary: v.summary,
                options,
                diagnostics: verb_diagnostics(v.id),
            }
        })
        .collect();

    let doc = DescribeDocument {
        tool: TOOL_NAME,
        version: env!("CARGO_PKG_VERSION"),
        schema_version: SCHEMA_VERSION,
        verbs,
        options: all_options().to_vec(),
        reflexes: all_reflexes().to_vec(),
        exit_classes: ALL_EXIT_CLASSES.to_vec(),
        diagnostics: all_diagnostics().to_vec(),
        format_descriptors: all_descriptor_infos(),
        supported_trackers: supported_trackers(),
    };

    Response::Ok {
        value: doc,
        exit_class: ExitClass::Success,
        warnings: Vec::new(),
    }
}

/// Formats plain `describe` output (`<= 80` columns) using `exit_code`.
#[must_use]
pub fn format_describe_plain(
    doc: &DescribeDocument,
    exit_code: impl Fn(ExitClass) -> u8,
) -> String {
    let mut s = format!(
        "{} {}\n{TOOL_ABOUT}\n\
         Stateless tool: no project files, no sessions, no config, no network.\n\nCommands:\n",
        doc.tool, doc.version
    );
    for v in &doc.verbs {
        let _ = writeln!(s, "  {:<8}  {}", v.name, v.summary);
    }
    s.push_str("\nSupported module kinds:\n");
    let (n, mut line) = (doc.supported_trackers.len(), String::from("  "));
    for (idx, t) in doc.supported_trackers.iter().enumerate() {
        let p = if idx.saturating_add(1) == n && n > 1 {
            format!("and {} ({})", t.tracker_display, t.extension)
        } else {
            format!("{} ({}),", t.tracker_display, t.extension)
        };
        if line.len() > 2 && line.len().saturating_add(1).saturating_add(p.len()) > 78 {
            let _ = writeln!(s, "{line}");
            line = format!("  {p}");
        } else {
            if line.len() > 2 {
                line.push(' ');
            }
            line.push_str(&p);
        }
    }
    if line.len() > 2 {
        let _ = writeln!(s, "{line}");
    }
    let export_formats = if cfg!(feature = "vorbis") {
        "WAV, FLAC, MP3, or Ogg Vorbis"
    } else {
        "WAV, FLAC, or MP3"
    };
    let _ = writeln!(
        s,
        "\nOutput format:    --format plain | json | jsonl (default: plain)\n\
         Audio export:     {export_formats} ({DEFAULT_EXPORT_RATE} Hz default;\n\
         \x20                 WAV up to ~6.2 h at 48 kHz / 4 GiB)\n\nExit codes:"
    );
    let mut row = |lc, ld, rc, rd| {
        let (l, r) = (exit_code(lc), exit_code(rc));
        let _ = writeln!(s, "  {l:<3} {ld:<33}{r:>4}  {rd}");
    };
    use ExitClass as E;
    row(
        E::Success,
        "Success (or check passed)",
        E::Environment,
        "Audio output unavailable",
    );
    row(
        E::Failed,
        "File, size cap, or write failed",
        E::Internal,
        "Internal error (bug)",
    );
    row(
        E::Usage,
        "Usage error (bad command/flag)",
        E::SignalInt,
        "Interrupted (SIGINT)",
    );
    row(
        E::TargetRefused,
        "Export limit or wrong extension",
        E::ClosedPipe,
        "Output pipe closed (SIGPIPE)",
    );
    row(
        E::VerdictFailed,
        "Check failed",
        E::SignalTerm,
        "Terminated (SIGTERM)",
    );
    s.push_str("\nNext:\n  lighttracker --help\n  lighttracker describe --format json\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_and_explain_and_help_project_all_verbs_and_diagnostics() -> Result<(), String> {
        let desc = run_describe(false);
        assert_eq!(desc.exit_class(), ExitClass::Success);
        let Response::Ok { value, .. } = desc else {
            return Err(String::from("expected Response::Ok from run_describe"));
        };
        assert_eq!(
            (value.verbs.len(), value.options.len(), value.reflexes.len()),
            (7, 24, 7)
        );
        assert_eq!(
            (value.diagnostics.len(), value.supported_trackers.len()),
            (78, 9)
        );
        let play = value.verbs.iter().find(|v| v.id == VerbId::Play);
        assert!(play.is_some_and(|p| {
            p.diagnostics
                .iter()
                .any(|d| d.id == DiagnosticId::RenderMuteOutOfRange)
        }));
        assert_eq!(
            run_explain("output.path_occupied", false).exit_class(),
            ExitClass::Success
        );
        let missing = run_explain("output.path_occuped", false);
        assert_eq!(missing.exit_class(), ExitClass::Usage);
        let Response::Err { diagnostics, .. } = missing else {
            return Err(String::from(
                "expected Response::Err from misspelled explain",
            ));
        };
        assert!(
            diagnostics
                .first()
                .is_some_and(|d| d.repair.iter().any(|r| r.contains("output.path_occupied")))
        );
        let Response::Ok {
            value, exit_class, ..
        } = run_help(&[String::from("trash")], false)
        else {
            return Err(String::from("expected Response::Ok from run_help"));
        };
        assert_eq!(exit_class, ExitClass::Success);
        assert!(!value.matches.is_empty());
        Ok(())
    }
}
