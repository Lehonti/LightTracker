use core::fmt::Write as _;

use crate::diagnostics::{
    DIAGNOSTIC_CATALOG, Diagnostic, DiagnosticId, DiagnosticLocation, diagnostic_spec,
};
use crate::schema::{
    OptionId, ReflexSpec, TOOL_NAME, VerbId, all_options, all_verbs, option_default_for_verb,
    verb_spec,
};

#[must_use]
fn posix_quote(arg: &str) -> String {
    if !arg.is_empty() && arg.bytes().all(is_safe_unquoted_byte) {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len().saturating_add(2));
    out.push('\'');
    for ch in arg.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

const fn is_safe_unquoted_byte(b: u8) -> bool {
    matches!(
        b,
        b'a'..=b'z'
            | b'A'..=b'Z'
            | b'0'..=b'9'
            | b'_'
            | b'-'
            | b'.'
            | b'/'
            | b':'
            | b'+'
            | b','
            | b'@'
            | b'%'
            | b'='
    )
}

/// Formats `lighttracker ...` with POSIX-quoted tokens.
#[must_use]
pub fn format_command(tokens: &[&str]) -> String {
    let mut out = String::from(TOOL_NAME);
    for token in tokens {
        out.push(' ');
        out.push_str(&posix_quote(token));
    }
    out
}

#[must_use]
fn damerau_levenshtein(a: &str, b: &str) -> usize {
    let sa: Vec<char> = a.chars().flat_map(char::to_lowercase).collect();
    let sb: Vec<char> = b.chars().flat_map(char::to_lowercase).collect();
    let m = sa.len();
    let n = sb.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let cols = n.saturating_add(1);
    let mut d = vec![0_usize; m.saturating_add(1).saturating_mul(cols)];
    for i in 0..=m {
        if let Some(cell) = d.get_mut(i.saturating_mul(cols)) {
            *cell = i;
        }
    }
    for j in 0..=n {
        if let Some(cell) = d.get_mut(j) {
            *cell = j;
        }
    }
    for i in 1..=m {
        let ca = sa.get(i.saturating_sub(1)).copied();
        for j in 1..=n {
            let cb = sb.get(j.saturating_sub(1)).copied();
            let cost = usize::from(ca != cb);
            let del = d
                .get(i.saturating_sub(1).saturating_mul(cols).saturating_add(j))
                .copied()
                .unwrap_or(usize::MAX)
                .saturating_add(1);
            let ins = d
                .get(i.saturating_mul(cols).saturating_add(j.saturating_sub(1)))
                .copied()
                .unwrap_or(usize::MAX)
                .saturating_add(1);
            let sub = d
                .get(
                    i.saturating_sub(1)
                        .saturating_mul(cols)
                        .saturating_add(j.saturating_sub(1)),
                )
                .copied()
                .unwrap_or(usize::MAX)
                .saturating_add(cost);
            let mut best = del.min(ins).min(sub);
            if i > 1
                && j > 1
                && ca == sb.get(j.saturating_sub(2)).copied()
                && sa.get(i.saturating_sub(2)).copied() == cb
            {
                let trans = d
                    .get(
                        i.saturating_sub(2)
                            .saturating_mul(cols)
                            .saturating_add(j.saturating_sub(2)),
                    )
                    .copied()
                    .unwrap_or(usize::MAX)
                    .saturating_add(1);
                best = best.min(trans);
            }
            if let Some(cell) = d.get_mut(i.saturating_mul(cols).saturating_add(j)) {
                *cell = best;
            }
        }
    }
    d.get(m.saturating_mul(cols).saturating_add(n))
        .copied()
        .unwrap_or(m.max(n))
}

#[must_use]
fn match_candidates<'a>(typed: &str, candidates: &[&'a str], allow_prefix: bool) -> Vec<&'a str> {
    let typed_lower = typed.to_lowercase();
    let typed_chars = typed_lower.chars().count();
    if typed_chars == 0 {
        return Vec::new();
    }

    let mut exact = Vec::new();
    let mut prefixes = Vec::new();
    let mut best_dist = usize::MAX;
    let mut near = Vec::new();

    for &cand in candidates {
        let cand_lower = cand.to_lowercase();
        if cand_lower == typed_lower {
            exact.push(cand);
            continue;
        }
        if allow_prefix && cand_lower.starts_with(&typed_lower) {
            prefixes.push(cand);
        }
        let dist = damerau_levenshtein(&typed_lower, &cand_lower);
        if dist <= 2 && dist < typed_chars {
            if dist < best_dist {
                best_dist = dist;
                near.clear();
                near.push(cand);
            } else if dist == best_dist {
                near.push(cand);
            }
        }
    }

    if !exact.is_empty() {
        return exact;
    }
    if !prefixes.is_empty() {
        return prefixes;
    }
    near
}

#[must_use]
fn suggest_verb(typed: &str) -> Vec<&'static str> {
    let names: Vec<&'static str> = all_verbs().iter().map(|v| v.name).collect();
    match_candidates(typed, &names, true)
}

#[must_use]
fn suggest_option(typed: &str, verb: Option<VerbId>) -> Vec<&'static str> {
    let normalized = typed
        .strip_prefix("--")
        .unwrap_or(typed.strip_prefix('-').unwrap_or(typed));
    if normalized.is_empty() {
        return Vec::new();
    }
    let mut bare_names = Vec::new();
    let mut full_names = Vec::new();
    for opt in all_options() {
        if let Some(v) = verb
            && !opt.verbs.contains(&v)
        {
            continue;
        }
        bare_names.push(opt.long.trim_start_matches('-'));
        full_names.push(opt.long);
    }
    let allow_prefix = typed.starts_with("--") && normalized.chars().count() >= 2;
    let matched = match_candidates(normalized, &bare_names, allow_prefix);
    let mut out = Vec::new();
    for m in matched {
        if let Some(full) = full_names
            .iter()
            .find(|&&f| f.trim_start_matches('-') == m)
            .copied()
        {
            out.push(full);
        }
    }
    out
}

#[must_use]
pub(crate) fn suggest_diagnostic_id(typed: &str) -> Vec<&'static str> {
    let codes: Vec<&'static str> = DIAGNOSTIC_CATALOG.iter().map(|d| d.code).collect();
    match_candidates(typed, &codes, true)
}

#[must_use]
pub(crate) fn format_overwrite_repair(
    verb_name: &str,
    inputs: &[String],
    dest_flag: Option<(&str, &str)>,
) -> String {
    let mut parts = Vec::with_capacity(inputs.len().saturating_add(4));
    parts.push(verb_name);
    for input in inputs {
        parts.push(input.as_str());
    }
    if let Some((flag, val)) = dest_flag {
        parts.push(flag);
        parts.push(val);
    }
    parts.push("--overwrite");
    format_command(&parts)
}

#[must_use]
pub(crate) fn format_alt_output_repair(verb_name: &str, input: &str, alt_path: &str) -> String {
    format_command(&[verb_name, input, "--output", alt_path])
}

#[must_use]
fn replace_command_token(tail: &[String], idx: usize, replacement: &[&str]) -> String {
    let mut out = Vec::with_capacity(tail.len().saturating_add(replacement.len()));
    for (j, t) in tail.iter().enumerate() {
        if j == idx {
            out.extend_from_slice(replacement);
        } else {
            out.push(t.as_str());
        }
    }
    format_command(&out)
}

#[must_use]
pub fn reflex_diagnostic(
    spec: &ReflexSpec,
    tok: &str,
    tail: &[String],
    idx: usize,
    verb: Option<VerbId>,
) -> Diagnostic {
    let sep = tail.iter().position(|t| t == "--").unwrap_or(tail.len());
    let pre = tail.get(..sep).unwrap_or(&[]);
    let (mut has_file_dest, mut out_is_stdout) = (false, false);
    for (i, t) in pre.iter().enumerate() {
        let out_v = t.strip_prefix("--output=").or_else(|| {
            matches!(t.as_str(), "-o" | "--output")
                .then(|| pre.get(i + 1).map(String::as_str))
                .flatten()
        });
        if let Some(v) = out_v {
            if v == "-" {
                out_is_stdout = true;
            } else {
                has_file_dest = true;
            }
        } else if t == "--into" || t.starts_with("--into=") {
            has_file_dest = true;
        }
    }
    let has_ff = pre
        .iter()
        .any(|t| t == "--files-from" || t.starts_with("--files-from="));
    let can_overwrite = match verb {
        Some(VerbId::Render) => !out_is_stdout,
        Some(VerbId::Info | VerbId::Check) => has_file_dest && !out_is_stdout,
        _ => false,
    };
    let build = |extra: &[&str], drop_dash: bool| {
        if verb.is_none() {
            return format_command(&["--help"]);
        }
        let mut out = Vec::new();
        for (j, t) in tail.iter().enumerate() {
            if j == idx || (drop_dash && j < sep && t == "-") {
                continue;
            }
            if j == sep {
                out.extend_from_slice(extra);
            }
            out.push(t.as_str());
        }
        if sep == tail.len() {
            out.extend_from_slice(extra);
        }
        format_command(&out)
    };
    let summary = diagnostic_spec(spec.diagnostic_id).summary;
    let repairs = match spec.spelling {
        "-f" if can_overwrite => vec![replace_command_token(tail, idx, &["--overwrite"])],
        "-i" if verb == Some(VerbId::Render) => {
            vec![
                build(&["--output", "output.wav"], false),
                build(&["--into", "wavs"], false),
            ]
        }
        "-0" if has_ff => vec![replace_command_token(tail, idx, &["--null"])],
        "-0" if verb.is_some() => vec![build(&["--files-from", "-", "--null"], true)],
        "-V" => vec![format_command(&["--version"])],
        "--no-color" if verb.is_some() => {
            vec![replace_command_token(tail, idx, &["--color", "never"])]
        }
        _ => vec![build(&[], false)],
    };
    Diagnostic::new(
        spec.diagnostic_id,
        DiagnosticLocation::none(),
        format!("'{tok}': {summary}"),
    )
    .with_repair(repairs)
}

#[must_use]
pub fn unknown_verb_diagnostic(typed: &str, tail: &[String]) -> Diagnostic {
    let idx = tail.iter().position(|t| t == typed).unwrap_or(0);
    let mut repairs: Vec<String> = suggest_verb(typed)
        .into_iter()
        .map(|c| replace_command_token(tail, idx, &[c]))
        .collect();
    if repairs.is_empty() {
        repairs.push(format_command(&["--help"]));
    }
    Diagnostic::new(
        DiagnosticId::UsageUnknownVerb,
        DiagnosticLocation::none(),
        format!("Unknown command '{typed}'."),
    )
    .with_repair(repairs)
}

#[must_use]
pub fn unknown_option_diagnostic(
    raw_flag: &str,
    tail: &[String],
    verb: Option<VerbId>,
) -> Diagnostic {
    let bare = raw_flag.split('=').next().unwrap_or(raw_flag);
    let prefix = format!("{bare}=");
    if let Some(v) = verb
        && let Some(opt) = all_options().iter().find(|o| {
            o.long == bare
                || o.short
                    .is_some_and(|c| bare.len() == 2 && bare.starts_with('-') && bare.ends_with(c))
        })
        && !opt.verbs.contains(&v)
    {
        let (mut stripped, mut skip, mut after_sep) = (Vec::new(), false, false);
        for tok in tail {
            if after_sep {
                stripped.push(tok.as_str());
            } else if tok == "--" {
                after_sep = true;
                stripped.push(tok.as_str());
            } else if skip {
                skip = false;
            } else if tok == bare || tok.starts_with(&prefix) {
                skip = opt.value_name.is_some() && !tok.contains('=');
            } else {
                stripped.push(tok.as_str());
            }
        }
        let mut repairs = vec![format_command(&stripped)];
        if v == VerbId::Play && matches!(opt.id, OptionId::Output | OptionId::Into) {
            let vp = tail.iter().position(|t| t == "play");
            let r: Vec<&str> = tail
                .iter()
                .enumerate()
                .map(|(i, t)| if Some(i) == vp { "render" } else { t.as_str() })
                .collect();
            repairs.insert(0, format_command(&r));
        }
        let msg = format!("Option '{}' does not apply to '{}'.", opt.long, v.as_str());
        return Diagnostic::new(
            DiagnosticId::UsageInapplicableOption,
            DiagnosticLocation::none(),
            msg,
        )
        .with_repair(repairs);
    }
    let idx = tail
        .iter()
        .position(|t| t == raw_flag || t == bare || t.starts_with(&prefix));
    let mut repairs: Vec<String> = suggest_option(bare, verb)
        .into_iter()
        .map(|cand| match idx.and_then(|i| tail.get(i).map(|t| (i, t))) {
            Some((i, tok)) => {
                let rep = tok
                    .split_once('=')
                    .map_or_else(|| cand.to_owned(), |(_, rhs)| format!("{cand}={rhs}"));
                replace_command_token(tail, i, &[rep.as_str()])
            }
            None => format_command(&[cand]),
        })
        .collect();
    if repairs.is_empty() {
        repairs.push(verb.map_or_else(
            || format_command(&["--help"]),
            |v| format_command(&[v.as_str(), "--help"]),
        ));
    }
    let note = if matches!(bare, "--by" | "--config") {
        " (lighttracker is stateless, reads no config file, and takes no --by principal)"
    } else {
        ""
    };
    Diagnostic::new(
        DiagnosticId::UsageUnknownOption,
        DiagnosticLocation::none(),
        format!("Unknown or abbreviated option '{bare}'{note}."),
    )
    .with_repair(repairs)
}

#[must_use]
pub(crate) fn wrap_columns(text: &str, first: &str, cont: &str, max_width: usize) -> String {
    let first_cols = first.chars().count();
    let cont_cols = cont.chars().count();
    let (mut out, mut line, mut line_cols, mut min_cols) =
        (String::new(), String::from(first), first_cols, first_cols);
    for word in text.split_whitespace() {
        let word_cols = word.chars().count();
        let sep = usize::from(line_cols > min_cols);
        if line_cols.saturating_add(sep).saturating_add(word_cols) > max_width
            && line_cols > min_cols
        {
            let _ = writeln!(out, "{line}");
            line = format!("{cont}{word}");
            line_cols = cont_cols.saturating_add(word_cols);
            min_cols = cont_cols;
        } else {
            if line_cols > min_cols {
                line.push(' ');
                line_cols = line_cols.saturating_add(1);
            }
            line.push_str(word);
            line_cols = line_cols.saturating_add(word_cols);
        }
    }
    if line_cols > min_cols {
        let _ = writeln!(out, "{line}");
    }
    out
}

#[must_use]
pub fn format_top_help_plain(version: &str) -> String {
    let mut s = format!(
        "{TOOL_NAME} {version} \u{2014} inspect, check, render, and play tracker music\n\n\
         Usage:\n  {TOOL_NAME} <COMMAND> [OPTIONS] [ARGS...]\n\nCommands:\n"
    );
    for v in all_verbs() {
        let _ = writeln!(s, "  {:<8}  {}", v.name, v.help_summary);
    }
    s.push_str("\nCommon options (work before or after <COMMAND>):\n");
    let all_n = all_verbs().len();
    let globals: Vec<_> = all_options()
        .iter()
        .filter(|o| o.verbs.len() == all_n)
        .collect();
    let ordered = globals
        .iter()
        .filter(|o| !matches!(o.id, OptionId::Help | OptionId::Version))
        .chain(globals.iter().filter(|o| o.id == OptionId::Help))
        .chain(globals.iter().filter(|o| o.id == OptionId::Version));
    for opt in ordered {
        let short = opt
            .short
            .map_or_else(|| String::from("    "), |c| format!("-{c}, "));
        let val = opt
            .value_name
            .map_or_else(String::new, |v| format!(" <{v}>"));
        let left = format!("  {short}{}{val}", opt.long);
        let desc = opt.top_help.unwrap_or(opt.summary.as_str());
        let _ = writeln!(s, "{left:<24}{desc}");
    }
    s.push_str(
        "\nExamples:\n\
         \x20 lighttracker info synth-arp.xm\n\
         \x20 lighttracker check songs/\n\
         \x20 lighttracker render synth-arp.xm\n\
         \x20 lighttracker render songs/ --into wavs/\n\
         \x20 lighttracker play synth-arp.xm\n\n\
         At a terminal, 'render <file>' writes ./<name>.wav in the working directory.\n\
         Run 'lighttracker <COMMAND> --help' for command-specific options.\n",
    );
    s
}

/// Formats `<COMMAND> --help` fitting `<= 80` columns.
#[must_use]
pub fn format_verb_help_plain(verb: VerbId) -> String {
    let spec = verb_spec(verb);
    let ops = if spec.operands.is_empty() { "" } else { " " };
    let head = format!("{TOOL_NAME} {} \u{2014} {}", spec.name, spec.summary);
    let mut s = wrap_columns(&head, "", "  ", 80);
    let _ = writeln!(
        s,
        "\nUsage:\n  {TOOL_NAME} {} [OPTIONS]{ops}{}\n\nOptions:",
        spec.name, spec.operands
    );
    for opt in all_options().iter().filter(|o| o.verbs.contains(&verb)) {
        let short = opt
            .short
            .map_or_else(|| String::from("    "), |c| format!("-{c}, "));
        let val = opt
            .value_name
            .map_or_else(String::new, |v| format!(" <{v}>"));
        let left = format!("  {short}{}{val}", opt.long);
        let mut desc = opt.summary.clone();
        if let Some(d) = option_default_for_verb(opt.id, verb)
            && opt.value_name.is_some()
            && !desc.contains("default")
        {
            let _ = write!(desc, " (default {d})");
        }
        if left.chars().count() < 28 && 28_usize.saturating_add(desc.chars().count()) <= 80 {
            let _ = writeln!(s, "{left:<28}{desc}");
        } else {
            let _ = writeln!(s, "{left}");
            s.push_str(&wrap_columns(&desc, "      ", "      ", 80));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_quote_matches_screen_5_space_and_single_quote_escaping() {
        assert_eq!(posix_quote("synth-arp.xm"), "synth-arp.xm");
        assert_eq!(posix_quote("demo '01'.xm"), "'demo '\\''01'\\''.xm'");
        assert_eq!(
            format_command(&["render", "demo '01'.xm", "--overwrite"]),
            "lighttracker render 'demo '\\''01'\\''.xm' --overwrite"
        );
    }

    #[test]
    fn suggest_option_handles_transposition_and_ambiguous_prefix() {
        assert_eq!(damerau_levenshtein("rendre", "render"), 1);
        assert_eq!(suggest_verb("rendre"), vec!["render"]);
        assert_eq!(
            suggest_option("--ver", None),
            vec!["--version", "--verbose"]
        );
        assert_eq!(suggest_option("--formta", None), vec!["--format"]);
        assert_eq!(suggest_option("-x", None), Vec::<&str>::new());
        assert_eq!(wrap_columns("a \u{2014} b", "", "  ", 5), "a \u{2014} b\n");
    }
}
