mod surface;

use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "vorbis")]
use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{InterpolationMode, PlaybackMode, STEREO_SEPARATION_NEUTRAL, Song};
use lighttracker_wav::{DITHER_SEED, EXPORT_BLOCK_FRAMES, EXPORT_RATE, WavStreamWriter};
use serde_json::{Value, json};

use surface::surface;

type TestResult = Result<(), Box<dyn Error>>;

const END: u8 = 0xff;
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_lighttracker")
}

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn make_temp_dir(tag: &str) -> Result<PathBuf, Box<dyn Error>> {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("lt-cli-info-{tag}-{}-{seq}", std::process::id()));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn put_u16_le(buf: &mut [u8], off: usize, val: u16) {
    if let Some(dst) = buf.get_mut(off..off + 2) {
        dst.copy_from_slice(&val.to_le_bytes());
    }
}

fn put_u32_le(buf: &mut [u8], off: usize, val: u32) {
    if let Some(dst) = buf.get_mut(off..off + 4) {
        dst.copy_from_slice(&val.to_le_bytes());
    }
}

fn put_bytes(buf: &mut [u8], off: usize, src: &[u8]) {
    if let Some(dst) = buf.get_mut(off..off + src.len()) {
        dst.copy_from_slice(src);
    }
}

fn put_u8(buf: &mut [u8], off: usize, val: u8) {
    if let Some(slot) = buf.get_mut(off) {
        *slot = val;
    }
}

fn fixed_chunk<const N: usize>(src: &[u8], pad: u8) -> [u8; N] {
    let mut buf = [pad; N];
    let take = src.len().min(N);
    if let (Some(dst), Some(s)) = (buf.get_mut(..take), src.get(..take)) {
        dst.copy_from_slice(s);
    }
    buf
}

fn push_padded(out: &mut Vec<u8>, text: &str, len: usize) {
    let bytes = text.as_bytes();
    let take = bytes.len().min(len);
    if let Some(slice) = bytes.get(..take) {
        out.extend_from_slice(slice);
    }
    for _ in take..len {
        out.push(0);
    }
}

fn build_synth_arp_xm() -> Vec<u8> {
    let mut b = Vec::with_capacity(2048);
    b.extend_from_slice(b"Extended Module: ");
    push_padded(&mut b, "Sunrise Arp", 20);
    b.push(0x1a);
    push_padded(&mut b, "FastTracker v2.00", 20);
    b.extend_from_slice(&0x0104_u16.to_le_bytes());
    b.extend_from_slice(&276_u32.to_le_bytes());
    b.extend_from_slice(&6_u16.to_le_bytes());
    b.extend_from_slice(&0_u16.to_le_bytes());
    b.extend_from_slice(&4_u16.to_le_bytes());
    b.extend_from_slice(&4_u16.to_le_bytes());
    b.extend_from_slice(&2_u16.to_le_bytes());
    b.extend_from_slice(&1_u16.to_le_bytes());
    b.extend_from_slice(&6_u16.to_le_bytes());
    b.extend_from_slice(&125_u16.to_le_bytes());
    let mut orders = [0_u8; 256];
    let seq = [0_u8, 1, 2, 1, 2, 3];
    if let Some(dst) = orders.get_mut(..seq.len()) {
        dst.copy_from_slice(&seq);
    }
    b.extend_from_slice(&orders);

    let mut pat0 = Vec::new();
    pat0.extend_from_slice(&[0x83, 49, 1]);
    pat0.extend_from_slice(&[0x83, 37, 2]);
    pat0.resize(pat0.len() + 254, 0x80);
    b.extend_from_slice(&9_u32.to_le_bytes());
    b.push(0);
    b.extend_from_slice(&64_u16.to_le_bytes());
    b.extend_from_slice(&u16::try_from(pat0.len()).unwrap_or(0).to_le_bytes());
    b.extend_from_slice(&pat0);

    for rows in [64_u16, 64, 32] {
        b.extend_from_slice(&9_u32.to_le_bytes());
        b.push(0);
        b.extend_from_slice(&rows.to_le_bytes());
        b.extend_from_slice(&0_u16.to_le_bytes());
    }

    for (name, high) in [("Lead Square", 12_000_i16), ("Soft Bass", 8_000_i16)] {
        b.extend_from_slice(&263_u32.to_le_bytes());
        push_padded(&mut b, name, 22);
        b.push(0);
        b.extend_from_slice(&1_u16.to_le_bytes());
        b.extend_from_slice(&40_u32.to_le_bytes());
        b.extend_from_slice(&[0_u8; 96]);
        b.extend_from_slice(&[0_u8; 48]);
        b.extend_from_slice(&[0_u8; 48]);
        b.extend_from_slice(&[0_u8; 16]);
        b.extend_from_slice(&[0_u8; 22]);

        b.extend_from_slice(&64_u32.to_le_bytes());
        b.extend_from_slice(&0_u32.to_le_bytes());
        b.extend_from_slice(&64_u32.to_le_bytes());
        b.push(64);
        b.push(0);
        b.push(0x11);
        b.push(128);
        b.push(0);
        b.push(0);
        push_padded(&mut b, name, 22);

        let mut prev = 0_i16;
        for i in 0..32_u8 {
            let target = if i < 16 { high } else { -high };
            let delta = target.wrapping_sub(prev);
            prev = target;
            b.extend_from_slice(&delta.to_le_bytes());
        }
    }
    b
}

fn build_dual_tunes_mtm() -> Vec<u8> {
    dual_tunes_mtm(None)
}

fn dual_tunes_mtm(song_two_note: Option<u8>) -> Vec<u8> {
    let mut comment = Vec::new();
    comment.extend_from_slice(&fixed_chunk::<39>(b"Composed in 1994", b' '));
    comment.push(0);
    comment.extend_from_slice(&[b' '; 39]);
    comment.push(0);
    comment.extend_from_slice(&fixed_chunk::<39>(b"Greetings to all trackers", b' '));
    comment.push(0);

    let mut out = vec![0_u8; 66];
    put_bytes(&mut out, 0, b"MTM");
    put_u8(&mut out, 3, 0x10);
    put_bytes(&mut out, 4, b"Dual Tunes");
    put_u16_le(&mut out, 24, if song_two_note.is_some() { 2 } else { 1 });
    put_u8(&mut out, 26, 2);
    put_u8(&mut out, 27, 3);
    put_u16_le(&mut out, 28, u16::try_from(comment.len()).unwrap_or(0));
    put_u8(&mut out, 30, 1);
    put_u8(&mut out, 32, 64);
    put_u8(&mut out, 33, 2);
    put_u8(&mut out, 34, 3);
    put_u8(&mut out, 35, 12);

    let mut sh = [0_u8; 37];
    put_bytes(&mut sh, 0, b"Lead Pulse");
    put_u32_le(&mut sh, 22, 64);
    put_u32_le(&mut sh, 26, 0);
    put_u32_le(&mut sh, 30, 64);
    put_u8(&mut sh, 35, 64);
    out.extend_from_slice(&sh);

    let mut ord = [END; 128];
    put_bytes(&mut ord, 0, &[0, END, 1, 2]);
    out.extend_from_slice(&ord);

    for note in core::iter::once(24).chain(song_two_note) {
        let mut track = [0_u8; 64 * 3];
        put_u8(&mut track, 0, note << 2);
        put_u8(&mut track, 1, 1 << 4);
        out.extend_from_slice(&track);
    }

    for pat in 0..3_u16 {
        let mut seq = [0_u16; 32];
        if let Some(first) = seq.first_mut() {
            *first = if pat > 0 && song_two_note.is_some() {
                2
            } else {
                1
            };
        }
        for t in seq {
            out.extend_from_slice(&t.to_le_bytes());
        }
    }

    out.extend_from_slice(&comment);
    out.extend_from_slice(&[0x80_u8; 64]);
    out
}

fn build_one_line_ult(lines: &[[u8; 32]]) -> Vec<u8> {
    let mut out = vec![0_u8; 48];
    put_bytes(&mut out, 0, b"MAS_UTrack_V004");
    put_bytes(&mut out, 15, b"Single Line Note");
    put_u8(&mut out, 47, u8::try_from(lines.len()).unwrap_or(0));
    for line in lines {
        out.extend_from_slice(line);
    }

    out.push(1);
    let mut sh = [0_u8; 66];
    put_bytes(&mut sh, 0, b"Lead Sine");
    put_u32_le(&mut sh, 44, 0);
    put_u32_le(&mut sh, 48, 64);
    put_u32_le(&mut sh, 52, 0);
    put_u32_le(&mut sh, 56, 64);
    put_u8(&mut sh, 60, 255);
    put_u8(&mut sh, 61, 8);
    put_u16_le(&mut sh, 62, 8363);
    out.extend_from_slice(&sh);

    let mut ord = [END; 256];
    put_u8(&mut ord, 0, 0);
    out.extend_from_slice(&ord);
    out.push(1);
    out.push(0);
    out.extend_from_slice(&[3, 12]);
    out.extend_from_slice(&[25, 1, 0, 0, 0]);
    out.extend_from_slice(&[0xfc, 63, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&[0xfc, 64, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&[0_u8; 64]);
    out
}

fn build_long_line_far(msg: &[u8]) -> Vec<u8> {
    let msg_len = u16::try_from(msg.len()).unwrap_or(0);
    let header_len: u16 = 98 + msg_len + 771;
    let mut out = vec![0_u8; usize::from(header_len)];
    put_bytes(&mut out, 0, b"FAR\xfe");
    put_bytes(&mut out, 4, b"Wide FAR Message");
    put_bytes(&mut out, 44, b"\r\n\x1a");
    put_u16_le(&mut out, 47, header_len);
    put_u8(&mut out, 49, 0x10);
    put_u8(&mut out, 50, 1);
    put_u8(&mut out, 75, 4);
    put_u8(&mut out, 76, 8);
    put_u16_le(&mut out, 96, msg_len);
    put_bytes(&mut out, 98, msg);

    let ot = 98 + msg.len();
    for slot in out.get_mut(ot..ot + 256).into_iter().flatten() {
        *slot = END;
    }
    put_u8(&mut out, ot, 0);
    put_u8(&mut out, ot + 256, 1);
    put_u8(&mut out, ot + 257, 1);
    put_u8(&mut out, ot + 258, 0);
    let pat_size: u16 = 2 + 64 * 16 * 4;
    put_u16_le(&mut out, ot + 259, pat_size);

    out.push(62);
    out.push(0);
    let mut cells = vec![0_u8; 64 * 16 * 4];
    put_bytes(&mut cells, 0, &[25, 0, 16, 0]);
    out.extend_from_slice(&cells);

    out.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
    let mut sh = [0_u8; 48];
    put_bytes(&mut sh, 0, b"far-smp");
    put_u32_le(&mut sh, 32, 64);
    put_u8(&mut sh, 37, 15);
    put_u32_le(&mut sh, 38, 0);
    put_u32_le(&mut sh, 42, 64);
    put_u8(&mut sh, 47, 0x08);
    out.extend_from_slice(&sh);
    out.extend_from_slice(&[0_u8; 64]);
    out
}

fn build_669_banner() -> Vec<u8> {
    let mut msg108 = [b' '; 108];
    put_bytes(&mut msg108, 0, b"Banner Title Line 1");
    put_bytes(&mut msg108, 36, b"Second Line");
    put_bytes(&mut msg108, 72, b"Third Line");
    let mut out = vec![0_u8; 497];
    put_bytes(&mut out, 0, b"if");
    put_bytes(&mut out, 2, &msg108);
    put_u8(&mut out, 110, 1);
    put_u8(&mut out, 111, 1);
    put_u8(&mut out, 112, 0);
    for i in 0..128_usize {
        put_u8(&mut out, 113 + i, if i == 0 { 0 } else { END });
        put_u8(&mut out, 241 + i, 4);
        put_u8(&mut out, 369 + i, 63);
    }
    let mut sh = [0_u8; 25];
    put_bytes(&mut sh, 0, b"six69-smp");
    put_u32_le(&mut sh, 13, 64);
    put_u32_le(&mut sh, 17, 0);
    put_u32_le(&mut sh, 21, 64);
    out.extend_from_slice(&sh);
    let mut pat = vec![0xff_u8; 64 * 8 * 3];
    put_bytes(&mut pat, 0, &[24 << 2, 0x0f, 0xff]);
    out.extend_from_slice(&pat);
    out.extend_from_slice(&[0x80_u8; 64]);
    out
}

#[test]
fn screen_3_preserves_all_eleven_entry_lines_and_entry_json_keys() -> TestResult {
    let dir = make_temp_dir("screen3")?;
    fs::write(dir.join("synth-arp.xm"), build_synth_arp_xm())?;

    let plain = Command::new(bin_path())
        .args(["info", "synth-arp.xm"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(plain.status.code(), Some(0));
    assert!(plain.stderr.is_empty());
    let plain_text = String::from_utf8(plain.stdout)?;
    let golden = surface(&golden_dir().join("screen-3-info.txt"))?;
    assert_eq!(plain_text, golden);

    let expected_entry_prefix = [
        "File:          synth-arp.xm",
        "Title:         Sunrise Arp",
        "Length:        0:42 (42.24 s)",
        "Channels:      4",
        "Module kind:   FastTracker 2 (.xm)",
        "Saved by:      FastTracker v2.00",
        "Instruments:   2",
        "  1  Lead Square",
        "  2  Soft Bass",
        "Warnings:      none",
        "Layout:        6 orders, 4 patterns",
    ];
    let lines: Vec<&str> = plain_text.lines().collect();
    assert_eq!(lines.get(..11), Some(expected_entry_prefix.as_slice()));
    assert_eq!(lines.get(11), Some(&"Songs:         1"));
    assert_eq!(lines.get(12), Some(&"Message:       none"));
    assert_eq!(lines.len(), 13);

    let json_out = Command::new(bin_path())
        .args(["info", "--format", "json", "synth-arp.xm"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(json_out.status.code(), Some(0));
    let val: Value = serde_json::from_slice(&json_out.stdout)?;
    assert_eq!(
        val,
        json!({
            "input": "synth-arp.xm",
            "title": "Sunrise Arp",
            "length_seconds": 42.24,
            "channels": 4,
            "tracker_kind": "xm",
            "tracker_display": "FastTracker 2",
            "saved_by": "FastTracker v2.00",
            "instruments": ["Lead Square", "Soft Bass"],
            "orders": 6,
            "patterns": 4,
            "warnings": [],
            "songs": 1,
            "message": null
        })
    );

    let jsonl_out = Command::new(bin_path())
        .args(["info", "--format", "jsonl", "synth-arp.xm"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(jsonl_out.status.code(), Some(0));
    let jsonl_text = String::from_utf8(jsonl_out.stdout)?;
    let jlines: Vec<&str> = jsonl_text.lines().collect();
    assert_eq!(jlines.len(), 3);
    let rec: Value = serde_json::from_str(jlines.get(1).copied().unwrap_or(""))?;
    assert_eq!(rec, val);

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn dual_tunes_single_line_wide_far_and_669_banner_screens_match() -> TestResult {
    let dir = make_temp_dir("rich")?;
    fs::write(dir.join("dual-tunes.mtm"), build_dual_tunes_mtm())?;
    fs::write(
        dir.join("one-line.ult"),
        build_one_line_ult(&[fixed_chunk::<32>(b"Hello from UltraTracker", b' ')]),
    )?;
    fs::write(
        dir.join("all-blank.ult"),
        build_one_line_ult(&[[b' '; 32], [0_u8; 32]]),
    )?;
    let ruler_132: Vec<u8> = (0..132_usize)
        .map(|i| b'A' + u8::try_from(i % 26).unwrap_or(0))
        .collect();
    fs::write(dir.join("wide.far"), build_long_line_far(&ruler_132))?;
    fs::write(dir.join("banner.669"), build_669_banner())?;

    let b_plain = Command::new(bin_path())
        .args(["info", "dual-tunes.mtm"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(b_plain.status.code(), Some(0));
    let b_text = String::from_utf8(b_plain.stdout)?;
    let b_golden = surface(&golden_dir().join("screen-3b-info-dual-tunes.txt"))?;
    assert_eq!(b_text, b_golden);
    for line in b_text.lines() {
        assert!(
            line.chars().count() <= 80,
            "Screen B exceeds 80 cols: {line}"
        );
    }

    let b_json = Command::new(bin_path())
        .args(["info", "--format", "json", "dual-tunes.mtm"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(b_json.status.code(), Some(0));
    let b_val: Value = serde_json::from_slice(&b_json.stdout)?;
    assert_eq!(
        b_val,
        json!({
            "input": "dual-tunes.mtm",
            "title": "Dual Tunes",
            "length_seconds": 7.68,
            "channels": 2,
            "tracker_kind": "mtm",
            "tracker_display": "MultiTracker",
            "saved_by": "MultiTracker 1.0",
            "instruments": ["Lead Pulse"],
            "orders": 1,
            "patterns": 3,
            "warnings": [],
            "songs": 2,
            "message": [
                "Composed in 1994",
                "",
                "Greetings to all trackers"
            ]
        })
    );

    let b_jsonl = Command::new(bin_path())
        .args(["info", "--format", "jsonl", "dual-tunes.mtm"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(b_jsonl.status.code(), Some(0));
    let b_jsonl_str = String::from_utf8(b_jsonl.stdout)?;
    let b_jlines: Vec<&str> = b_jsonl_str.lines().collect();
    assert_eq!(b_jlines.len(), 3);
    assert_eq!(
        serde_json::from_str::<Value>(b_jlines.get(1).copied().unwrap_or(""))?,
        b_val
    );

    let c_plain = Command::new(bin_path())
        .args(["info", "one-line.ult"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(c_plain.status.code(), Some(0));
    let c_text = String::from_utf8(c_plain.stdout)?;
    let c_golden = surface(&golden_dir().join("screen-3c-info-one-line.txt"))?;
    assert_eq!(c_text, c_golden);

    let blank_plain = Command::new(bin_path())
        .args(["info", "all-blank.ult"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(blank_plain.status.code(), Some(0));
    let blank_text = String::from_utf8(blank_plain.stdout)?;
    assert!(blank_text.ends_with("Songs:         1\nMessage:       none\n"));
    let blank_json = Command::new(bin_path())
        .args(["info", "--format", "json", "all-blank.ult"])
        .current_dir(&dir)
        .output()?;
    let blank_val: Value = serde_json::from_slice(&blank_json.stdout)?;
    assert_eq!(blank_val.get("message"), Some(&Value::Null));

    let wide_plain = Command::new(bin_path())
        .args(["info", "wide.far"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(wide_plain.status.code(), Some(0));
    let wide_text = String::from_utf8(wide_plain.stdout)?;
    let expected_ruler = String::from_utf8(ruler_132)?;
    let wide_lines: Vec<&str> = wide_text.lines().collect();
    assert_eq!(
        wide_lines.get(wide_lines.len() - 2),
        Some(&"Message:       1 line")
    );
    assert_eq!(
        wide_lines.last().copied(),
        Some(format!("  {expected_ruler}").as_str())
    );

    let s669_json = Command::new(bin_path())
        .args(["info", "--format", "json", "banner.669"])
        .current_dir(&dir)
        .output()?;
    assert_eq!(s669_json.status.code(), Some(0));
    let s669_val: Value = serde_json::from_slice(&s669_json.stdout)?;
    assert_eq!(s669_val.get("title"), Some(&json!("Banner Title Line 1")));
    assert_eq!(
        s669_val.get("message"),
        Some(&json!(["Banner Title Line 1", "Second Line", "Third Line"]))
    );

    fs::remove_dir_all(&dir)?;
    Ok(())
}

fn reference_wav(
    bytes: &[u8],
    subsong: usize,
    interpolation: InterpolationMode,
) -> Result<Vec<u8>, String> {
    let song = Song::open(bytes).map_err(|err| err.to_string())?;
    let rate = f64::from(EXPORT_RATE);
    let pass = song
        .measure_subsong_pass(subsong, rate)
        .map_err(|err| err.to_string())?;
    let total = pass.frames();
    let mut engine = song
        .engine_for_subsong(subsong, rate, PlaybackMode::Pass, Some(&pass))
        .map_err(|err| err.to_string())?;
    engine
        .set_stereo_separation(STEREO_SEPARATION_NEUTRAL)
        .map_err(|err| err.to_string())?;
    engine.set_interpolation(interpolation);
    let mut writer = WavStreamWriter::new(EXPORT_RATE, DITHER_SEED, Some(total))
        .map_err(|err| err.to_string())?;
    let mut out = writer.header().map_err(|err| err.to_string())?.to_vec();
    let (mut left, mut right) = (
        vec![0.0_f32; EXPORT_BLOCK_FRAMES],
        vec![0.0_f32; EXPORT_BLOCK_FRAMES],
    );
    let mut pcm = Vec::with_capacity(EXPORT_BLOCK_FRAMES.saturating_mul(4));
    let block = u64::try_from(EXPORT_BLOCK_FRAMES).unwrap_or(u64::MAX);
    let mut done = 0_u64;
    while done < total {
        let n_u64 = total.saturating_sub(done).min(block);
        let n = usize::try_from(n_u64).unwrap_or(EXPORT_BLOCK_FRAMES);
        engine
            .render(&mut left, &mut right, n, 0)
            .map_err(|err| err.to_string())?;
        let (Some(l), Some(r)) = (left.get(..n), right.get(..n)) else {
            return Err(String::from("a block longer than its buffers"));
        };
        pcm.clear();
        writer
            .write_block_into(l, r, &mut pcm)
            .map_err(|err| err.to_string())?;
        out.extend_from_slice(&pcm);
        done = done.saturating_add(n_u64);
    }
    writer.finish().map_err(|err| err.to_string())?;
    Ok(out)
}

#[test]
fn render_song_and_interpolation_options_choose_the_song_and_how_samples_are_read() -> TestResult {
    let dir = make_temp_dir("song-and-reads")?;
    // Replace the silent fixture sample with a sawtooth so interpolation modes differ.
    let mut voiced = dual_tunes_mtm(Some(36));
    let start = voiced.len().saturating_sub(64);
    for (byte, step) in voiced.iter_mut().skip(start).zip((0_u8..=252).step_by(4)) {
        *byte = step;
    }
    fs::write(dir.join("dual-tunes.mtm"), &voiced)?;
    let run = |args: &[&str]| {
        Command::new(bin_path())
            .args(args)
            .current_dir(&dir)
            .output()
    };
    let wav = |name: &str| fs::read(dir.join("out").join(name));

    for args in [
        &["render", "dual-tunes.mtm", "--into", "out"][..],
        &["render", "dual-tunes.mtm", "--into", "out", "--song", "2"],
    ] {
        let done = run(args)?;
        assert_eq!(
            done.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
    }
    let (first, second) = (wav("dual-tunes.wav")?, wav("dual-tunes (song 2).wav")?);
    assert!(
        first == reference_wav(&voiced, 0, InterpolationMode::Linear)?,
        "song 1 as the engine renders it"
    );
    assert!(
        second == reference_wav(&voiced, 1, InterpolationMode::Linear)?,
        "song 2 as the engine renders it"
    );
    let heard = |file: &[u8]| file.get(44..44 + 4 * 4800).map(<[u8]>::to_vec);
    assert!(
        heard(&first).is_some() && heard(&first) != heard(&second),
        "song 2 sounds otherwise from its first frames"
    );

    let missing = run(&["render", "dual-tunes.mtm", "--into", "lacks", "--song", "3"])?;
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("render.song_out_of_range"));
    assert!(!dir.join("lacks").join("dual-tunes (song 3).wav").exists());
    let zero = run(&["render", "dual-tunes.mtm", "--into", "out", "--song", "0"])?;
    assert_eq!(zero.status.code(), Some(2));

    let cubic = run(&[
        "render",
        "dual-tunes.mtm",
        "--output",
        "out/cubic.wav",
        "--interpolation",
        "cubic",
    ])?;
    assert_eq!(
        cubic.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&cubic.stderr)
    );
    let cubic_bytes = wav("cubic.wav")?;
    assert!(
        cubic_bytes == reference_wav(&voiced, 0, InterpolationMode::Cubic)?,
        "cubic reads as the engine reads cubic"
    );
    assert!(cubic_bytes != first, "cubic reads rendered as linear ones");
    let nearest = run(&[
        "render",
        "dual-tunes.mtm",
        "--output",
        "out/nearest-1.wav",
        "--interpolation",
        "none",
    ])?;
    assert_eq!(nearest.status.code(), Some(0));
    assert!(
        wav("nearest-1.wav")? == reference_wav(&voiced, 0, InterpolationMode::None)?,
        "nearest reads as the engine reads nearest"
    );
    let unknown = run(&[
        "render",
        "dual-tunes.mtm",
        "--into",
        "out",
        "--interpolation",
        "sinc",
    ])?;
    assert_eq!(unknown.status.code(), Some(2));

    let record = run(&[
        "render",
        "dual-tunes.mtm",
        "--output",
        "out/nearest.wav",
        "--song",
        "2",
        "--interpolation",
        "none",
        "--format",
        "json",
    ])?;
    let value: Value = serde_json::from_slice(&record.stdout)?;
    assert_eq!(value.get("song"), Some(&Value::from(2)), "{value}");
    assert_eq!(
        value.get("interpolation"),
        Some(&Value::from("none")),
        "{value}"
    );

    let plan = run(&[
        "render",
        "-n",
        "dual-tunes.mtm",
        "--into",
        "out",
        "--song",
        "2",
        "--interpolation",
        "none",
        "--format",
        "plain",
    ])?;
    let screen = String::from_utf8_lossy(&plan.stdout);
    assert!(
        screen.contains("Song:          2 of 2") && screen.contains("Interpolation: none\n"),
        "{screen}"
    );

    for [option, value] in [
        ["--song", "0"],
        ["--interpolation", "sinc"],
        ["--mod-filter", "a600"],
        ["--play-as", "ft2"],
    ] {
        let refused = run(&["play", "dual-tunes.mtm", option, value])?;
        assert_eq!(refused.status.code(), Some(2), "play {option} {value}");
    }

    let mod_bytes = build_mod_filter_test_song();
    fs::write(dir.join("mod-filter.mod"), &mod_bytes)?;
    let mod_off = run(&[
        "render",
        "mod-filter.mod",
        "--output",
        "out/mod-filter-off.wav",
    ])?;
    assert_eq!(mod_off.status.code(), Some(0));
    let mod_a500 = run(&[
        "render",
        "mod-filter.mod",
        "--output",
        "out/mod-filter-a500.wav",
        "--mod-filter",
        "a500",
        "--format",
        "json",
    ])?;
    assert_eq!(
        mod_a500.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&mod_a500.stderr)
    );
    let a500_json: Value = serde_json::from_slice(&mod_a500.stdout)?;
    assert_eq!(
        a500_json.get("mod_filter"),
        Some(&Value::from("a500")),
        "{a500_json}"
    );
    assert!(
        wav("mod-filter-a500.wav")? != wav("mod-filter-off.wav")?,
        "--mod-filter a500 must alter MOD output"
    );
    let mod_filter_plan = run(&[
        "render",
        "-n",
        "mod-filter.mod",
        "--into",
        "out",
        "--mod-filter",
        "a1200",
        "--format",
        "plain",
    ])?;
    let mod_filter_screen = String::from_utf8_lossy(&mod_filter_plan.stdout);
    assert!(
        mod_filter_screen.contains("MOD filter:    a1200\n"),
        "{mod_filter_screen}"
    );
    let bad_mod_filter = run(&[
        "render",
        "mod-filter.mod",
        "--into",
        "out",
        "--mod-filter",
        "a600",
    ])?;
    assert_eq!(bad_mod_filter.status.code(), Some(2));

    fs::write(dir.join("play-as.xm"), build_play_as_xm())?;
    let info_tracker = run(&["info", "--format", "json", "play-as.xm"])?;
    assert_eq!(info_tracker.status.code(), Some(0));
    let info_openmpt = run(&[
        "info",
        "--format",
        "json",
        "--play-as",
        "openmpt",
        "play-as.xm",
    ])?;
    assert_eq!(info_openmpt.status.code(), Some(0));
    let info_t_val: Value = serde_json::from_slice(&info_tracker.stdout)?;
    let info_o_val: Value = serde_json::from_slice(&info_openmpt.stdout)?;
    assert_ne!(
        info_t_val.get("length_seconds"),
        info_o_val.get("length_seconds"),
        "info --play-as openmpt must report OpenMPT length"
    );
    let check_openmpt = run(&["check", "--play-as", "openmpt", "play-as.xm"])?;
    assert_eq!(check_openmpt.status.code(), Some(0));

    let ren_tracker = run(&[
        "render",
        "play-as.xm",
        "--output",
        "out/play-as-tracker.wav",
    ])?;
    assert_eq!(ren_tracker.status.code(), Some(0));
    let ren_openmpt = run(&[
        "render",
        "play-as.xm",
        "--output",
        "out/play-as-openmpt.wav",
        "--play-as",
        "openmpt",
        "--format",
        "json",
    ])?;
    assert_eq!(
        ren_openmpt.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&ren_openmpt.stderr)
    );
    let openmpt_json: Value = serde_json::from_slice(&ren_openmpt.stdout)?;
    assert_eq!(
        openmpt_json.get("play_as"),
        Some(&Value::from("openmpt")),
        "{openmpt_json}"
    );
    assert!(
        wav("play-as-openmpt.wav")? != wav("play-as-tracker.wav")?,
        "--play-as openmpt must alter XM output"
    );
    let play_as_plan = run(&[
        "render",
        "-n",
        "play-as.xm",
        "--into",
        "out",
        "--play-as",
        "openmpt",
        "--format",
        "plain",
    ])?;
    let play_as_screen = String::from_utf8_lossy(&play_as_plan.stdout);
    assert!(
        play_as_screen.contains("Play as:       openmpt\n"),
        "{play_as_screen}"
    );
    for verb in ["info", "check", "render"] {
        let bad = run(&[verb, "play-as.xm", "--play-as", "ft2"])?;
        assert_eq!(bad.status.code(), Some(2), "{verb} --play-as ft2");
    }

    fs::remove_dir_all(&dir)?;
    Ok(())
}

fn build_play_as_xm() -> Vec<u8> {
    let mut out = vec![0_u8; 336];
    put_bytes(&mut out, 0, b"Extended Module: ");
    put_bytes(&mut out, 17, b"Play as");
    put_u8(&mut out, 37, 0x1a);
    put_bytes(&mut out, 38, b"FastTracker v2.00   ");
    put_u16_le(&mut out, 58, 0x0104);
    put_u32_le(&mut out, 60, 276);
    put_u16_le(&mut out, 64, 1);
    put_u16_le(&mut out, 68, 1);
    put_u16_le(&mut out, 70, 1);
    put_u16_le(&mut out, 72, 1);
    put_u16_le(&mut out, 74, 1);
    put_u16_le(&mut out, 76, 1);
    put_u16_le(&mut out, 78, 122);
    out.extend_from_slice(&9_u32.to_le_bytes());
    out.push(0);
    out.extend_from_slice(&8_u16.to_le_bytes());
    out.extend_from_slice(&10_u16.to_le_bytes());
    out.extend_from_slice(&[0x83, 49, 1, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80]);

    let mut inst = vec![0_u8; 263];
    put_u32_le(&mut inst, 0, 263);
    put_u16_le(&mut inst, 27, 1);
    put_u32_le(&mut inst, 29, 40);
    out.extend_from_slice(&inst);

    let mut smp = vec![0_u8; 40];
    put_u32_le(&mut smp, 0, 128);
    put_u32_le(&mut smp, 8, 128);
    put_bytes(&mut smp, 12, &[64, 0, 1, 128]);
    out.extend_from_slice(&smp);

    let mut pcm = vec![0_u8; 128];
    put_u8(&mut pcm, 0, 0x60);
    put_u8(&mut pcm, 64, 0x40);
    out.extend_from_slice(&pcm);
    out
}

fn build_mod_filter_test_song() -> Vec<u8> {
    let mut b = vec![0_u8; 1084 + 1024 + 32];
    put_bytes(&mut b, 0, b"Amiga Test");
    put_u8(&mut b, 20 + 23, 16);
    put_u8(&mut b, 20 + 25, 64);
    put_u8(&mut b, 20 + 29, 1);
    put_u8(&mut b, 950, 1);
    put_u8(&mut b, 951, 127);
    put_bytes(&mut b, 1080, b"M.K.");
    put_bytes(&mut b, 1084, &[0x01, 0xAC, 0x1F, 0x01]);
    put_bytes(&mut b, 1084 + 16, &[0x00, 0x00, 0x0D, 0x00]);
    let [pos] = 100_i8.to_le_bytes();
    let [neg] = (-100_i8).to_le_bytes();
    for (i, slot) in b.iter_mut().skip(2108).take(32).enumerate() {
        *slot = if i < 16 { pos } else { neg };
    }
    b
}

#[cfg(feature = "vorbis")]
fn reference_export(bytes: &[u8], subsong: usize, format: ExportFormat) -> Result<Vec<u8>, String> {
    let song = Song::open(bytes).map_err(|err| err.to_string())?;
    let rate = f64::from(EXPORT_RATE);
    let pass = song
        .measure_subsong_pass(subsong, rate)
        .map_err(|err| err.to_string())?;
    let total = pass.frames();
    let mut engine = song
        .engine_for_subsong(subsong, rate, PlaybackMode::Pass, Some(&pass))
        .map_err(|err| err.to_string())?;
    engine
        .set_stereo_separation(STEREO_SEPARATION_NEUTRAL)
        .map_err(|err| err.to_string())?;
    let mut encoder = format
        .encoder(EXPORT_RATE, Some(total))
        .map_err(|err| err.to_string())?;
    let (mut left, mut right) = (
        vec![0.0_f32; EXPORT_BLOCK_FRAMES],
        vec![0.0_f32; EXPORT_BLOCK_FRAMES],
    );
    let mut body = Vec::new();
    let block = u64::try_from(EXPORT_BLOCK_FRAMES).unwrap_or(u64::MAX);
    let mut done = 0_u64;
    while done < total {
        let n_u64 = total.saturating_sub(done).min(block);
        let n = usize::try_from(n_u64).unwrap_or(EXPORT_BLOCK_FRAMES);
        engine
            .render(&mut left, &mut right, n, 0)
            .map_err(|err| err.to_string())?;
        let (Some(l), Some(r)) = (left.get(..n), right.get(..n)) else {
            return Err(String::from("a block longer than its buffers"));
        };
        encoder
            .write_into(l, r, &mut body)
            .map_err(|err| err.to_string())?;
        done = done.saturating_add(n_u64);
    }
    let mut file = encoder
        .finish_into(&mut body)
        .map_err(|err| err.to_string())?;
    file.extend_from_slice(&body);
    Ok(file)
}

#[cfg(feature = "vorbis")]
#[test]
fn render_writes_the_format_a_name_or_to_chooses_as_the_encoders_write_it() -> TestResult {
    let dir = make_temp_dir("formats")?;
    let mut voiced = dual_tunes_mtm(Some(36));
    let start = voiced.len().saturating_sub(64);
    for (byte, step) in voiced.iter_mut().skip(start).zip((0_u8..=252).step_by(4)) {
        *byte = step;
    }
    fs::write(dir.join("dual-tunes.mtm"), &voiced)?;
    fs::create_dir_all(dir.join("out"))?;
    let run = |args: &[&str]| {
        Command::new(bin_path())
            .args(args)
            .current_dir(&dir)
            .output()
    };
    let out = |name: &str| fs::read(dir.join("out").join(name));
    let ok = |done: &std::process::Output| {
        assert_eq!(
            done.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
    };

    for (args, name, format) in [
        (
            &["--output", "out/a.flac"][..],
            "a.flac",
            ExportFormat::Flac,
        ),
        (&["--output", "out/b.MP3"], "b.MP3", ExportFormat::Mp3),
        (
            &["--to", "ogg", "--output", "out/c.ogg"],
            "c.ogg",
            ExportFormat::Ogg,
        ),
        (
            &["--to", "wav", "--output", "out/d.flac"],
            "d.flac",
            ExportFormat::Wav,
        ),
    ] {
        let mut argv = vec!["render", "dual-tunes.mtm"];
        argv.extend_from_slice(args);
        ok(&run(&argv)?);
        assert!(
            out(name)? == reference_export(&voiced, 0, format)?,
            "{name} is the {} the encoder writes",
            format.name()
        );
    }

    ok(&run(&[
        "render",
        "dual-tunes.mtm",
        "--into",
        "out",
        "--song",
        "2",
        "--to",
        "mp3",
    ])?);
    assert!(out("dual-tunes (song 2).mp3")? == reference_export(&voiced, 1, ExportFormat::Mp3)?);

    let piped = run(&["render", "dual-tunes.mtm", "--to", "ogg"])?;
    ok(&piped);
    assert!(piped.stdout == reference_export(&voiced, 0, ExportFormat::Ogg)?);
    for key in ["flac", "mp3"] {
        let refused = run(&["render", "dual-tunes.mtm", "--to", key])?;
        let words = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(refused.status.code(), Some(2), "{words}");
        assert!(
            words.contains("usage.inapplicable_option")
                && words.contains(&format!("--output out.{key}"))
        );
        assert!(refused.stdout.is_empty());
    }

    for (args, code, id, never) in [
        (
            &[
                "--to",
                "mp3",
                "--rate",
                "22050",
                "--output",
                "out/never.mp3",
            ][..],
            3,
            "target.unsupported_rate",
            "never.mp3",
        ),
        (
            &["--to", "ogg", "--seed", "7", "--output", "out/never.ogg"],
            2,
            "usage.inapplicable_option",
            "never.ogg",
        ),
        (
            &["--output", "out/never.aiff"],
            3,
            "target.unsupported_output_extension",
            "never.aiff",
        ),
    ] {
        let mut argv = vec!["render", "dual-tunes.mtm"];
        argv.extend_from_slice(args);
        let refused = run(&argv)?;
        assert_eq!(refused.status.code(), Some(code), "{argv:?}");
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains(id),
            "{argv:?}"
        );
        assert!(!dir.join("out").join(never).exists(), "{never} was written");
    }

    ok(&run(&[
        "render",
        "dual-tunes.mtm",
        "--seed",
        "7",
        "--output",
        "out/seeded.flac",
    ])?);
    assert!(out("seeded.flac")? != out("a.flac")?);
    ok(&run(&[
        "render",
        "dual-tunes.mtm",
        "--rate",
        "44100",
        "--output",
        "out/cd.mp3",
    ])?);

    let record = run(&[
        "render",
        "dual-tunes.mtm",
        "--output",
        "out/e.mp3",
        "--format",
        "json",
    ])?;
    ok(&record);
    let value: Value = serde_json::from_slice(&record.stdout)?;
    assert_eq!(value.get("export_format"), Some(&json!("mp3")));
    assert_eq!(value.get("seed"), Some(&Value::Null));
    assert_eq!(value.pointer("/descriptor/name"), Some(&json!("mp3")));
    assert_eq!(value.get("bytes"), Some(&json!(out("e.mp3")?.len())));

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[cfg(not(feature = "vorbis"))]
#[test]
fn a_build_without_ogg_vorbis_refuses_it_and_names_the_formats_it_writes() -> TestResult {
    let dir = make_temp_dir("without-vorbis")?;
    fs::write(dir.join("dual-tunes.mtm"), dual_tunes_mtm(None))?;
    let run = |args: &[&str]| {
        Command::new(bin_path())
            .args(args)
            .current_dir(&dir)
            .output()
    };
    let by_key = run(&[
        "render",
        "dual-tunes.mtm",
        "--to",
        "ogg",
        "--output",
        "a.ogg",
    ])?;
    assert_eq!(
        by_key.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&by_key.stderr)
    );
    let by_name = run(&["render", "dual-tunes.mtm", "--output", "b.ogg"])?;
    let words = String::from_utf8_lossy(&by_name.stderr);
    assert_eq!(by_name.status.code(), Some(3), "{words}");
    assert!(
        words.contains("target.unsupported_output_extension")
            && words.contains("(.wav, .flac, .mp3)"),
        "{words}"
    );
    assert!(!dir.join("a.ogg").exists() && !dir.join("b.ogg").exists());
    Ok(())
}
