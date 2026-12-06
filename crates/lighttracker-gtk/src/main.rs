#![forbid(unsafe_code)]

use std::io::{self, Write};
use std::process::ExitCode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartupAction {
    InstallDesktop,
    ShowHelp,
    RunGui,
}

fn parse_startup_args(args: &[String]) -> Result<StartupAction, String> {
    let tail = args.get(1..).unwrap_or(&[]);
    let mut saw_install = false;
    let mut saw_help = false;
    for arg in tail {
        if arg == "--" {
            break;
        }
        if arg == "--install-desktop" {
            saw_install = true;
        } else if arg == "--help" || arg == "-h" {
            saw_help = true;
        }
    }
    if saw_install {
        if tail.len() != 1 {
            return Err(String::from(
                "--install-desktop does not accept additional options or file arguments",
            ));
        }
        return Ok(StartupAction::InstallDesktop);
    }
    if saw_help {
        if tail.len() != 1 {
            return Err(String::from(
                "--help does not accept additional options or file arguments",
            ));
        }
        return Ok(StartupAction::ShowHelp);
    }
    Ok(StartupAction::RunGui)
}

fn write_line(out: &mut impl Write, line: &str) {
    let _ = writeln!(out, "{line}");
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    match parse_startup_args(&args) {
        Err(err) => {
            let mut stderr = io::stderr().lock();
            write_line(&mut stderr, &format!("error: {err}"));
            write_line(
                &mut stderr,
                "Usage: lighttracker-gtk [--install-desktop] [MODULE_FILES...]",
            );
            ExitCode::FAILURE
        }
        Ok(StartupAction::InstallDesktop) => {
            let data_dir = glib::user_data_dir();
            let exec_cmd = std::env::current_exe().map_or_else(
                |_| String::from("lighttracker-gtk"),
                |path| path.display().to_string(),
            );
            match lighttracker_gtk::install_desktop_files(&data_dir, &exec_cmd) {
                Ok(written) => {
                    let mut stdout = io::stdout().lock();
                    for path in written {
                        write_line(&mut stdout, &path.display().to_string());
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    let mut stderr = io::stderr().lock();
                    write_line(&mut stderr, &format!("error: {err}"));
                    ExitCode::FAILURE
                }
            }
        }
        Ok(StartupAction::ShowHelp) => {
            let mut stdout = io::stdout().lock();
            write_line(
                &mut stdout,
                "Usage: lighttracker-gtk [--install-desktop] [MODULE_FILES...]",
            );
            ExitCode::SUCCESS
        }
        Ok(StartupAction::RunGui) => {
            let glib_code = lighttracker_gtk::run_desktop_app();
            if glib_code == glib::ExitCode::SUCCESS {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn startup_args_stop_at_double_dash_and_refuse_mixed_flags() {
        assert_eq!(
            parse_startup_args(&argv(&["lighttracker-gtk", "--install-desktop"])),
            Ok(StartupAction::InstallDesktop)
        );
        assert_eq!(
            parse_startup_args(&argv(&["lighttracker-gtk", "--help"])),
            Ok(StartupAction::ShowHelp)
        );
        assert_eq!(
            parse_startup_args(&argv(&["lighttracker-gtk", "--", "--install-desktop"])),
            Ok(StartupAction::RunGui)
        );
        assert_eq!(
            parse_startup_args(&argv(&["lighttracker-gtk", "--", "--help"])),
            Ok(StartupAction::RunGui)
        );
        assert_eq!(
            parse_startup_args(&argv(&["--install-desktop"])),
            Ok(StartupAction::RunGui)
        );
        assert!(
            parse_startup_args(&argv(&[
                "lighttracker-gtk",
                "--dry-run",
                "--install-desktop"
            ]))
            .is_err()
        );
        assert!(parse_startup_args(&argv(&["lighttracker-gtk", "--bogus", "--help"])).is_err());
    }
}
