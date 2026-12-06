#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Charset {
    Cp437,
    Windows1252,
    ProTrackerLatin1,
}

// CP437 0x80..=0xFF (0xFF is U+00A0 no-break space).
const CP437_HIGH: [char; 128] = [
    '\u{c7}', '\u{fc}', '\u{e9}', '\u{e2}', '\u{e4}', '\u{e0}', '\u{e5}', '\u{e7}', '\u{ea}',
    '\u{eb}', '\u{e8}', '\u{ef}', '\u{ee}', '\u{ec}', '\u{c4}', '\u{c5}', '\u{c9}', '\u{e6}',
    '\u{c6}', '\u{f4}', '\u{f6}', '\u{f2}', '\u{fb}', '\u{f9}', '\u{ff}', '\u{d6}', '\u{dc}',
    '\u{a2}', '\u{a3}', '\u{a5}', '\u{20a7}', '\u{192}', '\u{e1}', '\u{ed}', '\u{f3}', '\u{fa}',
    '\u{f1}', '\u{d1}', '\u{aa}', '\u{ba}', '\u{bf}', '\u{2310}', '\u{ac}', '\u{bd}', '\u{bc}',
    '\u{a1}', '\u{ab}', '\u{bb}', '\u{2591}', '\u{2592}', '\u{2593}', '\u{2502}', '\u{2524}',
    '\u{2561}', '\u{2562}', '\u{2556}', '\u{2555}', '\u{2563}', '\u{2551}', '\u{2557}', '\u{255d}',
    '\u{255c}', '\u{255b}', '\u{2510}', '\u{2514}', '\u{2534}', '\u{252c}', '\u{251c}', '\u{2500}',
    '\u{253c}', '\u{255e}', '\u{255f}', '\u{255a}', '\u{2554}', '\u{2569}', '\u{2566}', '\u{2560}',
    '\u{2550}', '\u{256c}', '\u{2567}', '\u{2568}', '\u{2564}', '\u{2565}', '\u{2559}', '\u{2558}',
    '\u{2552}', '\u{2553}', '\u{256b}', '\u{256a}', '\u{2518}', '\u{250c}', '\u{2588}', '\u{2584}',
    '\u{258c}', '\u{2590}', '\u{2580}', '\u{3b1}', '\u{df}', '\u{393}', '\u{3c0}', '\u{3a3}',
    '\u{3c3}', '\u{b5}', '\u{3c4}', '\u{3a6}', '\u{398}', '\u{3a9}', '\u{3b4}', '\u{221e}',
    '\u{3c6}', '\u{3b5}', '\u{2229}', '\u{2261}', '\u{b1}', '\u{2265}', '\u{2264}', '\u{2320}',
    '\u{2321}', '\u{f7}', '\u{2248}', '\u{b0}', '\u{2219}', '\u{b7}', '\u{221a}', '\u{207f}',
    '\u{b2}', '\u{25a0}', '\u{a0}',
];

// Windows-1252 0x80..=0x9F (5 undefined bytes map to space).
const WINDOWS_1252_C1: [char; 32] = [
    '\u{20ac}', ' ', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', ' ', '\u{17d}', ' ', ' ', '\u{2018}',
    '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}', '\u{2dc}', '\u{2122}',
    '\u{161}', '\u{203a}', '\u{153}', ' ', '\u{17e}', '\u{178}',
];

// ProTracker overrides: 0x7F -> shaded block, 0xAD -> en-dash (not ISO 8859-1 soft hyphen).
const PROTRACKER_DEL: char = '\u{2592}';
const PROTRACKER_HYPHEN: char = '\u{2013}';

impl Charset {
    // Control codes and unmapped bytes become space.
    pub(super) fn char_of(self, byte: u8) -> char {
        if (0x20..=0x7e).contains(&byte) {
            return char::from(byte);
        }
        match self {
            Self::Cp437 => byte
                .checked_sub(0x80)
                .and_then(|high| CP437_HIGH.get(usize::from(high)).copied())
                .unwrap_or(' '),
            Self::Windows1252 => match byte {
                0x80..=0x9f => WINDOWS_1252_C1
                    .get(usize::from(byte - 0x80))
                    .copied()
                    .unwrap_or(' '),
                0xa0..=0xff => char::from(byte),
                _ => ' ',
            },
            Self::ProTrackerLatin1 => match byte {
                0x7f => PROTRACKER_DEL,
                0xad => PROTRACKER_HYPHEN,
                0xa0..=0xff => char::from(byte),
                _ => ' ',
            },
        }
    }

    pub(super) fn is_blank(self, byte: u8) -> bool {
        matches!(self.char_of(byte), ' ' | '\u{a0}')
    }
}

#[cfg(test)]
mod tests {
    use super::Charset;

    #[test]
    fn code_page_437_reads_its_letters_graphics_and_no_break_space() {
        let read = |bytes: &[u8]| -> alloc::string::String {
            bytes
                .iter()
                .map(|&byte| Charset::Cp437.char_of(byte))
                .collect()
        };
        assert_eq!(
            read(b"K\x84r\x84k\x84r\x84!"),
            "K\u{e4}r\u{e4}k\u{e4}r\u{e4}!"
        );
        assert_eq!(
            read(&[0xdb, 0xdc, 0xdf, 0xc4, 0xcd]),
            "\u{2588}\u{2584}\u{2580}\u{2500}\u{2550}"
        );
        assert_eq!(
            read(&[0x80, 0x9f, 0xa0, 0xe1, 0xfe, 0xff]),
            "\u{c7}\u{192}\u{e1}\u{df}\u{25a0}\u{a0}"
        );
        assert_eq!(read(&[0x00, 0x01, 0x1f, 0x7f]), "    ");
        assert!(Charset::Cp437.is_blank(0xff) && Charset::Cp437.is_blank(0x7f));
        assert!(!Charset::Cp437.is_blank(0xa0) && !Charset::Cp437.is_blank(0x84));
    }

    #[test]
    fn windows_1252_reads_its_punctuation_and_latin_1_above_it() {
        let read = |bytes: &[u8]| -> alloc::string::String {
            bytes
                .iter()
                .map(|&byte| Charset::Windows1252.char_of(byte))
                .collect()
        };
        assert_eq!(
            read(&[0x80, 0x85, 0x93, 0x94, 0x99]),
            "\u{20ac}\u{2026}\u{201c}\u{201d}\u{2122}"
        );
        assert_eq!(read(&[0x81, 0x8d, 0x8f, 0x90, 0x9d]), "     ");
        assert_eq!(read(&[0xe4, 0xe9, 0xff]), "\u{e4}\u{e9}\u{ff}");
        for byte in [0x81, 0x8d, 0x8f, 0x90, 0x9d, 0xa0, 0x7f] {
            assert!(Charset::Windows1252.is_blank(byte), "{byte:#x}");
        }
        assert!(!Charset::Windows1252.is_blank(0x80) && !Charset::Windows1252.is_blank(0xff));
    }

    #[test]
    fn the_protracker_set_is_latin_1_with_its_block_and_dash() {
        let read = |bytes: &[u8]| -> alloc::string::String {
            bytes
                .iter()
                .map(|&byte| Charset::ProTrackerLatin1.char_of(byte))
                .collect()
        };
        assert_eq!(
            read(&[0x7f, 0xad, 0xe9, 0xff]),
            "\u{2592}\u{2013}\u{e9}\u{ff}"
        );
        assert_eq!(read(&[0x80, 0x9f]), "  ");
        assert!(
            Charset::ProTrackerLatin1.is_blank(0xa0) && Charset::ProTrackerLatin1.is_blank(0x80)
        );
        assert!(
            !Charset::ProTrackerLatin1.is_blank(0x7f) && !Charset::ProTrackerLatin1.is_blank(0xa1)
        );
    }
}
