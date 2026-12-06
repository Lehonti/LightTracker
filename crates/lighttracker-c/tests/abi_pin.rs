use std::fs;
use std::path::Path;

use lighttracker_c::LT_INTERFACE_VERSION;
use lighttracker_engine::{FormatDescriptor, READ_FORMATS};

fn strip_c_comments(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut i = 0_usize;
    while let Some(&b) = bytes.get(i) {
        let next = bytes.get(i.saturating_add(1)).copied();
        if b == b'/' && next == Some(b'*') {
            out.push(' ');
            i = i.saturating_add(2);
            while let Some(&cb) = bytes.get(i) {
                if cb == b'*' && bytes.get(i.saturating_add(1)) == Some(&b'/') {
                    i = i.saturating_add(2);
                    break;
                }
                if cb == b'\n' {
                    out.push('\n');
                }
                i = i.saturating_add(1);
            }
            continue;
        }
        if b == b'/' && next == Some(b'/') {
            i = i.saturating_add(2);
            while let Some(&cb) = bytes.get(i) {
                if cb == b'\n' {
                    break;
                }
                i = i.saturating_add(1);
            }
            continue;
        }
        if let Some(ch) = source.get(i..).and_then(|s| s.chars().next()) {
            out.push(ch);
            i = i.saturating_add(ch.len_utf8());
        } else {
            break;
        }
    }
    out
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_c_decl(raw: &str) -> String {
    let collapsed = collapse_whitespace(raw);
    let mut out = String::with_capacity(collapsed.len());
    let chars: Vec<char> = collapsed.chars().collect();
    let mut i = 0_usize;
    while let Some(&ch) = chars.get(i) {
        match ch {
            '(' => {
                if out.ends_with(' ') {
                    let _ = out.pop();
                }
                out.push('(');
                if chars.get(i.saturating_add(1)) == Some(&' ') {
                    i = i.saturating_add(1);
                }
            }
            ')' => {
                if out.ends_with(' ') {
                    let _ = out.pop();
                }
                out.push(')');
            }
            ',' => {
                if out.ends_with(' ') {
                    let _ = out.pop();
                }
                out.push(',');
                out.push(' ');
                if chars.get(i.saturating_add(1)) == Some(&' ') {
                    i = i.saturating_add(1);
                }
            }
            '*' => {
                let prev = out.chars().last();
                if prev.is_some_and(|p| p != ' ' && p != '(' && p != '*') {
                    out.push(' ');
                }
                out.push('*');
                if chars.get(i.saturating_add(1)) == Some(&' ') {
                    i = i.saturating_add(1);
                }
            }
            _ => out.push(ch),
        }
        i = i.saturating_add(1);
    }
    out.trim().to_owned()
}

fn canonicalize_abi(header: &str, formats: &[FormatDescriptor]) -> Result<(u32, String), String> {
    let stripped = strip_c_comments(header);
    let mut macros: Vec<String> = Vec::new();
    let mut header_version: Option<u32> = None;
    let mut non_preproc = String::with_capacity(stripped.len());

    for raw_line in stripped.lines() {
        let trimmed = raw_line.trim();
        if let Some(after_hash) = trimmed.strip_prefix('#') {
            let directive = after_hash.trim_start();
            if let Some(rest) = directive.strip_prefix("define") {
                let after_define = rest.trim_start();
                if let Some(first_ws) = after_define.find(char::is_whitespace) {
                    let name = after_define.get(..first_ws).unwrap_or("");
                    let value_raw = after_define.get(first_ws..).unwrap_or("").trim();
                    if name.starts_with("LT_")
                        && name != "LT_LIGHTTRACKER_H"
                        && !value_raw.is_empty()
                    {
                        let value = collapse_whitespace(value_raw);
                        if name == "LT_INTERFACE_VERSION" {
                            let parsed = value.parse::<u32>().map_err(|err| {
                                format!("invalid LT_INTERFACE_VERSION `{value}`: {err}")
                            })?;
                            header_version = Some(parsed);
                        }
                        macros.push(format!("#define {name} {value}"));
                    }
                }
            }
            continue;
        }
        non_preproc.push_str(raw_line);
        non_preproc.push('\n');
    }

    let version =
        header_version.ok_or_else(|| String::from("missing #define LT_INTERFACE_VERSION"))?;

    let mut body = non_preproc.replace("extern \"C\" {", " ");
    body = body.replace('}', " ");

    let mut decls: Vec<String> = Vec::new();
    for raw_stmt in body.split(';') {
        let norm = normalize_c_decl(raw_stmt);
        if norm.is_empty() {
            continue;
        }
        if norm.starts_with("typedef ") || norm.contains("lt_") {
            decls.push(format!("{norm};"));
        }
    }

    macros.sort();
    decls.sort();

    let mut lines: Vec<String> = Vec::with_capacity(1 + macros.len() + decls.len() + formats.len());
    lines.push(format!("interface_version={version}"));
    lines.extend(macros);
    lines.extend(decls);
    for (idx, desc) in formats.iter().enumerate() {
        let ext = desc
            .extension()
            .strip_prefix('.')
            .unwrap_or(desc.extension());
        let media = desc.media_types().join(",");
        lines.push(format!(
            "format[{idx}]={}|{}|{ext}|{media}",
            desc.short_name(),
            desc.tracker_name()
        ));
    }

    let mut rendered = lines.join("\n");
    rendered.push('\n');
    Ok((version, rendered))
}

#[test]
fn committed_abi_pin_matches_generated_header_and_read_formats() -> Result<(), String> {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let header_path = crate_dir.join("include/lighttracker.h");
    let pin_path = crate_dir.join("abi-pin.txt");
    let header = fs::read_to_string(&header_path)
        .map_err(|err| format!("read {}: {err}", header_path.display()))?
        .replace("\r\n", "\n");
    let committed_pin = fs::read_to_string(&pin_path)
        .map_err(|err| format!("read {}: {err}", pin_path.display()))?
        .replace("\r\n", "\n");

    let (header_version, computed_pin) = canonicalize_abi(&header, &READ_FORMATS)?;
    assert_eq!(
        header_version, LT_INTERFACE_VERSION,
        "header LT_INTERFACE_VERSION ({header_version}) != Rust LT_INTERFACE_VERSION ({LT_INTERFACE_VERSION})"
    );
    assert_eq!(
        computed_pin, committed_pin,
        "canonical ABI pin drifted while LT_INTERFACE_VERSION remained {header_version}"
    );
    Ok(())
}

#[test]
fn canonicalizer_distinguishes_abi_changes_from_comments_and_order() -> Result<(), String> {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let header = fs::read_to_string(crate_dir.join("include/lighttracker.h"))
        .map_err(|err| format!("read header: {err}"))?
        .replace("\r\n", "\n");
    let (_, baseline) = canonicalize_abi(&header, &READ_FORMATS)?;

    let widened = header.replacen(
        "int32_t lt_format_media_type_count(uint32_t format_index,",
        "int32_t lt_format_media_type_count(uint64_t format_index,",
        1,
    );
    assert_ne!(widened, header);
    assert_ne!(canonicalize_abi(&widened, &READ_FORMATS)?.1, baseline);

    let removed = header.replacen("uint32_t lt_probe_settling_bytes(void);", "", 1);
    assert_ne!(removed, header);
    assert_ne!(canonicalize_abi(&removed, &READ_FORMATS)?.1, baseline);

    let changed_code = header.replacen("#define LT_ERR_NULL 1", "#define LT_ERR_NULL 99", 1);
    assert_ne!(changed_code, header);
    assert_ne!(canonicalize_abi(&changed_code, &READ_FORMATS)?.1, baseline);

    let mut reordered = READ_FORMATS;
    reordered.rotate_right(2);
    assert_ne!(canonicalize_abi(&header, &reordered)?.1, baseline);

    let reworded = header.replacen("Call succeeded.", "Operation completed without error.", 1);
    assert_ne!(reworded, header);
    assert_eq!(canonicalize_abi(&reworded, &READ_FORMATS)?.1, baseline);

    let d1 = "uint32_t lt_interface_version(void);";
    let d2 = "uint32_t lt_format_count(void);";
    let swapped = header
        .replacen(d1, "__PLACEHOLDER_DECL__", 1)
        .replacen(d2, d1, 1)
        .replacen("__PLACEHOLDER_DECL__", d2, 1);
    assert_ne!(swapped, header);
    assert_eq!(canonicalize_abi(&swapped, &READ_FORMATS)?.1, baseline);

    Ok(())
}
