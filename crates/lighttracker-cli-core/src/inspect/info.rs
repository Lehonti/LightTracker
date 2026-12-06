use lighttracker_engine::song_title;
use lighttracker_wav::EXPORT_RATE;
use serde::Serialize;

use crate::diagnostics::{Diagnostic, ExitClass, song_warnings};
use crate::inspect::ctx::{InspectCtx, OutputConfirmation};
use crate::policy::open_resolved_song;
use crate::ports::{FsPort, TrashPort};
use crate::request::{InfoRequest, Response};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InfoRecord {
    pub input: String,
    pub title: String,
    pub length_seconds: f64,
    pub channels: u8,
    pub tracker_kind: &'static str,
    pub tracker_display: &'static str,
    pub saved_by: String,
    pub instruments: Vec<String>,
    pub orders: usize,
    pub patterns: usize,
    pub warnings: Vec<Diagnostic>,
    pub songs: usize,
    pub message: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InfoOutcome {
    pub records: Vec<InfoRecord>,
    pub output_confirmation: Option<OutputConfirmation>,
}

pub type InfoReportEncoder<'a> = &'a dyn Fn(&[InfoRecord], ExitClass) -> Result<Vec<u8>, String>;

#[must_use]
pub fn run_info(
    req: &InfoRequest,
    fs: &dyn FsPort,
    trash: &dyn TrashPort,
    stdin_bytes: Option<&[u8]>,
    report_encoder: Option<InfoReportEncoder<'_>>,
) -> Response<InfoOutcome> {
    let ctx = match InspectCtx::prepare(
        false,
        &req.inputs,
        req.output.as_deref(),
        req.overwrite,
        req.files_from_stdin,
        fs,
        trash,
    ) {
        Ok(c) => c,
        Err(diag) => return Response::single_err(diag),
    };
    if req.dry_run {
        let out_label = req.output.as_ref().map(|p| p.display().to_string());
        let (plan, exit_class) = ctx.build_plan(out_label, None);
        return Response::Planned { plan, exit_class };
    }
    if let Err(diag) = ctx.preflight_output() {
        return Response::single_err(diag);
    }

    let (mut records, mut warnings, mut errors, mut exit_class) =
        (Vec::new(), Vec::new(), Vec::new(), ExitClass::Success);
    for item in &ctx.resolved {
        match open_resolved_song(item, fs, stdin_bytes, req.play_as, ctx.err_exit()) {
            Ok((display, song)) => {
                let pass = song.measure_pass(f64::from(EXPORT_RATE));
                let m = song.module();
                let fmt = m.format();
                let rec_w = song_warnings(&display, &song);
                warnings.extend(rec_w.iter().cloned());
                let songs = song.song_count();
                let message = m
                    .message()
                    .map(|lines| lines.iter().map(|line| line.to_string()).collect());
                records.push(InfoRecord {
                    title: song_title(m.title(), &display).to_owned(),
                    input: display,
                    length_seconds: pass.seconds(),
                    channels: m.channels().get(),
                    tracker_kind: fmt.short_name(),
                    tracker_display: fmt.tracker_name(),
                    saved_by: m.tracker().to_owned(),
                    instruments: m
                        .instruments()
                        .iter()
                        .map(|i| i.name().to_owned())
                        .collect(),
                    orders: m.orders().len(),
                    patterns: m.patterns().len(),
                    warnings: rec_w,
                    songs,
                    message,
                });
            }
            Err(diag) => {
                exit_class = exit_class.combine_batch(diag.exit_class);
                errors.push(diag);
            }
        }
    }
    if records.is_empty() && !errors.is_empty() {
        return Response::Err {
            diagnostics: errors,
            exit_class,
        };
    }
    let output_confirmation = match ctx.write_report(
        || report_encoder.map(|enc| enc(&records, exit_class)),
        &mut warnings,
    ) {
        Ok(c) => c,
        Err(diag) => return Response::single_err(diag),
    };
    warnings.extend(errors);
    Response::Ok {
        value: InfoOutcome {
            records,
            output_confirmation,
        },
        exit_class,
        warnings,
    }
}
