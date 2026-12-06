// Requires a display (run under Xvfb via `scripts/desktop-screenshots.ts`).
#![forbid(unsafe_code)]

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gio::prelude::ApplicationExt;
use glib::object::IsA;
use glib::prelude::ToVariant;
use gtk4::prelude::{GtkWindowExt, WidgetExt};
use lighttracker_gtk::actions::{ActionId, detailed_name};
use lighttracker_gtk::runner::{WindowProbeHandle, capture_widget_png};
use lighttracker_gtk::{DesktopPorts, OsStateStore, run_with_ports};
use lighttracker_transport::{
    AudioStreamConfig, OutputSampleFormat, RecordingAudioOutput, RecordingDriver,
};

const WINDOW: (i32, i32) = (1280, 720);
const SONG_TEXT: (i32, i32) = (640, 360);
const CHORUS: (u32, u32) = (3, 0);
const PLAYED_FRAMES: usize = 12_000;
const PUMP_FRAMES: usize = 480;

type Outcome = Arc<Mutex<Option<Result<Vec<String>, String>>>>;

fn write_line(out: &mut impl Write, line: &str) {
    match writeln!(out, "{line}") {
        Ok(()) | Err(_) => {}
    }
}

async fn wait_ticks(ticks: &AtomicUsize, delta: usize) {
    let target = ticks.load(Ordering::Relaxed).saturating_add(delta);
    let start = Instant::now();
    while ticks.load(Ordering::Relaxed) < target && start.elapsed() < Duration::from_secs(5) {
        glib::timeout_future(Duration::from_millis(12)).await;
    }
}

async fn wait_screen(stack: &gtk4::Stack, expected: &str) -> Result<(), String> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if stack.visible_child_name().as_deref() == Some(expected) {
            return Ok(());
        }
        glib::timeout_future(Duration::from_millis(12)).await;
    }
    Err(format!(
        "the window never showed '{expected}' (stuck on {:?})",
        stack.visible_child_name()
    ))
}

async fn play_frames(driver: &RecordingDriver, handle: &WindowProbeHandle, frames: usize) {
    let mut played = 0;
    while played < frames {
        let _ = driver.pump_f32_frames(PUMP_FRAMES);
        played += PUMP_FRAMES;
        handle.request_tick_poll();
        wait_ticks(&handle.tick_count, 1).await;
    }
}

async fn shoot(
    handle: &WindowProbeHandle,
    window: &impl IsA<gtk4::Widget>,
    path: &Path,
) -> Result<(i32, i32), String> {
    let mut last = String::from("no capture ran");
    for _ in 0..10 {
        window.queue_draw();
        wait_ticks(&handle.tick_count, 3).await;
        match capture_widget_png(window, path) {
            Ok(size) => return Ok(size),
            Err(err) => last = err,
        }
    }
    Err(format!("{}: {last}", path.display()))
}

async fn take(
    handle: &WindowProbeHandle,
    driver: &RecordingDriver,
    out: &Path,
) -> Result<Vec<String>, String> {
    wait_screen(&handle.stack, "ready").await?;
    handle.window.set_default_size(WINDOW.0, WINDOW.1);
    let _ = handle
        .window
        .activate_action(detailed_name(ActionId::Play), None);
    play_frames(driver, handle, PUMP_FRAMES).await;
    let _ = handle.window.activate_action(
        detailed_name(ActionId::SeekOrderRow),
        Some(&CHORUS.to_variant()),
    );
    play_frames(driver, handle, PLAYED_FRAMES).await;
    let player = out.join("player.png");
    let (width, height) = shoot(handle, &handle.window, &player).await?;
    if (width, height) != WINDOW {
        return Err(format!(
            "the window drew {width} x {height}, not {} x {}",
            WINDOW.0, WINDOW.1
        ));
    }

    handle
        .song_text_window
        .set_default_size(SONG_TEXT.0, SONG_TEXT.1);
    let _ = handle
        .window
        .activate_action(detailed_name(ActionId::ToggleSongText), None);
    let start = Instant::now();
    while !handle.song_text_window.is_visible() && start.elapsed() < Duration::from_secs(5) {
        glib::timeout_future(Duration::from_millis(12)).await;
    }
    let song_text = out.join("song-text.png");
    let (text_width, text_height) = shoot(handle, &handle.song_text_window, &song_text).await?;
    if (text_width, text_height) != SONG_TEXT {
        return Err(format!(
            "the song text drew {text_width} x {text_height}, not {} x {}",
            SONG_TEXT.0, SONG_TEXT.1
        ));
    }
    Ok(vec![
        format!("{} {width}x{height}", player.display()),
        format!("{} {text_width}x{text_height}", song_text.display()),
    ])
}

fn run(out: PathBuf) -> Result<Vec<String>, String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let demo = root.join("web/public/demo.xm");
    std::fs::create_dir_all(&out).map_err(|err| format!("{}: {err}", out.display()))?;
    let session = std::env::temp_dir().join(format!("lt-store-shots-{}", std::process::id()));

    let (audio, driver) = RecordingAudioOutput::new_manual(AudioStreamConfig {
        sample_rate: 48_000,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    });
    let mut ports = DesktopPorts::production();
    ports.audio_output = Box::new(audio);
    ports.state_store = Arc::new(OsStateStore::in_base_dir(session.clone()));
    ports.application_id = format!("io.github.lehonti.LightTracker.Shots{}", std::process::id());
    ports.application_flags =
        gio::ApplicationFlags::NON_UNIQUE | gio::ApplicationFlags::HANDLES_OPEN;
    ports.mpris_bus_name = format!("org.mpris.MediaPlayer2.lt_shots_{}", std::process::id());
    ports.cli_args = vec![String::from("lighttracker-gtk"), demo.display().to_string()];

    let outcome: Outcome = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&outcome);
    ports.on_window_ready = Some(Box::new(move |handle: WindowProbeHandle| {
        glib::MainContext::default().spawn_local(async move {
            let taken = take(&handle, &driver, &out).await;
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(taken);
            handle.app.quit();
        });
    }));
    let _ = run_with_ports(ports);
    let _ = std::fs::remove_dir_all(&session);
    let taken = outcome
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    taken.unwrap_or_else(|| Err(String::from("the window never became ready")))
}

fn main() -> ExitCode {
    let Some(out) = std::env::args_os().nth(1).map(PathBuf::from) else {
        write_line(
            &mut io::stderr().lock(),
            "usage: store_screenshots <directory>",
        );
        return ExitCode::FAILURE;
    };
    match run(out) {
        Ok(lines) => {
            let mut stdout = io::stdout().lock();
            for line in lines {
                write_line(&mut stdout, &line);
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            write_line(
                &mut io::stderr().lock(),
                &format!("store_screenshots: {err}"),
            );
            ExitCode::FAILURE
        }
    }
}
