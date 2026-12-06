use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_channel::Sender;
use gio::prelude::{ApplicationExt, ApplicationExtManual, FileExt};
use glib::ExitCode;
use gtk4::prelude::{GtkApplicationExt, GtkWindowExt, WidgetExtManual};
use lighttracker_app::{
    Effect, ExportJobId, FileDialogError, FileDialogPort, LoadFailure, MediaControlsPort, Message,
    Model, RestoredSession, StateStorePort, update,
};
use lighttracker_engine::{InterpolationMode, ModFilter, PlayAs};
use lighttracker_transport::{
    AudioOutputPort, CpalAudioOutput, NativeTransport, OutputEvent, ToTransport, TransportConfig,
};

use crate::actions::install_window_actions;
use crate::desktop_files::APP_ID;
use crate::file_dialog_os::GtkFileDialogPort;
use crate::io_worker::{IoDelayHooks, IoJob, IoWorker};
use crate::mpris_os::{DEFAULT_MPRIS_BUS_NAME, GlibMprisPort};
use crate::screens;
use crate::state_store_os::OsStateStore;
use crate::window::{WindowBindCounters, WindowView};

/// Invoked once the window is presented and the update loop is live.
pub type OnWindowReadyFn = Box<dyn FnOnce(WindowProbeHandle)>;

pub struct WindowProbeHandle {
    pub app: gtk4::Application,
    pub window: gtk4::ApplicationWindow,
    pub stack: gtk4::Stack,
    pub stereo_scale: gtk4::Scale,
    pub interpolation_choices: Vec<(InterpolationMode, gtk4::ToggleButton)>,
    pub mod_filter_choices: Vec<(ModFilter, gtk4::ToggleButton)>,
    pub play_as_choices: Vec<(PlayAs, gtk4::ToggleButton)>,
    pub subsong_switcher: gtk4::Box,
    pub subsong_label: gtk4::Label,
    pub song_text_window: gtk4::Window,
    pub song_text_view: gtk4::TextView,
    pub song_text_origin: gtk4::Label,
    pub playlist_store: gio::ListStore,
    pub pattern_store: gio::ListStore,
    pub pattern_list_view: gtk4::ListView,
    pub pattern_scroller: gtk4::ScrolledWindow,
    pub channel_bar: gtk4::Box,
    pub order_scroller: gtk4::ScrolledWindow,
    pub order_row: gtk4::Box,
    pub export_button: gtk4::Button,
    pub export_formats: gtk4::DropDown,
    pub playlist_bind_calls: Arc<AtomicUsize>,
    pub playlist_live_bound: Arc<AtomicUsize>,
    pub pattern_bind_calls: Arc<AtomicUsize>,
    pub pattern_live_bound: Arc<AtomicUsize>,
    pub tick_count: Arc<AtomicUsize>,
    pub update_count: Arc<AtomicUsize>,
    event_tx: Sender<LoopEvent>,
}

impl fmt::Debug for WindowProbeHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowProbeHandle")
            .field("ticks", &self.tick_count.load(Ordering::Relaxed))
            .field("updates", &self.update_count.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl WindowProbeHandle {
    pub fn request_tick_poll(&self) {
        let _ = self.event_tx.try_send(LoopEvent::FrameTick);
    }
}

pub struct DesktopPorts {
    pub audio_output: Box<dyn AudioOutputPort + Send>,
    pub state_store: Arc<dyn StateStorePort + Send + Sync>,
    pub file_dialog: Option<Box<dyn FileDialogPort>>,
    pub mpris_bus_name: String,
    pub transport_build_delay: Option<Box<dyn FnMut(u64) + Send>>,
    pub io_hooks: IoDelayHooks,
    pub application_id: String,
    pub application_flags: gio::ApplicationFlags,
    pub cli_args: Vec<String>,
    pub on_window_ready: Option<OnWindowReadyFn>,
}

impl fmt::Debug for DesktopPorts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DesktopPorts")
            .field("application_id", &self.application_id)
            .field("mpris_bus_name", &self.mpris_bus_name)
            .finish_non_exhaustive()
    }
}

impl DesktopPorts {
    #[must_use]
    pub fn production() -> Self {
        Self {
            audio_output: Box::new(CpalAudioOutput::new(|| false)),
            state_store: Arc::new(OsStateStore::from_user_data_dir()),
            file_dialog: None,
            mpris_bus_name: String::from(DEFAULT_MPRIS_BUS_NAME),
            transport_build_delay: None,
            io_hooks: IoDelayHooks::default(),
            application_id: String::from(APP_ID),
            application_flags: gio::ApplicationFlags::HANDLES_OPEN,
            cli_args: std::env::args().collect(),
            on_window_ready: None,
        }
    }
}

#[derive(Debug)]
enum LoopEvent {
    App(Message),
    FrameTick,
    Shutdown,
}

/// Captures `window` to a PNG file via GSK and returns `(width, height)`.
///
/// # Errors
/// Returns an error string if the widget has zero size, no realized renderer, an empty render node, or PNG save fails.
pub fn capture_widget_png(
    window: &impl glib::object::IsA<gtk4::Widget>,
    path: &Path,
) -> Result<(i32, i32), String> {
    screens::capture_widget_png(window, path)
}

const LOOP_CHANNEL_CAPACITY: usize = 1_024;

struct LoopRuntime {
    window: gtk4::ApplicationWindow,
    transport: NativeTransport,
    io_worker: IoWorker,
    mpris: GlibMprisPort,
    gtk_dialog: GtkFileDialogPort,
    custom_dialog: Option<Box<dyn FileDialogPort>>,
    app_msg_tx: Sender<Message>,
    active_export_cancel: Option<(ExportJobId, Arc<AtomicBool>)>,
    update_count: Arc<AtomicUsize>,
    reports_buf: Vec<lighttracker_transport::TransportReport>,
}

impl LoopRuntime {
    fn dispatch(&mut self, model: Model, msg: Message) -> Model {
        let (next, effects) = update(model, msg);
        self.update_count.fetch_add(1, Ordering::Relaxed);
        self.execute_effects(effects);
        next
    }

    fn drain_reports(&mut self, mut model: Model) -> (Model, bool) {
        self.reports_buf.clear();
        self.transport.poll_reports_into(&mut self.reports_buf);
        if self.reports_buf.is_empty() {
            return (model, false);
        }
        let drained = core::mem::take(&mut self.reports_buf);
        for report in drained {
            model = self.dispatch(model, Message::TransportReport(Box::new(report)));
        }
        (model, true)
    }

    fn execute_effects(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::OpenFilesDialog { dialog_id } => {
                    if let Some(ref port) = self.custom_dialog {
                        let msg = match port.pick_files(dialog_id) {
                            Ok(paths) if !paths.is_empty() => {
                                Message::OpenDialogPathsChosen { dialog_id, paths }
                            }
                            Ok(_) | Err(FileDialogError::Canceled | FileDialogError::Failed(_)) => {
                                Message::OpenDialogCanceled { dialog_id }
                            }
                        };
                        let _ = self.app_msg_tx.try_send(msg);
                    } else {
                        self.gtk_dialog.spawn_open_files(
                            &self.window,
                            dialog_id,
                            self.app_msg_tx.clone(),
                        );
                    }
                }
                Effect::OpenFolderDialog { dialog_id } => {
                    if let Some(ref port) = self.custom_dialog {
                        let msg = match port.pick_folder(dialog_id) {
                            Ok(path) => Message::OpenDialogPathsChosen {
                                dialog_id,
                                paths: vec![path],
                            },
                            Err(FileDialogError::Canceled | FileDialogError::Failed(_)) => {
                                Message::OpenDialogCanceled { dialog_id }
                            }
                        };
                        let _ = self.app_msg_tx.try_send(msg);
                    } else {
                        self.gtk_dialog.spawn_open_folder(
                            &self.window,
                            dialog_id,
                            self.app_msg_tx.clone(),
                        );
                    }
                }
                Effect::ScanPaths { scan_epoch, paths } => {
                    if let Err(err) = self.io_worker.send(IoJob::ScanPaths { scan_epoch, paths }) {
                        let _ = self.app_msg_tx.try_send(Message::PathsScanned {
                            scan_epoch,
                            paths: Vec::new(),
                            empty_dir: false,
                            error: Some(err),
                        });
                    }
                }
                Effect::OpenExportSaveDialog {
                    dialog_id,
                    suggested_name,
                    format,
                } => {
                    if let Some(ref port) = self.custom_dialog {
                        let msg = match port.pick_export(dialog_id, &suggested_name, format) {
                            Ok(dest_path) => Message::ExportDestinationChosen {
                                dialog_id,
                                dest_path,
                            },
                            Err(FileDialogError::Canceled | FileDialogError::Failed(_)) => {
                                Message::ExportDialogCanceled { dialog_id }
                            }
                        };
                        let _ = self.app_msg_tx.try_send(msg);
                    } else {
                        self.gtk_dialog.spawn_save_export(
                            &self.window,
                            dialog_id,
                            suggested_name,
                            format,
                            self.app_msg_tx.clone(),
                        );
                    }
                }
                Effect::PrepareSong {
                    load_id,
                    path,
                    sample_rate,
                    subsong,
                    play_as,
                } => {
                    if let Err(err) = self.io_worker.send(IoJob::PrepareSong {
                        load_id,
                        path,
                        sample_rate,
                        subsong,
                        play_as,
                    }) {
                        let _ = self.app_msg_tx.try_send(Message::SongPrepared {
                            load_id,
                            outcome: Err(LoadFailure::FileUnreadable(err)),
                        });
                    }
                }
                Effect::TransportBatch(cmds) => {
                    for cmd in cmds {
                        if let Err(err) = self.transport.send(cmd) {
                            let _ =
                                self.app_msg_tx
                                    .try_send(Message::OutputEvent(OutputEvent::Lost {
                                        reason: err.to_string(),
                                    }));
                            break;
                        }
                    }
                }
                Effect::RetryAudioOutput => {
                    if let Err(err) = self.transport.send(ToTransport::ReopenOutput) {
                        let _ = self
                            .app_msg_tx
                            .try_send(Message::OutputEvent(OutputEvent::Lost {
                                reason: err.to_string(),
                            }));
                    }
                }
                Effect::PersistSession(session) => {
                    if let Err(err) = self.io_worker.persist_session(session) {
                        let _ = self.app_msg_tx.try_send(Message::SessionSaveFailed(err));
                    }
                }
                Effect::Export {
                    job_id,
                    source_path,
                    subsong,
                    dest_path,
                    interpolation,
                    mod_filter,
                    play_as,
                    format,
                } => {
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.active_export_cancel = Some((job_id, Arc::clone(&cancel)));
                    if let Err(err) = self.io_worker.send(IoJob::Export {
                        job_id,
                        source_path,
                        subsong,
                        dest_path,
                        interpolation,
                        mod_filter,
                        play_as,
                        format,
                        cancel,
                    }) {
                        self.active_export_cancel = None;
                        let _ = self.app_msg_tx.try_send(Message::ExportFinished {
                            job_id,
                            outcome: Err(err),
                        });
                    }
                }
                Effect::CancelExport(job_id) => {
                    if let Some((active_id, ref flag)) = self.active_export_cancel
                        && active_id == job_id
                    {
                        flag.store(true, Ordering::Release);
                        self.active_export_cancel = None;
                    }
                }
                Effect::UpdateMediaControls(snapshot) => self.mpris.publish(&snapshot),
            }
        }
    }
}

#[must_use]
pub fn run_desktop_app() -> ExitCode {
    run_with_ports(DesktopPorts::production())
}

#[must_use]
pub fn run_with_ports(ports: DesktopPorts) -> ExitCode {
    let app = gtk4::Application::builder()
        .application_id(ports.application_id.as_str())
        .flags(ports.application_flags)
        .build();

    let (event_tx, event_rx) = async_channel::bounded::<LoopEvent>(LOOP_CHANNEL_CAPACITY);
    let (app_msg_tx, app_msg_rx) = async_channel::bounded::<Message>(LOOP_CHANNEL_CAPACITY);
    let (ready_tx, ready_rx) = async_channel::bounded::<WindowView>(1);

    let fwd_tx = event_tx.clone();
    let fwd_task = glib::MainContext::default().spawn_local(async move {
        while let Ok(msg) = app_msg_rx.recv().await {
            if fwd_tx.send(LoopEvent::App(msg)).await.is_err() {
                break;
            }
        }
    });

    let counters = WindowBindCounters::default();
    let tick_count = Arc::new(AtomicUsize::new(0));
    let update_count = Arc::new(AtomicUsize::new(0));
    let tick_pending = Arc::new(AtomicBool::new(false));

    let loop_app = app.clone();
    let loop_event_tx = event_tx.clone();
    let loop_app_msg_tx = app_msg_tx.clone();
    let loop_counters = counters.clone();
    let loop_ticks = Arc::clone(&tick_count);
    let loop_updates = Arc::clone(&update_count);
    let loop_tick_pending = Arc::clone(&tick_pending);

    let cli_args = ports.cli_args.clone();
    let loop_task = glib::MainContext::default().spawn_local(async move {
        let Ok(mut view) = ready_rx.recv().await else {
            return;
        };
        let (mpris, bus_state) =
            GlibMprisPort::connect(&ports.mpris_bus_name, loop_app_msg_tx.clone());
        let out_tx = loop_event_tx.clone();
        let transport_cfg = TransportConfig {
            build_delay_hook: ports.transport_build_delay,
            ..TransportConfig::default()
        };
        let Ok(transport) = NativeTransport::spawn(
            ports.audio_output,
            transport_cfg,
            Box::new(move |ev: OutputEvent| {
                let _ = out_tx.try_send(LoopEvent::App(Message::OutputEvent(ev)));
            }),
        ) else {
            loop_app.quit();
            return;
        };
        let Ok(io_worker) = IoWorker::spawn(
            loop_app_msg_tx.clone(),
            Arc::clone(&ports.state_store),
            ports.io_hooks,
        ) else {
            loop_app.quit();
            return;
        };

        let mut rt = LoopRuntime {
            window: view.window().clone(),
            transport,
            io_worker,
            mpris,
            gtk_dialog: GtkFileDialogPort::default(),
            custom_dialog: ports.file_dialog,
            app_msg_tx: loop_app_msg_tx,
            active_export_cancel: None,
            update_count: Arc::clone(&loop_updates),
            reports_buf: Vec::new(),
        };

        let mut model = rt.dispatch(Model::new(), Message::DesktopBusChanged(bus_state));
        let restored = match ports.state_store.load() {
            Ok(None) => RestoredSession::Empty,
            Ok(Some(session)) => RestoredSession::Loaded(session),
            Err(err) => RestoredSession::Failed(err),
        };
        model = rt.dispatch(model, Message::SessionRestored(restored));
        view.render(&model);

        if let Some(on_ready) = ports.on_window_ready {
            on_ready(WindowProbeHandle {
                app: loop_app,
                window: view.window().clone(),
                stack: view.stack().clone(),
                stereo_scale: view.controls().stereo_scale().clone(),
                interpolation_choices: view.controls().interpolation().choices(),
                mod_filter_choices: view.controls().mod_filter().choices(),
                play_as_choices: view.controls().play_as().choices(),
                subsong_switcher: view.subsong().widget().clone(),
                subsong_label: view.subsong().label().clone(),
                song_text_window: view.song_text().window().clone(),
                song_text_view: view.song_text().text().clone(),
                song_text_origin: view.song_text().origin().clone(),
                playlist_store: view.playlist().store().clone(),
                pattern_store: view.pattern().store().clone(),
                pattern_list_view: view.pattern().list_view().clone(),
                pattern_scroller: view.pattern().scroller().clone(),
                channel_bar: view.pattern().channel_bar().clone(),
                order_scroller: view.orders().scroller().clone(),
                order_row: view.orders().row().clone(),
                export_button: view.export_choice().button().clone(),
                export_formats: view.export_choice().formats().clone(),
                playlist_bind_calls: loop_counters.playlist.bind_calls,
                playlist_live_bound: loop_counters.playlist.live_bound,
                pattern_bind_calls: loop_counters.pattern.bind_calls,
                pattern_live_bound: loop_counters.pattern.live_bound,
                tick_count: loop_ticks,
                update_count: loop_updates,
                event_tx: loop_event_tx,
            });
        }

        while let Ok(ev) = event_rx.recv().await {
            match ev {
                LoopEvent::Shutdown => {
                    if let Some((_, ref flag)) = rt.active_export_cancel {
                        flag.store(true, Ordering::Release);
                    }
                    break;
                }
                LoopEvent::App(msg) => {
                    if matches!(msg, Message::OutputEvent(OutputEvent::Lost { .. })) {
                        let (next, _) = rt.drain_reports(model);
                        model = next;
                    }
                    model = rt.dispatch(model, msg);
                    view.render(&model);
                }
                LoopEvent::FrameTick => {
                    loop_tick_pending.store(false, Ordering::Release);
                    let (next, changed) = rt.drain_reports(model);
                    model = next;
                    if changed {
                        view.render(&model);
                    }
                }
            }
        }
        drop(rt);
    });

    let act_msg_tx = app_msg_tx.clone();
    let act_event_tx = event_tx.clone();
    app.connect_activate(move |application| {
        if let Some(existing) = application.active_window() {
            existing.present();
            return;
        }
        gtk4::Window::set_default_icon_name(APP_ID);
        let view = WindowView::new(application, act_msg_tx.clone(), counters.clone());
        install_window_actions(view.window(), application, &act_msg_tx);
        view.connect_view_actions();

        let tick_ev_tx = act_event_tx.clone();
        let tick_ctr = Arc::clone(&tick_count);
        let tick_flag = Arc::clone(&tick_pending);
        view.window().add_tick_callback(move |_, _| {
            tick_ctr.fetch_add(1, Ordering::Relaxed);
            if tick_flag
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                let _ = tick_ev_tx.try_send(LoopEvent::FrameTick);
            }
            glib::ControlFlow::Continue
        });

        let close_tx = act_event_tx.clone();
        view.window().connect_close_request(move |_| {
            let _ = close_tx.try_send(LoopEvent::Shutdown);
            glib::Propagation::Proceed
        });

        view.window().present();
        let _ = ready_tx.try_send(view);
    });

    let open_msg_tx = app_msg_tx;
    app.connect_open(move |application, files, _hint| {
        application.activate();
        let paths: Vec<PathBuf> = files.iter().filter_map(FileExt::path).collect();
        if !paths.is_empty() {
            let _ = open_msg_tx.try_send(Message::ExternalPathsSubmitted { paths });
        }
    });

    let shutdown_tx = event_tx;
    app.connect_shutdown(move |_| {
        let _ = shutdown_tx.try_send(LoopEvent::Shutdown);
    });

    let exit = app.run_with_args(&cli_args);
    drop(app);
    let ctx = glib::MainContext::default();
    while ctx.iteration(false) {}
    fwd_task.abort();
    loop_task.abort();
    while ctx.iteration(false) {}
    exit
}
