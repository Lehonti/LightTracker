use core::fmt::Write as _;

use lighttracker_cli_core::inspect::InfoRecord;
use lighttracker_cli_core::request::OutputFormat;
use lighttracker_cli_core::schema::supported_trackers;

use crate::render_view::{RenderCtx, emit_list};
use crate::streams::escape_for_terminal;

pub(crate) fn render_info_records(
    records: &[InfoRecord],
    ctx: RenderCtx,
) -> Result<String, String> {
    if ctx.format != OutputFormat::Plain {
        return emit_list("info", records.iter().map(serde_json::to_value), ctx);
    }
    let (trackers, mut s) = (supported_trackers(), String::new());
    let esc = |t: &str| escape_for_terminal(t, ctx.streams.stdout_is_tty);
    for (idx, rec) in records.iter().enumerate() {
        if idx > 0 {
            s.push('\n');
        }
        let ext = trackers
            .iter()
            .find(|t| t.tracker_kind == rec.tracker_kind)
            .map_or("", |t| t.extension);
        let tot = format!("{:.0}", rec.length_seconds.max(0.0).floor())
            .parse::<u64>()
            .unwrap_or(0);
        let ic = rec.instruments.len();
        let _ = writeln!(
            s,
            "File:          {}\nTitle:         {}\nLength:        {}:{:02} ({:.2} s)\nChannels:      {}\nModule kind:   {} ({ext})\nSaved by:      {}\nInstruments:   {ic}",
            esc(&rec.input),
            esc(&rec.title),
            tot / 60,
            tot % 60,
            rec.length_seconds,
            rec.channels,
            rec.tracker_display,
            esc(&rec.saved_by)
        );
        let w = if ic >= 10 { 2 } else { 1 };
        for (i, name) in rec.instruments.iter().enumerate() {
            let _ = writeln!(s, "  {:>w$}  {}", i.saturating_add(1), esc(name));
        }
        if rec.warnings.is_empty() {
            s.push_str("Warnings:      none\n");
        } else {
            let _ = writeln!(s, "Warnings:      {}", rec.warnings.len());
            for wd in &rec.warnings {
                let _ = writeln!(s, "  [{}] {}", wd.id.as_str(), esc(&wd.message));
            }
        }
        let _ = writeln!(
            s,
            "Layout:        {} orders, {} patterns",
            rec.orders, rec.patterns
        );
        let _ = writeln!(s, "Songs:         {}", rec.songs);
        match rec.message.as_deref() {
            None | Some([]) => s.push_str("Message:       none\n"),
            Some(lines) => {
                let unit = if lines.len() == 1 { "line" } else { "lines" };
                let _ = writeln!(s, "Message:       {} {unit}", lines.len());
                for line in lines {
                    if line.is_empty() {
                        s.push('\n');
                    } else {
                        let _ = writeln!(s, "  {}", esc(line));
                    }
                }
            }
        }
    }
    Ok(s)
}
