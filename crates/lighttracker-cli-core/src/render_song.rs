use lighttracker_encoders::ExportFormat;
use lighttracker_engine::{PassTimeline, PlaybackMode, Song, SubsongError};
use lighttracker_wav::{EXPORT_BLOCK_FRAMES, WAV_MAX_FRAMES, wav_byte_len};

use crate::descriptor::{format_descriptor, sha256_hex};
use crate::diagnostics::{
    Diagnostic, DiagnosticId, ExitClass, module_error_to_diagnostic, song_warnings,
};
use crate::options::{SongNumber, mute_warnings};
use crate::policy::{ResolvedInput, read_resolved_bytes};
use crate::ports::FsPort;
use crate::request::RenderRequest;
use crate::suggest::format_command;

const PASS_CAP_SECONDS: f64 = 3_600.0;

pub(crate) struct PreparedSong {
    pub(crate) display: String,
    pub(crate) content_digest: String,
    song: Song,
    subsong: usize,
    pub(crate) pass: PassTimeline,
    pub(crate) max_bytes: u64,
    pub(crate) warnings: Vec<Diagnostic>,
}

#[must_use]
pub(crate) fn song_extension(song: SongNumber, format: ExportFormat) -> String {
    if song == SongNumber::FIRST {
        String::from(format.extension())
    } else {
        format!(" (song {}){}", song.get(), format.extension())
    }
}

fn lossy_warning(display: &str, format: ExportFormat) -> Diagnostic {
    let id = match format {
        ExportFormat::Wav => DiagnosticId::ExportLossyWav,
        ExportFormat::Flac => DiagnosticId::ExportLossyFlac,
        ExportFormat::Mp3 => DiagnosticId::ExportLossyMp3,
        ExportFormat::Ogg => DiagnosticId::ExportLossyOgg,
    };
    let descriptor = format_descriptor(format);
    let (name, version) = (format.name(), descriptor.info.version);
    let m = format!(
        "Lossy {name} export, {} (one playthrough; see {name} descriptor v{version}).",
        descriptor.coding
    );
    Diagnostic::at(id, display, m)
}

pub(crate) fn prepare_song(
    req: &RenderRequest,
    format: ExportFormat,
    fs: &dyn FsPort,
    stdin_bytes: Option<&[u8]>,
    item: &ResolvedInput,
) -> Result<PreparedSong, Diagnostic> {
    let (display, input_bytes) = read_resolved_bytes(item, fs, stdin_bytes, ExitClass::Failed)?;
    let song = Song::open_with(&input_bytes, req.play_as)
        .map_err(|e| module_error_to_diagnostic(&display, e, ExitClass::Failed))?;
    let content_digest = sha256_hex(&input_bytes);
    drop(input_bytes);
    let rate = req.rate.get();
    let subsong = req.song.index();
    let pass = song
        .measure_subsong_pass(subsong, f64::from(rate))
        .map_err(|SubsongError::OutOfRange { count, .. }| req.song.out_of_range(&display, count))?;
    if pass.frames() == 0 {
        let m = "Measured song pass produced zero frames.";
        return Err(Diagnostic::at(DiagnosticId::InternalPanic, &display, m));
    }
    if format == ExportFormat::Wav {
        wav_byte_len(pass.frames()).map_err(|_| {
            let (f, lower) = (pass.frames(), (rate / 2).max(1).to_string());
            let over = f.saturating_sub(WAV_MAX_FRAMES);
            let m = format!(
                "Measured pass is {f} frames at {rate} Hz, exceeding WAV limit of {WAV_MAX_FRAMES}."
            );
            Diagnostic::at(DiagnosticId::TargetWavFrameLimitExceeded, &display, m)
                .with_distance(format!("{over} frames over limit"))
                .with_repair(vec![format_command(&[
                    "render", "--rate", &lower, &display,
                ])])
        })?;
    }
    let mut warnings = song_warnings(&display, &song);
    let channels = song.module().channels().get();
    warnings.extend(mute_warnings(&display, &req.muted, channels));
    if pass.seconds() >= PASS_CAP_SECONDS {
        let m = "Song pass reached the 3600-second limit and stopped there.";
        warnings.push(Diagnostic::at(
            DiagnosticId::RenderPassCappedAtOneHour,
            &display,
            m,
        ));
    }
    warnings.push(lossy_warning(&display, format));
    Ok(PreparedSong {
        display,
        content_digest,
        max_bytes: format.max_file_bytes(pass.frames(), rate),
        song,
        subsong,
        pass,
        warnings,
    })
}

pub(crate) type ByteWriter<'a> = &'a mut dyn FnMut(&[u8]) -> Result<(), Diagnostic>;

pub(crate) struct RenderSink<'a> {
    pub(crate) write: ByteWriter<'a>,
    pub(crate) write_head: Option<ByteWriter<'a>>,
}

pub(crate) fn render_blocks(
    prepared: &PreparedSong,
    req: &RenderRequest,
    format: ExportFormat,
    target: &str,
    sink: RenderSink<'_>,
) -> Result<u64, Diagnostic> {
    let (total_frames, rate) = (prepared.pass.frames(), req.rate.get());
    let w_err = |e: lighttracker_encoders::EncodeError| {
        Diagnostic::at(DiagnosticId::IoWriteFailed, target, e.to_string())
    };
    let e_err = |m: String| Diagnostic::at(DiagnosticId::InternalPanic, target, m);
    let mut encoder = format
        .encoder_with_seed(rate, req.seed.get(), Some(total_frames))
        .map_err(w_err)?;
    let early_head = encoder.head_before_body();
    let mut written = 0_u64;
    let mut write = |bytes: &[u8]| -> Result<(), Diagnostic> {
        if bytes.is_empty() {
            return Ok(());
        }
        (sink.write)(bytes)?;
        written = written.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        Ok(())
    };
    match (&early_head, sink.write_head.is_some()) {
        (Some(head), _) => write(head)?,
        (None, true) => write(&vec![0; encoder.head_len()])?,
        (None, false) => {
            let m = format!("{} needs a file it can seek back in.", format.name());
            return Err(e_err(m));
        }
    }
    let mut engine = prepared
        .song
        .engine_for_subsong(
            prepared.subsong,
            f64::from(rate),
            PlaybackMode::Pass,
            Some(&prepared.pass),
        )
        .map_err(|e| e_err(e.to_string()))?;
    engine
        .set_stereo_separation(req.stereo_separation.get())
        .map_err(|e| e_err(e.to_string()))?;
    engine.set_interpolation(req.interpolation);
    engine.set_mod_filter(req.mod_filter);
    for ch in &req.muted {
        engine.set_muted(ch.zero_based_index(), true);
    }
    let n = EXPORT_BLOCK_FRAMES;
    let (mut left, mut right) = (vec![0.0; n], vec![0.0; n]);
    let mut bytes = Vec::with_capacity(n.saturating_mul(4));
    let (mut rendered, block_u64) = (0_u64, u64::try_from(n).unwrap_or(u64::MAX));
    while rendered < total_frames {
        let count_u64 = total_frames.saturating_sub(rendered).min(block_u64);
        let count = usize::try_from(count_u64).unwrap_or(n);
        engine
            .render(&mut left, &mut right, count, 0)
            .map_err(|e| e_err(e.to_string()))?;
        bytes.clear();
        let (Some(sl), Some(sr)) = (left.get(..count), right.get(..count)) else {
            return Err(e_err(String::from("Render buffer shorter than block.")));
        };
        encoder.write_into(sl, sr, &mut bytes).map_err(w_err)?;
        write(&bytes)?;
        rendered = rendered.saturating_add(count_u64);
    }
    bytes.clear();
    let head = encoder.finish_into(&mut bytes).map_err(w_err)?;
    write(&bytes)?;
    match (early_head, sink.write_head) {
        (Some(early), _) if early == head => Ok(written),
        (Some(_), _) => Err(e_err(String::from(
            "The head written first differs from the encoder's last.",
        ))),
        (None, Some(write_head)) => write_head(&head).map(|()| written),
        (None, None) => Err(e_err(String::from("No head sink."))),
    }
}
