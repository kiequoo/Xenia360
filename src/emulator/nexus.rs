//! Xenia Nexus is Xenia Edge for arm64 Linux: the emulator the dashboard
//! downloads there, or one a packager bundles. It lacks a few options that
//! upstream Xenia Edge has, and accepts different values for others.

use super::config::{SettingId, TWEAKS, adapt_for_edge};
use super::bundled;

/// True where the only emulator is Xenia Nexus.
pub const ACTIVE: bool = cfg!(all(target_os = "linux", target_arch = "aarch64"));

/// Whether games always start with Xenia Edge: Nexus, or a pinned bundle.
pub fn edge_only() -> bool {
    ACTIVE || bundled::is_active()
}

/// Options the dashboard offers that Xenia Nexus doesn't define.
/// Passing one stops it with "Invalid launch options".
const MISSING: [&str; 3] = ["vsync", "fps_overlay", "mute"];

pub fn has_setting(id: SettingId) -> bool {
    match id {
        SettingId::Vsync | SettingId::FpsOverlay => false,
        SettingId::Tweak(i) => !MISSING.contains(&TWEAKS[i].key),
        _ => true,
    }
}

/// Nexus's version of [`adapt_for_edge`]. Its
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
        assert!(!has_setting(SettingId::Vsync));
        assert!(!has_setting(SettingId::FpsOverlay));
        let missing: Vec<_> = (0..TWEAKS.len()).filter(|&i| !has_setting(SettingId::Tweak(i))).map(|i| TWEAKS[i].key).collect();
        assert_eq!(missing, ["mute"]);
    }
}
