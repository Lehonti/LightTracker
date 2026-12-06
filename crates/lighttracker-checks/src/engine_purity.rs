use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use toml::{Table, Value};

fn repo_root() -> Result<PathBuf, String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| String::from("failed to resolve repository root from CARGO_MANIFEST_DIR"))
}

fn is_punct(tree: &TokenTree, ch: char) -> bool {
    matches!(tree, TokenTree::Punct(p) if p.as_char() == ch)
}

fn is_ident(tree: &TokenTree, name: &str) -> bool {
    matches!(tree, TokenTree::Ident(id) if id == name)
}

fn has_inner_ident_attr(tokens: &[TokenTree], name: &str) -> bool {
    tokens.windows(3).any(|win| match win {
        [a, b, TokenTree::Group(group)]
            if is_punct(a, '#') && is_punct(b, '!') && group.delimiter() == Delimiter::Bracket =>
        {
            let inner: Vec<TokenTree> = group.stream().into_iter().collect();
            inner.len() == 1 && inner.first().is_some_and(|t| is_ident(t, name))
        }
        _ => false,
    })
}

fn has_inner_forbid_attr(tokens: &[TokenTree], lint: &str) -> bool {
    tokens.windows(3).any(|win| match win {
        [a, b, TokenTree::Group(group)]
            if is_punct(a, '#') && is_punct(b, '!') && group.delimiter() == Delimiter::Bracket =>
        {
            let inner: Vec<TokenTree> = group.stream().into_iter().collect();
            match inner.as_slice() {
                [head, TokenTree::Group(args)]
                    if is_ident(head, "forbid") && args.delimiter() == Delimiter::Parenthesis =>
                {
                    args.stream().into_iter().any(|t| is_ident(&t, lint))
                }
                _ => false,
            }
        }
        _ => false,
    })
}

fn has_extern_crate(tokens: &[TokenTree], name: &str) -> bool {
    tokens.windows(4).any(|win| match win {
        [a, b, c, d] => {
            is_ident(a, "extern") && is_ident(b, "crate") && is_ident(c, name) && is_punct(d, ';')
        }
        _ => false,
    })
}

#[test]
fn engine_crate_attributes_and_normal_dependency_list_hold() -> Result<(), String> {
    let root = repo_root()?;
    let engine_dir = root.join("crates/lighttracker-engine");
    let lib_rs = fs::read_to_string(engine_dir.join("src/lib.rs"))
        .map_err(|err| format!("failed to read lighttracker-engine/src/lib.rs: {err}"))?;

    let stream: TokenStream = lib_rs
        .parse()
        .map_err(|err| format!("failed to lex lighttracker-engine/src/lib.rs: {err}"))?;
    let tokens: Vec<TokenTree> = stream.into_iter().collect();

    assert!(
        has_inner_ident_attr(&tokens, "no_std"),
        "lighttracker-engine/src/lib.rs must carry #![no_std]"
    );
    assert!(
        has_inner_forbid_attr(&tokens, "unsafe_code"),
        "lighttracker-engine/src/lib.rs must carry #![forbid(unsafe_code)]"
    );
    assert!(
        has_extern_crate(&tokens, "alloc"),
        "lighttracker-engine/src/lib.rs must declare extern crate alloc;"
    );

    let kept_raw = fs::read_to_string(engine_dir.join("dependencies.txt"))
        .map_err(|err| format!("failed to read dependencies.txt: {err}"))?;
    let expected: Vec<String> = kept_raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();

    let output = Command::new("cargo")
        .args([
            "tree",
            "--locked",
            "-p",
            "lighttracker-engine",
            "-e",
            "normal",
            "--target",
            "all",
            "--all-features",
            "--prefix",
            "none",
        ])
        .current_dir(&root)
        .output()
        .map_err(|err| format!("failed to invoke cargo tree: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("cargo tree failed: {stderr}"));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut actual: Vec<String> = stdout
        .lines()
        .map(|line| line.split(" (").next().unwrap_or("").trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect();
    actual.sort_unstable();
    actual.dedup();

    let root_manifest_raw = fs::read_to_string(root.join("Cargo.toml"))
        .map_err(|err| format!("failed to read Cargo.toml: {err}"))?;
    let root_manifest: Table = root_manifest_raw
        .parse()
        .map_err(|err| format!("failed to parse Cargo.toml: {err}"))?;
    let ws_version = root_manifest
        .get("workspace")
        .and_then(Value::as_table)
        .and_then(|ws| ws.get("package"))
        .and_then(Value::as_table)
        .and_then(|pkg| pkg.get("version"))
        .and_then(Value::as_str)
        .ok_or_else(|| String::from("missing [workspace.package].version in Cargo.toml"))?;

    assert_eq!(actual, expected);
    assert_eq!(
        actual,
        vec![
            String::from("libm v0.2.16"),
            format!("lighttracker-engine v{ws_version}"),
        ]
    );
    Ok(())
}
