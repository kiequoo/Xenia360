//! A packager (an AppImage, a distro image) can ship its own Xenia next to the
//! dashboard. Setting `XENIA360_BUNDLED_EMULATOR` to that executable pins it:
//! the dashboard uses it as Xenia Edge and never downloads, detects, or lets
//! the user pick another build.

use std::path::PathBuf;

use super::download::Build;
use crate::config::{AppSettings, InstalledBuild};

pub const ENV: &str = "XENIA360_BUNDLED_EMULATOR";

pub fn path() -> Option<PathBuf> {
    std::env::var_os(ENV).filter(|value| !value.is_empty()).map(PathBuf::from)
}

pub fn is_active() -> bool {
    path().is_some()
}

/// Point the settings at the bundled build. Run on every start: an AppImage
/// mounts at a new path each time, so a saved path goes stale.
pub fn pin(settings: &mut AppSettings, emulator: PathBuf) {
    settings.xenia_path = None;
    settings.canary_install = InstalledBuild::default();
    settings.set_build(Build::Edge, emulator, InstalledBuild::default());
    settings.active_build = Build::Edge;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_replaces_saved_builds() {
        let mut settings = AppSettings {
            xenia_path: Some(PathBuf::from("/opt/xenia_canary")),
            edge_path: Some(PathBuf::from("/tmp/old-mount/xenia_edge")),
            active_build: Build::Canary,
            ..Default::default()
        };
        pin(&mut settings, PathBuf::from("/tmp/new-mount/xenia_edge"));
        assert_eq!(settings.xenia_path, None);
        assert_eq!(settings.edge_path, Some(PathBuf::from("/tmp/new-mount/xenia_edge")));
        assert_eq!(settings.active_build, Build::Edge);
    }
}
