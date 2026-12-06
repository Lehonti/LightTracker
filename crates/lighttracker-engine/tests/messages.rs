use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use lighttracker_engine::{Song, parse_module};

type TestResult = Result<(), Box<dyn Error>>;

const END: u8 = 0xff;
const STM_END: u8 = 99;
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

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

fn write_temp_module(bytes: &[u8], tag: &str) -> Result<PathBuf, Box<dyn Error>> {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let path = std::env::temp_dir().join(format!("lt_msg_{pid}_{seq}_{tag}.bin"));
    fs::write(&path, bytes)?;
    Ok(path)
}

fn unescape_json_string(raw: &str) -> Result<String, Box<dyn Error>> {
    let mut chars = raw.chars();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('/') => out.push('/'),
            Some('b') => out.push('\u{0008}'),
            Some('f') => out.push('\u{000c}'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                let code = u32::from_str_radix(&hex, 16)?;
                if let Some(decoded) = char::from_u32(code) {
                    out.push(decoded);
                }
            }
            other => return Err(format!("unexpected json escape: {other:?}").into()),
        }
    }
    Ok(out)
}

fn extract_json_comment(json_text: &str) -> Result<Option<String>, Box<dyn Error>> {
    let needle = "\"comment\": \"";
    let Some(start) = json_text.find(needle) else {
        return Ok(None);
    };
    let rest = json_text
        .get(start + needle.len()..)
        .ok_or("invalid comment slice")?;
    let mut escaped = false;
    let mut end_idx = None;
    for (idx, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            end_idx = Some(idx);
            break;
        }
    }
    let end = end_idx.ok_or("unterminated comment string in ffprobe json")?;
    let raw = rest.get(..end).ok_or("invalid comment end")?;
    Ok(Some(unescape_json_string(raw)?))
}

fn ffprobe_comment_lines(path: &Path) -> Result<Option<Vec<String>>, Box<dyn Error>> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format_tags", "-of", "json"])
        .arg(path)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "ffprobe failed on {}: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    let text = String::from_utf8(out.stdout)?;
    let Some(comment) = extract_json_comment(&text)? else {
        return Ok(None);
    };
    let trimmed_newline = comment.strip_suffix('\n').unwrap_or(&comment);
    let lines: Vec<String> = trimmed_newline
        .split('\n')
        .map(|line| line.trim_end_matches(' ').to_owned())
        .collect();
    Ok(Some(lines))
}

fn build_mtm_with_comment(comment: &[u8]) -> Vec<u8> {
    let mut out = vec![0_u8; 66];
    put_bytes(&mut out, 0, b"MTM");
    put_u8(&mut out, 3, 0x10);
    put_bytes(&mut out, 4, b"msg-mtm");
    put_u16_le(&mut out, 24, 1);
    put_u8(&mut out, 26, 0);
    put_u8(&mut out, 27, 0);
    put_u16_le(&mut out, 28, u16::try_from(comment.len()).unwrap_or(0));
    put_u8(&mut out, 30, 1);
    put_u8(&mut out, 32, 64);
    put_u8(&mut out, 33, 2);
    put_u8(&mut out, 34, 3);
    put_u8(&mut out, 35, 12);

    let mut sh = [0_u8; 37];
    put_bytes(&mut sh, 0, b"mtm-smp");
    put_u32_le(&mut sh, 22, 64);
    put_u32_le(&mut sh, 26, 0);
    put_u32_le(&mut sh, 30, 64);
    put_u8(&mut sh, 35, 64);
    out.extend_from_slice(&sh);

    let mut ord = [END; 128];
    put_u8(&mut ord, 0, 0);
    out.extend_from_slice(&ord);

    let mut track = [0_u8; 64 * 3];
    put_u8(&mut track, 0, 24 << 2);
    put_u8(&mut track, 1, 1 << 4);
    out.extend_from_slice(&track);

    let mut seq = [0_u16; 32];
    if let Some(first) = seq.first_mut() {
        *first = 1;
    }
    for t in seq {
        out.extend_from_slice(&t.to_le_bytes());
    }

    out.extend_from_slice(comment);
    out.extend_from_slice(&[0x80_u8; 64]);
    out
}

fn build_669_with_message(msg108: &[u8; 108]) -> Vec<u8> {
    let mut out = vec![0_u8; 497];
    put_bytes(&mut out, 0, b"if");
    put_bytes(&mut out, 2, msg108);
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

fn build_far_with_message(msg: &[u8]) -> Vec<u8> {
    let msg_len = u16::try_from(msg.len()).unwrap_or(0);
    let header_len: u16 = 98 + msg_len + 771;
    let mut out = vec![0_u8; usize::from(header_len)];
    put_bytes(&mut out, 0, b"FAR\xfe");
    put_bytes(&mut out, 4, b"msg-far");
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

fn build_ult_with_message(lines: &[[u8; 32]]) -> Vec<u8> {
    let mut out = vec![0_u8; 48];
    put_bytes(&mut out, 0, b"MAS_UTrack_V004");
    put_bytes(&mut out, 15, b"msg-ult");
    put_u8(&mut out, 47, u8::try_from(lines.len()).unwrap_or(0));
    for line in lines {
        out.extend_from_slice(line);
    }

    out.push(1);
    let mut sh = [0_u8; 66];
    put_bytes(&mut sh, 0, b"ult-smp");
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

fn build_minimal_xm() -> Vec<u8> {
    let mut out = vec![0_u8; 336];
    put_bytes(&mut out, 0, b"Extended Module: ");
    put_bytes(&mut out, 17, b"no-msg-xm");
    put_u8(&mut out, 37, 0x1a);
    put_u16_le(&mut out, 58, 0x0104);
    put_u32_le(&mut out, 60, 276);
    put_u16_le(&mut out, 64, 1);
    put_u16_le(&mut out, 66, 0);
    put_u16_le(&mut out, 68, 2);
    put_u16_le(&mut out, 70, 1);
    put_u16_le(&mut out, 72, 0);
    put_u16_le(&mut out, 74, 1);
    put_u16_le(&mut out, 76, 6);
    put_u16_le(&mut out, 78, 125);
    put_u8(&mut out, 80, 0);
    let mut hdr = [0_u8; 9];
    put_u32_le(&mut hdr, 0, 9);
    put_u16_le(&mut hdr, 5, 64);
    out.extend_from_slice(&hdr);
    out
}

fn build_minimal_s3m() -> Vec<u8> {
    let mut out = vec![0_u8; 96 + 2 + 2];
    put_bytes(&mut out, 0, b"no-msg-s3m");
    put_u8(&mut out, 28, 0x1a);
    put_u8(&mut out, 29, 16);
    put_u16_le(&mut out, 32, 2);
    put_u16_le(&mut out, 34, 0);
    put_u16_le(&mut out, 36, 1);
    put_u16_le(&mut out, 40, 0x1320);
    put_u16_le(&mut out, 42, 2);
    put_bytes(&mut out, 44, b"SCRM");
    put_u8(&mut out, 48, 64);
    put_u8(&mut out, 49, 6);
    put_u8(&mut out, 50, 125);
    put_u8(&mut out, 51, 0xb0);
    for ch in 0..32_usize {
        put_u8(&mut out, 64 + ch, if ch == 0 { 0 } else { 255 });
    }
    put_bytes(&mut out, 96, &[0, END]);
    pad16(&mut out);
    let pat_off = out.len();
    put_u16_le(&mut out, 98, u16::try_from(pat_off / 16).unwrap_or(0));
    out.extend_from_slice(&66_u16.to_le_bytes());
    out.extend_from_slice(&[0_u8; 64]);
    out
}

fn build_minimal_stm() -> Vec<u8> {
    let mut out = vec![0_u8; 48 + 31 * 32 + 128];
    put_bytes(&mut out, 0, b"no-msg-stm");
    put_bytes(&mut out, 20, b"!Scream!");
    put_u8(&mut out, 28, 0x1a);
    put_u8(&mut out, 29, 2);
    put_u8(&mut out, 30, 2);
    put_u8(&mut out, 31, 21);
    put_u8(&mut out, 32, 0x60);
    put_u8(&mut out, 33, 1);
    put_u8(&mut out, 34, 64);
    let ord_off = 48 + 31 * 32;
    for slot in out.get_mut(ord_off..ord_off + 128).into_iter().flatten() {
        *slot = STM_END;
    }
    put_u8(&mut out, ord_off, 0);
    let mut pat = vec![0_u8; 64 * 4 * 4];
    for cell in pat.chunks_exact_mut(4) {
        cell.copy_from_slice(&[0xff, 0x01, 0x80, 0x00]);
    }
    out.extend_from_slice(&pat);
    out
}

fn build_minimal_mod() -> Vec<u8> {
    let mut out = vec![0_u8; 1084 + 1024];
    put_bytes(&mut out, 0, b"no-msg-mod");
    put_u8(&mut out, 950, 1);
    put_u8(&mut out, 951, 0);
    put_u8(&mut out, 952, 0);
    put_bytes(&mut out, 1080, b"M.K.");
    out
}

fn fixed_chunk<const N: usize>(src: &[u8], pad: u8) -> [u8; N] {
    let mut buf = [pad; N];
    let take = src.len().min(N);
    if let (Some(dst), Some(s)) = (buf.get_mut(..take), src.get(..take)) {
        dst.copy_from_slice(s);
    }
    buf
}

fn message_strings(bytes: &[u8]) -> Result<Option<Vec<String>>, Box<dyn Error>> {
    let parsed = parse_module(bytes)?;
    Ok(parsed
        .module()
        .message()
        .map(|lines| lines.iter().map(|s| s.to_string()).collect()))
}

#[test]
fn mtm_message_decoding_rules() -> TestResult {
    // 4 x 40-byte records (byte 39 is MTM NUL slot, dropped).
    let mut rich = Vec::new();
    rich.extend_from_slice(b"0123456789012345678901234567890123456789");
    rich.extend_from_slice(&[b' '; 40]);
    rich.extend_from_slice(&fixed_chunk::<40>(b"AB\x00CD", b' '));
    rich.extend_from_slice(&fixed_chunk::<40>(b"Hi \x82 \x84 \x01\x09!\xff", b' '));

    let got = message_strings(&build_mtm_with_comment(&rich))?;
    assert_eq!(
        got,
        Some(vec![
            "012345678901234567890123456789012345678".to_owned(),
            String::new(),
            "AB CD".to_owned(),
            "Hi \u{e9} \u{e4}   !".to_owned(),
        ])
    );

    let mut non_mult = Vec::new();
    non_mult.extend_from_slice(b"0123456789012345678901234567890123456789");
    non_mult.extend_from_slice(b"TAIL!");
    assert_eq!(
        message_strings(&build_mtm_with_comment(&non_mult))?,
        Some(vec![
            "012345678901234567890123456789012345678".to_owned(),
            "TAIL!".to_owned(),
        ])
    );

    assert_eq!(message_strings(&build_mtm_with_comment(&[b' '; 80]))?, None);
    assert_eq!(message_strings(&build_mtm_with_comment(&[0_u8; 80]))?, None);
    assert_eq!(message_strings(&build_mtm_with_comment(&[]))?, None);
    Ok(())
}

#[test]
fn six69_message_and_title_overlap_rules() -> TestResult {
    let mut msg = [b' '; 108];
    put_bytes(&mut msg, 0, b"012345678901234567890123456789012345");
    put_bytes(&mut msg, 72, b"AB\x00CD \x82 \x84\x01!");
    let parsed = parse_module(&build_669_with_message(&msg))?;
    assert_eq!(
        parsed.module().title(),
        "012345678901234567890123456789012345"
    );
    let lines: Vec<&str> = parsed
        .module()
        .message()
        .ok_or("expected 669 message")?
        .iter()
        .map(Box::as_ref)
        .collect();
    assert_eq!(
        lines,
        vec![
            "012345678901234567890123456789012345",
            "",
            "AB CD \u{e9} \u{e4} !",
        ]
    );
    assert_eq!(Some(parsed.module().title()), lines.first().copied());

    // Mid-line NUL on line 0: title stops at NUL while message[0] preserves the rest with space.
    let mut nul_line0 = [b' '; 108];
    put_bytes(&mut nul_line0, 0, b"HI\x00THERE");
    let parsed_nul = parse_module(&build_669_with_message(&nul_line0))?;
    assert_eq!(parsed_nul.module().title(), "HI");
    let nul_lines: Vec<&str> = parsed_nul
        .module()
        .message()
        .ok_or("expected 669 message")?
        .iter()
        .map(Box::as_ref)
        .collect();
    assert_eq!(nul_lines, vec!["HI THERE", "", ""]);

    let blank_parsed = parse_module(&build_669_with_message(&[b' '; 108]))?;
    assert_eq!(blank_parsed.module().title(), "");
    assert!(blank_parsed.module().message().is_none());

    let zero_parsed = parse_module(&build_669_with_message(&[0_u8; 108]))?;
    assert_eq!(zero_parsed.module().title(), "");
    assert!(zero_parsed.module().message().is_none());
    Ok(())
}

#[test]
fn far_and_ult_message_decoding_rules() -> TestResult {
    let ruler_132: Vec<u8> = (0..132_usize)
        .map(|i| b'A' + u8::try_from(i % 26).unwrap_or(0))
        .collect();
    let mut far_rich = Vec::new();
    far_rich.extend_from_slice(&ruler_132);
    far_rich.extend_from_slice(&[b' '; 132]);
    far_rich.extend_from_slice(&fixed_chunk::<132>(b"AB\x00CD \x82 \x84\x01!", b' '));
    far_rich.extend_from_slice(b"TAIL18CHARS.......");
    let got_far = message_strings(&build_far_with_message(&far_rich))?;
    let expected_ruler = String::from_utf8(ruler_132)?;
    assert_eq!(
        got_far,
        Some(vec![
            expected_ruler,
            String::new(),
            "AB CD \u{e9} \u{e4} !".to_owned(),
            "TAIL18CHARS.......".to_owned(),
        ])
    );

    assert_eq!(
        message_strings(&build_far_with_message(b"LineA\r\nLineB\nLineC"))?,
        Some(vec!["LineA  LineB LineC".to_owned()])
    );
    assert_eq!(
        message_strings(&build_far_with_message(&[b' '; 264]))?,
        None
    );
    assert_eq!(message_strings(&build_far_with_message(&[]))?, None);

    let ult_lines = [
        fixed_chunk::<32>(b"01234567890123456789012345678901", b' '),
        [b' '; 32],
        fixed_chunk::<32>(b"AB\x00CD", b' '),
        fixed_chunk::<32>(b"Hi \x82 \x84 \x01\x09!", b' '),
    ];
    assert_eq!(
        message_strings(&build_ult_with_message(&ult_lines))?,
        Some(vec![
            "01234567890123456789012345678901".to_owned(),
            String::new(),
            "AB CD".to_owned(),
            "Hi \u{e9} \u{e4}   !".to_owned(),
        ])
    );
    assert_eq!(
        message_strings(&build_ult_with_message(&[[b' '; 32], [0_u8; 32]]))?,
        None
    );
    assert_eq!(message_strings(&build_ult_with_message(&[]))?, None);
    Ok(())
}

#[test]
fn non_message_formats_return_none() -> TestResult {
    assert_eq!(message_strings(&build_minimal_xm())?, None);
    assert_eq!(message_strings(&build_minimal_s3m())?, None);
    assert_eq!(message_strings(&build_minimal_stm())?, None);
    assert_eq!(message_strings(&build_minimal_mod())?, None);
    Ok(())
}

#[test]
fn printable_ascii_messages_match_ffprobe_line_for_line() -> TestResult {
    let mut mtm_comment = Vec::new();
    mtm_comment.extend_from_slice(b"012345678901234567890123456789012345678\x00");
    mtm_comment.extend_from_slice(&[b' '; 39]);
    mtm_comment.push(0);
    let mtm_l3 = fixed_chunk::<39>(b"Hello\x00World! ~[]{}", b' ');
    mtm_comment.extend_from_slice(&mtm_l3);
    mtm_comment.push(0);
    mtm_comment.extend_from_slice(b"Tail line");
    let mtm_bytes = build_mtm_with_comment(&mtm_comment);

    let mut msg669 = [b' '; 108];
    put_bytes(&mut msg669, 0, b"Composer 669 Banner Line One 123456!");
    put_bytes(&mut msg669, 72, b"Third\x00Line (printable ASCII 32..126)");
    let six69_bytes = build_669_with_message(&msg669);

    let far_line0: Vec<u8> = (0..132_usize)
        .map(|i| 33 + u8::try_from(i % 94).unwrap_or(0))
        .collect();
    let mut far_msg = Vec::new();
    far_msg.extend_from_slice(&far_line0);
    far_msg.extend_from_slice(&[b' '; 132]);
    far_msg.extend_from_slice(&fixed_chunk::<132>(b"FAR\x00third line!", b' '));
    far_msg.extend_from_slice(b"Partial fourth line");
    let far_bytes = build_far_with_message(&far_msg);

    let ult_lines = [
        fixed_chunk::<32>(b"UltraTracker Line One 0123456789", b' '),
        [b' '; 32],
        fixed_chunk::<32>(b"Mid\x00NUL becomes space", b' '),
        fixed_chunk::<32>(b"Final line !#$%&'()*+,-./:;<=>?@", b' '),
    ];
    let ult_bytes = build_ult_with_message(&ult_lines);

    let cases: [(&str, &[u8]); 4] = [
        ("mtm_ascii", &mtm_bytes),
        ("669_ascii", &six69_bytes),
        ("far_ascii", &far_bytes),
        ("ult_ascii", &ult_bytes),
    ];

    for (tag, bytes) in cases {
        let song = Song::open(bytes)?;
        let engine_lines: Vec<String> = song
            .module()
            .message()
            .ok_or_else(|| format!("{tag}: expected Some(message)"))?
            .iter()
            .map(|s| s.to_string())
            .collect();

        let path = write_temp_module(bytes, tag)?;
        let probe_lines = ffprobe_comment_lines(&path)?;
        let _ = fs::remove_file(&path);
        assert_eq!(
            Some(engine_lines),
            probe_lines,
            "{tag}: engine message lines must match ffprobe comment line for line"
        );
    }
    Ok(())
}

#[test]
fn messages_above_127_read_in_code_page_437_match_ffprobe_line_for_line() -> TestResult {
    let lines: [&[u8]; 3] = [
        b"Tulevaisuuden ryhm\x84 \xdb\xdc\xdf",
        b"\xc9\xcd\xcd\xbb p\x94\x94\xff\xab \xe0\xe1",
        b"\xba K\x84r\x84k\x84r\x84! \xba",
    ];

    let mut mtm_comment = Vec::new();
    for line in lines {
        mtm_comment.extend_from_slice(&fixed_chunk::<39>(line, b' '));
        mtm_comment.push(0);
    }
    let mut msg669 = [b' '; 108];
    for (index, line) in lines.iter().enumerate() {
        put_bytes(&mut msg669, index * 36, line);
    }
    let mut far_msg = Vec::new();
    for line in lines {
        far_msg.extend_from_slice(&fixed_chunk::<132>(line, b' '));
    }
    let ult_lines = lines.map(|line| fixed_chunk::<32>(line, b' '));

    let cases: [(&str, Vec<u8>); 4] = [
        ("mtm_cp437", build_mtm_with_comment(&mtm_comment)),
        ("669_cp437", build_669_with_message(&msg669)),
        ("far_cp437", build_far_with_message(&far_msg)),
        ("ult_cp437", build_ult_with_message(&ult_lines)),
    ];
    let expected = [
        "Tulevaisuuden ryhm\u{e4} \u{2588}\u{2584}\u{2580}",
        "\u{2554}\u{2550}\u{2550}\u{2557} p\u{f6}\u{f6}\u{a0}\u{bd} \u{3b1}\u{df}",
        "\u{2551} K\u{e4}r\u{e4}k\u{e4}r\u{e4}! \u{2551}",
    ];
    for (tag, bytes) in cases {
        let engine_lines: Vec<String> = Song::open(&bytes)?
            .module()
            .message()
            .ok_or_else(|| format!("{tag}: expected Some(message)"))?
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            engine_lines.get(..3),
            Some(&expected.map(str::to_owned)[..]),
            "{tag}: the engine reads code page 437"
        );
        let path = write_temp_module(&bytes, tag)?;
        let probe_lines = ffprobe_comment_lines(&path)?;
        let _ = fs::remove_file(&path);
        assert_eq!(
            Some(engine_lines),
            probe_lines,
            "{tag}: engine message lines must match ffprobe comment line for line"
        );
    }
    Ok(())
}
