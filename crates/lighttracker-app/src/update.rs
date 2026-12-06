use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{InterpolationMode, ModFilter, PlayAs};
use lighttracker_transport::{ToTransport, TransportReport as Rep};

use crate::effect::Effect;
use crate::export_flow::{export_destination_chosen, export_requested};
use crate::message::{Message as Msg, PreparedSongFacts, RestoredSession};
use crate::model::{
    DesktopBusState, ExportState as Exp, LoadCause, LoadFailure, LoadId, LoadIntent as Intent,
    LoadedState as Loaded, Model, Notice, OutputState as Out, StereoSeparation,
    TransportPlayState as Play, Volume,
};
use crate::output_flow::{on_seek_seconds, on_stop, output_event, seek_order_row};
use crate::playlist::{EntryId, RepeatMode};

fn begin_load_at(
    m: &mut Model,
    fx: &mut Vec<Effect>,
    target: (EntryId, usize, f64),
    intent: Intent,
    cause: LoadCause,
    skipped: usize,
) {
    let (entry, subsong, resume_at_secs) = target;
    let Some(path) = m.playlist.find(entry).map(|e| e.path.clone()) else {
        return;
    };
    if matches!(m.loaded, Loaded::Ready(_)) && m.output.is_available() {
        fx.push(Effect::transport_one(ToTransport::Unload));
    }
    m.export.close_finished();
    m.playlist.current = Some(entry);
    let load_id = m.alloc_load_id();
    let avail = m.output.is_available();
    let then = if avail {
        intent
    } else if matches!(intent, Intent::ResumeOnOutput) {
        Intent::ResumeOnOutput
    } else {
        Intent::Cue
    };
    let rate = m.prepare_sample_rate();
    fx.push(Effect::prepare_song(
        load_id,
        path.clone(),
        rate,
        subsong,
        m.play_as,
    ));
    m.loaded = Loaded::Loading {
        entry,
        load_id,
        path,
        subsong,
        then,
        resume_at_secs,
        cause,
        skipped,
    };
}

fn begin_load_with(
    m: &mut Model,
    fx: &mut Vec<Effect>,
    entry: EntryId,
    intent: Intent,
    cause: LoadCause,
    skipped: usize,
    subsong: usize,
) {
    begin_load_at(m, fx, (entry, subsong, 0.0), intent, cause, skipped);
}

fn begin_load(m: &mut Model, fx: &mut Vec<Effect>, entry: EntryId, intent: Intent) {
    begin_load_with(m, fx, entry, intent, LoadCause::User, 0, 0);
}
fn step_subsong(m: &mut Model, fx: &mut Vec<Effect>, forward: bool) {
    let Loaded::Ready(ref r) = m.loaded else {
        return;
    };
    let step = if forward {
        r.subsong.checked_add(1)
    } else {
        r.subsong.checked_sub(1)
    };
    let Some(subsong) = step.filter(|&song| song < r.subsongs) else {
        return;
    };
    let playing = matches!(r.play, Play::Playing);
    let intent = if playing { Intent::Play } else { Intent::Cue };
    begin_load_with(m, fx, r.entry, intent, LoadCause::User, 0, subsong);
    fx.push(Effect::persist_model(m));
}
fn choose(m: &mut Model, fx: &mut Vec<Effect>, entry: EntryId, play: bool) {
    let intent = if play { Intent::Play } else { Intent::Cue };
    begin_load(m, fx, entry, intent);
    fx.push(Effect::persist_model(m));
}
fn emit_and_persist(m: &Model, fx: &mut Vec<Effect>, cmd: Option<Effect>) {
    if m.output.is_available()
        && let Some(effect) = cmd
    {
        fx.push(effect);
    }
    fx.push(Effect::persist_model(m));
}
fn set_repeat(m: &mut Model, fx: &mut Vec<Effect>, repeat: RepeatMode) {
    m.playlist.repeat = repeat;
    let cmd = matches!(m.loaded, Loaded::Ready(_)).then(|| Effect::set_mode(repeat));
    emit_and_persist(m, fx, cmd);
}
fn set_interpolation(m: &mut Model, fx: &mut Vec<Effect>, mode: InterpolationMode) {
    m.interpolation = mode;
    emit_and_persist(m, fx, Some(Effect::set_interpolation(mode)));
}
fn set_mod_filter(m: &mut Model, fx: &mut Vec<Effect>, model: ModFilter) {
    m.mod_filter = model;
    emit_and_persist(m, fx, Some(Effect::set_mod_filter(model)));
}
fn reopen_for_play_as(m: &mut Model, fx: &mut Vec<Effect>) {
    match m.loaded {
        Loaded::Ready(ref r) => {
            let (entry, subsong) = (r.entry, r.subsong);
            let (intent, resume_at_secs) = match r.play {
                Play::Playing => (Intent::Play, r.pending_seek_secs.unwrap_or(r.view.seconds)),
                Play::Suspended { resume_seconds } => (Intent::ResumeOnOutput, resume_seconds),
                Play::Paused | Play::Cued => {
                    (Intent::Cue, r.pending_seek_secs.unwrap_or(r.view.seconds))
                }
                Play::Ended => (Intent::Cue, 0.0),
            };
            begin_load_at(
                m,
                fx,
                (entry, subsong, resume_at_secs),
                intent,
                LoadCause::User,
                0,
            );
        }
        Loaded::Loading {
            entry,
            subsong,
            then,
            resume_at_secs,
            cause,
            skipped,
            ..
        } => {
            begin_load_at(
                m,
                fx,
                (entry, subsong, resume_at_secs),
                then,
                cause,
                skipped,
            );
        }
        Loaded::Empty | Loaded::Failed { .. } => {}
    }
}
fn set_play_as(m: &mut Model, fx: &mut Vec<Effect>, mode: PlayAs) {
    if m.play_as == mode {
        return;
    }
    m.play_as = mode;
    reopen_for_play_as(m, fx);
    fx.push(Effect::persist_model(m));
}

fn on_song_prepared(
    m: &mut Model,
    fx: &mut Vec<Effect>,
    load_id: LoadId,
    outcome: Result<Box<PreparedSongFacts>, LoadFailure>,
) {
    // Ignore Loading.subsong; facts.subsong holds the resolved index (0 if out of range).
    let Loaded::Loading {
        entry,
        load_id: active,
        ref path,
        subsong: _,
        then,
        resume_at_secs: res,
        cause,
        skipped,
    } = m.loaded
    else {
        return;
    };
    if load_id != active {
        return;
    }
    let path = path.clone();
    match outcome {
        Ok(facts) => {
            let avail = m.output.is_available();
            let clamped = if facts.duration_secs.is_finite() && facts.duration_secs >= 0.0 {
                res.clamp(0.0, facts.duration_secs)
            } else {
                res.max(0.0)
            };
            let play = match (then, avail, &m.output) {
                (Intent::Play | Intent::ResumeOnOutput, true, _) => Play::Playing,
                (Intent::ResumeOnOutput, false, Out::Lost { .. }) => Play::Suspended {
                    resume_seconds: clamped,
                },
                (Intent::Cue | Intent::Play | Intent::ResumeOnOutput, _, _) => Play::Cued,
            };
            let seek = (clamped > 0.0 && avail).then_some(clamped);
            let ready = facts.into_ready(entry, load_id, path, play, seek);
            if avail {
                let auto = matches!(ready.play, Play::Playing);
                fx.push(Effect::load_from_model(m, &ready, seek, auto));
            }
            m.loaded = Loaded::Ready(ready);
        }
        Err(reason) => {
            m.loaded = Loaded::Failed {
                entry,
                path,
                reason,
            };
            let skip = skipped.saturating_add(1);
            let wrap = m.playlist.repeat == RepeatMode::All;
            if cause == LoadCause::AutoAdvance
                && skip < m.playlist.entries.len()
                && let Some(id) = m.playlist.next_after(entry, wrap)
            {
                begin_load_with(m, fx, id, Intent::Play, LoadCause::AutoAdvance, skip, 0);
            }
        }
    }
}

const fn report_id(r: &Rep) -> u64 {
    match *r {
        Rep::Loaded { id, .. }
        | Rep::View { id, .. }
        | Rep::Ended { id, .. }
        | Rep::Refused { id, .. } => id,
    }
}

fn on_transport_report(m: &mut Model, fx: &mut Vec<Effect>, report: Rep) {
    let Loaded::Ready(ref mut r) = m.loaded else {
        return;
    };
    if report_id(&report) != r.load_id.get() {
        return;
    }
    match report {
        Rep::Loaded { view, .. } if r.pending_seek_secs.is_none() => r.view = view,
        Rep::Loaded { .. } => {}
        Rep::View { view, .. } => {
            r.pending_seek_secs = None;
            r.view = view;
        }
        Rep::Ended { view, .. } => {
            let cur = r.entry;
            r.pending_seek_secs = None;
            r.view = view;
            r.play = Play::Ended;
            match m.playlist.repeat {
                RepeatMode::One if m.output.is_available() => {
                    r.play = Play::Playing;
                    fx.push(Effect::replay_from_start());
                }
                RepeatMode::One => {}
                RepeatMode::Off | RepeatMode::All => {
                    let wrap = m.playlist.repeat == RepeatMode::All;
                    if let Some(next) = m.playlist.next_after(cur, wrap) {
                        begin_load_with(m, fx, next, Intent::Play, LoadCause::AutoAdvance, 0, 0);
                    }
                }
            }
        }
        Rep::Refused { error, .. } => {
            let (entry, path) = (r.entry, r.path.clone());
            m.loaded = Loaded::Failed {
                entry,
                path,
                reason: LoadFailure::UnsupportedOrInvalid(error),
            };
        }
    }
}

fn on_session_restored(m: &mut Model, fx: &mut Vec<Effect>, restored: RestoredSession) {
    match restored {
        RestoredSession::Empty => {}
        RestoredSession::Failed(err) => m.notice = Some(Notice::SessionCorrupt(err.to_string())),
        RestoredSession::Loaded(stored) => {
            m.volume = stored.volume;
            m.stereo_separation = stored.stereo_separation;
            m.interpolation = stored.interpolation;
            m.mod_filter = stored.mod_filter;
            let play_as_changed = m.play_as != stored.play_as;
            m.play_as = stored.play_as;
            // Fall back to WAV if the stored format is compiled out of this build.
            m.export_format = if stored.export_format.is_available() {
                stored.export_format
            } else {
                ExportFormat::Wav
            };
            m.playlist.repeat = stored.repeat;
            if m.output.is_available() {
                fx.push(Effect::restore_session_transport(m));
            }
            if m.playlist.entries.is_empty() && !stored.entries.is_empty() {
                let first = m.playlist.append_paths(stored.entries);
                let current = stored
                    .current_index
                    .and_then(|i| m.playlist.entries.get(i).map(|e| e.id));
                let target = current
                    .map(|id| (id, stored.subsong))
                    .or_else(|| first.map(|id| (id, 0)));
                if let Some((id, subsong)) = target {
                    begin_load_with(m, fx, id, Intent::Cue, LoadCause::User, 0, subsong);
                }
            } else if play_as_changed {
                reopen_for_play_as(m, fx);
            }
        }
    }
}

fn on_play_pause(m: &mut Model, fx: &mut Vec<Effect>, want: Option<bool>) {
    let avail = m.output.is_available();
    match &mut m.loaded {
        Loaded::Empty => {
            if want != Some(false)
                && avail
                && let Some(first) = m.playlist.entries.first().map(|e| e.id)
            {
                begin_load(m, fx, first, Intent::Play);
            }
        }
        Loaded::Loading { then, .. } => {
            if !want.unwrap_or(matches!(*then, Intent::Cue)) {
                *then = Intent::Cue;
            } else if avail {
                *then = Intent::Play;
            }
        }
        Loaded::Ready(r) => {
            let play = want.unwrap_or(!matches!(r.play, Play::Playing | Play::Suspended { .. }));
            match (r.play, play) {
                (Play::Playing, false) => {
                    r.play = Play::Paused;
                    if avail {
                        fx.push(Effect::transport_one(ToTransport::Pause));
                    }
                }
                (Play::Suspended { .. }, false) => r.play = Play::Paused,
                (Play::Cued | Play::Paused, true) if avail => {
                    r.play = Play::Playing;
                    fx.push(Effect::transport_one(ToTransport::Play));
                }
                (Play::Ended, true) if avail => {
                    r.play = Play::Playing;
                    r.pending_seek_secs = None;
                    fx.push(Effect::replay_from_start());
                }
                (Play::Cued | Play::Paused | Play::Ended, _)
                | (Play::Playing | Play::Suspended { .. }, true) => {}
            }
        }
        Loaded::Failed { .. } => {}
    }
}

fn on_remove_or_clear(m: &mut Model, fx: &mut Vec<Effect>, target: Option<EntryId>) {
    let unload = target.is_none() || m.playlist.current == target;
    match target {
        Some(id) => m.playlist.entries.retain(|e| e.id != id),
        None => {
            m.playlist.entries.clear();
            m.scan_epoch = m.scan_epoch.saturating_add(1);
        }
    }
    if unload {
        m.playlist.current = None;
        if matches!(m.loaded, Loaded::Ready(_)) && m.output.is_available() {
            fx.push(Effect::transport_one(ToTransport::Unload));
        }
        m.loaded = Loaded::Empty;
        m.export.close_non_running();
    }
    fx.push(Effect::persist_model(m));
}

#[must_use]
pub fn update(mut model: Model, message: Msg) -> (Model, Vec<Effect>) {
    if let Msg::MediaKeyReceived(intent) = message {
        return update(model, Msg::from_media_key(intent));
    }
    let mut fx = Vec::new();
    match message {
        Msg::OpenFilesRequested | Msg::OpenFolderRequested => {
            let id = model.alloc_dialog_id();
            model.active_open_dialog_id = Some(id);
            let folder = matches!(message, Msg::OpenFolderRequested);
            fx.push(Effect::open_dialog(id, folder));
        }
        Msg::OpenDialogCanceled { dialog_id } => {
            if model.active_open_dialog_id == Some(dialog_id) {
                model.active_open_dialog_id = None;
            }
        }
        Msg::OpenDialogPathsChosen {
            dialog_id: d,
            paths: p,
        } => {
            if model.active_open_dialog_id == Some(d) {
                model.active_open_dialog_id = None;
                if !p.is_empty() {
                    fx.push(Effect::scan_paths(model.scan_epoch, p));
                }
            }
        }
        Msg::ExternalPathsSubmitted { paths } => {
            if !paths.is_empty() {
                fx.push(Effect::scan_paths(model.scan_epoch, paths));
            }
        }
        Msg::PathsScanned {
            scan_epoch,
            paths: p,
            empty_dir: e,
            error: err,
        } => {
            if scan_epoch != model.scan_epoch {
                return (model, fx);
            }
            if !p.is_empty() {
                let first = model.playlist.append_paths(p);
                if matches!(model.loaded, Loaded::Empty)
                    && let Some(id) = first
                {
                    begin_load(&mut model, &mut fx, id, Intent::Cue);
                }
                fx.push(Effect::persist_model(&model));
            } else if e {
                model.notice = Some(Notice::EmptyFolder);
            } else if let Some(msg) = err {
                model.notice = Some(Notice::ScanFailed(msg));
            }
        }
        Msg::SessionRestored(r) => on_session_restored(&mut model, &mut fx, r),
        Msg::SessionSaveFailed(msg) => model.notice = Some(Notice::SessionSaveFailed(msg)),
        Msg::TrackChosen(e) => choose(&mut model, &mut fx, e, true),
        Msg::TrackCued(e) => choose(&mut model, &mut fx, e, false),
        Msg::TrackRemoved(e) => on_remove_or_clear(&mut model, &mut fx, Some(e)),
        Msg::PlaylistCleared => on_remove_or_clear(&mut model, &mut fx, None),
        Msg::PlayRequested => on_play_pause(&mut model, &mut fx, Some(true)),
        Msg::PauseRequested => on_play_pause(&mut model, &mut fx, Some(false)),
        Msg::PlayPauseToggled => on_play_pause(&mut model, &mut fx, None),
        Msg::StopRequested => on_stop(&mut model, &mut fx),
        Msg::NextRequested | Msg::PreviousRequested => {
            let next = if matches!(message, Msg::NextRequested) {
                model.playlist.next_or_first()
            } else {
                model.playlist.previous_or_last()
            };
            if let Some(id) = next {
                choose(&mut model, &mut fx, id, true);
            }
        }
        Msg::NextSubsongRequested => step_subsong(&mut model, &mut fx, true),
        Msg::PreviousSubsongRequested => step_subsong(&mut model, &mut fx, false),
        Msg::SongTextToggled => {
            model.song_text_shown =
                !model.song_text_shown && matches!(model.loaded, Loaded::Ready(_));
        }
        Msg::SongTextClosed => model.song_text_shown = false,
        Msg::SeekToSecondsRequested(s) => on_seek_seconds(&mut model, &mut fx, s),
        Msg::SeekBySecondsRequested(d) => {
            if let Loaded::Ready(ref r) = model.loaded {
                let target = r.pending_seek_secs.unwrap_or(r.view.seconds) + d;
                on_seek_seconds(&mut model, &mut fx, target);
            }
        }
        Msg::SeekToOrderRowRequested { order, row } => {
            seek_order_row(&mut model, &mut fx, order, row)
        }
        Msg::PreviousOrderRequested | Msg::NextOrderRequested => {
            let forward = matches!(message, Msg::NextOrderRequested);
            if let Loaded::Ready(ref r) = model.loaded
                && let Some(order) = r.order_step(forward)
            {
                seek_order_row(&mut model, &mut fx, order, 0);
            }
        }
        Msg::ChannelMuteToggled(ch) => {
            if let Loaded::Ready(ref mut r) = model.loaded
                && let Some(muted) = r.toggle_mute(ch)
                && model.output.is_available()
            {
                fx.push(Effect::set_mute(ch, muted));
            }
        }
        Msg::RepeatModeCycled => {
            let r = model.playlist.repeat.cycle();
            set_repeat(&mut model, &mut fx, r);
        }
        Msg::RepeatModeSet(r) => set_repeat(&mut model, &mut fx, r),
        Msg::VolumeSet(raw) => {
            if let Some(vol) = Volume::from_clamped(raw) {
                model.volume = vol;
                emit_and_persist(&model, &mut fx, Some(Effect::set_volume(vol)));
            }
        }
        Msg::StereoSeparationSet(raw) => {
            if let Ok(sep) = StereoSeparation::from_clamped(raw) {
                model.stereo_separation = sep;
                emit_and_persist(&model, &mut fx, Some(Effect::set_stereo(sep)));
            }
        }
        Msg::InterpolationSet(mode) => set_interpolation(&mut model, &mut fx, mode),
        Msg::ExportFormatChosen(format) => {
            if format.is_available() && format != model.export_format {
                model.export_format = format;
                fx.push(Effect::persist_model(&model));
            }
        }
        Msg::InterpolationCycled => {
            let mode = model.next_interpolation();
            set_interpolation(&mut model, &mut fx, mode);
        }
        Msg::ModFilterSet(mod_filter) => set_mod_filter(&mut model, &mut fx, mod_filter),
        Msg::ModFilterCycled => {
            let mod_filter = model.next_mod_filter();
            set_mod_filter(&mut model, &mut fx, mod_filter);
        }
        Msg::PlayAsSet(mode) => set_play_as(&mut model, &mut fx, mode),
        Msg::PlayAsCycled => {
            let mode = model.next_play_as();
            set_play_as(&mut model, &mut fx, mode);
        }
        Msg::SongPrepared { load_id, outcome } => {
            on_song_prepared(&mut model, &mut fx, load_id, outcome);
        }
        Msg::TransportReport(r) => on_transport_report(&mut model, &mut fx, *r),
        Msg::OutputEvent(ev) => output_event(&mut model, &mut fx, ev),
        Msg::OutputRetryRequested => {
            if !model.output.is_available() {
                fx.push(Effect::RetryAudioOutput);
            }
        }
        Msg::ExportRequested => export_requested(&mut model, &mut fx),
        Msg::ExportDestinationChosen {
            dialog_id: d,
            dest_path: p,
        } => export_destination_chosen(&mut model, &mut fx, d, p),
        Msg::ExportDialogCanceled { dialog_id } => model.export.cancel_dialog(dialog_id),
        Msg::ExportProgress { job_id, fraction } => model.export.advance_progress(job_id, fraction),
        Msg::ExportFinished { job_id, outcome } => model.export.finish_job(job_id, outcome),
        Msg::ExportCanceled => {
            if let Exp::Exporting { job_id, .. } = model.export {
                fx.push(Effect::CancelExport(job_id));
            }
            model.export = Exp::Idle;
        }
        Msg::ExportDismissed => model.export.close_non_running(),
        Msg::DesktopBusChanged(bus) => model.bus = bus,
        Msg::NoticeDismissed => model.notice = None,
        Msg::MediaKeyReceived(_) => {}
    }
    if matches!(model.loaded, Loaded::Empty | Loaded::Failed { .. }) {
        model.song_text_shown = false;
    }
    if matches!(model.bus, DesktopBusState::Connected) {
        fx.push(Effect::media_controls(&model));
    }
    (model, fx)
}
