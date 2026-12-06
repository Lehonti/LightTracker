use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleFormat {
    Xm,
    S3m,
    Mtm,
    Six69,
    Stm,
    Ult,
    Far,
    Mod,
    It,
}

/// All formats in canonical declaration order (differs from [`READ_FORMATS`] precedence).
pub const MODULE_FORMATS: [ModuleFormat; 9] = [
    ModuleFormat::Xm,
    ModuleFormat::S3m,
    ModuleFormat::Mtm,
    ModuleFormat::Six69,
    ModuleFormat::Stm,
    ModuleFormat::Ult,
    ModuleFormat::Far,
    ModuleFormat::Mod,
    ModuleFormat::It,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatDescriptor {
    format: ModuleFormat,
    short_name: &'static str,
    tracker_name: &'static str,
    extension: &'static str,
    media_types: &'static [&'static str],
}

impl FormatDescriptor {
    #[must_use]
    pub const fn format(&self) -> ModuleFormat {
        self.format
    }

    #[must_use]
    pub const fn short_name(&self) -> &'static str {
        self.short_name
    }

    #[must_use]
    pub const fn tracker_name(&self) -> &'static str {
        self.tracker_name
    }

    /// Lowercase extension with leading dot (e.g. `".xm"`).
    #[must_use]
    pub const fn extension(&self) -> &'static str {
        self.extension
    }

    #[must_use]
    pub const fn primary_media_type(&self) -> &'static str {
        match self.media_types {
            [first, ..] => first,
            [] => "",
        }
    }

    /// Non-empty MIME list, preferred first.
    #[must_use]
    pub const fn media_types(&self) -> &'static [&'static str] {
        self.media_types
    }
}

/// Readable formats in exact signature-detection precedence order.
pub const READ_FORMATS: [FormatDescriptor; 9] = [
    FormatDescriptor {
        format: ModuleFormat::Xm,
        short_name: "xm",
        tracker_name: "FastTracker 2",
        extension: ".xm",
        media_types: &["audio/x-xm", "audio/xm"],
    },
    FormatDescriptor {
        format: ModuleFormat::S3m,
        short_name: "s3m",
        tracker_name: "Scream Tracker 3",
        extension: ".s3m",
        media_types: &["audio/x-s3m", "audio/s3m"],
    },
    FormatDescriptor {
        format: ModuleFormat::Mtm,
        short_name: "mtm",
        tracker_name: "MultiTracker",
        extension: ".mtm",
        media_types: &["audio/x-mtm"],
    },
    FormatDescriptor {
        format: ModuleFormat::Stm,
        short_name: "stm",
        tracker_name: "Scream Tracker 2",
        extension: ".stm",
        media_types: &["audio/x-stm"],
    },
    FormatDescriptor {
        format: ModuleFormat::Ult,
        short_name: "ult",
        tracker_name: "UltraTracker",
        extension: ".ult",
        media_types: &["audio/x-ult"],
    },
    FormatDescriptor {
        format: ModuleFormat::Far,
        short_name: "far",
        tracker_name: "Farandole Composer",
        extension: ".far",
        media_types: &["audio/x-far"],
    },
    FormatDescriptor {
        format: ModuleFormat::It,
        short_name: "it",
        tracker_name: "Impulse Tracker",
        extension: ".it",
        media_types: &["audio/x-it"],
    },
    FormatDescriptor {
        format: ModuleFormat::Mod,
        short_name: "mod",
        tracker_name: "ProTracker",
        extension: ".mod",
        media_types: &["audio/x-mod", "audio/mod"],
    },
    FormatDescriptor {
        format: ModuleFormat::Six69,
        short_name: "669",
        tracker_name: "Composer 669",
        extension: ".669",
        media_types: &["audio/x-669"],
    },
];

/// Extensions with leading dots, in [`READ_FORMATS`] order.
pub const MODULE_EXTENSIONS: [&str; 9] = [
    ".xm", ".s3m", ".mtm", ".stm", ".ult", ".far", ".it", ".mod", ".669",
];

impl ModuleFormat {
    #[must_use]
    pub const fn descriptor(self) -> &'static FormatDescriptor {
        match self {
            Self::Xm => &READ_FORMATS[0],
            Self::S3m => &READ_FORMATS[1],
            Self::Mtm => &READ_FORMATS[2],
            Self::Stm => &READ_FORMATS[3],
            Self::Ult => &READ_FORMATS[4],
            Self::Far => &READ_FORMATS[5],
            Self::It => &READ_FORMATS[6],
            Self::Mod => &READ_FORMATS[7],
            Self::Six69 => &READ_FORMATS[8],
        }
    }

    #[must_use]
    pub const fn short_name(self) -> &'static str {
        self.descriptor().short_name()
    }

    #[must_use]
    pub const fn tracker_name(self) -> &'static str {
        self.descriptor().tracker_name()
    }

    /// Lowercase extension with leading dot (e.g. `".xm"`).
    #[must_use]
    pub const fn extension(self) -> &'static str {
        self.descriptor().extension()
    }

    #[must_use]
    pub const fn primary_media_type(self) -> &'static str {
        self.descriptor().primary_media_type()
    }

    #[must_use]
    pub const fn media_types(self) -> &'static [&'static str] {
        self.descriptor().media_types()
    }
}

fn listed(items: &[String]) -> String {
    let Some((last, head)) = items.split_last() else {
        return String::new();
    };
    if head.is_empty() {
        return last.clone();
    }
    let mut out = head.join(", ");
    out.push_str(" and ");
    out.push_str(last);
    out
}

/// Prose list of tracker names in [`READ_FORMATS`] order.
#[must_use]
pub fn read_trackers_words() -> String {
    let names: Vec<String> = READ_FORMATS
        .iter()
        .map(|desc| String::from(desc.tracker_name()))
        .collect();
    listed(&names)
}

/// Prose list of `"<tracker> (<ext>)"` in [`READ_FORMATS`] order.
#[must_use]
pub fn read_formats_words() -> String {
    let items: Vec<String> = READ_FORMATS
        .iter()
        .map(|desc| {
            let mut s = String::from(desc.tracker_name());
            s.push_str(" (");
            s.push_str(desc.extension());
            s.push(')');
            s
        })
        .collect();
    listed(&items)
}

/// Comma-separated HTML `<input accept>` list of extensions and MIME types.
#[must_use]
pub fn file_input_accept() -> String {
    let mut parts = Vec::with_capacity(20);
    for desc in &READ_FORMATS {
        parts.push(desc.extension());
        parts.extend_from_slice(desc.media_types());
    }
    parts.join(",")
}

const fn bytes_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut lhs = left;
    let mut rhs = right;
    while let (Some((&lb, ltail)), Some((&rb, rtail))) = (lhs.split_first(), rhs.split_first()) {
        if lb != rb {
            return false;
        }
        lhs = ltail;
        rhs = rtail;
    }
    true
}

const fn strip_leading_dot(ext: &'static str) -> &'static str {
    match ext.as_bytes().split_first() {
        Some((&b'.', rest)) => match core::str::from_utf8(rest) {
            Ok(stripped) => stripped,
            Err(_) => ext,
        },
        Some(_) | None => ext,
    }
}

const fn contains_in_prefix(items: &[&str], count: usize, needle: &str) -> bool {
    let mut rest = items;
    let mut seen = 0_usize;
    while seen < count {
        let Some((&item, tail)) = rest.split_first() else {
            break;
        };
        if bytes_eq(item.as_bytes(), needle.as_bytes()) {
            return true;
        }
        rest = tail;
        seen += 1;
    }
    false
}

const fn push_unique<const N: usize>(
    out: &mut [&'static str; N],
    len: &mut usize,
    value: &'static str,
) {
    if contains_in_prefix(out.as_slice(), *len, value) {
        return;
    }
    let mut rem = *len;
    let mut cursor = out.as_mut_slice();
    while let Some((slot, tail)) = cursor.split_first_mut() {
        if rem == 0 {
            *slot = value;
            *len += 1;
            return;
        }
        rem -= 1;
        cursor = tail;
    }
}

const fn count_unique_extensions(formats: &[FormatDescriptor]) -> usize {
    let mut count = 0_usize;
    let mut outer = formats;
    let mut outer_idx = 0_usize;
    while let Some((desc, outer_tail)) = outer.split_first() {
        let ext = strip_leading_dot(desc.extension());
        let mut dup = false;
        let mut prev = formats;
        let mut prev_idx = 0_usize;
        while prev_idx < outer_idx {
            let Some((prev_desc, prev_tail)) = prev.split_first() else {
                break;
            };
            if bytes_eq(
                strip_leading_dot(prev_desc.extension()).as_bytes(),
                ext.as_bytes(),
            ) {
                dup = true;
                break;
            }
            prev = prev_tail;
            prev_idx += 1;
        }
        if !dup {
            count += 1;
        }
        outer = outer_tail;
        outer_idx += 1;
    }
    count
}

const fn collect_unique_extensions<const N: usize>(
    formats: &[FormatDescriptor],
) -> [&'static str; N] {
    let mut out = [""; N];
    let mut len = 0_usize;
    let mut rest = formats;
    while let Some((desc, tail)) = rest.split_first() {
        push_unique(&mut out, &mut len, strip_leading_dot(desc.extension()));
        rest = tail;
    }
    out
}

const fn media_type_seen_before(
    formats: &[FormatDescriptor],
    outer_idx: usize,
    current_types: &[&str],
    inner_idx: usize,
    needle: &str,
) -> bool {
    let mut prev = formats;
    let mut prev_idx = 0_usize;
    while prev_idx < outer_idx {
        let Some((prev_desc, prev_tail)) = prev.split_first() else {
            break;
        };
        let mut prev_types = prev_desc.media_types();
        while let Some((&mt, mt_tail)) = prev_types.split_first() {
            if bytes_eq(mt.as_bytes(), needle.as_bytes()) {
                return true;
            }
            prev_types = mt_tail;
        }
        prev = prev_tail;
        prev_idx += 1;
    }
    contains_in_prefix(current_types, inner_idx, needle)
}

const fn count_unique_media_types(formats: &[FormatDescriptor]) -> usize {
    let mut count = 0_usize;
    let mut outer = formats;
    let mut outer_idx = 0_usize;
    while let Some((desc, outer_tail)) = outer.split_first() {
        let all_types = desc.media_types();
        let mut inner = all_types;
        let mut inner_idx = 0_usize;
        while let Some((&mt, inner_tail)) = inner.split_first() {
            if !media_type_seen_before(formats, outer_idx, all_types, inner_idx, mt) {
                count += 1;
            }
            inner = inner_tail;
            inner_idx += 1;
        }
        outer = outer_tail;
        outer_idx += 1;
    }
    count
}

const fn collect_unique_media_types<const N: usize>(
    formats: &[FormatDescriptor],
) -> [&'static str; N] {
    let mut out = [""; N];
    let mut len = 0_usize;
    let mut outer = formats;
    while let Some((desc, outer_tail)) = outer.split_first() {
        let mut inner = desc.media_types();
        while let Some((&mt, inner_tail)) = inner.split_first() {
            push_unique(&mut out, &mut len, mt);
            inner = inner_tail;
        }
        outer = outer_tail;
    }
    out
}

const UNIQUE_EXTENSION_COUNT: usize = count_unique_extensions(&READ_FORMATS);
const UNIQUE_EXTENSIONS_ARRAY: [&str; UNIQUE_EXTENSION_COUNT] =
    collect_unique_extensions(&READ_FORMATS);

/// Unique lowercase extensions without leading dots, in [`READ_FORMATS`] order.
pub const SUPPORTED_EXTENSIONS: &[&str] = &UNIQUE_EXTENSIONS_ARRAY;

const UNIQUE_MEDIA_TYPE_COUNT: usize = count_unique_media_types(&READ_FORMATS);
const UNIQUE_MEDIA_TYPES_ARRAY: [&str; UNIQUE_MEDIA_TYPE_COUNT] =
    collect_unique_media_types(&READ_FORMATS);

/// Unique MIME types in [`READ_FORMATS`] order.
pub const SUPPORTED_MEDIA_TYPES: &[&str] = &UNIQUE_MEDIA_TYPES_ARRAY;

#[cfg(test)]
mod tests {
    use super::{
        FormatDescriptor, ModuleFormat, READ_FORMATS, SUPPORTED_EXTENSIONS, SUPPORTED_MEDIA_TYPES,
        collect_unique_extensions, collect_unique_media_types, count_unique_extensions,
        count_unique_media_types,
    };

    #[test]
    fn supported_lists_derive_dotless_extensions_and_media_types_from_read_formats() {
        assert_eq!(
            SUPPORTED_EXTENSIONS,
            &["xm", "s3m", "mtm", "stm", "ult", "far", "it", "mod", "669"]
        );
        assert_eq!(
            SUPPORTED_MEDIA_TYPES,
            &[
                "audio/x-xm",
                "audio/xm",
                "audio/x-s3m",
                "audio/s3m",
                "audio/x-mtm",
                "audio/x-stm",
                "audio/x-ult",
                "audio/x-far",
                "audio/x-it",
                "audio/x-mod",
                "audio/mod",
                "audio/x-669",
            ]
        );
        assert_eq!(SUPPORTED_EXTENSIONS.len(), READ_FORMATS.len());
    }

    #[test]
    fn dedup_helpers_drop_duplicate_extensions_and_media_types_in_order() {
        const SYNTHETIC: [FormatDescriptor; 4] = [
            FormatDescriptor {
                format: ModuleFormat::Xm,
                short_name: "xm",
                tracker_name: "FastTracker 2",
                extension: ".xm",
                media_types: &["audio/x-xm", "audio/xm", "audio/x-xm"],
            },
            FormatDescriptor {
                format: ModuleFormat::Mod,
                short_name: "mod",
                tracker_name: "ProTracker",
                extension: ".mod",
                media_types: &["audio/x-mod", "audio/mod"],
            },
            FormatDescriptor {
                format: ModuleFormat::Mtm,
                short_name: "mtm",
                tracker_name: "MultiTracker",
                extension: ".xm",
                media_types: &["audio/x-mod", "audio/x-mtm", "audio/xm"],
            },
            FormatDescriptor {
                format: ModuleFormat::S3m,
                short_name: "s3m",
                tracker_name: "Scream Tracker 3",
                extension: "mod",
                media_types: &["audio/x-s3m", "audio/mod"],
            },
        ];

        const EXT_LEN: usize = count_unique_extensions(&SYNTHETIC);
        const EXTS: [&str; EXT_LEN] = collect_unique_extensions(&SYNTHETIC);
        const MT_LEN: usize = count_unique_media_types(&SYNTHETIC);
        const MTS: [&str; MT_LEN] = collect_unique_media_types(&SYNTHETIC);

        assert_eq!(EXTS, ["xm", "mod"]);
        assert_eq!(
            MTS,
            [
                "audio/x-xm",
                "audio/xm",
                "audio/x-mod",
                "audio/mod",
                "audio/x-mtm",
                "audio/x-s3m",
            ]
        );
    }
}
