use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use async_channel::Sender as AsyncSender;
use lighttracker_app::{
    ExportJobId, LoadFailure, LoadId, Message, PreparedSongFacts, SongOrder, SongPatternWords,
    SongText, StateStorePort, StoredSession,
};
use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{
    CELL_BYTES, CellField, CellWords, EngineView, InterpolationMode, ModFilter, PlayAs,
    PlaybackMode, Song, song_title,
};
use lighttracker_transport::song_pass_and_engine;

use crate::folder_scan::scan_paths_blocking;
use crate::song_render::{ExportedSong, export_blocking, read_bounded_bytes};
use crate::warning_words::warning_details;

const IO_QUEUE_CAPACITY: usize = 128;

/// Test-only delays injected on the `lt-io` worker thread.
#[derive(Debug, Clone, Default)]
pub struct IoDelayHooks {
    pub parse_delay_ms: Arc<AtomicU64>,
    pub measure_delay_ms: Arc<AtomicU64>,
    pub export_block_delay_ms: Arc<AtomicU64>,
}

#[derive(Debug)]
pub(crate) enum IoJob {
    ScanPaths {
        scan_epoch: u64,
        paths: Vec<PathBuf>,
    },
    PrepareSong {
        load_id: LoadId,
        path: PathBuf,
        sample_rate: u32,
        subsong: usize,
        play_as: PlayAs,
    },
    Export {
        job_id: ExportJobId,
        source_path: PathBuf,
        subsong: usize,
        dest_path: PathBuf,
        interpolation: InterpolationMode,
        mod_filter: ModFilter,
        play_as: PlayAs,
        format: ExportFormat,
        cancel: Arc<AtomicBool>,
    },
}

enum WorkerQueueItem {
    Job(IoJob),
    FlushPendingSession,
    Shutdown,
}

struct WorkerShared {
    pending_session: Mutex<Option<StoredSession>>,
    persist_queued: AtomicBool,
    latest_load_id: AtomicU64,
    shutdown: AtomicBool,
}

impl WorkerShared {
    const fn new() -> Self {
        Self {
            pending_session: Mutex::new(None),
            persist_queued: AtomicBool::new(false),
            latest_load_id: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
        }
    }
}

pub(crate) struct IoWorker {
    tx: SyncSender<WorkerQueueItem>,
    shared: Arc<WorkerShared>,
    join: Option<JoinHandle<()>>,
}

impl fmt::Debug for IoWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IoWorker")
            .field("running", &self.join.is_some())
            .finish_non_exhaustive()
    }
}

impl IoWorker {
    pub fn spawn(
        msg_tx: AsyncSender<Message>,
        state_store: Arc<dyn StateStorePort + Send + Sync>,
        hooks: IoDelayHooks,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel::<WorkerQueueItem>(IO_QUEUE_CAPACITY);
        let shared = Arc::new(WorkerShared::new());
        let loop_shared = Arc::clone(&shared);
        let join = thread::Builder::new()
            .name(String::from("lt-io"))
            .spawn(move || {
                run_io_loop(&rx, &msg_tx, state_store.as_ref(), &hooks, &loop_shared);
            })
            .map_err(|err| format!("failed to spawn lt-io thread: {err}"))?;
        Ok(Self {
            tx,
            shared,
            join: Some(join),
        })
    }

    // Coalesces saves into a latest-wins slot so rapid preference changes cannot fill the bounded queue.
    pub fn persist_session(&self, session: StoredSession) -> Result<(), String> {
        *self
            .shared
            .pending_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(session);
        if !self
            .shared
            .persist_queued
            .swap(true, AtomicOrdering::AcqRel)
        {
            let res = self.tx.try_send(WorkerQueueItem::FlushPendingSession);
            if res.is_err() {
                self.shared
                    .persist_queued
                    .store(false, AtomicOrdering::Release);
            }
            return map_try_send(res);
        }
        Ok(())
    }

    pub fn send(&self, job: IoJob) -> Result<(), String> {
        if let IoJob::PrepareSong { load_id, .. } = job {
            self.shared
                .latest_load_id
                .store(load_id.get(), AtomicOrdering::Release);
        }
        map_try_send(self.tx.try_send(WorkerQueueItem::Job(job)))
    }
}

fn map_try_send(res: Result<(), TrySendError<WorkerQueueItem>>) -> Result<(), String> {
    res.map_err(|err| match err {
        TrySendError::Full(_) => String::from("background I/O queue is full"),
        TrySendError::Disconnected(_) => String::from("background I/O worker is no longer running"),
    })
}

impl Drop for IoWorker {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, AtomicOrdering::Release);
        let _ = self.tx.try_send(WorkerQueueItem::Shutdown);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

fn format_cell_from_words(words: &CellWords, cell: &[u8]) -> String {
    let note_b = cell.get(CellField::Note.offset()).copied().unwrap_or(0);
    let inst_b = cell
        .get(CellField::Instrument.offset())
        .copied()
        .unwrap_or(0);
    let vol_b = cell.get(CellField::Volume.offset()).copied().unwrap_or(0);
    let eff_b = cell.get(CellField::Effect.offset()).copied().unwrap_or(0);
    let par_b = cell
        .get(CellField::Parameter.offset())
        .copied()
        .unwrap_or(0);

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
    format!("{note} {inst} {vol} {eff}")
}

#[must_use]
fn build_pattern_words(song: &Song, words: &CellWords) -> SongPatternWords {
    let module = song.module();
    let ch_count = usize::from(module.channels().get());
    let mut patterns = Vec::with_capacity(module.patterns().len());
    for pattern in module.patterns() {
        let rows = usize::from(pattern.rows().get());
        let cells = pattern.cells();
        let mut pat_rows = Vec::with_capacity(rows);
        for row in 0..rows {
            let mut row_cells = Vec::with_capacity(ch_count);
            for ch in 0..ch_count {
                let start = row
                    .saturating_mul(ch_count)
                    .saturating_add(ch)
                    .saturating_mul(CELL_BYTES);
                let end = start.saturating_add(CELL_BYTES);
                let slice = cells.get(start..end).unwrap_or(&[]);
                row_cells.push(format_cell_from_words(words, slice));
            }
            pat_rows.push(row_cells);
        }
        patterns.push(pat_rows);
    }
    SongPatternWords {
        empty_cell: format_cell_from_words(words, &[0; CELL_BYTES]),
        patterns,
    }
}

/// Loads, parses, measures (`subsong` 0-based; falls back to `0` if out of range), and extracts pattern words off Main.
///
/// # Errors
/// Returns [`LoadFailure`] on I/O failure, size cap exceeded, or invalid module bytes.
pub fn prepare_song_blocking(
    path: &Path,
    sample_rate: u32,
    subsong: usize,
    play_as: PlayAs,
    hooks: &IoDelayHooks,
) -> Result<Box<PreparedSongFacts>, LoadFailure> {
    let bytes = read_bounded_bytes(path)?;
    let parse_ms = hooks.parse_delay_ms.load(AtomicOrdering::Acquire);
    if parse_ms > 0 {
        thread::sleep(Duration::from_millis(parse_ms));
    }
    let song = Song::open_with(&bytes, play_as).map_err(LoadFailure::UnsupportedOrInvalid)?;
    let measure_ms = hooks.measure_delay_ms.load(AtomicOrdering::Acquire);
    if measure_ms > 0 {
        thread::sleep(Duration::from_millis(measure_ms));
    }
    let rate_f64 = f64::from(sample_rate);
    let (subsong, pass, engine) =
        song_pass_and_engine(&song, subsong, rate_f64, PlaybackMode::Pass);
    let module = song.module();
    let mut initial_view = EngineView::empty(module.channels());
    engine.view_into(&mut initial_view);
    let orders: Vec<usize> = if subsong == 0 {
        (0..module.orders().len()).collect()
    } else {
        let timeline = pass.to_song_timeline();
        timeline
            .order_starts()
            .iter()
            .enumerate()
            .filter_map(|(order, start)| start.map(|_| order))
            .collect()
    };
    let song_orders = orders
        .into_iter()
        .map(|order| SongOrder {
            order,
            pattern: module.order_pattern(order).unwrap_or(0),
        })
        .collect();
    let fallback_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Untitled");
    let title = song_title(module.title(), fallback_name).to_owned();
    let format_name = module.format().tracker_name().to_owned();
    let words = song.words();
    let notes = warning_details(song.warnings());
    let song_text = Arc::new(SongText::of(module, &words, notes, fallback_name));
    let pattern_words = Arc::new(build_pattern_words(&song, &words));
    Ok(Box::new(PreparedSongFacts {
        bytes,
        title,
        format_name,
        channels: module.channels(),
        song_orders,
        subsong,
        subsongs: song.song_count(),
        duration_secs: pass.seconds(),
        warnings: song.warnings().to_vec(),
        initial_view,
        pattern_words,
        song_text,
    }))
}

fn flush_pending_session(
    shared: &WorkerShared,
    state_store: &dyn StateStorePort,
    msg_tx: &AsyncSender<Message>,
) {
    loop {
        shared.persist_queued.store(false, AtomicOrdering::Release);
        let session = shared
            .pending_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(session) = session else {
            break;
        };
        if let Err(err) = state_store.save(&session) {
            let _ = msg_tx.send_blocking(Message::SessionSaveFailed(err.to_string()));
        }
    }
}

fn run_io_loop(
    rx: &Receiver<WorkerQueueItem>,
    msg_tx: &AsyncSender<Message>,
    state_store: &dyn StateStorePort,
    hooks: &IoDelayHooks,
    shared: &WorkerShared,
) {
    while let Ok(item) = rx.recv() {
        if shared.shutdown.load(AtomicOrdering::Acquire) {
            break;
        }
        match item {
            WorkerQueueItem::Shutdown => break,
            WorkerQueueItem::FlushPendingSession => {
                flush_pending_session(shared, state_store, msg_tx);
            }
            WorkerQueueItem::Job(IoJob::ScanPaths { scan_epoch, paths }) => {
                let (found, empty_dir, error) = scan_paths_blocking(&paths, &shared.shutdown);
                if shared.shutdown.load(AtomicOrdering::Acquire) {
                    break;
                }
                let _ = msg_tx.send_blocking(Message::PathsScanned {
                    scan_epoch,
                    paths: found,
                    empty_dir,
                    error,
                });
            }
            WorkerQueueItem::Job(IoJob::PrepareSong {
                load_id,
                path,
                sample_rate,
                subsong,
                play_as,
            }) => {
                if shared.latest_load_id.load(AtomicOrdering::Acquire) != load_id.get() {
                    continue;
                }
                let outcome = prepare_song_blocking(&path, sample_rate, subsong, play_as, hooks);
                if shared.shutdown.load(AtomicOrdering::Acquire) {
                    break;
                }
                let _ = msg_tx.send_blocking(Message::SongPrepared { load_id, outcome });
            }
            WorkerQueueItem::Job(IoJob::Export {
                job_id,
                source_path,
                subsong,
                dest_path,
                interpolation,
                mod_filter,
                play_as,
                format,
                cancel,
            }) => {
                let mut block_idx = 0_u64;
                let (source, dest) = (source_path.as_path(), dest_path.as_path());
                let song = ExportedSong {
                    source,
                    subsong,
                    interpolation,
                    mod_filter,
                    play_as,
                    format,
                };
                let outcome = export_blocking(&song, dest, &cancel, |f| {
                    let delay = hooks.export_block_delay_ms.load(AtomicOrdering::Acquire);
                    if delay > 0 {
                        thread::sleep(Duration::from_millis(delay));
                    }
                    block_idx = block_idx.saturating_add(1);
                    if block_idx.is_multiple_of(16) || f >= 1.0 {
                        let _ = msg_tx.send_blocking(Message::ExportProgress {
                            job_id,
                            fraction: f,
                        });
                    }
                })
                .map_err(|err| err.to_string());
                let _ = msg_tx.send_blocking(Message::ExportFinished { job_id, outcome });
            }
        }
    }
    flush_pending_session(shared, state_store, msg_tx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn impulse_bytes() -> Vec<u8> {
        let put = |bytes: &mut Vec<u8>, at: usize, value: &[u8]| {
            if bytes.len() < at + value.len() {
                bytes.resize(at + value.len(), 0);
            }
            for (slot, &byte) in bytes.iter_mut().skip(at).zip(value) {
                *slot = byte;
            }
        };
        let mut bytes = vec![0_u8; 192];
        put(&mut bytes, 0, b"IMPM");
        put(
            &mut bytes,
            0x20,
            &[1, 0, 0, 0, 1, 0, 1, 0, 0x14, 0x02, 0x14, 0x02, 0x09, 0],
        );
        put(&mut bytes, 0x30, &[128, 48, 6, 125, 128]);
        put(&mut bytes, 0x40, &[32; 64]);
        put(&mut bytes, 0x80, &[64; 64]);
        let (sample, pattern): (u32, u32) = (201, 201 + 80 + 2);
        put(&mut bytes, 192, &[0]);
        put(&mut bytes, 193, &sample.to_le_bytes());
        put(&mut bytes, 197, &pattern.to_le_bytes());
        put(&mut bytes, 201, b"IMPS");
        put(&mut bytes, 201 + 0x11, &[64, 0x01, 64]);
        put(&mut bytes, 201 + 0x2e, &[0x01]);
        put(&mut bytes, 201 + 0x30, &2_u32.to_le_bytes());
        put(&mut bytes, 201 + 0x3c, &8_363_u32.to_le_bytes());
        put(&mut bytes, 201 + 0x48, &(sample + 80).to_le_bytes());
        put(&mut bytes, 201 + 80, &[0, 64]);
        let packed = [0x81, 0x0f, 60, 1, 64, 1, 6, 0, 0];
        put(&mut bytes, 283, &[9, 0, 2, 0, 0, 0, 0, 0]);
        put(&mut bytes, 291, &packed);
        bytes
    }

    #[test]
    fn an_impulse_tracker_song_s_rows_and_empty_cell_take_its_three_character_volume_words()
    -> Result<(), String> {
        let song = Song::open(&impulse_bytes()).map_err(|err| err.to_string())?;
        let words = build_pattern_words(&song, &song.words());
        assert_eq!(words.empty_cell, "... .. ... ...");
        let rows = words.patterns.first().ok_or("no pattern")?;
        let cells: Vec<&str> = rows
            .iter()
            .filter_map(|row| row.first().map(String::as_str))
            .collect();
        assert_eq!(cells, ["C-5 01 v64 A06", "... .. ... ..."]);
        Ok(())
    }
}
