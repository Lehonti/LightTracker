use core::sync::atomic::{AtomicUsize, Ordering};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use cap::Cap;
use lighttracker_cli_core::diagnostics::ExitClass;
use lighttracker_cli_core::options::{SongNumber, StereoSeparation};
use lighttracker_cli_core::play::run_play;
use lighttracker_cli_core::ports::{
    AtomicWriteStream, BoundedRead, FileIdentity, FsEntryKind, FsError, FsPort, PathMetadata,
};
use lighttracker_cli_core::request::{InputOperand, PlayRequest, Response};
use lighttracker_engine::{
    INTERPOLATION_DEFAULT, MOD_FILTER_DEFAULT, PLAY_AS_DEFAULT, PlaybackMode, Song,
};
use lighttracker_transport::{
    AudioStreamConfig, CallbackCore, OutputSampleFormat, RecordingAudioOutput,
};

#[global_allocator]
static ALLOCATOR: Cap<std::alloc::System> = Cap::new(std::alloc::System, usize::MAX);

const EXPECTED_CORPUS_COUNT: usize = 196;
const BUFFER_SCHEDULE: [usize; 7] = [17, 64, 128, 257, 512, 1_024, 2_048];

#[expect(
    clippy::as_conversions,
    reason = "finite sample clamped to [-1.0, 1.0] and scaled to i16::MIN..=i16::MAX"
)]
fn expected_i16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    let scaled = (f64::from(sample).clamp(-1.0, 1.0) * 32_768.0).clamp(-32_768.0, 32_767.0);
    scaled as i16
}

fn expected_u16(sample: f32) -> u16 {
    let shifted = i32::from(expected_i16(sample)).saturating_add(32_768);
    u16::try_from(shifted).unwrap_or(32_768)
}

#[expect(
    clippy::as_conversions,
    reason = "finite sample clamped to [-1.0, 1.0] and scaled to i32::MIN..=i32::MAX"
)]
fn expected_i32(sample: f32) -> i32 {
    if !sample.is_finite() {
        return 0;
    }
    let scaled = (f64::from(sample).clamp(-1.0, 1.0) * 2_147_483_648.0)
        .clamp(-2_147_483_648.0, 2_147_483_647.0);
    scaled as i32
}

#[derive(Debug)]
struct MemoryFs {
    files: BTreeMap<PathBuf, Vec<u8>>,
}

impl FsPort for MemoryFs {
    fn stat_nofollow(&self, path: &Path) -> Result<PathMetadata, FsError> {
        if self.files.contains_key(path) {
            Ok(PathMetadata {
                kind: FsEntryKind::RegularFile,
                mode: Some(0o644),
                identity: None,
            })
        } else {
            Ok(PathMetadata {
                kind: FsEntryKind::Missing,
                mode: None,
                identity: None,
            })
        }
    }

    fn stat_follow(&self, path: &Path) -> Result<PathMetadata, FsError> {
        self.stat_nofollow(path)
    }

    fn file_identity(&self, _path: &Path) -> Result<Option<FileIdentity>, FsError> {
        Ok(None)
    }

    fn read_bounded(&self, path: &Path, max_bytes: usize) -> Result<BoundedRead, FsError> {
        let Some(bytes) = self.files.get(path) else {
            return Err(FsError::NotFound(path.display().to_string()));
        };
        if bytes.len() > max_bytes {
            return Ok(BoundedRead::TooLarge {
                bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            });
        }
        Ok(BoundedRead::Bytes(bytes.clone()))
    }

    fn walk_dir(&self, _dir: &Path) -> Result<Vec<PathBuf>, FsError> {
        Ok(self.files.keys().cloned().collect())
    }

    fn available_space(&self, _path: &Path) -> Result<Option<u64>, FsError> {
        Ok(Some(u64::MAX))
    }

    fn ensure_dir(&self, _path: &Path) -> Result<(), FsError> {
        Ok(())
    }

    fn begin_atomic_stream(
        &self,
        _path: &Path,
        _allow_replace: bool,
        _mode: Option<u32>,
    ) -> Result<Box<dyn AtomicWriteStream>, FsError> {
        Err(FsError::Io(String::from("read-only memory fs")))
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn select_two_stereo_corpus_songs(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    let mut names = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("dir entry: {e}"))?;
        if !entry
            .file_type()
            .map_err(|e| format!("file_type: {e}"))?
            .is_file()
        {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| String::from("non-UTF-8 corpus filename"))?;
        names.push(name);
    }
    names.sort_unstable();
    if names.len() != EXPECTED_CORPUS_COUNT {
        return Err(format!(
            "expected {EXPECTED_CORPUS_COUNT} corpus files, found {}",
            names.len()
        ));
    }

    let mut chosen = Vec::new();
    let mut probe_l_50 = vec![0.0_f32; 2_048];
    let mut probe_r_50 = vec![0.0_f32; 2_048];
    let mut probe_l_100 = vec![0.0_f32; 2_048];
    let mut probe_r_100 = vec![0.0_f32; 2_048];

    for name in names {
        let bytes = fs::read(dir.join(&name)).map_err(|e| format!("read {name}: {e}"))?;
        let Ok(song) = Song::open(&bytes) else {
            continue;
        };
        let pass = song.measure_pass(44_100.0);
        if pass.frames() < 1_024 || pass.frames() > 44_100 * 6 {
            continue;
        }
        let n = usize::try_from(pass.frames()).unwrap_or(2_048).min(2_048);
        let mut eng50 = song.engine(44_100.0, PlaybackMode::Pass, Some(&pass));
        let mut eng100 = song.engine(44_100.0, PlaybackMode::Pass, Some(&pass));
        let _ = eng50.set_stereo_separation(50.0);
        let _ = eng100.set_stereo_separation(100.0);
        let _ = eng50.render(&mut probe_l_50, &mut probe_r_50, n, 0);
        let _ = eng100.render(&mut probe_l_100, &mut probe_r_100, n, 0);
        let stereo_diff = (0..n).any(|i| {
            let a = probe_l_50.get(i).copied().unwrap_or(0.0).to_bits();
            let b = probe_l_100.get(i).copied().unwrap_or(0.0).to_bits();
            let c = probe_r_50.get(i).copied().unwrap_or(0.0).to_bits();
            let d = probe_r_100.get(i).copied().unwrap_or(0.0).to_bits();
            a != b || c != d
        });
        if stereo_diff {
            chosen.push((name, bytes));
            if chosen.len() == 2 {
                break;
            }
        }
    }
    if chosen.len() < 2 {
        return Err(format!(
            "expected >= 2 short stereo-active corpus songs, found {}",
            chosen.len()
        ));
    }
    Ok(chosen)
}

#[derive(Debug)]
struct ReferenceAudio {
    left: Vec<f32>,
    right: Vec<f32>,
    mono: Vec<f32>,
}

fn render_reference_concat(
    songs: &[(String, Vec<u8>)],
    rate: u32,
    stereo_sep: f64,
) -> Result<ReferenceAudio, String> {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut mono = Vec::new();
    for (name, bytes) in songs {
        let song = Song::open(bytes).map_err(|e| format!("{name}: {e}"))?;
        let pass = song.measure_pass(f64::from(rate));
        let frames =
            usize::try_from(pass.frames()).map_err(|_| format!("{name}: frame overflow"))?;
        let mut eng_s = song.engine(f64::from(rate), PlaybackMode::Pass, Some(&pass));
        eng_s
            .set_stereo_separation(stereo_sep)
            .map_err(|e| e.to_string())?;
        let mut l = vec![0.0_f32; frames];
        let mut r = vec![0.0_f32; frames];
        eng_s
            .render(&mut l, &mut r, frames, 0)
            .map_err(|e| e.to_string())?;
        left.extend_from_slice(&l);
        right.extend_from_slice(&r);

        let mut eng_m = song.engine(f64::from(rate), PlaybackMode::Pass, Some(&pass));
        eng_m
            .set_stereo_separation(stereo_sep)
            .map_err(|e| e.to_string())?;
        let mut m = vec![0.0_f32; frames];
        eng_m
            .render_mono(&mut m, frames, 0)
            .map_err(|e| e.to_string())?;
        mono.extend_from_slice(&m);
    }
    Ok(ReferenceAudio { left, right, mono })
}

fn install_probe(
    out: &mut RecordingAudioOutput,
    alloc_acc: &Arc<AtomicUsize>,
    dealloc_acc: &Arc<AtomicUsize>,
    cb_acc: &Arc<AtomicUsize>,
) {
    let a = Arc::clone(alloc_acc);
    let d = Arc::clone(dealloc_acc);
    let c = Arc::clone(cb_acc);
    out.set_callback_probe(Box::new(move |invoke| {
        let total_before = ALLOCATOR.total_allocated();
        let live_before = ALLOCATOR.allocated();
        let freed_before = total_before.saturating_sub(live_before);

        invoke();

        let total_after = ALLOCATOR.total_allocated();
        let live_after = ALLOCATOR.allocated();
        let freed_after = total_after.saturating_sub(live_after);

        a.fetch_add(total_after.saturating_sub(total_before), Ordering::Relaxed);
        d.fetch_add(freed_after.saturating_sub(freed_before), Ordering::Relaxed);
        c.fetch_add(1, Ordering::Relaxed);
    }));
}

fn check_trailing_silence_all_formats(
    alloc_acc: &Arc<AtomicUsize>,
    dealloc_acc: &Arc<AtomicUsize>,
) -> Result<bool, String> {
    let mut ok = true;
    for fmt in [
        OutputSampleFormat::F32,
        OutputSampleFormat::I16,
        OutputSampleFormat::U16,
        OutputSampleFormat::I32,
    ] {
        let cfg = AudioStreamConfig {
            sample_rate: 44_100,
            channels: 2,
            sample_format: fmt,
        };
        let (_ctrl, mut core) = CallbackCore::channel_pair(cfg, 4);
        let mut f32_buf = [1.0_f32; 128];
        let mut i16_buf = [7_i16; 128];
        let mut u16_buf = [0_u16; 128];
        let mut i32_buf = [9_i32; 128];

        let total_before = ALLOCATOR.total_allocated();
        let live_before = ALLOCATOR.allocated();
        let freed_before = total_before.saturating_sub(live_before);
        match fmt {
            OutputSampleFormat::F32 => core.render_into_f32(&mut f32_buf),
            OutputSampleFormat::I16 => core.render_into_i16(&mut i16_buf),
            OutputSampleFormat::U16 => core.render_into_u16(&mut u16_buf),
            OutputSampleFormat::I32 => core.render_into_i32(&mut i32_buf),
        }
        let total_after = ALLOCATOR.total_allocated();
        let live_after = ALLOCATOR.allocated();
        let freed_after = total_after.saturating_sub(live_after);
        alloc_acc.fetch_add(total_after.saturating_sub(total_before), Ordering::Relaxed);
        dealloc_acc.fetch_add(freed_after.saturating_sub(freed_before), Ordering::Relaxed);

        match fmt {
            OutputSampleFormat::F32 => {
                if !f32_buf.iter().all(|&s| s.to_bits() == 0.0_f32.to_bits()) {
                    ok = false;
                }
            }
            OutputSampleFormat::I16 => {
                if !i16_buf.iter().all(|&s| s == 0) {
                    ok = false;
                }
            }
            OutputSampleFormat::U16 => {
                if !u16_buf.iter().all(|&s| s == 32_768) {
                    ok = false;
                }
            }
            OutputSampleFormat::I32 => {
                if !i32_buf.iter().all(|&s| s == 0) {
                    ok = false;
                }
            }
        }
    }
    Ok(ok)
}

#[derive(Debug)]
struct SuiteSummary {
    allocated: usize,
    deallocated: usize,
    songs: usize,
    frame_exact_44100: bool,
    frame_exact_96000: bool,
    stereo_sep_50: bool,
    trailing_silence: bool,
    callbacks: usize,
}

fn run_suite() -> Result<SuiteSummary, String> {
    let songs = select_two_stereo_corpus_songs(&repo_root().join("target/corpus"))?;
    let mut files = BTreeMap::new();
    let mut operands = Vec::new();
    for (name, bytes) in &songs {
        files.insert(PathBuf::from(name), bytes.clone());
        operands.push(InputOperand::Path(PathBuf::from(name)));
    }
    let fs = MemoryFs { files };
    let stereo_50 = StereoSeparation::new(50.0).map_err(|d| d.message)?;
    let req = PlayRequest {
        inputs: operands,
        dry_run: false,
        muted: Vec::new(),
        stereo_separation: stereo_50,
        song: SongNumber::FIRST,
        interpolation: INTERPOLATION_DEFAULT,
        mod_filter: MOD_FILTER_DEFAULT,
        play_as: PLAY_AS_DEFAULT,
        files_from_stdin: false,
    };

    let alloc_acc = Arc::new(AtomicUsize::new(0));
    let dealloc_acc = Arc::new(AtomicUsize::new(0));
    let cb_acc = Arc::new(AtomicUsize::new(0));

    let ref_44 = render_reference_concat(&songs, 44_100, 50.0)?;
    let (ref_l_44, ref_r_44, ref_m_44) = (ref_44.left, ref_44.right, ref_44.mono);
    let ref_96 = render_reference_concat(&songs, 96_000, 50.0)?;
    let (ref_l_96, ref_r_96) = (ref_96.left, ref_96.right);
    let ref_100 = render_reference_concat(&songs, 44_100, 100.0)?;
    let (ref_l_100, ref_r_100) = (ref_100.left, ref_100.right);

    let mut rec_f32_44 = RecordingAudioOutput::new(
        AudioStreamConfig {
            sample_rate: 44_100,
            channels: 2,
            sample_format: OutputSampleFormat::F32,
        },
        BUFFER_SCHEDULE.to_vec(),
    );
    install_probe(&mut rec_f32_44, &alloc_acc, &dealloc_acc, &cb_acc);
    let resp_44 = run_play(&req, &fs, &mut rec_f32_44, None);
    let Response::Ok {
        value: recs_44,
        exit_class: exit_44,
        ..
    } = resp_44
    else {
        return Err(format!("44.1 kHz f32 play failed: {resp_44:?}"));
    };
    if exit_44 != ExitClass::Success || recs_44.len() != songs.len() {
        return Err(String::from("44.1 kHz f32 play unexpected record count"));
    }
    let got_44 = rec_f32_44.recorded_f32();
    let total_44 = ref_l_44.len();
    if got_44.len() < total_44.saturating_mul(2) {
        return Err(String::from("44.1 kHz f32 output shorter than reference"));
    }
    let mut frame_exact_44100 = true;
    for i in 0..total_44 {
        let gl = got_44.get(i * 2).copied().unwrap_or(f32::NAN).to_bits();
        let gr = got_44.get(i * 2 + 1).copied().unwrap_or(f32::NAN).to_bits();
        let wl = ref_l_44.get(i).copied().unwrap_or(f32::NAN).to_bits();
        let wr = ref_r_44.get(i).copied().unwrap_or(f32::NAN).to_bits();
        if gl != wl || gr != wr {
            frame_exact_44100 = false;
            break;
        }
    }
    let mut trailing_silence = got_44
        .get(total_44.saturating_mul(2)..)
        .is_some_and(|tail| {
            !tail.is_empty() && tail.iter().all(|&s| s.to_bits() == 0.0_f32.to_bits())
        });
    let song1_frames = usize::try_from(recs_44.first().map_or(0, |r| r.frames)).unwrap_or(0);
    let sep_diff_song1 = (0..song1_frames).any(|i| {
        ref_l_44.get(i).map(|v| v.to_bits()) != ref_l_100.get(i).map(|v| v.to_bits())
            || ref_r_44.get(i).map(|v| v.to_bits()) != ref_r_100.get(i).map(|v| v.to_bits())
    });
    let sep_diff_song2 = (song1_frames..total_44).any(|i| {
        ref_l_44.get(i).map(|v| v.to_bits()) != ref_l_100.get(i).map(|v| v.to_bits())
            || ref_r_44.get(i).map(|v| v.to_bits()) != ref_r_100.get(i).map(|v| v.to_bits())
    });
    let stereo_sep_50 = frame_exact_44100 && sep_diff_song1 && sep_diff_song2;

    let mut rec_f32_96 = RecordingAudioOutput::new(
        AudioStreamConfig {
            sample_rate: 96_000,
            channels: 2,
            sample_format: OutputSampleFormat::F32,
        },
        BUFFER_SCHEDULE.to_vec(),
    );
    install_probe(&mut rec_f32_96, &alloc_acc, &dealloc_acc, &cb_acc);
    let resp_96 = run_play(&req, &fs, &mut rec_f32_96, None);
    if !matches!(
        resp_96,
        Response::Ok {
            exit_class: ExitClass::Success,
            ..
        }
    ) {
        return Err(format!("96 kHz f32 play failed: {resp_96:?}"));
    }
    let got_96 = rec_f32_96.recorded_f32();
    let total_96 = ref_l_96.len();
    let mut frame_exact_96000 = got_96.len() >= total_96.saturating_mul(2);
    if frame_exact_96000 {
        for i in 0..total_96 {
            let gl = got_96.get(i * 2).copied().unwrap_or(f32::NAN).to_bits();
            let gr = got_96.get(i * 2 + 1).copied().unwrap_or(f32::NAN).to_bits();
            let wl = ref_l_96.get(i).copied().unwrap_or(f32::NAN).to_bits();
            let wr = ref_r_96.get(i).copied().unwrap_or(f32::NAN).to_bits();
            if gl != wl || gr != wr {
                frame_exact_96000 = false;
                break;
            }
        }
    }
    if !got_96
        .get(total_96.saturating_mul(2)..)
        .is_some_and(|tail| {
            !tail.is_empty() && tail.iter().all(|&s| s.to_bits() == 0.0_f32.to_bits())
        })
    {
        trailing_silence = false;
    }

    let mut rec_i16 = RecordingAudioOutput::new(
        AudioStreamConfig {
            sample_rate: 44_100,
            channels: 2,
            sample_format: OutputSampleFormat::I16,
        },
        BUFFER_SCHEDULE.to_vec(),
    );
    install_probe(&mut rec_i16, &alloc_acc, &dealloc_acc, &cb_acc);
    if !matches!(
        run_play(&req, &fs, &mut rec_i16, None),
        Response::Ok {
            exit_class: ExitClass::Success,
            ..
        }
    ) {
        return Err(String::from("i16 play failed"));
    }
    let got_i16 = rec_i16.recorded_i16();
    if got_i16.len() < total_44.saturating_mul(2) {
        return Err(String::from("i16 output shorter than reference"));
    }
    let mut i16_nonzero = false;
    for i in 0..total_44 {
        let wl = expected_i16(ref_l_44.get(i).copied().unwrap_or(0.0));
        let wr = expected_i16(ref_r_44.get(i).copied().unwrap_or(0.0));
        let gl = got_i16.get(i * 2).copied().unwrap_or(i16::MAX);
        let gr = got_i16.get(i * 2 + 1).copied().unwrap_or(i16::MAX);
        if gl != wl || gr != wr {
            return Err(format!(
                "i16 frame {i} mismatch: got ({gl},{gr}), want ({wl},{wr})"
            ));
        }
        if gl != 0 || gr != 0 {
            i16_nonzero = true;
        }
    }
    if !i16_nonzero {
        return Err(String::from("i16 output was unexpectedly all silence"));
    }
    if !got_i16
        .get(total_44.saturating_mul(2)..)
        .is_some_and(|tail| !tail.is_empty() && tail.iter().all(|&s| s == 0))
    {
        trailing_silence = false;
    }

    let mut rec_u16_mono = RecordingAudioOutput::new(
        AudioStreamConfig {
            sample_rate: 44_100,
            channels: 1,
            sample_format: OutputSampleFormat::U16,
        },
        BUFFER_SCHEDULE.to_vec(),
    );
    install_probe(&mut rec_u16_mono, &alloc_acc, &dealloc_acc, &cb_acc);
    if !matches!(
        run_play(&req, &fs, &mut rec_u16_mono, None),
        Response::Ok {
            exit_class: ExitClass::Success,
            ..
        }
    ) {
        return Err(String::from("u16 mono play failed"));
    }
    let got_u16 = rec_u16_mono.recorded_u16();
    if got_u16.len() < ref_m_44.len() {
        return Err(String::from("u16 mono output shorter than reference"));
    }
    let mut u16_non_silent = false;
    for (i, &want_f32) in ref_m_44.iter().enumerate() {
        let want = expected_u16(want_f32);
        let got = got_u16.get(i).copied().unwrap_or(0);
        if got != want {
            return Err(format!(
                "u16 mono frame {i} mismatch: got {got}, want {want}"
            ));
        }
        if got != 32_768 {
            u16_non_silent = true;
        }
    }
    if !u16_non_silent {
        return Err(String::from("u16 mono output was unexpectedly all silence"));
    }
    if !got_u16
        .get(ref_m_44.len()..)
        .is_some_and(|tail| !tail.is_empty() && tail.iter().all(|&s| s == 32_768))
    {
        trailing_silence = false;
    }

    let mut rec_i32_6ch = RecordingAudioOutput::new(
        AudioStreamConfig {
            sample_rate: 96_000,
            channels: 6,
            sample_format: OutputSampleFormat::I32,
        },
        BUFFER_SCHEDULE.to_vec(),
    );
    install_probe(&mut rec_i32_6ch, &alloc_acc, &dealloc_acc, &cb_acc);
    if !matches!(
        run_play(&req, &fs, &mut rec_i32_6ch, None),
        Response::Ok {
            exit_class: ExitClass::Success,
            ..
        }
    ) {
        return Err(String::from("i32 6-ch play failed"));
    }
    let got_i32 = rec_i32_6ch.recorded_i32();
    if got_i32.len() < total_96.saturating_mul(6) {
        return Err(String::from("i32 6-ch output shorter than reference"));
    }
    let mut i32_nonzero = false;
    for i in 0..total_96 {
        let base = i.saturating_mul(6);
        let wl = expected_i32(ref_l_96.get(i).copied().unwrap_or(0.0));
        let wr = expected_i32(ref_r_96.get(i).copied().unwrap_or(0.0));
        let gl = got_i32.get(base).copied().unwrap_or(i32::MAX);
        let gr = got_i32
            .get(base.saturating_add(1))
            .copied()
            .unwrap_or(i32::MAX);
        if gl != wl || gr != wr {
            return Err(format!(
                "i32 6-ch frame {i} L/R mismatch: got ({gl},{gr}), want ({wl},{wr})"
            ));
        }
        if gl != 0 || gr != 0 {
            i32_nonzero = true;
        }
    }
    if !i32_nonzero {
        return Err(String::from("i32 6-ch output was unexpectedly all silence"));
    }
    let surround_extras_silent = got_i32
        .chunks_exact(6)
        .all(|frame| frame.get(2..6) == Some(&[0_i32, 0, 0, 0]));
    if !surround_extras_silent
        || !got_i32
            .get(total_96.saturating_mul(6)..)
            .is_some_and(|tail| !tail.is_empty() && tail.iter().all(|&s| s == 0))
    {
        trailing_silence = false;
    }

    if !check_trailing_silence_all_formats(&alloc_acc, &dealloc_acc)? {
        trailing_silence = false;
    }

    Ok(SuiteSummary {
        allocated: alloc_acc.load(Ordering::Relaxed),
        deallocated: dealloc_acc.load(Ordering::Relaxed),
        songs: songs.len(),
        frame_exact_44100,
        frame_exact_96000,
        stereo_sep_50,
        trailing_silence,
        callbacks: cb_acc.load(Ordering::Relaxed),
    })
}

fn main() -> ExitCode {
    let mut out = std::io::stdout().lock();
    match run_suite() {
        Ok(s) => {
            let _ = writeln!(
                out,
                "AUDIO_CALLBACK_ZERO_ALLOC allocated={} deallocated={} formats=f32,i16,u16,i32 rates=44100,96000 songs={} frame_exact_44100={} frame_exact_96000={} stereo_sep_50={} trailing_silence={} callbacks={}",
                s.allocated,
                s.deallocated,
                s.songs,
                u8::from(s.frame_exact_44100),
                u8::from(s.frame_exact_96000),
                u8::from(s.stereo_sep_50),
                u8::from(s.trailing_silence),
                s.callbacks,
            );
            if s.allocated == 0
                && s.deallocated == 0
                && s.songs >= 2
                && s.frame_exact_44100
                && s.frame_exact_96000
                && s.stereo_sep_50
                && s.trailing_silence
                && s.callbacks > 0
            {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            let _ = writeln!(out, "AUDIO_CALLBACK_ZERO_ALLOC_ERROR {err}");
            ExitCode::FAILURE
        }
    }
}
