// Glue between the Slint UI and the data layer / emulator.
//
// Threading model (AGENTS.md rule 6): all UI callbacks run on Slint's main
// thread. Background work — library scans, metadata fetches, native file
// dialogs, and the game-process wait — runs on the Tokio runtime created in
// main.rs (`UiState.rt`); the controller polling/dispatch threads are
// real-time input pumps and stay on dedicated OS threads. Shared state lives
// in an `Arc<Mutex<UiState>>` (the Slint instance itself never crosses
// threads — worker results are delivered via `Weak::upgrade_in_event_loop`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use slint::{ComponentHandle, Model, ModelRc, VecModel, Weak};

use crate::config::{app_data_dir, AppSettings, InstalledBuild, SortMode};
use crate::controller::{self, ControllerEvent};
use crate::emulator;
use crate::emulator::download::Build;
use crate::browser::{self, Want};
use crate::library::cache::{Cache, GameRow};
use crate::library::metadata::{self, GameMetadata, MetadataProvider};
use crate::library::{self, scanner, xboxunity};
use crate::sound::Sfx;
use crate::{AchievementEntry, AppWindow, BrowserRow, GameEntry, HomeShelf, HomeTile, PatchEntry, ViewMode};
// The `nxe-theme` global (ui/theme.slint), re-exported by ui/app.slint.
use crate::nxe_theme as NxeTheme;

/// A game currently running under Xenia.
struct RunningGame {
    /// OS process id (for the graceful-close path).
    pid: u32,
    /// `games` table row id (for playtime accounting).
    row_id: i64,
    /// Display title (for status messages).
    title: String,
    /// Monotonic start time for measuring the session duration.
    started_at: Instant,
    close_pending: bool,
}

/// Shared, thread-safe application state.
mod launch;
mod update;

struct UiState {
    /// The game (row id) the Xenia settings page edits; None edits the
    /// settings for every game.
    xs_game: Option<i64>,
    /// The option (index into xenia_options::OPTIONS) the value entry edits.
    value_edit: Option<usize>,
    /// The value entry is editing the SteamGridDB key.
    key_edit: bool,
    cache: Cache,
    settings: AppSettings,
    /// Master game list (alphabetical by title).
    rows: Vec<GameRow>,
    /// Indices into `rows` matching the current section + search filter.
    view: Vec<usize>,
    /// Home shelf focus: (shelf, item) plus per-shelf tile counts and the
    /// global row indices behind each shelf tile (selection sync).
    home_shelf: i32,
    home_item: i32,
    home_counts: Vec<i32>,
    home_rows: Vec<Vec<usize>>,
    last_library_section: i32,
    /// Installed patch files for every title, refreshed per filter pass from
    /// Xenia's `<storage_root>/patches` (plus legacy files beside the exe),
    /// and the folder Xenia loads them from (None if it can't be located).
    patch_cache: emulator::patches::PatchCache,
    patch_dir: Option<PathBuf>,
    /// Community patch listing (official xenia-canary/game-patches repo),
    /// fetched once per session on demand.
    community_patches: Vec<emulator::patches::CommunityPatch>,
    community_requested: bool,
    /// Target module hashes of catalog files, fetched on demand for games
    /// whose module hashes are known, and the names already requested.
    catalog_hashes: HashMap<String, Vec<u64>>,
    catalog_hashes_requested: HashSet<String>,
    query: String,
    /// Set while a game is running under Xenia (dashboard minimized).
    running: Option<RunningGame>,
    /// Title updates and DLC packages found in the library folders by the
    /// last scan, offered for install on their game's page.
    found_content: Vec<scanner::FoundContent>,
    /// XboxUnity title update lookups made this session, by Title ID.
    tu_lookups: HashMap<String, TuLookup>,
    /// The title update being downloaded: XboxUnity id and percent done.
    tu_download: Option<(String, u8)>,
    /// The profile whose gamer picture the header shows: XUID and folder
    /// (found with the gamerscore; None when there is no profile).
    gamerpic_profile: Option<(String, PathBuf)>,
    /// The open file browser and what to do with its choice.
    path_pick: Option<(browser::Browser, PathChosen)>,
    /// The game-page action waiting on the Yes/No prompt (None = the prompt
    /// is asking to exit the dashboard).
    pending_confirm: Option<Confirm>,
    /// Runtime-configurable exit-combo button mask, shared with the
    /// controller backend (see `controller::input::combo_mask`).
    combo_mask: Arc<AtomicU16>,
    /// Metadata provider chain, shared (Arc) with fetch workers so the
    /// compatibility report is downloaded at most once per session.
    providers: Arc<Vec<Box<dyn MetadataProvider>>>,
    /// Guard: at most one metadata fetch run at a time.
    metadata_fetching: bool,
    /// Prevent an older scan from reconciling after a newer scan was requested.
    scan_generation: u64,
    /// Guard: at most one Xenia Canary download/install at a time (drives
    /// the settings-row context action + the download progress UI).
    xenia_downloading: bool,
    /// Settings › Update Xenia360.
    self_update: update::SelfUpdate,
    /// Handle to the Tokio runtime (created in main.rs) that runs all
    /// background work: scans, metadata fetches, dialogs, process waits.
    rt: tokio::runtime::Handle,
}

type Shared = Arc<Mutex<UiState>>;

impl UiState {
    fn patch_sources(&self) -> PatchSources<'_> {
        PatchSources {
            local: self.patch_cache.files(),
            community: &self.community_patches,
            catalog_hashes: &self.catalog_hashes,
        }
    }
}

/// The settings as the dashboard (and `--launch`) run with them: the saved
/// executable if it still works, else a detected or pinned one.
fn prepare_settings(cache: &Cache, mut settings: AppSettings, data_dir: &Path) -> AppSettings {
    // Prefer the saved executable. If it is unavailable, look for a portable
    // installation, including builds downloaded by the dashboard itself.
    if settings.xenia_path.as_deref().is_some_and(emulator::detect::is_edge) {
        settings.edge_path = settings.xenia_path.take();
        settings.active_build = Build::Edge;
        let _ = settings.save(cache);
    }
    let bundled = emulator::bundled::path();
    if emulator::nexus::ACTIVE && bundled.is_none() {
        // Xenia Nexus is the only emulator here, and downloads land in the Edge slot.
        settings.active_build = Build::Edge;
        settings.xenia_path = None;
    }
    let detect: &[Build] = if let Some(path) = bundled {
        emulator::bundled::pin(&mut settings, path);
        let _ = settings.save(cache);
        &[]
    } else if emulator::nexus::ACTIVE {
        &[Build::Edge]
    } else {
        &[Build::Canary, Build::Edge]
    };
    for &build in detect {
        if settings.build_path(build).is_some_and(emulator::detect::is_launchable) {
            continue;
        }
        let found = match build {
            Build::Canary => emulator::detect::detect_xenia(&[data_dir.join("xenia")]),
            Build::Edge => emulator::detect::detect_edge(),
        };
        if let Some(path) = found {
            eprintln!("xenia360: auto-detected {} at {}", build.label(), path.display());
            settings.set_build(build, path, InstalledBuild::default());
            let _ = settings.save(cache);
        }
    }
    settings
}

pub use launch::{requested as launch_requested, run as run_launch};

pub fn run(ui: AppWindow, rt: tokio::runtime::Handle) {
    ui.set_native_controller_supported(cfg!(any(windows, target_os = "linux")));
    // Console-style: borderless fullscreen.
    ui.window().set_fullscreen(true);

    let data_dir = app_data_dir();
    if let Err(e) = std::fs::create_dir_all(&data_dir) {
        eprintln!("xenia360: cannot create data dir {}: {e}", data_dir.display());
    }
    let db_path = data_dir.join("xenia360.db");

    let cache = match Cache::open(&db_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("xenia360: failed to open database {}: {e}", db_path.display());
            return;
        }
    };

    let settings = AppSettings::load(&cache);

    // Restore the persisted view mode (carousel vs grid) + sort order.
    ui.set_view_mode(if settings.view_mode_grid {
        ViewMode::Grid
    } else {
        ViewMode::Carousel
    });
    ui.set_exit_combo(settings.exit_combo.clone().into());
    ui.set_sort_mode_text(settings.sort_mode.label().into());
    ui.global::<NxeTheme>().set_silver(settings.theme_silver);
    ui.set_ui_sounds(crate::sound::level_name(settings.ui_sounds).into());
    crate::sound::init(settings.ui_sounds);

    let bundled = emulator::bundled::path();
    ui.set_bundled_emulator(bundled.is_some());
    ui.set_edge_only(emulator::nexus::edge_only());
    let settings = prepare_settings(&cache, settings, &data_dir);
    sync_build_settings(&ui, &settings);

    // One-time artwork quality pass: caches written before the Lanczos
    // enhance step hold 219x300 marketplace tiles; upscale them once on a
    // worker thread so 4K carousel cards stay sharp (UI never blocked).
    let artwork_dir = data_dir.join("artwork");
    rt.spawn_blocking(move || metadata::enhance_artwork_dir(&artwork_dir));

    // Background handles for startup worker tasks (UiState owns the original).
    let rt_bg = rt.clone();
    let state: Shared = Arc::new(Mutex::new(UiState {
        cache,
        settings,
        rows: vec![],
        view: vec![],
        home_shelf: 0,
        home_item: 0,
        home_counts: vec![],
        home_rows: vec![],
        last_library_section: 0,
        patch_cache: Default::default(),
        patch_dir: None,
        community_patches: vec![],
        community_requested: false,
        catalog_hashes: HashMap::new(),
        catalog_hashes_requested: HashSet::new(),
        query: String::new(),
        running: None,
        found_content: Vec::new(),
        tu_lookups: HashMap::new(),
        tu_download: None,
        gamerpic_profile: None,
        path_pick: None,
        pending_confirm: None,
        combo_mask: Arc::new(AtomicU16::new(0)),
        providers: Arc::new(metadata::default_providers()),
        metadata_fetching: false,
        scan_generation: 0,
        xenia_downloading: false,
        self_update: Default::default(),
        xs_game: None,
        value_edit: None,
        key_edit: false,
        rt,
    }));

    // Seed the exit combo from persisted settings.
    {
        let st = state.lock().unwrap();
        let mask = crate::controller::combo_mask(&st.settings.exit_combo).unwrap_or(0);
        st.combo_mask.store(mask, Ordering::Relaxed);
    }

    wire_callbacks(&ui, Arc::clone(&state));
    update::startup(&ui, &state);
    refresh_library(&ui, &state);
    refresh_game_info(&ui, &state, false);
    refresh_steam_status(&ui, &state);
    refresh_steamgriddb_status(&ui, &state);
    refresh_gamerscore(&ui, &state);
    load_gamerpic_gallery(&ui, &state);
    // Fill in metadata/artwork for anything pending (offline-safe: failures
    // just leave games pending for the next run).
    fetch_metadata_async(&ui, &state);

    // One-shot TheGamesDB cover upgrade: original-resolution boxart for every
    // game not yet sourced (sidecar-gated, rate-safe). Refreshes the library
    // view once done so the upgraded covers appear.
    {
        let tgdb_games: Vec<(String, Option<String>)> = {
            let st = state.lock().unwrap();
            st.rows
                .iter()
                .filter_map(|r| r.title_id.clone().map(|t| (t, r.title.clone())))
                .collect()
        };
        let weak = ui.as_weak();
        let state = Arc::clone(&state);
        let dir = app_data_dir().join("artwork");
        rt_bg.spawn_blocking(move || {
            let Some(client) = metadata::http_client() else {
                return;
            };
            let n = metadata::tgdb_cover_upgrade(&client, &dir, &tgdb_games);
            if n > 0 {
                eprintln!("xenia360: upgraded {n} cover(s) from TheGamesDB");
                let state = Arc::clone(&state);
                let _ = weak.upgrade_in_event_loop(move |ui| apply_filter(&ui, &state));
            }
            // HD backgrounds (TheGamesDB fanart) for games already in the
            // library; their paths go into the library database.
            let backgrounds = metadata::tgdb_background_upgrade(&client, &dir, &tgdb_games);
            if !backgrounds.is_empty() {
                eprintln!("xenia360: upgraded {} background(s) to HD fanart", backgrounds.len());
                {
                    let st = state.lock().unwrap();
                    for (tid, path) in &backgrounds {
                        let path = path.to_string_lossy();
                        for row in st.rows.iter().filter(|r| {
                            r.title_id.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(tid))
                        }) {
                            if let Err(e) = st.cache.set_artwork(row.id, None, Some(&path)) {
                                eprintln!("xenia360: background path write failed: {e}");
                            }
                        }
                    }
                }
                clear_background_cache_later(&weak, &state);
                let _ = weak.upgrade_in_event_loop(move |ui| refresh_library(&ui, &state));
            }
        });
    }

    // Xbox controller: native XInput on Windows and evdev on Linux.
    // The state's combo_mask carries the runtime-configurable exit combo
    // into the polling backend.
    let (tx, rx) = std::sync::mpsc::channel();
    let combo_mask = Arc::clone(&state.lock().unwrap().combo_mask);
    // XENIA360_NO_CONTROLLER=1 leaves controllers alone (keyboard and mouse
    // only), e.g. for a second test instance while a game is being played.
    let _controller_shutdown = if std::env::var_os("XENIA360_NO_CONTROLLER").is_some_and(|v| v == "1") {
        drop(tx);
        None
    } else {
        Some(controller::start(tx, combo_mask))
    };
    {
        // Real-time input dispatch: a blocking mpsc pump on a dedicated OS
        // thread (not Tokio background work — it must wake instantly on
        // every controller event and never queue behind compute tasks).
        let weak: Weak<AppWindow> = ui.as_weak();
        let state = Arc::clone(&state);
        std::thread::spawn(move || {
            while let Ok(ev) = rx.recv() {
                let weak = weak.clone();
                let state = Arc::clone(&state);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        handle_controller_event(&ui, &state, ev);
                    }
                });
            }
        });
    }

    // Startup rescan: refreshes the library from the configured directories
    // (backs Title IDs / covers for newly added games) before metadata fetch.
    let library_dirs_empty = state.lock().unwrap().settings.library_dirs.is_empty();
    if !library_dirs_empty {
        scan_dirs_async(&ui, Arc::clone(&state));
    }

    // Xenia Nexus isn't bundled: fetch it on the first start. Later updates
    // stay manual (Settings > Update Xenia Edge).
    if emulator::nexus::ACTIVE && !emulator::bundled::is_active() {
        let missing = {
            let st = state.lock().unwrap();
            !st.settings.build_path(Build::Edge).is_some_and(emulator::detect::is_launchable)
        };
        if missing {
            action_download_xenia(&state, &ui.as_weak(), Build::Edge);
        } else {
            check_edge_update(&state, &ui.as_weak());
        }
    }

    // Header clock (NXE shows the time top-right).
    spawn_clock_thread(&ui);

    // Start the boot animation only once the event loop is running and the
    // window has had a moment to appear; otherwise a slow first frame would
    // swallow most of it.
    let boot_ui = ui.as_weak();
    let boot_state = Arc::clone(&state);
    slint::Timer::single_shot(std::time::Duration::from_millis(200), move || {
        if let Some(ui) = boot_ui.upgrade() {
            ui.set_boot_go(true);
            if ui.get_boot_active() {
                crate::sound::play(Sfx::Boot);
            }
            // The first background was requested before the window had a
            // size; decode it again fitted to the real window.
            let current = BG_LAST.with(|last| last.borrow().clone());
            if !current.is_empty() {
                request_background(&ui, &boot_state, current);
            }
        }
    });

    ui.run().expect("xenia360: UI event loop failed");
}

/// Header clock: format the local time as "HH:MM" (chrono is already in the
/// dependency tree via i-slint-core).
fn format_clock() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

/// Push the clock into the UI immediately, then keep it fresh every 30 s from
/// a tiny dedicated OS thread (same pattern as the controller pump — it must
/// never queue behind compute work, and 30 s granularity is plenty for a
/// minute-resolution clock). The thread ends when the event loop drops the
/// weak window reference.
fn spawn_clock_thread(ui: &AppWindow) {
    ui.set_clock_text(format_clock().into());
    let weak: Weak<AppWindow> = ui.as_weak();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(30));
            let text = format_clock();
            let w = weak.clone();
            let scheduled = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    ui.set_clock_text(text.into());
                }
            });
            // Err once the event loop is gone (app quit) → stop the thread.
            if scheduled.is_err() {
                break;
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Controller events → dashboard actions
// ---------------------------------------------------------------------------

/// Where the controller is: compared before and after an input to choose
/// its sound, so a move at a list's edge (nothing changed) stays silent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct NavState {
    boot: bool,
    exit: bool,
    guide: bool,
    keyboard: bool,
    details: bool,
    xs: bool,
    picker: bool,
    section: i32,
    /// Tabs and focus indices of every page.
    focus: [i32; 13],
    /// File browser row and path length, so moving in it makes a sound.
    browser: [i32; 2],
}

impl NavState {
    fn read(ui: &AppWindow) -> Self {
        NavState {
            boot: ui.get_boot_active(),
            exit: ui.get_exit_open(),
            guide: ui.get_guide_open(),
            keyboard: text_entry_open(ui),
            details: ui.get_details_open(),
            xs: ui.get_xs_open(),
            picker: ui.get_gp_open() || ui.get_browser_open(),
            section: ui.get_section_index(),
            focus: [
                ui.get_exit_yes_focused() as i32,
                ui.get_guide_tab(),
                ui.get_guide_focus(),
                ui.get_kb_focus(),
                ui.get_details_tab(),
                ui.get_details_focus(),
                ui.get_xs_tab(),
                ui.get_xs_focus(),
                ui.get_settings_focus(),
                ui.get_selected_index(),
                ui.get_home_shelf(),
                ui.get_home_item(),
                ui.get_gp_focus(),
            ],
            browser: [ui.get_browser_focus(), ui.get_browser_path().len() as i32],
        }
    }

    fn overlays(&self) -> usize {
        [self.exit, self.guide, self.keyboard, self.details, self.xs, self.picker].iter().filter(|&&open| open).count()
    }
}

/// The interface sound for an input that changed the dashboard from
/// `before` to `after` (None: silent). Handlers that know better (launch,
/// failures, keyboard keys) play their own sound instead.
fn nav_sound(ev: ControllerEvent, before: &NavState, after: &NavState) -> Option<Sfx> {
    use ControllerEvent as E;
    if before.boot {
        return None; // The press only skipped the startup animation.
    }
    if after.guide && !before.guide {
        return Some(Sfx::Guide);
    }
    let changed = before != after;
    match ev {
        E::A | E::Start => Some(Sfx::Select),
        _ if after.overlays() < before.overlays() => Some(Sfx::Back),
        _ if after.overlays() > before.overlays() => Some(Sfx::Select),
        E::B => changed.then_some(Sfx::Back),
        E::LeftShoulder | E::RightShoulder if after.section != before.section => Some(Sfx::Blade),
        E::LeftShoulder | E::RightShoulder => changed.then_some(Sfx::Tab),
        E::Up | E::Down | E::Left | E::Right => changed.then_some(Sfx::Move),
        // On the game page X imports artwork and Y favorites in place.
        E::X | E::Y | E::ViewShortcut if changed || before.details => Some(Sfx::Select),
        _ => None,
    }
}

fn handle_controller_event(ui: &AppWindow, state: &Shared, ev: ControllerEvent) {
    if state.lock().unwrap().running.is_some() {
        dispatch_controller_event(ui, state, ev);
        return;
    }
    let before = NavState::read(ui);
    crate::sound::clear_played();
    dispatch_controller_event(ui, state, ev);
    if !crate::sound::played()
        && let Some(sfx) = nav_sound(ev, &before, &NavState::read(ui))
    {
        crate::sound::play(sfx);
    }
}

fn dispatch_controller_event(ui: &AppWindow, state: &Shared, ev: ControllerEvent) {
    // While a game is running, the dashboard is minimized and Xenia owns the
    // controller. Only the exit combo is honored (graceful close); every
    // other input is ignored so nothing interferes with gameplay.
    let running = state.lock().unwrap().running.is_some();
    if running {
        if ev == ControllerEvent::Combo {
            close_running_game(ui, state);
        }
        return;
    }

    match ev {
        ControllerEvent::Connected(slot) => {
            CONTROLLERS.fetch_add(1, Ordering::Relaxed);
            ui.set_controller_text(format!("Controller {}", slot + 1).into());
            ui.set_status_message(format!("Controller {} connected", slot + 1).into());
            return;
        }
        ControllerEvent::Disconnected(slot) => {
            let left = CONTROLLERS.fetch_sub(1, Ordering::Relaxed).saturating_sub(1);
            if left == 0 {
                ui.set_controller_text("No controller".into());
            }
            ui.set_status_message(format!("Controller {} disconnected", slot + 1).into());
            return;
        }
        _ => {}
    }

    // Any button skips the startup animation (and does nothing else).
    if ui.get_boot_active() {
        ui.set_boot_active(false);
        return;
    }

    if ui.get_exit_open() {
        match ev {
            ControllerEvent::Left | ControllerEvent::Up => ui.set_exit_yes_focused(true),
            ControllerEvent::Right | ControllerEvent::Down => ui.set_exit_yes_focused(false),
            ControllerEvent::LeftShoulder | ControllerEvent::RightShoulder => {
                ui.set_exit_yes_focused(!ui.get_exit_yes_focused());
            }
            ControllerEvent::A => answer_exit(ui, state, ui.get_exit_yes_focused()),
            ControllerEvent::B | ControllerEvent::Back => answer_exit(ui, state, false),
            _ => {}
        }
        return;
    }

    if ui.get_browser_open() {
        let len = ui.get_browser_rows().row_count() as i32;
        let focus = ui.get_browser_focus();
        let step = |delta: i32| ui.set_browser_focus((focus + delta).clamp(0, (len - 1).max(0)));
        match ev {
            ControllerEvent::Up => ui.set_browser_focus((focus - 1).rem_euclid(len.max(1))),
            ControllerEvent::Down => ui.set_browser_focus((focus + 1).rem_euclid(len.max(1))),
            ControllerEvent::LeftShoulder | ControllerEvent::Left => step(-8),
            ControllerEvent::RightShoulder | ControllerEvent::Right => step(8),
            ControllerEvent::A => activate_browser_row(ui, state, focus),
            ControllerEvent::B => browser_back(ui, state),
            ControllerEvent::Back => close_browser(ui, state),
            _ => {}
        }
        return;
    }

    if ui.get_gp_open() {
        let focus = ui.get_gp_focus();
        let len = ui.get_gp_pictures().row_count() as i32 + 1;
        match ev {
            ControllerEvent::Up | ControllerEvent::Down | ControllerEvent::Left | ControllerEvent::Right => {
                ui.set_gp_focus(grid_step(0, len, GP_COLS, focus, ev).unwrap_or(focus));
            }
            ControllerEvent::A => choose_gamerpic(ui, state, focus),
            ControllerEvent::B | ControllerEvent::Back => ui.set_gp_open(false),
            _ => {}
        }
        return;
    }

    if ui.get_guide_open() {
        let rows = match ui.get_guide_tab().clamp(0, 2) {
            1 if ui.get_bundled_emulator() => 1,
            1 if ui.get_edge_only() => 2,
            tab => GUIDE_ROWS[tab as usize],
        };
        let tab = |delta: i32| {
            ui.set_guide_tab((ui.get_guide_tab() + delta).rem_euclid(GUIDE_ROWS.len() as i32));
            ui.set_guide_focus(0);
        };
        match ev {
            ControllerEvent::Up => ui.set_guide_focus((ui.get_guide_focus() - 1).rem_euclid(rows)),
            ControllerEvent::Down => ui.set_guide_focus((ui.get_guide_focus() + 1).rem_euclid(rows)),
            ControllerEvent::LeftShoulder | ControllerEvent::Left => tab(-1),
            ControllerEvent::RightShoulder | ControllerEvent::Right => tab(1),
            ControllerEvent::A => activate_guide(ui, state, ui.get_guide_focus()),
            ControllerEvent::B | ControllerEvent::Back => ui.set_guide_open(false),
            _ => {}
        }
        return;
    }

    // Search overlay: the on-screen keyboard owns all input.
    if text_entry_open(ui) {
        match ev {
            ControllerEvent::Up => kb_move_focus(ui, -1, 0),
            ControllerEvent::Down => kb_move_focus(ui, 1, 0),
            ControllerEvent::Left => kb_move_focus(ui, 0, -1),
            ControllerEvent::Right => kb_move_focus(ui, 0, 1),
            ControllerEvent::A => kb_press(ui, state),
            ControllerEvent::B | ControllerEvent::Y => cancel_text_input(ui, state),
            _ => {}
        }
        return;
    }

    if ev == ControllerEvent::Back {
        ui.set_guide_open(true);
        return;
    }

    // Xenia settings page: a 2-column grid per category tab. It can open over
    // a game page (that game's settings), so it comes first.
    if ui.get_xs_open() {
        let focus = ui.get_xs_focus();
        match ev {
            ControllerEvent::Up | ControllerEvent::Down | ControllerEvent::Left | ControllerEvent::Right => {
                let len = ui.get_xs_rows().row_count() as i32;
                ui.set_xs_focus(grid_step(0, len, 2, focus.max(0), ev).unwrap_or(focus.max(0)));
            }
            ControllerEvent::LeftShoulder => xs_switch_tab(ui, state, ui.get_xs_tab() - 1),
            ControllerEvent::RightShoulder => xs_switch_tab(ui, state, ui.get_xs_tab() + 1),
            ControllerEvent::A => xs_change(ui, state, focus, false),
            ControllerEvent::X => xs_change(ui, state, focus, true),
            ControllerEvent::Y => xs_toggle_advanced(ui, state),
            ControllerEvent::B => xs_close(ui, state),
            _ => {}
        }
        return;
    }

    // Game page: focus 0 PLAY, 1 FAVORITE, 2 ARTWORK, 3 STEAM, then the rows of the
    // open tab's grid (see DetailsLayout). Opening lands on PLAY. Left/Right
    // walk the actions; Down enters the tab's grid, where the arrows move
    // and Up from the top line returns to the actions. LB/RB switch tabs.
    // A activates, Y favorites, X imports artwork, Start plays, B closes.
    if ui.get_details_open() {
        let focus = ui.get_details_focus();
        match ev {
            ControllerEvent::Up
            | ControllerEvent::Down
            | ControllerEvent::Left
            | ControllerEvent::Right => {
                let layout = details_layout(ui);
                let next = details_nav(layout, ui.get_details_tab(), focus, ev);
                ui.set_details_focus(next);
            }
            ControllerEvent::LeftShoulder => details_switch_tab(ui, state, ui.get_details_tab() - 1),
            ControllerEvent::RightShoulder => details_switch_tab(ui, state, ui.get_details_tab() + 1),
            ControllerEvent::A => details_activate(ui, state, focus),
            ControllerEvent::Y | ControllerEvent::ViewShortcut => {
                do_toggle_favorite(ui, state, ui.get_selected_index());
            }
            ControllerEvent::X => details_activate(ui, state, 2),
            ControllerEvent::Start => details_activate(ui, state, 0),
            ControllerEvent::B => ui.set_details_open(false),
            _ => {}
        }
        return;
    }

    // Settings section: row navigation (LB/RB still switch sections).
    if ui.get_section_index() == 4 {
        match ev {
            ControllerEvent::LeftShoulder => switch_section(ui, state, -1),
            ControllerEvent::RightShoulder => switch_section(ui, state, 1),
            ControllerEvent::Up | ControllerEvent::Left => settings_move(ui, -1),
            ControllerEvent::Down | ControllerEvent::Right => settings_move(ui, 1),
            ControllerEvent::A => activate_settings_row(ui, state),
            ControllerEvent::B => {
                let previous = state.lock().unwrap().last_library_section;
                open_section(ui, state, previous);
            }
            _ => {}
        }
        return;
    }

    // Home shelves handle navigation, game details (A), and quick play (Start).
    if ui.get_section_index() == 0 {
        match ev {
            ControllerEvent::Up => home_focus_move(ui, state, -1, 0),
            ControllerEvent::Down => home_focus_move(ui, state, 1, 0),
            ControllerEvent::Left => home_focus_move(ui, state, 0, -1),
            ControllerEvent::Right => home_focus_move(ui, state, 0, 1),
            ControllerEvent::A => toggle_details(ui),
            ControllerEvent::Start => {
                launch_game(ui, state, ui.get_selected_index());
                return;
            }
            _ => {}
        }
        if matches!(
            ev,
            ControllerEvent::Up
                | ControllerEvent::Down
                | ControllerEvent::Left
                | ControllerEvent::Right
                | ControllerEvent::A
        ) {
            return;
        }
    }

    // Carousel / grid browsing.
    match ev {
        ControllerEvent::Left => move_selection(ui, -1),
        ControllerEvent::Right => move_selection(ui, 1),
        ControllerEvent::Up => move_selection_vertical(ui, -1),
        ControllerEvent::Down => move_selection_vertical(ui, 1),
        ControllerEvent::A => toggle_details(ui),
        ControllerEvent::B => {
            if !state.lock().unwrap().query.is_empty() {
                close_search_clear(ui, state);
            } else if ui.get_section_index() != 0 {
                open_section(ui, state, 0);
            } else {
                open_exit_prompt(ui, state);
            }
        }
        ControllerEvent::X => {
            toggle_details(ui);
        }
        ControllerEvent::Y => {
            ui.set_details_open(false);
            ui.set_search_open(true);
        }
        ControllerEvent::LeftShoulder => switch_section(ui, state, -1),
        ControllerEvent::RightShoulder => switch_section(ui, state, 1),
        ControllerEvent::Start | ControllerEvent::ViewShortcut => toggle_view_mode(ui, state),
        ControllerEvent::Combo
        | ControllerEvent::Connected(_)
        | ControllerEvent::Disconnected(_)
        | ControllerEvent::Back => {}
    }
}

/// The Yes/No prompt was answered: run the pending game-page action, or
/// exit the dashboard when the prompt was the exit question.
fn answer_exit(ui: &AppWindow, state: &Shared, yes: bool) {
    if !ui.get_exit_open() {
        return;
    }
    ui.set_exit_open(false);
    let pending = state.lock().unwrap().pending_confirm.take();
    match pending {
        Some(action) if yes => run_confirmed(ui, state, action),
        Some(_) => {}
        None if yes => {
            let _ = slint::quit_event_loop();
        }
        None => {}
    }
}

/// Ask the exit question (no pending action).
fn open_exit_prompt(ui: &AppWindow, state: &Shared) {
    state.lock().unwrap().pending_confirm = None;
    ui.set_exit_title("Exit Xenia360?".into());
    ui.set_exit_detail("".into());
    ui.set_exit_yes_label("Yes".into());
    ui.set_exit_no_label("No".into());
    ui.set_exit_open(true);
}

/// Ask before a game-page action that deletes or replaces files. No is focused.
fn ask_confirm(ui: &AppWindow, state: &Shared, title: String, detail: String, action: Confirm) {
    state.lock().unwrap().pending_confirm = Some(action);
    ui.set_exit_title(title.into());
    ui.set_exit_detail(detail.into());
    ui.set_exit_yes_label("Yes".into());
    ui.set_exit_no_label("No".into());
    ui.set_exit_open(true);
}

/// Rows per Guide tab (Games, Emulator, System) — mirrors `guide-items`
/// in ui/app.slint.
const GUIDE_ROWS: [i32; 3] = [6, 4, 4];

/// Connected controllers, for the Guide's footer line.
static CONTROLLERS: AtomicU8 = AtomicU8::new(0);

fn activate_guide(ui: &AppWindow, state: &Shared, action: i32) {
    let weak = ui.as_weak();
    let go = |section: i32| {
        ui.set_guide_open(false);
        ui.set_details_open(false);
        open_section(ui, state, section);
    };
    match (ui.get_guide_tab(), action) {
        // Games
        (0, 0) => ui.set_guide_open(false), // Resume
        (0, 1) => go(0),
        (0, 2) => go(1),
        (0, 3) => go(2),
        (0, 4) => go(3),
        (0, 5) => {
            if ui.get_section_index() == 4 {
                go(1);
            }
            ui.set_guide_open(false);
            ui.set_details_open(false);
            ui.set_search_open(true);
        }
        // Emulator: the Guide stays open so the row's value updates in place.
        (1, 0) if ui.get_bundled_emulator() => go(4),
        (1, 0) if ui.get_edge_only() => action_download_xenia(state, &weak, Build::Edge),
        (1, 1) if ui.get_edge_only() => go(4),
        (1, 0) => switch_xenia_build(ui, state),
        (1, 1) => action_download_xenia(state, &weak, Build::Canary),
        (1, 2) => action_download_xenia(state, &weak, Build::Edge),
        (1, 3) => go(4),
        // System
        (2, 0) => go(4),
        (2, 1) => {
            ui.set_guide_open(false);
            action_rescan(state, &weak);
        }
        (2, 2) => toggle_theme(ui, state),
        (2, 3) => {
            let _ = slint::quit_event_loop();
        }
        _ => {}
    }
}

/// Step the interface sound volume (Off → Low → Medium → High) and play
/// the confirm sound at the new level.
fn cycle_ui_sounds(ui: &AppWindow, state: &Shared) {
    let mut st = state.lock().unwrap();
    let level = (st.settings.ui_sounds as usize + 1) % crate::sound::LEVELS.len();
    st.settings.ui_sounds = level as u8;
    if let Err(error) = st.settings.save(&st.cache) {
        ui.set_status_message(format!("Could not save the sound setting: {error}").into());
    }
    drop(st);
    crate::sound::set_level(level as u8);
    ui.set_ui_sounds(crate::sound::level_name(level as u8).into());
    crate::sound::play(Sfx::Select);
}

/// Switch between the Dark and Silver dashboard themes and remember it.
fn toggle_theme(ui: &AppWindow, state: &Shared) {
    let mut st = state.lock().unwrap();
    st.settings.theme_silver = !st.settings.theme_silver;
    let silver = st.settings.theme_silver;
    if let Err(error) = st.settings.save(&st.cache) {
        ui.set_status_message(format!("Could not save the theme: {error}").into());
    }
    drop(st);
    ui.global::<NxeTheme>().set_silver(silver);
}

// ---------------------------------------------------------------------------
// Game background art behind the hero stage
// ---------------------------------------------------------------------------

/// Latest background request; decodes that finish after a newer request are
/// dropped, so fast scrolling only ever shows the game that ends up selected.
static BG_REQUEST: AtomicU64 = AtomicU64::new(0);

/// Recently shown backgrounds as (path, full image, small blurred copy).
/// Entries are window-sized (up to ~15 MB each at 1440p), so keep few.
const BG_CACHE_LEN: usize = 4;

thread_local! {
    /// (path, window size it was fitted to, full image, blurred copy).
    static BG_CACHE: std::cell::RefCell<Vec<(String, (u32, u32), slint::Image, slint::Image)>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Path of the background currently wanted by the hero stage.
    static BG_LAST: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// After a background file was replaced on disk (same path, new pixels):
/// drop the decoded copies and reload the one on screen. Callable from any
/// thread.
fn clear_background_cache_later(weak: &Weak<AppWindow>, state: &Shared) {
    let state = Arc::clone(state);
    let _ = weak.upgrade_in_event_loop(move |ui| {
        BG_CACHE.with(|cache| cache.borrow_mut().clear());
        let current = BG_LAST.with(|last| last.borrow().clone());
        if !current.is_empty() {
            request_background(&ui, &state, current);
        }
    });
}

type Pixels = slint::SharedPixelBuffer<slint::Rgba8Pixel>;

/// Settled scale of the art panel's slow zoom (`transform-scale` in app.slint).
const BG_ZOOM: f64 = 1.06;

/// Where the art panel's fades run, as fractions of the panel: fully
/// transparent at the left edge, opaque from `FADE_LEFT_END` rightwards;
/// opaque down to `FADE_BOTTOM_START`, transparent at the bottom edge.
const FADE_LEFT_END: f32 = 0.46;
const FADE_BOTTOM_START: f32 = 0.42;

/// Smooth 0→1 ramp between `a` and `b` (smootherstep: no visible band where
/// the fade starts or ends).
fn ramp(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Decode a game's art for the top-right panel. Runs on a worker thread.
///
/// `panel` is the panel's size in physical pixels (window × art-panel
/// fractions). The art is resampled with CatmullRom to cover exactly the
/// panel times the backdrop's 1.06 slow zoom (so the settled frame draws 1:1
/// rather than being stretched by the GPU), centre-cropped to the panel's
/// aspect, and its left and bottom edges are faded out in the alpha channel:
/// Slint has no image masks, and baked alpha lets the art dissolve into
/// whatever lies beneath (theme tone, ribbons) with no visible border.
///
/// Also returns a small blurred copy of the whole art for the Guide.
fn decode_background(path: &str, panel: (u32, u32)) -> Option<(Pixels, Pixels)> {
    let src = image::open(path).ok()?.to_rgba8();
    if src.width() == 0 || src.height() == 0 {
        return None;
    }
    let width = 192u32.min(src.width());
    let height = ((src.height() as u64 * width as u64) / src.width() as u64).max(1) as u32;
    let small = image::imageops::resize(&src, width, height, image::imageops::FilterType::Triangle);
    let small = image::imageops::blur(&small, 2.0);

    // Before the window is mapped its size reads 0x0: use a 16:9 panel at
    // the source's own width (re-decoded once the window is shown).
    let (pw, ph) = if panel.0 >= 320 && panel.1 >= 180 {
        (
            ((panel.0 as f64) * BG_ZOOM).round() as u32,
            ((panel.1 as f64) * BG_ZOOM).round() as u32,
        )
    } else {
        (src.width(), (src.width() * 9 / 16).max(1))
    };
    let fit = (pw as f64 / src.width() as f64).max(ph as f64 / src.height() as f64);
    let cw = ((src.width() as f64) * fit).round().max(pw as f64) as u32;
    let ch = ((src.height() as f64) * fit).round().max(ph as f64) as u32;
    let scaled = if (cw, ch) == (src.width(), src.height()) {
        src
    } else {
        image::imageops::resize(&src, cw, ch, image::imageops::FilterType::CatmullRom)
    };
    let mut art = image::imageops::crop_imm(&scaled, (cw - pw) / 2, (ch - ph) / 2, pw, ph).to_image();

    // Edge fade, multiplied into the alpha channel.
    let fade_x: Vec<f32> = (0..pw).map(|x| ramp(0.0, FADE_LEFT_END, (x as f32 + 0.5) / pw as f32)).collect();
    for (y, row) in art.rows_mut().enumerate() {
        let fy = 1.0 - ramp(FADE_BOTTOM_START, 1.0, (y as f32 + 0.5) / ph as f32);
        for (px, fx) in row.zip(&fade_x) {
            px.0[3] = (px.0[3] as f32 * fx * fy).round() as u8;
        }
    }

    let full = Pixels::clone_from_slice(art.as_raw(), art.width(), art.height());
    Some((full, Pixels::clone_from_slice(small.as_raw(), small.width(), small.height())))
}

/// Put a decoded background in the hidden layer and cross-fade to it.
fn show_background(ui: &AppWindow, full: slint::Image, small: slint::Image) {
    let to_b = !ui.get_bg_front_b();
    if to_b {
        ui.set_bg_b(full);
    } else {
        ui.set_bg_a(full);
    }
    ui.set_bg_front_b(to_b);
    ui.set_bg_blur(small);
    ui.set_bg_has(true);
}

fn request_background(ui: &AppWindow, state: &Shared, path: String) {
    let id = BG_REQUEST.fetch_add(1, Ordering::Relaxed) + 1;
    BG_LAST.with(|last| *last.borrow_mut() = path.clone());
    if path.is_empty() {
        ui.set_bg_has(false);
        return;
    }
    // Decodes are fitted to the window, so the size is part of the key.
    let size = ui.window().size();
    let target = (
        (size.width as f32 * ui.get_art_panel_w()).round() as u32,
        (size.height as f32 * ui.get_art_panel_h()).round() as u32,
    );
    let cached = BG_CACHE.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|entry| entry.0 == path && entry.1 == target)
            .map(|entry| (entry.2.clone(), entry.3.clone()))
    });
    if let Some((full, small)) = cached {
        show_background(ui, full, small);
        return;
    }
    let weak = ui.as_weak();
    let rt = state.lock().unwrap().rt.clone();
    rt.spawn_blocking(move || {
        let t0 = std::time::Instant::now();
        let decoded = decode_background(&path, target);
        if std::env::var_os("XENIA360_DEBUG_BG").is_some() {
            eprintln!("xenia360: background decoded in {:?} for {}x{}", t0.elapsed(), target.0, target.1);
        }
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if BG_REQUEST.load(Ordering::Relaxed) != id {
                return;
            }
            match decoded {
                Some((full, small)) => {
                    let full = slint::Image::from_rgba8(full);
                    let small = slint::Image::from_rgba8(small);
                    BG_CACHE.with(|cache| {
                        let mut cache = cache.borrow_mut();
                        cache.retain(|entry| entry.0 != path);
                        cache.insert(0, (path, target, full.clone(), small.clone()));
                        cache.truncate(BG_CACHE_LEN);
                    });
                    show_background(&ui, full, small);
                }
                None => ui.set_bg_has(false),
            }
        });
    });
}

/// Close the search overlay and clear the query.
fn close_search_clear(ui: &AppWindow, state: &Shared) {
    ui.set_search_open(false);
    state.lock().unwrap().query.clear();
    ui.set_search_query(String::new().into());
    apply_filter(ui, state);
}

fn cancel_text_input(ui: &AppWindow, state: &Shared) {
    if ui.get_value_open() {
        ui.set_value_open(false);
        let mut st = state.lock().unwrap();
        st.value_edit = None;
        st.key_edit = false;
    } else if ui.get_profile_open() {
        if !ui.get_profile_busy() {
            ui.set_profile_open(false);
        }
    } else {
        close_search_clear(ui, state);
    }
}

fn text_input(state: &Shared, ui: &AppWindow, text: &str) {
    if ui.get_value_open() {
        let mut value = ui.get_value_text().to_string();
        if text == "\u{7f}" {
            value.pop();
        } else {
            value.extend(text.chars().filter(|c| !c.is_control()).take(260usize.saturating_sub(value.chars().count())));
        }
        ui.set_value_text(value.into());
        return;
    }
    if !ui.get_profile_open() {
        query_char(state, ui, text);
        return;
    }
    if ui.get_profile_busy() {
        return;
    }
    let mut name = ui.get_profile_name().to_string();
    if text == "\u{7f}" {
        name.pop();
    } else {
        name.extend(text.chars().filter(|c| c.is_ascii_alphanumeric() || *c == ' ')
            .take(15usize.saturating_sub(name.len())));
    }
    ui.set_profile_name(name.into());
    ui.set_profile_message("Up to 15 characters, starting with a letter".into());
}

fn create_offline_profile(ui: &AppWindow, state: &Shared) {
    if !ui.get_profile_open() || ui.get_profile_busy() {
        return;
    }
    let name = ui.get_profile_name().to_string();
    if !emulator::profile::valid_name(&name) {
        ui.set_profile_message("Use 1–15 letters, numbers, and single spaces, starting with a letter.".into());
        return;
    }
    let (build, storage, rt) = {
        let st = state.lock().unwrap();
        let build = st.settings.active_build;
        (build, st.settings.storage_override(build), st.rt.clone())
    };
    ui.set_profile_busy(true);
    ui.set_profile_message("Creating offline profile…".into());
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let outcome = emulator::profile::storage_paths(build, storage.as_deref())
            .and_then(|paths| emulator::profile::create(&name, &paths.content));
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_profile_busy(false);
            match outcome {
                Ok(profile) => {
                    let mut st = state.lock().unwrap();
                    st.settings.offline_profile = Some(profile);
                    st.settings.use_offline_profile = true;
                    let message = match st.settings.save(&st.cache) {
                        Ok(()) => format!("{name} created and selected for Player 1"),
                        Err(error) => format!("{name} created. Could not save the selection: {error}"),
                    };
                    sync_build_settings(&ui, &st.settings);
                    drop(st);
                    refresh_gamerscore(&ui, &state);
                    ui.set_profile_open(false);
                    ui.set_status_message(message.into());
                }
                Err(error) => ui.set_profile_message(error.into()),
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Controller focus model (on-screen keyboard + settings rows)
// ---------------------------------------------------------------------------

/// Keys per row of the on-screen keyboard — mirrors the UI layout in
/// `ui/app.slint` (OnScreenKeyboard). If the rows change there, change here.
const KB_ROWS: [usize; 5] = [10, 10, 10, 10, 5];

/// Character produced by each flat keyboard index. Index 39 is backspace,
/// 43 is space, 44 is DONE (handled separately by [`kb_press`]). The
/// symbols are for setting values (numbers, paths, lists).
const KB_KEY_CHARS: [&str; 45] = [
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "0",
    "Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P",
    "A", "S", "D", "F", "G", "H", "J", "K", "L", "_",
    "Z", "X", "C", "V", "B", "N", "M", ".", "-",
    "\u{7f}", // 39: backspace
    ":", "/", ",",
    " ",      // 43: space
    "",       // 44: DONE
];
const KB_DONE: i32 = 44;

/// Settings focus order. Existing row IDs are kept stable in the UI.
// 1 opens the Xenia settings page (2-6 and 15-17 were its rows once).
// 20 adds or removes the Steam shortcut.
// 25 updates Xenia360 itself.
const SETTINGS_ORDER: [i32; 19] = [0, 11, 12, 13, 14, 18, 23, 21, 22, 1, 20, 26, 7, 8, 9, 10, 19, 24, 25];

/// Flat keyboard index → (row, column).
fn kb_locate(index: i32) -> (usize, usize) {
    let mut idx = index.max(0) as usize;
    for (row, &count) in KB_ROWS.iter().enumerate() {
        if idx < count {
            return (row, idx);
        }
        idx -= count;
    }
    (KB_ROWS.len() - 1, KB_ROWS[KB_ROWS.len() - 1] - 1)
}

/// (row, column) → flat keyboard index.
fn kb_flat(row: usize, col: usize) -> i32 {
    let mut idx = 0usize;
    for &count in KB_ROWS.iter().take(row) {
        idx += count;
    }
    (idx + col) as i32
}

/// Move keyboard focus by (row delta, column delta), clamped at the edges.
fn kb_move_focus(ui: &AppWindow, dy: i32, dx: i32) {
    let cur = ui.get_kb_focus();
    if cur < 0 {
        return;
    }
    let (row, col) = kb_locate(cur);
    let row = (row as i32 + dy).clamp(0, KB_ROWS.len() as i32 - 1);
    let col = (col as i32 + dx).clamp(0, KB_ROWS[row as usize] as i32 - 1);
    ui.set_kb_focus(kb_flat(row as usize, col as usize));
}

/// Activate the focused keyboard key (A button).
fn kb_press(ui: &AppWindow, state: &Shared) {
    let idx = ui.get_kb_focus();
    if idx < 0 || idx as usize >= KB_KEY_CHARS.len() {
        return;
    }
    crate::sound::play(if idx == KB_DONE { Sfx::Select } else { Sfx::Key });
    if idx == KB_DONE {
        if ui.get_value_open() {
            value_submit(ui, state);
            return;
        }
        if ui.get_profile_open() {
            create_offline_profile(ui, state);
            return;
        }
        // The query is applied live while typing; DONE just closes.
        ui.set_search_open(false);
        ui.set_status_message(String::new().into());
        return;
    }
    text_input(state, ui, &kb_char(ui, KB_KEY_CHARS[idx as usize]));
}

/// On-screen keyboard letters are capitals; a value (option names, paths)
/// takes them in lower case.
fn kb_char(ui: &AppWindow, ch: &str) -> String {
    if ui.get_value_open() { ch.to_ascii_lowercase() } else { ch.to_string() }
}

// ---------------------------------------------------------------------------
// Physical keyboard → controller-event pipeline
// ---------------------------------------------------------------------------

/// What a physical key press should do. Decoupled from the UI so the whole
/// mapping table is unit-testable without a Slint instance.
#[derive(Debug, PartialEq, Eq)]
enum KeyAction {
    /// Type this text into the search query.
    Type(String),
    /// Delete the last character of the search query.
    DeleteBackward,
    /// Feed into the controller-event pipeline (same actions as gamepad).
    Controller(ControllerEvent),
    /// Ignore this key.
    Ignore,
}

/// Map a physical key press to an action.
///
/// `text` is Slint's key-event text: printable characters as typed (NFC,
/// shift applied by the platform) and named keys as their `key_codes`
/// character — verified against i-slint-common 1.19.1 `key_codes.rs`
/// (Backspace U+0008, Tab U+0009, Return U+000A, Escape U+001B, Backtab
/// U+0019, Space U+0020, arrows U+F700..U+F703). The `Key` enum constants
/// (via `From<Key> for char`, i-slint-core `input.rs`) are the single source
/// of truth — never hardcode those characters.
/// True when a key-event character is a *named-key* code point rather than
/// typeable text. Named keys are either Cc control characters (modifiers,
/// Backspace/Tab/Return/Escape/Delete, …) or Unicode Private Use Area points
/// (arrows U+F700..U+F703, function keys, and friends — verified against
/// i-slint-common 1.19.1 `key_codes.rs`). Neither is ever meant to be typed
/// into a search query, so both are excluded from the typing path. Space
/// (U+0020, category Zs) is *not* a control char and stays typeable.
fn is_named_key_char(c: char) -> bool {
    c.is_control() || (0xE000..=0xF8FF).contains(&(c as u32))
}

/// Ctrl+Q — global quit escape hatch. Verified against the winit 0.30 +
/// Slint 1.19 pipeline: `logical_key` ignores the Control mask, and
/// `to_slint_key` (i-slint-backend-winit `winitwindowadapter.rs`) maps
/// `Key::Character("q")` straight through, so Ctrl+Q arrives as text "q"
/// with `modifiers.control` set — the same on every platform. Checked before
/// `map_key` so it works from every screen and overlay (and never collides
/// with typing: plain "q" without Ctrl is untouched).
fn is_quit_combo(text: &str, ctrl: bool) -> bool {
    ctrl && text.eq_ignore_ascii_case("q")
}

fn map_key(text: &str, shift: bool, search_open: bool) -> KeyAction {
    use slint::private_unstable_api::re_exports::Key;
    let c = text.chars().next().unwrap_or('\0');
    let single = text.chars().count() == 1;

    // Search overlay: printable text types into the query (space included);
    // Backspace deletes; everything else falls through to the shared mapping
    // (arrows move the on-screen-keyboard focus, Enter presses the focused
    // key, Escape closes the overlay — the existing controller hierarchy).
    if search_open {
        if c == char::from(Key::Backspace) {
            return KeyAction::DeleteBackward;
        }
        if single && !is_named_key_char(c) {
            return KeyAction::Type(text.to_string());
        }
    }

    let ev = match c {
        x if x == char::from(Key::Escape) => ControllerEvent::B,
        x if x == char::from(Key::Return) => ControllerEvent::A,
        x if x == char::from(Key::Space) && !search_open => ControllerEvent::A,
        x if x == char::from(Key::UpArrow) => ControllerEvent::Up,
        x if x == char::from(Key::DownArrow) => ControllerEvent::Down,
        x if x == char::from(Key::LeftArrow) => ControllerEvent::Left,
        x if x == char::from(Key::RightArrow) => ControllerEvent::Right,
        // Tab cycles dashboard sections (LB/RB equivalents); Shift+Tab goes
        // back. Some backends deliver Shift+Tab as the Backtab key. Physical
        // Tab arrives as plain "\t", which Key::Tab's char conversion does
        // not match on every backend — accept both spellings.
        x if (x == char::from(Key::Tab) || x == '\t') && shift => ControllerEvent::LeftShoulder,
        x if (x == char::from(Key::Tab) || x == '\t') && !shift => ControllerEvent::RightShoulder,
        x if x == char::from(Key::Backtab) || x == '\x7f' => ControllerEvent::LeftShoulder,
        // Letter shortcuts only while the search overlay is closed (while it
        // is open, those keys typed into the query above).
        x if !search_open && (x == 'x' || x == 'X') => ControllerEvent::X,
        x if !search_open && (x == 'y' || x == 'Y') => ControllerEvent::Y,
        x if !search_open && x == '/' => ControllerEvent::Y,
        x if !search_open && (x == 'v' || x == 'V') => ControllerEvent::ViewShortcut,
        x if !search_open && (x == 'g' || x == 'G') => ControllerEvent::Back,
        x if !search_open && x == char::from(Key::Backspace) => ControllerEvent::B,
        _ => return KeyAction::Ignore,
    };
    KeyAction::Controller(ev)
}

/// Apply one keyboard character to the active search query (shared by the
/// physical keyboard callback and the controller-driven on-screen keys).
fn query_char(state: &Shared, ui: &AppWindow, ch: &str) {
    {
        let mut st = state.lock().unwrap();
        if ch == "\u{7f}" {
            st.query.pop();
        } else {
            st.query.push_str(ch);
        }
    }
    let query = state.lock().unwrap().query.clone();
    ui.set_search_query(query.into());
    apply_filter(ui, state);
}

/// Move the settings-row focus with wrap-around.
fn settings_move(ui: &AppWindow, delta: i32) {
    let order: Vec<i32> = SETTINGS_ORDER
        .into_iter()
        .filter(|row| !(ui.get_bundled_emulator() && matches!(row, 11..=13)))
        .filter(|row| !(ui.get_edge_only() && matches!(row, 11..=12)))
        .collect();
    let index = order.iter().position(|&row| row == ui.get_settings_focus()).unwrap_or(0);
    let next = (index as i32 + delta).rem_euclid(order.len() as i32);
    ui.set_settings_focus(order[next as usize]);
}

/// Activate the focused settings row (A button).
fn activate_settings_row(ui: &AppWindow, state: &Shared) {
    let weak: Weak<AppWindow> = ui.as_weak();
    match ui.get_settings_focus() {
        0 => {
            // Xenia row: the primary action is contextual — when nothing is
            // configured (and nothing is downloading), A kicks off the
            // seamless download; otherwise it opens the file picker.
            let st = state.lock().unwrap();
            let build = st.settings.active_build;
            let configured = st.settings.build_path(build).is_some_and(emulator::detect::is_launchable);
            let downloading = st.xenia_downloading;
            drop(st);
            if !configured && !downloading {
                action_download_xenia(state, &weak, build);
            } else if !downloading {
                action_choose_xenia(state, &weak);
            }
        }
        1 => xs_open(ui, state, None),
        7 => action_add_library_folder(state, &weak),
        8 => action_rescan(state, &weak),
        9 => action_cycle_sort(state, &weak),
        10 => action_cycle_exit_combo(state, &weak),
        11 => switch_xenia_build(ui, state),
        12 => action_download_xenia(state, &weak, Build::Canary),
        13 => action_download_xenia(state, &weak, Build::Edge),
        14 => {
            ui.set_profile_name("".into());
            ui.set_profile_message("Letters, numbers, and single spaces".into());
            ui.set_profile_open(true);
        }
        18 => toggle_offline_profile(ui, state),
        19 => toggle_theme(ui, state),
        20 => steam_shortcut(ui, state),
        21 => export_profile(ui, state),
        22 => pick_profile_import(ui, state),
        23 => open_gamerpic_picker(ui, state),
        24 => cycle_ui_sounds(ui, state),
        25 => update::activate(ui, state),
        26 => open_steamgriddb_key(ui, state),
        _ => {}
    }
}

/// Game-page tabs: 0 Overview, 1 Game settings, 2 Patches, 3 Updates & DLC,
/// 4 Saves.
const DETAILS_TABS: i32 = 6;
/// The game page tab that lists the profile's achievements for the game.
const ACHIEVEMENTS_TAB: i32 = 5;

/// Next game-page focus for a direction. Ends clamp (no wrap), so held
/// directional repeat stops at an edge instead of racing around.
fn details_nav(layout: DetailsLayout, tab: i32, focus: i32, ev: ControllerEvent) -> i32 {
    let (first, len, cols) = layout.tab_grid(tab);
    if !(first..first + len).contains(&focus) {
        // On the action buttons (or a stale index from another tab).
        let action = focus.clamp(0, ACTIONS - 1);
        return match ev {
            ControllerEvent::Left => (action - 1).max(0),
            ControllerEvent::Right => (action + 1).min(ACTIONS - 1),
            ControllerEvent::Down if len > 0 => first,
            _ => action,
        };
    }
    // Up from the top line returns to PLAY.
    grid_step(first, len, cols, focus, ev).unwrap_or(if ev == ControllerEvent::Up { 0 } else { focus })
}

/// One step inside a grid of `len` rows in `cols` columns whose first focus
/// index is `first`. None when the move would leave the top; other edges
/// clamp. Down from above a short last line lands on its last row.
fn grid_step(first: i32, len: i32, cols: i32, focus: i32, ev: ControllerEvent) -> Option<i32> {
    let local = focus - first;
    let col = local % cols;
    Some(match ev {
        ControllerEvent::Left if col > 0 => focus - 1,
        ControllerEvent::Right if col + 1 < cols && local + 1 < len => focus + 1,
        ControllerEvent::Up if local >= cols => focus - cols,
        ControllerEvent::Up => return None,
        ControllerEvent::Down if local + cols < len => focus + cols,
        ControllerEvent::Down if local / cols < (len - 1) / cols => first + len - 1,
        _ => focus,
    })
}

/// Switch the game page to `tab` (clamped). Focus inside a grid follows to
/// the new tab's first row (PLAY when that tab has none); focus on the
/// action buttons stays put.
fn details_switch_tab(ui: &AppWindow, state: &Shared, tab: i32) {
    let tab = tab.clamp(0, DETAILS_TABS - 1);
    if tab == ui.get_details_tab() {
        return;
    }
    ui.set_details_tab(tab);
    if tab == UPDATES_TAB {
        tu_search(ui, state, false);
    }
    if tab == ACHIEVEMENTS_TAB {
        load_achievements(ui, state);
    }
    if ui.get_details_focus() >= ACTIONS {
        let (first, len, _) = details_layout(ui).tab_grid(tab);
        ui.set_details_focus(if len > 0 { first } else { 0 });
    }
}

/// One row in the game page's PATCHES group: an option inside an installed
/// file, an installed file Xenia cannot read, or a catalog file to download.
/// Each `[[patch]]` table in a file is toggled on its own, as Xenia applies it.
#[derive(Clone)]
enum PatchView {
    Option { path: PathBuf, file: String, legacy: bool, option: emulator::patches::PatchOption },
    Unreadable { file: String, error: String },
    Catalog { patch: emulator::patches::CommunityPatch },
}

/// "4D5307E6 - Halo 3.patch.toml" → "4D5307E6 - Halo 3" for row captions.
fn patch_file_label(file: &str) -> &str {
    file.strip_suffix(".patch.toml").unwrap_or(file)
}

impl PatchView {
    fn entry(&self) -> PatchEntry {
        let (name, detail, enabled, state) = match self {
            PatchView::Option { file, legacy, option, .. } => (
                view_name(option),
                if *legacy {
                    // Xenia only loads its own patch folder; toggling copies
                    // the file there (see `patches::toggle`).
                    "Beside the emulator, where Xenia doesn't load it. Changing it copies the file to Xenia's patch folder".to_string()
                } else if option.description.trim().is_empty() {
                    patch_file_label(file).to_string()
                } else {
                    option.description.split_whitespace().collect::<Vec<_>>().join(" ")
                },
                option.enabled,
                if option.enabled { "Enabled" } else { "Off" },
            ),
            PatchView::Unreadable { file, .. } => (
                patch_file_label(file).to_string(),
                "Xenia can't read this patch file".to_string(),
                false,
                "Invalid",
            ),
            PatchView::Catalog { patch } => (
                patch_file_label(&patch.name).to_string(),
                format!("Available from {}", patch.source.label()),
                false,
                "Get",
            ),
        };
        PatchEntry {
            name: name.into(),
            detail: detail.into(),
            enabled,
            state: state.into(),
        }
    }
}

/// Cap a title for single-line captions: ~24 chars + ellipsis. Character
/// capacity is scale-invariant (tile width and caption font scale together),
/// so one cap fits every window size. Shelf captions use this; the game page
/// keeps full titles.
fn cap_title(t: &str) -> String {
    const MAX: usize = 24;
    let n = t.chars().count();
    if n <= MAX + 1 {
        t.to_string()
    } else {
        let head: String = t.chars().take(MAX).collect();
        format!("{head}…")
    }
}

/// The patch files offered for one game, for [`unified_patches`].
struct PatchSources<'a> {
    local: &'a [emulator::patches::PatchFile],
    community: &'a [emulator::patches::CommunityPatch],
    /// Target hashes of catalog files fetched so far (by file name).
    catalog_hashes: &'a HashMap<String, Vec<u64>>,
}

/// Patch rows for one game: every option of each installed file (file name
/// order, then option order), then catalog files not yet downloaded. The
/// order is stable so UI focus indices map onto the same rows.
///
/// Once Xenia has reported the game's module hashes, files that target other
/// versions of the game (other title updates or regions) are left out, as
/// Xenia would not apply them. Returns the rows and how many files were hidden.
fn unified_patches(sources: &PatchSources, tid: &str, game_hashes: &[u64]) -> (Vec<PatchView>, usize) {
    use emulator::patches::matches_game;
    let mut out = Vec::new();
    let mut hidden = 0;
    let local: Vec<&emulator::patches::PatchFile> =
        sources.local.iter().filter(|p| p.title_id == tid).collect();
    for file in &local {
        if file.error.is_none() && matches_game(&file.hashes, game_hashes) == Some(false) {
            hidden += 1;
            continue;
        }
        match &file.error {
            Some(error) => out.push(PatchView::Unreadable {
                file: file.name.clone(),
                error: error.clone(),
            }),
            None => out.extend(file.options.iter().map(|option| PatchView::Option {
                path: file.path.clone(),
                file: file.name.clone(),
                legacy: file.legacy,
                option: option.clone(),
            })),
        }
    }
    let mut community: Vec<&emulator::patches::CommunityPatch> = sources
        .community
        .iter()
        .filter(|c| c.title_id == tid && !local.iter().any(|file| file.name == c.name))
        .collect();
    community.sort_by(|a, b| a.name.cmp(&b.name));
    for c in community {
        // A catalog file whose hashes aren't fetched yet (or can't be,
        // offline) stays listed.
        let file_hashes = sources.catalog_hashes.get(&c.name);
        if file_hashes.is_some_and(|hashes| matches_game(hashes, game_hashes) == Some(false)) {
            hidden += 1;
            continue;
        }
        out.push(PatchView::Catalog { patch: c.clone() });
    }
    (out, hidden)
}

/// Caption beside the PATCHES heading: why the list may be incomplete.
fn patch_note(rows: usize, hidden: usize, hashes_known: bool) -> String {
    match (hashes_known, hidden) {
        (false, _) if rows > 0 => "Launch the game once to show only patches for your version".into(),
        (true, 1) => "1 file for another game version hidden".into(),
        (true, n) if n > 1 => format!("{n} files for other game versions hidden"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod patch_rows_tests {
    use super::*;
    use emulator::patches::{CatalogSource, CommunityPatch, PatchFile, PatchOption};

    fn option(index: usize, name: &str, desc: &str, enabled: bool) -> PatchOption {
        PatchOption { index, name: name.into(), description: desc.into(), enabled }
    }

    #[test]
    fn unified_patch_rows_list_every_option() {
        let local = vec![
            PatchFile {
                title_id: "4D530805".into(),
                name: "4D530805 - Game.patch.toml".into(),
                path: PathBuf::from("/p/4D530805 - Game.patch.toml"),
                legacy: false,
                options: vec![
                    option(0, "60 FPS", "Unlocks\n  the frame rate.", true),
                    option(1, "", "", false),
                ],
                hashes: vec![0xA],
                error: None,
            },
            PatchFile {
                title_id: "4D530805".into(),
                name: "4D530805_broken.patch.toml".into(),
                path: PathBuf::from("/p/4D530805_broken.patch.toml"),
                legacy: false,
                options: vec![],
                hashes: vec![],
                error: Some("bad".into()),
            },
        ];
        let community = vec![
            CommunityPatch {
                title_id: "4D530805".into(),
                name: "4D530805 - Game.patch.toml".into(), // installed → skipped
                source: CatalogSource::Canary,
            },
            CommunityPatch { title_id: "4D530805".into(), name: "4D530805 - Z.patch.toml".into(), source: CatalogSource::Canary },
            CommunityPatch { title_id: "4D53082D".into(), name: "4D53082D - Other.patch.toml".into(), source: CatalogSource::Canary },
        ];
        let catalog_hashes = HashMap::new();
        let sources = PatchSources { local: &local, community: &community, catalog_hashes: &catalog_hashes };
        let (rows, hidden) = unified_patches(&sources, "4D530805", &[]);
        assert_eq!(hidden, 0);
        let rows: Vec<PatchEntry> = rows.iter().map(PatchView::entry).collect();
        let summary: Vec<(&str, &str, bool, &str)> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.detail.as_str(), r.enabled, r.state.as_str()))
            .collect();
        assert_eq!(summary, [
            ("60 FPS", "Unlocks the frame rate.", true, "Enabled"),
            ("Option 2", "4D530805 - Game", false, "Off"),
            ("4D530805_broken", "Xenia can't read this patch file", false, "Invalid"),
            ("4D530805 - Z", "Available from the Xenia Canary patch catalog", false, "Get"),
        ]);
        assert_eq!(patch_note(4, 0, false), "Launch the game once to show only patches for your version");
    }

    #[test]
    fn patch_rows_hide_files_for_other_game_versions() {
        let file = |name: &str, hashes: Vec<u64>| PatchFile {
            title_id: "4D53082D".into(),
            name: name.into(),
            path: PathBuf::from(format!("/p/{name}")),
            legacy: false,
            options: vec![option(0, "Unlock FPS", "", false)],
            hashes,
            error: None,
        };
        let local = vec![
            file("4D53082D - Gears of War 2 (TU6).patch.toml", vec![0x6254_7A00_5C04_20D2]),
            file("4D53082D - Multi.patch.toml", vec![0x1, 0xBDB9_7753_374D_520A]),
        ];
        let community: Vec<CommunityPatch> = [
            "4D53082D - Gears of War 2 (TU6).patch.toml", // installed
            "4D53082D - Gears of War 2.patch.toml",       // matches
            "4D53082D - Other region.patch.toml",         // other version
            "4D53082D - Not fetched.patch.toml",          // hashes unknown
        ]
        .iter()
        .map(|name| CommunityPatch { title_id: "4D53082D".into(), name: name.to_string(), source: CatalogSource::Canary })
        .collect();
        let catalog_hashes = HashMap::from([
            ("4D53082D - Gears of War 2.patch.toml".to_string(), vec![0xBDB9_7753_374D_520A]),
            ("4D53082D - Other region.patch.toml".to_string(), vec![0x2]),
        ]);
        let sources = PatchSources { local: &local, community: &community, catalog_hashes: &catalog_hashes };

        // Disc version: the TU6 file and the other region are hidden.
        let (rows, hidden) = unified_patches(&sources, "4D53082D", &[0xBDB9_7753_374D_520A]);
        let names: Vec<String> = rows.iter().map(|r| r.entry().name.to_string()).collect();
        assert_eq!(names, ["Unlock FPS", "4D53082D - Gears of War 2", "4D53082D - Not fetched"]);
        assert_eq!(hidden, 2);
        assert_eq!(patch_note(rows.len(), hidden, true), "2 files for other game versions hidden");

        // Hashes not known yet: everything is listed.
        let (rows, hidden) = unified_patches(&sources, "4D53082D", &[]);
        assert_eq!((rows.len(), hidden), (5, 0));
    }
}

/// Row counts of the selected game's page: tweak, patch, content, and save
/// rows, read from the games model the UI renders (never stale: a stale count
/// once let the last patch row and BACK share an index).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DetailsLayout {
    /// Rows in the Game settings tab (every setting, see setting_order).
    settings: i32,
    patches: i32,
    content: i32,
    saves: i32,
    /// Achievement cards (read-only; loaded when the tab opens).
    achievements: i32,
}

impl DetailsLayout {
    fn of(entry: &GameEntry) -> Self {
        DetailsLayout {
            settings: entry.settings_rows.row_count() as i32,
            patches: entry.patches.row_count() as i32,
            content: entry.content.row_count() as i32,
            saves: entry.saves.row_count() as i32,
            achievements: 0,
        }
    }
    fn patch0(self) -> i32 {
        ACTIONS + self.settings
    }
    fn content0(self) -> i32 {
        self.patch0() + self.patches
    }
    fn saves0(self) -> i32 {
        self.content0() + self.content
    }
    fn end(self) -> i32 {
        self.saves0() + self.saves
    }
    /// The open tab's grid: first focus index, row count, columns (the same
    /// numbers GamePage's DetailGrid uses).
    fn tab_grid(self, tab: i32) -> (i32, i32, i32) {
        match tab {
            1 => (ACTIONS, self.patch0() - ACTIONS, 3),
            2 => (self.patch0(), self.patches, 3),
            3 => (self.content0(), self.content, 2),
            4 => (self.saves0(), self.saves, 2),
            5 => (self.end(), self.achievements, 3),
            _ => (0, 0, 1),
        }
    }
}

/// The game page's action buttons (Play, Favorite, Artwork, Steam): the focus
/// indices before the open tab's rows.
const ACTIONS: i32 = 4;

/// What a game-page focus index refers to.
#[derive(Debug, PartialEq, Eq)]
enum DetailsRow {
    Play,
    Favorite,
    Artwork,
    Steam,
    /// Index into emulator::config::setting_order().
    Setting(i32),
    Patch(i32),
    Content(i32),
    Save(i32),
    None,
}

impl DetailsLayout {
    fn row(self, focus: i32) -> DetailsRow {
        match focus {
            0 => DetailsRow::Play,
            1 => DetailsRow::Favorite,
            2 => DetailsRow::Artwork,
            3 => DetailsRow::Steam,
            f if (ACTIONS..self.patch0()).contains(&f) => DetailsRow::Setting(f - ACTIONS),
            f if (self.patch0()..self.content0()).contains(&f) => DetailsRow::Patch(f - self.patch0()),
            f if (self.content0()..self.saves0()).contains(&f) => DetailsRow::Content(f - self.content0()),
            f if (self.saves0()..self.end()).contains(&f) => DetailsRow::Save(f - self.saves0()),
            _ => DetailsRow::None,
        }
    }
}

fn details_layout(ui: &AppWindow) -> DetailsLayout {
    let games = ui.get_games();
    let n = games.row_count();
    if n == 0 {
        return DetailsLayout::default();
    }
    let sel = (ui.get_selected_index() as usize).min(n - 1);
    let mut layout = games.row_data(sel).map(|e| DetailsLayout::of(&e)).unwrap_or_default();
    layout.achievements = ui.get_achievements().row_count() as i32;
    layout
}

/// Activate a game-page row (A, Enter, or a second click).
fn details_activate(ui: &AppWindow, state: &Shared, focus: i32) {
    match details_layout(ui).row(focus) {
        DetailsRow::Play => launch_game(ui, state, ui.get_selected_index()),
        DetailsRow::Favorite => do_toggle_favorite(ui, state, ui.get_selected_index()),
        DetailsRow::Artwork => {
            let w = ui.as_weak();
            do_import_cover(ui.get_selected_index(), &w, state);
        }
        DetailsRow::Steam => steam_game(ui, state, ui.get_selected_index() as usize),
        DetailsRow::Setting(row) => cycle_override(ui, state, row),
        DetailsRow::Patch(i) => patch_toggle(ui, state, i),
        DetailsRow::Content(i) => content_activate(ui, state, i),
        DetailsRow::Save(i) => save_activate(ui, state, i),
        DetailsRow::None => {}
    }
}

#[cfg(test)]
mod details_layout_tests {
    use super::*;

    #[test]
    fn focus_indices_map_to_each_group() {
        let layout = DetailsLayout { settings: 15, patches: 2, content: 3, saves: 1, achievements: 7 };
        let rows: Vec<DetailsRow> = (0..=26).map(|f| layout.row(f)).collect();
        assert_eq!(rows[0], DetailsRow::Play);
        assert_eq!(rows[3], DetailsRow::Steam);
        assert_eq!(rows[4], DetailsRow::Setting(0));
        assert_eq!(rows[11], DetailsRow::Setting(7));
        assert_eq!(rows[12], DetailsRow::Setting(8), "first tweak");
        assert_eq!(rows[18], DetailsRow::Setting(14), "last tweak");
        assert_eq!(rows[19], DetailsRow::Patch(0));
        assert_eq!(rows[21], DetailsRow::Content(0));
        assert_eq!(rows[23], DetailsRow::Content(2));
        assert_eq!(rows[24], DetailsRow::Save(0));
        assert_eq!(rows[25], DetailsRow::None);
        // Empty groups collapse: content straight after the tweaks.
        let bare = DetailsLayout { settings: 15, patches: 0, content: 1, saves: 0, achievements: 0 };
        assert_eq!(bare.row(19), DetailsRow::Content(0));
        assert_eq!(bare.row(20), DetailsRow::None);
    }

    #[test]
    fn game_page_text_helpers() {
        use chrono::TimeZone;
        assert_eq!(released_text("2008-11-07"), "7 November 2008");
        assert_eq!(released_text("2008"), "2008");
        assert_eq!(path_short("/mnt/games/x360/Gears of War 2/default.xex"), "…/x360/Gears of War 2/default.xex");
        assert_eq!(path_short("C:\\Games\\Halo 3\\disc.iso"), "…/Games/Halo 3/disc.iso");
        assert_eq!(path_short("/games/a.iso"), "/games/a.iso");
        let now = chrono::Local.with_ymd_and_hms(2026, 12, 12, 15, 0, 0).unwrap();
        let at = |d, h, m| chrono::Local.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap().timestamp();
        assert_eq!(last_played_text(Some(at(12, 11, 58)), now), "Today, 11:58");
        assert_eq!(last_played_text(Some(at(11, 21, 4)), now), "Yesterday, 21:04");
        assert_eq!(last_played_text(Some(at(3, 9, 0)), now), "3 Dec 2026");
        assert_eq!(last_played_text(None, now), "Never");
        let p = |state: &str| PatchEntry { name: "".into(), detail: "".into(), enabled: state == "Enabled", state: state.into() };
        assert_eq!(patch_summary(&[p("Enabled"), p("Off"), p("Get")]), "1 of 2 on");
        assert_eq!(patch_summary(&[p("Get"), p("Get")]), "2 available");
        assert_eq!(patch_summary(&[]), "None");
    }

    #[test]
    fn tab_grids_navigate_and_return_to_actions() {
        use ControllerEvent::*;
        let layout = DetailsLayout { settings: 15, patches: 2, content: 3, saves: 1, achievements: 7 };
        assert_eq!(layout.tab_grid(1), (4, 15, 3));
        assert_eq!(layout.tab_grid(2), (19, 2, 3));
        assert_eq!(layout.tab_grid(3), (21, 3, 2));
        assert_eq!(layout.tab_grid(4), (24, 1, 2));
        assert_eq!(layout.tab_grid(5), (25, 7, 3));
        assert_eq!(layout.row(26), DetailsRow::None, "achievements have no action");
        assert_eq!(details_nav(layout, 5, 25, Down), 28);
        assert_eq!(details_nav(layout, 5, 28, Down), 31);
        // Actions: Left/Right walk Play/Favorite/Artwork/Steam, clamped.
        assert_eq!(details_nav(layout, 1, 0, Left), 0);
        assert_eq!(details_nav(layout, 1, 1, Right), 2);
        assert_eq!(details_nav(layout, 1, 2, Right), 3, "Artwork to Steam");
        assert_eq!(details_nav(layout, 1, 3, Right), 3, "Steam is the last action");
        assert_eq!(details_nav(layout, 1, 3, Left), 2);
        // Down enters the tab's grid; Overview has none.
        assert_eq!(details_nav(layout, 1, 1, Down), 4);
        assert_eq!(details_nav(layout, 1, 3, Down), 4);
        assert_eq!(details_nav(layout, 0, 1, Down), 1);
        // Settings grid: 15 rows in 3 columns.
        assert_eq!(details_nav(layout, 1, 4, Right), 5);
        assert_eq!(details_nav(layout, 1, 6, Right), 6, "right edge");
        assert_eq!(details_nav(layout, 1, 4, Left), 4, "left edge");
        assert_eq!(details_nav(layout, 1, 5, Down), 8);
        assert_eq!(details_nav(layout, 1, 8, Up), 5);
        assert_eq!(details_nav(layout, 1, 5, Up), 0, "top line returns to PLAY");
        assert_eq!(details_nav(layout, 1, 18, Down), 18, "last line");
        // Updates & DLC: 3 rows in 2 columns; Down from col 2 lands on row 3.
        assert_eq!(details_nav(layout, 3, 22, Down), 23);
        assert_eq!(details_nav(layout, 3, 23, Right), 23);
        // A stale focus from another tab falls back onto the actions.
        assert_eq!(details_nav(layout, 2, 10, Right), 3);
    }

    #[test]
    fn content_rows_offer_found_packages_once() {
        use emulator::content::{Installed, PackageInfo, INSTALLER, MARKETPLACE};
        let info = |kind: u32, name: &str| PackageInfo {
            content_type: kind,
            title_id: "4D53082D".into(),
            profile_id: 0,
            display_name: name.into(),
            version: 0x201D_DD06,
            base_version: 0,
            svod: false,
            read_only: true,
            media_id: "33FCE762".into(),
            content_id: String::new(),
        };
        let installed = vec![
            Installed { path: PathBuf::from("/c/tu6"), content_type: INSTALLER, info: Some(info(INSTALLER, "Title Update 6")) },
            Installed { path: PathBuf::from("/c/tu5"), content_type: INSTALLER, info: None },
        ];
        let found = vec![
            scanner::FoundContent { path: PathBuf::from("/roms/gow2/tu6"), info: info(INSTALLER, "Title Update 6") },
            scanner::FoundContent { path: PathBuf::from("/roms/gow2/maps"), info: info(MARKETPLACE, "Snowblind Map Pack") },
            scanner::FoundContent {
                path: PathBuf::from("/roms/other/dlc"),
                info: PackageInfo { title_id: "4D530000".into(), ..info(MARKETPLACE, "Other") },
            },
        ];
        let rows: Vec<PatchEntry> = content_views(installed, &found, "4D53082D", None, None).iter().map(ContentView::entry).collect();
        let summary: Vec<(&str, &str)> = rows.iter().map(|r| (r.name.as_str(), r.state.as_str())).collect();
        assert_eq!(summary, [
            ("Title Update 6", "Remove"),
            ("tu5", "Remove"),
            ("Snowblind Map Pack", "Install"),
            ("Title updates online", "Search"),
            ("Install from a file", "Browse"),
        ]);
        assert!(rows[0].detail.starts_with("Xenia applies only one title update"));
        assert_eq!(rows[2].detail, "Downloadable content · version 2.0.7645.6 · found in gow2");

        // XboxUnity results: updates already here (same content ID, any
        // name) are hidden; the one downloading shows its progress.
        let tu = |tuid: &str, version: u32, hash: &str| xboxunity::TitleUpdate {
            tuid: tuid.into(),
            version,
            hash: hash.into(),
            size: 2780 * 1024,
            uploaded: "2011-06-08".into(),
            media_id: "33FCE762".into(),
        };
        let here = PackageInfo { content_id: "aa".repeat(20), ..info(INSTALLER, "Title Update 5") };
        let installed = vec![Installed { path: PathBuf::from("/c/x"), content_type: INSTALLER, info: Some(here) }];
        let lookup = TuLookup::Done {
            updates: vec![tu("2", 6, &"bb".repeat(20)), tu("1", 5, &"aa".repeat(20))],
            media_id: Some("33FCE762".into()),
        };
        let downloading = ("2".to_string(), 42u8);
        let rows: Vec<PatchEntry> = content_views(installed.clone(), &[], "4D53082D", Some(&lookup), None)
            .iter()
            .map(ContentView::entry)
            .collect();
        let summary: Vec<(&str, &str)> = rows.iter().map(|r| (r.name.as_str(), r.state.as_str())).collect();
        assert_eq!(summary[1..], [
            ("Title updates online", "Search"),
            ("Title Update 6", "Download"),
            ("Install from a file", "Browse"),
        ]);
        assert!(rows[1].detail.starts_with("1 on XboxUnity for this release"));
        assert_eq!(rows[2].detail, "XboxUnity · 2.7 MB · 2011-06-08");
        // With TU 6 here, TU 5 is offered as an older update.
        let six = PackageInfo { content_id: "bb".repeat(20), ..info(INSTALLER, "Title Update 6") };
        let both = vec![Installed { path: PathBuf::from("/c/y"), content_type: INSTALLER, info: Some(six) }];
        let lookup_both = TuLookup::Done {
            updates: vec![tu("2", 6, &"bb".repeat(20)), tu("1", 5, &"cc".repeat(20))],
            media_id: Some("33FCE762".into()),
        };
        let rows = content_views(both, &[], "4D53082D", Some(&lookup_both), None);
        assert!(rows[1].entry().detail.starts_with("You have the newest title update"));
        assert!(rows[2].entry().detail.starts_with("Older update · "));
        let rows = content_views(installed, &[], "4D53082D", Some(&lookup), Some(&downloading));
        assert_eq!(rows[2].entry().state.as_str(), "42%");
        let failed = TuLookup::Failed("Could not reach XboxUnity".into());
        let rows = content_views(vec![], &[], "4D53082D", Some(&failed), None);
        assert_eq!(rows[0].entry().state.as_str(), "Retry");
    }
}

// ---------------------------------------------------------------------------
// Title updates, DLC, and save backups (game page)
// ---------------------------------------------------------------------------

/// A game-page action that waits on the Yes/No prompt.
#[derive(Debug)]
enum Confirm {
    RemoveContent(emulator::content::Installed),
    RemoveSteamShortcut,
    RemoveSteamGame { path: String },
    AllowSteamDebugging,
    RestoreSaves { title_id: String, backup: emulator::saves::Backup },
    ImportSaves { title_id: String, path: PathBuf },
    ReplaceProfile(PathBuf),
    UpdateXenia360(crate::selfupdate::Release),
}

/// Xenia's content folder for the active build (saves, title updates, DLC),
/// the same one the launcher hands to Xenia.
fn content_root(settings: &AppSettings) -> Result<PathBuf, String> {
    content_root_for(settings, settings.active_build)
}

/// Xenia's content folder for one build.
fn content_root_for(settings: &AppSettings, build: Build) -> Result<PathBuf, String> {
    let storage = settings.storage_override(build);
    emulator::profile::storage_paths(build, storage.as_deref()).map(|paths| paths.content)
}

/// The emulator a game starts with: its own choice (game page › Game
/// settings › Emulator), else Settings › Switch emulator.
fn game_build(settings: &AppSettings, row: &GameRow) -> Build {
    if emulator::nexus::edge_only() {
        return Build::Edge;
    }
    emulator::config::GameOverrides::from_json(row.overrides.as_deref()).emulator().unwrap_or(settings.active_build)
}

/// The emulator of the game with this Title ID (the global one if unknown).
fn title_build(st: &UiState, title_id: &str) -> Build {
    st.rows
        .iter()
        .find(|row| row.title_id.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(title_id)))
        .map_or(st.settings.active_build, |row| game_build(&st.settings, row))
}

/// The content folder the selected game's emulator uses.
fn selected_content_root(ui: &AppWindow, st: &UiState) -> Result<PathBuf, String> {
    let build = st
        .view
        .get(ui.get_selected_index() as usize)
        .map_or(st.settings.active_build, |&i| game_build(&st.settings, &st.rows[i]));
    content_root_for(&st.settings, build)
}

fn backups_root() -> PathBuf {
    app_data_dir().join("save-backups")
}

/// One row in the game page's TITLE UPDATES & DLC group.
#[derive(Clone, Debug)]
enum ContentView {
    Installed { item: emulator::content::Installed, extra_updates: bool },
    Found(scanner::FoundContent),
    /// The XboxUnity search row and what the last search found.
    FindUpdates(TuStatus),
    /// A title update XboxUnity has that is not here yet; `progress` while
    /// it downloads.
    Online { update: xboxunity::TitleUpdate, older: bool, progress: Option<u8> },
    Browse,
}

/// An XboxUnity lookup for one Title ID.
#[derive(Clone, Debug)]
enum TuLookup {
    Searching,
    Failed(String),
    /// `media_id` is None when the game's release could not be read, in
    /// which case updates for every release are listed.
    Done { updates: Vec<xboxunity::TitleUpdate>, media_id: Option<String> },
}

/// What the search row says.
#[derive(Clone, Debug, PartialEq)]
enum TuStatus {
    NotSearched,
    Searching,
    Failed(String),
    /// `listed` updates for this release, `new` of them not here yet;
    /// `newest_here` when the newest listed one is installed or found.
    Done { listed: usize, new: usize, media_known: bool, newest_here: bool },
}

/// The game page tab that holds title updates and DLC.
const UPDATES_TAB: i32 = 3;

fn version_text(info: &emulator::content::PackageInfo) -> String {
    if info.version == 0 {
        String::new()
    } else if info.version < 0x100 {
        // Title updates number themselves (TU 6 has version 6).
        format!(" · update {}", info.version)
    } else {
        format!(" · version {}", emulator::content::format_version(info.version))
    }
}

impl ContentView {
    fn entry(&self) -> PatchEntry {
        use emulator::content::kind_label;
        let (name, detail, enabled, state): (String, String, bool, String) = match self {
            ContentView::Installed { item, extra_updates } => (
                item.name(),
                if *extra_updates {
                    "Xenia applies only one title update. Remove the ones you don't want".to_string()
                } else {
                    format!("{} · installed{}", kind_label(item.content_type),
                        item.info.as_ref().map(version_text).unwrap_or_default())
                },
                true,
                "Remove".into(),
            ),
            ContentView::Found(found) => (
                if found.info.display_name.is_empty() {
                    found.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
                } else {
                    found.info.display_name.clone()
                },
                format!("{}{} · found in {}", kind_label(found.info.content_type), version_text(&found.info),
                    found.path.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy()),
                false,
                "Install".into(),
            ),
            ContentView::FindUpdates(status) => {
                let (detail, state) = match status {
                    TuStatus::NotSearched => (
                        "Look for this game's title updates on XboxUnity, the community archive".to_string(),
                        "Search",
                    ),
                    TuStatus::Searching => ("Asking XboxUnity…".to_string(), "Searching…"),
                    TuStatus::Failed(error) => (format!("{error}. Check your connection and try again"), "Retry"),
                    TuStatus::Done { listed: 0, .. } => (
                        "XboxUnity has no title updates for this release".to_string(),
                        "Search",
                    ),
                    TuStatus::Done { new: 0, .. } => (
                        "You already have every title update XboxUnity lists for this release".to_string(),
                        "Search",
                    ),
                    TuStatus::Done { new, newest_here: true, .. } => (
                        format!("You have the newest title update. XboxUnity also lists {new} older"),
                        "Search",
                    ),
                    TuStatus::Done { new, media_known, .. } => (
                        format!(
                            "{new} on XboxUnity {}. Xenia applies one, so the newest is usually the one to get",
                            if *media_known { "for this release" } else { "(this game's release is unknown, so all are listed)" }
                        ),
                        "Search",
                    ),
                };
                ("Title updates online".to_string(), detail, false, state.to_string())
            }
            ContentView::Online { update, older, progress } => (
                format!("Title Update {}", update.version),
                match progress {
                    Some(_) => "Downloading from XboxUnity…".to_string(),
                    None => {
                        let mut detail = format!(
                            "{} · {}",
                            if *older { "Older update" } else { "XboxUnity" },
                            emulator::saves::format_size(update.size)
                        );
                        if !update.uploaded.is_empty() {
                            detail.push_str(" · ");
                            detail.push_str(&update.uploaded);
                        }
                        detail
                    }
                },
                false,
                progress.map_or_else(|| "Download".to_string(), |p| format!("{p}%")),
            ),
            ContentView::Browse => (
                "Install from a file".to_string(),
                "Choose a title update or DLC package".to_string(),
                false,
                "Browse".into(),
            ),
        };
        PatchEntry { name: name.into(), detail: detail.into(), enabled, state: state.into() }
    }
}

/// Installed content first, then packages found in library folders that are
/// not installed yet (same file name), then the XboxUnity search row and the
/// title updates it found that are not here yet, then the file picker.
fn content_views(
    installed: Vec<emulator::content::Installed>,
    found: &[scanner::FoundContent],
    tid: &str,
    lookup: Option<&TuLookup>,
    download: Option<&(String, u8)>,
) -> Vec<ContentView> {
    let updates = installed.iter().filter(|i| i.content_type == emulator::content::INSTALLER).count();
    let mut out: Vec<ContentView> = Vec::new();
    for item in &installed {
        out.push(ContentView::Installed {
            item: item.clone(),
            extra_updates: updates > 1 && item.content_type == emulator::content::INSTALLER,
        });
    }
    for f in found.iter().filter(|f| f.info.title_id == tid) {
        let name = f.path.file_name();
        if !installed.iter().any(|i| i.path.file_name() == name && i.content_type == f.info.content_type) {
            out.push(ContentView::Found(f.clone()));
        }
    }
    // A package counts as here when its content ID matches, whatever its name.
    let here: HashSet<&str> = installed
        .iter()
        .filter_map(|i| i.info.as_ref())
        .chain(found.iter().map(|f| &f.info))
        .map(|info| info.content_id.as_str())
        .collect();
    let status = match lookup {
        None => TuStatus::NotSearched,
        Some(TuLookup::Searching) => TuStatus::Searching,
        Some(TuLookup::Failed(error)) => TuStatus::Failed(error.clone()),
        Some(TuLookup::Done { updates, media_id }) => {
            let new: Vec<&xboxunity::TitleUpdate> =
                updates.iter().filter(|u| !here.contains(u.hash.as_str())).collect();
            let newest = updates.iter().map(|u| u.version).max().unwrap_or(0);
            let status = TuStatus::Done {
                listed: updates.len(),
                new: new.len(),
                media_known: media_id.is_some(),
                newest_here: updates.iter().any(|u| u.version == newest && here.contains(u.hash.as_str())),
            };
            out.push(ContentView::FindUpdates(status));
            for update in new {
                let progress = download.filter(|(tuid, _)| *tuid == update.tuid).map(|(_, p)| *p);
                out.push(ContentView::Online { update: update.clone(), older: update.version < newest, progress });
            }
            out.push(ContentView::Browse);
            return out;
        }
    };
    out.push(ContentView::FindUpdates(status));
    out.push(ContentView::Browse);
    out
}

/// One row in the game page's SAVES group.
#[derive(Clone, Debug)]
enum SaveView {
    BackupNow,
    /// Write the saves to a zip, to move them to another PC.
    Export,
    /// Replace the saves with an exported zip's (current ones backed up).
    Import,
    Restore(emulator::saves::Backup),
}

impl SaveView {
    fn entry(&self) -> PatchEntry {
        let (name, detail, state) = match self {
            SaveView::BackupNow => (
                "Back up saves now".to_string(),
                format!("Saves are also backed up when the game closes. The last {} are kept", emulator::saves::KEEP),
                "Back up",
            ),
            SaveView::Export => (
                "Export saves".to_string(),
                "Save a zip of this game's saves to copy them to another PC".to_string(),
                "Export",
            ),
            SaveView::Import => (
                "Import saves".to_string(),
                "Use saves from an exported zip. The current ones are backed up first".to_string(),
                "Import",
            ),
            SaveView::Restore(backup) => (
                format!("Backup from {}", backup.label()),
                format!("{} files · {}", backup.files, emulator::saves::format_size(backup.bytes)),
                "Restore",
            ),
        };
        PatchEntry { name: name.into(), detail: detail.into(), enabled: false, state: state.into() }
    }
}

fn save_views(content_root: Option<&Path>, tid: &str) -> Vec<SaveView> {
    let mut out = Vec::new();
    if content_root.is_some_and(|root| emulator::saves::has_saves(root, tid)) {
        out.push(SaveView::BackupNow);
        out.push(SaveView::Export);
    }
    if content_root.is_some() {
        out.push(SaveView::Import);
    }
    out.extend(emulator::saves::list(&backups_root(), tid).into_iter().map(SaveView::Restore));
    out
}

/// The content and save rows for one game, in UI order. Titleless games
/// have neither.
fn game_extras(content_root: Option<&Path>, st: &UiState, row: &GameRow) -> (Vec<ContentView>, Vec<SaveView>) {
    let Some(tid) = row_title_id(row) else {
        return (Vec::new(), Vec::new());
    };
    let installed = content_root.map(|root| emulator::content::list_installed(root, &tid)).unwrap_or_default();
    let views = content_views(installed, &st.found_content, &tid, st.tu_lookups.get(&tid), st.tu_download.as_ref());
    (views, save_views(content_root, &tid))
}

fn row_title_id(row: &GameRow) -> Option<String> {
    row.title_id.as_deref().map(str::to_ascii_uppercase).filter(|t| t.len() == 8)
}

/// The selected game's row, Title ID, and its content/save rows as shown.
fn selected_extras(ui: &AppWindow, state: &Shared) -> Option<(GameRow, Vec<ContentView>, Vec<SaveView>)> {
    let st = state.lock().unwrap();
    let row = st.rows.get(*st.view.get(ui.get_selected_index() as usize)?)?.clone();
    let root = content_root_for(&st.settings, game_build(&st.settings, &row)).ok();
    let (content, saves) = game_extras(root.as_deref(), &st, &row);
    Some((row, content, saves))
}

/// Refuse file changes for a game while Xenia is running.
fn blocked_while_running(ui: &AppWindow, state: &Shared) -> bool {
    let running = state.lock().unwrap().running.is_some();
    if running {
        ui.set_status_message("Close the game first".into());
    }
    running
}

fn content_activate(ui: &AppWindow, state: &Shared, index: i32) {
    let Some((_, views, _)) = selected_extras(ui, state) else { return };
    let Some(view) = usize::try_from(index).ok().and_then(|i| views.get(i)).cloned() else { return };
    if let ContentView::FindUpdates(status) = &view {
        if *status != TuStatus::Searching {
            tu_search(ui, state, true);
        }
        return;
    }
    if blocked_while_running(ui, state) {
        return;
    }
    match view {
        ContentView::FindUpdates(_) => {}
        ContentView::Online { update, progress: None, .. } => tu_download(ui, state, update),
        ContentView::Online { .. } => ui.set_status_message("Downloading…".into()),
        ContentView::Installed { item, .. } => {
            let kind = emulator::content::kind_label(item.content_type).to_lowercase();
            ask_confirm(
                ui,
                state,
                format!("Remove {}?", item.name()),
                format!("This deletes the {kind} from Xenia's content folder. Files in your library folders are kept."),
                Confirm::RemoveContent(item),
            );
        }
        ContentView::Found(found) => install_content(ui, state, found.path),
        ContentView::Browse => {
            pick_path(ui, state, "Choose a file to install", Want::File(&[]), |ui, state, file| {
                install_content(ui, state, file);
            });
        }
    }
}

/// Rebuild one game's content rows in place (after a lookup or download
/// step), without rebuilding the whole library view.
fn refresh_game_content(ui: &AppWindow, state: &Shared, game_id: i64) {
    let (pos, entries) = {
        let st = state.lock().unwrap();
        let Some(pos) = st.view.iter().position(|&i| st.rows[i].id == game_id) else { return };
        let row = &st.rows[st.view[pos]];
        let root = content_root_for(&st.settings, game_build(&st.settings, row)).ok();
        let (content, _) = game_extras(root.as_deref(), &st, row);
        (pos, content.iter().map(ContentView::entry).collect::<Vec<_>>())
    };
    let games = ui.get_games();
    if let Some(mut entry) = games.row_data(pos) {
        entry.content = slint::ModelRc::new(slint::VecModel::from(entries));
        games.set_row_data(pos, entry);
    }
}

/// Look up the selected game's title updates on XboxUnity. Without `again`,
/// only when this session has not looked yet (opening the tab).
fn tu_search(ui: &AppWindow, state: &Shared, again: bool) {
    let (row, rt) = {
        let mut st = state.lock().unwrap();
        let Some(row) = st.view.get(ui.get_selected_index() as usize).map(|&i| st.rows[i].clone()) else { return };
        let Some(tid) = row_title_id(&row) else { return };
        let known = st.tu_lookups.get(&tid);
        if matches!(known, Some(TuLookup::Searching)) || (known.is_some() && !again) {
            return;
        }
        st.tu_lookups.insert(tid, TuLookup::Searching);
        (row, st.rt.clone())
    };
    refresh_game_content(ui, state, row.id);
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let tid = row_title_id(&row).unwrap_or_default();
        let media_id = scanner::media_id(Path::new(&row.path));
        let lookup = match xboxunity::fetch(&tid, media_id.as_deref()) {
            Ok(updates) => TuLookup::Done { updates, media_id },
            Err(error) => TuLookup::Failed(error),
        };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            state.lock().unwrap().tu_lookups.insert(tid, lookup);
            refresh_game_content(&ui, &state, row.id);
        });
    });
}

/// Download a title update from XboxUnity, check it, and install it into
/// Xenia's content folder, one at a time.
fn tu_download(ui: &AppWindow, state: &Shared, update: xboxunity::TitleUpdate) {
    let (row, root, rt) = {
        let mut st = state.lock().unwrap();
        if st.tu_download.is_some() {
            drop(st);
            ui.set_status_message("Wait for the current download to finish".into());
            return;
        }
        let Some(row) = st.view.get(ui.get_selected_index() as usize).map(|&i| st.rows[i].clone()) else { return };
        let root = match content_root_for(&st.settings, game_build(&st.settings, &row)) {
            Ok(root) => root,
            Err(e) => {
                drop(st);
                ui.set_status_message(format!("Could not locate Xenia's content folder: {e}").into());
                return;
            }
        };
        st.tu_download = Some((update.tuid.clone(), 0));
        (row, root, st.rt.clone())
    };
    let label = format!("Title Update {}", update.version);
    ui.set_status_message(format!("Downloading {label}…").into());
    refresh_game_content(ui, state, row.id);
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let tid = row_title_id(&row).unwrap_or_default();
        let staging = app_data_dir().join("downloads");
        let mut shown = 0u8;
        let progress = |done: u64, total: u64| {
            let percent = (done.saturating_mul(100) / total.max(1)).min(99) as u8;
            if percent != shown {
                shown = percent;
                let (weak, state, id) = (weak.clone(), Arc::clone(&state), row.id);
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    if let Some((_, p)) = state.lock().unwrap().tu_download.as_mut() {
                        *p = percent;
                    }
                    refresh_game_content(&ui, &state, id);
                });
            }
        };
        let result = xboxunity::download(&update, &tid, &staging, progress).and_then(|file| {
            let installed = emulator::content::install(&root, &file);
            let _ = std::fs::remove_file(&file);
            installed
        });
        let updates = emulator::content::list_installed(&root, &tid)
            .iter()
            .filter(|i| i.content_type == emulator::content::INSTALLER)
            .count();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            state.lock().unwrap().tu_download = None;
            ui.set_status_message(match result {
                Ok(_) if updates > 1 => {
                    format!("{label} installed. Xenia applies only one, so remove the older ones").into()
                }
                Ok(_) => format!("{label} installed").into(),
                Err(e) => format!("Could not install {label}: {e}").into(),
            });
            apply_filter(&ui, &state);
        });
    });
}

// ---------------------------------------------------------------------------
// Achievements (game page tab) and gamerscore (header)
// ---------------------------------------------------------------------------

/// The content folder and the dashboard's own offline profile, if selected:
/// where to look for the profile whose achievements to show.
fn achievement_source(st: &UiState, build: Build) -> Option<(PathBuf, Option<String>)> {
    let root = content_root_for(&st.settings, build).ok()?;
    let preferred = st
        .settings
        .offline_profile
        .as_ref()
        .filter(|profile| st.settings.use_offline_profile && profile.content_root == root)
        .map(|profile| profile.xuid.clone());
    Some((root, preferred))
}

/// Sum of the gamerscore the profile earned, for the header (-1 hides it
/// when no profile has played anything).
fn refresh_gamerscore(ui: &AppWindow, state: &Shared) {
    let (source, rt, choices) = {
        let st = state.lock().unwrap();
        (achievement_source(&st, st.settings.active_build), st.rt.clone(), st.settings.gamerpics.clone())
    };
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let found = source.and_then(|(root, preferred)| {
            let dir = emulator::achievements::find_profile(&root, preferred.as_deref())?;
            let xuid = dir.file_name()?.to_string_lossy().into_owned();
            Some((emulator::profile::profile_gamertag(&root, &xuid), xuid, dir))
        });
        let score = found
            .as_ref()
            .and_then(|(_, _, dir)| emulator::achievements::read_played(dir))
            .map(|played| played.iter().map(|t| t.gamerscore_earned as i32).sum::<i32>())
            .unwrap_or(-1);
        let picture = found.as_ref().map(|(_, xuid, dir)| {
            let choice = choices.get(xuid);
            let loaded = emulator::gamerpic::load(dir, xuid, &app_data_dir(), choice.map(|c| c.sha1.as_str()));
            let (current, name) = gamerpic_label(loaded.as_ref().map(|(_, mine)| *mine), choice);
            (loaded.map(|(img, _)| rgba_pixels(&img)), current, name)
        });
        let profile = found.as_ref().map(|(_, xuid, dir)| (xuid.clone(), dir.clone()));
        let name = found.and_then(|(name, _, _)| name).unwrap_or_else(|| "No profile yet".into());
        let _ = weak.upgrade_in_event_loop(move |ui| {
            state.lock().unwrap().gamerpic_profile = profile;
            ui.set_gamerscore(score);
            ui.set_backup_profile_name(name.into());
            let (pixels, current, name) = picture.unwrap_or((None, -1, "No profile yet".into()));
            ui.set_has_gamerpic(pixels.is_some());
            ui.set_gamerpic(pixels.map(slint::Image::from_rgba8).unwrap_or_default());
            ui.set_gp_current(current);
            ui.set_gamerpic_name(name.into());
        });
    });
}

/// The picker's current tile (gallery index, -2 own picture, -1 none of
/// ours) and the Settings row's text, for a profile whose tile is ours
/// (`Some(true)`), someone else's (`Some(false)`) or missing (None).
fn gamerpic_label(mine: Option<bool>, choice: Option<&crate::config::GamerpicChoice>) -> (i32, String) {
    match (mine, choice) {
        (Some(true), Some(c)) => match c.picture.and_then(|i| emulator::gamerpic::GALLERY.get(i as usize).map(|g| (i, g.0))) {
            Some((i, name)) => (i32::from(i), name.to_string()),
            None => (-2, "Your picture".into()),
        },
        (Some(_), _) => (-1, "Custom".into()),
        (None, _) => (-1, "None".into()),
    }
}

fn rgba_pixels(img: &image::RgbaImage) -> Pixels {
    Pixels::clone_from_slice(img.as_raw(), img.width(), img.height())
}

// ---------------------------------------------------------------------------
// Gamer pictures
// ---------------------------------------------------------------------------

/// Decode the bundled gallery for the picker (once, off the UI thread).
fn load_gamerpic_gallery(ui: &AppWindow, state: &Shared) {
    let rt = state.lock().unwrap().rt.clone();
    let weak = ui.as_weak();
    rt.spawn_blocking(move || {
        let pictures: Vec<(Pixels, &'static str)> = (0..emulator::gamerpic::GALLERY.len())
            .filter_map(|i| Some((rgba_pixels(&emulator::gamerpic::gallery(i)?), emulator::gamerpic::GALLERY[i].0)))
            .collect();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let names: Vec<slint::SharedString> = pictures.iter().map(|(_, n)| (*n).into()).collect();
            let images: Vec<slint::Image> = pictures.into_iter().map(|(p, _)| slint::Image::from_rgba8(p)).collect();
            ui.set_gp_pictures(slint::ModelRc::new(slint::VecModel::from(images)));
            ui.set_gp_names(slint::ModelRc::new(slint::VecModel::from(names)));
        });
    });
}

/// Picker tiles per row (mirrors `cols` in ui/app.slint).
const GP_COLS: i32 = 6;

fn open_gamerpic_picker(ui: &AppWindow, state: &Shared) {
    if blocked_while_running(ui, state) {
        return;
    }
    if state.lock().unwrap().gamerpic_profile.is_none() {
        crate::sound::play(Sfx::Error);
        ui.set_status_message("There is no Xenia profile yet. Create one in Settings first.".into());
        return;
    }
    let own = ui.get_gp_pictures().row_count() as i32;
    ui.set_gp_focus(match ui.get_gp_current() {
        -2 => own,
        i if i >= 0 => i,
        _ => 0,
    });
    ui.set_gp_open(true);
}

/// A picker tile was chosen: a gallery picture, or (the last tile) a
/// picture file from this PC.
fn choose_gamerpic(ui: &AppWindow, state: &Shared, index: i32) {
    let (profile, rt, ours) = {
        let st = state.lock().unwrap();
        let ours = st
            .gamerpic_profile
            .as_ref()
            .and_then(|(xuid, _)| st.settings.gamerpics.get(xuid))
            .map(|c| c.sha1.clone());
        (st.gamerpic_profile.clone(), st.rt.clone(), ours)
    };
    let Some((xuid, dir)) = profile else {
        ui.set_gp_open(false);
        return;
    };
    let gallery = usize::try_from(index).ok().filter(|&i| i < emulator::gamerpic::GALLERY.len());
    let apply = move |ui: &AppWindow, state: &Shared, path: Option<PathBuf>| {
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let picture = match (gallery, path) {
            (Some(i), _) => emulator::gamerpic::gallery(i).ok_or_else(|| "the picture could not be read".to_string()),
            (None, Some(path)) => emulator::gamerpic::from_file(&path),
            (None, None) => return,
        };
        let result = picture.and_then(|img| {
            emulator::gamerpic::set(&dir, &xuid, &img, &app_data_dir(), ours.as_deref()).map(|sha1| (sha1, img))
        });
        let _ = weak.upgrade_in_event_loop(move |ui| match result {
            Ok((sha1, img)) => {
                let picture = gallery.map(|i| i as u8);
                let choice = crate::config::GamerpicChoice { sha1, picture };
                let (current, name) = gamerpic_label(Some(true), Some(&choice));
                {
                    let mut st = state.lock().unwrap();
                    st.settings.gamerpics.insert(xuid, choice);
                    if let Err(e) = st.settings.save(&st.cache) {
                        eprintln!("xenia360: could not save the gamer picture choice: {e}");
                    }
                }
                ui.set_gamerpic(slint::Image::from_rgba8(rgba_pixels(&img)));
                ui.set_has_gamerpic(true);
                ui.set_gp_current(current);
                ui.set_gamerpic_name(name.into());
                ui.set_gp_open(false);
                ui.set_status_message("Gamer picture changed".into());
            }
            Err(e) => {
                crate::sound::play(Sfx::Error);
                ui.set_status_message(format!("Could not change the gamer picture: {e}").into());
            }
        });
    });
    };
    match gallery {
        Some(_) => apply(ui, state, None),
        None => pick_path(
            ui,
            state,
            "Choose a gamer picture",
            Want::File(&["png", "jpg", "jpeg", "bmp", "gif", "webp"]),
            move |ui, state, path| apply(ui, state, Some(path)),
        ),
    }
}

/// "11 Dec 2026" in local time.
fn unlock_date(unix: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_opt(unix, 0)
        .single()
        .map(|t| t.format("%-d %b %Y").to_string())
        .unwrap_or_default()
}

/// One achievement card's text: (name, detail, date).
fn achievement_text(a: &emulator::achievements::Achievement) -> (String, String, String) {
    if a.secret {
        return ("Secret Achievement".into(), "Keep playing to unlock this secret achievement.".into(), String::new());
    }
    let detail = if a.unlocked || a.locked_description.is_empty() { &a.description } else { &a.locked_description };
    (a.name.clone(), detail.clone(), a.unlocked_at.map(unlock_date).unwrap_or_default())
}

/// A decoded achievement card, built on a worker thread.
struct AchievementCard {
    name: String,
    detail: String,
    date: String,
    score: u32,
    unlocked: bool,
    icon: Option<Pixels>,
}

/// Read the selected game's achievements from the profile and show them on
/// the Achievements tab. Icons are decoded on the worker.
fn load_achievements(ui: &AppWindow, state: &Shared) {
    let (row, source, rt) = {
        let st = state.lock().unwrap();
        let Some(row) = st.view.get(ui.get_selected_index() as usize).map(|&i| st.rows[i].clone()) else { return };
        let build = game_build(&st.settings, &row);
        (row, achievement_source(&st, build), st.rt.clone())
    };
    ui.set_achievements(slint::ModelRc::default());
    ui.set_ach_state(0);
    let Some(tid) = row_title_id(&row) else {
        ui.set_ach_state(2);
        return;
    };
    let weak = ui.as_weak();
    rt.spawn_blocking(move || {
        let profile = source.and_then(|(root, preferred)| emulator::achievements::find_profile(&root, preferred.as_deref()));
        let played = profile
            .as_deref()
            .and_then(|dir| emulator::achievements::read_title(dir, &tid))
            .filter(|t| !t.achievements.is_empty());
        // The game's own list (all locked) when the profile has not played
        // it; its icons also fill in unlocked ones the profile lacks.
        let game = library::gameinfo::spa(&tid, Path::new(&row.path));
        let title = played.or_else(|| game.as_ref().map(|g| g.achievements.clone()));
        let cards: Vec<AchievementCard> = title
            .iter()
            .flat_map(|title| {
                let game = game.as_ref();
                title.achievements.iter().map(move |a| {
                    let icon = title
                        .image(a.image_id)
                        .or_else(|| game.and_then(|g| g.achievements.image(a.image_id)))
                        .filter(|_| a.unlocked)
                        .and_then(|png| image::load_from_memory(png).ok())
                        .map(|img| {
                            let rgba = img.into_rgba8();
                            Pixels::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height())
                        });
                    let (name, detail, date) = achievement_text(a);
                    AchievementCard { name, detail, date, score: a.gamerscore, unlocked: a.unlocked, icon }
                })
            })
            .collect();
        let summary = title.as_ref().map(|t| (t.unlocked(), t.achievements.len(), t.gamerscore()));
        let has_profile = profile.is_some();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            // Ignore a late answer for a game that is no longer shown.
            let current = ui.get_details_open()
                && ui.get_details_tab() == ACHIEVEMENTS_TAB
                && ui
                    .get_games()
                    .row_data(ui.get_selected_index() as usize)
                    .is_some_and(|g| g.library_key == row.id.to_string().as_str());
            if !current {
                return;
            }
            let entries: Vec<AchievementEntry> = cards
                .into_iter()
                .map(|card| AchievementEntry {
                    name: card.name.into(),
                    detail: card.detail.into(),
                    date: card.date.into(),
                    score: format!("{} G", card.score).into(),
                    unlocked: card.unlocked,
                    has_icon: card.icon.is_some(),
                    icon: card.icon.map(slint::Image::from_rgba8).unwrap_or_default(),
                })
                .collect();
            match summary {
                Some((unlocked, count, (earned, total))) if count > 0 => {
                    ui.set_ach_unlocked(unlocked as i32);
                    ui.set_ach_count(count as i32);
                    ui.set_ach_score(earned as i32);
                    ui.set_ach_score_total(total as i32);
                    ui.set_ach_state(3);
                }
                _ => ui.set_ach_state(if has_profile { 2 } else { 1 }),
            }
            ui.set_achievements(slint::ModelRc::new(slint::VecModel::from(entries)));
        });
    });
}

/// Copy a package into Xenia's content folder on a worker thread.
fn install_content(ui: &AppWindow, state: &Shared, package: PathBuf) {
    let (root, rt) = {
        let st = state.lock().unwrap();
        (selected_content_root(ui, &st), st.rt.clone())
    };
    let root = match root {
        Ok(root) => root,
        Err(e) => {
            ui.set_status_message(format!("Could not locate Xenia's content folder: {e}").into());
            return;
        }
    };
    let name = package.file_name().unwrap_or_default().to_string_lossy().into_owned();
    ui.set_status_message(format!("Installing {name}…").into());
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let result = emulator::content::install(&root, &package).map(|dest| {
            let info = emulator::content::read_package(&dest);
            let tid = info.as_ref().map(|i| i.title_id.clone()).unwrap_or_default();
            let updates = emulator::content::list_installed(&root, &tid)
                .iter()
                .filter(|i| i.content_type == emulator::content::INSTALLER)
                .count();
            (info, updates)
        });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_status_message(match result {
                Ok((Some(info), updates)) if info.is_title_update() && updates > 1 => {
                    "Title update installed. Xenia applies only one, so remove the older ones".into()
                }
                Ok((info, _)) => format!("{} installed",
                    info.map_or("Content", |i| emulator::content::kind_label(i.content_type))).into(),
                Err(e) => format!("Could not install {name}: {e}").into(),
            });
            apply_filter(&ui, &state);
        });
    });
}

fn save_activate(ui: &AppWindow, state: &Shared, index: i32) {
    let Some((row, _, views)) = selected_extras(ui, state) else { return };
    let Some(view) = usize::try_from(index).ok().and_then(|i| views.get(i)).cloned() else { return };
    if blocked_while_running(ui, state) {
        return;
    }
    let title_id = row.title_id.clone().unwrap_or_default().to_ascii_uppercase();
    match view {
        SaveView::BackupNow => backup_saves(ui, state, title_id, true),
        SaveView::Export => export_saves(ui, state, row),
        SaveView::Import => pick_saves_import(ui, state, row),
        SaveView::Restore(backup) => ask_confirm(
            ui,
            state,
            format!("Restore saves from {}?", backup.label()),
            "Your current saves are backed up first, so you can switch back.".into(),
            Confirm::RestoreSaves { title_id, backup },
        ),
    }
}

/// Back up a title's saves on a worker thread. `report` shows the result
/// (automatic backups after a game closes stay quiet unless they fail).
fn backup_saves(ui: &AppWindow, state: &Shared, title_id: String, report: bool) {
    let (root, rt) = {
        let st = state.lock().unwrap();
        (content_root_for(&st.settings, title_build(&st, &title_id)), st.rt.clone())
    };
    let Ok(root) = root else { return };
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let result = emulator::saves::backup(&root, &backups_root(), &title_id, emulator::saves::now());
        let _ = weak.upgrade_in_event_loop(move |ui| {
            match result {
                Ok(Some(_)) if report => ui.set_status_message("Saves backed up".into()),
                Ok(None) if report => ui.set_status_message("Saves are unchanged since the last backup".into()),
                Ok(_) => {}
                Err(e) => ui.set_status_message(format!("Save backup failed: {e}").into()),
            }
            apply_filter(&ui, &state);
        });
    });
}

/// Settings row text for the Steam shortcut (read on a worker thread).
fn refresh_steam_status(ui: &AppWindow, state: &Shared) {
    let rt = state.lock().unwrap().rt.clone();
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        use crate::steam::Status;
        let text = match crate::steam::status() {
            None => "Steam not found",
            Some(Err(_)) => "Unavailable",
            Some(Ok(Status::NotAdded)) => "Add",
            Some(Ok(Status::Added { artwork: false, .. })) => "Add artwork",
            Some(Ok(Status::Added { artwork: true, .. })) => "In Steam",
        };
        let games = crate::steam::games_in_steam();
        let changed = std::mem::replace(&mut *STEAM_GAMES.lock().unwrap(), games.clone()) != games;
        let state = Arc::clone(&state);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_steam_status(text.into());
            // The game pages' Steam rows follow.
            if changed {
                apply_filter(&ui, &state);
            }
        });
    });
}

/// Settings row 20: add Xenia360 to Steam, or offer to remove it. With Steam
/// closed this edits its shortcut file; with Steam running it uses Steam's own
/// client when remote debugging is on (see steam/).
fn steam_shortcut(ui: &AppWindow, state: &Shared) {
    if crate::steam::steam_root().is_none() {
        ui.set_status_message("Steam isn't installed for this user".into());
        return;
    }
    // Artwork alone doesn't touch the shortcut list, so Steam may be running.
    if let Some(Ok(crate::steam::Status::Added { appid, artwork: false })) = crate::steam::status() {
        steam_artwork(ui, state, appid);
        return;
    }
    match crate::steam::status() {
        Some(Ok(crate::steam::Status::Added { .. })) => ask_confirm(
            ui,
            state,
            "Remove Xenia360 from Steam?".into(),
            "Steam's shortcut list is backed up first.".into(),
            Confirm::RemoveSteamShortcut,
        ),
        Some(Err(e)) => ui.set_status_message(format!("Steam shortcut: {e}").into()),
        _ => steam_edit(ui, state, true),
    }
}

/// Armada OS runs a game's Steam launch options through this wrapper, which
/// applies the per-game settings its plugins (Vela, performance profiles) add.
const ARMADA_GAME_LAUNCH: &str = "/usr/libexec/armada/armada-game-launch";

/// The program a Steam shortcut starts: inside an AppImage the running binary
/// sits in a temporary mount, so it names the AppImage itself.
fn steam_exe() -> Result<PathBuf, String> {
    match std::env::var_os("APPIMAGE") {
        Some(appimage) => Ok(PathBuf::from(appimage)),
        None => std::env::current_exe().map_err(|e| format!("Could not locate Xenia360: {e}")),
    }
}

/// Games Xenia360 has added to Steam, by path (read on a worker thread).
static STEAM_GAMES: std::sync::LazyLock<Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);

/// What adding told: where it went and what didn't go.
fn added_message(what: &str, added: &crate::steam::Added) -> String {
    let verb = if added.replaced { "updated in" } else { "added to" };
    let when = if added.live { "It's in your library now" } else { "Start Steam to find it in your library" };
    let art = added.artwork_error.as_ref().map(|e| format!(" (artwork not added: {e})")).unwrap_or_default();
    format!("{what} {verb} Steam. {when}.{art}")
}

/// Steam is running without remote debugging: say how to allow shortcuts, and
/// make the one change that does (the marker Steam reads at its start).
fn steam_needs_debugging(ui: &AppWindow, state: &Shared) {
    let Some(root) = crate::steam::steam_root() else { return };
    if crate::steam::live::debugging_enabled(&root) {
        ui.set_status_message("Restart Steam to allow shortcuts while it runs, or close it and try again".into());
        return;
    }
    ask_confirm(
        ui,
        state,
        "Allow shortcuts while Steam runs?".into(),
        "Steam needs a restart once for this. Or close Steam and try again.".into(),
        Confirm::AllowSteamDebugging,
    );
}

fn steam_edit(ui: &AppWindow, state: &Shared, add: bool) {
    use crate::steam::{self, Artwork, Registry, Spec};
    let rt = state.lock().unwrap().rt.clone();
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let result = (|| -> Result<String, steam::Error> {
            let exe = steam_exe()?;
            let icon = steam_icon();
            let spec = Spec::dashboard(&exe, icon.as_deref());
            let mut registry = Registry::load();
            if add {
                let added = steam::add(&spec, &Artwork::dashboard(), None)?;
                if added.live {
                    registry.insert(steam::DASHBOARD_KEY, added.appid, &spec.launch_options);
                    let _ = registry.save();
                }
                Ok(added_message("Xenia360", &added))
            } else {
                steam::remove_spec(&spec, &Artwork::dashboard(), registry.appid(steam::DASHBOARD_KEY))?;
                registry.remove(steam::DASHBOARD_KEY);
                let _ = registry.save();
                Ok("Removed from Steam".into())
            }
        })();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            match result {
                Ok(message) => ui.set_status_message(message.into()),
                Err(steam::Error::NeedsDebugging) => steam_needs_debugging(&ui, &state),
                Err(e) => ui.set_status_message(e.to_string().into()),
            }
            refresh_steam_status(&ui, &state);
        });
    });
}

/// The Steam row of a game's Game settings tab: add the game to Steam as its
/// own shortcut, or offer to remove it.
fn steam_game(ui: &AppWindow, state: &Shared, view_index: usize) {
    let (row, in_steam) = {
        let st = state.lock().unwrap();
        let Some(&at) = st.view.get(view_index) else { return };
        let row = st.rows[at].clone();
        let in_steam = STEAM_GAMES.lock().unwrap().contains(&row.path);
        (row, in_steam)
    };
    if crate::steam::steam_root().is_none() {
        ui.set_status_message("Steam isn't installed for this user".into());
        return;
    }
    if in_steam {
        ask_confirm(
            ui,
            state,
            format!("Remove {} from Steam?", display_title(&row)),
            "Its Steam settings go with it. Steam's shortcut list is backed up first.".into(),
            Confirm::RemoveSteamGame { path: row.path.clone() },
        );
        return;
    }
    steam_game_edit(ui, state, row, true);
}

/// The shortcut for one game: Steam starts Xenia360 with `--launch`.
fn game_spec(row: &GameRow) -> Result<crate::steam::Spec, String> {
    let exe = steam_exe()?;
    let icon = steam_icon();
    let wrapper = cfg!(target_os = "linux").then(|| Path::new(ARMADA_GAME_LAUNCH).is_file()).unwrap_or(false);
    Ok(crate::steam::Spec::game(
        &display_title(row),
        &exe,
        icon.as_deref(),
        Path::new(&row.path),
        wrapper.then_some(ARMADA_GAME_LAUNCH),
    ))
}

fn steam_game_edit(ui: &AppWindow, state: &Shared, row: GameRow, add: bool) {
    use crate::steam::{self, Artwork, Registry};
    let rt = state.lock().unwrap().rt.clone();
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    let title = display_title(&row);
    let sgdb_key = crate::steam::grid::key(state.lock().unwrap().settings.steamgriddb_key.as_deref());
    ui.set_status_message(if add { format!("Adding {title} to Steam…") } else { format!("Removing {title} from Steam…") }.into());
    rt.spawn_blocking(move || {
        let result = (|| -> Result<String, steam::Error> {
            let spec = game_spec(&row)?;
            let mut art = Artwork::game(row.cover_path.as_deref().map(Path::new), row.background_path.as_deref().map(Path::new));
            let mut registry = Registry::load();
            if add {
                // A wide capsule with the game's name, when SteamGridDB has one.
                if let Some(key) = &sgdb_key
                    && let Ok(Some(capsule)) = steam::grid::wide_capsule(key, &title)
                {
                    steam::grid::remember(&row.path, &capsule);
                    art.banner = Some(capsule);
                }
                let added = steam::add(&spec, &art, None)?;
                registry.insert(&row.path, added.appid, &spec.launch_options);
                registry.save()?;
                Ok(added_message(&title, &added))
            } else {
                if let Some(capsule) = steam::grid::recall(&row.path) {
                    art.banner = Some(capsule);
                }
                steam::remove_spec(&spec, &art, registry.appid(&row.path))?;
                steam::grid::forget(&row.path);
                registry.remove(&row.path);
                registry.save()?;
                Ok(format!("{title} removed from Steam"))
            }
        })();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            match result {
                Ok(message) => ui.set_status_message(message.into()),
                Err(steam::Error::NeedsDebugging) => steam_needs_debugging(&ui, &state),
                Err(e) => ui.set_status_message(e.to_string().into()),
            }
            refresh_steam_status(&ui, &state);
        });
    });
}

/// Give an existing shortcut Xenia360's library artwork.
fn steam_artwork(ui: &AppWindow, state: &Shared, appid: u32) {
    let rt = state.lock().unwrap().rt.clone();
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let result = crate::steam::steam_root()
            .ok_or_else(|| "Steam isn't installed for this user".to_string())
            .and_then(|steam| crate::steam::account_dir(&steam))
            .and_then(|account| crate::steam::write_artwork(&account, appid));
        let running = crate::steam::steam_running();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_status_message(match result {
                Ok(_) if running => "Artwork added. Restart Steam to see it in your library".into(),
                Ok(_) => "Artwork added to Xenia360's Steam shortcut".into(),
                Err(e) => format!("Could not add the artwork: {e}").into(),
            });
            refresh_steam_status(&ui, &state);
        });
    });
}

/// The PNG icon the Linux package installs (Steam doesn't show SVG icons);
/// on Windows Steam takes the icon from the executable.
fn steam_icon() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(data.join("icons/hicolor/256x256/apps/xenia360.png")).filter(|p| p.is_file())
}

fn run_confirmed(ui: &AppWindow, state: &Shared, action: Confirm) {
    match action {
        Confirm::RemoveSteamShortcut => {
            steam_edit(ui, state, false);
            return;
        }
        Confirm::RemoveSteamGame { path, .. } => {
            let row = {
                let st = state.lock().unwrap();
                st.rows.iter().find(|r| r.path == path).cloned()
            };
            if let Some(row) = row {
                steam_game_edit(ui, state, row, false);
            }
            return;
        }
        Confirm::AllowSteamDebugging => {
            ui.set_status_message(
                match crate::steam::steam_root().ok_or_else(|| "Steam isn't installed for this user".to_string()).and_then(|root| crate::steam::live::enable_debugging(&root)) {
                    Ok(_) => "Allowed. Restart Steam, then add the shortcut again".to_string(),
                    Err(e) => e,
                }
                .into(),
            );
            return;
        }
        _ => {}
    }
    if blocked_while_running(ui, state) {
        return;
    }
    let (root, rt) = {
        let st = state.lock().unwrap();
        // Save actions use their game's emulator; the rest the global one.
        let build = match &action {
            Confirm::RestoreSaves { title_id, .. } | Confirm::ImportSaves { title_id, .. } => title_build(&st, title_id),
            _ => st.settings.active_build,
        };
        (content_root_for(&st.settings, build), st.rt.clone())
    };
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    match action {
        // Handled above, before the running-game check.
        Confirm::RemoveSteamShortcut | Confirm::RemoveSteamGame { .. } | Confirm::AllowSteamDebugging => {}
        Confirm::UpdateXenia360(rel) => update::install(ui, &state, rel),
        Confirm::RemoveContent(item) => {
            let name = item.name();
            rt.spawn_blocking(move || {
                let result = emulator::content::remove(&item);
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_status_message(match result {
                        Ok(()) => format!("{name} removed").into(),
                        Err(e) => e.into(),
                    });
                    apply_filter(&ui, &state);
                });
            });
        }
        Confirm::RestoreSaves { title_id, backup } => {
            let Ok(root) = root else {
                ui.set_status_message("Could not locate Xenia's content folder".into());
                return;
            };
            ui.set_status_message("Restoring saves…".into());
            rt.spawn_blocking(move || {
                let result = emulator::saves::restore(&root, &backups_root(), &title_id, &backup, emulator::saves::now());
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_status_message(match result {
                        Ok(_) => format!("Saves restored from {}", backup.label()).into(),
                        Err(e) => format!("Could not restore saves: {e}").into(),
                    });
                    apply_filter(&ui, &state);
                });
            });
        }
        Confirm::ImportSaves { title_id, path } => {
            let Ok(root) = root else {
                ui.set_status_message("Could not locate Xenia's content folder".into());
                return;
            };
            ui.set_status_message("Importing saves…".into());
            rt.spawn_blocking(move || {
                let result = emulator::archive::import_saves(&root, &backups_root(), &title_id, &path);
                let missing = result
                    .as_ref()
                    .is_ok_and(|(info, _)| info.xuids.iter().any(|x| emulator::profile::profile_gamertag(&root, x).is_none()));
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_status_message(match result {
                        Ok(_) if missing => {
                            "Saves imported. They belong to a profile that isn't on this PC yet: import it in Settings".into()
                        }
                        Ok(_) => "Saves imported. The previous ones are in the backups below".into(),
                        Err(e) => format!("Could not import saves: {e}").into(),
                    });
                    apply_filter(&ui, &state);
                });
            });
        }
        Confirm::ReplaceProfile(path) => import_profile_run(&ui, &state, path, true),
    }
}

// ---------------------------------------------------------------------------
// Profile and save export / import (zip archives, see emulator::archive)
// ---------------------------------------------------------------------------

fn today() -> chrono::NaiveDate {
    chrono::Local::now().date_naive()
}

/// Game page Saves tab: write the game's saves to a zip in a chosen folder.
fn export_saves(ui: &AppWindow, state: &Shared, row: GameRow) {
    let (root, rt) = {
        let st = state.lock().unwrap();
        (content_root_for(&st.settings, game_build(&st.settings, &row)), st.rt.clone())
    };
    let Ok(root) = root else { return };
    let Some(tid) = row_title_id(&row) else { return };
    let title = row.title.clone().unwrap_or_else(|| tid.clone());
    pick_path(ui, state, "Export saves to", Want::Folder, move |ui, _, folder| {
        let weak = ui.as_weak();
        rt.spawn_blocking(move || {
            let dest = emulator::archive::free_path(&folder, &emulator::archive::export_name(&title, "saves", today()));
            let result = emulator::archive::export_saves(&root, &tid, &dest);
            let name = dest.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_status_message(match result {
                    Ok(info) => format!("Saves exported to {name} ({} files)", info.files).into(),
                    Err(e) => format!("Could not export saves: {e}").into(),
                });
            });
        });
    });
}

/// Game page Saves tab: choose an exported zip, check it, then ask.
fn pick_saves_import(ui: &AppWindow, state: &Shared, row: GameRow) {
    let rt = state.lock().unwrap().rt.clone();
    let Some(tid) = row_title_id(&row) else { return };
    let title = row.title.clone().unwrap_or_else(|| tid.clone());
    pick_path(ui, state, "Import saves", Want::File(&["zip"]), move |ui, state, path| {
        let weak = ui.as_weak();
        let state = Arc::clone(state);
        rt.spawn_blocking(move || {
            let checked = emulator::archive::inspect_saves(&path, &tid);
            let _ = weak.upgrade_in_event_loop(move |ui| match checked {
                Ok(info) => {
                    let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    ask_confirm(
                        &ui,
                        &state,
                        format!("Import saves for {title}?"),
                        format!(
                            "{} files from {file} replace this game's saves. The current ones are backed up first, so you can restore them.",
                            info.files
                        ),
                        Confirm::ImportSaves { title_id: tid, path },
                    );
                }
                Err(e) => ui.set_status_message(format!("Could not import saves: {e}").into()),
            });
        });
    });
}

/// Settings row 21: back up the profile Xenia plays with to a zip.
fn export_profile(ui: &AppWindow, state: &Shared) {
    if blocked_while_running(ui, state) {
        return;
    }
    let (source, rt) = {
        let st = state.lock().unwrap();
        (achievement_source(&st, st.settings.active_build), st.rt.clone())
    };
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    let rt_export = rt.clone();
    rt.spawn_blocking(move || {
        let found = source.and_then(|(root, preferred)| {
            let dir = emulator::achievements::find_profile(&root, preferred.as_deref())?;
            let xuid = dir.file_name()?.to_string_lossy().into_owned();
            let gamertag = emulator::profile::profile_gamertag(&root, &xuid).unwrap_or_else(|| xuid.clone());
            Some((root, xuid, gamertag))
        });
        let Some((root, xuid, gamertag)) = found else {
            let _ = weak.upgrade_in_event_loop(|ui| {
                ui.set_status_message("There is no Xenia profile to back up yet".into());
            });
            return;
        };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            pick_path(&ui, &state, "Back up profile to", Want::Folder, move |ui, _, folder| {
                let weak = ui.as_weak();
                rt_export.spawn_blocking(move || {
                    let dest = emulator::archive::free_path(&folder, &emulator::archive::export_name(&gamertag, "profile", today()));
                    let result = emulator::archive::export_profile(&root, &xuid, &dest);
                    let name = dest.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        ui.set_status_message(match result {
                            Ok(info) => format!("{gamertag} backed up to {name} ({} files)", info.files).into(),
                            Err(e) => format!("Could not back up the profile: {e}").into(),
                        });
                    });
                });
            });
        });
    });
}

/// Settings row 22: choose a profile zip, check it, ask before replacing.
fn pick_profile_import(ui: &AppWindow, state: &Shared) {
    if blocked_while_running(ui, state) {
        return;
    }
    let (root, rt) = {
        let st = state.lock().unwrap();
        (content_root(&st.settings), st.rt.clone())
    };
    let root = match root {
        Ok(root) => root,
        Err(e) => {
            ui.set_status_message(format!("Could not locate Xenia's content folder: {e}").into());
            return;
        }
    };
    pick_path(ui, state, "Import profile", Want::File(&["zip"]), move |ui, state, path| {
        let weak = ui.as_weak();
        let state = Arc::clone(state);
        rt.spawn_blocking(move || {
            let checked = emulator::archive::inspect_profile(&path);
            let _ = weak.upgrade_in_event_loop(move |ui| match checked {
                Ok(profile) if root.join(&profile.xuid).exists() => {
                    let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    ask_confirm(
                        &ui,
                        &state,
                        format!("Replace {}?", profile.gamertag),
                        format!(
                            "{} is already on this PC. Its current files are copied to Xenia360's backups, then replaced by the ones in {file}.",
                            profile.gamertag
                        ),
                        Confirm::ReplaceProfile(path),
                    );
                }
                Ok(_) => import_profile_run(&ui, &state, path, false),
                Err(e) => ui.set_status_message(format!("Could not import the profile: {e}").into()),
            });
        });
    });
}

/// Import a checked profile zip and sign it in as Player 1.
fn import_profile_run(ui: &AppWindow, state: &Shared, path: PathBuf, replace: bool) {
    let (root, rt) = {
        let st = state.lock().unwrap();
        (content_root(&st.settings), st.rt.clone())
    };
    let Ok(root) = root else { return };
    ui.set_status_message("Importing profile…".into());
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let result = emulator::archive::inspect_profile(&path).and_then(|checked| {
            let backup = app_data_dir()
                .join("profile-backups")
                .join(format!("{}-{}", checked.xuid, emulator::saves::now().format("%Y%m%d-%H%M%S")));
            emulator::archive::import_profile(&root, &path, replace.then_some(backup.as_path()))
        });
        let _ = weak.upgrade_in_event_loop(move |ui| match result {
            Ok(profile) => {
                let mut st = state.lock().unwrap();
                st.settings.offline_profile = Some(emulator::profile::OfflineProfile {
                    name: profile.gamertag.clone(),
                    xuid: profile.xuid.clone(),
                    content_root: root,
                });
                st.settings.use_offline_profile = true;
                let saved = st.settings.save(&st.cache);
                sync_build_settings(&ui, &st.settings);
                drop(st);
                refresh_gamerscore(&ui, &state);
                apply_filter(&ui, &state);
                ui.set_status_message(match saved {
                    Ok(()) => format!("{} imported and signed in as Player 1", profile.gamertag).into(),
                    Err(e) => format!("{} imported. Could not save the selection: {e}", profile.gamertag).into(),
                });
            }
            Err(e) => ui.set_status_message(format!("Could not import the profile: {e}").into()),
        });
    });
}

/// Click on a settings row: first click selects it (focus ring), clicking the
/// focused row again activates it (cycle the override / toggle the patch).
/// Matches the carousel's click semantics and the user's "click, then Enter"
/// flow.
fn row_clicked(ui: &AppWindow, state: &Shared, idx: i32) {
    if ui.get_details_focus() == idx {
        // PLAY/FAVORITE/ARTWORK/BACK have their own click handlers.
        if idx >= 3 {
            details_activate(ui, state, idx);
        }
    } else {
        ui.set_details_focus(idx);
    }
}

/// Read the target hashes of catalog `names` on a worker thread, then
/// refresh the library so files for other game versions drop out. A file
/// that can't be read stays listed (and isn't retried this session).
fn fetch_catalog_hashes(
    ui: &AppWindow,
    state: &Shared,
    rt: &tokio::runtime::Handle,
    patches: Vec<emulator::patches::CommunityPatch>,
) {
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn(async move {
        let fetched = tokio::task::spawn_blocking(move || {
            patches
                .into_iter()
                .filter_map(|patch| match emulator::patches::fetch_hashes(&patch) {
                    Ok(hashes) => Some((patch.name, hashes)),
                    Err(e) => {
                        eprintln!("xenia360: could not read catalog patch {}: {e}", patch.name);
                        None
                    }
                })
                .collect::<Vec<_>>()
        })
        .await;
        let Ok(fetched) = fetched else { return };
        if fetched.is_empty() {
            return;
        }
        state.lock().unwrap().catalog_hashes.extend(fetched);
        let _ = weak.upgrade_in_event_loop(move |ui| apply_filter(&ui, &state));
    });
}

/// Activate the focused game's patch row `index`: flip one option's
/// `is_enabled` (only that value changes on disk; a legacy file beside the
/// exe is copied into the folder Xenia loads), explain an unreadable file, or
/// download a catalog file so its options can be chosen.
fn patch_toggle(ui: &AppWindow, state: &Shared, index: i32) {
    let (view, patch_dir) = {
        let st = state.lock().unwrap();
        let idx = ui.get_selected_index() as usize;
        let Some(&row) = st.view.get(idx) else { return };
        let game = &st.rows[row];
        let tid = game.title_id.clone().unwrap_or_default().to_uppercase();
        let (list, _) = unified_patches(&st.patch_sources(), &tid, &game.module_hashes);
        match usize::try_from(index).ok().and_then(|i| list.get(i)) {
            None => return,
            Some(v) => (v.clone(), st.patch_dir.clone()),
        }
    };
    let Some(patch_dir) = patch_dir else {
        ui.set_status_message("Could not locate Xenia's patch folder".into());
        return;
    };
    match view {
        PatchView::Option { path, file, option, .. } => {
            let label = view_name(&option);
            match emulator::patches::toggle(&path, &patch_dir.join(&file), &option) {
                Ok(()) => {
                    let now = if option.enabled { "disabled" } else { "enabled" };
                    ui.set_status_message(format!("{label} {now}").into());
                }
                Err(e) => ui.set_status_message(format!("Could not update {label}: {e}").into()),
            }
            apply_filter(ui, state);
        }
        PatchView::Unreadable { file, error } => {
            ui.set_status_message(format!("Xenia can't read {file}: {error}").into());
        }
        PatchView::Catalog { patch } => {
            // Catalog file not installed: download it on a worker thread into
            // the folder Xenia loads. Every option arrives disabled, as
            // shipped, and is then listed for the player to choose.
            let weak_d = ui.as_weak();
            let state_d = Arc::clone(state);
            let rt = { state.lock().unwrap().rt.clone() };
            ui.set_status_message(format!("Downloading {}…", patch_file_label(&patch.name)).into());
            rt.spawn(async move {
                let res = tokio::task::spawn_blocking(move || {
                    emulator::patches::download(&patch_dir, &patch)
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
                // Slint's Weak only upgrades on the event-loop thread —
                // hand the result back there (upgrade_in_event_loop).
                let _ = weak_d.upgrade_in_event_loop(move |ui| {
                    ui.set_status_message(match res {
                        Ok(_) => "Patch downloaded. Choose the options to enable.".into(),
                        Err(e) => format!("Patch download failed: {e}").into(),
                    });
                    apply_filter(&ui, &state_d);
                });
            });
        }
    }
}

fn view_name(option: &emulator::patches::PatchOption) -> String {
    if option.name.trim().is_empty() {
        format!("Option {}", option.index + 1)
    } else {
        option.name.clone()
    }
}

/// Cycle a GLOBAL Xenia override row (0 fullscreen, 1 vsync, 2 gpu,
/// 3 audio, 4 frame limit, 5 discord), persisted in the app settings and
/// applied as launch defaults.
/// The settings on Xenia settings tab `tab` (a Category, in setting_order).
/// The settings on tab `tab`. Options `build` lacks come after the rest.
fn xs_ids(tab: i32, advanced: bool, build: Build) -> Vec<emulator::config::SettingId> {
    let Some(cat) = xs_tabs(advanced).get(tab.max(0) as usize).copied() else {
        return Vec::new();
    };
    let mut ids: Vec<emulator::config::SettingId> = emulator::config::setting_order()
        .into_iter()
        .filter(|id| advanced || !matches!(id, emulator::config::SettingId::Option(_)))
        .filter(|id| emulator::config::setting_info(*id).category == cat)
        .collect();
    ids.sort_by_key(|id| {
        matches!(id, emulator::config::SettingId::Option(_))
            && emulator::config::setting_info(*id).support.missing_note(build).is_some()
    });
    ids
}

/// The page's tabs: Advanced only while Advanced settings is on.
fn xs_tabs(advanced: bool) -> Vec<emulator::config::Category> {
    emulator::config::Category::ALL
        .into_iter()
        .filter(|c| advanced || *c != emulator::config::Category::Advanced)
        .collect()
}

/// What the Xenia settings page edits: the settings for every game, or one
/// game's own.
struct XsScope {
    ovr: emulator::config::GameOverrides,
    build: Build,
    /// The settings for every game, when the page edits one game's.
    global: Option<emulator::config::GameOverrides>,
    /// The game's row id and title.
    game: Option<(i64, String)>,
}

fn xs_scope(st: &UiState) -> XsScope {
    let global = emulator::config::GameOverrides::from_json(Some(st.settings.global_overrides.as_str()));
    if let Some(id) = st.xs_game
        && let Some(row) = st.rows.iter().find(|r| r.id == id)
    {
        return XsScope {
            ovr: emulator::config::GameOverrides::from_json(row.overrides.as_deref()),
            build: game_build(&st.settings, row),
            global: Some(global),
            game: Some((id, display_title(row))),
        };
    }
    XsScope { ovr: global, build: st.settings.active_build, global: None, game: None }
}

/// Store `ovr` where `scope` came from.
fn xs_save(st: &mut UiState, scope: &XsScope, ovr: &emulator::config::GameOverrides) -> Result<(), String> {
    match &scope.game {
        Some((id, _)) => st.cache.set_overrides(*id, &ovr.to_json()).map_err(|e| e.to_string()),
        None => {
            st.settings.global_overrides = ovr.to_json();
            st.settings.save(&st.cache).map_err(|e| e.to_string())
        }
    }
}

/// Refill the Xenia settings page rows and the Settings row's count.
fn refresh_xs(ui: &AppWindow, state: &Shared) {
    let (scope, advanced) = {
        let mut st = state.lock().unwrap();
        // The game may be gone after a rescan.
        if st.xs_game.is_some_and(|id| !st.rows.iter().any(|r| r.id == id)) {
            st.xs_game = None;
        }
        (xs_scope(&st), st.settings.xenia_advanced)
    };
    let tabs = xs_tabs(advanced);
    if ui.get_xs_tab() >= tabs.len() as i32 {
        ui.set_xs_tab(tabs.len() as i32 - 1);
    }
    let names: Vec<slint::SharedString> = tabs.iter().map(|c| c.label().into()).collect();
    ui.set_xs_tab_names(slint::ModelRc::new(slint::VecModel::from(names)));
    ui.set_xs_advanced(advanced);
    let rows: Vec<PatchEntry> = xs_ids(ui.get_xs_tab(), advanced, scope.build)
        .into_iter()
        .map(|id| setting_row(&scope.ovr, scope.global.as_ref(), scope.build, id))
        .collect();
    let len = rows.len() as i32;
    ui.set_xs_rows(slint::ModelRc::new(slint::VecModel::from(rows)));
    if ui.get_xs_open() && ui.get_xs_focus() >= len {
        ui.set_xs_focus((len - 1).max(0));
    }
    let changed = scope.ovr.set_count();
    let total = emulator::config::setting_order()
        .into_iter()
        .filter(|id| advanced || !matches!(id, emulator::config::SettingId::Option(_)))
        .count();
    // Advanced values still apply while the list is hidden; say so.
    let hidden_set = if advanced {
        String::new()
    } else {
        match scope.ovr.options.keys().filter(|k| !emulator::xenia_options::hidden(k)).count() {
            0 => String::new(),
            n => format!(" · {n} advanced set (Y shows them)"),
        }
    };
    ui.set_xs_build(scope.build.label().to_uppercase().into());
    match &scope.game {
        Some((_, title)) => {
            ui.set_xs_heading(title.as_str().into());
            ui.set_xs_lead(
                "Settings for this game only. Default follows your Xenia settings. Changes apply the next time it starts."
                    .into(),
            );
            ui.set_xs_summary(
                format!("{changed} of {total} set for this game · Default follows your Xenia settings{hidden_set}")
                    .into(),
            );
        }
        None => {
            let global_changed = changed;
            ui.set_xs_count(if global_changed == 0 {
                "All default".into()
            } else {
                format!("{global_changed} changed").into()
            });
            ui.set_xs_heading("Xenia settings".into());
            ui.set_xs_lead(
                "Defaults for every game. A game's own settings win. Changes apply the next time a game starts."
                    .into(),
            );
            ui.set_xs_summary(
                format!(
                    "{changed} of {total} set here · Default leaves {}'s own config in charge{hidden_set}",
                    scope.build.label()
                )
                .into(),
            );
        }
    }
}

/// Open the Xenia settings page for every game (`game` None) or for one
/// game (its row id).
fn xs_open(ui: &AppWindow, state: &Shared, game: Option<i64>) {
    state.lock().unwrap().xs_game = game;
    ui.set_xs_tab(0);
    ui.set_xs_focus(0);
    refresh_xs(ui, state);
    ui.set_xs_open(true);
}

fn xs_close(ui: &AppWindow, state: &Shared) {
    ui.set_xs_open(false);
    let was_game = state.lock().unwrap().xs_game.take().is_some();
    if was_game {
        // Back on the game page: its Game settings rows show the changes.
        refresh_library(ui, state);
    } else {
        refresh_xs(ui, state);
    }
}

fn xs_switch_tab(ui: &AppWindow, state: &Shared, tab: i32) {
    let tab = tab.clamp(0, ui.get_xs_tab_names().row_count() as i32 - 1);
    if tab != ui.get_xs_tab() {
        ui.set_xs_tab(tab);
        ui.set_xs_focus(0);
        refresh_xs(ui, state);
    }
}

/// Step (or with `reset`, clear) setting `index` of the open tab, then
/// refresh the page and the game rows. An option that takes a typed value
/// opens the value entry instead.
fn xs_change(ui: &AppWindow, state: &Shared, index: i32, reset: bool) {
    let (advanced, build) = {
        let st = state.lock().unwrap();
        (st.settings.xenia_advanced, xs_scope(&st).build)
    };
    let Some(id) = xs_ids(ui.get_xs_tab(), advanced, build).get(index.max(0) as usize).copied() else { return };
    let result = {
        let mut st = state.lock().unwrap();
        let scope = xs_scope(&st);
        let build = scope.build;
        if !reset && let Some(note) = emulator::config::setting_info(id).support.missing_note(build) {
            drop(st);
            ui.set_status_message(format!("{note}: {} doesn't have this setting", build.label()).into());
            return;
        }
        if !reset
            && let emulator::config::SettingId::Option(i) = id
            && !emulator::xenia_options::OPTIONS[i].shown(build).cycles()
        {
            st.value_edit = Some(i);
            let current = scope.ovr.options.get(emulator::xenia_options::OPTIONS[i].key).cloned();
            drop(st);
            value_open(ui, i, build, current);
            return;
        }
        let mut ovr = scope.ovr.clone();
        if reset {
            ovr.reset_setting(id);
        } else {
            ovr.cycle_setting(id, build);
        }
        xs_save(&mut st, &scope, &ovr).map(|()| scope.game.is_some())
    };
    xs_after_save(ui, state, result);
}

/// Advanced settings (Y on the page): show or hide every other Xenia
/// option, on the page and as a row on game pages.
fn xs_toggle_advanced(ui: &AppWindow, state: &Shared) {
    let on = {
        let mut st = state.lock().unwrap();
        st.settings.xenia_advanced = !st.settings.xenia_advanced;
        if let Err(e) = st.settings.save(&st.cache) {
            eprintln!("xenia360: settings save failed: {e}");
        }
        st.settings.xenia_advanced
    };
    ui.set_xs_focus(0);
    // Game pages gain or lose their Advanced settings row.
    apply_filter(ui, state);
    ui.set_status_message(
        if on { "Advanced settings on: every Xenia option is listed" } else { "Advanced settings off" }.into(),
    );
}

/// Refresh after a change to the page's settings (game rows show the
/// values in their help line; a game's settings live in the library rows).
fn xs_after_save(ui: &AppWindow, state: &Shared, result: Result<bool, String>) {
    match result {
        Ok(true) => refresh_library(ui, state),
        Ok(false) => apply_filter(ui, state),
        Err(e) => {
            eprintln!("xenia360: settings save failed: {e}");
            ui.set_status_message("Could not save the setting".into());
        }
    }
}

/// Ask for a value for option `i` with the on-screen keyboard.
fn value_open(ui: &AppWindow, i: usize, build: Build, current: Option<String>) {
    let o = &emulator::xenia_options::OPTIONS[i];
    let def = o.shown(build);
    let default = def.default.filter(|d| !d.is_empty());
    ui.set_value_title(o.label().into());
    ui.set_value_text(current.as_deref().or(default).unwrap_or_default().into());
    ui.set_value_message(value_hint(i, build).into());
    ui.set_value_open(true);
}

/// The line under the value field: what to enter and Xenia's default.
fn value_hint(i: usize, build: Build) -> String {
    use emulator::xenia_options::Kind;
    let o = &emulator::xenia_options::OPTIONS[i];
    let def = o.shown(build);
    let what = match def.kind {
        Kind::Int | Kind::Int64 => "A whole number",
        Kind::Uint | Kind::Uint64 => "A whole number, 0 or more",
        Kind::Float => "A number, such as 1.5",
        Kind::Text => "Text",
        Kind::Path => "A file or folder path",
        Kind::Bool => "On or Off",
    };
    match def.default.filter(|d| !d.is_empty()) {
        Some(d) => format!("{what} · {} · Xenia's default: {d}", o.key),
        None => format!("{what} · {}", o.key),
    }
}

/// Save the typed value (DONE / Enter); a value Xenia rejects keeps the
/// entry open with the reason.
fn value_submit(ui: &AppWindow, state: &Shared) {
    if !ui.get_value_open() {
        return;
    }
    let text = ui.get_value_text().to_string();
    if state.lock().unwrap().key_edit {
        save_steamgriddb_key(ui, state, &text);
        return;
    }
    let result = {
        let mut st = state.lock().unwrap();
        let Some(i) = st.value_edit else {
            drop(st);
            ui.set_value_open(false);
            return;
        };
        let scope = xs_scope(&st);
        let mut ovr = scope.ovr.clone();
        if let Err(message) = ovr.set_option(i, &text, scope.build) {
            drop(st);
            crate::sound::play(Sfx::Error);
            ui.set_value_message(message.into());
            return;
        }
        st.value_edit = None;
        xs_save(&mut st, &scope, &ovr).map(|()| scope.game.is_some())
    };
    ui.set_value_open(false);
    xs_after_save(ui, state, result);
}

/// Settings › SteamGridDB key: type the key on the on-screen keyboard (the
/// value entry). An empty entry removes it.
fn open_steamgriddb_key(ui: &AppWindow, state: &Shared) {
    let current = {
        let mut st = state.lock().unwrap();
        st.key_edit = true;
        st.settings.steamgriddb_key.clone().unwrap_or_default()
    };
    ui.set_value_title("SteamGridDB API key".into());
    ui.set_value_text(current.into());
    ui.set_value_message("Free at steamgriddb.com › Preferences › API · gives Steam shortcuts a wide capsule with the game's name".into());
    ui.set_value_open(true);
}

fn save_steamgriddb_key(ui: &AppWindow, state: &Shared, text: &str) {
    {
        let mut st = state.lock().unwrap();
        st.key_edit = false;
        st.settings.steamgriddb_key = Some(text.trim().to_string()).filter(|k| !k.is_empty());
        if let Err(e) = st.settings.save(&st.cache) {
            eprintln!("xenia360: settings save failed: {e}");
        }
    }
    ui.set_value_open(false);
    refresh_steamgriddb_status(ui, state);
}

fn refresh_steamgriddb_status(ui: &AppWindow, state: &Shared) {
    let configured = state.lock().unwrap().settings.steamgriddb_key.clone();
    ui.set_sgdb_status(crate::steam::grid::key_source(configured.as_deref()).into());
}

/// Whether the on-screen keyboard is up (search, profile name or a value).
fn text_entry_open(ui: &AppWindow) -> bool {
    ui.get_search_open() || ui.get_profile_open() || ui.get_value_open()
}

/// Cycle setting `row` of the currently selected game: 0 is the Emulator
/// row, 1 is Advanced settings (turns it on and opens every Xenia setting
/// for the game), then emulator::config::curated_order. Persisted to the DB; the UI refreshes row labels. Sort
/// order is unchanged by overrides, so the selection survives the refresh.
fn cycle_override(ui: &AppWindow, state: &Shared, row: i32) {
    let idx = ui.get_selected_index() as usize;
    let row_id = {
        let st = state.lock().unwrap();
        if idx >= st.view.len() {
            return;
        }
        // view holds indices into rows; the DB key is the row's own id.
        st.rows[st.view[idx]].id
    };
    if row == 0 && emulator::nexus::edge_only() {
        return;
    }
    if row == 0 {
        // The Emulator row: Default → Xenia Canary → Xenia Edge → Default.
        let st = state.lock().unwrap();
        let mut ovr = emulator::config::GameOverrides::from_json(st.rows[st.view[idx]].overrides.as_deref());
        ovr.cycle_emulator();
        if let Err(e) = st.cache.set_overrides(row_id, &ovr.to_json()) {
            eprintln!("xenia360: override save failed: {e}");
            return;
        }
        drop(st);
        refresh_library(ui, state);
        return;
    }
    // Row 1 is Advanced settings: Off turns it on; then it opens every
    // Xenia setting for the game.
    if row == 1 {
        let was_on = {
            let mut st = state.lock().unwrap();
            let was_on = st.settings.xenia_advanced;
            if !was_on {
                st.settings.xenia_advanced = true;
                if let Err(e) = st.settings.save(&st.cache) {
                    eprintln!("xenia360: settings save failed: {e}");
                }
            }
            was_on
        };
        if !was_on {
            ui.set_status_message("Advanced settings on: every Xenia option is listed (Y turns it off)".into());
        }
        xs_open(ui, state, Some(row_id));
        return;
    }
    let Some(id) = emulator::config::curated_order().get((row - 2).max(0) as usize).copied() else { return };
    {
        let st = state.lock().unwrap();
        let build = game_build(&st.settings, &st.rows[st.view[idx]]);
        if let Some(note) = emulator::config::setting_info(id).support.missing_note(build) {
            drop(st);
            ui.set_status_message(format!("{note}: {} doesn't have this setting", build.label()).into());
            return;
        }
        let mut ovr =
            emulator::config::GameOverrides::from_json(st.rows[st.view[idx]].overrides.as_deref());
        ovr.cycle_setting(id, build);
        if let Err(e) = st.cache.set_overrides(row_id, &ovr.to_json()) {
            eprintln!("xenia360: override save failed: {e}");
            return;
        }
    }
    refresh_library(ui, state);
}

/// Build the Home shelf list (playlist rows): Recently Added, Recently
/// Played, Favorites, the top three genres by library count, then everything
/// in the current sort order. Empty shelves are skipped.
fn home_shelves(rows: &[GameRow], view: &[usize]) -> Vec<HomeShelf> {
    let mut shelves: Vec<HomeShelf> = Vec::new();
    let mut push_shelf = |title: &str, idxs: Vec<usize>| {
        if idxs.is_empty() {
            return;
        }
        let tiles: Vec<HomeTile> = idxs
            .iter()
            .map(|&i| {
                let row = &rows[i];
                // Same per-process decode cache as the games model: no extra
                // artwork reads, only a handle clone.
                let cover = row
                    .cover_path
                    .as_deref()
                    .filter(|p| Path::new(p).exists())
                    .and_then(metadata::cached_image);
                HomeTile {
                    row: i as i32,
                    title: cap_title(&display_title(row)).into(),
                    has_cover: cover.is_some(),
                    icon: if cover.is_none() { game_icon(row) } else { None }.unwrap_or_default(),
                    has_icon: cover.is_none() && game_icon(row).is_some(),
                    cover: cover.unwrap_or_default(),
                    favorite: row.favorite,
                }
            })
            .collect();
        shelves.push(HomeShelf {
            title: title.to_uppercase().into(),
            tiles: slint::ModelRc::new(slint::VecModel::from(tiles)),
        });
    };

    // Recently Added — newest discovery first (insertion order = row id).
    let mut added = view.to_vec();
    added.sort_by(|a, b| rows[*b].id.cmp(&rows[*a].id));
    push_shelf("Recently Added", added);

    // Recently Played — most recent session first.
    let mut played: Vec<usize> = view.iter().copied()
        .filter(|&i| rows[i].last_played_at.is_some())
        .collect();
    played.sort_by(|a, b| {
        rows[*b]
            .last_played_at
            .unwrap_or(0)
            .cmp(&rows[*a].last_played_at.unwrap_or(0))
    });
    played.truncate(24);
    push_shelf("Recently Played", played);

    // Favorites.
    let fav: Vec<usize> = view.iter().copied().filter(|&i| rows[i].favorite).collect();
    push_shelf("Favorites", fav);

    // Genres — top three by library count (name as tiebreak).
    let mut counts: std::collections::BTreeMap<String, Vec<usize>> = Default::default();
    for &i in view {
        let row = &rows[i];
        if let Some(g) = row.genre.as_deref().filter(|g| !g.trim().is_empty()) {
            counts.entry(g.to_string()).or_default().push(i);
        }
    }
    let mut genres: Vec<(String, Vec<usize>)> = counts.into_iter().collect();
    genres.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    for (name, idxs) in genres.iter().take(3) {
        push_shelf(name, idxs.clone());
    }

    // Everything, in the current sort order.
    push_shelf("All Games", view.to_vec());
    shelves
}

/// Push the home focus (shelf, item) onto the UI and sync the global
/// selection to the focused tile's row, which drives the footer and game page.
fn sync_home_selection(ui: &AppWindow, state: &Shared) {
    let (shelf, item) = {
        let st = state.lock().unwrap();
        (st.home_shelf, st.home_item)
    };
    let sel = {
        let st = state.lock().unwrap();
        let row = st.home_rows[shelf as usize][item as usize];
        st.view.iter().position(|&v| v == row)
    };
    if let Some(s) = sel {
        ui.set_selected_index(s as i32);
    }
    ui.set_home_shelf(shelf);
    ui.set_home_item(item);
}

/// Home shelf focus move: d_shelf wraps across shelves, d_item clamps within
/// the shelf (the shelf window follows the focus in the UI).
fn home_focus_move(ui: &AppWindow, state: &Shared, d_shelf: i32, d_item: i32) {
    {
        let mut st = state.lock().unwrap();
        if st.home_counts.is_empty() {
            return;
        }
        let n = st.home_counts.len() as i32;
        st.home_shelf = (st.home_shelf + d_shelf).rem_euclid(n);
        let count = st.home_counts[st.home_shelf as usize];
        st.home_item = (st.home_item + d_item).clamp(0, count - 1);
    }
    sync_home_selection(ui, state);
}

/// Click on a shelf tile: first click focuses it, clicking the focused tile
/// again opens the game page (same semantics as the carousel).
fn home_tile_clicked(ui: &AppWindow, state: &Shared, shelf: i32, item: i32) {
    {
        let mut st = state.lock().unwrap();
        if shelf == st.home_shelf && item == st.home_item {
            drop(st);
            ui.set_details_open(true);
            return;
        }
        if shelf < 0 || shelf as usize >= st.home_counts.len() {
            return;
        }
        if item < 0 || item >= st.home_counts[shelf as usize] {
            return;
        }
        st.home_shelf = shelf;
        st.home_item = item;
    }
    sync_home_selection(ui, state);
}

fn move_selection(ui: &AppWindow, delta: i32) {
    let count = ui.get_games().row_count() as i32;
    if count == 0 {
        return;
    }
    let sel = ui.get_selected_index();
    let next = (sel + delta).clamp(0, count - 1);
    ui.set_selected_index(next);
}

/// D-pad up/down: moves by one column in grid view, one item otherwise.
fn move_selection_vertical(ui: &AppWindow, delta: i32) {
    let count = ui.get_games().row_count() as i32;
    if count == 0 {
        return;
    }
    let step = if ui.get_view_mode() == ViewMode::Grid {
        ui.get_grid_columns().max(1)
    } else {
        1
    };
    let sel = ui.get_selected_index();
    let next = (sel + delta * step).clamp(0, count - 1);
    ui.set_selected_index(next);
}

/// Toggle the details slide-over (X button). Requires a non-empty library.
fn toggle_details(ui: &AppWindow) {
    if ui.get_games().row_count() == 0 {
        return;
    }
    let open = !ui.get_details_open();
    ui.set_details_open(open);
    if open {
        ui.set_search_open(false);
    }
}

/// Toggle carousel ⇄ grid view and persist the choice.
fn toggle_view_mode(ui: &AppWindow, state: &Shared) {
    let next = if ui.get_view_mode() == ViewMode::Carousel {
        ViewMode::Grid
    } else {
        ViewMode::Carousel
    };
    ui.set_view_mode(next);
    {
        let mut st = state.lock().unwrap();
        st.settings.view_mode_grid = next == ViewMode::Grid;
        if let Err(e) = st.settings.save(&st.cache) {
            eprintln!("xenia360: settings save failed: {e}");
        }
    }
}

fn switch_section(ui: &AppWindow, state: &Shared, delta: i32) {
    const SECTIONS: i32 = 5; // Home, My Games, Favorites, Recently Played, Settings
    let next = (ui.get_section_index() + delta).clamp(0, SECTIONS - 1);
    open_section(ui, state, next);
}

fn open_section(ui: &AppWindow, state: &Shared, section: i32) {
    if ui.get_section_index() == section {
        return;
    }
    if section != 4 {
        state.lock().unwrap().last_library_section = section;
    }
    ui.set_section_index(section);
    ui.set_details_open(false);
    apply_filter(ui, state);
    if section == 4 {
        refresh_steam_status(ui, state);
    }
}

// ---------------------------------------------------------------------------
// UI refresh
// ---------------------------------------------------------------------------

/// Re-read the database, recompute the filtered view, push it to the UI.
/// A game's name: the online metadata's, else the one in the game's own
/// files, else its file name.
fn display_title(row: &GameRow) -> String {
    if let Some(title) = &row.title {
        return title.clone();
    }
    if let Some(title) = row.title_id.as_deref().and_then(library::gameinfo::get).and_then(|info| info.title) {
        return title;
    }
    Path::new(&row.path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| row.path.clone())
}

/// The game's own icon, for tiles without a cover.
fn game_icon(row: &GameRow) -> Option<slint::Image> {
    let info = library::gameinfo::get(row.title_id.as_deref()?)?;
    metadata::cached_image(info.icon?.to_str()?)
}

static GAME_INFO_BUSY: AtomicBool = AtomicBool::new(false);
static GAME_INFO_AGAIN: AtomicBool = AtomicBool::new(false);

/// Read each game's name, icon and achievement list from its own files
/// (cached; only new games are read) on a worker, then redraw the library
/// if anything changed. `retry` also retries games that failed before.
fn refresh_game_info(ui: &AppWindow, state: &Shared, retry: bool) {
    if GAME_INFO_BUSY.swap(true, Ordering::AcqRel) {
        GAME_INFO_AGAIN.store(true, Ordering::Release);
        return;
    }
    let (games, rt) = {
        let st = state.lock().unwrap();
        let games: Vec<(String, PathBuf)> = st
            .rows
            .iter()
            .filter_map(|row| Some((row.title_id.clone()?, PathBuf::from(&row.path))))
            .collect();
        (games, st.rt.clone())
    };
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let changed = library::gameinfo::refresh(&games, retry);
        GAME_INFO_BUSY.store(false, Ordering::Release);
        let again = GAME_INFO_AGAIN.swap(false, Ordering::AcqRel);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if changed {
                apply_filter(&ui, &state);
            }
            if again {
                refresh_game_info(&ui, &state, retry);
            }
        });
    });
}

fn refresh_library(ui: &AppWindow, state: &Shared) {
    let result = state.lock().unwrap().cache.list_games();
    match result {
        Ok(rows) => {
            state.lock().unwrap().rows = rows;
            apply_filter(ui, state);
        }
        Err(e) => {
            eprintln!("xenia360: library query failed: {e}");
            ui.set_status_message("Could not refresh the library".into());
        }
    }
}

/// Recompute the filtered view + UI properties from section + search query.
fn apply_filter(ui: &AppWindow, state: &Shared) {
    let section = ui.get_section_index();
    let previous = ui.get_games().row_data(ui.get_selected_index() as usize);
    let previous_id: Option<i64> = previous.and_then(|game| game.library_key.parse().ok());
    let (rows, query, sort_mode, library_dirs) = {
        let st = state.lock().unwrap();
        (
            st.rows.clone(),
            st.query.to_lowercase(),
            st.settings.sort_mode,
            st.settings.library_dirs.clone(),
        )
    };
    refresh_xs(ui, state);
    ui.set_library_paths_text(
        library_dirs
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect::<Vec<String>>()
            .join("\n")
            .into(),
    );

    let mut view: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| match section {
            2 => row.favorite,                     // Favorites
            3 => row.last_played_at.is_some(),    // Recently Played
            _ => true,                             // Home / My Games
        })
        .filter(|(_, row)| {
            if query.is_empty() {
                return true;
            }
            let title = row.title.as_deref().unwrap_or("").to_lowercase();
            let tid = row.title_id.as_deref().unwrap_or("").to_lowercase();
            title.contains(&query) || tid.contains(&query)
        })
        .map(|(i, _)| i)
        .collect();

    // Sort order (settings row 4) — see `sort_view`.
    sort_view(&mut view, &rows, sort_mode, section);

    // Patches: Xenia loads Title-ID-prefixed `*.patch.toml` files from
    // `<storage_root>/patches/` for the active build. The cache relists the
    // folder each pass and reparses only changed files. The game page lists
    // every `[[patch]]` option with the is_enabled state Xenia honors.
    // Per-game page rows: patches (with their note), title updates and DLC,
    // and save backups.
    let page_rows: Vec<GameRows> = {
        let mut st = state.lock().unwrap();
        let st = &mut *st;
        match emulator::patches::folders(&st.settings) {
            Ok((dir, legacy)) => {
                if let Err(e) = st.patch_cache.refresh(&dir, legacy.as_deref()) {
                    eprintln!("xenia360: {e}");
                    st.patch_cache.clear();
                }
                st.patch_dir = Some(dir);
            }
            Err(e) => {
                eprintln!("xenia360: could not locate Xenia's patch folder: {e}");
                st.patch_cache.clear();
                st.patch_dir = None;
            }
        }
        if !st.community_requested {
            st.community_requested = true;
            let weak_c = ui.as_weak();
            let state_c = Arc::clone(&state);
            let rt = st.rt.clone();
            rt.spawn(async move {
                let res = tokio::task::spawn_blocking(emulator::patches::fetch_list).await;
                match res {
                    Ok(Ok(list)) => {
                        state_c.lock().unwrap().community_patches = list;
                        let _ = weak_c.upgrade_in_event_loop(move |ui| {
                            apply_filter(&ui, &state_c);
                        });
                    }
                    Ok(Err(e)) => eprintln!("xenia360: community patches unavailable: {e}"),
                    Err(e) => eprintln!("xenia360: community patches task failed: {e}"),
                }
            });
        }
        // Read the target hashes of catalog files for games whose module
        // hashes are known, so files for other versions can be hidden.
        let wanted: Vec<emulator::patches::CommunityPatch> = {
            let installed: HashSet<&str> =
                st.patch_cache.files().iter().map(|file| file.name.as_str()).collect();
            let titles: HashSet<String> = rows
                .iter()
                .filter(|row| !row.module_hashes.is_empty())
                .filter_map(|row| row.title_id.as_deref().map(str::to_uppercase))
                .collect();
            st.community_patches
                .iter()
                .filter(|c| titles.contains(&c.title_id) && !installed.contains(c.name.as_str()))
                .filter(|c| !st.catalog_hashes_requested.contains(&c.name))
                .cloned()
                .collect()
        };
        if !wanted.is_empty() {
            st.catalog_hashes_requested.extend(wanted.iter().map(|c| c.name.clone()));
            fetch_catalog_hashes(ui, state, &st.rt, wanted);
        }
        let sources = st.patch_sources();
        // Each game's emulator: its content folder, and whether its patch
        // folder is the one loaded above (it is unless the two builds keep
        // separate folders, e.g. portable installs).
        let roots = [Build::Canary, Build::Edge].map(|b| content_root_for(&st.settings, b).ok());
        let own_patches = [Build::Canary, Build::Edge].map(|b| {
            emulator::patches::folders_for(&st.settings, b).ok().map(|(dir, _)| dir) == st.patch_dir
        });
        view.iter()
            .map(|&i| {
                let build = game_build(&st.settings, &rows[i]);
                let slot = (build == Build::Edge) as usize;
                let tid = rows[i].title_id.clone().unwrap_or_default().to_uppercase();
                let hashes = &rows[i].module_hashes;
                let (list, hidden) = if own_patches[slot] {
                    unified_patches(&sources, &tid, hashes)
                } else {
                    (Vec::new(), 0)
                };
                let (content, saves) = game_extras(roots[slot].as_deref(), &st, &rows[i]);
                GameRows {
                    patch_note: if own_patches[slot] {
                        patch_note(list.len(), hidden, !hashes.is_empty())
                    } else {
                        format!("This game uses {}, which keeps its patches in its own folder. Switch Settings to {} to manage them.", build.label(), build.label())
                    },
                    patches: list.iter().map(PatchView::entry).collect(),
                    content: content.iter().map(ContentView::entry).collect(),
                    saves: saves.iter().map(SaveView::entry).collect(),
                }
            })
            .collect()
    };

    let (global, build, installed, advanced) = {
        let st = state.lock().unwrap();
        (
            emulator::config::GameOverrides::from_json(Some(st.settings.global_overrides.as_str())),
            st.settings.active_build,
            [Build::Canary, Build::Edge]
                .map(|b| st.settings.build_path(b).is_some_and(emulator::detect::is_launchable)),
            st.settings.xenia_advanced,
        )
    };
    let entries: Vec<GameEntry> = view
        .iter()
        .zip(page_rows)
        .map(|(&i, page)| game_entry_from_row(&rows[i], page, &global, build, installed, advanced))
        .collect();

    let previous_row = previous_id.and_then(|id| rows.iter().position(|row| row.id == id));
    let mut selection = previous_row
        .and_then(|row| view.iter().position(|&index| index == row))
        .unwrap_or(0);
    let shelves = (section == 0).then(|| home_shelves(&rows, &view));
    {
        let mut st = state.lock().unwrap();
        if let Some(shelves) = shelves {
            st.home_rows = shelves
                .iter()
                .map(|shelf| shelf.tiles.iter().map(|tile| tile.row as usize).collect())
                .collect();
            st.home_counts = st.home_rows.iter().map(|shelf| shelf.len() as i32).collect();
            st.home_shelf = st.home_shelf.clamp(0, (st.home_rows.len() as i32 - 1).max(0));
            if let Some(shelf) = st.home_rows.get(st.home_shelf as usize) {
                let item = previous_row.and_then(|index| shelf.iter().position(|&row| row == index));
                st.home_item = item.map(|index| index as i32)
                    .unwrap_or_else(|| st.home_item.clamp(0, shelf.len() as i32 - 1));
                if let Some(row) = st.home_rows[st.home_shelf as usize].get(st.home_item as usize) {
                    selection = view.iter().position(|index| index == row).unwrap_or(0);
                }
            } else {
                st.home_item = 0;
            }
            ui.set_home_shelves(slint::ModelRc::new(slint::VecModel::from(shelves)));
            ui.set_home_shelf(st.home_shelf);
            ui.set_home_item(st.home_item);
        }
        st.view = view;
    }
    let selected_layout = entries.get(selection).map(DetailsLayout::of);
    // The hero cover row of the game sections mirrors the filtered games.
    let section_tiles: Vec<HomeTile> = if section == 0 {
        Vec::new()
    } else {
        entries
            .iter()
            .enumerate()
            .map(|(i, game)| HomeTile {
                row: i as i32,
                title: game.title.clone(),
                cover: game.cover.clone(),
                has_cover: game.has_cover,
                icon: game.icon.clone(),
                has_icon: game.has_icon,
                favorite: game.favorite,
            })
            .collect()
    };
    ui.set_section_tiles(slint::ModelRc::new(slint::VecModel::from(section_tiles)));
    ui.set_games(slint::ModelRc::new(slint::VecModel::from(entries)));
    ui.set_library_count_text(format!("{} games", rows.len()).into());
    ui.set_profile_stats(profile_stats(&rows).into());
    ui.set_last_played_text(last_played_title(&rows).into());
    ui.set_selected_index(selection as i32);

    match selected_layout {
        None => ui.set_details_open(false),
        Some(layout) => {
            // Rows can vanish (a backup pruned, a patch file removed): keep
            // focus inside the open tab's grid, or on PLAY when it emptied.
            let (first, len, _) = layout.tab_grid(ui.get_details_tab());
            let focus = ui.get_details_focus();
            if focus >= ACTIONS && focus >= first + len {
                ui.set_details_focus(if len > 0 { first + len - 1 } else { 0 });
            }
        }
    }
}

/// Order `view` (indices into `rows`) per the user-selected sort mode.
///
/// `rows` arrives alphabetically from SQL; the stable sorts keep that as the
/// tiebreak. Recently Played (section 3) falls back to its natural
/// newest-first order while the mode is still the default Title.
fn sort_view(view: &mut [usize], rows: &[GameRow], mode: SortMode, section: i32) {
    let last_played_desc = |a: &usize, b: &usize| {
        rows[*b]
            .last_played_at
            .unwrap_or(0)
            .cmp(&rows[*a].last_played_at.unwrap_or(0))
    };
    match mode {
        SortMode::Title if section == 3 => view.sort_by(last_played_desc),
        SortMode::Title => {} // SQL alphabetical order
        SortMode::LastPlayed => view.sort_by(last_played_desc),
        SortMode::Playtime => {
            view.sort_by(|a, b| rows[*b].playtime_seconds.cmp(&rows[*a].playtime_seconds));
        }
        SortMode::ReleaseDate => {
            // ISO `YYYY-MM-DD` strings: lexicographic desc = newest first;
            // undated games sort last.
            view.sort_by(|a, b| {
                match (
                    rows[*a].release_date.as_deref(),
                    rows[*b].release_date.as_deref(),
                ) {
                    (Some(x), Some(y)) => y.cmp(x),
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, None) => std::cmp::Ordering::Equal,
                }
            });
        }
    }
}

/// The game-page rows built for one game during a library refresh.
struct GameRows {
    patches: Vec<PatchEntry>,
    patch_note: String,
    content: Vec<PatchEntry>,
    saves: Vec<PatchEntry>,
}

/// The game page's Emulator row: which Xenia this game starts with.
fn emulator_row(ovr: &emulator::config::GameOverrides, active: Build, installed: bool) -> PatchEntry {
    let state = match ovr.emulator() {
        None => format!("Default ({})", active.label()),
        Some(build) if installed => build.label().to_string(),
        Some(build) => format!("{} · not installed", build.label()),
    };
    PatchEntry {
        name: "Emulator".into(),
        detail: "Which Xenia this game starts with. Default follows Settings › Switch emulator.".into(),
        enabled: ovr.emulator().is_some(),
        state: state.into(),
    }
}

/// The game tab's Advanced settings row: Off, or On (with how many of the
/// game's settings are set); A turns it on and opens every Xenia setting.
fn all_settings_row(ovr: &emulator::config::GameOverrides, advanced: bool) -> PatchEntry {
    let set = emulator::config::setting_order().into_iter().filter(|id| ovr.is_set(*id)).count();
    let (detail, state) = if advanced {
        (
            "On: every Xenia Canary and Xenia Edge option, by category. A opens them for this game; Y there turns this off.",
            if set == 0 { "On".to_string() } else { format!("On · {set} set") },
        )
    } else {
        (
            "Off: only the main settings are listed. A turns it on and shows every Xenia option for this game.",
            "Off".to_string(),
        )
    };
    PatchEntry { name: "Advanced settings".into(), detail: detail.into(), enabled: advanced, state: state.into() }
}

/// `build` is the global emulator; `installed` says whether Canary and
/// Edge (in that order) can be launched.
fn game_entry_from_row(
    row: &GameRow,
    page: GameRows,
    global: &emulator::config::GameOverrides,
    build: Build,
    installed: [bool; 2],
    advanced: bool,
) -> GameEntry {
    let cover = row
        .cover_path
        .as_deref()
        .filter(|p| Path::new(p).exists())
        .and_then(metadata::cached_image);
    let ovr = emulator::config::GameOverrides::from_json(row.overrides.as_deref());
    // Game page "Game settings" tab: the Emulator row, the row that opens
    // every Xenia setting, then the curated settings, grouped by category,
    // in the order cycle_override uses (emulator::config::curated_order).
    let game = ovr.emulator().filter(|_| !crate::emulator::nexus::edge_only()).unwrap_or(build);
    let mut emulator = emulator_row(&ovr, build, installed[(game == Build::Edge) as usize]);
    if crate::emulator::nexus::edge_only() {
        let bundled = crate::emulator::bundled::is_active();
        emulator.state = if bundled { "Bundled" } else { "Xenia Nexus" }.into();
        emulator.detail = if bundled {
            "This game starts with the Xenia that came with the dashboard."
        } else {
            "Xenia Nexus is the emulator on this device."
        }
        .into();
        emulator.enabled = false;
    }
    let settings_rows_head = [emulator, all_settings_row(&ovr, advanced)];
    let mut settings_rows = settings_rows_head.to_vec();
    settings_rows.extend(setting_rows(&ovr, Some(global), game));
    let patch_summary = patch_summary(&page.patches);
    GameEntry {
        library_key: row.id.to_string().into(),
        title: display_title(row).into(),
        title_id: row.title_id.clone().unwrap_or_else(|| "unknown".into()).into(),
        has_cover: cover.is_some(),
        has_icon: cover.is_none() && game_icon(row).is_some(),
        icon: if cover.is_none() { game_icon(row) } else { None }.unwrap_or_default(),
        cover: cover.unwrap_or_default(),
        favorite: row.favorite,
        steam: STEAM_GAMES.lock().unwrap().contains(&row.path),
        compatibility: row.compatibility.clone().unwrap_or_else(|| "Unknown".into()).into(),
        developer: row.developer.clone().unwrap_or_default().into(),
        genre: row.genre.clone().unwrap_or_default().into(),
        playtime_minutes: row.playtime_seconds as f32 / 60.0,
        playtime_text: format_playtime(row.playtime_seconds).into(),
        publisher: row.publisher.clone().unwrap_or_default().into(),
        release_date: row.release_date.clone().unwrap_or_default().into(),
        description: row.description.clone().unwrap_or_default().into(),
        // Long install paths would wrap into a column of text in the game
        // page's metadata list; cap them with an ellipsis instead.
        path: {
            let p = row.path.clone();
            if p.chars().count() > 64 {
                let cut: String = p.chars().take(61).collect();
                format!("{cut}…")
            } else {
                p
            }
        }
        .into(),
        patches: slint::ModelRc::new(slint::VecModel::from(page.patches)),
        patch_note: page.patch_note.into(),
        content: slint::ModelRc::new(slint::VecModel::from(page.content)),
        saves: slint::ModelRc::new(slint::VecModel::from(page.saves)),
        meta_line: meta_line(row).into(),
        background_path: row
            .background_path
            .as_deref()
            .filter(|p| Path::new(p).exists())
            .unwrap_or_default()
            .into(),
        settings_rows: slint::ModelRc::new(slint::VecModel::from(settings_rows)),
        detail_line: detail_parts(row).join(" · ").into(),
        last_played_text: last_played_text(row.last_played_at, chrono::Local::now()).into(),
        released_text: row.release_date.as_deref().map(released_text).unwrap_or_default().into(),
        patch_summary: patch_summary.into(),
        path_short: path_short(&row.path).into(),
    }
}

/// Rows for a settings grid (a game's, or the global page's when `global`
/// is None): the value, or which build has the option when the active one
/// lacks it. `detail` is the help line shown for the focused row.
fn setting_rows(
    ovr: &emulator::config::GameOverrides,
    global: Option<&emulator::config::GameOverrides>,
    build: Build,
) -> Vec<PatchEntry> {
    emulator::config::curated_order()
        .into_iter()
        .map(|id| setting_row(ovr, global, build, id))
        .collect()
}

fn setting_row(
    ovr: &emulator::config::GameOverrides,
    global: Option<&emulator::config::GameOverrides>,
    build: Build,
    id: emulator::config::SettingId,
) -> PatchEntry {
    let info = emulator::config::setting_info(id);
    let missing = info.support.missing_note(build);
    let mut detail = match id {
        emulator::config::SettingId::Option(i) => {
            let o = &emulator::xenia_options::OPTIONS[i];
            let def = o.shown(build);
            let default = def
                .default
                .filter(|d| !d.is_empty())
                .map(|d| format!(" Xenia's default: {}.", def.value_label(d)))
                .unwrap_or_default();
            let help = if o.help.is_empty() { "No description in Xenia." } else { o.help };
            let only_cli = if def.transient { " Xenia takes it on the command line only." } else { "" };
            format!("{} · {} · {help}{default}{only_cli}", o.section, o.key)
        }
        _ => format!("{} · {}", info.category.label(), info.help),
    };
    if let Some(note) = missing {
        detail.push_str(&format!(" {note}: {} ignores it.", build.label()));
    } else if let Some(global) = global.filter(|g| !ovr.is_set(id) && g.is_set(id)) {
        detail.push_str(&format!(" Default here is your Xenia setting: {}.", global.setting_label(id, build)));
    }
    PatchEntry {
        name: info.label.into(),
        detail: detail.into(),
        enabled: missing.is_none() && ovr.is_set(id),
        state: missing.map_or_else(|| ovr.setting_label(id, build), str::to_string).into(),
    }
}

/// Developer, year and genre: the game page's line under the title.
fn detail_parts(row: &GameRow) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(dev) = row.developer.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        parts.push(dev.trim_end_matches('.').to_string());
    }
    if let Some(year) = row.release_date.as_deref().and_then(|d| d.get(..4)).filter(|y| y.chars().all(|c| c.is_ascii_digit())) {
        parts.push(year.to_string());
    }
    if let Some(genre) = row.genre.as_deref().map(str::trim).filter(|g| !g.is_empty()) {
        parts.push(genre.to_string());
    }
    parts
}

/// "Today, 11:58", "Yesterday, 21:04", "3 Dec 2026", or "Never".
fn last_played_text(at: Option<i64>, now: chrono::DateTime<chrono::Local>) -> String {
    use chrono::TimeZone;
    let Some(when) = at.and_then(|t| chrono::Local.timestamp_opt(t, 0).single()) else {
        return "Never".to_string();
    };
    let days = (now.date_naive() - when.date_naive()).num_days();
    match days {
        0 => format!("Today, {}", when.format("%H:%M")),
        1 => format!("Yesterday, {}", when.format("%H:%M")),
        _ => when.format("%-d %b %Y").to_string(),
    }
}

/// "2008-11-07" → "7 November 2008"; other forms pass through.
fn released_text(date: &str) -> String {
    chrono::NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d")
        .map(|d| d.format("%-d %B %Y").to_string())
        .unwrap_or_else(|_| date.trim().to_string())
}

/// Patch tab summary: options switched on, else catalog files to get.
fn patch_summary(patches: &[PatchEntry]) -> String {
    let options = patches.iter().filter(|p| p.state == "Enabled" || p.state == "Off").count();
    let on = patches.iter().filter(|p| p.state == "Enabled").count();
    let available = patches.iter().filter(|p| p.state == "Get").count();
    match (options, available) {
        (0, 0) => "None".to_string(),
        (0, n) => format!("{n} available"),
        (n, _) => format!("{on} of {n} on"),
    }
}

/// The last two folders and the file name, for the Overview's info line.
fn path_short(path: &str) -> String {
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    if parts.len() <= 3 {
        return path.to_string();
    }
    format!("…/{}", parts[parts.len() - 3..].join("/"))
}

/// The hero line under a game's title: "Developer · 2008 · Genre · 2h 15m played".
fn meta_line(row: &GameRow) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(dev) = row.developer.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        parts.push(dev.trim_end_matches('.').to_string());
    }
    if let Some(year) = row.release_date.as_deref().and_then(|d| d.get(..4)).filter(|y| y.chars().all(|c| c.is_ascii_digit())) {
        parts.push(year.to_string());
    }
    if let Some(genre) = row.genre.as_deref().map(str::trim).filter(|g| !g.is_empty()) {
        parts.push(genre.to_string());
    }
    if row.playtime_seconds >= 60 {
        parts.push(format!("{} played", format_playtime(row.playtime_seconds)));
    }
    parts.join(" · ")
}

/// Header and Guide profile line: "16 games · 2 h played".
fn profile_stats(rows: &[GameRow]) -> String {
    let games = rows.len();
    let seconds: i64 = rows.iter().map(|r| r.playtime_seconds).sum();
    let noun = if games == 1 { "game" } else { "games" };
    match seconds / 60 {
        0 => format!("{games} {noun}"),
        m if m < 60 => format!("{games} {noun} · {m} m played"),
        m => format!("{games} {noun} · {} h played", m / 60),
    }
}

/// Title of the most recently played game, for the Guide's profile card.
fn last_played_title(rows: &[GameRow]) -> String {
    rows.iter()
        .filter(|r| r.last_played_at.is_some())
        .max_by_key(|r| r.last_played_at)
        .map(|r| cap_title(&r.title.clone().unwrap_or_else(|| r.path.clone())))
        .unwrap_or_default()
}

/// Human-readable playtime: "0m", "42m", "2h 35m".
fn format_playtime(seconds: i64) -> String {
    if (1..60).contains(&seconds) {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    if minutes <= 0 {
        "0m".to_string()
    } else if minutes < 60 {
        format!("{minutes}m")
    } else {
        format!("{}h {}m", minutes / 60, minutes % 60)
    }
}

// ---------------------------------------------------------------------------
// Scanning
// ---------------------------------------------------------------------------

/// Reconcile the library on a worker and report unavailable folders in the UI.
fn scan_dirs_async(ui: &AppWindow, state: Shared) {
    let (dirs, generation, rt) = {
        let mut st = state.lock().unwrap();
        if st.settings.library_dirs.is_empty() {
            return;
        }
        st.scan_generation += 1;
        (st.settings.library_dirs.clone(), st.scan_generation, st.rt.clone())
    };
    let weak: Weak<AppWindow> = ui.as_weak();
    rt.spawn_blocking(move || {
        let mut all = Vec::new();
        let mut found_content = Vec::new();
        let mut complete_roots = Vec::new();
        for dir in &dirs {
            let scan = scanner::scan_root(dir, 4);
            all.extend(scan.games);
            found_content.extend(scan.content);
            if scan.complete {
                complete_roots.push(dir.clone());
            }
        }
        let result = {
            let mut st = state.lock().unwrap();
            if st.scan_generation != generation {
                return;
            }
            st.found_content = found_content;
            st.cache.reconcile_scan(&all, &complete_roots)
        };
        let unavailable = dirs.len() - complete_roots.len();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if state.lock().unwrap().scan_generation != generation {
                return;
            }
            match result {
                Ok(()) => {
                    let by_hand = ui.get_status_message() == "Rescanning…";
                    refresh_library(&ui, &state);
                    refresh_game_info(&ui, &state, by_hand);
                    if unavailable > 0 {
                        ui.set_status_message(format!(
                            "Some library folders could not be fully read ({unavailable}). Browsing cached games."
                        ).into());
                    } else if ui.get_status_message() == "Rescanning…" {
                        ui.set_status_message("Library scan complete".into());
                    }
                    fetch_metadata_async(&ui, &state);
                }
                Err(e) => {
                    eprintln!("xenia360: library reconciliation failed: {e}");
                    ui.set_status_message(format!("Library scan failed: {e}").into());
                }
            }
        });
    });
}

/// Re-fetch metadata is attempted at most once per this many seconds per game.
const METADATA_MAX_AGE_SECS: i64 = 30 * 24 * 3600;

/// Fetch metadata + artwork for every pending game on a worker thread.
///
/// For each game with a Title ID: query the provider chain (x360db metadata,
/// Canary compatibility), download marketplace artwork best-effort into the
/// artwork cache, persist via COALESCE (never clobbers), and refresh the UI
/// per game so covers/details appear progressively. Games no source knows
/// about are left pending (not stamped) so they retry on the next run — this
/// also makes the whole pipeline offline-safe: with no network nothing is
/// written and the dashboard keeps serving from cache.
fn fetch_metadata_async(ui: &AppWindow, state: &Shared) {
    let (pending, titles, providers, artwork_dir) = {
        let mut st = state.lock().unwrap();
        if st.metadata_fetching {
            return; // a run is already in flight
        }
        let cutoff = now_unix().saturating_sub(METADATA_MAX_AGE_SECS);
        let pending = st.cache.games_needing_metadata(cutoff).unwrap_or_default();
        if pending.is_empty() {
            return;
        }
        st.metadata_fetching = true;
        // Raw titles for name-keyed providers (TheGamesDB), by database ID.
        let titles: HashMap<i64, String> = st.rows
            .iter()
            .map(|row| (row.id, row.title.clone().unwrap_or_else(|| row.path.clone())))
            .collect();
        (pending, titles, Arc::clone(&st.providers), app_data_dir().join("artwork"))
    };

    let weak: Weak<AppWindow> = ui.as_weak();
    let state = Arc::clone(state);
    let rt = state.lock().unwrap().rt.clone();
    // Blocking HTTP + file I/O → Tokio blocking pool (rule 6).
    rt.spawn_blocking(move || {
        let client = match metadata::http_client() {
            Some(c) => c,
            None => {
                eprintln!("xenia360: could not build HTTP client — skipping metadata fetch");
                state.lock().unwrap().metadata_fetching = false;
                return;
            }
        };
        eprintln!(
            "xenia360: fetching metadata for {} game(s) via [{}]",
            pending.len(),
            providers.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ")
        );

        let queue_refresh = || {
            let state = Arc::clone(&state);
            let _ = weak.upgrade_in_event_loop(move |ui| refresh_library(&ui, &state));
        };
        let mut refresh_pending = false;
        let mut last_refresh = Instant::now();
        for (row_id, title_id) in &pending {
            // Merge every provider's contribution field-by-field.
            let mut m = GameMetadata::default();
            let mut known = false;
            for p in providers.iter() {
                let title = titles.get(row_id).map_or("", String::as_str);
                if let Some(pm) = p.fetch(&client, title_id, title) {
                    known = true;
                    m.merge(pm);
                }
            }

            // Artwork: best effort, marketplace coverage is partial.
            let cover = m
                .cover_url
                .as_deref()
                .and_then(|u| metadata::download_artwork(&client, u, &artwork_dir, title_id, "cover"));
            // Background: HD fanart from TheGamesDB when it has some, else the
            // 720p marketplace art; an HD background on disk is never replaced.
            let background = m
                .background_url
                .as_deref()
                .and_then(|u| metadata::download_background(&client, u, &artwork_dir, title_id));
            // Only stamp when a source actually contributed — unknown games
            // stay pending and retry later (offline resilience).
            if known || cover.is_some() {
                let now = now_unix();
                let cover_path = cover.as_ref().map(|p| p.to_string_lossy().into_owned());
                let background_path = background.as_ref().map(|p| p.to_string_lossy().into_owned());
                let st = state.lock().unwrap();
                if let Err(e) = st.cache.update_metadata(*row_id, &m, now) {
                    eprintln!("xenia360: metadata write failed: {e}");
                }
                if background.is_some() {
                    clear_background_cache_later(&weak, &state);
                }
                if let Err(e) = st.cache.set_artwork(*row_id, cover_path.as_deref(), background_path.as_deref()) {
                    eprintln!("xenia360: artwork path write failed: {e}");
                }
                refresh_pending = true;
            }

            if refresh_pending && last_refresh.elapsed().as_millis() >= 200 {
                queue_refresh();
                last_refresh = Instant::now();
                refresh_pending = false;
            }
        }
        if refresh_pending {
            queue_refresh();
        }

        state.lock().unwrap().metadata_fetching = false;
    });
}

// ---------------------------------------------------------------------------
// Launching
// ---------------------------------------------------------------------------

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Launch the game at `view_index` through the selected emulator.
///
/// On success the dashboard minimizes, the game is recorded as running, and a
/// waiter thread accounts playtime + restores the dashboard when Xenia exits.
/// The option names in `build`'s config file, if Xenia wrote that file no
/// earlier than the executable's own timestamp (so it lists this version's
/// options, not an older one's).
fn known_options(build: Build, exe: &Path, portable_root: Option<&Path>) -> Option<HashSet<String>> {
    let config = emulator::profile::config_file(build, portable_root)?;
    let written = std::fs::metadata(&config).and_then(|m| m.modified()).ok()?;
    let built = std::fs::metadata(exe).and_then(|m| m.modified()).ok()?;
    if written < built {
        return None;
    }
    emulator::config::config_keys(&std::fs::read_to_string(&config).ok()?)
}

/// The command that starts `row` in Xenia (emulator, storage, offline
/// profile and per-game options as the game's page has them), with the
/// emulator's path and which build it is. The error is the reason, worded for
/// the screen.
fn game_command(row: &GameRow, settings: &AppSettings) -> Result<(Command, PathBuf, Build), String> {
    // The game's own emulator choice, else the global one.
    let chosen = emulator::config::GameOverrides::from_json(row.overrides.as_deref()).emulator()
        .filter(|_| !emulator::nexus::edge_only());
    let build = chosen.unwrap_or(settings.active_build);
    let xenia = settings.build_path(build).map(Path::to_path_buf);
    let xenia = match xenia {
        Some(p) if emulator::detect::is_launchable(&p) => p,
        Some(p) if p.is_file() => {
            return Err("Xenia lacks execute permission. Choose or download an executable in Settings.".into());
        }
        _ => {
            return Err(if chosen.is_some() {
                format!(
                    "This game is set to {}, which isn't installed. Install it in Settings, or set the game's Emulator to Default.",
                    build.label()
                )
            } else {
                format!("{} is missing. Install it in Settings.", build.label())
            });
        }
    };

    let game_path = PathBuf::from(&row.path);
    if !game_path.exists() {
        return Err("Game file is missing — try rescanning".into());
    }

    // Verified invocation (xenia-canary source, commit 47c5fe5):
    // `xenia.exe <game-path> [options]` — game path positional (maps to the
    // `target` cvar), options are cxxopts `--name=value`.
    let mut cmd = Command::new(&xenia);
    // A downloaded emulator can itself be an AppImage, whose AppRun trusts an
    // inherited APPDIR. Ours would point it into the dashboard's mount.
    cmd.env_remove("APPDIR");
    cmd.arg(&game_path);
    let managed_portable = settings.install(build).portable_root.as_deref();
    if managed_portable.is_some() || settings.use_offline_profile {
        let storage = settings.storage_override(build);
        let paths = match emulator::profile::storage_paths(build, storage.as_deref()) {
            Ok(paths) => Some(paths),
            Err(error) if managed_portable.is_some() => return Err(error),
            Err(error) => {
                eprintln!("xenia360: could not locate the selected profile: {error}");
                None
            }
        };
        let mut path_arg = |flag: &str, path: &Path| {
            let mut arg = std::ffi::OsString::from(flag);
            arg.push(path);
            cmd.arg(arg);
        };
        if let Some(root) = managed_portable {
            path_arg("--storage_root=", root);
            // Keep the original config directory while preserving save and
            // shader-cache paths when Canary's config relocates its data.
            if let Some(paths) = &paths && paths.relocated {
                path_arg("--content_root=", &paths.content);
                path_arg("--cache_root=", &paths.cache);
            }
        }
        if settings.use_offline_profile
            && let Some(profile) = &settings.offline_profile
            && paths.is_some_and(|paths| paths.content == profile.content_root)
        {
            cmd.arg(format!("--logged_profile_slot_0_xuid={}", profile.xuid));
        }
    }
    // Per-game Xenia overrides → verified CLI flags (non-defaults only).
    // Flags are per-launch: nothing is written into Xenia's directory, so
    // user config/saves are never touched (see emulator::config docs).
    let ovr = emulator::config::GameOverrides::from_json(row.overrides.as_deref());
    let global = emulator::config::GameOverrides::from_json(Some(settings.global_overrides.as_str()));
    // Only options this build has (Xenia refuses to start on an unknown
    // flag), cross-checked with its own config file when that was written by
    // this executable or a newer one.
    let mut flags = emulator::config::flags_for_build(ovr.launch_flags_over(&global), build);
    if let Some(known) = known_options(build, &xenia, settings.storage_override(build).as_deref()) {
        for flag in emulator::config::retain_known(&mut flags, &known) {
            eprintln!("xenia360: {} has no option for {flag}; not passed", build.label());
        }
    }
    for flag in flags {
        if !cfg!(windows) && matches!(flag.as_str(), "--gpu=d3d12" | "--apu=xaudio2") {
            continue;
        }
        cmd.arg(flag);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    Ok((cmd, xenia, build))
}

fn launch_game(ui: &AppWindow, state: &Shared, view_index: i32) {
    let idx = view_index as usize;
    let (row, settings) = {
        let st = state.lock().unwrap();
        if st.running.is_some() {
            drop(st);
            crate::sound::play(Sfx::Error);
            ui.set_status_message("A game is already running".into());
            return;
        }
        if idx >= st.view.len() {
            return;
        }
        (st.rows[st.view[idx]].clone(), st.settings.clone())
    };

    let (mut cmd, xenia, _build) = match game_command(&row, &settings) {
        Ok(launch) => launch,
        Err(message) => {
            crate::sound::play(Sfx::Error);
            ui.set_status_message(message.into());
            return;
        }
    };

    // Xenia logs to stdout by default (`log_to_stdout`). Read it to learn the
    // game's module hashes, which decide the patch files Xenia applies.
    cmd.stdout(std::process::Stdio::piped());

    let started_at = Instant::now();
    let title = row.title.clone().unwrap_or_else(|| "game".to_string());
    let row_id = row.id;

    match cmd.spawn() {
        Ok(mut child) => {
            let pid = child.id();
            // The launch swell plays out, then Xenia gets the audio device
            // to itself until the dashboard is used again.
            crate::sound::play(Sfx::Launch);
            crate::sound::suspend();
            let module_hashes = Arc::new(Mutex::new(Vec::new()));
            if let Some(stdout) = child.stdout.take() {
                // The reader finishes on its own when Xenia's output closes.
                let _ = watch_xenia_log(stdout, Arc::clone(&module_hashes));
            }
            {
                let mut st = state.lock().unwrap();
                if let Err(e) = st.cache.record_launch(row_id, now_unix()) {
                    eprintln!("xenia360: could not record game launch: {e}");
                }
                st.running = Some(RunningGame {
                    pid,
                    row_id,
                    title: title.clone(),
                    started_at,
                    close_pending: false,
                });
            }
            // Keep the exit combo live for this session.
            let combo = state.lock().unwrap().settings.exit_combo.clone();
            let mask = crate::controller::combo_mask(&combo).unwrap_or(0);
            state.lock().unwrap().combo_mask.store(mask, Ordering::Relaxed);
            // Minimize the dashboard; Xenia gets the screen (and the
            // controller — dashboard polling keeps shared access).
            ui.window().set_minimized(true);
            ui.set_status_message(format!("Launching {title} — hold {combo} to close the game").into());

            // Wait for Xenia to exit, then restore the dashboard. The
            // blocking wait is parked on Tokio's blocking pool (rule 6),
            // not a dedicated OS thread.
            let weak: Weak<AppWindow> = ui.as_weak();
            let state = Arc::clone(state);
            let rt = state.lock().unwrap().rt.clone();
            rt.spawn(async move {
                let outcome = tokio::task::spawn_blocking(move || {
                    let outcome = child.wait();
                    #[cfg(target_os = "linux")]
                    if outcome.is_ok() {
                        emulator::restore_dashboard();
                    }
                    outcome
                })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|wait| wait.map_err(|e| e.to_string()));
                let hashes = std::mem::take(&mut *module_hashes.lock().unwrap());
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    on_game_exit(&ui, &state, outcome, hashes);
                });
            });
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("xenia360: launch denied for {}: {e}", xenia.display());
            crate::sound::play(Sfx::Error);
            ui.set_status_message("The system blocked Xenia from running. Choose another executable in Settings.".into());
        }
        Err(e) => {
            crate::sound::play(Sfx::Error);
            ui.set_status_message(format!("Failed to launch Xenia: {e}").into());
        }
    }
}

/// Pass Xenia's log through to the dashboard's stdout, as before it was
/// piped, and collect each `Module Hash:` it reports. Reads to the end so
/// Xenia never blocks on a full pipe, even if the dashboard's own stdout is
/// closed.
fn watch_xenia_log(
    stdout: std::process::ChildStdout,
    hashes: Arc<Mutex<Vec<u64>>>,
) -> Option<std::thread::JoinHandle<()>> {
    use std::io::{BufRead, Write};
    let spawned = std::thread::Builder::new().name("xenia-log".into()).spawn(move || {
        let mut reader = std::io::BufReader::new(stdout);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let _ = std::io::stdout().lock().write_all(&line);
            if let Some(hash) = emulator::patches::module_hash_from_log(&String::from_utf8_lossy(&line)) {
                let mut hashes = hashes.lock().unwrap();
                if !hashes.contains(&hash) {
                    hashes.push(hash);
                }
            }
        }
    });
    spawned.map_err(|e| eprintln!("xenia360: could not read Xenia's log: {e}")).ok()
}

#[cfg(all(test, unix))]
mod xenia_log_tests {
    use super::*;

    #[test]
    fn collects_module_hashes_from_a_running_process() {
        let mut child = Command::new("sh")
            .args(["-c", "printf 'i> Loading module GAME:\\default.xex\\nModule Hash: BDB97753374D520A\\n\
                Module Hash: FFFFFFFFFFFFFFFF\\nModule Hash: 00000000000000AA\\nModule Hash: BDB97753374D520A\\n'"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let hashes = Arc::new(Mutex::new(Vec::new()));
        let reader = watch_xenia_log(child.stdout.take().unwrap(), Arc::clone(&hashes)).unwrap();
        assert!(child.wait().unwrap().success());
        reader.join().unwrap();
        assert_eq!(*hashes.lock().unwrap(), [0xBDB9_7753_374D_520A, 0xAA]);
    }
}

/// Xenia exited: account playtime, record the module hashes it reported,
/// restore the dashboard, refresh the library.
fn on_game_exit(
    ui: &AppWindow,
    state: &Shared,
    outcome: Result<std::process::ExitStatus, String>,
    module_hashes: Vec<u64>,
) {
    let (title, elapsed, title_id) = {
        let mut st = state.lock().unwrap();
        match st.running.take() {
            Some(r) => {
                let title_id = st.rows.iter().find(|row| row.id == r.row_id).and_then(|row| row.title_id.clone());
                let elapsed = i64::try_from(r.started_at.elapsed().as_secs()).unwrap_or(i64::MAX);
                if let Err(e) = st.cache.add_playtime(r.row_id, elapsed) {
                    eprintln!("xenia360: playtime update failed: {e}");
                }
                // A run that ended before loading the game reports nothing;
                // keep what an earlier run recorded.
                if !module_hashes.is_empty()
                    && let Err(e) = st.cache.set_module_hashes(r.row_id, &module_hashes)
                {
                    eprintln!("xenia360: could not record the game's module hashes: {e}");
                }
                (r.title, elapsed, title_id)
            }
            None => return,
        }
    };
    // Back up the game's saves now that Xenia has written them (skipped when
    // nothing changed since the last backup).
    if let Some(title_id) = title_id.filter(|t| t.len() == 8) {
        backup_saves(ui, state, title_id.to_ascii_uppercase(), false);
    }
    refresh_gamerscore(ui, state);
    // Restore the dashboard (the previously selected game stays selected).
    ui.window().set_minimized(false);
    let message = match outcome {
        Ok(status) if status.success() => {
            format!("{title} stopped — {} played", format_duration(elapsed))
        }
        Ok(status) => format!("Xenia exited during {title} ({status})"),
        Err(error) => format!("Could not track Xenia closing: {error}"),
    };
    ui.set_status_message(message.into());
    refresh_library(ui, state);
}

/// Request that the emulator close its window when the exit combo is pressed.
fn close_running_game(ui: &AppWindow, state: &Shared) {
    let (pid, started_at, runtime) = {
        let mut st = state.lock().unwrap();
        let Some(game) = st.running.as_mut() else { return };
        if game.close_pending {
            return;
        }
        game.close_pending = true;
        (game.pid, game.started_at, st.rt.clone())
    };
    ui.set_status_message("Closing game…".into());

    let weak = ui.as_weak();
    let state = Arc::clone(state);
    runtime.spawn_blocking(move || {
        if !state.lock().unwrap().running.as_ref().is_some_and(|game| {
            game.pid == pid && game.started_at == started_at
        }) {
            return;
        }
        let sent = emulator::close_gracefully(pid);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let mut st = state.lock().unwrap();
            let Some(game) = st.running.as_mut().filter(|game| {
                game.pid == pid && game.started_at == started_at
            }) else { return };
            game.close_pending = false;
            drop(st);
            if !sent {
                ui.set_status_message("Could not close the game automatically — close it manually".into());
            }
        });
    });
}

/// Human-readable duration: "45s", "12m 30s", "2h 5m".
fn format_duration(seconds: i64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {:02}m", seconds / 3600, (seconds % 3600) / 60)
    }
}

// ---------------------------------------------------------------------------
// Callback wiring
// ---------------------------------------------------------------------------

/// Toggle favorite on the game at `view_index` (details panel + controller).
fn do_toggle_favorite(ui: &AppWindow, state: &Shared, view_index: i32) {
    let idx = view_index as usize;
    {
        let st = state.lock().unwrap();
        let Some(&row_index) = st.view.get(idx) else {
            return;
        };
        let row = &st.rows[row_index];
        if let Err(e) = st.cache.set_favorite(row.id, !row.favorite) {
            eprintln!("xenia360: favorite update failed: {e}");
            ui.set_status_message("Could not update favorite".into());
            return;
        }
    }
    refresh_library(ui, state);
}

/// Settings row 1: pick a library folder (native dialog via Tokio blocking
/// pool — rfd dialogs block the calling thread).
fn action_add_library_folder(state: &Shared, weak: &Weak<AppWindow>) {
    let Some(ui) = weak.upgrade() else { return };
    pick_path(&ui, state, "Add a games folder", Want::Folder, |ui, state, folder| {
        {
            let mut st = state.lock().unwrap();
            if !st.settings.library_dirs.contains(&folder) {
                st.settings.library_dirs.push(folder.clone());
            }
            if let Err(e) = st.settings.save(&st.cache) {
                eprintln!("xenia360: settings save failed: {e}");
            }
        }
        ui.set_status_message(format!("Added {}", folder.display()).into());
        scan_dirs_async(ui, Arc::clone(state));
    });
}

type PathChosen = Box<dyn FnOnce(&AppWindow, &Shared, PathBuf) + Send>;

/// Open the in-app browser; `done` runs if something is chosen.
fn pick_path(
    ui: &AppWindow,
    state: &Shared,
    title: &str,
    want: Want,
    done: impl FnOnce(&AppWindow, &Shared, PathBuf) + Send + 'static,
) {
    let mut st = state.lock().unwrap();
    let browser = browser::Browser::new(want, browser::places(&st.settings.library_dirs));
    show_browser(ui, &browser, 0);
    st.path_pick = Some((browser, Box::new(done)));
    drop(st);
    ui.set_browser_title(title.into());
    ui.set_browser_open(true);
}

fn show_browser(ui: &AppWindow, browser: &browser::Browser, focus: usize) {
    let rows: Vec<BrowserRow> = browser
        .entries()
        .iter()
        .map(|entry| BrowserRow {
            label: entry.label().into(),
            kind: match entry {
                browser::Entry::Use => 0,
                browser::Entry::Open { .. } => 1,
                browser::Entry::File { .. } => 2,
            },
        })
        .collect();
    ui.set_browser_rows(ModelRc::new(VecModel::from(rows)));
    ui.set_browser_path(browser.dir().map(|dir| dir.display().to_string()).unwrap_or_default().into());
    ui.set_browser_focus(focus as i32);
}

fn close_browser(ui: &AppWindow, state: &Shared) {
    state.lock().unwrap().path_pick = None;
    ui.set_browser_open(false);
}

fn activate_browser_row(ui: &AppWindow, state: &Shared, index: i32) {
    let mut st = state.lock().unwrap();
    let Some((browser, _)) = st.path_pick.as_mut() else { return };
    match usize::try_from(index).ok().and_then(|i| browser.activate(i)) {
        Some(browser::Step::Moved) => show_browser(ui, browser, 0),
        Some(browser::Step::Chosen(path)) => {
            let picked = st.path_pick.take();
            drop(st);
            ui.set_browser_open(false);
            if let Some((_, done)) = picked {
                done(ui, state, path);
            }
        }
        None => {}
    }
}

/// B in the browser: back one step, or close it at the start.
fn browser_back(ui: &AppWindow, state: &Shared) {
    let mut st = state.lock().unwrap();
    let Some((browser, _)) = st.path_pick.as_mut() else { return };
    match browser.back() {
        Some(focus) => show_browser(ui, browser, focus),
        None => {
            drop(st);
            close_browser(ui, state);
        }
    }
}

/// A newer tag for `build` than the installed one, if the startup check found one.
fn pending_update(build: Build, installed: &str) -> Option<String> {
    if build != Build::Edge {
        return None;
    }
    EDGE_UPDATE.lock().unwrap().clone().filter(|tag| tag != installed)
}

/// The newest Xenia Nexus tag, when it differs from the installed one.
static EDGE_UPDATE: Mutex<Option<String>> = Mutex::new(None);

/// Ask GitHub once at startup whether a newer Xenia Nexus exists. It only
/// announces the update (Settings row, Guide row, a toast); installing stays a
/// press of Update Xenia Edge.
fn check_edge_update(state: &Shared, weak: &Weak<AppWindow>) {
    let (installed, rt) = {
        let st = state.lock().unwrap();
        (st.settings.install(Build::Edge).version.clone(), st.rt.clone())
    };
    let Some(installed) = installed else { return };
    let weak = weak.clone();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let latest = emulator::download::download_client()
            .and_then(|client| emulator::download::latest_release(&client, Build::Edge));
        let Ok(release) = latest else { return };
        if release.tag == installed {
            return;
        }
        *EDGE_UPDATE.lock().unwrap() = Some(release.tag.clone());
        let message = format!("Xenia Nexus {} is available. Update it from Settings.", release.tag);
        let _ = weak.clone().upgrade_in_event_loop(move |ui| {
            sync_build_settings(&ui, &state.lock().unwrap().settings);
            toast_after_boot(ui.as_weak(), message);
        });
    });
}

/// A toast set during the boot animation would expire before it shows.
fn toast_after_boot(weak: Weak<AppWindow>, message: String) {
    let Some(ui) = weak.upgrade() else { return };
    if ui.get_boot_active() {
        slint::Timer::single_shot(std::time::Duration::from_secs(1), move || toast_after_boot(weak, message));
    } else {
        ui.set_status_message(message.into());
    }
}

fn sync_build_settings(ui: &AppWindow, settings: &AppSettings) {
    let active = settings.active_build;
    let path = settings.build_path(active).filter(|p| emulator::detect::is_launchable(p));
    ui.set_xenia_path(path.map(|p| p.display().to_string()).unwrap_or_default().into());
    ui.set_xenia_build(active.label().into());
    let label = |build| {
        if !settings.build_path(build).is_some_and(emulator::detect::is_launchable) {
            return "Install".to_string();
        }
        match &settings.install(build).version {
            Some(tag) => match pending_update(build, tag) {
                Some(new) => format!("{tag} · Update available ({new})"),
                None => format!("{tag} · Check for update"),
            },
            None => "Check for update".to_string(),
        }
    };
    ui.set_canary_update(label(Build::Canary).into());
    ui.set_edge_update(label(Build::Edge).into());
    let short = |build| {
        if !settings.build_path(build).is_some_and(emulator::detect::is_launchable) {
            return "Install".to_string();
        }
        let version = settings.install(build).version.clone();
        if version.as_deref().and_then(|tag| pending_update(build, tag)).is_some() {
            return "Update available".to_string();
        }
        version.unwrap_or_else(|| "Update".to_string())
    };
    ui.set_canary_short(short(Build::Canary).into());
    ui.set_edge_short(short(Build::Edge).into());
    let selected = settings.offline_profile.as_ref().filter(|_| settings.use_offline_profile);
    ui.set_offline_profile(selected.map(|profile| profile.name.as_str()).unwrap_or("Emulator default").into());
    ui.set_player_name(selected.map(|profile| profile.name.as_str()).unwrap_or("Player 1").into());
}

fn toggle_offline_profile(ui: &AppWindow, state: &Shared) {
    let mut st = state.lock().unwrap();
    if st.settings.offline_profile.is_none() {
        drop(st);
        ui.set_settings_focus(14);
        activate_settings_row(ui, state);
        return;
    }
    st.settings.use_offline_profile = !st.settings.use_offline_profile;
    if let Err(error) = st.settings.save(&st.cache) {
        ui.set_status_message(format!("Could not save profile selection: {error}").into());
    }
    sync_build_settings(ui, &st.settings);
    drop(st);
    refresh_gamerscore(ui, state);
}

fn switch_xenia_build(ui: &AppWindow, state: &Shared) {
    if emulator::nexus::edge_only() {
        return;
    }
    let mut st = state.lock().unwrap();
    st.settings.active_build = st.settings.active_build.other();
    if let Err(error) = st.settings.save(&st.cache) {
        ui.set_status_message(format!("Could not save emulator selection: {error}").into());
    }
    sync_build_settings(ui, &st.settings);
    drop(st);
    refresh_gamerscore(ui, state);
}

fn action_download_xenia(state: &Shared, weak: &Weak<AppWindow>, build: Build) {
    if emulator::bundled::is_active() || (emulator::nexus::ACTIVE && build == Build::Canary) {
        return;
    }
    let (saved, portable_root, rt) = {
        let mut st = state.lock().unwrap();
        if st.xenia_downloading {
            return;
        }
        st.xenia_downloading = true;
        let saved = st.settings.build_path(build).filter(|p| emulator::detect::is_launchable(p))
            .and(st.settings.install(build).version.clone());
        (saved, st.settings.storage_override(build), st.rt.clone())
    };
    let name = build.label();
    if let Some(ui) = weak.upgrade() {
        ui.set_xenia_downloading(true);
        ui.set_updating_build(name.into());
        ui.set_xenia_download_progress(0.0);
        ui.set_xenia_download_status(format!("Checking {name}…").into());
    }

    let state = Arc::clone(state);
    let weak = weak.clone();
    rt.spawn_blocking(move || {
        let outcome = (|| -> Result<_, String> {
            let client = emulator::download::download_client()?;
            let release = emulator::download::latest_release(&client, build)?;
            if saved.as_deref() == Some(&release.tag) {
                return Ok(None);
            }
            let dest = app_data_dir().join("xenia");
            let mut last = -1.0f64;
            let path = emulator::download::install(&client, &release, &dest, |frac| {
                if frac - last >= 0.01 {
                    last = frac;
                    let pct = (frac * 100.0).round();
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        ui.set_xenia_download_progress(frac as f32);
                        ui.set_xenia_download_status(format!("Downloading {name}… {pct}%").into());
                    });
                }
            })?;
            Ok(Some((release.tag, path)))
        })();

        let _ = weak.upgrade_in_event_loop(move |ui| {
            let mut st = state.lock().unwrap();
            st.xenia_downloading = false;
            let message = match outcome {
                Ok(Some((tag, path))) => {
                    if build == Build::Edge {
                        *EDGE_UPDATE.lock().unwrap() = None;
                    }
                    st.settings.set_build(build, path, InstalledBuild {
                        version: Some(tag.clone()),
                        portable_root,
                    });
                    match st.settings.save(&st.cache) {
                        Ok(()) => format!("{name} {tag} installed"),
                        Err(error) => format!("{name} installed. Could not save settings: {error}"),
                    }
                }
                Ok(None) => format!("{name} is up to date"),
                Err(error) => format!("{name} update failed: {error}"),
            };
            sync_build_settings(&ui, &st.settings);
            ui.set_status_message(message.into());
            ui.set_xenia_downloading(false);
            ui.set_updating_build("".into());
            ui.set_xenia_download_progress(0.0);
            ui.set_xenia_download_status("".into());
        });
    });
}

fn action_choose_xenia(state: &Shared, weak: &Weak<AppWindow>) {
    if emulator::bundled::is_active() {
        return;
    }
    let current = {
        let st = state.lock().unwrap();
        if st.xenia_downloading {
            return;
        }
        st.settings.build_path(st.settings.active_build).map(Path::to_path_buf)
    };
    let weak2 = weak.clone();
    let state2 = Arc::clone(state);
    let rt = state.lock().unwrap().rt.clone();
    rt.spawn_blocking(move || {
        let mut dlg = rfd::FileDialog::new();
        if let Some(p) = &current {
            if let Some(parent) = p.parent() {
                dlg = dlg.set_directory(parent);
            }
        }
        // Linux builds ship as AppImages; Windows builds as .exe.
        #[cfg(not(windows))]
        {
            dlg = dlg.add_filter("Xenia Canary", &["AppImage"]);
        }
        let dlg = dlg.add_filter("Xenia", &["exe"]);
        if let Some(file) = dlg.pick_file() {
            let looks_like_xenia = emulator::detect::is_xenia_exe(&file);
            let launchable = emulator::detect::is_launchable(&file);
            let _ = weak2.upgrade_in_event_loop(move |ui| {
                if !launchable {
                    ui.set_status_message("Choose an executable Xenia build or use Download in Settings.".into());
                    return;
                }
                {
                    let mut st = state2.lock().unwrap();
                    let build = if emulator::nexus::ACTIVE || emulator::detect::is_edge(&file) { Build::Edge } else if looks_like_xenia {
                        Build::Canary
                    } else {
                        st.settings.active_build
                    };
                    st.settings.active_build = build;
                    st.settings.set_build(build, file, InstalledBuild::default());
                    sync_build_settings(&ui, &st.settings);
                    if let Err(e) = st.settings.save(&st.cache) {
                        eprintln!("xenia360: settings save failed: {e}");
                    }
                }
                ui.set_status_message(if looks_like_xenia {
                    "Emulator configured".into()
                } else {
                    "Configured (file name doesn't match a known Xenia build — using it anyway)".into()
                });
            });
        }
    });
}

/// Settings row 2: rescan all library directories.
fn action_rescan(state: &Shared, weak: &Weak<AppWindow>) {
    let Some(ui) = weak.upgrade() else { return };
    ui.set_status_message("Rescanning…".into());
    scan_dirs_async(&ui, Arc::clone(state));
}

/// Settings row 3: cycle the game-exit combo through the presets.
fn action_cycle_exit_combo(state: &Shared, weak: &Weak<AppWindow>) {
    let Some(ui) = weak.upgrade() else { return };
    // Presets cycled in order; the first entry is the default.
    const PRESETS: [&str; 4] = ["LB+RB+X", "LB+RB+B", "LB+RB+Y", "BACK+START"];
    let next = {
        let mut st = state.lock().unwrap();
        let cur = st.settings.exit_combo.as_str();
        let pos = PRESETS.iter().position(|p| *p == cur).unwrap_or(0);
        let candidate = PRESETS[(pos + 1) % PRESETS.len()].to_string();
        st.settings.exit_combo = candidate.clone();
        if let Err(e) = st.settings.save(&st.cache) {
            eprintln!("xenia360: settings save failed: {e}");
        }
        // Keep the controller backend in sync immediately.
        let mask = crate::controller::combo_mask(&candidate).unwrap_or(0);
        st.combo_mask.store(mask, Ordering::Relaxed);
        candidate
    };
    ui.set_exit_combo(next.clone().into());
    ui.set_status_message(format!("Exit combo set to {next}").into());
}

/// Settings row 4: cycle the library sort order (persisted).
fn action_cycle_sort(state: &Shared, weak: &Weak<AppWindow>) {
    let Some(ui) = weak.upgrade() else { return };
    let next = {
        let mut st = state.lock().unwrap();
        st.settings.sort_mode = st.settings.sort_mode.next();
        if let Err(e) = st.settings.save(&st.cache) {
            eprintln!("xenia360: settings save failed: {e}");
        }
        st.settings.sort_mode
    };
    ui.set_sort_mode_text(next.label().into());
    ui.set_status_message(format!("Sort: {}", next.label()).into());
    apply_filter(&ui, state);
}

/// Import cover artwork for a library row: native file dialog + copy on the
/// Tokio blocking pool, then refresh the UI. Shared by the UI button and the
/// game page's controller focus row.
fn do_import_cover(index: i32, weak: &Weak<AppWindow>, state: &Shared) {
    // Only proceed while the UI is alive; the dialog runs on a worker
    // thread and re-acquires the UI via `weak2` afterwards.
    if weak.upgrade().is_none() {
        return;
    }
    let idx = index as usize;
    let (row_id, stem) = {
        let st = state.lock().unwrap();
        if idx >= st.view.len() {
            return;
        }
        let row = &st.rows[st.view[idx]];
        let stem = row.title_id.clone().unwrap_or_else(|| row.id.to_string());
        (row.id, stem)
    };
    let weak2 = weak.clone();
    let state2 = Arc::clone(state);
    let rt = state.lock().unwrap().rt.clone();
    let images = Want::File(&["jpg", "jpeg", "png", "webp"]);
    let Some(ui) = weak.upgrade() else { return };
    pick_path(&ui, state, "Choose cover art", images, move |_, _, file| {
    // File copy → Tokio blocking pool.
    rt.spawn_blocking(move || {
        let dir = app_data_dir().join("artwork");
        let ext = file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("jpg")
            .to_ascii_lowercase();
        let dest = dir.join(format!("{}_manual.{}", stem, ext));
        let result = std::fs::create_dir_all(&dir).and_then(|()| {
            if file == dest {
                return Ok(());
            }
            std::fs::copy(&file, &dest).map(|_| ())
        });
        let _ = weak2.upgrade_in_event_loop(move |ui| {
            if let Err(e) = result {
                ui.set_status_message(format!("Could not import artwork: {e}").into());
                return;
            }
            let saved = state2.lock().unwrap().cache
                .set_artwork(row_id, Some(&dest.to_string_lossy()), None);
            metadata::bump_image_generation();
            if let Err(e) = saved {
                ui.set_status_message(format!("Could not save imported artwork: {e}").into());
                return;
            }
            ui.set_status_message("Cover imported".into());
            refresh_library(&ui, &state2);
        });
    });
    });
}

fn wire_callbacks(ui: &AppWindow, state: Shared) {
    let weak: Weak<AppWindow> = ui.as_weak();

    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_exit_decided(move |exit| {
            if let Some(ui) = weak.upgrade() {
                answer_exit(&ui, &state, exit);
            }
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_guide_requested(move || {
            if let Some(ui) = weak.upgrade() {
                handle_controller_event(&ui, &state, ControllerEvent::Back);
            }
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_background_wanted(move |path| {
            if let Some(ui) = weak.upgrade() {
                request_background(&ui, &state, path.to_string());
            }
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_guide_activated(move |action| {
            if let Some(ui) = weak.upgrade() {
                activate_guide(&ui, &state, action);
            }
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_library_scrolled(move |delta| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_exit_open() || ui.get_guide_open() || text_entry_open(&ui)
                || ui.get_details_open() || ui.get_xs_open() {
                return;
            }
            if ui.get_section_index() == 0 {
                home_focus_move(&ui, &state, delta, 0);
            } else {
                move_selection_vertical(&ui, delta);
            }
        });
    }

    // --- Game activation ----------------------------------------------------
    {
        let weak = weak.clone();
        ui.on_game_activated(move |index| {
            let Some(ui) = weak.upgrade() else { return };
            // Card press → the game's info window (play / per-game settings
            // inside), not a direct launch.
            ui.set_selected_index(index);
            ui.set_details_open(true);
        });
    }

    // --- Launch from the game window's PLAY button ---------------------------
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_launch_selected(move || {
            let Some(ui) = weak.upgrade() else { return };
            launch_game(&ui, &state, ui.get_selected_index());
        });
    }

    // --- Section switching --------------------------------------------------
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_section_changed(move |section| {
            let Some(ui) = weak.upgrade() else { return };
            open_section(&ui, &state, section);
        });
    }

    // --- Search -------------------------------------------------------------
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_keyboard_char(move |ch| {
            let Some(ui) = weak.upgrade() else { return };
            text_input(&state, &ui, &kb_char(&ui, ch.as_str()));
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_search_cancelled(move || {
            let Some(ui) = weak.upgrade() else { return };
            cancel_text_input(&ui, &state);
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_profile_submit(move || {
            if let Some(ui) = weak.upgrade() {
                create_offline_profile(&ui, &state);
            }
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_value_submit(move || {
            if let Some(ui) = weak.upgrade() {
                value_submit(&ui, &state);
            }
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_gp_chosen(move |index| {
            let Some(ui) = weak.upgrade() else { return };
            crate::sound::play(Sfx::Select);
            choose_gamerpic(&ui, &state, index);
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_gamerpic_requested(move || {
            let Some(ui) = weak.upgrade() else { return };
            if !ui.get_gp_open() {
                crate::sound::play(Sfx::Select);
                open_gamerpic_picker(&ui, &state);
            }
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_browser_activated(move |index| {
            let Some(ui) = weak.upgrade() else { return };
            crate::sound::play(Sfx::Select);
            activate_browser_row(&ui, &state, index);
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_browser_dismissed(move || {
            let Some(ui) = weak.upgrade() else { return };
            crate::sound::play(Sfx::Back);
            close_browser(&ui, &state);
        });
    }
    {
        // A toast that appears on its own (a download finished, a controller
        // connected) chimes; one that answers a button press already had
        // that press's sound.
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_toast_appeared(move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_boot_active() || state.lock().unwrap().running.is_some() {
                return;
            }
            if !crate::sound::played_within(std::time::Duration::from_millis(400)) {
                crate::sound::play(Sfx::Notify);
            }
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_extra_setting_activated(move |row| {
            if let Some(ui) = weak.upgrade() {
                ui.set_settings_focus(row);
                activate_settings_row(&ui, &state);
            }
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_back_requested(move || {
            let Some(ui) = weak.upgrade() else { return };
            handle_controller_event(&ui, &state, ControllerEvent::B);
        });
    }
    {
        let weak = weak.clone();
        ui.on_search_submitted(move |_q| {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_status_message(String::new().into());
        });
    }

    // --- Details / favorites -------------------------------------------------
    {
        let weak = weak.clone();
        ui.on_game_details(move |_index| {
            let Some(ui) = weak.upgrade() else { return };
            toggle_details(&ui);
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_favorite_toggled(move |index| {
            let Some(ui) = weak.upgrade() else { return };
            do_toggle_favorite(&ui, &state, index);
        });
    }
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_steam_toggled(move |index| {
            let Some(ui) = weak.upgrade() else { return };
            if index >= 0 {
                steam_game(&ui, &state, index as usize);
            }
        });
    }

    // --- Details: manual artwork import (offline fallback) ------------------
    // Copies a local image into the artwork cache and points the game at it —
    // the fallback when marketplace coverage is gone (404s are common).
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_import_cover(move |index| do_import_cover(index, &weak, &state));
    }

    // --- Details: cycle a per-game emulator override -------------------------
    {
        let weak_x = weak.clone();
        let state_x = Arc::clone(&state);
        ui.on_xs_row_clicked(move |i| {
            let Some(ui) = weak_x.upgrade() else { return };
            if ui.get_xs_focus() == i {
                xs_change(&ui, &state_x, i, false);
            } else {
                ui.set_xs_focus(i);
            }
        });
        let weak_x = weak.clone();
        let state_x = Arc::clone(&state);
        ui.on_xs_tab_clicked(move |tab| {
            let Some(ui) = weak_x.upgrade() else { return };
            xs_switch_tab(&ui, &state_x, tab);
        });
        let weak_x = weak.clone();
        let state_x = Arc::clone(&state);
        ui.on_xs_reset(move || {
            let Some(ui) = weak_x.upgrade() else { return };
            xs_change(&ui, &state_x, ui.get_xs_focus(), true);
        });
        let weak_x = weak.clone();
        let state_x = Arc::clone(&state);
        ui.on_xs_advanced_toggled(move || {
            let Some(ui) = weak_x.upgrade() else { return };
            xs_toggle_advanced(&ui, &state_x);
        });
        let weak = weak.clone();
        let state = Arc::clone(&state);
        let weak_h = weak.clone();
        let state_h = Arc::clone(&state);
        ui.on_home_tile_clicked(move |shelf, item| {
            let Some(ui) = weak_h.upgrade() else { return };
            home_tile_clicked(&ui, &state_h, shelf, item);
        });
        let weak_r = weak.clone();
        let state_r = Arc::clone(&state);
        ui.on_row_clicked(move |idx| {
            let Some(ui) = weak_r.upgrade() else { return };
            row_clicked(&ui, &state_r, idx);
        });
        let weak_t = weak.clone();
        let state_t = Arc::clone(&state);
        ui.on_details_tab_clicked(move |tab| {
            let Some(ui) = weak_t.upgrade() else { return };
            details_switch_tab(&ui, &state_t, tab);
        });
    }

    // --- Settings: add library folder ---------------------------------------
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_choose_library_folder(move || {
            action_add_library_folder(&state, &weak);
        });
    }

    // --- Settings: choose Xenia executable -----------------------------------
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_choose_xenia(move || {
            action_choose_xenia(&state, &weak);
        });
    }

    // --- Settings: rescan -----------------------------------------------------
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_rescan_library(move || {
            action_rescan(&state, &weak);
        });
    }

    // --- View mode toggle (top-bar button) → persist --------------------------
    {
        let state = Arc::clone(&state);
        ui.on_view_mode_changed(move |mode| {
            let mut st = state.lock().unwrap();
            st.settings.view_mode_grid = mode == ViewMode::Grid;
            if let Err(e) = st.settings.save(&st.cache) {
                eprintln!("xenia360: settings save failed: {e}");
            }
        });
    }

    // --- Settings: cycle the game-exit combo ----------------------------------
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_cycle_exit_combo(move || {
            action_cycle_exit_combo(&state, &weak);
        });
    }

    // --- Settings: cycle the library sort order -------------------------------
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_cycle_sort(move || {
            action_cycle_sort(&state, &weak);
        });
    }

    // --- Settings: download + install Xenia Canary -----------------------------
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_download_xenia(move || {
            let build = state.lock().unwrap().settings.active_build;
            action_download_xenia(&state, &weak, build);
        });
    }

    // --- Physical keyboard → controller pipeline ------------------------------
    // The root FocusScope (ui/app.slint `key-scope`, granted focus via
    // `forward-focus`) delivers every key press here; `map_key` translates it
    // into the same actions the gamepad drives, so every screen works with
    // keyboard and mouse on every platform.
    {
        let weak = weak.clone();
        let state = Arc::clone(&state);
        ui.on_key_event(move |text, shift, ctrl, repeat| {
            let Some(ui) = weak.upgrade() else { return };
            // Global escape hatch: Ctrl+Q quits from anywhere (stops the
            // Slint event loop; `run` returns and main shuts the runtime
            // down — the same clean path as closing the window).
            if is_quit_combo(&text, ctrl) {
                let _ = slint::quit_event_loop();
                return;
            }
            let profile_open = ui.get_profile_open();
            let enter = text.chars().next() == Some(char::from(slint::private_unstable_api::re_exports::Key::Return));
            if profile_open && enter {
                if !repeat {
                    create_offline_profile(&ui, &state);
                }
                return;
            }
            if ui.get_value_open() && enter {
                if !repeat {
                    value_submit(&ui, &state);
                }
                return;
            }
            let search_open = text_entry_open(&ui);
            let on_home = ui.get_section_index() == 0
                && !search_open && !ui.get_details_open() && !ui.get_guide_open();
            match map_key(&text, shift, search_open) {
                KeyAction::Type(s) => text_input(&state, &ui, &s),
                KeyAction::DeleteBackward => text_input(&state, &ui, "\u{7f}"),
                KeyAction::Controller(ControllerEvent::A | ControllerEvent::B)
                    if repeat && on_home => {}
                KeyAction::Controller(ev) => handle_controller_event(&ui, &state, ev),
                KeyAction::Ignore => {}
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_sounds_follow_what_changed() {
        use ControllerEvent as E;
        let home = NavState::default();
        let moved = NavState { focus: [0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0], ..home };
        // A move that changed nothing (a list's edge) is silent.
        assert_eq!(nav_sound(E::Right, &home, &home), None);
        assert_eq!(nav_sound(E::Right, &home, &moved), Some(Sfx::Move));
        // A always confirms; B only when it closed or left something.
        assert_eq!(nav_sound(E::A, &home, &home), Some(Sfx::Select));
        assert_eq!(nav_sound(E::B, &home, &home), None);
        let details = NavState { details: true, ..home };
        assert_eq!(nav_sound(E::B, &details, &home), Some(Sfx::Back));
        assert_eq!(nav_sound(E::X, &home, &details), Some(Sfx::Select));
        // Sections whoosh; tabs inside a page click.
        let games = NavState { section: 1, ..home };
        assert_eq!(nav_sound(E::RightShoulder, &home, &games), Some(Sfx::Blade));
        let tab = NavState { focus: [0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0], ..details };
        assert_eq!(nav_sound(E::RightShoulder, &details, &tab), Some(Sfx::Tab));
        // The Guide has its own sound, and closing it is a Back.
        let guide = NavState { guide: true, ..home };
        assert_eq!(nav_sound(E::Back, &home, &guide), Some(Sfx::Guide));
        assert_eq!(nav_sound(E::Back, &guide, &home), Some(Sfx::Back));
        // Pressing through the startup animation makes no sound.
        let boot = NavState { boot: true, ..home };
        assert_eq!(nav_sound(E::A, &boot, &home), None);
        // Y favorites in place on the game page.
        assert_eq!(nav_sound(E::Y, &details, &details), Some(Sfx::Select));
        assert_eq!(nav_sound(E::Y, &home, &home), None);
    }

    #[test]
    fn emulator_row_names_the_default_and_a_missing_build() {
        let mut ovr = emulator::config::GameOverrides::default();
        let row = emulator_row(&ovr, Build::Canary, true);
        assert_eq!((row.name.as_str(), row.state.as_str(), row.enabled), ("Emulator", "Default (Xenia Canary)", false));
        ovr.cycle_emulator();
        ovr.cycle_emulator();
        assert_eq!(emulator_row(&ovr, Build::Canary, true).state.as_str(), "Xenia Edge");
        assert_eq!(emulator_row(&ovr, Build::Canary, false).state.as_str(), "Xenia Edge · not installed");
        assert!(emulator_row(&ovr, Build::Canary, true).enabled);
    }

    #[test]
    fn gamerpic_row_names_whose_picture_it_is() {
        use crate::config::GamerpicChoice;
        let star = GamerpicChoice { sha1: "x".into(), picture: Some(3) };
        let own = GamerpicChoice { sha1: "x".into(), picture: None };
        assert_eq!(gamerpic_label(Some(true), Some(&star)), (3, "Star".into()));
        assert_eq!(gamerpic_label(Some(true), Some(&own)), (-2, "Your picture".into()));
        assert_eq!(gamerpic_label(Some(false), Some(&star)), (-1, "Custom".into()));
        assert_eq!(gamerpic_label(None, Some(&star)), (-1, "None".into()));
    }

    #[test]
    fn settings_order_lists_each_row_once() {
        let mut rows = SETTINGS_ORDER.to_vec();
        rows.sort();
        rows.dedup();
        assert_eq!(rows.len(), SETTINGS_ORDER.len());
        assert!(SETTINGS_ORDER.contains(&23) && SETTINGS_ORDER.contains(&24));
    }

    #[test]
    fn keyboard_layout_covers_all_keys() {
        let total: usize = KB_ROWS.iter().sum();
        assert_eq!(total, KB_KEY_CHARS.len(), "KB_ROWS and KB_KEY_CHARS must agree");
        assert_eq!(total, 45);
    }

    #[test]
    fn kb_locate_flat_roundtrip() {
        for idx in 0..39 {
            let (row, col) = kb_locate(idx);
            assert_eq!(kb_flat(row, col), idx, "roundtrip failed at {idx}");
            assert!(col < KB_ROWS[row]);
        }
    }

    #[test]
    fn kb_special_key_positions() {
        assert_eq!(kb_locate(39), (3, 9)); // backspace ends row 3 (ZXCVBNM.-⌫)
        assert_eq!(kb_locate(43), (4, 3)); // SPACE after : / ,
        assert_eq!(kb_locate(44), (4, 4)); // DONE
        assert_eq!(KB_KEY_CHARS[39], "\u{7f}");
        assert_eq!(KB_KEY_CHARS[43], " ");
    }

    #[test]
    fn kb_row_boundaries() {
        // Row 0: digits, row 1: QWERTYUIOP, row 2: ASDFGHJKL_.
        assert_eq!(KB_KEY_CHARS[0], "1");
        assert_eq!(KB_KEY_CHARS[9], "0");
        assert_eq!(KB_KEY_CHARS[10], "Q");
        assert_eq!(KB_KEY_CHARS[19], "P");
        assert_eq!(KB_KEY_CHARS[20], "A");
        assert_eq!(KB_KEY_CHARS[28], "L");
        assert_eq!(KB_KEY_CHARS[30], "Z");
        assert_eq!(KB_KEY_CHARS[36], "M");
    }

    /// Minimal GameRow for sort tests: (id, last_played_at, playtime_secs,
    /// release_date).
    fn srow(id: i64, last_played: Option<i64>, playtime: i64, release: Option<&str>) -> GameRow {
        GameRow {
            id,
            path: format!("/games/g{id}"),
            format: "xex".into(),
            title_id: None,
            title: Some(format!("Game {id}")),
            developer: None,
            publisher: None,
            genre: None,
            description: None,
            release_date: release.map(String::from),
            compatibility: None,
            favorite: false,
            playtime_seconds: playtime,
            last_played_at: last_played,
            cover_path: None,
            background_path: None,
            overrides: None,
            module_hashes: vec![],
        }
    }

    #[cfg(unix)]
    #[test]
    fn game_command_names_the_game_and_reports_why_it_cannot_start() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let xenia = dir.path().join("xenia_edge");
        std::fs::write(&xenia, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&xenia, std::fs::Permissions::from_mode(0o755)).unwrap();
        let game = dir.path().join("game.iso");
        std::fs::write(&game, b"x").unwrap();

        let mut row = srow(1, None, 0, None);
        row.path = game.to_string_lossy().into_owned();
        let mut settings = AppSettings::default();
        settings.active_build = Build::Edge;
        settings.set_build(Build::Edge, xenia.clone(), InstalledBuild::default());

        let (cmd, path, build) = game_command(&row, &settings).unwrap();
        assert_eq!((path.as_path(), build), (xenia.as_path(), Build::Edge));
        assert_eq!(cmd.get_program(), xenia.as_os_str());
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args[0], game.as_os_str(), "the game is the first argument");

        // No emulator, and no game file: the reasons the screen shows.
        let mut none = settings.clone();
        none.set_build(Build::Edge, dir.path().join("missing"), InstalledBuild::default());
        assert!(game_command(&row, &none).unwrap_err().contains("is missing. Install it in Settings"));
        row.path = dir.path().join("gone.iso").to_string_lossy().into_owned();
        assert_eq!(game_command(&row, &settings).unwrap_err(), "Game file is missing — try rescanning");
    }

    #[test]
    fn sort_title_keeps_sql_order_except_recently_played_section() {
        // Input arrives alphabetically from SQL (indices ascending).
        let rows = vec![
            srow(0, Some(300), 0, None),
            srow(1, Some(100), 0, None),
            srow(2, None, 0, None),
        ];
        let mut view = vec![0, 1, 2];
        // Title mode, normal section: order untouched.
        sort_view(&mut view, &rows, SortMode::Title, 0);
        assert_eq!(view, vec![0, 1, 2]);
        // Title mode, Recently Played: falls back to newest-first.
        let mut view = vec![0, 1, 2];
        sort_view(&mut view, &rows, SortMode::Title, 3);
        assert_eq!(view, vec![0, 1, 2]); // 300 > 100 > none — already so
        // Shuffle the input to prove the sort actually ran.
        let mut view = vec![2, 1, 0];
        sort_view(&mut view, &rows, SortMode::Title, 3);
        assert_eq!(view, vec![0, 1, 2]);
    }

    #[test]
    fn sort_last_played_never_uses_section_fallback() {
        let rows = vec![
            srow(0, Some(100), 0, None),
            srow(1, Some(300), 0, None),
            srow(2, None, 0, None),
        ];
        let mut view = vec![0, 1, 2];
        sort_view(&mut view, &rows, SortMode::LastPlayed, 0);
        assert_eq!(view, vec![1, 0, 2]); // 300 > 100 > none
    }

    #[test]
    fn sort_playtime_most_first() {
        let rows = vec![
            srow(0, None, 60, None),
            srow(1, None, 3600, None),
            srow(2, None, 0, None),
        ];
        let mut view = vec![0, 1, 2];
        sort_view(&mut view, &rows, SortMode::Playtime, 0);
        assert_eq!(view, vec![1, 0, 2]);
    }

    #[test]
    fn sort_release_date_newest_first_undated_last() {
        let rows = vec![
            srow(0, None, 0, Some("2005-11-15")),
            srow(1, None, 0, Some("2007-05-12")),
            srow(2, None, 0, None),          // undated → last
            srow(3, None, 0, Some("2001-01-01")),
        ];
        let mut view = vec![0, 1, 2, 3];
        sort_view(&mut view, &rows, SortMode::ReleaseDate, 0);
        assert_eq!(view, vec![1, 0, 3, 2]); // 2007 > 2005 > 2001 > undated
    }

    // --- Physical keyboard mapping -------------------------------------------

    use slint::private_unstable_api::re_exports::Key;
    /// Key text for a named key (the enum→char conversion is the verified
    /// single source of truth — same values the backend puts in event.text).
    fn kt(k: Key) -> String {
        let c: char = k.into();
        c.to_string()
    }

    #[test]
    fn keys_map_to_controller_events() {
        // D-pad equivalents.
        assert_eq!(map_key(&kt(Key::UpArrow), false, false), KeyAction::Controller(ControllerEvent::Up));
        assert_eq!(map_key(&kt(Key::DownArrow), false, false), KeyAction::Controller(ControllerEvent::Down));
        assert_eq!(map_key(&kt(Key::LeftArrow), false, false), KeyAction::Controller(ControllerEvent::Left));
        assert_eq!(map_key(&kt(Key::RightArrow), false, false), KeyAction::Controller(ControllerEvent::Right));
        // A / B equivalents.
        assert_eq!(map_key(&kt(Key::Return), false, false), KeyAction::Controller(ControllerEvent::A));
        assert_eq!(map_key(&kt(Key::Escape), false, false), KeyAction::Controller(ControllerEvent::B));
        assert_eq!(map_key(&" ", false, false), KeyAction::Controller(ControllerEvent::A));
        assert_eq!(map_key(&kt(Key::Backspace), false, false), KeyAction::Controller(ControllerEvent::B));
        // Sections via Tab / Shift+Tab / Backtab.
        assert_eq!(map_key(&kt(Key::Tab), false, false), KeyAction::Controller(ControllerEvent::RightShoulder));
        assert_eq!(map_key(&kt(Key::Tab), true, false), KeyAction::Controller(ControllerEvent::LeftShoulder));
        assert_eq!(map_key(&kt(Key::Backtab), false, false), KeyAction::Controller(ControllerEvent::LeftShoulder));
        // Letter shortcuts (search closed).
        assert_eq!(map_key("x", false, false), KeyAction::Controller(ControllerEvent::X));
        assert_eq!(map_key("X", true, false), KeyAction::Controller(ControllerEvent::X));
        assert_eq!(map_key("y", false, false), KeyAction::Controller(ControllerEvent::Y));
        assert_eq!(map_key("/", false, false), KeyAction::Controller(ControllerEvent::Y));
        assert_eq!(map_key("v", false, false), KeyAction::Controller(ControllerEvent::ViewShortcut));
        assert_eq!(map_key("g", false, false), KeyAction::Controller(ControllerEvent::Back));
        // Unmapped keys are ignored.
        assert_eq!(map_key("\u{F704}", false, false), KeyAction::Ignore); // F-series/unknown PUA
        assert_eq!(map_key("", false, false), KeyAction::Ignore);
    }

    #[test]
    fn search_open_types_and_deletes() {
        // Printable text types into the query — including the letters that
        // are shortcuts while browsing, and space.
        assert_eq!(map_key("x", false, true), KeyAction::Type("x".into()));
        assert_eq!(map_key("g", false, true), KeyAction::Type("g".into()));
        assert_eq!(map_key("A", true, true), KeyAction::Type("A".into()));
        assert_eq!(map_key("é", false, true), KeyAction::Type("é".into()));
        assert_eq!(map_key(" ", false, true), KeyAction::Type(" ".into()));
        // Backspace deletes (instead of acting as B).
        assert_eq!(map_key(&kt(Key::Backspace), false, true), KeyAction::DeleteBackward);
        // Navigation keys still drive the on-screen keyboard hierarchy.
        assert_eq!(map_key(&kt(Key::UpArrow), false, true), KeyAction::Controller(ControllerEvent::Up));
        assert_eq!(map_key(&kt(Key::Return), false, true), KeyAction::Controller(ControllerEvent::A));
        assert_eq!(map_key(&kt(Key::Escape), false, true), KeyAction::Controller(ControllerEvent::B));
        // Control characters that aren't Backspace are ignored (no typing).
        assert_eq!(map_key(&kt(Key::Tab), false, true), KeyAction::Controller(ControllerEvent::RightShoulder));
    }

    #[test]
    fn ctrl_q_is_the_only_quit_combo() {
        // Ctrl+Q (either case) quits; everything else is untouched.
        assert!(is_quit_combo("q", true));
        assert!(is_quit_combo("Q", true));
        assert!(!is_quit_combo("q", false));
        assert!(!is_quit_combo("Q", false));
        assert!(!is_quit_combo("x", true));
        assert!(!is_quit_combo("", true));
        // A literal control char (e.g. some backends' Ctrl+Q text) must not
        // quit either — the combo is exactly ctrl + "q".
        assert!(!is_quit_combo("\u{11}", true));
    }
}
