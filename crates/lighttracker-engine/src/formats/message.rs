use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::formats::charset::Charset;

// Fixed-width records (MTM/669/FAR/ULT): chunks of chunk_stride, first text_width bytes; mid-line NUL becomes space.
#[must_use]
pub(super) fn decode_fixed_lines(
    raw: &[u8],
    chunk_stride: usize,
    text_width: usize,
    charset: Charset,
) -> Option<Box<[Box<str>]>> {
    if raw.is_empty() || chunk_stride == 0 || text_width == 0 {
        return None;
    }
    let lines: Vec<Box<str>> = raw
        .chunks(chunk_stride)
        .map(|chunk| {
            line_of(
                chunk.get(..chunk.len().min(text_width)).unwrap_or(&[]),
                charset,
            )
        })
        .collect();
    lines
        .iter()
        .any(|line| !line.is_empty())
        .then(|| lines.into_boxed_slice())
}

// IT CR/LF/CRLF-delimited text; drops trailing blank lines.
#[must_use]
pub(super) fn decode_text_lines(raw: &[u8], charset: Charset) -> Option<Box<[Box<str>]>> {
    let mut lines = Vec::new();
    let mut start = 0_usize;
    let mut at = 0_usize;
    while let Some(&byte) = raw.get(at) {
        if byte == b'\r' || byte == b'\n' {
            lines.push(line_of(raw.get(start..at).unwrap_or(&[]), charset));
            let pair = byte == b'\r' && raw.get(at.saturating_add(1)) == Some(&b'\n');
            at = at.saturating_add(if pair { 2 } else { 1 });
            start = at;
        } else {
            at = at.saturating_add(1);
        }
    }
    lines.push(line_of(raw.get(start..).unwrap_or(&[]), charset));
    let written = lines.iter().rposition(|line| !line.is_empty())?;
    lines.truncate(written.saturating_add(1));
    Some(lines.into_boxed_slice())
}

pub(super) fn field_text(field: &[u8], charset: Charset) -> String {
    let until_nul = field.split(|&b| b == 0).next().unwrap_or_default();
    String::from(line_of(until_nul, charset))
}

// Does not stop at NUL: IT displays NULs as spaces and authors write past them.
pub(super) fn line_of(field: &[u8], charset: Charset) -> Box<str> {
    let trimmed_len = field
        .iter()
        .rposition(|&byte| !charset.is_blank(byte))
        .map_or(0, |idx| idx.saturating_add(1));
    let kept = field.get(..trimmed_len).unwrap_or(&[]);
    let line: String = kept.iter().map(|&byte| charset.char_of(byte)).collect();
    line.into_boxed_str()
}

#[cfg(test)]
mod tests {
    use super::{decode_fixed_lines, decode_text_lines, line_of};
    use crate::formats::charset::Charset::{Cp437, ProTrackerLatin1, Windows1252};

    #[test]
    fn decode_fixed_lines_handles_mtm_669_far_ult_nul_controls_and_all_blank() {
        assert!(decode_fixed_lines(&[], 40, 39, Cp437).is_none());
        assert!(decode_fixed_lines(&[b' '; 80], 40, 39, Cp437).is_none());
        assert!(decode_fixed_lines(&[0_u8; 80], 40, 39, Cp437).is_none());
        assert!(decode_fixed_lines(&[0x01, 0x7f, 0xff, 0x20, 0x00], 5, 5, Cp437).is_none());
        assert!(
            decode_fixed_lines(&[0x80], 1, 1, Cp437).is_some(),
            "code page 437's 0x80 is a letter"
        );

        let mut mtm = [b' '; 45];
        for (i, slot) in mtm.iter_mut().take(40).enumerate() {
            *slot = b'0' + u8::try_from(i % 10).unwrap_or(0);
        }
        if let Some(tail) = mtm.get_mut(40..45) {
            tail.copy_from_slice(b"TAIL!");
        }
        let lines = decode_fixed_lines(&mtm, 40, 39, Cp437).unwrap_or_else(|| unreachable!());
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines.first().map(AsRef::as_ref),
            Some("012345678901234567890123456789012345678")
        );
        assert_eq!(lines.get(1).map(AsRef::as_ref), Some("TAIL!"));

        let mut raw = [b' '; 96];
        if let Some(dst) = raw.get_mut(0..5) {
            dst.copy_from_slice(b"AB\0CD");
        }
        if let Some(dst) = raw.get_mut(64..74) {
            dst.copy_from_slice(&[b'H', b'i', b' ', 0x82, b' ', 0x84, b' ', 0x01, 0x09, b'!']);
        }
        let ult = decode_fixed_lines(&raw, 32, 32, Cp437).unwrap_or_else(|| unreachable!());
        assert_eq!(ult.len(), 3);
        assert_eq!(ult.first().map(AsRef::as_ref), Some("AB CD"));
        assert_eq!(ult.get(1).map(AsRef::as_ref), Some(""));
        assert_eq!(ult.get(2).map(AsRef::as_ref), Some("Hi \u{e9} \u{e4}   !"));

        let far = decode_fixed_lines(b"LineA\r\nLineB\nLineC", 132, 132, Cp437)
            .unwrap_or_else(|| unreachable!());
        assert_eq!(far.len(), 1);
        assert_eq!(far.first().map(AsRef::as_ref), Some("LineA  LineB LineC"));
    }

    #[test]
    fn a_line_reads_in_its_trackers_character_set_and_drops_its_blanks_at_the_end() {
        let field = [b'p', 0x84, 0x84, b's', 0xff, b' ', 0xff, 0];
        assert_eq!(&*line_of(&field, Cp437), "p\u{e4}\u{e4}s");
        assert_eq!(
            &*line_of(&field, Windows1252),
            "p\u{201e}\u{201e}s\u{ff} \u{ff}"
        );
        assert_eq!(&*line_of(&field, ProTrackerLatin1), "p  s\u{ff} \u{ff}");
        assert_eq!(&*line_of(&[b'a', 0x7f], ProTrackerLatin1), "a\u{2592}");
        assert_eq!(&*line_of(&[b'a', 0x7f], Cp437), "a");
        let message = decode_text_lines(b"\xdb\xdc\xdf\rTulevaisuuden ryhm\x84\r", Cp437);
        assert_eq!(
            message.as_deref().map(|lines| lines
                .iter()
                .map(AsRef::as_ref)
                .collect::<alloc::vec::Vec<&str>>()),
            Some(alloc::vec![
                "\u{2588}\u{2584}\u{2580}",
                "Tulevaisuuden ryhm\u{e4}"
            ])
        );
    }
}
