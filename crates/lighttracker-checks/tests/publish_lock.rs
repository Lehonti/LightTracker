use std::fs;
use std::path::PathBuf;

use toml::Value;

#[test]
fn every_workspace_crate_sets_publish_false() -> Result<(), String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .ok_or_else(|| String::from("expected crates/lighttracker-checks under repo root"))?;
    let root_raw = fs::read_to_string(root.join("Cargo.toml"))
        .map_err(|err| format!("failed to read root Cargo.toml: {err}"))?;
    let doc: Value = toml::from_str(&root_raw)
        .map_err(|err| format!("failed to parse root Cargo.toml: {err}"))?;
    let members = doc
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(Value::as_array)
        .ok_or_else(|| String::from("workspace.members must exist"))?;
    for member in members {
        let rel = member
            .as_str()
            .ok_or_else(|| format!("non-string workspace member: {member:?}"))?;
        let path = root.join(rel).join("Cargo.toml");
        let raw = fs::read_to_string(&path)
            .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
        let member_doc: Value = toml::from_str(&raw)
            .map_err(|err| format!("failed to parse {}: {err}", path.display()))?;
        let publish = member_doc
            .get("package")
            .and_then(|p| p.get("publish"))
            .and_then(Value::as_bool);
        assert_eq!(
            publish,
            Some(false),
            "{} must set package.publish = false",
            path.display()
        );
    }
    Ok(())
}
