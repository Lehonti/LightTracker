use std::fs;
use std::path::{Path, PathBuf};

use lighttracker_engine::ModuleFormat;

const BUNDLE_MAGIC: &[u8; 5] = b"LTRB\x01";
pub const STM_NAMES: [&[u8; 8]; 4] = [b"!Scream!", b"BMOD2STM", b"WUZAMOD!", b"SWavePro"];

#[derive(Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn next_u8(&mut self) -> u8 {
        u8::try_from(self.next_u64() & 0xff).unwrap_or(0)
    }

    pub fn next_usize(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            return 0;
        }
        let Ok(b) = u64::try_from(bound) else {
            return 0;
        };
        usize::try_from(self.next_u64() % b).unwrap_or(0)
    }

    pub fn fill(&mut self, slice: &mut [u8]) {
        for slot in slice {
            *slot = self.next_u8();
        }
    }
}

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
}

fn format_from_tag(tag: u8) -> Result<ModuleFormat, String> {
    match tag {
        0 => Ok(ModuleFormat::Xm),
        1 => Ok(ModuleFormat::S3m),
        2 => Ok(ModuleFormat::Mtm),
        3 => Ok(ModuleFormat::Stm),
        4 => Ok(ModuleFormat::Ult),
        5 => Ok(ModuleFormat::Far),
        6 => Ok(ModuleFormat::Mod),
        7 => Ok(ModuleFormat::Six69),
        8 => Ok(ModuleFormat::It),
        other => Err(format!("unknown format tag {other}")),
    }
}

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn read_sorted_corpus(dir: &Path) -> Result<Vec<Vec<u8>>, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    let mut names = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("dir entry error: {e}"))?;
        let ft = entry
            .file_type()
            .map_err(|e| format!("file_type error: {e}"))?;
        if !ft.is_file() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| String::from("non-UTF-8 corpus filename"))?;
        names.push(name);
    }
    names.sort_unstable();
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let bytes = fs::read(dir.join(&name)).map_err(|e| format!("read {name}: {e}"))?;
        out.push(bytes);
    }
    Ok(out)
}

#[derive(Debug)]
pub struct LoadedInputs {
    pub seed: u64,
    pub generated_per_format: usize,
    pub corpus: Vec<(Option<ModuleFormat>, Vec<u8>)>,
    pub generated: Vec<(ModuleFormat, Vec<u8>)>,
}

pub fn read_bundle(path: &Path) -> Result<LoadedInputs, String> {
    let raw = fs::read(path).map_err(|e| format!("read bundle {}: {e}", path.display()))?;
    let mut cur = ByteCursor::new(&raw);
    let magic = cur.take(5).ok_or_else(|| String::from("truncated magic"))?;
    if magic != BUNDLE_MAGIC {
        return Err(String::from("unexpected bundle magic"));
    }
    let seed = u64::from(cur.u32_le().ok_or_else(|| String::from("truncated seed"))?);
    let generated_per_format = usize::try_from(
        cur.u32_le()
            .ok_or_else(|| String::from("truncated generated_per_format"))?,
    )
    .map_err(|_| String::from("generated_per_format overflow"))?;
    let corpus_count = usize::try_from(
        cur.u32_le()
            .ok_or_else(|| String::from("truncated corpus_count"))?,
    )
    .map_err(|_| String::from("corpus_count overflow"))?;
    let mut corpus = Vec::with_capacity(corpus_count);
    for idx in 0..corpus_count {
        let fmt = format_from_tag(
            cur.u8()
                .ok_or_else(|| format!("corpus {idx}: missing tag"))?,
        )?;
        let len = usize::try_from(
            cur.u32_le()
                .ok_or_else(|| format!("corpus {idx}: missing len"))?,
        )
        .map_err(|_| format!("corpus {idx}: len overflow"))?;
        let data = cur
            .take(len)
            .ok_or_else(|| format!("corpus {idx}: truncated bytes"))?;
        corpus.push((Some(fmt), data.to_vec()));
    }
    let gen_count = usize::try_from(
        cur.u32_le()
            .ok_or_else(|| String::from("truncated generated_count"))?,
    )
    .map_err(|_| String::from("generated_count overflow"))?;
    let mut generated = Vec::with_capacity(gen_count);
    for idx in 0..gen_count {
        let fmt = format_from_tag(
            cur.u8()
                .ok_or_else(|| format!("generated {idx}: missing tag"))?,
        )?;
        let len = usize::try_from(
            cur.u32_le()
                .ok_or_else(|| format!("generated {idx}: missing len"))?,
        )
        .map_err(|_| format!("generated {idx}: len overflow"))?;
        let data = cur
            .take(len)
            .ok_or_else(|| format!("generated {idx}: truncated bytes"))?;
        generated.push((fmt, data.to_vec()));
    }
    if cur.offset != raw.len() {
        return Err(format!(
            "trailing bytes in bundle: consumed {} of {}",
            cur.offset,
            raw.len()
        ));
    }
    Ok(LoadedInputs {
        seed,
        generated_per_format,
        corpus,
        generated,
    })
}

pub fn fill_valid_six69_header(buf: &mut [u8], magic: &[u8; 2]) {
    if let Some(m) = buf.get_mut(..2) {
        m.copy_from_slice(magic);
    }
    if let Some(msg) = buf.get_mut(2..110) {
        msg.fill(0x20);
    }
    if let Some(s) = buf.get_mut(110) {
        *s = 1;
    }
    if let Some(p) = buf.get_mut(111) {
        *p = 1;
    }
    if let Some(r) = buf.get_mut(112) {
        *r = 0;
    }
    if let Some(orders) = buf.get_mut(113..241) {
        orders.fill(0xff);
        if let Some(first) = orders.first_mut() {
            *first = 0;
        }
    }
    if let Some(tempos) = buf.get_mut(241..369) {
        tempos.fill(4);
    }
    if let Some(breaks) = buf.get_mut(369..497) {
        breaks.fill(63);
    }
}

pub fn make_minimal_format_header(fmt: ModuleFormat, variant: usize) -> Vec<u8> {
    let mut buf = vec![0_u8; 1_100];
    match fmt {
        ModuleFormat::Xm => {
            if let Some(s) = buf.get_mut(..17) {
                s.copy_from_slice(b"Extended Module: ");
            }
        }
        ModuleFormat::S3m => {
            if let Some(s) = buf.get_mut(44..48) {
                s.copy_from_slice(b"SCRM");
            }
        }
        ModuleFormat::Mtm => {
            if let Some(s) = buf.get_mut(..3) {
                s.copy_from_slice(b"MTM");
            }
        }
        ModuleFormat::Stm => {
            let name = STM_NAMES
                .get(variant % STM_NAMES.len())
                .copied()
                .unwrap_or(b"!Scream!");
            if let Some(s) = buf.get_mut(20..28) {
                s.copy_from_slice(name);
            }
            if let Some(ft) = buf.get_mut(29) {
                *ft = 2;
            }
        }
        ModuleFormat::Ult => {
            if let Some(s) = buf.get_mut(..14) {
                s.copy_from_slice(b"MAS_UTrack_V00");
            }
        }
        ModuleFormat::Far => {
            if let Some(s) = buf.get_mut(..4) {
                s.copy_from_slice(b"FAR\xfe");
            }
        }
        ModuleFormat::Mod => {
            let sig = if variant.is_multiple_of(2) {
                b"M.K."
            } else {
                b"M!K!"
            };
            if let Some(s) = buf.get_mut(1_080..1_084) {
                s.copy_from_slice(sig);
            }
        }
        ModuleFormat::Six69 => {
            let magic = if variant.is_multiple_of(2) {
                b"if"
            } else {
                b"JN"
            };
            fill_valid_six69_header(&mut buf, magic);
        }
        ModuleFormat::It => {
            if let Some(s) = buf.get_mut(..4) {
                s.copy_from_slice(b"IMPM");
            }
        }
    }
    buf
}

fn lay_bytes_after_cut(ext: &mut [u8], cut: usize, offset: usize, src: &[u8]) {
    let end = offset + src.len();
    if cut >= end || ext.len() < end {
        return;
    }
    let start = cut.max(offset);
    let src_start = start - offset;
    if let (Some(dst), Some(part)) = (ext.get_mut(start..end), src.get(src_start..)) {
        dst.copy_from_slice(part);
    }
}

pub fn lay_signature_beyond_cut(
    ext: &mut [u8],
    cut: usize,
    target: ModuleFormat,
    variant: usize,
) -> bool {
    let reach = match target {
        ModuleFormat::Xm => 60,
        ModuleFormat::S3m => 48,
        ModuleFormat::Mtm => 3,
        ModuleFormat::Stm => 30,
        ModuleFormat::Ult => 14,
        ModuleFormat::Far => 4,
        ModuleFormat::Mod => 1_084,
        ModuleFormat::Six69 => 497,
        ModuleFormat::It => 4,
    };
    if cut >= reach || ext.len() < reach {
        return false;
    }
    match target {
        ModuleFormat::Xm => {
            lay_bytes_after_cut(ext, cut, 0, b"Extended Module: ");
        }
        ModuleFormat::S3m => {
            lay_bytes_after_cut(ext, cut, 44, b"SCRM");
        }
        ModuleFormat::Mtm => {
            lay_bytes_after_cut(ext, cut, 0, b"MTM");
        }
        ModuleFormat::Stm => {
            let name = STM_NAMES
                .get(variant % STM_NAMES.len())
                .copied()
                .unwrap_or(b"!Scream!");
            lay_bytes_after_cut(ext, cut, 20, name);
            lay_bytes_after_cut(ext, cut, 29, &[2]);
        }
        ModuleFormat::Ult => {
            lay_bytes_after_cut(ext, cut, 0, b"MAS_UTrack_V00");
        }
        ModuleFormat::Far => {
            lay_bytes_after_cut(ext, cut, 0, b"FAR\xfe");
        }
        ModuleFormat::Mod => {
            let sig = if variant.is_multiple_of(2) {
                b"M.K."
            } else {
                b"M!K!"
            };
            lay_bytes_after_cut(ext, cut, 1_080, sig);
        }
        ModuleFormat::Six69 => {
            let mut hdr = [0_u8; 497];
            let magic = if variant.is_multiple_of(2) {
                b"if"
            } else {
                b"JN"
            };
            fill_valid_six69_header(&mut hdr, magic);
            lay_bytes_after_cut(ext, cut, 0, &hdr);
        }
        ModuleFormat::It => {
            lay_bytes_after_cut(ext, cut, 0, b"IMPM");
        }
    }
    true
}
