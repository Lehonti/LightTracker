use core::fmt::Write as _;

use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{INTERPOLATION_DEFAULT, MOD_FILTER_DEFAULT, PLAY_AS_DEFAULT};

use crate::descriptor::format_descriptor;
use crate::diagnostics::{Diagnostic, DiagnosticId};
use crate::options::StereoSeparation;
use crate::request::Plan;
use crate::schema::{DEFAULT_DITHER_SEED, format_bound_f64};
use crate::suggest::wrap_columns;

#[derive(Debug, Clone)]
pub struct PlanInput {
    pub tracker: String,
    pub channels: u8,
    pub seconds: f64,
    pub songs: usize,
}

#[derive(Debug, Clone)]
pub struct RenderPlanSummary {
    pub rate: u32,
    pub stereo_separation: f64,
    /// 1-based song number.
    pub song: usize,
    pub interpolation: &'static str,
    pub mod_filter: &'static str,
    pub play_as: &'static str,
    pub seed: u32,
    pub muted: Vec<u8>,
    pub retry_command: String,
    pub input_meta: Option<PlanInput>,
    pub warnings: Vec<Diagnostic>,
}

fn kv_line(s: &mut String, k: &str, v: impl core::fmt::Display) {
    let _ = writeln!(s, "{k:<15}{v}");
}

fn fmt_mm_ss(seconds: f64) -> String {
    let n = format!("{:.0}", seconds.max(0.0).floor())
        .parse::<u64>()
        .unwrap_or(0);
    format!("{}:{:02}", n / 60, n % 60)
}

fn fmt_mib(bytes: u64) -> String {
    let kib = f64::from(u32::try_from(bytes / 1024).unwrap_or(u32::MAX));
    format!("{:.1} MiB", kib / 1024.0)
}

fn eq_f64(a: f64, b: f64) -> bool {
    matches!(a.partial_cmp(&b), Some(core::cmp::Ordering::Equal))
}

fn push_plan_refusals(s: &mut String, refusals: &[Diagnostic], esc: &impl Fn(&str) -> String) {
    if refusals.is_empty() {
        kv_line(s, "Problems:", "none");
        return;
    }
    kv_line(s, "Problems:", refusals.len());
    for r in refusals {
        let _ = writeln!(s, "  [{}] {}", r.id.as_str(), esc(&r.message));
    }
}

#[must_use]
pub fn format_plan_plain(
    plan: &Plan,
    rc_opt: Option<&RenderPlanSummary>,
    esc: impl Fn(&str) -> String,
) -> String {
    let mut s = String::new();
    let (b, f) = (plan.cost.bytes, plan.cost.frames);
    let format = plan
        .descriptor
        .and_then(|d| ExportFormat::from_key(d.name))
        .unwrap_or(ExportFormat::Wav);
    let bound = if format == ExportFormat::Wav {
        ""
    } else {
        "at most "
    };
    let sz = format!("{bound}{b} bytes ({}; {f} frames)", fmt_mib(b));
    let Some(rc) = rc_opt.filter(|_| plan.verb == "render" && plan.delta.len() <= 1) else {
        let _ = writeln!(
            s,
            "Plan: {} (dry run \u{2014} nothing will be written or played)\n",
            plan.verb
        );
        kv_line(&mut s, "Inputs:", plan.inputs.len());
        for d in &plan.delta {
            let dst = esc(d.target.as_deref().unwrap_or("stdout"));
            let _ = writeln!(s, "  {} -> {dst} ({})", esc(&d.input), d.action);
        }
        if b > 0 {
            s.push('\n');
            kv_line(&mut s, "Total size:", &sz);
        }
        s.push('\n');
        push_plan_refusals(&mut s, &plan.refusals, &esc);
        return s;
    };
    let inp = plan
        .delta
        .first()
        .map_or(plan.inputs.first().map_or("-", String::as_str), |d| {
            d.input.as_str()
        });
    let inp_line = match &rc.input_meta {
        Some(m) => format!(
            "{} ({}, {} channels, {})",
            esc(inp),
            m.tracker,
            m.channels,
            fmt_mm_ss(m.seconds)
        ),
        None => esc(inp),
    };
    let sep_note = if eq_f64(rc.stereo_separation, StereoSeparation::RENDER_DEFAULT.get()) {
        " (default)"
    } else {
        ""
    };
    let mutes: Vec<String> = rc.muted.iter().map(u8::to_string).collect();
    let mute_note = if mutes.is_empty() {
        String::new()
    } else {
        format!(", muted {}", mutes.join(","))
    };
    let sn = if rc.seed == DEFAULT_DITHER_SEED {
        "(default, deterministic)"
    } else {
        "(custom, deterministic)"
    };
    let _ = writeln!(
        s,
        "Plan: render (dry run \u{2014} nothing will be written)\n"
    );
    kv_line(&mut s, "Input:", inp_line);
    if let Some(songs) = rc.input_meta.as_ref().map(|m| m.songs)
        && (songs > 1 || rc.song > 1)
    {
        kv_line(&mut s, "Song:", format!("{} of {songs}", rc.song));
    }
    if let Some(t) = plan.delta.first().and_then(|d| d.target.as_ref()) {
        let is_new = t.starts_with("./")
            && plan
                .inverse
                .first()
                .is_some_and(|i| i.starts_with("delete ") && !i.contains("restore"));
        let note = if t == "-" {
            format!(" ({} stream to stdout)", format.name())
        } else if is_new {
            String::from(" (new file in working directory)")
        } else {
            String::new()
        };
        kv_line(&mut s, "Output:", format!("{}{note}", esc(t)));
    }
    let coding = format_descriptor(format).coding;
    kv_line(&mut s, "Format:", format!("{}, {coding}", format.name()));
    let read_note = if rc.interpolation == INTERPOLATION_DEFAULT.name() {
        " (default)"
    } else {
        ""
    };
    let _ = writeln!(
        s,
        "Settings:      {} Hz, stereo separation {}%{sep_note}{mute_note}\nInterpolation: {}{read_note}",
        rc.rate,
        format_bound_f64(rc.stereo_separation),
        rc.interpolation,
    );
    if rc.mod_filter != MOD_FILTER_DEFAULT.name() {
        kv_line(&mut s, "MOD filter:", rc.mod_filter);
    }
    if rc.play_as != PLAY_AS_DEFAULT.name() {
        kv_line(&mut s, "Play as:", rc.play_as);
    }
    if format.is_dithered() {
        kv_line(&mut s, "Dither seed:", format!("{} {sn}", rc.seed));
    }
    kv_line(&mut s, "Output size:", &sz);
    if plan.cost.free_space_reserve_bytes > 0 {
        let low = plan
            .refusals
            .iter()
            .any(|r| r.id == DiagnosticId::IoInsufficientSpace);
        let mib = plan.cost.free_space_reserve_bytes / (1024 * 1024);
        kv_line(
            &mut s,
            "Free space:",
            format!(
                "{} ({mib} MiB reserve kept)",
                if low { "insufficient" } else { "ok" }
            ),
        );
    }
    if let Some(inv) = plan.inverse.first() {
        kv_line(&mut s, "To undo:", esc(inv));
    }
    let version = plan.descriptor.map_or(1, |d| d.version);
    let _ = writeln!(
        s,
        "\nExport losses ({} descriptor v{version}):",
        format.name()
    );
    for loss in &plan.losses {
        s.push_str(&wrap_columns(loss, "  - ", "    ", 74));
    }
    let wc = rc
        .warnings
        .iter()
        .filter(|w| {
            !matches!(
                w.id,
                DiagnosticId::ExportLossyWav
                    | DiagnosticId::ExportLossyFlac
                    | DiagnosticId::ExportLossyMp3
                    | DiagnosticId::ExportLossyOgg
            )
        })
        .count();
    let _ = writeln!(
        s,
        "\nWarnings:      {}",
        if wc == 0 {
            String::from("none")
        } else {
            wc.to_string()
        }
    );
    push_plan_refusals(&mut s, &plan.refusals, &esc);
    if plan.refusals.is_empty() {
        let _ = writeln!(
            s,
            "\nRun without -n to write the file:\n  {}",
            esc(&rc.retry_command)
        );
    }
    s
}
