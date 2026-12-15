//! Per-game Xenia launch overrides + patch awareness (M3).
//!
//! Verified against xenia-canary source (default branch `canary_experimental`,
//! commit `47c5fe5`, 2026-12-04 — full findings in PROGRESS.md session 8):
//!
//! - Flags are parsed by cxxopts: `--name=value`; bool flags also accept the
//!   bare form (`--fullscreen` == `--fullscreen=true`). Accepted bool values:
//!   `t/T/true/True/1` and `f/F/false/False/0` (anything else is a hard
//!   error in Xenia).
//! - `--gpu` is a **case-sensitive exact** string from `[any, d3d12, vulkan,
//!   null]`; unknown values are fatal.
//! - `--vsync` (bool, default true), `--fullscreen` (bool, default false).
//! - Re-verified 2026-12-10 against `canary_experimental` (`xenia_main.cc`,
//!   `gpu_flags.cc`, `emulator_window.cc`): `apu` (string, default "any",
//!   Windows: `[any, nop, sdl, xaudio2]`), `framerate_limit` (uint64,
//!   default 0 = unlimited), `discord` (bool, default true), and
//!   `fullscreen` (bool, default false) are all cvars → every one is a
//!   valid cxxopts launch flag.
//! - Xenia has **no built-in quit/exit hotkey** (the only window binding is
//!   F11 = toggle fullscreen), so the frontend's configurable hold-combo
//!   (`LB+RB+X` default) remains the graceful-exit mechanism.
//!
//! **Safety rules (source-verified)** — why this module never writes files:
//!
//! - Xenia REWRITES config files on startup and on every exit
//!   (`config::SaveConfig` writes all non-transient cvars to `config_path`,
//!   and a `--config` target becomes `config_path`). So the frontend must
//!   never author `xenia-canary.config.toml`, per-game
//!   `config/<TitleID>.config.toml`, or any `--config` target — they would
//!   be clobbered (or clobber the user).
//! - Per-game overrides are therefore applied as **per-launch CLI flags
//!   only**: nothing is persisted into Xenia's directory, and the user's
//!   config/saves are untouched.
//! - Patches are hardwired to `<storage_root>/patches/` (the exe directory
//!   in default Windows portable mode); there is no patch-dir flag. Listing
//!   and toggling individual `[[patch]]` options lives in `patches.rs`.

use serde::{Deserialize, Serialize};

use super::download::Build;
use super::xenia_options::{self, OPTIONS};

/// Verified `--gpu` values (case-sensitive, from `xenia_main.cc` GPU_OPTIONS).
pub const GPU_VALUES: &[&str] = if cfg!(windows) {
    &["d3d12", "vulkan", "null"]
} else {
    &["vulkan", "null"]
};

/// Verified `--apu` values for the Windows build (from `xenia_main.cc`
/// APU_OPTIONS minus "any", which is the cvar default and never passed).
pub const APU_VALUES: &[&str] = if cfg!(windows) {
    &["sdl", "xaudio2", "nop"]
} else {
    &["sdl", "nop"]
};

/// Frame-limit values offered by the UI (0 = Xenia default, unlimited).
/// Xenia's frame limiter also paces the guest vblank interrupt
/// (gpu/graphics_system.cc: 1000 / framerate_limit ms while vsync is on), so
/// 120 / 144 raise the display rate a game sees. Only games patched to wait one
/// vblank per frame (e.g. a "60 FPS" patch) render faster; others keep their
/// own pace or may speed up.
pub const FRAMERATE_LIMITS: [u64; 4] = [30, 60, 120, 144];

/// Settings-page groups, in tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Graphics,
    Display,
    Audio,
    Input,
    System,
    /// CPU, logging and GPU debugging options: for troubleshooting.
    Advanced,
}

impl Category {
    pub const ALL: [Category; 6] = [
        Category::Graphics,
        Category::Display,
        Category::Audio,
        Category::Input,
        Category::System,
        Category::Advanced,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Graphics => "Graphics",
            Category::Display => "Display",
            Category::Audio => "Audio",
            Category::Input => "Input",
            Category::System => "System",
            Category::Advanced => "Advanced",
        }
    }

    /// The page tab for an option in Xenia's config table `section`.
    pub fn of_section(section: &str) -> Category {
        match section {
            "GPU" | "D3D12" | "Vulkan" => Category::Graphics,
            "Display" | "Video" | "UI" => Category::Display,
            "APU" => Category::Audio,
            "HID" | "HID.Key" | "SDL" => Category::Input,
            "CPU" | "x64" | "a64" | "GPU.Debug" | "Logging" | "Memory" | "Other" => Category::Advanced,
            _ => Category::System,
        }
    }
}

/// Which Xenia builds accept an option. Xenia exits with "Invalid launch
/// options" on a flag it doesn't know (cxxopts throws in
/// `ParseLaunchArguments`), so a flag is only ever passed to a build that
/// has it. Checked against the option names in the Canary 47c5fe5 and Edge
/// 20261212.0 Linux binaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Both,
    CanaryOnly,
    EdgeOnly,
}

impl Support {
    pub fn has(self, build: Build) -> bool {
        match self {
            Support::Both => true,
            Support::CanaryOnly => build == Build::Canary,
            Support::EdgeOnly => build == Build::Edge,
        }
    }

    /// Short note for a build that lacks the option ("Canary only").
    pub fn missing_note(self, build: Build) -> Option<&'static str> {
        match self {
            _ if self.has(build) => None,
            Support::CanaryOnly => Some("Canary only"),
            Support::EdgeOnly => Some("Edge only"),
            Support::Both => None,
        }
    }
}

/// A compatibility or quality setting: a Xenia option passed as
/// `--<key>=<value>` with a fixed list of values. Keys, values and meanings
/// come from the `xenia-canary.config.toml` / `xenia-edge.config.toml` the
/// emulators write and the option text in their binaries; not choosing one
/// leaves the emulator's own config in charge.
pub struct Tweak {
    pub key: &'static str,
    pub label: &'static str,
    pub category: Category,
    pub support: Support,
    /// One line for the settings help strip.
    pub help: &'static str,
    /// (value passed to Xenia, label shown), in cycle order. Booleans list
    /// the value that differs from Xenia's default first.
    pub choices: &'static [(&'static str, &'static str)],
}

const ON_OFF: &[(&str, &str)] = &[("true", "On"), ("false", "Off")];
const OFF_ON: &[(&str, &str)] = &[("false", "Off"), ("true", "On")];

pub const TWEAKS: &[Tweak] = &[
    Tweak {
        key: "postprocess_antialiasing",
        label: "Anti-aliasing",
        category: Category::Graphics,
        support: Support::Both,
        help: "Smooths jagged edges on the final image. Recommended with AMD CAS or FSR.",
        choices: &[("fxaa", "FXAA"), ("fxaa_extreme", "FXAA extreme"), ("none", "Off")],
    },
    Tweak {
        key: "postprocess_scaling_and_sharpening",
        label: "Sharpening",
        category: Category::Graphics,
        support: Support::Both,
        help: "Sharpens or upscales the final image. FSR gives the best upscaling to large displays.",
        choices: &[("cas", "AMD CAS"), ("fsr", "AMD FSR"), ("bilinear", "Off")],
    },
    Tweak {
        key: "anisotropic_override",
        label: "Texture filtering",
        category: Category::Graphics,
        support: Support::Both,
        help: "Keeps textures sharp at steep angles. 16× is fine on most GPUs; rarely it causes artifacts.",
        choices: &[("5", "16× AF"), ("4", "8× AF"), ("3", "4× AF"), ("0", "Off")],
    },
    Tweak {
        key: "async_shader_compilation",
        label: "Async shaders",
        category: Category::Graphics,
        support: Support::Both,
        help: "Builds shaders in the background: no stutter, but brief glitches while they compile. Off stutters instead.",
        choices: OFF_ON,
    },
    // Canary: render_target_path_vulkan fbo/fsi. Edge names it
    // render_target_path performance/accuracy (see `adapt_for_edge`).
    Tweak {
        key: "render_target_path_vulkan",
        label: "Render path",
        category: Category::Graphics,
        support: Support::Both,
        help: "Performance is faster. Accuracy handles every pixel format but needs fragment shader interlock. Canary: Vulkan only.",
        choices: &[("fbo", "Performance"), ("fsi", "Accuracy")],
    },
    // Canary takes none/fast/full; Edge takes a boolean (see `adapt_for_edge`).
    Tweak {
        key: "readback_resolve",
        label: "Resolve readback",
        category: Category::Graphics,
        support: Support::Both,
        help: "Copies render-to-texture output back to game memory. Some games need it for effects; it costs speed.",
        choices: &[("fast", "Fast"), ("full", "Full"), ("none", "Off")],
    },
    Tweak {
        key: "readback_memexport",
        label: "Memexport readback",
        category: Category::Graphics,
        support: Support::CanaryOnly,
        help: "Lets the CPU read data that shaders export. A few games need it; each wait is costly.",
        choices: ON_OFF,
    },
    Tweak {
        key: "occlusion_query",
        label: "Occlusion queries",
        category: Category::Graphics,
        support: Support::Both,
        help: "How lens flares, culling and auto-exposure get visibility. Strict is most accurate; Fake is safest.",
        choices: &[("fake", "Fake"), ("fast", "Fast"), ("fast-alt", "Fast (alt)"), ("strict", "Strict")],
    },
    Tweak {
        key: "clear_memory_page_state",
        label: "Clear GPU page state",
        category: Category::Graphics,
        support: Support::Both,
        help: "Refreshes GPU-written memory pages. Fixes missing character models in Team Ninja games.",
        choices: ON_OFF,
    },
    Tweak {
        key: "texture_point_snap",
        label: "Texture point snap",
        category: Category::Graphics,
        support: Support::Both,
        help: "Fixes texture seams in games with virtual textures (id Tech 5) but can break others.",
        choices: ON_OFF,
    },
    Tweak {
        key: "depth_float24_convert_in_pixel_shader",
        label: "Accurate depth",
        category: Category::Graphics,
        support: Support::Both,
        help: "Converts depth precisely in shaders to fix striped surfaces. Heavy on the GPU.",
        choices: ON_OFF,
    },
    Tweak {
        key: "mulsc_round_toward_zero",
        label: "Volition geometry fix",
        category: Category::Graphics,
        support: Support::CanaryOnly,
        help: "Fixes broken geometry in several Volition engine games, such as Saints Row and Red Faction.",
        choices: ON_OFF,
    },
    Tweak {
        key: "postprocess_dither",
        label: "Dithering",
        category: Category::Display,
        support: Support::Both,
        help: "Smooths gradients when the image is reduced to 8 bits per channel. Off can suit 10-bit displays.",
        choices: OFF_ON,
    },
    Tweak {
        key: "kernel_display_gamma_type",
        label: "Display gamma",
        category: Category::Display,
        support: Support::Both,
        help: "The gamma curve the console reports to games. BT.709 (HDTV) is the default.",
        choices: &[("1", "sRGB"), ("0", "Linear"), ("2", "BT.709")],
    },
    Tweak {
        key: "mute",
        label: "Mute",
        category: Category::Audio,
        support: Support::Both,
        help: "Silences all game audio.",
        choices: ON_OFF,
    },
    Tweak {
        key: "xma_decoder",
        label: "XMA decoder",
        category: Category::Audio,
        support: Support::Both,
        help: "New is the most stable. Try Old or Master if a game's sound breaks; None decodes nothing.",
        choices: &[("new", "New"), ("old", "Old"), ("master", "Master"), ("fake", "None")],
    },
    Tweak {
        key: "use_dedicated_xma_thread",
        label: "XMA thread",
        category: Category::Audio,
        support: Support::Both,
        help: "Decodes audio on its own thread: faster, but some games then read stale audio data.",
        choices: ON_OFF,
    },
    Tweak {
        key: "vibration",
        label: "Vibration",
        category: Category::Input,
        support: Support::Both,
        help: "Controller rumble.",
        choices: OFF_ON,
    },
    Tweak {
        key: "guide_button",
        label: "Guide button",
        category: Category::Input,
        support: Support::Both,
        help: "Canary passes the Guide button to the game; Edge opens its own menu with it.",
        choices: OFF_ON,
    },
    Tweak {
        key: "controller_hotkeys",
        label: "Controller hotkeys",
        category: Category::Input,
        support: Support::CanaryOnly,
        help: "Xenia's own shortcuts on Xbox and PlayStation controllers.",
        choices: ON_OFF,
    },
    Tweak {
        key: "apply_title_update",
        label: "Title updates",
        category: Category::System,
        support: Support::Both,
        help: "Applies the installed title update when a game starts.",
        choices: OFF_ON,
    },
    Tweak {
        key: "apply_patches",
        label: "Game patches",
        category: Category::System,
        support: Support::Both,
        help: "Applies the patches you switched on. Off runs games unpatched.",
        choices: OFF_ON,
    },
    Tweak {
        key: "show_achievement_notification",
        label: "Achievement pop-ups",
        category: Category::System,
        support: Support::Both,
        help: "Shows a notification when you unlock an achievement.",
        choices: ON_OFF,
    },
    // 1 is "generally the full version license in Xbox Live Arcade titles";
    // -1 enables every license, which Xenia warns may be unstable.
    Tweak {
        key: "license_mask",
        label: "Content licenses",
        category: Category::System,
        support: Support::Both,
        help: "Full version unlocks most Arcade games. All enables every license, which Xenia warns may be unstable.",
        choices: &[("1", "Full version"), ("-1", "All")],
    },
    Tweak {
        key: "protect_zero",
        label: "Protect zero page",
        category: Category::System,
        support: Support::Both,
        help: "Guards memory address zero. Turning it off lets a few games that read it keep running.",
        choices: OFF_ON,
    },
    Tweak {
        key: "allow_plugins",
        label: "Plugins",
        category: Category::System,
        support: Support::Both,
        help: "Loads plugins and trainers from plugins/<Title ID>/ beside Xenia. Experimental.",
        choices: ON_OFF,
    },
    Tweak {
        key: "priority_class",
        label: "Process priority",
        category: Category::System,
        support: Support::Both,
        help: "Runs Xenia at a higher priority. It can help performance or cause problems.",
        choices: &[("1", "Above normal"), ("2", "High"), ("0", "Normal")],
    },
];

/// Every setting the dashboard offers, per game and globally. Index order
/// (see [`setting_order`]) is the order on screen and in `cycle_setting`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingId {
    Fullscreen,
    Vsync,
    Gpu,
    Apu,
    FrameLimit,
    Discord,
    InternalRes,
    ResScale,
    FpsOverlay,
    Letterbox,
    /// Index into [`TWEAKS`].
    Tweak(usize),
    /// Index into [`xenia_options::OPTIONS`].
    Option(usize),
}

pub struct SettingInfo {
    pub label: String,
    pub category: Category,
    pub support: Support,
    pub help: &'static str,
}

const FIXED: [SettingId; 10] = [
    SettingId::Gpu,
    SettingId::ResScale,
    SettingId::FrameLimit,
    SettingId::Fullscreen,
    SettingId::Vsync,
    SettingId::InternalRes,
    SettingId::FpsOverlay,
    SettingId::Letterbox,
    SettingId::Apu,
    SettingId::Discord,
];

pub fn setting_info(id: SettingId) -> SettingInfo {
    let info = |label: &str, category, support, help| SettingInfo { label: label.to_string(), category, support, help };
    match id {
        SettingId::Gpu => info("GPU backend", Category::Graphics, Support::Both,
            "The graphics API Xenia renders with."),
        SettingId::ResScale => info("Upscale", Category::Graphics, Support::Both,
            "Renders at 2×, 3× or 4× the native resolution. Needs a strong GPU; some effects can break."),
        SettingId::FrameLimit => info("Frame limit", Category::Graphics, Support::Both,
            "Caps the frame rate. Unlimited still holds 60 fps while VSync is on. 120 and 144 are for games with a 60 FPS patch; other games can run too fast."),
        SettingId::Fullscreen => info("Fullscreen", Category::Display, Support::Both,
            "Starts games fullscreen. F11 switches while playing."),
        SettingId::Vsync => info("VSync", Category::Display, Support::Both,
            "Shows frames in step with the display so they don't tear. Off can lower latency."),
        SettingId::InternalRes => info("Internal resolution", Category::Display, Support::EdgeOnly,
            "The output resolution reported to games that support more than one."),
        SettingId::FpsOverlay => info("FPS counter", Category::Display, Support::Both,
            "Shows the frame rate in the top-left corner."),
        SettingId::Letterbox => info("Preserve aspect ratio", Category::Display, Support::Both,
            "Keeps the picture's shape with black bars instead of stretching it."),
        SettingId::Apu => info("Audio backend", Category::Audio, Support::Both,
            "The audio system Xenia plays sound through."),
        SettingId::Discord => info("Discord presence", Category::System, Support::Both,
            "Shows the game you're playing on your Discord profile."),
        SettingId::Tweak(i) => {
            let t = &TWEAKS[i];
            info(t.label, t.category, t.support, t.help)
        }
        SettingId::Option(i) => {
            let o = &OPTIONS[i];
            SettingInfo {
                label: o.label(),
                category: Category::of_section(o.section),
                support: option_support(o),
                help: o.help,
            }
        }
    }
}

fn option_support(o: &xenia_options::XeniaOption) -> Support {
    match (o.canary.is_some(), o.edge.is_some()) {
        (true, false) => Support::CanaryOnly,
        (false, true) => Support::EdgeOnly,
        _ => Support::Both,
    }
}

/// The settings with their own controls, grouped by category (fixed ones
/// first in each group): the rows of a game's Game settings tab.
pub fn curated_order() -> Vec<SettingId> {
    let mut out = Vec::with_capacity(FIXED.len() + TWEAKS.len());
    for cat in Category::ALL {
        out.extend(FIXED.iter().copied().filter(|id| setting_info(*id).category == cat));
        out.extend((0..TWEAKS.len()).map(SettingId::Tweak).filter(|id| setting_info(*id).category == cat));
    }
    if super::nexus::edge_only() {
        out.retain(|&id| super::nexus::has_setting(id));
    }
    out
}

/// Every setting, grouped by category: the curated ones first, then every
/// other Xenia option by name. The rows of the Xenia settings page.
pub fn setting_order() -> Vec<SettingId> {
    let mut options: Vec<(String, SettingId)> =
        xenia_options::listed().map(|i| (OPTIONS[i].label(), SettingId::Option(i))).collect();
    options.sort_by(|a, b| a.0.cmp(&b.0));
    let curated = curated_order();
    let mut out = Vec::with_capacity(curated.len() + options.len());
    for cat in Category::ALL {
        out.extend(curated.iter().copied().filter(|id| setting_info(*id).category == cat));
        out.extend(options.iter().map(|(_, id)| *id).filter(|id| setting_info(*id).category == cat));
    }
    out
}

/// Option keys a flag for this setting uses (for the build filter).
fn flag_support(key: &str) -> Support {
    match key {
        "internal_display_resolution" => Support::EdgeOnly,
        _ => match TWEAKS.iter().find(|t| t.key == key) {
            Some(t) => t.support,
            // Dedicated settings: both builds (Edge spellings in adapt_for_edge).
            None if xenia_options::hidden(key) => Support::Both,
            None => xenia_options::find(key).map_or(Support::Both, option_support),
        },
    }
}

/// Whether `flag`'s value suits `build`'s definition of a listed option
/// (Canary and Edge define a few options with different types).
fn option_value_fits(flag: &str, build: Build) -> bool {
    let bare = flag.trim_start_matches("--");
    let Some((key, value)) = bare.split_once('=') else { return true };
    match xenia_options::find(key) {
        Some(o) if !xenia_options::hidden(key) => o
            .for_build(build)
            .is_some_and(|b| b.kind.normalize(value).is_ok_and(|v| v == value)),
        _ => true,
    }
}

/// `--key=value` / `--key` → `key`.
fn flag_key(flag: &str) -> &str {
    let bare = flag.trim_start_matches("--");
    bare.split_once('=').map_or(bare, |(k, _)| k)
}

/// Edge spellings for options it renamed or retyped (applied after the build
/// filter).
pub fn adapt_for_edge(flags: Vec<String>) -> Vec<String> {
    flags
        .into_iter()
        .map(|flag| match flag.as_str() {
            "--readback_resolve=none" => "--readback_resolve=false".to_string(),
            "--readback_resolve=fast" | "--readback_resolve=full" => "--readback_resolve=true".to_string(),
            // Edge: "render_target_path … Use: [performance, accuracy]
            // … Maps to 'fbo' on Vulkan … Maps to 'fsi' on Vulkan".
            "--render_target_path_vulkan=fbo" => "--render_target_path=performance".to_string(),
            "--render_target_path_vulkan=fsi" => "--render_target_path=accuracy".to_string(),
            // Edge renamed vsync (its config_helpers.h aliases vsync →
            // guest_display_refresh_cap with the same value).
            "--vsync=false" => "--guest_display_refresh_cap=false".to_string(),
            "--vsync=true" => "--guest_display_refresh_cap=true".to_string(),
            _ => flag,
        })
        .collect()
}

/// Keep only flags `build` accepts, in its spelling.
pub fn flags_for_build(flags: Vec<String>, build: Build) -> Vec<String> {
    let kept: Vec<String> = flags
        .into_iter()
        .filter(|f| flag_support(flag_key(f)).has(build) && option_value_fits(f, build))
        .collect();
    if super::nexus::edge_only() {
        return super::nexus::adapt(kept);
    }
    match build {
        Build::Edge => adapt_for_edge(kept),
        Build::Canary => kept,
    }
}

/// Drop flags whose option the build's own config file doesn't list. Xenia
/// writes every config option to that file on each run, so when the file is
/// at least as new as the executable it is the build's exact option list.
/// Returns the dropped flags (for the log).
pub fn retain_known(flags: &mut Vec<String>, known: &std::collections::HashSet<String>) -> Vec<String> {
    let (keep, drop): (Vec<String>, Vec<String>) = std::mem::take(flags).into_iter().partition(|f| known.contains(flag_key(f)));
    *flags = keep;
    drop
}

/// Option names in a Xenia config file (every `key = value` in any table).
pub fn config_keys(text: &str) -> Option<std::collections::HashSet<String>> {
    let table: toml::Table = text.parse().ok()?;
    let mut keys = std::collections::HashSet::new();
    fn walk(table: &toml::Table, keys: &mut std::collections::HashSet<String>) {
        for (k, v) in table {
            match v {
                toml::Value::Table(t) => walk(t, keys),
                _ => {
                    keys.insert(k.clone());
                }
            }
        }
    }
    walk(&table, &mut keys);
    Some(keys)
}

/// Per-game emulator overrides. `None` = Xenia's default (no flag passed).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fullscreen: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vsync: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<String>,
    /// Audio backend (`--apu`); `None` = Xenia default ("any").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apu: Option<String>,
    /// Emulation frame cap (`--framerate_limit`); `None` = unlimited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub framerate_limit: Option<u64>,
    /// Discord rich presence (`--discord`); `None` = Xenia default (on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discord: Option<bool>,
    /// Internal display resolution enum (`--internal_display_resolution`),
    /// wiki-verified: 8 = 1280×720 (default), 13 = 1440×900, 16 = 1920×1080.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub internal_res: Option<u32>,
    /// Resolution upscale (`--draw_resolution_scale_x/y`), wiki-verified
    /// 1..7 (1 = default 1280×720 base); passed on both axes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub res_scale: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps_overlay: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letterbox: Option<bool>,
    /// Chosen [`TWEAKS`] values by key. Keys or values not in the table are
    /// ignored, so an old or hand-edited entry can't produce a bad flag.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub tweaks: std::collections::BTreeMap<String, String>,
    /// Values for the other Xenia options ([`xenia_options::OPTIONS`]) by
    /// name, as launch values. Names that are no longer listed are ignored.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub options: std::collections::BTreeMap<String, String>,
    /// The Xenia build this game starts with ("canary" or "edge"); None
    /// follows Settings › Switch emulator. Per game only, never a flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emulator: Option<String>,
}

impl GameOverrides {
    /// Parse the JSON blob from the `games.overrides` column (NULL/empty →
    /// defaults; unknown/invalid JSON → defaults, never an error).
    pub fn from_json(json: Option<&str>) -> Self {
        match json.and_then(|s| serde_json::from_str::<GameOverrides>(s).ok()) {
            Some(o) => o,
            None => Self::default(),
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }

    /// CLI flags for a launch — only non-default values are passed (verified
    /// syntax; empty vec = pure Xenia defaults).
    pub fn launch_flags(&self) -> Vec<String> {
        let mut flags = Vec::new();
        // Pass fullscreen when explicitly set either way: the emulator's own
        // config file can say `fullscreen = true`, so an explicit Off must
        // override it with `--fullscreen=false` (default → no flag).
        match self.fullscreen {
            Some(true) => flags.push("--fullscreen".to_string()),
            Some(false) => flags.push("--fullscreen=false".to_string()),
            None => {}
        }
        // Xenia default is vsync on → only pass the flag when disabling.
        if self.vsync == Some(false) {
            flags.push("--vsync=false".to_string());
        }
        if let Some(gpu) = &self.gpu {
            flags.push(format!("--gpu={gpu}"));
        }
        // "any" is the cvar default and is never stored/passed.
        if let Some(apu) = &self.apu {
            flags.push(format!("--apu={apu}"));
        }
        if let Some(limit) = self.framerate_limit {
            if limit > 0 {
                flags.push(format!("--framerate_limit={limit}"));
            }
        }
        // Xenia default is on → only pass the flag when disabling.
        if self.discord == Some(false) {
            flags.push("--discord=false".to_string());
        }
        // 8 (1280×720) is the Xenia default → only pass explicit choices.
        if let Some(v) = self.internal_res {
            if v != 8 {
                flags.push(format!("--internal_display_resolution={v}"));
            }
        }
        // Passing 1× explicitly overrides scaling from Xenia's own config.
        if let Some(v) = self.res_scale.filter(|v| (1..=7).contains(v)) {
            flags.push(format!("--draw_resolution_scale_x={v}"));
            flags.push(format!("--draw_resolution_scale_y={v}"));
        }
        if let Some(v) = self.fps_overlay {
            flags.push(format!("--fps_overlay={v}"));
        }
        if let Some(v) = self.letterbox {
            flags.push(format!("--present_letterbox={v}"));
        }
        for tweak in TWEAKS {
            if let Some(value) = self.tweak(tweak) {
                flags.push(format!("--{}={value}", tweak.key));
            }
        }
        for (key, value) in &self.options {
            if xenia_options::find(key).is_some() && !xenia_options::hidden(key) {
                flags.push(format!("--{key}={value}"));
            }
        }
        flags
    }

    /// The build this game is set to (None: the global choice).
    pub fn emulator(&self) -> Option<Build> {
        match self.emulator.as_deref() {
            Some("canary") => Some(Build::Canary),
            Some("edge") => Some(Build::Edge),
            _ => None,
        }
    }

    /// Default → Xenia Canary → Xenia Edge → Default.
    pub fn cycle_emulator(&mut self) {
        self.emulator = match self.emulator() {
            None => Some("canary".to_string()),
            Some(Build::Canary) => Some("edge".to_string()),
            Some(Build::Edge) => None,
        };
    }

    /// The chosen value for a tweak, if it is one of the tweak's choices.
    pub fn tweak(&self, tweak: &Tweak) -> Option<&'static str> {
        let value = self.tweaks.get(tweak.key)?;
        tweak.choices.iter().map(|(v, _)| *v).find(|v| v == value)
    }

    pub fn tweak_label(&self, tweak: &Tweak) -> &'static str {
        self.tweak(tweak)
            .and_then(|value| tweak.choices.iter().find(|(v, _)| *v == value))
            .map_or("Default", |(_, label)| label)
    }

    /// Cycle a tweak: Default → each choice in order → Default.
    pub fn cycle_tweak(&mut self, tweak: &Tweak) {
        let next = match self.tweak(tweak) {
            None => Some(tweak.choices[0].0),
            Some(cur) => {
                let pos = tweak.choices.iter().position(|(v, _)| *v == cur).unwrap_or(0);
                tweak.choices.get(pos + 1).map(|(v, _)| *v)
            }
        };
        match next {
            Some(value) => self.tweaks.insert(tweak.key.to_string(), value.to_string()),
            None => self.tweaks.remove(tweak.key),
        };
    }

    /// Launch flags for this override set, falling back to `base` (the global
    /// defaults) field-by-field where a value is unset.
    pub fn launch_flags_over(&self, base: &GameOverrides) -> Vec<String> {
        let merged = GameOverrides {
            fullscreen: self.fullscreen.or(base.fullscreen),
            vsync: self.vsync.or(base.vsync),
            gpu: self.gpu.clone().or_else(|| base.gpu.clone()),
            apu: self.apu.clone().or_else(|| base.apu.clone()),
            framerate_limit: self.framerate_limit.or(base.framerate_limit),
            discord: self.discord.or(base.discord),
            internal_res: self.internal_res.or(base.internal_res),
            res_scale: self.res_scale.or(base.res_scale),
            fps_overlay: self.fps_overlay.or(base.fps_overlay),
            letterbox: self.letterbox.or(base.letterbox),
            tweaks: {
                let mut tweaks = base.tweaks.clone();
                tweaks.extend(self.tweaks.clone());
                tweaks
            },
            options: {
                let mut options = base.options.clone();
                options.extend(self.options.clone());
                options
            },
            emulator: None,
        };
        merged.launch_flags()
    }

    /// Cycle the fullscreen override: Default → On → Off → Default.
    pub fn cycle_fullscreen(&mut self) {
        self.fullscreen = match self.fullscreen {
            None => Some(true),
            Some(true) => Some(false),
            Some(false) => None,
        };
    }

    /// Cycle the vsync override: Default → Off → On → Default.
    /// (Off first: disabling vsync is the common per-game tweak.)
    pub fn cycle_vsync(&mut self) {
        self.vsync = match self.vsync {
            None => Some(false),
            Some(false) => Some(true),
            Some(true) => None,
        };
    }

    /// Cycle the audio backend: Default → sdl → xaudio2 → nop → Default.
    pub fn cycle_apu(&mut self) {
        self.apu = cycle_string_list(&self.apu, APU_VALUES);
    }

    /// Cycle the frame limit: Default (unlimited) → 30 → 60 → Default.
    pub fn cycle_framerate_limit(&mut self) {
        self.framerate_limit = match self.framerate_limit {
            None => Some(FRAMERATE_LIMITS[0]),
            Some(cur) => {
                let pos = FRAMERATE_LIMITS.iter().position(|v| v == &cur);
                match pos {
                    Some(p) if p + 1 < FRAMERATE_LIMITS.len() => Some(FRAMERATE_LIMITS[p + 1]),
                    _ => None,
                }
            }
        };
    }

    /// Cycle internal resolution: Default → 1920×1080 → 1440×900 → Default.
    pub fn cycle_internal_res(&mut self) {
        self.internal_res = match self.internal_res {
            None => Some(16),
            Some(16) => Some(13),
            Some(13) => None,
            Some(_) => None,
        };
    }

    /// Cycle render scaling: emulator config, then explicit 1× through 4×.
    pub fn cycle_res_scale(&mut self) {
        self.res_scale = match self.res_scale {
            None => Some(1),
            Some(1) => Some(2),
            Some(2) => Some(3),
            Some(3) => Some(4),
            _ => None,
        };
    }

    /// Cycle Discord presence: Default (on) → Off → On → Default.
    pub fn cycle_discord(&mut self) {
        self.discord = match self.discord {
            None => Some(false),
            Some(false) => Some(true),
            Some(true) => None,
        };
    }

    /// Cycle the GPU override: Default → d3d12 → vulkan → null → Default.
    pub fn cycle_gpu(&mut self) {
        self.gpu = cycle_string_list(&self.gpu, GPU_VALUES);
    }

    /// The value shown for a setting ("Default" when unset); `build` picks
    /// the definition of an option the builds define differently.
    pub fn setting_label(&self, id: SettingId, build: Build) -> String {
        match id {
            SettingId::Fullscreen => fullscreen_label(self.fullscreen).to_string(),
            SettingId::Vsync => vsync_label(self.vsync).to_string(),
            SettingId::Gpu => gpu_label(self.gpu.as_deref()),
            SettingId::Apu => apu_label(self.apu.as_deref()),
            SettingId::FrameLimit => framerate_limit_label(self.framerate_limit),
            SettingId::Discord => discord_label(self.discord).to_string(),
            SettingId::InternalRes => internal_res_label(self.internal_res),
            SettingId::ResScale => res_scale_label(self.res_scale),
            SettingId::FpsOverlay => discord_label(self.fps_overlay).to_string(),
            SettingId::Letterbox => discord_label(self.letterbox).to_string(),
            SettingId::Tweak(i) => self.tweak_label(&TWEAKS[i]).to_string(),
            SettingId::Option(i) => match self.options.get(OPTIONS[i].key) {
                Some(value) => OPTIONS[i].shown(build).value_label(value),
                None => "Default".to_string(),
            },
        }
    }

    pub fn is_set(&self, id: SettingId) -> bool {
        match id {
            SettingId::Fullscreen => self.fullscreen.is_some(),
            SettingId::Vsync => self.vsync.is_some(),
            SettingId::Gpu => self.gpu.is_some(),
            SettingId::Apu => self.apu.is_some(),
            SettingId::FrameLimit => self.framerate_limit.is_some(),
            SettingId::Discord => self.discord.is_some(),
            SettingId::InternalRes => self.internal_res.is_some(),
            SettingId::ResScale => self.res_scale.is_some(),
            SettingId::FpsOverlay => self.fps_overlay.is_some(),
            SettingId::Letterbox => self.letterbox.is_some(),
            SettingId::Tweak(i) => self.tweak(&TWEAKS[i]).is_some(),
            SettingId::Option(i) => self.options.contains_key(OPTIONS[i].key),
        }
    }

    /// Step a setting to its next value (through Default). An option that
    /// takes a typed value is left as it is (see [`Self::set_option`]).
    pub fn cycle_setting(&mut self, id: SettingId, build: Build) {
        match id {
            SettingId::Fullscreen => self.cycle_fullscreen(),
            SettingId::Vsync => self.cycle_vsync(),
            SettingId::Gpu => self.cycle_gpu(),
            SettingId::Apu => self.cycle_apu(),
            SettingId::FrameLimit => self.cycle_framerate_limit(),
            SettingId::Discord => self.cycle_discord(),
            SettingId::InternalRes => self.cycle_internal_res(),
            SettingId::ResScale => self.cycle_res_scale(),
            SettingId::FpsOverlay => self.fps_overlay = cycle_on_off(self.fps_overlay),
            SettingId::Letterbox => self.letterbox = cycle_on_off(self.letterbox),
            SettingId::Tweak(i) => self.cycle_tweak(&TWEAKS[i]),
            SettingId::Option(i) => {
                let o = &OPTIONS[i];
                let def = o.shown(build);
                if def.cycles() {
                    match def.next_value(self.options.get(o.key).map(String::as_str)) {
                        Some(v) => self.options.insert(o.key.to_string(), v),
                        None => self.options.remove(o.key),
                    };
                }
            }
        }
    }

    /// Set option `i` to `input`, checked against `build`'s definition. A
    /// value equal to Xenia's default clears it.
    pub fn set_option(&mut self, i: usize, input: &str, build: Build) -> Result<(), String> {
        let o = &OPTIONS[i];
        let def = o.shown(build);
        let value = def.kind.normalize(input)?;
        if def.default == Some(value.as_str()) {
            self.options.remove(o.key);
        } else {
            self.options.insert(o.key.to_string(), value);
        }
        Ok(())
    }

    /// Back to Default (the emulator's own config, or the global setting).
    pub fn reset_setting(&mut self, id: SettingId) {
        match id {
            SettingId::Fullscreen => self.fullscreen = None,
            SettingId::Vsync => self.vsync = None,
            SettingId::Gpu => self.gpu = None,
            SettingId::Apu => self.apu = None,
            SettingId::FrameLimit => self.framerate_limit = None,
            SettingId::Discord => self.discord = None,
            SettingId::InternalRes => self.internal_res = None,
            SettingId::ResScale => self.res_scale = None,
            SettingId::FpsOverlay => self.fps_overlay = None,
            SettingId::Letterbox => self.letterbox = None,
            SettingId::Tweak(i) => {
                self.tweaks.remove(TWEAKS[i].key);
            }
            SettingId::Option(i) => {
                self.options.remove(OPTIONS[i].key);
            }
        }
    }

    /// Number of settings with a value.
    pub fn set_count(&self) -> usize {
        setting_order().into_iter().filter(|id| self.is_set(*id)).count()
    }
}

/// Default → On → Off → Default.
pub fn cycle_on_off(value: Option<bool>) -> Option<bool> {
    match value {
        None => Some(true),
        Some(true) => Some(false),
        Some(false) => None,
    }
}

/// Cycle a string option through a fixed value list: None → list[0] → …
/// → list[n] → None.
fn cycle_string_list(cur: &Option<String>, values: &[&str]) -> Option<String> {
    match cur {
        None => Some(values[0].to_string()),
        Some(c) => {
            let pos = values.iter().position(|v| v == c);
            match pos {
                Some(p) if p + 1 < values.len() => Some(values[p + 1].to_string()),
                _ => None,
            }
        }
    }
}

/// Display labels for the details-panel rows (pure data; the UI renders them).
pub fn fullscreen_label(v: Option<bool>) -> &'static str {
    match v {
        None => "Default",
        Some(true) => "On",
        Some(false) => "Off",
    }
}

pub fn vsync_label(v: Option<bool>) -> &'static str {
    match v {
        None => "Default",
        Some(true) => "On",
        Some(false) => "Off",
    }
}

pub fn gpu_label(v: Option<&str>) -> String {
    match v {
        None => "Default".to_string(),
        Some(g) => g.to_uppercase(),
    }
}

pub fn apu_label(v: Option<&str>) -> String {
    match v {
        None => "Default".to_string(),
        Some("sdl") => "SDL".to_string(),
        Some("xaudio2") => "XAudio2".to_string(),
        Some("nop") => "None".to_string(),
        Some(other) => other.to_uppercase(),
    }
}

pub fn framerate_limit_label(v: Option<u64>) -> String {
    match v {
        None => "Default".to_string(),
        Some(n) => format!("{n} fps"),
    }
}

pub fn internal_res_label(v: Option<u32>) -> String {
    match v {
        None => "Default".to_string(),
        Some(8) => "1280×720".to_string(),
        Some(13) => "1440×900".to_string(),
        Some(16) => "1920×1080".to_string(),
        Some(n) => format!("#{n}"),
    }
}

pub fn res_scale_label(v: Option<u32>) -> String {
    match v {
        None => "Default".to_string(),
        Some(n) => format!("{n}×"),
    }
}

pub fn discord_label(v: Option<bool>) -> &'static str {
    match v {
        None => "Default",
        Some(true) => "On",
        Some(false) => "Off",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_game_emulator_cycles_persists_and_is_never_a_flag() {
        let mut o = GameOverrides::default();
        assert_eq!(o.emulator(), None);
        o.cycle_emulator();
        assert_eq!(o.emulator(), Some(Build::Canary));
        o.cycle_emulator();
        assert_eq!(o.emulator(), Some(Build::Edge));
        let json = o.to_json();
        assert!(json.contains("\"emulator\":\"edge\""), "{json}");
        assert_eq!(GameOverrides::from_json(Some(&json)).emulator(), Some(Build::Edge));
        assert!(o.launch_flags_over(&GameOverrides::default()).is_empty());
        o.cycle_emulator();
        assert_eq!(o.emulator(), None);
        assert_eq!(o.to_json(), GameOverrides::default().to_json());
        // An unknown value is the default, not an error.
        assert_eq!(GameOverrides::from_json(Some(r#"{"emulator":"dolphin"}"#)).emulator(), None);
    }

    #[test]
    fn tweaks_cycle_and_become_verified_flags() {
        let aa = &TWEAKS[0];
        let mut o = GameOverrides::default();
        assert_eq!(o.tweak_label(aa), "Default");
        let labels: Vec<&str> = (0..4).map(|_| { o.cycle_tweak(aa); o.tweak_label(aa) }).collect();
        assert_eq!(labels, ["FXAA", "FXAA extreme", "Off", "Default"]);
        assert!(o.tweaks.is_empty());

        o.cycle_tweak(aa);
        let readback = TWEAKS.iter().find(|t| t.key == "readback_resolve").unwrap();
        o.cycle_tweak(readback);
        o.cycle_tweak(readback);
        let license = TWEAKS.iter().find(|t| t.key == "license_mask").unwrap();
        o.cycle_tweak(license);
        assert_eq!(o.launch_flags(), [
            "--postprocess_antialiasing=fxaa", "--readback_resolve=full", "--license_mask=1",
        ]);
        assert_eq!(adapt_for_edge(o.launch_flags())[1], "--readback_resolve=true");

        // Saved and merged over the global defaults key by key.
        let back = GameOverrides::from_json(Some(&o.to_json()));
        assert_eq!(back, o);
        let mut global = GameOverrides::default();
        global.tweaks.insert("license_mask".into(), "-1".into());
        global.tweaks.insert("occlusion_query".into(), "strict".into());
        let flags = o.launch_flags_over(&global);
        assert!(flags.contains(&"--license_mask=1".to_string()));
        assert!(flags.contains(&"--occlusion_query=strict".to_string()));

        // Anything outside the table is dropped.
        let bad = GameOverrides::from_json(Some(r#"{"tweaks":{"license_mask":"7","made_up":"1"}}"#));
        assert!(bad.launch_flags().is_empty());
    }

    #[test]
    fn overrides_json_roundtrip() {
        let o = GameOverrides {
            fullscreen: Some(true),
            vsync: Some(false),
            gpu: Some("d3d12".into()),
            apu: Some("xaudio2".into()),
            framerate_limit: Some(30),
            discord: Some(false),
            internal_res: Some(16),
            res_scale: Some(2),
            ..Default::default()
        };
        let json = o.to_json();
        assert_eq!(GameOverrides::from_json(Some(&json)), o);
    }

    #[test]
    fn overrides_defaults_and_bad_json() {
        assert_eq!(GameOverrides::from_json(None), GameOverrides::default());
        assert_eq!(GameOverrides::from_json(Some("")), GameOverrides::default());
        assert_eq!(
            GameOverrides::from_json(Some("not json")),
            GameOverrides::default()
        );
        // Partial JSON (future/legacy shapes) → missing fields default.
        let o = GameOverrides::from_json(Some(r#"{"vsync":false}"#));
        assert_eq!(o.vsync, Some(false));
        assert_eq!(o.fullscreen, None);
    }

    #[test]
    fn launch_flags_only_non_defaults() {
        // Defaults → no flags at all.
        assert!(GameOverrides::default().launch_flags().is_empty());
        // Fullscreen on, vsync off, gpu d3d12 → verified flag syntax.
        let o = GameOverrides {
            fullscreen: Some(true),
            vsync: Some(false),
            gpu: Some("d3d12".into()),
            ..Default::default()
        };
        assert_eq!(
            o.launch_flags(),
            vec!["--fullscreen", "--vsync=false", "--gpu=d3d12"]
        );
        // Explicit fullscreen Off is passed (it overrides the emulator's config
        // file); vsync "on" matches the Xenia default and is not.
        let o = GameOverrides {
            fullscreen: Some(false),
            vsync: Some(true),
            gpu: None,
            ..Default::default()
        };
        assert_eq!(o.launch_flags(), vec!["--fullscreen=false"]);
    }

    #[test]
    fn launch_flags_new_options() {
        // Audio backend, frame cap, Discord off → verified flag syntax.
        let o = GameOverrides {
            apu: Some("xaudio2".into()),
            framerate_limit: Some(30),
            discord: Some(false),
            ..Default::default()
        };
        assert_eq!(
            o.launch_flags(),
            vec!["--apu=xaudio2", "--framerate_limit=30", "--discord=false"]
        );
        // Discord explicitly on == Xenia default → not passed.
        let o = GameOverrides {
            discord: Some(true),
            ..Default::default()
        };
        assert!(o.launch_flags().is_empty());
    }

    #[test]
    fn merge_prefers_per_game_field_by_field() {
        let global = GameOverrides {
            apu: Some("sdl".into()),
            framerate_limit: Some(60),
            ..Default::default()
        };
        let per_game = GameOverrides {
            framerate_limit: Some(30),
            ..Default::default()
        };
        assert_eq!(
            per_game.launch_flags_over(&global),
            vec!["--apu=sdl", "--framerate_limit=30"]
        );
    }

    #[test]
    fn override_cycling() {
        let mut o = GameOverrides::default();
        o.cycle_fullscreen();
        assert_eq!(o.fullscreen, Some(true));
        o.cycle_fullscreen();
        assert_eq!(o.fullscreen, Some(false));
        o.cycle_fullscreen();
        assert_eq!(o.fullscreen, None);

        o.cycle_vsync();
        assert_eq!(o.vsync, Some(false));
        o.cycle_vsync();
        assert_eq!(o.vsync, Some(true));
        o.cycle_vsync();
        assert_eq!(o.vsync, None);

        for &value in GPU_VALUES {
            o.cycle_gpu();
            assert_eq!(o.gpu.as_deref(), Some(value));
        }
        o.cycle_gpu();
        assert_eq!(o.gpu, None);

        for &value in APU_VALUES {
            o.cycle_apu();
            assert_eq!(o.apu.as_deref(), Some(value));
        }
        o.cycle_apu();
        assert_eq!(o.apu, None);

        o.cycle_framerate_limit();
        assert_eq!(o.framerate_limit, Some(30));
        o.cycle_framerate_limit();
        assert_eq!(o.framerate_limit, Some(60));
        o.cycle_framerate_limit();
        assert_eq!(o.framerate_limit, Some(120));
        o.cycle_framerate_limit();
        assert_eq!(o.framerate_limit, Some(144));
        o.cycle_framerate_limit();
        assert_eq!(o.framerate_limit, None);

        o.cycle_discord();
        assert_eq!(o.discord, Some(false));
        o.cycle_discord();
        assert_eq!(o.discord, Some(true));
        o.cycle_discord();
        assert_eq!(o.discord, None);

        o.cycle_internal_res();
        assert_eq!(o.internal_res, Some(16));
        o.cycle_internal_res();
        assert_eq!(o.internal_res, Some(13));
        o.cycle_internal_res();
        assert_eq!(o.internal_res, None);

        o.cycle_res_scale();
        assert_eq!(o.res_scale, Some(1));
        o.cycle_res_scale();
        assert_eq!(o.res_scale, Some(2));
        o.cycle_res_scale();
        assert_eq!(o.res_scale, Some(3));
        o.cycle_res_scale();
        assert_eq!(o.res_scale, Some(4));
        o.cycle_res_scale();
        assert_eq!(o.res_scale, None);
    }

    #[test]
    fn every_setting_is_listed_once_grouped_and_cycles_back_to_default() {
        let order = setting_order();
        assert_eq!(curated_order().len(), FIXED.len() + TWEAKS.len());
        assert_eq!(order.len(), FIXED.len() + TWEAKS.len() + xenia_options::listed().count());
        for (i, id) in order.iter().enumerate() {
            assert!(!order[..i].contains(id), "{id:?} listed twice");
        }
        // Grouped: categories never come back once left.
        let cats: Vec<Category> = order.iter().map(|id| setting_info(*id).category).collect();
        let mut seen = Vec::new();
        for c in cats {
            if seen.last() != Some(&c) {
                assert!(!seen.contains(&c), "{c:?} split");
                seen.push(c);
            }
        }
        // Every setting steps through its values and returns to Default.
        for id in order {
            let mut o = GameOverrides::default();
            for _ in 0..64 {
                o.cycle_setting(id, Build::Canary);
                if !o.is_set(id) {
                    break;
                }
                assert_ne!(o.setting_label(id, Build::Canary), "Default");
            }
            assert!(!o.is_set(id), "{id:?} never returned to Default");
            o.cycle_setting(id, Build::Canary);
            o.reset_setting(id);
            assert_eq!(o, GameOverrides::default());
        }
        // Keys are unique.
        for (i, t) in TWEAKS.iter().enumerate() {
            assert!(TWEAKS[..i].iter().all(|u| u.key != t.key));
        }
    }

    #[test]
    fn flags_follow_each_builds_options() {
        let mut o = GameOverrides { internal_res: Some(16), ..Default::default() };
        for key in ["mulsc_round_toward_zero", "render_target_path_vulkan", "readback_resolve"] {
            let t = TWEAKS.iter().position(|t| t.key == key).unwrap();
            o.cycle_setting(SettingId::Tweak(t), Build::Canary);
        }
        // Canary has no internal_display_resolution; Edge has no mulsc fix
        // and spells the render path and readback its own way.
        assert_eq!(flags_for_build(o.launch_flags(), Build::Canary), [
            "--render_target_path_vulkan=fbo", "--readback_resolve=fast", "--mulsc_round_toward_zero=true",
        ]);
        assert_eq!(flags_for_build(o.launch_flags(), Build::Edge), [
            "--internal_display_resolution=16", "--render_target_path=performance", "--readback_resolve=true",
        ]);
        // A config file that lacks an option drops its flag.
        let keys = config_keys("[GPU]\nvsync = true\n[HID.Key]\nkeybind_a = \"A\"\n").unwrap();
        assert!(keys.contains("vsync") && keys.contains("keybind_a"));
        let mut flags = vec!["--vsync=false".to_string(), "--fullscreen".to_string()];
        assert_eq!(retain_known(&mut flags, &keys), ["--fullscreen"]);
        assert_eq!(flags, ["--vsync=false"]);
    }

    #[test]
    fn labels() {
        assert_eq!(fullscreen_label(None), "Default");
        assert_eq!(fullscreen_label(Some(true)), "On");
        assert_eq!(vsync_label(Some(false)), "Off");
        assert_eq!(gpu_label(None), "Default");
        assert_eq!(gpu_label(Some("d3d12")), "D3D12");
        assert_eq!(apu_label(None), "Default");
        assert_eq!(apu_label(Some("xaudio2")), "XAudio2");
        assert_eq!(apu_label(Some("nop")), "None");
        assert_eq!(framerate_limit_label(None), "Default");
        assert_eq!(framerate_limit_label(Some(30)), "30 fps");
        assert_eq!(discord_label(None), "Default");
        assert_eq!(discord_label(Some(false)), "Off");
        assert_eq!(internal_res_label(None), "Default");
        assert_eq!(internal_res_label(Some(16)), "1920×1080");
        assert_eq!(res_scale_label(None), "Default");
        assert_eq!(res_scale_label(Some(2)), "2×");
        // Resolution/upscale flags: wiki-verified names, both axes for scale.
        let o = GameOverrides {
            internal_res: Some(16),
            res_scale: Some(2),
            ..Default::default()
        };
        assert_eq!(
            o.launch_flags(),
            vec![
                "--internal_display_resolution=16",
                "--draw_resolution_scale_x=2",
                "--draw_resolution_scale_y=2",
            ]
        );
        // Explicit 1× must override an existing upscale in the emulator config.
        let o = GameOverrides {
            internal_res: Some(8),
            res_scale: Some(1),
            ..Default::default()
        };
        assert_eq!(o.launch_flags(), ["--draw_resolution_scale_x=1", "--draw_resolution_scale_y=1"]);
    }
}

#[cfg(test)]
mod option_tests {
    use super::*;

    fn index(key: &str) -> usize {
        OPTIONS.iter().position(|o| o.key == key).unwrap()
    }

    #[test]
    fn options_merge_and_pass_to_builds_that_have_them() {
        let mut global = GameOverrides::default();
        global.set_option(index("draw_resolution_scale_threshold"), "360", Build::Canary).unwrap();
        global.cycle_setting(SettingId::Option(index("d3d12_allow_variable_refresh_rate_and_tearing")), Build::Canary);
        let mut game = GameOverrides::default();
        game.set_option(index("draw_resolution_scale_threshold"), "512", Build::Canary).unwrap();
        // Canary only.
        game.cycle_setting(SettingId::Option(index("mulsc_round_toward_zero")), Build::Canary);
        let flags = game.launch_flags_over(&global);
        assert!(flags.contains(&"--draw_resolution_scale_threshold=512".to_string()), "{flags:?}");
        assert!(flags.contains(&"--d3d12_allow_variable_refresh_rate_and_tearing=false".to_string()));
        let edge = flags_for_build(flags, Build::Edge);
        assert!(!edge.iter().any(|f| f.starts_with("--mulsc_round_toward_zero")), "{edge:?}");
    }

    #[test]
    fn typed_values_are_checked_and_defaults_clear() {
        let mut o = GameOverrides::default();
        let i = index("draw_resolution_scale_threshold");
        assert!(o.set_option(i, "-5", Build::Canary).is_err());
        o.set_option(i, "360", Build::Canary).unwrap();
        assert_eq!(o.setting_label(SettingId::Option(i), Build::Canary), "360");
        o.set_option(i, "0", Build::Canary).unwrap();
        assert!(!o.is_set(SettingId::Option(i)));
    }

    #[test]
    fn a_value_of_the_wrong_type_for_a_build_is_dropped() {
        // vulkan_validation is a bool in Canary and an int in Edge.
        let o = GameOverrides {
            options: [("vulkan_validation".to_string(), "true".to_string())].into(),
            ..Default::default()
        };
        assert_eq!(flags_for_build(o.launch_flags(), Build::Canary), ["--vulkan_validation=true"]);
        assert!(flags_for_build(o.launch_flags(), Build::Edge).is_empty());
    }

    #[test]
    fn edge_gets_vsync_under_its_own_name() {
        let o = GameOverrides { vsync: Some(false), ..Default::default() };
        assert_eq!(flags_for_build(o.launch_flags(), Build::Edge), ["--guest_display_refresh_cap=false"]);
        assert_eq!(flags_for_build(o.launch_flags(), Build::Canary), ["--vsync=false"]);
    }

    #[test]
    fn hidden_and_unknown_option_names_never_become_flags() {
        let o = GameOverrides {
            options: [
                ("storage_root".to_string(), "C:/x".to_string()),
                ("no_such_option".to_string(), "1".to_string()),
            ]
            .into(),
            ..Default::default()
        };
        assert!(o.launch_flags().is_empty());
    }
}
