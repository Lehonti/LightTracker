use lighttracker_encoders::ExportFormat;
use std::path::PathBuf;
use std::sync::Arc;

use lighttracker_app::{
    DesktopBusState, DialogId, Effect, EntryId, ExportJobId, ExportState, LoadCause, LoadFailure,
    LoadId, LoadIntent, LoadedState, MediaKeyIntent, Message, Model, Notice, NowPlayingSnapshot,
    OutputState, PreparedSongFacts, ReadySong, RepeatMode, RestoredSession, SESSION_SCHEMA_VERSION,
    SessionParseError, SongOrder, SongPatternWords, SongText, StateStoreError, StereoSeparation,
    StoredSession, TransportPlayState, Volume, encode_session, parse_session, update,
};
use lighttracker_engine::{
    CELL_BYTES, CellField, ChannelCount, EngineView, INTERPOLATION_DEFAULT, INTERPOLATION_MODES,
    InterpolationMode, MOD_FILTER_DEFAULT, MOD_FILTERS, ModFilter, ModuleError, PLAY_AS,
    PLAY_AS_DEFAULT, PlayAs, PlaybackMode, STEREO_SEPARATION_LEAST, STEREO_SEPARATION_MOST,
    STEREO_SEPARATION_NEUTRAL, Song,
};
use lighttracker_transport::{OutputEvent, ToTransport, TransportReport};

type TestResult<T = ()> = Result<T, String>;

fn four_channels() -> TestResult<ChannelCount> {
    ChannelCount::new(4).map_err(|e| format!("ChannelCount::new(4): {e}"))
}

fn dummy_view(seconds: f64, ended: bool) -> TestResult<EngineView> {
    let mut view = EngineView::empty(four_channels()?);
    view.rows = 64;
    view.speed = 6;
    view.tempo = 125.0;
    view.global_volume = 64.0;
    view.seconds = seconds;
    view.ended = ended;
    Ok(view)
}

fn dummy_facts(title: &str) -> TestResult<Box<PreparedSongFacts>> {
    Ok(Box::new(PreparedSongFacts {
        bytes: Arc::from(vec![1_u8, 2, 3, 4]),
        title: title.to_owned(),
        format_name: String::from("ProTracker"),
        channels: four_channels()?,
        song_orders: vec![
            SongOrder {
                order: 0,
                pattern: 0,
            },
            SongOrder {
                order: 1,
                pattern: 1,
            },
        ],
        subsong: 0,
        subsongs: 1,
        duration_secs: 120.0,
        warnings: Vec::new(),
        initial_view: dummy_view(0.0, false)?,
        pattern_words: Arc::new(SongPatternWords::default()),
        song_text: Arc::new(SongText::default()),
    }))
}

fn find_prepare_load_id(fx: &[Effect]) -> Option<LoadId> {
    fx.iter().find_map(|e| {
        if let Effect::PrepareSong { load_id, .. } = e {
            Some(*load_id)
        } else {
            None
        }
    })
}

fn find_transport_batch(fx: &[Effect]) -> Option<&[ToTransport]> {
    fx.iter().find_map(|e| {
        if let Effect::TransportBatch(cmds) = e {
            Some(cmds.as_slice())
        } else {
            None
        }
    })
}

fn model_with_output() -> Model {
    let (m, _) = update(
        Model::new(),
        Message::OutputEvent(OutputEvent::Available {
            sample_rate: 48_000,
            channels: 2,
        }),
    );
    m
}

fn prepare_ready(m: Model, paths: &[&str], play_after_load: bool) -> TestResult<(Model, LoadId)> {
    let (m, fx) = update(
        m,
        Message::PathsScanned {
            scan_epoch: 0,
            paths: paths.iter().map(PathBuf::from).collect(),
            empty_dir: false,
            error: None,
        },
    );
    let load_id = find_prepare_load_id(&fx)
        .ok_or_else(|| String::from("PathsScanned on Empty must emit PrepareSong"))?;
    let (m, _) = update(
        m,
        Message::SongPrepared {
            load_id,
            outcome: Ok(dummy_facts("Song A")?),
        },
    );
    if play_after_load {
        let (m, _) = update(m, Message::PlayRequested);
        Ok((m, load_id))
    } else {
        Ok((m, load_id))
    }
}

fn synth_valid_mod(title: &str) -> Vec<u8> {
    let mut bytes = vec![0_u8; 1084 + 64 * 4 * 4];
    for (slot, b) in bytes.iter_mut().take(20).zip(title.as_bytes()) {
        *slot = *b;
    }
    if let Some(slot) = bytes.get_mut(950) {
        *slot = 1;
    }
    if let Some(slot) = bytes.get_mut(951) {
        *slot = 127;
    }
    if let Some(slot) = bytes.get_mut(952) {
        *slot = 0;
    }
    if let Some(sig) = bytes.get_mut(1080..1084) {
        sig.copy_from_slice(b"M.K.");
    }
    bytes
}

#[test]
fn cold_start_open_dialogs_and_path_scanning_guard_generations() -> TestResult {
    let m = Model::new();
    assert!(matches!(m.loaded, LoadedState::Empty));
    assert!(matches!(m.output, OutputState::Absent { .. }));

    let (m, fx) = update(m, Message::OpenFilesRequested);
    let [Effect::OpenFilesDialog { dialog_id: d1 }] = fx.as_slice() else {
        return Err(format!("expected OpenFilesDialog, got {fx:?}"));
    };
    let d1 = *d1;
    let (m, fx) = update(m, Message::OpenFolderRequested);
    let [Effect::OpenFolderDialog { dialog_id: d2 }] = fx.as_slice() else {
        return Err(format!("expected OpenFolderDialog, got {fx:?}"));
    };
    let d2 = *d2;
    assert_ne!(d1, d2);

    let (m, fx) = update(m, Message::OpenDialogCanceled { dialog_id: d1 });
    assert!(fx.is_empty());
    assert_eq!(m.active_open_dialog_id, Some(d2));
    let (m, fx) = update(
        m,
        Message::OpenDialogPathsChosen {
            dialog_id: d1,
            paths: vec![PathBuf::from("stale.mod")],
        },
    );
    assert!(fx.is_empty());
    assert_eq!(m.active_open_dialog_id, Some(d2));

    let (m, fx) = update(
        m,
        Message::OpenDialogPathsChosen {
            dialog_id: d2,
            paths: vec![PathBuf::from("dir/")],
        },
    );
    assert_eq!(m.active_open_dialog_id, None);
    assert!(matches!(fx.as_slice(), [Effect::ScanPaths { .. }]));

    let (m, fx) = update(
        m,
        Message::ExternalPathsSubmitted {
            paths: vec![PathBuf::from("drop.xm")],
        },
    );
    assert!(matches!(fx.as_slice(), [Effect::ScanPaths { .. }]));

    let (m, _) = update(
        m,
        Message::PathsScanned {
            scan_epoch: 0,
            paths: Vec::new(),
            empty_dir: true,
            error: None,
        },
    );
    assert_eq!(m.notice, Some(Notice::EmptyFolder));
    let (m, _) = update(
        m,
        Message::PathsScanned {
            scan_epoch: 0,
            paths: Vec::new(),
            empty_dir: false,
            error: Some(String::from("permission denied")),
        },
    );
    assert_eq!(
        m.notice,
        Some(Notice::ScanFailed(String::from("permission denied")))
    );
    let (m, _) = update(m, Message::NoticeDismissed);
    assert_eq!(m.notice, None);

    let (m, fx) = update(
        m,
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![PathBuf::from("a.mod"), PathBuf::from("b.xm")],
            empty_dir: false,
            error: None,
        },
    );
    assert_eq!(m.playlist.entries.len(), 2);
    assert_eq!(m.playlist.current_index(), Some(0));
    assert!(matches!(m.loaded, LoadedState::Loading { .. }));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::PersistSession(stored) if stored.current_index == Some(0) && stored.entries.len() == 2
    )));
    assert!(find_prepare_load_id(&fx).is_some());

    let (m, fx_scan) = update(
        m,
        Message::ExternalPathsSubmitted {
            paths: vec![PathBuf::from("slow-folder")],
        },
    );
    let old_epoch = match fx_scan.as_slice() {
        [Effect::ScanPaths { scan_epoch, .. }] => *scan_epoch,
        other => return Err(format!("expected ScanPaths effect, got {other:?}")),
    };
    let (m, _) = update(m, Message::PlaylistCleared);
    assert!(m.playlist.entries.is_empty());
    let (m, fx_stale) = update(
        m,
        Message::PathsScanned {
            scan_epoch: old_epoch,
            paths: vec![PathBuf::from("ghost.xm")],
            empty_dir: false,
            error: None,
        },
    );
    assert!(
        m.playlist.entries.is_empty(),
        "stale PathsScanned from before PlaylistCleared must be ignored"
    );
    assert!(fx_stale.is_empty());
    Ok(())
}

#[test]
fn session_restored_preserves_early_launch_playlist_and_syncs_sound_settings() -> TestResult {
    let m = model_with_output();
    let (m, fx) = update(m, Message::SessionRestored(RestoredSession::Empty));
    assert!(fx.is_empty());

    let (m, _) = update(
        m,
        Message::SessionRestored(RestoredSession::Failed(StateStoreError::Io(String::from(
            "corrupt disk",
        )))),
    );
    assert!(matches!(m.notice, Some(Notice::SessionCorrupt(_))));

    let (seeded, _) = update(Model::new(), Message::VolumeSet(0.5));
    let (seeded, _) = update(seeded, Message::StereoSeparationSet(60.0));
    let stored = StoredSession {
        version: SESSION_SCHEMA_VERSION,
        entries: vec![PathBuf::from("saved1.mod"), PathBuf::from("saved2.s3m")],
        current_index: Some(1),
        repeat: RepeatMode::One,
        volume: seeded.volume,
        stereo_separation: seeded.stereo_separation,
        interpolation: InterpolationMode::Cubic,
        mod_filter: ModFilter::A500,
        play_as: PlayAs::Openmpt,
        subsong: 0,
        export_format: ExportFormat::Wav,
    };

    let (restored, fx) = update(
        m,
        Message::SessionRestored(RestoredSession::Loaded(stored.clone())),
    );
    assert_eq!(restored.playlist.entries.len(), 2);
    assert_eq!(restored.playlist.current_index(), Some(1));
    assert_eq!(restored.playlist.repeat, RepeatMode::One);
    assert_eq!(restored.volume.as_f64().to_bits(), 0.5_f64.to_bits());
    assert_eq!(
        restored.stereo_separation.as_f64().to_bits(),
        60.0_f64.to_bits()
    );
    assert_eq!(restored.interpolation, InterpolationMode::Cubic);
    assert_eq!(restored.mod_filter, ModFilter::A500);
    assert_eq!(restored.play_as, PlayAs::Openmpt);
    assert!(find_prepare_load_id(&fx).is_some());
    assert!(find_transport_batch(&fx).is_some());

    let (with_launch, _) = prepare_ready(model_with_output(), &["launch.xm"], false)?;
    let (after, fx) = update(
        with_launch,
        Message::SessionRestored(RestoredSession::Loaded(stored)),
    );
    assert_eq!(after.playlist.entries.len(), 1);
    assert_eq!(
        after.playlist.entries.first().map(|e| e.path.as_path()),
        Some(std::path::Path::new("launch.xm"))
    );
    assert_eq!(after.play_as, PlayAs::Openmpt);
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::PrepareSong {
            play_as: PlayAs::Openmpt,
            ..
        }
    )));
    assert_eq!(
        after.stereo_separation.as_f64().to_bits(),
        60.0_f64.to_bits()
    );
    let cmds = find_transport_batch(&fx).ok_or_else(|| {
        String::from("must sync StereoSeparation, Interpolation, Volume, and Mode when Ready")
    })?;
    assert!(
        cmds.iter()
            .any(|c| matches!(c, ToTransport::StereoSeparation { .. }))
    );
    assert!(cmds.iter().any(|c| matches!(
        c,
        ToTransport::Interpolation {
            mode: InterpolationMode::Cubic
        }
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        ToTransport::ModFilter {
            model: ModFilter::A500
        }
    )));
    assert!(cmds.iter().any(|c| matches!(c, ToTransport::Volume { .. })));
    assert!(cmds.iter().any(|c| matches!(
        c,
        ToTransport::Mode {
            mode: PlaybackMode::Loop
        }
    )));

    let (after, _) = update(
        after,
        Message::SessionSaveFailed(String::from("read-only fs")),
    );
    assert_eq!(
        after.notice,
        Some(Notice::SessionSaveFailed(String::from("read-only fs")))
    );
    Ok(())
}

#[test]
fn stale_load_and_reports_during_loading_are_dropped() -> TestResult {
    let m = model_with_output();
    let (m, fx) = update(
        m,
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![PathBuf::from("first.mod"), PathBuf::from("second.mod")],
            empty_dir: false,
            error: None,
        },
    );
    let first_id = find_prepare_load_id(&fx).ok_or_else(|| String::from("first PrepareSong"))?;
    let second_entry = m
        .playlist
        .entries
        .get(1)
        .ok_or_else(|| String::from("second entry"))?
        .id;
    let (m, fx) = update(m, Message::TrackChosen(second_entry));
    let second_id = find_prepare_load_id(&fx).ok_or_else(|| String::from("second PrepareSong"))?;
    assert_ne!(first_id, second_id);

    let (m, fx) = update(
        m,
        Message::TransportReport(Box::new(TransportReport::Ended {
            id: first_id.get(),
            view: dummy_view(120.0, true)?,
        })),
    );
    assert!(fx.is_empty());
    assert!(matches!(m.loaded, LoadedState::Loading { load_id, .. } if load_id == second_id));

    let (m, fx) = update(
        m,
        Message::SongPrepared {
            load_id: first_id,
            outcome: Ok(dummy_facts("Stale")?),
        },
    );
    assert!(fx.is_empty());
    assert!(matches!(m.loaded, LoadedState::Loading { load_id, .. } if load_id == second_id));

    let (m, fx) = update(
        m,
        Message::SongPrepared {
            load_id: second_id,
            outcome: Ok(dummy_facts("Second")?),
        },
    );
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r)
            if r.load_id == second_id && matches!(r.play, TransportPlayState::Playing)
    ));
    let batch = find_transport_batch(&fx).ok_or_else(|| String::from("load batch"))?;
    assert!(matches!(
        batch.first(),
        Some(ToTransport::StereoSeparation { .. })
    ));
    assert!(matches!(
        batch.get(1),
        Some(ToTransport::Interpolation { mode }) if *mode == INTERPOLATION_DEFAULT
    ));
    assert!(matches!(
        batch.get(2),
        Some(ToTransport::ModFilter { model }) if *model == MOD_FILTER_DEFAULT
    ));
    assert!(matches!(batch.get(3), Some(ToTransport::Volume { .. })));
    assert!(matches!(batch.get(4), Some(ToTransport::Load { id, .. }) if *id == second_id.get()));
    assert!(matches!(batch.last(), Some(ToTransport::Play)));
    Ok(())
}

#[test]
fn auto_advance_skips_corrupt_entries_and_stops_after_full_playlist() -> TestResult {
    let (m, id1) = prepare_ready(model_with_output(), &["a.mod", "b.mod", "c.mod"], true)?;
    let (m, _) = update(m, Message::RepeatModeSet(RepeatMode::All));
    let (m, fx) = update(
        m,
        Message::TransportReport(Box::new(TransportReport::Ended {
            id: id1.get(),
            view: dummy_view(120.0, true)?,
        })),
    );
    let id2 = find_prepare_load_id(&fx).ok_or_else(|| String::from("auto-advance load 2"))?;
    assert!(matches!(
        m.loaded,
        LoadedState::Loading {
            cause: LoadCause::AutoAdvance,
            skipped: 0,
            ..
        }
    ));

    let (m, fx) = update(
        m,
        Message::SongPrepared {
            load_id: id2,
            outcome: Err(LoadFailure::FileUnreadable(String::from("bad b"))),
        },
    );
    let id3 = find_prepare_load_id(&fx).ok_or_else(|| String::from("auto-advance load 3"))?;
    let (m, fx) = update(
        m,
        Message::SongPrepared {
            load_id: id3,
            outcome: Err(LoadFailure::TooLarge { bytes: 99_999_999 }),
        },
    );
    let id4 = find_prepare_load_id(&fx).ok_or_else(|| String::from("auto-advance wrap load"))?;
    let (m, fx) = update(
        m,
        Message::SongPrepared {
            load_id: id4,
            outcome: Err(LoadFailure::FileUnreadable(String::from("bad a"))),
        },
    );
    assert!(matches!(m.loaded, LoadedState::Failed { .. }));
    assert!(find_prepare_load_id(&fx).is_none());
    Ok(())
}

#[test]
fn play_pause_stop_and_ended_replay_cover_loading_and_ready_states() -> TestResult {
    let m = model_with_output();
    let (m, _) = update(
        m,
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![PathBuf::from("a.mod")],
            empty_dir: false,
            error: None,
        },
    );
    let (m, _) = update(m, Message::PlayRequested);
    assert!(matches!(
        m.loaded,
        LoadedState::Loading {
            then: LoadIntent::Play,
            ..
        }
    ));
    let (m, _) = update(m, Message::PlayPauseToggled);
    assert!(matches!(
        m.loaded,
        LoadedState::Loading {
            then: LoadIntent::Cue,
            ..
        }
    ));
    let (m, _) = update(m, Message::PlayPauseToggled);
    assert!(matches!(
        m.loaded,
        LoadedState::Loading {
            then: LoadIntent::Play,
            ..
        }
    ));
    let (m, _) = update(m, Message::StopRequested);
    assert!(matches!(
        m.loaded,
        LoadedState::Loading {
            then: LoadIntent::Cue,
            ..
        }
    ));

    let (m, id) = prepare_ready(model_with_output(), &["only.mod"], false)?;
    let (m, fx) = update(m, Message::PlayRequested);
    assert!(matches!(
        find_transport_batch(&fx),
        Some([ToTransport::Play])
    ));
    let (m, fx) = update(m, Message::PauseRequested);
    assert!(matches!(
        find_transport_batch(&fx),
        Some([ToTransport::Pause])
    ));
    let (m, _) = update(m, Message::PlayPauseToggled);
    let (m, _) = update(
        m,
        Message::TransportReport(Box::new(TransportReport::Ended {
            id: id.get(),
            view: dummy_view(120.0, true)?,
        })),
    );
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Ended)
    ));
    let (m, fx) = update(m, Message::PlayRequested);
    assert!(matches!(
        find_transport_batch(&fx),
        Some([ToTransport::SeekTime { seconds }, ToTransport::Play])
            if seconds.to_bits() == 0.0_f64.to_bits()
    ));
    let (m, fx) = update(m, Message::StopRequested);
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Cued)
    ));
    assert!(matches!(
        find_transport_batch(&fx),
        Some([ToTransport::Pause, ToTransport::SeekTime { seconds }])
            if seconds.to_bits() == 0.0_f64.to_bits()
    ));
    Ok(())
}

#[test]
fn track_navigation_remove_and_clear_preserve_running_export_only() -> TestResult {
    let (m, _) = prepare_ready(model_with_output(), &["a.mod", "b.mod", "c.mod"], true)?;
    let id_a = m
        .playlist
        .entries
        .first()
        .ok_or_else(|| String::from("entry 0"))?
        .id;
    let id_b = m
        .playlist
        .entries
        .get(1)
        .ok_or_else(|| String::from("entry 1"))?
        .id;
    let id_c = m
        .playlist
        .entries
        .get(2)
        .ok_or_else(|| String::from("entry 2"))?
        .id;

    let (m, _) = update(m, Message::NextRequested);
    assert_eq!(m.playlist.current, Some(id_b));
    let (m, _) = update(m, Message::PreviousRequested);
    assert_eq!(m.playlist.current, Some(id_a));
    let (m, _) = update(m, Message::TrackCued(id_c));
    assert_eq!(m.playlist.current, Some(id_c));
    assert!(matches!(
        m.loaded,
        LoadedState::Loading {
            then: LoadIntent::Cue,
            ..
        }
    ));

    let (m, _) = prepare_ready(model_with_output(), &["a.mod", "b.mod"], true)?;
    let (m, fx) = update(m, Message::ExportRequested);
    let [Effect::OpenExportSaveDialog { dialog_id, .. }] = fx.as_slice() else {
        return Err(format!("expected OpenExportSaveDialog, got {fx:?}"));
    };
    let dialog_id = *dialog_id;
    let (m, _) = update(
        m,
        Message::ExportDestinationChosen {
            dialog_id,
            dest_path: PathBuf::from("out.wav"),
        },
    );
    assert!(matches!(m.export, ExportState::Exporting { .. }));

    let non_current = m
        .playlist
        .entries
        .get(1)
        .ok_or_else(|| String::from("non_current"))?
        .id;
    let (m, fx) = update(m, Message::TrackRemoved(non_current));
    assert!(matches!(m.loaded, LoadedState::Ready(_)));
    assert!(find_transport_batch(&fx).is_none());

    let (m, fx) = update(m, Message::PlaylistCleared);
    assert!(matches!(m.loaded, LoadedState::Empty));
    assert!(matches!(m.export, ExportState::Exporting { .. }));
    assert!(matches!(
        find_transport_batch(&fx),
        Some([ToTransport::Unload])
    ));
    Ok(())
}

#[test]
fn offline_time_seek_from_cued_suspended_and_ended_transitions_to_paused_and_restores() -> TestResult
{
    let (m, _) = prepare_ready(Model::new(), &["offline.mod"], false)?;
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Cued)
    ));
    let (m, fx) = update(m, Message::SeekToSecondsRequested(42.5));
    assert!(fx.is_empty());
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r)
            if matches!(r.play, TransportPlayState::Paused) && (r.view.seconds - 42.5).abs() < 1e-9
    ));
    let (m, fx) = update(
        m,
        Message::OutputEvent(OutputEvent::Restored {
            sample_rate: 48_000,
            channels: 2,
        }),
    );
    let batch = find_transport_batch(&fx).ok_or_else(|| String::from("restore batch"))?;
    assert!(
        batch.iter().any(
            |c| matches!(c, ToTransport::SeekTime { seconds } if (*seconds - 42.5).abs() < 1e-9)
        )
    );
    assert!(!batch.iter().any(|c| matches!(c, ToTransport::Play)));
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Paused)
    ));

    let (m, _) = prepare_ready(model_with_output(), &["susp.mod"], true)?;
    let (m, _) = update(
        m,
        Message::OutputEvent(OutputEvent::Lost {
            reason: String::from("unplugged"),
        }),
    );
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Suspended { .. })
    ));
    let (m, _) = update(m, Message::SeekToSecondsRequested(19.0));
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r)
            if matches!(r.play, TransportPlayState::Paused) && (r.view.seconds - 19.0).abs() < 1e-9
    ));

    let (m, id) = prepare_ready(model_with_output(), &["ended.mod"], true)?;
    let (m, _) = update(
        m,
        Message::TransportReport(Box::new(TransportReport::Ended {
            id: id.get(),
            view: dummy_view(120.0, true)?,
        })),
    );
    let (m, _) = update(
        m,
        Message::OutputEvent(OutputEvent::Lost {
            reason: String::from("lost"),
        }),
    );
    let (m, _) = update(m, Message::SeekToSecondsRequested(10.0));
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r)
            if matches!(r.play, TransportPlayState::Paused) && (r.view.seconds - 10.0).abs() < 1e-9
    ));
    Ok(())
}

#[test]
fn output_lost_absent_and_restore_shield_pending_seek_and_preserve_mutes() -> TestResult {
    let (m, id) = prepare_ready(model_with_output(), &["track.mod"], true)?;
    let (m, _) = update(m, Message::ChannelMuteToggled(2));
    let (m, _) = update(m, Message::ChannelMuteToggled(99));
    let (m, _) = update(
        m,
        Message::TransportReport(Box::new(TransportReport::View {
            id: id.get(),
            view: dummy_view(33.25, false)?,
        })),
    );

    let (m, _) = update(
        m,
        Message::OutputEvent(OutputEvent::Lost {
            reason: String::from("device disconnected"),
        }),
    );
    assert!(matches!(m.output, OutputState::Lost { .. }));
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r)
            if matches!(r.play, TransportPlayState::Suspended { resume_seconds } if (resume_seconds - 33.25).abs() < 1e-9)
    ));
    let (m, _) = update(
        m,
        Message::OutputEvent(OutputEvent::Absent {
            reason: String::from("retry failed"),
        }),
    );
    assert!(matches!(m.output, OutputState::Lost { ref reason } if reason == "retry failed"));

    let (m, fx) = update(m, Message::OutputRetryRequested);
    assert!(matches!(fx.as_slice(), [Effect::RetryAudioOutput]));

    let (m, fx) = update(
        m,
        Message::OutputEvent(OutputEvent::Restored {
            sample_rate: 44_100,
            channels: 2,
        }),
    );
    let LoadedState::Ready(ref r) = m.loaded else {
        return Err(String::from("expected Ready"));
    };
    assert_ne!(r.load_id, id);
    assert_eq!(
        r.pending_seek_secs.map(f64::to_bits),
        Some(33.25_f64.to_bits())
    );
    let new_id = r.load_id;

    let batch = find_transport_batch(&fx).ok_or_else(|| String::from("restore batch"))?;
    assert!(batch.iter().any(|c| matches!(
        c,
        ToTransport::Mute {
            channel: 2,
            muted: true
        }
    )));
    assert!(batch.iter().any(|c| matches!(c, ToTransport::Play)));

    let (m, _) = update(
        m,
        Message::TransportReport(Box::new(TransportReport::Loaded {
            id: new_id.get(),
            view: dummy_view(0.0, false)?,
        })),
    );
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r)
            if (r.view.seconds - 33.25).abs() < 1e-9
                && r.pending_seek_secs.map(f64::to_bits) == Some(33.25_f64.to_bits())
    ));

    let (m2, _) = update(
        m.clone(),
        Message::OutputEvent(OutputEvent::Lost {
            reason: String::from("lost again"),
        }),
    );
    assert!(matches!(
        m2.loaded,
        LoadedState::Ready(ref r)
            if matches!(r.play, TransportPlayState::Suspended { resume_seconds } if (resume_seconds - 33.25).abs() < 1e-9)
    ));

    let (m, _) = update(
        m,
        Message::TransportReport(Box::new(TransportReport::View {
            id: new_id.get(),
            view: dummy_view(33.5, false)?,
        })),
    );
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r)
            if r.pending_seek_secs.is_none() && (r.view.seconds - 33.5).abs() < 1e-9
    ));
    Ok(())
}

#[test]
fn output_lost_during_loading_and_restored_reissues_prepare_song() {
    let m = model_with_output();
    let (m, _) = update(
        m,
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![PathBuf::from("loading.mod")],
            empty_dir: false,
            error: None,
        },
    );
    let (m, _) = update(m, Message::PlayRequested);
    let (m, _) = update(
        m,
        Message::OutputEvent(OutputEvent::Lost {
            reason: String::from("dropped"),
        }),
    );
    assert!(matches!(
        m.loaded,
        LoadedState::Loading {
            then: LoadIntent::ResumeOnOutput,
            ..
        }
    ));

    let (m, fx) = update(
        m,
        Message::OutputEvent(OutputEvent::Restored {
            sample_rate: 44_100,
            channels: 2,
        }),
    );
    assert!(matches!(
        m.loaded,
        LoadedState::Loading {
            then: LoadIntent::Play,
            ..
        }
    ));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::PrepareSong {
            sample_rate: 44_100,
            ..
        }
    )));
}

#[test]
fn transport_report_refused_and_stale_ids_handled_cleanly() -> TestResult {
    let (m, id) = prepare_ready(model_with_output(), &["a.mod"], true)?;
    let stale_id = id.get() + 99;
    let err = ModuleError::UnknownFormat;

    let (m, _) = update(
        m,
        Message::TransportReport(Box::new(TransportReport::Refused {
            id: stale_id,
            error: err,
        })),
    );
    assert!(matches!(m.loaded, LoadedState::Ready(_)));

    let (m, _) = update(
        m,
        Message::TransportReport(Box::new(TransportReport::Refused {
            id: id.get(),
            error: err,
        })),
    );
    assert!(matches!(
        m.loaded,
        LoadedState::Failed { reason: LoadFailure::UnsupportedOrInvalid(e), .. } if e == err
    ));
    Ok(())
}

#[test]
fn seek_bounds_order_row_seek_and_nan_safety() -> TestResult {
    let (m, _) = prepare_ready(model_with_output(), &["seek.mod"], true)?;
    let (m, fx) = update(m, Message::SeekToSecondsRequested(f64::NAN));
    assert!(fx.is_empty());
    let (m, fx) = update(m, Message::SeekToSecondsRequested(9999.0));
    assert!(matches!(
        find_transport_batch(&fx),
        Some([ToTransport::SeekTime { seconds }]) if (*seconds - 120.0).abs() < 1e-9
    ));
    let (m, fx) = update(m, Message::SeekBySecondsRequested(-50.0));
    assert!(matches!(
        find_transport_batch(&fx),
        Some([ToTransport::SeekTime { seconds }]) if (*seconds - 70.0).abs() < 1e-9
    ));
    let (_m, fx) = update(m, Message::SeekToOrderRowRequested { order: 1, row: 16 });
    assert!(matches!(
        find_transport_batch(&fx),
        Some([ToTransport::Seek { order: 1, row: 16 }])
    ));

    let (offline, _) = prepare_ready(Model::new(), &["seek.mod"], false)?;
    let (_, fx) = update(
        offline,
        Message::SeekToOrderRowRequested { order: 1, row: 8 },
    );
    assert!(fx.is_empty());
    Ok(())
}

#[test]
fn stereo_bounds_match_engine_and_sound_settings_persist_and_compute_export_notice_live() {
    assert_eq!(
        StereoSeparation::LEAST.to_bits(),
        STEREO_SEPARATION_LEAST.to_bits()
    );
    assert_eq!(
        StereoSeparation::NEUTRAL.as_f64().to_bits(),
        STEREO_SEPARATION_NEUTRAL.to_bits()
    );
    assert_eq!(
        StereoSeparation::MOST.to_bits(),
        STEREO_SEPARATION_MOST.to_bits()
    );

    let m = model_with_output();
    assert!(!m.export_differs_from_live_stereo());

    let (m, fx) = update(m, Message::StereoSeparationSet(f64::NAN));
    assert!(fx.is_empty());
    let (m, fx) = update(m, Message::VolumeSet(f64::NAN));
    assert!(fx.is_empty());

    let (m, fx) = update(m, Message::StereoSeparationSet(60.0));
    assert_eq!(m.stereo_separation.as_f64().to_bits(), 60.0_f64.to_bits());
    assert!(m.export_differs_from_live_stereo());
    assert!(fx.iter().any(|e| matches!(e, Effect::PersistSession(_))));
    assert!(matches!(
        find_transport_batch(&fx),
        Some([ToTransport::StereoSeparation { percent }]) if (*percent - 60.0).abs() < 1e-9
    ));

    let (m, _) = update(m, Message::StereoSeparationSet(500.0));
    assert_eq!(
        m.stereo_separation.as_f64().to_bits(),
        STEREO_SEPARATION_MOST.to_bits()
    );
    let (m, _) = update(m, Message::StereoSeparationSet(-5.0));
    assert_eq!(
        m.stereo_separation.as_f64().to_bits(),
        STEREO_SEPARATION_LEAST.to_bits()
    );
    let (m, _) = update(m, Message::StereoSeparationSet(100.0));
    assert!(!m.export_differs_from_live_stereo());

    let (m, _) = update(m, Message::VolumeSet(2.5));
    assert_eq!(m.volume.as_f64().to_bits(), 1.0_f64.to_bits());
    let (m, _) = update(m, Message::VolumeSet(-1.0));
    assert_eq!(m.volume.as_f64().to_bits(), 0.0_f64.to_bits());
    let (m, _) = update(m, Message::RepeatModeCycled);
    assert_eq!(m.playlist.repeat, RepeatMode::All);
    let (m, _) = update(m, Message::RepeatModeCycled);
    assert_eq!(m.playlist.repeat, RepeatMode::One);
    let (m, _) = update(m, Message::RepeatModeCycled);
    assert_eq!(m.playlist.repeat, RepeatMode::Off);
}

#[test]
fn interpolation_cycles_in_engine_order_is_live_persisted_and_followed_by_exports() -> TestResult {
    let m = model_with_output();
    assert_eq!(m.interpolation, INTERPOLATION_DEFAULT);

    let at = INTERPOLATION_MODES
        .iter()
        .position(|&mode| mode == INTERPOLATION_DEFAULT)
        .ok_or_else(|| String::from("the default is one of the modes"))?;
    let mut m = m;
    for step in 1..=INTERPOLATION_MODES.len() {
        let want = INTERPOLATION_MODES
            .get((at + step) % INTERPOLATION_MODES.len())
            .copied()
            .ok_or_else(|| String::from("mode in range"))?;
        let (next, fx) = update(m, Message::InterpolationCycled);
        assert_eq!(next.interpolation, want);
        assert!(matches!(
            find_transport_batch(&fx),
            Some([ToTransport::Interpolation { mode }]) if *mode == want
        ));
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::PersistSession(session) if session.interpolation == want
        )));
        m = next;
    }
    assert_eq!(m.interpolation, INTERPOLATION_DEFAULT);

    let (offline, fx) = update(
        Model::new(),
        Message::InterpolationSet(InterpolationMode::None),
    );
    assert_eq!(offline.interpolation, InterpolationMode::None);
    assert!(find_transport_batch(&fx).is_none());
    assert!(fx.iter().any(|e| matches!(e, Effect::PersistSession(_))));
    let (_, fx) = update(
        offline,
        Message::OutputEvent(OutputEvent::Available {
            sample_rate: 48_000,
            channels: 2,
        }),
    );
    assert!(
        find_transport_batch(&fx).is_some_and(|cmds| cmds.iter().any(|c| matches!(
            c,
            ToTransport::Interpolation {
                mode: InterpolationMode::None
            }
        )))
    );

    let (m, _) = update(m, Message::InterpolationSet(InterpolationMode::Cubic));
    let (m, fx) = update(
        m,
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![PathBuf::from("smooth.s3m")],
            empty_dir: false,
            error: None,
        },
    );
    let load_id = find_prepare_load_id(&fx).ok_or_else(|| String::from("PrepareSong"))?;
    let (m, fx) = update(
        m,
        Message::SongPrepared {
            load_id,
            outcome: Ok(dummy_facts("Smooth")?),
        },
    );
    let batch = find_transport_batch(&fx).ok_or_else(|| String::from("load batch"))?;
    let set_at = batch
        .iter()
        .position(|c| {
            matches!(
                c,
                ToTransport::Interpolation {
                    mode: InterpolationMode::Cubic
                }
            )
        })
        .ok_or_else(|| format!("load batch sets the interpolation: {batch:?}"))?;
    let load_at = batch
        .iter()
        .position(|c| matches!(c, ToTransport::Load { .. }))
        .ok_or_else(|| String::from("load batch loads"))?;
    assert!(set_at < load_at, "{batch:?}");
    let (m, fx) = update(m, Message::ExportRequested);
    let [Effect::OpenExportSaveDialog { dialog_id, .. }] = fx.as_slice() else {
        return Err(format!("expected OpenExportSaveDialog, got {fx:?}"));
    };
    let dialog_id = *dialog_id;
    let (_, fx) = update(
        m,
        Message::ExportDestinationChosen {
            dialog_id,
            dest_path: PathBuf::from("smooth.wav"),
        },
    );
    assert!(matches!(
        fx.as_slice(),
        [Effect::Export {
            interpolation: InterpolationMode::Cubic,
            ..
        }]
    ));
    Ok(())
}

#[test]
fn mod_filter_cycles_in_engine_order_is_live_persisted_and_followed_by_exports() -> TestResult {
    let m = model_with_output();
    assert_eq!(m.mod_filter, MOD_FILTER_DEFAULT);

    let at = MOD_FILTERS
        .iter()
        .position(|&model| model == MOD_FILTER_DEFAULT)
        .ok_or_else(|| String::from("the default is one of the outputs"))?;
    let mut m = m;
    for step in 1..=MOD_FILTERS.len() {
        let want = MOD_FILTERS
            .get((at + step) % MOD_FILTERS.len())
            .copied()
            .ok_or_else(|| String::from("model in range"))?;
        let (next, fx) = update(m, Message::ModFilterCycled);
        assert_eq!(next.mod_filter, want);
        assert!(matches!(
            find_transport_batch(&fx),
            Some([ToTransport::ModFilter { model }]) if *model == want
        ));
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::PersistSession(session) if session.mod_filter == want
        )));
        m = next;
    }
    assert_eq!(m.mod_filter, MOD_FILTER_DEFAULT);

    let (offline, fx) = update(Model::new(), Message::ModFilterSet(ModFilter::A1200));
    assert_eq!(offline.mod_filter, ModFilter::A1200);
    assert!(find_transport_batch(&fx).is_none());
    assert!(fx.iter().any(|e| matches!(e, Effect::PersistSession(_))));
    let (_, fx) = update(
        offline,
        Message::OutputEvent(OutputEvent::Available {
            sample_rate: 48_000,
            channels: 2,
        }),
    );
    assert!(
        find_transport_batch(&fx).is_some_and(|cmds| cmds.iter().any(|c| matches!(
            c,
            ToTransport::ModFilter {
                model: ModFilter::A1200
            }
        )))
    );

    let (m, _) = update(m, Message::ModFilterSet(ModFilter::A500));
    let (m, fx) = update(
        m,
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![PathBuf::from("amiga.mod")],
            empty_dir: false,
            error: None,
        },
    );
    let load_id = find_prepare_load_id(&fx).ok_or_else(|| String::from("PrepareSong"))?;
    let (m, fx) = update(
        m,
        Message::SongPrepared {
            load_id,
            outcome: Ok(dummy_facts("Amiga")?),
        },
    );
    let batch = find_transport_batch(&fx).ok_or_else(|| String::from("load batch"))?;
    let set_at = batch
        .iter()
        .position(|c| {
            matches!(
                c,
                ToTransport::ModFilter {
                    model: ModFilter::A500
                }
            )
        })
        .ok_or_else(|| format!("load batch sets the Amiga output: {batch:?}"))?;
    let load_at = batch
        .iter()
        .position(|c| matches!(c, ToTransport::Load { .. }))
        .ok_or_else(|| String::from("load batch loads"))?;
    assert!(set_at < load_at, "{batch:?}");
    let (m, fx) = update(m, Message::ExportRequested);
    let [Effect::OpenExportSaveDialog { dialog_id, .. }] = fx.as_slice() else {
        return Err(format!("expected OpenExportSaveDialog, got {fx:?}"));
    };
    let dialog_id = *dialog_id;
    let (_, fx) = update(
        m,
        Message::ExportDestinationChosen {
            dialog_id,
            dest_path: PathBuf::from("amiga.wav"),
        },
    );
    assert!(matches!(
        fx.as_slice(),
        [Effect::Export {
            mod_filter: ModFilter::A500,
            ..
        }]
    ));
    Ok(())
}

#[test]
fn previous_and_next_order_step_from_the_playing_order_and_rest_at_the_ends() -> TestResult {
    let (m, _) = prepare_ready(model_with_output(), &["orders.mod"], true)?;
    let (m, fx) = update(m, Message::PreviousOrderRequested);
    assert!(fx.is_empty(), "nothing before the first order: {fx:?}");
    let (_m, fx) = update(m, Message::NextOrderRequested);
    assert!(matches!(
        find_transport_batch(&fx),
        Some([ToTransport::Seek { order: 1, row: 0 }])
    ));
    let (offline, _) = prepare_ready(Model::new(), &["orders.mod"], false)?;
    let (_, fx) = update(offline, Message::NextOrderRequested);
    assert!(fx.is_empty(), "no seek without an output");

    let mut ready = dummy_facts("Gaps")?.into_ready(
        EntryId::new(1),
        LoadId::new(1),
        PathBuf::from("gaps.s3m"),
        TransportPlayState::Cued,
        None,
    );
    ready.song_orders = [2_usize, 3, 5, 9]
        .iter()
        .map(|&order| SongOrder { order, pattern: 0 })
        .collect();
    for (playing, place, before, after) in [
        (2, 0, None, Some(3)),
        (5, 2, Some(3), Some(9)),
        (7, 2, Some(3), Some(9)),
        (9, 3, Some(5), None),
        (0, 0, None, Some(3)),
    ] {
        ready.view.order = playing;
        assert_eq!(ready.order_place(), place, "order {playing}");
        assert_eq!(ready.order_step(false), before, "before order {playing}");
        assert_eq!(ready.order_step(true), after, "after order {playing}");
    }

    let gaps = [2_usize, 3, 5, 9];
    for (orders, playing, forward, seeks) in [
        (&gaps[..], 3, false, Some(2)),
        (&gaps[..], 3, true, Some(5)),
        (&gaps[..], 7, false, Some(3)),
        (&gaps[..], 7, true, Some(9)),
        (&gaps[..], 9, true, None),
        (&gaps[..], 2, false, None),
        (&[0, 1][..], 1, true, None),
    ] {
        let (mut m, _) = prepare_ready(model_with_output(), &["gaps.s3m"], true)?;
        if let LoadedState::Ready(ref mut r) = m.loaded {
            r.song_orders = orders
                .iter()
                .map(|&order| SongOrder { order, pattern: 0 })
                .collect();
            r.view.order = playing;
        }
        let message = if forward {
            Message::NextOrderRequested
        } else {
            Message::PreviousOrderRequested
        };
        let (_, fx) = update(m, message);
        let sought = match find_transport_batch(&fx) {
            Some([ToTransport::Seek { order, row: 0 }]) => Some(*order),
            _ => None,
        };
        assert_eq!(
            sought, seeks,
            "{orders:?} at {playing}, forward {forward}: {fx:?}"
        );
        if seeks.is_none() {
            assert!(fx.is_empty(), "nothing at an end: {fx:?}");
        }
    }
    Ok(())
}

fn ready_on_song(subsong: usize, subsongs: usize, playing: bool) -> TestResult<(Model, LoadId)> {
    let (m, fx) = update(
        model_with_output(),
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![PathBuf::from("three songs.s3m")],
            empty_dir: false,
            error: None,
        },
    );
    let load_id = find_prepare_load_id(&fx).ok_or_else(|| String::from("PrepareSong"))?;
    let mut facts = dummy_facts("Three songs")?;
    facts.subsong = subsong;
    facts.subsongs = subsongs;
    let (m, _) = update(
        m,
        Message::SongPrepared {
            load_id,
            outcome: Ok(facts),
        },
    );
    if playing {
        let (m, _) = update(m, Message::PlayRequested);
        return Ok((m, load_id));
    }
    Ok((m, load_id))
}

fn prepared_song(fx: &[Effect]) -> Option<(LoadId, usize)> {
    fx.iter().find_map(|e| {
        if let Effect::PrepareSong {
            load_id, subsong, ..
        } = e
        {
            Some((*load_id, *subsong))
        } else {
            None
        }
    })
}

#[test]
fn later_songs_load_from_their_start_keep_playing_persist_and_name_their_exports() -> TestResult {
    let (m, _) = ready_on_song(0, 3, true)?;
    let (m, fx) = update(m, Message::NextSubsongRequested);
    assert!(
        matches!(fx.first(), Some(Effect::TransportBatch(cmds)) if matches!(cmds.as_slice(), [ToTransport::Unload]))
    );
    let (load_id, subsong) = prepared_song(&fx).ok_or_else(|| String::from("PrepareSong"))?;
    assert_eq!(subsong, 1);
    assert!(matches!(
        m.loaded,
        LoadedState::Loading {
            subsong: 1,
            then: LoadIntent::Play,
            ..
        }
    ));
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::PersistSession(s) if s.subsong == 1))
    );

    let mut facts = dummy_facts("Three songs")?;
    facts.subsong = 1;
    facts.subsongs = 3;
    let (m, fx) = update(
        m,
        Message::SongPrepared {
            load_id,
            outcome: Ok(facts),
        },
    );
    let batch = find_transport_batch(&fx).ok_or_else(|| String::from("load batch"))?;
    assert!(
        batch
            .iter()
            .any(|c| matches!(c, ToTransport::Load { song: 1, .. }))
    );
    assert!(matches!(batch.last(), Some(ToTransport::Play)));
    let LoadedState::Ready(ref ready) = m.loaded else {
        return Err(String::from("ready on song 2"));
    };
    assert_eq!(
        ready.suggested_file_name(ExportFormat::Wav),
        "three songs (song 2).wav"
    );
    assert!(matches!(
        NowPlayingSnapshot::from_model(&m).title.as_deref(),
        Some("Three songs (song 2)")
    ));

    let (m, fx) = update(m, Message::ExportRequested);
    let [
        Effect::OpenExportSaveDialog {
            dialog_id,
            suggested_name,
            format: ExportFormat::Wav,
        },
    ] = fx.as_slice()
    else {
        return Err(format!("expected OpenExportSaveDialog, got {fx:?}"));
    };
    assert_eq!(suggested_name, "three songs (song 2).wav");
    let dialog_id = *dialog_id;
    let (_, fx) = update(
        m.clone(),
        Message::ExportDestinationChosen {
            dialog_id,
            dest_path: PathBuf::from("three songs (song 2).wav"),
        },
    );
    assert!(matches!(fx.as_slice(), [Effect::Export { subsong: 1, .. }]));

    let (_, fx) = update(
        ready_on_song(0, 3, false)?.0,
        Message::PreviousSubsongRequested,
    );
    assert!(fx.is_empty());
    let (_, fx) = update(ready_on_song(2, 3, true)?.0, Message::NextSubsongRequested);
    assert!(fx.is_empty());
    let (_, fx) = update(ready_on_song(0, 1, true)?.0, Message::NextSubsongRequested);
    assert!(fx.is_empty());
    let (cued, fx) = update(
        ready_on_song(2, 3, false)?.0,
        Message::PreviousSubsongRequested,
    );
    assert_eq!(prepared_song(&fx).map(|(_, song)| song), Some(1));
    assert!(matches!(
        cued.loaded,
        LoadedState::Loading {
            subsong: 1,
            then: LoadIntent::Cue,
            ..
        }
    ));

    let (m, _) = update(m, Message::NextRequested);
    assert!(matches!(m.loaded, LoadedState::Loading { subsong: 0, .. }));
    Ok(())
}

#[test]
fn a_restored_session_prepares_the_current_entry_on_its_song_and_a_stand_in_on_its_first()
-> TestResult {
    let stored = StoredSession {
        version: SESSION_SCHEMA_VERSION,
        entries: vec![PathBuf::from("a.s3m"), PathBuf::from("b.s3m")],
        current_index: Some(1),
        repeat: RepeatMode::Off,
        volume: Volume::FULL,
        stereo_separation: StereoSeparation::NEUTRAL,
        interpolation: INTERPOLATION_DEFAULT,
        mod_filter: MOD_FILTER_DEFAULT,
        play_as: PLAY_AS_DEFAULT,
        subsong: 2,
        export_format: ExportFormat::Wav,
    };
    let (m, fx) = update(
        model_with_output(),
        Message::SessionRestored(RestoredSession::Loaded(stored.clone())),
    );
    assert_eq!(prepared_song(&fx).map(|(_, song)| song), Some(2));
    assert!(matches!(m.loaded, LoadedState::Loading { subsong: 2, .. }));
    let (_, fx) = update(
        model_with_output(),
        Message::SessionRestored(RestoredSession::Loaded(StoredSession {
            current_index: None,
            ..stored
        })),
    );
    assert_eq!(prepared_song(&fx).map(|(_, song)| song), Some(0));
    Ok(())
}

#[test]
fn the_song_text_shows_only_for_a_song_on_its_way_or_on_screen() -> TestResult {
    let (m, fx) = update(model_with_output(), Message::SongTextToggled);
    assert!(!m.song_text_shown, "no song, no text");
    assert!(fx.is_empty());
    let (m, _) = prepare_ready(m, &["a.mod", "b.mod"], true)?;
    let (m, _) = update(m, Message::SongTextToggled);
    assert!(m.song_text_shown);
    let (m, _) = update(m, Message::NextRequested);
    assert!(matches!(m.loaded, LoadedState::Loading { .. }) && m.song_text_shown);
    let (cleared, _) = update(m.clone(), Message::PlaylistCleared);
    assert!(!cleared.song_text_shown);
    let (m, _) = update(m, Message::SongTextToggled);
    assert!(!m.song_text_shown);
    let (m, _) = update(m, Message::SongTextClosed);
    assert!(!m.song_text_shown);
    Ok(())
}

#[test]
fn export_lifecycle_enforces_dialog_and_job_generation_guards() -> TestResult {
    let (m, _) = prepare_ready(model_with_output(), &["cool_song.xm"], false)?;
    let (m, fx) = update(m, Message::ExportRequested);
    let [
        Effect::OpenExportSaveDialog {
            dialog_id: d1,
            suggested_name,
            format: ExportFormat::Wav,
        },
    ] = fx.as_slice()
    else {
        return Err(format!("expected OpenExportSaveDialog, got {fx:?}"));
    };
    let (d1, name) = (*d1, suggested_name.clone());
    assert_eq!(name, "cool_song.wav");

    let stale_dialog = DialogId::new(d1.get() + 7);
    let (m, fx) = update(
        m,
        Message::ExportDialogCanceled {
            dialog_id: stale_dialog,
        },
    );
    assert!(fx.is_empty());
    assert!(matches!(m.export, ExportState::Choosing { dialog_id, .. } if dialog_id == d1));
    let (m, fx) = update(
        m,
        Message::ExportDestinationChosen {
            dialog_id: stale_dialog,
            dest_path: PathBuf::from("wrong.wav"),
        },
    );
    assert!(fx.is_empty());

    let (m, fx) = update(
        m,
        Message::ExportDestinationChosen {
            dialog_id: d1,
            dest_path: PathBuf::from("cool_song.wav"),
        },
    );
    let [Effect::Export { job_id: j1, .. }] = fx.as_slice() else {
        return Err(format!("expected Export, got {fx:?}"));
    };
    let j1 = *j1;

    let stale_job = ExportJobId::new(j1.get() + 5);
    let (m, _) = update(
        m,
        Message::ExportProgress {
            job_id: stale_job,
            fraction: 0.9,
        },
    );
    assert!(matches!(
        m.export,
        ExportState::Exporting { progress, .. } if progress.to_bits() == 0.0_f64.to_bits()
    ));
    let (m, _) = update(
        m,
        Message::ExportProgress {
            job_id: j1,
            fraction: 0.4,
        },
    );
    let (m, _) = update(
        m,
        Message::ExportProgress {
            job_id: j1,
            fraction: 0.2,
        },
    );
    assert!(matches!(
        m.export,
        ExportState::Exporting { progress, .. } if (progress - 0.4).abs() < 1e-9
    ));
    let (m, _) = update(
        m,
        Message::ExportFinished {
            job_id: stale_job,
            outcome: Ok(PathBuf::from("stale.wav")),
        },
    );
    assert!(matches!(m.export, ExportState::Exporting { .. }));

    let (canceled, fx) = update(m.clone(), Message::ExportCanceled);
    assert!(matches!(canceled.export, ExportState::Idle));
    assert!(matches!(fx.as_slice(), [Effect::CancelExport(id)] if *id == j1));

    let (done, _) = update(
        m,
        Message::ExportFinished {
            job_id: j1,
            outcome: Ok(PathBuf::from("cool_song.wav")),
        },
    );
    assert!(matches!(done.export, ExportState::Succeeded { .. }));
    let (dismissed, _) = update(done, Message::ExportDismissed);
    assert!(matches!(dismissed.export, ExportState::Idle));
    Ok(())
}

#[test]
fn media_keys_and_desktop_bus_emit_now_playing_snapshots() -> TestResult {
    let (m, _) = prepare_ready(model_with_output(), &["tune.mod"], false)?;
    let (m, fx) = update(m, Message::DesktopBusChanged(DesktopBusState::Connected));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::UpdateMediaControls(snap)
            if snap.title.as_deref() == Some("Song A") && !snap.playing && snap.can_play
    )));

    let (m, fx) = update(m, Message::MediaKeyReceived(MediaKeyIntent::Play));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::UpdateMediaControls(snap) if snap.playing && snap.can_pause
    )));
    let (m, _) = update(
        m,
        Message::MediaKeyReceived(MediaKeyIntent::SeekToSeconds(25.0)),
    );
    let (m, _) = update(
        m,
        Message::MediaKeyReceived(MediaKeyIntent::SeekBySeconds(5.0)),
    );
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if (r.view.seconds - 30.0).abs() < 1e-9
    ));
    let (m, _) = update(m, Message::MediaKeyReceived(MediaKeyIntent::Pause));
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Paused)
    ));
    let (m, _) = update(m, Message::MediaKeyReceived(MediaKeyIntent::Stop));
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Cued)
    ));
    let (m, _) = update(m, Message::MediaKeyReceived(MediaKeyIntent::PlayPause));
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Playing)
    ));
    let (m, _) = update(m, Message::MediaKeyReceived(MediaKeyIntent::Next));
    assert!(matches!(m.loaded, LoadedState::Loading { .. }));
    let (m, _) = update(m, Message::MediaKeyReceived(MediaKeyIntent::Previous));
    assert!(matches!(m.loaded, LoadedState::Loading { .. }));

    let (_, fx) = update(
        m,
        Message::DesktopBusChanged(DesktopBusState::Unavailable {
            reason: String::from("no session bus"),
        }),
    );
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::UpdateMediaControls(_)))
    );
    Ok(())
}

#[test]
fn session_persistence_round_trip_v1_defaults_and_rejects_corrupt_inputs() -> TestResult {
    let (seeded, _) = update(Model::new(), Message::VolumeSet(0.75));
    let (seeded, _) = update(seeded, Message::StereoSeparationSet(140.0));
    let session = StoredSession {
        version: SESSION_SCHEMA_VERSION,
        entries: vec![
            PathBuf::from("/music/one.mod"),
            PathBuf::from("/music/two.xm"),
        ],
        current_index: Some(1),
        repeat: RepeatMode::All,
        volume: seeded.volume,
        stereo_separation: seeded.stereo_separation,
        interpolation: InterpolationMode::None,
        mod_filter: ModFilter::A500,
        play_as: PlayAs::Openmpt,
        subsong: 2,
        export_format: ExportFormat::Wav,
    };
    let encoded = encode_session(&session).map_err(|e| format!("encode_session: {e}"))?;
    assert!(encoded.contains(r#""interpolation": "none""#), "{encoded}");
    assert!(encoded.contains(r#""mod_filter": "a500""#), "{encoded}");
    assert!(encoded.contains(r#""play_as": "openmpt""#), "{encoded}");
    assert!(encoded.contains(r#""subsong": 2"#), "{encoded}");
    let decoded = parse_session(&encoded).map_err(|e| format!("parse_session: {e}"))?;
    assert_eq!(decoded, session);
    for mode in INTERPOLATION_MODES {
        let each = StoredSession {
            interpolation: mode,
            ..session.clone()
        };
        let encoded = encode_session(&each).map_err(|e| format!("encode {mode:?}: {e}"))?;
        let decoded = parse_session(&encoded).map_err(|e| format!("parse {mode:?}: {e}"))?;
        assert_eq!(decoded.interpolation, mode);
    }
    for model in MOD_FILTERS {
        let each = StoredSession {
            mod_filter: model,
            ..session.clone()
        };
        let encoded = encode_session(&each).map_err(|e| format!("encode {model:?}: {e}"))?;
        let decoded = parse_session(&encoded).map_err(|e| format!("parse {model:?}: {e}"))?;
        assert_eq!(decoded.mod_filter, model);
    }
    for play_as in PLAY_AS {
        let each = StoredSession {
            play_as,
            ..session.clone()
        };
        let encoded = encode_session(&each).map_err(|e| format!("encode {play_as:?}: {e}"))?;
        let decoded = parse_session(&encoded).map_err(|e| format!("parse {play_as:?}: {e}"))?;
        assert_eq!(decoded.play_as, play_as);
    }

    let v1_no_stereo = r#"{
        "version": 1,
        "entries": ["a.mod"],
        "current_index": 0,
        "repeat": "off",
        "volume": 0.9
    }"#;
    let parsed = parse_session(v1_no_stereo).map_err(|e| format!("v1 parse: {e}"))?;
    assert_eq!(parsed.stereo_separation, StereoSeparation::NEUTRAL);
    assert_eq!(parsed.interpolation, INTERPOLATION_DEFAULT);
    assert_eq!(parsed.mod_filter, MOD_FILTER_DEFAULT);
    assert_eq!(parsed.play_as, PLAY_AS_DEFAULT);
    assert_eq!(parsed.subsong, 0);

    assert!(matches!(
        parse_session("{not json"),
        Err(SessionParseError::InvalidJson(_))
    ));
    assert!(matches!(
        parse_session(
            r#"{"version":2,"entries":[],"current_index":null,"repeat":"off","volume":1.0}"#
        ),
        Err(SessionParseError::UnsupportedVersion(2))
    ));
    assert_eq!(
        parse_session(r#"{"version":2,"tracks_v2":[]}"#),
        Err(SessionParseError::UnsupportedVersion(2))
    );
    let oversized_entries = vec!["\"a.mod\""; 5_001].join(",");
    let oversized_json = format!(
        r#"{{"version":1,"entries":[{oversized_entries}],"current_index":null,"repeat":"off","volume":1.0}}"#
    );
    assert!(matches!(
        parse_session(&oversized_json),
        Err(SessionParseError::TooManyEntries { count: 5_001, .. })
    ));
    assert!(matches!(
        parse_session(
            r#"{"version":1,"entries":[],"current_index":null,"repeat":"off","volume":1.5}"#
        ),
        Err(SessionParseError::InvalidVolume(_))
    ));
    assert!(matches!(
        parse_session(
            r#"{"version":1,"entries":[],"current_index":null,"repeat":"off","volume":1.0,"stereo_separation":250.0}"#
        ),
        Err(SessionParseError::InvalidStereoSeparation(_))
    ));
    assert_eq!(
        parse_session(
            r#"{"version":1,"entries":[],"current_index":null,"repeat":"off","volume":1.0,"interpolation":"Cubic"}"#
        ),
        Err(SessionParseError::InvalidInterpolation(String::from(
            "Cubic"
        )))
    );
    assert_eq!(
        parse_session(
            r#"{"version":1,"entries":[],"current_index":null,"repeat":"off","volume":1.0,"mod_filter":"A500"}"#
        ),
        Err(SessionParseError::InvalidModFilter(String::from("A500")))
    );
    assert_eq!(
        parse_session(
            r#"{"version":1,"entries":[],"current_index":null,"repeat":"off","volume":1.0,"play_as":"OpenMPT"}"#
        ),
        Err(SessionParseError::InvalidPlayAs(String::from("OpenMPT")))
    );
    assert_eq!(
        parse_session(
            r#"{"version":1,"entries":["a.mod"],"current_index":3,"repeat":"off","volume":1.0}"#
        ),
        Err(SessionParseError::InvalidCurrentIndex { index: 3, len: 1 })
    );

    let build_ready = |path: PathBuf, subsong: usize| -> TestResult<ReadySong> {
        let view = dummy_view(0.0, false)?;
        Ok(ReadySong {
            load_id: LoadId::new(1),
            entry: EntryId::new(1),
            path,
            bytes: Arc::from([]),
            title: String::from("t"),
            format_name: String::from("XM"),
            channels: four_channels()?,
            song_orders: Vec::new(),
            subsong,
            subsongs: 2,
            duration_secs: 10.0,
            warnings: Vec::new(),
            muted: Vec::new(),
            play: TransportPlayState::Paused,
            initial_view: view,
            view,
            pending_seek_secs: None,
            pattern_words: Arc::new(SongPatternWords::default()),
            song_text: Arc::new(SongText::default()),
        })
    };
    let ready = build_ready(PathBuf::from(format!("{}.xm", "\u{6f22}".repeat(100))), 1)?;
    let suggested = ready.suggested_file_name(ExportFormat::Wav);
    assert!(
        suggested.len() <= 255,
        "exceeded NAME_MAX: {}",
        suggested.len()
    );
    assert!(suggested.ends_with(" (song 2).wav"));

    let reserved = build_ready(PathBuf::from("CON.xm"), 0)?;
    assert_eq!(
        reserved.suggested_file_name(ExportFormat::Wav),
        "module.wav"
    );
    let dotted = build_ready(PathBuf::from("track...xm"), 0)?;
    assert_eq!(dotted.suggested_file_name(ExportFormat::Wav), "track.wav");
    Ok(())
}

#[test]
fn real_engine_song_preparation_and_notation_words_integrate_with_update() -> TestResult {
    let raw = synth_valid_mod("App Integration");
    let song = Song::open(&raw).map_err(|e| format!("Song::open: {e}"))?;
    let pass = song.measure_pass(48_000.0);
    let engine = song.engine(48_000.0, PlaybackMode::Pass, Some(&pass));
    let mut initial_view = EngineView::empty(song.module().channels());
    engine.view_into(&mut initial_view);

    let module = song.module();
    let words = song.words();
    let ch_count = usize::from(module.channels().get());
    let mut patterns = Vec::with_capacity(module.patterns().len());
    for pat in module.patterns() {
        let rows_len = usize::from(pat.rows().get());
        let data = pat.cells();
        let mut rows = Vec::with_capacity(rows_len);
        for row_idx in 0..rows_len {
            let mut row_cells = Vec::with_capacity(ch_count);
            for ch in 0..ch_count {
                let base = (row_idx * ch_count + ch) * CELL_BYTES;
                let note_byte = data
                    .get(base + CellField::Note.offset())
                    .copied()
                    .unwrap_or(0);
                let inst_byte = data
                    .get(base + CellField::Instrument.offset())
                    .copied()
                    .unwrap_or(0);
                let note = words
                    .notes()
                    .get(usize::from(note_byte))
                    .map_or("---", Box::as_ref);
                let inst = words
                    .instruments()
                    .get(usize::from(inst_byte))
                    .map_or("..", Box::as_ref);
                row_cells.push(format!("{note} {inst}"));
            }
            rows.push(row_cells);
        }
        patterns.push(rows);
    }

    let facts = Box::new(PreparedSongFacts {
        bytes: Arc::from(raw),
        title: String::from("App Integration"),
        format_name: String::from("ProTracker"),
        channels: module.channels(),
        song_orders: (0..module.orders().len())
            .map(|order| SongOrder {
                order,
                pattern: module.order_pattern(order).unwrap_or(0),
            })
            .collect(),
        subsong: 0,
        subsongs: song.song_count(),
        duration_secs: pass.seconds(),
        warnings: song.warnings().to_vec(),
        initial_view,
        pattern_words: Arc::new(SongPatternWords {
            patterns,
            empty_cell: String::from("... .. .. ..."),
        }),
        song_text: Arc::new(SongText::default()),
    });

    let m = model_with_output();
    let (m, fx) = update(
        m,
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![PathBuf::from("app_integration.mod")],
            empty_dir: false,
            error: None,
        },
    );
    let load_id = find_prepare_load_id(&fx).ok_or_else(|| String::from("PrepareSong"))?;
    let (m, _) = update(
        m,
        Message::SongPrepared {
            load_id,
            outcome: Ok(facts),
        },
    );
    let LoadedState::Ready(ref r) = m.loaded else {
        return Err(String::from("expected Ready"));
    };
    assert_eq!(r.title, "App Integration");
    assert_eq!(r.pattern_words.patterns.len(), 1);
    assert_eq!(r.pattern_words.patterns.first().map(Vec::len), Some(64));
    Ok(())
}

#[test]
fn repeat_one_ended_replays_from_start_when_available_and_stays_ended_when_offline() -> TestResult {
    let (m, id) = prepare_ready(model_with_output(), &["a.mod", "b.mod"], true)?;
    let (m, _) = update(m, Message::RepeatModeSet(RepeatMode::One));
    let id_a = m
        .playlist
        .entries
        .first()
        .ok_or_else(|| String::from("entry 0"))?
        .id;
    let (m, fx) = update(
        m,
        Message::TransportReport(Box::new(TransportReport::Ended {
            id: id.get(),
            view: dummy_view(120.0, true)?,
        })),
    );
    assert_eq!(m.playlist.current, Some(id_a));
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if r.entry == id_a && matches!(r.play, TransportPlayState::Playing)
    ));
    assert!(matches!(
        find_transport_batch(&fx),
        Some([ToTransport::SeekTime { seconds }, ToTransport::Play])
            if seconds.to_bits() == 0.0_f64.to_bits()
    ));

    let (m, _) = update(
        m,
        Message::OutputEvent(OutputEvent::Lost {
            reason: String::from("unplugged"),
        }),
    );
    let (m, fx) = update(
        m,
        Message::TransportReport(Box::new(TransportReport::Ended {
            id: id.get(),
            view: dummy_view(120.0, true)?,
        })),
    );
    assert_eq!(m.playlist.current, Some(id_a));
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if r.entry == id_a && matches!(r.play, TransportPlayState::Ended)
    ));
    assert!(find_transport_batch(&fx).is_none());
    Ok(())
}

#[test]
fn edge_transitions_absent_restored_empty_play_offline_stop_and_export_errors() -> TestResult {
    let mut m = model_with_output();
    m.playlist.append_paths(vec![PathBuf::from("queued.mod")]);
    let (m, fx) = update(m, Message::PlayRequested);
    assert!(matches!(
        m.loaded,
        LoadedState::Loading {
            then: LoadIntent::Play,
            ..
        }
    ));
    assert!(find_prepare_load_id(&fx).is_some());

    let (m, _) = prepare_ready(model_with_output(), &["a.mod"], true)?;
    let (m, _) = update(
        m,
        Message::OutputEvent(OutputEvent::Absent {
            reason: String::from("no device"),
        }),
    );
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Paused)
    ));
    let (m, _) = update(
        m,
        Message::OutputEvent(OutputEvent::Restored {
            sample_rate: 48_000,
            channels: 2,
        }),
    );
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Paused)
    ));

    let (m, fx) = update(
        model_with_output(),
        Message::PathsScanned {
            scan_epoch: 0,
            paths: vec![PathBuf::from("a.mod")],
            empty_dir: false,
            error: None,
        },
    );
    let load_id = find_prepare_load_id(&fx).ok_or_else(|| String::from("load_id"))?;
    let (m, _) = update(m, Message::PlayRequested);
    let (m, _) = update(
        m,
        Message::OutputEvent(OutputEvent::Lost {
            reason: String::from("dropped"),
        }),
    );
    let (m, fx) = update(
        m,
        Message::SongPrepared {
            load_id,
            outcome: Ok(dummy_facts("Suspended Ready")?),
        },
    );
    assert!(fx.is_empty());
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r) if matches!(r.play, TransportPlayState::Suspended { .. })
    ));

    let (m, fx) = update(m, Message::SeekToSecondsRequested(35.0));
    assert!(fx.is_empty());
    let (m, fx) = update(m, Message::StopRequested);
    assert!(fx.is_empty());
    assert!(matches!(
        m.loaded,
        LoadedState::Ready(ref r)
            if matches!(r.play, TransportPlayState::Cued) && r.view.seconds.to_bits() == 0.0_f64.to_bits()
    ));

    let (m, _) = prepare_ready(model_with_output(), &["exp.mod"], false)?;
    let (m, fx) = update(m, Message::ExportRequested);
    let [Effect::OpenExportSaveDialog { dialog_id, .. }] = fx.as_slice() else {
        return Err(format!("expected OpenExportSaveDialog, got {fx:?}"));
    };
    let (m, _) = update(
        m,
        Message::ExportDialogCanceled {
            dialog_id: *dialog_id,
        },
    );
    assert!(matches!(m.export, ExportState::Idle));

    let (m, fx) = update(m, Message::ExportRequested);
    let [Effect::OpenExportSaveDialog { dialog_id, .. }] = fx.as_slice() else {
        return Err(format!("expected OpenExportSaveDialog, got {fx:?}"));
    };
    let (m, fx) = update(
        m,
        Message::ExportDestinationChosen {
            dialog_id: *dialog_id,
            dest_path: PathBuf::from("fail.wav"),
        },
    );
    let job_id = fx
        .iter()
        .find_map(|e| {
            if let Effect::Export { job_id, .. } = e {
                Some(*job_id)
            } else {
                None
            }
        })
        .ok_or_else(|| String::from("Export job_id"))?;
    let (m, _) = update(
        m,
        Message::ExportFinished {
            job_id,
            outcome: Err(String::from("disk full")),
        },
    );
    assert!(matches!(m.export, ExportState::Failed { .. }));
    let cur = m.playlist.current.ok_or_else(|| String::from("current"))?;
    let (m, _) = update(m, Message::TrackRemoved(cur));
    assert!(matches!(m.export, ExportState::Idle));
    assert!(matches!(m.loaded, LoadedState::Empty));
    Ok(())
}

#[test]
fn an_export_whose_song_moves_on_while_its_dialog_is_open_still_writes_that_song() -> TestResult {
    for next_key in [false, true] {
        let (m, load) = prepare_ready(model_with_output(), &["a.mod", "b.mod"], true)?;
        let (m, fx) = update(m, Message::ExportRequested);
        let [Effect::OpenExportSaveDialog { dialog_id, .. }] = fx.as_slice() else {
            return Err(format!("expected OpenExportSaveDialog, got {fx:?}"));
        };
        let dialog_id = *dialog_id;
        let moved_on = if next_key {
            Message::NextRequested
        } else {
            Message::TransportReport(Box::new(TransportReport::Ended {
                id: load.get(),
                view: dummy_view(120.0, true)?,
            }))
        };
        let (m, _) = update(m, moved_on);
        assert!(
            matches!(m.loaded, LoadedState::Loading { .. }),
            "premise: b.mod loads ({next_key})"
        );
        let (m, fx) = update(
            m,
            Message::ExportDestinationChosen {
                dialog_id,
                dest_path: PathBuf::from("a.wav"),
            },
        );
        assert!(
            matches!(fx.as_slice(), [Effect::Export { source_path, subsong: 0, .. }] if source_path == &PathBuf::from("a.mod")),
            "the export writes a.mod ({next_key}): {fx:?}"
        );
        assert!(matches!(m.export, ExportState::Exporting { .. }));
    }
    Ok(())
}

#[test]
fn the_export_writes_the_format_chosen_kept_in_the_session_and_an_open_dialog_keeps_its_own()
-> TestResult {
    let (m, _) = ready_on_song(1, 3, true)?;
    let (m, fx) = update(m, Message::ExportFormatChosen(ExportFormat::Flac));
    assert_eq!(m.export_format, ExportFormat::Flac);
    let [Effect::PersistSession(session)] = fx.as_slice() else {
        return Err(format!("choosing a format persists it, got {fx:?}"));
    };
    assert_eq!(session.export_format, ExportFormat::Flac);
    let (m, fx) = update(m, Message::ExportFormatChosen(ExportFormat::Flac));
    assert!(
        fx.is_empty(),
        "the format already chosen changes nothing: {fx:?}"
    );

    let (m, fx) = update(m, Message::ExportRequested);
    let [
        Effect::OpenExportSaveDialog {
            dialog_id,
            suggested_name,
            format: ExportFormat::Flac,
        },
    ] = fx.as_slice()
    else {
        return Err(format!("expected a FLAC save dialog, got {fx:?}"));
    };
    assert_eq!(suggested_name, "three songs (song 2).flac");
    let dialog_id = *dialog_id;
    let (m, _) = update(m, Message::ExportFormatChosen(ExportFormat::Mp3));
    let (m, fx) = update(
        m,
        Message::ExportDestinationChosen {
            dialog_id,
            dest_path: PathBuf::from("three songs (song 2).flac"),
        },
    );
    assert!(matches!(
        fx.as_slice(),
        [Effect::Export {
            format: ExportFormat::Flac,
            subsong: 1,
            ..
        }]
    ));
    assert!(matches!(
        m.export,
        ExportState::Exporting {
            format: ExportFormat::Flac,
            ..
        }
    ));
    assert_eq!(m.export_format, ExportFormat::Mp3);

    let encoded = encode_session(&StoredSession::from_model(&m)).map_err(|err| err.to_string())?;
    assert!(encoded.contains("\"export_format\": \"mp3\""), "{encoded}");
    assert_eq!(
        parse_session(&encoded)
            .map_err(|err| err.to_string())?
            .export_format,
        ExportFormat::Mp3
    );
    let older = encoded.replace(",\n  \"export_format\": \"mp3\"", "");
    assert!(!older.contains("export_format"), "premise: {older}");
    assert_eq!(
        parse_session(&older)
            .map_err(|err| err.to_string())?
            .export_format,
        ExportFormat::Wav
    );
    assert!(matches!(
        parse_session(&encoded.replace("\"mp3\"", "\"aiff\"")),
        Err(SessionParseError::InvalidExportFormat(key)) if key == "aiff"
    ));

    let (restored, _) = update(
        model_with_output(),
        Message::SessionRestored(RestoredSession::Loaded(
            parse_session(&encoded).map_err(|err| err.to_string())?,
        )),
    );
    assert_eq!(restored.export_format, ExportFormat::Mp3);
    Ok(())
}

#[test]
fn play_as_cycles_reopens_at_current_position_and_exports_under_chosen_mode() -> TestResult {
    let (m, _) = ready_on_song(1, 3, true)?;
    let (m, fx) = update(m, Message::PlayAsSet(PLAY_AS_DEFAULT));
    assert!(fx.is_empty(), "unchanged PlayAs is a no-op: {fx:?}");

    let (m, _) = update(m, Message::SeekToSecondsRequested(33.25));
    let (m, fx) = update(m, Message::PlayAsCycled);
    assert_eq!(m.play_as, PlayAs::Openmpt);
    assert!(matches!(
        m.loaded,
        LoadedState::Loading {
            subsong: 1,
            then: LoadIntent::Play,
            resume_at_secs,
            ..
        } if (resume_at_secs - 33.25).abs() < 1e-9
    ));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::PrepareSong {
            subsong: 1,
            play_as: PlayAs::Openmpt,
            ..
        }
    )));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::PersistSession(s) if s.play_as == PlayAs::Openmpt
    )));

    let load_id = find_prepare_load_id(&fx).ok_or_else(|| String::from("PrepareSong load_id"))?;
    let mut facts = dummy_facts("Play as")?;
    facts.subsong = 1;
    facts.subsongs = 3;
    facts.duration_secs = 10.0;
    let (m, fx) = update(
        m,
        Message::SongPrepared {
            load_id,
            outcome: Ok(facts),
        },
    );
    let cmds = find_transport_batch(&fx).ok_or_else(|| String::from("transport batch"))?;
    assert!(cmds.iter().any(|c| matches!(
        c,
        ToTransport::Load {
            song: 1,
            play_as: PlayAs::Openmpt,
            ..
        }
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        ToTransport::SeekTime { seconds } if (*seconds - 10.0).abs() < 1e-9
    )));
    assert!(cmds.iter().any(|c| matches!(c, ToTransport::Play)));

    let (m, fx) = update(m, Message::ExportRequested);
    let [Effect::OpenExportSaveDialog { dialog_id, .. }] = fx.as_slice() else {
        return Err(format!("expected OpenExportSaveDialog, got {fx:?}"));
    };
    let dialog_id = *dialog_id;
    let (m, fx) = update(
        m,
        Message::ExportDestinationChosen {
            dialog_id,
            dest_path: PathBuf::from("play_as.wav"),
        },
    );
    assert!(matches!(
        fx.as_slice(),
        [Effect::Export {
            play_as: PlayAs::Openmpt,
            ..
        }]
    ));

    let (m, _) = update(m, Message::PauseRequested);
    let (m, fx) = update(m, Message::PlayAsCycled);
    assert_eq!(m.play_as, PlayAs::Tracker);
    assert!(matches!(
        m.loaded,
        LoadedState::Loading {
            subsong: 1,
            then: LoadIntent::Cue,
            ..
        }
    ));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::PrepareSong {
            play_as: PlayAs::Tracker,
            ..
        }
    )));
    Ok(())
}
