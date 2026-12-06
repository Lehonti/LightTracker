use std::fs;
#[cfg(target_os = "linux")]
use std::io::ErrorKind;
use std::io::Write;
use std::path::{Path, PathBuf};

use lighttracker_engine::{ModuleFormat, READ_FORMATS, read_trackers_words};

#[cfg(target_os = "linux")]
use std::process::Command;

use crate::state_store_os::{TempFileGuard, create_exclusive_temp, sync_parent_dir};

pub const APP_ID: &str = "io.github.lehonti.LightTracker";

const KEYWORDS: [&str; 8] = [
    "tracker",
    "module",
    "chiptune",
    "demoscene",
    "xm",
    "s3m",
    "it",
    "mod",
];

const ICON_SVG: &[u8] =
    include_bytes!("../../../data/icons/hicolor/scalable/apps/io.github.lehonti.LightTracker.svg");

#[must_use]
fn desktop_mime_types() -> Vec<&'static str> {
    let mut types = Vec::new();
    for desc in &READ_FORMATS {
        for &mt in desc.media_types() {
            if !types.contains(&mt) {
                types.push(mt);
            }
        }
        // Freedesktop shared-mime-info groups MTM/ULT/669 under ProTracker's primary MIME type.
        let freedesktop_type = match desc.format() {
            ModuleFormat::Xm
            | ModuleFormat::S3m
            | ModuleFormat::Stm
            | ModuleFormat::Far
            | ModuleFormat::Mod
            | ModuleFormat::It => desc.primary_media_type(),
            ModuleFormat::Mtm | ModuleFormat::Ult | ModuleFormat::Six69 => {
                ModuleFormat::Mod.primary_media_type()
            }
        };
        if !types.contains(&freedesktop_type) {
            types.push(freedesktop_type);
        }
    }
    types
}

fn escape_desktop_exec_arg(exec_command: &str) -> Result<String, String> {
    if exec_command.is_empty() {
        return Err(String::from("desktop Exec command must not be empty"));
    }
    if exec_command
        .chars()
        .any(|ch| matches!(ch, '\n' | '\r' | '\0'))
    {
        return Err(String::from(
            "desktop Exec command contains forbidden control characters",
        ));
    }
    let needs_quoting = exec_command.chars().any(|ch| {
        matches!(
            ch,
            ' ' | '\t'
                | '"'
                | '\''
                | '\\'
                | '>'
                | '<'
                | '~'
                | '|'
                | '&'
                | ';'
                | '$'
                | '*'
                | '?'
                | '#'
                | '('
                | ')'
                | '`'
                | '='
                | '%'
        )
    });
    if !needs_quoting {
        return Ok(exec_command.to_owned());
    }
    // Desktop Entry spec: escape `%` as `%%`, double-quote escaping `"`, `` ` ``, `$`, `\`,
    // and double backslashes for `.desktop` string-value unescaping.
    let mut out = String::with_capacity(exec_command.len().saturating_add(8));
    out.push('"');
    for ch in exec_command.chars() {
        match ch {
            '%' => out.push_str("%%"),
            '\\' => out.push_str("\\\\\\\\"),
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out.push('"');
    Ok(out)
}

fn render_desktop_entry(exec_command: &str) -> Result<String, String> {
    let escaped_exec = escape_desktop_exec_arg(exec_command)?;
    let mime_list = desktop_mime_types().join(";");
    let trackers = read_trackers_words();
    let keywords = KEYWORDS.join(";");
    Ok(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.5\n\
         Name=LightTracker\n\
         GenericName=Tracker Module Player\n\
         Comment=Play {trackers} modules\n\
         Exec={escaped_exec} %F\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         Categories=AudioVideo;Audio;Player;\n\
         Keywords={keywords};\n\
         MimeType={mime_list};\n\
         StartupWMClass={APP_ID}\n"
    ))
}

#[must_use]
fn render_far_mime_xml() -> String {
    let far = ModuleFormat::Far.descriptor();
    let mime = far.primary_media_type();
    let comment = far.tracker_name();
    let ext = far.extension();
    let parent_mime = ModuleFormat::Mod.primary_media_type();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <mime-info xmlns=\"http://www.freedesktop.org/standards/shared-mime-info\">\n\
           <mime-type type=\"{mime}\">\n\
             <comment>{comment} module</comment>\n\
             <sub-class-of type=\"{parent_mime}\"/>\n\
             <glob pattern=\"*{ext}\"/>\n\
           </mime-type>\n\
         </mime-info>\n"
    )
}

#[cfg(target_os = "linux")]
fn run_optional_db_tool(tool: &str, target: &Path) -> Result<(), String> {
    match Command::new(tool).arg(target).output() {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            Err(format!(
                "{tool} {} failed ({}): {}",
                target.display(),
                out.status,
                stderr.trim()
            ))
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("failed to launch {tool}: {err}")),
    }
}

fn write_file_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (mut guard, tmp_path, mut file) = {
        let (path, file) = create_exclusive_temp(parent, ".lighttracker-df-", ".tmp")
            .map_err(|err| format!("failed to create temp file for {}: {err}", target.display()))?;
        (TempFileGuard::new(path.clone()), path, file)
    };
    let write_res = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|err| format!("failed to write {}: {err}", target.display()));
    drop(file);
    write_res?;
    fs::rename(&tmp_path, target)
        .map_err(|err| format!("failed to place {}: {err}", target.display()))?;
    guard.disarm();
    sync_parent_dir(parent).map_err(|err| format!("failed to sync {}: {err}", parent.display()))
}

/// Writes `.desktop`, custom MIME XML, and icon strictly under `data_dir` and updates desktop/MIME caches on Linux.
///
/// # Errors
/// Returns an error string if `exec_command` is invalid, file I/O fails, or cache updates fail.
pub fn install_desktop_files(data_dir: &Path, exec_command: &str) -> Result<Vec<PathBuf>, String> {
    let desktop_contents = render_desktop_entry(exec_command)?;
    let apps_dir = data_dir.join("applications");
    let mime_root = data_dir.join("mime");
    let mime_packages_dir = mime_root.join("packages");
    let icons_dir = data_dir.join("icons/hicolor/scalable/apps");
    for dir in [&apps_dir, &mime_packages_dir, &icons_dir] {
        fs::create_dir_all(dir)
            .map_err(|err| format!("failed to create {}: {err}", dir.display()))?;
    }

    let desktop_path = apps_dir.join(format!("{APP_ID}.desktop"));
    let mime_path = mime_packages_dir.join(format!("{APP_ID}.xml"));
    let icon_path = icons_dir.join(format!("{APP_ID}.svg"));

    write_file_atomic(&desktop_path, desktop_contents.as_bytes())?;
    write_file_atomic(&mime_path, render_far_mime_xml().as_bytes())?;
    write_file_atomic(&icon_path, ICON_SVG)?;

    #[cfg(target_os = "linux")]
    {
        run_optional_db_tool("update-mime-database", &mime_root)?;
        run_optional_db_tool("update-desktop-database", &apps_dir)?;
    }

    Ok(vec![desktop_path, mime_path, icon_path])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_covers_every_engine_format_and_xml_uses_descriptor() -> Result<(), String> {
        let desktop = render_desktop_entry("lighttracker-gtk")?;
        for desc in &READ_FORMATS {
            assert!(desktop.contains(desc.primary_media_type()));
        }
        let xml = render_far_mime_xml();
        let far = ModuleFormat::Far.descriptor();
        assert!(xml.contains(far.primary_media_type()));
        assert!(xml.contains(far.extension()));

        assert!(render_desktop_entry("lighttracker-gtk\nExec=evil").is_err());
        assert!(render_desktop_entry("lighttracker-gtk\0").is_err());
        assert!(render_desktop_entry("").is_err());
        let quoted = render_desktop_entry("/opt/My Apps/lt$100%/lighttracker-gtk")?;
        assert!(
            quoted.contains("Exec=\"/opt/My Apps/lt\\\\$100%%/lighttracker-gtk\" %F\n"),
            "unexpected escaped Exec line: {quoted}"
        );
        let root = std::env::temp_dir().join(format!(
            "lt-df-{}-{:016x}",
            std::process::id(),
            crate::state_store_os::random_hex_u64()
        ));
        assert!(install_desktop_files(&root, "bad\nExec=x").is_err());
        let written = install_desktop_files(&root, "/opt/My Apps/lighttracker-gtk")?;
        assert_eq!(written.len(), 3);
        for path in &written {
            assert!(path.is_file());
        }
        let leftover = fs::read_dir(root.join("applications"))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        let _ = fs::remove_dir_all(&root);
        assert_eq!(leftover, 0);
        Ok(())
    }

    #[test]
    fn data_files_are_what_the_player_renders() -> Result<(), String> {
        assert_eq!(
            include_str!("../../../data/io.github.lehonti.LightTracker.desktop"),
            render_desktop_entry("lighttracker-gtk")?,
            "data/io.github.lehonti.LightTracker.desktop is stale: write render_desktop_entry(\"lighttracker-gtk\") to it"
        );
        assert_eq!(
            include_str!("../../../data/io.github.lehonti.LightTracker.xml"),
            render_far_mime_xml(),
            "data/io.github.lehonti.LightTracker.xml is stale: write render_far_mime_xml() to it"
        );
        assert_eq!(
            ICON_SVG,
            include_bytes!("../../../web/public/icon.svg"),
            "the desktop icon in data/icons is a copy of the page's web/public/icon.svg"
        );
        Ok(())
    }

    #[test]
    fn metainfo_matches_the_entry_and_the_screenshots() {
        let metainfo = include_str!("../../../data/io.github.lehonti.LightTracker.metainfo.xml");
        assert!(metainfo.contains(&format!("<id>{APP_ID}</id>")));
        assert!(metainfo.contains(&format!(
            "<launchable type=\"desktop-id\">{APP_ID}.desktop</launchable>"
        )));
        let provided: Vec<&str> = metainfo
            .split("<mediatype>")
            .skip(1)
            .filter_map(|rest| rest.split("</mediatype>").next())
            .collect();
        assert_eq!(provided, desktop_mime_types());
        let keywords: Vec<&str> = metainfo
            .split("<keyword>")
            .skip(1)
            .filter_map(|rest| rest.split("</keyword>").next())
            .collect();
        assert_eq!(keywords, KEYWORDS);
        for (file, png) in [
            (
                "player.png",
                include_bytes!("../../../data/screenshots/player.png").as_slice(),
            ),
            (
                "song-text.png",
                include_bytes!("../../../data/screenshots/song-text.png").as_slice(),
            ),
        ] {
            // PNG IHDR width/height: big-endian u32 at offsets 16 and 20.
            let dimension = |at: usize| {
                png.get(at..at + 4)
                    .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
                    .map(u32::from_be_bytes)
            };
            let (Some(width), Some(height)) = (dimension(16), dimension(20)) else {
                unreachable!("data/screenshots/{file} is a PNG");
            };
            let image = metainfo
                .lines()
                .find(|line| line.contains(&format!("/data/screenshots/{file}<")))
                .unwrap_or_default();
            assert!(
                image.contains(&format!("width=\"{width}\" height=\"{height}\"")),
                "the metainfo declares {file} as `{image}`, not {width} x {height}"
            );
        }
    }
}
