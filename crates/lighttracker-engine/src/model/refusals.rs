use core::fmt;

use crate::model::diagnostics::{
    FilePart, InstrumentPart, OldXmVersion, OversizedByteCount, PatternPart,
};
use crate::model::formats::ModuleFormat;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum XmField {
    HeaderSize,
    Channels,
    SongLength,
    Patterns,
    Instruments,
    PatternHeaderSize(PatternPart),
    PatternRows(PatternPart),
    InstrumentHeaderSize(InstrumentPart),
    InstrumentSamples(InstrumentPart),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XmRefusal {
    OldVersion { version: OldXmVersion },
    InvalidHeader { field: XmField },
    Truncated { what: FilePart },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XmError {
    TooLarge { bytes: OversizedByteCount },
    NotXm,
    Refused(XmRefusal),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum S3mField {
    FileType,
    SampleFormat,
    Orders,
    Instruments,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum S3mRefusal {
    InvalidHeader { field: S3mField },
    Truncated { what: FilePart },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum S3mError {
    NotS3m,
    Refused(S3mRefusal),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MtmField {
    Version,
    Orders,
    Rows,
    Channels,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MtmRefusal {
    InvalidHeader { field: MtmField },
    Truncated { what: FilePart },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MtmError {
    NotMtm,
    Refused(MtmRefusal),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StmField {
    Version,
    Patterns,
    GlobalVolume,
    Instruments,
    Orders,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StmRefusal {
    InvalidHeader { field: StmField },
    Truncated { what: FilePart },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StmError {
    NotStm,
    Refused(StmRefusal),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UltField {
    Version,
    Orders,
    Channels,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UltRefusal {
    InvalidHeader { field: UltField },
    Truncated { what: FilePart },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UltError {
    NotUlt,
    Refused(UltRefusal),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Six69Field {
    SampleLength,
    Orders,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Six69Refusal {
    InvalidHeader { field: Six69Field },
    Truncated { what: FilePart },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Six69Error {
    NotSix69,
    Refused(Six69Refusal),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FarField {
    FileType,
    HeaderLength,
    Orders,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FarRefusal {
    InvalidHeader { field: FarField },
    Truncated { what: FilePart },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FarError {
    NotFar,
    Refused(FarRefusal),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModField {
    Orders,
    Samples,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModRefusal {
    InvalidHeader { field: ModField },
    Truncated { what: FilePart },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModError {
    NotMod,
    Refused(ModRefusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItField {
    Instruments,
    Samples,
    Orders,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItRefusal {
    InvalidHeader { field: ItField },
    Truncated { what: FilePart },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItError {
    NotIt,
    Refused(ItRefusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatRefusal {
    Xm(XmRefusal),
    S3m(S3mRefusal),
    Mtm(MtmRefusal),
    Stm(StmRefusal),
    Ult(UltRefusal),
    Far(FarRefusal),
    Mod(ModRefusal),
    Six69(Six69Refusal),
    It(ItRefusal),
}

impl FormatRefusal {
    pub const fn format(self) -> ModuleFormat {
        match self {
            Self::Xm(_) => ModuleFormat::Xm,
            Self::S3m(_) => ModuleFormat::S3m,
            Self::Mtm(_) => ModuleFormat::Mtm,
            Self::Stm(_) => ModuleFormat::Stm,
            Self::Ult(_) => ModuleFormat::Ult,
            Self::Far(_) => ModuleFormat::Far,
            Self::Mod(_) => ModuleFormat::Mod,
            Self::Six69(_) => ModuleFormat::Six69,
            Self::It(_) => ModuleFormat::It,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleError {
    TooLarge { bytes: OversizedByteCount },
    UnknownFormat,
    Refused(FormatRefusal),
}

impl From<XmError> for ModuleError {
    fn from(error: XmError) -> Self {
        match error {
            XmError::TooLarge { bytes } => Self::TooLarge { bytes },
            XmError::NotXm => Self::UnknownFormat,
            XmError::Refused(refusal) => Self::Refused(FormatRefusal::Xm(refusal)),
        }
    }
}

macro_rules! impl_format_error_to_module_error {
    ($(($err:ident, $not_variant:ident, $refusal_variant:ident)),+ $(,)?) => {
        $(
            impl From<$err> for ModuleError {
                fn from(error: $err) -> Self {
                    match error {
                        $err::$not_variant => Self::UnknownFormat,
                        $err::Refused(refusal) => {
                            Self::Refused(FormatRefusal::$refusal_variant(refusal))
                        }
                    }
                }
            }
        )+
    };
}

impl_format_error_to_module_error!(
    (S3mError, NotS3m, S3m),
    (MtmError, NotMtm, Mtm),
    (StmError, NotStm, Stm),
    (UltError, NotUlt, Ult),
    (Six69Error, NotSix69, Six69),
    (FarError, NotFar, Far),
    (ModError, NotMod, Mod),
    (ItError, NotIt, It),
);

macro_rules! impl_debug_display_error {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl fmt::Display for $ty {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    write!(f, "{self:?}")
                }
            }
            impl core::error::Error for $ty {}
        )+
    };
}

impl_debug_display_error!(FormatRefusal, ModuleError);
impl_debug_display_error!(
    XmRefusal, XmError, S3mRefusal, S3mError, MtmRefusal, MtmError
);
impl_debug_display_error!(
    StmRefusal,
    StmError,
    UltRefusal,
    UltError,
    Six69Refusal,
    Six69Error
);
impl_debug_display_error!(
    FarRefusal, FarError, ModRefusal, ModError, ItRefusal, ItError
);
