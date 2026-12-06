use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{PoisonError, RwLock};

use lighttracker_engine::{
    EngineView, ExtraOrders, MissingPatternRule, ModuleError, PlayAs, PlaybackMode, Song,
    SubsongError, clamp_seek_target,
};

type TestResult = Result<(), Box<dyn Error>>;

const SAMPLE_RATE: f64 = 48_000.0;
const END: u8 = 0xff;
const MRK: u8 = 0xfe;
const STM_END: u8 = 99;
const EXPECTED_CORPUS_COUNT: usize = 196;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
static PASS_COUNT_LOCK: RwLock<()> = RwLock::new(());

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn write_temp_module(bytes: &[u8], tag: &str) -> Result<PathBuf, Box<dyn Error>> {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let path = std::env::temp_dir().join(format!("lt_subsong_{pid}_{seq}_{tag}.bin"));
    fs::write(&path, bytes)?;
    Ok(path)
}

#[derive(Debug, Clone, PartialEq)]
enum ProbeDuration {
    Seconds(f64),
    NotAvailable,
    Refused,
}

fn ffprobe_subsong_duration(path: &Path, subsong: usize) -> Result<ProbeDuration, Box<dyn Error>> {
    let sub = subsong.to_string();
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-subsong",
            &sub,
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()?;
    if !out.status.success() {
        return Ok(ProbeDuration::Refused);
    }
    let text = String::from_utf8(out.stdout)?.trim().to_owned();
    if text.is_empty() || text == "N/A" {
        return Ok(ProbeDuration::NotAvailable);
    }
    let secs: f64 = text.parse()?;
    Ok(ProbeDuration::Seconds(secs))
}

fn ffprobe_all_subsongs(bytes: &[u8], tag: &str) -> Result<Vec<ProbeDuration>, Box<dyn Error>> {
    let path = write_temp_module(bytes, tag)?;
    let mut results = Vec::new();
    for idx in 0..32_usize {
        match ffprobe_subsong_duration(&path, idx)? {
            ProbeDuration::Refused => break,
            dur @ (ProbeDuration::Seconds(_) | ProbeDuration::NotAvailable) => results.push(dur),
        }
    }
    let _ = fs::remove_file(&path);
    Ok(results)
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

fn pad16(buf: &mut Vec<u8>) {
    while !buf.len().is_multiple_of(16) {
        buf.push(0);
    }
}

#[derive(Clone, Copy)]
struct EffEdit {
    pat: usize,
    row: usize,
    ch: usize,
    eff: u8,
    param: u8,
}

const fn e(pat: usize, row: usize, ch: usize, eff: u8, param: u8) -> EffEdit {
    EffEdit {
        pat,
        row,
        ch,
        eff,
        param,
    }
}

fn square_u8_unsigned(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| if (i % 16) < 8 { 0xc0 } else { 0x40 })
        .collect()
}

fn square_i8_signed(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| if (i % 16) < 8 { 64_u8 } else { 192_u8 })
        .collect()
}

fn build_s3m(orders: &[u8], num_pats: usize, edits: &[EffEdit], with_tone: bool) -> Vec<u8> {
    let ord_num = orders.len();
    let ins_num = usize::from(with_tone);
    let mut out = vec![0_u8; 96 + ord_num + ins_num * 2 + num_pats * 2];
    put_bytes(&mut out, 0, b"subsong-s3m");
    put_u8(&mut out, 28, 0x1a);
    put_u8(&mut out, 29, 16);
    put_u16_le(&mut out, 32, u16::try_from(ord_num).unwrap_or(0));
    put_u16_le(&mut out, 34, u16::try_from(ins_num).unwrap_or(0));
    put_u16_le(&mut out, 36, u16::try_from(num_pats).unwrap_or(0));
    put_u16_le(&mut out, 40, 0x1320);
    put_u16_le(&mut out, 42, 2);
    put_bytes(&mut out, 44, b"SCRM");
    put_u8(&mut out, 48, 64);
    put_u8(&mut out, 49, 6);
    put_u8(&mut out, 50, 125);
    put_u8(&mut out, 51, 0xb0);
    for ch in 0..32_usize {
        let setting = if ch < 2 {
            u8::try_from(ch).unwrap_or(0)
        } else {
            255
        };
        put_u8(&mut out, 64 + ch, setting);
    }
    put_bytes(&mut out, 96, orders);

    let ins_ptr_off = 96 + ord_num;
    let pat_ptr_off = ins_ptr_off + ins_num * 2;
    pad16(&mut out);

    if with_tone {
        let hdr_off = out.len();
        put_u16_le(
            &mut out,
            ins_ptr_off,
            u16::try_from(hdr_off / 16).unwrap_or(0),
        );
        out.resize(hdr_off + 80, 0);
        pad16(&mut out);
        let data_off = out.len();
        let data_para = u32::try_from(data_off / 16).unwrap_or(0);
        put_u8(&mut out, hdr_off, 1);
        put_u8(
            &mut out,
            hdr_off + 13,
            u8::try_from((data_para >> 16) & 0xff).unwrap_or(0),
        );
        put_u16_le(
            &mut out,
            hdr_off + 14,
            u16::try_from(data_para & 0xffff).unwrap_or(0),
        );
        put_u32_le(&mut out, hdr_off + 16, 64);
        put_u32_le(&mut out, hdr_off + 20, 0);
        put_u32_le(&mut out, hdr_off + 24, 64);
        put_u8(&mut out, hdr_off + 28, 64);
        put_u8(&mut out, hdr_off + 31, 1);
        put_u32_le(&mut out, hdr_off + 32, 8363);
        put_bytes(&mut out, hdr_off + 76, b"SCRS");
        out.extend_from_slice(&square_u8_unsigned(64));
        pad16(&mut out);
    }

    for pat_idx in 0..num_pats {
        let pat_off = out.len();
        put_u16_le(
            &mut out,
            pat_ptr_off + pat_idx * 2,
            u16::try_from(pat_off / 16).unwrap_or(0),
        );
        let mut packed = Vec::new();
        for row in 0..64_usize {
            for ch in 0..2_usize {
                let note_here = with_tone && row == 0 && ch == 0;
                let edit = edits
                    .iter()
                    .find(|ed| ed.pat == pat_idx && ed.row == row && ed.ch == ch);
                if !note_here && edit.is_none() {
                    continue;
                }
                let mut flags = u8::try_from(ch).unwrap_or(0);
                if note_here {
                    flags |= 0x20;
                }
                if edit.is_some() {
                    flags |= 0x80;
                }
                packed.push(flags);
                if note_here {
                    packed.push(0x40); // C-4
                    packed.push(1);
                }
                if let Some(ed) = edit {
                    packed.push(ed.eff);
                    packed.push(ed.param);
                }
            }
            packed.push(0);
        }
        let total_len = u16::try_from(2 + packed.len()).unwrap_or(u16::MAX);
        out.extend_from_slice(&total_len.to_le_bytes());
        out.extend_from_slice(&packed);
        pad16(&mut out);
    }
    out
}

fn build_xm(
    song_len: usize,
    restart_order: u16,
    table_entries: &[u8],
    num_pats: usize,
    edits: &[EffEdit],
    with_tone: bool,
) -> Vec<u8> {
    let channels = 2_usize;
    let ins_num = usize::from(with_tone);
    let mut out = vec![0_u8; 336];
    put_bytes(&mut out, 0, b"Extended Module: ");
    put_bytes(&mut out, 17, b"subsong-xm");
    put_u8(&mut out, 37, 0x1a);
    put_u16_le(&mut out, 58, 0x0104);
    put_u32_le(&mut out, 60, 276);
    put_u16_le(&mut out, 64, u16::try_from(song_len).unwrap_or(1));
    put_u16_le(&mut out, 66, restart_order);
    put_u16_le(&mut out, 68, u16::try_from(channels).unwrap_or(2));
    put_u16_le(&mut out, 70, u16::try_from(num_pats).unwrap_or(1));
    put_u16_le(&mut out, 72, u16::try_from(ins_num).unwrap_or(0));
    put_u16_le(&mut out, 74, 1);
    put_u16_le(&mut out, 76, 6);
    put_u16_le(&mut out, 78, 125);
    put_bytes(&mut out, 80, table_entries);

    for pat_idx in 0..num_pats {
        let has_any_edit = edits.iter().any(|ed| ed.pat == pat_idx);
        let mut packed = Vec::new();
        if with_tone || has_any_edit {
            for row in 0..64_usize {
                for ch in 0..channels {
                    let (note, inst) = if with_tone && row == 0 && ch == 0 {
                        (49_u8, 1_u8)
                    } else {
                        (0_u8, 0_u8)
                    };
                    let (eff, param) = edits
                        .iter()
                        .find(|ed| ed.pat == pat_idx && ed.row == row && ed.ch == ch)
                        .map_or((0_u8, 0_u8), |ed| (ed.eff, ed.param));
                    let mut mask = 0x80_u8;
                    if note != 0 {
                        mask |= 0x01;
                    }
                    if inst != 0 {
                        mask |= 0x02;
                    }
                    if eff != 0 {
                        mask |= 0x08;
                    }
                    if param != 0 {
                        mask |= 0x10;
                    }
                    packed.push(mask);
                    if note != 0 {
                        packed.push(note);
                    }
                    if inst != 0 {
                        packed.push(inst);
                    }
                    if eff != 0 {
                        packed.push(eff);
                    }
                    if param != 0 {
                        packed.push(param);
                    }
                }
            }
        }
        let mut hdr = [0_u8; 9];
        put_u32_le(&mut hdr, 0, 9);
        put_u8(&mut hdr, 4, 0);
        put_u16_le(&mut hdr, 5, 64);
        put_u16_le(&mut hdr, 7, u16::try_from(packed.len()).unwrap_or(0));
        out.extend_from_slice(&hdr);
        out.extend_from_slice(&packed);
    }

    if with_tone {
        let mut ih = vec![0_u8; 263];
        put_u32_le(&mut ih, 0, 263);
        put_bytes(&mut ih, 4, b"tone");
        put_u16_le(&mut ih, 27, 1);
        put_u32_le(&mut ih, 29, 40);
        out.extend_from_slice(&ih);

        let mut sh = [0_u8; 40];
        put_u32_le(&mut sh, 0, 64);
        put_u32_le(&mut sh, 4, 0);
        put_u32_le(&mut sh, 8, 64);
        put_u8(&mut sh, 12, 64);
        put_u8(&mut sh, 14, 1);
        put_u8(&mut sh, 15, 128);
        out.extend_from_slice(&sh);

        let waveform = square_i8_signed(64);
        let mut prev = 0_u8;
        for b in waveform {
            out.push(b.wrapping_sub(prev));
            prev = b;
        }
    }
    out
}

fn build_mod(
    song_len: u8,
    restart: u8,
    table_entries: &[u8],
    num_pats: usize,
    edits: &[EffEdit],
) -> Vec<u8> {
    let mut out = vec![0_u8; 1084 + num_pats * 1024 + 64];
    put_bytes(&mut out, 0, b"subsong-mod");
    // Sample 1: len=32 words, vol=64, loop=0..32 words.
    put_u8(&mut out, 20 + 23, 32);
    put_u8(&mut out, 20 + 25, 64);
    put_u8(&mut out, 20 + 29, 32);
    put_u8(&mut out, 950, song_len);
    put_u8(&mut out, 951, restart);
    put_bytes(&mut out, 952, table_entries);
    put_bytes(&mut out, 1080, b"M.K.");

    for pat_idx in 0..num_pats {
        let p_off = 1084 + pat_idx * 1024;
        // Row 0 ch 0: C-2 (428), inst 1.
        put_bytes(&mut out, p_off, &[0x01, 0xac, 0x10, 0x00]);
        for ed in edits.iter().filter(|ed| ed.pat == pat_idx) {
            let c_off = p_off + (ed.row * 4 + ed.ch) * 4;
            let b2 = out.get(c_off + 2).copied().unwrap_or(0);
            put_u8(&mut out, c_off + 2, (b2 & 0xf0) | (ed.eff & 0x0f));
            put_u8(&mut out, c_off + 3, ed.param);
        }
    }
    let pcm_off = 1084 + num_pats * 1024;
    put_bytes(&mut out, pcm_off, &square_i8_signed(64));
    out
}

fn build_mtm(last_order: u8, table_entries: &[u8], num_pats: usize, edits: &[EffEdit]) -> Vec<u8> {
    // Track 1: C-4 on row 0; extra track per pattern with ch 1 edit.
    let mut tracks: Vec<[u8; 64 * 3]> = Vec::new();
    let mut note_track = [0_u8; 64 * 3];
    put_u8(&mut note_track, 0, 24 << 2);
    put_u8(&mut note_track, 1, 1 << 4);
    tracks.push(note_track);

    let mut pat_seq = vec![0_u16; num_pats * 32];
    for pat_idx in 0..num_pats {
        if let Some(slot) = pat_seq.get_mut(pat_idx * 32) {
            *slot = 1;
        }
        let pat_edits: Vec<&EffEdit> = edits.iter().filter(|ed| ed.pat == pat_idx).collect();
        if !pat_edits.is_empty() {
            let mut trk = [0_u8; 64 * 3];
            for ed in pat_edits {
                let off = ed.row * 3;
                put_u8(&mut trk, off + 1, ed.eff & 0x0f);
                put_u8(&mut trk, off + 2, ed.param);
            }
            tracks.push(trk);
            let trk_num = u16::try_from(tracks.len()).unwrap_or(1);
            if let Some(slot) = pat_seq.get_mut(pat_idx * 32 + 1) {
                *slot = trk_num;
            }
        }
    }

    let mut out = vec![0_u8; 66];
    put_bytes(&mut out, 0, b"MTM");
    put_u8(&mut out, 3, 0x10);
    put_bytes(&mut out, 4, b"subsong-mtm");
    put_u16_le(&mut out, 24, u16::try_from(tracks.len()).unwrap_or(1));
    put_u8(
        &mut out,
        26,
        u8::try_from(num_pats.saturating_sub(1)).unwrap_or(0),
    );
    put_u8(&mut out, 27, last_order);
    put_u16_le(&mut out, 28, 0);
    put_u8(&mut out, 30, 1);
    put_u8(&mut out, 32, 64);
    put_u8(&mut out, 33, 2);
    put_u8(&mut out, 34, 3);
    put_u8(&mut out, 35, 12);

    let mut sh = [0_u8; 37];
    put_bytes(&mut sh, 0, b"tone");
    put_u32_le(&mut sh, 22, 64);
    put_u32_le(&mut sh, 26, 0);
    put_u32_le(&mut sh, 30, 64);
    put_u8(&mut sh, 35, 64);
    out.extend_from_slice(&sh);

    let mut ord = [END; 128];
    put_bytes(&mut ord, 0, table_entries);
    out.extend_from_slice(&ord);

    for trk in &tracks {
        out.extend_from_slice(trk);
    }
    for t in pat_seq {
        out.extend_from_slice(&t.to_le_bytes());
    }
    out.extend_from_slice(&square_u8_unsigned(64));
    out
}

fn build_stm(orders: &[u8], num_pats: usize, edits: &[EffEdit]) -> Vec<u8> {
    let mut out = vec![0_u8; 48 + 31 * 32 + 128];
    put_bytes(&mut out, 0, b"subsong-stm");
    put_bytes(&mut out, 20, b"!Scream!");
    put_u8(&mut out, 28, 0x1a);
    put_u8(&mut out, 29, 2);
    put_u8(&mut out, 30, 2);
    put_u8(&mut out, 31, 21);
    put_u8(&mut out, 32, 0x60);
    put_u8(&mut out, 33, u8::try_from(num_pats).unwrap_or(1));
    put_u8(&mut out, 34, 64);

    // Sample 1: len=64, loop=0..64, vol=64, c2spd=8363.
    put_bytes(&mut out, 48, b"tone");
    put_u16_le(&mut out, 48 + 16, 64);
    put_u16_le(&mut out, 48 + 18, 0);
    put_u16_le(&mut out, 48 + 20, 64);
    put_u8(&mut out, 48 + 22, 64);
    put_u16_le(&mut out, 48 + 24, 8363);

    let ord_off = 48 + 31 * 32;
    for slot in out.get_mut(ord_off..ord_off + 128).into_iter().flatten() {
        *slot = STM_END;
    }
    put_bytes(&mut out, ord_off, orders);

    for pat_idx in 0..num_pats {
        let mut pat = vec![0_u8; 64 * 4 * 4];
        for cell in pat.chunks_exact_mut(4) {
            cell.copy_from_slice(&[0xff, 0x01, 0x80, 0x00]);
        }
        // Row 0 ch 0: C-2 (0x20), inst 1, vol 64
        put_bytes(&mut pat, 0, &[0x20, 0x08, 0x80, 0x00]);
        for ed in edits.iter().filter(|ed| ed.pat == pat_idx) {
            let base = (ed.row * 4 + ed.ch) * 4;
            let b2 = pat.get(base + 2).copied().unwrap_or(0x80);
            put_u8(&mut pat, base + 2, (b2 & 0xf0) | (ed.eff & 0x0f));
            put_u8(&mut pat, base + 3, ed.param);
        }
        out.extend_from_slice(&pat);
    }
    pad16(&mut out);
    let smp_para = u16::try_from(out.len() / 16).unwrap_or(0);
    put_u16_le(&mut out, 48 + 14, smp_para);
    out.extend_from_slice(&square_i8_signed(64));
    out
}

fn build_ult(orders: &[u8], num_pats: usize) -> Vec<u8> {
    let mut out = vec![0_u8; 48];
    put_bytes(&mut out, 0, b"MAS_UTrack_V004");
    put_bytes(&mut out, 15, b"subsong-ult");
    put_u8(&mut out, 47, 0); // 0 message lines

    out.push(1); // 1 sample
    let mut sh = [0_u8; 66];
    put_bytes(&mut sh, 0, b"tone");
    put_u32_le(&mut sh, 44, 0); // loop_start
    put_u32_le(&mut sh, 48, 64); // loop_end
    put_u32_le(&mut sh, 52, 0); // size_start
    put_u32_le(&mut sh, 56, 64); // size_end
    put_u8(&mut sh, 60, 255); // vol
    put_u8(&mut sh, 61, 8); // loop flag
    put_u16_le(&mut sh, 62, 8363); // c2spd
    out.extend_from_slice(&sh);

    let mut ord = [END; 256];
    put_bytes(&mut ord, 0, orders);
    out.extend_from_slice(&ord);

    out.push(1); // channels - 1 => 2 channels
    out.push(u8::try_from(num_pats.saturating_sub(1)).unwrap_or(0));
    out.extend_from_slice(&[3, 12]); // pans

    // Channel-major 64-row patterns; RLE is 0xFC, count, 5-byte cell.
    for ch in 0..2_usize {
        for _ in 0..num_pats {
            if ch == 0 {
                out.extend_from_slice(&[25, 1, 0, 0, 0]);
                out.extend_from_slice(&[0xfc, 63, 0, 0, 0, 0, 0]);
            } else {
                out.extend_from_slice(&[0xfc, 64, 0, 0, 0, 0, 0]);
            }
        }
    }
    out.extend_from_slice(&square_i8_signed(64));
    out
}

fn build_far(order_count: u8, restart_order: u8, table_entries: &[u8], num_pats: usize) -> Vec<u8> {
    let header_len: u16 = 98 + 771;
    let mut out = vec![0_u8; usize::from(header_len)];
    put_bytes(&mut out, 0, b"FAR\xfe");
    put_bytes(&mut out, 4, b"subsong-far");
    put_bytes(&mut out, 44, b"\r\n\x1a");
    put_u16_le(&mut out, 47, header_len);
    put_u8(&mut out, 49, 0x10);
    put_u8(&mut out, 50, 1); // channel 0 on
    put_u8(&mut out, 75, 4); // default tempo 4 (8.00 s / 64 rows)
    put_u8(&mut out, 76, 8);
    put_u16_le(&mut out, 96, 0); // message_length = 0

    let ot = 98_usize;
    for slot in out.get_mut(ot..ot + 256).into_iter().flatten() {
        *slot = END;
    }
    put_bytes(&mut out, ot, table_entries);
    put_u8(&mut out, ot + 256, u8::try_from(num_pats).unwrap_or(1));
    put_u8(&mut out, ot + 257, order_count);
    put_u8(&mut out, ot + 258, restart_order);

    let pat_size: u16 = 2 + 64 * 16 * 4;
    for p in 0..num_pats {
        put_u16_le(&mut out, ot + 259 + p * 2, pat_size);
    }
    for _ in 0..num_pats {
        out.push(62); // break_row = 62 -> 64 rows
        out.push(0);
        let mut cells = vec![0_u8; 64 * 16 * 4];
        // Row 0 ch 0: note 25 (C-4), inst 0, vol 16 (full)
        put_bytes(&mut cells, 0, &[25, 0, 16, 0]);
        out.extend_from_slice(&cells);
    }

    // Sample map: bit 0 -> 1 sample.
    out.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
    let mut sh = [0_u8; 48];
    put_bytes(&mut sh, 0, b"tone");
    put_u32_le(&mut sh, 32, 64);
    put_u8(&mut sh, 37, 15);
    put_u32_le(&mut sh, 38, 0);
    put_u32_le(&mut sh, 42, 64);
    put_u8(&mut sh, 47, 0x08); // loop
    out.extend_from_slice(&sh);
    out.extend_from_slice(&square_i8_signed(64));
    out
}

fn build_six69(restart_order: u8, table_entries: &[u8], num_pats: usize) -> Vec<u8> {
    let mut out = vec![0_u8; 497];
    put_bytes(&mut out, 0, b"if");
    put_bytes(&mut out, 2, b"subsong-669");
    put_u8(&mut out, 110, 1); // 1 sample
    put_u8(&mut out, 111, u8::try_from(num_pats).unwrap_or(1));
    put_u8(&mut out, 112, restart_order);

    for i in 0..128_usize {
        put_u8(&mut out, 113 + i, END);
        put_u8(&mut out, 241 + i, 4); // tempo 4 => 8.202667 s / 64 rows
        put_u8(&mut out, 369 + i, 63); // no break
    }
    put_bytes(&mut out, 113, table_entries);

    let mut sh = [0_u8; 25];
    put_bytes(&mut sh, 0, b"tone");
    put_u32_le(&mut sh, 13, 64);
    put_u32_le(&mut sh, 17, 0);
    put_u32_le(&mut sh, 21, 64);
    out.extend_from_slice(&sh);

    for _ in 0..num_pats {
        let mut pat = vec![0xff_u8; 64 * 8 * 3];
        // Row 0 ch 0: note 24 (C-4), inst 0, vol 15, no cmd
        put_bytes(&mut pat, 0, &[24 << 2, 0x0f, 0xff]);
        out.extend_from_slice(&pat);
    }
    out.extend_from_slice(&square_u8_unsigned(64));
    out
}

enum Expectation {
    Agrees {
        starts: &'static [usize],
        secs: &'static [f64],
    },
    Parts {
        reason: &'static str,
        starts: &'static [usize],
        secs: &'static [f64],
        max_render_check: bool,
    },
    RefusedByEngine {
        reason: &'static str,
        expected_ffprobe_secs: f64,
    },
}

struct CraftedCase {
    name: &'static str,
    bytes: Vec<u8>,
    expect: Expectation,
}

fn s3m_long_over_hour_bytes() -> Vec<u8> {
    let mut orders = vec![0_u8, END];
    orders.extend(std::iter::repeat_n(1_u8, 25));
    // Pat 1 row 0: A1F (speed 31) + T20 (32 BPM) = 155 s / 64 rows.
    let edits = [e(1, 0, 0, 1, 0x1f), e(1, 0, 1, 20, 0x20)];
    build_s3m(&orders, 2, &edits, true)
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive 68-case table covering every multi-song family across all eight formats"
)]
fn all_crafted_cases() -> Vec<CraftedCase> {
    vec![
        CraftedCase {
            name: "xm_loop_then_second_song",
            bytes: build_xm(3, 0, &[0, 1, 2], 3, &[e(0, 63, 0, 0x0b, 0)], true),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "s3m_end_code_with_jump_back",
            bytes: build_s3m(&[0, END, 1, 2], 3, &[e(0, 63, 0, 2, 0)], true),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "s3m_end_code_no_jump",
            bytes: build_s3m(&[0, END, 1, 2], 3, &[], true),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "s3m_marker_with_jump_back",
            bytes: build_s3m(&[0, MRK, 1, 2], 3, &[e(0, 63, 0, 2, 0)], true),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "s3m_marker_no_jump",
            bytes: build_s3m(&[0, MRK, 1, 2], 3, &[], true),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[23.04],
            },
        },
        CraftedCase {
            name: "s3m_unheld_pattern_skipped_as_start",
            bytes: build_s3m(&[0, 9, 1, 2], 3, &[e(0, 63, 0, 2, 0)], true),
            expect: Expectation::Agrees {
                starts: &[0, 2],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "s3m_unheld_pattern_played_into_no_jump",
            bytes: build_s3m(&[0, 9, 1, 2], 3, &[], true),
            expect: Expectation::Parts {
                reason: "unwritten pattern plays 64 blank rows",
                starts: &[0],
                secs: &[30.72],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "s3m_unheld_before_single_trailing_song",
            bytes: build_s3m(&[0, 9, 2, END], 3, &[e(0, 63, 0, 2, 0)], true),
            expect: Expectation::Agrees {
                starts: &[0, 2],
                secs: &[7.68, 7.68],
            },
        },
        CraftedCase {
            name: "s3m_unheld_played_into_before_end",
            bytes: build_s3m(&[0, 9, 2, END], 3, &[], true),
            expect: Expectation::Parts {
                reason: "unwritten pattern plays 64 blank rows",
                starts: &[0],
                secs: &[23.04],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "s3m_three_songs_by_jumps",
            bytes: build_s3m(
                &[0, 1, 2, END],
                3,
                &[e(0, 63, 0, 2, 0), e(1, 63, 0, 2, 0)],
                true,
            ),
            expect: Expectation::Agrees {
                starts: &[0, 1, 2],
                secs: &[7.68, 7.68, 7.68],
            },
        },
        CraftedCase {
            name: "s3m_partial_order_played_by_song0_does_not_start_song1",
            bytes: build_s3m(
                &[0, 1, 2, END],
                3,
                &[e(0, 63, 0, 2, 1), e(0, 63, 1, 3, 0x20), e(2, 63, 0, 2, 0)],
                true,
            ),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[20.64],
            },
        },
        CraftedCase {
            name: "s3m_song1_jumps_into_unplayed_prefix_of_song0_order",
            bytes: build_s3m(
                &[0, 1, 2, 3],
                4,
                &[e(0, 63, 0, 3, 0x32), e(2, 63, 0, 2, 0), e(3, 63, 0, 2, 1)],
                true,
            ),
            expect: Expectation::Agrees {
                starts: &[0, 3],
                secs: &[19.20, 11.52],
            },
        },
        CraftedCase {
            name: "s3m_song1_after_partial_song0_without_jump",
            bytes: build_s3m(
                &[0, 1, 2, 3],
                4,
                &[e(0, 63, 0, 3, 0x32), e(2, 63, 0, 2, 0)],
                true,
            ),
            expect: Expectation::Agrees {
                starts: &[0, 3],
                secs: &[19.20, 7.68],
            },
        },
        CraftedCase {
            name: "s3m_consecutive_end_codes",
            bytes: build_s3m(&[0, END, END, 1], 2, &[], true),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 7.68],
            },
        },
        CraftedCase {
            name: "s3m_unheld_inside_later_song_after_end",
            bytes: build_s3m(&[0, END, 1, 9, 2], 3, &[], true),
            expect: Expectation::Parts {
                reason: "unwritten pattern inside later song plays 64 blank rows",
                starts: &[0, 1],
                secs: &[7.68, 23.04],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "s3m_pattern_loop_in_later_song",
            bytes: build_s3m(
                &[0, 1, 2, END],
                3,
                &[
                    e(0, 63, 0, 2, 0),
                    e(1, 32, 0, 19, 0xb0),
                    e(1, 40, 0, 19, 0xb1),
                ],
                true,
            ),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 16.44],
            },
        },
        CraftedCase {
            name: "s3m_pattern_loop_reentering_earlier_song_rows",
            bytes: build_s3m(
                &[0, 1, 2, END],
                3,
                &[
                    e(1, 0, 0, 19, 0xb0),
                    e(1, 31, 0, 2, 0),
                    e(1, 40, 0, 19, 0xb1),
                    e(2, 63, 0, 2, 1),
                    e(2, 63, 1, 3, 0x32),
                ],
                true,
            ),
            expect: Expectation::Agrees {
                starts: &[0, 2],
                secs: &[11.52, 12.60],
            },
        },
        CraftedCase {
            name: "s3m_repeated_pattern_number_in_later_song",
            bytes: build_s3m(&[0, 1, 1, END], 2, &[e(0, 63, 0, 2, 0)], true),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "s3m_repeated_pattern_number_across_orders_in_later_song",
            bytes: build_s3m(&[0, 1, 2, 1], 3, &[e(0, 63, 0, 2, 0)], true),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 23.04],
            },
        },
        CraftedCase {
            name: "xm_unheld_skipped_as_later_start",
            bytes: build_xm(4, 0, &[0, 9, 1, 2], 3, &[e(0, 63, 0, 0x0b, 0)], true),
            expect: Expectation::Agrees {
                starts: &[0, 2],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "xm_unheld_played_into_no_jump",
            bytes: build_xm(4, 0, &[0, 9, 1, 2], 3, &[], true),
            expect: Expectation::Parts {
                reason: "unwritten XM pattern plays 64 blank rows",
                starts: &[0],
                secs: &[30.72],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "s3m_jump_across_end_code_entry2",
            bytes: build_s3m(&[0, END, 1, 2], 3, &[e(0, 63, 0, 2, 2)], true),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[23.04],
            },
        },
        CraftedCase {
            name: "s3m_jump_across_end_code_entry3_leaves_entry2",
            bytes: build_s3m(&[0, END, 1, 2], 3, &[e(0, 63, 0, 2, 3)], true),
            expect: Expectation::Agrees {
                starts: &[0, 2],
                secs: &[15.36, 7.68],
            },
        },
        CraftedCase {
            name: "s3m_jump_across_end_code_with_break_flows_into_prefix",
            bytes: build_s3m(
                &[0, END, 1, 2],
                3,
                &[e(0, 63, 0, 2, 3), e(0, 63, 1, 3, 0x32)],
                true,
            ),
            expect: Expectation::Agrees {
                starts: &[0, 2],
                secs: &[11.52, 11.52],
            },
        },
        CraftedCase {
            name: "s3m_leading_end_code",
            bytes: build_s3m(&[END, 0, 1, 2], 3, &[], true),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[23.04],
            },
        },
        CraftedCase {
            name: "s3m_leading_marker",
            bytes: build_s3m(&[MRK, 0, 1, 2], 3, &[], true),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[23.04],
            },
        },
        CraftedCase {
            name: "s3m_all_missing_patterns",
            bytes: build_s3m(&[9, 9], 1, &[], false),
            expect: Expectation::Parts {
                reason: "all-missing order list plays blank rows in engine while ffprobe reports N/A",
                starts: &[0],
                secs: &[15.36],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "xm_restart_order_1_reached_after_jump_to_2",
            bytes: build_xm(3, 1, &[0, 1, 2], 3, &[e(0, 63, 0, 0x0b, 2)], true),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[23.04],
            },
        },
        CraftedCase {
            name: "xm_jump_past_end_lands_at_restart_1",
            bytes: build_xm(3, 1, &[0, 1, 2], 3, &[e(0, 63, 0, 0x0b, 5)], true),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[23.04],
            },
        },
        CraftedCase {
            name: "xm_jump_to_2_leaves_order_1_as_song1",
            bytes: build_xm(3, 0, &[0, 1, 2], 3, &[e(0, 63, 0, 0x0b, 2)], true),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[15.36, 7.68],
            },
        },
        CraftedCase {
            name: "xm_single_order_pattern_break_wraps_to_row",
            bytes: build_xm(1, 0, &[0], 1, &[e(0, 10, 0, 0x0d, 0x32)], true),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[5.16],
            },
        },
        CraftedCase {
            name: "xm_unheld_with_restart_3_and_jump_past_end",
            bytes: build_xm(4, 3, &[0, 9, 1, 2], 3, &[e(1, 63, 0, 0x0b, 5)], true),
            expect: Expectation::Parts {
                reason: "unwritten XM pattern plays 64 blank rows",
                starts: &[0],
                secs: &[30.72],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "s3m_shared_pattern_across_songs",
            bytes: build_s3m(&[0, END, 1, 0], 2, &[], true),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "xm_shared_pattern_across_songs",
            bytes: build_xm(3, 0, &[0, 1, 0], 2, &[e(0, 63, 0, 0x0b, 0)], true),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "mod_shared_pattern_across_songs",
            bytes: build_mod(3, 0x7f, &[0, 1, 0], 2, &[e(0, 63, 0, 0x0b, 0)]),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "xm_past_end_jump_in_song1_to_unplayed_restart",
            bytes: build_xm(
                3,
                2,
                &[0, 1, 2],
                3,
                &[e(0, 63, 0, 0x0b, 0), e(1, 63, 0, 0x0b, 5)],
                true,
            ),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "xm_past_end_jump_in_song1_to_played_restart",
            bytes: build_xm(
                3,
                0,
                &[0, 1, 2],
                3,
                &[e(0, 63, 0, 0x0b, 0), e(1, 63, 0, 0x0b, 5)],
                true,
            ),
            expect: Expectation::Agrees {
                starts: &[0, 1, 2],
                secs: &[7.68, 7.68, 7.68],
            },
        },
        CraftedCase {
            name: "s3m_past_end_jump_in_song1",
            bytes: build_s3m(&[0, END, 1, 2], 3, &[e(1, 63, 0, 2, 9)], true),
            expect: Expectation::Agrees {
                starts: &[0, 1, 2],
                secs: &[7.68, 7.68, 7.68],
            },
        },
        CraftedCase {
            name: "xm_later_song_wraps_through_unplayed_restart",
            bytes: build_xm(
                4,
                2,
                &[0, 1, 2, 3],
                4,
                &[e(0, 63, 0, 0x0b, 0), e(1, 63, 0, 0x0b, 3)],
                true,
            ),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 23.04],
            },
        },
        CraftedCase {
            name: "xm_later_song_wraps_to_restart_played_by_itself",
            bytes: build_xm(3, 1, &[0, 1, 2], 3, &[e(0, 63, 0, 0x0b, 0)], true),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "mod_restart_order_1_played_after_jump",
            bytes: build_mod(3, 1, &[0, 1, 2], 3, &[e(0, 63, 0, 0x0b, 2)]),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[23.04],
            },
        },
        CraftedCase {
            name: "s3m_missing_before_and_inside_later_song",
            bytes: build_s3m(&[0, END, 9, 1, 9, 2], 3, &[], true),
            expect: Expectation::Parts {
                reason: "leading unwritten skipped as start while interior unwritten plays 64 blank rows",
                starts: &[0, 2],
                secs: &[7.68, 23.04],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "s3m_only_unheld_after_end_gives_single_song",
            bytes: build_s3m(&[0, END, 9, 9], 1, &[], true),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[7.68],
            },
        },
        CraftedCase {
            name: "s3m_missing_tail_in_later_song",
            bytes: build_s3m(&[0, 9, 1, 9], 2, &[e(0, 63, 0, 2, 0)], true),
            expect: Expectation::Parts {
                reason: "trailing unwritten pattern in later S3M song plays 64 blank rows",
                starts: &[0, 2],
                secs: &[7.68, 15.36],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "xm_missing_tail_in_later_song",
            bytes: build_xm(4, 0, &[0, 9, 1, 9], 2, &[e(0, 63, 0, 0x0b, 0)], true),
            expect: Expectation::Parts {
                reason: "trailing unwritten pattern in later XM song plays 64 blank rows",
                starts: &[0, 2],
                secs: &[7.68, 15.36],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "mtm_end_code_starts_later_song",
            bytes: build_mtm(3, &[0, END, 1, 2], 3, &[]),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 15.36],
            },
        },
        CraftedCase {
            name: "mtm_missing_tail_in_later_song",
            bytes: build_mtm(3, &[0, 9, 1, 9], 2, &[e(0, 63, 1, 0x0b, 0)]),
            expect: Expectation::Parts {
                reason: "trailing unwritten pattern in later MTM song plays 64 blank rows",
                starts: &[0, 2],
                secs: &[7.68, 15.36],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "stm_missing_tail_in_later_song",
            bytes: build_stm(&[0, STM_END, 9, 1, 9], 2, &[]),
            expect: Expectation::Parts {
                reason: "trailing unwritten pattern in later STM song plays 64 blank rows",
                starts: &[0, 2],
                secs: &[7.672, 15.344],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "ult_missing_tail_in_later_song",
            bytes: build_ult(&[0, END, 9, 1, 9], 2),
            expect: Expectation::Parts {
                reason: "trailing unwritten pattern in later ULT song plays 64 blank rows",
                starts: &[0, 2],
                secs: &[7.68, 15.36],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "mod_padding_beyond_song_length_ignored",
            bytes: build_mod(1, 0x7f, &[0, 1, 2], 3, &[]),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[7.68],
            },
        },
        CraftedCase {
            name: "mtm_padding_beyond_last_order_ignored",
            bytes: build_mtm(0, &[0, 1, 2], 3, &[]),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[7.68],
            },
        },
        CraftedCase {
            name: "xm_padding_beyond_song_length_ignored",
            bytes: build_xm(1, 0, &[0, 1, 2], 3, &[], true),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[7.68],
            },
        },
        CraftedCase {
            name: "far_padding_beyond_order_count_ignored",
            bytes: build_far(1, 0, &[0, 1, 2], 3),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[8.0],
            },
        },
        CraftedCase {
            name: "s3m_over_one_hour_later_song_capped_at_3600s",
            bytes: s3m_long_over_hour_bytes(),
            expect: Expectation::Parts {
                reason: "later song pass capped at first row boundary >= 3600 s",
                starts: &[0, 1],
                secs: &[7.68, 3_601.328_125],
                max_render_check: false,
            },
        },
        CraftedCase {
            name: "far_leading_end_code_refused",
            bytes: build_far(3, 0, &[END, 0, 1], 2),
            expect: Expectation::RefusedByEngine {
                reason: "FAR leading end code stays refused by first-song parser contract",
                expected_ffprobe_secs: 16.0,
            },
        },
        CraftedCase {
            name: "far_multi_song_restart_0",
            bytes: build_far(4, 0, &[0, END, 1, 2], 3),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[8.0, 16.0],
            },
        },
        CraftedCase {
            name: "far_restart_past_end_plays_on_from_it",
            bytes: build_far(4, 2, &[0, END, 1, 2], 3),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[24.0],
            },
        },
        CraftedCase {
            name: "far_restart_past_end_leaves_the_tune_it_skips_to_a_later_song",
            bytes: build_far(6, 5, &[0, END, 1, 2, END, 3], 4),
            expect: Expectation::Agrees {
                starts: &[0, 2],
                secs: &[16.0, 16.0],
            },
        },
        CraftedCase {
            name: "far_missing_tail_in_later_song",
            bytes: build_far(5, 0, &[0, END, 9, 1, 9], 2),
            expect: Expectation::Parts {
                reason: "trailing unwritten pattern in later FAR song plays 64 blank rows",
                starts: &[0, 2],
                secs: &[8.0, 16.0],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "six69_leading_end_code_refused",
            bytes: build_six69(0, &[END, 0, 1], 2),
            expect: Expectation::RefusedByEngine {
                reason: "669 leading end code stays refused by first-song parser contract",
                expected_ffprobe_secs: 16.405_333,
            },
        },
        CraftedCase {
            name: "six69_multi_song_restart_0",
            bytes: build_six69(0, &[0, END, 1, 2], 3),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[8.202_666_666_666_667, 16.405_333_333_333_335],
            },
        },
        CraftedCase {
            name: "six69_restart_past_end_plays_on_from_it",
            bytes: build_six69(2, &[0, END, 1, 2], 3),
            expect: Expectation::Agrees {
                starts: &[0],
                secs: &[24.608],
            },
        },
        CraftedCase {
            name: "six69_restart_on_marker_repaired_and_agrees",
            bytes: build_six69(1, &[0, MRK, 1, END, 2], 3),
            expect: Expectation::Agrees {
                starts: &[0, 2],
                secs: &[16.405_333_333_333_335, 8.202_666_666_666_667],
            },
        },
        CraftedCase {
            name: "six69_missing_tail_in_later_song",
            bytes: build_six69(0, &[0, END, 9, 1, 9], 2),
            expect: Expectation::Parts {
                reason: "trailing unwritten pattern in later 669 song plays 64 blank rows",
                starts: &[0, 2],
                secs: &[8.202_666_666_666_667, 16.405_333_333_333_335],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "stm_decimal_pattern_break_in_later_song",
            bytes: build_stm(&[0, 1, 2], 3, &[e(0, 63, 0, 2, 0), e(1, 0, 0, 3, 0x12)]),
            expect: Expectation::Parts {
                reason: "STM C12 breaks to decimal row 12 in later song where libopenmpt breaks to 0",
                starts: &[0, 1],
                secs: &[7.672, 6.353_375],
                max_render_check: true,
            },
        },
        CraftedCase {
            name: "stm_end_code_255_starts_later_song",
            bytes: build_stm(&[0, END, 1, 2], 3, &[]),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.672, 15.344],
            },
        },
        CraftedCase {
            name: "ult_marker_and_end_code_multi_song",
            bytes: build_ult(&[0, MRK, 1, END, 2], 3),
            expect: Expectation::Agrees {
                starts: &[0, 2],
                secs: &[15.36, 7.68],
            },
        },
        CraftedCase {
            name: "xm_ft2_pattern_loop_row_carry_in_later_song",
            bytes: build_xm(
                3,
                0,
                &[0, 1, 2],
                3,
                &[
                    e(0, 63, 0, 0x0b, 0),
                    e(1, 20, 0, 0x0e, 0x60),
                    e(1, 30, 0, 0x0e, 0x61),
                ],
                false,
            ),
            expect: Expectation::Agrees {
                starts: &[0, 1],
                secs: &[7.68, 14.28],
            },
        },
    ]
}

fn verify_render_bounds(
    song: &Song,
    subsong: usize,
    pass_frames: u64,
    full_render: bool,
) -> TestResult {
    let pass = song.measure_subsong_pass(subsong, SAMPLE_RATE)?;
    assert_eq!(pass.frames(), pass_frames);
    let mut engine =
        song.engine_for_subsong(subsong, SAMPLE_RATE, PlaybackMode::Pass, Some(&pass))?;
    let mut left = vec![0.0_f32; 4_096];
    let mut right = vec![0.0_f32; 4_096];
    if !full_render {
        engine.render(&mut left, &mut right, 4_096, 0)?;
        assert_eq!(engine.song_frame(), 4_096);
        assert!(!engine.ended());
        return Ok(());
    }
    let mut rendered = 0_u64;
    let max_frames = pass_frames.saturating_add(8_192);
    while !engine.ended() && rendered < max_frames {
        engine.render(&mut left, &mut right, 4_096, 0)?;
        rendered = rendered.saturating_add(4_096);
    }
    assert!(engine.ended(), "subsong {subsong} did not end within pass");
    assert_eq!(
        engine.song_frame(),
        pass_frames,
        "subsong {subsong} ended at frame {} != pass.frames() {pass_frames}",
        engine.song_frame()
    );
    Ok(())
}

#[test]
fn all_crafted_subsong_cases_match_rule_and_ffprobe() -> TestResult {
    let _shared = PASS_COUNT_LOCK
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    let cases = all_crafted_cases();
    assert!(!cases.is_empty());

    for case in &cases {
        let probe = ffprobe_all_subsongs(&case.bytes, case.name)?;
        match &case.expect {
            Expectation::RefusedByEngine {
                reason,
                expected_ffprobe_secs,
            } => {
                let opened = Song::open(&case.bytes);
                assert!(
                    matches!(opened, Err(ModuleError::Refused(_))),
                    "{} ({reason}): expected engine refusal, got {opened:?}",
                    case.name
                );
                assert_eq!(
                    probe.len(),
                    1,
                    "{} ({reason}): expected ffprobe to open 1 song, got {probe:?}",
                    case.name
                );
                let Some(&ProbeDuration::Seconds(p_secs)) = probe.first() else {
                    return Err(format!("{}: expected ffprobe numeric duration", case.name).into());
                };
                assert!(
                    (p_secs - expected_ffprobe_secs).abs() < 0.002,
                    "{} ({reason}): ffprobe duration {p_secs} != {expected_ffprobe_secs}",
                    case.name
                );
            }
            Expectation::Agrees { starts, secs } => {
                let song = Song::open(&case.bytes)
                    .map_err(|e| format!("{}: Song::open failed: {e}", case.name))?;
                let count = song.song_count();
                assert_eq!(
                    count,
                    starts.len(),
                    "{}: song_count {count} != {}",
                    case.name,
                    starts.len()
                );
                assert_eq!(
                    probe.len(),
                    count,
                    "{}: ffprobe count {} != engine count {count} (probe={probe:?})",
                    case.name,
                    probe.len()
                );
                for (idx, (&exp_start, &exp_secs)) in starts.iter().zip(secs.iter()).enumerate() {
                    assert_eq!(
                        song.subsong_start_order(idx)?,
                        exp_start,
                        "{} song {idx}: start order mismatch",
                        case.name
                    );
                    let pass = song.measure_subsong_pass(idx, SAMPLE_RATE)?;
                    assert!(
                        (pass.seconds() - exp_secs).abs() < 0.001,
                        "{} song {idx}: pass.seconds()={} != expected {exp_secs}",
                        case.name,
                        pass.seconds()
                    );
                    let Some(&ProbeDuration::Seconds(p_secs)) = probe.get(idx) else {
                        return Err(format!(
                            "{} song {idx}: ffprobe returned {:?}",
                            case.name,
                            probe.get(idx)
                        )
                        .into());
                    };
                    let diff_ms = (pass.seconds() - p_secs).abs() * 1_000.0;
                    assert!(
                        diff_ms <= 1.0,
                        "{} song {idx}: engine {:.6}s vs ffprobe {:.6}s ({diff_ms:.3} ms > 1 ms)",
                        case.name,
                        pass.seconds(),
                        p_secs
                    );
                    verify_render_bounds(&song, idx, pass.frames(), true)?;
                }
                assert_eq!(
                    song.subsong_start_order(count),
                    Err(SubsongError::OutOfRange {
                        index: count,
                        count
                    }),
                    "{}: first refused index start_order",
                    case.name
                );
                assert!(matches!(
                    song.measure_subsong_pass(count, SAMPLE_RATE),
                    Err(SubsongError::OutOfRange { index, count: c }) if index == count && c == count
                ));
                assert!(matches!(
                    song.engine_for_subsong(count, SAMPLE_RATE, PlaybackMode::Pass, None),
                    Err(SubsongError::OutOfRange { index, count: c }) if index == count && c == count
                ));
            }
            Expectation::Parts {
                reason,
                starts,
                secs,
                max_render_check,
            } => {
                let song = Song::open(&case.bytes)
                    .map_err(|e| format!("{}: Song::open failed: {e}", case.name))?;
                let count = song.song_count();
                assert_eq!(
                    count,
                    starts.len(),
                    "{} ({reason}): song_count {count} != {}",
                    case.name,
                    starts.len()
                );
                let mut differs_from_ffprobe = probe.len() != count;
                for (idx, (&exp_start, &exp_secs)) in starts.iter().zip(secs.iter()).enumerate() {
                    assert_eq!(
                        song.subsong_start_order(idx)?,
                        exp_start,
                        "{} ({reason}) song {idx}: start order mismatch",
                        case.name
                    );
                    let pass = song.measure_subsong_pass(idx, SAMPLE_RATE)?;
                    assert!(
                        (pass.seconds() - exp_secs).abs() < 0.001,
                        "{} ({reason}) song {idx}: pass.seconds()={} != expected {exp_secs}",
                        case.name,
                        pass.seconds()
                    );
                    if let Some(p_dur) = probe.get(idx) {
                        match *p_dur {
                            ProbeDuration::NotAvailable | ProbeDuration::Refused => {
                                differs_from_ffprobe = true;
                            }
                            ProbeDuration::Seconds(p_secs) => {
                                if (pass.seconds() - p_secs).abs() > 0.01 {
                                    differs_from_ffprobe = true;
                                }
                            }
                        }
                    }
                    verify_render_bounds(&song, idx, pass.frames(), *max_render_check)?;
                }
                assert!(
                    differs_from_ffprobe,
                    "{} ({reason}): expected ffprobe ({probe:?}) to differ from engine ({secs:?})",
                    case.name
                );
                assert_eq!(
                    song.subsong_start_order(count),
                    Err(SubsongError::OutOfRange {
                        index: count,
                        count
                    })
                );
            }
        }
    }
    Ok(())
}

#[test]
fn corpus_song_counts_match_ffprobe() -> TestResult {
    let _shared = PASS_COUNT_LOCK
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    let dir = repo_root().join("target/corpus");
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    for item in fs::read_dir(&dir)? {
        let entry = item?;
        if entry.file_type()?.is_file() {
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "non-UTF-8 filename in target/corpus")?;
            entries.push((name, entry.path()));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        entries.len(),
        EXPECTED_CORPUS_COUNT,
        "expected {EXPECTED_CORPUS_COUNT} corpus files in {}",
        dir.display()
    );

    let mut multi_song_names = Vec::new();
    for (name, path) in &entries {
        let bytes = fs::read(path)?;
        let song = Song::open(&bytes)?;
        let engine_count = song.song_count();
        let mut ffprobe_count = 0_usize;
        let mut ffprobe_secs = Vec::new();
        for idx in 0..16_usize {
            match ffprobe_subsong_duration(path, idx)? {
                ProbeDuration::Refused => break,
                ProbeDuration::NotAvailable => {
                    ffprobe_count += 1;
                    ffprobe_secs.push(f64::NAN);
                }
                ProbeDuration::Seconds(s) => {
                    ffprobe_count += 1;
                    ffprobe_secs.push(s);
                }
            }
        }
        assert_eq!(
            engine_count, ffprobe_count,
            "corpus {name}: engine song_count {engine_count} != ffprobe {ffprobe_count}"
        );
        if engine_count > 1 {
            multi_song_names.push(name.clone());
            for (idx, &p_sec) in ffprobe_secs.iter().enumerate() {
                let pass = song.measure_subsong_pass(idx, SAMPLE_RATE)?;
                let diff_ms = (pass.seconds() - p_sec).abs() * 1_000.0;
                assert!(
                    diff_ms <= 1.0,
                    "corpus {name} song {idx}: engine {:.6}s vs ffprobe {:.6}s ({diff_ms:.3} ms)",
                    pass.seconds(),
                    p_sec
                );
            }
        }
    }
    assert_eq!(
        multi_song_names,
        [
            "crafted-it-48-song-message-and-three-songs.it",
            "crafted-stm-12-jumps-at-the-pattern-s-end.stm",
        ],
        "the corpus entries holding more than one song"
    );
    Ok(())
}

#[test]
fn later_song_seeks_and_render_cuts_are_bit_exact() -> TestResult {
    let _shared = PASS_COUNT_LOCK
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    let bytes = build_s3m(&[0, END, 1, 2], 3, &[], true);
    let song = Song::open(&bytes)?;
    assert_eq!(song.song_count(), 2);
    assert_eq!(song.subsong_start_order(1)?, 1);
    assert_eq!(song.module().orders().len(), 1);
    assert_eq!(song.module().total_orders(), 3);
    assert!(song.module().extra_orders().is_some());

    assert_eq!(clamp_seek_target(song.module(), 2.0, 15.0)?, (2, 15));
    assert_eq!(clamp_seek_target(song.module(), 99.0, 0.0)?, (2, 0));

    let pass1 = song.measure_subsong_pass(1, 8_000.0)?;
    assert_eq!(pass1.frames(), 122_880); // 15.36 s * 8000 Hz

    let mut ref_eng = song.engine_for_subsong(1, 8_000.0, PlaybackMode::Pass, Some(&pass1))?;
    let mut cut_eng = song.engine_for_subsong(1, 8_000.0, PlaybackMode::Pass, Some(&pass1))?;
    let total = 3_200_usize;
    let mut ref_l = vec![0.0_f32; total];
    let mut ref_r = vec![0.0_f32; total];
    for frame in 0..total {
        ref_eng.render(&mut ref_l, &mut ref_r, 1, frame)?;
    }
    let mut cut_l = vec![0.0_f32; total];
    let mut cut_r = vec![0.0_f32; total];
    let cuts = [1_usize, 7, 19, 159, 160, 161, 311, 512, 1_000, 870];
    let mut cursor = 0_usize;
    for &n in &cuts {
        cut_eng.render(&mut cut_l, &mut cut_r, n, cursor)?;
        cursor += n;
    }
    assert_eq!(cursor, total);
    for (idx, (&rl, &cl)) in ref_l.iter().zip(cut_l.iter()).enumerate() {
        assert_eq!(
            rl.to_bits(),
            cl.to_bits(),
            "left cut mismatch at frame {idx}"
        );
    }
    for (idx, (&rr, &cr)) in ref_r.iter().zip(cut_r.iter()).enumerate() {
        assert_eq!(
            rr.to_bits(),
            cr.to_bits(),
            "right cut mismatch at frame {idx}"
        );
    }

    for target in [0.0_f64, 1_600.0, 19_200.0, 61_440.0, 100_000.0] {
        let mut with_pass =
            song.engine_for_subsong(1, 8_000.0, PlaybackMode::Pass, Some(&pass1))?;
        let mut no_pass = song.engine_for_subsong(1, 8_000.0, PlaybackMode::Pass, None)?;
        with_pass.seek_frame(target);
        no_pass.seek_frame(target);
        assert_eq!(with_pass.song_frame(), no_pass.song_frame());
        let mut vw = EngineView::empty(song.module().channels());
        let mut vn = EngineView::empty(song.module().channels());
        with_pass.view_into(&mut vw);
        no_pass.view_into(&mut vn);
        assert_eq!((vw.order, vw.row, vw.tick), (vn.order, vn.row, vn.tick));
        let mut wl = [0.0_f32; 256];
        let mut wr = [0.0_f32; 256];
        let mut nl = [0.0_f32; 256];
        let mut nr = [0.0_f32; 256];
        with_pass.render(&mut wl, &mut wr, 256, 0)?;
        no_pass.render(&mut nl, &mut nr, 256, 0)?;
        for (&a, &b) in wl.iter().zip(nl.iter()) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
        for (&a, &b) in wr.iter().zip(nr.iter()) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
    }

    let mut row_eng = song.engine_for_subsong(1, 8_000.0, PlaybackMode::Pass, Some(&pass1))?;
    row_eng.seek(2, 10);
    let mut view = EngineView::empty(song.module().channels());
    row_eng.view_into(&mut view);
    assert_eq!((view.order, view.row), (2, 10));
    Ok(())
}

#[test]
fn extra_orders_constructor_validates_invariants() -> TestResult {
    assert_eq!(
        ExtraOrders::new(1, Box::new([]), Box::new([1]), Box::new([0]), Box::new([0])),
        Err("extra orders require non-empty primary and omitted lists")
    );
    assert_eq!(
        ExtraOrders::new(
            1,
            Box::new([1]),
            Box::new([1]),
            Box::new([0, 1]),
            Box::new([0, 1])
        ),
        Err("navigation table length does not match total orders")
    );
    assert_eq!(
        ExtraOrders::new(
            1,
            Box::new([1]),
            Box::new([3, 2]),
            Box::new([0, 1]),
            Box::new([0, 1]),
        ),
        Err("next_order entry exceeds total orders")
    );
    assert_eq!(
        ExtraOrders::new(
            1,
            Box::new([1]),
            Box::new([2, 2]),
            Box::new([0, 1]),
            Box::new([0, 0]),
        ),
        Err("file_scan_order contains duplicate entry")
    );
    let extra = ExtraOrders::new(
        1,
        Box::new([1]),
        Box::new([2, 2]),
        Box::new([0, 2, 1]),
        Box::new([0, 1]),
    )?;
    assert_eq!(extra.orders(), &[1]);
    assert_eq!(extra.next_order(), &[2, 2]);
    assert_eq!(extra.jump_targets(), &[0, 2, 1]);
    assert_eq!(extra.file_scan_order(), &[0, 1]);
    Ok(())
}

#[cfg(feature = "test-api")]
#[test]
fn song_open_measures_zero_passes() -> TestResult {
    let _exclusive = PASS_COUNT_LOCK
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    let bytes = build_s3m(&[0, END, 1, 2], 3, &[], true);
    let before = lighttracker_engine::passes_measured_count();
    let song = Song::open(&bytes)?;
    assert_eq!(lighttracker_engine::passes_measured_count(), before);
    assert_eq!(song.song_count(), 2);
    assert_eq!(lighttracker_engine::passes_measured_count(), before);
    Ok(())
}

#[test]
fn openmpt_mode_skips_unwritten_pattern_inside_later_song() -> TestResult {
    let _shared = PASS_COUNT_LOCK
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    let bytes = build_s3m(&[0, END, 1, 9, 2], 3, &[], true);
    let tracker = Song::open_with(&bytes, PlayAs::Tracker)?;
    let openmpt = Song::open_with(&bytes, PlayAs::Openmpt)?;
    assert_eq!(
        tracker.module().rules().missing_pattern,
        MissingPatternRule::Blank
    );
    assert_eq!(
        openmpt.module().rules().missing_pattern,
        MissingPatternRule::Skip
    );
    assert_eq!(tracker.song_count(), 2);
    assert_eq!(openmpt.song_count(), 2);
    let tracker_sub1 = tracker.measure_subsong_pass(1, SAMPLE_RATE)?.seconds();
    let openmpt_sub1 = openmpt.measure_subsong_pass(1, SAMPLE_RATE)?.seconds();
    assert!(
        (tracker_sub1 - 3.0 * 7.68).abs() < 1e-6,
        "tracker subsong 1: {tracker_sub1}"
    );
    assert!(
        (openmpt_sub1 - 2.0 * 7.68).abs() < 1e-6,
        "openmpt subsong 1: {openmpt_sub1}"
    );
    Ok(())
}
