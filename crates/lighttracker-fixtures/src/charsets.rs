#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Charset {
    Cp437,
    Windows1252,
    /// Amiga ISO 8859-1 with `0x7F` = `▒`, `0xAD` = `–`.
    ProTrackerLatin1,
}

const CP437_HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{00a0}";

const WINDOWS_1252_C1: [Option<char>; 32] = [
    Some('€'),
    None,
    Some('‚'),
    Some('ƒ'),
    Some('„'),
    Some('…'),
    Some('†'),
    Some('‡'),
    Some('ˆ'),
    Some('‰'),
    Some('Š'),
    Some('‹'),
    Some('Œ'),
    None,
    Some('Ž'),
    None,
    None,
    Some('‘'),
    Some('’'),
    Some('“'),
    Some('”'),
    Some('•'),
    Some('–'),
    Some('—'),
    Some('˜'),
    Some('™'),
    Some('š'),
    Some('›'),
    Some('œ'),
    None,
    Some('ž'),
    Some('Ÿ'),
];

/// Returns `None` for control codes and undefined slots.
#[must_use]
pub fn decode_byte(byte: u8, charset: Charset) -> Option<char> {
    if (0x20..=0x7e).contains(&byte) {
        return Some(char::from(byte));
    }
    if byte < 0x20 {
        return None;
    }
    match charset {
        Charset::Cp437 => {
            if byte >= 0x80 {
                CP437_HIGH.chars().nth(usize::from(byte - 0x80))
            } else {
                None
            }
        }
        Charset::Windows1252 => {
            if (0x80..=0x9f).contains(&byte) {
                WINDOWS_1252_C1
                    .get(usize::from(byte - 0x80))
                    .copied()
                    .flatten()
            } else if byte >= 0xa0 {
                Some(char::from(byte))
            } else {
                None
            }
        }
        Charset::ProTrackerLatin1 => {
            if byte == 0x7f {
                Some('▒')
            } else if byte == 0xad {
                Some('–')
            } else if byte >= 0xa0 {
                Some(char::from(byte))
            } else {
                None
            }
        }
    }
}

/// Control codes (`< 0x20`, `0x7F`) pass through; unmappable chars become `'?'`.
#[must_use]
pub fn byte_of(ch: char, charset: Charset) -> u8 {
    let code = u32::from(ch);
    if code < 0x20 || code == 0x7f {
        return u8::try_from(code).unwrap_or(0);
    }
    for byte in 0x20_u8..=0xff {
        if decode_byte(byte, charset) == Some(ch) {
            return byte;
        }
    }
    b'?'
}

/// NUL-padded or truncated to `length` bytes.
#[must_use]
pub fn encode_text(text: &str, length: usize, charset: Charset) -> Vec<u8> {
    let mut out = vec![0_u8; length];
    for (slot, ch) in out.iter_mut().zip(text.chars()) {
        *slot = byte_of(ch, charset);
    }
    out
}

/// Printable characters in byte order `0x20..=0xFF`.
#[must_use]
pub fn printable(charset: Charset) -> Vec<char> {
    (0_u8..=255)
        .filter_map(|byte| decode_byte(byte, charset))
        .collect()
}
