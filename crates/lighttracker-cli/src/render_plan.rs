use lighttracker_cli_core::{
    diagnostics::song_warnings,
    plan_screen::{PlanInput, RenderPlanSummary},
    ports::{BoundedRead, FsPort},
    request::{InputOperand, RenderRequest},
    schema::MAX_MODULE_BYTES,
    suggest::format_command,
};
use lighttracker_engine::Song;

use crate::fs_os::OsFs;

pub(crate) fn build_plan_summary(
    req: &RenderRequest,
    raw: &[String],
    stdin: Option<&[u8]>,
) -> RenderPlanSummary {
    let tokens: Vec<&str> = raw
        .iter()
        .filter(|a| !matches!(a.as_str(), "-n" | "--dry-run"))
        .map(String::as_str)
        .collect();
    let (mut input_meta, mut warnings) = (None, Vec::new());
    if let [first] = req.inputs.as_slice() {
        let bytes = match first {
            InputOperand::StandardInput => stdin.map(ToOwned::to_owned),
            InputOperand::Path(p) => match OsFs.read_bounded(p, MAX_MODULE_BYTES) {
                Ok(BoundedRead::Bytes(b)) => Some(b),
                Ok(BoundedRead::TooLarge { .. }) | Err(_) => None,
            },
        };
        if let Some(b) = bytes
            && let Ok(song) = Song::open_with(&b, req.play_as)
        {
            let (m, disp, rate) = (song.module(), first.display(), f64::from(req.rate.get()));
            let pass = song
                .measure_subsong_pass(req.song.index(), rate)
                .unwrap_or_else(|_| song.measure_pass(rate));
            input_meta = Some(PlanInput {
                tracker: m.format().tracker_name().to_owned(),
                channels: m.channels().get(),
                seconds: pass.seconds(),
                songs: song.song_count(),
            });
            warnings = song_warnings(&disp, &song);
        }
    }
    RenderPlanSummary {
        rate: req.rate.get(),
        stereo_separation: req.stereo_separation.get(),
        song: req.song.get(),
        interpolation: req.interpolation.name(),
        mod_filter: req.mod_filter.name(),
        play_as: req.play_as.name(),
        seed: req.seed.get(),
        muted: req.muted.iter().map(|c| c.get()).collect(),
        retry_command: format_command(&tokens),
        input_meta,
        warnings,
    }
}
