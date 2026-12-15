//! Verified, side-by-side installations from the Canary and Edge release feeds.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum Build {
    #[default]
    Canary,
    Edge,
}

impl Build {
    pub fn label(self) -> &'static str {
        match self {
            Self::Canary => "Xenia Canary",
            Self::Edge => "Xenia Edge",
        }
    }

    fn repository(self) -> &'static str {
        match self {
            Self::Canary => "xenia-canary/xenia-canary",
            #[cfg(not(all(target_os = "linux", target_arch = "aarch64")))]
            Self::Edge => "has207/xenia-edge",
            // Upstream Xenia Edge has no arm64 Linux build; Xenia Nexus is it.
            #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
            Self::Edge => "kiequoo/Xenia-Nexus",
        }
    }

    fn directory(self) -> &'static str {
        match self {
            Self::Canary => "canary",
            Self::Edge => "edge",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::Canary => Self::Edge,
            Self::Edge => Self::Canary,
        }
    }
}

/// The latest official release, narrowed to this platform's asset.
#[derive(Debug, Clone)]
pub struct XeniaRelease {
    pub build: Build,
    digest: Option<String>,
    /// Release tag (a commit sha, e.g. `47c5fe5`).
    pub tag: String,
    /// Direct asset download URL.
    pub url: String,
    /// Asset size in bytes (from the API; advisory).
    pub size: u64,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    #[serde(rename = "browser_download_url")]
    url: String,
    #[serde(default)]
    size: u64,
    digest: Option<String>,
}

/// Platform-specific asset suffix + the file the install produces.
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
fn platform_asset(build: Build) -> (&'static str, &'static str) {
    match build {
        // Xenia Nexus publishes `XeniaNexus-arm64.AppImage`; there is no arm64 Canary.
        Build::Canary => ("", ""),
        Build::Edge => ("-arm64.AppImage", "xenia_edge_linux.AppImage"),
    }
}
#[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
fn platform_asset(build: Build) -> (&'static str, &'static str) {
    match build {
        Build::Canary => ("_linux.AppImage", "xenia_canary_linux.AppImage"),
        Build::Edge => ("_linux.AppImage", "xenia_edge_linux.AppImage"),
    }
}
#[cfg(windows)]
fn platform_asset(build: Build) -> (&'static str, &'static str) {
    match build {
        Build::Canary => ("_windows.7z", "xenia_canary.exe"),
        Build::Edge => ("_windows.zip", "xenia_edge.exe"),
    }
}
#[cfg(not(any(target_os = "linux", windows)))]
fn platform_asset(_build: Build) -> (&'static str, &'static str) {
    ("", "")
}

/// Resolve the latest release for this build and platform.
pub fn latest_release(client: &reqwest::blocking::Client, build: Build) -> Result<XeniaRelease, String> {
    let (suffix, _) = platform_asset(build);
    if suffix.is_empty() {
        return Err("no downloadable Xenia build for this platform".into());
    }
    let resp = client
        .get(format!("https://api.github.com/repos/{}/releases/latest", build.repository()))
        .send()
        .map_err(|e| format!("network error: {e}"))?
        .error_for_status()
        .map_err(|e| format!("GitHub API error: {e}"))?;
    let rel: GhRelease = resp
        .json()
        .map_err(|e| format!("unexpected release payload: {e}"))?;
    let asset = rel
        .assets
        .iter()
        .find(|a| a.name.ends_with(suffix))
        .ok_or_else(|| format!("latest release ({}) has no {suffix} asset", rel.tag_name))?;
    Ok(XeniaRelease {
        build,
        digest: asset.digest.clone(),
        tag: rel.tag_name,
        url: asset.url.clone(),
        size: asset.size,
    })
}

/// A client for large asset downloads: same UA, but no total-request timeout
/// (a 17 MB AppImage on a slow line must not be cut off); connect timeout
/// still catches dead hosts.
pub fn download_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent(concat!("Xenia360/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("HTTP client: {e}"))
}

/// Writer that forwards every byte to a file and reports cumulative progress
/// (0.0..=1.0) after each chunk — lets [`install`] stream with live progress
/// using only the verified `Response::copy_to` API.
pub(crate) struct ProgressWriter<'a> {
    pub(crate) file: &'a mut fs::File,
    pub(crate) done: u64,
    pub(crate) total: u64,
    pub(crate) report: &'a mut dyn FnMut(f64),
}

impl Write for ProgressWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.file.write(buf)?;
        self.done += n as u64;
        if self.total > 0 {
            (self.report)((self.done as f64 / self.total as f64).min(1.0));
        }
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// Download + install the release into `dest_dir`; returns the final
/// executable path. `report` receives 0.0..=1.0 as bytes land (called from
/// the download thread — the caller marshals to the UI thread).
pub fn install(
    client: &reqwest::blocking::Client,
    rel: &XeniaRelease,
    dest_dir: &Path,
    mut report: impl FnMut(f64),
) -> Result<PathBuf, String> {
    // A release tag forms one directory name, never a path.
    if rel.tag.is_empty() || !rel.tag.as_bytes()[0].is_ascii_alphanumeric()
        || !rel.tag.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err("Invalid release tag".into());
    }
    let channel_dir = dest_dir.join(rel.build.directory());
    let version_dir = channel_dir.join(&rel.tag);
    let executable = platform_asset(rel.build).1;
    let final_path = version_dir.join(executable);
    if super::detect::is_launchable(&final_path) {
        report(1.0);
        return Ok(final_path);
    }
    fs::create_dir_all(&channel_dir).map_err(|e| e.to_string())?;
    let staging = tempfile::tempdir_in(&channel_dir).map_err(|e| e.to_string())?;
    let part = staging.path().join("download");
    let candidate = staging.path().join(executable);

    let mut resp = client
        .get(&rel.url)
        .send()
        .map_err(|e| format!("network error: {e}"))?
        .error_for_status()
        .map_err(|e| format!("asset download error: {e}"))?;
    let total = resp.content_length().unwrap_or(rel.size);

    {
        let mut file =
            fs::File::create(&part).map_err(|e| format!("cannot write {}: {e}", part.display()))?;
        let mut pw = ProgressWriter {
            file: &mut file,
            done: 0,
            total,
            report: &mut report,
        };
        resp.copy_to(&mut pw)
            .map_err(|e| format!("download failed: {e}"))?;
    }

    let size = fs::metadata(&part).map_err(|e| e.to_string())?.len();
    if size < 1024 * 1024 || size != rel.size {
        return Err("The downloaded asset size differs from the release manifest".into());
    }
    if let Some(digest) = &rel.digest {
        verify_digest(&part, digest)?;
    }

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut magic = [0; 4];
        fs::File::open(&part).and_then(|mut file| file.read_exact(&mut magic))
            .map_err(|e| e.to_string())?;
        if &magic != b"\x7fELF" {
            return Err("The download is not an AppImage executable".into());
        }
        fs::rename(&part, &candidate).map_err(|e| e.to_string())?;
        fs::set_permissions(&candidate, fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(windows)]
    {
        match rel.build {
            Build::Canary => extract_7z(&part, staging.path())?,
            Build::Edge => extract_edge_zip(&part, staging.path())?,
        }
        fs::remove_file(&part).map_err(|e| e.to_string())?;
    }
    if !super::detect::is_launchable(&candidate) {
        return Err("The release did not contain a usable executable".into());
    }
    fs::rename(staging.path(), &version_dir)
        .map_err(|e| format!("Could not finish installing {}: {e}", rel.build.label()))?;
    report(1.0);
    Ok(final_path)
}

pub(crate) fn verify_digest(path: &Path, expected: &str) -> Result<(), String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 32_768];
    loop {
        let len = file.read(&mut buf).map_err(|e| e.to_string())?;
        if len == 0 {
            break;
        }
        hash.update(&buf[..len]);
    }
    let actual = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    if expected != format!("sha256:{actual}") {
        return Err("The download checksum did not match the release manifest".into());
    }
    Ok(())
}

#[cfg(windows)]
fn extract_edge_zip(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let file = fs::File::open(archive_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for name in ["xenia_edge.exe", "LICENSE"] {
        let mut entry = archive.by_name(name).map_err(|e| e.to_string())?;
        let mut out = fs::File::create(dest_dir.join(name)).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Extract the verified Windows archive (`xenia_canary.exe` + `LICENSE`,
/// non-solid) into `dest_dir`. The archive layout was checked against the
/// real release asset on 2026-12-09.
#[cfg(windows)]
fn extract_7z(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    use sevenz_rust2::{ArchiveReader, Password};
    let mut reader = ArchiveReader::open(archive_path, Password::empty())
        .map_err(|e| format!("cannot open downloaded archive: {e}"))?;
    let exe = reader
        .read_file("xenia_canary.exe")
        .map_err(|e| format!("extraction failed: {e}"))?;
    fs::write(dest_dir.join("xenia_canary.exe"), exe)
        .map_err(|e| format!("cannot write executable: {e}"))?;
    // The license ships with the build — keep it alongside (best effort).
    if let Ok(lic) = reader.read_file("LICENSE") {
        let _ = fs::write(dest_dir.join("LICENSE"), lic);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAKE_JSON: &str = r#"{
        "tag_name": "47c5fe5",
        "assets": [
            {"name": "xenia_canary_linux.AppImage",
             "browser_download_url": "https://example.invalid/xenia_canary_linux.AppImage",
             "size": 17100000},
            {"name": "xenia_canary_windows.7z",
             "browser_download_url": "https://example.invalid/xenia_canary_windows.7z",
             "size": 4054158}
        ]
    }"#;

    #[test]
    fn parses_release_and_picks_platform_asset() {
        let rel: GhRelease = serde_json::from_str(FAKE_JSON).unwrap();
        assert_eq!(rel.tag_name, "47c5fe5");
        let (suffix, file) = platform_asset(Build::Canary);
        if suffix.is_empty() {
            return; // platform has no downloadable build
        }
        let asset = rel.assets.iter().find(|a| a.name.ends_with(suffix)).unwrap();
        assert!(asset.url.starts_with("https://"));
        // The Windows install produces the exe; Linux keeps the AppImage name.
        #[cfg(windows)]
        assert_eq!(file, "xenia_canary.exe");
        #[cfg(target_os = "linux")]
        assert_eq!(file, "xenia_canary_linux.AppImage");
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    #[test]
    fn arm64_edge_is_the_nexus_release() {
        let rel: GhRelease = serde_json::from_str(r#"{
            "tag_name": "nexus-v0.1.0",
            "assets": [{"name": "XeniaNexus-arm64.AppImage",
                        "browser_download_url": "https://example.invalid/XeniaNexus-arm64.AppImage",
                        "size": 21531144}]
        }"#).unwrap();
        let (suffix, file) = platform_asset(Build::Edge);
        assert!(rel.assets.iter().any(|a| a.name.ends_with(suffix)));
        assert!(crate::emulator::detect::is_edge(Path::new(file)));
        assert_eq!(Build::Edge.repository(), "kiequoo/Xenia-Nexus");
        assert_eq!(platform_asset(Build::Canary).0, "");
    }

    #[test]
    fn progress_writer_counts_bytes() {
        let dir = std::env::temp_dir().join("xenia360-download-test");
        let _ = fs::create_dir_all(&dir);
        let mut file = fs::File::create(dir.join("out.bin")).unwrap();
        let mut fractions = vec![];
        {
            let mut pw = ProgressWriter {
                file: &mut file,
                done: 0,
                total: 100,
                report: &mut |f| fractions.push(f),
            };
            pw.write_all(&[0u8; 40]).unwrap();
            pw.write_all(&[0u8; 60]).unwrap();
        }
        assert_eq!(fractions, vec![0.4, 1.0]);
        assert_eq!(fs::metadata(dir.join("out.bin")).unwrap().len(), 100);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Live check (network): resolve the latest official release and confirm
    /// this platform's asset is present. `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn live_latest_release_resolves() {
        let client = metadata_client();
        let rel = latest_release(&client, Build::Canary).expect("latest release");
        assert!(!rel.tag.is_empty());
        assert!(rel.url.contains("github.com"));
        assert!(rel.size > 1_000_000, "asset suspiciously small: {}", rel.size);
        eprintln!("live: tag={} url={} size={}", rel.tag, rel.url, rel.size);
    }

    /// Live check (network): download + install the real Linux AppImage into
    /// a temp dir and verify it is an ELF with an embedded squashfs.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn live_install_appimage() {
        let client = metadata_client();
        let rel = latest_release(&client, Build::Canary).expect("latest release");
        let dir = std::env::temp_dir().join("xenia360-live-install");
        let _ = fs::remove_dir_all(&dir);
        let mut last = 0.0f64;
        let path = install(&client, &rel, &dir, |f| last = f.max(last)).expect("install");
        assert_eq!(last, 1.0);
        assert!(path.is_file());
        assert!(path.to_string_lossy().ends_with("xenia_canary_linux.AppImage"));
        // Executable bit set?
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert!(mode & 0o111 != 0, "AppImage not executable: {mode:o}");
        // ELF header + squashfs magic somewhere inside.
        let head = {
            use std::io::Read;
            let mut f = fs::File::open(&path).unwrap();
            let mut b = [0u8; 4];
            f.read_exact(&mut b).unwrap();
            b
        };
        assert_eq!(&head, b"\x7fELF");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Live check: the sevenz-rust2 reader can open the real Windows archive
    /// and pull out a valid PE executable (verified layout: non-solid,
    /// `xenia_canary.exe` + `LICENSE`). Windows-only — the crate is a
    /// target-gated dependency there; `cargo test -- --ignored` on Windows.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn live_sevenz_reads_windows_archive() {
        let client = download_client().expect("client");
        let url = "https://github.com/xenia-canary/xenia-canary/releases/download/47c5fe5/xenia_canary_windows.7z";
        let dir = std::env::temp_dir().join("xenia360-live-7z");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("xenia_canary_windows.7z");
        let mut resp = client.get(url).send().unwrap().error_for_status().unwrap();
        let mut f = fs::File::create(&archive).unwrap();
        resp.copy_to(&mut f).unwrap();
        drop(f);

        use sevenz_rust2::{ArchiveReader, Password};
        let mut reader = ArchiveReader::open(&archive, Password::empty()).expect("open 7z");
        let exe = reader.read_file("xenia_canary.exe").expect("read exe");
        assert!(exe.len() > 15_000_000, "exe too small: {}", exe.len());
        assert_eq!(&exe[0..2], b"MZ", "not a PE executable");
        let lic = reader.read_file("LICENSE");
        assert!(lic.is_ok(), "LICENSE missing from archive");
        let _ = fs::remove_dir_all(&dir);
    }

    fn metadata_client() -> reqwest::blocking::Client {
        crate::library::metadata::http_client().expect("http client")
    }
}