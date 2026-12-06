use std::io::Write;

use clap_complete::Generator;
use clap_complete::shells;
use lighttracker_cli_core::schema::TOOL_NAME;

use crate::parser::build_clap_command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionShell {
    Bash,
    Zsh,
    Fish,
}

/// Uses `try_generate` so a closed pipe returns an error instead of panicking.
///
/// # Errors
/// Returns [`std::io::Error`] on write failure (including `BrokenPipe`).
pub fn generate_completions(shell: CompletionShell, out: &mut dyn Write) -> std::io::Result<()> {
    let mut cmd = build_clap_command();
    cmd.set_bin_name(TOOL_NAME);
    cmd.build();
    match shell {
        CompletionShell::Bash => shells::Bash.try_generate(&cmd, out),
        CompletionShell::Zsh => shells::Zsh.try_generate(&cmd, out),
        CompletionShell::Fish => shells::Fish.try_generate(&cmd, out),
    }
}

/// # Errors
/// Returns [`std::io::Error`] if rendering or writing fails.
pub fn generate_man_page(out: &mut dyn Write) -> std::io::Result<()> {
    let cmd = build_clap_command();
    let man = clap_mangen::Man::new(cmd);
    let mut raw = Vec::new();
    man.render(&mut raw)?;
    let text = String::from_utf8(raw)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    for line in text.lines() {
        writeln!(out, "{}", line.trim_end_matches([' ', '\t']))?;
    }
    Ok(())
}
