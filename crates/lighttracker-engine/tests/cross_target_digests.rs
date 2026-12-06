use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lighttracker_engine::{EngineView, PlaybackMode, Song, clamp_seek_target};

const EXPECTED_CORPUS_COUNT: usize = 196;
const CORPUS_RATE: f64 = 8_000.0;
const CORPUS_BLOCK_FRAMES: usize = 8_192;
const WALK_FILE_MAGIC: &[u8; 5] = b"LTWK\x01";

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

#[derive(Debug, Clone)]
struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl Sha256 {
    const fn new() -> Self {
        Self {
            state: [
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19,
            ],
            buf: [0; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0_u32; 64];
        for (slot, chunk) in w.iter_mut().take(16).zip(block.chunks_exact(4)) {
            if let Ok(arr) = <[u8; 4]>::try_from(chunk) {
                *slot = u32::from_be_bytes(arr);
            }
        }
        for i in 16..64 {
            let w15 = w.get(i - 15).copied().unwrap_or(0);
            let w2 = w.get(i - 2).copied().unwrap_or(0);
            let w16 = w.get(i - 16).copied().unwrap_or(0);
            let w7 = w.get(i - 7).copied().unwrap_or(0);
            let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
            let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
            if let Some(slot) = w.get_mut(i) {
                *slot = w16.wrapping_add(s0).wrapping_add(w7).wrapping_add(s1);
            }
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for (&wi, &ki) in w.iter().zip(SHA256_K.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(ki)
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        let adds = [a, b, c, d, e, f, g, h];
        for (st, add) in state.iter_mut().zip(adds) {
            *st = st.wrapping_add(add);
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self
            .total_bytes
            .saturating_add(u64::try_from(data.len()).unwrap_or(u64::MAX));
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            if let (Some(dst), Some(src)) = (
                self.buf.get_mut(self.buf_len..self.buf_len + take),
                data.get(..take),
            ) {
                dst.copy_from_slice(src);
            }
            self.buf_len += take;
            data = data.get(take..).unwrap_or(&[]);
            if self.buf_len == 64 {
                let block = self.buf;
                Self::compress(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        let chunks = data.chunks_exact(64);
        let rem = chunks.remainder();
        for chunk in chunks {
            if let Ok(block) = <&[u8; 64]>::try_from(chunk) {
                Self::compress(&mut self.state, block);
            }
        }
        if !rem.is_empty() {
            if let Some(dst) = self.buf.get_mut(..rem.len()) {
                dst.copy_from_slice(rem);
            }
            self.buf_len = rem.len();
        }
    }

    fn update_u8(&mut self, v: u8) {
        self.update(&[v]);
    }

    fn update_u32_le(&mut self, v: u32) {
        self.update(&v.to_le_bytes());
    }

    fn update_f64_le(&mut self, v: f64) {
        self.update(&v.to_le_bytes());
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.update_u8(0x80);
        if self.buf_len > 56 {
            if let Some(rest) = self.buf.get_mut(self.buf_len..) {
                rest.fill(0);
            }
            let block = self.buf;
            Self::compress(&mut self.state, &block);
            self.buf_len = 0;
        }
        if let Some(rest) = self.buf.get_mut(self.buf_len..56) {
            rest.fill(0);
        }
        if let Some(len_dst) = self.buf.get_mut(56..64) {
            len_dst.copy_from_slice(&bit_len.to_be_bytes());
        }
        let block = self.buf;
        Self::compress(&mut self.state, &block);
        let mut out = [0_u8; 32];
        for (dst, &word) in out.chunks_exact_mut(4).zip(self.state.iter()) {
            dst.copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

fn hex_of(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(64);
    for &b in digest {
        let hi = usize::from(b >> 4);
        let lo = usize::from(b & 0x0f);
        if let Some(&c) = HEX.get(hi) {
            s.push(char::from(c));
        }
        if let Some(&c) = HEX.get(lo) {
            s.push(char::from(c));
        }
    }
    s
}

fn verify_sha256_vectors() -> Result<(), String> {
    let empty_hex = hex_of(&Sha256::new().finalize());
    if empty_hex != "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855" {
        return Err(format!("sha256(\"\") mismatch: {empty_hex}"));
    }
    let mut abc = Sha256::new();
    abc.update(b"abc");
    let abc_hex = hex_of(&abc.finalize());
    if abc_hex != "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" {
        return Err(format!("sha256(\"abc\") mismatch: {abc_hex}"));
    }
    Ok(())
}

#[derive(Debug)]
struct ByteCursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> ByteCursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.offset.checked_add(len)?;
        let slice = self.bytes.get(self.offset..end)?;
        self.offset = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    fn u32_le(&mut self) -> Option<u32> {
        let raw = self.take(4)?;
        let arr: [u8; 4] = raw.try_into().ok()?;
        Some(u32::from_le_bytes(arr))
    }

    fn f64_le(&mut self) -> Option<f64> {
        let raw = self.take(8)?;
        let arr: [u8; 8] = raw.try_into().ok()?;
        Some(f64::from_le_bytes(arr))
    }
}

#[expect(
    clippy::as_conversions,
    reason = "u64 frame counts up to 2^53 convert losslessly to IEEE-754 f64"
)]
const fn u64_to_f64(v: u64) -> f64 {
    v as f64
}

#[expect(
    clippy::as_conversions,
    reason = "usize indices up to 2^53 convert losslessly to IEEE-754 f64"
)]
const fn usize_to_f64(v: usize) -> f64 {
    v as f64
}

#[expect(
    clippy::as_conversions,
    reason = "bounded non-negative finite walk arguments convert safely to usize"
)]
fn f64_to_usize_nonneg(v: f64) -> Option<usize> {
    if !v.is_finite() || !(0.0..=1_048_576.0).contains(&v) {
        return None;
    }
    Some(v as usize)
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn hash_engine_state_and_view(
    h: &mut Sha256,
    song_frame: u64,
    ended: bool,
    mode: PlaybackMode,
    stereo_separation: f64,
    view: &EngineView,
) {
    h.update_f64_le(u64_to_f64(song_frame));
    h.update_u8(u8::from(ended));
    h.update_u8(match mode {
        PlaybackMode::Loop => 0,
        PlaybackMode::Pass => 1,
    });
    h.update_f64_le(stereo_separation);

    h.update_f64_le(usize_to_f64(view.order));
    h.update_f64_le(f64::from(view.pattern));
    h.update_f64_le(usize_to_f64(view.row));
    h.update_f64_le(f64::from(view.rows));
    h.update_f64_le(f64::from(view.tick));
    h.update_f64_le(f64::from(view.speed));
    h.update_f64_le(view.tempo);
    h.update_f64_le(view.global_volume);
    h.update_f64_le(u64_to_f64(view.frames));
    h.update_f64_le(view.seconds);
    h.update_u8(u8::from(view.ended));

    for ch in view.channels() {
        h.update_u8(u8::from(ch.active));
        h.update_f64_le(ch.instrument.map_or(-1.0, |n| f64::from(n.get())));
        h.update_f64_le(ch.sample_index.map_or(-1.0, f64::from));
        h.update_f64_le(ch.position);
        h.update_f64_le(ch.step);
        h.update_f64_le(ch.level);
        h.update_f64_le(ch.pan);
        h.update_f64_le(ch.note.map_or(-1.0, |n| f64::from(n.get())));
        h.update_f64_le(ch.triggered_at.map_or(-1.0, u64_to_f64));
    }
}

fn hash_f32_slice(h: &mut Sha256, samples: &[f32], scratch: &mut Vec<u8>) {
    scratch.clear();
    scratch.reserve(samples.len().saturating_mul(4));
    for &sample in samples {
        scratch.extend_from_slice(&sample.to_bits().to_le_bytes());
    }
    h.update(scratch);
}

fn run_all_digests() -> Result<Vec<String>, String> {
    verify_sha256_vectors()?;
    let root = repo_root();

    let corpus_dir = root.join("target/corpus");
    let entries =
        fs::read_dir(&corpus_dir).map_err(|e| format!("read_dir {}: {e}", corpus_dir.display()))?;
    let mut names = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("dir entry error: {e}"))?;
        if entry
            .file_type()
            .map_err(|e| format!("file_type error: {e}"))?
            .is_file()
        {
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| String::from("non-UTF-8 corpus filename"))?;
            names.push(name);
        }
    }
    names.sort_unstable();
    if names.len() != EXPECTED_CORPUS_COUNT {
        return Err(format!(
            "expected {EXPECTED_CORPUS_COUNT} corpus files, found {}",
            names.len()
        ));
    }

    let mut lines = Vec::with_capacity(names.len() + 520);
    let mut left = vec![0.0_f32; CORPUS_BLOCK_FRAMES];
    let mut right = vec![0.0_f32; CORPUS_BLOCK_FRAMES];
    let mut audio_bytes = Vec::with_capacity(CORPUS_BLOCK_FRAMES * 4);

    for name in &names {
        let bytes =
            fs::read(corpus_dir.join(name)).map_err(|e| format!("read corpus {name}: {e}"))?;
        let song = Song::open(&bytes).map_err(|e| format!("corpus {name}: Song::open: {e}"))?;
        let pass = song.measure_pass(CORPUS_RATE);
        let mut engine = song.engine(CORPUS_RATE, PlaybackMode::Pass, Some(&pass));
        let mut view = EngineView::empty(song.module().channels());
        let mut h = Sha256::new();

        let max_blocks = (pass.frames() / u64::try_from(CORPUS_BLOCK_FRAMES).unwrap_or(8_192))
            .saturating_add(16);
        let mut blocks = 0_u64;
        while !engine.ended() {
            left.fill(0.0);
            right.fill(0.0);
            engine
                .render(&mut left, &mut right, CORPUS_BLOCK_FRAMES, 0)
                .map_err(|e| format!("corpus {name}: render failed: {e}"))?;
            hash_f32_slice(&mut h, &left, &mut audio_bytes);
            hash_f32_slice(&mut h, &right, &mut audio_bytes);
            blocks += 1;
            if blocks > max_blocks {
                return Err(format!("corpus {name}: did not reach ended()"));
            }
        }
        engine.view_into(&mut view);
        hash_engine_state_and_view(
            &mut h,
            engine.song_frame(),
            engine.ended(),
            engine.mode(),
            engine.stereo_separation(),
            &view,
        );
        let hex = hex_of(&h.finalize());
        lines.push(format!("corpus {name} {hex}"));
    }

    let walks_path = root.join("target/playback-walks.bin");
    let walk_bytes =
        fs::read(&walks_path).map_err(|e| format!("read {}: {e}", walks_path.display()))?;
    let mut cur = ByteCursor::new(&walk_bytes);
    let magic = cur.take(5).ok_or_else(|| String::from("truncated magic"))?;
    if magic != WALK_FILE_MAGIC {
        return Err(String::from("unexpected walk file magic"));
    }
    let walk_count = usize::try_from(
        cur.u32_le()
            .ok_or_else(|| String::from("truncated walk count"))?,
    )
    .map_err(|_| String::from("walk count overflow"))?;
    if walk_count < 500 {
        return Err(format!("expected >= 500 walks, found {walk_count}"));
    }

    for idx in 0..walk_count {
        let sample_rate = cur
            .f64_le()
            .ok_or_else(|| format!("walk {idx}: truncated sample_rate"))?;
        let mode_byte = cur
            .u8()
            .ok_or_else(|| format!("walk {idx}: truncated initial_mode"))?;
        let initial_mode = match mode_byte {
            0 => PlaybackMode::Loop,
            1 => PlaybackMode::Pass,
            other => return Err(format!("walk {idx}: invalid initial_mode tag {other}")),
        };
        let _has_mixer_pp = cur
            .u8()
            .ok_or_else(|| format!("walk {idx}: truncated has_mixer_pp"))?;
        let mod_len = usize::try_from(
            cur.u32_le()
                .ok_or_else(|| format!("walk {idx}: truncated module len"))?,
        )
        .map_err(|_| format!("walk {idx}: module len overflow"))?;
        let mod_bytes = cur
            .take(mod_len)
            .ok_or_else(|| format!("walk {idx}: truncated module bytes"))?;
        let ops_len = usize::try_from(
            cur.u32_le()
                .ok_or_else(|| format!("walk {idx}: truncated ops len"))?,
        )
        .map_err(|_| format!("walk {idx}: ops len overflow"))?;
        let mut ops = Vec::with_capacity(ops_len);
        for op_idx in 0..ops_len {
            let op_kind = cur
                .u8()
                .ok_or_else(|| format!("walk {idx} op {op_idx}: truncated op_kind"))?;
            let arg_a = cur
                .f64_le()
                .ok_or_else(|| format!("walk {idx} op {op_idx}: truncated arg_a"))?;
            let arg_b = cur
                .f64_le()
                .ok_or_else(|| format!("walk {idx} op {op_idx}: truncated arg_b"))?;
            ops.push((op_kind, arg_a, arg_b));
        }
        let expected_sha_slice = cur
            .take(32)
            .ok_or_else(|| format!("walk {idx}: truncated expected sha256"))?;
        let expected_sha: [u8; 32] = expected_sha_slice
            .try_into()
            .map_err(|_| format!("walk {idx}: invalid expected sha256"))?;

        let song = Song::open(mod_bytes).map_err(|e| format!("walk {idx}: Song::open: {e}"))?;
        let pass = song.measure_pass(sample_rate);
        let timeline = pass.to_song_timeline();
        let snap_frames = pass.snapshot_frames();
        let mut engine = song.engine(sample_rate, initial_mode, Some(&pass));
        let mut view = EngineView::empty(song.module().channels());

        let mut h = Sha256::new();
        h.update_f64_le(pass.sample_rate());
        h.update_f64_le(u64_to_f64(pass.frames()));
        h.update_f64_le(pass.seconds());
        h.update_u32_le(
            u32::try_from(pass.rows().len())
                .map_err(|_| format!("walk {idx}: rows len overflow"))?,
        );
        for &r in pass.rows() {
            h.update_f64_le(r);
        }
        h.update_u32_le(
            u32::try_from(pass.orders().len())
                .map_err(|_| format!("walk {idx}: orders len overflow"))?,
        );
        for &o in pass.orders() {
            h.update_f64_le(o);
        }
        h.update_u32_le(
            u32::try_from(snap_frames.len())
                .map_err(|_| format!("walk {idx}: snapshot_frames len overflow"))?,
        );
        for &sf in &snap_frames {
            h.update_f64_le(sf);
        }
        h.update_u32_le(
            u32::try_from(timeline.order_starts().len())
                .map_err(|_| format!("walk {idx}: order_starts len overflow"))?,
        );
        for &opt in timeline.order_starts() {
            h.update_f64_le(opt.unwrap_or(-1.0));
        }

        for &(op_kind, arg_a, arg_b) in &ops {
            match op_kind {
                0 => {
                    let frames = f64_to_usize_nonneg(arg_a)
                        .ok_or_else(|| format!("walk {idx}: invalid frames"))?;
                    let offset = f64_to_usize_nonneg(arg_b)
                        .ok_or_else(|| format!("walk {idx}: invalid offset"))?;
                    let end = offset
                        .checked_add(frames)
                        .ok_or_else(|| format!("walk {idx}: end overflow"))?;
                    if end > left.len() {
                        left.resize(end, 0.0);
                        right.resize(end, 0.0);
                    }
                    if let Some(sub) = left.get_mut(..end) {
                        sub.fill(0.0);
                    }
                    if let Some(sub) = right.get_mut(..end) {
                        sub.fill(0.0);
                    }
                    engine
                        .render(&mut left, &mut right, frames, offset)
                        .map_err(|e| format!("walk {idx}: render: {e}"))?;
                    let l_slice = left
                        .get(offset..end)
                        .ok_or_else(|| format!("walk {idx}: left slice oob"))?;
                    let r_slice = right
                        .get(offset..end)
                        .ok_or_else(|| format!("walk {idx}: right slice oob"))?;
                    hash_f32_slice(&mut h, l_slice, &mut audio_bytes);
                    hash_f32_slice(&mut h, r_slice, &mut audio_bytes);
                }
                1 => {
                    let frames = f64_to_usize_nonneg(arg_a)
                        .ok_or_else(|| format!("walk {idx}: invalid mono frames"))?;
                    let offset = f64_to_usize_nonneg(arg_b)
                        .ok_or_else(|| format!("walk {idx}: invalid mono offset"))?;
                    let end = offset
                        .checked_add(frames)
                        .ok_or_else(|| format!("walk {idx}: mono end overflow"))?;
                    if end > left.len() {
                        left.resize(end, 0.0);
                        right.resize(end, 0.0);
                    }
                    if let Some(sub) = left.get_mut(..end) {
                        sub.fill(0.0);
                    }
                    engine
                        .render_mono(&mut left, frames, offset)
                        .map_err(|e| format!("walk {idx}: render_mono: {e}"))?;
                    let m_slice = left
                        .get(offset..end)
                        .ok_or_else(|| format!("walk {idx}: mono slice oob"))?;
                    hash_f32_slice(&mut h, m_slice, &mut audio_bytes);
                }
                2 => {
                    let (ord, row) = clamp_seek_target(song.module(), arg_a, arg_b)
                        .map_err(|e| format!("walk {idx}: clamp_seek_target: {e}"))?;
                    engine.seek(ord, row);
                }
                3 => {
                    engine.seek_frame(arg_a);
                }
                4 => {
                    if let Some(ch) = f64_to_usize_nonneg(arg_a) {
                        let muted = arg_b.partial_cmp(&0.0) != Some(std::cmp::Ordering::Equal);
                        engine.set_muted(ch, muted);
                    }
                }
                5 => {
                    let mode = if arg_a.partial_cmp(&0.0) == Some(std::cmp::Ordering::Equal) {
                        PlaybackMode::Loop
                    } else {
                        PlaybackMode::Pass
                    };
                    engine.set_mode(mode);
                }
                6 => {
                    engine
                        .set_stereo_separation(arg_a)
                        .map_err(|e| format!("walk {idx}: set_stereo_separation: {e}"))?;
                }
                other => {
                    return Err(format!("walk {idx}: unknown op_kind {other}"));
                }
            }
            engine.view_into(&mut view);
            hash_engine_state_and_view(
                &mut h,
                engine.song_frame(),
                engine.ended(),
                engine.mode(),
                engine.stereo_separation(),
                &view,
            );
        }

        let actual_sha = h.finalize();
        if actual_sha != expected_sha {
            return Err(format!(
                "walk {idx:04}: sha256 mismatch: expected {}, got {}",
                hex_of(&expected_sha),
                hex_of(&actual_sha),
            ));
        }
        lines.push(format!("walk {idx:04} {}", hex_of(&actual_sha)));
    }

    if cur.offset != walk_bytes.len() {
        return Err(format!(
            "trailing bytes in playback-walks.bin: consumed {} of {}",
            cur.offset,
            walk_bytes.len(),
        ));
    }

    Ok(lines)
}

fn main() -> ExitCode {
    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    match run_all_digests() {
        Ok(lines) => {
            for line in &lines {
                let _ = writeln!(out, "{line}");
            }
            let _ = out.flush();
            ExitCode::SUCCESS
        }
        Err(err) => {
            let _ = writeln!(out, "CROSS_TARGET_DIGESTS_ERROR {err}");
            let _ = out.flush();
            ExitCode::FAILURE
        }
    }
}
