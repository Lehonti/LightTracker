use std::io::Write;
use std::process::Command;

fn main() -> std::io::Result<()> {
    let target = std::env::var("TARGET").unwrap_or_else(|_| String::from("unknown"));
    let rustc_bin = std::env::var_os("RUSTC").unwrap_or_else(|| std::ffi::OsString::from("rustc"));
    let output = Command::new(rustc_bin).arg("--version").output()?;
    if !output.status.success() {
        return Err(std::io::Error::other(format!(
            "rustc --version exited with status {}",
            output.status
        )));
    }
    let rustc_version = String::from_utf8(output.stdout)
        .map_err(std::io::Error::other)?
        .trim()
        .to_owned();

    let mut out = std::io::stdout().lock();
    writeln!(out, "cargo:rerun-if-changed=build.rs")?;
    writeln!(out, "cargo:rustc-env=LIGHTTRACKER_BUILD_TARGET={target}")?;
    writeln!(
        out,
        "cargo:rustc-env=LIGHTTRACKER_RUSTC_VERSION={rustc_version}"
    )?;
    out.flush()
}
