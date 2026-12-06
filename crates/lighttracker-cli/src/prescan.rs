use lighttracker_cli_core::diagnostics::{Diagnostic, DiagnosticId, DiagnosticLocation};
use lighttracker_cli_core::request::{ColorChoice, OutputFormat};
use lighttracker_cli_core::schema::{VerbId, all_options, all_reflexes};
use lighttracker_cli_core::suggest::{reflex_diagnostic, unknown_option_diagnostic};

pub(crate) struct Prescan {
    pub(crate) format: OutputFormat,
    pub(crate) explicit_format: bool,
    pub(crate) color: ColorChoice,
    pub(crate) verb: Option<VerbId>,
    pub(crate) help: bool,
    pub(crate) version: bool,
    pub(crate) reflex_diag: Option<Diagnostic>,
    pub(crate) error_diag: Option<Diagnostic>,
}

fn usage(id: DiagnosticId, msg: impl Into<String>) -> Diagnostic {
    Diagnostic::new(id, DiagnosticLocation::none(), msg)
}

fn bad_val(flag: &str, v: &str) -> Diagnostic {
    usage(
        DiagnosticId::UsageInvalidValue,
        format!("Invalid --{flag} '{v}'."),
    )
}

fn is_value_opt(tok: &str) -> bool {
    !tok.contains('=')
        && all_options().iter().any(|o| {
            o.value_name.is_some()
                && (tok == o.long
                    || o.short.is_some_and(|c| {
                        tok.len() == 2 && tok.starts_with('-') && tok.ends_with(c)
                    }))
        })
}

pub(crate) fn parse_format_str(raw: &str) -> Option<OutputFormat> {
    Some(match raw {
        "plain" => OutputFormat::Plain,
        "json" => OutputFormat::Json,
        "jsonl" => OutputFormat::Jsonl,
        _ => return None,
    })
}

pub(crate) fn parse_color_str(raw: &str) -> Option<ColorChoice> {
    Some(match raw {
        "auto" => ColorChoice::Auto,
        "always" => ColorChoice::Always,
        "never" => ColorChoice::Never,
        _ => return None,
    })
}

fn is_known_flag(tok: &str) -> bool {
    if matches!(tok, "--help" | "-h" | "--version") {
        return true;
    }
    if let Some(rest) = tok.strip_prefix("--") {
        let name = rest.split('=').next().unwrap_or(rest);
        return all_options()
            .iter()
            .any(|o| o.long.strip_prefix("--") == Some(name));
    }
    if let Some(shorts) = tok.strip_prefix('-') {
        return !shorts.is_empty()
            && shorts
                .chars()
                .all(|ch| ch == 'h' || all_options().iter().any(|o| o.short == Some(ch)));
    }
    false
}

fn take_flag_val<'a>(
    tail: &'a [String],
    i: &mut usize,
    name: &str,
) -> Option<Result<&'a str, Diagnostic>> {
    let tok = tail.get(*i)?;
    if let Some(v) = tok.strip_prefix(name).and_then(|r| r.strip_prefix('=')) {
        return Some(Ok(v));
    }
    if tok == name {
        if let Some(next) = tail.get(i.saturating_add(1))
            && !matches!(next.as_str(), "--" | "--help" | "-h" | "--version")
        {
            *i = i.saturating_add(1);
            return Some(Ok(next.as_str()));
        }
        return Some(Err(usage(
            DiagnosticId::UsageMissingValue,
            format!("Option {name} requires a value."),
        )));
    }
    None
}

pub(crate) fn prescan(tail: &[String]) -> Prescan {
    let (mut format, mut explicit_format, mut color) =
        (OutputFormat::Plain, false, ColorChoice::Auto);
    let (mut verb, mut saw_pos, mut help, mut version) = (None, false, false, false);
    let (mut reflex, mut bad_pres, mut bad_flag, mut i) = (None, None, None, 0_usize);
    while let Some(tok) = tail.get(i) {
        if tok == "--" {
            break;
        }
        if tok == "--help" || tok == "-h" {
            help = true;
        } else if tok == "--version" {
            version = true;
        } else if let Some(res) = take_flag_val(tail, &mut i, "--format") {
            match res {
                Ok(v) => match parse_format_str(v) {
                    Some(f) => {
                        format = f;
                        explicit_format = true;
                    }
                    None if bad_pres.is_none() => bad_pres = Some(bad_val("format", v)),
                    None => {}
                },
                Err(d) if bad_pres.is_none() => bad_pres = Some(d),
                Err(_) => {}
            }
        } else if let Some(res) = take_flag_val(tail, &mut i, "--color") {
            match res {
                Ok(v) => match parse_color_str(v) {
                    Some(c) => color = c,
                    None if bad_pres.is_none() => bad_pres = Some(bad_val("color", v)),
                    None => {}
                },
                Err(d) if bad_pres.is_none() => bad_pres = Some(d),
                Err(_) => {}
            }
        } else if is_value_opt(tok) {
            let next_g = tail
                .get(i.saturating_add(1))
                .is_some_and(|n| matches!(n.as_str(), "--help" | "-h" | "--version" | "--"));
            if !next_g {
                i = i.saturating_add(1);
            }
        } else if !tok.starts_with('-') && !saw_pos {
            saw_pos = true;
            verb = VerbId::parse(tok);
        } else if reflex.is_none()
            && let Some(spec) = all_reflexes()
                .iter()
                .find(|r| r.aliases.contains(&tok.as_str()))
        {
            reflex = Some((spec, tok.as_str(), i));
        } else if tok.starts_with('-') && tok != "-" && !is_known_flag(tok) && bad_flag.is_none() {
            bad_flag = Some(tok.as_str());
        }
        i = i.saturating_add(1);
    }
    let reflex_diag = reflex.map(|(spec, tok, idx)| reflex_diagnostic(spec, tok, tail, idx, verb));
    let error_diag =
        bad_pres.or_else(|| bad_flag.map(|f| unknown_option_diagnostic(f, tail, verb)));
    Prescan {
        format,
        explicit_format,
        color,
        verb,
        help,
        version,
        reflex_diag,
        error_diag,
    }
}
