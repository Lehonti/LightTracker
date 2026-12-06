use lighttracker_encoders::ExportFormat;
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DescriptorInfo {
    pub(crate) name: &'static str,
    pub(crate) version: u32,
    fidelity: &'static str,
    pub sha256: &'static str,
}

impl DescriptorInfo {
    #[must_use]
    fn pin(&self) -> String {
        format!(
            "{}@{}:{}",
            self.name,
            self.version,
            self.sha256.get(..12).unwrap_or(self.sha256)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatDescriptor {
    pub info: DescriptorInfo,
    pub(crate) coding: &'static str,
    /// Exact UTF-8 LF text hashed by [`DescriptorInfo::sha256`].
    pub text: &'static str,
    pub(crate) loss_lines: &'static [&'static str],
}

macro_rules! render_supports {
    () => {
        concat!(
            "                      a single pass of the song --song names (default 1); channel mutes;\n",
            "                      stereo separation 0..=200%; interpolation none|linear|cubic;\n",
            "                      MOD filter off|a500|a1200; compatibility mode tracker|openmpt\n",
        )
    };
}

macro_rules! render_degrades {
    ($metadata:literal) => {
        concat!(
            "  export degrades:    module structure -> stereo waveform (\"patterns, notes, instruments, samples, envelopes, effects, and order list are mixed down and not recoverable\")\n",
            "                      multi-channel audio -> 2-channel stereo (\"per-channel separation is mixed down\")\n",
            "                      looping song -> single pass (\"play stops at end of pass 1, capped at 3600 s\")\n",
            "                      other sub-songs -> omitted (\"one song per render, the one --song names\")\n",
            "                      module metadata -> omitted (\"title, tracker name, and instrument names are not written to ",
            $metadata,
            "\")\n",
        )
    };
}

macro_rules! render_import {
    ($format:literal) => {
        concat!(
            "  import supports:    none (",
            $format,
            " is export-only; input modules are read by the engine's tracker parsers)\n",
            "  import assumes:     none (each module parser repair is reported per run as a ParseWarning diagnostic)\n",
        )
    };
}

const PCM_LOSSES: &[&str] = &[
    "Module layout, notes, instruments, and text are mixed to stereo audio.",
    "Renders one playthrough (no looping); audio is soft-clipped and dithered to 16-bit PCM.",
];

pub const WAV_DESCRIPTOR: FormatDescriptor = FormatDescriptor {
    info: DescriptorInfo {
        name: "wav",
        version: 1,
        fidelity: "lossy",
        sha256: "793a05f16ac7f0b07a8d19502692874aaa77b401af2c0ae0edc667e78e2b1247",
    },
    coding: "16-bit stereo PCM",
    text: concat!(
        "format wav (descriptor version 1, lossy)\n",
        "  export supports:    stereo 16-bit signed little-endian PCM (RIFF/WAVE, 44-byte header);\n",
        "                      integer sample rates 1..=1073741823 Hz (default 48000 Hz);\n",
        render_supports!(),
        render_degrades!("RIFF chunks"),
        "                      floating-point peaks -> tanh soft-clipped (\"asymptotic soft clip ahead of quantization\")\n",
        "                      32-bit float samples -> 16-bit PCM with TPDF dither (\"rounded with xorshift32 TPDF dither and clamped to -32768..=32767\")\n",
        render_import!("WAV"),
        "  document limits:    max frames 1073741814 (4294967256 PCM bytes; 32-bit RIFF chunk limit);\n",
        "                      single pass capped at 3600 s; input module capped at 67108864 bytes (64 MiB)\n",
    ),
    loss_lines: PCM_LOSSES,
};

const FLAC_DESCRIPTOR: FormatDescriptor = FormatDescriptor {
    info: DescriptorInfo {
        name: "flac",
        version: 1,
        fidelity: "lossy",
        sha256: "de20e051c5b62c9c49db0d645e21213321788ffcdfca491d1f6055c77abd4722",
    },
    coding: "16-bit stereo, compressed without loss",
    text: concat!(
        "format flac (descriptor version 1, lossy)\n",
        "  export supports:    stereo 16-bit FLAC (RFC 9639; STREAMINFO with the frame count and MD5), as the web page writes it;\n",
        "                      blocks of 4096 frames, each in its smallest of independent, left/side, side/right, and mid/side;\n",
        "                      subframes the smallest of CONSTANT, VERBATIM, FIXED 0-4, and LPC 1-8 with partitioned Rice residuals;\n",
        "                      integer sample rates 1..=1048575 Hz (default 48000 Hz);\n",
        render_supports!(),
        render_degrades!("VORBIS_COMMENT blocks"),
        "                      floating-point peaks -> tanh soft-clipped (\"asymptotic soft clip ahead of quantization\")\n",
        "                      32-bit float samples -> 16-bit PCM with TPDF dither (\"the WAV export's samples, coded without further loss\")\n",
        render_import!("FLAC"),
        "  document limits:    max frames 68719476735 (36-bit STREAMINFO sample count);\n",
        "                      single pass capped at 3600 s; input module capped at 67108864 bytes (64 MiB)\n",
    ),
    loss_lines: PCM_LOSSES,
};

const MP3_DESCRIPTOR: FormatDescriptor = FormatDescriptor {
    info: DescriptorInfo {
        name: "mp3",
        version: 1,
        fidelity: "lossy",
        sha256: "db247abf19992d11229520f1581451bceb43df66af3d584edf99c1ccc44f2088",
    },
    coding: "320 kbit/s",
    text: concat!(
        "format mp3 (descriptor version 1, lossy)\n",
        "  export supports:    MPEG-1 Layer III at a constant 320 kbit/s, as the web page writes it; no bit reservoir;\n",
        "                      each frame left/right or mid/side stereo, whichever needs fewer bits at the same step;\n",
        "                      an Info + LAME frame first (frame count, encoder delay, and padding for gapless decoders);\n",
        "                      sample rates 32000, 44100, or 48000 Hz (default 48000 Hz);\n",
        render_supports!(),
        render_degrades!("ID3 tags"),
        "                      32-bit float samples -> quantized MDCT lines (\"the finest steps that fit each 320 kbit/s frame, least squared error first; no psychoacoustic model, no dither\")\n",
        render_import!("MP3"),
        "  document limits:    single pass capped at 3600 s; input module capped at 67108864 bytes (64 MiB)\n",
    ),
    loss_lines: &[
        "Module layout, notes, instruments, and text are mixed to stereo audio.",
        "Renders one playthrough (no looping); audio is coded as 320 kbit/s MP3, which discards detail.",
    ],
};

const OGG_DESCRIPTOR: FormatDescriptor = FormatDescriptor {
    info: DescriptorInfo {
        name: "ogg",
        version: 1,
        fidelity: "lossy",
        sha256: "55cc8736b1955ddb1e363ad7e30ab57b9f328fe9c32e8661fab0be2c5c03cbaa",
    },
    coding: "quality 10",
    text: concat!(
        "format ogg (descriptor version 1, lossy)\n",
        "  export supports:    Ogg Vorbis I at VBR quality 10, 2 channels, stream serial 0x4c54, as the web page writes it;\n",
        "                      libvorbis and libogg from the page's ogg.wasm (wasm-media-encoders 0.7.0), run in wasmi;\n",
        "                      integer sample rates 1..=200000 Hz (default 48000 Hz);\n",
        render_supports!(),
        render_degrades!("Vorbis comments"),
        "                      32-bit float samples -> Vorbis floor and residue coding (\"libvorbis's psychoacoustic model at its highest quality; no dither\")\n",
        render_import!("Ogg Vorbis"),
        "  document limits:    single pass capped at 3600 s; input module capped at 67108864 bytes (64 MiB)\n",
    ),
    loss_lines: &[
        "Module layout, notes, instruments, and text are mixed to stereo audio.",
        "Renders one playthrough (no looping); audio is coded as Ogg Vorbis at quality 10, which discards detail.",
    ],
};

pub(crate) const RENDER_SUMMARY: &str = if cfg!(feature = "vorbis") {
    "Turn modules into WAV, FLAC, MP3, or Ogg Vorbis files"
} else {
    "Turn modules into WAV, FLAC, or MP3 files"
};
pub(crate) const RENDER_HELP_SUMMARY: &str = if cfg!(feature = "vorbis") {
    "Convert modules to WAV, FLAC, MP3, or Ogg Vorbis files"
} else {
    "Convert modules to WAV, FLAC, or MP3 files"
};

#[must_use]
pub(crate) const fn format_descriptor(format: ExportFormat) -> &'static FormatDescriptor {
    match format {
        ExportFormat::Wav => &WAV_DESCRIPTOR,
        ExportFormat::Flac => &FLAC_DESCRIPTOR,
        ExportFormat::Mp3 => &MP3_DESCRIPTOR,
        ExportFormat::Ogg => &OGG_DESCRIPTOR,
    }
}

/// Descriptor summaries for formats compiled into this build, in format order.
#[must_use]
pub fn all_descriptor_infos() -> Vec<DescriptorInfo> {
    ExportFormat::ALL
        .into_iter()
        .filter(|format| format.is_available())
        .map(|format| format_descriptor(format).info)
        .collect()
}

/// Provenance pins (`<name>@<ver>:<sha256[..12]>`) for compiled-in formats.
#[must_use]
pub fn descriptor_pins() -> Vec<String> {
    ExportFormat::ALL
        .into_iter()
        .filter(|format| format.is_available())
        .map(|format| format_descriptor(format).info.pin())
        .collect()
}

/// Lowercase hex SHA-256 digest.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use core::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_descriptor_matches_its_pinned_sha256_and_names_its_format() {
        for format in ExportFormat::ALL {
            let descriptor = format_descriptor(format);
            assert_eq!(
                sha256_hex(descriptor.text.as_bytes()),
                descriptor.info.sha256,
                "{}",
                format.key()
            );
            assert_eq!(descriptor.info.name, format.key());
            assert_eq!(descriptor.info.fidelity, "lossy");
            assert!(descriptor.text.starts_with(&format!(
                "format {} (descriptor version {}, lossy)\n",
                format.key(),
                descriptor.info.version
            )));
            assert!(
                descriptor
                    .text
                    .contains(&format!("sample rates {}", rate_span(format))),
                "{}",
                format.key()
            );
        }
        assert_eq!(
            Some(WAV_DESCRIPTOR.info.pin()),
            WAV_DESCRIPTOR
                .info
                .sha256
                .get(..12)
                .map(|short| format!("wav@1:{short}"))
        );
    }

    fn rate_span(format: ExportFormat) -> String {
        let words = format.rate_words();
        match words.split_once(" to ") {
            Some((low, high)) => format!("{low}..={}", high.trim_end_matches(" Hz")),
            None => words
                .replace(" or ", ", or ")
                .trim_end_matches(" Hz")
                .to_owned(),
        }
    }

    #[test]
    fn available_descriptors_and_pins_match_compiled_features() {
        let infos = all_descriptor_infos();
        let pins = descriptor_pins();
        let expected_ogg = ExportFormat::Ogg.is_available();
        assert_eq!(infos.iter().any(|info| info.name == "ogg"), expected_ogg);
        assert_eq!(pins.iter().any(|pin| pin.starts_with("ogg@")), expected_ogg);
        assert_eq!(infos.len(), pins.len());
    }
}
