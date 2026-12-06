use alloc::string::String;
use core::fmt;

use crate::convert::u32_to_usize;
use crate::formats::charset::Charset;
use crate::formats::message::field_text;
use crate::model::diagnostics::FilePart;
use crate::model::refusals::{
    FarError, FarRefusal, ItError, ItRefusal, ModError, ModRefusal, MtmError, MtmRefusal, S3mError,
    S3mRefusal, Six69Error, Six69Refusal, StmError, StmRefusal, UltError, UltRefusal, XmError,
    XmRefusal,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Truncated(pub(super) FilePart);

impl fmt::Display for Truncated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "file ends inside {:?}", self.0)
    }
}

impl core::error::Error for Truncated {}

macro_rules! refused_when_truncated {
    ($($error:ident($refusal:ident)),+ $(,)?) => {$(
        impl From<Truncated> for $error {
            fn from(Truncated(what): Truncated) -> Self {
                Self::Refused($refusal::Truncated { what })
            }
        }
    )+};
}

refused_when_truncated!(
    XmError(XmRefusal),
    S3mError(S3mRefusal),
    MtmError(MtmRefusal),
    StmError(StmRefusal),
    UltError(UltRefusal),
    Six69Error(Six69Refusal),
    FarError(FarRefusal),
    ModError(ModRefusal),
    ItError(ItRefusal),
);

#[derive(Debug, Clone)]
pub(super) struct ByteReader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> ByteReader<'a> {
    #[must_use]
    pub(super) const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    #[must_use]
    pub(super) const fn at(&self) -> usize {
        self.at
    }

    #[must_use]
    pub(super) const fn left(&self) -> usize {
        self.bytes.len().saturating_sub(self.at)
    }

    pub(super) const fn need(&self, count: usize, what: FilePart) -> Result<(), Truncated> {
        if count > self.left() {
            Err(Truncated(what))
        } else {
            Ok(())
        }
    }

    pub(super) fn take_exact(
        &mut self,
        count: usize,
        what: FilePart,
    ) -> Result<&'a [u8], Truncated> {
        self.need(count, what)?;
        let end = self.at.checked_add(count).ok_or(Truncated(what))?;
        let slice = self.bytes.get(self.at..end).ok_or(Truncated(what))?;
        self.at = end;
        Ok(slice)
    }

    pub(super) fn skip(&mut self, count: usize, what: FilePart) -> Result<(), Truncated> {
        let _ = self.take_exact(count, what)?;
        Ok(())
    }

    pub(super) const fn skip_to(&mut self, offset: usize, what: FilePart) -> Result<(), Truncated> {
        if offset < self.at || offset > self.bytes.len() {
            Err(Truncated(what))
        } else {
            self.at = offset;
            Ok(())
        }
    }

    pub(super) fn skip_to_u64(&mut self, offset: u64, what: FilePart) -> Result<(), Truncated> {
        let target = usize::try_from(offset).map_err(|_| Truncated(what))?;
        self.skip_to(target, what)
    }

    pub(super) fn u8(&mut self, what: FilePart) -> Result<u8, Truncated> {
        self.take_exact(1, what)?
            .first()
            .copied()
            .ok_or(Truncated(what))
    }

    pub(super) fn i8(&mut self, what: FilePart) -> Result<i8, Truncated> {
        Ok(i8::from_le_bytes([self.u8(what)?]))
    }

    pub(super) fn u16(&mut self, what: FilePart) -> Result<u16, Truncated> {
        let bytes: [u8; 2] = self
            .take_exact(2, what)?
            .try_into()
            .map_err(|_| Truncated(what))?;
        Ok(u16::from_le_bytes(bytes))
    }

    pub(super) fn u32(&mut self, what: FilePart) -> Result<u32, Truncated> {
        let bytes: [u8; 4] = self
            .take_exact(4, what)?
            .try_into()
            .map_err(|_| Truncated(what))?;
        Ok(u32::from_le_bytes(bytes))
    }

    pub(super) fn text(
        &mut self,
        length: usize,
        what: FilePart,
        charset: Charset,
    ) -> Result<String, Truncated> {
        Ok(field_text(self.take_exact(length, what)?, charset))
    }

    #[must_use]
    pub(super) fn take_up_to_u32(&mut self, count: u32) -> &'a [u8] {
        self.take_up_to(u32_to_usize(count))
    }

    #[must_use]
    pub(super) fn take_up_to_u64(&mut self, count: u64) -> &'a [u8] {
        let bounded = usize::try_from(count).unwrap_or(usize::MAX);
        self.take_up_to(bounded)
    }

    #[must_use]
    pub(super) fn take_up_to(&mut self, count: usize) -> &'a [u8] {
        let taken = count.min(self.left());
        let end = self.at.saturating_add(taken);
        let slice = self.bytes.get(self.at..end).unwrap_or(&[]);
        self.at = end;
        slice
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;
    use core::num::NonZeroU8;

    use super::{ByteReader, Truncated};
    use crate::formats::charset::Charset;
    use crate::model::diagnostics::{
        FilePart, InstrumentPart, PatternPart, SampleIndex, SamplePart,
    };

    #[test]
    fn integers_are_little_endian_and_signed_where_asked() -> Result<(), Truncated> {
        let mut reader = ByteReader::new(&[0xff, 0x80, 0x34, 0x12, 0x78, 0x56, 0x34, 0x12]);
        assert_eq!(reader.u8(FilePart::Header)?, 255);
        assert_eq!(reader.i8(FilePart::Header)?, -128);
        assert_eq!(reader.u16(FilePart::Header)?, 0x1234);
        assert_eq!(reader.u32(FilePart::Header)?, 0x1234_5678);
        assert_eq!(reader.at(), 8);
        assert_eq!(reader.left(), 0);
        Ok(())
    }

    #[test]
    fn read_past_end_returns_truncated_naming_part_and_does_not_move() -> Result<(), Truncated> {
        let inst1 = InstrumentPart(NonZeroU8::MIN);
        let inst2 = InstrumentPart(NonZeroU8::MIN.saturating_add(1));
        let smp2 = SampleIndex::new(2).unwrap_or(SampleIndex::ONE);
        let mut reader = ByteReader::new(&[1, 2, 3]);
        reader.skip(2, FilePart::Header)?;
        let err_order = Truncated(FilePart::OrderTable);
        assert_eq!(reader.u16(FilePart::OrderTable), Err(err_order));
        assert_eq!(format!("{err_order}"), "file ends inside OrderTable");
        assert_eq!(
            reader.u32(FilePart::Pattern(PatternPart(3))),
            Err(Truncated(FilePart::Pattern(PatternPart(3))))
        );
        assert_eq!(
            reader.text(2, FilePart::Instrument(inst2), Charset::Cp437),
            Err(Truncated(FilePart::Instrument(inst2)))
        );
        assert_eq!(
            reader.skip(2, FilePart::Instrument(inst1)),
            Err(Truncated(FilePart::Instrument(inst1)))
        );
        assert_eq!(
            reader.need(
                2,
                FilePart::Sample(SamplePart {
                    instrument: inst1,
                    sample: smp2,
                })
            ),
            Err(Truncated(FilePart::Sample(SamplePart {
                instrument: inst1,
                sample: smp2,
            })))
        );
        assert_eq!(reader.at(), 2);
        assert_eq!(reader.u8(FilePart::Header)?, 3);
        Ok(())
    }

    #[test]
    fn text_cuts_at_nul_reads_its_character_set_and_trims_its_blanks() -> Result<(), Truncated> {
        let mut r0 = ByteReader::new(&[
            0x41, 0x07, 0x42, 0x82, 0x7f, 0x43, 0xff, 0x20, 0x00, 0x44, 0x45,
        ]);
        assert_eq!(
            r0.text(10, FilePart::Header, Charset::Cp437)?,
            "A B\u{e9} C"
        );
        assert_eq!(r0.at(), 10);
        assert_eq!(r0.text(1, FilePart::Header, Charset::Cp437)?, "E");

        let sets = [
            Charset::Cp437,
            Charset::Windows1252,
            Charset::ProTrackerLatin1,
        ];
        for code in 0_u8..=255_u8 {
            for charset in sets {
                let expected = if code == 0 {
                    String::new()
                } else {
                    format!("{}Z", charset.char_of(code))
                };
                let actual = ByteReader::new(&[code, b'Z']).text(2, FilePart::Header, charset)?;
                assert_eq!(actual, expected, "byte {code} in {charset:?}");
            }
        }
        let landmarks: [u8; 10] = [0, 1, 31, 32, 126, 127, 0x84, 159, 160, 255];
        let shown = |charset: Charset| -> Result<Vec<String>, Truncated> {
            landmarks
                .iter()
                .map(|&code| ByteReader::new(&[code, b'Z']).text(2, FilePart::Header, charset))
                .collect()
        };
        assert_eq!(
            shown(Charset::Cp437)?,
            [
                "", " Z", " Z", " Z", "~Z", " Z", "\u{e4}Z", "\u{192}Z", "\u{e1}Z", "\u{a0}Z"
            ]
        );
        assert_eq!(
            shown(Charset::Windows1252)?,
            [
                "",
                " Z",
                " Z",
                " Z",
                "~Z",
                " Z",
                "\u{201e}Z",
                "\u{178}Z",
                "\u{a0}Z",
                "\u{ff}Z"
            ]
        );
        assert_eq!(
            shown(Charset::ProTrackerLatin1)?,
            [
                "",
                " Z",
                " Z",
                " Z",
                "~Z",
                "\u{2592}Z",
                " Z",
                " Z",
                "\u{a0}Z",
                "\u{ff}Z"
            ]
        );
        Ok(())
    }

    #[test]
    fn skip_to_take_up_to_and_subslice_views_hold() -> Result<(), Truncated> {
        let mut reader = ByteReader::new(&[1, 2, 3, 4]);
        reader.skip_to(2, FilePart::Header)?;
        reader.skip_to(2, FilePart::Header)?;
        assert_eq!(
            reader.skip_to(1, FilePart::Pattern(PatternPart(0))),
            Err(Truncated(FilePart::Pattern(PatternPart(0))))
        );
        assert_eq!(
            reader.skip_to(5, FilePart::Pattern(PatternPart(1))),
            Err(Truncated(FilePart::Pattern(PatternPart(1))))
        );
        assert_eq!(
            reader.skip_to_u64(u64::from(u32::MAX) + 10, FilePart::Header),
            Err(Truncated(FilePart::Header))
        );
        reader.skip_to(4, FilePart::Header)?;
        assert_eq!(reader.left(), 0);

        let mut win_reader = ByteReader::new(&[7, 0x01, 0x02, 0x03]);
        win_reader.skip(1, FilePart::Header)?;
        assert_eq!(win_reader.take_up_to(2), &[0x01, 0x02]);
        assert_eq!(win_reader.take_up_to(5), &[0x03]);
        assert_eq!(win_reader.left(), 0);
        assert!(win_reader.take_up_to(1).is_empty());

        let buffer = [9_u8, 9, 0x01, 0x02, 9];
        let sub = buffer.get(2..4).unwrap_or(&[]);
        let mut sub_reader = ByteReader::new(sub);
        assert_eq!(sub_reader.u16(FilePart::Header)?, 0x0201);
        let inst1 = InstrumentPart(NonZeroU8::MIN);
        assert_eq!(
            sub_reader.u8(FilePart::Instrument(inst1)),
            Err(Truncated(FilePart::Instrument(inst1)))
        );
        assert_eq!(ByteReader::new(sub).take_up_to(9), &[0x01, 0x02]);
        Ok(())
    }
}
