use core::fmt;
use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;

use lighttracker_cli_core::diagnostics::{Diagnostic, DiagnosticId};
use lighttracker_cli_core::policy::fs_commit_error_diagnostic;
use lighttracker_cli_core::ports::{ExpandedOperand, FsError};
use lighttracker_cli_core::request::ColorChoice;

#[derive(Debug)]
pub(crate) enum StreamError {
    BrokenPipe,
    Io(io::Error),
}

impl StreamError {
    #[must_use]
    fn from_io(err: io::Error) -> Self {
        if err.kind() == io::ErrorKind::BrokenPipe {
            Self::BrokenPipe
        } else {
            Self::Io(err)
        }
    }
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BrokenPipe => f.write_str("broken pipe"),
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl core::error::Error for StreamError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamConfig {
    pub stdout_is_tty: bool,
    pub stderr_is_tty: bool,
    pub color_stdout: bool,
    pub color_stderr: bool,
}

impl StreamConfig {
    #[must_use]
    pub(crate) fn detect(choice: ColorChoice) -> Self {
        let stdout_is_tty = io::stdout().is_terminal();
        let stderr_is_tty = io::stderr().is_terminal();
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        Self::from_parts(choice, stdout_is_tty, stderr_is_tty, no_color)
    }

    #[must_use]
    pub(crate) const fn from_parts(
        choice: ColorChoice,
        stdout_is_tty: bool,
        stderr_is_tty: bool,
        no_color_env: bool,
    ) -> Self {
        Self {
            stdout_is_tty,
            stderr_is_tty,
            color_stdout: resolve_color(choice, stdout_is_tty, no_color_env),
            color_stderr: resolve_color(choice, stderr_is_tty, no_color_env),
        }
    }
}

#[must_use]
const fn resolve_color(choice: ColorChoice, is_tty: bool, no_color_env: bool) -> bool {
    match choice {
        ColorChoice::Always => true,
        ColorChoice::Never => false,
        ColorChoice::Auto => is_tty && !no_color_env,
    }
}

#[must_use]
pub(crate) fn escape_for_terminal(text: &str, is_tty: bool) -> String {
    if !is_tty {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if is_terminal_hazard_char(ch) {
            use core::fmt::Write as _;
            let code = u32::from(ch);
            let _ = write!(out, "\\u{{{code:04X}}}");
        } else {
            out.push(ch);
        }
    }
    out
}

fn is_terminal_hazard_char(ch: char) -> bool {
    let cp = u32::from(ch);
    matches!(
        cp,
        0x0000..=0x001F
            | 0x007F..=0x009F
            | 0x00AD
            | 0x034F
            | 0x061C
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

fn style_sgr(code: &str, text: &str, use_color: bool) -> String {
    if use_color {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_owned()
    }
}

#[must_use]
pub(crate) fn style_error(text: &str, use_color: bool) -> String {
    style_sgr("31", text, use_color)
}

#[must_use]
pub(crate) fn style_warn(text: &str, use_color: bool) -> String {
    style_sgr("33", text, use_color)
}

#[must_use]
pub(crate) fn style_ok(text: &str, use_color: bool) -> String {
    style_sgr("32", text, use_color)
}

pub(crate) fn write_stdout_bytes(bytes: &[u8]) -> Result<(), StreamError> {
    let mut out = io::stdout().lock();
    out.write_all(bytes).map_err(StreamError::from_io)
}

pub(crate) fn write_stdout_str(text: &str) -> Result<(), StreamError> {
    write_stdout_bytes(text.as_bytes())
}

pub(crate) fn flush_stdout() -> Result<(), StreamError> {
    let mut out = io::stdout().lock();
    out.flush().map_err(StreamError::from_io)
}

pub(crate) fn write_stderr_str(text: &str) -> Result<(), StreamError> {
    let mut err = io::stderr().lock();
    err.write_all(text.as_bytes()).map_err(StreamError::from_io)
}

pub(crate) fn flush_stderr() -> Result<(), StreamError> {
    let mut err = io::stderr().lock();
    err.flush().map_err(StreamError::from_io)
}

pub(crate) fn read_stdin_capped(max_bytes: usize) -> Result<Vec<u8>, FsError> {
    let cap = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut buf = Vec::new();
    io::stdin()
        .lock()
        .take(cap)
        .read_to_end(&mut buf)
        .map_err(|e| FsError::Io(format!("-: {e}")))?;
    Ok(buf)
}

fn matches_stdio(path: Option<&Path>, check_stdout: bool) -> Result<bool, FsError> {
    use io::ErrorKind as K;
    use same_file::Handle;
    let ign = |e: &io::Error| {
        matches!(
            e.kind(),
            K::NotFound | K::PermissionDenied | K::Unsupported | K::InvalidInput
        )
    };
    let ref_h = match if check_stdout {
        Handle::stdout()
    } else {
        Handle::stdin()
    } {
        Ok(h) => h,
        Err(e) if ign(&e) => return Ok(false),
        Err(e) => return Err(FsError::Io(format!("stdio handle: {e}"))),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match path {
            None => Ok(matches!(Handle::stdin(), Ok(h) if h == ref_h)),
            Some(p) => match std::fs::metadata(p) {
                Ok(m) => Ok((m.dev(), m.ino()) == (ref_h.dev(), ref_h.ino())),
                Err(e) if ign(&e) => Ok(false),
                Err(e) => Err(FsError::Io(format!("{}: {e}", p.display()))),
            },
        }
    }
    #[cfg(not(unix))]
    {
        match path {
            None => Ok(matches!(Handle::stdin(), Ok(h) if h == ref_h)),
            Some(p) => match Handle::from_path(p) {
                Ok(h) => Ok(h == ref_h),
                Err(e) if ign(&e) => Ok(false),
                Err(e) => Err(FsError::Io(format!("{}: {e}", p.display()))),
            },
        }
    }
}

pub(crate) fn check_stdio_aliases(
    exp: &[ExpandedOperand],
    has_in: bool,
    output: Option<&Path>,
) -> Result<(), Diagnostic> {
    let check = |p: Option<&Path>, out: bool, loc: &str, msg: String| {
        if matches_stdio(p, out).map_err(|e| fs_commit_error_diagnostic(loc, &e))? {
            return Err(Diagnostic::at(DiagnosticId::UsageOutputIsInput, loc, msg));
        }
        Ok(())
    };
    if has_in {
        check(
            None,
            true,
            "-",
            String::from("Standard output aliases standard input."),
        )?;
        if let Some(p) = output.filter(|&p| p != Path::new("-")) {
            let d = p.display().to_string();
            check(
                Some(p),
                false,
                &d,
                format!("Destination '{d}' aliases standard input."),
            )?;
        }
    }
    for item in exp {
        if let ExpandedOperand::File { display, path } = item {
            check(
                Some(path),
                true,
                display,
                format!("Standard output aliases input '{display}'."),
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_escaping_replaces_control_and_bidi_only_on_tty() {
        let raw = "Bad\x1b[31m\u{202E}Song\nTitle\x07";
        assert_eq!(escape_for_terminal(raw, false), raw);
        let escaped = escape_for_terminal(raw, true);
        assert_eq!(
            escaped,
            "Bad\\u{001B}[31m\\u{202E}Song\\u{000A}Title\\u{0007}"
        );
        assert!(!escaped.contains('\x1b'));
        assert!(!escaped.contains('\u{202E}'));
    }

    #[test]
    fn color_policy_honors_no_color_and_explicit_overrides() {
        assert!(resolve_color(ColorChoice::Auto, true, false));
        assert!(!resolve_color(ColorChoice::Auto, true, true));
        assert!(!resolve_color(ColorChoice::Auto, false, false));
        assert!(resolve_color(ColorChoice::Always, false, true));
        assert!(!resolve_color(ColorChoice::Never, true, false));
    }
}
