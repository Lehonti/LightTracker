use lighttracker_cli::parser::{CliAction, parse_args};
use lighttracker_cli_core::diagnostics::DiagnosticId;
use lighttracker_cli_core::request::OutputFormat;
use lighttracker_cli_core::schema::VerbId;

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn help_and_version_refuse_invalid_format_color_and_unknown_flags() {
    let invalid_format = parse_args(&args(&["lighttracker", "--version", "--format", "xml"]));
    assert!(
        matches!(
            invalid_format,
            CliAction::UsageError { ref diag, .. } if diag.id == DiagnosticId::UsageInvalidValue
        ),
        "expected UsageInvalidValue for --version --format xml, got {invalid_format:?}"
    );

    let invalid_color = parse_args(&args(&["lighttracker", "--help", "--color=neon"]));
    assert!(
        matches!(
            invalid_color,
            CliAction::UsageError { ref diag, .. } if diag.id == DiagnosticId::UsageInvalidValue
        ),
        "expected UsageInvalidValue for --help --color=neon, got {invalid_color:?}"
    );

    let missing_format_val = parse_args(&args(&["lighttracker", "--format", "--version"]));
    assert!(
        matches!(
            missing_format_val,
            CliAction::UsageError { ref diag, .. } if diag.id == DiagnosticId::UsageMissingValue
        ),
        "expected UsageMissingValue for --format --version, got {missing_format_val:?}"
    );

    let unknown_flag = parse_args(&args(&["lighttracker", "--help", "--bogus"]));
    assert!(
        matches!(
            unknown_flag,
            CliAction::UsageError { ref diag, .. } if diag.id == DiagnosticId::UsageUnknownOption
        ),
        "expected UsageUnknownOption for --help --bogus, got {unknown_flag:?}"
    );

    let valid_version = parse_args(&args(&["lighttracker", "--format", "json", "--version"]));
    assert!(matches!(
        valid_version,
        CliAction::ShowVersion(pres) if pres.format == OutputFormat::Json
    ));

    let valid_verb_help = parse_args(&args(&["lighttracker", "info", "--help"]));
    assert!(matches!(
        valid_verb_help,
        CliAction::ShowVerbHelp {
            verb: VerbId::Info,
            ..
        }
    ));
}

#[test]
fn cli_refuses_directory_walk_exceeding_depth_limit() -> Result<(), String> {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let tag = RandomState::new().build_hasher().finish();
    let root = std::env::temp_dir().join(format!("lt-deep-{}-{tag:016x}", std::process::id()));
    let mut cur = root.clone();
    for _ in 0..66 {
        cur.push("a");
    }
    std::fs::create_dir_all(&cur).map_err(|e| e.to_string())?;
    let dir_str = root.to_string_lossy().into_owned();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_lighttracker"))
        .args(["info", &dir_str])
        .output()
        .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        !out.status.success(),
        "expected non-zero exit when directory nesting exceeds limit"
    );
    Ok(())
}
