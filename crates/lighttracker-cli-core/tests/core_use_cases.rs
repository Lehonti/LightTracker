use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lighttracker_cli_core::descriptor::{WAV_DESCRIPTOR, all_descriptor_infos};
use lighttracker_cli_core::diagnostics::{
    ALL_EXIT_CLASSES, DIAGNOSTIC_CATALOG, DiagnosticId, ExitClass,
};
use lighttracker_cli_core::help::{run_describe, run_explain, run_help};
use lighttracker_cli_core::inspect::{CheckVerdict, InfoReportEncoder, run_check, run_info};
use lighttracker_cli_core::options::{
    ChannelNumber, DitherSeed, JobCount, SampleRate, SongNumber, StereoSeparation,
};
use lighttracker_cli_core::play::run_play;
use lighttracker_cli_core::policy::{
    FREE_SPACE_RESERVE_BYTES, OccupiedDecision, PathEntryKind, PathOrigin, check_free_space,
    decide_occupied_path,
};
use lighttracker_cli_core::ports::{
    AtomicWriteStream, BoundedRead, FileIdentity, FsEntryKind, FsError, FsPort, PathMetadata,
    TrashError, TrashPort, TrashedLocation,
};
use lighttracker_cli_core::render::run_render;
use lighttracker_cli_core::request::{
    CheckRequest, FailOnSeverity, InfoRequest, InputOperand, PlayRequest, RenderRequest, Response,
};
use lighttracker_cli_core::routing::{OutputRoute, RoutingInput, render_format, validate_routing};
use lighttracker_cli_core::schema::{
    DEFAULT_DITHER_SEED, DEFAULT_EXPORT_RATE, MAX_CHANNEL_NUMBER, MAX_EXPORT_RATE,
    MAX_MODULE_BYTES, MAX_WAV_FRAMES, STEREO_SEPARATION_MAX, STEREO_SEPARATION_MIN,
    STEREO_SEPARATION_PLAY_DEFAULT, STEREO_SEPARATION_RENDER_DEFAULT, VerbId, all_options,
    all_reflexes, all_verbs, schema_descriptors, verb_diagnostics,
};
use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{
    INTERPOLATION_DEFAULT, InterpolationMode, MAX_CHANNELS, MOD_FILTER_DEFAULT, MODULE_MAX_BYTES,
    ModFilter, PLAY_AS_DEFAULT, PlayAs, PlaybackMode, STEREO_SEPARATION_LEAST,
    STEREO_SEPARATION_MOST, STEREO_SEPARATION_NEUTRAL, Song,
};
use lighttracker_transport::{AudioStreamConfig, OutputSampleFormat, RecordingAudioOutput};
use lighttracker_wav::{DITHER_SEED, EXPORT_RATE, WAV_MAX_FRAMES, WAV_MAX_SAMPLE_RATE};
use sha2::{Digest, Sha256};

fn build_test_mod(title: &str, period_a: u16, with_warning: bool) -> Vec<u8> {
    let mut bytes = vec![0_u8; 1084 + 1024 + 32];
    for (slot, b) in bytes.iter_mut().take(20).zip(title.as_bytes()) {
        *slot = *b;
    }
    if let Some(s1) = bytes.get_mut(20..50) {
        for (slot, b) in s1.iter_mut().take(6).zip(b"Square") {
            *slot = *b;
        }
        if let Some(len_hi) = s1.get_mut(22) {
            *len_hi = 0;
        }
        if let Some(len_lo) = s1.get_mut(23) {
            *len_lo = 16; // 16 words = 32 bytes
        }
        if let Some(vol) = s1.get_mut(25) {
            *vol = if with_warning { 99 } else { 64 };
        }
        if let Some(rep_len_lo) = s1.get_mut(29) {
            *rep_len_lo = 1;
        }
    }
    if let Some(slot) = bytes.get_mut(950) {
        *slot = 1; // 1 order
    }
    if let Some(slot) = bytes.get_mut(951) {
        *slot = 127;
    }
    if let Some(sig) = bytes.get_mut(1080..1084) {
        sig.copy_from_slice(b"M.K.");
    }
    // Pattern 0 row 0: ch0 note period_a sample 1 speed=1; ch1 note 320 sample 1
    let p_hi = u8::try_from((period_a >> 8) & 0x0f).unwrap_or(0);
    let p_lo = u8::try_from(period_a & 0xff).unwrap_or(0);
    if let Some(cell0) = bytes.get_mut(1084..1088) {
        cell0.copy_from_slice(&[p_hi, p_lo, 0x1F, 0x01]);
    }
    if let Some(cell1) = bytes.get_mut(1088..1092) {
        cell1.copy_from_slice(&[0x01, 0x40, 0x10, 0x00]);
    }
    // Row 2 ch0: pattern break D00
    let row2_off = 1084 + 2 * 16;
    if let Some(cell) = bytes.get_mut(row2_off..row2_off + 4) {
        cell.copy_from_slice(&[0x00, 0x00, 0x0D, 0x00]);
    }
    let pos = 100_i8.to_le_bytes()[0];
    let neg = (-100_i8).to_le_bytes()[0];
    if let Some(pcm) = bytes.get_mut(2108..2140) {
        for (i, b) in pcm.iter_mut().enumerate() {
            *b = if i < 16 { pos } else { neg };
        }
    }
    bytes
}

// Order 0 row 2 jumps to 0 (B00), making order 1 (pattern 1) a second song.
fn build_two_song_mod() -> Vec<u8> {
    let mut bytes = build_test_mod("Two Songs", 428, false);
    let sample = bytes.split_off(1084 + 1024);
    let mut second = bytes.get(1084..).map(<[u8]>::to_vec).unwrap_or_default();
    if let Some(cell0) = second.get_mut(0..4) {
        cell0.copy_from_slice(&[0x03, 0x58, 0x1F, 0x01]);
    }
    bytes.extend_from_slice(&second);
    bytes.extend_from_slice(&sample);
    if let Some(length) = bytes.get_mut(950) {
        *length = 2;
    }
    if let Some(order1) = bytes.get_mut(953) {
        *order1 = 1;
    }
    if let Some(cell) = bytes.get_mut(1084 + 32..1084 + 36) {
        cell.copy_from_slice(&[0x00, 0x00, 0x0B, 0x00]);
    }
    bytes
}

#[derive(Debug)]
struct MockFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
    dirs: Mutex<BTreeSet<PathBuf>>,
    identities: Mutex<BTreeMap<PathBuf, FileIdentity>>,
    available_bytes: u64,
    next_ino: Mutex<u64>,
}

impl MockFs {
    fn new(available_bytes: u64) -> Self {
        Self {
            files: Arc::new(Mutex::new(BTreeMap::new())),
            dirs: Mutex::new(BTreeSet::new()),
            identities: Mutex::new(BTreeMap::new()),
            available_bytes,
            next_ino: Mutex::new(100),
        }
    }

    fn insert_file(&self, path: &str, data: Vec<u8>) -> Result<(), String> {
        let p = PathBuf::from(path);
        let mut ino_guard = self.next_ino.lock().map_err(|_| String::from("lock"))?;
        let inode = *ino_guard;
        *ino_guard = inode.saturating_add(1);
        drop(ino_guard);
        self.files
            .lock()
            .map_err(|_| String::from("lock"))?
            .insert(p.clone(), data);
        self.identities
            .lock()
            .map_err(|_| String::from("lock"))?
            .insert(p, FileIdentity { device: 1, inode });
        Ok(())
    }

    fn insert_dir(&self, path: &str) -> Result<(), String> {
        self.dirs
            .lock()
            .map_err(|_| String::from("lock"))?
            .insert(PathBuf::from(path));
        Ok(())
    }

    fn get_file(&self, path: &str) -> Option<Vec<u8>> {
        self.files
            .lock()
            .ok()
            .and_then(|m| m.get(Path::new(path)).cloned())
    }
}

#[derive(Debug)]
struct MockStream {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
    dest: PathBuf,
    allow_replace: bool,
    buf: Vec<u8>,
    aborted: bool,
}

impl AtomicWriteStream for MockStream {
    fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), FsError> {
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    fn write_head(&mut self, head: &[u8]) -> Result<(), FsError> {
        let reserved = self
            .buf
            .get_mut(..head.len())
            .ok_or_else(|| FsError::Io(String::from("head longer than the bytes reserved")))?;
        reserved.copy_from_slice(head);
        Ok(())
    }

    fn commit(self: Box<Self>) -> Result<(), FsError> {
        if self.aborted {
            return Ok(());
        }
        let mut files = self
            .files
            .lock()
            .map_err(|_| FsError::Io(String::from("lock poisoned")))?;
        if !self.allow_replace && files.contains_key(&self.dest) {
            return Err(FsError::AlreadyExists(self.dest.display().to_string()));
        }
        files.insert(self.dest, self.buf);
        Ok(())
    }

    fn abort(mut self: Box<Self>) {
        self.aborted = true;
    }
}

impl FsPort for MockFs {
    fn stat_nofollow(&self, path: &Path) -> Result<PathMetadata, FsError> {
        let identity = self
            .identities
            .lock()
            .map_err(|_| FsError::Io(String::from("lock")))?
            .get(path)
            .copied();
        if self
            .dirs
            .lock()
            .map_err(|_| FsError::Io(String::from("lock")))?
            .contains(path)
        {
            return Ok(PathMetadata {
                kind: FsEntryKind::Directory,
                mode: Some(0o755),
                identity,
            });
        }
        if self
            .files
            .lock()
            .map_err(|_| FsError::Io(String::from("lock")))?
            .contains_key(path)
        {
            return Ok(PathMetadata {
                kind: FsEntryKind::RegularFile,
                mode: Some(0o644),
                identity,
            });
        }
        Ok(PathMetadata {
            kind: FsEntryKind::Missing,
            mode: None,
            identity: None,
        })
    }

    fn stat_follow(&self, path: &Path) -> Result<PathMetadata, FsError> {
        self.stat_nofollow(path)
    }

    fn file_identity(&self, path: &Path) -> Result<Option<FileIdentity>, FsError> {
        Ok(self
            .identities
            .lock()
            .map_err(|_| FsError::Io(String::from("lock")))?
            .get(path)
            .copied())
    }

    fn walk_dir(&self, dir: &Path) -> Result<Vec<PathBuf>, FsError> {
        let files = self
            .files
            .lock()
            .map_err(|_| FsError::Io(String::from("lock")))?;
        Ok(files
            .keys()
            .filter(|p| p.starts_with(dir))
            .cloned()
            .collect())
    }

    fn read_bounded(&self, path: &Path, max_bytes: usize) -> Result<BoundedRead, FsError> {
        let files = self
            .files
            .lock()
            .map_err(|_| FsError::Io(String::from("lock")))?;
        let Some(data) = files.get(path) else {
            return Err(FsError::NotFound(path.display().to_string()));
        };
        if data.len() > max_bytes {
            return Ok(BoundedRead::TooLarge {
                bytes: u64::try_from(data.len()).unwrap_or(u64::MAX),
            });
        }
        Ok(BoundedRead::Bytes(data.clone()))
    }

    fn ensure_dir(&self, path: &Path) -> Result<(), FsError> {
        self.dirs
            .lock()
            .map_err(|_| FsError::Io(String::from("lock")))?
            .insert(path.to_path_buf());
        Ok(())
    }

    fn available_space(&self, _path: &Path) -> Result<Option<u64>, FsError> {
        Ok(Some(self.available_bytes))
    }

    fn begin_atomic_stream(
        &self,
        dest: &Path,
        allow_replace: bool,
        _mode: Option<u32>,
    ) -> Result<Box<dyn AtomicWriteStream>, FsError> {
        Ok(Box::new(MockStream {
            files: Arc::clone(&self.files),
            dest: dest.to_path_buf(),
            allow_replace,
            buf: Vec::new(),
            aborted: false,
        }))
    }
}

#[derive(Debug)]
struct FakeTrash {
    available: bool,
    trashed: Mutex<Vec<PathBuf>>,
}

impl FakeTrash {
    const fn new(available: bool) -> Self {
        Self {
            available,
            trashed: Mutex::new(Vec::new()),
        }
    }
}

impl TrashPort for FakeTrash {
    fn is_available(&self) -> bool {
        self.available
    }

    fn move_to_trash(&self, path: &Path) -> Result<TrashedLocation, TrashError> {
        if !self.available {
            return Err(TrashError::Unavailable);
        }
        if let Ok(mut list) = self.trashed.lock() {
            list.push(path.to_path_buf());
        }
        Ok(TrashedLocation {
            path: format!("/mock-trash/{}", path.display()),
        })
    }
}

#[test]
fn diagnostic_catalog_and_exit_classes_and_ssot_bounds_hold() -> Result<(), String> {
    if DIAGNOSTIC_CATALOG.len() != 78 {
        return Err(format!(
            "expected 78 diagnostics, got {}",
            DIAGNOSTIC_CATALOG.len()
        ));
    }
    if ALL_EXIT_CLASSES.len() != 10 {
        return Err(format!(
            "expected 10 exit classes, got {}",
            ALL_EXIT_CLASSES.len()
        ));
    }
    let mut seen = BTreeSet::new();
    for spec in DIAGNOSTIC_CATALOG {
        if !seen.insert(spec.code) {
            return Err(format!("duplicate diagnostic code: {}", spec.code));
        }
        if DiagnosticId::parse(spec.code) != Some(spec.id) {
            return Err(format!("round-trip parse failed for {}", spec.code));
        }
        if spec.id.as_str() != spec.code || spec.id.spec().code != spec.code {
            return Err(format!("spec lookup mismatch for {}", spec.code));
        }
    }

    if ExitClass::Success.combine_batch(ExitClass::TargetRefused) != ExitClass::TargetRefused
        || ExitClass::TargetRefused.combine_batch(ExitClass::VerdictFailed)
            != ExitClass::VerdictFailed
        || ExitClass::VerdictFailed.combine_batch(ExitClass::Failed) != ExitClass::Failed
        || ExitClass::Failed.combine_batch(ExitClass::Environment) != ExitClass::Environment
        || ExitClass::Environment.combine_batch(ExitClass::Internal) != ExitClass::Internal
        || ExitClass::Internal.combine_batch(ExitClass::Usage) != ExitClass::Usage
        || ExitClass::Usage.combine_batch(ExitClass::SignalInt) != ExitClass::SignalInt
    {
        return Err(String::from("exit class batch precedence order violated"));
    }

    let mut h = Sha256::new();
    h.update(WAV_DESCRIPTOR.text.as_bytes());
    let digest = h.finalize().iter().fold(String::new(), |mut acc, b| {
        use core::fmt::Write;
        let _ = write!(acc, "{b:02x}");
        acc
    });
    if digest != "793a05f16ac7f0b07a8d19502692874aaa77b401af2c0ae0edc667e78e2b1247"
        || digest != WAV_DESCRIPTOR.info.sha256
        || all_descriptor_infos() != schema_descriptors()
    {
        return Err(format!("descriptor sha256 mismatch: {digest}"));
    }

    if STEREO_SEPARATION_MIN.to_bits() != STEREO_SEPARATION_LEAST.to_bits()
        || STEREO_SEPARATION_MAX.to_bits() != STEREO_SEPARATION_MOST.to_bits()
        || STEREO_SEPARATION_RENDER_DEFAULT.to_bits() != STEREO_SEPARATION_NEUTRAL.to_bits()
        || STEREO_SEPARATION_PLAY_DEFAULT.to_bits() != STEREO_SEPARATION_NEUTRAL.to_bits()
        || MAX_CHANNEL_NUMBER != MAX_CHANNELS
        || DEFAULT_EXPORT_RATE != EXPORT_RATE
        || MAX_EXPORT_RATE != WAV_MAX_SAMPLE_RATE
        || DEFAULT_DITHER_SEED != DITHER_SEED
        || MAX_WAV_FRAMES != WAV_MAX_FRAMES
        || MAX_MODULE_BYTES != MODULE_MAX_BYTES
    {
        return Err(String::from(
            "schema bounds drifted from engine or wav crate",
        ));
    }

    if all_verbs().len() != 7 || all_options().len() != 24 || all_reflexes().len() != 7 {
        return Err(String::from("unexpected verb/option/reflex counts"));
    }
    let play_diags = verb_diagnostics(VerbId::Play);
    if !play_diags
        .iter()
        .any(|d| d.id == DiagnosticId::RenderMuteOutOfRange)
    {
        return Err(String::from(
            "play verb_diagnostics missing render.mute_out_of_range",
        ));
    }

    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.1, 200.1] {
        let Err(diag) = StereoSeparation::new(bad) else {
            return Err(format!("accepted invalid stereo separation {bad}"));
        };
        if diag.id != DiagnosticId::UsageInvalidValue || !diag.message.contains("0..=200") {
            return Err(format!("unexpected stereo diagnostic: {:?}", diag));
        }
    }
    Ok(())
}

#[test]
fn occupied_path_and_routing_policy_matrices_hold() -> Result<(), String> {
    let same = decide_occupied_path(
        PathOrigin::PersonNamed,
        PathEntryKind::RegularFile,
        true,
        true,
        true,
        "a.xm",
        "lighttracker render --overwrite a.xm -o a.xm",
        Some("lighttracker render a.xm -o a-2.wav"),
    );
    if !matches!(same, OccupiedDecision::Refuse(ref d) if d.id == DiagnosticId::UsageOutputIsInput)
    {
        return Err(format!("expected UsageOutputIsInput, got {same:?}"));
    }

    let dir = decide_occupied_path(
        PathOrigin::PersonNamed,
        PathEntryKind::Directory,
        false,
        true,
        true,
        "out/",
        "cmd",
        None,
    );
    if !matches!(dir, OccupiedDecision::Refuse(ref d) if d.id == DiagnosticId::OutputPathIsDirectory)
    {
        return Err(format!("expected OutputPathIsDirectory, got {dir:?}"));
    }

    if !matches!(
        decide_occupied_path(
            PathOrigin::PersonNamed,
            PathEntryKind::RegularFile,
            false,
            true,
            false,
            "o.wav",
            "cmd",
            None
        ),
        OccupiedDecision::TrashThenWrite
    ) {
        return Err(String::from("person-named + trash should trash"));
    }
    if !matches!(
        decide_occupied_path(
            PathOrigin::PersonNamed,
            PathEntryKind::RegularFile,
            false,
            false,
            false,
            "o.wav",
            "cmd",
            None
        ),
        OccupiedDecision::Refuse(ref d) if d.id == DiagnosticId::OutputPathOccupied
    ) {
        return Err(String::from(
            "person-named without trash or overwrite should refuse",
        ));
    }

    if !matches!(
        decide_occupied_path(
            PathOrigin::DerivedInto,
            PathEntryKind::Symlink,
            false,
            true,
            false,
            "out/a.wav",
            "cmd",
            None
        ),
        OccupiedDecision::Refuse(ref d) if d.id == DiagnosticId::OutputPathOccupied
    ) {
        return Err(String::from(
            "derived path without --overwrite should refuse",
        ));
    }
    if !matches!(
        decide_occupied_path(
            PathOrigin::DerivedInto,
            PathEntryKind::Symlink,
            false,
            true,
            true,
            "out/a.wav",
            "cmd",
            None
        ),
        OccupiedDecision::TrashThenWrite
    ) {
        return Err(String::from(
            "derived path with --overwrite and trash should trash",
        ));
    }
    if !matches!(
        decide_occupied_path(
            PathOrigin::DerivedDefault,
            PathEntryKind::RegularFile,
            false,
            false,
            true,
            "./a.wav",
            "cmd",
            None
        ),
        OccupiedDecision::ReplaceInPlaceAtomic
    ) {
        return Err(String::from(
            "derived path with --overwrite and no trash should replace atomically",
        ));
    }

    if check_free_space(FREE_SPACE_RESERVE_BYTES + 100, 100, "x.wav").is_err() {
        return Err(String::from("exact reserve boundary should pass"));
    }
    let Err(space_err) = check_free_space(FREE_SPACE_RESERVE_BYTES + 99, 100, "x.wav") else {
        return Err(String::from("below reserve boundary must fail"));
    };
    if space_err.id != DiagnosticId::IoInsufficientSpace {
        return Err(format!("expected IoInsufficientSpace, got {:?}", space_err));
    }

    let inputs = vec![String::from("a.xm")];
    let err_overwrite_info = validate_routing(&RoutingInput {
        verb: VerbId::Info,
        input_count: 1,
        input_is_single_stdin: false,
        inputs_display: &inputs,
        output: None,
        into: None,
        overwrite: true,
        explicit_format_non_plain: false,
        to: None,
        dry_run: false,
        stdout_is_terminal: true,
        files_from_stdin: false,
        positional_stdin: false,
    });
    if !matches!(err_overwrite_info, Err(ref d) if d.id == DiagnosticId::UsageInapplicableOption) {
        return Err(format!(
            "expected inapplicable --overwrite on info, got {err_overwrite_info:?}"
        ));
    }

    let err_double_stdin = validate_routing(&RoutingInput {
        verb: VerbId::Check,
        input_count: 1,
        input_is_single_stdin: true,
        inputs_display: &[String::from("-")],
        output: None,
        into: None,
        overwrite: false,
        explicit_format_non_plain: false,
        to: None,
        dry_run: false,
        stdout_is_terminal: false,
        files_from_stdin: true,
        positional_stdin: true,
    });
    if !matches!(err_double_stdin, Err(ref d) if d.id == DiagnosticId::UsageConflictingOptions) {
        return Err(format!(
            "expected double-stdin conflict, got {err_double_stdin:?}"
        ));
    }

    let render_to = |output: Option<&'static str>, to: Option<ExportFormat>, terminal: bool| {
        validate_routing(&RoutingInput {
            verb: VerbId::Render,
            input_count: 1,
            input_is_single_stdin: false,
            inputs_display: &inputs,
            output,
            into: None,
            overwrite: false,
            explicit_format_non_plain: false,
            to,
            dry_run: false,
            stdout_is_terminal: terminal,
            files_from_stdin: false,
            positional_stdin: false,
        })
    };
    let err_ext = render_to(Some("song.aiff"), None, true);
    if !matches!(err_ext, Err(ref d) if d.id == DiagnosticId::TargetUnsupportedOutputExtension && d.exit_class == ExitClass::TargetRefused)
    {
        return Err(format!("expected TargetRefused on .aiff, got {err_ext:?}"));
    }
    let supported_names: &[(&str, ExportFormat)] = &[
        ("song.wav", ExportFormat::Wav),
        ("song.FLAC", ExportFormat::Flac),
        ("song.mp3", ExportFormat::Mp3),
        #[cfg(feature = "vorbis")]
        ("song.Ogg", ExportFormat::Ogg),
        ("song", ExportFormat::Wav),
        ("-", ExportFormat::Wav),
    ];
    for &(name, format) in supported_names {
        let chosen = render_format(None, Some(Path::new(name)));
        if chosen.as_ref().ok() != Some(&format) {
            return Err(format!("{name} chose {chosen:?}, not {format:?}"));
        }
        if name != "-" && render_to(Some(name), None, true).is_err() {
            return Err(format!("render --output {name} was refused"));
        }
    }
    #[cfg(not(feature = "vorbis"))]
    {
        let err_ogg = render_format(None, Some(Path::new("song.Ogg")));
        if !matches!(err_ogg, Err(ref d) if d.id == DiagnosticId::TargetUnsupportedOutputExtension)
        {
            return Err(format!(
                "expected TargetUnsupportedOutputExtension for .Ogg without vorbis, got {err_ogg:?}"
            ));
        }
    }
    if render_format(Some(ExportFormat::Mp3), Some(Path::new("song.aiff"))).ok()
        != Some(ExportFormat::Mp3)
        || render_to(Some("song.aiff"), Some(ExportFormat::Wav), true).is_err()
    {
        return Err(String::from("--to did not override the output's extension"));
    }
    for format in [ExportFormat::Flac, ExportFormat::Mp3] {
        let piped = render_to(Some("-"), Some(format), false);
        let unnamed = render_to(None, Some(format), false);
        let refused = |r: &Result<OutputRoute, lighttracker_cli_core::diagnostics::Diagnostic>| {
            matches!(r, Err(d) if d.id == DiagnosticId::UsageInapplicableOption
                && d.repair.iter().any(|c| c.contains("--output out.")))
        };
        if !refused(&piped) || !refused(&unnamed) {
            return Err(format!("{format:?} to a pipe: {piped:?} / {unnamed:?}"));
        }
    }
    for format in [ExportFormat::Wav, ExportFormat::Ogg] {
        let piped = render_to(Some("-"), Some(format), false);
        if piped != Ok(OutputRoute::StandardOutputBinary) {
            return Err(format!("{format:?} to a pipe: {piped:?}"));
        }
    }

    let ok_term = validate_routing(&RoutingInput {
        verb: VerbId::Render,
        input_count: 1,
        input_is_single_stdin: false,
        inputs_display: &inputs,
        output: None,
        into: None,
        overwrite: false,
        explicit_format_non_plain: false,
        to: None,
        dry_run: false,
        stdout_is_terminal: true,
        files_from_stdin: false,
        positional_stdin: false,
    })
    .map_err(|d| d.message)?;
    if ok_term != OutputRoute::DerivedWorkingDirFile {
        return Err(format!("expected DerivedWorkingDirFile, got {ok_term:?}"));
    }

    let err_tty_bin = validate_routing(&RoutingInput {
        verb: VerbId::Render,
        input_count: 1,
        input_is_single_stdin: false,
        inputs_display: &inputs,
        output: Some("-"),
        into: None,
        overwrite: false,
        explicit_format_non_plain: false,
        to: None,
        dry_run: false,
        stdout_is_terminal: true,
        files_from_stdin: false,
        positional_stdin: false,
    });
    if !matches!(err_tty_bin, Err(ref d) if d.id == DiagnosticId::UsageBinaryStdoutTerminal) {
        return Err(format!(
            "expected binary stdout terminal refusal, got {err_tty_bin:?}"
        ));
    }
    Ok(())
}

#[test]
fn info_check_render_play_and_help_execute_purely_in_process() -> Result<(), String> {
    let fs = MockFs::new(512 * 1024 * 1024);
    let trash = FakeTrash::new(true);
    let mod1 = build_test_mod("Song One", 428, false);
    let mod2 = build_test_mod("Song Two", 380, true);
    fs.insert_dir("songs")?;
    fs.insert_file("songs/track10.mod", mod2.clone())?;
    fs.insert_file("songs/track2.mod", mod1.clone())?;
    fs.insert_file("songs/notes.txt", b"ignored".to_vec())?;
    fs.insert_file("broken.mod", b"not a valid module".to_vec())?;

    let json_enc: InfoReportEncoder<'_> =
        &|recs, _ec| serde_json::to_vec_pretty(recs).map_err(|e| e.to_string());
    let info_resp = run_info(
        &InfoRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("songs"))],
            output: Some(PathBuf::from("report.json")),
            overwrite: false,
            dry_run: false,
            jobs: JobCount::ONE,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &fs,
        &trash,
        None,
        Some(json_enc),
    );
    let Response::Ok {
        value: info_val,
        exit_class: info_exit,
        ..
    } = info_resp
    else {
        return Err(format!("expected info Ok, got {info_resp:?}"));
    };
    if info_exit != ExitClass::Success || info_val.records.len() != 2 {
        return Err(format!("unexpected info result: {info_val:?}"));
    }
    if info_val.records.first().map(|r| r.title.as_str()) != Some("Song One")
        || info_val.output_confirmation.is_none()
        || fs.get_file("report.json").is_none()
    {
        return Err(String::from(
            "info folder ordering or report confirmation mismatch",
        ));
    }

    let check_resp = run_check(
        &CheckRequest {
            inputs: vec![
                InputOperand::Path(PathBuf::from("songs/track2.mod")),
                InputOperand::Path(PathBuf::from("songs/track10.mod")),
                InputOperand::Path(PathBuf::from("missing.mod")),
            ],
            fail_on: FailOnSeverity::Warning,
            to: Some(ExportFormat::Wav),
            rate: SampleRate::new(EXPORT_RATE).map_err(|d| d.message)?,
            output: None,
            overwrite: false,
            dry_run: false,
            jobs: JobCount::ONE,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &fs,
        &trash,
        None,
        None,
    );
    let Response::Ok {
        value: check_val,
        exit_class: check_exit,
        ..
    } = check_resp
    else {
        return Err(format!("expected check Ok, got {check_resp:?}"));
    };
    if check_exit != ExitClass::VerdictFailed || check_val.records.len() != 3 {
        return Err(format!("unexpected check verdict: {check_val:?}"));
    }
    let verdicts: Vec<CheckVerdict> = check_val.records.iter().map(|r| r.verdict).collect();
    if verdicts
        != vec![
            CheckVerdict::Passed,
            CheckVerdict::Failed,
            CheckVerdict::Failed,
        ]
    {
        return Err(format!("unexpected per-input verdicts: {verdicts:?}"));
    }

    let render_req = RenderRequest {
        inputs: vec![InputOperand::Path(PathBuf::from("songs/track2.mod"))],
        output: Some(PathBuf::from("out.wav")),
        into: None,
        overwrite: false,
        dry_run: true,
        jobs: JobCount::ONE,
        rate: SampleRate::new(EXPORT_RATE).map_err(|d| d.message)?,
        muted: vec![ChannelNumber::new(9).map_err(|d| d.message)?],
        stereo_separation: StereoSeparation::new(50.0).map_err(|d| d.message)?,
        song: SongNumber::FIRST,
        interpolation: INTERPOLATION_DEFAULT,
        mod_filter: MOD_FILTER_DEFAULT,
        play_as: PLAY_AS_DEFAULT,
        seed: DitherSeed::default_seed(),
        explicit_seed: false,
        to: None,
        explicit_format_non_plain: false,
        files_from_stdin: false,
    };
    let plan_resp = run_render(&render_req, &fs, &trash, None, true, None);
    let Response::Planned {
        plan,
        exit_class: plan_exit,
    } = plan_resp
    else {
        return Err(format!("expected render Planned, got {plan_resp:?}"));
    };
    if plan_exit != ExitClass::Success
        || plan.losses.is_empty()
        || plan.cost.free_space_reserve_bytes != FREE_SPACE_RESERVE_BYTES
        || fs.get_file("out.wav").is_some()
    {
        return Err(format!("unexpected render dry-run plan: {plan:?}"));
    }

    let mut live_req = render_req;
    live_req.dry_run = false;
    let render_resp = run_render(&live_req, &fs, &trash, None, true, None);
    let Response::Ok {
        value: recs,
        exit_class: ren_exit,
        warnings: ren_warn,
    } = render_resp
    else {
        return Err(format!("expected render Ok, got {render_resp:?}"));
    };
    if ren_exit != ExitClass::Success || recs.len() != 1 {
        return Err(format!("unexpected render output: {recs:?}"));
    }
    let Some(wav_bytes) = fs.get_file("out.wav") else {
        return Err(String::from("render did not write out.wav"));
    };
    if wav_bytes.get(0..4) != Some(b"RIFF") || wav_bytes.get(8..12) != Some(b"WAVE") {
        return Err(String::from("written file missing RIFF/WAVE header"));
    }
    if !ren_warn
        .iter()
        .any(|d| d.id == DiagnosticId::RenderMuteOutOfRange)
        || !ren_warn
            .iter()
            .any(|d| d.id == DiagnosticId::ExportLossyWav)
    {
        return Err(format!("missing expected render warnings: {ren_warn:?}"));
    }

    let mut rec_audio = RecordingAudioOutput::new(
        AudioStreamConfig {
            sample_rate: 44_100,
            channels: 2,
            sample_format: OutputSampleFormat::F32,
        },
        vec![64, 128, 257],
    );
    let play_req = PlayRequest {
        inputs: vec![
            InputOperand::Path(PathBuf::from("songs/track2.mod")),
            InputOperand::Path(PathBuf::from("songs/track10.mod")),
        ],
        dry_run: false,
        muted: Vec::new(),
        stereo_separation: StereoSeparation::new(50.0).map_err(|d| d.message)?,
        song: SongNumber::FIRST,
        interpolation: INTERPOLATION_DEFAULT,
        mod_filter: MOD_FILTER_DEFAULT,
        play_as: PLAY_AS_DEFAULT,
        files_from_stdin: false,
    };
    let play_resp = run_play(&play_req, &fs, &mut rec_audio, None);
    let Response::Ok {
        value: play_recs,
        exit_class: play_exit,
        ..
    } = play_resp
    else {
        return Err(format!("expected play Ok, got {play_resp:?}"));
    };
    if play_exit != ExitClass::Success || play_recs.len() != 2 {
        return Err(format!("unexpected play outcome: {play_recs:?}"));
    }
    let expected_frames: u64 = play_recs.iter().map(|r| r.frames).sum();
    let mut ref_left = Vec::new();
    let mut ref_right = Vec::new();
    for raw in [&mod1, &mod2] {
        let s = Song::open(raw).map_err(|e| e.to_string())?;
        let pass = s.measure_pass(44_100.0);
        let f = usize::try_from(pass.frames()).map_err(|_| String::from("frame count overflow"))?;
        let mut eng = s.engine(44_100.0, PlaybackMode::Pass, Some(&pass));
        eng.set_stereo_separation(50.0).map_err(|e| e.to_string())?;
        let mut l = vec![0.0_f32; f];
        let mut r = vec![0.0_f32; f];
        eng.render(&mut l, &mut r, f, 0)
            .map_err(|e| e.to_string())?;
        ref_left.extend_from_slice(&l);
        ref_right.extend_from_slice(&r);
    }
    let recorded = rec_audio.recorded_f32();
    let exp_usize = usize::try_from(expected_frames).unwrap_or(0);
    if recorded.len() < exp_usize * 2 {
        return Err(format!("recorded too few samples: {}", recorded.len()));
    }
    for i in 0..exp_usize {
        let got_l = recorded.get(i * 2).copied().unwrap_or(f32::NAN);
        let got_r = recorded.get(i * 2 + 1).copied().unwrap_or(f32::NAN);
        let want_l = ref_left.get(i).copied().unwrap_or(f32::NAN);
        let want_r = ref_right.get(i).copied().unwrap_or(f32::NAN);
        if got_l.to_bits() != want_l.to_bits() || got_r.to_bits() != want_r.to_bits() {
            return Err(format!("play frame {i} diverged from Engine::render"));
        }
    }

    let mut no_audio = RecordingAudioOutput::unavailable("no audio device attached");
    let env_resp = run_play(&play_req, &fs, &mut no_audio, None);
    if !matches!(
        env_resp,
        Response::Err {
            exit_class: ExitClass::Environment,
            ref diagnostics,
        } if diagnostics.first().is_some_and(|d| d.id == DiagnosticId::EnvAudioUnavailable)
    ) {
        return Err(format!("expected EnvAudioUnavailable, got {env_resp:?}"));
    }

    let mut flaky_audio = RecordingAudioOutput::new(
        AudioStreamConfig {
            sample_rate: 44_100,
            channels: 2,
            sample_format: OutputSampleFormat::F32,
        },
        vec![64],
    )
    .with_mid_stream_error_at(1);
    let lost_resp = run_play(&play_req, &fs, &mut flaky_audio, None);
    if !matches!(
        lost_resp,
        Response::Err {
            exit_class: ExitClass::Environment,
            ref diagnostics,
        } if diagnostics.first().is_some_and(|d| d.id == DiagnosticId::EnvAudioStreamLost)
    ) {
        return Err(format!("expected EnvAudioStreamLost, got {lost_resp:?}"));
    }

    let Response::Ok { value: desc, .. } = run_describe(false) else {
        return Err(String::from("describe did not return Ok"));
    };
    #[cfg(feature = "vorbis")]
    let expected_formats = 4;
    #[cfg(not(feature = "vorbis"))]
    let expected_formats = 3;
    if desc.verbs.len() != 7
        || desc.diagnostics.len() != 78
        || desc.format_descriptors.len() != expected_formats
    {
        return Err(String::from("describe document incomplete"));
    }
    if !matches!(
        run_explain("output.path_occupied", false),
        Response::Ok { .. }
    ) {
        return Err(String::from("explain failed on valid diagnostic ID"));
    }
    if !matches!(
        run_explain("output.path_ocupied", false),
        Response::Err {
            exit_class: ExitClass::Usage,
            ..
        }
    ) {
        return Err(String::from("explain did not refuse unknown diagnostic ID"));
    }
    let Response::Ok { value: help, .. } = run_help(&[String::from("trash")], false) else {
        return Err(String::from("help did not return Ok"));
    };
    if help.matches.is_empty() {
        return Err(String::from("help keyword search returned no trash hits"));
    }

    let empty_check = run_check(
        &CheckRequest {
            inputs: Vec::new(),
            fail_on: FailOnSeverity::Error,
            to: None,
            rate: SampleRate::new(EXPORT_RATE).map_err(|d| d.message)?,
            output: None,
            overwrite: false,
            dry_run: false,
            jobs: JobCount::ONE,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &fs,
        &trash,
        None,
        None,
    );
    if !matches!(
        empty_check,
        Response::Err {
            exit_class: ExitClass::VerdictFailed,
            ..
        }
    ) {
        return Err(format!("empty check failed open: {empty_check:?}"));
    }

    let mut dummy_audio = RecordingAudioOutput::unavailable("unused");
    let empty_play = run_play(
        &PlayRequest {
            inputs: Vec::new(),
            dry_run: false,
            muted: Vec::new(),
            stereo_separation: StereoSeparation::new(100.0).map_err(|d| d.message)?,
            song: SongNumber::FIRST,
            interpolation: INTERPOLATION_DEFAULT,
            mod_filter: MOD_FILTER_DEFAULT,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &fs,
        &mut dummy_audio,
        None,
    );
    if !matches!(
        empty_play,
        Response::Err {
            exit_class: ExitClass::Failed,
            ref diagnostics,
        } if !diagnostics.is_empty()
    ) {
        return Err(format!(
            "empty play must return Failed with diagnostic: {empty_play:?}"
        ));
    }

    let double_stdin_play = run_play(
        &PlayRequest {
            inputs: vec![InputOperand::StandardInput],
            dry_run: false,
            muted: Vec::new(),
            stereo_separation: StereoSeparation::new(100.0).map_err(|d| d.message)?,
            song: SongNumber::FIRST,
            interpolation: INTERPOLATION_DEFAULT,
            mod_filter: MOD_FILTER_DEFAULT,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: true,
        },
        &fs,
        &mut dummy_audio,
        Some(&mod1),
    );
    if !matches!(
        double_stdin_play,
        Response::Err {
            exit_class: ExitClass::Usage,
            ref diagnostics,
        } if diagnostics.first().is_some_and(|d| d.id == DiagnosticId::UsageConflictingOptions)
    ) {
        return Err(format!(
            "play double-stdin must refuse: {double_stdin_play:?}"
        ));
    }

    let tight_fs = MockFs::new(FREE_SPACE_RESERVE_BYTES + 16_000);
    tight_fs.insert_dir("songs")?;
    tight_fs.insert_file("songs/a.mod", mod1)?;
    tight_fs.insert_file("songs/b.mod", mod2)?;
    let tight_res = run_render(
        &RenderRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("songs"))],
            output: None,
            into: Some(PathBuf::from("tight-out")),
            overwrite: false,
            dry_run: false,
            jobs: JobCount::ONE,
            rate: SampleRate::new(EXPORT_RATE).map_err(|d| d.message)?,
            muted: Vec::new(),
            stereo_separation: StereoSeparation::new(100.0).map_err(|d| d.message)?,
            song: SongNumber::FIRST,
            interpolation: INTERPOLATION_DEFAULT,
            mod_filter: MOD_FILTER_DEFAULT,
            play_as: PLAY_AS_DEFAULT,
            seed: DitherSeed::default_seed(),
            explicit_seed: false,
            to: None,
            explicit_format_non_plain: false,
            files_from_stdin: false,
        },
        &tight_fs,
        &trash,
        None,
        true,
        None,
    );
    if !matches!(
        tight_res,
        Response::Err {
            exit_class: ExitClass::Failed,
            ref diagnostics,
        } if diagnostics.first().is_some_and(|d| d.id == DiagnosticId::IoInsufficientSpace)
    ) {
        return Err(format!(
            "expected summed --into IoInsufficientSpace, got {tight_res:?}"
        ));
    }
    if tight_fs
        .stat_nofollow(Path::new("tight-out"))
        .map_err(|e| e.to_string())?
        .kind
        != FsEntryKind::Missing
    {
        return Err(String::from(
            "--into directory was created before space check failed",
        ));
    }

    let same_fs = MockFs::new(512 * 1024 * 1024);
    same_fs.insert_file("good.mod", build_test_mod("Good", 428, false))?;
    same_fs.insert_file("broken.mod", b"not-a-module".to_vec())?;
    let base_render =
        |input: &str, output: &str, to: Option<ExportFormat>, dry_run: bool| RenderRequest {
            inputs: vec![InputOperand::Path(PathBuf::from(input))],
            output: Some(PathBuf::from(output)),
            into: None,
            overwrite: true,
            dry_run,
            jobs: JobCount::ONE,
            rate: SampleRate::DEFAULT,
            muted: Vec::new(),
            stereo_separation: StereoSeparation::RENDER_DEFAULT,
            song: SongNumber::FIRST,
            interpolation: INTERPOLATION_DEFAULT,
            mod_filter: MOD_FILTER_DEFAULT,
            play_as: PLAY_AS_DEFAULT,
            seed: DitherSeed::default_seed(),
            explicit_seed: false,
            to,
            explicit_format_non_plain: false,
            files_from_stdin: false,
        };
    for req in [
        base_render("good.mod", "good.mod", None, false),
        base_render("broken.mod", "broken.mod", Some(ExportFormat::Wav), false),
        base_render("broken.mod", "broken.mod", Some(ExportFormat::Wav), true),
    ] {
        let r = run_render(&req, &same_fs, &trash, None, true, None);
        if !matches!(
            r,
            Response::Err {
                exit_class: ExitClass::Usage,
                ref diagnostics,
            } if diagnostics.first().is_some_and(|d| d.id == DiagnosticId::UsageOutputIsInput)
        ) {
            return Err(format!("expected render UsageOutputIsInput, got {r:?}"));
        }
    }

    same_fs.insert_file("occupied.wav", b"old".to_vec())?;
    let no_trash = FakeTrash::new(false);
    let mut broken_occ = base_render("broken.mod", "occupied.wav", None, true);
    broken_occ.overwrite = false;
    let plan_broken_occ = run_render(&broken_occ, &same_fs, &no_trash, None, true, None);
    if !matches!(
        plan_broken_occ,
        Response::Planned { ref plan, exit_class: ExitClass::Failed }
            if plan.refusals.iter().any(|d| d.id == DiagnosticId::OutputPathOccupied)
    ) {
        return Err(format!(
            "render -n omitted OutputPathOccupied when input failed: {plan_broken_occ:?}"
        ));
    }

    let mut unavailable_audio = RecordingAudioOutput::unavailable("no sound card");
    let play_dry = run_play(
        &PlayRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("good.mod"))],
            dry_run: true,
            muted: Vec::new(),
            stereo_separation: StereoSeparation::PLAY_DEFAULT,
            song: SongNumber::FIRST,
            interpolation: INTERPOLATION_DEFAULT,
            mod_filter: MOD_FILTER_DEFAULT,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &same_fs,
        &mut unavailable_audio,
        None,
    );
    if !matches!(
        play_dry,
        Response::Planned { ref plan, exit_class: ExitClass::Environment }
            if plan.refusals.iter().any(|d| d.id == DiagnosticId::EnvAudioUnavailable)
    ) {
        return Err(format!(
            "play -n did not predict EnvAudioUnavailable: {play_dry:?}"
        ));
    }

    let stdin_inputs = vec![String::from("-")];
    let stdin_dash = validate_routing(&RoutingInput {
        verb: VerbId::Render,
        input_count: 1,
        input_is_single_stdin: true,
        inputs_display: &stdin_inputs,
        output: Some("-"),
        into: None,
        overwrite: false,
        explicit_format_non_plain: false,
        to: None,
        dry_run: false,
        stdout_is_terminal: true,
        files_from_stdin: false,
        positional_stdin: true,
    });
    if !matches!(
        stdin_dash,
        Err(ref d) if d.id == DiagnosticId::UsageBinaryStdoutTerminal
            && d.repair.first().is_some_and(|r| r.contains("--output out.wav"))
    ) {
        return Err(format!(
            "stdin render - --output - repair was not runnable: {stdin_dash:?}"
        ));
    }

    let exact_reserve_fs = MockFs::new(FREE_SPACE_RESERVE_BYTES + 500);
    exact_reserve_fs.insert_file("good.mod", build_test_mod("Good", 428, false))?;
    let info_plan = run_info(
        &InfoRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("good.mod"))],
            output: Some(PathBuf::from("info.txt")),
            overwrite: false,
            dry_run: true,
            jobs: JobCount::ONE,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &exact_reserve_fs,
        &trash,
        None,
        None,
    );
    if !matches!(
        info_plan,
        Response::Planned { ref plan, exit_class: ExitClass::Success }
            if plan.refusals.is_empty() && plan.cost.bytes == 0
    ) {
        return Err(format!(
            "info -n refused within reserve + 500 despite cost.bytes == 0: {info_plan:?}"
        ));
    }
    Ok(())
}

#[test]
fn play_sounds_the_song_and_reads_asked_for_and_refuses_a_song_the_file_lacks() -> Result<(), String>
{
    let fs = MockFs::new(512 * 1024 * 1024);
    let two = build_two_song_mod();
    fs.insert_file("two.mod", two.clone())?;
    let song = Song::open(&two).map_err(|e| e.to_string())?;
    if song.song_count() != 2 {
        return Err(format!(
            "the fixture holds {} songs, not 2",
            song.song_count()
        ));
    }
    let config = AudioStreamConfig {
        sample_rate: 44_100,
        channels: 2,
        sample_format: OutputSampleFormat::F32,
    };
    let request = |number: usize, dry_run: bool| -> Result<PlayRequest, String> {
        Ok(PlayRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("two.mod"))],
            dry_run,
            muted: Vec::new(),
            stereo_separation: StereoSeparation::PLAY_DEFAULT,
            song: SongNumber::new(number).map_err(|d| d.message)?,
            interpolation: InterpolationMode::Cubic,
            mod_filter: MOD_FILTER_DEFAULT,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        })
    };
    let rendered = |mode: InterpolationMode| -> Result<(u64, Vec<u32>), String> {
        let pass = song
            .measure_subsong_pass(1, 44_100.0)
            .map_err(|e| e.to_string())?;
        let frames = usize::try_from(pass.frames()).map_err(|e| e.to_string())?;
        let mut engine = song
            .engine_for_subsong(1, 44_100.0, PlaybackMode::Pass, Some(&pass))
            .map_err(|e| e.to_string())?;
        engine
            .set_stereo_separation(StereoSeparation::PLAY_DEFAULT.get())
            .map_err(|e| e.to_string())?;
        engine.set_interpolation(mode);
        let (mut left, mut right) = (vec![0.0_f32; frames], vec![0.0_f32; frames]);
        engine
            .render(&mut left, &mut right, frames, 0)
            .map_err(|e| e.to_string())?;
        let bits = left
            .iter()
            .zip(&right)
            .flat_map(|(l, r)| [l.to_bits(), r.to_bits()])
            .collect();
        Ok((pass.frames(), bits))
    };

    let (frames, cubic) = rendered(InterpolationMode::Cubic)?;
    if rendered(InterpolationMode::Linear)?.1 == cubic {
        return Err(String::from(
            "the fixture reads alike linearly and cubically",
        ));
    }
    let mut recorded = RecordingAudioOutput::new(config, vec![64, 128, 257]);
    let played = run_play(&request(2, false)?, &fs, &mut recorded, None);
    let Response::Ok {
        value: records,
        exit_class: ExitClass::Success,
        ..
    } = played
    else {
        return Err(format!("expected play Ok, got {played:?}"));
    };
    if records.first().map(|r| (r.song, r.interpolation, r.frames)) != Some((2, "cubic", frames)) {
        return Err(format!(
            "the record does not name song 2 read cubically: {records:?}"
        ));
    }
    let heard: Vec<u32> = recorded
        .recorded_f32()
        .iter()
        .take(cubic.len())
        .map(|s| s.to_bits())
        .collect();
    if heard != cubic {
        return Err(String::from(
            "song 2 sounded otherwise than the engine renders it cubically",
        ));
    }

    for dry_run in [true, false] {
        let mut silent = RecordingAudioOutput::new(config, vec![64]);
        let refused = run_play(&request(3, dry_run)?, &fs, &mut silent, None);
        let diagnostics = match refused {
            Response::Planned { plan, exit_class } => (exit_class, plan.refusals),
            Response::Err {
                diagnostics,
                exit_class,
            } => (exit_class, diagnostics),
            Response::Ok { .. } => return Err(format!("--song 3 played (dry run {dry_run})")),
        };
        let named = diagnostics
            .1
            .iter()
            .any(|d| d.id == DiagnosticId::RenderSongOutOfRange && d.message.contains("2 song(s)"));
        if diagnostics.0 != ExitClass::Failed || !named || !silent.recorded_f32().is_empty() {
            return Err(format!(
                "--song 3 not refused (dry run {dry_run}): {diagnostics:?}"
            ));
        }
    }
    Ok(())
}

#[test]
fn play_and_render_apply_mod_filter_model_to_mod_audio() -> Result<(), String> {
    let fs = MockFs::new(512 * 1024 * 1024);
    let trash = FakeTrash::new(true);
    let raw = build_test_mod("Amiga Filter", 428, false);
    fs.insert_file("a.mod", raw.clone())?;
    let song = Song::open(&raw).map_err(|e| e.to_string())?;
    let render_ref = |model: ModFilter| -> Result<Vec<u32>, String> {
        let pass = song.measure_pass(44_100.0);
        let frames = usize::try_from(pass.frames()).map_err(|e| e.to_string())?;
        let mut engine = song.engine(44_100.0, PlaybackMode::Pass, Some(&pass));
        engine
            .set_stereo_separation(StereoSeparation::PLAY_DEFAULT.get())
            .map_err(|e| e.to_string())?;
        engine.set_mod_filter(model);
        let (mut left, mut right) = (vec![0.0_f32; frames], vec![0.0_f32; frames]);
        engine
            .render(&mut left, &mut right, frames, 0)
            .map_err(|e| e.to_string())?;
        Ok(left
            .iter()
            .zip(&right)
            .flat_map(|(l, r)| [l.to_bits(), r.to_bits()])
            .collect())
    };
    let off_bits = render_ref(ModFilter::Off)?;
    let a500_bits = render_ref(ModFilter::A500)?;
    if off_bits == a500_bits {
        return Err(String::from(
            "MOD fixture renders identically with Off and A500",
        ));
    }
    let mut rec = RecordingAudioOutput::new(
        AudioStreamConfig {
            sample_rate: 44_100,
            channels: 2,
            sample_format: OutputSampleFormat::F32,
        },
        vec![64, 128, 257],
    );
    let play_resp = run_play(
        &PlayRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("a.mod"))],
            dry_run: false,
            muted: Vec::new(),
            stereo_separation: StereoSeparation::PLAY_DEFAULT,
            song: SongNumber::FIRST,
            interpolation: INTERPOLATION_DEFAULT,
            mod_filter: ModFilter::A500,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &fs,
        &mut rec,
        None,
    );
    let Response::Ok {
        value: play_recs,
        exit_class: ExitClass::Success,
        ..
    } = play_resp
    else {
        return Err(format!("expected play Ok, got {play_resp:?}"));
    };
    if play_recs.first().map(|r| r.mod_filter) != Some("a500") {
        return Err(format!("play record did not name a500: {play_recs:?}"));
    }
    let heard: Vec<u32> = rec
        .recorded_f32()
        .iter()
        .take(a500_bits.len())
        .map(|s| s.to_bits())
        .collect();
    if heard != a500_bits {
        return Err(String::from(
            "play --mod-filter a500 diverged from Engine::render",
        ));
    }

    let make_render = |out: &str, mod_filter: ModFilter| RenderRequest {
        inputs: vec![InputOperand::Path(PathBuf::from("a.mod"))],
        output: Some(PathBuf::from(out)),
        into: None,
        overwrite: false,
        dry_run: false,
        rate: SampleRate::DEFAULT,
        muted: Vec::new(),
        stereo_separation: StereoSeparation::RENDER_DEFAULT,
        song: SongNumber::FIRST,
        interpolation: INTERPOLATION_DEFAULT,
        mod_filter,
        play_as: PLAY_AS_DEFAULT,
        seed: DitherSeed::default_seed(),
        explicit_seed: false,
        to: None,
        explicit_format_non_plain: false,
        jobs: JobCount::ONE,
        files_from_stdin: false,
    };
    let r_off = run_render(
        &make_render("off.wav", ModFilter::Off),
        &fs,
        &trash,
        None,
        true,
        None,
    );
    let r_a500 = run_render(
        &make_render("a500.wav", ModFilter::A500),
        &fs,
        &trash,
        None,
        true,
        None,
    );
    let Response::Ok {
        value: a500_recs,
        exit_class: ExitClass::Success,
        ..
    } = r_a500
    else {
        return Err(format!("expected render a500 Ok, got {r_a500:?}"));
    };
    if !matches!(
        r_off,
        Response::Ok {
            exit_class: ExitClass::Success,
            ..
        }
    ) || a500_recs.first().map(|r| r.mod_filter) != Some("a500")
    {
        return Err(format!("unexpected render records: {a500_recs:?}"));
    }
    if fs.get_file("off.wav") == fs.get_file("a500.wav") {
        return Err(String::from(
            "render --mod-filter a500 matched Off WAV bytes",
        ));
    }
    Ok(())
}

fn build_play_as_xm() -> Vec<u8> {
    let mut out = vec![0_u8; 336];
    let put = |buf: &mut [u8], at: usize, src: &[u8]| {
        if let Some(dst) = buf.get_mut(at..at + src.len()) {
            dst.copy_from_slice(src);
        }
    };
    put(&mut out, 0, b"Extended Module: ");
    put(&mut out, 17, b"Play as");
    put(&mut out, 37, &[0x1a]);
    put(&mut out, 38, b"FastTracker v2.00   ");
    put(&mut out, 58, &0x0104_u16.to_le_bytes());
    put(&mut out, 60, &276_u32.to_le_bytes());
    put(&mut out, 64, &1_u16.to_le_bytes());
    put(&mut out, 68, &1_u16.to_le_bytes());
    put(&mut out, 70, &1_u16.to_le_bytes());
    put(&mut out, 72, &1_u16.to_le_bytes());
    put(&mut out, 74, &1_u16.to_le_bytes());
    put(&mut out, 76, &1_u16.to_le_bytes());
    put(&mut out, 78, &122_u16.to_le_bytes());
    out.extend_from_slice(&9_u32.to_le_bytes());
    out.push(0);
    out.extend_from_slice(&8_u16.to_le_bytes());
    out.extend_from_slice(&10_u16.to_le_bytes());
    out.extend_from_slice(&[0x83, 49, 1, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80]);

    let mut inst = vec![0_u8; 263];
    put(&mut inst, 0, &263_u32.to_le_bytes());
    put(&mut inst, 27, &1_u16.to_le_bytes());
    put(&mut inst, 29, &40_u32.to_le_bytes());
    out.extend_from_slice(&inst);

    let mut smp = vec![0_u8; 40];
    put(&mut smp, 0, &128_u32.to_le_bytes());
    put(&mut smp, 8, &128_u32.to_le_bytes());
    put(&mut smp, 12, &[64, 0, 1, 128]);
    out.extend_from_slice(&smp);

    let mut pcm = vec![0_u8; 128];
    put(&mut pcm, 0, &[0x60]);
    put(&mut pcm, 64, &[0x40]);
    out.extend_from_slice(&pcm);
    out
}

#[test]
fn info_check_render_and_play_apply_play_as_mode() -> Result<(), String> {
    let fs = MockFs::new(512 * 1024 * 1024);
    let trash = FakeTrash::new(true);
    let raw = build_play_as_xm();
    fs.insert_file("play_as.xm", raw.clone())?;

    let info_len = |play_as: PlayAs| -> Result<f64, String> {
        let resp = run_info(
            &InfoRequest {
                inputs: vec![InputOperand::Path(PathBuf::from("play_as.xm"))],
                output: None,
                overwrite: false,
                dry_run: false,
                jobs: JobCount::ONE,
                play_as,
                files_from_stdin: false,
            },
            &fs,
            &trash,
            None,
            None,
        );
        let Response::Ok {
            value,
            exit_class: ExitClass::Success,
            ..
        } = resp
        else {
            return Err(format!("expected info Ok for {play_as:?}, got {resp:?}"));
        };
        value
            .records
            .first()
            .map(|r| r.length_seconds)
            .ok_or_else(|| String::from("missing info record"))
    };
    let len_tracker = info_len(PlayAs::Tracker)?;
    let len_openmpt = info_len(PlayAs::Openmpt)?;
    if len_tracker.to_bits() == len_openmpt.to_bits() {
        return Err(format!(
            "info --play-as openmpt matched tracker length ({len_tracker})"
        ));
    }

    let check_resp = run_check(
        &CheckRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("play_as.xm"))],
            fail_on: FailOnSeverity::Error,
            to: None,
            rate: SampleRate::DEFAULT,
            output: None,
            overwrite: false,
            dry_run: false,
            jobs: JobCount::ONE,
            play_as: PlayAs::Openmpt,
            files_from_stdin: false,
        },
        &fs,
        &trash,
        None,
        None,
    );
    if !matches!(
        check_resp,
        Response::Ok {
            exit_class: ExitClass::Success,
            ..
        }
    ) {
        return Err(format!("check --play-as openmpt failed: {check_resp:?}"));
    }

    let make_render = |out: &str, play_as: PlayAs| RenderRequest {
        inputs: vec![InputOperand::Path(PathBuf::from("play_as.xm"))],
        output: Some(PathBuf::from(out)),
        into: None,
        overwrite: false,
        dry_run: false,
        rate: SampleRate::DEFAULT,
        muted: Vec::new(),
        stereo_separation: StereoSeparation::RENDER_DEFAULT,
        song: SongNumber::FIRST,
        interpolation: INTERPOLATION_DEFAULT,
        mod_filter: MOD_FILTER_DEFAULT,
        play_as,
        seed: DitherSeed::default_seed(),
        explicit_seed: false,
        to: None,
        explicit_format_non_plain: false,
        jobs: JobCount::ONE,
        files_from_stdin: false,
    };
    let r_tracker = run_render(
        &make_render("tracker.wav", PlayAs::Tracker),
        &fs,
        &trash,
        None,
        true,
        None,
    );
    let r_openmpt = run_render(
        &make_render("openmpt.wav", PlayAs::Openmpt),
        &fs,
        &trash,
        None,
        true,
        None,
    );
    let Response::Ok {
        value: openmpt_recs,
        exit_class: ExitClass::Success,
        ..
    } = r_openmpt
    else {
        return Err(format!("expected render openmpt Ok, got {r_openmpt:?}"));
    };
    if !matches!(
        r_tracker,
        Response::Ok {
            exit_class: ExitClass::Success,
            ..
        }
    ) || openmpt_recs.first().map(|r| r.play_as) != Some("openmpt")
    {
        return Err(format!("unexpected render records: {openmpt_recs:?}"));
    }
    if fs.get_file("tracker.wav") == fs.get_file("openmpt.wav") {
        return Err(String::from(
            "render --play-as openmpt matched tracker WAV bytes",
        ));
    }

    let song = Song::open_with(&raw, PlayAs::Openmpt).map_err(|e| e.to_string())?;
    let pass = song.measure_pass(44_100.0);
    let frames = usize::try_from(pass.frames()).map_err(|e| e.to_string())?;
    let mut engine = song.engine(44_100.0, PlaybackMode::Pass, Some(&pass));
    let (mut left, mut right) = (vec![0.0_f32; frames], vec![0.0_f32; frames]);
    engine
        .render(&mut left, &mut right, frames, 0)
        .map_err(|e| e.to_string())?;
    let want: Vec<u32> = left
        .iter()
        .zip(&right)
        .flat_map(|(l, r)| [l.to_bits(), r.to_bits()])
        .collect();
    let mut rec = RecordingAudioOutput::new(
        AudioStreamConfig {
            sample_rate: 44_100,
            channels: 2,
            sample_format: OutputSampleFormat::F32,
        },
        vec![64, 128, 257],
    );
    let play_resp = run_play(
        &PlayRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("play_as.xm"))],
            dry_run: false,
            muted: Vec::new(),
            stereo_separation: StereoSeparation::PLAY_DEFAULT,
            song: SongNumber::FIRST,
            interpolation: INTERPOLATION_DEFAULT,
            mod_filter: MOD_FILTER_DEFAULT,
            play_as: PlayAs::Openmpt,
            files_from_stdin: false,
        },
        &fs,
        &mut rec,
        None,
    );
    let Response::Ok {
        value: play_recs,
        exit_class: ExitClass::Success,
        ..
    } = play_resp
    else {
        return Err(format!("expected play openmpt Ok, got {play_resp:?}"));
    };
    if play_recs.first().map(|r| r.play_as) != Some("openmpt") {
        return Err(format!("play record did not name openmpt: {play_recs:?}"));
    }
    let heard: Vec<u32> = rec
        .recorded_f32()
        .iter()
        .take(want.len())
        .map(|s| s.to_bits())
        .collect();
    if heard != want {
        return Err(String::from(
            "play --play-as openmpt diverged from Song::open_with",
        ));
    }
    Ok(())
}
