//! Xenia360 updating itself from its GitHub releases.
//!
//! The newest release is read from the GitHub API (`releases/latest` skips
//! drafts and pre-releases). Its asset for this platform
//! (`xenia360-X.Y.Z-windows-x86_64.zip` / `xenia360-X.Y.Z-linux-x86_64.tar.gz`,
//! as `package-windows.sh` / `package-linux.sh` name them) is downloaded
//! next to the running executable and checked against GitHub's sha256
//! digest. Only the executable is taken from it: settings, the library and
//! artwork live in the data folders, not beside the program.
//!
//! A running program can be renamed but (on Windows) not overwritten, so the
//! swap renames the running `xenia360(.exe)` to `xenia360(.exe).old` and puts
//! the new one in its place. The new version deletes the `.old` file once its
//! window is up ([`remove_old`]); the old process waits for that before it
//! quits, and puts itself back ([`roll_back`]) if the new one exits first.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Where the releases are published.
#[cfg(not(all(target_os = "linux", target_arch = "aarch64")))]
const REPOSITORY: &str = "xenia-360/Xenia360";
/// The arm64 Linux build is published by this fork, as `vX.Y.Z-arm64.N`.
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const REPOSITORY: &str = "kiequoo/Xenia360";
/// The page to send the player to when the program folder can't be written.
#[cfg(not(all(target_os = "linux", target_arch = "aarch64")))]
pub const RELEASES_PAGE: &str = "https://github.com/xenia-360/Xenia360/releases/latest";
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
pub const RELEASES_PAGE: &str = "https://github.com/kiequoo/Xenia360/releases/latest";

/// (major, minor, patch, arm64 revision). The revision is 0 except for the
/// arm64 Linux releases, which are tagged `vX.Y.Z-arm64.N`.
pub type Version = (u64, u64, u64, u64);

/// "0.1.4", "v0.1.4" or "v0.1.4-arm64.2" → (0, 1, 4, 0) / (0, 1, 4, 2).
pub fn parse_version(text: &str) -> Option<Version> {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    let (numbers, revision) = match text.split_once("-arm64.") {
        Some((numbers, revision)) => (numbers, revision.parse::<u64>().ok()?),
        None => (text, 0),
    };
    let mut parts = numbers.split('.').map(|p| p.parse::<u64>().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??, revision);
    parts.next().is_none().then_some(version)
}

/// This program's version. An arm64 release build is told its revision by
/// the workflow (`XENIA360_ARM64_REVISION`); other builds are revision 0.
pub fn current() -> Version {
    let (major, minor, patch, _) = parse_version(env!("CARGO_PKG_VERSION")).expect("Cargo.toml version is X.Y.Z");
    let revision = option_env!("XENIA360_ARM64_REVISION").and_then(|r| r.parse().ok()).unwrap_or(0);
    (major, minor, patch, revision)
}

pub fn label(v: Version) -> String {
    if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        format!("{}.{}.{}-arm64.{}", v.0, v.1, v.2, v.3)
    } else {
        format!("{}.{}.{}", v.0, v.1, v.2)
    }
}

/// A release newer than or equal to this program, with this platform's
/// asset.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: Version,
    /// The release notes (Markdown).
    pub notes: String,
    url: String,
    size: u64,
    digest: String,
}

impl Release {
    pub fn is_newer(&self) -> bool {
        self.version > current()
    }
}

/// The arm64 Linux build, which this fork publishes as one AppImage.
const ARM64: bool = cfg!(all(target_os = "linux", target_arch = "aarch64"));

/// The release asset for `version` on this platform.
fn asset_name(version: Version, suffix: &str) -> String {
    if ARM64 { "Xenia360-arm64.AppImage".to_string() } else { format!("xenia360-{}-{suffix}", label(version)) }
}

/// The program file to replace: the AppImage on arm64 (`current_exe` is
/// inside its read-only mount), the executable elsewhere.
pub fn program_path() -> Result<PathBuf, String> {
    if ARM64 {
        return std::env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .ok_or_else(|| "this copy of Xenia360 is not an AppImage, so it can't update itself".to_string());
    }
    std::env::current_exe().map_err(|e| format!("Cannot find Xenia360's program file: {e}"))
}

/// The end of this platform's asset name, after `xenia360-X.Y.Z-`.
fn asset_suffix() -> Option<&'static str> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some("windows-x86_64.zip")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x86_64.tar.gz")
    } else if ARM64 {
        Some("arm64.AppImage")
    } else {
        None
    }
}

/// The executable inside the asset's folder.
fn executable_name() -> &'static str {
    if cfg!(windows) { "xenia360.exe" } else { "xenia360" }
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    digest: Option<String>,
}

/// Read a `releases/latest` answer.
fn parse_release(json: &str, suffix: &str) -> Result<Release, String> {
    let rel: GhRelease = serde_json::from_str(json).map_err(|e| format!("unexpected release data: {e}"))?;
    let version =
        parse_version(&rel.tag_name).ok_or_else(|| format!("release tag {} is not a version", rel.tag_name))?;
    let name = asset_name(version, suffix);
    let asset = rel
        .assets
        .into_iter()
        .find(|a| a.name == name)
        .ok_or_else(|| format!("release {} has no {name}", rel.tag_name))?;
    let digest = asset
        .digest
        .filter(|d| d.starts_with("sha256:"))
        .ok_or_else(|| format!("{name} has no checksum to verify it"))?;
    if !asset.browser_download_url.starts_with("https://") {
        return Err("the download link is not https".into());
    }
    Ok(Release { version, notes: rel.body.unwrap_or_default(), url: asset.browser_download_url, size: asset.size, digest })
}

/// The newest published release.
pub fn latest(client: &reqwest::blocking::Client) -> Result<Release, String> {
    let suffix = asset_suffix().ok_or("Xenia360 has no download for this system")?;
    let text = client
        .get(format!("https://api.github.com/repos/{REPOSITORY}/releases/latest"))
        .send()
        .map_err(|e| format!("network error: {e}"))?
        .error_for_status()
        .map_err(|e| format!("GitHub API error: {e}"))?
        .text()
        .map_err(|e| format!("network error: {e}"))?;
    parse_release(&text, suffix)
}

/// The first paragraph of the release notes as plain text, for the prompt.
pub fn notes_summary(notes: &str) -> String {
    let paragraph = notes
        .split("\n\n")
        .map(str::trim)
        .find(|p| !p.is_empty() && !p.starts_with('#'))
        .unwrap_or("");
    let plain: String = paragraph
        .replace("**", "")
        .replace('`', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    // The prompt has room for two lines.
    const MAX: usize = 100;
    if plain.chars().count() <= MAX {
        return plain;
    }
    let cut: String = plain.chars().take(MAX).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{}…", cut.trim_end_matches([',', ';', ':', ' ']))
}

/// `xenia360.exe` → `xenia360.exe.old`.
pub fn old_path(exe: &Path) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    exe.with_file_name(name)
}

/// Download `rel` into `dir` and check its size and checksum; returns the
/// archive.
fn download(
    client: &reqwest::blocking::Client,
    rel: &Release,
    dir: &Path,
    report: &mut dyn FnMut(f64),
) -> Result<PathBuf, String> {
    let part = dir.join("download");
    let mut resp = client
        .get(&rel.url)
        .send()
        .map_err(|e| format!("network error: {e}"))?
        .error_for_status()
        .map_err(|e| format!("download error: {e}"))?;
    let total = resp.content_length().unwrap_or(rel.size);
    {
        let mut file = fs::File::create(&part).map_err(|e| format!("cannot write {}: {e}", part.display()))?;
        let mut writer =
            crate::emulator::download::ProgressWriter { file: &mut file, done: 0, total, report };
        resp.copy_to(&mut writer).map_err(|e| format!("download failed: {e}"))?;
    }
    let size = fs::metadata(&part).map_err(|e| e.to_string())?.len();
    if size != rel.size {
        return Err("the download's size differs from the release".into());
    }
    crate::emulator::download::verify_digest(&part, &rel.digest)?;
    Ok(part)
}

/// Copy the executable out of a verified release archive to `out`. Only the
/// file at `<folder>/xenia360(.exe)` is read; nothing else is unpacked.
fn extract_executable(archive: &Path, out: &Path) -> Result<(), String> {
    if ARM64 {
        // The asset is the program itself.
        fs::rename(archive, out).map_err(|e| e.to_string())?;
        return check_program(out);
    }
    let wanted = executable_name();
    let is_ours = |path: &Path| {
        let parts: Vec<_> = path.components().collect();
        parts.len() == 2
            && matches!(parts[0], std::path::Component::Normal(_))
            && parts[1].as_os_str() == wanted
    };
    #[cfg(windows)]
    let found = {
        let file = fs::File::open(archive).map_err(|e| e.to_string())?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("cannot read the download: {e}"))?;
        let mut found = false;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
            if entry.is_file() && is_ours(Path::new(entry.name())) {
                let mut dest = fs::File::create(out).map_err(|e| e.to_string())?;
                std::io::copy(&mut entry, &mut dest).map_err(|e| e.to_string())?;
                found = true;
                break;
            }
        }
        found
    };
    #[cfg(not(windows))]
    let found = {
        let file = fs::File::open(archive).map_err(|e| e.to_string())?;
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
        let mut found = false;
        for entry in tar.entries().map_err(|e| format!("cannot read the download: {e}"))? {
            let mut entry = entry.map_err(|e| format!("cannot read the download: {e}"))?;
            let ours = entry.header().entry_type().is_file() && entry.path().is_ok_and(|p| is_ours(&p));
            if ours {
                let mut dest = fs::File::create(out).map_err(|e| e.to_string())?;
                std::io::copy(&mut entry, &mut dest).map_err(|e| e.to_string())?;
                found = true;
                break;
            }
        }
        found
    };
    if !found {
        return Err(format!("the download has no {wanted}"));
    }
    check_program(out)
}

/// `out` must be a program for this system; make it executable.
fn check_program(out: &Path) -> Result<(), String> {
    let wanted = executable_name();
    let mut magic = [0u8; 4];
    use std::io::Read;
    fs::File::open(out).and_then(|mut f| f.read_exact(&mut magic)).map_err(|e| e.to_string())?;
    let looks_right = if cfg!(windows) { magic.starts_with(b"MZ") } else { &magic == b"\x7fELF" };
    if !looks_right {
        return Err(format!("the {wanted} in the download is not a program"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(out, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Put `new` where `exe` is, keeping the running one as `exe.old`.
fn swap_in(new: &Path, exe: &Path) -> Result<(), String> {
    let old = old_path(exe);
    if old.exists() {
        fs::remove_file(&old).map_err(|e| format!("cannot remove {}: {e}", old.display()))?;
    }
    fs::rename(exe, &old).map_err(|e| format!("cannot move Xenia360 aside: {e}"))?;
    if let Err(e) = fs::rename(new, exe) {
        let _ = fs::rename(&old, exe);
        return Err(format!("cannot put the new Xenia360 in place: {e}"));
    }
    Ok(())
}

/// Download, verify and swap in `rel` over the program at `exe`. On success
/// the new version is at `exe` and the running one at [`old_path`]; start
/// the new one and wait for [`remove_old`].
pub fn install(
    client: &reqwest::blocking::Client,
    rel: &Release,
    exe: &Path,
    report: &mut dyn FnMut(f64),
) -> Result<(), String> {
    let dir = exe.parent().ok_or("cannot find Xenia360's folder")?;
    // A staging folder beside the program: the swap is then a rename on the
    // same drive, and an unwritable folder shows up before the download.
    let staging = tempfile::Builder::new()
        .prefix(".xenia360-update")
        .tempdir_in(dir)
        .map_err(|_| format!("Xenia360 can't write to {}. Download the update from {RELEASES_PAGE}", dir.display()))?;
    let archive = download(client, rel, staging.path(), report)?;
    let new = staging.path().join(executable_name());
    extract_executable(&archive, &new)?;
    swap_in(&new, exe)
}

/// The new version failed to start: put the old one back at `exe`.
pub fn roll_back(exe: &Path) -> Result<(), String> {
    let old = old_path(exe);
    if !old.exists() {
        return Err("the previous version is gone".into());
    }
    let _ = fs::remove_file(exe);
    fs::rename(&old, exe).map_err(|e| e.to_string())
}

/// Called once this version's window is up: the previous version (if this
/// one was just installed) is no longer needed, and its process takes the
/// file's removal as the sign that the update started.
pub fn remove_old(exe: &Path) -> bool {
    fs::remove_file(old_path(exe)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"{
        "tag_name": "v0.2.10",
        "body": "**Self-update.** Xenia360 now updates itself.\n\nMore text.",
        "assets": [
            {"name": "xenia360-0.2.10-linux-x86_64.tar.gz",
             "browser_download_url": "https://example.invalid/l.tar.gz", "size": 10,
             "digest": "sha256:00"},
            {"name": "xenia360-0.2.10-windows-x86_64.zip",
             "browser_download_url": "https://example.invalid/w.zip", "size": 11,
             "digest": null}
        ]
    }"#;

    #[test]
    fn versions_compare_as_numbers() {
        assert_eq!(parse_version("v0.1.4"), Some((0, 1, 4, 0)));
        assert_eq!(parse_version("v0.1.4-arm64.2"), Some((0, 1, 4, 2)));
        assert_eq!(parse_version("0.1.4-arm64."), None);
        assert!(parse_version("0.1.4-arm64.10").unwrap() > parse_version("0.1.4-arm64.9").unwrap());
        assert!(parse_version("0.1.5-arm64.1").unwrap() > parse_version("0.1.4-arm64.9").unwrap());
        assert_eq!(parse_version("0.1"), None);
        assert_eq!(parse_version("0.1.4.1"), None);
        assert!(parse_version("0.1.10").unwrap() > parse_version("0.1.9").unwrap());
    }

    #[test]
    #[cfg(not(all(target_os = "linux", target_arch = "aarch64")))]
    fn picks_this_platforms_asset_and_requires_a_checksum() {
        let rel = parse_release(JSON, "linux-x86_64.tar.gz").unwrap();
        assert_eq!(rel.version, (0, 2, 10, 0));
        assert_eq!(rel.url, "https://example.invalid/l.tar.gz");
        assert!(parse_release(JSON, "windows-x86_64.zip").unwrap_err().contains("checksum"));
        assert!(parse_release(JSON, "mac.zip").is_err());
    }

    #[test]
    fn the_prompt_gets_the_first_paragraph_in_plain_text() {
        assert_eq!(notes_summary("# Title\n\n**Self-update.** It `works`.\n\nMore."), "Self-update. It works.");
        let long = notes_summary(&"word, ".repeat(40));
        assert!(long.chars().count() <= 101 && long.ends_with("word…"), "{long}");
    }

    #[test]
    fn swap_and_roll_back_keep_one_working_program() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("xenia360");
        let new = dir.path().join("new");
        fs::write(&exe, b"old").unwrap();
        fs::write(&new, b"new").unwrap();
        swap_in(&new, &exe).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(fs::read(old_path(&exe)).unwrap(), b"old");
        roll_back(&exe).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"old");
        assert!(!old_path(&exe).exists());
        // After a good start the old copy is removed.
        fs::write(&new, b"new").unwrap();
        swap_in(&new, &exe).unwrap();
        assert!(remove_old(&exe));
        assert!(!remove_old(&exe));
    }

    #[test]
    #[cfg(not(all(target_os = "linux", target_arch = "aarch64")))]
    fn only_the_program_file_is_taken_from_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a");
        let name = executable_name();
        let program: &[u8] = if cfg!(windows) { b"MZ\x90\x00rest" } else { b"\x7fELFrest" };
        #[cfg(windows)]
        {
            let file = fs::File::create(&archive).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file(format!("../{name}"), opts).unwrap();
            std::io::Write::write_all(&mut zip, b"evil").unwrap();
            zip.start_file(format!("xenia360-9.9.9/{name}"), opts).unwrap();
            std::io::Write::write_all(&mut zip, program).unwrap();
            zip.finish().unwrap();
        }
        #[cfg(not(windows))]
        {
            let file = fs::File::create(&archive).unwrap();
            let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut tar = tar::Builder::new(gz);
            for (path, data) in [(format!("other/dir/{name}"), b"evil".as_slice()), (format!("xenia360-9.9.9/{name}"), program)] {
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o755);
                header.set_cksum();
                tar.append_data(&mut header, path, data).unwrap();
            }
            tar.into_inner().unwrap().finish().unwrap();
        }
        let out = dir.path().join("out");
        extract_executable(&archive, &out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), program);
    }

    #[test]
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    fn arm64_updates_from_the_appimage_release() {
        let json = r#"{"tag_name": "v0.1.5-arm64.3", "body": "x", "assets": [
            {"name": "Xenia360-arm64.AppImage", "browser_download_url": "https://example.invalid/a", "size": 5,
             "digest": "sha256:00"}]}"#;
        let rel = parse_release(json, asset_suffix().unwrap()).unwrap();
        assert_eq!(rel.version, (0, 1, 5, 3));
        assert_eq!(label(rel.version), "0.1.5-arm64.3");
        assert_eq!(rel.url, "https://example.invalid/a");
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("download"), dir.path().join("xenia360"));
        fs::write(&from, b"\x7fELFrest").unwrap();
        extract_executable(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"\x7fELFrest");
        fs::write(&from, b"nope").unwrap();
        assert!(extract_executable(&from, &dir.path().join("bad")).is_err());
    }
}
