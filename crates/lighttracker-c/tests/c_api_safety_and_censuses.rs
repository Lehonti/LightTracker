use core::ffi::c_char;
use core::ptr::{
    null, null_mut, with_exposed_provenance_mut, without_provenance, without_provenance_mut,
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

use lighttracker_c::{
    LT_ERR_ALIGN, LT_ERR_BUFFER_TOO_SMALL, LT_ERR_FAULTED, LT_ERR_INVALID_ARG, LT_ERR_NOT_STARTED,
    LT_ERR_NULL, LT_ERR_OUT_OF_RANGE, LT_ERR_PANIC, LT_ERR_REFUSED, LT_ERR_TOO_LARGE,
    LT_ERR_UNKNOWN_FORMAT, LT_FMT_SHORT_NAME, LT_INTERP_LINEAR, LT_MOD_FILTER_A500, LT_MODE_LOOP,
    LT_MODE_ONCE, LT_OK, LT_PLAY_AS_OPENMPT, LT_PLAY_AS_TRACKER, LT_PROBE_YES, lt_close,
    lt_extension, lt_extension_count, lt_format_count, lt_format_info, lt_format_media_type,
    lt_format_media_type_count, lt_gain_db_bounds, lt_interface_version, lt_interpolation_count,
    lt_interpolation_default, lt_interpolation_name, lt_measure_pass_frames,
    lt_measure_song_pass_frames, lt_media_type, lt_media_type_count, lt_mod_filter_count,
    lt_mod_filter_default, lt_mod_filter_name, lt_module, lt_module_counts, lt_module_format,
    lt_module_instrument_name, lt_module_message_line, lt_module_message_line_count,
    lt_module_order_rows, lt_module_song_count, lt_module_title, lt_module_tracker, lt_open,
    lt_open_with, lt_play_as_count, lt_play_as_default, lt_play_as_name, lt_position, lt_probe,
    lt_probe_settling_bytes, lt_read_f32, lt_read_i16, lt_seek_frame, lt_seek_order_row,
    lt_set_gain_db, lt_set_interpolation, lt_set_mod_filter, lt_set_mode, lt_set_muted,
    lt_set_stereo_separation, lt_start, lt_start_song, lt_stereo_separation_bounds,
};
use lighttracker_engine::{
    EngineView, GAIN_DB_MOST, MODULE_MAX_BYTES, PlaybackMode, READ_FORMATS, STEREO_SEPARATION_MOST,
    Song,
};

const TEST_FAULT_SENTINEL: u32 = 0x4C54_FA17;
const TEST_OVERFLOW_ARM_SENTINEL: u32 = 0x4C54_0F10;

const EXPECTED_EXPORTS: [&str; 49] = [
    "lt_mod_filter_count",
    "lt_mod_filter_default",
    "lt_mod_filter_name",
    "lt_close",
    "lt_extension",
    "lt_extension_count",
    "lt_format_count",
    "lt_format_info",
    "lt_format_media_type",
    "lt_format_media_type_count",
    "lt_gain_db_bounds",
    "lt_interface_version",
    "lt_interpolation_count",
    "lt_interpolation_default",
    "lt_interpolation_name",
    "lt_measure_pass_frames",
    "lt_measure_song_pass_frames",
    "lt_media_type",
    "lt_media_type_count",
    "lt_module_counts",
    "lt_module_format",
    "lt_module_instrument_name",
    "lt_module_message_line",
    "lt_module_message_line_count",
    "lt_module_order_rows",
    "lt_module_song_count",
    "lt_module_title",
    "lt_module_tracker",
    "lt_open",
    "lt_open_with",
    "lt_play_as_count",
    "lt_play_as_default",
    "lt_play_as_name",
    "lt_position",
    "lt_probe",
    "lt_probe_settling_bytes",
    "lt_read_f32",
    "lt_read_i16",
    "lt_seek_frame",
    "lt_seek_order_row",
    "lt_set_mod_filter",
    "lt_set_gain_db",
    "lt_set_interpolation",
    "lt_set_mode",
    "lt_set_muted",
    "lt_set_stereo_separation",
    "lt_start",
    "lt_start_song",
    "lt_stereo_separation_bounds",
];

#[derive(Debug)]
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_u32(&mut self) -> u32 {
        u32::try_from(self.next_u64() & 0xFFFF_FFFF).unwrap_or(0)
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        let Ok(bound_u64) = u64::try_from(bound) else {
            return 0;
        };
        usize::try_from(self.next_u64() % bound_u64).unwrap_or(0)
    }

    fn next_u8(&mut self) -> u8 {
        u8::try_from(self.next_u64() & 0xFF).unwrap_or(0)
    }
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", std::process::id()));
        if path.exists() {
            let _ = fs::remove_dir_all(&path);
        }
        fs::create_dir_all(&path).map_err(|e| format!("create_dir_all {}: {e}", path.display()))?;
        Ok(Self { path })
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load_corpus_files() -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    let dir = repo_root().join("target/corpus");
    let entries = fs::read_dir(&dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    let mut names = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("dir entry: {e}"))?;
        if entry
            .file_type()
            .map_err(|e| format!("file_type: {e}"))?
            .is_file()
        {
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| String::from("non-UTF-8 corpus name"))?;
            names.push(name);
        }
    }
    names.sort_unstable();
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let p = dir.join(&name);
        let b = fs::read(&p).map_err(|e| format!("read {name}: {e}"))?;
        out.push((p, b));
    }
    Ok(out)
}

#[test]
fn source_censuses_enforce_isolation_catch_drop_statics_and_purity() -> Result<(), String> {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let entries =
        fs::read_dir(&src_dir).map_err(|e| format!("read_dir {}: {e}", src_dir.display()))?;
    let mut files = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("entry: {e}"))?;
        let p = entry.path();
        if p.extension().is_some_and(|ext| ext == "rs") {
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| String::from("non-UTF-8 src name"))?;
            let text = fs::read_to_string(&p)
                .map_err(|e| format!("read {}: {e}", p.display()))?
                .replace("\r\n", "\n");
            files.push((name, text));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut raw_parts_files = Vec::new();
    let mut raw_parts_mut_files = Vec::new();
    let mut catch_unwind_files = Vec::new();
    let mut exported_fns = BTreeSet::new();

    let forbidden_state_or_os = [
        "impl Drop",
        "Drop for",
        "static mut",
        "static ",
        "UnsafeCell",
        "Atomic",
        "Mutex",
        "RwLock",
        "OnceLock",
        "LazyLock",
        "RefCell",
        "Cell<",
        "thread_local!",
        "mpsc",
        "target_os",
        "std::os",
        "MAIN_SEPARATOR",
        "PathBuf",
        "std::path",
        "std::fs",
    ];
    let forbidden_domain_words = [
        "FastTracker",
        "Scream Tracker",
        "MultiTracker",
        "UltraTracker",
        "Farandole",
        "ProTracker",
        "Composer 669",
        "Extended Module",
        "SCRM",
        "M.K.",
        "M!K!",
        "MAS_UTrack",
        "!Scream!",
        "audio/x-",
    ];
    let forbidden_extensions = [
        ".xm", ".s3m", ".mtm", ".stm", ".ult", ".far", ".mod", ".669",
    ];

    for (name, text) in &files {
        for needle in forbidden_state_or_os {
            let found = if needle == "static " {
                // Ignore Rust's `'static` lifetime token; only ban `static` item declarations.
                text.match_indices(needle)
                    .any(|(idx, _)| !text.get(..idx).is_some_and(|prefix| prefix.ends_with('\'')))
            } else {
                text.contains(needle)
            };
            assert!(
                !found,
                "forbidden token `{needle}` found in crates/lighttracker-c/src/{name}"
            );
        }
        for needle in forbidden_domain_words {
            assert!(
                !text.contains(needle),
                "forbidden engine/format token `{needle}` found in crates/lighttracker-c/src/{name}"
            );
        }
        for ext in forbidden_extensions {
            let bytes = text.as_bytes();
            let mut search_from = 0_usize;
            while let Some(rel) = text.get(search_from..).and_then(|s| s.find(ext)) {
                let end = search_from + rel + ext.len();
                let next_is_ident = bytes
                    .get(end)
                    .is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_');
                assert!(
                    next_is_ident,
                    "forbidden format extension `{ext}` found in crates/lighttracker-c/src/{name}"
                );
                search_from = end;
            }
        }

        let lines: Vec<&str> = text.lines().collect();
        for (line_idx, &line) in lines.iter().enumerate() {
            if line.contains("from_raw_parts_mut") {
                raw_parts_mut_files.push((name.clone(), line_idx + 1));
            } else if line.contains("from_raw_parts") {
                raw_parts_files.push((name.clone(), line_idx + 1));
            }
            if line.contains("catch_unwind") && !line.trim_start().starts_with("//") {
                catch_unwind_files.push((name.clone(), line_idx + 1));
            }
            if line.contains("unsafe {") && !line.trim_start().starts_with("//") {
                let start = line_idx.saturating_sub(3);
                let has_safety = lines
                    .get(start..=line_idx)
                    .is_some_and(|w| w.iter().any(|l| l.contains("// SAFETY:")));
                assert!(
                    has_safety,
                    "{name}:{} missing `// SAFETY:` above `unsafe` block",
                    line_idx + 1
                );
            }
            if line.trim() == "#[unsafe(no_mangle)]" {
                let next_export = lines
                    .get(line_idx + 1..)
                    .and_then(|rest| rest.iter().position(|l| l.trim() == "#[unsafe(no_mangle)]"))
                    .map_or(lines.len(), |rel| line_idx + 1 + rel);
                let window = lines.get(line_idx..next_export).unwrap_or(&[]);
                let fn_name = window.iter().find_map(|l| {
                    let after = l.split("extern \"C\" fn ").nth(1)?;
                    Some(after.split('(').next()?.trim().to_owned())
                });
                let fn_name = fn_name.ok_or_else(|| {
                    format!(
                        "{name}:{} #[unsafe(no_mangle)] not followed by extern \"C\" fn",
                        line_idx + 1
                    )
                })?;
                let has_catch = window.iter().any(|l| l.contains("catch::call_"));
                assert!(
                    has_catch,
                    "exported fn `{fn_name}` in {name} does not delegate directly to catch::call_*"
                );
                let has_expect = window
                    .iter()
                    .take(8)
                    .any(|l| l.contains("#[expect(") || l.contains("unsafe_code,"));
                assert!(
                    has_expect,
                    "exported fn `{fn_name}` in {name} missing #[expect(unsafe_code, ...)]"
                );
                exported_fns.insert(fn_name);
            }
        }
    }

    assert_eq!(
        raw_parts_files.len(),
        1,
        "expected exactly 1 from_raw_parts, found {raw_parts_files:?}"
    );
    assert_eq!(
        raw_parts_files.first().map(|x| x.0.as_str()),
        Some("boundary.rs")
    );
    assert_eq!(
        raw_parts_mut_files.len(),
        1,
        "expected exactly 1 from_raw_parts_mut, found {raw_parts_mut_files:?}"
    );
    assert_eq!(
        raw_parts_mut_files.first().map(|x| x.0.as_str()),
        Some("boundary.rs")
    );
    assert_eq!(
        catch_unwind_files.len(),
        1,
        "expected exactly 1 catch_unwind, found {catch_unwind_files:?}"
    );
    assert_eq!(
        catch_unwind_files.first().map(|x| x.0.as_str()),
        Some("catch.rs")
    );

    let expected_set: BTreeSet<String> = EXPECTED_EXPORTS.iter().map(|&s| s.to_owned()).collect();
    assert_eq!(exported_fns, expected_set);
    Ok(())
}

fn safe_random_u32(rng: &mut SplitMix64) -> u32 {
    let v = rng.next_u32();
    if v == TEST_FAULT_SENTINEL || v == TEST_OVERFLOW_ARM_SENTINEL {
        v.wrapping_add(1)
    } else {
        v
    }
}

#[test]
#[expect(
    unsafe_code,
    reason = "Exercises all 49 C99 functions under 2,500 seeded random sequences with null, misaligned, oversized, and corrupt inputs"
)]
fn randomized_boundary_property_fuzz_2500_sequences() -> Result<(), String> {
    let corpus = load_corpus_files()?;
    let mut rng = SplitMix64::new(0x0804_5AFE_B0AD_CAFE);

    {
        let mut status_bytes = [0xAA_u8; 16];
        // SAFETY: Offset +1 into 16-byte stack array yields a non-null misaligned *mut i32.
        let mis_status = unsafe { status_bytes.as_mut_ptr().byte_add(1).cast::<i32>() };
        // SAFETY: Validating misaligned out_status must return NULL without modifying status_bytes.
        let h0 = unsafe { lt_open(null(), 0, mis_status, null_mut()) };
        assert!(h0.is_null());
        assert!(status_bytes.iter().all(|&b| b == 0xAA));

        let mut st = i32::MIN;
        let mis_fmt: *mut u32 = without_provenance_mut(3);
        // SAFETY: Misaligned out_format_index -> LT_ERR_ALIGN.
        assert!(unsafe { lt_open(null(), 0, &raw mut st, mis_fmt) }.is_null());
        assert_eq!(st, LT_ERR_ALIGN);

        let mut st2 = i32::MIN;
        // SAFETY: Null pointer with huge length checked before slice creation.
        assert!(unsafe { lt_open(null(), usize::MAX, &raw mut st2, null_mut()) }.is_null());
        assert_eq!(st2, LT_ERR_NULL);

        let dummy = [0_u8; 4];
        let mut st3 = i32::MIN;
        // SAFETY: Length exceeds MODULE_MAX_BYTES and is rejected before creating any slice.
        let h_over = unsafe {
            lt_open(
                dummy.as_ptr(),
                MODULE_MAX_BYTES + 1,
                &raw mut st3,
                null_mut(),
            )
        };
        assert!(h_over.is_null());
        assert_eq!(st3, LT_ERR_TOO_LARGE);
        let mut st4 = i32::MIN;
        // SAFETY: usize::MAX exceeds MODULE_MAX_BYTES and is rejected before slice creation.
        let h_max = unsafe { lt_open(dummy.as_ptr(), usize::MAX, &raw mut st4, null_mut()) };
        assert!(h_max.is_null());
        assert_eq!(st4, LT_ERR_TOO_LARGE);

        let mut st5 = i32::MIN;
        // SAFETY: Zero length rejected cleanly.
        assert!(unsafe { lt_open(null(), 0, &raw mut st5, null_mut()) }.is_null());
        assert_eq!(st5, LT_ERR_UNKNOWN_FORMAT);
        let mut st6 = i32::MIN;
        // SAFETY: Zero length rejected cleanly.
        assert!(unsafe { lt_open(dummy.as_ptr(), 0, &raw mut st6, null_mut()) }.is_null());
        assert_eq!(st6, LT_ERR_UNKNOWN_FORMAT);

        // SAFETY: NULL is an explicit no-op; odd address is rejected by alignment check before Box::from_raw.
        assert_eq!(unsafe { lt_close(null_mut()) }, LT_OK);
        // SAFETY: Odd pointer is rejected by alignment check before dereferencing.
        assert_eq!(unsafe { lt_close(without_provenance_mut(1)) }, LT_ERR_ALIGN);
    }

    if let Some((_, valid_bytes)) = corpus.first() {
        let mut st = i32::MIN;
        // SAFETY: `valid_bytes` is readable.
        let h = unsafe {
            lt_open(
                valid_bytes.as_ptr(),
                valid_bytes.len(),
                &raw mut st,
                null_mut(),
            )
        };
        assert!(!h.is_null());
        let mut out_f = 99_usize;
        // SAFETY: Live handle, valid buffer/slot.
        let r_unstarted_f = unsafe { lt_read_f32(h, null_mut(), 0, &raw mut out_f) };
        assert_eq!(r_unstarted_f, LT_ERR_NOT_STARTED);
        assert_eq!(out_f, 99);
        // SAFETY: Live handle, valid slot.
        let r_unstarted_i = unsafe { lt_read_i16(h, null_mut(), 0, &raw mut out_f) };
        assert_eq!(r_unstarted_i, LT_ERR_NOT_STARTED);
        // SAFETY: Live handle; playback controls before start return LT_ERR_NOT_STARTED.
        let r_unstarted_interp = unsafe { lt_set_interpolation(h, LT_INTERP_LINEAR) };
        assert_eq!(r_unstarted_interp, LT_ERR_NOT_STARTED);
        // SAFETY: Live handle; playback controls before start return LT_ERR_NOT_STARTED.
        let r_unstarted_gain = unsafe { lt_set_gain_db(h, 0.0) };
        assert_eq!(r_unstarted_gain, LT_ERR_NOT_STARTED);
        // SAFETY: Live handle; playback controls before start return LT_ERR_NOT_STARTED.
        let r_unstarted_mod_filter = unsafe { lt_set_mod_filter(h, LT_MOD_FILTER_A500) };
        assert_eq!(r_unstarted_mod_filter, LT_ERR_NOT_STARTED);
        // SAFETY: Start handle.
        assert_eq!(unsafe { lt_start(h, 48_000, LT_MODE_ONCE, 100.0) }, LT_OK);
        // SAFETY: Misaligned address is rejected before slice construction.
        let r_align_f = unsafe { lt_read_f32(h, without_provenance_mut(1), 0, &raw mut out_f) };
        assert_eq!(r_align_f, LT_ERR_ALIGN);
        // SAFETY: Misaligned address is rejected before slice construction.
        let r_align_i = unsafe { lt_read_i16(h, without_provenance_mut(1), 0, &raw mut out_f) };
        assert_eq!(r_align_i, LT_ERR_ALIGN);
        // SAFETY: Null pointer with non-zero frames rejected before slice construction.
        let r_null_1 = unsafe { lt_read_f32(h, null_mut(), 1, &raw mut out_f) };
        assert_eq!(r_null_1, LT_ERR_NULL);
        // SAFETY: Null pointer with usize::MAX rejected before overflow check.
        let r_null_max = unsafe { lt_read_f32(h, null_mut(), usize::MAX, &raw mut out_f) };
        assert_eq!(r_null_max, LT_ERR_NULL);
        let mut aligned_f = [0.0_f32; 4];
        let mut aligned_i = [0_i16; 4];
        // SAFETY: Byte length exceeds isize::MAX and is rejected before slice construction.
        let r_over_f =
            unsafe { lt_read_f32(h, aligned_f.as_mut_ptr(), usize::MAX / 4, &raw mut out_f) };
        assert_eq!(r_over_f, LT_ERR_OUT_OF_RANGE);
        // SAFETY: Byte length exceeds isize::MAX and is rejected before slice construction.
        let r_over_i =
            unsafe { lt_read_i16(h, aligned_i.as_mut_ptr(), usize::MAX / 2, &raw mut out_f) };
        assert_eq!(r_over_i, LT_ERR_OUT_OF_RANGE);

        let mut sentinel_min = 42.25_f64;
        // SAFETY: Tests alignment rejection before any write occurs.
        let r_sep_mis = unsafe {
            lt_stereo_separation_bounds(
                &raw mut sentinel_min,
                null_mut(),
                without_provenance_mut(3),
            )
        };
        assert_eq!(r_sep_mis, LT_ERR_ALIGN);
        assert_eq!(sentinel_min.to_bits(), 42.25_f64.to_bits());

        // SAFETY: Tests gain bounds alignment rejection before any write occurs.
        let r_gain_mis = unsafe {
            lt_gain_db_bounds(&raw mut sentinel_min, null_mut(), without_provenance_mut(3))
        };
        assert_eq!(r_gain_mis, LT_ERR_ALIGN);
        assert_eq!(sentinel_min.to_bits(), 42.25_f64.to_bits());

        let mut sentinel_ch = 77_u32;
        // SAFETY: Tests alignment rejection before any write occurs.
        let r_cnt_mis = unsafe {
            lt_module_counts(
                h,
                &raw mut sentinel_ch,
                null_mut(),
                null_mut(),
                null_mut(),
                without_provenance_mut(1),
            )
        };
        assert_eq!(r_cnt_mis, LT_ERR_ALIGN);
        assert_eq!(sentinel_ch, 77);

        let mut sentinel_fr = 88_u64;
        // SAFETY: Tests alignment rejection before any write occurs (misaligned out_tempo).
        let r_pos_mis = unsafe {
            lt_position(
                h,
                &raw mut sentinel_fr,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                without_provenance_mut(3),
                null_mut(),
            )
        };
        assert_eq!(r_pos_mis, LT_ERR_ALIGN);
        assert_eq!(sentinel_fr, 88);

        // SAFETY: Tests alignment rejection on 9th arg `out_loops` before any write occurs.
        let r_pos_loops_mis = unsafe {
            lt_position(
                h,
                &raw mut sentinel_fr,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                without_provenance_mut(3),
            )
        };
        assert_eq!(r_pos_loops_mis, LT_ERR_ALIGN);
        assert_eq!(sentinel_fr, 88);

        // SAFETY: Close handle.
        assert_eq!(unsafe { lt_close(h) }, LT_OK);
    }

    let mut scratch = Vec::with_capacity(4_096);
    let mut f_buf = [0.0_f32; 64];
    let mut i_buf = [0_i16; 64];
    let mut str_buf = [0_u8; 64];

    for seq in 0..2_500_usize {
        scratch.clear();
        match seq % 4 {
            0 => {
                if let Some((_, bytes)) = corpus.get(rng.next_usize(corpus.len())) {
                    scratch.extend_from_slice(bytes);
                }
            }
            1 => {
                if let Some((_, bytes)) = corpus.get(rng.next_usize(corpus.len())) {
                    scratch.extend_from_slice(bytes);
                    let flips = 1 + rng.next_usize(4);
                    for _ in 0..flips {
                        if !scratch.is_empty() {
                            let pos = rng.next_usize(scratch.len());
                            if let Some(b) = scratch.get_mut(pos) {
                                *b ^= rng.next_u8().max(1);
                            }
                        }
                    }
                }
            }
            2 => {
                if let Some((_, bytes)) = corpus.get(rng.next_usize(corpus.len())) {
                    let cut = rng.next_usize(bytes.len().min(512) + 1);
                    if let Some(sub) = bytes.get(..cut) {
                        scratch.extend_from_slice(sub);
                    }
                }
            }
            _ => {
                let len = rng.next_usize(128);
                scratch.resize(len, 0);
                for b in &mut scratch {
                    *b = rng.next_u8();
                }
            }
        }

        let mut open_st = i32::MIN;
        let mut open_fmt = u32::MAX;
        let open_ptr = if scratch.is_empty() {
            null()
        } else {
            scratch.as_ptr()
        };
        // SAFETY: `scratch` is readable for `scratch.len()` bytes.
        let handle =
            unsafe { lt_open(open_ptr, scratch.len(), &raw mut open_st, &raw mut open_fmt) };
        if handle.is_null() {
            assert!(
                matches!(
                    open_st,
                    LT_ERR_UNKNOWN_FORMAT | LT_ERR_REFUSED | LT_ERR_TOO_LARGE
                ),
                "unexpected lt_open failure status {open_st}"
            );
        } else {
            assert_eq!(open_st, LT_OK);
        }

        for _ in 0..8 {
            let pick = rng.next_usize(49);
            let target_h = match rng.next_usize(6) {
                0 => null_mut(),
                1 => without_provenance_mut(3),
                _ => handle,
            };
            let odd_u32: *mut u32 = without_provenance_mut(1);
            let odd_u64: *mut u64 = without_provenance_mut(3);
            let odd_usize: *mut usize = without_provenance_mut(1);
            let odd_f64: *mut f64 = without_provenance_mut(3);
            let mut u32_out = 0_u32;
            let mut u64_out = 0_u64;
            let mut usize_out = 0_usize;
            let mut i32_out = 0_i32;
            let mut f64_out = 0.0_f64;

            let status: Option<i32> = match pick {
                0 => {
                    let _ = lt_interface_version();
                    None
                }
                1 => {
                    let _ = lt_format_count();
                    None
                }
                2 => {
                    let (b, l, o) = match rng.next_usize(4) {
                        0 => (null_mut(), 0, &raw mut usize_out),
                        1 => (null_mut(), 8, &raw mut usize_out),
                        2 => (str_buf.as_mut_ptr().cast::<c_char>(), 2, odd_usize),
                        _ => (
                            str_buf.as_mut_ptr().cast::<c_char>(),
                            rng.next_usize(str_buf.len()),
                            &raw mut usize_out,
                        ),
                    };
                    // SAFETY: Invalid pointers are tested for rejection; valid ones point to stack buffers.
                    let rc = unsafe {
                        lt_format_info(safe_random_u32(&mut rng) % 12, rng.next_u32() % 5, b, l, o)
                    };
                    assert!(matches!(
                        rc,
                        LT_OK
                            | LT_ERR_NULL
                            | LT_ERR_ALIGN
                            | LT_ERR_INVALID_ARG
                            | LT_ERR_OUT_OF_RANGE
                            | LT_ERR_BUFFER_TOO_SMALL
                    ));
                    Some(rc)
                }
                3 => {
                    let p = if (rng.next_u64() & 3) == 0 {
                        odd_u32
                    } else {
                        &raw mut u32_out
                    };
                    // SAFETY: Tests valid and misaligned output slots.
                    Some(unsafe { lt_format_media_type_count(rng.next_u32() % 12, p) })
                }
                4 => {
                    // SAFETY: Valid stack buffers.
                    Some(unsafe {
                        lt_format_media_type(
                            rng.next_u32() % 12,
                            rng.next_u32() % 4,
                            str_buf.as_mut_ptr().cast::<c_char>(),
                            str_buf.len(),
                            &raw mut usize_out,
                        )
                    })
                }
                5 => {
                    let _ = lt_extension_count();
                    None
                }
                6 => {
                    // SAFETY: Valid stack buffers.
                    Some(unsafe {
                        lt_extension(
                            rng.next_u32() % 12,
                            str_buf.as_mut_ptr().cast::<c_char>(),
                            rng.next_usize(10),
                            &raw mut usize_out,
                        )
                    })
                }
                7 => {
                    let _ = lt_media_type_count();
                    None
                }
                8 => {
                    // SAFETY: Valid stack buffers.
                    Some(unsafe {
                        lt_media_type(
                            rng.next_u32() % 16,
                            str_buf.as_mut_ptr().cast::<c_char>(),
                            rng.next_usize(16),
                            &raw mut usize_out,
                        )
                    })
                }
                9 => {
                    let _ = lt_probe_settling_bytes();
                    None
                }
                10 => {
                    let (p, l) = match rng.next_usize(4) {
                        0 => (null(), 0),
                        1 => (null(), 10),
                        2 => (without_provenance(16), usize::MAX),
                        _ => (open_ptr, scratch.len().min(64)),
                    };
                    // SAFETY: Null/oversized inputs are rejected before slice creation.
                    Some(unsafe {
                        lt_probe(
                            p,
                            l,
                            rng.next_u64() % 128,
                            rng.next_u32() & 1,
                            &raw mut i32_out,
                            &raw mut u32_out,
                        )
                    })
                }
                11 => {
                    let p = if (rng.next_u64() & 1) == 0 {
                        odd_f64
                    } else {
                        &raw mut f64_out
                    };
                    // SAFETY: Tests valid and misaligned double slots.
                    Some(unsafe { lt_stereo_separation_bounds(p, null_mut(), null_mut()) })
                }
                12 => {
                    // SAFETY: Tests handle validation + format query.
                    Some(unsafe { lt_module_format(target_h, &raw mut u32_out) })
                }
                13 => {
                    let p = if (rng.next_u64() & 3) == 0 {
                        odd_u32
                    } else {
                        &raw mut u32_out
                    };
                    // SAFETY: Tests handle and optional count pointers.
                    Some(unsafe {
                        lt_module_counts(
                            target_h,
                            p,
                            null_mut(),
                            null_mut(),
                            null_mut(),
                            null_mut(),
                        )
                    })
                }
                14 => {
                    // SAFETY: Tests handle and order_rows range validation.
                    Some(unsafe {
                        lt_module_order_rows(
                            target_h,
                            safe_random_u32(&mut rng) % 300,
                            &raw mut u32_out,
                        )
                    })
                }
                15 => {
                    // SAFETY: Valid stack buffers.
                    Some(unsafe {
                        lt_module_title(
                            target_h,
                            str_buf.as_mut_ptr().cast::<c_char>(),
                            rng.next_usize(str_buf.len()),
                            &raw mut usize_out,
                        )
                    })
                }
                16 => {
                    // SAFETY: Valid stack buffers.
                    Some(unsafe {
                        lt_module_tracker(
                            target_h,
                            str_buf.as_mut_ptr().cast::<c_char>(),
                            rng.next_usize(str_buf.len()),
                            &raw mut usize_out,
                        )
                    })
                }
                17 => {
                    // SAFETY: Valid stack buffers.
                    Some(unsafe {
                        lt_module_instrument_name(
                            target_h,
                            rng.next_u32() % 40,
                            str_buf.as_mut_ptr().cast::<c_char>(),
                            rng.next_usize(str_buf.len()),
                            &raw mut usize_out,
                        )
                    })
                }
                18 => {
                    let rate = match rng.next_usize(4) {
                        0 => 0,
                        1 => 8_000,
                        2 => 44_100,
                        _ => 48_000,
                    };
                    let p = if (rng.next_u64() & 3) == 0 {
                        odd_u64
                    } else {
                        &raw mut u64_out
                    };
                    // SAFETY: Tests valid and misaligned u64 slot.
                    Some(unsafe { lt_measure_pass_frames(target_h, rate, p) })
                }
                19 => {
                    let rate = if (rng.next_u64() & 3) == 0 { 0 } else { 8_000 };
                    let mode = safe_random_u32(&mut rng) % 4;
                    let sep = if (rng.next_u64() & 3) == 0 {
                        f64::NAN
                    } else {
                        100.0
                    };
                    // SAFETY: Tests handle and start args.
                    Some(unsafe { lt_start(target_h, rate, mode, sep) })
                }
                20 => {
                    // SAFETY: Tests mode validation excluding test sentinels.
                    Some(unsafe { lt_set_mode(target_h, safe_random_u32(&mut rng) % 4) })
                }
                21 => {
                    // SAFETY: Tests channel mute bounds.
                    Some(unsafe { lt_set_muted(target_h, rng.next_u32() % 40, rng.next_u32() & 1) })
                }
                22 => {
                    let sep = match rng.next_usize(4) {
                        0 => f64::NAN,
                        1 => f64::INFINITY,
                        2 => -10.0,
                        _ => 125.0,
                    };
                    // SAFETY: Tests stereo separation clamping and NaN refusal.
                    Some(unsafe { lt_set_stereo_separation(target_h, sep) })
                }
                23 => {
                    let frames = rng.next_usize(32);
                    // SAFETY: `f_buf` holds 32 stereo frames.
                    Some(unsafe {
                        lt_read_f32(target_h, f_buf.as_mut_ptr(), frames, &raw mut usize_out)
                    })
                }
                24 => {
                    let frames = rng.next_usize(32);
                    // SAFETY: `i_buf` holds 32 stereo frames.
                    Some(unsafe {
                        lt_read_i16(target_h, i_buf.as_mut_ptr(), frames, &raw mut usize_out)
                    })
                }
                25 => {
                    // SAFETY: Tests frame seek.
                    Some(unsafe { lt_seek_frame(target_h, rng.next_u64() % 100_000) })
                }
                26 => {
                    // SAFETY: Tests order/row seek bounds.
                    Some(unsafe {
                        lt_seek_order_row(target_h, rng.next_u32() % 20, rng.next_u32() % 80)
                    })
                }
                27 => {
                    let tp = if (rng.next_u64() & 3) == 0 {
                        odd_f64
                    } else {
                        &raw mut f64_out
                    };
                    let lp = if (rng.next_u64() & 3) == 1 {
                        odd_u64
                    } else {
                        &raw mut u64_out
                    };
                    // SAFETY: Tests optional position slots including misaligned pointers.
                    Some(unsafe {
                        lt_position(
                            target_h,
                            &raw mut u64_out,
                            &raw mut u32_out,
                            null_mut(),
                            null_mut(),
                            null_mut(),
                            null_mut(),
                            tp,
                            lp,
                        )
                    })
                }
                28 => {
                    let p = if (rng.next_u64() & 1) == 0 {
                        odd_f64
                    } else {
                        &raw mut f64_out
                    };
                    // SAFETY: Tests valid and misaligned double slots.
                    Some(unsafe { lt_gain_db_bounds(p, null_mut(), null_mut()) })
                }
                29 => {
                    let _ = lt_interpolation_count();
                    None
                }
                30 => {
                    let _ = lt_interpolation_default();
                    None
                }
                31 => {
                    // SAFETY: Valid stack buffers.
                    Some(unsafe {
                        lt_interpolation_name(
                            rng.next_u32() % 5,
                            str_buf.as_mut_ptr().cast::<c_char>(),
                            rng.next_usize(str_buf.len()),
                            &raw mut usize_out,
                        )
                    })
                }
                32 => {
                    let p = if (rng.next_u64() & 3) == 0 {
                        odd_u32
                    } else {
                        &raw mut u32_out
                    };
                    // SAFETY: Tests handle and song_count output slot.
                    Some(unsafe { lt_module_song_count(target_h, p) })
                }
                33 => {
                    let rate = match rng.next_usize(3) {
                        0 => 0,
                        1 => 8_000,
                        _ => 48_000,
                    };
                    let p = if (rng.next_u64() & 3) == 0 {
                        odd_u64
                    } else {
                        &raw mut u64_out
                    };
                    // SAFETY: Tests sub-song pass measurement bounds and misaligned slot.
                    Some(unsafe {
                        lt_measure_song_pass_frames(target_h, rng.next_u32() % 4, rate, p)
                    })
                }
                34 => {
                    let p = if (rng.next_u64() & 3) == 0 {
                        odd_u32
                    } else {
                        &raw mut u32_out
                    };
                    // SAFETY: Tests handle and message line count output slot.
                    Some(unsafe { lt_module_message_line_count(target_h, p) })
                }
                35 => {
                    // SAFETY: Valid stack buffers.
                    Some(unsafe {
                        lt_module_message_line(
                            target_h,
                            rng.next_u32() % 8,
                            str_buf.as_mut_ptr().cast::<c_char>(),
                            rng.next_usize(str_buf.len()),
                            &raw mut usize_out,
                        )
                    })
                }
                36 => {
                    let rate = if (rng.next_u64() & 3) == 0 { 0 } else { 8_000 };
                    let mode = safe_random_u32(&mut rng) % 4;
                    let interp = safe_random_u32(&mut rng) % 5;
                    let sep = if (rng.next_u64() & 3) == 0 {
                        f64::NAN
                    } else {
                        100.0
                    };
                    let gain = if (rng.next_u64() & 3) == 0 {
                        f64::NAN
                    } else {
                        -3.0
                    };
                    // SAFETY: Tests handle and start_song args.
                    Some(unsafe {
                        lt_start_song(target_h, rng.next_u32() % 4, rate, mode, sep, interp, gain)
                    })
                }
                37 => {
                    // SAFETY: Tests interpolation mode validation excluding test sentinels.
                    Some(unsafe { lt_set_interpolation(target_h, safe_random_u32(&mut rng) % 5) })
                }
                38 => {
                    let db = match rng.next_usize(4) {
                        0 => f64::NAN,
                        1 => f64::INFINITY,
                        2 => -50.0,
                        _ => 6.0,
                    };
                    // SAFETY: Tests gain dB clamping and NaN refusal.
                    Some(unsafe { lt_set_gain_db(target_h, db) })
                }
                39 => {
                    // SAFETY: NULL close no-op.
                    Some(unsafe { lt_close(null_mut()) })
                }
                40 => {
                    let _ = lt_mod_filter_count();
                    None
                }
                41 => {
                    let _ = lt_mod_filter_default();
                    None
                }
                42 => {
                    // SAFETY: Valid stack buffers.
                    Some(unsafe {
                        lt_mod_filter_name(
                            rng.next_u32() % 5,
                            str_buf.as_mut_ptr().cast::<c_char>(),
                            rng.next_usize(str_buf.len()),
                            &raw mut usize_out,
                        )
                    })
                }
                43 => {
                    // SAFETY: Tests Amiga output validation excluding test sentinels.
                    Some(unsafe { lt_set_mod_filter(target_h, safe_random_u32(&mut rng) % 5) })
                }
                44 => {
                    let _ = lt_play_as_count();
                    None
                }
                45 => {
                    let _ = lt_play_as_default();
                    None
                }
                46 => {
                    // SAFETY: Valid stack buffers.
                    Some(unsafe {
                        lt_play_as_name(
                            rng.next_u32() % 4,
                            str_buf.as_mut_ptr().cast::<c_char>(),
                            rng.next_usize(str_buf.len()),
                            &raw mut usize_out,
                        )
                    })
                }
                47 => {
                    let mode = match rng.next_usize(4) {
                        0 => LT_PLAY_AS_TRACKER,
                        1 => LT_PLAY_AS_OPENMPT,
                        _ => rng.next_u32() % 5,
                    };
                    // SAFETY: `open_ptr` is readable for `scratch.len()` bytes or null when empty; `i32_out` and `u32_out` are valid slots.
                    let opened = unsafe {
                        lt_open_with(
                            open_ptr,
                            scratch.len().min(64),
                            mode,
                            &raw mut i32_out,
                            &raw mut u32_out,
                        )
                    };
                    if !opened.is_null() {
                        // SAFETY: Handle just returned by `lt_open_with`.
                        assert_eq!(unsafe { lt_close(opened) }, LT_OK);
                    }
                    Some(i32_out)
                }
                _ => {
                    // SAFETY: Misaligned close rejected without freeing.
                    Some(unsafe { lt_close(without_provenance_mut(3)) })
                }
            };
            if let Some(rc) = status {
                assert!(
                    rc != LT_ERR_PANIC && rc != LT_ERR_FAULTED,
                    "pick {pick} panicked or faulted with status {rc}"
                );
            }
        }

        // SAFETY: Always close the sequence's handle cleanly.
        assert_eq!(unsafe { lt_close(handle) }, LT_OK);
    }

    Ok(())
}

#[test]
#[expect(
    unsafe_code,
    reason = "Tests concurrent decoding on two OS threads and cross-thread handle migration"
)]
fn concurrent_handles_and_cross_thread_migration_match_single_thread() -> Result<(), String> {
    let corpus = load_corpus_files()?;
    let bytes_a = corpus
        .first()
        .ok_or_else(|| String::from("empty corpus"))?
        .1
        .clone();
    let bytes_b = corpus
        .get(1)
        .ok_or_else(|| String::from("corpus < 2"))?
        .1
        .clone();

    let decode_stream = |bytes: &[u8]| -> Result<(Vec<u32>, Vec<i16>), String> {
        let mut st = i32::MIN;
        // SAFETY: `bytes` is readable.
        let h = unsafe { lt_open(bytes.as_ptr(), bytes.len(), &raw mut st, null_mut()) };
        if h.is_null() {
            return Err(format!("lt_open failed ({st})"));
        }
        // SAFETY: Live handle.
        assert_eq!(unsafe { lt_start(h, 48_000, LT_MODE_LOOP, 100.0) }, LT_OK);
        let mut f_out = vec![0.0_f32; 4_096 * 2];
        let mut i_out = vec![0_i16; 4_096 * 2];
        let mut got_f = 0_usize;
        let mut got_i = 0_usize;
        // SAFETY: Buffers hold 4096 stereo frames.
        let rf = unsafe { lt_read_f32(h, f_out.as_mut_ptr(), 4_096, &raw mut got_f) };
        assert_eq!(rf, LT_OK);
        // SAFETY: Buffers hold 4096 stereo frames.
        let ri = unsafe { lt_read_i16(h, i_out.as_mut_ptr(), 4_096, &raw mut got_i) };
        assert_eq!(ri, LT_OK);
        // SAFETY: Close handle.
        assert_eq!(unsafe { lt_close(h) }, LT_OK);
        Ok((f_out.into_iter().map(f32::to_bits).collect(), i_out))
    };

    let ref_a = decode_stream(&bytes_a)?;
    let ref_b = decode_stream(&bytes_b)?;

    let a_clone = bytes_a.clone();
    let b_clone = bytes_b.clone();
    let t1 = thread::spawn(move || decode_stream(&a_clone));
    let t2 = thread::spawn(move || decode_stream(&b_clone));
    let par_a = t1.join().map_err(|_| String::from("thread 1 panicked"))??;
    let par_b = t2.join().map_err(|_| String::from("thread 2 panicked"))??;
    assert_eq!(par_a, ref_a);
    assert_eq!(par_b, ref_b);

    let mut st = i32::MIN;
    // SAFETY: `bytes_a` is readable.
    let raw = unsafe { lt_open(bytes_a.as_ptr(), bytes_a.len(), &raw mut st, null_mut()) };
    assert!(!raw.is_null());
    // SAFETY: Live handle.
    assert_eq!(unsafe { lt_start(raw, 48_000, LT_MODE_LOOP, 75.0) }, LT_OK);
    let mut mig_part1 = vec![0_i16; 512 * 2];
    let mut got1 = 0_usize;
    // SAFETY: Live handle and buffer.
    let r_m1 = unsafe { lt_read_i16(raw, mig_part1.as_mut_ptr(), 512, &raw mut got1) };
    assert_eq!(r_m1, LT_OK);
    let addr1 = raw.expose_provenance();

    let (addr2, mig_part2) = thread::spawn(move || -> Result<(usize, Vec<i16>), String> {
        let h: *mut lt_module = with_exposed_provenance_mut(addr1);
        // SAFETY: Exclusive ownership of Send `lt_module` moved to this thread.
        assert_eq!(unsafe { lt_seek_frame(h, 2_048) }, LT_OK);
        // SAFETY: Live handle.
        assert_eq!(unsafe { lt_set_muted(h, 0, 1) }, LT_OK);
        let mut buf = vec![0_i16; 512 * 2];
        let mut got = 0_usize;
        // SAFETY: Live handle and buffer.
        let r_m2 = unsafe { lt_read_i16(h, buf.as_mut_ptr(), 512, &raw mut got) };
        assert_eq!(r_m2, LT_OK);
        Ok((h.expose_provenance(), buf))
    })
    .join()
    .map_err(|_| String::from("migration thread 2 panicked"))??;

    let mig_part3 = thread::spawn(move || -> Result<Vec<i16>, String> {
        let h: *mut lt_module = with_exposed_provenance_mut(addr2);
        let mut buf = vec![0_i16; 512 * 2];
        let mut got = 0_usize;
        // SAFETY: Exclusive ownership of Send `lt_module` moved to this thread.
        let r_m3 = unsafe { lt_read_i16(h, buf.as_mut_ptr(), 512, &raw mut got) };
        assert_eq!(r_m3, LT_OK);
        // SAFETY: Close handle on third thread.
        assert_eq!(unsafe { lt_close(h) }, LT_OK);
        Ok(buf)
    })
    .join()
    .map_err(|_| String::from("migration thread 3 panicked"))??;

    // SAFETY: `bytes_a` is readable.
    let single = unsafe { lt_open(bytes_a.as_ptr(), bytes_a.len(), &raw mut st, null_mut()) };
    assert!(!single.is_null());
    // SAFETY: Live handle.
    let r_st = unsafe { lt_start(single, 48_000, LT_MODE_LOOP, 75.0) };
    assert_eq!(r_st, LT_OK);
    let (mut s1, mut s2, mut s3) = (
        vec![0_i16; 512 * 2],
        vec![0_i16; 512 * 2],
        vec![0_i16; 512 * 2],
    );
    let mut g = 0_usize;
    // SAFETY: Live handle and buffers.
    let r_s1 = unsafe { lt_read_i16(single, s1.as_mut_ptr(), 512, &raw mut g) };
    assert_eq!(r_s1, LT_OK);
    // SAFETY: Live handle.
    assert_eq!(unsafe { lt_seek_frame(single, 2_048) }, LT_OK);
    // SAFETY: Live handle.
    assert_eq!(unsafe { lt_set_muted(single, 0, 1) }, LT_OK);
    // SAFETY: Live handle and buffers.
    let r_s2 = unsafe { lt_read_i16(single, s2.as_mut_ptr(), 512, &raw mut g) };
    assert_eq!(r_s2, LT_OK);
    // SAFETY: Live handle and buffers.
    let r_s3 = unsafe { lt_read_i16(single, s3.as_mut_ptr(), 512, &raw mut g) };
    assert_eq!(r_s3, LT_OK);
    // SAFETY: Close handle.
    assert_eq!(unsafe { lt_close(single) }, LT_OK);

    assert_eq!(mig_part1, s1);
    assert_eq!(mig_part2, s2);
    assert_eq!(mig_part3, s3);
    Ok(())
}

fn exported_cdylib_symbols(so_path: &Path) -> Result<BTreeSet<String>, String> {
    let out = Command::new("nm")
        .args(["-D", "--defined-only"])
        .arg(so_path)
        .output()
        .map_err(|e| format!("run nm on {}: {e}", so_path.display()))?;
    if !out.status.success() {
        return Err(format!(
            "nm failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let mut syms = BTreeSet::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if let Some(&name) = parts.last() {
            // Filter standard ELF section markers if present, keep real exported C symbols.
            if name.starts_with('_') {
                continue;
            }
            syms.insert(name.to_owned());
        }
    }
    Ok(syms)
}

#[test]
fn c_side_profile_library_deliberate_fault_and_symbol_parity() -> Result<(), String> {
    let root = repo_root();
    let corpus = load_corpus_files()?;
    let sample_path = &corpus
        .first()
        .ok_or_else(|| String::from("empty corpus"))?
        .0;

    let tmp_dir = TempDirGuard::new("lt-c-library-fault")?;

    let shipped_out = Command::new("cargo")
        .current_dir(&root)
        .args([
            "rustc",
            "--locked",
            "--offline",
            "--profile",
            "library",
            "--crate-type",
            "staticlib,cdylib",
            "-p",
            "lighttracker-c",
            "-v",
            "--target-dir",
        ])
        .arg(&tmp_dir.path)
        .output()
        .map_err(|e| format!("cargo rustc shipped library: {e}"))?;
    if !shipped_out.status.success() {
        return Err(format!(
            "shipped library build failed:\n{}",
            String::from_utf8_lossy(&shipped_out.stderr)
        ));
    }
    let shipped_stderr = String::from_utf8_lossy(&shipped_out.stderr);
    let lib_rustc_line = shipped_stderr
        .lines()
        .find(|l| l.contains("--crate-name lighttracker_c") && l.contains("--crate-type staticlib"))
        .ok_or_else(|| format!("missing lighttracker_c rustc -v line:\n{shipped_stderr}"))?;
    assert!(
        lib_rustc_line.contains("-C lto"),
        "shipped library missing `-C lto`: {lib_rustc_line}"
    );
    assert!(
        lib_rustc_line.contains("-C overflow-checks=on"),
        "shipped library missing `-C overflow-checks=on`: {lib_rustc_line}"
    );
    assert!(
        !lib_rustc_line.contains("-C panic=abort"),
        "shipped library must not pass `-C panic=abort`: {lib_rustc_line}"
    );

    let so_path = tmp_dir.path.join("library/liblighttracker_c.so");
    let a_path = tmp_dir.path.join("library/liblighttracker_c.a");
    let shipped_syms = exported_cdylib_symbols(&so_path)?;
    let expected_syms: BTreeSet<String> = EXPECTED_EXPORTS.iter().map(|&s| s.to_owned()).collect();
    assert_eq!(shipped_syms, expected_syms);

    let _ = fs::remove_file(&so_path);
    let _ = fs::remove_file(&a_path);

    let fault_out = Command::new("cargo")
        .current_dir(&root)
        .args([
            "rustc",
            "--locked",
            "--offline",
            "--profile",
            "library",
            "--crate-type",
            "staticlib,cdylib",
            "--features",
            "test-fault",
            "-p",
            "lighttracker-c",
            "--target-dir",
        ])
        .arg(&tmp_dir.path)
        .args(["--", "--print", "native-static-libs"])
        .output()
        .map_err(|e| format!("cargo rustc test-fault library: {e}"))?;
    if !fault_out.status.success() {
        return Err(format!(
            "test-fault library build failed:\n{}",
            String::from_utf8_lossy(&fault_out.stderr)
        ));
    }
    let fault_syms = exported_cdylib_symbols(&so_path)?;
    assert_eq!(
        fault_syms, shipped_syms,
        "test-fault build must export identical symbols to shipped build"
    );

    let fault_stderr = String::from_utf8_lossy(&fault_out.stderr);
    let native_libs_line = fault_stderr
        .lines()
        .find_map(|l| l.split("native-static-libs:").nth(1))
        .unwrap_or("-lgcc_s -lutil -lrt -lpthread -lm -ldl -lc");
    let native_libs: Vec<&str> = native_libs_line.split_whitespace().collect();

    let c_src = r#"
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct lt_module lt_module;

lt_module *lt_open(const uint8_t *data, size_t data_len, int32_t *out_status, uint32_t *out_format_index);
int32_t lt_close(lt_module *mod);
int32_t lt_module_format(lt_module *mod, uint32_t *out_format_index);
int32_t lt_module_counts(lt_module *mod, uint32_t *c, uint32_t *o, uint32_t *p, uint32_t *i, uint32_t *w);
int32_t lt_module_order_rows(lt_module *mod, uint32_t order, uint32_t *out_rows);
int32_t lt_module_title(lt_module *mod, char *buf, size_t buf_len, size_t *out_len);
int32_t lt_module_tracker(lt_module *mod, char *buf, size_t buf_len, size_t *out_len);
int32_t lt_module_instrument_name(lt_module *mod, uint32_t index, char *buf, size_t buf_len, size_t *out_len);
int32_t lt_module_song_count(lt_module *mod, uint32_t *out_count);
int32_t lt_module_message_line_count(lt_module *mod, uint32_t *out_lines);
int32_t lt_module_message_line(lt_module *mod, uint32_t line_index, char *buf, size_t buf_len, size_t *out_len);
int32_t lt_measure_pass_frames(lt_module *mod, uint32_t sample_rate, uint64_t *out_frames);
int32_t lt_measure_song_pass_frames(lt_module *mod, uint32_t song_index, uint32_t sample_rate, uint64_t *out_frames);
int32_t lt_start(lt_module *mod, uint32_t sample_rate, uint32_t mode, double stereo_separation);
int32_t lt_start_song(lt_module *mod, uint32_t song_index, uint32_t sample_rate, uint32_t mode, double stereo_separation, uint32_t interpolation, double gain_db);
int32_t lt_set_mode(lt_module *mod, uint32_t mode);
int32_t lt_set_muted(lt_module *mod, uint32_t channel, uint32_t muted);
int32_t lt_set_stereo_separation(lt_module *mod, double percent);
int32_t lt_set_interpolation(lt_module *mod, uint32_t mode);
int32_t lt_set_mod_filter(lt_module *mod, uint32_t model);
int32_t lt_set_gain_db(lt_module *mod, double db);
int32_t lt_read_f32(lt_module *mod, float *out, size_t frames, size_t *out_frames);
int32_t lt_read_i16(lt_module *mod, int16_t *out, size_t frames, size_t *out_frames);
int32_t lt_seek_frame(lt_module *mod, uint64_t frame);
int32_t lt_seek_order_row(lt_module *mod, uint32_t order, uint32_t row);
int32_t lt_position(lt_module *mod, uint64_t *f, uint32_t *e, uint32_t *o, uint32_t *p, uint32_t *r, uint32_t *s, double *t, uint64_t *l);

#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #expr); return 2; } } while (0)

int main(int argc, char **argv) {
    if (argc < 2) return 1;
    FILE *fp = fopen(argv[1], "rb");
    CHECK(fp != NULL);
    CHECK(fseek(fp, 0, SEEK_END) == 0);
    long sz = ftell(fp);
    CHECK(sz > 0);
    rewind(fp);
    uint8_t *buf = (uint8_t *)malloc((size_t)sz);
    CHECK(buf != NULL);
    CHECK(fread(buf, 1, (size_t)sz, fp) == (size_t)sz);
    fclose(fp);

    int32_t st = -1;
    lt_module *a = lt_open(buf, (size_t)sz, &st, NULL);
    CHECK(a != NULL && st == 0);
    lt_module *b = lt_open(buf, (size_t)sz, &st, NULL);
    CHECK(b != NULL && st == 0);
    lt_module *c = lt_open(buf, (size_t)sz, &st, NULL);
    CHECK(c != NULL && st == 0);

    CHECK(lt_start(a, 48000u, 1u, 100.0) == 0);
    CHECK(lt_start(b, 48000u, 1u, 100.0) == 0);

    /* Deliberate fault in Started state */
    CHECK(lt_set_mode(a, 0x4C54FA17u) == 12);

    /* All 24 non-close handle calls must return LT_ERR_FAULTED (11) */
    uint32_t u32v = 0;
    uint64_t u64v = 0;
    size_t szv = 0;
    float fbuf[16];
    int16_t ibuf[16];
    CHECK(lt_module_format(a, &u32v) == 11);
    CHECK(lt_module_counts(a, &u32v, NULL, NULL, NULL, NULL) == 11);
    CHECK(lt_module_order_rows(a, 0u, &u32v) == 11);
    CHECK(lt_module_title(a, NULL, 0, &szv) == 11);
    CHECK(lt_module_tracker(a, NULL, 0, &szv) == 11);
    CHECK(lt_module_instrument_name(a, 0u, NULL, 0, &szv) == 11);
    CHECK(lt_module_song_count(a, &u32v) == 11);
    CHECK(lt_module_message_line_count(a, &u32v) == 11);
    CHECK(lt_module_message_line(a, 0u, NULL, 0, &szv) == 11);
    CHECK(lt_measure_pass_frames(a, 48000u, &u64v) == 11);
    CHECK(lt_measure_song_pass_frames(a, 0u, 48000u, &u64v) == 11);
    CHECK(lt_start(a, 48000u, 0u, 100.0) == 11);
    CHECK(lt_start_song(a, 0u, 48000u, 0u, 100.0, 1u, 0.0) == 11);
    CHECK(lt_set_mode(a, 0u) == 11);
    CHECK(lt_set_muted(a, 0u, 1u) == 11);
    CHECK(lt_set_stereo_separation(a, 100.0) == 11);
    CHECK(lt_set_interpolation(a, 1u) == 11);
    CHECK(lt_set_mod_filter(a, 1u) == 11);
    CHECK(lt_set_gain_db(a, 0.0) == 11);
    CHECK(lt_read_f32(a, fbuf, 8, &szv) == 11);
    CHECK(lt_read_i16(a, ibuf, 8, &szv) == 11);
    CHECK(lt_seek_frame(a, 0u) == 11);
    CHECK(lt_seek_order_row(a, 0u, 0u) == 11);
    CHECK(lt_position(a, &u64v, NULL, NULL, NULL, NULL, NULL, NULL, NULL) == 11);
    CHECK(lt_close(a) == 0);

    /* Deliberate fault in Opened state */
    CHECK(lt_module_order_rows(c, 0x4C54FA17u, &u32v) == 12);
    CHECK(lt_module_format(c, &u32v) == 11);
    CHECK(lt_close(c) == 0);

    /* Unrelated handle b continues playing cleanly */
    size_t got = 0;
    CHECK(lt_read_f32(b, fbuf, 8, &got) == 0 && got == 8);
    CHECK(lt_read_i16(b, ibuf, 8, &got) == 0 && got == 8);
    CHECK(lt_close(b) == 0);

    free(buf);
    puts("C_FAULT_PASS");
    return 0;
}
"#;
    let driver_c = tmp_dir.path.join("fault_driver.c");
    let driver_bin = tmp_dir.path.join("fault_driver");
    let fault_a = a_path;
    fs::write(&driver_c, c_src).map_err(|e| format!("write fault_driver.c: {e}"))?;

    let cc_out = Command::new("cc")
        .args(["-std=c99", "-Wall", "-Wextra", "-Wpedantic", "-Werror"])
        .arg(&driver_c)
        .arg(&fault_a)
        .args(&native_libs)
        .arg("-o")
        .arg(&driver_bin)
        .output()
        .map_err(|e| format!("compile C fault driver: {e}"))?;
    if !cc_out.status.success() {
        return Err(format!(
            "cc failed:\n{}",
            String::from_utf8_lossy(&cc_out.stderr)
        ));
    }

    let run_out = Command::new(&driver_bin)
        .arg(sample_path)
        .output()
        .map_err(|e| format!("run C fault driver: {e}"))?;
    if !run_out.status.success() {
        return Err(format!(
            "C fault driver exited {:?}:\nstdout: {}\nstderr: {}",
            run_out.status.code(),
            String::from_utf8_lossy(&run_out.stdout),
            String::from_utf8_lossy(&run_out.stderr)
        ));
    }
    assert!(
        String::from_utf8_lossy(&run_out.stdout).contains("C_FAULT_PASS"),
        "missing C_FAULT_PASS marker"
    );
    Ok(())
}

#[test]
#[expect(
    unsafe_code,
    reason = "Regression test verifying aliased and input-overlapping output pointers incur zero aliasing UB"
)]
fn aliased_output_and_overlapping_pointers_are_sound() -> Result<(), String> {
    let corpus = load_corpus_files()?;
    let bytes = &corpus
        .first()
        .ok_or_else(|| String::from("empty corpus"))?
        .1;
    let song = Song::open(bytes).map_err(|e| format!("Song::open: {e}"))?;
    let expected_fmt = READ_FORMATS
        .iter()
        .position(|d| d.format() == song.module().format())
        .and_then(|i| u32::try_from(i).ok())
        .ok_or_else(|| String::from("missing format index"))?;

    let mut x = f64::NAN;
    // SAFETY: OutSlot writes sequentially via raw pointers without simultaneous &mut references.
    let rc_sep = unsafe { lt_stereo_separation_bounds(&raw mut x, &raw mut x, &raw mut x) };
    assert_eq!(rc_sep, LT_OK);
    assert_eq!(x.to_bits(), STEREO_SEPARATION_MOST.to_bits());

    let mut g = f64::NAN;
    // SAFETY: OutSlot writes sequentially via raw pointers without simultaneous &mut references.
    let rc_gain = unsafe { lt_gain_db_bounds(&raw mut g, &raw mut g, &raw mut g) };
    assert_eq!(rc_gain, LT_OK);
    assert_eq!(g.to_bits(), GAIN_DB_MOST.to_bits());

    let mut shared_open = u32::MAX;
    // SAFETY: Raw pointer aliasing across out_status/out_format_index creates zero live &mut references.
    let m = unsafe {
        lt_open(
            bytes.as_ptr(),
            bytes.len(),
            (&raw mut shared_open).cast::<i32>(),
            &raw mut shared_open,
        )
    };
    assert!(!m.is_null(), "aliased lt_open returned NULL");
    assert_eq!(shared_open, u32::try_from(LT_OK).unwrap_or(u32::MAX));

    let word_count = bytes.len().div_ceil(4).max(2);
    let mut open_overlap_words = vec![0_u32; word_count];
    for (idx, chunk) in bytes.chunks(4).enumerate() {
        let mut arr = [0_u8; 4];
        for (j, &b) in chunk.iter().enumerate() {
            if let Some(slot) = arr.get_mut(j) {
                *slot = b;
            }
        }
        if let Some(w) = open_overlap_words.get_mut(idx) {
            *w = u32::from_ne_bytes(arr);
        }
    }
    let open_overlap_ptr = open_overlap_words.as_mut_ptr();
    // SAFETY: Input slice borrow ends before out_format_index and out_status are written.
    let m_overlap = unsafe {
        lt_open(
            open_overlap_ptr.cast::<u8>(),
            bytes.len(),
            open_overlap_ptr.cast::<i32>(),
            open_overlap_ptr.add(1),
        )
    };
    assert!(!m_overlap.is_null(), "input-overlapping lt_open failed");
    assert_eq!(
        open_overlap_words.first().copied(),
        Some(u32::try_from(LT_OK).unwrap_or(u32::MAX))
    );
    assert_eq!(open_overlap_words.get(1).copied(), Some(expected_fmt));
    // SAFETY: Close handle opened from overlapping buffer.
    assert_eq!(unsafe { lt_close(m_overlap) }, LT_OK);

    if let Some((_, xm_bytes)) = corpus
        .iter()
        .find(|(_, b)| b.starts_with(b"Extended Module: ") && b.len() > 80)
    {
        let truncated = xm_bytes.get(..70).unwrap_or(&[]);
        let mut shared_refused = u32::MAX;
        // SAFETY: Aliased out_status and out_format_index on refused open.
        let h_ref = unsafe {
            lt_open(
                truncated.as_ptr(),
                truncated.len(),
                (&raw mut shared_refused).cast::<i32>(),
                &raw mut shared_refused,
            )
        };
        assert!(h_ref.is_null());
        assert_eq!(
            shared_refused,
            u32::try_from(LT_ERR_REFUSED).unwrap_or(u32::MAX)
        );
    }

    let mut shared_probe = u32::MAX;
    // SAFETY: Aliased out_result and out_format_index.
    let rc_probe_alias = unsafe {
        lt_probe(
            bytes.as_ptr(),
            bytes.len(),
            0,
            0,
            (&raw mut shared_probe).cast::<i32>(),
            &raw mut shared_probe,
        )
    };
    assert_eq!(rc_probe_alias, LT_OK);
    assert_eq!(shared_probe, expected_fmt);

    let mut probe_overlap_words = vec![0_u32; word_count];
    for (idx, chunk) in bytes.chunks(4).enumerate() {
        let mut arr = [0_u8; 4];
        for (j, &b) in chunk.iter().enumerate() {
            if let Some(slot) = arr.get_mut(j) {
                *slot = b;
            }
        }
        if let Some(w) = probe_overlap_words.get_mut(idx) {
            *w = u32::from_ne_bytes(arr);
        }
    }
    let probe_overlap_ptr = probe_overlap_words.as_mut_ptr();
    // SAFETY: Input slice borrow ends before out_result and out_format_index are written.
    let rc_probe_overlap = unsafe {
        lt_probe(
            probe_overlap_ptr.cast::<u8>(),
            bytes.len(),
            0,
            0,
            probe_overlap_ptr.cast::<i32>(),
            probe_overlap_ptr.add(1),
        )
    };
    assert_eq!(rc_probe_overlap, LT_OK);
    assert_eq!(
        probe_overlap_words.first().copied(),
        Some(u32::try_from(LT_PROBE_YES).unwrap_or(u32::MAX))
    );
    assert_eq!(probe_overlap_words.get(1).copied(), Some(expected_fmt));

    let mut c = u32::MAX;
    let mut d = u32::MAX;
    // SAFETY: OutSlot writes sequentially without creating simultaneous &mut references.
    let rc_counts = unsafe {
        lt_module_counts(
            m, &raw mut c, &raw mut d, &raw mut d, &raw mut d, &raw mut d,
        )
    };
    assert_eq!(rc_counts, LT_OK);
    assert_eq!(c, u32::from(song.module().channels().get()));
    assert_eq!(d, u32::try_from(song.warnings().len()).unwrap_or(u32::MAX));

    // SAFETY: Start handle before querying position.
    assert_eq!(unsafe { lt_start(m, 48_000, LT_MODE_ONCE, 100.0) }, LT_OK);
    let mut f = u64::MAX;
    let mut d_pos = u32::MAX;
    // SAFETY: OutSlot writes sequentially without creating simultaneous &mut references.
    let rc_pos = unsafe {
        lt_position(
            m,
            &raw mut f,
            &raw mut d_pos,
            &raw mut d_pos,
            &raw mut d_pos,
            &raw mut d_pos,
            &raw mut d_pos,
            null_mut(),
            &raw mut f,
        )
    };
    assert_eq!(rc_pos, LT_OK);
    assert_eq!(f, 0);
    let ref_engine = song.engine(48_000.0, PlaybackMode::Pass, None);
    let mut ref_view = EngineView::empty(song.module().channels());
    ref_engine.view_into(&mut ref_view);
    assert_eq!(d_pos, ref_view.speed);

    let mut utf8_overlap = [0_usize; 8];
    let utf8_ptr = utf8_overlap.as_mut_ptr();
    // SAFETY: Utf8Out drops its mutable byte slice borrow before writing out_len.
    let rc_utf8 = unsafe {
        lt_format_info(
            0,
            LT_FMT_SHORT_NAME,
            utf8_ptr.cast::<c_char>(),
            core::mem::size_of_val(&utf8_overlap),
            utf8_ptr,
        )
    };
    assert_eq!(rc_utf8, LT_OK);
    assert_eq!(
        utf8_overlap.first().copied(),
        Some(
            READ_FORMATS
                .first()
                .map_or(0, |desc| desc.short_name().len())
        )
    );

    // SAFETY: Close handle cleanly.
    assert_eq!(unsafe { lt_close(m) }, LT_OK);
    Ok(())
}
