use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lighttracker_cli_core::diagnostics::{DiagnosticId, ExitClass};
use lighttracker_cli_core::help::run_describe;
use lighttracker_cli_core::inspect::{CheckReportEncoder, InfoReportEncoder, run_check, run_info};
use lighttracker_cli_core::options::{
    DitherSeed, JobCount, SampleRate, SongNumber, StereoSeparation,
};
use lighttracker_cli_core::ports::{
    AtomicWriteStream, BoundedRead, FileIdentity, FsEntryKind, FsError, FsPort, PathMetadata,
    TrashError, TrashPort, TrashedLocation,
};
use lighttracker_cli_core::render::run_render;
use lighttracker_cli_core::request::{
    CheckRequest, FailOnSeverity, InfoRequest, InputOperand, RenderRequest, Response,
};
use lighttracker_cli_core::routing::{OutputRoute, RoutingInput, validate_routing};
use lighttracker_cli_core::schema::{
    OptionId, STEREO_SEPARATION_PLAY_DEFAULT, STEREO_SEPARATION_RENDER_DEFAULT, VerbId,
    all_options, option_default_for_verb,
};
use lighttracker_engine::{
    INTERPOLATION_DEFAULT, MAX_CHANNELS, MOD_FILTER_DEFAULT, PLAY_AS_DEFAULT,
    STEREO_SEPARATION_LEAST, STEREO_SEPARATION_MOST, STEREO_SEPARATION_NEUTRAL,
};
use lighttracker_wav::{DITHER_SEED, EXPORT_RATE, WAV_MAX_SAMPLE_RATE};

fn build_tiny_mod(title: &str) -> Vec<u8> {
    let mut bytes = vec![0_u8; 1084 + 1024 + 32];
    for (slot, b) in bytes.iter_mut().take(20).zip(title.as_bytes()) {
        *slot = *b;
    }
    if let Some(s1) = bytes.get_mut(20..50) {
        if let Some(len_lo) = s1.get_mut(23) {
            *len_lo = 16;
        }
        if let Some(vol) = s1.get_mut(25) {
            *vol = 64;
        }
        if let Some(rep_len_lo) = s1.get_mut(29) {
            *rep_len_lo = 1;
        }
    }
    if let Some(slot) = bytes.get_mut(950) {
        *slot = 1;
    }
    if let Some(slot) = bytes.get_mut(951) {
        *slot = 127;
    }
    if let Some(sig) = bytes.get_mut(1080..1084) {
        sig.copy_from_slice(b"M.K.");
    }
    if let Some(cell0) = bytes.get_mut(1084..1088) {
        cell0.copy_from_slice(&[0x01, 0xAC, 0x1F, 0x01]);
    }
    let row1_off = 1084 + 16;
    if let Some(cell) = bytes.get_mut(row1_off..row1_off + 4) {
        cell.copy_from_slice(&[0x00, 0x00, 0x0D, 0x00]);
    }
    let [pos] = 100_i8.to_le_bytes();
    let [neg] = (-100_i8).to_le_bytes();
    if let Some(pcm) = bytes.get_mut(2108..2140) {
        for (i, b) in pcm.iter_mut().enumerate() {
            *b = if i < 16 { pos } else { neg };
        }
    }
    bytes
}

#[derive(Debug, Clone)]
enum SpaceBehavior {
    Available(u64),
    Unsupported,
    Fail(String),
}

#[derive(Debug)]
struct TestFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
    dirs: Mutex<BTreeSet<PathBuf>>,
    identities: Mutex<BTreeMap<PathBuf, FileIdentity>>,
    space: SpaceBehavior,
    fail_identity: Option<String>,
    next_ino: Mutex<u64>,
    identity_calls: core::sync::atomic::AtomicUsize,
}

impl TestFs {
    fn new(space: SpaceBehavior) -> Self {
        Self {
            files: Arc::new(Mutex::new(BTreeMap::new())),
            dirs: Mutex::new(BTreeSet::new()),
            identities: Mutex::new(BTreeMap::new()),
            space,
            fail_identity: None,
            next_ino: Mutex::new(10),
            identity_calls: core::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn with_identity_error(mut self, msg: &str) -> Self {
        self.fail_identity = Some(msg.to_owned());
        self
    }

    fn insert_file(&self, path: &str, data: Vec<u8>) -> Result<(), String> {
        let p = PathBuf::from(path);
        let mut guard = self.next_ino.lock().map_err(|_| String::from("lock"))?;
        let inode = *guard;
        *guard = inode.saturating_add(1);
        drop(guard);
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

    fn has_dir(&self, path: &str) -> bool {
        self.dirs
            .lock()
            .ok()
            .is_some_and(|d| d.contains(Path::new(path)))
    }
}

#[derive(Debug)]
struct TestStream {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
    dest: PathBuf,
    allow_replace: bool,
    buf: Vec<u8>,
    aborted: bool,
}

impl AtomicWriteStream for TestStream {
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
            .map_err(|_| FsError::Io(String::from("lock")))?;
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

impl FsPort for TestFs {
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
        self.identity_calls
            .fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        if let Some(ref msg) = self.fail_identity {
            return Err(FsError::PermissionDenied(msg.clone()));
        }
        Ok(self
            .identities
            .lock()
            .map_err(|_| FsError::Io(String::from("lock")))?
            .get(path)
            .copied())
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

    fn available_space(&self, _path: &Path) -> Result<Option<u64>, FsError> {
        match &self.space {
            SpaceBehavior::Available(b) => Ok(Some(*b)),
            SpaceBehavior::Unsupported => Ok(None),
            SpaceBehavior::Fail(msg) => Err(FsError::Io(msg.clone())),
        }
    }

    fn ensure_dir(&self, path: &Path) -> Result<(), FsError> {
        self.dirs
            .lock()
            .map_err(|_| FsError::Io(String::from("lock")))?
            .insert(path.to_path_buf());
        Ok(())
    }

    fn begin_atomic_stream(
        &self,
        dest: &Path,
        allow_replace: bool,
        _mode: Option<u32>,
    ) -> Result<Box<dyn AtomicWriteStream>, FsError> {
        Ok(Box::new(TestStream {
            files: Arc::clone(&self.files),
            dest: dest.to_path_buf(),
            allow_replace,
            buf: Vec::new(),
            aborted: false,
        }))
    }
}

#[derive(Debug)]
struct TestTrash {
    available: bool,
    trashed: Mutex<Vec<PathBuf>>,
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
}

impl TestTrash {
    fn new(available: bool, fs: &TestFs) -> Self {
        Self {
            available,
            trashed: Mutex::new(Vec::new()),
            files: Arc::clone(&fs.files),
        }
    }

    fn trashed_count(&self) -> usize {
        self.trashed.lock().map_or(0, |v| v.len())
    }
}

impl TrashPort for TestTrash {
    fn is_available(&self) -> bool {
        self.available
    }

    fn move_to_trash(&self, path: &Path) -> Result<TrashedLocation, TrashError> {
        if !self.available {
            return Err(TrashError::Unavailable);
        }
        if let Ok(mut files) = self.files.lock() {
            let _ = files.remove(path);
        }
        if let Ok(mut list) = self.trashed.lock() {
            list.push(path.to_path_buf());
        }
        Ok(TrashedLocation {
            path: format!("/trash/{}", path.display()),
        })
    }
}

fn format_bound_number(v: f64) -> String {
    if matches!(
        v.fract().partial_cmp(&0.0),
        Some(core::cmp::Ordering::Equal)
    ) {
        format!("{v:.0}")
    } else {
        format!("{v}")
    }
}

#[test]
fn info_total_failure_never_trashes_or_writes_output_and_same_file_is_usage() -> Result<(), String>
{
    let fs = TestFs::new(SpaceBehavior::Available(512 * 1024 * 1024));
    let trash = TestTrash::new(true, &fs);
    fs.insert_file("existing.txt", b"keep-existing".to_vec())?;
    fs.insert_file("broken.mod", b"not-a-module".to_vec())?;

    let enc: InfoReportEncoder<'_> = &|_recs, _ec| Ok(b"SHOULD-NOT-WRITE".to_vec());
    let missing_resp = run_info(
        &InfoRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("missing.xm"))],
            output: Some(PathBuf::from("existing.txt")),
            overwrite: false,
            dry_run: false,
            jobs: JobCount::ONE,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &fs,
        &trash,
        None,
        Some(enc),
    );
    if !matches!(
        missing_resp,
        Response::Err {
            exit_class: ExitClass::Failed,
            ..
        }
    ) {
        return Err(format!("expected Failed Err, got {missing_resp:?}"));
    }
    if fs.get_file("existing.txt") != Some(b"keep-existing".to_vec()) || trash.trashed_count() != 0
    {
        return Err(String::from(
            "run_info mutated existing --output file or trash on total input failure",
        ));
    }

    let same_file_resp = run_info(
        &InfoRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("broken.mod"))],
            output: Some(PathBuf::from("broken.mod")),
            overwrite: true,
            dry_run: false,
            jobs: JobCount::ONE,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &fs,
        &trash,
        None,
        Some(enc),
    );
    if !matches!(
        same_file_resp,
        Response::Err {
            exit_class: ExitClass::Usage,
            ref diagnostics,
        } if diagnostics.first().is_some_and(|d| d.id == DiagnosticId::UsageOutputIsInput)
    ) {
        return Err(format!(
            "expected UsageOutputIsInput for info --output same-as-input, got {same_file_resp:?}"
        ));
    }
    if fs.get_file("broken.mod") != Some(b"not-a-module".to_vec()) || trash.trashed_count() != 0 {
        return Err(String::from("same-as-input refusal modified input file"));
    }
    Ok(())
}

#[test]
fn inspect_output_uses_injected_encoder_and_propagates_encoder_errors() -> Result<(), String> {
    let fs = TestFs::new(SpaceBehavior::Available(512 * 1024 * 1024));
    let trash = TestTrash::new(true, &fs);
    fs.insert_file("a.mod", build_tiny_mod("Alpha"))?;
    fs.insert_file("keep.txt", b"original-bytes".to_vec())?;

    let plain_info: InfoReportEncoder<'_> = &|recs, _ec| {
        let title = recs.first().map_or("", |r| r.title.as_str());
        Ok(format!("Title: {title}\n").into_bytes())
    };
    let info_ok = run_info(
        &InfoRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("a.mod"))],
            output: Some(PathBuf::from("info.txt")),
            overwrite: false,
            dry_run: false,
            jobs: JobCount::ONE,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &fs,
        &trash,
        None,
        Some(plain_info),
    );
    let Response::Ok { value: info_v, .. } = info_ok else {
        return Err(format!("expected info Ok, got {info_ok:?}"));
    };
    let want_info = b"Title: Alpha\n".to_vec();
    if fs.get_file("info.txt") != Some(want_info.clone())
        || info_v
            .output_confirmation
            .as_ref()
            .is_none_or(|c| c.bytes != u64::try_from(want_info.len()).unwrap_or(0))
    {
        return Err(String::from(
            "info --output did not write injected encoder bytes or exact byte count",
        ));
    }

    let jsonl_check: CheckReportEncoder<'_> =
        &|_recs, _fail_on, _ec| Ok(b"{\"$schema\":\"lighttracker.check@1\"}\n".to_vec());
    let check_ok = run_check(
        &CheckRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("a.mod"))],
            fail_on: FailOnSeverity::Error,
            to: None,
            rate: SampleRate::DEFAULT,
            output: Some(PathBuf::from("check.jsonl")),
            overwrite: false,
            dry_run: false,
            jobs: JobCount::ONE,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &fs,
        &trash,
        None,
        Some(jsonl_check),
    );
    if !matches!(check_ok, Response::Ok { .. })
        || fs.get_file("check.jsonl") != Some(b"{\"$schema\":\"lighttracker.check@1\"}\n".to_vec())
    {
        return Err(String::from(
            "check --output did not write injected JSONL encoder bytes",
        ));
    }

    let failing_enc: InfoReportEncoder<'_> = &|_recs, _ec| Err(String::from("encoder boom"));
    let enc_err = run_info(
        &InfoRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("a.mod"))],
            output: Some(PathBuf::from("keep.txt")),
            overwrite: false,
            dry_run: false,
            jobs: JobCount::ONE,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &fs,
        &trash,
        None,
        Some(failing_enc),
    );
    if !matches!(enc_err, Response::Err { .. })
        || fs.get_file("keep.txt") != Some(b"original-bytes".to_vec())
        || trash.trashed_count() != 0
    {
        return Err(format!(
            "encoder error was swallowed or mutated destination/trash: {enc_err:?}"
        ));
    }

    let missing_enc = run_info(
        &InfoRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("a.mod"))],
            output: Some(PathBuf::from("unwritten.txt")),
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
    if !matches!(missing_enc, Response::Err { .. }) || fs.get_file("unwritten.txt").is_some() {
        return Err(format!(
            "missing encoder with --output must refuse without writing: {missing_enc:?}"
        ));
    }
    Ok(())
}

#[test]
fn fs_port_available_space_and_file_identity_errors_propagate_cleanly() -> Result<(), String> {
    let fail_space_fs = TestFs::new(SpaceBehavior::Fail(String::from("statvfs failed")));
    fail_space_fs.insert_dir("songs")?;
    fail_space_fs.insert_file("songs/a.mod", build_tiny_mod("SpaceTest"))?;
    let trash = TestTrash::new(true, &fail_space_fs);

    let req_into = RenderRequest {
        inputs: vec![InputOperand::Path(PathBuf::from("songs"))],
        output: None,
        into: Some(PathBuf::from("out-dir")),
        overwrite: false,
        dry_run: false,
        rate: SampleRate::DEFAULT,
        muted: Vec::new(),
        stereo_separation: StereoSeparation::RENDER_DEFAULT,
        song: SongNumber::FIRST,
        interpolation: INTERPOLATION_DEFAULT,
        mod_filter: MOD_FILTER_DEFAULT,
        play_as: PLAY_AS_DEFAULT,
        seed: DitherSeed::default_seed(),
        explicit_seed: false,
        to: None,
        explicit_format_non_plain: false,
        jobs: JobCount::ONE,
        files_from_stdin: false,
    };
    let into_err = run_render(&req_into, &fail_space_fs, &trash, None, true, None);
    if !matches!(
        into_err,
        Response::Err {
            exit_class: ExitClass::Failed,
            ..
        }
    ) || fail_space_fs.has_dir("out-dir")
    {
        return Err(format!(
            "available_space Err was swallowed on --into: {into_err:?}"
        ));
    }

    let mut req_plan = req_into.clone();
    req_plan.dry_run = true;
    let plan_err = run_render(&req_plan, &fail_space_fs, &trash, None, true, None);
    if !matches!(
        plan_err,
        Response::Planned {
            exit_class: ExitClass::Failed,
            ref plan,
        } if !plan.refusals.is_empty()
    ) {
        return Err(format!(
            "available_space Err was swallowed in render -n plan: {plan_err:?}"
        ));
    }

    let req_single = RenderRequest {
        inputs: vec![InputOperand::Path(PathBuf::from("songs/a.mod"))],
        output: Some(PathBuf::from("out.wav")),
        into: None,
        ..req_into
    };
    let single_err = run_render(&req_single, &fail_space_fs, &trash, None, true, None);
    if !matches!(
        single_err,
        Response::Err {
            exit_class: ExitClass::Failed,
            ..
        }
    ) || fail_space_fs.get_file("out.wav").is_some()
    {
        return Err(format!(
            "available_space Err was swallowed on single output: {single_err:?}"
        ));
    }

    let none_space_fs = TestFs::new(SpaceBehavior::Unsupported);
    none_space_fs.insert_file("songs/a.mod", build_tiny_mod("SpaceNone"))?;
    let trash_none = TestTrash::new(true, &none_space_fs);
    let none_ok = run_render(&req_single, &none_space_fs, &trash_none, None, true, None);
    if !matches!(
        none_ok,
        Response::Ok {
            exit_class: ExitClass::Success,
            ..
        }
    ) || none_space_fs.get_file("out.wav").is_none()
    {
        return Err(format!(
            "available_space Ok(None) should succeed, got {none_ok:?}"
        ));
    }

    let fail_id_fs = TestFs::new(SpaceBehavior::Available(512 * 1024 * 1024))
        .with_identity_error("identity check denied");
    fail_id_fs.insert_file("songs/a.mod", build_tiny_mod("IdErr"))?;
    let trash_id = TestTrash::new(true, &fail_id_fs);
    let id_err = run_render(&req_single, &fail_id_fs, &trash_id, None, true, None);
    if !matches!(
        id_err,
        Response::Err {
            exit_class: ExitClass::Failed,
            ..
        }
    ) || fail_id_fs.get_file("out.wav").is_some()
    {
        return Err(format!(
            "file_identity Err was swallowed on render: {id_err:?}"
        ));
    }

    let enc: InfoReportEncoder<'_> = &|_recs, _ec| Ok(b"ok".to_vec());
    let info_id_err = run_info(
        &InfoRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("songs/a.mod"))],
            output: Some(PathBuf::from("info.txt")),
            overwrite: false,
            dry_run: false,
            jobs: JobCount::ONE,
            play_as: PLAY_AS_DEFAULT,
            files_from_stdin: false,
        },
        &fail_id_fs,
        &trash_id,
        None,
        Some(enc),
    );
    if !matches!(
        info_id_err,
        Response::Err {
            exit_class: ExitClass::Failed,
            ..
        }
    ) || fail_id_fs.get_file("info.txt").is_some()
    {
        return Err(format!(
            "file_identity Err was swallowed on info: {info_id_err:?}"
        ));
    }
    Ok(())
}

#[test]
fn render_dry_run_predicts_terminal_binary_refusal_and_replace_inverse() -> Result<(), String> {
    let inputs = vec![String::from("a.mod")];
    let dry_dash = validate_routing(&RoutingInput {
        verb: VerbId::Render,
        input_count: 1,
        input_is_single_stdin: false,
        inputs_display: &inputs,
        output: Some("-"),
        into: None,
        overwrite: false,
        explicit_format_non_plain: false,
        to: None,
        dry_run: true,
        stdout_is_terminal: true,
        files_from_stdin: false,
        positional_stdin: false,
    });
    if !matches!(dry_dash, Err(ref d) if d.id == DiagnosticId::UsageBinaryStdoutTerminal) {
        return Err(format!(
            "render -n --output - on tty must predict UsageBinaryStdoutTerminal, got {dry_dash:?}"
        ));
    }

    let stdin_inputs = vec![String::from("-")];
    let dry_stdin = validate_routing(&RoutingInput {
        verb: VerbId::Render,
        input_count: 1,
        input_is_single_stdin: true,
        inputs_display: &stdin_inputs,
        output: None,
        into: None,
        overwrite: false,
        explicit_format_non_plain: false,
        to: None,
        dry_run: true,
        stdout_is_terminal: true,
        files_from_stdin: false,
        positional_stdin: true,
    });
    if !matches!(dry_stdin, Err(ref d) if d.id == DiagnosticId::UsageBinaryStdoutTerminal) {
        return Err(format!(
            "render -n - on tty must predict UsageBinaryStdoutTerminal, got {dry_stdin:?}"
        ));
    }

    let piped_json_plan = validate_routing(&RoutingInput {
        verb: VerbId::Render,
        input_count: 1,
        input_is_single_stdin: false,
        inputs_display: &inputs,
        output: None,
        into: None,
        overwrite: false,
        explicit_format_non_plain: true,
        to: None,
        dry_run: true,
        stdout_is_terminal: false,
        files_from_stdin: false,
        positional_stdin: false,
    });
    if piped_json_plan != Ok(OutputRoute::StandardOutputBinary) {
        return Err(format!(
            "piped render -n --format json should plan cleanly, got {piped_json_plan:?}"
        ));
    }

    let fs = TestFs::new(SpaceBehavior::Available(512 * 1024 * 1024));
    fs.insert_file("a.mod", build_tiny_mod("ReplaceInv"))?;
    fs.insert_file("occupied.wav", b"old-wav".to_vec())?;
    let no_trash = TestTrash::new(false, &fs);
    let plan_resp = run_render(
        &RenderRequest {
            inputs: vec![InputOperand::Path(PathBuf::from("a.mod"))],
            output: Some(PathBuf::from("occupied.wav")),
            into: None,
            overwrite: true,
            dry_run: true,
            rate: SampleRate::DEFAULT,
            muted: Vec::new(),
            stereo_separation: StereoSeparation::RENDER_DEFAULT,
            song: SongNumber::FIRST,
            interpolation: INTERPOLATION_DEFAULT,
            mod_filter: MOD_FILTER_DEFAULT,
            play_as: PLAY_AS_DEFAULT,
            seed: DitherSeed::default_seed(),
            explicit_seed: false,
            to: None,
            explicit_format_non_plain: false,
            jobs: JobCount::ONE,
            files_from_stdin: false,
        },
        &fs,
        &no_trash,
        None,
        true,
        None,
    );
    let Response::Planned { plan, exit_class } = plan_resp else {
        return Err(format!("expected Planned, got {plan_resp:?}"));
    };
    if exit_class != ExitClass::Success
        || !plan
            .inverse
            .first()
            .is_some_and(|inv| inv.contains("none") && inv.contains("without trash"))
    {
        return Err(format!(
            "unexpected inverse for atomic replace without trash: {:?}",
            plan.inverse
        ));
    }
    Ok(())
}

#[test]
fn schema_option_summaries_and_defaults_derive_from_engine_and_wav_constants() -> Result<(), String>
{
    let min_sep = format_bound_number(STEREO_SEPARATION_LEAST);
    let max_sep = format_bound_number(STEREO_SEPARATION_MOST);
    let render_sep = format_bound_number(STEREO_SEPARATION_RENDER_DEFAULT);
    let play_sep = format_bound_number(STEREO_SEPARATION_PLAY_DEFAULT);
    let neutral_sep = format_bound_number(STEREO_SEPARATION_NEUTRAL);

    let sep_opt = all_options()
        .iter()
        .find(|o| o.id == OptionId::StereoSeparation)
        .ok_or_else(|| String::from("missing StereoSeparation option"))?;
    let expected_sep_range = format!("{min_sep}..={max_sep}");
    if !sep_opt.summary.contains(&expected_sep_range)
        || sep_opt.default_display.as_deref() != Some(neutral_sep.as_str())
    {
        return Err(format!(
            "StereoSeparation option text/default drifted from engine constants: {sep_opt:?}"
        ));
    }
    if option_default_for_verb(OptionId::StereoSeparation, VerbId::Render).as_deref()
        != Some(render_sep.as_str())
        || option_default_for_verb(OptionId::StereoSeparation, VerbId::Play).as_deref()
            != Some(play_sep.as_str())
    {
        return Err(String::from(
            "per-verb stereo separation default drifted from engine constants",
        ));
    }

    let rate_opt = all_options()
        .iter()
        .find(|o| o.id == OptionId::Rate)
        .ok_or_else(|| String::from("missing Rate option"))?;
    if !rate_opt
        .summary
        .contains(&format!("1..={WAV_MAX_SAMPLE_RATE}"))
        || rate_opt.default_display.as_deref() != Some(EXPORT_RATE.to_string().as_str())
    {
        return Err(format!("Rate option drifted: {rate_opt:?}"));
    }

    let mute_opt = all_options()
        .iter()
        .find(|o| o.id == OptionId::Mute)
        .ok_or_else(|| String::from("missing Mute option"))?;
    if !mute_opt.summary.contains(&format!("1..={MAX_CHANNELS}")) {
        return Err(format!("Mute option drifted: {mute_opt:?}"));
    }

    let seed_opt = all_options()
        .iter()
        .find(|o| o.id == OptionId::Seed)
        .ok_or_else(|| String::from("missing Seed option"))?;
    if !seed_opt.summary.contains(&format!("1..={}", u32::MAX))
        || seed_opt.default_display.as_deref() != Some(DITHER_SEED.to_string().as_str())
    {
        return Err(format!("Seed option drifted: {seed_opt:?}"));
    }

    let Response::Ok { value: desc, .. } = run_describe(false) else {
        return Err(String::from("run_describe failed"));
    };
    if desc.options != all_options() {
        return Err(String::from("describe options diverged from all_options()"));
    }

    Ok(())
}

#[test]
fn batch_render_same_file_checks_scale_linearly() -> Result<(), String> {
    const COUNT: usize = 24;
    let fs = TestFs::new(SpaceBehavior::Available(1024 * 1024 * 1024));
    let mut inputs = Vec::with_capacity(COUNT);
    for i in 0..COUNT {
        let name = format!("song-{i:02}.mod");
        fs.insert_file(&name, build_tiny_mod(&format!("Song{i:02}")))?;
        let existing_out = PathBuf::from("out").join(format!("song-{i:02}.wav"));
        let out_str = existing_out.to_string_lossy().into_owned();
        fs.insert_file(&out_str, b"prior".to_vec())?;
        inputs.push(InputOperand::Path(PathBuf::from(name)));
    }
    let trash = TestTrash::new(false, &fs);
    let resp = run_render(
        &RenderRequest {
            inputs,
            output: None,
            into: Some(PathBuf::from("out")),
            overwrite: true,
            dry_run: true,
            rate: SampleRate::DEFAULT,
            muted: Vec::new(),
            stereo_separation: StereoSeparation::RENDER_DEFAULT,
            song: SongNumber::FIRST,
            interpolation: INTERPOLATION_DEFAULT,
            mod_filter: MOD_FILTER_DEFAULT,
            play_as: PLAY_AS_DEFAULT,
            seed: DitherSeed::default_seed(),
            explicit_seed: false,
            to: None,
            explicit_format_non_plain: false,
            jobs: JobCount::ONE,
            files_from_stdin: false,
        },
        &fs,
        &trash,
        None,
        true,
        None,
    );
    let Response::Planned { plan, exit_class } = resp else {
        return Err(format!("expected Planned, got {resp:?}"));
    };
    assert_eq!(exit_class, ExitClass::Success);
    assert_eq!(plan.delta.len(), COUNT);
    let calls = fs
        .identity_calls
        .load(core::sync::atomic::Ordering::Relaxed);
    assert!(
        calls <= COUNT * 3,
        "expected linear file_identity calls (<= {}), got {calls}",
        COUNT * 3
    );
    Ok(())
}
