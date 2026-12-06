use lighttracker_engine::Song;
use lighttracker_transport::{AudioOutputPort, NativeTransport, SequenceSettings, TransportError};

use crate::diagnostics::{Diagnostic, DiagnosticId, DiagnosticLocation, ExitClass, song_warnings};
use crate::options::{SongNumber, mute_warnings};
use crate::policy::{open_resolved_song, resolve_inputs};
use crate::ports::FsPort;
use crate::request::{InputOperand, Plan, PlanDelta, PlayRecord, PlayRequest, Response};

fn transport_err_to_diag(err: &TransportError) -> Diagnostic {
    let id = match err {
        TransportError::Unavailable(_) => DiagnosticId::EnvAudioUnavailable,
        TransportError::StreamLost(_) => DiagnosticId::EnvAudioStreamLost,
        TransportError::QueueRefused(_)
        | TransportError::WorkerExited
        | TransportError::InvalidStereoSeparation(_)
        | TransportError::SpawnFailed(_) => DiagnosticId::InternalPanic,
    };
    Diagnostic::new(id, DiagnosticLocation::none(), err.to_string())
}

fn holding(
    wanted: SongNumber,
    (display, song): (String, Song),
) -> Result<(String, Song), Diagnostic> {
    let count = if wanted == SongNumber::FIRST {
        1
    } else {
        song.song_count()
    };
    if wanted.index() < count {
        return Ok((display, song));
    }
    Err(wanted.out_of_range(&display, count))
}

#[must_use]
pub fn run_play(
    req: &PlayRequest,
    fs: &dyn FsPort,
    audio: &mut dyn AudioOutputPort,
    stdin_bytes: Option<&[u8]>,
) -> Response<Vec<PlayRecord>> {
    let pos_stdin = req
        .inputs
        .iter()
        .any(|op| matches!(op, InputOperand::StandardInput));
    if req.files_from_stdin && pos_stdin {
        return Response::single_err(Diagnostic::new(
            DiagnosticId::UsageConflictingOptions,
            DiagnosticLocation::none(),
            "Cannot read both module bytes ('-') and '--files-from -' from standard input.",
        ));
    }
    if req.inputs.is_empty() {
        return Response::single_err(Diagnostic::new(
            DiagnosticId::InputNoModulesFound,
            DiagnosticLocation::none(),
            "No input modules were supplied.",
        ));
    }
    let inputs_display: Vec<String> = req.inputs.iter().map(InputOperand::display).collect();
    let resolved = resolve_inputs(&req.inputs, fs, ExitClass::Failed);

    if req.dry_run {
        let mut deltas = Vec::new();
        let mut refusals = Vec::new();
        let mut exit_class = ExitClass::Success;
        if let Err(err) = audio.probe_config() {
            let diag = Diagnostic::new(
                DiagnosticId::EnvAudioUnavailable,
                DiagnosticLocation::none(),
                err.to_string(),
            );
            exit_class = exit_class.combine_batch(diag.exit_class);
            refusals.push(diag);
        }
        for item in &resolved {
            match open_resolved_song(item, fs, stdin_bytes, req.play_as, ExitClass::Failed)
                .and_then(|read| holding(req.song, read))
            {
                Ok((display, _)) => deltas.push(PlanDelta {
                    input: display,
                    action: String::from("play_audio"),
                    target: Some(String::from("default_audio_output")),
                    bytes: None,
                    frames: None,
                }),
                Err(diag) => {
                    exit_class = exit_class.combine_batch(diag.exit_class);
                    refusals.push(diag);
                }
            }
        }
        return Response::Planned {
            plan: Plan::for_play(inputs_display, deltas, refusals),
            exit_class,
        };
    }

    if let Err(err) = audio.probe_config() {
        return Response::single_err(Diagnostic::new(
            DiagnosticId::EnvAudioUnavailable,
            DiagnosticLocation::none(),
            err.to_string(),
        ));
    }

    let mut loaded = Vec::new();
    let mut errors = Vec::new();
    let mut all_warnings = Vec::new();
    let mut exit_class = ExitClass::Success;

    for item in &resolved {
        match open_resolved_song(item, fs, stdin_bytes, req.play_as, ExitClass::Failed)
            .and_then(|read| holding(req.song, read))
        {
            Ok((display, song)) => {
                let mut warnings = song_warnings(&display, &song);
                let channels = song.module().channels().get();
                warnings.extend(mute_warnings(&display, &req.muted, channels));
                all_warnings.extend(warnings.iter().cloned());
                loaded.push((display, song, warnings));
            }
            Err(diag) => {
                exit_class = exit_class.combine_batch(diag.exit_class);
                errors.push(diag);
            }
        }
    }
    if loaded.is_empty() {
        if errors.is_empty() {
            return Response::single_err(Diagnostic::new(
                DiagnosticId::InputNoModulesFound,
                DiagnosticLocation::none(),
                "No playable tracker modules were found.",
            ));
        }
        return Response::Err {
            diagnostics: errors,
            exit_class,
        };
    }

    let muted_zero: Vec<usize> = req.muted.iter().map(|c| c.zero_based_index()).collect();
    let muted_nums: Vec<u8> = req.muted.iter().map(|c| c.get()).collect();
    let sequence: Vec<(&Song, &[usize])> = loaded
        .iter()
        .map(|(_, song, _)| (song, muted_zero.as_slice()))
        .collect();

    let settings = SequenceSettings {
        stereo_separation: req.stereo_separation.get(),
        interpolation: req.interpolation,
        mod_filter: req.mod_filter,
        song: req.song.index(),
    };
    let summaries = match NativeTransport::play_sequence(audio, &sequence, settings) {
        Ok(list) => list,
        Err(err) => return Response::single_err(transport_err_to_diag(&err)),
    };

    let mut records = Vec::with_capacity(loaded.len());
    for ((display, _, warnings), summary) in loaded.into_iter().zip(summaries) {
        records.push(PlayRecord {
            input: display,
            rate: summary.sample_rate,
            channels: summary.channels,
            frames: summary.frames,
            stereo_separation: req.stereo_separation.get(),
            song: req.song.get(),
            interpolation: req.interpolation.name(),
            mod_filter: req.mod_filter.name(),
            play_as: req.play_as.name(),
            muted: muted_nums.clone(),
            warnings,
        });
    }

    all_warnings.extend(errors);
    Response::Ok {
        value: records,
        exit_class,
        warnings: all_warnings,
    }
}
