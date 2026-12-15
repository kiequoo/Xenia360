# Xenia360 — Implementation Plan

Milestones are executed in order. Each milestone ends with a compiling, checked
state (native + Windows target) and a `PROGRESS.md` update.

## M0 — Project scaffolding & documentation ✅

- [x] `AGENTS.md`, `IMPLEMENTATION_PLAN.md`, `PROGRESS.md`
- [x] Cargo workspace + dependencies pinned
- [x] Minimal Slint window that opens fullscreen with NXE palette
- [x] Local verify script (`verify.sh`: check native + windows target)

## M1 — Data layer ✅

- [x] SQLite schema: games, artwork cache paths, playtime, favorites, settings
- [x] Game scanner: walk directories, detect `default.xex`, ISO, GOD packages,
      extract Title ID from XEX header / folder names
- [x] App settings persistence (library dirs, xenia path)
- [x] Unit tests for scanner + title-id parsing + cache (15 tests, all pass)

## M2 — Dashboard UI shell (NXE personality) ✅

- [x] `theme.slint`: NXE colors (green/silver/dark), typography, wave background
      (+ scrim tokens; all colors flow through the design system)
- [x] Top-level section switcher (Home / My Games / Favorites / Recently Played /
      Settings) with LB/RB + mouse, animated slide transitions
- [x] Game cover carousel: selected cover centered, fake perspective
      (scale/tilt/depth), animated selection, and a shared live wallpaper
      across the dashboard. Cover art stays within game cards and details.
- [x] Grid view toggle (top-bar button + START; persisted in settings;
      auto-scroll keeps selection in view; D-pad up/down moves by column)
- [x] Details panel (X button): cover, title, Title ID, developer, publisher,
      genre, release date, playtime, path, compatibility badge, description,
      PLAY / FAVORITE / CLOSE actions; B or outside-click closes
- [x] Search overlay (Y) with on-screen keyboard (mouse + controller
      navigable; D-pad focus model completed under M4)
- [x] 1080p/1440p/4K scaling: proportional `design-scale` (1.0 @ 1280px →
      3.0 @ 4K) on all game-art geometry + OS DPI scaling on top (Slint's
      backend applies the monitor scale factor automatically)

## M3 — Xenia emulator integration — complete

- [x] Verified real Xenia Canary CLI arguments + config layout from upstream docs
- [x] Manual xenia.exe selection (rfd dialog) + settings persistence
      (warns if the chosen file name doesn't match a known Xenia build)
- [x] Switch between Xenia Canary and Xenia Edge in Settings. Install or update
      each independently from its upstream release feed, with versioned binaries
      and download verification.
- [x] Create an offline Xbox gamertag with the dashboard keyboard. Use it for
      Player 1 in either build when they share a content directory, or use the
      emulator's default sign-in. Keep existing profiles and saves in place.
- [x] Basic launch: spawn `xenia.exe <game-path>`, record launch time
- [x] Auto-detect xenia.exe: portable-build heuristic over Program Files /
      LOCALAPPDATA / APPDATA / USERPROFILE + Xenia/Desktop/Downloads/Documents
      subdirs, looking for `xenia_canary.exe` / `xenia-canary.exe` / `xenia.exe`
      (Canary is portable — no registry/installer exists to query)
- [x] Process monitoring: dashboard minimizes on launch; a waiter thread
      accounts playtime (`add_playtime`) on exit, restores the window, and
      refreshes the library. The previously selected game stays selected.
      Double-launch guard while a game runs.
- [x] Configurable exit combo (spec item from M4, implemented here): hold
      `LB+RB+X` (default; cycles LB+RB+X / LB+RB+B / LB+RB+Y / BACK+START in
      Settings, persisted) during gameplay to request a graceful close from
      the game's window. Windows sends `WM_CLOSE`, KDE Wayland uses KWin's
      window close action, and X11 uses `WM_DELETE_WINDOW`. The mask is shared
      with the XInput and evdev threads so Settings changes apply on the next
      poll. The combo fires once per hold and re-arms on release. KWin also
      restores and focuses the dashboard when Xenia exits.
- [x] Per-game config overlays (source-verified, session 8): Xenia rewrites
      config files on startup **and** on every exit (`SaveConfig` writes all
      non-transient cvars to `config_path`; a `--config` target becomes
      `config_path`), so authoring any TOML — global, per-game, or `--config`
      target — would be clobbered or clobber the user. Overlays are therefore
      **per-launch CLI flags only** (fullscreen / vsync / gpu; verified cxxopts
      syntax + case-sensitive `--gpu` values `[any, d3d12, vulkan, null]`),
      stored as JSON in the SQLite `games.overrides` column, cycled in the
      details panel. Dashboard settings never write emulator TOML files.
- [x] Global Settings includes explicit 1× through 4× internal render scale,
      FPS display, and aspect-ratio preservation as launch overrides.
- [x] Xenia settings page (Settings › Xenia settings): 37 verified options
      in five category tabs with help text, global and per game; flags are
      filtered to the options the launched build has (Canary vs Edge).
- [x] Patch integration (source-verified, session 8): patches are hardwired to
      `<storage_root>/patches/` (= exe dir in default portable mode); no
      `--patch_dir` flag exists. Filenames must match
      `^[A-Fa-f0-9]{8}.*\.patch\.toml$`; `is_enabled` defaults to false.
      Integration is read-only: `scan_patch_directory` maps Title ID → file
      count and the details panel reports "N patch file(s) found — enable in
      Xenia". The frontend never edits or enables patches.

- [x] Title updates online: look up a game's title updates on XboxUnity by
      Title ID + media ID, download, verify (content ID / header hash) and
      install them into Xenia's content folder from the game page.
- [x] Achievements viewer: the game page's Achievements tab reads the
      profile's GPD files (read-only); the header shows the gamerscore.
- [x] Profile and save export/import as zip archives (Settings and the
      game page's Saves tab), checked before extracting, backing up first.
- [x] Steam library artwork (portrait, banner, hero, logo) for the
      Xenia360 shortcut, original art from logo.svg.
- [x] Interface sounds (synthesised, Settings volume) and gamer pictures
      (original gallery or own picture, written as Xenia's profile tiles).
- [x] Achievements from the game's own files (before playing), game icon
      and name as the offline fallback, `.zar` and `.xiso` games.
- [x] Per-game emulator choice (Default / Xenia Canary / Xenia Edge).
- [ ] Netplay / Mousehook builds: Windows-only releases; needs a Windows
      test pass before adding.

## M4 — Controller (Windows XInput and Linux evdev) — complete

- [x] `windows` crate XInput polling loop on a dedicated thread (~125 Hz) → events into Slint
- [x] Dead zones (XINPUT 7849), directional auto-repeat (400 ms delay / 90 ms rate),
      connect/disconnect status toasts — platform-independent `ControllerProcessor`
      with 6 unit tests (runs on any host)
- [x] Linux evdev backend for compatible gamepads, with hot-plug detection,
      stick calibration, and the same dashboard focus model as Windows
- [x] Mouse and keyboard fallback on other platforms
- [x] Verified `windows` 0.101 XInput API against installed crate source
      (`Win32::UI::Input::XboxController`, xinput1_4.dll linkage)
- [x] Exit combo uses `ControllerProcessor` with the runtime-configurable
      mask and the platform window-close request from M3.
- [x] Full focus model: every screen/overlay fully navigable by D-pad/stick —
      carousel/grid browsing, on-screen keyboard (flat-index focus, A presses,
      B/Y closes), settings rows (wrap-around focus, A activates), details
      dialog (browse/play/favorite/close); mouse and controller share the same
      action implementations (session 5)
- [x] **Physical keyboard** (session 10): root `FocusScope` (`forward-focus`)
      → `map_key` → the same `ControllerEvent` pipeline, so every screen works
      with keyboard + mouse on every platform. Arrows/Enter/Escape/Tab/X/Y/V/
      `/` mapped; search overlay types printable text (named keys + control
      chars excluded via PUA-range check), Backspace deletes. This is what makes
      Linux fully operable without a gamepad. 2 mapping-table tests.

## M5 — Metadata & artwork — complete

- [x] Verified real metadata sources (live-probed 2026-12-09, findings in
      PROGRESS.md session 6): x360db (metadata), xenia-manager canary.json
      (compatibility), original Xbox Live Marketplace image server (artwork,
      partial coverage — 404s expected, manual import is the fallback)
- [x] Pluggable `MetadataProvider` trait; blocking-reqwest fetch on worker
      threads (UI never blocked); SQLite `update_metadata` (COALESCE, never
      clobbers) + disk artwork cache under `<app_data>/artwork/`; unknown
      games stay pending (offline-safe retry); provider chain shared per
      session (compat report fetched ≤ once)
- [x] Offline mode: everything served from cache; **manual artwork import**
      (details-panel ARTWORK button → file picker → artwork cache) as the
      guaranteed cover fallback
- [x] Live end-to-end verification: 3 ignored network tests pass against the
      real endpoints (x360db fetch, compat fetch, 63 KB JPEG download)

## M6 — Polish & performance — in progress

- [x] 60 FPS audit: wave drift moved to its own 100 ms timer (UI logic stays
      50 ms); verified Slint 1.19 has no transform-translate (waves must use
      `x:`); no per-frame allocations (session 7)
- [x] Error toasts: launch failures, missing xenia, missing game file,
      double-launch, close failure, scan DB errors, artwork import (session 7)
- [x] Stick dead-zone hysteresis implemented (enter 7849 / release 5849,
      perpendicular override, d-pad clears latch) — 3 tests (session 7)
- [x] QA checklist drafted: `QA_CHECKLIST.md` (Windows manual verification,
      includes M3 overrides + patch rows — session 8)
- [x] Spec-compliance audit (session 9): all background work (scans, metadata
      fetches, file dialogs, process waits) now runs on the Tokio runtime per
      rule 6 — controller I/O stays on dedicated OS threads (real-time pumps);
      dead `thiserror` dep removed, tokio features trimmed
- [x] User-selectable library sort (spec "sorting" item, session 9): settings
      row 4 cycles Title / Last Played / Playtime / Release Date, persisted;
      `sort_view` pure function + 4 tests; Recently Played keeps its
      newest-first fallback on the default mode
- [x] Windows cross-target check green on every commit (`verify.sh`:
      `x86_64-pc-windows-gnu`; MSVC target cannot be linked on the Linux dev
      host — final `x86_64-pc-windows-msvc` build happens on Windows)
- [ ] Run the QA checklist on real Windows hardware (user task — needs a
      physical machine, Xbox controller, and Xenia Canary + game titles)

## M7 — Every Xenia option, and Xenia360 updating itself

- [x] Every Xenia Canary and Xenia Edge option, for all games or one game
      (2026-12-14). `tools/gen-xenia-options.py` reads the `DEFINE_*` config
      variables from both sources and keeps an option for a build only when
      its Windows release executable has it. Output:
      `src/emulator/xenia_options/data.rs` (369 options; regenerate when the
      emulators add options). Hidden behind **Advanced settings** (Y on the
      Xenia settings page, off by default), so the pages look as before until
      it is turned on. Values are per-launch flags like the other settings.
- [x] Xenia360 updates itself (2026-12-14, `src/selfupdate.rs` +
      `src/app/update.rs`). How it works:
  - **Check.** `GET https://api.github.com/repos/xenia-360/Xenia360/releases/latest`
    (skips drafts and pre-releases); the tag `vX.Y.Z` is compared with
    `CARGO_PKG_VERSION` as numbers. Release builds check by themselves at
    most once a day (`AppSettings.update_checked_at`), 8 s after start;
    Settings › XENIA360 › Update Xenia360 checks on demand. Development
    builds never check by themselves.
  - **Prompt.** The confirm dialog with Update / Later (Later is focused),
    the version you have and the first paragraph of the release notes
    (up to 100 characters). The daily check shows it only when no game is
    running and no other prompt is open, else it posts a status line and
    the Settings row reads "X.Y.Z available · Install". Never installs
    while a game runs.
  - **Download.** The asset named `xenia360-X.Y.Z-windows-x86_64.zip` or
    `-linux-x86_64.tar.gz`, into a staging folder beside the program;
    size and GitHub's `sha256` digest are checked, and an asset without a
    digest is refused. A folder Xenia360 can't write (Program Files, a
    system package) stops here with a pointer to the releases page.
  - **Install.** Only `<folder>/xenia360(.exe)` is read from the archive,
    and it must start like a program (MZ / ELF). The running file is
    renamed to `xenia360(.exe).old`, the new one moved in, and started with
    `--updated-from X.Y.Z`. If it closes within 4 s the old file is put
    back; otherwise the old version quits. The new version says
    "Xenia360 updated from … to …" and deletes the `.old` file after 10 s
    (retrying while Windows still holds it).
  - **Release side.** Keep the asset names stable, bump `Cargo.toml` to the
    tag, and start the release notes with a short paragraph: it is what
    the prompt shows. The first release with the updater is 0.1.4, so 0.1.3
    and older users update by hand once.

## Risk register

| Risk | Mitigation |
|------|------------|
| Slint lacks 3D transforms for carousel | Fake perspective with scale/offset/opacity — proven approach |
| Linux device access varies by login session | Use the active seat's device permissions for evdev. Keyboard and mouse navigation are available across platforms. Verify XInput with a Windows-target check and an on-device test. |
| Metadata endpoints unstable | Provider trait + cache; document verified sources only |
| Xenia CLI changes | Pin to verified flags from upstream at implementation time |
