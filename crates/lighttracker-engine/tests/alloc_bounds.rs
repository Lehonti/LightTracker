#[cfg(feature = "test-api")]
mod suite {
    use std::collections::BTreeSet;
    use std::fs;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;

    use cap::Cap;
    use lighttracker_engine::{
        FarError, FarField, FarRefusal, FilePart, FormatRefusal, ItError, ItField, ItRefusal,
        MODULE_MAX_BYTES, ModError, ModField, ModRefusal, ModuleError, ModuleFormat, MtmError,
        MtmField, MtmRefusal, ParseWarning, Parsed, S3mError, S3mField, S3mRefusal, Six69Error,
        Six69Field, Six69Refusal, StmError, StmField, StmRefusal, UltError, UltField, UltRefusal,
        XmError, XmField, XmRefusal, format_of, parse_far, parse_it, parse_mod, parse_module,
        parse_mtm, parse_s3m, parse_six69, parse_stm, parse_ult, parse_xm,
    };

    const XM_MAGIC: &str = "Extended Module: ";
    const S3M_SIGNATURE: &[u8; 4] = b"SCRM";
    const S3M_SIGNATURE_AT: usize = 44;
    const FAR_SIGNATURE: &[u8; 4] = b"FAR\xfe";
    const SIX69_MAGIC: &[u8; 2] = b"if";
    const MTM_SIGNATURE: &[u8; 3] = b"MTM";
    const MOD_SIGNATURE: &[u8; 4] = b"M.K.";
    const MOD_SIGNATURE_AT: usize = 1080;
    const STM_TRACKER: &[u8; 8] = b"!Scream!";
    const ULT_SIGNATURE: &[u8; 14] = b"MAS_UTrack_V00";
    const IT_SIGNATURE: &[u8; 4] = b"IMPM";

    #[global_allocator]
    static ALLOCATOR: Cap<std::alloc::System> = Cap::new(std::alloc::System, usize::MAX);

    // XM: 9 B empty pattern -> 40,960 B (4,551 B/B); constant <= 128 empty instruments + 212 B buf + warnings (< 64 KiB).
    const K_XM: usize = 4_608;
    const C_XM: usize = 65_536;

    // S3M: 2 B zero/EOF parapointer -> 10,240 B (5,120 B/B); constant headers/reachability/warnings (< 64 KiB).
    const K_S3M: usize = 5_248;
    const C_S3M: usize = 65_536;

    // FAR: 2 B patternSizes=65,535 at EOF -> 81,840 B (40,920 B/B); constant 16 KiB scratch + <= 63 gap instruments (< 64 KiB).
    const K_FAR: usize = 42_000;
    const C_FAR: usize = 65_536;

    // 669: 1,536 B pattern -> <= 2,560 B and 8-bit PCM -> 4 B/B; constant <= 64 headers + 512 B scratch (< 64 KiB).
    const K_SIX69: usize = 8;
    const C_SIX69: usize = 65_536;

    // MTM: 64 B track table -> <= 10,240 B (160 B/B); constant <= 63 empty instruments + reachability (< 64 KiB).
    const K_MTM: usize = 256;
    const C_MTM: usize = 65_536;

    // MOD: 1,024 B pattern -> 1,280 B and 8-bit PCM -> 4 B/B; constant 31 headers/samples (< 64 KiB).
    const K_MOD: usize = 8;
    const C_MOD: usize = 65_536;

    // STM: 31 overlapping data_at (124 B/B); constant <= 64 EOF patterns (81,920 B) + 31 instruments (< 128 KiB).
    const K_STM: usize = 160;
    const C_STM: usize = 131_072;

    // ULT: PCM <= 4 B/B; constant <= 256x32x64 EOF flat RLE + Pattern.cells (~6.5 MiB) + <= 255 instruments (< 7 MiB).
    const K_ULT: usize = 8;
    const C_ULT: usize = 7_340_032;

    // IT: <= 8 frames/byte * 6 B decode peak (48 B/B); constant <= 200x1023x64x5 patterns (65.5 MB) + 255 instruments (< 72 MiB).
    const K_IT: usize = 64;
    const C_IT: usize = 75_497_472;

    const RNG_SEED: u64 = 0x2026_1119_0205_cafe;
    const ARBITRARY_RUNS: usize = 100_000;
    const LARGE_FILE_THRESHOLD: usize = 65_536;
    const LARGE_TRUNCATION_SAMPLES: usize = 1_000;
    const SINGLE_BYTE_MUTATIONS: usize = 1_000;
    const SPLICE_RUNS: usize = 200;

    #[derive(Debug, Clone)]
    struct SplitMix64 {
        state: u64,
    }

    impl SplitMix64 {
        const fn new(seed: u64) -> Self {
            Self { state: seed }
        }

        fn next_u64(&mut self) -> u64 {
            self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }

        fn next_bounded(&mut self, upper_exclusive: usize) -> usize {
            if upper_exclusive <= 1 {
                return 0;
            }
            let rem = self.next_u64() % u64::try_from(upper_exclusive).unwrap_or(u64::MAX);
            usize::try_from(rem).unwrap_or(0)
        }

        fn next_u8(&mut self) -> u8 {
            u8::try_from(self.next_u64() & 0xff).unwrap_or(0)
        }
    }

    #[derive(Debug, Default)]
    struct FormatRunStats {
        total_calls: usize,
        recognized: usize,
        parsed: usize,
        refused: usize,
        unrecognized: usize,
        peak_alloc: usize,
        peak_len: usize,
        refusal_tags: BTreeSet<&'static str>,
        warning_tags: BTreeSet<&'static str>,
        mirror_module: bool,
        module_refusal_tags: BTreeSet<&'static str>,
        module_warning_tags: BTreeSet<&'static str>,
    }

    const fn file_part_trunc_tag(what: FilePart) -> &'static str {
        match what {
            FilePart::Header => "truncated:header",
            FilePart::OrderTable => "truncated:orderTable",
            FilePart::Pattern(_) => "truncated:pattern",
            FilePart::Instrument(_) => "truncated:instrument",
            FilePart::Sample(_) => "truncated:sample",
            FilePart::Track(_) => "truncated:track",
        }
    }

    fn warning_tag(warning: ParseWarning) -> &'static str {
        match warning {
            ParseWarning::Truncated { .. } => "truncated",
            ParseWarning::ShortHeader { .. } => "shortHeader",
            ParseWarning::OrderOutOfRange { .. } => "orderOutOfRange",
            ParseWarning::RestartOutOfRange { .. } => "restartOutOfRange",
            ParseWarning::SpeedOutOfRange { .. } => "speedOutOfRange",
            ParseWarning::TempoOutOfRange { .. } => "tempoOutOfRange",
            ParseWarning::GlobalVolumeOutOfRange { .. } => "globalVolumeOutOfRange",
            ParseWarning::KeymapOutOfRange { .. } => "keymapOutOfRange",
            ParseWarning::VibratoTypeOutOfRange { .. } => "vibratoTypeOutOfRange",
            ParseWarning::EnvelopePointsOutOfRange { .. } => "envelopePointsOutOfRange",
            ParseWarning::EnvelopeValueOutOfRange { .. } => "envelopeValueOutOfRange",
            ParseWarning::EnvelopeSustainOutOfRange { .. } => "envelopeSustainOutOfRange",
            ParseWarning::EnvelopeLoopOutOfRange { .. } => "envelopeLoopOutOfRange",
            ParseWarning::SampleVolumeOutOfRange { .. } => "sampleVolumeOutOfRange",
            ParseWarning::SampleLoopOutOfRange { .. } => "sampleLoopOutOfRange",
            ParseWarning::SampleRateOutOfRange { .. } => "sampleRateOutOfRange",
            ParseWarning::SamplePacked { .. } => "samplePacked",
            ParseWarning::OplSilent { .. } => "oplSilent",
            ParseWarning::NoteOutOfRange { .. } => "noteOutOfRange",
            ParseWarning::NotePastModRange { .. } => "notePastModRange",
            ParseWarning::VolumeOutOfRange { .. } => "volumeOutOfRange",
            ParseWarning::EffectNotPlayed { .. } => "effectNotPlayed",
            ParseWarning::VolumeNotPlayed { .. } => "volumeNotPlayed",
            ParseWarning::ImpulseValueOutOfRange { .. } => "impulseValueOutOfRange",
            ParseWarning::EnvelopeLoopCut { .. } => "envelopeLoopCut",
            ParseWarning::SampleCountOutOfRange { .. } => "sampleCountOutOfRange",
            ParseWarning::PatternRowsOutOfRange { .. } => "patternRowsOutOfRange",
            ParseWarning::PatternRowLeftOut { .. } => "patternRowLeftOut",
            ParseWarning::CellsPastLastChannel { .. } => "cellsPastLastChannel",
        }
    }

    const fn xm_error_tag(err: XmError) -> &'static str {
        match err {
            XmError::TooLarge { .. } => "tooLarge",
            XmError::NotXm => "notXm",
            XmError::Refused(XmRefusal::OldVersion { .. }) => "oldVersion",
            XmError::Refused(XmRefusal::InvalidHeader { field }) => match field {
                XmField::HeaderSize => "invalidHeader:headerSize",
                XmField::Channels => "invalidHeader:channels",
                XmField::SongLength => "invalidHeader:songLength",
                XmField::Patterns => "invalidHeader:patterns",
                XmField::Instruments => "invalidHeader:instruments",
                XmField::PatternHeaderSize(_) => "invalidHeader:patternHeaderSize",
                XmField::PatternRows(_) => "invalidHeader:patternRows",
                XmField::InstrumentHeaderSize(_) => "invalidHeader:instrumentHeaderSize",
                XmField::InstrumentSamples(_) => "invalidHeader:instrumentSamples",
            },
            XmError::Refused(XmRefusal::Truncated { what }) => file_part_trunc_tag(what),
        }
    }

    const fn s3m_error_tag(err: S3mError) -> &'static str {
        match err {
            S3mError::NotS3m => "notS3m",
            S3mError::Refused(S3mRefusal::InvalidHeader { field }) => match field {
                S3mField::FileType => "invalidHeader:fileType",
                S3mField::SampleFormat => "invalidHeader:sampleFormat",
                S3mField::Orders => "invalidHeader:orders",
                S3mField::Instruments => "invalidHeader:instruments",
            },
            S3mError::Refused(S3mRefusal::Truncated { what }) => file_part_trunc_tag(what),
        }
    }

    const fn far_error_tag(err: FarError) -> &'static str {
        match err {
            FarError::NotFar => "notFar",
            FarError::Refused(FarRefusal::InvalidHeader { field }) => match field {
                FarField::FileType => "invalidHeader:fileType",
                FarField::HeaderLength => "invalidHeader:headerLength",
                FarField::Orders => "invalidHeader:orders",
            },
            FarError::Refused(FarRefusal::Truncated { what }) => file_part_trunc_tag(what),
        }
    }

    const fn six69_error_tag(err: Six69Error) -> &'static str {
        match err {
            Six69Error::NotSix69 => "notSix69",
            Six69Error::Refused(Six69Refusal::InvalidHeader { field }) => match field {
                Six69Field::SampleLength => "invalidHeader:sampleLength",
                Six69Field::Orders => "invalidHeader:orders",
            },
            Six69Error::Refused(Six69Refusal::Truncated { what }) => file_part_trunc_tag(what),
        }
    }

    const fn mtm_error_tag(err: MtmError) -> &'static str {
        match err {
            MtmError::NotMtm => "notMtm",
            MtmError::Refused(MtmRefusal::InvalidHeader { field }) => match field {
                MtmField::Version => "invalidHeader:version",
                MtmField::Orders => "invalidHeader:orders",
                MtmField::Rows => "invalidHeader:rows",
                MtmField::Channels => "invalidHeader:channels",
            },
            MtmError::Refused(MtmRefusal::Truncated { what }) => file_part_trunc_tag(what),
        }
    }

    const fn mod_error_tag(err: ModError) -> &'static str {
        match err {
            ModError::NotMod => "notMod",
            ModError::Refused(ModRefusal::InvalidHeader { field }) => match field {
                ModField::Orders => "invalidHeader:orders",
                ModField::Samples => "invalidHeader:samples",
            },
            ModError::Refused(ModRefusal::Truncated { what }) => file_part_trunc_tag(what),
        }
    }

    const fn stm_error_tag(err: StmError) -> &'static str {
        match err {
            StmError::NotStm => "notStm",
            StmError::Refused(StmRefusal::InvalidHeader { field }) => match field {
                StmField::Version => "invalidHeader:version",
                StmField::Patterns => "invalidHeader:patterns",
                StmField::GlobalVolume => "invalidHeader:globalVolume",
                StmField::Instruments => "invalidHeader:instruments",
                StmField::Orders => "invalidHeader:orders",
            },
            StmError::Refused(StmRefusal::Truncated { what }) => file_part_trunc_tag(what),
        }
    }

    const fn ult_error_tag(err: UltError) -> &'static str {
        match err {
            UltError::NotUlt => "notUlt",
            UltError::Refused(UltRefusal::InvalidHeader { field }) => match field {
                UltField::Version => "invalidHeader:version",
                UltField::Orders => "invalidHeader:orders",
                UltField::Channels => "invalidHeader:channels",
            },
            UltError::Refused(UltRefusal::Truncated { what }) => file_part_trunc_tag(what),
        }
    }

    const fn it_error_tag(err: ItError) -> &'static str {
        match err {
            ItError::NotIt => "notIt",
            ItError::Refused(ItRefusal::InvalidHeader { field }) => match field {
                ItField::Instruments => "invalidHeader:instruments",
                ItField::Samples => "invalidHeader:samples",
                ItField::Orders => "invalidHeader:orders",
            },
            ItError::Refused(ItRefusal::Truncated { what }) => file_part_trunc_tag(what),
        }
    }

    const fn module_error_tag(err: ModuleError) -> &'static str {
        match err {
            ModuleError::TooLarge { .. } => "tooLarge",
            ModuleError::UnknownFormat => "unknownFormat",
            ModuleError::Refused(FormatRefusal::Xm(r)) => match r {
                XmRefusal::OldVersion { .. } => "xm:oldVersion",
                XmRefusal::InvalidHeader { field } => match field {
                    XmField::HeaderSize => "xm:invalidHeader:headerSize",
                    XmField::Channels => "xm:invalidHeader:channels",
                    XmField::SongLength => "xm:invalidHeader:songLength",
                    XmField::Patterns => "xm:invalidHeader:patterns",
                    XmField::Instruments => "xm:invalidHeader:instruments",
                    XmField::PatternHeaderSize(_) => "xm:invalidHeader:patternHeaderSize",
                    XmField::PatternRows(_) => "xm:invalidHeader:patternRows",
                    XmField::InstrumentHeaderSize(_) => "xm:invalidHeader:instrumentHeaderSize",
                    XmField::InstrumentSamples(_) => "xm:invalidHeader:instrumentSamples",
                },
                XmRefusal::Truncated { what } => match what {
                    FilePart::Header => "xm:truncated:header",
                    FilePart::OrderTable => "xm:truncated:orderTable",
                    FilePart::Pattern(_) => "xm:truncated:pattern",
                    FilePart::Instrument(_) => "xm:truncated:instrument",
                    FilePart::Sample(_) => "xm:truncated:sample",
                    FilePart::Track(_) => "xm:truncated:track",
                },
            },
            ModuleError::Refused(FormatRefusal::S3m(r)) => match r {
                S3mRefusal::InvalidHeader { field } => match field {
                    S3mField::FileType => "s3m:invalidHeader:fileType",
                    S3mField::SampleFormat => "s3m:invalidHeader:sampleFormat",
                    S3mField::Orders => "s3m:invalidHeader:orders",
                    S3mField::Instruments => "s3m:invalidHeader:instruments",
                },
                S3mRefusal::Truncated { what } => match what {
                    FilePart::Header => "s3m:truncated:header",
                    FilePart::OrderTable => "s3m:truncated:orderTable",
                    FilePart::Pattern(_) => "s3m:truncated:pattern",
                    FilePart::Instrument(_) => "s3m:truncated:instrument",
                    FilePart::Sample(_) => "s3m:truncated:sample",
                    FilePart::Track(_) => "s3m:truncated:track",
                },
            },
            ModuleError::Refused(FormatRefusal::Far(r)) => match r {
                FarRefusal::InvalidHeader { field } => match field {
                    FarField::FileType => "far:invalidHeader:fileType",
                    FarField::HeaderLength => "far:invalidHeader:headerLength",
                    FarField::Orders => "far:invalidHeader:orders",
                },
                FarRefusal::Truncated { what } => match what {
                    FilePart::Header => "far:truncated:header",
                    FilePart::OrderTable => "far:truncated:orderTable",
                    FilePart::Pattern(_) => "far:truncated:pattern",
                    FilePart::Instrument(_) => "far:truncated:instrument",
                    FilePart::Sample(_) => "far:truncated:sample",
                    FilePart::Track(_) => "far:truncated:track",
                },
            },
            ModuleError::Refused(FormatRefusal::It(r)) => match r {
                ItRefusal::InvalidHeader { field } => match field {
                    ItField::Instruments => "it:invalidHeader:instruments",
                    ItField::Samples => "it:invalidHeader:samples",
                    ItField::Orders => "it:invalidHeader:orders",
                },
                ItRefusal::Truncated { what } => match what {
                    FilePart::Header => "it:truncated:header",
                    FilePart::OrderTable => "it:truncated:orderTable",
                    FilePart::Pattern(_) => "it:truncated:pattern",
                    FilePart::Instrument(_) => "it:truncated:instrument",
                    FilePart::Sample(_) => "it:truncated:sample",
                    FilePart::Track(_) => "it:truncated:track",
                },
            },
            ModuleError::Refused(FormatRefusal::Six69(r)) => match r {
                Six69Refusal::InvalidHeader { field } => match field {
                    Six69Field::SampleLength => "669:invalidHeader:sampleLength",
                    Six69Field::Orders => "669:invalidHeader:orders",
                },
                Six69Refusal::Truncated { what } => match what {
                    FilePart::Header => "669:truncated:header",
                    FilePart::OrderTable => "669:truncated:orderTable",
                    FilePart::Pattern(_) => "669:truncated:pattern",
                    FilePart::Instrument(_) => "669:truncated:instrument",
                    FilePart::Sample(_) => "669:truncated:sample",
                    FilePart::Track(_) => "669:truncated:track",
                },
            },
            ModuleError::Refused(FormatRefusal::Mtm(r)) => match r {
                MtmRefusal::InvalidHeader { field } => match field {
                    MtmField::Version => "mtm:invalidHeader:version",
                    MtmField::Orders => "mtm:invalidHeader:orders",
                    MtmField::Rows => "mtm:invalidHeader:rows",
                    MtmField::Channels => "mtm:invalidHeader:channels",
                },
                MtmRefusal::Truncated { what } => match what {
                    FilePart::Header => "mtm:truncated:header",
                    FilePart::OrderTable => "mtm:truncated:orderTable",
                    FilePart::Pattern(_) => "mtm:truncated:pattern",
                    FilePart::Instrument(_) => "mtm:truncated:instrument",
                    FilePart::Sample(_) => "mtm:truncated:sample",
                    FilePart::Track(_) => "mtm:truncated:track",
                },
            },
            ModuleError::Refused(FormatRefusal::Mod(r)) => match r {
                ModRefusal::InvalidHeader { field } => match field {
                    ModField::Orders => "mod:invalidHeader:orders",
                    ModField::Samples => "mod:invalidHeader:samples",
                },
                ModRefusal::Truncated { what } => match what {
                    FilePart::Header => "mod:truncated:header",
                    FilePart::OrderTable => "mod:truncated:orderTable",
                    FilePart::Pattern(_) => "mod:truncated:pattern",
                    FilePart::Instrument(_) => "mod:truncated:instrument",
                    FilePart::Sample(_) => "mod:truncated:sample",
                    FilePart::Track(_) => "mod:truncated:track",
                },
            },
            ModuleError::Refused(FormatRefusal::Stm(r)) => match r {
                StmRefusal::InvalidHeader { field } => match field {
                    StmField::Version => "stm:invalidHeader:version",
                    StmField::Patterns => "stm:invalidHeader:patterns",
                    StmField::GlobalVolume => "stm:invalidHeader:globalVolume",
                    StmField::Instruments => "stm:invalidHeader:instruments",
                    StmField::Orders => "stm:invalidHeader:orders",
                },
                StmRefusal::Truncated { what } => match what {
                    FilePart::Header => "stm:truncated:header",
                    FilePart::OrderTable => "stm:truncated:orderTable",
                    FilePart::Pattern(_) => "stm:truncated:pattern",
                    FilePart::Instrument(_) => "stm:truncated:instrument",
                    FilePart::Sample(_) => "stm:truncated:sample",
                    FilePart::Track(_) => "stm:truncated:track",
                },
            },
            ModuleError::Refused(FormatRefusal::Ult(r)) => match r {
                UltRefusal::InvalidHeader { field } => match field {
                    UltField::Version => "ult:invalidHeader:version",
                    UltField::Orders => "ult:invalidHeader:orders",
                    UltField::Channels => "ult:invalidHeader:channels",
                },
                UltRefusal::Truncated { what } => match what {
                    FilePart::Header => "ult:truncated:header",
                    FilePart::OrderTable => "ult:truncated:orderTable",
                    FilePart::Pattern(_) => "ult:truncated:pattern",
                    FilePart::Instrument(_) => "ult:truncated:instrument",
                    FilePart::Sample(_) => "ult:truncated:sample",
                    FilePart::Track(_) => "ult:truncated:track",
                },
            },
        }
    }

    fn module_bound_for(bytes: &[u8]) -> (usize, usize) {
        if bytes.len() > MODULE_MAX_BYTES {
            return (0, 0);
        }
        match format_of(bytes) {
            None => (0, 0),
            Some(ModuleFormat::Xm) => (K_XM, C_XM),
            Some(ModuleFormat::S3m) => (K_S3M, C_S3M),
            Some(ModuleFormat::Far) => (K_FAR, C_FAR),
            Some(ModuleFormat::Six69) => (K_SIX69, C_SIX69),
            Some(ModuleFormat::Mtm) => (K_MTM, C_MTM),
            Some(ModuleFormat::Mod) => (K_MOD, C_MOD),
            Some(ModuleFormat::Stm) => (K_STM, C_STM),
            Some(ModuleFormat::Ult) => (K_ULT, C_ULT),
            Some(ModuleFormat::It) => (K_IT, C_IT),
        }
    }

    fn check_module_call(
        bytes: &[u8],
        label: &str,
        stats: &mut FormatRunStats,
    ) -> Result<Result<Parsed, ModuleError>, String> {
        let bound = module_bound_for(bytes);
        record_bounded_call(
            "parse_module",
            bytes,
            label,
            bound,
            parse_module,
            |e| {
                (
                    module_error_tag(e),
                    matches!(e, ModuleError::UnknownFormat | ModuleError::TooLarge { .. }),
                )
            },
            stats,
        )
    }

    fn record_bounded_call<E: Copy>(
        format_label: &str,
        bytes: &[u8],
        input_label: &str,
        (k, c): (usize, usize),
        parse_fn: fn(&[u8]) -> Result<Parsed, E>,
        tag_and_is_unrec: fn(E) -> (&'static str, bool),
        stats: &mut FormatRunStats,
    ) -> Result<Result<Parsed, E>, String> {
        let before = ALLOCATOR.total_allocated();
        let result = parse_fn(bytes);
        let after = ALLOCATOR.total_allocated();
        let allocated = after.saturating_sub(before);
        let limit = k.saturating_mul(bytes.len()).saturating_add(c);
        if allocated > limit {
            return Err(format!(
                "{format_label} allocation bound exceeded on {input_label} (len={}): allocated={allocated} > limit={limit} (K={k}, C={c})",
                bytes.len()
            ));
        }
        stats.total_calls = stats.total_calls.saturating_add(1);
        if allocated > stats.peak_alloc {
            stats.peak_alloc = allocated;
            stats.peak_len = bytes.len();
        }
        match &result {
            Ok(parsed) => {
                stats.recognized = stats.recognized.saturating_add(1);
                stats.parsed = stats.parsed.saturating_add(1);
                for &w in parsed.warnings() {
                    stats.warning_tags.insert(warning_tag(w));
                }
            }
            Err(err) => {
                let (tag, unrec) = tag_and_is_unrec(*err);
                stats.refusal_tags.insert(tag);
                if unrec {
                    stats.unrecognized = stats.unrecognized.saturating_add(1);
                } else {
                    stats.recognized = stats.recognized.saturating_add(1);
                    stats.refused = stats.refused.saturating_add(1);
                }
            }
        }
        if stats.mirror_module {
            let bound = module_bound_for(bytes);
            let mod_before = ALLOCATOR.total_allocated();
            let mod_res = parse_module(bytes);
            let mod_alloc = ALLOCATOR.total_allocated().saturating_sub(mod_before);
            let mod_limit = bound.0.saturating_mul(bytes.len()).saturating_add(bound.1);
            if mod_alloc > mod_limit {
                return Err(format!(
                    "parse_module allocation bound exceeded on {input_label} (len={}): allocated={mod_alloc} > limit={mod_limit}",
                    bytes.len()
                ));
            }
            match &mod_res {
                Ok(parsed) => {
                    for &w in parsed.warnings() {
                        stats.module_warning_tags.insert(warning_tag(w));
                    }
                }
                Err(err) => {
                    stats.module_refusal_tags.insert(module_error_tag(*err));
                }
            }
        }
        Ok(result)
    }

    fn check_xm_call(
        bytes: &[u8],
        label: &str,
        stats: &mut FormatRunStats,
    ) -> Result<Result<Parsed, XmError>, String> {
        record_bounded_call(
            "XM",
            bytes,
            label,
            (K_XM, C_XM),
            parse_xm,
            |e| {
                (
                    xm_error_tag(e),
                    matches!(e, XmError::NotXm | XmError::TooLarge { .. }),
                )
            },
            stats,
        )
    }

    fn check_s3m_call(
        bytes: &[u8],
        label: &str,
        stats: &mut FormatRunStats,
    ) -> Result<Result<Parsed, S3mError>, String> {
        record_bounded_call(
            "S3M",
            bytes,
            label,
            (K_S3M, C_S3M),
            parse_s3m,
            |e| (s3m_error_tag(e), matches!(e, S3mError::NotS3m)),
            stats,
        )
    }

    fn check_far_call(
        bytes: &[u8],
        label: &str,
        stats: &mut FormatRunStats,
    ) -> Result<Result<Parsed, FarError>, String> {
        record_bounded_call(
            "FAR",
            bytes,
            label,
            (K_FAR, C_FAR),
            parse_far,
            |e| (far_error_tag(e), matches!(e, FarError::NotFar)),
            stats,
        )
    }

    fn check_six69_call(
        bytes: &[u8],
        label: &str,
        stats: &mut FormatRunStats,
    ) -> Result<Result<Parsed, Six69Error>, String> {
        record_bounded_call(
            "669",
            bytes,
            label,
            (K_SIX69, C_SIX69),
            parse_six69,
            |e| (six69_error_tag(e), matches!(e, Six69Error::NotSix69)),
            stats,
        )
    }

    fn check_mtm_call(
        bytes: &[u8],
        label: &str,
        stats: &mut FormatRunStats,
    ) -> Result<Result<Parsed, MtmError>, String> {
        record_bounded_call(
            "MTM",
            bytes,
            label,
            (K_MTM, C_MTM),
            parse_mtm,
            |e| (mtm_error_tag(e), matches!(e, MtmError::NotMtm)),
            stats,
        )
    }

    fn check_mod_call(
        bytes: &[u8],
        label: &str,
        stats: &mut FormatRunStats,
    ) -> Result<Result<Parsed, ModError>, String> {
        record_bounded_call(
            "MOD",
            bytes,
            label,
            (K_MOD, C_MOD),
            parse_mod,
            |e| (mod_error_tag(e), matches!(e, ModError::NotMod)),
            stats,
        )
    }

    fn check_stm_call(
        bytes: &[u8],
        label: &str,
        stats: &mut FormatRunStats,
    ) -> Result<Result<Parsed, StmError>, String> {
        record_bounded_call(
            "STM",
            bytes,
            label,
            (K_STM, C_STM),
            parse_stm,
            |e| (stm_error_tag(e), matches!(e, StmError::NotStm)),
            stats,
        )
    }

    fn check_ult_call(
        bytes: &[u8],
        label: &str,
        stats: &mut FormatRunStats,
    ) -> Result<Result<Parsed, UltError>, String> {
        record_bounded_call(
            "ULT",
            bytes,
            label,
            (K_ULT, C_ULT),
            parse_ult,
            |e| (ult_error_tag(e), matches!(e, UltError::NotUlt)),
            stats,
        )
    }

    fn check_it_call(
        bytes: &[u8],
        label: &str,
        stats: &mut FormatRunStats,
    ) -> Result<Result<Parsed, ItError>, String> {
        record_bounded_call(
            "IT",
            bytes,
            label,
            (K_IT, C_IT),
            parse_it,
            |e| (it_error_tag(e), matches!(e, ItError::NotIt)),
            stats,
        )
    }

    fn repo_corpus_dir() -> Result<PathBuf, String> {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .map(|root| root.join("target/corpus"))
            .ok_or_else(|| String::from("failed to resolve target/corpus path"))
    }

    type CorpusFiles = Vec<(String, Vec<u8>)>;

    fn load_corpus_by_ext(corpus_dir: &Path, ext: &str) -> Result<(usize, CorpusFiles), String> {
        let entries = fs::read_dir(corpus_dir).map_err(|err| {
            format!(
                "failed to read corpus directory '{}' (run via scripts/rust-gate.ts): {err}",
                corpus_dir.display()
            )
        })?;
        let mut total_files = 0_usize;
        let mut matched = Vec::new();
        for entry_res in entries {
            let entry = entry_res.map_err(|err| format!("read_dir entry failed: {err}"))?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            total_files = total_files.saturating_add(1);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name.ends_with(ext) {
                let bytes = fs::read(&path)
                    .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
                matched.push((name, bytes));
            }
        }
        matched.sort_by(|a, b| a.0.cmp(&b.0));
        Ok((total_files, matched))
    }

    fn exercise_xm_diagnostic_variants(stats: &mut FormatRunStats) -> Result<(), String> {
        let mut base = vec![0_u8; 336];
        if let Some(dst) = base.get_mut(..XM_MAGIC.len()) {
            dst.copy_from_slice(XM_MAGIC.as_bytes());
        }
        if let Some(slot) = base.get_mut(37) {
            *slot = 0x1a;
        }
        if let Some(dst) = base.get_mut(58..60) {
            dst.copy_from_slice(&0x0104_u16.to_le_bytes());
        }
        if let Some(dst) = base.get_mut(60..64) {
            dst.copy_from_slice(&276_u32.to_le_bytes());
        }
        if let Some(dst) = base.get_mut(64..66) {
            dst.copy_from_slice(&1_u16.to_le_bytes());
        }
        if let Some(dst) = base.get_mut(68..70) {
            dst.copy_from_slice(&1_u16.to_le_bytes());
        }
        if let Some(dst) = base.get_mut(76..78) {
            dst.copy_from_slice(&6_u16.to_le_bytes());
        }
        if let Some(dst) = base.get_mut(78..80) {
            dst.copy_from_slice(&125_u16.to_le_bytes());
        }

        let mut old = base.clone();
        if let Some(dst) = old.get_mut(58..60) {
            dst.copy_from_slice(&0x0103_u16.to_le_bytes());
        }
        let _ = check_xm_call(&old, "xm:oldVersion", stats)?;

        for (offset, val, name) in [
            (60_usize, 0_u16, "xm:headerSize"),
            (68, 0, "xm:channels"),
            (64, 0, "xm:songLength"),
            (70, 257, "xm:patterns"),
            (72, 129, "xm:instruments"),
        ] {
            let mut bad = base.clone();
            if offset == 60 {
                if let Some(dst) = bad.get_mut(60..64) {
                    dst.copy_from_slice(&20_u32.to_le_bytes());
                }
            } else if let Some(dst) = bad.get_mut(offset..offset + 2) {
                dst.copy_from_slice(&val.to_le_bytes());
            }
            let _ = check_xm_call(&bad, name, stats)?;
        }

        let _ = check_xm_call(base.get(..62).unwrap_or(&[]), "xm:truncHeader", stats)?;
        let _ = check_xm_call(base.get(..80).unwrap_or(&[]), "xm:truncOrders", stats)?;

        for (pat_hdr_size, pat_rows, trim_len, name) in [
            (8_u32, 1_u16, None, "xm:patHdrSize"),
            (9_u32, 0_u16, None, "xm:patRows"),
            (9_u32, 1_u16, Some(340_usize), "xm:truncPat"),
        ] {
            let mut m = base.clone();
            if let Some(dst) = m.get_mut(70..72) {
                dst.copy_from_slice(&1_u16.to_le_bytes());
            }
            m.extend_from_slice(&pat_hdr_size.to_le_bytes());
            m.push(0);
            m.extend_from_slice(&pat_rows.to_le_bytes());
            m.extend_from_slice(&5_u16.to_le_bytes());
            m.extend_from_slice(&[0, 0, 0, 0, 0]);
            let slice = trim_len.and_then(|n| m.get(..n)).unwrap_or(&m);
            let _ = check_xm_call(slice, name, stats)?;
        }

        for (inst_hdr_bytes, samp_count, name) in [
            (263_u32, 33_u16, "xm:instSamples"),
            (20_u32, 1_u16, "xm:instHdrSize"),
        ] {
            let mut m = base.clone();
            if let Some(dst) = m.get_mut(72..74) {
                dst.copy_from_slice(&1_u16.to_le_bytes());
            }
            m.extend_from_slice(&inst_hdr_bytes.to_le_bytes());
            m.extend_from_slice(&[0_u8; 22]);
            m.push(0);
            m.extend_from_slice(&samp_count.to_le_bytes());
            m.extend_from_slice(&[0_u8; 64]);
            let _ = check_xm_call(&m, name, stats)?;
        }

        let mut warn_xm = vec![0_u8; 60 + 22];
        if let Some(dst) = warn_xm.get_mut(..XM_MAGIC.len()) {
            dst.copy_from_slice(XM_MAGIC.as_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(58..60) {
            dst.copy_from_slice(&0x0104_u16.to_le_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(60..64) {
            dst.copy_from_slice(&22_u32.to_le_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(64..66) {
            dst.copy_from_slice(&2_u16.to_le_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(66..68) {
            dst.copy_from_slice(&9_u16.to_le_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(68..70) {
            dst.copy_from_slice(&1_u16.to_le_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(70..72) {
            dst.copy_from_slice(&0_u16.to_le_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(72..74) {
            dst.copy_from_slice(&1_u16.to_le_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(76..78) {
            dst.copy_from_slice(&0_u16.to_le_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(78..80) {
            dst.copy_from_slice(&10_u16.to_le_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(80..82) {
            dst.copy_from_slice(&[0, 3]);
        }
        let inst_start = warn_xm.len();
        warn_xm.extend_from_slice(&vec![0_u8; 240]);
        if let Some(dst) = warn_xm.get_mut(inst_start..inst_start + 4) {
            dst.copy_from_slice(&240_u32.to_le_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(inst_start + 27..inst_start + 29) {
            dst.copy_from_slice(&1_u16.to_le_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(inst_start + 29..inst_start + 33) {
            dst.copy_from_slice(&40_u32.to_le_bytes());
        }
        if let Some(slot) = warn_xm.get_mut(inst_start + 33) {
            *slot = 5;
        }
        if let Some(dst) = warn_xm.get_mut(inst_start + 131..inst_start + 133) {
            dst.copy_from_slice(&99_u16.to_le_bytes());
        }
        if let Some(dst) = warn_xm.get_mut(inst_start + 225..inst_start + 236) {
            dst.copy_from_slice(&[15, 1, 20, 5, 2, 0, 0, 0, 7, 0, 9]);
        }
        let samp_start = warn_xm.len();
        warn_xm.extend_from_slice(&[0_u8; 40]);
        if let Some(dst) = warn_xm.get_mut(samp_start..samp_start + 16) {
            dst.copy_from_slice(&[4, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 99, 0, 1, 128]);
        }
        warn_xm.extend_from_slice(&[10, 20]);
        let _ = check_xm_call(&warn_xm, "xm:allWarnings", stats)?;
        Ok(())
    }

    fn exercise_s3m_diagnostic_variants(stats: &mut FormatRunStats) -> Result<(), String> {
        let mut base = vec![0_u8; 96];
        if let Some(slot) = base.get_mut(29) {
            *slot = 0x10;
        }
        if let Some(dst) = base.get_mut(32..34) {
            dst.copy_from_slice(&2_u16.to_le_bytes());
        }
        if let Some(dst) = base.get_mut(40..42) {
            dst.copy_from_slice(&0x1300_u16.to_le_bytes());
        }
        if let Some(dst) = base.get_mut(42..44) {
            dst.copy_from_slice(&2_u16.to_le_bytes());
        }
        if let Some(dst) = base.get_mut(S3M_SIGNATURE_AT..S3M_SIGNATURE_AT + 4) {
            dst.copy_from_slice(S3M_SIGNATURE);
        }
        if let Some(dst) = base.get_mut(48..52) {
            dst.copy_from_slice(&[64, 6, 125, 0xb0]);
        }
        if let Some(dst) = base.get_mut(64..96) {
            dst.fill(0xff);
            if let Some(ch0) = dst.first_mut() {
                *ch0 = 0;
            }
        }

        let _ = check_s3m_call(base.get(..48).unwrap_or(&[]), "s3m:truncHeader", stats)?;
        let _ = check_s3m_call(&base, "s3m:truncOrders", stats)?;

        let mut bad_ft = base.clone();
        if let Some(slot) = bad_ft.get_mut(29) {
            *slot = 0x11;
        }
        let _ = check_s3m_call(&bad_ft, "s3m:fileType", stats)?;

        let mut bad_sf = base.clone();
        if let Some(dst) = bad_sf.get_mut(42..44) {
            dst.copy_from_slice(&3_u16.to_le_bytes());
        }
        let _ = check_s3m_call(&bad_sf, "s3m:sampleFormat", stats)?;

        let mut bad_inst = base.clone();
        if let Some(dst) = bad_inst.get_mut(34..36) {
            dst.copy_from_slice(&256_u16.to_le_bytes());
        }
        let _ = check_s3m_call(&bad_inst, "s3m:instruments", stats)?;

        let mut bad_ord = base.clone();
        bad_ord.extend_from_slice(&[0xff, 0xfe]);
        let _ = check_s3m_call(&bad_ord, "s3m:orders", stats)?;

        let mut warn_s3m = base;
        if let Some(dst) = warn_s3m.get_mut(34..38) {
            dst.copy_from_slice(&[4, 0, 1, 0]);
        }
        if let Some(dst) = warn_s3m.get_mut(48..51) {
            dst.copy_from_slice(&[0, 0, 20]);
        }
        warn_s3m.extend_from_slice(&[0, 5]);
        for ptr in [8_u16, 13, 18, 999, 23] {
            warn_s3m.extend_from_slice(&ptr.to_le_bytes());
        }
        warn_s3m.resize(128, 0);
        let mut i1 = [0_u8; 80];
        if let Some(first) = i1.first_mut() {
            *first = 3;
        }
        warn_s3m.extend_from_slice(&i1);
        let mut i2 = [0_u8; 80];
        if let Some(first) = i2.first_mut() {
            *first = 1;
        }
        if let Some(dst) = i2.get_mut(16..36) {
            dst.copy_from_slice(&[
                4, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 99, 0, 1, 1, 244, 1, 0, 0,
            ]);
        }
        warn_s3m.extend_from_slice(&i2);
        let mut i3 = [0_u8; 80];
        if let Some(first) = i3.first_mut() {
            *first = 1;
        }
        if let Some(dst) = i3.get_mut(13..20) {
            dst.copy_from_slice(&[0, 25, 0, 10, 0, 0, 0]);
        }
        if let Some(dst) = i3.get_mut(32..36) {
            dst.copy_from_slice(&8363_u32.to_le_bytes());
        }
        warn_s3m.extend_from_slice(&i3);
        warn_s3m.extend_from_slice(&[16, 0, 0xe0, 0x90, 1, 100, 13, 1]);
        let _ = check_s3m_call(&warn_s3m, "s3m:allWarnings", stats)?;
        Ok(())
    }

    fn exercise_far_diagnostic_variants(stats: &mut FormatRunStats) -> Result<(), String> {
        let mut base = vec![0_u8; 98 + 771];
        if let Some(dst) = base.get_mut(..4) {
            dst.copy_from_slice(FAR_SIGNATURE);
        }
        if let Some(dst) = base.get_mut(44..47) {
            dst.copy_from_slice(b"\r\n\x1a");
        }
        if let Some(dst) = base.get_mut(47..49) {
            dst.copy_from_slice(&869_u16.to_le_bytes());
        }
        if let Some(slot) = base.get_mut(50) {
            *slot = 1;
        }
        if let Some(slot) = base.get_mut(75) {
            *slot = 6;
        }

        let _ = check_far_call(base.get(..10).unwrap_or(&[]), "far:truncHeader", stats)?;
        let mut trunc_ord = base.get(..200).unwrap_or(&[]).to_vec();
        if let Some(dst) = trunc_ord.get_mut(47..49) {
            dst.copy_from_slice(&98_u16.to_le_bytes());
        }
        let _ = check_far_call(&trunc_ord, "far:truncOrderTable", stats)?;

        let mut bad_ft = base.clone();
        if let Some(slot) = bad_ft.get_mut(44) {
            *slot = 0;
        }
        let _ = check_far_call(&bad_ft, "far:fileType", stats)?;

        let mut bad_hl = base.clone();
        if let Some(dst) = bad_hl.get_mut(47..49) {
            dst.copy_from_slice(&50_u16.to_le_bytes());
        }
        let _ = check_far_call(&bad_hl, "far:headerLength", stats)?;

        let _ = check_far_call(&base, "far:emptyOrders", stats)?;

        // Worst-case EOF patternSizes: 256 slots * 65535 -> 20.95 MiB <= K_FAR * 869 + C_FAR.
        let mut max_pat = base.clone();
        if let Some(slot) = max_pat.get_mut(98 + 257) {
            *slot = 1;
        }
        for p in 0..256 {
            let off = 98 + 259 + p * 2;
            if let Some(dst) = max_pat.get_mut(off..off + 2) {
                dst.copy_from_slice(&65_535_u16.to_le_bytes());
            }
        }
        let _ = check_far_call(&max_pat, "far:maxEofPatternAmplification", stats)?;

        let mut warn_far = base;
        if let Some(slot) = warn_far.get_mut(75) {
            *slot = 0; // speedOutOfRange
        }
        if let Some(dst) = warn_far.get_mut(98..100) {
            dst.copy_from_slice(&[0, 3]);
        }
        if let Some(dst) = warn_far.get_mut(98 + 257..98 + 259) {
            dst.copy_from_slice(&[2, 9]); // 2 orders, restart=9
        }
        if let Some(dst) = warn_far.get_mut(98 + 259..98 + 261) {
            dst.copy_from_slice(&66_u16.to_le_bytes()); // 1 row pattern (2 + 64 = 66 B)
        }
        warn_far.extend_from_slice(&[0, 0]);
        let mut row = [0_u8; 64];
        row[0] = 80; // noteOutOfRange
        row[2] = 20; // volumeNotPlayed
        row[3] = 0xc1; // effectNotPlayed
        warn_far.extend_from_slice(&row);
        warn_far.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]); // sample map bit 0
        let mut sh = [0_u8; 48];
        if let Some(dst) = sh.get_mut(32..48) {
            dst.copy_from_slice(&[
                4, 0, 0, 0,  // length = 4
                0,  // finetune
                25, // volume = 25 (> 16)
                0, 0, 0, 0, // loopStart = 0
                8, 0, 0, 0, // loopEnd = 8
                0, 8, // 8-bit, loop
            ]);
        }
        warn_far.extend_from_slice(&sh);
        warn_far.extend_from_slice(&[10, 20]); // 2 of 4 bytes -> truncated sample
        let _ = check_far_call(&warn_far, "far:allWarnings", stats)?;
        Ok(())
    }

    fn exercise_six69_diagnostic_variants(stats: &mut FormatRunStats) -> Result<(), String> {
        let mut base = vec![0_u8; 497];
        if let Some(dst) = base.get_mut(..2) {
            dst.copy_from_slice(SIX69_MAGIC);
        }
        if let Some(dst) = base.get_mut(113..241) {
            dst.fill(0xff);
        }
        if let Some(dst) = base.get_mut(241..369) {
            dst.fill(4);
        }
        if let Some(dst) = base.get_mut(369..497) {
            dst.fill(63);
        }

        let _ = check_six69_call(&base, "669:orders", stats)?;

        let mut one_samp = base.clone();
        if let Some(slot) = one_samp.get_mut(110) {
            *slot = 1;
        }
        if let Some(slot) = one_samp.get_mut(113) {
            *slot = 0;
        }
        let _ = check_six69_call(&one_samp, "669:truncInst", stats)?;

        let mut huge_samp = one_samp;
        let mut sh = [0_u8; 25];
        if let Some(dst) = sh.get_mut(13..17) {
            dst.copy_from_slice(&0x0400_0000_u32.to_le_bytes());
        }
        huge_samp.extend_from_slice(&sh);
        let _ = check_six69_call(&huge_samp, "669:sampleLength", stats)?;

        let mut trunc_pat = base.clone();
        if let Some(slot) = trunc_pat.get_mut(111) {
            *slot = 1;
        }
        if let Some(slot) = trunc_pat.get_mut(113) {
            *slot = 0;
        }
        trunc_pat.extend_from_slice(&[0xff; 100]);
        let _ = check_six69_call(&trunc_pat, "669:truncPat", stats)?;

        let mut warn_669 = base;
        if let Some(dst) = warn_669.get_mut(110..113) {
            dst.copy_from_slice(&[1, 1, 9]); // 1 sample, 1 pattern, restart = 9
        }
        if let Some(dst) = warn_669.get_mut(113..115) {
            dst.copy_from_slice(&[0, 5]); // order 1 -> pattern 5
        }
        let mut sh_warn = [0_u8; 25];
        if let Some(dst) = sh_warn.get_mut(13..25) {
            dst.copy_from_slice(&[
                4, 0, 0, 0, // length = 4
                1, 0, 0, 0, // loopStart = 1
                8, 0, 0, 0, // loopEnd = 8
            ]);
        }
        warn_669.extend_from_slice(&sh_warn);
        let mut pat = vec![0xff_u8; 1536];
        if let Some(dst) = pat.get_mut(0..3) {
            dst.copy_from_slice(&[0xff, 0, 0x82]); // I2 -> effectNotPlayed
        }
        warn_669.extend_from_slice(&pat);
        warn_669.extend_from_slice(&[128, 140]); // 2 of 4 bytes -> truncated sample
        let _ = check_six69_call(&warn_669, "669:allWarnings", stats)?;
        Ok(())
    }

    fn exercise_mtm_diagnostic_variants(stats: &mut FormatRunStats) -> Result<(), String> {
        let mut base = vec![0_u8; 66];
        if let Some(dst) = base.get_mut(..3) {
            dst.copy_from_slice(MTM_SIGNATURE);
        }
        if let Some(slot) = base.get_mut(3) {
            *slot = 0x10;
        }
        if let Some(dst) = base.get_mut(32..34) {
            dst.copy_from_slice(&[64, 1]); // 64 rows, 1 channel
        }

        let _ = check_mtm_call(base.get(..20).unwrap_or(&[]), "mtm:truncHeader", stats)?;
        let _ = check_mtm_call(&base, "mtm:truncOrderTable", stats)?;

        let mut bad_ver = base.clone();
        if let Some(slot) = bad_ver.get_mut(3) {
            *slot = 0x20;
        }
        let _ = check_mtm_call(&bad_ver, "mtm:version", stats)?;

        let mut bad_ord = base.clone();
        if let Some(slot) = bad_ord.get_mut(27) {
            *slot = 128;
        }
        let _ = check_mtm_call(&bad_ord, "mtm:orders", stats)?;

        let mut bad_rows = base.clone();
        if let Some(slot) = bad_rows.get_mut(32) {
            *slot = 65;
        }
        let _ = check_mtm_call(&bad_rows, "mtm:rows", stats)?;

        let mut bad_ch = base.clone();
        if let Some(slot) = bad_ch.get_mut(33) {
            *slot = 0;
        }
        let _ = check_mtm_call(&bad_ch, "mtm:channels", stats)?;

        let mut trunc_inst = base.clone();
        if let Some(slot) = trunc_inst.get_mut(30) {
            *slot = 1;
        }
        let _ = check_mtm_call(&trunc_inst, "mtm:truncInst", stats)?;

        let mut trunc_trk = base.clone();
        if let Some(dst) = trunc_trk.get_mut(24..26) {
            dst.copy_from_slice(&1_u16.to_le_bytes()); // trackCount = 1
        }
        trunc_trk.extend_from_slice(&[0_u8; 128]); // order table
        trunc_trk.extend_from_slice(&[0_u8; 10]); // incomplete track -> truncated:track
        let _ = check_mtm_call(&trunc_trk, "mtm:truncTrack", stats)?;

        let mut trunc_pat = base.clone();
        trunc_pat.extend_from_slice(&[0_u8; 128]);
        trunc_pat.extend_from_slice(&[0_u8; 10]); // incomplete pattern -> truncated:pattern
        let _ = check_mtm_call(&trunc_pat, "mtm:truncPat", stats)?;

        let mut warn_mtm = base;
        if let Some(dst) = warn_mtm.get_mut(24..26) {
            dst.copy_from_slice(&1_u16.to_le_bytes()); // 1 track
        }
        if let Some(slot) = warn_mtm.get_mut(27) {
            *slot = 1; // lastOrder = 1 (2 orders)
        }
        if let Some(slot) = warn_mtm.get_mut(30) {
            *slot = 1; // 1 sample
        }
        let mut sh = [0_u8; 37];
        if let Some(dst) = sh.get_mut(22..37) {
            dst.copy_from_slice(&[
                4, 0, 0, 0, // length = 4
                0, 0, 0, 0, // loopStart = 0
                12, 0, 0, 0, // loopEnd = 12
                0, 90, 0, // volume = 90
            ]);
        }
        warn_mtm.extend_from_slice(&sh);
        let mut ords = [0_u8; 128];
        ords[1] = 4; // orderOutOfRange
        warn_mtm.extend_from_slice(&ords);
        let mut trk = [0_u8; 192];
        trk[1] = 0x08; // nibble 8 -> effectNotPlayed
        trk[2] = 0x40;
        warn_mtm.extend_from_slice(&trk);
        let mut pat_tbl = [0_u8; 64];
        pat_tbl[0] = 1; // ch 0 -> track 1
        warn_mtm.extend_from_slice(&pat_tbl);
        warn_mtm.extend_from_slice(&[128, 140]); // 2 of 4 bytes -> truncated sample
        let _ = check_mtm_call(&warn_mtm, "mtm:allWarnings", stats)?;
        Ok(())
    }

    fn exercise_mod_diagnostic_variants(stats: &mut FormatRunStats) -> Result<(), String> {
        let mut base = vec![0_u8; 1084];
        if let Some(dst) = base.get_mut(MOD_SIGNATURE_AT..MOD_SIGNATURE_AT + 4) {
            dst.copy_from_slice(MOD_SIGNATURE);
        }

        let _ = check_mod_call(&base, "mod:orders", stats)?;

        // > 40 invalid fields across 31 sample headers -> invalidHeader:samples
        let mut bad_samp = base.clone();
        for slot in 0..15 {
            let at = 20 + slot * 30;
            if let Some(dst) = bad_samp.get_mut(at + 24..at + 28) {
                dst.copy_from_slice(&[99, 99, 0, 10]); // finetune>15, vol>64, loopStart=20 > length*2=0 -> 3 * 15 = 45 > 40
            }
        }
        let _ = check_mod_call(&bad_samp, "mod:samples", stats)?;

        let mut trunc_pat = base.clone();
        if let Some(slot) = trunc_pat.get_mut(950) {
            *slot = 1;
        }
        trunc_pat.extend_from_slice(&[0_u8; 100]);
        let _ = check_mod_call(&trunc_pat, "mod:truncPat", stats)?;

        let mut warn_mod = base;
        if let Some(dst) = warn_mod.get_mut(20 + 22..20 + 30) {
            dst.copy_from_slice(&[
                0, 2, // length = 2 words = 4 bytes
                0, 80, // finetune = 0, volume = 80
                0, 0, // loopStart = 0
                0, 10, // loopLength = 10 words = 20 bytes
            ]);
        }
        if let Some(dst) = warn_mod.get_mut(950..954) {
            dst.copy_from_slice(&[2, 9, 0, 130]); // songLength=2, restart=9, orders=[0, 130]
        }
        let mut pat = [0_u8; 1024];
        pat[0] = 0x00;
        pat[1] = 100; // period 100 -> notePastModRange
        pat[2] = 0x08;
        pat[3] = 0x40; // 840 -> effectNotPlayed
        warn_mod.extend_from_slice(&pat);
        warn_mod.extend_from_slice(&[10, 20]); // 2 of 4 bytes -> truncated sample
        let _ = check_mod_call(&warn_mod, "mod:allWarnings", stats)?;
        Ok(())
    }

    fn exercise_stm_diagnostic_variants(stats: &mut FormatRunStats) -> Result<(), String> {
        let mut base = vec![0_u8; 48 + 31 * 32 + 128];
        if let Some(dst) = base.get_mut(20..28) {
            dst.copy_from_slice(STM_TRACKER);
        }
        if let Some(dst) = base.get_mut(28..35) {
            dst.copy_from_slice(&[0x1a, 2, 2, 21, 0x60, 0, 64]);
        }
        if let Some(ords) = base.get_mut(48 + 31 * 32..) {
            ords.fill(99);
        }

        let _ = check_stm_call(base.get(..32).unwrap_or(&[]), "stm:truncHeader", stats)?;
        let _ = check_stm_call(base.get(..100).unwrap_or(&[]), "stm:truncInst", stats)?;
        let _ = check_stm_call(
            base.get(..1050).unwrap_or(&[]),
            "stm:truncOrderTable",
            stats,
        )?;

        let mut bad_ver = base.clone();
        if let Some(slot) = bad_ver.get_mut(31) {
            *slot = 99;
        }
        let _ = check_stm_call(&bad_ver, "stm:version", stats)?;

        let mut bad_pats = base.clone();
        if let Some(slot) = bad_pats.get_mut(33) {
            *slot = 65;
        }
        let _ = check_stm_call(&bad_pats, "stm:patterns", stats)?;

        let mut bad_gv = base.clone();
        if let Some(slot) = bad_gv.get_mut(34) {
            *slot = 90;
        }
        let _ = check_stm_call(&bad_gv, "stm:globalVolume", stats)?;

        let mut bad_inst = base.clone();
        if let Some(slot) = bad_inst.get_mut(48 + 12) {
            *slot = 1; // sample.zero != 0 && != 46
        }
        let _ = check_stm_call(&bad_inst, "stm:instruments", stats)?;

        let _ = check_stm_call(&base, "stm:emptyOrders", stats)?; // all 99 -> empty list

        // Overlapping data_at + 64 EOF patterns bound probe.
        let mut overlap = base.clone();
        if let Some(slot) = overlap.get_mut(33) {
            *slot = 64;
        }
        if let Some(slot) = overlap.get_mut(48 + 31 * 32) {
            *slot = 0;
        }
        for idx in 0..31 {
            let off = 48 + idx * 32;
            if let Some(dst) = overlap.get_mut(off + 14..off + 26) {
                dst.copy_from_slice(&[
                    4, 0, // data_at = 64 (> 48)
                    0xff, 0xff, // length = 65535
                    0, 0, 0xff, 0xff, 64, 0, 0xab, 0x20,
                ]);
            }
        }
        let _ = check_stm_call(&overlap, "stm:maxOverlapAmplification", stats)?;

        let mut warn_stm = base;
        if let Some(dst) = warn_stm.get_mut(32..35) {
            dst.copy_from_slice(&[0x05, 1, 0x58]); // speed=0, 1 pattern, globalVolume=88
        }
        if let Some(dst) = warn_stm.get_mut(48 + 14..48 + 26) {
            dst.copy_from_slice(&[
                74, 0, // data_at = 74 * 16 = 1184
                6, 0, // length = 6
                0, 0, // loopStart = 0
                8, 0, // loopEnd = 8
                80, 0, // volume = 80
                0, 0, // rate = 0
            ]);
        }
        if let Some(dst) = warn_stm.get_mut(48 + 31 * 32..48 + 31 * 32 + 2) {
            dst.copy_from_slice(&[0, 5]); // order 1 -> pattern 5
        }
        if let Some(dst) = warn_stm.get_mut(48 + 14..48 + 16) {
            dst.copy_from_slice(&73_u16.to_le_bytes()); // data_at = 1168, file len = 1170 -> 2 of 6 sample bytes
        }
        warn_stm.extend_from_slice(&[0x5c, 0x08, 0x00, 0x00]); // note 0x5c -> noteOutOfRange, then EOF -> truncated pattern
        let _ = check_stm_call(&warn_stm, "stm:allWarnings", stats)?;
        Ok(())
    }

    fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
        for (slot, &byte) in bytes.iter_mut().skip(at).zip(value) {
            *slot = byte;
        }
    }

    fn le32(value: usize) -> [u8; 4] {
        u32::try_from(value).unwrap_or(u32::MAX).to_le_bytes()
    }

    // 4 rows x 2 ch: C-5+inst1+v32+A06, note-off, full recall, note-cut+p32+T7D.
    const IT_FOUR_ROWS: [u8; 22] = [
        0x81, 0x0f, 60, 1, 32, 1, 6, 0x82, 0x01, 255, 0, 0x81, 0xf0, 0, 0x82, 0x0d, 254, 160, 20,
        0x7d, 0, 0,
    ];

    fn it_crafted_with(packed: &[u8], rows: u16) -> Vec<u8> {
        let mut bytes = vec![0_u8; 192];
        put(&mut bytes, 0, IT_SIGNATURE);
        put(
            &mut bytes,
            0x20,
            &[2, 0, 1, 0, 2, 0, 1, 0, 0x14, 0x02, 0x14, 0x02, 0x0d, 0],
        );
        put(&mut bytes, 0x30, &[128, 48, 6, 125, 128]);
        put(&mut bytes, 0x40, &[32; 64]);
        put(&mut bytes, 0x80, &[64; 64]);
        bytes.extend_from_slice(&[0, 255]);
        let pointers = bytes.len();
        bytes.resize(pointers + 16, 0);
        let instrument = bytes.len();
        put(&mut bytes, pointers, &le32(instrument));
        bytes.resize(instrument + 554, 0);
        put(&mut bytes, instrument, b"IMPI");
        for key in 0_u8..120 {
            put(
                &mut bytes,
                instrument + 0x40 + usize::from(key) * 2,
                &[key, 1],
            );
        }
        put(
            &mut bytes,
            instrument + 0x130,
            &[0x03, 2, 0, 1, 0, 0, 64, 0, 0, 32, 10, 0],
        );
        for (slot, flags, data) in [
            (1, 0x11_u8, &[0x40_u8, 0xc0, 0x20, 0xe0][..]),
            (2, 0x03, &[0, 0x40, 0, 0xc0][..]),
        ] {
            let at = bytes.len();
            put(&mut bytes, pointers + 4 * slot, &le32(at));
            bytes.resize(at + 80, 0);
            put(&mut bytes, at, b"IMPS");
            put(&mut bytes, at + 0x11, &[64, flags, 64]);
            put(&mut bytes, at + 0x2e, &[0x01]);
            let frames = if flags & 0x02 == 0 {
                data.len()
            } else {
                data.len() / 2
            };
            put(&mut bytes, at + 0x30, &le32(frames));
            put(&mut bytes, at + 0x38, &le32(frames));
            put(&mut bytes, at + 0x3c, &le32(8_363));
            put(&mut bytes, at + 0x48, &le32(at + 80));
            bytes.extend_from_slice(data);
        }
        let pattern = bytes.len();
        put(&mut bytes, pointers + 12, &le32(pattern));
        bytes.extend_from_slice(&u16::try_from(packed.len()).unwrap_or(0).to_le_bytes());
        bytes.extend_from_slice(&rows.to_le_bytes());
        bytes.extend_from_slice(&[0; 4]);
        bytes.extend_from_slice(packed);
        bytes
    }

    fn it_crafted() -> Vec<u8> {
        it_crafted_with(&IT_FOUR_ROWS, 4)
    }

    // Sample-mode header whose sample and pattern pointers all alias `part`.
    fn it_shared(samples: u16, patterns: u16, part: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0_u8; 192];
        put(&mut bytes, 0, IT_SIGNATURE);
        put(&mut bytes, 0x20, &[1, 0, 0, 0]);
        put(&mut bytes, 0x24, &samples.to_le_bytes());
        put(&mut bytes, 0x26, &patterns.to_le_bytes());
        put(
            &mut bytes,
            0x28,
            &[0x14, 0x02, 0x14, 0x02, 0x09, 0, 128, 48, 6, 125, 128],
        );
        bytes.push(0);
        let pointers = usize::from(samples) + usize::from(patterns);
        let target = bytes.len() + 4 * pointers;
        for _ in 0..pointers {
            bytes.extend_from_slice(&le32(target));
        }
        bytes.extend_from_slice(part);
        bytes
    }

    fn exercise_it_diagnostic_variants(stats: &mut FormatRunStats) -> Result<(), String> {
        let base = it_crafted();
        if !check_it_call(&base, "it:crafted", stats)?
            .map_err(|err| format!("the crafted IT file was refused: {err:?}"))?
            .warnings()
            .is_empty()
        {
            return Err(String::from("the crafted IT file read with warnings"));
        }
        let _ = check_it_call(b"IMPN", "it:notIt", stats)?;
        let _ = check_it_call(base.get(..100).unwrap_or(&[]), "it:truncHeader", stats)?;
        let mut long_orders = base.get(..192).unwrap_or(&[]).to_vec();
        put(&mut long_orders, 0x20, &[100, 0]);
        let _ = check_it_call(&long_orders, "it:truncOrderTable", stats)?;
        for (at, count, label) in [
            (0x22, 256_u16, "it:instruments"),
            (0x24, 4_000, "it:samples"),
        ] {
            let mut too_many = base.clone();
            put(&mut too_many, at, &count.to_le_bytes());
            let _ = check_it_call(&too_many, label, stats)?;
        }
        let mut no_pattern = base.clone();
        put(&mut no_pattern, 192, &[254, 255]);
        let _ = check_it_call(&no_pattern, "it:orders", stats)?;

        // Triggers sample truncation/loop/volume/rate, FM patch, and OpenMPT vol/effect warnings.
        let header = |nth: usize| {
            base.windows(4)
                .enumerate()
                .filter(|(_, window)| *window == b"IMPS")
                .nth(nth)
                .map(|(at, _)| at)
        };
        let (Some(first), Some(second)) = (header(0), header(1)) else {
            return Err(String::from("the crafted IT file holds two sample headers"));
        };
        let mut repaired = it_crafted_with(&[0x81, 0x0c, 223, 0x1b, 0, 0, 0, 0], 4);
        put(&mut repaired, first + 0x13, &[70]);
        put(&mut repaired, first + 0x30, &le32(100_000));
        put(&mut repaired, first + 0x38, &le32(200_000));
        put(&mut repaired, first + 0x3c, &le32(100));
        put(&mut repaired, second + 0x2e, &[0x40]);
        let _ = check_it_call(&repaired, "it:multiWarning", stats)?;

        // 255 sample headers sharing 1 compressed stream; 200 patterns sharing 1 1023-row header.
        let mut compressed = vec![0_u8; 80];
        put(&mut compressed, 0, b"IMPS");
        put(&mut compressed, 0x11, &[64, 0x09, 64]);
        put(&mut compressed, 0x2e, &[0x01]);
        put(&mut compressed, 0x30, &le32(0x1000_0000));
        put(&mut compressed, 0x3c, &le32(8_363));
        let data_at = 192 + 1 + 4 * 255 + 80;
        put(&mut compressed, 0x48, &le32(data_at));
        // 64 KiB stream: unbounded aliasing would decode 255 x 512 Ki frames (~800 MB).
        compressed.resize(80 + 65_536, 0);
        let _ = check_it_call(
            &it_shared(255, 0, &compressed),
            "it:sharedSampleData",
            stats,
        )?;
        let mut pattern = vec![3, 0, 0xff, 0x03, 0, 0, 0, 0];
        pattern.extend_from_slice(&[0xc0, 0x01, 0]);
        let _ = check_it_call(
            &it_shared(0, 200, &pattern),
            "it:sharedPatternHeader",
            stats,
        )?;
        Ok(())
    }

    fn exercise_ult_diagnostic_variants(stats: &mut FormatRunStats) -> Result<(), String> {
        let mut base = vec![0_u8; 48];
        if let Some(dst) = base.get_mut(..14) {
            dst.copy_from_slice(ULT_SIGNATURE);
        }
        if let Some(slot) = base.get_mut(14) {
            *slot = b'4';
        }

        let _ = check_ult_call(base.get(..20).unwrap_or(&[]), "ult:truncHeader", stats)?;

        let mut trunc_inst = base.clone();
        trunc_inst.push(1); // 1 sample, 0 header bytes
        let _ = check_ult_call(&trunc_inst, "ult:truncInst", stats)?;

        let mut trunc_ord = base.clone();
        trunc_ord.push(0); // 0 samples
        trunc_ord.extend_from_slice(&[0xff; 10]);
        let _ = check_ult_call(&trunc_ord, "ult:truncOrderTable", stats)?;

        let mut bad_ver = base.clone();
        if let Some(slot) = bad_ver.get_mut(14) {
            *slot = b'9';
        }
        let _ = check_ult_call(&bad_ver, "ult:version", stats)?;

        let mut bad_ord = base.clone();
        bad_ord.push(0);
        bad_ord.extend_from_slice(&[0xff; 256]);
        let _ = check_ult_call(&bad_ord, "ult:orders", stats)?;

        let mut bad_ch = base.clone();
        bad_ch.push(0);
        let mut ords = [0xff_u8; 256];
        ords[0] = 0;
        bad_ch.extend_from_slice(&ords);
        bad_ch.push(32); // 32 + 1 = 33 channels -> invalidHeader:channels
        let _ = check_ult_call(&bad_ch, "ult:channels", stats)?;

        // Worst-case EOF 256 patterns x 32 channels bound probe.
        let mut max_eof = base.clone();
        max_eof.push(0); // 0 samples
        max_eof.extend_from_slice(&ords);
        max_eof.push(31); // 32 channels
        max_eof.push(255); // 256 patterns
        max_eof.extend_from_slice(&[8_u8; 32]); // 32 pans
        let _ = check_ult_call(&max_eof, "ult:maxEofPatternAmplification", stats)?;

        let mut warn_ult = base;
        warn_ult.push(1); // 1 sample
        let mut sh = [0_u8; 66];
        if let Some(dst) = sh.get_mut(44..66) {
            dst.copy_from_slice(&[
                0, 0, 0, 0, // loopStart = 0
                8, 0, 0, 0, // loopEnd = 8
                0, 0, 0, 0, // sizeStart = 0
                4, 0, 0, 0, // sizeEnd = 4
                200, 8, // volume = 200, flags = loop
                0, 0, // rate = 0
                0, 0, // finetune = 0
            ]);
        }
        warn_ult.extend_from_slice(&sh);
        ords[1] = 3; // order 1 -> pattern 3
        warn_ult.extend_from_slice(&ords);
        warn_ult.extend_from_slice(&[0, 0, 8]); // 1 channel, 1 pattern, pan=8
        // Pattern 0: 1 cell with unplayed command 6 + RLE 63 empty rows, plus 2 sample bytes (< 4)
        warn_ult.extend_from_slice(&[25, 1, 0x06, 0x11, 0x00, 0xfc, 63, 0, 0, 0, 0, 0, 10, 20]);
        let _ = check_ult_call(&warn_ult, "ult:allWarnings", stats)?;
        Ok(())
    }

    fn run_corpus_hostile_checks<F>(
        format_name: &str,
        files: &[(String, Vec<u8>)],
        rng: &mut SplitMix64,
        mut run_one: F,
    ) -> Result<(), String>
    where
        F: FnMut(&[u8], &str) -> Result<(), String>,
    {
        if files.is_empty() {
            return Err(format!("found 0 '{format_name}' files in target/corpus"));
        }

        for (name, bytes) in files {
            run_one(bytes, name)?;
            if bytes.len() < LARGE_FILE_THRESHOLD {
                for cut in 0..bytes.len() {
                    if let Some(prefix) = bytes.get(..cut) {
                        run_one(prefix, "truncation")?;
                    }
                }
            } else {
                for _ in 0..LARGE_TRUNCATION_SAMPLES {
                    let cut = rng.next_bounded(bytes.len());
                    if let Some(prefix) = bytes.get(..cut) {
                        run_one(prefix, "large-truncation")?;
                    }
                }
            }
        }

        for (name, orig) in files {
            if orig.is_empty() {
                continue;
            }
            let mut mutated = orig.clone();
            for _ in 0..SINGLE_BYTE_MUTATIONS {
                let pos = rng.next_bounded(mutated.len());
                let prev = mutated.get(pos).copied().unwrap_or(0);
                let delta = rng.next_u8() | 1;
                if let Some(slot) = mutated.get_mut(pos) {
                    *slot = prev ^ delta;
                }
                let res = run_one(&mutated, name);
                if let Some(slot) = mutated.get_mut(pos) {
                    *slot = prev;
                }
                res?;
            }
        }

        for _ in 0..SPLICE_RUNS {
            let idx_a = rng.next_bounded(files.len());
            let idx_b = rng.next_bounded(files.len());
            let (Some((_, a)), Some((_, b))) = (files.get(idx_a), files.get(idx_b)) else {
                continue;
            };
            let cut_a = if a.is_empty() {
                0
            } else {
                1_usize.saturating_add(rng.next_bounded(a.len()))
            };
            let cut_b = rng.next_bounded(b.len().saturating_add(1));
            let head = a.get(..cut_a).unwrap_or(&[]);
            let tail = b.get(cut_b..).unwrap_or(&[]);
            let mut spliced = Vec::with_capacity(head.len().saturating_add(tail.len()));
            spliced.extend_from_slice(head);
            spliced.extend_from_slice(tail);
            run_one(&spliced, "splice")?;
        }

        Ok(())
    }

    fn assert_contains_all(
        format_name: &str,
        kind: &str,
        actual: &BTreeSet<&'static str>,
        expected: &[&'static str],
    ) -> Result<(), String> {
        for &req in expected {
            if !actual.contains(req) {
                return Err(format!(
                    "{format_name} {kind} variant '{req}' was never produced"
                ));
            }
        }
        Ok(())
    }

    fn run_all() -> Result<(), String> {
        let mut xm_stats = FormatRunStats::default();
        let mut s3m_stats = FormatRunStats::default();
        let mut far_stats = FormatRunStats::default();
        let mut six69_stats = FormatRunStats::default();
        let mut mtm_stats = FormatRunStats::default();
        let mut mod_stats = FormatRunStats::default();
        let mut stm_stats = FormatRunStats::default();
        let mut ult_stats = FormatRunStats::default();
        let mut it_stats = FormatRunStats::default();
        let mut module_stats = FormatRunStats::default();

        let mut oversized = vec![0_u8; MODULE_MAX_BYTES + 1];
        if format_of(&oversized).is_some() {
            return Err(String::from(
                "expected format_of == None on zeroed oversized buffer",
            ));
        }
        let mod_over_unknown =
            check_module_call(&oversized, "oversized_module_unknown", &mut module_stats)?;
        if !matches!(mod_over_unknown, Err(ModuleError::TooLarge { bytes }) if bytes.get() == 67_108_865)
        {
            return Err(format!(
                "expected ModuleError::TooLarge(67_108_865) on unknown oversized buffer, got {mod_over_unknown:?}"
            ));
        }

        if let Some(dst) = oversized.get_mut(S3M_SIGNATURE_AT..S3M_SIGNATURE_AT + 4) {
            dst.copy_from_slice(S3M_SIGNATURE);
        }
        if let Some(dst) = oversized.get_mut(MOD_SIGNATURE_AT..MOD_SIGNATURE_AT + 4) {
            dst.copy_from_slice(MOD_SIGNATURE);
        }
        if format_of(&oversized) != Some(ModuleFormat::S3m) {
            return Err(String::from(
                "expected format_of == Some(S3m) on SCRM oversized buffer",
            ));
        }
        let mod_over_s3m =
            check_module_call(&oversized, "oversized_module_s3m", &mut module_stats)?;
        if !matches!(mod_over_s3m, Err(ModuleError::TooLarge { bytes }) if bytes.get() == 67_108_865)
        {
            return Err(format!(
                "expected ModuleError::TooLarge(67_108_865) on S3M oversized buffer, got {mod_over_s3m:?}"
            ));
        }

        if let Some(dst) = oversized.get_mut(..XM_MAGIC.len()) {
            dst.copy_from_slice(XM_MAGIC.as_bytes());
        }
        if format_of(&oversized) != Some(ModuleFormat::Xm) {
            return Err(String::from(
                "expected format_of == Some(Xm) on XM oversized buffer",
            ));
        }
        let mod_over_xm = check_module_call(&oversized, "oversized_module_xm", &mut module_stats)?;
        if !matches!(mod_over_xm, Err(ModuleError::TooLarge { bytes }) if bytes.get() == 67_108_865)
        {
            return Err(format!(
                "expected ModuleError::TooLarge(67_108_865) on XM oversized buffer, got {mod_over_xm:?}"
            ));
        }
        let xm_over = check_xm_call(&oversized, "oversized_xm", &mut xm_stats)?;
        if !matches!(xm_over, Err(XmError::TooLarge { bytes }) if bytes.get() == 67_108_865) {
            return Err(format!(
                "expected XmError::TooLarge(67_108_865), got {xm_over:?}"
            ));
        }
        if !matches!(
            check_s3m_call(&oversized, "oversized_s3m", &mut s3m_stats)?,
            Err(S3mError::NotS3m)
        ) {
            return Err(String::from(
                "expected S3mError::NotS3m on oversized direct call",
            ));
        }
        if !matches!(
            check_far_call(&oversized, "oversized_far", &mut far_stats)?,
            Err(FarError::NotFar)
        ) {
            return Err(String::from(
                "expected FarError::NotFar on oversized direct call",
            ));
        }
        if !matches!(
            check_six69_call(&oversized, "oversized_669", &mut six69_stats)?,
            Err(Six69Error::NotSix69)
        ) {
            return Err(String::from(
                "expected Six69Error::NotSix69 on oversized direct call",
            ));
        }
        if !matches!(
            check_mtm_call(&oversized, "oversized_mtm", &mut mtm_stats)?,
            Err(MtmError::NotMtm)
        ) {
            return Err(String::from(
                "expected MtmError::NotMtm on oversized direct call",
            ));
        }
        if !matches!(
            check_mod_call(&oversized, "oversized_mod", &mut mod_stats)?,
            Err(ModError::NotMod)
        ) {
            return Err(String::from(
                "expected ModError::NotMod on oversized direct call",
            ));
        }
        if !matches!(
            check_stm_call(&oversized, "oversized_stm", &mut stm_stats)?,
            Err(StmError::NotStm)
        ) {
            return Err(String::from(
                "expected StmError::NotStm on oversized direct call",
            ));
        }
        if !matches!(
            check_ult_call(&oversized, "oversized_ult", &mut ult_stats)?,
            Err(UltError::NotUlt)
        ) {
            return Err(String::from(
                "expected UltError::NotUlt on oversized direct call",
            ));
        }
        if let Some(dst) = oversized.get_mut(..IT_SIGNATURE.len()) {
            dst.copy_from_slice(IT_SIGNATURE);
        }
        if !matches!(
            check_it_call(&oversized, "oversized_it", &mut it_stats)?,
            Err(ItError::NotIt)
        ) {
            return Err(String::from(
                "expected ItError::NotIt on oversized direct call",
            ));
        }
        drop(oversized);

        let mut rng = SplitMix64::new(RNG_SEED);
        let mut scratch = Vec::with_capacity(1200);
        for i in 0..ARBITRARY_RUNS {
            let len = rng.next_bounded(1201);
            scratch.clear();
            for _ in 0..len {
                scratch.push(rng.next_u8());
            }
            match i % 16 {
                0 if scratch.len() >= XM_MAGIC.len() => {
                    if let Some(dst) = scratch.get_mut(..XM_MAGIC.len()) {
                        dst.copy_from_slice(XM_MAGIC.as_bytes());
                    }
                }
                1 => {
                    if let Some(dst) = scratch.get_mut(S3M_SIGNATURE_AT..S3M_SIGNATURE_AT + 4) {
                        dst.copy_from_slice(S3M_SIGNATURE);
                    }
                }
                2 => {
                    if let Some(dst) = scratch.get_mut(..4) {
                        dst.copy_from_slice(FAR_SIGNATURE);
                    }
                }
                3 => {
                    if let Some(dst) = scratch.get_mut(..2) {
                        dst.copy_from_slice(SIX69_MAGIC);
                    }
                }
                4 => {
                    if let Some(dst) = scratch.get_mut(..3) {
                        dst.copy_from_slice(MTM_SIGNATURE);
                    }
                }
                5 => {
                    if let Some(dst) = scratch.get_mut(MOD_SIGNATURE_AT..MOD_SIGNATURE_AT + 4) {
                        dst.copy_from_slice(MOD_SIGNATURE);
                    }
                }
                6 => {
                    if let Some(dst) = scratch.get_mut(20..28) {
                        dst.copy_from_slice(STM_TRACKER);
                    }
                    if let Some(slot) = scratch.get_mut(29) {
                        *slot = 2;
                    }
                }
                7 => {
                    if let Some(dst) = scratch.get_mut(..14) {
                        dst.copy_from_slice(ULT_SIGNATURE);
                    }
                }
                8 => {
                    if let Some(dst) = scratch.get_mut(..IT_SIGNATURE.len()) {
                        dst.copy_from_slice(IT_SIGNATURE);
                    }
                }
                _ => {}
            }
            let _ = check_xm_call(&scratch, "arbitrary_xm", &mut xm_stats)?;
            let _ = check_s3m_call(&scratch, "arbitrary_s3m", &mut s3m_stats)?;
            let _ = check_far_call(&scratch, "arbitrary_far", &mut far_stats)?;
            let _ = check_six69_call(&scratch, "arbitrary_669", &mut six69_stats)?;
            let _ = check_mtm_call(&scratch, "arbitrary_mtm", &mut mtm_stats)?;
            let _ = check_mod_call(&scratch, "arbitrary_mod", &mut mod_stats)?;
            let _ = check_stm_call(&scratch, "arbitrary_stm", &mut stm_stats)?;
            let _ = check_ult_call(&scratch, "arbitrary_ult", &mut ult_stats)?;
            let _ = check_it_call(&scratch, "arbitrary_it", &mut it_stats)?;
            let _ = check_module_call(&scratch, "arbitrary_module", &mut module_stats)?;
        }

        let corpus_dir = repo_corpus_dir()?;
        let (total_corpus_files, xm_corpus) = load_corpus_by_ext(&corpus_dir, ".xm")?;
        let (_, s3m_corpus) = load_corpus_by_ext(&corpus_dir, ".s3m")?;
        let (_, far_corpus) = load_corpus_by_ext(&corpus_dir, ".far")?;
        let (_, six69_corpus) = load_corpus_by_ext(&corpus_dir, ".669")?;
        let (_, mtm_corpus) = load_corpus_by_ext(&corpus_dir, ".mtm")?;
        let (_, mod_corpus) = load_corpus_by_ext(&corpus_dir, ".mod")?;
        let (_, stm_corpus) = load_corpus_by_ext(&corpus_dir, ".stm")?;
        let (_, ult_corpus) = load_corpus_by_ext(&corpus_dir, ".ult")?;
        if total_corpus_files == 0 {
            return Err(String::from("target/corpus contained 0 files"));
        }

        for (expected_fmt, list) in [
            (ModuleFormat::Xm, &xm_corpus),
            (ModuleFormat::S3m, &s3m_corpus),
            (ModuleFormat::Far, &far_corpus),
            (ModuleFormat::Six69, &six69_corpus),
            (ModuleFormat::Mtm, &mtm_corpus),
            (ModuleFormat::Mod, &mod_corpus),
            (ModuleFormat::Stm, &stm_corpus),
            (ModuleFormat::Ult, &ult_corpus),
        ] {
            for (name, bytes) in list {
                let parsed = check_module_call(bytes, name, &mut module_stats)?
                    .map_err(|e| format!("parse_module refused corpus file {name}: {e:?}"))?;
                if parsed.module().format() != expected_fmt {
                    return Err(format!(
                        "parse_module format mismatch on {name}: got {:?}, expected {expected_fmt:?}",
                        parsed.module().format()
                    ));
                }
            }
        }

        run_corpus_hostile_checks("xm", &xm_corpus, &mut rng, |bytes, label| {
            let _ = check_xm_call(bytes, label, &mut xm_stats)?;
            let _ = check_module_call(bytes, label, &mut module_stats)?;
            Ok(())
        })?;
        run_corpus_hostile_checks("s3m", &s3m_corpus, &mut rng, |bytes, label| {
            let _ = check_s3m_call(bytes, label, &mut s3m_stats)?;
            let _ = check_module_call(bytes, label, &mut module_stats)?;
            Ok(())
        })?;
        run_corpus_hostile_checks("far", &far_corpus, &mut rng, |bytes, label| {
            let _ = check_far_call(bytes, label, &mut far_stats)?;
            let _ = check_module_call(bytes, label, &mut module_stats)?;
            Ok(())
        })?;
        run_corpus_hostile_checks("669", &six69_corpus, &mut rng, |bytes, label| {
            let _ = check_six69_call(bytes, label, &mut six69_stats)?;
            let _ = check_module_call(bytes, label, &mut module_stats)?;
            Ok(())
        })?;
        run_corpus_hostile_checks("mtm", &mtm_corpus, &mut rng, |bytes, label| {
            let _ = check_mtm_call(bytes, label, &mut mtm_stats)?;
            let _ = check_module_call(bytes, label, &mut module_stats)?;
            Ok(())
        })?;
        run_corpus_hostile_checks("mod", &mod_corpus, &mut rng, |bytes, label| {
            let _ = check_mod_call(bytes, label, &mut mod_stats)?;
            let _ = check_module_call(bytes, label, &mut module_stats)?;
            Ok(())
        })?;
        run_corpus_hostile_checks("stm", &stm_corpus, &mut rng, |bytes, label| {
            let _ = check_stm_call(bytes, label, &mut stm_stats)?;
            let _ = check_module_call(bytes, label, &mut module_stats)?;
            Ok(())
        })?;
        run_corpus_hostile_checks("ult", &ult_corpus, &mut rng, |bytes, label| {
            let _ = check_ult_call(bytes, label, &mut ult_stats)?;
            let _ = check_module_call(bytes, label, &mut module_stats)?;
            Ok(())
        })?;
        // No .it files in corpus yet; exercise a crafted IT file.
        let it_files = [(String::from("crafted.it"), it_crafted())];
        run_corpus_hostile_checks("it", &it_files, &mut rng, |bytes, label| {
            let _ = check_it_call(bytes, label, &mut it_stats)?;
            Ok(())
        })?;

        xm_stats.mirror_module = true;
        s3m_stats.mirror_module = true;
        far_stats.mirror_module = true;
        six69_stats.mirror_module = true;
        mtm_stats.mirror_module = true;
        mod_stats.mirror_module = true;
        stm_stats.mirror_module = true;
        ult_stats.mirror_module = true;
        it_stats.mirror_module = true;

        exercise_xm_diagnostic_variants(&mut xm_stats)?;
        exercise_s3m_diagnostic_variants(&mut s3m_stats)?;
        exercise_far_diagnostic_variants(&mut far_stats)?;
        exercise_six69_diagnostic_variants(&mut six69_stats)?;
        exercise_mtm_diagnostic_variants(&mut mtm_stats)?;
        exercise_mod_diagnostic_variants(&mut mod_stats)?;
        exercise_stm_diagnostic_variants(&mut stm_stats)?;
        exercise_ult_diagnostic_variants(&mut ult_stats)?;
        exercise_it_diagnostic_variants(&mut it_stats)?;

        for st in [
            &xm_stats,
            &s3m_stats,
            &far_stats,
            &six69_stats,
            &mtm_stats,
            &mod_stats,
            &stm_stats,
            &ult_stats,
            &it_stats,
        ] {
            module_stats
                .refusal_tags
                .extend(st.module_refusal_tags.iter().copied());
            module_stats
                .warning_tags
                .extend(st.module_warning_tags.iter().copied());
        }

        assert_contains_all(
            "XM",
            "refusal",
            &xm_stats.refusal_tags,
            &[
                "tooLarge",
                "notXm",
                "oldVersion",
                "invalidHeader:headerSize",
                "invalidHeader:channels",
                "invalidHeader:songLength",
                "invalidHeader:patterns",
                "invalidHeader:instruments",
                "invalidHeader:patternHeaderSize",
                "invalidHeader:patternRows",
                "invalidHeader:instrumentHeaderSize",
                "invalidHeader:instrumentSamples",
                "truncated:header",
                "truncated:orderTable",
                "truncated:pattern",
            ],
        )?;
        assert_contains_all(
            "XM",
            "warning",
            &xm_stats.warning_tags,
            &[
                "truncated",
                "shortHeader",
                "orderOutOfRange",
                "restartOutOfRange",
                "speedOutOfRange",
                "tempoOutOfRange",
                "keymapOutOfRange",
                "vibratoTypeOutOfRange",
                "envelopePointsOutOfRange",
                "envelopeValueOutOfRange",
                "envelopeSustainOutOfRange",
                "envelopeLoopOutOfRange",
                "sampleVolumeOutOfRange",
                "sampleLoopOutOfRange",
            ],
        )?;
        assert_contains_all(
            "S3M",
            "refusal",
            &s3m_stats.refusal_tags,
            &[
                "notS3m",
                "invalidHeader:fileType",
                "invalidHeader:sampleFormat",
                "invalidHeader:orders",
                "invalidHeader:instruments",
                "truncated:header",
                "truncated:orderTable",
            ],
        )?;
        assert_contains_all(
            "S3M",
            "warning",
            &s3m_stats.warning_tags,
            &[
                "truncated",
                "orderOutOfRange",
                "speedOutOfRange",
                "tempoOutOfRange",
                "globalVolumeOutOfRange",
                "sampleVolumeOutOfRange",
                "sampleLoopOutOfRange",
                "sampleRateOutOfRange",
                "samplePacked",
                "oplSilent",
                "noteOutOfRange",
                "volumeOutOfRange",
                "effectNotPlayed",
            ],
        )?;
        assert_contains_all(
            "FAR",
            "refusal",
            &far_stats.refusal_tags,
            &[
                "notFar",
                "invalidHeader:fileType",
                "invalidHeader:headerLength",
                "invalidHeader:orders",
                "truncated:header",
                "truncated:orderTable",
            ],
        )?;
        assert_contains_all(
            "FAR",
            "warning",
            &far_stats.warning_tags,
            &[
                "truncated",
                "speedOutOfRange",
                "noteOutOfRange",
                "volumeNotPlayed",
                "effectNotPlayed",
                "orderOutOfRange",
                "restartOutOfRange",
                "sampleVolumeOutOfRange",
                "sampleLoopOutOfRange",
            ],
        )?;
        assert_contains_all(
            "669",
            "refusal",
            &six69_stats.refusal_tags,
            &[
                "notSix69",
                "invalidHeader:sampleLength",
                "invalidHeader:orders",
                "truncated:instrument",
                "truncated:pattern",
            ],
        )?;
        assert_contains_all(
            "669",
            "warning",
            &six69_stats.warning_tags,
            &[
                "truncated",
                "sampleLoopOutOfRange",
                "effectNotPlayed",
                "orderOutOfRange",
                "restartOutOfRange",
            ],
        )?;
        assert_contains_all(
            "MTM",
            "refusal",
            &mtm_stats.refusal_tags,
            &[
                "notMtm",
                "invalidHeader:version",
                "invalidHeader:orders",
                "invalidHeader:rows",
                "invalidHeader:channels",
                "truncated:header",
                "truncated:orderTable",
                "truncated:instrument",
                "truncated:track",
                "truncated:pattern",
            ],
        )?;
        assert_contains_all(
            "MTM",
            "warning",
            &mtm_stats.warning_tags,
            &[
                "truncated",
                "sampleVolumeOutOfRange",
                "sampleLoopOutOfRange",
                "effectNotPlayed",
                "orderOutOfRange",
            ],
        )?;
        assert_contains_all(
            "MOD",
            "refusal",
            &mod_stats.refusal_tags,
            &[
                "notMod",
                "invalidHeader:orders",
                "invalidHeader:samples",
                "truncated:pattern",
            ],
        )?;
        assert_contains_all(
            "MOD",
            "warning",
            &mod_stats.warning_tags,
            &[
                "truncated",
                "sampleVolumeOutOfRange",
                "sampleLoopOutOfRange",
                "notePastModRange",
                "effectNotPlayed",
                "orderOutOfRange",
                "restartOutOfRange",
            ],
        )?;
        assert_contains_all(
            "STM",
            "refusal",
            &stm_stats.refusal_tags,
            &[
                "notStm",
                "invalidHeader:version",
                "invalidHeader:patterns",
                "invalidHeader:globalVolume",
                "invalidHeader:instruments",
                "invalidHeader:orders",
                "truncated:header",
                "truncated:instrument",
                "truncated:orderTable",
            ],
        )?;
        assert_contains_all(
            "STM",
            "warning",
            &stm_stats.warning_tags,
            &[
                "truncated",
                "speedOutOfRange",
                "globalVolumeOutOfRange",
                "sampleVolumeOutOfRange",
                "sampleRateOutOfRange",
                "sampleLoopOutOfRange",
                "noteOutOfRange",
                "orderOutOfRange",
            ],
        )?;
        assert_contains_all(
            "ULT",
            "refusal",
            &ult_stats.refusal_tags,
            &[
                "notUlt",
                "invalidHeader:version",
                "invalidHeader:orders",
                "invalidHeader:channels",
                "truncated:header",
                "truncated:instrument",
                "truncated:orderTable",
            ],
        )?;
        assert_contains_all(
            "ULT",
            "warning",
            &ult_stats.warning_tags,
            &[
                "truncated",
                "effectNotPlayed",
                "sampleLoopOutOfRange",
                "sampleRateOutOfRange",
                "orderOutOfRange",
            ],
        )?;

        assert_contains_all(
            "IT",
            "refusal",
            &it_stats.refusal_tags,
            &[
                "notIt",
                "invalidHeader:instruments",
                "invalidHeader:samples",
                "invalidHeader:orders",
                "truncated:header",
                "truncated:orderTable",
            ],
        )?;
        assert_contains_all(
            "IT",
            "warning",
            &it_stats.warning_tags,
            &[
                "truncated",
                "sampleVolumeOutOfRange",
                "sampleLoopOutOfRange",
                "sampleRateOutOfRange",
                "samplePacked",
                "volumeNotPlayed",
                "effectNotPlayed",
            ],
        )?;

        assert_contains_all(
            "parse_module",
            "refusal",
            &module_stats.refusal_tags,
            &[
                "tooLarge",
                "unknownFormat",
                "xm:oldVersion",
                "xm:invalidHeader:headerSize",
                "xm:invalidHeader:channels",
                "xm:invalidHeader:songLength",
                "xm:invalidHeader:patterns",
                "xm:invalidHeader:instruments",
                "xm:invalidHeader:patternHeaderSize",
                "xm:invalidHeader:patternRows",
                "xm:invalidHeader:instrumentHeaderSize",
                "xm:invalidHeader:instrumentSamples",
                "xm:truncated:header",
                "xm:truncated:orderTable",
                "xm:truncated:pattern",
                "s3m:invalidHeader:fileType",
                "s3m:invalidHeader:sampleFormat",
                "s3m:invalidHeader:orders",
                "s3m:invalidHeader:instruments",
                "s3m:truncated:header",
                "s3m:truncated:orderTable",
                "far:invalidHeader:fileType",
                "far:invalidHeader:headerLength",
                "far:invalidHeader:orders",
                "far:truncated:header",
                "far:truncated:orderTable",
                "669:invalidHeader:sampleLength",
                "669:invalidHeader:orders",
                "669:truncated:instrument",
                "669:truncated:pattern",
                "mtm:invalidHeader:version",
                "mtm:invalidHeader:orders",
                "mtm:invalidHeader:rows",
                "mtm:invalidHeader:channels",
                "mtm:truncated:header",
                "mtm:truncated:orderTable",
                "mtm:truncated:instrument",
                "mtm:truncated:track",
                "mtm:truncated:pattern",
                "mod:invalidHeader:orders",
                "mod:invalidHeader:samples",
                "mod:truncated:pattern",
                "stm:invalidHeader:version",
                "stm:invalidHeader:patterns",
                "stm:invalidHeader:globalVolume",
                "stm:invalidHeader:instruments",
                "stm:invalidHeader:orders",
                "stm:truncated:header",
                "stm:truncated:instrument",
                "stm:truncated:orderTable",
                "ult:invalidHeader:version",
                "ult:invalidHeader:orders",
                "ult:invalidHeader:channels",
                "ult:truncated:header",
                "ult:truncated:instrument",
                "ult:truncated:orderTable",
            ],
        )?;
        assert_contains_all(
            "parse_module",
            "warning",
            &module_stats.warning_tags,
            &[
                "truncated",
                "shortHeader",
                "orderOutOfRange",
                "restartOutOfRange",
                "speedOutOfRange",
                "tempoOutOfRange",
                "globalVolumeOutOfRange",
                "keymapOutOfRange",
                "vibratoTypeOutOfRange",
                "envelopePointsOutOfRange",
                "envelopeValueOutOfRange",
                "envelopeSustainOutOfRange",
                "envelopeLoopOutOfRange",
                "sampleVolumeOutOfRange",
                "sampleLoopOutOfRange",
                "sampleRateOutOfRange",
                "samplePacked",
                "oplSilent",
                "noteOutOfRange",
                "notePastModRange",
                "volumeOutOfRange",
                "effectNotPlayed",
                "volumeNotPlayed",
            ],
        )?;

        for (name, k, c, st) in [
            ("xm", K_XM, C_XM, &xm_stats),
            ("s3m", K_S3M, C_S3M, &s3m_stats),
            ("far", K_FAR, C_FAR, &far_stats),
            ("669", K_SIX69, C_SIX69, &six69_stats),
            ("mtm", K_MTM, C_MTM, &mtm_stats),
            ("mod", K_MOD, C_MOD, &mod_stats),
            ("stm", K_STM, C_STM, &stm_stats),
            ("ult", K_ULT, C_ULT, &ult_stats),
            ("it", K_IT, C_IT, &it_stats),
        ] {
            let _ = writeln!(
                std::io::stderr(),
                "alloc_bounds [{name}]: calls={} recognized={} parsed={} refused={} peak_alloc={}B (at len={}B, K={k}, C={c}) refusals={} warnings={}",
                st.total_calls,
                st.recognized,
                st.parsed,
                st.refused,
                st.peak_alloc,
                st.peak_len,
                st.refusal_tags.len(),
                st.warning_tags.len(),
            );
        }
        let _ = writeln!(
            std::io::stderr(),
            "alloc_bounds [parse_module] seed={RNG_SEED:#x} corpus_files={total_corpus_files}: calls={} recognized={} parsed={} refused={} unrecognized={} peak_alloc={}B (at len={}B) refusals={} warnings={}",
            module_stats.total_calls,
            module_stats.recognized,
            module_stats.parsed,
            module_stats.refused,
            module_stats.unrecognized,
            module_stats.peak_alloc,
            module_stats.peak_len,
            module_stats.refusal_tags.len(),
            module_stats.warning_tags.len(),
        );

        Ok(())
    }

    pub(super) fn entry() -> ExitCode {
        match run_all() {
            Ok(()) => ExitCode::SUCCESS,
            Err(msg) => {
                let _ = writeln!(std::io::stderr(), "alloc_bounds FAIL: {msg}");
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(feature = "test-api")]
fn main() -> std::process::ExitCode {
    suite::entry()
}

#[cfg(not(feature = "test-api"))]
fn main() {}
