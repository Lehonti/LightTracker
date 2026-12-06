use proc_macro2::{TokenStream, TokenTree};
use std::fs;
use std::path::{Path, PathBuf};
use toml::{Table, Value};

const EXPECTED_WORKSPACE_LINTS: &str = concat!(
    "[workspace.lints.rust]\n",
    "unsafe_code = \"forbid\"\n",
    "missing_debug_implementations = \"deny\"\n",
    "\n",
    "[workspace.lints.clippy]\n",
    "unwrap_used = \"deny\"\n",
    "expect_used = \"deny\"\n",
    "panic = \"deny\"\n",
    "todo = \"deny\"\n",
    "unimplemented = \"deny\"\n",
    "indexing_slicing = \"deny\"\n",
    "float_cmp = \"deny\"                   # compare within a stated tolerance, or by total order\n",
    "wildcard_enum_match_arm = \"deny\"\n",
    "as_conversions = \"deny\"              # From / TryFrom make lossy conversions explicit\n",
    "await_holding_lock = \"deny\"\n",
    "await_holding_refcell_ref = \"deny\"\n",
    "dbg_macro = \"deny\"\n",
    "print_stdout = \"deny\"                # logs through `tracing`; answers through a locked `stdout`, never `println!`, which panics on a closed pipe\n",
    "missing_errors_doc = \"deny\"\n",
    "missing_panics_doc = \"deny\"\n",
    "allow_attributes = \"deny\"           # suppress with #[expect], never #[allow]\n",
    "allow_attributes_without_reason = \"deny\"",
);

const EXPECTED_LICENSES: &[&str] = &[
    "MIT",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "Unicode-3.0",
    "Unicode-DFS-2016",
];

fn repo_root() -> Result<PathBuf, String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| String::from("failed to resolve repository root from CARGO_MANIFEST_DIR"))
}

fn read_lf(path: &Path) -> Result<String, String> {
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    Ok(raw.replace("\r\n", "\n"))
}

fn parse_toml(path: &Path) -> Result<(String, Table), String> {
    let text = read_lf(path)?;
    let table: Table = text
        .parse()
        .map_err(|err| format!("failed to parse TOML {}: {err}", path.display()))?;
    Ok((text, table))
}

fn req_table<'a>(table: &'a Table, key: &str, ctx: &str) -> Result<&'a Table, String> {
    table
        .get(key)
        .and_then(Value::as_table)
        .ok_or_else(|| format!("missing [{key}] in {ctx}"))
}

fn check_no_clippy_toml_recursive(dir: &Path) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|err| format!("failed to read {}: {err}", dir.display()))?;
    for entry_res in entries {
        let entry = entry_res.map_err(|err| format!("read_dir failed: {err}"))?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if path.is_dir() {
            if matches!(
                name_str.as_ref(),
                ".git" | "node_modules" | "target" | "dist" | ".astro"
            ) {
                continue;
            }
            check_no_clippy_toml_recursive(&path)?;
        } else if name_str == "clippy.toml" || name_str == ".clippy.toml" {
            return Err(format!("clippy.toml is forbidden at {}", path.display()));
        }
    }
    Ok(())
}

fn check_no_false_overflow_checks(table: &Table, context: &str) -> Result<(), String> {
    for (key, val) in table {
        if key == "overflow-checks" && val.as_bool() != Some(true) {
            return Err(format!("{context} sets overflow-checks to {val:?}"));
        }
        if key == "rustflags" {
            let text = format!("{val:?}").to_ascii_lowercase();
            if text.contains("overflow-checks=no")
                || text.contains("overflow-checks=false")
                || text.contains("overflow-checks=off")
                || text.contains("overflow-checks=0")
            {
                return Err(format!("{context}.rustflags disables overflow-checks"));
            }
        }
        if let Some(sub) = val.as_table() {
            let child_ctx = format!("{context}.{key}");
            check_no_false_overflow_checks(sub, &child_ctx)?;
        }
    }
    Ok(())
}

#[test]
fn workspace_manifest_toolchain_and_deny_locks_hold() -> Result<(), String> {
    let root = repo_root()?;
    check_no_clippy_toml_recursive(&root)?;
    for cargo_cfg in [".cargo/config.toml", ".cargo/config"] {
        let cfg_path = root.join(cargo_cfg);
        if cfg_path.exists() {
            let (_, cfg_doc) = parse_toml(&cfg_path)?;
            check_no_false_overflow_checks(&cfg_doc, cargo_cfg)?;
        }
    }
    if !root.join("Cargo.lock").exists() {
        return Err(String::from("Cargo.lock must be tracked in the repository"));
    }

    let (_, cargo_doc) = parse_toml(&root.join("Cargo.toml"))?;
    let workspace = req_table(&cargo_doc, "workspace", "Cargo.toml")?;
    let ws_lints = req_table(workspace, "lints", "Cargo.toml [workspace]")?;
    let expected_doc: Table = EXPECTED_WORKSPACE_LINTS
        .parse()
        .map_err(|err| format!("failed to parse EXPECTED_WORKSPACE_LINTS: {err}"))?;
    let expected_ws_lints = req_table(
        req_table(&expected_doc, "workspace", "EXPECTED_WORKSPACE_LINTS")?,
        "lints",
        "EXPECTED_WORKSPACE_LINTS [workspace]",
    )?;
    assert_eq!(ws_lints, expected_ws_lints);
    assert_eq!(sorted_keys(ws_lints), vec!["clippy", "rust"]);

    let ws_pkg = req_table(workspace, "package", "Cargo.toml [workspace]")?;
    let ws_version = ws_pkg.get("version").and_then(Value::as_str);
    assert_eq!(ws_pkg.get("edition").and_then(Value::as_str), Some("2024"));
    assert_eq!(
        ws_pkg.get("rust-version").and_then(Value::as_str),
        Some("1.97")
    );

    let profiles = req_table(&cargo_doc, "profile", "Cargo.toml")?;
    let release_profile = req_table(profiles, "release", "Cargo.toml [profile]")?;
    assert_eq!(
        release_profile
            .get("overflow-checks")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        release_profile.get("panic").and_then(Value::as_str),
        Some("abort")
    );
    assert_eq!(
        release_profile.get("lto").and_then(Value::as_bool),
        Some(true)
    );
    let program_profile = req_table(profiles, "program", "Cargo.toml [profile]")?;
    assert_eq!(
        program_profile.get("inherits").and_then(Value::as_str),
        Some("release")
    );
    assert_eq!(
        program_profile.get("panic").and_then(Value::as_str),
        Some("unwind")
    );
    let library_profile = req_table(profiles, "library", "Cargo.toml [profile]")?;
    assert_eq!(
        library_profile.get("inherits").and_then(Value::as_str),
        Some("release")
    );
    assert_eq!(
        library_profile.get("opt-level").and_then(Value::as_integer),
        Some(3)
    );
    assert_eq!(
        library_profile.get("panic").and_then(Value::as_str),
        Some("unwind")
    );
    let effective_lto = library_profile
        .get("lto")
        .or_else(|| release_profile.get("lto"));
    assert!(
        effective_lto.is_some_and(lto_enabled),
        "[profile.library] lto must be enabled"
    );
    check_no_false_overflow_checks(profiles, "profile")?;

    let (_, toolchain_doc) = parse_toml(&root.join("rust-toolchain.toml"))?;
    let toolchain = req_table(&toolchain_doc, "toolchain", "rust-toolchain.toml")?;
    assert_eq!(
        toolchain.get("channel").and_then(Value::as_str),
        Some("1.97.0")
    );
    let targets_arr = toolchain
        .get("targets")
        .and_then(Value::as_array)
        .ok_or_else(|| String::from("missing targets array in rust-toolchain.toml"))?;
    let targets: Vec<&str> = targets_arr.iter().filter_map(Value::as_str).collect();
    assert!(targets.contains(&"wasm32v1-none"));
    assert!(targets.contains(&"wasm32-unknown-unknown"));

    let (_, deny_doc) = parse_toml(&root.join("deny.toml"))?;
    let licenses_table = req_table(&deny_doc, "licenses", "deny.toml")?;
    let license_keys: Vec<&str> = licenses_table.keys().map(String::as_str).collect();
    assert_eq!(
        license_keys,
        vec!["allow"],
        "deny.toml [licenses] must contain only the allow list and no exceptions or overrides"
    );
    let allow_arr = licenses_table
        .get("allow")
        .and_then(Value::as_array)
        .ok_or_else(|| String::from("deny.toml [licenses].allow must be an array"))?;
    let parsed_licenses: Result<Vec<&str>, String> = allow_arr
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .ok_or_else(|| format!("non-string license entry in deny.toml: {entry:?}"))
        })
        .collect();
    assert_eq!(parsed_licenses?.as_slice(), EXPECTED_LICENSES);

    let members_arr = workspace
        .get("members")
        .and_then(Value::as_array)
        .ok_or_else(|| String::from("missing workspace.members array"))?;
    let declared_members: Result<Vec<&str>, String> = members_arr
        .iter()
        .map(|m| {
            m.as_str()
                .ok_or_else(|| format!("non-string member: {m:?}"))
        })
        .collect();
    let declared_members = declared_members?;
    assert!(!declared_members.is_empty());
    assert!(
        declared_members.contains(&"crates/lighttracker-c"),
        "root Cargo.toml workspace.members must include crates/lighttracker-c"
    );

    for member_rel in &declared_members {
        let member_dir = root.join(member_rel);
        let member_manifest = member_dir.join("Cargo.toml");
        let (_, member_doc) = parse_toml(&member_manifest)?;
        if member_doc.contains_key("profile") {
            return Err(format!(
                "member manifest {} must not define [profile.*] tables",
                member_manifest.display()
            ));
        }
        let member_lints = member_doc
            .get("lints")
            .and_then(Value::as_table)
            .ok_or_else(|| format!("missing [lints] in {}", member_manifest.display()))?;
        if *member_rel == "crates/lighttracker-c" {
            verify_c_lints_against_workspace(ws_lints, member_lints)?;
            verify_c_crate_dependencies(&member_doc, &member_manifest, ws_version)?;
        } else {
            assert_eq!(
                member_lints.get("workspace").and_then(Value::as_bool),
                Some(true),
                "{} must set [lints] workspace = true",
                member_manifest.display()
            );
            assert_eq!(
                member_lints.len(),
                1,
                "{} must not define extra keys alongside [lints] workspace = true",
                member_manifest.display()
            );
        }
    }

    let crates_dir = root.join("crates");
    let entries = fs::read_dir(&crates_dir)
        .map_err(|err| format!("failed to read {}: {err}", crates_dir.display()))?;
    for entry_res in entries {
        let entry = entry_res.map_err(|err| format!("read_dir entry failed: {err}"))?;
        let path = entry.path();
        if !path.join("Cargo.toml").exists() {
            continue;
        }
        let folder_name = entry
            .file_name()
            .into_string()
            .map_err(|_| String::from("non-UTF-8 crate directory name"))?;
        let rel = format!("crates/{folder_name}");
        if !declared_members.contains(&rel.as_str()) {
            return Err(format!(
                "crate directory {rel} is missing from root Cargo.toml workspace.members"
            ));
        }
    }

    Ok(())
}

fn sorted_keys(table: &Table) -> Vec<&str> {
    let mut keys: Vec<&str> = table.keys().map(String::as_str).collect();
    keys.sort_unstable();
    keys
}

fn verify_c_lints_against_workspace(ws_lints: &Table, c_lints: &Table) -> Result<(), String> {
    if sorted_keys(ws_lints) != ["clippy", "rust"] {
        return Err(format!(
            "workspace lint groups mismatch: {:?}",
            sorted_keys(ws_lints)
        ));
    }
    if c_lints.contains_key("workspace") || sorted_keys(c_lints) != ["clippy", "rust"] {
        return Err(format!(
            "lighttracker-c lint groups mismatch: {:?}",
            sorted_keys(c_lints)
        ));
    }
    let ws_rust = req_table(ws_lints, "rust", "workspace.lints")?;
    if ws_rust.get("unsafe_code").and_then(Value::as_str) != Some("forbid") {
        return Err(format!(
            "workspace.lints.rust.unsafe_code must be \"forbid\", found {:?}",
            ws_rust.get("unsafe_code")
        ));
    }
    let ws_clippy = req_table(ws_lints, "clippy", "workspace.lints")?;
    if ws_clippy.contains_key("undocumented_unsafe_blocks") {
        return Err(String::from(
            "workspace.lints.clippy must not declare undocumented_unsafe_blocks",
        ));
    }
    let expected = patch_lint(ws_lints, "rust", "unsafe_code", Some("deny"))?;
    let expected = patch_lint(
        &expected,
        "clippy",
        "undocumented_unsafe_blocks",
        Some("deny"),
    )?;
    if c_lints != &expected {
        return Err(format!(
            "lighttracker-c [lints] drifted:\nexpected: {expected:#?}\nactual:   {c_lints:#?}"
        ));
    }
    Ok(())
}

fn lto_enabled(val: &Value) -> bool {
    matches!(val, Value::Boolean(true)) || matches!(val.as_str(), Some("thin" | "fat"))
}

fn verify_c_crate_dependencies(
    member_doc: &Table,
    manifest: &Path,
    version: Option<&str>,
) -> Result<(), String> {
    let label = manifest.display().to_string();
    for forbidden in ["target", "build-dependencies", "dev-dependencies"] {
        if member_doc.contains_key(forbidden) {
            return Err(format!("{label} must not declare [{forbidden}]"));
        }
    }
    let deps = req_table(member_doc, "dependencies", &label)?;
    let expected = ["lighttracker-engine", "lighttracker-wav"];
    if sorted_keys(deps) != expected {
        return Err(format!(
            "{label} [dependencies] must contain only {expected:?}, found {:?}",
            sorted_keys(deps)
        ));
    }
    for (dep_name, expected_path) in [
        ("lighttracker-engine", "../lighttracker-engine"),
        ("lighttracker-wav", "../lighttracker-wav"),
    ] {
        let spec = req_table(deps, dep_name, &format!("{label} [dependencies]"))?;
        if sorted_keys(spec) != ["path", "version"]
            || spec.get("path").and_then(Value::as_str) != Some(expected_path)
            || spec.get("version").and_then(Value::as_str) != version
        {
            return Err(format!(
                "{label} [dependencies].{dep_name} must pin exact local path {expected_path} and version {version:?}"
            ));
        }
    }
    Ok(())
}

fn collect_unsafe_token_lines(stream: TokenStream, out: &mut Vec<usize>) {
    for tree in stream {
        match tree {
            TokenTree::Ident(ident) => {
                if ident == "unsafe" {
                    out.push(ident.span().start().line);
                }
            }
            TokenTree::Group(group) => collect_unsafe_token_lines(group.stream(), out),
            TokenTree::Punct(_) | TokenTree::Literal(_) => {}
        }
    }
}

fn find_unsafe_keyword_lines(source: &str) -> Result<Vec<usize>, String> {
    let stream: TokenStream = source
        .parse()
        .map_err(|err| format!("failed to lex Rust tokens: {err}"))?;
    let mut lines = Vec::new();
    collect_unsafe_token_lines(stream, &mut lines);
    Ok(lines)
}

fn collect_rs_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|err| format!("failed to read {}: {err}", dir.display()))?;
    for entry_res in entries {
        let entry = entry_res.map_err(|err| format!("read_dir failed: {err}"))?;
        let path = entry.path();
        if path.is_dir() {
            if matches!(
                entry.file_name().to_string_lossy().as_ref(),
                "target" | ".git"
            ) {
                continue;
            }
            collect_rs_files_recursive(&path, out)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

fn patch_lint(base: &Table, group: &str, key: &str, val: Option<&str>) -> Result<Table, String> {
    let mut out = base.clone();
    let sub = out
        .get_mut(group)
        .and_then(Value::as_table_mut)
        .ok_or_else(|| format!("missing [{group}] table"))?;
    match val {
        Some(v) => {
            sub.insert(key.to_owned(), Value::String(v.to_owned()));
        }
        None => {
            sub.remove(key);
        }
    }
    Ok(out)
}

#[test]
fn c_lints_verifier_rejects_relaxations_and_workspace_drift() -> Result<(), String> {
    let ws_doc: Table = EXPECTED_WORKSPACE_LINTS
        .parse()
        .map_err(|err| format!("parse EXPECTED_WORKSPACE_LINTS: {err}"))?;
    let ws_lints = req_table(
        req_table(&ws_doc, "workspace", "expected")?,
        "lints",
        "expected",
    )?;

    let valid_c = patch_lint(ws_lints, "rust", "unsafe_code", Some("deny"))?;
    let valid_c = patch_lint(
        &valid_c,
        "clippy",
        "undocumented_unsafe_blocks",
        Some("deny"),
    )?;
    verify_c_lints_against_workspace(ws_lints, &valid_c)?;

    for (group, key, val) in [
        ("clippy", "unwrap_used", Some("warn")),
        ("clippy", "unwrap_used", None),
        ("clippy", "undocumented_unsafe_blocks", None),
        ("clippy", "undocumented_unsafe_blocks", Some("warn")),
        ("clippy", "undocumented_unsafe_blocks", Some("allow")),
        ("rust", "unsafe_code", Some("warn")),
        ("rust", "unsafe_code", Some("allow")),
        ("rust", "unsafe_code", Some("forbid")),
    ] {
        let mutated = patch_lint(&valid_c, group, key, val)?;
        assert!(verify_c_lints_against_workspace(ws_lints, &mutated).is_err());
    }

    let ws_extra_clippy = patch_lint(ws_lints, "clippy", "disallowed_methods", Some("deny"))?;
    assert!(verify_c_lints_against_workspace(&ws_extra_clippy, &valid_c).is_err());
    let ws_extra_rust = patch_lint(ws_lints, "rust", "trivial_casts", Some("deny"))?;
    assert!(verify_c_lints_against_workspace(&ws_extra_rust, &valid_c).is_err());

    let mut c_with_ws_flag = valid_c.clone();
    c_with_ws_flag.insert(String::from("workspace"), Value::Boolean(true));
    assert!(verify_c_lints_against_workspace(ws_lints, &c_with_ws_flag).is_err());
    let mut c_with_extra_group = valid_c;
    c_with_extra_group.insert(String::from("rustdoc"), Value::Table(Table::new()));
    assert!(verify_c_lints_against_workspace(ws_lints, &c_with_extra_group).is_err());
    Ok(())
}

#[test]
fn unsafe_token_scanner_detects_keywords_and_ignores_comments_and_strings() -> Result<(), String> {
    let benign = concat!(
        "//! unsafe module doc\n",
        "/// unsafe item doc\n",
        "// unsafe line comment\n",
        "/* unsafe block comment */\n",
        "#[forbid(unsafe_code)]\n",
        "pub fn clean() -> &'static str {\n",
        "    let r#unsafe = b\"unsafe\";\n",
        "    let _ = (r#unsafe, r#\"unsafe { }\"#);\n",
        "    \"unsafe fn unsafe impl #[unsafe(no_mangle)]\"\n",
        "}\n",
    );
    assert_eq!(find_unsafe_keyword_lines(benign)?, Vec::<usize>::new());

    let flagged = concat!(
        "#[unsafe(no_mangle)]\n",
        "pub unsafe extern \"C\" fn f() {\n",
        "    unsafe { }\n",
        "}\n",
        "unsafe impl Send for X {}\n",
        "unsafe trait Marker {}\n",
        "macro_call!(unsafe { 1 });\n",
    );
    assert_eq!(find_unsafe_keyword_lines(flagged)?, vec![1, 2, 3, 5, 6, 7]);
    Ok(())
}

#[test]
fn workspace_unsafe_census_allows_only_lighttracker_c() -> Result<(), String> {
    let crates_dir = repo_root()?.join("crates");
    let mut rs_files = Vec::new();
    collect_rs_files_recursive(&crates_dir, &mut rs_files)?;
    rs_files.sort();

    let mut scanned_non_c = 0_usize;
    let mut violations = Vec::new();
    for path in &rs_files {
        let rel = path
            .strip_prefix(&crates_dir)
            .map_err(|err| format!("strip_prefix failed: {err}"))?;
        let top_crate = rel
            .components()
            .next()
            .ok_or_else(|| format!("empty relative path: {}", path.display()))?
            .as_os_str()
            .to_string_lossy();
        if top_crate == "lighttracker-c" {
            continue;
        }
        scanned_non_c = scanned_non_c.saturating_add(1);
        let source = read_lf(path)?;
        let lines = find_unsafe_keyword_lines(&source)
            .map_err(|err| format!("{}: {err}", rel.display()))?;
        if !lines.is_empty() {
            violations.push(format!("crates/{}: lines {lines:?}", rel.display()));
        }
    }

    assert!(
        scanned_non_c >= 30,
        "expected >= 30 Rust files outside lighttracker-c, scanned {scanned_non_c}"
    );
    assert!(
        violations.is_empty(),
        "found forbidden `unsafe` tokens outside crates/lighttracker-c: {violations:?}"
    );
    Ok(())
}
