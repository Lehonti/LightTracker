use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use lighttracker_engine::{
    ChannelView, EngineView, INTERPOLATION_MODES, MOD_FILTERS, ModuleError, PLAY_AS,
    PLAY_AS_DEFAULT, PlaybackMode,
};
use lighttracker_transport::{
    AudioStreamConfig, CallbackReport, NativeTransport, OutputSampleFormat, RecordingAudioOutput,
    RecordingDriver, ToTransport, TransportConfig, TransportReport,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OracleFileHash {
    path: String,
    sha256: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OracleCorpusSong {
    id: String,
    file_name: String,
    sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum ParityStep {
    Load {
        id: u64,
        #[serde(rename = "songIndex")]
        song_index: i32,
        mode: WireMode,
        #[serde(default)]
        song: usize,
        #[serde(default, rename = "playAs")]
        play_as: Option<String>,
    },
    Unload,
    Play,
    Pause,
    Seek {
        order: usize,
        row: usize,
    },
    SeekTime {
        seconds: f64,
    },
    Mute {
        channel: usize,
        muted: bool,
    },
    Mode {
        mode: WireMode,
    },
    StereoSeparation {
        percent: f64,
    },
    Interpolation {
        mode: String,
    },
    ModFilter {
        model: String,
    },
    Render {
        quanta: usize,
    },
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum WireMode {
    Pass,
    Loop,
}

impl WireMode {
    const fn to_engine(self) -> PlaybackMode {
        match self {
            Self::Pass => PlaybackMode::Pass,
            Self::Loop => PlaybackMode::Loop,
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct WireChannelView {
    active: bool,
    instrument: Option<u8>,
    sample_index: Option<u8>,
    position_bits: String,
    step_bits: String,
    level_bits: String,
    pan_bits: String,
    note: Option<u8>,
    triggered_at: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct WireEngineView {
    order: usize,
    pattern: u8,
    row: usize,
    rows: u16,
    tick: u32,
    speed: u32,
    tempo_bits: String,
    global_volume_bits: String,
    frames: u64,
    seconds_bits: String,
    ended: bool,
    channels: Vec<WireChannelView>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum WireReport {
    Loaded {
        id: u64,
        view: WireEngineView,
    },
    View {
        id: u64,
        view: WireEngineView,
    },
    Ended {
        id: u64,
        view: WireEngineView,
    },
    Refused {
        id: u64,
        #[serde(rename = "errorKind")]
        error_kind: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OracleScenario {
    name: String,
    steps: Vec<ParityStep>,
    reports_after_step: Vec<usize>,
    reports: Vec<WireReport>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OracleDocument {
    schema_version: u32,
    sample_rate: u32,
    quantum_frames: usize,
    file_hashes: Vec<OracleFileHash>,
    corpus_songs: Vec<OracleCorpusSong>,
    corrupt_unknown_bytes: Vec<u8>,
    corrupt_truncated_xm_bytes: Vec<u8>,
    scripted: OracleScenario,
    delayed_load: OracleScenario,
    seeded_walks: Vec<OracleScenario>,
}

struct LoadedSongBank {
    songs: Vec<Arc<[u8]>>,
    corrupt_unknown: Arc<[u8]>,
    corrupt_truncated_xm: Arc<[u8]>,
}

impl LoadedSongBank {
    fn bytes_for(&self, song_index: i32) -> Result<Arc<[u8]>, String> {
        if song_index == -1 {
            return Ok(Arc::clone(&self.corrupt_unknown));
        }
        if song_index == -2 {
            return Ok(Arc::clone(&self.corrupt_truncated_xm));
        }
        let idx = usize::try_from(song_index)
            .map_err(|_| format!("invalid negative songIndex {song_index}"))?;
        self.songs
            .get(idx)
            .map(Arc::clone)
            .ok_or_else(|| format!("songIndex {idx} out of bounds ({} songs)", self.songs.len()))
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use core::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn f64_hex(v: f64) -> String {
    format!("{:016x}", v.to_bits())
}

fn channel_to_wire(ch: &ChannelView) -> WireChannelView {
    WireChannelView {
        active: ch.active,
        instrument: ch.instrument.map(core::num::NonZeroU8::get),
        sample_index: ch.sample_index,
        position_bits: f64_hex(ch.position),
        step_bits: f64_hex(ch.step),
        level_bits: f64_hex(ch.level),
        pan_bits: f64_hex(ch.pan),
        note: ch.note.map(core::num::NonZeroU8::get),
        triggered_at: ch.triggered_at,
    }
}

fn view_to_wire(v: &EngineView) -> WireEngineView {
    WireEngineView {
        order: v.order,
        pattern: v.pattern,
        row: v.row,
        rows: v.rows,
        tick: v.tick,
        speed: v.speed,
        tempo_bits: f64_hex(v.tempo),
        global_volume_bits: f64_hex(v.global_volume),
        frames: v.frames,
        seconds_bits: f64_hex(v.seconds),
        ended: v.ended,
        channels: v.channels().iter().map(channel_to_wire).collect(),
    }
}

fn error_kind(err: ModuleError) -> String {
    match err {
        ModuleError::UnknownFormat => String::from("unknownFormat"),
        ModuleError::TooLarge { .. } => String::from("tooLarge"),
        ModuleError::Refused(_) => String::from("refused"),
    }
}

fn report_to_wire(report: &TransportReport) -> WireReport {
    match *report {
        CallbackReport::Loaded { id, ref view } => WireReport::Loaded {
            id,
            view: view_to_wire(view),
        },
        CallbackReport::View { id, ref view } => WireReport::View {
            id,
            view: view_to_wire(view),
        },
        CallbackReport::Ended { id, ref view } => WireReport::Ended {
            id,
            view: view_to_wire(view),
        },
        CallbackReport::Refused { id, error } => WireReport::Refused {
            id,
            error_kind: error_kind(error),
        },
    }
}

fn default_repo_root() -> Result<PathBuf, String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| String::from("could not resolve repository root from CARGO_MANIFEST_DIR"))
}

fn verify_file_hashes(repo_root: &Path, hashes: &[OracleFileHash]) -> Result<usize, String> {
    if hashes.is_empty() {
        return Err(String::from("oracle fileHashes list is empty"));
    }
    let required = [
        "package.json",
        "web/src/scripts/worklet.ts",
        "test/support/worklet-parity-oracle.ts",
        "web/src/lib/engine/protocol.ts",
        "web/src/lib/wasm-host.ts",
        "target/wasm-shipped/lighttracker_wasm_bg.wasm",
    ];
    for req in required {
        if !hashes.iter().any(|h| h.path == req) {
            return Err(format!("oracle fileHashes missing required entry '{req}'"));
        }
    }
    for entry in hashes {
        let abs = repo_root.join(&entry.path);
        let bytes = fs::read(&abs)
            .map_err(|err| format!("stale or missing hashed file '{}': {err}", entry.path))?;
        let actual = sha256_hex(&bytes);
        if actual != entry.sha256 {
            return Err(format!(
                "stale parity oracle: '{}' sha256 mismatch (oracle={}, disk={actual})",
                entry.path, entry.sha256
            ));
        }
    }
    Ok(hashes.len())
}

fn load_song_bank(corpus_dir: &Path, doc: &OracleDocument) -> Result<LoadedSongBank, String> {
    let mut songs = Vec::with_capacity(doc.corpus_songs.len());
    for entry in &doc.corpus_songs {
        let path = corpus_dir.join(&entry.file_name);
        let bytes = fs::read(&path).map_err(|err| {
            format!(
                "failed to read corpus entry '{}' at '{}': {err}",
                entry.id,
                path.display()
            )
        })?;
        let actual = sha256_hex(&bytes);
        if actual != entry.sha256 {
            return Err(format!(
                "corpus entry '{}' sha256 mismatch (oracle={}, disk={actual})",
                entry.file_name, entry.sha256
            ));
        }
        songs.push(Arc::from(bytes));
    }
    Ok(LoadedSongBank {
        songs,
        corrupt_unknown: Arc::from(doc.corrupt_unknown_bytes.clone()),
        corrupt_truncated_xm: Arc::from(doc.corrupt_truncated_xm_bytes.clone()),
    })
}

fn step_to_command(
    step: &ParityStep,
    bank: &LoadedSongBank,
) -> Result<Option<ToTransport>, String> {
    match *step {
        ParityStep::Load {
            id,
            song_index,
            mode,
            song,
            ref play_as,
        } => {
            let play_as = match play_as {
                None => PLAY_AS_DEFAULT,
                Some(name) => PLAY_AS
                    .into_iter()
                    .find(|known| known.name() == name)
                    .ok_or_else(|| format!("oracle names an unknown playAs mode '{name}'"))?,
            };
            Ok(Some(ToTransport::Load {
                id,
                bytes: bank.bytes_for(song_index)?,
                mode: mode.to_engine(),
                song,
                play_as,
            }))
        }
        ParityStep::Unload => Ok(Some(ToTransport::Unload)),
        ParityStep::Play => Ok(Some(ToTransport::Play)),
        ParityStep::Pause => Ok(Some(ToTransport::Pause)),
        ParityStep::Seek { order, row } => Ok(Some(ToTransport::Seek { order, row })),
        ParityStep::SeekTime { seconds } => Ok(Some(ToTransport::SeekTime { seconds })),
        ParityStep::Mute { channel, muted } => Ok(Some(ToTransport::Mute { channel, muted })),
        ParityStep::Mode { mode } => Ok(Some(ToTransport::Mode {
            mode: mode.to_engine(),
        })),
        ParityStep::StereoSeparation { percent } => {
            Ok(Some(ToTransport::StereoSeparation { percent }))
        }
        ParityStep::Interpolation { ref mode } => INTERPOLATION_MODES
            .into_iter()
            .find(|known| known.name() == mode)
            .map(|known| Some(ToTransport::Interpolation { mode: known }))
            .ok_or_else(|| format!("oracle names an unknown interpolation mode '{mode}'")),
        ParityStep::ModFilter { ref model } => MOD_FILTERS
            .into_iter()
            .find(|known| known.name() == model)
            .map(|known| Some(ToTransport::ModFilter { model: known }))
            .ok_or_else(|| format!("oracle names an unknown Amiga output '{model}'")),
        ParityStep::Render { .. } => Ok(None),
    }
}

fn spawn_manual_transport(
    sample_rate: u32,
    build_delay_hook: Option<Box<dyn FnMut(u64) + Send>>,
) -> Result<(NativeTransport, RecordingDriver), String> {
    let config = AudioStreamConfig {
        sample_rate,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let (audio, driver) = RecordingAudioOutput::new_manual(config);
    let tcfg = TransportConfig {
        command_capacity: 512,
        poll_interval: Duration::from_millis(5),
        build_delay_hook,
        ..TransportConfig::default()
    };
    let transport = NativeTransport::spawn(Box::new(audio), tcfg, Box::new(|_| {}))
        .map_err(|err| format!("NativeTransport::spawn failed: {err}"))?;
    let ready_seq = transport
        .request_drain_retired()
        .map_err(|err| format!("initial sync failed: {err}"))?;
    transport.wait_processed(ready_seq);
    Ok((transport, driver))
}

fn run_steps_unthrottled(
    sample_rate: u32,
    quantum_frames: usize,
    bank: &LoadedSongBank,
    steps: &[ParityStep],
) -> Result<Vec<WireReport>, String> {
    let (mut transport, driver) = spawn_manual_transport(sample_rate, None)?;
    let mut collected = Vec::new();
    for step in steps {
        if let ParityStep::Render { quanta } = *step {
            for _ in 0..quanta {
                let _ = driver
                    .pump_f32_frames(quantum_frames)
                    .map_err(|err| format!("pump_f32_frames failed: {err}"))?;
                transport.poll_reports_into(&mut collected);
            }
        } else if let Some(cmd) = step_to_command(step, bank)? {
            let seq = transport
                .send(cmd)
                .map_err(|err| format!("transport.send failed: {err}"))?;
            transport.wait_processed(seq);
            let _ = driver
                .pump_f32_frames(0)
                .map_err(|err| format!("zero-frame drain failed: {err}"))?;
            transport.poll_reports_into(&mut collected);
        }
    }
    let unload_seq = transport
        .send(ToTransport::Unload)
        .map_err(|err| format!("final unload failed: {err}"))?;
    transport.wait_processed(unload_seq);
    let _ = driver
        .pump_f32_frames(0)
        .map_err(|err| format!("final zero-frame drain failed: {err}"))?;
    transport.poll_reports_into(&mut collected);
    Ok(collected.iter().map(report_to_wire).collect())
}

const DELAYED_LOAD_LEADING_QUANTA: usize = 10;

struct DelayGateGuard {
    gate: Arc<(Mutex<bool>, Condvar)>,
}

impl DelayGateGuard {
    fn release(&self) {
        let mut released = self.gate.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !*released {
            *released = true;
            self.gate.1.notify_all();
        }
    }
}

impl Drop for DelayGateGuard {
    fn drop(&mut self) {
        self.release();
    }
}

struct DelayedLoadOutcome {
    reports: Vec<WireReport>,
    pre_delay_audible: bool,
    leading_exact_zero: bool,
    leading_quanta: usize,
}

fn run_delayed_load_scenario(
    sample_rate: u32,
    quantum_frames: usize,
    bank: &LoadedSongBank,
    scenario: &OracleScenario,
) -> Result<DelayedLoadOutcome, String> {
    let delayed_id = 102_u64;
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let gate_hook = Arc::clone(&gate);
    let hook: Box<dyn FnMut(u64) + Send> = Box::new(move |id| {
        if id == delayed_id {
            let mut released = gate_hook.0.lock().unwrap_or_else(PoisonError::into_inner);
            while !*released {
                released = gate_hook
                    .1
                    .wait(released)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
    });

    // Drop gate_guard before transport so early returns release build_delay_hook before worker join.
    let (mut transport, driver) = spawn_manual_transport(sample_rate, Some(hook))?;
    let gate_guard = DelayGateGuard { gate };
    let mut collected = Vec::new();
    let mut pre_delay_frames = 0_usize;
    let mut pre_delay_audible = false;
    let mut saw_delayed_load = false;
    let mut leading_exact_zero = true;
    let mut leading_nonzero_samples = 0_usize;
    let mut leading_quanta_pumped = 0_usize;
    let mut in_delay = false;
    let mut last_queued_seq = 0_u64;

    for step in &scenario.steps {
        if let ParityStep::Load { id, .. } = *step
            && id == delayed_id
        {
            if pre_delay_frames == 0 || !pre_delay_audible {
                return Err(format!(
                    "delayedLoad premise failed: pre-delay Song 101 produced only silence across {pre_delay_frames} frame(s)"
                ));
            }
            let Some(cmd) = step_to_command(step, bank)? else {
                return Err(String::from("delayed load step produced no command"));
            };
            let seq = transport
                .send(cmd)
                .map_err(|err| format!("delayed load send failed: {err}"))?;
            transport.wait_accepted(seq);
            last_queued_seq = seq;
            saw_delayed_load = true;
            in_delay = true;
        } else if let ParityStep::Render { quanta } = *step {
            if in_delay {
                // 10 quanta (1,280 > REPORT_FRAMES) ensures omitting Unload leaks both audio and reports.
                let reports_before = collected.len();
                for _ in 0..DELAYED_LOAD_LEADING_QUANTA {
                    let samples = driver
                        .pump_f32_frames(quantum_frames)
                        .map_err(|err| format!("silent quantum pump failed: {err}"))?;
                    leading_quanta_pumped = leading_quanta_pumped.saturating_add(1);
                    let nonzero = samples
                        .iter()
                        .filter(|&&s| s.to_bits() != 0.0_f32.to_bits())
                        .count();
                    if nonzero > 0 {
                        leading_exact_zero = false;
                        leading_nonzero_samples = leading_nonzero_samples.saturating_add(nonzero);
                    }
                    transport.poll_reports_into(&mut collected);
                }
                let stray_reports = collected.len().saturating_sub(reports_before);
                if !leading_exact_zero || stray_reports > 0 {
                    return Err(format!(
                        "delayedLoad leading-window check failed across {leading_quanta_pumped} quanta ({} frames): {leading_nonzero_samples} non-zero sample(s), {stray_reports} stray report(s)",
                        leading_quanta_pumped.saturating_mul(quantum_frames),
                    ));
                }
                gate_guard.release();
                transport.wait_processed(last_queued_seq);
                in_delay = false;
            }
            for _ in 0..quanta {
                let samples = driver
                    .pump_f32_frames(quantum_frames)
                    .map_err(|err| format!("delayedLoad render pump failed: {err}"))?;
                if !saw_delayed_load {
                    pre_delay_frames = pre_delay_frames.saturating_add(quantum_frames);
                    if samples.iter().any(|&s| s.to_bits() != 0.0_f32.to_bits()) {
                        pre_delay_audible = true;
                    }
                }
                transport.poll_reports_into(&mut collected);
            }
        } else if let Some(cmd) = step_to_command(step, bank)? {
            let seq = transport
                .send(cmd)
                .map_err(|err| format!("delayedLoad send failed: {err}"))?;
            last_queued_seq = seq;
            if !in_delay {
                transport.wait_processed(seq);
                let _ = driver
                    .pump_f32_frames(0)
                    .map_err(|err| format!("delayedLoad drain failed: {err}"))?;
                transport.poll_reports_into(&mut collected);
            }
        }
    }

    if !saw_delayed_load || in_delay || leading_quanta_pumped < DELAYED_LOAD_LEADING_QUANTA {
        return Err(format!(
            "delayedLoad scenario did not exercise the {DELAYED_LOAD_LEADING_QUANTA}-quantum delay window (saw_delayed_load={saw_delayed_load}, in_delay={in_delay}, leading_quanta_pumped={leading_quanta_pumped})"
        ));
    }
    gate_guard.release();
    let unload_seq = transport
        .send(ToTransport::Unload)
        .map_err(|err| format!("delayedLoad final unload failed: {err}"))?;
    transport.wait_processed(unload_seq);
    let _ = driver
        .pump_f32_frames(0)
        .map_err(|err| format!("delayedLoad final drain failed: {err}"))?;
    transport.poll_reports_into(&mut collected);

    Ok(DelayedLoadOutcome {
        reports: collected.iter().map(report_to_wire).collect(),
        pre_delay_audible,
        leading_exact_zero,
        leading_quanta: leading_quanta_pumped,
    })
}

fn first_report_mismatch(
    scenario_name: &str,
    expected: &[WireReport],
    actual: &[WireReport],
) -> Option<String> {
    let common = expected.len().min(actual.len());
    for idx in 0..common {
        if expected.get(idx) != actual.get(idx) {
            return Some(format!(
                "{scenario_name}: report[{idx}] mismatch:\n  expected: {:?}\n  actual:   {:?}",
                expected.get(idx),
                actual.get(idx),
            ));
        }
    }
    if expected.len() != actual.len() {
        return Some(format!(
            "{scenario_name}: report count mismatch (expected={}, actual={})",
            expected.len(),
            actual.len(),
        ));
    }
    None
}

fn shrink_failing_walk(
    sample_rate: u32,
    quantum_frames: usize,
    bank: &LoadedSongBank,
    walk: &OracleScenario,
) -> String {
    let mut lo = 1_usize;
    let mut hi = walk.steps.len();
    let mut best_msg = String::new();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let Some(prefix) = walk.steps.get(..mid) else {
            break;
        };
        let expected_len = walk.reports_after_step.get(mid - 1).copied().unwrap_or(0);
        let Some(expected_prefix) = walk.reports.get(..expected_len) else {
            break;
        };
        match run_steps_unthrottled(sample_rate, quantum_frames, bank, prefix) {
            Ok(actual) => {
                if let Some(msg) = first_report_mismatch(&walk.name, expected_prefix, &actual) {
                    best_msg = format!("minimal failing prefix ({mid} steps): {prefix:?}\n{msg}");
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            Err(err) => {
                best_msg =
                    format!("minimal failing prefix ({mid} steps): {prefix:?}\nerror: {err}");
                hi = mid;
            }
        }
    }
    if best_msg.is_empty() {
        format!(
            "minimal failing prefix ({lo} steps): {:?}",
            walk.steps.get(..lo)
        )
    } else {
        best_msg
    }
}

fn run() -> Result<(), String> {
    let default_root = default_repo_root()?;
    let hash_root = env::var_os("LIGHTTRACKER_PARITY_REPO_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_root.clone());
    let oracle_path = env::var_os("LIGHTTRACKER_PARITY_ORACLE")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_root.join("target/worklet-parity/oracle.json"));
    let corpus_dir = env::var_os("LIGHTTRACKER_PARITY_CORPUS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_root.join("target/corpus"));
    let withhold_one = env::var("LIGHTTRACKER_PARITY_TEST_WITHHOLD_ONE").as_deref() == Ok("1");

    let raw = fs::read_to_string(&oracle_path).map_err(|err| {
        format!(
            "missing worklet parity oracle at '{}' (run test/support/worklet-parity-oracle.ts first): {err}",
            oracle_path.display()
        )
    })?;
    let doc: OracleDocument = serde_json::from_str(&raw)
        .map_err(|err| format!("invalid oracle JSON '{}': {err}", oracle_path.display()))?;
    if doc.schema_version != 1 {
        return Err(format!(
            "unsupported oracle schemaVersion {}",
            doc.schema_version
        ));
    }

    let hashed_files_verified = verify_file_hashes(&hash_root, &doc.file_hashes)?;
    let bank = load_song_bank(&corpus_dir, &doc)?;

    let mut scripted_actual = run_steps_unthrottled(
        doc.sample_rate,
        doc.quantum_frames,
        &bank,
        &doc.scripted.steps,
    )?;
    if withhold_one {
        let _ = scripted_actual.pop();
    }
    if let Some(diff) =
        first_report_mismatch(&doc.scripted.name, &doc.scripted.reports, &scripted_actual)
    {
        return Err(diff);
    }

    let delayed = run_delayed_load_scenario(
        doc.sample_rate,
        doc.quantum_frames,
        &bank,
        &doc.delayed_load,
    )?;
    if !delayed.pre_delay_audible {
        return Err(String::from(
            "delayedLoad pre-delay Song 101 did not emit non-zero audio",
        ));
    }
    if !delayed.leading_exact_zero {
        return Err(String::from(
            "delayedLoad leading silent quanta contained non-zero samples",
        ));
    }
    if let Some(diff) = first_report_mismatch(
        &doc.delayed_load.name,
        &doc.delayed_load.reports,
        &delayed.reports,
    ) {
        return Err(diff);
    }

    for walk in &doc.seeded_walks {
        let actual =
            run_steps_unthrottled(doc.sample_rate, doc.quantum_frames, &bank, &walk.steps)?;
        if let Some(diff) = first_report_mismatch(&walk.name, &walk.reports, &actual) {
            let shrunk = shrink_failing_walk(doc.sample_rate, doc.quantum_frames, &bank, walk);
            return Err(format!("{diff}\n{shrunk}"));
        }
    }

    let summary = format!(
        "WORKLET_PARITY_SUMMARY={{\"corpusEntriesTested\":{},\"hashedFilesVerified\":{},\"scriptedReports\":{},\"delayedLoadReports\":{},\"delayedLoadPreDelayAudible\":{},\"delayedLoadLeadingQuanta\":{},\"delayedLoadLeadingQuantaExactZero\":{},\"seededWalksChecked\":{},\"seededWalkMismatches\":0}}",
        doc.corpus_songs.len(),
        hashed_files_verified,
        scripted_actual.len(),
        delayed.reports.len(),
        delayed.pre_delay_audible,
        delayed.leading_quanta,
        delayed.leading_exact_zero,
        doc.seeded_walks.len(),
    );
    writeln!(std::io::stdout(), "{summary}")
        .map_err(|err| format!("failed to write parity summary: {err}"))?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(std::io::stderr(), "worklet_parity FAILED: {err}");
            ExitCode::FAILURE
        }
    }
}
