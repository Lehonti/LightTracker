use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

// Mirrors `make install VORBIS=0` by filtering through `data/without-vorbis.sed` when `vorbis` is off.
pub fn surface(path: &Path) -> Result<String, Box<dyn Error>> {
    if cfg!(feature = "vorbis") {
        return Ok(fs::read_to_string(path)?);
    }
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/without-vorbis.sed");
    let out = Command::new("sed")
        .arg("-f")
        .arg(&script)
        .arg(path)
        .output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("sed -f {} {}: {stderr}", script.display(), path.display()).into());
    }
    Ok(String::from_utf8(out.stdout)?)
}
