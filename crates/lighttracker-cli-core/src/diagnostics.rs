use core::fmt;

use lighttracker_engine::{
    FarRefusal, FilePart, FormatRefusal, ItRefusal, MODULE_MAX_BYTES, ModRefusal, ModuleError,
    MtmRefusal, ParseWarning, READ_FORMATS, S3mField, S3mRefusal, Six69Refusal, Song, StmRefusal,
    UltRefusal, XmRefusal,
};
use serde::{Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitClass {
    Success,
    Failed,
    Usage,
    TargetRefused,
    VerdictFailed,
    Environment,
    Internal,
    SignalInt,
    ClosedPipe,
    SignalTerm,
}

pub const ALL_EXIT_CLASSES: [ExitClass; 10] = [
    ExitClass::Success,
    ExitClass::Failed,
    ExitClass::Usage,
    ExitClass::TargetRefused,
    ExitClass::VerdictFailed,
    ExitClass::Environment,
    ExitClass::Internal,
    ExitClass::SignalInt,
    ExitClass::ClosedPipe,
    ExitClass::SignalTerm,
];

impl ExitClass {
    /// Canonical `snake_case` wire label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failed => "failed",
            Self::Usage => "usage",
            Self::TargetRefused => "target_refused",
            Self::VerdictFailed => "verdict_failed",
            Self::Environment => "environment",
            Self::Internal => "internal",
            Self::SignalInt => "signal_int",
            Self::ClosedPipe => "closed_pipe",
            Self::SignalTerm => "signal_term",
        }
    }

    #[must_use]
    const fn is_signal(self) -> bool {
        matches!(self, Self::SignalInt | Self::ClosedPipe | Self::SignalTerm)
    }

    /// Precedence: `Success < TargetRefused < VerdictFailed < Failed < Environment < Internal < Usage`; signals win immediately.
    #[must_use]
    pub const fn combine_batch(self, other: Self) -> Self {
        if self.is_signal() {
            return self;
        }
        if other.is_signal() {
            return other;
        }
        if precedence_rank(other) > precedence_rank(self) {
            other
        } else {
            self
        }
    }
}

const fn precedence_rank(class: ExitClass) -> u8 {
    match class {
        ExitClass::Success => 0,
        ExitClass::TargetRefused => 1,
        ExitClass::VerdictFailed => 2,
        ExitClass::Failed => 3,
        ExitClass::Environment => 4,
        ExitClass::Internal => 5,
        ExitClass::Usage => 6,
        ExitClass::SignalInt | ExitClass::ClosedPipe | ExitClass::SignalTerm => 7,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DiagnosticGroup {
    CommonRuntime,
    MissingOperand,
    ExplainUnknown,
    InputOrModuleError,
    ModuleWarning,
    FileWrite,
    ExportTarget,
    RenderOnly,
    AudioOption,
    PlayAudioEnv,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DiagnosticSpec {
    pub id: DiagnosticId,
    pub code: &'static str,
    pub(crate) default_severity: Severity,
    pub(crate) default_exit_class: ExitClass,
    pub summary: &'static str,
    pub(crate) guidance: &'static str,
    #[serde(skip)]
    pub(crate) group: DiagnosticGroup,
}

macro_rules! define_diagnostics {
    ($( $v:ident => ($code:literal, $sev:ident, $exit:ident, $grp:ident, $sum:literal, $fix:literal) ),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum DiagnosticId {
            $( $v ),+
        }

        impl DiagnosticId {
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self { $( Self::$v => $code ),+ }
            }

            #[must_use]
            pub fn parse(raw: &str) -> Option<Self> {
                match raw { $( $code => Some(Self::$v), )+ _ => None }
            }

            #[must_use]
            pub const fn spec(self) -> &'static DiagnosticSpec { diagnostic_spec(self) }
        }

        impl Serialize for DiagnosticId {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl fmt::Display for DiagnosticId {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        pub const DIAGNOSTIC_CATALOG: &[DiagnosticSpec] = &[
            $( DiagnosticSpec {
                id: DiagnosticId::$v,
                code: $code,
                default_severity: Severity::$sev,
                default_exit_class: ExitClass::$exit,
                summary: $sum,
                guidance: $fix,
                group: DiagnosticGroup::$grp,
            } ),+
        ];

        #[must_use]
        pub const fn diagnostic_spec(id: DiagnosticId) -> &'static DiagnosticSpec {
            match id {
                $( DiagnosticId::$v => &DiagnosticSpec {
                    id: DiagnosticId::$v,
                    code: $code,
                    default_severity: Severity::$sev,
                    default_exit_class: ExitClass::$exit,
                    summary: $sum,
                    guidance: $fix,
                    group: DiagnosticGroup::$grp,
                }, )+
            }
        }
    };
}

define_diagnostics! {
    UsageUnknownVerb => ("usage.unknown_verb", Error, Usage, CommonRuntime, "Command name is not recognized.", "Use a listed command or run 'lighttracker --help'."),
    UsageUnknownOption => ("usage.unknown_option", Error, Usage, CommonRuntime, "Option is unknown or abbreviated.", "Spell the full option name; prefix abbreviations are refused."),
    UsageMissingOperand => ("usage.missing_operand", Error, Usage, MissingOperand, "Required input operand was omitted.", "Pass module paths, a folder, '-', or '--files-from <PATH>'."),
    UsageMissingValue => ("usage.missing_value", Error, Usage, CommonRuntime, "Option requires a value.", "Supply a value after the option or via '--option=value'."),
    UsageInvalidValue => ("usage.invalid_value", Error, Usage, CommonRuntime, "Option value is outside allowed choices or bounds.", "Supply one of the valid choices or a number within bounds."),
    UsageInapplicableOption => ("usage.inapplicable_option", Error, Usage, CommonRuntime, "Option does not apply to this command or routing.", "Remove the option or switch to the command that supports it."),
    UsageConflictingOptions => ("usage.conflicting_options", Error, Usage, CommonRuntime, "Mutually exclusive options or input sources were combined.", "Keep only one of the conflicting options."),
    UsageOutputWithMultipleInputs => ("usage.output_with_multiple_inputs", Error, Usage, RenderOnly, "--output cannot be used when rendering multiple modules.", "Use '--into <DIR>' to write one audio file per input."),
    UsageRenderMultipleRequiresInto => ("usage.render_multiple_requires_into", Error, Usage, RenderOnly, "Rendering several modules requires a destination directory.", "Pass '--into <DIR>' so each module writes its own audio file."),
    UsageBinaryStdoutTerminal => ("usage.binary_stdout_terminal", Error, Usage, RenderOnly, "Refused to write raw audio bytes directly to a terminal.", "Pipe the output or pass '--output <PATH>'."),
    UsageOutputIsInput => ("usage.output_is_input", Error, Usage, FileWrite, "Output destination resolves to the same file as an input.", "Choose a different '--output' path or '--into' directory."),
    UsageUnknownDiagnostic => ("usage.unknown_diagnostic", Error, Usage, ExplainUnknown, "Diagnostic identifier is not in the catalog.", "Run 'lighttracker describe' to list every diagnostic ID."),
    UsageIncumbentReflexForce => ("usage.incumbent_reflex_force", Error, Usage, CommonRuntime, "-f/--force is unassigned because it hides which rule is bent.", "Use '--overwrite' for an occupied destination."),
    UsageIncumbentReflexYes => ("usage.incumbent_reflex_yes", Error, Usage, CommonRuntime, "-y/--yes is unassigned because lighttracker never prompts.", "Run the command without '-y'/'--yes'."),
    UsageIncumbentReflexInPlace => ("usage.incumbent_reflex_in_place", Error, Usage, CommonRuntime, "-i/--in-place is unassigned; files are never edited in place.", "Pass '--output <PATH>' or '--into <DIR>' instead."),
    UsageIncumbentReflexRecursive => ("usage.incumbent_reflex_recursive", Error, Usage, CommonRuntime, "-r/-R/--recursive is unassigned; folders walk recursively.", "Pass the folder operand directly or use '--files-from'."),
    UsageIncumbentReflexZero => ("usage.incumbent_reflex_zero", Error, Usage, CommonRuntime, "-0 is unassigned; NUL-separated lists use --null.", "Pass '--null' together with '--files-from <PATH>'."),
    UsageIncumbentReflexVersionShort => ("usage.incumbent_reflex_version_short", Error, Usage, CommonRuntime, "-V is unassigned; version is spelled --version.", "Run 'lighttracker --version'."),
    UsageIncumbentReflexNoColor => ("usage.incumbent_reflex_no_color", Error, Usage, CommonRuntime, "--no-color is unassigned; color is controlled by --color.", "Use '--color never' or set 'NO_COLOR=1'."),
    InputNotFound => ("input.not_found", Error, Failed, InputOrModuleError, "Input file or directory does not exist.", "Verify the path and re-run."),
    InputUnreadable => ("input.unreadable", Error, Failed, InputOrModuleError, "Input file or directory could not be read.", "Check file permissions and readability."),
    InputListUnreadable => ("input.list_unreadable", Error, Failed, InputOrModuleError, "File list passed to --files-from could not be read.", "Check list path, permissions, and UTF-8 encoding."),
    InputNoModulesFound => ("input.no_modules_found", Error, Failed, InputOrModuleError, "Directory or list contained no supported tracker modules.", "Pass files ending in .xm/.s3m/.mtm/.stm/.ult/.far/.mod/.669."),
    InputTooLarge => ("input.too_large", Error, Failed, InputOrModuleError, "Input exceeds the 64 MiB structural module size cap.", "Verify the input is a tracker module; cap cannot be waived."),
    ModuleUnknownFormat => ("module.unknown_format", Error, Failed, InputOrModuleError, "Bytes did not match any supported tracker signature.", "Confirm the file is a supported tracker module."),
    ModuleRefused => ("module.refused", Error, Failed, InputOrModuleError, "Module header or structure was refused by the parser.", "Inspect the reported part or supply a valid module file."),
    ModuleWarningTruncated => ("module.warning.truncated", Warning, Success, ModuleWarning, "Module ended early; missing tail filled with defaults.", "Re-save in tracker or accept the partial read."),
    ModuleWarningShortHeader => ("module.warning.short_header", Warning, Success, ModuleWarning, "Header shorter than standard; omitted fields defaulted.", "Verify playback or re-save the module header."),
    ModuleWarningOrderOutOfRange => ("module.warning.order_out_of_range", Warning, Success, ModuleWarning, "Order references missing pattern; played as 64 blank rows.", "Remove or repair the out-of-range order entry."),
    ModuleWarningRestartOutOfRange => ("module.warning.restart_out_of_range", Warning, Success, ModuleWarning, "Restart position past song length; reset to order 0.", "Fix the song restart position in a tracker."),
    ModuleWarningSpeedOutOfRange => ("module.warning.speed_out_of_range", Warning, Success, ModuleWarning, "Initial speed out of range; defaulted to 6.", "Set initial speed within 1..=31."),
    ModuleWarningTempoOutOfRange => ("module.warning.tempo_out_of_range", Warning, Success, ModuleWarning, "Initial tempo out of range; defaulted to 125 BPM.", "Set initial tempo within 33..=255 BPM."),
    ModuleWarningGlobalVolumeOutOfRange => ("module.warning.global_volume_out_of_range", Warning, Success, ModuleWarning, "Global volume out of range and clamped to 64.", "Set global volume within 1..=64."),
    ModuleWarningKeymapOutOfRange => ("module.warning.keymap_out_of_range", Warning, Success, ModuleWarning, "Instrument keymap pointed past samples; mapped to sample 1.", "Repair instrument keymap assignments."),
    ModuleWarningVibratoTypeOutOfRange => ("module.warning.vibrato_type_out_of_range", Warning, Success, ModuleWarning, "Auto-vibrato waveform byte invalid; defaulted to sine.", "Set instrument vibrato type to 0..=3."),
    ModuleWarningEnvelopePointsOutOfRange => ("module.warning.envelope_points_out_of_range", Warning, Success, ModuleWarning, "Envelope named more points than its format holds; kept the first ones.", "Trim the envelope to the points its format holds (12 in XM, 25 in IT)."),
    ModuleWarningEnvelopeValueOutOfRange => ("module.warning.envelope_value_out_of_range", Warning, Success, ModuleWarning, "Envelope point values out of range played at an end of the range.", "Keep envelope values within the format's range."),
    ModuleWarningEnvelopeSustainOutOfRange => ("module.warning.envelope_sustain_out_of_range", Warning, Success, ModuleWarning, "Envelope sustain index out of range and disabled.", "Adjust envelope sustain index within defined points."),
    ModuleWarningEnvelopeLoopOutOfRange => ("module.warning.envelope_loop_out_of_range", Warning, Success, ModuleWarning, "Envelope loop or sustain loop range invalid and disabled.", "Adjust envelope loop start and end within defined points."),
    ModuleWarningSampleVolumeOutOfRange => ("module.warning.sample_volume_out_of_range", Warning, Success, ModuleWarning, "Sample default volume exceeded maximum and was clamped.", "Set sample volume within the format range."),
    ModuleWarningSampleLoopOutOfRange => ("module.warning.sample_loop_out_of_range", Warning, Success, ModuleWarning, "Sample loop bounds exceeded length; cut or disabled.", "Repair sample loop start and end points."),
    ModuleWarningSampleRateOutOfRange => ("module.warning.sample_rate_out_of_range", Warning, Success, ModuleWarning, "Sample middle-C rate out of range; its tracker's reading plays.", "Set the rate within 1024..=65535 Hz (Impulse Tracker: 256 and up)."),
    ModuleWarningSamplePacked => ("module.warning.sample_packed", Warning, Success, ModuleWarning, "Sample stored packed or as an FM patch plays silent.", "Save the sample as plain PCM frames."),
    ModuleWarningOplSilent => ("module.warning.opl_silent", Warning, Success, ModuleWarning, "Instrument of a type Scream Tracker 3 does not define plays silently.", "Save the instrument as a sample or an OPL melody patch."),
    ModuleWarningNoteOutOfRange => ("module.warning.note_out_of_range", Warning, Success, ModuleWarning, "Pattern cells had out-of-range notes treated as empty.", "Inspect the reported pattern in a tracker."),
    ModuleWarningNotePastModRange => ("module.warning.note_past_mod_range", Warning, Success, ModuleWarning, "ProTracker notes exceeded C-3..B-5 and were clamped.", "Keep ProTracker notes within the 3-octave MOD range."),
    ModuleWarningVolumeOutOfRange => ("module.warning.volume_out_of_range", Warning, Success, ModuleWarning, "Pattern volume values exceeded 64 and were clamped.", "Clamp pattern volume entries to 0..=64."),
    ModuleWarningEffectNotPlayed => ("module.warning.effect_not_played", Warning, Success, ModuleWarning, "Pattern contained unplayed effects that were ignored.", "Inspect the reported pattern if playback differs."),
    ModuleWarningVolumeNotPlayed => ("module.warning.volume_not_played", Warning, Success, ModuleWarning, "Pattern contained unplayed volume commands ignored.", "Inspect the reported pattern if playback differs."),
    ModuleWarningImpulseValueOutOfRange => ("module.warning.impulse_value_out_of_range", Warning, Success, ModuleWarning, "Impulse Tracker value past its field's range played at the nearer end.", "Set the value within the range Impulse Tracker gives the field."),
    ModuleWarningEnvelopeLoopCut => ("module.warning.envelope_loop_cut", Warning, Success, ModuleWarning, "Envelope loop or sustain loop past its points was cut to them.", "Keep envelope loops within the envelope's points."),
    ModuleWarningSampleCountOutOfRange => ("module.warning.sample_count_out_of_range", Warning, Success, ModuleWarning, "Samples past the 255 a byte can name were not read.", "Keep at most 255 samples in the module."),
    ModuleWarningPatternRowsOutOfRange => ("module.warning.pattern_rows_out_of_range", Warning, Success, ModuleWarning, "Pattern row count outside 1..=1024; played as 64 empty rows.", "Give the pattern between 1 and 1024 rows."),
    ModuleWarningPatternRowLeftOut => ("module.warning.pattern_row_left_out", Warning, Success, ModuleWarning, "Pattern of 1024 rows; its last row is not played.", "Keep patterns within 1023 rows."),
    ModuleWarningCellsPastLastChannel => ("module.warning.cells_past_last_channel", Warning, Success, ModuleWarning, "Pattern cells on channels past 64 are not played.", "Move the music onto the first 64 channels."),
    TargetWavFrameLimitExceeded => ("target.wav_frame_limit_exceeded", Error, TargetRefused, ExportTarget, "Song pass exceeds the 1,073,741,814-frame RIFF WAV limit.", "Lower '--rate' so the pass fits within 4 GiB RIFF."),
    TargetUnsupportedRate => ("target.unsupported_rate", Error, TargetRefused, ExportTarget, "The output format cannot carry the '--rate' asked for.", "Pass a rate the format takes (MP3: 32000, 44100, or 48000 Hz)."),
    TargetUnsupportedOutputExtension => ("target.unsupported_output_extension", Error, TargetRefused, RenderOnly, "Output extension asks for a format lighttracker does not write.", "End the name in .wav, .flac, .mp3, or .ogg, or pass '--to'."),
    ExportLossyWav => ("export.lossy_wav", Warning, Success, RenderOnly, "WAV export is lossy relative to the tracker module (v1).", "Keep the original module file alongside the WAV."),
    ExportLossyFlac => ("export.lossy_flac", Warning, Success, RenderOnly, "FLAC export is lossy relative to the tracker module (v1).", "Keep the original module file alongside the FLAC."),
    ExportLossyMp3 => ("export.lossy_mp3", Warning, Success, RenderOnly, "MP3 export is lossy relative to the tracker module (v1).", "Keep the original module file alongside the MP3."),
    ExportLossyOgg => ("export.lossy_ogg", Warning, Success, RenderOnly, "Ogg Vorbis export is lossy relative to the tracker module (v1).", "Keep the original module file alongside the Ogg Vorbis."),
    RenderPassCappedAtOneHour => ("render.pass_capped_at_one_hour", Warning, Success, RenderOnly, "Song pass reached the 3600-second limit and stopped.", "Check whether the song loops without revisiting a row."),
    RenderMuteOutOfRange => ("render.mute_out_of_range", Warning, Success, AudioOption, "A --mute channel exceeded the module's channel count.", "Pass channel numbers within 1..=<channels>."),
    RenderSongOutOfRange => ("render.song_out_of_range", Error, Failed, AudioOption, "A --song number exceeded the songs the module holds.", "Pass a song within 1..=<songs>; 'lighttracker info' counts them."),
    OutputTrashedExisting => ("output.trashed_existing", Warning, Success, FileWrite, "Existing destination was moved to system trash before write.", "Restore the previous file from the reported trash path."),
    OutputReplacedExisting => ("output.replaced_existing", Warning, Success, FileWrite, "Existing destination replaced atomically (no system trash).", "Avoid '--overwrite' to refuse occupied paths without trash."),
    OutputPathOccupied => ("output.path_occupied", Error, Failed, FileWrite, "Destination path already exists and was left untouched.", "Pass '--overwrite' or choose another destination path."),
    OutputPathIsDirectory => ("output.path_is_directory", Error, Failed, FileWrite, "Destination file path points to an existing directory.", "Pass a file path with '--output' or use '--into <DIR>'."),
    IoInsufficientSpace => ("io.insufficient_space", Error, Failed, FileWrite, "Target volume lacks free space above the 64 MiB reserve.", "Free disk space or target another volume."),
    IoWriteFailed => ("io.write_failed", Error, Failed, FileWrite, "Writing, syncing, or atomically renaming output failed.", "Check disk space, permissions, and directory state."),
    IoTrashFailed => ("io.trash_failed", Error, Failed, FileWrite, "Moving the existing destination file to system trash failed.", "Check trash permissions or write to another path."),
    IoFlushFailed => ("io.flush_failed", Error, Failed, CommonRuntime, "Flushing the final answer stream failed.", "Check the destination pipe or output descriptor."),
    EnvAudioUnavailable => ("env.audio_unavailable", Error, Environment, PlayAudioEnv, "No usable default audio output device or config is available.", "Configure audio output or use 'lighttracker render'."),
    EnvAudioStreamLost => ("env.audio_stream_lost", Error, Environment, PlayAudioEnv, "Active audio output stream failed mid-playback.", "Check the system audio device and retry."),
    InternalPanic => ("internal.panic", Error, Internal, CommonRuntime, "Unexpected internal error occurred.", "Report this bug with version, build info, and location."),
    SignalInterrupted => ("signal.interrupted", Error, SignalInt, CommonRuntime, "Run interrupted by SIGINT; temporary files were removed.", "Re-run the command when ready."),
    SignalTerminated => ("signal.terminated", Error, SignalTerm, CommonRuntime, "Run terminated by SIGTERM; temporary files were removed.", "Re-run the command when ready."),
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct DiagnosticLocation {
    pub input: Option<String>,
    pub part: Option<String>,
}

impl DiagnosticLocation {
    #[must_use]
    pub const fn none() -> Self {
        Self {
            input: None,
            part: None,
        }
    }

    #[must_use]
    pub fn input(name: impl Into<String>) -> Self {
        Self {
            input: Some(name.into()),
            part: None,
        }
    }

    #[must_use]
    fn input_part(name: impl Into<String>, part: impl Into<String>) -> Self {
        Self {
            input: Some(name.into()),
            part: Some(part.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OccupiedPathReason {
    NoSystemTrash,
    DefaultOutputPath,
    DerivedIntoPath,
    SpecifiedOutputPath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepairKind {
    Overwrite,
    AlternateOutput,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub id: DiagnosticId,
    pub severity: Severity,
    pub exit_class: ExitClass,
    pub location: Box<DiagnosticLocation>,
    pub message: String,
    pub distance: Option<String>,
    pub repair: Vec<String>,
    #[serde(skip)]
    pub occupied_reason: Option<OccupiedPathReason>,
    #[serde(skip)]
    pub repair_kinds: Vec<RepairKind>,
}

impl Diagnostic {
    #[must_use]
    pub fn new(id: DiagnosticId, location: DiagnosticLocation, message: impl Into<String>) -> Self {
        let spec = diagnostic_spec(id);
        Self {
            id,
            severity: spec.default_severity,
            exit_class: spec.default_exit_class,
            location: Box::new(location),
            message: message.into(),
            distance: None,
            repair: Vec::new(),
            occupied_reason: None,
            repair_kinds: Vec::new(),
        }
    }

    #[must_use]
    pub fn at(id: DiagnosticId, input: &str, message: impl Into<String>) -> Self {
        Self::new(id, DiagnosticLocation::input(input), message)
    }

    #[must_use]
    pub const fn with_exit_class(mut self, exit_class: ExitClass) -> Self {
        self.exit_class = exit_class;
        self
    }

    #[must_use]
    pub(crate) fn with_distance(mut self, distance: impl Into<String>) -> Self {
        self.distance = Some(distance.into());
        self
    }

    /// POSIX paste-safe runnable repair commands.
    #[must_use]
    pub fn with_repair(mut self, repair: Vec<String>) -> Self {
        self.repair = repair;
        self
    }

    #[must_use]
    pub const fn with_occupied_reason(mut self, reason: OccupiedPathReason) -> Self {
        self.occupied_reason = Some(reason);
        self
    }

    /// Parallel to [`Self::repair`].
    #[must_use]
    pub fn with_repair_kinds(mut self, repair_kinds: Vec<RepairKind>) -> Self {
        self.repair_kinds = repair_kinds;
        self
    }
}

#[must_use]
fn format_file_part(part: FilePart) -> String {
    match part {
        FilePart::Header => String::from("header"),
        FilePart::OrderTable => String::from("order_table"),
        FilePart::Pattern(p) => format!("pattern {}", p.0),
        FilePart::Instrument(i) => format!("instrument {}", i.0.get()),
        FilePart::Sample(s) => format!(
            "instrument {} sample {}",
            s.instrument.0.get(),
            s.sample.get().get()
        ),
        FilePart::Track(t) => format!("track {}", t.0.get()),
    }
}

#[must_use]
pub(crate) fn module_error_to_diagnostic(
    input: &str,
    err: ModuleError,
    exit_class: ExitClass,
) -> Diagnostic {
    match err {
        ModuleError::TooLarge { bytes } => Diagnostic::new(
            DiagnosticId::InputTooLarge,
            DiagnosticLocation::input(input),
            format!("Input is {} bytes, exceeding the 64 MiB cap.", bytes.get()),
        )
        .with_exit_class(exit_class)
        .with_distance(format!(
            "{} bytes over limit",
            bytes
                .get()
                .saturating_sub(u64::try_from(MODULE_MAX_BYTES).unwrap_or(u64::MAX))
        )),
        ModuleError::UnknownFormat => Diagnostic::new(
            DiagnosticId::ModuleUnknownFormat,
            DiagnosticLocation::input(input),
            format!(
                "Unrecognized file signature: expected {}.",
                expected_formats()
            ),
        )
        .with_exit_class(exit_class),
        ModuleError::Refused(refusal) => {
            let (part, detail) = describe_refusal(refusal);
            Diagnostic::new(
                DiagnosticId::ModuleRefused,
                DiagnosticLocation::input_part(input, part),
                detail,
            )
            .with_exit_class(exit_class)
        }
    }
}

fn expected_formats() -> String {
    let names: Vec<String> = READ_FORMATS
        .iter()
        .map(|format| format.short_name().to_uppercase())
        .collect();
    match names.split_last() {
        Some((last, rest)) => format!("{}, or {last}", rest.join(", ")),
        None => String::new(),
    }
}

fn describe_refusal(refusal: FormatRefusal) -> (String, String) {
    let t = refusal.format().tracker_name();
    match refusal {
        FormatRefusal::Xm(XmRefusal::OldVersion { version }) => (
            String::from("header"),
            format!(
                "Unsupported {t} version 0x{:04x} (requires 0x0104).",
                version.get()
            ),
        ),
        FormatRefusal::Xm(XmRefusal::Truncated { what })
        | FormatRefusal::S3m(S3mRefusal::Truncated { what })
        | FormatRefusal::Mtm(MtmRefusal::Truncated { what })
        | FormatRefusal::Stm(StmRefusal::Truncated { what })
        | FormatRefusal::Ult(UltRefusal::Truncated { what })
        | FormatRefusal::Far(FarRefusal::Truncated { what })
        | FormatRefusal::Mod(ModRefusal::Truncated { what })
        | FormatRefusal::Six69(Six69Refusal::Truncated { what })
        | FormatRefusal::It(ItRefusal::Truncated { what }) => {
            let p = format_file_part(what);
            (
                p.clone(),
                format!("Truncated {t} module while reading {p}."),
            )
        }
        FormatRefusal::S3m(S3mRefusal::InvalidHeader {
            field: S3mField::FileType,
        }) => (
            String::from("header"),
            String::from("Invalid Scream Tracker 3 header: unrecognized file type byte."),
        ),
        FormatRefusal::Xm(XmRefusal::InvalidHeader { .. })
        | FormatRefusal::S3m(S3mRefusal::InvalidHeader { .. })
        | FormatRefusal::Mtm(MtmRefusal::InvalidHeader { .. })
        | FormatRefusal::Stm(StmRefusal::InvalidHeader { .. })
        | FormatRefusal::Ult(UltRefusal::InvalidHeader { .. })
        | FormatRefusal::Far(FarRefusal::InvalidHeader { .. })
        | FormatRefusal::Mod(ModRefusal::InvalidHeader { .. })
        | FormatRefusal::Six69(Six69Refusal::InvalidHeader { .. })
        | FormatRefusal::It(ItRefusal::InvalidHeader { .. }) => (
            String::from("header"),
            format!("Invalid {t} header: unrecognized or out-of-range header field."),
        ),
    }
}

#[must_use]
pub fn song_warnings(input: &str, song: &Song) -> Vec<Diagnostic> {
    song.warnings()
        .iter()
        .map(|&w| parse_warning_to_diagnostic(input, w))
        .collect()
}

#[must_use]
fn parse_warning_to_diagnostic(input: &str, warning: ParseWarning) -> Diagnostic {
    use DiagnosticId as D;
    use ParseWarning as W;
    macro_rules! map_warn {
        ($w:expr; $( $pat:pat => ($id:ident, $part:expr, $msg:expr) ),+ $(,)?) => {
            match $w { $( $pat => (D::$id, String::from($part), String::from($msg)) ),+ }
        };
    }
    let (id, part, msg) = map_warn! { warning;
        W::Truncated { what } => (ModuleWarningTruncated, format_file_part(what), "Part ended early; filled with defaults."),
        W::ShortHeader { what, bytes } => (ModuleWarningShortHeader, format_file_part(what), format!("Short header ({} bytes); omitted fields defaulted.", bytes.get())),
        W::OrderOutOfRange { order, pattern } => (ModuleWarningOrderOutOfRange, "order_table", format!("Order {} references missing pattern {pattern}.", order.get())),
        W::RestartOutOfRange { restart_order } => (ModuleWarningRestartOutOfRange, "header", format!("Restart order {restart_order} out of range; reset to 0.")),
        W::SpeedOutOfRange { speed } => (ModuleWarningSpeedOutOfRange, "header", format!("Initial speed {} out of range; defaulted to 6.", speed.get())),
        W::TempoOutOfRange { tempo } => (ModuleWarningTempoOutOfRange, "header", format!("Initial tempo {} out of range; defaulted to 125.", tempo.get())),
        W::GlobalVolumeOutOfRange { global_volume } => (ModuleWarningGlobalVolumeOutOfRange, "header", format!("Global volume {} clamped.", global_volume.get())),
        W::KeymapOutOfRange { what, notes } => (ModuleWarningKeymapOutOfRange, format!("instrument {}", what.0.get()), format!("{} keymap entries mapped to sample 1.", notes.get())),
        W::VibratoTypeOutOfRange { what, vibrato_type } => (ModuleWarningVibratoTypeOutOfRange, format!("instrument {}", what.0.get()), format!("Vibrato type {} invalid; defaulted to sine.", vibrato_type.get())),
        W::EnvelopePointsOutOfRange { what, envelope, points } => (ModuleWarningEnvelopePointsOutOfRange, format!("instrument {}", what.0.get()), format!("{} envelope truncated from {} to {} points.", envelope.word(), points.get(), points.kept())),
        W::EnvelopeValueOutOfRange { what, envelope, points } => (ModuleWarningEnvelopeValueOutOfRange, format!("instrument {}", what.0.get()), format!("{} envelope clamped {} values.", envelope.word(), points.get())),
        W::EnvelopeSustainOutOfRange { what, envelope, sustain_point } => (ModuleWarningEnvelopeSustainOutOfRange, format!("instrument {}", what.0.get()), format!("{} envelope sustain {} disabled.", envelope.word(), sustain_point.get())),
        W::EnvelopeLoopOutOfRange { what, envelope, loop_name: name, loop_start, loop_end } => (ModuleWarningEnvelopeLoopOutOfRange, format!("instrument {}", what.0.get()), format!("{} envelope {} {loop_start}..{loop_end} disabled.", envelope.word(), name.word())),
        W::SampleVolumeOutOfRange { what, volume } => (ModuleWarningSampleVolumeOutOfRange, format_file_part(FilePart::Sample(what)), format!("Sample volume {} clamped.", volume.get())),
        W::SampleLoopOutOfRange { what, loop_name: name, loop_start, loop_length } => (ModuleWarningSampleLoopOutOfRange, format_file_part(FilePart::Sample(what)), format!("Sample {} ({loop_start}, {}) cut or disabled.", name.word(), loop_length.get())),
        W::SampleRateOutOfRange { what, rate } => (ModuleWarningSampleRateOutOfRange, format_file_part(FilePart::Sample(what)), format!("Sample rate {} Hz out of range; its tracker's reading plays.", rate.get())),
        W::SamplePacked { what } => (ModuleWarningSamplePacked, format_file_part(FilePart::Sample(what)), "Stored packed or as an FM patch; silent."),
        W::OplSilent { what } => (ModuleWarningOplSilent, format!("instrument {}", what.0.get()), "Instrument of an undefined type plays silently."),
        W::NoteOutOfRange { what, cells } => (ModuleWarningNoteOutOfRange, format!("pattern {}", what.0), format!("{} out-of-range notes cleared.", cells.get())),
        W::NotePastModRange { what, cells } => (ModuleWarningNotePastModRange, format!("pattern {}", what.0), format!("{} notes clamped to MOD range.", cells.get())),
        W::VolumeOutOfRange { what, cells } => (ModuleWarningVolumeOutOfRange, format!("pattern {}", what.0), format!("{} volume cells clamped.", cells.get())),
        W::EffectNotPlayed { what, cells } => (ModuleWarningEffectNotPlayed, format!("pattern {}", what.0), format!("{} unplayed effects ignored.", cells.get())),
        W::VolumeNotPlayed { what, cells } => (ModuleWarningVolumeNotPlayed, format!("pattern {}", what.0), format!("{} unplayed volume commands ignored.", cells.get())),
        W::ImpulseValueOutOfRange { what, value } => (ModuleWarningImpulseValueOutOfRange, format_file_part(what), format!("{} {} played as {}.", value.field().word(), value.stated(), value.played())),
        W::EnvelopeLoopCut { what, envelope, loop_name: name } => (ModuleWarningEnvelopeLoopCut, format!("instrument {}", what.0.get()), format!("{} envelope {} cut to its points.", envelope.word(), name.word())),
        W::SampleCountOutOfRange { samples } => (ModuleWarningSampleCountOutOfRange, "header", format!("{} samples named; those past 255 not read.", samples.get())),
        W::PatternRowsOutOfRange { what, rows } => (ModuleWarningPatternRowsOutOfRange, format!("pattern {}", what.0), format!("{} rows stated; played as 64 empty rows.", rows.get())),
        W::PatternRowLeftOut { what } => (ModuleWarningPatternRowLeftOut, format!("pattern {}", what.0), "1024th row not played."),
        W::CellsPastLastChannel { what, cells } => (ModuleWarningCellsPastLastChannel, format!("pattern {}", what.0), format!("{} cells past channel 64 not played.", cells.get())),
    };
    Diagnostic::new(id, DiagnosticLocation::input_part(input, part), msg)
}
