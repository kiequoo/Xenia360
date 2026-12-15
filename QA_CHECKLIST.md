# Xenia360 — Manual QA Checklist

Final-target verification steps that need a real machine + Xbox 360 titles.
Run through this after `./verify.sh` is green on the dev host. The bulk of the
checklist targets Windows (the primary platform: gamepad + Xenia launch), but
the **physical keyboard** and **Linux host** sections apply on every platform —
keyboard + mouse give full dashboard operation without a gamepad.

## 10-minute smoke run (fastest full coverage)

Do this first on any machine; it touches every subsystem that has changed
recently. Full sections below expand each step.

1. Launch the app → header, waves and **Home shelves** render (playlist rows:
   RECENTLY ADDED / RECENTLY PLAYED / FAVORITES / top genres / ALL GAMES) with
   landscape cover tiles + captions; first tile carries the focus ring;
   **no back disc** on Home.
2. Shelf navigation: Down/Up move shelves (wrapping), Left/Right move tiles;
   **the shelf stack scrolls with the selector** so the focused shelf is
   always centered in view (verified down to the last shelves); click a tile
   to focus it, click the focused tile again (or A) to open the game page.
3. Tab (or RB) ×4 → Settings: heading + EMULATOR row (Download/Browse
   centered inside the border), **XENIA SETTINGS — GLOBAL** group with six
   rows, LIBRARY rows, **FOLDER PATHS** block with full paths, CONTROLS rows.
   Wheel/drag scrolls the column on short windows.
3. On Settings, A through global rows 1–6: cycle a value on each (Fullscreen,
   VSync, GPU, Audio, Frame limit, Discord) — labels change, ring follows.
4. Back to Home (LB×4), select a game, X (or click cover) → game page opens
   with **focus on PLAY** (green ring); Back disc top-right; B closes.
5. A on PLAY → launch: toast reads "Launching <title> — hold LB+RB+X to
   close the game"; dashboard minimizes; controller works in Xenia.
6. Hold the exit combo in-game → graceful close; dashboard restores with the
   playtime toast; playtime + Recently Played updated.
7. Restart the app → global override values, exit combo, view mode, sort and
   library folders all persisted.

## Environment

- [ ] Windows 10/11, `xenia360.exe` built for `x86_64-pc-windows-msvc`
      (or `-gnu`; both are checked in CI/dev).
- [ ] At least one Xbox 360 title in a library folder (ISO / extracted XEX /
      GOD / XBLA), with a known Title ID.
- [ ] Xenia Canary installed (portable ZIP counts).
- [ ] Xbox controller paired (Bluetooth or USB).

## First run

- [ ] App opens borderless fullscreen with the NXE green/dark background and
      animated waves; no console window behind it. SVG brand logo (split orbit
      arcs + soft glow + folded-ribbon X + XENIA360 wordmark) renders top-left,
      vertically centered in the header strip; game backgrounds are darkened by
      a gradient scrim so text stays readable over light artwork.
- [ ] Section menu (HOME … SETTINGS) sits in the exact horizontal center of
      the header row and is vertically centered in the strip at every window
      width (narrow windows shrink tab font + container width so the group
      never collides with the logo / clock clusters or overflows the blade);
      logo left and clock + view control right are anchored to their edges.
- [ ] Header right side: clock + icon-only segmented view control (carousel |
      grid glyphs); clicking/keyboard-switching toggles the library view, the
      active segment lights up green, and the choice persists across restarts.
- [ ] Settings row 0 ("Xenia Canary emulator") shows an auto-detected path, or
      the download card when nothing is found. Detection probes: the app's own
      install dir (`<data>/xenia`, searched first), Program Files /
      LOCALAPPDATA / APPDATA / USERPROFILE + conventional subdirs, `$HOME`
      (`.local/bin`, `.local/share`, Desktop, …), `/usr/local/bin`, `/usr/bin`,
      `/opt`, and every `PATH` entry, for `xenia_canary.exe`,
      `xenia-canary.exe`, `xenia.exe`, `xenia_canary_linux.AppImage`,
      `xenia_canary`, `xenia-canary`.
- [ ] On Linux, a saved file without execute permissions is skipped. An
      executable AppImage in the app's install directory is detected and saved.
- [ ] With no Xenia configured: Settings row 0 (and A on it) starts the
      download of the latest official release from
      `api.github.com/repos/xenia-canary/xenia-canary/releases/latest`
      (Linux: `xenia_canary_linux.AppImage`, chmod +x; Windows:
      `xenia_canary_windows.7z` extracted via sevenz-rust2). Progress bar +
      percent in the row; on success the path is saved and games launch.
      Interrupted/offline runs leave the previous state untouched.
- [ ] Add a library folder → scan runs → games appear in the carousel with
      cover art (metadata fetch runs in the background; covers/details fill in
      progressively — offline, everything still browses from cache).
- [ ] Cover art appears at the source's **native resolution** (GameDB covers
      are not upscaled or sharpened); game backgrounds are capped at 1600 px
      wide and never upscaled. After an ARTWORK import the new image shows
      immediately (generation-aware cache — no stale decoded pixels).
- [ ] Multi-disc sets (Disc 1/Disc 2, `[DVD1]`/`[DVD2]`, bin/cue pairs) show
      **one** library entry (first disc lexicographically); a rescan prunes
      superseded rows instead of duplicating the set.
- [ ] Rescan removes games whose files were deleted.

## Home shelves (playlist rows)

- [ ] Shelves render in order: RECENTLY ADDED (newest discovery first),
      RECENTLY PLAYED (most recent session first, capped 24), FAVORITES,
      the top three genres by library count, then ALL GAMES in the current
      sort order. Empty shelves are skipped; an empty library shows the
      shared "No games found yet" state.
- [ ] Each shelf shows its label and the active shelf has a green accent.
      Tiles are **portrait box-art
      cards matched to the cached cover aspect ratio (~1:1.41, measured from
      the artwork files)**, so `ImageFit.cover` shows the full art (Xbox 360
      banner, cover, ESRB rating) without slicing it; caption strip below;
      favorites carry a green pip; missing covers fall back to a gradient
      tile with the title.
- [ ] Focus ring (green border + slight pop) sits on the focused tile; the
      focused tile is **fully visible** — the strip carries pop headroom so
      the 1.045 scale never crosses the clip boundary (no top/bottom cut);
      tiles crossing the right strip boundary dissolve out (no sliced art at
      the screen edge); shelf window scrolls smoothly (220 ms) as focus moves.
- [ ] Hovering a tile with the mouse shows a thin green-dim ring (1 px);
      clicking focuses it, clicking the focused tile again opens the game page.
- [ ] Mouse: wheel/drag scrolls the shelf stack vertically; click focuses a
      tile, clicking the focused tile again opens the game page.
- [ ] Selecting via shelves drives the same selection as the carousel:
      background crossfade and game page show the focused game.
- [ ] At max scroll the **last shelf clears the bottom info/hint bar** —
      tile + caption fully visible above it (no clipping).
- [ ] My Games / Favorites / Recently Played keep the carousel ⇄ grid browse
      (the view toggle applies to those sections); Home is shelves.
- [ ] On Home, B opens the exit prompt with No focused. A on No or pressing
      B dismisses it. Select Yes with the D-pad and press A to exit. Both
      choices also respond to mouse clicks.

## Dashboard navigation (mouse)

- [ ] Click covers to select; click the selected cover to launch.
- [ ] Top-bar tabs switch sections (Home / My Games / Favorites / Recently
      Played / Settings) with the slide transition.
- [ ] View toggle (top bar / START) switches carousel ⇄ grid; choice persists
      across restarts.
- [ ] In My Games, Favorites, and Recently Played, carousel cards scroll to
      the window edges and the fades stay flush with both edges during navigation.
- [ ] Search (Y): on-screen keyboard types, query filters live, DONE closes,
      outside/B closes.
- [ ] Details (X): cover, title, Title ID, developer, publisher, genre,
      release date, playtime, path, compatibility badge, description;
      PLAY / FAVORITE / ARTWORK / CLOSE all work. The page opens with **focus
      on PLAY** (green-bright + ring); Up/Down wraps through
      PLAY → FAVORITE → ARTWORK → the three per-game override rows → BACK;
      Left/Right cycles the focused override row; the icon-only **back disc
      top-right** returns to browse. No back disc renders on Home, the other
      sections, or Settings.
- [ ] ARTWORK import: picking an image copies it into the artwork cache and
      the new cover shows immediately (fallback when marketplace art 404s).
- [ ] XENIA OVERRIDES rows: Fullscreen / VSync / GPU backend cycle on click
      (Default → On → Off / Default → Off → On / d3d12 → vulkan → null);
      values persist across restarts; launching the game applies the flags
      (e.g. fullscreen override → game opens fullscreen). D-pad: Up/Down
      moves focus through the three rows (wrapping), A/Left/Right cycles the
      focused row, B closes.
- [ ] Per-game Xenia overrides: **eight** rows on the game page (Fullscreen,
      VSync, GPU backend, Audio backend, Frame limit, Discord presence,
      Internal resolution, Upscale), cycled with A/Left/Right, persisted per
      game; launch merges global defaults with per-game values field-by-field
      (per-game wins). Resolution/upscale use wiki-verified cvars
      (`--internal_display_resolution=`, `--draw_resolution_scale_x/y=`).
- [ ] **PATCHES rows** (per game): community patches from the official
      `xenia-canary/game-patches` repo (fetched once per session, GitHub API
      with User-Agent header) merged with locally installed files
      (`<TitleID>*.patch.toml` beside the Xenia exe). Pill states:
      **Get** (repo patch not downloaded), **Off** (installed, disabled),
      **Enabled** (installed, enabled). Click semantics: first click selects
      the row (ring); clicking the focused row again activates — Get →
      downloads into the patches dir and enables (repo workflow, worker
      thread); Off/Enabled → flips the file's first `is_enabled` entry
      (single-line edit; rest of the file untouched). The settings stack
      **scrolls with the selector** so the ring stays visible; the pill sits
      centered in the row. Xenia applies only enabled entries at launch.
      The PATCHES list is the community repo's entries (local test fixtures
      removed); the last patch row is always selectable (ring lands on the
      row, never colliding with BACK — live count from the model), and
      detail focus clamps at both ends (no wrap race into BACK).
- [ ] Synopsis box is a **black semi-transparent panel** (70% opacity, art
      faintly through, hairline border keeps the shape); synopsis text fully
      legible on typical artwork.
- [ ] Game-page focus stack: 0 PLAY, 1 FAVORITE, 2 ARTWORK, 3–8 overrides,
      9… patch rows, then BACK; the back disc's ring tracks the BACK index
      (dynamic with patch count). Up/Down wrap the stack.
- [ ] Patch info line: with a `patches\` folder beside xenia_canary.exe containing
      `<8-hex TitleID>_*.patch.toml` files, the details panel shows
      "N patch file(s) found — enable in Xenia" for that Title ID; nothing in
      the folder is ever modified by the frontend.

## Dashboard navigation (controller)

- [ ] D-pad/left stick move selection (carousel: left/right; grid: column-
      aware up/down); holding repeats after ~400 ms.
- [ ] A launches; X opens/closes details; Y opens/closes search; B closes the
      topmost overlay; LB/RB switch sections; START toggles view mode.
- [ ] On-screen keyboard fully D-pad navigable (focus ring), A presses keys,
      DONE closes.
- [ ] Settings rows D-pad navigable (focus ring), A activates the row.
- [ ] Unplug the controller mid-use → "Controller 0 disconnected" toast;
      replug → "connected" toast; input works again immediately.
- [ ] Stick resting near the dead-zone edge does not flicker directions
      (hysteresis: enter 7849, release 5849).

## Dashboard navigation (physical keyboard — all platforms)

The whole dashboard is operable with a keyboard. Keys map onto the same
controller-event pipeline, so every screen and overlay responds consistently.

- [ ] Arrow keys move selection (carousel: left/right; grid: column-aware
      up/down), with hold-to-repeat.
- [ ] Enter (and Space, when no overlay is open) selects the focused item,
      the A-button equivalent. On Home it opens game details.
- [ ] Escape closes the topmost overlay / acts as B; Backspace also acts as B
      while browsing. On Home, Escape opens the exit prompt. A held Escape
      opens or dismisses it once per press.
- [ ] Tab cycles dashboard sections forward (RB), Shift+Tab / Backtab backward
      (LB).
- [ ] `X` opens/closes details, `Y` or `/` opens/closes search, `V` toggles
      carousel ⇄ grid.
- [ ] Search overlay: typing appends to the query (letters, numbers, symbols,
      space, accented chars — live filter); **Backspace deletes**; arrow keys
      move the on-screen-keyboard focus and Enter presses the focused key
      (named keys are never typed into the query); Escape closes.
- [ ] On-screen keyboard + settings rows are keyboard-navigable via arrows /
      Enter / Escape (same focus rings as the controller).
- [ ] Letter shortcuts (X/Y/V) are inert while the search overlay is open (so
      they type into the query instead) — verify by opening search and typing
      "xyv".
- [ ] **Ctrl+Q quits the app from any screen or overlay** (global escape
      hatch; plain "q" still types/does nothing else). Verify it exits cleanly
      and the process is gone.

## Linux host (dev / cross-platform check)

- [ ] `./run-linux.sh` builds and the app opens borderless fullscreen on
      Wayland/X11 (animated waves, no console window).
- [ ] Keyboard + mouse provide **full** operation: browse, select, launch
      attempt, search, details, and settings. The built-in Linux install is
      auto-detected, and Browse can select other executable installations.
- [ ] No gamepad backend on Linux (XInput is Windows-only; evdev would need
      the user in the `input` group). Confirm the app does **not** crash or
      spam errors when no controller is present, and that connect/disconnect
      toasts are absent (the stub simply delivers no events).
- [ ] `./verify.sh` green on the host (native + windows-gnu targets).

## Launch & gameplay

- [ ] Launch a game → dashboard minimizes, Xenia starts, toast reads
      "Launching <title> — hold <combo> to close the game" (combo named in
      the toast, so the escape hatch is discoverable without opening Settings).
- [ ] Controller works natively in-game (Xenia owns input; the dashboard's
      XInput polling is read-only and never grabs).
- [ ] Hold the exit combo (default LB+RB+X, with alternatives in Settings).
      Xenia closes normally and the dashboard restores with the same game
      selected and final playtime displayed. On KDE Wayland, it regains focus.
- [ ] Playtime accumulates across launches (details panel).
- [ ] Last-played/Recently Played section updates.
- [ ] Launching while a game runs shows "A game is already running".
- [ ] Launch without Xenia configured shows the "set the executable" toast;
      missing game file shows "try rescanning".

## Settings page (global Xenia + paths)

Row indices for focus checks: 0 Xenia exe · 1–6 global overrides ·
7 add folder · 8 rescan · 9 sort · 10 exit combo.

- [ ] **XENIA SETTINGS — GLOBAL** rows cycle on A or click and persist in the
      app settings: Fullscreen (Default/On/Off), VSync (Default/Off/On),
      GPU backend (Default → D3D12 → VULKAN → NULL), Audio backend
      (Default → SDL → XAudio2 → None), Frame limit (Default → 30 → 60 fps),
      Discord presence (Default → Off → On).
- [ ] Global values act as **launch defaults**: launching a game with no
      per-game overrides applies them (verified flags: `--fullscreen`,
      `--vsync=false`, `--gpu=`, `--apu=`, `--framerate_limit=`,
      `--discord=false`); a per-game override wins field-by-field where set.
      Xenia's own config directory is never written to.
- [ ] **FOLDER PATHS** block lists every configured directory at full length
      (wrapped, auto height, never truncated).
- [ ] The settings column **scrolls** (wheel or drag) when rows outgrow the
      window; every row stays reachable.
- [ ] Button groups (Download/Browse, Change…) stay **centered inside the row
      border** at every window scale — never touching or crossing it.

## Settings persistence

- [ ] Library folders, Xenia path, view mode, exit combo, sort mode and the
      global override blob all survive restarts (stored as JSON in the
      SQLite `settings` table).
- [ ] Exit combo change applies immediately (no restart) — test by holding the
      new combo in-game.
- [ ] Library sort (Settings row 9): cycles Title → Last Played → Playtime →
      Release Date; the library re-orders immediately and the choice persists.
      "Release Date" needs metadata (newest first, undated games last);
      "Playtime" needs play history. Recently Played stays newest-first while
      sort is on the default Title mode.

## Performance

- [ ] 60 FPS dashboard on 1080p, 1440p and 4K (waves drift smoothly; no
      stutter while selecting games).
- [ ] UI stays responsive during scans and metadata fetches (background
      threads; window drags/resizes without lag).

## Robustness

- [ ] Kill Xenia externally (Task Manager) → dashboard restores, playtime
      still accounted.
- [ ] Start offline → app runs, library browses from cache, no crash, no
      blocking toasts except scan DB errors.
- [ ] Corrupt/missing database file → app recreates it (or fails with a
      stderr message, not a silent hang).


## Steam shortcuts (per game, and while Steam runs)

1. Steam closed: Settings › Add to Steam adds Xenia360; a game's page › Add to Steam
   (the button after Artwork: D-pad right from Artwork, then A) adds that game. Start Steam: both are in the
   library with artwork, and the game's launch options end in
   `--launch '<path>'`. Launching it from Steam starts the game with no
   dashboard, and its playtime shows in Xenia360 afterwards. The previous
   `shortcuts.vdf` is kept as `shortcuts.vdf.xenia360-backup`.
2. Steam running with remote debugging on (SteamOS, Armada OS, or
   `<Steam>/.cef-enable-remote-debugging` present at Steam's start): the same
   adds appear in the library at once, with a message saying so. Removing
   from the game page takes them out again, with their artwork.
3. Steam running without remote debugging: adding offers "Allow shortcuts
   while Steam runs?". Yes creates the marker file and says to restart Steam;
   afterwards, if Steam wasn't restarted, the message asks for a restart.
4. Closing Steam, then adding or removing, uses the file again (no restart
   or marker needed). A shortcut removed in Steam's own interface while
   Steam is closed shows as "Add" again on the game page.
5. Armada OS: a game's launch options begin with
   `/usr/libexec/armada/armada-game-launch %command%`, and Vela/performance
   profiles are per game.
6. `xenia360 --launch <path not in the library>` prints why and exits 2.
7. From a game's Steam shortcut, hold the exit combo (LB + RB + X): Xenia
   closes and Steam shows the game as stopped. If its window ignores the
   request (gamescope), it is asked to end after about 6 s and ended after
   6 s more.

## SteamGridDB capsule
- [ ] Settings › SteamGridDB key opens the keyboard; DONE shows "Set"; clearing it shows "Not set".
- [ ] With a key, Add to Steam on a game gives a wide capsule with its name; Remove deletes it.
- [ ] Without a key (or an unknown game) the capsule is the background crop, and nothing errors.
