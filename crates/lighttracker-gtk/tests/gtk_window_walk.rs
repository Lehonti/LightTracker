#![forbid(unsafe_code)]

mod common;
#[path = "common/s3m.rs"]
mod s3m;

use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use lighttracker_encoders::ExportFormat;
use std::collections::VecDeque;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use gio::prelude::{ActionMapExt, ApplicationExt, ListModelExt};
use glib::object::{Cast, IsA, ObjectExt};
use glib::prelude::ToVariant;
use glib::translate::IntoGlib;
use gtk4::gdk;
use gtk4::prelude::{
    ActionableExt, AdjustmentExt, ButtonExt, EventControllerExt, GtkApplicationExt, GtkWindowExt,
    RangeExt, ScrollableExt, TextBufferExt, TextViewExt, ToggleButtonExt, WidgetExt,
};
use lighttracker_app::{DialogId, FileDialogError, FileDialogPort};
use lighttracker_engine::{
    CellField, INTERPOLATION_DEFAULT, InterpolationMode, MOD_FILTER_DEFAULT, ModFilter,
    PLAY_AS_DEFAULT, PlayAs, STEREO_SEPARATION_LEAST, STEREO_SEPARATION_MOST,
    STEREO_SEPARATION_NEUTRAL, Song,
};
use lighttracker_gtk::actions::{ACTION_SPECS, ActionId, detailed_name, key_labels};
use lighttracker_gtk::io_worker::IoDelayHooks;
use lighttracker_gtk::runner::{WindowProbeHandle, capture_widget_png};
use lighttracker_gtk::window::OPENING_SIZE;
use lighttracker_gtk::{DesktopPorts, OsStateStore, run_with_ports};
use lighttracker_transport::{
    AudioStreamConfig, OutputSampleFormat, RecordingAudioOutput, RecordingDriver,
};

use crate::common::build_two_song_xm;

fn write_stdout(line: &str) {
    let mut out = io::stdout().lock();
    match writeln!(out, "{line}") {
        Ok(()) | Err(_) => {}
    }
}

fn write_stderr(line: &str) {
    let mut err = io::stderr().lock();
    match writeln!(err, "{line}") {
        Ok(()) | Err(_) => {}
    }
}

fn repo_root() -> Result<PathBuf, String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| String::from("could not resolve workspace root"))
}

fn make_temp_dir(prefix: &str) -> Result<PathBuf, String> {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0_u128, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|err| format!("failed to create {}: {err}", dir.display()))?;
    Ok(dir)
}

#[derive(Debug, Default)]
struct StubQueues {
    open_files: VecDeque<Result<Vec<PathBuf>, FileDialogError>>,
    open_folders: VecDeque<Result<PathBuf, FileDialogError>>,
    save_wav: VecDeque<Result<PathBuf, FileDialogError>>,
}

#[derive(Debug, Clone, Default)]
struct StubFileDialog {
    queues: Arc<Mutex<StubQueues>>,
}

impl StubFileDialog {
    fn push_open_files(&self, paths: Vec<PathBuf>) {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .open_files
            .push_back(Ok(paths));
    }

    fn push_save_wav(&self, dest: PathBuf) {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .save_wav
            .push_back(Ok(dest));
    }
}

impl FileDialogPort for StubFileDialog {
    fn pick_files(&self, _dialog_id: DialogId) -> Result<Vec<PathBuf>, FileDialogError> {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .open_files
            .pop_front()
            .unwrap_or(Err(FileDialogError::Canceled))
    }

    fn pick_folder(&self, _dialog_id: DialogId) -> Result<PathBuf, FileDialogError> {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .open_folders
            .pop_front()
            .unwrap_or(Err(FileDialogError::Canceled))
    }

    fn pick_export(
        &self,
        _dialog_id: DialogId,
        _suggested_name: &str,
        _format: ExportFormat,
    ) -> Result<PathBuf, FileDialogError> {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .save_wav
            .pop_front()
            .unwrap_or(Err(FileDialogError::Canceled))
    }
}

fn build_xm(title_str: &str, rows: u16, speed: u16, bpm: u16) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"Extended Module: ");
    let mut title = [b' '; 20];
    for (slot, byte) in title.iter_mut().zip(title_str.as_bytes().iter()) {
        *slot = *byte;
    }
    buf.extend_from_slice(&title);
    buf.push(0x1a);
    let mut tracker = [b' '; 20];
    tracker[..19].copy_from_slice(b"FastTracker v2.00  ");
    buf.extend_from_slice(&tracker);
    buf.extend_from_slice(&0x0104_u16.to_le_bytes());
    buf.extend_from_slice(&276_u32.to_le_bytes());
    buf.extend_from_slice(&1_u16.to_le_bytes());
    buf.extend_from_slice(&0_u16.to_le_bytes());
    buf.extend_from_slice(&4_u16.to_le_bytes());
    buf.extend_from_slice(&1_u16.to_le_bytes());
    buf.extend_from_slice(&0_u16.to_le_bytes());
    buf.extend_from_slice(&1_u16.to_le_bytes());
    buf.extend_from_slice(&speed.to_le_bytes());
    buf.extend_from_slice(&bpm.to_le_bytes());
    buf.extend_from_slice(&[0_u8; 256]);
    buf.extend_from_slice(&9_u32.to_le_bytes());
    buf.push(0);
    buf.extend_from_slice(&rows.to_le_bytes());
    let mut packed = Vec::new();
    for r in 0..rows {
        for ch in 0..4_u16 {
            if ch == 0 && r % 4 == 0 {
                let note = u8::try_from(49 + (r % 12)).unwrap_or(49);
                packed.push(0x81);
                packed.push(note);
            } else {
                packed.push(0x80);
            }
        }
    }
    let packed_len = u16::try_from(packed.len()).unwrap_or(0);
    buf.extend_from_slice(&packed_len.to_le_bytes());
    buf.extend_from_slice(&packed);
    buf
}

fn independent_engine_row_text(song: &Song, pat_idx: usize, row: usize) -> Option<String> {
    let module = song.module();
    let words = song.words();
    let ch_count = usize::from(module.channels().get());
    let pat = module.patterns().get(pat_idx)?;
    let cells = pat.cells();
    let mut line = format!("{row:02X}");
    for ch in 0..ch_count {
        let base = (row.saturating_mul(ch_count).saturating_add(ch)).saturating_mul(5);
        let cell = cells.get(base..base.saturating_add(5))?;
        let note_b = *cell.get(CellField::Note.offset())?;
        let inst_b = *cell.get(CellField::Instrument.offset())?;
        let vol_b = *cell.get(CellField::Volume.offset())?;
        let eff_b = *cell.get(CellField::Effect.offset())?;
        let par_b = *cell.get(CellField::Parameter.offset())?;

        let note = words
            .notes()
            .get(usize::from(note_b))
            .map_or("...", AsRef::as_ref);
        let inst = if inst_b == 0 {
            ".."
        } else {
            words
                .instruments()
                .get(usize::from(inst_b))
                .map_or("..", AsRef::as_ref)
        };
        let vol = words
            .volumes()
            .get(usize::from(vol_b))
            .map_or("..", AsRef::as_ref);
        let eff_key = (u16::from(eff_b) << 8) | u16::from(par_b);
        let eff = words
            .effect_keys()
            .binary_search(&eff_key)
            .ok()
            .and_then(|idx| words.effect_words().get(idx))
            .map_or("...", AsRef::as_ref);
        let _ = write!(line, " | {note} {inst} {vol} {eff}");
    }
    Some(line)
}

fn manual_page_names_every_key() -> Result<(), String> {
    let page = include_str!("../../../data/man/lighttracker-gtk.1");
    let keys = page
        .split(".SH KEYS\n")
        .nth(1)
        .and_then(|rest| rest.split("\n.SH ").next())
        .unwrap_or_default();
    let missing: Vec<String> = ACTION_SPECS
        .iter()
        .flat_map(|spec| key_labels(spec.id))
        .filter(|label| !keys.lines().any(|line| line == format!(".B {label}")))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "data/man/lighttracker-gtk.1 lists no `.B` line under KEYS for {missing:?}"
        ))
    }
}

async fn settle(driver: &RecordingDriver, handle: &WindowProbeHandle) {
    for _ in 0..3 {
        glib::timeout_future(Duration::from_millis(16)).await;
        let _ = driver.pump_f32_frames(128);
        handle.request_tick_poll();
        wait_ticks(&handle.tick_count, 2).await;
    }
}

fn active_row_in_view(list: &gtk4::ListView) -> Option<bool> {
    let row =
        core::iter::successors(list.first_child(), |widget| widget.next_sibling()).find(|row| {
            row.first_child()
                .is_some_and(|label| label.has_css_class("pattern-row-active"))
        })?;
    let bounds = row.compute_bounds(list)?;
    let (top, bottom) = (bounds.y(), bounds.y() + bounds.height());
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "a list height in px, far inside f32's exact integers"
    )]
    let height = list.height() as f32;
    Some(top >= -0.5 && bottom <= height + 0.5)
}

fn pattern_self_scroll(list: &gtk4::ListView) -> Option<f64> {
    list.vadjustment().map(|rows| rows.value())
}

fn key_controllers(widget: &impl IsA<gtk4::Widget>) -> Vec<gtk4::EventControllerKey> {
    let controllers = widget.observe_controllers();
    (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk4::EventControllerKey>().ok())
        .collect()
}

fn press_key(keys: &gtk4::EventControllerKey, key: gdk::Key) -> bool {
    keys.emit_by_name::<bool>(
        "key-pressed",
        &[&key.into_glib(), &0_u32, &gdk::ModifierType::empty()],
    )
}

fn channel_toggles(bar: &gtk4::Box) -> Vec<gtk4::ToggleButton> {
    core::iter::successors(bar.first_child(), |widget| widget.next_sibling())
        .filter_map(|widget| widget.downcast::<gtk4::ToggleButton>().ok())
        .collect()
}

fn row_column_widgets(row: &gtk4::Box) -> Vec<gtk4::Widget> {
    core::iter::successors(row.first_child(), |widget| widget.next_sibling()).collect()
}

fn header_columns(
    scroller: &gtk4::ScrolledWindow,
    list: &gtk4::ListView,
    bar: &gtk4::Box,
) -> Option<Vec<(f64, f64, f64, f64)>> {
    let header_cols = row_column_widgets(bar);
    let first_row = list
        .first_child()?
        .first_child()?
        .downcast::<gtk4::Box>()
        .ok()?;
    let row_cols = row_column_widgets(&first_row);
    if header_cols.len() < 2 || header_cols.len() != row_cols.len() {
        return None;
    }
    header_cols
        .iter()
        .zip(row_cols.iter())
        .map(|(header, cell)| {
            let hb = header.compute_bounds(scroller)?;
            let cb = cell.compute_bounds(scroller)?;
            Some((
                f64::from(cb.x()),
                f64::from(cb.x() + cb.width()),
                f64::from(hb.x()),
                f64::from(hb.x() + hb.width()),
            ))
        })
        .collect()
}

fn header_misalignment(
    scroller: &gtk4::ScrolledWindow,
    list: &gtk4::ListView,
    bar: &gtk4::Box,
) -> Option<f64> {
    let header_cols = row_column_widgets(bar);
    if header_cols.len() < 2 {
        return None;
    }
    let header_bounds: Vec<(f64, f64)> = header_cols
        .iter()
        .map(|w| {
            let b = w.compute_bounds(scroller)?;
            Some((f64::from(b.x()), f64::from(b.x() + b.width())))
        })
        .collect::<Option<_>>()?;
    let mut rows_checked = 0_usize;
    let mut max_err = 0.0_f64;
    let mut row_item = list.first_child();
    while let Some(item_widget) = row_item {
        let next = item_widget.next_sibling();
        if item_widget.width() <= 0 || item_widget.height() <= 0 {
            row_item = next;
            continue;
        }
        let row_box = item_widget.first_child()?.downcast::<gtk4::Box>().ok()?;
        let row_cols = row_column_widgets(&row_box);
        if row_cols.len() != header_bounds.len() {
            return None;
        }
        for (&(h_left, h_right), cell) in header_bounds.iter().zip(row_cols.iter()) {
            let cb = cell.compute_bounds(scroller)?;
            let c_left = f64::from(cb.x());
            let c_right = f64::from(cb.x() + cb.width());
            max_err = max_err
                .max((h_left - c_left).abs())
                .max((h_right - c_right).abs());
        }
        rows_checked = rows_checked.saturating_add(1);
        row_item = next;
    }
    (rows_checked > 0).then_some(max_err)
}

fn order_buttons(row: &gtk4::Box) -> Vec<gtk4::Widget> {
    core::iter::successors(row.first_child(), |widget| widget.next_sibling()).collect()
}

fn marked_orders(buttons: &[gtk4::Widget]) -> Vec<usize> {
    buttons
        .iter()
        .enumerate()
        .filter(|(_, button)| button.has_css_class("order-current"))
        .map(|(index, _)| index)
        .collect()
}

fn wholly_in_view(row: &gtk4::Box, index: usize, scroll: &gtk4::Adjustment) -> bool {
    order_buttons(row)
        .get(index)
        .and_then(|button| button.compute_bounds(row))
        .is_some_and(|bounds| {
            let (left, right) = (
                f64::from(bounds.x()),
                f64::from(bounds.x() + bounds.width()),
            );
            left >= scroll.value() - 0.5 && right <= scroll.value() + scroll.page_size() + 0.5
        })
}

fn first_whole_starts_view(row: &gtk4::Box, scroll: &gtk4::Adjustment) -> Option<usize> {
    let buttons = order_buttons(row);
    let first = (0..buttons.len()).find(|&index| wholly_in_view(row, index, scroll))?;
    let left = buttons.get(first)?.compute_bounds(row)?.x();
    (first == 0 || (f64::from(left) - scroll.value()).abs() < 1.0).then_some(first)
}

fn verify_all_gestures_action_backed(window: &gtk4::ApplicationWindow) -> bool {
    for spec in ACTION_SPECS {
        if window.lookup_action(spec.name).is_none() {
            return false;
        }
    }
    let mut buttons_checked = 0_usize;
    let mut stack: Vec<gtk4::Widget> = vec![window.clone().upcast()];
    while let Some(widget) = stack.pop() {
        if widget.clone().downcast::<gtk4::ToggleButton>().is_err()
            && let Ok(btn) = widget.clone().downcast::<gtk4::Button>()
        {
            let Some(name) = btn.action_name() else {
                return false;
            };
            if !ACTION_SPECS
                .iter()
                .any(|s| s.detailed_name == name.as_str())
            {
                return false;
            }
            buttons_checked = buttons_checked.saturating_add(1);
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            let next = c.next_sibling();
            stack.push(c);
            child = next;
        }
    }
    buttons_checked >= 10
}

fn pressed_modes<T: Copy>(choices: &[(T, gtk4::ToggleButton)]) -> Vec<T> {
    choices
        .iter()
        .filter(|(_, button)| button.is_active())
        .map(|(mode, _)| *mode)
        .collect()
}

fn find_rendered_pattern_row_text(list_view: &gtk4::ListView, row: u32) -> Option<String> {
    let target = format!("pat-row-{row}");
    let mut child = list_view.first_child();
    while let Some(row_widget) = child {
        if let Some(row_box) = row_widget
            .first_child()
            .and_then(|w| w.downcast::<gtk4::Box>().ok())
            && row_box.widget_name().as_str() == target
        {
            let parts: Vec<String> = row_column_widgets(&row_box)
                .into_iter()
                .filter_map(|w| w.downcast::<gtk4::Label>().ok())
                .map(|lbl| lbl.text().to_string())
                .collect();
            return (!parts.is_empty()).then(|| parts.join(" | "));
        }
        child = row_widget.next_sibling();
    }
    None
}

fn is_pattern_row_highlighted(list_view: &gtk4::ListView, row: u32) -> bool {
    let target = format!("pat-row-{row}");
    let mut child = list_view.first_child();
    while let Some(row_widget) = child {
        if let Some(inner) = row_widget.first_child()
            && inner.widget_name().as_str() == target
        {
            return inner.has_css_class("pattern-row-active");
        }
        child = row_widget.next_sibling();
    }
    false
}

async fn get_mpris_property(bus_name: &str, prop: &str) -> Result<String, String> {
    run_command_off_main(
        String::from("gdbus"),
        vec![
            String::from("call"),
            String::from("--session"),
            String::from("--dest"),
            bus_name.to_owned(),
            String::from("--object-path"),
            String::from("/org/mpris/MediaPlayer2"),
            String::from("--method"),
            String::from("org.freedesktop.DBus.Properties.Get"),
            String::from("org.mpris.MediaPlayer2.Player"),
            prop.to_owned(),
        ],
    )
    .await
}

fn read_unexpected_threads() -> Result<Vec<String>, String> {
    let mut unexpected = Vec::new();
    let entries = fs::read_dir("/proc/self/task")
        .map_err(|err| format!("failed to read /proc/self/task: {err}"))?;
    let mut saw_io = false;
    let mut saw_transport = false;
    for entry in entries.flatten() {
        let comm_path = entry.path().join("comm");
        let Ok(raw) = fs::read_to_string(comm_path) else {
            continue;
        };
        let name = raw.trim();
        if name == "lt-io" {
            saw_io = true;
        }
        if name == "lt-transport" {
            saw_transport = true;
        }
        let forbidden = name.contains("tokio")
            || name.contains("async-std")
            || name.contains("smol")
            || name.contains("rayon");
        if forbidden {
            unexpected.push(name.to_owned());
        }
    }
    if !saw_io || !saw_transport {
        return Err(format!(
            "expected named worker threads missing (lt-io={saw_io}, lt-transport={saw_transport})"
        ));
    }
    unexpected.sort();
    Ok(unexpected)
}

async fn wait_ticks(ticks: &AtomicUsize, delta: usize) {
    let target = ticks.load(Ordering::Relaxed).saturating_add(delta);
    let start = Instant::now();
    while ticks.load(Ordering::Relaxed) < target && start.elapsed() < Duration::from_secs(5) {
        glib::timeout_future(Duration::from_millis(12)).await;
    }
}

async fn wait_screen(stack: &gtk4::Stack, expected: &str, timeout: Duration) -> Result<(), String> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if stack.visible_child_name().as_deref() == Some(expected) {
            return Ok(());
        }
        glib::timeout_future(Duration::from_millis(12)).await;
    }
    Err(format!(
        "timed out waiting for stack screen '{expected}', stuck on {:?}",
        stack.visible_child_name()
    ))
}

async fn capture_settled_png(
    handle: &WindowProbeHandle,
    path: &Path,
) -> Result<(i32, i32), String> {
    let mut last_err = String::from("capture did not run");
    for _ in 0..10 {
        handle.window.queue_draw();
        wait_ticks(&handle.tick_count, 2).await;
        match capture_widget_png(&handle.window, path) {
            Ok(dims) => return Ok(dims),
            Err(err) => {
                last_err = err;
                glib::timeout_future(Duration::from_millis(25)).await;
            }
        }
    }
    Err(format!(
        "capture {} failed after retries: {last_err}",
        path.display()
    ))
}

async fn run_command_off_main(prog: String, args: Vec<String>) -> Result<String, String> {
    let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
    thread::spawn(move || {
        let res = Command::new(&prog)
            .args(&args)
            .output()
            .map_err(|err| format!("failed to launch {prog}: {err}"))
            .and_then(|out| {
                if out.status.success() {
                    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
                } else {
                    Err(format!(
                        "{prog} exited {}: {}",
                        out.status,
                        String::from_utf8_lossy(&out.stderr)
                    ))
                }
            });
        let _ = tx.send_blocking(res);
    });
    rx.recv()
        .await
        .map_err(|err| format!("off-main command channel closed: {err}"))?
}

const ATSPI_FIND_PY: &str = r#"
import subprocess, re, sys

TARGET = sys.argv[1]

def gdbus(addr, dest, path, method, *args):
    cmd = ["gdbus", "call", "--address", addr, "--dest", dest, "--object-path", path, "--method", method, *args]
    res = subprocess.run(cmd, capture_output=True, text=True, check=True)
    return res.stdout.strip()

addr_out = subprocess.run(
    ["gdbus", "call", "--session", "--dest", "org.a11y.Bus", "--object-path", "/org/a11y/bus", "--method", "org.a11y.Bus.GetAddress"],
    capture_output=True, text=True, check=True
).stdout.strip()
m = re.search(r"'([^']+)'", addr_out)
if not m:
    sys.exit("no a11y bus address: " + addr_out)
addr = m.group(1)

pair_re = re.compile(r"\('([^']+)',\s*(?:objectpath\s+)?'([^']+)'\)")
seeds = []
try:
    root_children = gdbus(addr, "org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root", "org.a11y.atspi.Accessible.GetChildren")
    seeds.extend(pair_re.findall(root_children))
except Exception:
    pass

try:
    names_out = gdbus(addr, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus.ListNames")
    for bus_name in re.findall(r"'(:[^']+)'", names_out):
        seeds.append((bus_name, "/org/a11y/atspi/accessible/root"))
except Exception:
    pass

visited = set()
near = []

def walk(dest, path, depth=0):
    key = (dest, path)
    if depth > 30 or key in visited:
        return None
    visited.add(key)
    try:
        name_out = gdbus(addr, dest, path, "org.freedesktop.DBus.Properties.Get", "org.a11y.atspi.Accessible", "Name")
    except Exception:
        return None
    nm = re.search(r"'([^']*)'", name_out)
    name = nm.group(1) if nm else ""
    if TARGET in name:
        try:
            near.append((name, gdbus(addr, dest, path, "org.a11y.atspi.Accessible.GetRoleName")))
        except Exception:
            near.append((name, "?"))
    if name == TARGET:
        role_out = gdbus(addr, dest, path, "org.a11y.atspi.Accessible.GetRoleName")
        rm = re.search(r"'([^']*)'", role_out)
        role = rm.group(1) if rm else ""
        # A button may share the name: only a text answers with its text (GTK 4 names a text view's role "text box").
        if role in ("text", "text box"):
            # gdbus would read "-1" as an option: a far end offset reads to the text's end.
            text_out = gdbus(addr, dest, path, "org.a11y.atspi.Text.GetText", "0", "1000000")
            print("ATSPI_TEXT=" + name + "|" + role + "|" + text_out.replace("\n", " ").replace("\\n", " "))
            return True
        if role == "slider":
            cur_out = gdbus(addr, dest, path, "org.freedesktop.DBus.Properties.Get", "org.a11y.atspi.Value", "CurrentValue")
            min_out = gdbus(addr, dest, path, "org.freedesktop.DBus.Properties.Get", "org.a11y.atspi.Value", "MinimumValue")
            max_out = gdbus(addr, dest, path, "org.freedesktop.DBus.Properties.Get", "org.a11y.atspi.Value", "MaximumValue")
            nums = [re.search(r"([-0-9.]+)", s).group(1) for s in (cur_out, min_out, max_out)]
            print(f"ATSPI={name}|{role}|{nums[0]}|{nums[1]}|{nums[2]}")
            return True
    try:
        ch_out = gdbus(addr, dest, path, "org.a11y.atspi.Accessible.GetChildren")
    except Exception:
        return None
    for cdest, cpath in pair_re.findall(ch_out):
        if walk(cdest, cpath, depth + 1):
            return True
    return None

for dest, path in seeds:
    if walk(dest, path):
        sys.exit(0)
sys.exit(f"{TARGET} not found on AT-SPI2 bus (addr={addr}, seeds={seeds}, visited={len(visited)}, named={near})")
"#;

async fn query_atspi(target: &str) -> Result<String, String> {
    run_command_off_main(
        String::from("python3"),
        vec![
            String::from("-c"),
            String::from(ATSPI_FIND_PY),
            target.to_owned(),
        ],
    )
    .await
}

async fn query_atspi_song_text() -> Result<(String, String), String> {
    let out = query_atspi("Song text").await?;
    let line = out
        .lines()
        .find_map(|l| l.strip_prefix("ATSPI_TEXT="))
        .ok_or_else(|| format!("missing ATSPI_TEXT= line in output: {out}"))?;
    let mut parts = line.splitn(3, '|');
    let (Some(_name), Some(role), Some(text)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(format!("malformed ATSPI_TEXT output: {line}"));
    };
    Ok((role.to_owned(), text.to_owned()))
}

async fn query_atspi_stereo_slider() -> Result<(String, String, f64, f64, f64), String> {
    let out = query_atspi("Stereo separation").await?;
    let line = out
        .lines()
        .find_map(|l| l.strip_prefix("ATSPI="))
        .ok_or_else(|| format!("missing ATSPI= line in output: {out}"))?;
    let parts: Vec<&str> = line.split('|').collect();
    let (Some(name), Some(role), Some(cur), Some(min), Some(max)) = (
        parts.first(),
        parts.get(1),
        parts.get(2),
        parts.get(3),
        parts.get(4),
    ) else {
        return Err(format!("malformed ATSPI output: {line}"));
    };
    let cur_f = cur.parse::<f64>().map_err(|err| err.to_string())?;
    let min_f = min.parse::<f64>().map_err(|err| err.to_string())?;
    let max_f = max.parse::<f64>().map_err(|err| err.to_string())?;
    Ok(((*name).to_owned(), (*role).to_owned(), cur_f, min_f, max_f))
}

fn run_restart_verify_mode(persist_dir: &Path, screenshot_dir: &Path) -> Result<(), String> {
    type Restored = (f64, Vec<InterpolationMode>, Vec<ModFilter>, Vec<PlayAs>);
    let outcome: Arc<Mutex<Option<Result<Restored, String>>>> = Arc::new(Mutex::new(None));
    let outcome_cb = Arc::clone(&outcome);
    let shot_path = screenshot_dir.join("08-output-absent.png");

    let mut ports = DesktopPorts::production();
    ports.audio_output = Box::new(RecordingAudioOutput::unavailable(
        "no sound card detected on this machine",
    ));
    ports.state_store = Arc::new(OsStateStore::in_base_dir(persist_dir.to_path_buf()));
    ports.mpris_bus_name = format!("org.mpris.MediaPlayer2.lt_restart_{}", std::process::id());
    ports.application_id = format!(
        "io.github.lehonti.LightTracker.Restart{}",
        std::process::id()
    );
    ports.application_flags = gio::ApplicationFlags::NON_UNIQUE;
    ports.cli_args = vec![String::from("lighttracker-gtk")];
    ports.on_window_ready = Some(Box::new(move |handle: WindowProbeHandle| {
        glib::MainContext::default().spawn_local(async move {
            let res = (async {
                wait_screen(&handle.stack, "ready", Duration::from_secs(10)).await?;
                wait_ticks(&handle.tick_count, 4).await;
                let restored_stereo = handle.stereo_scale.value();
                let restored_interpolation = pressed_modes(&handle.interpolation_choices);
                let restored_mod_filter = pressed_modes(&handle.mod_filter_choices);
                let restored_play_as = pressed_modes(&handle.play_as_choices);
                let _ = capture_settled_png(&handle, &shot_path).await?;
                Ok((
                    restored_stereo,
                    restored_interpolation,
                    restored_mod_filter,
                    restored_play_as,
                ))
            })
            .await;
            *outcome_cb.lock().unwrap_or_else(PoisonError::into_inner) = Some(res);
            handle.app.quit();
        });
    }));

    let _ = run_with_ports(ports);
    let final_res = outcome
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .unwrap_or_else(|| Err(String::from("restart verify callback did not run")))?;
    let (stereo, interpolation, mod_filter, play_as) = final_res;
    write_stdout(&format!("RESTART_STEREO_VALUE={stereo:.0}"));
    let names: Vec<&str> = interpolation.iter().map(|mode| mode.name()).collect();
    write_stdout(&format!("RESTART_INTERPOLATION={}", names.join(",")));
    let mod_filter_names: Vec<&str> = mod_filter.iter().map(|model| model.name()).collect();
    write_stdout(&format!(
        "RESTART_MOD_FILTER={}",
        mod_filter_names.join(",")
    ));
    let play_as_names: Vec<&str> = play_as.iter().map(|mode| mode.name()).collect();
    write_stdout(&format!("RESTART_PLAY_AS={}", play_as_names.join(",")));
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "single-threaded GTK integration walk executes all ordered window, delay, accessibility, MPRIS, and screenshot probes on one main thread"
)]
fn run_full_walk() -> Result<(), String> {
    let root = repo_root()?;
    let screenshot_dir = std::env::var_os("LIGHTTRACKER_GTK_SCREENSHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target/gtk-screenshots"));
    fs::create_dir_all(&screenshot_dir).map_err(|err| err.to_string())?;

    let tmp_root = make_temp_dir("lt-gtk-walk")?;
    let persist_dir = tmp_root.join("xdg-data");
    fs::create_dir_all(&persist_dir).map_err(|err| err.to_string())?;

    let stereo_path = tmp_root.join("showcase-stereo.s3m");
    fs::write(
        &stereo_path,
        s3m::build_showcase_s3m("Showcase Stereo", 0x2100, 42, true, "Showcase Lead"),
    )
    .map_err(|err| err.to_string())?;
    let mono_path = tmp_root.join("showcase-mono.s3m");
    fs::write(
        &mono_path,
        s3m::build_showcase_s3m("Showcase Mono", 0x1320, 8, false, "Chip Square"),
    )
    .map_err(|err| err.to_string())?;
    let pat256_path = tmp_root.join("crafted-256-rows.xm");
    fs::write(&pat256_path, build_xm("Pattern256", 256, 6, 125)).map_err(|err| err.to_string())?;
    let short_path = tmp_root.join("crafted-short.xm");
    fs::write(&short_path, build_xm("ShortEnd", 4, 1, 250)).map_err(|err| err.to_string())?;
    let corrupt_path = tmp_root.join("corrupt-module.xm");
    fs::write(&corrupt_path, b"THIS_IS_NOT_A_TRACKER_MODULE_HEADER_0000")
        .map_err(|err| err.to_string())?;
    let export_dest = tmp_root.join("exported-at-60.wav");
    let two_song_path = tmp_root.join("two-songs.xm");
    fs::write(&two_song_path, build_two_song_xm()).map_err(|err| err.to_string())?;

    let cfg = AudioStreamConfig {
        sample_rate: 48_000,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let (audio_out, driver) = RecordingAudioOutput::new_manual(cfg);
    let stub_dialog = StubFileDialog::default();
    let io_hooks = IoDelayHooks::default();
    let build_delay_ms = Arc::new(AtomicU64::new(0));
    let build_delay_entered = Arc::new(AtomicBool::new(false));
    let build_delay_hook_ms = Arc::clone(&build_delay_ms);
    let build_delay_hook_flag = Arc::clone(&build_delay_entered);

    let mpris_bus_name = format!("org.mpris.MediaPlayer2.lt_walk_{}", std::process::id());
    let summary_slot: Arc<Mutex<Option<Result<String, String>>>> = Arc::new(Mutex::new(None));
    let summary_cb = Arc::clone(&summary_slot);

    let dialog_for_walk = stub_dialog.clone();
    let hooks_for_walk = io_hooks.clone();
    let build_ms_for_walk = Arc::clone(&build_delay_ms);
    let build_flag_for_walk = Arc::clone(&build_delay_entered);
    let shot_dir_walk = screenshot_dir.clone();
    let persist_dir_walk = persist_dir.clone();
    let tmp_root_walk = tmp_root.clone();
    let mpris_name_walk = mpris_bus_name.clone();
    let stereo_walk = stereo_path.clone();

    let mut ports = DesktopPorts::production();
    ports.audio_output = Box::new(audio_out);
    ports.state_store = Arc::new(OsStateStore::in_base_dir(persist_dir.clone()));
    ports.file_dialog = Some(Box::new(stub_dialog));
    ports.mpris_bus_name = mpris_bus_name;
    ports.io_hooks = io_hooks;
    ports.transport_build_delay = Some(Box::new(move |_id| {
        let ms = build_delay_hook_ms.load(Ordering::Acquire);
        if ms > 0 {
            build_delay_hook_flag.store(true, Ordering::Release);
            thread::sleep(Duration::from_millis(ms));
        }
    }));
    ports.application_id = format!("io.github.lehonti.LightTracker.Walk{}", std::process::id());
    ports.application_flags = gio::ApplicationFlags::NON_UNIQUE;
    ports.cli_args = vec![String::from("lighttracker-gtk")];

    ports.on_window_ready = Some(Box::new(move |handle: WindowProbeHandle| {
        glib::MainContext::default().spawn_local(async move {
            let walk_res: Result<String, String> = (async {
                let mut visited_screens: Vec<&'static str> = Vec::new();
                wait_ticks(&handle.tick_count, 5).await;
                manual_page_names_every_key()?;

                wait_screen(&handle.stack, "empty", Duration::from_secs(5)).await?;
                visited_screens.push("empty");
                let adj = handle.stereo_scale.adjustment();
                let stereo_range_matches_engine = adj.lower().to_bits()
                    == STEREO_SEPARATION_LEAST.to_bits()
                    && adj.upper().to_bits() == STEREO_SEPARATION_MOST.to_bits()
                    && handle.stereo_scale.value().to_bits()
                        == STEREO_SEPARATION_NEUTRAL.to_bits()
                    && gtk4::test_accessible_has_role(
                        &handle.stereo_scale,
                        gtk4::AccessibleRole::Slider,
                    )
                    && gtk4::test_accessible_has_property(
                        &handle.stereo_scale,
                        gtk4::AccessibleProperty::Label,
                    );
                let unexpected_threads = read_unexpected_threads()?;
                let all_gestures_action_backed = verify_all_gestures_action_backed(&handle.window);
                let _ = capture_widget_png(&handle.window, &shot_dir_walk.join("01-empty.png"))?;

                hooks_for_walk.parse_delay_ms.store(500, Ordering::Release);
                dialog_for_walk.push_open_files(vec![stereo_walk.clone(), mono_path.clone()]);
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::OpenFiles), None);
                wait_screen(&handle.stack, "loading", Duration::from_secs(5)).await?;
                visited_screens.push("loading");
                let ticks_start = handle.tick_count.load(Ordering::Relaxed);
                wait_ticks(&handle.tick_count, 3).await;
                let _ = capture_widget_png(&handle.window, &shot_dir_walk.join("02-loading.png"))?;
                let updates_before = handle.update_count.load(Ordering::Relaxed);
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::CycleRepeat), None);
                let mut parse_action_handled = false;
                let t0 = Instant::now();
                while handle.stack.visible_child_name().as_deref() == Some("loading")
                    && t0.elapsed() < Duration::from_secs(5)
                {
                    if handle.update_count.load(Ordering::Relaxed) > updates_before {
                        parse_action_handled = true;
                    }
                    glib::timeout_future(Duration::from_millis(12)).await;
                }
                let parse_ticks = handle
                    .tick_count
                    .load(Ordering::Relaxed)
                    .saturating_sub(ticks_start);
                hooks_for_walk.parse_delay_ms.store(0, Ordering::Release);

                wait_screen(&handle.stack, "ready", Duration::from_secs(10)).await?;
                visited_screens.push("ready");
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::SetRepeat), Some(&"off".to_variant()));
                wait_ticks(&handle.tick_count, 4).await;
                let _ = capture_widget_png(&handle.window, &shot_dir_walk.join("03-cued.png"))?;

                let stereo_bytes = fs::read(&stereo_walk).map_err(|err| err.to_string())?;
                let stereo_song = Song::open(&stereo_bytes).map_err(|err| err.to_string())?;
                let first_pat = usize::from(*stereo_song.module().orders().first().unwrap_or(&0));
                let mut pattern_words_match = handle.pattern_store.n_items() > 0;
                let mut saw_non_blank_note = false;
                for row in 0..8_u32.min(handle.pattern_store.n_items()) {
                    let row_usize = usize::try_from(row).unwrap_or(0);
                    let Some(expected) =
                        independent_engine_row_text(&stereo_song, first_pat, row_usize)
                    else {
                        pattern_words_match = false;
                        break;
                    };
                    if expected.contains("C-3") || expected.contains("A04") {
                        saw_non_blank_note = true;
                    }
                    let rendered = find_rendered_pattern_row_text(&handle.pattern_list_view, row);
                    if rendered.as_deref() != Some(expected.as_str()) {
                        pattern_words_match = false;
                    }
                }
                if !saw_non_blank_note {
                    pattern_words_match = false;
                }

                hooks_for_walk
                    .measure_delay_ms
                    .store(500, Ordering::Release);
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::CueTrack), Some(&2_u64.to_variant()));
                wait_screen(&handle.stack, "loading", Duration::from_secs(5)).await?;
                let m_ticks_start = handle.tick_count.load(Ordering::Relaxed);
                let m_upd_before = handle.update_count.load(Ordering::Relaxed);
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::CycleRepeat), None);
                let mut measure_action_handled = false;
                let t1 = Instant::now();
                while handle.stack.visible_child_name().as_deref() == Some("loading")
                    && t1.elapsed() < Duration::from_secs(5)
                {
                    if handle.update_count.load(Ordering::Relaxed) > m_upd_before {
                        measure_action_handled = true;
                    }
                    glib::timeout_future(Duration::from_millis(12)).await;
                }
                let measure_ticks = handle
                    .tick_count
                    .load(Ordering::Relaxed)
                    .saturating_sub(m_ticks_start);
                hooks_for_walk.measure_delay_ms.store(0, Ordering::Release);
                wait_screen(&handle.stack, "ready", Duration::from_secs(5)).await?;

                build_flag_for_walk.store(false, Ordering::Release);
                build_ms_for_walk.store(500, Ordering::Release);
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::CueTrack), Some(&1_u64.to_variant()));
                let wait_enter = Instant::now();
                while !build_flag_for_walk.load(Ordering::Acquire)
                    && wait_enter.elapsed() < Duration::from_secs(5)
                {
                    glib::timeout_future(Duration::from_millis(8)).await;
                }
                if !build_flag_for_walk.load(Ordering::Acquire) {
                    return Err(String::from(
                        "timed out waiting for transport engine build delay hook",
                    ));
                }
                let b_ticks_start = handle.tick_count.load(Ordering::Relaxed);
                let b_upd_before = handle.update_count.load(Ordering::Relaxed);
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::SetRepeat), Some(&"off".to_variant()));
                let mut build_action_handled = false;
                let t2 = Instant::now();
                while t2.elapsed() < Duration::from_millis(520) {
                    if handle.update_count.load(Ordering::Relaxed) > b_upd_before {
                        build_action_handled = true;
                    }
                    glib::timeout_future(Duration::from_millis(12)).await;
                }
                let build_ticks = handle
                    .tick_count
                    .load(Ordering::Relaxed)
                    .saturating_sub(b_ticks_start);
                build_ms_for_walk.store(0, Ordering::Release);
                wait_ticks(&handle.tick_count, 3).await;

                dialog_for_walk.push_open_files(vec![pat256_path.clone()]);
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::OpenFiles), None);
                let wait_pl = Instant::now();
                while handle.playlist_store.n_items() < 3
                    && wait_pl.elapsed() < Duration::from_secs(5)
                {
                    glib::timeout_future(Duration::from_millis(12)).await;
                }
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::CueTrack), Some(&3_u64.to_variant()));
                let wait_256 = Instant::now();
                while handle.pattern_store.n_items() != 256
                    && wait_256.elapsed() < Duration::from_secs(5)
                {
                    glib::timeout_future(Duration::from_millis(12)).await;
                }
                if handle.pattern_store.n_items() != 256 {
                    return Err(format!(
                        "expected 256 pattern rows loaded, got {}",
                        handle.pattern_store.n_items()
                    ));
                }
                wait_ticks(&handle.tick_count, 5).await;
                let pattern_256_bound = handle.pattern_live_bound.load(Ordering::Relaxed);
                let _ = driver.pump_f32_frames(128);
                handle.request_tick_poll();
                wait_ticks(&handle.tick_count, 3).await;
                let binds_before_cursor = handle.pattern_bind_calls.load(Ordering::Relaxed);
                for r in 1_u32..=8_u32 {
                    let _ = handle.window.activate_action(
                        detailed_name(ActionId::SeekOrderRow),
                        Some(&(0_u32, r).to_variant()),
                    );
                    glib::timeout_future(Duration::from_millis(16)).await;
                    let _ = driver.pump_f32_frames(128);
                    handle.request_tick_poll();
                    wait_ticks(&handle.tick_count, 2).await;
                }
                if !is_pattern_row_highlighted(&handle.pattern_list_view, 8)
                    || is_pattern_row_highlighted(&handle.pattern_list_view, 0)
                {
                    return Err(String::from(
                        "SeekOrderRow(0, 8) did not move .pattern-row-active highlight to pat-row-8",
                    ));
                }
                let cursor_rebinds = handle
                    .pattern_bind_calls
                    .load(Ordering::Relaxed)
                    .saturating_sub(binds_before_cursor);

                let (opened_width, opened_height) = OPENING_SIZE;
                if (handle.window.width(), handle.window.height()) != OPENING_SIZE {
                    return Err(format!(
                        "the ready screen holds the window at {} x {} px, not the {opened_width} x {opened_height} px it opens at",
                        handle.window.width(),
                        handle.window.height()
                    ));
                }
                let mut follow_misses = Vec::new();
                for height in [opened_height, 420] {
                    handle.window.set_default_size(opened_width, height);
                    let resized = Instant::now();
                    while handle.window.height() != height && resized.elapsed() < Duration::from_secs(2) {
                        glib::timeout_future(Duration::from_millis(12)).await;
                    }
                    for r in [10_u32, 30, 64, 200, 255, 12, 0] {
                        let _ = handle.window.activate_action(
                            detailed_name(ActionId::SeekOrderRow),
                            Some(&(0_u32, r).to_variant()),
                        );
                        settle(&driver, &handle).await;
                        let in_view = active_row_in_view(&handle.pattern_list_view);
                        let self_scroll = pattern_self_scroll(&handle.pattern_list_view);
                        if in_view != Some(true) || self_scroll.is_none_or(|px| px > 0.0) {
                            follow_misses.push(format!(
                                "{height} px window ({} px list), row {r}: in view {in_view:?}, list scrolled {self_scroll:?}",
                                handle.pattern_list_view.height()
                            ));
                        }
                    }
                }
                handle.window.set_default_size(opened_width, opened_height);
                let restored = Instant::now();
                while handle.window.height() != opened_height && restored.elapsed() < Duration::from_secs(2) {
                    glib::timeout_future(Duration::from_millis(12)).await;
                }
                if !follow_misses.is_empty() {
                    return Err(format!(
                        "the pattern list lost the playing row: {}",
                        follow_misses.join("; ")
                    ));
                }

                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::CueTrack), Some(&1_u64.to_variant()));
                wait_screen(&handle.stack, "ready", Duration::from_secs(5)).await?;
                for _ in 0..20 {
                    let _ = driver.pump_f32_frames(128);
                    handle.request_tick_poll();
                    glib::timeout_future(Duration::from_millis(12)).await;
                }
                // Mute channel 0 so 04-playing.png shows the muted channel state.
                let _ = handle.window.activate_action(
                    detailed_name(ActionId::ToggleChannelMute),
                    Some(&0_u32.to_variant()),
                );
                wait_ticks(&handle.tick_count, 2).await;

                let mut mpris_delivered: Vec<&'static str> = Vec::new();
                if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
                    let _ = run_command_off_main(
                        String::from("gdbus"),
                        vec![
                            String::from("call"),
                            String::from("--session"),
                            String::from("--dest"),
                            mpris_name_walk.clone(),
                            String::from("--object-path"),
                            String::from("/org/mpris/MediaPlayer2"),
                            String::from("--method"),
                            String::from("org.mpris.MediaPlayer2.Player.Play"),
                        ],
                    )
                    .await?;
                    wait_ticks(&handle.tick_count, 3).await;
                    let play_status = get_mpris_property(&mpris_name_walk, "PlaybackStatus").await?;
                    if !play_status.contains("Playing") {
                        return Err(format!("MPRIS2 Play did not reach Playing: {play_status}"));
                    }
                    mpris_delivered.push("Play");
                } else {
                    let _ = handle
                        .window
                        .activate_action(detailed_name(ActionId::Play), None);
                }
                let mut mpris_play_audible = false;
                for _ in 0..48 {
                    if let Ok(chunk) = driver.pump_f32_frames(256)
                        && chunk.iter().any(|&s| s.abs() > 1e-6)
                    {
                        mpris_play_audible = true;
                    }
                    handle.request_tick_poll();
                    glib::timeout_future(Duration::from_millis(8)).await;
                }
                if !mpris_play_audible {
                    return Err(String::from("MPRIS2 Play produced no audible audio frames"));
                }
                wait_ticks(&handle.tick_count, 4).await;
                let _ = capture_widget_png(&handle.window, &shot_dir_walk.join("04-playing.png"))?;

                if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
                    let _ = run_command_off_main(
                        String::from("gdbus"),
                        vec![
                            String::from("call"),
                            String::from("--session"),
                            String::from("--dest"),
                            mpris_name_walk.clone(),
                            String::from("--object-path"),
                            String::from("/org/mpris/MediaPlayer2"),
                            String::from("--method"),
                            String::from("org.mpris.MediaPlayer2.Player.Pause"),
                        ],
                    )
                    .await?;
                    wait_ticks(&handle.tick_count, 3).await;
                    let pause_status =
                        get_mpris_property(&mpris_name_walk, "PlaybackStatus").await?;
                    if !pause_status.contains("Paused") {
                        return Err(format!("MPRIS2 Pause did not reach Paused: {pause_status}"));
                    }
                    mpris_delivered.push("Pause");
                } else {
                    let _ = handle
                        .window
                        .activate_action(detailed_name(ActionId::Pause), None);
                }
                let _ = driver.pump_f32_frames(128);
                handle.request_tick_poll();
                wait_ticks(&handle.tick_count, 4).await;
                let _ = capture_widget_png(&handle.window, &shot_dir_walk.join("05-paused.png"))?;

                if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
                    let meta_before = get_mpris_property(&mpris_name_walk, "Metadata").await?;
                    let _ = run_command_off_main(
                        String::from("gdbus"),
                        vec![
                            String::from("call"),
                            String::from("--session"),
                            String::from("--dest"),
                            mpris_name_walk.clone(),
                            String::from("--object-path"),
                            String::from("/org/mpris/MediaPlayer2"),
                            String::from("--method"),
                            String::from("org.mpris.MediaPlayer2.Player.Next"),
                        ],
                    )
                    .await?;
                    let next_wait = Instant::now();
                    let mut meta_changed = false;
                    while next_wait.elapsed() < Duration::from_secs(5) {
                        wait_ticks(&handle.tick_count, 2).await;
                        let meta_after = get_mpris_property(&mpris_name_walk, "Metadata").await?;
                        if meta_after != meta_before
                            && !meta_after.contains("'Showcase Stereo'")
                            && meta_after.contains("xesam:title")
                        {
                            meta_changed = true;
                            break;
                        }
                    }
                    if !meta_changed {
                        return Err(format!(
                            "MPRIS2 Next did not advance track metadata (before={meta_before})"
                        ));
                    }
                    mpris_delivered.push("Next");
                    wait_ticks(&handle.tick_count, 4).await;
                }

                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::ClearPlaylist), None);
                wait_screen(&handle.stack, "empty", Duration::from_secs(5)).await?;
                dialog_for_walk.push_open_files(vec![short_path.clone()]);
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::OpenFiles), None);
                wait_screen(&handle.stack, "ready", Duration::from_secs(5)).await?;
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::Play), None);
                for _ in 0..80 {
                    let _ = driver.pump_f32_frames(512);
                    handle.request_tick_poll();
                    glib::timeout_future(Duration::from_millis(8)).await;
                }
                wait_ticks(&handle.tick_count, 4).await;
                let _ = capture_widget_png(&handle.window, &shot_dir_walk.join("06-ended.png"))?;

                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::ClearPlaylist), None);
                wait_screen(&handle.stack, "empty", Duration::from_secs(5)).await?;
                dialog_for_walk.push_open_files(vec![corrupt_path.clone()]);
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::OpenFiles), None);
                wait_screen(&handle.stack, "failed", Duration::from_secs(5)).await?;
                visited_screens.push("failed");
                wait_ticks(&handle.tick_count, 4).await;
                let _ = capture_widget_png(&handle.window, &shot_dir_walk.join("07-failed.png"))?;

                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::ClearPlaylist), None);
                wait_screen(&handle.stack, "empty", Duration::from_secs(5)).await?;
                dialog_for_walk.push_open_files(vec![two_song_path.clone()]);
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::OpenFiles), None);
                wait_screen(&handle.stack, "ready", Duration::from_secs(5)).await?;
                wait_ticks(&handle.tick_count, 3).await;
                let first_song_shown = handle.subsong_switcher.is_visible()
                    && handle.subsong_label.text() == "Song 1 of 2";
                let next_accels = handle
                    .app
                    .accels_for_action(detailed_name(ActionId::NextSubsong));
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::NextSubsong), None);
                let song_wait = Instant::now();
                while handle.subsong_label.text() != "Song 2 of 2"
                    && song_wait.elapsed() < Duration::from_secs(5)
                {
                    glib::timeout_future(Duration::from_millis(16)).await;
                }
                wait_screen(&handle.stack, "ready", Duration::from_secs(5)).await?;
                wait_ticks(&handle.tick_count, 3).await;
                let subsong_walk = first_song_shown
                    && next_accels.iter().any(|accel| accel.as_str() == "period")
                    && handle.subsong_label.text() == "Song 2 of 2";

                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::ClearPlaylist), None);
                wait_screen(&handle.stack, "empty", Duration::from_secs(5)).await?;
                dialog_for_walk.push_open_files(vec![stereo_walk.clone()]);
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::OpenFiles), None);
                wait_screen(&handle.stack, "ready", Duration::from_secs(5)).await?;
                wait_ticks(&handle.tick_count, 3).await;
                let subsong_walk = subsong_walk && !handle.subsong_switcher.is_visible();

                let t_toggles = handle
                    .app
                    .accels_for_action(detailed_name(ActionId::ToggleSongText))
                    .iter()
                    .any(|accel| accel.as_str() == "t");
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::ToggleSongText), None);
                let text_wait = Instant::now();
                while !handle.song_text_window.is_visible()
                    && text_wait.elapsed() < Duration::from_secs(5)
                {
                    glib::timeout_future(Duration::from_millis(16)).await;
                }
                wait_ticks(&handle.tick_count, 3).await;
                let buffer = handle.song_text_view.buffer();
                let written = buffer
                    .text(&buffer.start_iter(), &buffer.end_iter(), false)
                    .to_string();
                let (text_role, text_read) = query_atspi_song_text().await?;
                let text_shown = handle.song_text_window.is_visible()
                    && handle.song_text_origin.text()
                        == "Scream Tracker 3 module, saved by Imago Orpheus 1.00"
                    && written.contains("01 Showcase Lead")
                    && text_role == "text box"
                    && text_read.contains("Showcase Lead");
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::ToggleSongText), None);
                wait_ticks(&handle.tick_count, 3).await;
                let song_text_walk =
                    t_toggles && text_shown && !handle.song_text_window.is_visible();

                let strip_buttons = order_buttons(&handle.order_row);
                let first_built = strip_buttons.first().cloned();
                let built = strip_buttons.len() == 42 && marked_orders(&strip_buttons) == [0];
                let order_scroll = handle.order_scroller.hadjustment();
                let order_step = |id: ActionId, target: Option<glib::Variant>| {
                    let _ = handle.window.activate_action(detailed_name(id), target.as_ref());
                };
                order_step(ActionId::SeekOrderRow, Some((30_u32, 0_u32).to_variant()));
                settle(&driver, &handle).await;
                let followed = marked_orders(&order_buttons(&handle.order_row)) == [30]
                    && wholly_in_view(&handle.order_row, 30, &order_scroll)
                    && order_scroll.value() > 0.0;
                order_step(ActionId::NextOrder, None);
                settle(&driver, &handle).await;
                let stepped_on = marked_orders(&order_buttons(&handle.order_row)) == [31];
                order_step(ActionId::PreviousOrder, None);
                settle(&driver, &handle).await;
                order_step(ActionId::PreviousOrder, None);
                settle(&driver, &handle).await;
                let stepped_back = marked_orders(&order_buttons(&handle.order_row)) == [29];
                let strip_arrows = handle
                    .order_scroller
                    .parent()
                    .map(|strip| (strip.first_child(), strip.last_child()));
                let Some((Some(earlier), Some(later))) = strip_arrows else {
                    return Err(String::from("the order strip lacks its arrows"));
                };
                let (mut pages_back, mut whole_first) = (0_usize, true);
                while earlier.is_sensitive() && pages_back < 10 {
                    let before = order_scroll.value();
                    order_step(ActionId::OrdersEarlier, None);
                    wait_ticks(&handle.tick_count, 2).await;
                    if order_scroll.value() >= before {
                        break;
                    }
                    whole_first &=
                        first_whole_starts_view(&handle.order_row, &order_scroll).is_some();
                    pages_back = pages_back.saturating_add(1);
                }
                let paged_back = pages_back >= 1
                    && whole_first
                    && order_scroll.value() <= 0.5
                    && !earlier.is_sensitive();
                let at_start = order_scroll.value();
                order_step(ActionId::SeekOrderRow, Some((40_u32, 0_u32).to_variant()));
                settle(&driver, &handle).await;
                let rested = marked_orders(&order_buttons(&handle.order_row)) == [40]
                    && (order_scroll.value() - at_start).abs() < 0.5;
                let mut pages_on = 0_usize;
                while later.is_sensitive() && pages_on < 10 {
                    let before = order_scroll.value();
                    order_step(ActionId::OrdersLater, None);
                    wait_ticks(&handle.tick_count, 2).await;
                    if order_scroll.value() <= before {
                        break;
                    }
                    pages_on = pages_on.saturating_add(1);
                }
                let paged_on = pages_on >= 1
                    && !later.is_sensitive()
                    && wholly_in_view(&handle.order_row, 41, &order_scroll);
                let pressed = order_buttons(&handle.order_row)
                    .get(35)
                    .and_then(|button| button.clone().downcast::<gtk4::Button>().ok());
                if let Some(ref button) = pressed {
                    button.emit_clicked();
                }
                settle(&driver, &handle).await;
                let named = pressed
                    .and_then(|button| button.tooltip_text())
                    .is_some_and(|tip| tip.starts_with("Order 23 · pattern "));
                let after = order_buttons(&handle.order_row);
                let clicks_keep_focus_out = !after.is_empty()
                    && after.iter().all(|button| !button.gets_focus_on_click());
                let order_strip_walk = built
                    && clicks_keep_focus_out
                    && followed
                    && stepped_on
                    && stepped_back
                    && paged_back
                    && rested
                    && paged_on
                    && named
                    && marked_orders(&after) == [35]
                    && after.first().cloned() == first_built;
                if !order_strip_walk {
                    return Err(format!(
                        "order strip: built={built} clicks_keep_focus_out={clicks_keep_focus_out} followed={followed} on={stepped_on} back={stepped_back} paged_back={paged_back} rested={rested} paged_on={paged_on} named={named} marked={:?}",
                        marked_orders(&after)
                    ));
                }

                let toggles = channel_toggles(&handle.channel_bar);
                let aligned_at_start = header_misalignment(
                    &handle.pattern_scroller,
                    &handle.pattern_list_view,
                    &handle.channel_bar,
                );
                let first_x_at_start = toggles
                    .first()
                    .and_then(|toggle| toggle.compute_bounds(&handle.pattern_scroller))
                    .map(|b| f64::from(b.x()));
                let rows_scroll = handle.pattern_scroller.hadjustment();
                let scroll_range = rows_scroll.upper() - rows_scroll.page_size();
                let scrollable = scroll_range > 100.0;
                let mid_scroll = (scroll_range / 2.0).max(0.0);
                rows_scroll.set_value(mid_scroll);
                wait_ticks(&handle.tick_count, 3).await;
                let aligned_scrolled = header_misalignment(
                    &handle.pattern_scroller,
                    &handle.pattern_list_view,
                    &handle.channel_bar,
                );
                let first_x_scrolled = toggles
                    .first()
                    .and_then(|toggle| toggle.compute_bounds(&handle.pattern_scroller))
                    .map(|b| f64::from(b.x()));
                let header_scrolled_with_rows = match (first_x_at_start, first_x_scrolled) {
                    (Some(x0), Some(x1)) => ((x0 - x1) - mid_scroll).abs() <= 1.0,
                    _ => false,
                };
                rows_scroll.set_value(scroll_range.max(0.0));
                wait_ticks(&handle.tick_count, 3).await;
                let aligned_at_end = header_misalignment(
                    &handle.pattern_scroller,
                    &handle.pattern_list_view,
                    &handle.channel_bar,
                );
                let widths_before: Vec<i32> = toggles.iter().map(WidgetExt::width).collect();
                let _ = handle.window.activate_action(
                    detailed_name(ActionId::ToggleChannelMute),
                    Some(&0_u32.to_variant()),
                );
                settle(&driver, &handle).await;
                let widths_after: Vec<i32> = toggles.iter().map(WidgetExt::width).collect();
                let aligned_muted = header_misalignment(
                    &handle.pattern_scroller,
                    &handle.pattern_list_view,
                    &handle.channel_bar,
                );
                let muted_first = toggles.first().is_some_and(|toggle| toggle.is_active());
                let _ = handle.window.activate_action(
                    detailed_name(ActionId::ToggleChannelMute),
                    Some(&0_u32.to_variant()),
                );
                settle(&driver, &handle).await;
                rows_scroll.set_value(0.0);
                let header_walk = toggles.len() >= 4
                    && scrollable
                    && header_scrolled_with_rows
                    && aligned_at_start.is_some_and(|off| off <= 0.5)
                    && aligned_scrolled.is_some_and(|off| off <= 0.5)
                    && aligned_at_end.is_some_and(|off| off <= 0.5)
                    && aligned_muted.is_some_and(|off| off <= 0.5)
                    && muted_first
                    && widths_before == widths_after;
                if !header_walk {
                    let first_columns: Vec<(f64, f64, f64, f64)> = header_columns(
                        &handle.pattern_scroller,
                        &handle.pattern_list_view,
                        &handle.channel_bar,
                    )
                    .unwrap_or_default()
                    .into_iter()
                    .take(4)
                    .collect();
                    return Err(format!(
                        "channel header: toggles={} scrollable={scrollable} header_scrolled={header_scrolled_with_rows} start={aligned_at_start:?} scrolled={aligned_scrolled:?} end={aligned_at_end:?} muted_err={aligned_muted:?} muted={muted_first} widths {widths_before:?} -> {widths_after:?}; first (cell_l, cell_r, hdr_l, hdr_r): {first_columns:?}",
                        toggles.len()
                    ));
                }

                let _ = handle.stereo_scale.grab_focus();
                wait_ticks(&handle.tick_count, 2).await;
                for _ in 0..2 {
                    handle.stereo_scale.emit_by_name::<()>(
                        "move-slider",
                        &[&gtk4::ScrollType::PageBackward],
                    );
                    wait_ticks(&handle.tick_count, 2).await;
                }
                wait_ticks(&handle.tick_count, 4).await;

                let (atspi_name, atspi_role, atspi_cur, atspi_min, atspi_max) =
                    query_atspi_stereo_slider().await?;
                let atspi_range_matches = atspi_min.to_bits() == STEREO_SEPARATION_LEAST.to_bits()
                    && atspi_max.to_bits() == STEREO_SEPARATION_MOST.to_bits();

                let choices = &handle.interpolation_choices;
                let starts_default = pressed_modes(choices) == [INTERPOLATION_DEFAULT];
                let i_cycles = handle
                    .app
                    .accels_for_action(detailed_name(ActionId::CycleInterpolation))
                    .iter()
                    .any(|accel| accel.as_str() == "i");
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::CycleInterpolation), None);
                wait_ticks(&handle.tick_count, 3).await;
                let cycled_to_cubic = pressed_modes(choices) == [InterpolationMode::Cubic];
                if let Some((_, nearest)) = choices
                    .iter()
                    .find(|(mode, _)| *mode == InterpolationMode::None)
                {
                    nearest.set_active(true);
                }
                wait_ticks(&handle.tick_count, 3).await;
                let pressed_nearest = pressed_modes(choices) == [InterpolationMode::None];
                let _ = handle.window.activate_action(
                    detailed_name(ActionId::SetInterpolation),
                    Some(&InterpolationMode::Cubic.name().to_variant()),
                );
                wait_ticks(&handle.tick_count, 3).await;
                let chose_cubic = pressed_modes(choices) == [InterpolationMode::Cubic];
                let toggle = |mode: InterpolationMode| {
                    choices
                        .iter()
                        .find(|(listed, _)| *listed == mode)
                        .map(|(_, button)| button.clone())
                };
                let mut arrows_choose = true;
                for (from, key, to) in [
                    (InterpolationMode::Cubic, gdk::Key::Left, InterpolationMode::Linear),
                    (InterpolationMode::None, gdk::Key::Left, InterpolationMode::Cubic),
                    (InterpolationMode::Cubic, gdk::Key::Right, InterpolationMode::None),
                ] {
                    let Some(focused) = toggle(from) else {
                        arrows_choose = false;
                        break;
                    };
                    focused.set_active(true);
                    focused.grab_focus();
                    wait_ticks(&handle.tick_count, 2).await;
                    let window_took_it = key_controllers(&handle.window)
                        .iter()
                        .filter(|keys| keys.propagation_phase() == gtk4::PropagationPhase::Capture)
                        .any(|keys| press_key(keys, key));
                    let group_chose = focused
                        .parent()
                        .is_some_and(|modes| key_controllers(&modes).iter().any(|keys| press_key(keys, key)));
                    wait_ticks(&handle.tick_count, 3).await;
                    let landed = pressed_modes(choices) == [to]
                        && toggle(to).is_some_and(|chosen| chosen.has_focus());
                    arrows_choose &= !window_took_it && group_chose && landed;
                }
                let _ = handle.window.activate_action(
                    detailed_name(ActionId::SetInterpolation),
                    Some(&InterpolationMode::Cubic.name().to_variant()),
                );
                wait_ticks(&handle.tick_count, 3).await;
                let interpolation_walk = starts_default
                    && i_cycles
                    && cycled_to_cubic
                    && pressed_nearest
                    && chose_cubic
                    && arrows_choose
                    && pressed_modes(choices) == [InterpolationMode::Cubic];
                if !interpolation_walk {
                    write_stderr(&format!(
                        "interpolation: default={starts_default} i={i_cycles} cycled={cycled_to_cubic} nearest={pressed_nearest} cubic={chose_cubic} arrows={arrows_choose}"
                    ));
                }

                let mod_filter_choices = &handle.mod_filter_choices;
                let mod_filter_default = pressed_modes(mod_filter_choices) == [MOD_FILTER_DEFAULT];
                let f_cycles = handle
                    .app
                    .accels_for_action(detailed_name(ActionId::CycleModFilter))
                    .iter()
                    .any(|accel| accel.as_str() == "f");
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::CycleModFilter), None);
                wait_ticks(&handle.tick_count, 3).await;
                let mod_filter_cycled = pressed_modes(mod_filter_choices) == [ModFilter::A500];
                if let Some((_, a1200_btn)) = mod_filter_choices
                    .iter()
                    .find(|(model, _)| *model == ModFilter::A1200)
                {
                    a1200_btn.set_active(true);
                }
                wait_ticks(&handle.tick_count, 3).await;
                let mod_filter_pressed = pressed_modes(mod_filter_choices) == [ModFilter::A1200];
                let mod_filter_toggle = |model: ModFilter| {
                    mod_filter_choices
                        .iter()
                        .find(|(listed, _)| *listed == model)
                        .map(|(_, button)| button.clone())
                };
                let mut mod_filter_arrows = true;
                for (from, key, to) in [
                    (ModFilter::A1200, gdk::Key::Left, ModFilter::A500),
                    (ModFilter::Off, gdk::Key::Left, ModFilter::A1200),
                    (ModFilter::A1200, gdk::Key::Right, ModFilter::Off),
                ] {
                    let Some(focused) = mod_filter_toggle(from) else {
                        mod_filter_arrows = false;
                        break;
                    };
                    focused.set_active(true);
                    focused.grab_focus();
                    wait_ticks(&handle.tick_count, 2).await;
                    let window_took_it = key_controllers(&handle.window)
                        .iter()
                        .filter(|keys| keys.propagation_phase() == gtk4::PropagationPhase::Capture)
                        .any(|keys| press_key(keys, key));
                    let group_chose = focused
                        .parent()
                        .is_some_and(|modes| key_controllers(&modes).iter().any(|keys| press_key(keys, key)));
                    wait_ticks(&handle.tick_count, 3).await;
                    let landed = pressed_modes(mod_filter_choices) == [to]
                        && mod_filter_toggle(to).is_some_and(|chosen| chosen.has_focus());
                    mod_filter_arrows &= !window_took_it && group_chose && landed;
                }
                let _ = handle.window.activate_action(
                    detailed_name(ActionId::SetModFilter),
                    Some(&ModFilter::A500.name().to_variant()),
                );
                wait_ticks(&handle.tick_count, 3).await;
                let mod_filter_walk = mod_filter_default
                    && f_cycles
                    && mod_filter_cycled
                    && mod_filter_pressed
                    && mod_filter_arrows
                    && pressed_modes(mod_filter_choices) == [ModFilter::A500];
                if !mod_filter_walk {
                    write_stderr(&format!(
                        "mod_filter: default={mod_filter_default} f={f_cycles} cycled={mod_filter_cycled} pressed={mod_filter_pressed} arrows={mod_filter_arrows}"
                    ));
                }

                let play_as_choices = &handle.play_as_choices;
                let play_as_default = pressed_modes(play_as_choices) == [PLAY_AS_DEFAULT];
                let c_cycles = handle
                    .app
                    .accels_for_action(detailed_name(ActionId::CyclePlayAs))
                    .iter()
                    .any(|accel| accel.as_str() == "c");
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::CyclePlayAs), None);
                wait_ticks(&handle.tick_count, 3).await;
                wait_screen(&handle.stack, "ready", Duration::from_secs(10)).await?;
                wait_ticks(&handle.tick_count, 3).await;
                let play_as_cycled = pressed_modes(play_as_choices) == [PlayAs::Openmpt];
                if let Some((_, tracker_btn)) = play_as_choices
                    .iter()
                    .find(|(mode, _)| *mode == PlayAs::Tracker)
                {
                    tracker_btn.set_active(true);
                }
                wait_ticks(&handle.tick_count, 3).await;
                wait_screen(&handle.stack, "ready", Duration::from_secs(10)).await?;
                wait_ticks(&handle.tick_count, 3).await;
                let play_as_pressed = pressed_modes(play_as_choices) == [PlayAs::Tracker];
                let play_as_toggle = |mode: PlayAs| {
                    play_as_choices
                        .iter()
                        .find(|(listed, _)| *listed == mode)
                        .map(|(_, button)| button.clone())
                };
                let mut play_as_arrows = true;
                for (from, key, to) in [
                    (PlayAs::Tracker, gdk::Key::Right, PlayAs::Openmpt),
                    (PlayAs::Openmpt, gdk::Key::Left, PlayAs::Tracker),
                    (PlayAs::Tracker, gdk::Key::Left, PlayAs::Openmpt),
                ] {
                    let Some(focused) = play_as_toggle(from) else {
                        play_as_arrows = false;
                        break;
                    };
                    focused.set_active(true);
                    focused.grab_focus();
                    wait_ticks(&handle.tick_count, 2).await;
                    wait_screen(&handle.stack, "ready", Duration::from_secs(10)).await?;
                    let window_took_it = key_controllers(&handle.window)
                        .iter()
                        .filter(|keys| keys.propagation_phase() == gtk4::PropagationPhase::Capture)
                        .any(|keys| press_key(keys, key));
                    let group_chose = focused
                        .parent()
                        .is_some_and(|modes| key_controllers(&modes).iter().any(|keys| press_key(keys, key)));
                    wait_ticks(&handle.tick_count, 3).await;
                    wait_screen(&handle.stack, "ready", Duration::from_secs(10)).await?;
                    wait_ticks(&handle.tick_count, 2).await;
                    let landed = pressed_modes(play_as_choices) == [to]
                        && play_as_toggle(to).is_some_and(|chosen| chosen.has_focus());
                    play_as_arrows &= !window_took_it && group_chose && landed;
                }
                let _ = handle.window.activate_action(
                    detailed_name(ActionId::SetPlayAs),
                    Some(&PlayAs::Openmpt.name().to_variant()),
                );
                wait_ticks(&handle.tick_count, 3).await;
                wait_screen(&handle.stack, "ready", Duration::from_secs(10)).await?;
                wait_ticks(&handle.tick_count, 3).await;
                let play_as_walk = play_as_default
                    && c_cycles
                    && play_as_cycled
                    && play_as_pressed
                    && play_as_arrows
                    && pressed_modes(play_as_choices) == [PlayAs::Openmpt];
                if !play_as_walk {
                    write_stderr(&format!(
                        "play_as: default={play_as_default} c={c_cycles} cycled={play_as_cycled} pressed={play_as_pressed} arrows={play_as_arrows}"
                    ));
                }

                hooks_for_walk
                    .export_block_delay_ms
                    .store(6, Ordering::Release);
                dialog_for_walk.push_save_wav(export_dest.clone());
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::Export), None);
                glib::timeout_future(Duration::from_millis(500)).await;
                wait_ticks(&handle.tick_count, 4).await;
                let _ = capture_settled_png(
                    &handle,
                    &shot_dir_walk.join("10-export-at-60.png"),
                )
                .await?;
                if (handle.window.width(), handle.window.height()) != OPENING_SIZE {
                    return Err(format!(
                        "the export banner holds the window at {} x {} px, not the {} x {} px it opens at",
                        handle.window.width(),
                        handle.window.height(),
                        OPENING_SIZE.0,
                        OPENING_SIZE.1
                    ));
                }
                hooks_for_walk
                    .export_block_delay_ms
                    .store(0, Ordering::Release);
                let exp_wait = Instant::now();
                while !export_dest.is_file() && exp_wait.elapsed() < Duration::from_secs(10) {
                    glib::timeout_future(Duration::from_millis(16)).await;
                }
                glib::timeout_future(Duration::from_millis(100)).await;
                wait_ticks(&handle.tick_count, 4).await;
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::DismissExport), None);
                wait_ticks(&handle.tick_count, 5).await;

                let mut export_format_walk = handle.export_formats.selected() == 0
                    && handle.export_button.label().as_deref() == Some("Export");
                let session_file = persist_dir_walk.join("lighttracker/session.json");
                for (index, key, magic) in [(1_u32, "flac", &b"fLaC"[..]), (2, "mp3", &[0xff_u8][..]), (3, "ogg", &b"OggS"[..])] {
                    handle.export_formats.set_selected(index);
                    wait_ticks(&handle.tick_count, 3).await;
                    let dest = tmp_root_walk.join(format!("exported.{key}"));
                    dialog_for_walk.push_save_wav(dest.clone());
                    let _ = handle.window.activate_action(detailed_name(ActionId::Export), None);
                    let wait = Instant::now();
                    while !dest.is_file() && wait.elapsed() < Duration::from_secs(300) {
                        glib::timeout_future(Duration::from_millis(50)).await;
                    }
                    glib::timeout_future(Duration::from_millis(100)).await;
                    wait_ticks(&handle.tick_count, 4).await;
                    let written = fs::read(&dest).unwrap_or_default();
                    let persisted = fs::read_to_string(&session_file).unwrap_or_default();
                    let chose = written.starts_with(magic)
                        && handle.export_formats.selected() == index
                        && persisted.contains(&format!(r#""export_format": "{key}""#));
                    if !chose {
                        write_stderr(&format!("export format {key}: {} bytes, starts {:?}, selected {}", written.len(), written.get(..4), handle.export_formats.selected()));
                    }
                    export_format_walk &= chose;
                    let _ = handle.window.activate_action(detailed_name(ActionId::DismissExport), None);
                    wait_ticks(&handle.tick_count, 3).await;
                }
                handle.export_formats.set_selected(0);
                wait_ticks(&handle.tick_count, 3).await;

                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::Play), None);
                for _ in 0..10 {
                    let _ = driver.pump_f32_frames(256);
                    handle.request_tick_poll();
                    glib::timeout_future(Duration::from_millis(10)).await;
                }
                let before_lost_updates = handle.update_count.load(Ordering::Relaxed);
                driver.fail_active_stream("simulated audio device disconnect");
                let lost_wait = Instant::now();
                while handle.update_count.load(Ordering::Relaxed) <= before_lost_updates
                    && lost_wait.elapsed() < Duration::from_secs(3)
                {
                    handle.request_tick_poll();
                    glib::timeout_future(Duration::from_millis(16)).await;
                }
                wait_ticks(&handle.tick_count, 4).await;
                let _ = capture_settled_png(
                    &handle,
                    &shot_dir_walk.join("09-output-lost.png"),
                )
                .await?;

                let session_file = persist_dir_walk.join("lighttracker/session.json");
                let sess_wait = Instant::now();
                while sess_wait.elapsed() < Duration::from_secs(5) {
                    if let Ok(raw) = fs::read_to_string(&session_file)
                        && raw.contains("60")
                        && raw.contains(r#""interpolation": "cubic""#)
                        && raw.contains(r#""mod_filter": "a500""#)
                        && raw.contains(r#""play_as": "openmpt""#)
                    {
                        break;
                    }
                    glib::timeout_future(Duration::from_millis(15)).await;
                }
                let saved_session_backup =
                    fs::read(&session_file).map_err(|err| format!("session.json missing: {err}"))?;

                let ten_k: Vec<PathBuf> = vec![stereo_walk.clone(); 10_000];
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::ClearPlaylist), None);
                wait_screen(&handle.stack, "empty", Duration::from_secs(5)).await?;
                dialog_for_walk.push_open_files(ten_k);
                let _ = handle
                    .window
                    .activate_action(detailed_name(ActionId::OpenFiles), None);
                let wait_10k = Instant::now();
                while handle.playlist_store.n_items() < 10_000
                    && wait_10k.elapsed() < Duration::from_secs(15)
                {
                    glib::timeout_future(Duration::from_millis(16)).await;
                }
                if handle.playlist_store.n_items() != 10_000 {
                    return Err(format!(
                        "expected 10,000 playlist entries loaded, got {}",
                        handle.playlist_store.n_items()
                    ));
                }
                wait_ticks(&handle.tick_count, 5).await;
                let playlist_10k_bound = handle.playlist_live_bound.load(Ordering::Relaxed);

                // Restore 1-track session before quitting so restart-verify doesn't load 10,000 tracks.
                fs::write(&session_file, saved_session_backup).map_err(|err| err.to_string())?;

                if !all_gestures_action_backed
                    || visited_screens != ["empty", "loading", "ready", "failed"]
                    || playlist_10k_bound == 0
                    || playlist_10k_bound > 64
                    || pattern_256_bound == 0
                    || pattern_256_bound > 64
                    || cursor_rebinds != 0
                    || !pattern_words_match
                    || parse_ticks < 10
                    || !parse_action_handled
                    || measure_ticks < 10
                    || !measure_action_handled
                    || build_ticks < 10
                    || !build_action_handled
                    || !unexpected_threads.is_empty()
                    || !stereo_range_matches_engine
                    || atspi_name != "Stereo separation"
                    || atspi_role != "slider"
                    || !atspi_range_matches
                    || atspi_cur.to_bits() != 60.0_f64.to_bits()
                    || !interpolation_walk
                    || !mod_filter_walk
                    || !play_as_walk
                    || !subsong_walk
                    || !song_text_walk
                    || !order_strip_walk
                    || !header_walk
                    || !export_format_walk
                    || (std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
                        && mpris_delivered != ["Play", "Pause", "Next"])
                {
                    return Err(format!(
                        "window walk invariant failed: actions={all_gestures_action_backed}, screens={visited_screens:?}, playlist10k={playlist_10k_bound}, pattern256={pattern_256_bound}, rebinds={cursor_rebinds}, words={pattern_words_match}, ticks=({parse_ticks},{measure_ticks},{build_ticks}), threads={unexpected_threads:?}, atspi=({atspi_name}/{atspi_role}/{atspi_cur}), interpolation=({starts_default},{i_cycles},{cycled_to_cubic},{pressed_nearest}), mod_filter={mod_filter_walk}, play_as={play_as_walk}, subsongs={subsong_walk}, song_text={song_text_walk}, mpris={mpris_delivered:?}"
                    ));
                }

                let screens_json: Vec<String> = visited_screens
                    .iter()
                    .map(|s| format!("\"{s}\""))
                    .collect();
                let threads_json: Vec<String> = unexpected_threads
                    .iter()
                    .map(|t| format!("\"{}\"", t.replace('"', "\\\"")))
                    .collect();
                let mpris_json: Vec<String> = mpris_delivered
                    .iter()
                    .map(|m| format!("\"{m}\""))
                    .collect();

                Ok(format!(
                    "\"stackScreensVisited\":[{}],\"allGesturesActionBacked\":{all_gestures_action_backed},\"playlist10kBoundRows\":{playlist_10k_bound},\"pattern256BoundRows\":{pattern_256_bound},\"patternCursorMoveRebinds\":{cursor_rebinds},\"patternWordsMatchEngine\":{pattern_words_match},\"delay500msParseTicks\":{parse_ticks},\"delay500msParseActionHandled\":{parse_action_handled},\"delay500msMeasureTicks\":{measure_ticks},\"delay500msMeasureActionHandled\":{measure_action_handled},\"delay500msBuildTicks\":{build_ticks},\"delay500msBuildActionHandled\":{build_action_handled},\"unexpectedRuntimeThreads\":[{}],\"stereoRangeMatchesEngine\":{stereo_range_matches_engine},\"atspiAccessibleName\":\"{}\",\"atspiAccessibleRole\":\"{}\",\"atspiRangeMatchesEngine\":{atspi_range_matches},\"atspiKeyboardAdjustedValue\":{atspi_cur:.0},\"interpolationWalk\":{interpolation_walk},\"modFilterWalk\":{mod_filter_walk},\"playAsWalk\":{play_as_walk},\"subsongWalk\":{subsong_walk},\"songTextWalk\":{song_text_walk},\"orderStripWalk\":{order_strip_walk},\"channelHeaderAligned\":{header_walk},\"exportFormatWalk\":{export_format_walk},\"mprisBusCommandsDelivered\":[{}]",
                    screens_json.join(","),
                    threads_json.join(","),
                    atspi_name.replace('"', "\\\""),
                    atspi_role.replace('"', "\\\""),
                    mpris_json.join(",")
                ))
            })
            .await;
            *summary_cb.lock().unwrap_or_else(PoisonError::into_inner) = Some(walk_res);
            handle.app.quit();
        });
    }));

    let _ = run_with_ports(ports);
    let partial_json = summary_slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .unwrap_or_else(|| Err(String::from("window walk callback did not execute")))?;

    let self_exe = std::env::current_exe().map_err(|err| err.to_string())?;
    let child_out = Command::new(&self_exe)
        .env("LIGHTTRACKER_GTK_MODE", "restart-verify")
        .env("LIGHTTRACKER_GTK_PERSIST_DIR", &persist_dir)
        .env("LIGHTTRACKER_GTK_SCREENSHOT_DIR", &screenshot_dir)
        .output()
        .map_err(|err| format!("failed to launch restart-verify child: {err}"))?;
    if !child_out.status.success() {
        return Err(format!(
            "restart-verify child exited {}: {}",
            child_out.status,
            String::from_utf8_lossy(&child_out.stderr)
        ));
    }
    let child_stdout = String::from_utf8_lossy(&child_out.stdout);
    let persisted_val: f64 = child_stdout
        .lines()
        .find_map(|l| l.strip_prefix("RESTART_STEREO_VALUE="))
        .ok_or_else(|| format!("missing RESTART_STEREO_VALUE in child stdout: {child_stdout}"))?
        .trim()
        .parse::<f64>()
        .map_err(|err| err.to_string())?;
    let persisted_interpolation = child_stdout
        .lines()
        .find_map(|l| l.strip_prefix("RESTART_INTERPOLATION="))
        .ok_or_else(|| format!("missing RESTART_INTERPOLATION in child stdout: {child_stdout}"))?
        .trim()
        .to_owned();
    let persisted_mod_filter = child_stdout
        .lines()
        .find_map(|l| l.strip_prefix("RESTART_MOD_FILTER="))
        .ok_or_else(|| format!("missing RESTART_MOD_FILTER in child stdout: {child_stdout}"))?
        .trim()
        .to_owned();
    let persisted_play_as = child_stdout
        .lines()
        .find_map(|l| l.strip_prefix("RESTART_PLAY_AS="))
        .ok_or_else(|| format!("missing RESTART_PLAY_AS in child stdout: {child_stdout}"))?
        .trim()
        .to_owned();

    let expected_shots = [
        "01-empty.png",
        "02-loading.png",
        "03-cued.png",
        "04-playing.png",
        "05-paused.png",
        "06-ended.png",
        "07-failed.png",
        "08-output-absent.png",
        "09-output-lost.png",
        "10-export-at-60.png",
    ];
    let mut captured = 0_usize;
    let mut all_valid_png = true;
    for name in expected_shots {
        let p = screenshot_dir.join(name);
        if let Ok(bytes) = fs::read(&p)
            && bytes.len() > 1024
            && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        {
            captured = captured.saturating_add(1);
        } else {
            all_valid_png = false;
        }
    }

    write_stdout(&format!(
        "GTK_WINDOW_WALK_SUMMARY={{{partial_json},\"persistedAcrossRestartValue\":{persisted_val:.0},\"interpolationPersistedAcrossRestart\":\"{persisted_interpolation}\",\"modFilterPersistedAcrossRestart\":\"{persisted_mod_filter}\",\"playAsPersistedAcrossRestart\":\"{persisted_play_as}\",\"screenshotsCaptured\":{captured},\"allScreenshotsNonBlankPng\":{all_valid_png}}}"
    ));

    let _ = fs::remove_dir_all(&tmp_root);
    if captured != 10
        || !all_valid_png
        || persisted_val.to_bits() != 60.0_f64.to_bits()
        || persisted_interpolation != InterpolationMode::Cubic.name()
        || persisted_mod_filter != ModFilter::A500.name()
        || persisted_play_as != PlayAs::Openmpt.name()
    {
        return Err(format!(
            "window walk invariant failed (captured={captured}, valid={all_valid_png}, persisted={persisted_val}, interpolation={persisted_interpolation}, amiga={persisted_mod_filter}, play_as={persisted_play_as})"
        ));
    }
    Ok(())
}

fn main() -> ExitCode {
    if std::env::var("LIGHTTRACKER_GTK_MODE").as_deref() == Ok("restart-verify") {
        let persist_dir = std::env::var_os("LIGHTTRACKER_GTK_PERSIST_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let shot_dir = std::env::var_os("LIGHTTRACKER_GTK_SCREENSHOT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        return match run_restart_verify_mode(&persist_dir, &shot_dir) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                write_stderr(&format!("restart-verify failed: {err}"));
                ExitCode::FAILURE
            }
        };
    }

    match run_full_walk() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            write_stderr(&format!("gtk_window_walk failed: {err}"));
            ExitCode::FAILURE
        }
    }
}
