use lighttracker_engine::{
    FormatDescriptor, InterpolationMode, ModFilter, ModuleFormat, PlayAs, PlaybackMode,
    READ_FORMATS,
};

/// C99 decoder interface version; incremented on any binary or semantic ABI change.
pub const LT_INTERFACE_VERSION: u32 = 1;

/// Call succeeded.
pub const LT_OK: i32 = 0;
/// Required pointer was null, or a null buffer was paired with a non-zero length.
pub const LT_ERR_NULL: i32 = 1;
/// Non-null pointer was not aligned for its target type.
pub const LT_ERR_ALIGN: i32 = 2;
/// Scalar argument value was not valid (unknown selector/mode, NaN, or inconsistent length).
pub const LT_ERR_INVALID_ARG: i32 = 3;
/// Index exceeded its collection length or byte length exceeded `PTRDIFF_MAX`.
pub const LT_ERR_OUT_OF_RANGE: i32 = 4;
/// Caller-provided output buffer was smaller than the required string length plus NUL.
pub const LT_ERR_BUFFER_TOO_SMALL: i32 = 5;
/// Input bytes carried no recognized module format signature.
pub const LT_ERR_UNKNOWN_FORMAT: i32 = 6;
/// Input byte length exceeded the engine's maximum supported module size (64 MiB = 67,108,864 bytes).
pub const LT_ERR_TOO_LARGE: i32 = 7;
/// Input matched a recognized format signature, but the format parser refused it.
pub const LT_ERR_REFUSED: i32 = 8;
/// Sample rate was zero.
pub const LT_ERR_INVALID_RATE: i32 = 9;
/// Playback-only function was called on a handle that has not yet been started.
pub const LT_ERR_NOT_STARTED: i32 = 10;
/// Handle entered the faulted state after an earlier caught unwind; only `lt_close` may follow.
pub const LT_ERR_FAULTED: i32 = 11;
/// An internal Rust unwind was caught at the C boundary; handle (if any) is now faulted.
pub const LT_ERR_PANIC: i32 = 12;

/// Prefix recognition settled: input is not a readable module (or exceeds the size limit).
pub const LT_PROBE_NO: i32 = 0;
/// Prefix recognition settled: input matches a readable module format.
pub const LT_PROBE_YES: i32 = 1;
/// Prefix recognition needs more leading bytes before settling.
pub const LT_PROBE_MORE: i32 = 2;

/// Format metadata selector for the short lowercase format name.
pub const LT_FMT_SHORT_NAME: u32 = 0;
/// Format metadata selector for the originating tracker display name.
pub const LT_FMT_TRACKER_NAME: u32 = 1;
/// Format metadata selector for the dotless lowercase file extension.
pub const LT_FMT_EXTENSION: u32 = 2;

/// Playback mode: play one pass and stop at the end.
pub const LT_MODE_ONCE: u32 = 0;
/// Playback mode: continue looping across pass wraps without stopping. On a self-repeat wrap, playback jumps
/// seamlessly to the repeated row's pass-1 frame (`out_frame` resets to that frame, so passes 2+ can be shorter
/// than pass 1 when the song has an intro). When a later song (`song_index >= 1`) reaches an earlier song's
/// visited row or the 3,600-second pass cap, playback resets to `(start_order, 0)` with `out_frame = 0`
/// (preserving mutes, mode, stereo separation, interpolation, gain, and MOD filter).
pub const LT_MODE_LOOP: u32 = 1;

/// Sample interpolation mode: nearest sample frame (floor of position).
pub const LT_INTERP_NONE: u32 = 0;
/// Sample interpolation mode: linear interpolation between adjacent frames (default).
pub const LT_INTERP_LINEAR: u32 = 1;
/// Sample interpolation mode: 4-point Catmull-Rom cubic interpolation.
pub const LT_INTERP_CUBIC: u32 = 2;

/// MOD output filter: none, every song's mixed frame as it is (default).
pub const LT_MOD_FILTER_OFF: u32 = 0;
/// MOD output filter: A500 analog stage, a one-pole RC low-pass at 4,900 Hz and, while
/// the song's `E0x` holds it on, the LED filter (a second-order low-pass at 3,275 Hz). Other formats play unfiltered.
pub const LT_MOD_FILTER_A500: u32 = 1;
/// MOD output filter: A1200 analog stage, a one-pole RC low-pass at 32,000 Hz and,
/// while the song's `E0x` holds it on, the LED filter (a second-order low-pass at 3,275 Hz). Other formats play
/// unfiltered.
pub const LT_MOD_FILTER_A1200: u32 = 2;

/// Compatibility mode: play each format by its own tracker's rules (default).
pub const LT_PLAY_AS_TRACKER: u32 = 0;
/// Compatibility mode: play as OpenMPT's player (`libopenmpt` 0.7.3) plays the file, including its saving-program
/// heuristics and compatibility flips.
pub const LT_PLAY_AS_OPENMPT: u32 = 1;

#[cfg(feature = "test-fault")]
pub(crate) const TEST_FAULT_SENTINEL: u32 = 0x4C54_FA17;

#[cfg(feature = "test-overflow")]
pub(crate) const TEST_OVERFLOW_ARM_SENTINEL: u32 = 0x4C54_0F10;

pub(crate) const fn mode_from_c(mode: u32) -> Result<PlaybackMode, i32> {
    match mode {
        LT_MODE_ONCE => Ok(PlaybackMode::Pass),
        LT_MODE_LOOP => Ok(PlaybackMode::Loop),
        _ => Err(LT_ERR_INVALID_ARG),
    }
}

fn enum_from_c<T>(raw: u32, decode: fn(u8) -> Option<T>) -> Result<T, i32> {
    u8::try_from(raw)
        .ok()
        .and_then(decode)
        .ok_or(LT_ERR_INVALID_ARG)
}

pub(crate) fn interp_from_c(mode: u32) -> Result<InterpolationMode, i32> {
    enum_from_c(mode, InterpolationMode::from_u8)
}

pub(crate) fn mod_filter_from_c(model: u32) -> Result<ModFilter, i32> {
    enum_from_c(model, ModFilter::from_u8)
}

pub(crate) fn play_as_from_c(mode: u32) -> Result<PlayAs, i32> {
    enum_from_c(mode, PlayAs::from_u8)
}

// Append-only C ABI format index order, decoupled from `READ_FORMATS` probe order.
pub(crate) const ABI_FORMAT_ORDER: [ModuleFormat; 9] = [
    ModuleFormat::Xm,
    ModuleFormat::S3m,
    ModuleFormat::Mtm,
    ModuleFormat::Stm,
    ModuleFormat::Ult,
    ModuleFormat::Far,
    ModuleFormat::It,
    ModuleFormat::Mod,
    ModuleFormat::Six69,
];

pub(crate) const fn format_index_of(format: ModuleFormat) -> u32 {
    match format {
        ModuleFormat::Xm => 0,
        ModuleFormat::S3m => 1,
        ModuleFormat::Mtm => 2,
        ModuleFormat::Stm => 3,
        ModuleFormat::Ult => 4,
        ModuleFormat::Far => 5,
        ModuleFormat::It => 6,
        ModuleFormat::Mod => 7,
        ModuleFormat::Six69 => 8,
    }
}

fn format_descriptor_in(
    format_index: u32,
    descriptors: &[FormatDescriptor],
) -> Result<&FormatDescriptor, i32> {
    let idx = u32_to_usize(format_index)?;
    let &format = ABI_FORMAT_ORDER.get(idx).ok_or(LT_ERR_OUT_OF_RANGE)?;
    descriptors
        .iter()
        .find(|desc| desc.format() == format)
        .ok_or(LT_ERR_OUT_OF_RANGE)
}

pub(crate) fn format_descriptor_by_abi_index(
    format_index: u32,
) -> Result<&'static FormatDescriptor, i32> {
    format_descriptor_in(format_index, &READ_FORMATS)
}

pub(crate) fn usize_to_u32(val: usize) -> Result<u32, i32> {
    u32::try_from(val).map_err(|_| LT_ERR_OUT_OF_RANGE)
}

pub(crate) fn u32_to_usize(val: u32) -> Result<usize, i32> {
    usize::try_from(val).map_err(|_| LT_ERR_OUT_OF_RANGE)
}

pub(crate) fn usize_to_u64(val: usize) -> u64 {
    u64::try_from(val).unwrap_or(u64::MAX)
}

#[expect(
    clippy::as_conversions,
    reason = "Engine::seek_frame accepts f64 frame target"
)]
pub(crate) const fn u64_to_f64(val: u64) -> f64 {
    val as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_format_indices_do_not_depend_on_probe_slice_order() {
        let mut reversed = READ_FORMATS;
        reversed.reverse();
        for (expected_idx, &format) in ABI_FORMAT_ORDER.iter().enumerate() {
            let idx = format_index_of(format);
            assert_eq!(usize::try_from(idx), Ok(expected_idx));
            let resolved = format_descriptor_in(idx, &reversed);
            assert_eq!(resolved.map(FormatDescriptor::format), Ok(format));
        }
        assert_eq!(
            format_descriptor_in(
                u32::try_from(ABI_FORMAT_ORDER.len()).unwrap_or(99),
                &reversed
            ),
            Err(LT_ERR_OUT_OF_RANGE)
        );
    }
}
