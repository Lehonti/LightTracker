use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::RangeInclusive;

use lighttracker_wav::{
    DITHER_SEED, WAV_HEADER_BYTES, WAV_MAX_SAMPLE_RATE, WavError, WavStreamWriter,
};

use crate::encoder::{EncodeError, StreamEncoder};
use crate::flac::{FLAC_HEAD_BYTES, FLAC_MAX_SAMPLE_RATE, FlacEncoder};
use crate::flac_subframe::BLOCK;
use crate::mp3::{Mp3Encoder, max_stream_bytes};
use crate::mp3_tables::RATE_PARAMETERS;

// libvorbis supported rates in `ogg.wasm`.
const VORBIS_RATES: RangeInclusive<u32> = 1..=200_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExportFormat {
    Wav,
    Flac,
    Mp3,
    Ogg,
}

impl ExportFormat {
    /// Dialog order, including formats disabled in this build.
    pub const ALL: [Self; 4] = [Self::Wav, Self::Flac, Self::Mp3, Self::Ogg];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
            Self::Ogg => "ogg",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|format| format.key() == key)
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Wav => "WAV",
            Self::Flac => "FLAC",
            Self::Mp3 => "MP3",
            Self::Ogg => "Ogg Vorbis",
        }
    }

    /// Short UI subtitle describing the format trade-off.
    #[must_use]
    pub const fn line(self) -> &'static str {
        match self {
            Self::Wav => "Lossless. The largest file.",
            Self::Flac => "Lossless, about half the size of WAV.",
            Self::Mp3 => "Compressed, at its highest quality. Plays everywhere.",
            Self::Ogg => "Compressed, at its highest quality.",
        }
    }

    #[must_use]
    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Wav => "audio/wav",
            Self::Flac => "audio/flac",
            Self::Mp3 => "audio/mpeg",
            Self::Ogg => "audio/ogg",
        }
    }

    /// Includes leading dot (e.g. `".wav"`).
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Wav => ".wav",
            Self::Flac => ".flac",
            Self::Mp3 => ".mp3",
            Self::Ogg => ".ogg",
        }
    }

    /// `Ogg` requires the `vorbis` feature.
    #[must_use]
    pub const fn is_available(self) -> bool {
        match self {
            Self::Wav | Self::Flac | Self::Mp3 => true,
            Self::Ogg => cfg!(feature = "vorbis"),
        }
    }

    /// Valid rates (Hz): WAV `1..=WAV_MAX_SAMPLE_RATE`, FLAC `1..=1048575`, MP3 `{32000, 44100, 48000}`, Ogg `1..=200000`.
    #[must_use]
    pub fn accepts_rate(self, sample_rate: u32) -> bool {
        match self {
            Self::Wav => (1..=WAV_MAX_SAMPLE_RATE).contains(&sample_rate),
            Self::Flac => (1..=FLAC_MAX_SAMPLE_RATE).contains(&sample_rate),
            Self::Mp3 => RATE_PARAMETERS
                .iter()
                .any(|rate| rate.sample_rate == sample_rate),
            Self::Ogg => VORBIS_RATES.contains(&sample_rate),
        }
    }

    #[must_use]
    pub fn rate_words(self) -> String {
        let span = |rates: RangeInclusive<u32>| format!("{} to {} Hz", rates.start(), rates.end());
        match self {
            Self::Wav => span(1..=WAV_MAX_SAMPLE_RATE),
            Self::Flac => span(1..=FLAC_MAX_SAMPLE_RATE),
            Self::Mp3 => {
                let mut rates: Vec<u32> = RATE_PARAMETERS
                    .iter()
                    .map(|rate| rate.sample_rate)
                    .collect();
                rates.sort_unstable();
                match rates.split_last() {
                    Some((last, [])) => format!("{last} Hz"),
                    Some((last, rest)) => {
                        let rest: Vec<String> = rest.iter().map(|rate| format!("{rate}")).collect();
                        format!("{} or {last} Hz", rest.join(", "))
                    }
                    None => String::new(),
                }
            }
            Self::Ogg => span(VORBIS_RATES),
        }
    }

    /// Upper bound on encoded byte size (exact for WAV; worst-case VERBATIM for FLAC; constant frames for MP3; PCM + 64 KiB for Ogg).
    #[must_use]
    pub fn max_file_bytes(self, frames: u64, sample_rate: u32) -> u64 {
        let bytes = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
        let pcm = frames.saturating_mul(4);
        match self {
            Self::Wav => pcm.saturating_add(bytes(WAV_HEADER_BYTES)),
            Self::Flac => frames
                .div_ceil(bytes(BLOCK))
                .saturating_mul(bytes(4 * BLOCK + 32))
                .saturating_add(bytes(FLAC_HEAD_BYTES)),
            Self::Mp3 => max_stream_bytes(frames, sample_rate),
            Self::Ogg => pcm.saturating_add(65_536),
        }
    }

    /// True if [`StreamEncoder::head_before_body`] is available for non-seekable sinks (WAV with known length, Ogg).
    #[must_use]
    pub const fn writes_head_first(self) -> bool {
        matches!(self, Self::Wav | Self::Ogg)
    }

    /// True for 16-bit TPDF-dithered formats (WAV, FLAC).
    #[must_use]
    pub const fn is_dithered(self) -> bool {
        matches!(self, Self::Wav | Self::Flac)
    }

    #[must_use]
    pub fn available() -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|format| format.is_available())
            .collect()
    }

    /// Creates a stream encoder at `sample_rate` Hz (`expected_frames` enables head-first WAV).
    ///
    /// # Errors
    /// Returns [`EncodeError::InvalidSampleRate`], [`EncodeError::Unavailable`], or an encoder init error.
    pub fn encoder(
        self,
        sample_rate: u32,
        expected_frames: Option<u64>,
    ) -> Result<Box<dyn StreamEncoder>, EncodeError> {
        self.encoder_with_seed(sample_rate, DITHER_SEED, expected_frames)
    }

    /// Like [`Self::encoder`], seeding TPDF dither for WAV/FLAC (ignored by MP3/Ogg).
    ///
    /// # Errors
    /// As [`Self::encoder`], plus [`EncodeError::InvalidSeed`] when `seed == 0` on dithered formats.
    pub fn encoder_with_seed(
        self,
        sample_rate: u32,
        seed: u32,
        expected_frames: Option<u64>,
    ) -> Result<Box<dyn StreamEncoder>, EncodeError> {
        if !self.accepts_rate(sample_rate) {
            return Err(EncodeError::InvalidSampleRate(sample_rate));
        }
        match self {
            Self::Wav => Ok(Box::new(WavEncoder::with_seed(
                sample_rate,
                seed,
                expected_frames,
            )?)),
            Self::Flac => Ok(Box::new(FlacEncoder::with_seed(sample_rate, seed)?)),
            Self::Mp3 => Ok(Box::new(Mp3Encoder::new(sample_rate)?)),
            #[cfg(feature = "vorbis")]
            Self::Ogg => Ok(Box::new(crate::vorbis::VorbisEncoder::new(sample_rate)?)),
            #[cfg(not(feature = "vorbis"))]
            Self::Ogg => Err(EncodeError::Unavailable),
        }
    }
}

#[derive(Debug)]
struct WavEncoder {
    writer: Option<WavStreamWriter>,
}

const fn wav_error(error: WavError) -> EncodeError {
    match error {
        WavError::InvalidSampleRate(rate) => EncodeError::InvalidSampleRate(rate),
        WavError::Quantize(error) => EncodeError::Quantize(error),
        WavError::ChannelLengthMismatch { left, right } => {
            EncodeError::ChannelLengthMismatch { left, right }
        }
        WavError::FrameLimitExceeded { frames, max_frames } => {
            EncodeError::FrameLimitExceeded { frames, max_frames }
        }
        WavError::InvalidSeed(_) => EncodeError::InvalidSeed(0),
        WavError::FrameCountMismatch { .. } => {
            EncodeError::Codec("the stream's length differs from its WAV header")
        }
    }
}

impl WavEncoder {
    fn with_seed(
        sample_rate: u32,
        seed: u32,
        expected_frames: Option<u64>,
    ) -> Result<Self, EncodeError> {
        let writer = WavStreamWriter::new(sample_rate, seed, expected_frames).map_err(wav_error)?;
        Ok(Self {
            writer: Some(writer),
        })
    }
}

impl StreamEncoder for WavEncoder {
    fn head_len(&self) -> usize {
        WAV_HEADER_BYTES
    }

    fn head_before_body(&self) -> Option<Vec<u8>> {
        let writer = self.writer.as_ref()?;
        writer.expected_frames()?;
        writer.header().ok().map(|head| head.to_vec())
    }

    fn write_into(
        &mut self,
        left: &[f32],
        right: &[f32],
        out: &mut Vec<u8>,
    ) -> Result<(), EncodeError> {
        let writer = self.writer.as_mut().ok_or(EncodeError::AlreadyFinished)?;
        writer
            .write_block_into(left, right, out)
            .map(|_| ())
            .map_err(wav_error)
    }

    fn finish_into(&mut self, _out: &mut Vec<u8>) -> Result<Vec<u8>, EncodeError> {
        let writer = self.writer.take().ok_or(EncodeError::AlreadyFinished)?;
        Ok(writer.finish().map_err(wav_error)?.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;
    use alloc::format;

    const PAGE_JOB: &str = include_str!("../../../web/src/lib/export/job.ts");

    fn skip_ws_and_comments(src: &str, pos: &mut usize) -> Result<(), String> {
        let bytes = src.as_bytes();
        loop {
            while bytes.get(*pos).is_some_and(u8::is_ascii_whitespace) {
                *pos += 1;
            }
            if bytes.get(*pos) == Some(&b'/') && bytes.get(*pos + 1) == Some(&b'/') {
                *pos += 2;
                while *pos < bytes.len() && bytes.get(*pos) != Some(&b'\n') {
                    *pos += 1;
                }
                continue;
            }
            if bytes.get(*pos) == Some(&b'/') && bytes.get(*pos + 1) == Some(&b'*') {
                *pos += 2;
                let mut closed = false;
                while *pos + 1 < bytes.len() {
                    if bytes.get(*pos) == Some(&b'*') && bytes.get(*pos + 1) == Some(&b'/') {
                        *pos += 2;
                        closed = true;
                        break;
                    }
                    *pos += 1;
                }
                if !closed {
                    return Err(String::from("unterminated block comment in job.ts"));
                }
                continue;
            }
            return Ok(());
        }
    }

    fn parse_js_string(src: &str, pos: &mut usize) -> Result<String, String> {
        skip_ws_and_comments(src, pos)?;
        let bytes = src.as_bytes();
        let quote = match bytes.get(*pos).copied() {
            Some(q @ (b'\'' | b'"')) => {
                *pos += 1;
                q
            }
            Some(other) => {
                return Err(format!(
                    "expected JS string quote at byte {}, got '{}'",
                    *pos,
                    char::from(other)
                ));
            }
            None => {
                return Err(format!(
                    "expected JS string quote at byte {}, got EOF",
                    *pos
                ));
            }
        };
        let mut out = String::new();
        while let Some(b) = bytes.get(*pos).copied() {
            if b == quote {
                *pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                *pos += 1;
                let esc = bytes
                    .get(*pos)
                    .copied()
                    .ok_or_else(|| String::from("unterminated escape in JS string"))?;
                *pos += 1;
                match esc {
                    b'\\' => out.push('\\'),
                    b'\'' => out.push('\''),
                    b'"' => out.push('"'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    other => out.push(char::from(other)),
                }
                continue;
            }
            let ch = src
                .get(*pos..)
                .and_then(|rest| rest.chars().next())
                .ok_or_else(|| String::from("invalid UTF-8 boundary in JS string"))?;
            out.push(ch);
            *pos += ch.len_utf8();
        }
        Err(String::from("unterminated JS string literal"))
    }

    fn parse_js_ident<'a>(src: &'a str, pos: &mut usize) -> Result<&'a str, String> {
        skip_ws_and_comments(src, pos)?;
        let bytes = src.as_bytes();
        let start = *pos;
        while let Some(b) = bytes.get(*pos).copied() {
            let ok = if *pos == start {
                b.is_ascii_alphabetic() || b == b'_' || b == b'$'
            } else {
                b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
            };
            if ok {
                *pos += 1;
            } else {
                break;
            }
        }
        if *pos == start {
            return Err(format!("expected JS identifier at byte {start}"));
        }
        src.get(start..*pos)
            .ok_or_else(|| format!("invalid identifier slice {start}..{}", *pos))
    }

    fn parse_js_property_key(src: &str, pos: &mut usize) -> Result<String, String> {
        skip_ws_and_comments(src, pos)?;
        match src.as_bytes().get(*pos).copied() {
            Some(b'\'' | b'"') => parse_js_string(src, pos),
            Some(_) => Ok(String::from(parse_js_ident(src, pos)?)),
            None => Err(String::from("unexpected EOF expecting JS property key")),
        }
    }

    fn expect_byte(src: &str, pos: &mut usize, expected: u8) -> Result<(), String> {
        skip_ws_and_comments(src, pos)?;
        match src.as_bytes().get(*pos).copied() {
            Some(b) if b == expected => {
                *pos += 1;
                Ok(())
            }
            Some(other) => Err(format!(
                "expected '{}' at byte {}, got '{}'",
                char::from(expected),
                *pos,
                char::from(other)
            )),
            None => Err(format!(
                "expected '{}' at byte {}, got EOF",
                char::from(expected),
                *pos
            )),
        }
    }

    fn skip_js_value_until_delimiter(src: &str, pos: &mut usize) -> Result<(), String> {
        let mut depth = 0_usize;
        loop {
            skip_ws_and_comments(src, pos)?;
            match src.as_bytes().get(*pos).copied() {
                None => return Err(String::from("unexpected EOF in JS property value")),
                Some(b',' | b'}') if depth == 0 => return Ok(()),
                Some(b'\'' | b'"') => {
                    let _ = parse_js_string(src, pos)?;
                }
                Some(b'(' | b'[' | b'{') => {
                    depth += 1;
                    *pos += 1;
                }
                Some(b')' | b']' | b'}') => {
                    depth = depth
                        .checked_sub(1)
                        .ok_or_else(|| String::from("unbalanced closing bracket in JS value"))?;
                    *pos += 1;
                }
                Some(_) => {
                    let ch = src
                        .get(*pos..)
                        .and_then(|rest| rest.chars().next())
                        .ok_or_else(|| String::from("invalid UTF-8 boundary in JS value"))?;
                    *pos += ch.len_utf8();
                }
            }
        }
    }

    fn find_exported_const_rhs(src: &str, target: &str) -> Result<usize, String> {
        let mut pos = 0_usize;
        while pos < src.len() {
            skip_ws_and_comments(src, &mut pos)?;
            match src.as_bytes().get(pos).copied() {
                None => break,
                Some(b'\'' | b'"') => {
                    let _ = parse_js_string(src, &mut pos)?;
                }
                Some(b) if b.is_ascii_alphabetic() || b == b'_' || b == b'$' => {
                    let word = parse_js_ident(src, &mut pos)?;
                    if word == "export" {
                        let mut probe = pos;
                        if parse_js_ident(src, &mut probe).ok() == Some("const")
                            && parse_js_ident(src, &mut probe).ok() == Some(target)
                        {
                            while probe < src.len() {
                                skip_ws_and_comments(src, &mut probe)?;
                                if src.as_bytes().get(probe).copied() == Some(b'=')
                                    && src.as_bytes().get(probe + 1).copied() != Some(b'>')
                                {
                                    return Ok(probe + 1);
                                }
                                let ch = src
                                    .get(probe..)
                                    .and_then(|rest| rest.chars().next())
                                    .ok_or_else(|| String::from("invalid UTF-8 in const header"))?;
                                probe += ch.len_utf8();
                            }
                            return Err(format!("missing '=' after export const {target}"));
                        }
                    }
                }
                Some(_) => {
                    let ch = src
                        .get(pos..)
                        .and_then(|rest| rest.chars().next())
                        .ok_or_else(|| String::from("invalid UTF-8 boundary in job.ts"))?;
                    pos += ch.len_utf8();
                }
            }
        }
        Err(format!("missing export const {target} in job.ts"))
    }

    fn parse_formats_array(src: &str) -> Result<Vec<String>, String> {
        let mut pos = find_exported_const_rhs(src, "FORMATS")?;
        expect_byte(src, &mut pos, b'[')?;
        let mut out = Vec::new();
        loop {
            skip_ws_and_comments(src, &mut pos)?;
            if src.as_bytes().get(pos).copied() == Some(b']') {
                break;
            }
            out.push(parse_js_string(src, &mut pos)?);
            skip_ws_and_comments(src, &mut pos)?;
            if src.as_bytes().get(pos).copied() == Some(b',') {
                pos += 1;
            } else {
                expect_byte(src, &mut pos, b']')?;
                break;
            }
        }
        Ok(out)
    }

    fn parse_format_table(src: &str) -> Result<BTreeMap<String, BTreeMap<String, String>>, String> {
        let mut pos = find_exported_const_rhs(src, "FORMAT_TABLE")?;
        expect_byte(src, &mut pos, b'{')?;
        let mut table = BTreeMap::new();
        loop {
            skip_ws_and_comments(src, &mut pos)?;
            if src.as_bytes().get(pos).copied() == Some(b'}') {
                break;
            }
            let format_key = parse_js_property_key(src, &mut pos)?;
            expect_byte(src, &mut pos, b':')?;
            expect_byte(src, &mut pos, b'{')?;
            let mut fields = BTreeMap::new();
            loop {
                skip_ws_and_comments(src, &mut pos)?;
                if src.as_bytes().get(pos).copied() == Some(b'}') {
                    pos += 1;
                    break;
                }
                let field_key = parse_js_property_key(src, &mut pos)?;
                expect_byte(src, &mut pos, b':')?;
                skip_ws_and_comments(src, &mut pos)?;
                if matches!(src.as_bytes().get(pos).copied(), Some(b'\'' | b'"')) {
                    let val = parse_js_string(src, &mut pos)?;
                    let _ = fields.insert(field_key, val);
                } else {
                    skip_js_value_until_delimiter(src, &mut pos)?;
                }
                skip_ws_and_comments(src, &mut pos)?;
                if src.as_bytes().get(pos).copied() == Some(b',') {
                    pos += 1;
                } else {
                    expect_byte(src, &mut pos, b'}')?;
                    break;
                }
            }
            let _ = table.insert(format_key, fields);
            skip_ws_and_comments(src, &mut pos)?;
            if src.as_bytes().get(pos).copied() == Some(b',') {
                pos += 1;
            } else {
                expect_byte(src, &mut pos, b'}')?;
                break;
            }
        }
        Ok(table)
    }

    #[test]
    fn every_format_is_worded_and_named_as_the_page_words_it() -> Result<(), String> {
        let page_formats = parse_formats_array(PAGE_JOB)?;
        let expected_keys: Vec<&str> = ExportFormat::ALL
            .iter()
            .map(|format| format.key())
            .collect();
        assert_eq!(
            page_formats.iter().map(String::as_str).collect::<Vec<_>>(),
            expected_keys
        );

        let page_table = parse_format_table(PAGE_JOB)?;
        assert_eq!(page_table.len(), ExportFormat::ALL.len());
        for format in ExportFormat::ALL {
            let key = format.key();
            let row = page_table
                .get(key)
                .ok_or_else(|| format!("missing FORMAT_TABLE row for '{key}'"))?;
            assert_eq!(
                row.get("name").map(String::as_str),
                Some(format.name()),
                "{key} name"
            );
            assert_eq!(
                row.get("line").map(String::as_str),
                Some(format.line()),
                "{key} line"
            );
            assert_eq!(
                row.get("mimeType").map(String::as_str),
                Some(format.mime_type()),
                "{key} mimeType"
            );
            assert_eq!(
                row.get("extension").map(String::as_str),
                Some(format.extension()),
                "{key} extension"
            );
            assert_eq!(ExportFormat::from_key(key), Some(format));
        }
        assert_eq!(ExportFormat::from_key("aiff"), None);
        assert_eq!(
            ExportFormat::available().len(),
            if cfg!(feature = "vorbis") { 4 } else { 3 }
        );
        Ok(())
    }

    #[test]
    fn each_format_accepts_the_rates_it_carries_and_words_them() {
        let cases: [(ExportFormat, &[u32], &[u32], &str); 4] = [
            (
                ExportFormat::Wav,
                &[1, 48_000, WAV_MAX_SAMPLE_RATE],
                &[0, WAV_MAX_SAMPLE_RATE + 1],
                "1 to 1073741823 Hz",
            ),
            (
                ExportFormat::Flac,
                &[1, 48_000, 1_048_575],
                &[0, 1_048_576],
                "1 to 1048575 Hz",
            ),
            (
                ExportFormat::Mp3,
                &[32_000, 44_100, 48_000],
                &[0, 22_050, 47_999, 96_000],
                "32000, 44100 or 48000 Hz",
            ),
            (
                ExportFormat::Ogg,
                &[1, 48_000, 200_000],
                &[0, 200_001],
                "1 to 200000 Hz",
            ),
        ];
        for (format, carried, refused, words) in cases {
            for &rate in carried {
                assert!(format.accepts_rate(rate), "{} {rate}", format.key());
            }
            for &rate in refused {
                assert!(!format.accepts_rate(rate), "{} {rate}", format.key());
                assert!(matches!(
                    format.encoder(rate, None),
                    Err(EncodeError::InvalidSampleRate(r)) if r == rate
                ));
            }
            assert_eq!(format.rate_words(), words);
        }
    }

    #[cfg(feature = "vorbis")]
    #[test]
    fn the_ogg_vorbis_rates_are_the_ones_its_libvorbis_sets_up() {
        for (rate, set_up) in [(1, true), (200_000, true), (200_001, false)] {
            assert_eq!(
                crate::vorbis::VorbisEncoder::new(rate).is_ok(),
                set_up,
                "{rate} Hz"
            );
        }
    }

    fn test_frames() -> (Vec<f32>, Vec<f32>) {
        let left: Vec<f32> = (0..9_000_u16)
            .map(|i| f32::from(i % 200) / 400.0 - 0.25)
            .collect();
        let right = left.iter().map(|sample| -sample * 0.5).collect();
        (left, right)
    }

    fn written(mut encoder: Box<dyn StreamEncoder>) -> Result<(Vec<u8>, Vec<u8>), EncodeError> {
        let (left, right) = test_frames();
        let mut body = Vec::new();
        encoder.write_into(&left, &right, &mut body)?;
        let head = encoder.finish_into(&mut body)?;
        Ok((head, body))
    }

    #[test]
    fn a_seed_moves_the_dither_of_wav_and_flac_alone() -> Result<(), EncodeError> {
        for format in [ExportFormat::Wav, ExportFormat::Flac] {
            assert!(format.is_dithered());
            let page = written(format.encoder(48_000, Some(9_000))?)?;
            let seeded = |seed| written(format.encoder_with_seed(48_000, seed, Some(9_000))?);
            assert_eq!(seeded(DITHER_SEED)?, page);
            assert_ne!(seeded(7)?.1, page.1, "{}", format.key());
            assert!(matches!(
                format.encoder_with_seed(48_000, 0, None),
                Err(EncodeError::InvalidSeed(0))
            ));
        }
        assert!(!ExportFormat::Mp3.is_dithered() && !ExportFormat::Ogg.is_dithered());
        assert_eq!(
            written(ExportFormat::Mp3.encoder_with_seed(48_000, 7, None)?)?,
            written(ExportFormat::Mp3.encoder(48_000, None)?)?
        );
        Ok(())
    }

    #[test]
    fn no_file_outgrows_its_bound_and_a_wav_meets_it() -> Result<(), EncodeError> {
        let mut state = 0x1234_5678_u32;
        let noise: Vec<f32> = (0..20_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                f32::from(u16::try_from(state >> 16).unwrap_or(0)) / 32_768.0 - 1.0
            })
            .collect();
        for format in ExportFormat::available() {
            for rate in [32_000, 48_000] {
                for frames in [1_usize, 4_095, 4_097, 20_000] {
                    let left = noise.get(..frames).unwrap_or_default();
                    let right: Vec<f32> = left.iter().rev().copied().collect();
                    let mut encoder =
                        format.encoder(rate, Some(u64::try_from(frames).unwrap_or(0)))?;
                    let mut body = Vec::new();
                    encoder.write_into(left, &right, &mut body)?;
                    let head = encoder.finish_into(&mut body)?;
                    let size =
                        u64::try_from(head.len().saturating_add(body.len())).unwrap_or(u64::MAX);
                    let bound = format.max_file_bytes(u64::try_from(frames).unwrap_or(0), rate);
                    assert!(
                        size <= bound,
                        "{} {rate} Hz {frames}: {size} > {bound}",
                        format.key()
                    );
                    if format == ExportFormat::Wav {
                        assert_eq!(size, bound);
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_head_is_offered_before_the_body_only_where_it_is_known_then() -> Result<(), EncodeError> {
        let early = |format: ExportFormat, frames| {
            format
                .encoder(48_000, frames)
                .map(|encoder| encoder.head_before_body())
        };
        let wav = written(ExportFormat::Wav.encoder(48_000, Some(9_000))?)?;
        assert_eq!(early(ExportFormat::Wav, Some(9_000))?, Some(wav.0));
        assert_eq!(early(ExportFormat::Wav, None)?, None);
        assert_eq!(early(ExportFormat::Flac, Some(9_000))?, None);
        assert_eq!(early(ExportFormat::Mp3, Some(9_000))?, None);
        if cfg!(feature = "vorbis") {
            assert_eq!(early(ExportFormat::Ogg, Some(9_000))?, Some(Vec::new()));
        }
        for format in ExportFormat::available() {
            assert_eq!(
                format.writes_head_first(),
                early(format, Some(9_000))?.is_some(),
                "{}",
                format.key()
            );
        }
        Ok(())
    }
}
