//! A packager (an AppImage, a distro image) can ship its own Xenia next to the
//! dashboard. Setting `XENIA360_BUNDLED_EMULATOR` to that executable pins it:
//! the dashboard uses it as Xenia Edge and never downloads, detects, or lets
//! the user pick another build.

use std::path::PathBuf;

use super::config::{SettingId, TWEAKS, adapt_for_edge};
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

/// Options the dashboard offers that the bundled emulator doesn't define.
/// Passing one stops it with "Invalid launch options".
const MISSING: [&str; 3] = ["vsync", "fps_overlay", "mute"];

pub fn has_setting(id: SettingId) -> bool {
    match id {
        SettingId::Vsync | SettingId::FpsOverlay => false,
        SettingId::Tweak(i) => !MISSING.contains(&TWEAKS[i].key),
        _ => true,
    }
}

/// The bundled emulator's version of [`adapt_for_edge`]. Its
/// `readback_resolve` takes `uma`, `fast`, `all` or `none`, not a boolean.
pub fn adapt(flags: Vec<String>) -> Vec<String> {
    flags
        .into_iter()
        .filter(|flag| {
            let key = flag.trim_start_matches("--").split('=').next().unwrap_or_default();
            !MISSING.contains(&key)
        })
        .flat_map(|flag| match flag.as_str() {
            "--readback_resolve=full" => vec!["--readback_resolve=all".to_string()],
            "--readback_resolve=fast" | "--readback_resolve=none" => vec![flag],
            _ => adapt_for_edge(vec![flag]),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapt_matches_the_bundled_emulator() {
        let flags = [
            "--vsync=false",
            "--fps_overlay=true",
            "--mute=true",
            "--readback_resolve=none",
            "--readback_resolve=fast",
            "--readback_resolve=full",
            "--render_target_path_vulkan=fsi",
            "--fullscreen",
        ];
        assert_eq!(
            adapt(flags.map(String::from).to_vec()),
            [
                "--readback_resolve=none",
                "--readback_resolve=fast",
                "--readback_resolve=all",
                "--render_target_path=accuracy",
                "--fullscreen",
            ]
        );
    }

    #[test]
    fn missing_settings_are_not_offered() {
        let offered: Vec<_> = crate::emulator::config::setting_order().into_iter().filter(|&id| has_setting(id)).collect();
        assert!(!offered.contains(&SettingId::Vsync));
        assert!(!offered.contains(&SettingId::FpsOverlay));
        assert_eq!(crate::emulator::config::setting_order().len() - offered.len(), MISSING.len());
    }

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
