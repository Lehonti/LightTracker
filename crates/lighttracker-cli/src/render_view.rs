use core::fmt::Write as _;

use lighttracker_cli_core::descriptor::descriptor_pins;
use lighttracker_cli_core::diagnostics::{
    ALL_EXIT_CLASSES, Diagnostic, DiagnosticId, ExitClass, OccupiedPathReason, RepairKind, Severity,
};
use lighttracker_cli_core::help::{
    DescribeDocument, ExplainDocument, HelpDocument, format_describe_plain,
};
use lighttracker_cli_core::inspect::{CheckRecord, CheckVerdict, OutputConfirmation};
use lighttracker_cli_core::plan_screen::{RenderPlanSummary, format_plan_plain};
use lighttracker_cli_core::render::RenderRecord;
use lighttracker_cli_core::request::{FailOnSeverity, OutputFormat, Plan, PlayRecord};
use lighttracker_cli_core::schema::{
    SCHEMA_VERSION, TOOL_NAME, VerbId, all_options, all_verbs, verb_spec,
};
use lighttracker_cli_core::suggest::{format_top_help_plain, format_verb_help_plain};
use serde_json::{Value, json};

use crate::exit::exit_code_of;
use crate::streams::{StreamConfig, escape_for_terminal, style_error, style_ok, style_warn};

#[derive(Debug, Clone, Copy)]
pub(crate) struct RenderCtx {
    pub(crate) format: OutputFormat,
    pub(crate) exit_class: ExitClass,
    pub(crate) streams: StreamConfig,
}

fn wire_ec(name: &str) -> Option<ExitClass> {
    ALL_EXIT_CLASSES
        .iter()
        .copied()
        .find(|c| c.as_str() == name)
}

fn attach_exit_codes(val: &mut Value) {
    match val {
        Value::Array(items) => items.iter_mut().for_each(attach_exit_codes),
        Value::Object(map) => {
            map.values_mut().for_each(attach_exit_codes);
            let ec_v = map
                .get("exit_class")
                .or_else(|| map.get("default_exit_class"));
            if let Some(ec) = ec_v.and_then(Value::as_str).and_then(wire_ec) {
                map.insert(String::from("exit_code"), json!(exit_code_of(ec)));
            }
            if let Some(fw) = map
                .get("fail_on_warning_exit_class")
                .and_then(Value::as_str)
                .and_then(wire_ec)
            {
                map.insert(
                    String::from("fail_on_warning_exit_code"),
                    json!(exit_code_of(fw)),
                );
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

fn enrich(res: serde_json::Result<Value>) -> Result<Value, String> {
    let mut val = res.map_err(|e| format!("JSON conversion failed: {e}"))?;
    attach_exit_codes(&mut val);
    Ok(val)
}

fn to_line(v: &Value) -> Result<String, String> {
    serde_json::to_string(v).map_err(|e| format!("JSON serialization failed: {e}"))
}

fn frame_jsonl(suffix: &str, items: &[Value], ec: ExitClass) -> Result<String, String> {
    let ver = env!("CARGO_PKG_VERSION");
    let hdr = json!({ "$schema": format!("{TOOL_NAME}.{suffix}@1"), "$by": format!("{TOOL_NAME} {ver}") });
    let trl = json!({ "$end": items.len(), "$exit": exit_code_of(ec) });
    let mut out = format!("{}\n", to_line(&hdr)?);
    for item in items {
        let _ = writeln!(out, "{}", to_line(item)?);
    }
    let _ = writeln!(out, "{}", to_line(&trl)?);
    Ok(out)
}

fn emit_structured(
    suffix: &str,
    items: &[Value],
    ec: ExitClass,
    fmt: OutputFormat,
) -> Result<String, String> {
    match fmt {
        OutputFormat::Json => {
            let v = match items {
                [one] => one.clone(),
                many => Value::Array(many.to_vec()),
            };
            let s = serde_json::to_string_pretty(&v).map_err(|e| format!("JSON error: {e}"))?;
            Ok(format!("{s}\n"))
        }
        OutputFormat::Jsonl => frame_jsonl(suffix, items, ec),
        OutputFormat::Plain => Err(String::from("plain format handled separately")),
    }
}

fn emit_one(
    suffix: &str,
    res: serde_json::Result<Value>,
    ec: ExitClass,
    fmt: OutputFormat,
) -> Result<String, String> {
    emit_structured(suffix, &[enrich(res)?], ec, fmt)
}

pub(crate) fn emit_list(
    suffix: &str,
    iter: impl IntoIterator<Item = serde_json::Result<Value>>,
    ctx: RenderCtx,
) -> Result<String, String> {
    let items: Result<Vec<Value>, String> = iter.into_iter().map(enrich).collect();
    emit_structured(suffix, &items?, ctx.exit_class, ctx.format)
}

pub(crate) fn render_version(format: OutputFormat) -> Result<String, String> {
    let (ver, target, rustc) = (
        env!("CARGO_PKG_VERSION"),
        env!("LIGHTTRACKER_BUILD_TARGET"),
        env!("LIGHTTRACKER_RUSTC_VERSION"),
    );
    let pins = descriptor_pins();
    if format == OutputFormat::Plain {
        return Ok(format!(
            "{TOOL_NAME} {ver}\nschema: {SCHEMA_VERSION}\ndescriptors: {}\nbuild: {target} ({rustc})\n",
            pins.join(" ")
        ));
    }
    let obj = json!({
        "tool": TOOL_NAME, "version": ver, "schema_version": SCHEMA_VERSION,
        "descriptors": pins, "target": target, "rustc": rustc,
    });
    emit_structured("version", &[obj], ExitClass::Success, format)
}

pub(crate) fn render_top_help(format: OutputFormat) -> Result<String, String> {
    let ver = env!("CARGO_PKG_VERSION");
    if format != OutputFormat::Plain {
        let obj = json!({ "tool": TOOL_NAME, "version": ver, "verbs": all_verbs() });
        return emit_one("help", Ok(obj), ExitClass::Success, format);
    }
    Ok(format_top_help_plain(ver))
}

pub(crate) fn render_verb_help(verb: VerbId, format: OutputFormat) -> Result<String, String> {
    if format != OutputFormat::Plain {
        let opts: Vec<_> = all_options()
            .iter()
            .filter(|o| o.verbs.contains(&verb))
            .collect();
        return emit_one(
            "help",
            Ok(json!({ "verb": verb_spec(verb), "options": opts })),
            ExitClass::Success,
            format,
        );
    }
    Ok(format_verb_help_plain(verb))
}

pub(crate) fn render_describe(doc: &DescribeDocument, ctx: RenderCtx) -> Result<String, String> {
    if ctx.format != OutputFormat::Plain {
        let mut val = enrich(serde_json::to_value(doc))?;
        if let Some(map) = val.as_object_mut() {
            let codes = doc
                .exit_classes
                .iter()
                .map(|&ec| json!({ "class": ec.as_str(), "code": exit_code_of(ec) }))
                .collect();
            map.insert(String::from("exit_codes"), Value::Array(codes));
        }
        return emit_structured("describe", &[val], ctx.exit_class, ctx.format);
    }
    Ok(format_describe_plain(doc, exit_code_of))
}

pub(crate) fn render_help_doc(doc: &HelpDocument, ctx: RenderCtx) -> Result<String, String> {
    if ctx.format != OutputFormat::Plain {
        return if ctx.format == OutputFormat::Json {
            emit_one(
                "help",
                serde_json::to_value(doc),
                ctx.exit_class,
                ctx.format,
            )
        } else {
            emit_list("help", doc.matches.iter().map(serde_json::to_value), ctx)
        };
    }
    if doc.query.is_empty() {
        return render_top_help(OutputFormat::Plain);
    }
    if let Some(v) = doc.verb {
        return render_verb_help(v.id, OutputFormat::Plain);
    }
    let q = escape_for_terminal(&doc.query.join(" "), ctx.streams.stdout_is_tty);
    if doc.matches.is_empty() {
        return Ok(format!(
            "No matches for '{q}'. Run 'lighttracker --help' or 'lighttracker describe'.\n"
        ));
    }
    let mut s = format!("Matches for '{q}':\n");
    for m in &doc.matches {
        let _ = writeln!(
            s,
            "  [{}] {} — {}\n    Run: {}",
            m.kind, m.name, m.summary, m.command
        );
    }
    Ok(s)
}

pub(crate) fn render_explain_doc(doc: &ExplainDocument, ctx: RenderCtx) -> Result<String, String> {
    if ctx.format != OutputFormat::Plain {
        return emit_one(
            "explain",
            serde_json::to_value(doc),
            ctx.exit_class,
            ctx.format,
        );
    }
    let (code, ec) = (
        exit_code_of(doc.default_exit_class),
        doc.default_exit_class.as_str(),
    );
    Ok(format!(
        "Diagnostic:    {}\nSeverity:      {:?}\nExit code:     {code} ({ec})\nSummary:       {}\nHow to fix:    {}\n",
        doc.code, doc.severity, doc.summary, doc.guidance,
    ))
}

pub(crate) fn render_check_records(
    records: &[CheckRecord],
    fail_on: FailOnSeverity,
    ctx: RenderCtx,
) -> Result<String, String> {
    if ctx.format != OutputFormat::Plain {
        return emit_list("check", records.iter().map(serde_json::to_value), ctx);
    }
    let (mut s, mut passed, mut failed, color) =
        (String::new(), 0_usize, 0_usize, ctx.streams.color_stdout);
    let esc = |t: &str| escape_for_terminal(t, ctx.streams.stdout_is_tty);
    for rec in records {
        let is_pass = rec.verdict == CheckVerdict::Passed;
        if is_pass {
            passed = passed.saturating_add(1);
            let _ = writeln!(s, "{}     {}", style_ok("ok", color), esc(&rec.input));
        } else {
            failed = failed.saturating_add(1);
        }
        for f in &rec.findings {
            let base = esc(f.location.input.as_deref().unwrap_or(&rec.input));
            let loc = f
                .location
                .part
                .as_ref()
                .map_or(base.clone(), |p| format!("{base}:{}", esc(p)));
            let tag = match f.severity {
                Severity::Error => style_error("error", color),
                Severity::Warning => style_warn("warn", color),
                Severity::Info => String::from("info"),
            };
            let _ = writeln!(
                s,
                "{tag}  {loc} [{}]\n       {}",
                f.id.as_str(),
                esc(&f.message)
            );
            if !is_pass {
                let _ = writeln!(s, "       Explain: {TOOL_NAME} explain {}", f.id.as_str());
            }
        }
    }
    let noun = if records.len() == 1 { "file" } else { "files" };
    let suf = if fail_on == FailOnSeverity::Warning {
        " (failing on warnings)"
    } else {
        ""
    };
    let _ = writeln!(
        s,
        "\nChecked {} {noun}: {passed} passed, {failed} failed.{suf}",
        records.len()
    );
    Ok(s)
}

pub(crate) fn render_render_records(
    records: &[RenderRecord],
    ctx: RenderCtx,
) -> Result<String, String> {
    if ctx.format != OutputFormat::Plain {
        return emit_list("render", records.iter().map(serde_json::to_value), ctx);
    }
    let tty = ctx.streams.stdout_is_tty;
    Ok(records
        .iter()
        .map(|r| {
            format!(
                "Wrote {} ({} bytes, {} frames, {} Hz)\n",
                escape_for_terminal(&r.output, tty),
                r.bytes,
                r.frames,
                r.rate
            )
        })
        .collect())
}

pub(crate) fn render_play_records(
    records: &[PlayRecord],
    ctx: RenderCtx,
) -> Result<String, String> {
    if ctx.format != OutputFormat::Plain {
        return emit_list("play", records.iter().map(serde_json::to_value), ctx);
    }
    let tty = ctx.streams.stdout_is_tty;
    Ok(records
        .iter()
        .map(|r| {
            format!(
                "Played {} ({} frames, {} Hz, {} ch)\n",
                escape_for_terminal(&r.input, tty),
                r.frames,
                r.rate,
                r.channels
            )
        })
        .collect())
}

pub(crate) fn render_output_confirmation(
    conf: &OutputConfirmation,
    ctx: RenderCtx,
) -> Result<String, String> {
    if ctx.format != OutputFormat::Plain {
        return emit_one(
            conf.verb,
            serde_json::to_value(conf),
            ctx.exit_class,
            ctx.format,
        );
    }
    let out = escape_for_terminal(&conf.output, ctx.streams.stdout_is_tty);
    Ok(format!(
        "Wrote {} report to {out} ({} bytes)\n",
        conf.verb, conf.bytes
    ))
}

pub(crate) fn render_plan(
    plan: &Plan,
    rc: Option<&RenderPlanSummary>,
    ctx: RenderCtx,
) -> Result<String, String> {
    if ctx.format != OutputFormat::Plain {
        return emit_one(
            plan.verb,
            serde_json::to_value(plan),
            ctx.exit_class,
            ctx.format,
        );
    }
    let tty = ctx.streams.stdout_is_tty;
    Ok(format_plan_plain(plan, rc, |t| escape_for_terminal(t, tty)))
}

fn push_occupied_diag(
    s: &mut String,
    sev: &str,
    d: &Diagnostic,
    esc: &impl Fn(&str) -> String,
    trash_avail: bool,
) {
    let loc = esc(d.location.input.as_deref().unwrap_or("destination"));
    let where_msg = match d
        .occupied_reason
        .unwrap_or(OccupiedPathReason::SpecifiedOutputPath)
    {
        OccupiedPathReason::NoSystemTrash => "and no system trash is available",
        OccupiedPathReason::DefaultOutputPath => "at the default output path",
        OccupiedPathReason::DerivedIntoPath => "at a derived --into output path",
        OccupiedPathReason::SpecifiedOutputPath => "at the specified output path",
    };
    let id = d.id.as_str();
    let _ = writeln!(
        s,
        "{sev}[{id}]: destination already exists: {loc}\n\n  Reason:  {loc} already exists {where_msg}.\n\
         \x20          lighttracker keeps no record of earlier outputs, so it never\n\
         \x20          replaces an existing file there unasked."
    );
    if !d.repair.is_empty() {
        s.push_str("\n  Try one of:\n");
        for (i, cmd) in d.repair.iter().enumerate() {
            if i > 0 {
                s.push('\n');
            }
            let kind = d
                .repair_kinds
                .get(i)
                .copied()
                .unwrap_or(RepairKind::AlternateOutput);
            let head = match (kind, trash_avail) {
                (RepairKind::Overwrite, true) => "Move existing file to system trash, then write:",
                (RepairKind::Overwrite, false) => "Replace existing file atomically, then write:",
                (RepairKind::AlternateOutput, _) => "Write to a different file instead:",
            };
            let _ = writeln!(s, "    {head}\n      {}", esc(cmd));
        }
    }
    let _ = writeln!(s, "\n  Explain:\n    {TOOL_NAME} explain {id}");
}

/// # Errors
/// Returns an error string if JSON serialization fails.
pub fn render_diagnostics(
    diags: &[Diagnostic],
    format: OutputFormat,
    cfg: StreamConfig,
    nothing_changed: bool,
    trash_avail: bool,
) -> Result<String, String> {
    if format == OutputFormat::Json {
        let ctx = RenderCtx {
            format,
            exit_class: ExitClass::Success,
            streams: cfg,
        };
        return emit_list("diagnostics", diags.iter().map(serde_json::to_value), ctx);
    }
    let mut s = String::new();
    if format == OutputFormat::Jsonl {
        for d in diags {
            let _ = writeln!(s, "{}", to_line(&enrich(serde_json::to_value(d))?)?);
        }
        return Ok(s);
    }
    let esc = |t: &str| escape_for_terminal(t, cfg.stderr_is_tty);
    for (idx, d) in diags.iter().enumerate() {
        if idx > 0 {
            s.push('\n');
        }
        let sev = match d.severity {
            Severity::Error => style_error("error", cfg.color_stderr),
            Severity::Warning => style_warn("warning", cfg.color_stderr),
            Severity::Info => String::from("info"),
        };
        if d.id == DiagnosticId::OutputPathOccupied {
            push_occupied_diag(&mut s, &sev, d, &esc, trash_avail);
        } else {
            let id = d.id.as_str();
            let _ = writeln!(s, "{sev}[{id}]: {}", esc(&d.message));
            if let Some(ref dist) = d.distance {
                let _ = writeln!(s, "  Distance: {}", esc(dist));
            }
            if !d.repair.is_empty() {
                s.push_str("\n  Try:\n");
                for cmd in &d.repair {
                    let _ = writeln!(s, "    {}", esc(cmd));
                }
            }
            if d.severity == Severity::Error {
                let _ = writeln!(s, "\n  Explain:\n    {TOOL_NAME} explain {id}");
            }
        }
        if nothing_changed
            && (d.severity == Severity::Error || d.id == DiagnosticId::OutputPathOccupied)
        {
            s.push_str("\nNothing was changed.\n");
        }
    }
    Ok(s)
}

pub(crate) fn format_progress_jsonl(
    items: &[(String, u64, u64)],
    ec: ExitClass,
) -> Result<String, String> {
    let vals: Vec<Value> = items
        .iter()
        .map(|(input, done, total)| {
            let d = f64::from(u32::try_from(*done).unwrap_or(u32::MAX));
            let t = f64::from(u32::try_from(*total).unwrap_or(u32::MAX).max(1));
            let ratio = if *total == 0 { 1.0 } else { (d / t).min(1.0) };
            json!({ "input": input, "done": ratio, "frames_done": done, "frames_total": total })
        })
        .collect();
    frame_jsonl("progress", &vals, ec)
}

#[cfg(test)]
mod tests {
    use lighttracker_cli_core::diagnostics::DiagnosticLocation;
    use lighttracker_cli_core::request::ColorChoice;

    use super::*;

    #[test]
    fn occupied_diagnostic_renders_from_typed_fields_not_prose_substrings() -> Result<(), String> {
        let diag = Diagnostic::new(
            DiagnosticId::OutputPathOccupied,
            DiagnosticLocation::input("out.wav"),
            "completely reworded diagnostic prose",
        )
        .with_occupied_reason(OccupiedPathReason::NoSystemTrash)
        .with_repair(vec![
            String::from("custom-retry-command"),
            String::from("custom-alt-command"),
        ])
        .with_repair_kinds(vec![RepairKind::Overwrite, RepairKind::AlternateOutput]);

        let cfg = StreamConfig::from_parts(ColorChoice::Never, false, false, true);
        let plain = render_diagnostics(
            core::slice::from_ref(&diag),
            OutputFormat::Plain,
            cfg,
            true,
            false,
        )?;
        assert!(plain.contains("and no system trash is available"));
        assert!(plain.contains("Replace existing file atomically, then write:"));
        assert!(plain.contains("Write to a different file instead:"));

        let json_val = serde_json::to_value(&diag).map_err(|e| e.to_string())?;
        assert!(json_val.get("occupied_reason").is_none());
        assert!(json_val.get("repair_kinds").is_none());
        Ok(())
    }
}
