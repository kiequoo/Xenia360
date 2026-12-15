//! Application settings (library dirs, Xenia path) persisted in the SQLite
//! `settings` table as JSON.

use std::path::{PathBuf};

use serde::{Deserialize, Serialize};

use crate::library::cache::Cache;
use crate::emulator::{download::Build, profile::OfflineProfile};

const SETTINGS_KEY: &str = "app-settings-v1";

/// Default controller combination that gracefully closes a running game.
pub const DEFAULT_EXIT_COMBO: &str = "LB+RB+X";

/// Library sort order (user-selectable, persisted; spec: "searching,
/// sorting, filtering, favorites, and playtime tracking").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SortMode {
    /// Title A→Z (also the Recently Played fallback — that section keeps
    /// its natural newest-first order unless an explicit mode is chosen).
    #[default]
    Title,
    /// Last played, newest first.
    LastPlayed,
    /// Total playtime, most played first.
    Playtime,
    /// Release date, newest first (ISO `YYYY-MM-DD` strings — lexicographic
    /// order is chronological; undated games sort last).
    ReleaseDate,
}

impl SortMode {
    /// All modes in cycle order (settings row cycles through these).
    pub const ALL: [SortMode; 4] = [
        SortMode::Title,
        SortMode::LastPlayed,
        SortMode::Playtime,
        SortMode::ReleaseDate,
    ];

    /// Next mode in the cycle.
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|m| *m == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    /// Display label (settings row value).
    pub fn label(self) -> &'static str {
        match self {
            SortMode::Title => "Title",
            SortMode::LastPlayed => "Last Played",
            SortMode::Playtime => "Playtime",
            SortMode::ReleaseDate => "Release Date",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    /// Directories scanned for games.
    pub library_dirs: Vec<PathBuf>,
    /// Manually selected Xenia Canary executable (None = auto-detect later).
    pub xenia_path: Option<PathBuf>,
    #[serde(default)]
    pub edge_path: Option<PathBuf>,
    #[serde(default)]
    pub active_build: Build,
    #[serde(default)]
    pub canary_install: InstalledBuild,
    #[serde(default)]
    pub edge_install: InstalledBuild,
    #[serde(default)]
    pub offline_profile: Option<OfflineProfile>,
    #[serde(default)]
    pub use_offline_profile: bool,
    /// Last used view mode (true = grid). `serde(default)` keeps old settings
    /// files loadable after this field was added.
    #[serde(default)]
    pub view_mode_grid: bool,
    /// Controller combination (e.g. "LB+RB+X") that gracefully closes the
    /// running game. Defaults to [`DEFAULT_EXIT_COMBO`].
    #[serde(default = "default_exit_combo")]
    pub exit_combo: String,
    /// Library sort order. `serde(default)` keeps old settings files loadable.
    #[serde(default)]
    pub sort_mode: SortMode,
    /// Global Xenia override values (JSON blob, same shape as the per-game
    /// `games.overrides`). Applied as launch defaults; per-game overrides
    /// win where set. `serde(default)` keeps old settings files loadable.
    #[serde(default)]
    pub global_overrides: String,
    /// Settings › Xenia settings › Advanced settings: list every Xenia
    /// option (and a game page row for them), not only the main ones.
    #[serde(default)]
    pub xenia_advanced: bool,
    /// When Xenia360 last looked for a newer version of itself (Unix
    /// seconds); the automatic check runs at most once a day.
    #[serde(default)]
    pub update_checked_at: i64,
    /// Dashboard theme: false = Dark, true = Silver.
    #[serde(default)]
    pub theme_silver: bool,
    /// Interface sound volume: an index into `sound::LEVELS` (0 = Off).
    #[serde(default = "default_ui_sounds")]
    pub ui_sounds: u8,
    /// The user's SteamGridDB API key (wide capsules for Steam shortcuts).
    #[serde(default)]
    pub steamgriddb_key: Option<String>,
    /// Gamer pictures this dashboard wrote, by profile XUID.
    #[serde(default)]
    pub gamerpics: std::collections::HashMap<String, GamerpicChoice>,
}

/// A gamer picture written into a profile by the dashboard.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamerpicChoice {
    /// SHA-1 of the `tile_64.png` written (tells ours from a later change).
    pub sha1: String,
    /// Gallery index, or None for the user's own picture.
    pub picture: Option<u8>,
}

// Manual impl: derived Default would give exit_combo "" instead of the
// documented default (serde defaults only apply while deserializing).
impl Default for AppSettings {
    fn default() -> Self {
        Self {
            library_dirs: vec![],
            xenia_path: None,
            edge_path: None,
            active_build: Build::Canary,
            canary_install: InstalledBuild::default(),
            edge_install: InstalledBuild::default(),
            offline_profile: None,
            use_offline_profile: false,
            view_mode_grid: false,
            exit_combo: default_exit_combo(),
            sort_mode: SortMode::default(),
            global_overrides: "{}".to_string(),
            xenia_advanced: false,
            update_checked_at: 0,
            theme_silver: false,
            ui_sounds: default_ui_sounds(),
            steamgriddb_key: None,
            gamerpics: Default::default(),
        }
    }
}

fn default_ui_sounds() -> u8 {
    crate::sound::DEFAULT_LEVEL
}

fn default_exit_combo() -> String {
    DEFAULT_EXIT_COMBO.to_string()
}

impl AppSettings {
    pub fn build_path(&self, build: Build) -> Option<&std::path::Path> {
        match build {
            Build::Canary => self.xenia_path.as_deref(),
            Build::Edge => self.edge_path.as_deref(),
        }
    }

    pub fn set_build(&mut self, build: Build, path: PathBuf, install: InstalledBuild) {
        match build {
            Build::Canary => {
                self.xenia_path = Some(path);
                self.canary_install = install;
            }
            Build::Edge => {
                self.edge_path = Some(path);
                self.edge_install = install;
            }
        }
    }

    pub fn install(&self, build: Build) -> &InstalledBuild {
        match build {
            Build::Canary => &self.canary_install,
            Build::Edge => &self.edge_install,
        }
    }

    pub fn storage_override(&self, build: Build) -> Option<PathBuf> {
        self.install(build).portable_root.clone().or_else(|| {
            self.build_path(build).and_then(crate::emulator::profile::portable_root)
        })
    }

    pub fn load(cache: &Cache) -> Self {
        cache
            .get_setting(SETTINGS_KEY)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, cache: &Cache) -> Result<(), String> {
        let s = serde_json::to_string(self).map_err(|e| e.to_string())?;
        cache.set_setting(SETTINGS_KEY, &s).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstalledBuild {
    pub version: Option<String>,
    pub portable_root: Option<PathBuf>,
}

/// Platform app-data directory for Xenia360.
///
/// - Windows: `%APPDATA%\Xenia360`
/// - Linux: `$XDG_DATA_HOME/xenia360` or `~/.local/share/xenia360`
/// - macOS: `~/Library/Application Support/Xenia360`
pub fn app_data_dir() -> PathBuf {
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("Xenia360");
        }
    } else if cfg!(target_os = "macos") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Xenia360");
        }
    } else if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("xenia360");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".local").join("share").join("xenia360");
    }
    PathBuf::from(".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_via_cache() {
        let cache = Cache::open_in_memory().unwrap();
        let s = AppSettings {
            library_dirs: vec![PathBuf::from("/games"), PathBuf::from("D:\\Xbox360")],
            xenia_path: Some(PathBuf::from("C:\\xenia\\xenia_canary.exe")),
            view_mode_grid: true,
            exit_combo: "LB+RB+B".to_string(),
            sort_mode: SortMode::Playtime,
            global_overrides: "{}".to_string(),
            ..AppSettings::default()
        };
        s.save(&cache).unwrap();
        let loaded = AppSettings::load(&cache);
        assert_eq!(loaded.library_dirs, s.library_dirs);
        assert_eq!(loaded.xenia_path, s.xenia_path);
        assert!(loaded.view_mode_grid);
        assert_eq!(loaded.exit_combo, "LB+RB+B");
        assert_eq!(loaded.sort_mode, SortMode::Playtime);
    }

    #[test]
    fn load_default_when_missing() {
        let cache = Cache::open_in_memory().unwrap();
        let loaded = AppSettings::load(&cache);
        assert!(loaded.library_dirs.is_empty());
        assert!(loaded.xenia_path.is_none());
        assert!(!loaded.view_mode_grid);
        assert_eq!(loaded.exit_combo, DEFAULT_EXIT_COMBO);
        assert_eq!(loaded.sort_mode, SortMode::Title);
    }

    #[test]
    fn legacy_settings_json_without_new_fields_loads() {
        let cache = Cache::open_in_memory().unwrap();
        // Pre-view_mode/pre-exit_combo/pre-sort settings blob (v1 files
        // written by earlier builds).
        cache
            .set_setting(
                "app-settings-v1",
                r#"{"library_dirs":["/games"],"xenia_path":null}"#,
            )
            .unwrap();
        let loaded = AppSettings::load(&cache);
        assert_eq!(loaded.library_dirs, vec![PathBuf::from("/games")]);
        assert!(!loaded.view_mode_grid);
        assert_eq!(loaded.exit_combo, DEFAULT_EXIT_COMBO);
        assert_eq!(loaded.sort_mode, SortMode::Title);
    }

    #[test]
    fn sort_mode_cycle_and_labels() {
        let mut m = SortMode::default();
        assert_eq!(m.label(), "Title");
        m = m.next();
        assert_eq!(m, SortMode::LastPlayed);
        m = m.next();
        assert_eq!(m, SortMode::Playtime);
        m = m.next();
        assert_eq!(m, SortMode::ReleaseDate);
        m = m.next(); // wraps
        assert_eq!(m, SortMode::Title);
        assert_eq!(SortMode::ALL.len(), 4);
    }
}
