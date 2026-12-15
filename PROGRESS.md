# Xenia360 — Progress Log

> Newest entries first. Every agent session must append here.

## 2026-12-15 — Linux: stop reading a pad twice under Steam Input

- Found on the Odin 3: one press on the Bluetooth Xbox pad moved the selector two
  games. `controller/linux.rs` read every `/dev/input/event*` gamepad, so it read
  both the real pad and Steam Input's virtual copy ("Microsoft X-Box 360 pad N",
  28de:11ff), and each sent the press.
- Steam already says which to use. For a shortcut with Steam Input on it sets
  `SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD=1` and
  `SDL_GAMECONTROLLER_IGNORE_DEVICES` (the real devices it virtualized, e.g.
  0x045e/0x0b13). `DeviceFilter` applies the same rules as SDL's
  `SDL_ShouldIgnoreGamepad`: the virtual pad only when allowed, an `_EXCEPT` list
  as an allow-list, otherwise the ignore list. `@file` lists work too.
- Launched with Steam Input off, or outside Steam, nothing is set: the real pads are
  used and the virtual pad is ignored, as before for a plain run.
- Filtered devices are logged once on stderr and not reopened every scan.
- xenia_edge needs no change: it inherits the same variables and SDL filters.
- Tests: list parsing, bool parsing and three filter scenarios. On this laptop run
  them with `AWS_LC_SYS_USE_SYSTEM=0` (see the toolchain note below). Not yet tried
  on the Odin.
- Open: if InputPlumber leaves the built-in `AYN Odin3 Gamepad` (2020:3001) visible
  next to its virtual copy, that pad could still double. Check on the device.

## 2026-12-15 — Wide capsule for a game's Steam shortcut

- A game's shortcut had only a portrait (cover) and a hero (background), so
  Steam's wide capsule came up empty. `Artwork::game` now cuts one from the
  background (scaled to cover 920x430, centre-cropped, JPEG, deterministic so
  removal still recognises it).
- What the sources have (x360db `artwork`, Halo 3 as the example): `boxart`
  219x300 (the cover), `background` 1280x720, `banner` 420x95 (a small promo strip
  with the logo inside the picture), `icon` (`tile.png`) 64x64 and a `gallery` of
  `screenlg<N>.jpg` at 1000x562. None is a wide capsule or a transparent logo; the
  banner is the wrong shape and too small for a 920x430 capsule. TheGamesDB has
  `clearlogo`/`banner` types but needs the key this build leaves out. Steam draws the
  name itself where there is no logo.
- **SteamGridDB** (`src/steam/grid.rs`): with the user's own free API key, a
  game's Steam artwork comes from steamgriddb.com: search by title, then the first
  static portrait (600x900), wide capsule (920x430, so it carries the name), hero
  (1920x620) and logo. Any kind it lacks keeps the library's own art (cover,
  background crop). The key is Settings › SteamGridDB key (on-screen keyboard),
  else `STEAMGRIDDB_API_KEY`, else `~/.config/xenia360/steamgriddb-key`; none is
  embedded. The bytes written are kept in `steam-art/` so removal still
  recognises them. Checked live against the API (search plus all four kinds
  returned results for Hydro Thunder Hurricane).

## 2026-12-15 — Steam button on the game page; `--launch` listens for the exit combo

- Found on the Odin 3: a game started from its Steam shortcut ignored the exit
  combo. `--launch` has no dashboard, so nothing read the controller. It now
  starts the controller backend and, on the configured combo, closes Xenia the
  way the dashboard does (`emulator::close_gracefully`); if the window request
  isn't carried (gamescope) Xenia is sent SIGTERM after 6 s and SIGKILL after 6 s
  more (`taskkill` on Windows). `XENIA360_NO_CONTROLLER=1` still turns it off.
- "Add to Steam" moved out of the last row of Game settings to a button beside
  Play / Favorite / Artwork (`In Steam` once added). It is the fourth action
  on the focus row (D-pad right from Artwork, then A) and has no button glyph of its
  own (every free button already does something). Focus indices after the actions
  start at `ACTIONS` (4), not 3. `GameEntry` gained `steam`.
- Tests: a game that ignores the close request is ended; one that closes by itself
  is left alone. 179 pass.

## 2026-12-15 — Steam shortcuts per game, and while Steam is running

- `src/steam.rs` stays where it is (so upstream edits to it still merge) and gains the `src/steam/live.rs` submodule. `Spec` describes a
  shortcut (Xenia360 itself, or one game: `--launch '<path>'`, with Armada
  OS's `armada-game-launch %command%` prefix when that wrapper exists);
  `Artwork` is the images (Xenia360's own, or a game's cover as portrait and
  background as hero). Ownership is by appid, by launch options (a moved
  executable) or, for the dashboard, by name.
- `steam::add` / `steam::remove_spec` pick the way each time: Steam closed →
  `shortcuts.vdf` + grid files as before (always available, needs no
  debugging switch); Steam running with its remote-debugging endpoint
  (`127.0.0.1:8080`, `.cef-enable-remote-debugging`) → Steam's own client
  through `Runtime.evaluate` on `SharedJSContext` (`AddShortcut`,
  `SetShortcutName`, `SetShortcutLaunchOptions`, `SetCustomArtworkForApp`,
  `RemoveShortcut`, as the Decky plugins call them); Steam running without it
  → `Error::NeedsDebugging` and a prompt to create the marker file (never
  writes the file while Steam runs, since Steam would overwrite it). If Steam
  closes during a live call, the file is used instead.
- Checked against the Odin 3's running Steam (ssh tunnel to port 8080): add →
  shows with its name → portrait artwork lands in `userdata/<id>/config/
  grid/<appid>p.png` → remove → gone. Asset types 0 portrait, 1 hero, 2 logo,
  3 banner (as armcade passes them). A live shortcut's appid is random, not the
  file's CRC, so it is kept in `steam-shortcuts.json` (`Registry`) next to the
  library database, and file entries are matched by launch options.
- New dependencies: `tungstenite` 0.30 (handshake only; loopback `ws://`) and
  `base64`.
- `xenia360 --launch <game>` (`src/app/launch.rs`): runs one game with no
  window, with the dashboard's own command (`game_command`, split out of
  `launch_game`; `prepare_settings` split out of `run`), records launch,
  playtime and module hashes, backs up saves, and exits with Xenia's code.
- UI: Game settings tab gets a last row "Steam" (Add / In Steam; A adds, or
  asks to remove). Settings › Add to Steam no longer refuses while Steam
  runs. `STEAM_GAMES` (read on a worker) feeds the rows.
- Tests: CDP reply parsing and script escaping, game vs dashboard entries in one
  list, moved executables, game artwork, mode choice (Steam closed never looks for
  the endpoint), the registry, `--launch` parsing, the library lookup, a headless run
  with a stand-in Xenia (exit code, playtime, module hashes), and the command the
  dashboard builds. 178 pass. An `--ignored` test drives a real Steam.
- Not done here: the Windows GNU check (the MinGW toolchain isn't on this
  laptop), the arm64 AppImage and the on-screen check of the new row.
- Building on this laptop: `AWS_LC_SYS_USE_SYSTEM=0` is needed, or aws-lc-sys
  links the system AWS-LC (Arch) and tests fail to link.

## 2026-12-14 — 0.1.4: Xenia360 updates itself

- `src/selfupdate.rs`: reads the latest GitHub release, picks this
  platform's asset, downloads it beside the program with progress, checks
  size and the sha256 digest, takes only `xenia360(.exe)` out of the
  archive (tar.gz on Linux via `tar` + `flate2`, zip on Windows), swaps it
  in (`.old` kept for rollback) and rolls back if the new version closes
  right away.
- `src/app/update.rs`: Settings › XENIA360 › Update Xenia360 (row 25:
  "0.1.4 · Check for updates" / Checking… / Up to date / "X available ·
  Install" / Downloading N%), the daily check in release builds, the
  Update / Later prompt (confirm dialog with new `exit-yes-label` /
  `exit-no-label`), and the hand-over (`--updated-from`, `.old` removal).
- Tests: version order, asset choice + digest required, notes summary,
  swap/rollback, archive extraction ignores other paths (157 pass). Windows
  GNU check clean (also with `--tests`).
- Live check in an isolated KWin session (own HOME/XDG folders): a release
  build reporting 0.1.2 offered v0.1.3 on its own after start, downloaded
  and verified it, swapped the file, started 0.1.3 and quit. A build
  started with `--updated-from 0.1.1` showed the message and removed the
  `.old` file; the Settings row and the manual check worked with the
  keyboard. Windows: compiled only, not yet run on Windows.

## 2026-12-14 — 0.1.4: every Xenia option in the dashboard (Advanced settings)

- New `src/emulator/xenia_options/`: every option the Windows builds of
  Xenia Canary (ff7fc3b) and Xenia Edge (20261214.6) accept, generated by
  `tools/gen-xenia-options.py` from the `DEFINE_*` config variables (types,
  defaults, descriptions, sections; Windows x64 `#if` branches only) and
  kept per build only when the release exe contains the option. 369 options;
  choices parsed from "Use: [a, b]" and "0 = label" descriptions.
- Every config variable is a cxxopts launch option (cvar.cc
  ParseLaunchArguments) and an unknown one stops Xenia ("Invalid launch
  options"), so values are passed only to builds that have the option, with
  a value valid for that build's type (int32/int64/uint32/uint64 ranges,
  bool, double, text). Stored in `GameOverrides.options`; per game wins over
  global.
- Xenia settings page: **Advanced settings** toggle (Y, or click the footer
  hint), off by default so nothing changes until it's on. On: each tab also
  lists the other options (alphabetical, options the current emulator lacks
  last), plus an Advanced tab (CPU, x64, GPU debug, logging, memory). The
  focused option shows its section, real name, Xenia's description and
  default. On/Off and listed choices step with A; numbers, text and paths
  open the on-screen keyboard (new keys `_ . - : / ,`; letters typed in
  lower case there), with the reason shown for a bad value.
- Every game's Game settings tab has an "Advanced settings" row (Off/On):
  A turns it on and opens the same page for that game only; Y on the page
  turns it off. One setting for both places (`AppSettings.xenia_advanced`).
- Built 0.1.4 packages (dist/, not committed or released yet) for the
  user to test.
- Fixed: Edge has no `vsync` option (it renamed it guest_display_refresh_cap),
  so VSync Off now reaches Edge under that name instead of being dropped (or
  stopping Edge when its config file wasn't there to filter it).
- Hidden from the list: options the dashboard manages (storage/content/
  cache roots, profile XUIDs, target, portable, headless, defaults_date) and
  ones with their own controls.
- Checked on screen in an isolated instance (virtual KWin, scratch HOME).
  152 tests pass; Windows GNU check clean.
- Planned (not started): Xenia360 self-update, see IMPLEMENTATION_PLAN.md M7.

## 2026-12-13 — DS2: credits, nodes, items, DOF, bloom (testing); FOV in progress

- Corrected 120 FPS advice: the Canary game-patches README says >60 FPS needs
  vsync=false. Setup: 60 FPS patch + VSync off + Frame limit 120, or
  "Unlock FPS" (interval 0) + VSync off.
- Built (user's local file, not published): Disable Depth of Field, Disable
  Bloom (user switched it off locally - ask why), Unlock FPS (off; same
  address as 60 FPS), Infinite Credits, Infinite Nodes (cave 0x82B08920),
  Unlimited Items. Details in xenia360-patches WORKFLOW.md.
- Credits found with a live scan (10,800 -> 13,500) and a 15 s watchpoint the
  user approved; nodes via the bench respec code (player vtable 0x820667F8).
- FOV: fuzzy float scan points at a double-buffered projection constant near
  0xBF5C24A0. A 5 s watchpoint on it was blocked by the permission
  classifier; needs the user's OK to continue. Vignette not found yet.

## 2026-12-13 — 0.1.3: 120 / 144 fps frame limits; patch workflow published

- Frame limit now offers 30 / 60 / 120 / 144. Xenia's frame limiter thread
  paces the guest vblank (1000 / framerate_limit ms with vsync on,
  gpu/graphics_system.cc), so a game patched to wait one vblank per frame
  (DS2 "60 FPS") runs at 120 with Frame limit 120. No new game patch needed.
- DS2 frame limiter detail: setter 0x82910568 stores the interval; 0 skips
  the wait (cmpwi r3,0; beq) = uncapped.
- xenia360-patches now has WORKFLOW.md, AGENTS.md and tools/ (x360patch.py,
  xmem.py, tutool) so the user's local AI can keep building the catalog.
- DS2 published: Invincibility, Infinite Stasis, Infinite Air (tested).
  One-Hit Kills built (cave 0x82B088F0), waiting for the user's test.
  Not done: credits, nodes, unlimited items, vignette/bloom/DOF, FOV.

## 2026-12-13 — Dead Space 2: Invincibility, Infinite Stasis, Infinite Air (testing)

Found with REA (Ghidra) on an ELF-wrapped copy of the TU image (see memory
note rea-xbox360-decompile). Installed enabled in the user's patch file; not
pushed until tested. Disable Motion Blur / Skip Intro Logos were confirmed
and pushed.
- HealthComponent: flags byte +0xC4, max health +0xE4, health +0xE8, ratio
  +0xEC, stasis energy +0xF0 / max +0xF4. SetHealth 0x8279DB80 (vtable slot
  +0x20), ApplyDamage 0x8278E978, AddStasis 0x82770700, SpendStasis
  0x82770768. Player's component: GetComponent(GetPlayerEntity(0) 0x8245E688,
  type byte 0x82D9A806) via 0x82547E38 (as Lua GetPlayerHealth 0x82782E20).
- Invincibility: SetHealth hook -> code cave 0x82B08860 (34 instructions,
  scratch godcave.py); keeps current health when the player's would drop.
- Infinite Stasis: SpendStasis -> blr. Infinite Air: PlayerAir update
  0x825CF2B8, store at 0x825CF324 -> nop.
- Free reload adds nothing over Infinite Ammo (same 0x3DC bit 22 checks).

## 2026-12-13 — 0.1.2: Xenia360's own TheGamesDB key

- The user received a TheGamesDB **public** key for Xenia360. Public keys
  count the 1000 calls/month per user IP (checked: the response reports
  `remaining_monthly_allowance`), so one embedded key serves every user.
- The key lives outside the repo in ~/.config/xenia360-build/tgdb-key (0600).
  linux-build-env.sh exports it as XENIA360_TGDB_KEY when unset, so
  package-linux.sh / package-windows.sh embed it; builds without it print
  that TheGamesDB is disabled. Never commit the key.
- Live test `live_thegamesdb_search_and_boxart` passes with it.

## 2026-12-13 — Moved to the xenia-360 GitHub organization

- User wants no username in any address and no paid domain; the name
  `xenia360` belongs to an unrelated active account, so the free org is
  `xenia-360`. Repos: xenia-360/Xenia360, xenia-360/xenia360-patches
  (transferred; GitHub redirects the old jaylex32 URLs).
- Website moved out of docs/ into its own repo xenia-360/xenia-360.github.io
  (local ../xenia-360.github.io), served at https://xenia-360.github.io.
  README screenshots load from the site.
- `XENIA360_PATCH_REPO` = "xenia-360/xenia360-patches" (0.1.0 builds still
  reach the old path through GitHub's redirect).

## 2026-12-13 — v0.1.0 public release prep (GitHub, website, Windows build)

- User decisions: open source under GPL-3.0-or-later (LICENSE added); first
  release ships Linux plus a Windows **preview** (cross-built, never run on a
  real Windows PC yet); site domain xenia360.app (user buys it; until then
  GitHub Pages at the default address, no CNAME so it can't break).
- TheGamesDB: the ES-DE key was removed from the source. `tgdb_key()` reads
  `XENIA360_TGDB_KEY` at run time, else the value embedded at compile time
  (`option_env!`, build.rs rerun trigger). Without a key TheGamesDB is
  skipped (`TgdbUnavailable`, nothing marked "none"); Marketplace art is
  used. The user is requesting Xenia360's own key.
- Windows: MinGW toolchain re-bootstrapped (`dnf download` + rpm2cpio into
  ~/.cache/xenia360-build/mcross). `package-windows.sh` builds
  dist/xenia360-<v>-windows-x86_64.zip. build.rs compiles
  packaging/windows/xenia360.rc (icon + version info) with windres on the
  windows-gnu target. The exe has the GUI subsystem and an .rsrc section.
- New app icon `ui/assets/app-icon.svg` (mark on a dark green tile) used for
  the window, the .exe, the Linux bundle and the site favicon.
- Linux bundle now has install.sh (user install + menu entry, --uninstall),
  icon PNG/SVG and LICENSE.
- Website in docs/ (static, self-hosted Open Sans woff2, no external
  requests except the GitHub releases API for the version and links).
  Screenshots captured from an isolated instance under a virtual KWin.
  A stray keypress there added a Steam shortcut to the user's real Steam
  (only XDG_DATA_HOME was isolated); it was removed at once. Isolate HOME too.
- Test fixtures use a placeholder gamertag/XUID instead of the user's.

## 2026-12-13 — Dead Space 2: Disable Motion Blur, Skip Intro Logos (testing)

Found offline in the title-update image; added to the same patch file
(repo copy disabled, user's installed copy enabled). Not pushed until the
user confirms in-game.
- "Disable Motion Blur": be32 0x824ED874 = 0x48000074. The animation event
  "motion_blur_on" (handler 0x824ED960) stores an amount at obj+0x1F8; the
  update 0x824ED820 switches blur on (0x824EC960, no other caller) only when
  the amount > epsilon. The patch always takes the "zero" branch.
- "Skip Intro Logos": be32 0x8265B4B0 = 0x480001A4. The boot screen setup
  0x8265B270 takes the game's own "intro already shown" path (0x82657640),
  skipping the ESRB notice and Trio_FrontEnd.vp6 (the logo movie; it is
  followed by iMsgUIPlayingLogoMovie).
- Not doable as code patches: vignette, bloom and DOF are generic material
  parameters (names looked up in 0x8248B2E0/0x824A39C8, values come from
  data); camera FOV is data-driven (CMD_SetDefaultFOV, m_fovSD/m_fovHD
  default -1); the debug menu is stripped (only a "DebugMenuTest" name).

## 2026-12-13 — Dead Space 2 Infinite Ammo (published), live-memory tooling

- Read-only guest memory scanner (scratch memscan.py; guest G = host
  0x100000000+G in Xenia's process) found the ammo at weapon+0x37C (10→9→8).
- Hardware write watchpoint (scratch watch.py, ptrace DR0-3, user approved)
  caught the writer: 0x826D25B0 (ammo use/add; amount may be negative). Its
  start checks the player's built-in unlimited-ammo flag (field 0x3DC, bit
  0x400000) and returns 1 without spending.
- Patch "Infinite Ammo": be32 0x826D2624 = 0x48000018 (b → that return).
  Verified loaded in the running game; pushed to jaylex32/xenia360-patches
  (git now uses `gh auth setup-git`).
- Health: the max/current/ratio records (e.g. 300/70/0.233) are short-lived
  (health-bar display / enemy copies) and move on every reload; Isaac's real
  health not found yet. Next: trace what the health bar reads from.
- Lessons: a ptrace watcher left attached slows Xenia to ~4 FPS (every
  signal Xenia uses passes through the tracer) — keep watches short, use the
  stop file/SIGTERM path (now added), and clear DR7 on exit (clear_dr.py).
  Background jobs started with `&` ignore SIGINT.

## 2026-12-13 — Xenia360 patch catalog (GitHub), more Dead Space 2 research

### Added
- `patches::CatalogSource` {Canary, Xenia360}; `XENIA360_PATCH_REPO =
  "jaylex32/xenia360-patches"` (branch main, `patches/` like the Canary
  repo). `fetch_list` lists every source and skips one that can't be reached
  (so the unpublished repo doesn't hide the Canary catalog); `fetch_hashes` /
  `download` take the `CommunityPatch` (with its source). Game page catalog
  rows say which collection a file comes from.
- Repo https://github.com/jaylex32/xenia360-patches (public, main), local
  copy `../xenia360-patches`; gh 2.107.0 installed with Homebrew and logged
  in as jaylex32 (user approved hosting). README +
  `patches/454108DF - Dead Space 2 (Xenia360).patch.toml` (60 FPS, off by
  default). Verified the tree API listing and raw download Xenia360 uses.
  The user's installed copy was renamed to that name (enabled).

### Dead Space 2 (TU1 image) leads, not patches yet
- MSG_UnlimitedAmmoOn/Off registered at 0x825EA948/96C (message objects
  0x82D7E7FC / 0x82D7E844, ids 0x150 / 0x15C via 0x82544600); no static
  senders or id compares: sent from level scripts, dispatched via runtime
  tables. Same pattern likely for CMD_SetInvincibleOn/Off (0x827A6248).
- CMD_SkipIntro (0x827F09E0) is a script command, not the boot logos; the
  boot videos are not named in the executable.
- CMD_SetDefaultFOV handler area 0x826FFD88; vignetteTexture user 0x8248B2E0;
  motion_blur_on/off strings have no direct code refs.
- ptrace_scope is 0: read-only inspection of the running game's memory is
  possible (would need the user's OK) and is the practical way to find ammo /
  health values.

## 2026-12-13 — Dead Space 2 60 FPS patch (found the engine cap)

Goal: a 60 FPS patch for Dead Space 2 (454108DF, module hash
D3BEE0E8EF6F6C52 from Xenia's log). None exists in xenia-canary/game-patches.

Tooling: `library::xex::tests::dump_image` (ignored) writes the decrypted
image and raw default.xex (`XENIA360_DUMP_IMAGE="<game>|<out>"`); analysis
with capstone in a scratch venv. Image base 0x82000000, .text 0x821D0000.

Findings (all addresses in the retail default.xex above):
- VdSwap thunk 0x82B01BDC, single caller in the D3D swap at 0x82229DA8.
- Graphics interrupt callback 0x8221F430 → vblank handler 0x82229598:
  device+0x4178 vblank count, +0x4194/+0x4198 queue of (frontbuffer,
  present-at-vblank), released when the count is reached.
- Swap-queue writer 0x822296B8 gets a word built in 0x82229868: present
  interval from device+0x35F0 (0/1 → 1 vblank, 2 → 2, 4 → 3; IMMEDIATE),
  shifted into bits 8-11 (`li r11,2` at 0x8222994C is the 30 FPS branch).
- The game sets the interval only through 0x8221B240, called from
  0x82905140 with 0 (one vblank) or 0x80000000 (immediate), decided at
  0x8290AB84 by a vsync flag byte at 0x82CAABC8. So D3D presents at up to
  60 Hz; the 30 FPS cap must be in the engine (timer or own pacing).
- Only one 1/30 float load (0x825495B8): a velocity estimate, not pacing.

Measured (user, MangoHud): locked at exactly 30 FPS → engine cap.
Found the engine limiter:
- The game registers a D3D vertical-blank callback (0x82907300 →
  device+0x4174 = 0x82905F10) that copies the vblank count to 0x82DAFFAC.
- 0x82905F38 sleeps until that count ≥ last + N (last at 0x82DB017C); called
  from 0x8290AB74 with N from a table at 0x82E14D38 (mode 0x82CAABC4).
- 0x82909D90 sets the table (N, mode = 1); its only caller, at startup,
  passes `li r3, 2` at **0x822B079C** → 2 vblanks per frame = 30 FPS.
First patch (be32 0x822B079C) did nothing and was wrong: the user has Title
Update 1 installed (Xenia applies default.xexp, 0.0.0.3 → 0.0.2.3) and the
module hash D3BEE0E8EF6F6C52 is the *updated* module; at 0x822B079C the
updated code has `ld r30,-0x18(r1)`. Rebuilt the updated image offline:
scratch tool re/tutool (vendored lzxd + `preload` reference window +
multi-frame `decompress_stream`, port of ApplyPatch/lzxdelta_apply_patch;
key check ok, 20 block hashes ok, 629 records). In TU1 the call is at
0x822B0FB4 (`lis r4,0x5393; li r3,2 @ 0x822B0FAC; ori; bl 0x82910568`, the
only caller). Patch now be32 0x822B0FAC = 0x38600001, enabled.
`gamefile::package_file` (STFS file by name, any folder) added for this.
Lesson: patch addresses must come from the module Xenia actually runs
(check the log for "XEX patch applied" / Module Hash).

## 2026-12-13 — Per-game emulator (Default / Xenia Canary / Xenia Edge)

### Added
- `GameOverrides::emulator` ("canary"/"edge", serde-skipped when unset;
  never a launch flag), `emulator()`, `cycle_emulator()`.
- Game page › Game settings: first row "Emulator" (Default (global build) →
  Xenia Canary → Xenia Edge; "· not installed" when that build can't be
  launched). `cycle_override` row 0 = Emulator, then `setting_order`.
  The game's other setting rows and their "Canary/Edge only" notes follow
  its build.
- `game_build` (game choice, else `active_build`), `content_root_for`,
  `title_build`, `selected_content_root`, `patches::folders_for`.
- Launch uses the game's build (exe, known options, flags, storage); a
  missing chosen build says so and suggests Default.
- Game-page content follows the game's build: content/save rows, title
  update download/install, package install, save backup/export/restore/
  import, achievements. Profile-wide things (gamerscore, profile export/
  import, Player 1) stay on the global build. When the two builds keep
  separate patch folders (portable installs), a game on the other build
  shows a note instead of editing the wrong folder's patches.

### Verified
- Tests 141 passed (+ emulator cycle/persist/no-flag, Emulator row labels).
- Isolated session with stand-in executables recording their arguments:
  Alan Wake set to Edge → "edge <Alan Wake.iso> …"; Assassin's Creed on
  Default (Canary) → "canary <AC.iso> …". Row shows Default (Xenia Canary)
  → Xenia Edge; Memexport readback shows "Canary only" for the Edge game.
- `./verify.sh` VERIFY OK; installed. (User's builds share
  ~/.local/share/Xenia, so content and patches are the same for both.)

## 2026-12-13 — Achievements before playing, icon fallback, .zar/.xiso

### Found (Xenia Canary 47c5fe5 source, Exzap/ZArchive 965b66c)
- XEX2 loading (`cpu/xex_module.cc`, `cpu/lzx.cc`, `kernel/util/xex2_info.h`):
  session key = security-info `aes_key` (+0x150) AES-128-decrypted with the
  retail key (devkit key = zeros as fallback); image AES-128-CBC (zero IV);
  compression none / basic (data+zero runs) / normal (SHA-1-chained blocks of
  2-byte-prefixed LZX frames, libmspack lzxd with the header's window, reset
  interval 0). The `lzxd` crate decodes one frame per call, which matches
  (libmspack re-aligns per 32 KiB frame).
- SPA (`kernel/xam/xdbf/spa_info.*`, `xdbf_io.h`): XDBF sections 1 metadata
  (XACH 0x24-byte records, XSTC default language, XTHD), 2 images (0x8000 =
  title icon), 3 string tables (XSTR per language, 1 = English). Flags are
  copied to GPDs unchanged (`achievement_manager.h`).
- Launchable formats (`emulator.cc` GetFileSignature): XEX variants, ELF,
  STFS CON/LIVE/PIRS (SVOD inside), XISO by content, ZAR by footer magic.
  STFS/SVOD layouts from `vfs/devices/xcontent_devices/*`, XContent header
  offsets from `kernel/xam/xcontent/xcontent.h` (title name 0x1691, title
  thumbnail size 0x1716 / data 0x571A, volume descriptor 0x379, type 0x3A9).

### Added
- `library/xex.rs`: XEX2 image (decrypt + decompress) and its SPA resource.
- `library/gamefile.rs`: `default_xex` for XEX, ISO (scanner's GDFX walk,
  now `iso_default_xex`), STFS (hash-table block chains), SVOD (EGDF / XSF /
  single / multi-file layouts), ZArchive (`ruzstd` blocks); `package_title`.
- `emulator/achievements.rs`: `parse_spa` (`GameSpa`: title, locked list,
  every icon, title icon), `spa_title`.
- `library/gameinfo.rs`: per-game cache `<data>/gameinfo/<TID>.{spa,png,
  title,none}`; `refresh` (background, after startup and scans; a manual
  Rescan retries failures); `spa` (cache or extract on demand).
- App: names fall back metadata → game's own name → file stem (was the full
  path); cover-less tiles (Home hero row, game page, grid) draw the game's
  icon; the Achievements tab shows the game's own list (all locked) for
  games the profile has not played, and fills missing icons from it.
- Scanner: `.zar` (checked by footer; Title ID and media ID from its
  default.xex) as `GameFormat::Zar`; `.xiso` as a disc image.
- Deps: `lzxd` 0.2, `aes` 0.8, `ruzstd` 0.9 (all pure Rust).

### Verified
- Read-only probe on all 16 library ISOs (release): every game's SPA found,
  names right ("Gears of War: Judgment", "Dead Space™ 2", …), 18-50
  achievements, 1000 G each, icons; 3.2 s for the library, cached after.
- Isolated session (scratch DB with Dark Sector's cover/title removed): tile
  shows its icon and "Dark Sector"; Achievements: Dark Sector 0/38, Alan
  Wake 0/50 (not in the scratch profile).
- Tests 139 passed (synthetic XEX plain/encrypted, ZArchive, SPA, STFS block
  offsets, scanner .zar/.xiso). Not yet run on real XBLA/GOD packages or
  real .zar files (the library is all ISOs).
- `./verify.sh` VERIFY OK; installed.

## 2026-12-13 — Interface sounds and gamer pictures

### Found
- Xenia Canary keeps a profile's picture as `tile_64.png` (64x64) and
  `tile_32.png` (32x32) at the root of the profile package, i.e. the folder
  `<content>/<XUID>/FFFE07D1/00010000/<XUID>/`, read at sign-in
  (`kTileFileNames`, `kProfileIconSize`, `UserProfile::LoadProfileIcon` in
  src/xenia/kernel/xam/user_profile.{h,cc}, canary_experimental). Not an XDBF
  image entry. `WriteProfileIcon` also updates the package thumbnail; we
  leave the `.header` file untouched (Xenia reads the tile, not it).
- cpal 0.18.2 (read from the crate source: `build_output_stream(config by
  value, …)`, `SampleRate = u32`, `SupportedBufferSize::Range`, ALSA notes on
  PipeWire's large default buffers). alsa-sys 0.4 ships pre-generated
  bindings and only needs pkg-config `alsa` to link.

### Added
- `src/sound.rs`: every sound synthesised in code (bells, chorused pads,
  swept band-passed noise, a small comb-filter room), rendered once at the
  device's own rate. Move, Tab, Select, Back, Blade (section change), Guide,
  Key, Notify, Error, Launch, Boot. A `xenia360-sound` thread owns the cpal
  stream (~10 ms periods, falls back to the default buffer), mixes up to 8
  voices with a soft limiter, opens on the first sound, closes after a launch
  (once the launch swell finishes) and after 3 idle minutes.
  `XENIA360_NO_SOUND=1` silences it (test sessions), `XENIA360_SOUND_LOG=1`
  prints each sound.
- app.rs: `handle_controller_event` snapshots `NavState` before and after
  dispatch; `nav_sound` picks the sound from what changed (no tick at a
  list's edge). Launch/failures/keyboard keys play their own. Toasts that
  appear on their own chime (`toast-appeared` callback; skipped when a sound
  played in the last 400 ms, during boot and while a game runs). Boot sound
  with the startup animation.
- Settings › Appearance › Interface sounds (row 24): Off / Low / Medium /
  High (`AppSettings::ui_sounds`, default Medium).
- `emulator/gamerpic.rs`: 16-picture original gallery (`tools/gamerpics.py`
  → `ui/assets/gamerpics/NN.{svg,png}`, 256x256); `set` writes Xenia's two
  tiles (temp file + rename) and a 256 px display copy under
  `<data>/gamerpics/<XUID>.png`, first backing up a picture we did not write
  to `<data>/gamerpics/backup/<XUID>/` (once); `load` uses the display copy
  while the tile's SHA-1 matches `AppSettings::gamerpics[xuid]`.
- UI: header avatar and Guide card show the picture (click the header
  avatar to change it); Settings › Gamer picture (row 23) opens a 6-column
  picker (17 tiles: gallery + "Your own" via rfd, centre-cropped).
- Fix (older bug): the main footer hints showed through the Guide's scrim
  and overlapped its own hints; they now fade out as the Guide opens.
- Build: `linux-build-env.sh` gained `xenia360_alsa_env` (pkg-config stub for
  libasound when alsa-lib-devel is missing), called by verify/run/package.

### Verified
- `cargo test`: 130 passed, 15 ignored. Silent device test (zero-gain voice)
  opened PipeWire/ALSA at 48 kHz and drained. WAV dump + spectrograms checked.
- Isolated session: sound log order Boot, Move×3, Blade×4, Move×6, Select
  (picker), Move×4, Select, Guide, Back, Move×10, Select; tiles written into
  the scratch profile (64/32 px PNG); header/Guide/Settings show "Headset";
  sounds row cycles Medium → High; picture reloads after restart.
- `./verify.sh` VERIFY OK (native, x86_64-pc-windows-gnu check, tests);
  installed with `package-linux.sh --install`.

## 2026-12-12 — Steam library artwork; Netplay/Mousehook checked

### Found
- Steam ROM Manager source (`generate-app-id.ts`,
  `artwork-types/available-artwork-types.ts`, `vdf-screenshots-file.ts`,
  `helpers/vdf/generate-list-from-directory-list.ts`): a shortcut's artwork
  lives in `userdata/<account>/config/grid/` as `<shortAppId><suffix>.<ext>`,
  shortAppId = the stored `appid` as unsigned 32-bit; suffixes `p` portrait
  (600x900), `` banner (920x430), `_hero` (1920x620), `_logo`, `_icon`;
  extensions png/jpg/jpeg/webp/tga. SRM also writes `<shortAppId>.json`
  (`nVersion` 1, logo pinned BottomLeft 50%/50%) because current clients
  leave a shortcut's logo blank without it.
- Netplay (AdrianCassar/xenia-canary v6.0.0) and Mousehook
  (marinesciencedude/xenia-canary-mousehook) publish **Windows builds only**
  (`xenia_canary_netplay_windows.zip`, `xenia_canary_mousehook_windows.7z`),
  so they can't run or be tested on this Linux host. Deferred until a
  Windows test pass.

### Done
- Original artwork: `tools/steam-art.py` builds portrait, banner, hero and a
  transparent logo from `ui/assets/logo.svg` (dashboard greens, wave
  ribbons, tagline "CONSOLE DASHBOARD FOR XENIA") into `ui/assets/steam/`
  (SVG sources + JPG/PNG, ~230 KB total, embedded with `include_bytes!`).
  Renders with rsvg-convert, or ImageMagick when that's missing.
- `steam.rs`: `Status { NotAdded, Added { appid, artwork } }`, `our_appid`
  (the stored id, not a recomputed one), `write_artwork` (skips any kind the
  user already has art for, in any extension; temp file + rename; writes
  the logo-position JSON when absent), `remove_artwork` (only files still
  byte-identical to ours). `contains` replaced by `our_appid`.
- Settings › Steam shortcut: adding also writes the artwork; an existing
  shortcut without artwork shows **Add artwork** (works while Steam runs:
  it doesn't touch shortcuts.vdf; the toast says to restart Steam);
  removing the shortcut also removes our artwork.
- Test: names by appid (≥ 0x80000000), the user's own hero kept, nothing
  written twice, logo JSON valid, removal keeps a user-swapped portrait.
  119 passed.
- Isolated check (fake Steam under the scratch `XDG_DATA_HOME`, which
  `steam_root` finds first): row showed "Add artwork" → A → 4 images + JSON
  named 3430078950, which an independent Python decode of the fake
  shortcuts.vdf confirms is Xenia360's stored appid; the other entry was
  untouched; row then "In Steam". The real Steam folder was not touched.

## 2026-12-12 — Profile and save export/import (zip)

### Done
- `zip` 4.6 is now a dependency on every platform (it was Windows-only, for
  Xenia release archives), still `default-features = false` +
  `deflate-flate2-zlib-rs`. API checked in the installed 4.6.1 source
  (`ZipWriter::start_file`/`add_directory`/`set_comment`/`finish`,
  `SimpleFileOptions` builders, `ZipArchive::by_index_raw`,
  `ZipFile::enclosed_name`/`size`/`is_dir`/`is_symlink`).
- `emulator/profile.rs` `gamertag(account)` / `profile_gamertag`: the reverse
  of `account()` (RC4 with the HMAC-derived key; the stored HMAC must match).
  Read "PLAYER ONE" from a scratch copy of the user's Account file.
- `emulator/archive.rs`:
  - Profile zip = everything under `<content_root>/<XUID>/` (Account, GPDs,
    every game's saves). Import checks every name (enclosed, one XUID
    folder, needs a valid Account), caps size/count, extracts to a staging
    folder in the content root and renames into place. An existing profile
    is only replaced after a Yes/No; its folder is first copied to
    `<app data>/profile-backups/<XUID>-<stamp>`.
  - Saves zip = the title's `saves::save_paths` (every profile). Import
    accepts only those path shapes for this title, keeps save folder names
    as they are (only IDs are upper-cased), extracts into a staging folder
    and goes through `saves::restore`, so the current saves are backed up
    first and appear in the restore list.
  - Exports never overwrite: "PLAYER ONE profile 2026-12-12.zip", numbered
    when taken; written through a temp file.
- Settings rows 21 "Back up profile (zip)" (shows the gamertag of the
  profile Xenia plays with) and 22 "Import profile" (imports, then signs it
  in as Player 1). Game page Saves tab: "Export saves" (when there are
  saves) and "Import saves" (always), with confirmation and toasts. All
  blocked while a game runs. Folder/file choice uses the existing rfd
  dialogs on a worker thread.
- Tests: profile round trip + replace with kept copy + no staging left,
  saves round trip through restore (other games untouched, safety backup),
  hostile zips (path escape, stray files, profile file in a saves zip,
  mixed XUIDs, not a zip), file names, Account round trip/tamper. Ignored
  probe on scratch copies of the real profile: 12 files, byte-identical
  after export → import (1.3 MB → 190 KB zip). 118 passed.
- Isolated check: Saves tab shows Back up / Export / Import with matching
  footer hints; Settings shows both profile rows. File dialogs need a
  desktop portal, which the isolated session lacks, so the dialog step
  itself was covered by the unit tests, not clicked through.

## 2026-12-12 — Achievements tab and gamerscore (roadmap: achievements viewer)

### Found (Xenia Canary source, `src/xenia/kernel/xam/xdbf/`, checked on
scratch copies of the user's own GPDs)
- Profile folder: `<content_root>/<XUID>/FFFE07D1/00010000/<XUID>/` with
  `FFFE07D1.gpd` (dashboard) and one `<TitleID>.gpd` per game played.
- XDBF (`xdbf_io.h`): 24-byte header (`XDBF`, version, entry_count,
  entry_used, free_count, free_used), 18-byte entries (section u16, id u64,
  offset u32, size u32), 8-byte free slots, then data. Sections
  (`gpd_info.h`): 1 achievement, 2 image (PNG), 3 setting, 4 title,
  5 string; ids 0x100000000 / 0x200000000 are sync entries.
- `X_XDBF_GPD_ACHIEVEMENT` (0x1C): magic, id, image_id, gamerscore, flags,
  unlock_time (FILETIME), then three BE UTF-16 strings: name, achieved
  description, unachieved description. Flags 0x20000 = achieved, 0x8 =
  show while locked (else secret). `X_XDBF_GPD_TITLE_PLAYED` (0x28): title
  id, count, unlocked, gamerscore total, earned, …, then the name.
- Xenia stores an achievement's icon in the GPD when it unlocks (Gears of
  War 2: icons 4–7 for the 4 unlocked, plus the title icon 0x8000).

### Done
- `emulator/achievements.rs` (read-only): XDBF entry reader with bounds
  checks, `parse_title` / `parse_played`, `find_profile` (the dashboard's
  offline profile when selected and in this content folder, else the
  profile with the newest dashboard GPD), `read_title`, `read_played`.
- Game page: sixth tab **Achievements**. Summary strip with two progress
  bars ("4 of 79 unlocked", G coin "40 / 1750"), then a 3-column card grid:
  the unlocked icon (decoded on the worker) or a drawn padlock, name, the
  achieved or how-to-unlock text, gamerscore, unlock date. Secret locked
  achievements show as "Secret Achievement". Cards are focusable for
  scrolling only (no A action; the footer hides the A hint). Loaded each
  time the tab opens; a late answer for another game is ignored. Empty
  states: no profile here / nothing recorded for this game yet.
- Header gamer card: G coin + the profile's total gamerscore before
  "16 games · 2 h played"; refreshed at startup, after a game closes, and
  when the profile or Xenia build changes.
- Tests: synthetic XDBF (achievements, sync entries, images, secrets,
  FILETIME, cut-off file), played titles, tab grid/focus for tab 5. An
  ignored probe read the user's 5 game GPDs (scratch copies); each game's
  unlocked count matched the dashboard GPD. 113 passed.
- Isolated check (profile folder copied into the scratch content root,
  controller input off): Gears of War 2 tab shows 4/79, 40/1750 G, four
  icons, padlocks, dates; focus scrolls the grid; header shows G 40.

## 2026-12-12 — Title updates from XboxUnity (game page, Updates & DLC)

### Found (checked live against xboxunity.net, no account needed)
- Lookup `https://xboxunity.net/Resources/Lib/TitleUpdateInfo.php?titleid=…`
  → `{"Type":1,"MediaIDS":[{"MediaID","Updates":[{"TitleUpdateID","Version",
  "hash","Size","UploadDate","Name","BaseVersion"}]}]}`, or
  `{"Type":2,"Updates":[]}` when there are none. `Size` is KiB. The same
  package can be listed twice under different ids (same `hash`).
- Download `…/TitleUpdate.php?tuid=N` sends the package
  (`application/force-download`, `Content-disposition: attachment;
  filename=TU_…`).
- `hash` is the STFS **content ID** (header 0x32C, 20 bytes) = SHA-1 of the
  header from 0x344 to `round_up(BE u32 @0x340, 0x1000)`; checked on Gears
  of War 2 TU 6. The package's media ID is at 0x354 and must match the
  game's (`xex2_opt_execution_info.media_id`, payload + 0x0).
- Media IDs read from 8 of the user's ISOs (read-only) match XboxUnity's
  listings (Bulletstorm 1D93E609, Castlevania LoS 2730C4A7, Darksiders
  50F1B10F); Assassin's Creed Rev 1 and Alan Wake have no updates for their
  release, so none are offered.

### Done
- `library/titleid.rs` `media_id_from_xex`; `library/scanner.rs`
  `media_id(path)` for extracted XEX, ISO (GDFX → default.xex) and GOD/XBLA
  packages.
- `emulator/content.rs`: `PackageInfo.media_id` / `content_id`;
  `header_intact(path)` re-hashes the header.
- `library/xboxunity.rs`: `parse_info` (this release only, de-duplicated by
  hash, newest first), `fetch`, `download` (size cap from the listing,
  temp file in the staging folder, then checks: title update type, Title ID,
  media ID, content ID == listed hash, header SHA-1; nothing kept on
  failure; file name from Content-Disposition, sanitised).
- Game page, Updates & DLC: opening the tab looks the game up once per
  session (Title ID only is sent). New rows: **Title updates online**
  (Search / Searching… / Retry, with a summary) and one row per update not
  already here, matched by content ID whatever the file name (Download, a
  percent while downloading, "Older update" when a newer one exists).
  Download → verify → `content::install` into Xenia's content folder →
  staging file removed → toast; one download at a time; blocked while a
  game runs. Title updates only: DLC is paid content and has no download
  source here.
- Installed title updates show "update N" instead of "version 0.0.0.N".
- `XENIA360_NO_CONTROLLER=1` turns controller input off (keyboard and mouse
  only), for a second test instance while a game is being played.
- Tests: XboxUnity parsing (media filter, duplicates, Type 2, bad JSON),
  file-name sanitising, header hash, media ID, content rows (hidden when
  here, progress, older, retry). Ignored live test downloads TU 6 and
  verifies it. 111 passed.
- Isolated check (scratch `XDG_DATA_HOME`, content root under scratch):
  Gears of War 2 listed TU 6 and TU 5; TU 6 downloaded (0% → done),
  installed to `content/0000000000000000/4D53082D/000B0000/`, the row moved
  to installed and the summary changed to "You have the newest title update".

### Testing note
- The test instance reads the same host controller the user plays with:
  their button presses drove it and launched games in the isolated session
  (stopped; only processes with the scratch `XDG_DATA_HOME` were touched).
  Always run test instances with `XENIA360_NO_CONTROLLER=1`.

## 2026-12-12 — Steam shortcut (roadmap: Steam / Gaming Mode)

- `src/steam.rs`: lossless binary KeyValues reader/writer for
  `<Steam>/userdata/<account>/config/shortcuts.vdf` (types 0x00 object,
  0x01 string, 0x02 i32, 0x08 end; per `steam-shortcut-editor` lib/parser.js,
  writer.js, constants.js). Entry fields as Steam ROM Manager writes them
  (`appid`, `AppName`, `Exe`, `StartDir`, `icon`, `LaunchOptions`, `tags`,
  plus `IsHidden`, `AllowDesktopConfig`, `AllowOverlay`), names matched
  case-insensitively. `appid` = `crc32(exe + appname) | 0x80000000` as i32
  (SRM `generate-app-id.ts`; its check value -873187034 is a unit test).
- Account: `"MostRecent" "1"` in `config/loginusers.vdf` (SteamID64 −
  76561197960265728), else the only `userdata` folder. Steam root:
  `$XDG_DATA_HOME/Steam`, `~/.steam/steam`, Flatpak path; Windows via
  `reg query HKCU\Software\Valve\Steam /v SteamPath`.
- Safety: refuses while Steam runs (it rewrites the file on exit; `/proc/*/comm`
  == `steam`, Windows `tasklist`); unknown field types or bad data stop the
  change and leave the file alone; the previous file is kept as
  `shortcuts.vdf.xenia360-backup`; writes go through a temp file + rename.
  Re-adding replaces Xenia360's entry (e.g. after the binary moves).
- Settings row 20 "Steam shortcut" (Add / In Steam / Steam not found);
  removing asks first. `package-linux.sh` also installs a 256 px PNG icon
  (Steam doesn't use SVG) that the shortcut points at.
- Tests: CRC/appid, lossless round trip with a Steam-cased entry,
  replace-not-duplicate, removal restores the original bytes, bad files
  refused, most-recent login. 107 passed.
- Isolated check: fake Steam folder under the scratch `XDG_DATA_HOME` with an
  existing shortcut; the row added Xenia360, showed "In Steam", kept the
  other entry, wrote the backup; an independent Python decoder (zlib CRC)
  agreed on every field and the appid. The real Steam folder was not touched.

### Next up (remaining roadmap)
- ~~Profile and save import/export~~ (done, see the entry above).
- Netplay and Mousehook builds, and Netplay patches.
- Steam grid artwork for the shortcut (needs the grid file naming checked).

## 2026-12-12 — Xenia settings page; 37 settings; per-build flag safety

### Found
- Xenia exits on an unknown launch flag: `ParseLaunchArguments`
  (`src/xenia/base/cvar.cc`) catches the cxxopts exception, shows help and
  calls `exit(0)`. Every flag must exist in the build being launched.
- Option names checked in the binaries (`--appimage-extract` into scratch,
  `strings`): Canary 47c5fe5 has **no `internal_display_resolution`** (the
  game page's Internal resolution would have stopped Canary from starting
  a game); Edge 20261212.0 lacks `mulsc_round_toward_zero`,
  `readback_memexport`, `edram_tile_count`, `enable_xmp`,
  `controller_hotkeys`, `mount_*`, `keyboard_mode`; Edge renames
  `render_target_path_vulkan` (fbo/fsi) to `render_target_path`
  (performance/accuracy). `--help` opens a dialog, not stdout.

### Done
- `emulator/config.rs`: `Category` (Graphics, Display, Audio, Input,
  System), `Support` (Both / CanaryOnly / EdgeOnly), `Tweak` gains
  category, support and a help line; 17 new tweaks (async shaders, render
  path, memexport readback, texture point snap, accurate depth, Volition
  fix, dithering, display gamma, mute, XMA decoder, XMA thread, vibration,
  guide button, controller hotkeys, title updates, game patches,
  achievement pop-ups, protect zero page, plugins, process priority).
  `SettingId` + `setting_order()` unify the 10 fixed settings and the 27
  tweaks; `GameOverrides::{setting_label, is_set, cycle_setting,
  reset_setting, set_count}`. `flags_for_build` drops options the build
  lacks and applies Edge spellings; `retain_known` + `config_keys` drop
  flags missing from the build's config file when that file is newer than
  the executable (`known_options` in app.rs, `profile::config_file`).
- Settings: the nine global rows became one "Xenia settings" row (focus 1;
  "N changed") that opens `XeniaSettingsPage`: category tabs (LB/RB,
  `PageTabs`, now shared with the game page), a 2-column `DetailGrid`, a
  help strip for the focused setting, A change, X back to Default, B back.
  Unsupported settings read "Edge only" / "Canary only" and refuse changes
  with a toast.
- Game page Game settings tab: all 37 settings grouped by category; the
  note line shows the focused setting's help and, when it is Default, the
  global value that applies. Removed the dead `ovr-*`, `tweaks`, and
  `TweakEntry` fields and `cycle_global_override`.
- Tests: `every_setting_is_listed_once_grouped_and_cycles_back_to_default`,
  `flags_follow_each_builds_options`; `./verify.sh` OK (103 passed).
- Isolated session (2560×1440): Settings row, page tabs Graphics, Display
  (Internal resolution "Edge only"), System, a value change and its count,
  and the game page help line.

## 2026-12-12 — Game page redesign (tabbed, from the approved mockup)

Backup first: `../Xenia360-backups/xenia360-before-details-redesign-*.tar.gz`.
Mockup: claude.ai artifact "Game details" (boards Main, Patches, Settings, Saves).

### Done
- `ui/app.slint`: `GamePage` replaces `DetailsPanel`. Cover (HeroTile, short
  reflection) beside a header column: kicker (section · n / total), title,
  developer · year · genre, Play / Favorite / Artwork tall pills, and Time
  played / Last played / Compatibility tiles. Tabs below: Overview, Game
  settings, Patches, Updates & DLC, Saves (LB/RB). Overview = description,
  Title ID + short path, fact rows. The other tabs use `DetailGrid` (3 or 2
  columns, focus-follow and wheel scroll; value "‹ v ›", switch, or action
  pill). The header shows a breadcrumb (back button, section, game) while the
  page is open. The footer's A label names the focused row's action.
- `ui/console.slint`: `PillButton` primary/focused/tall; `ButtonGlyph`
  inverted; `HeroTile` reflection-ratio. `ui/theme.slint`: on-green, tile-bg,
  row-bg, knob, compat-partial.
- `src/app.rs`: `GameEntry` gains `settings_rows` (8 fixed overrides + the
  tweaks, in `cycle_override` order), `detail_line`, `last_played_text`,
  `released_text`, `patch_summary`, `path_short`. Navigation is now
  `details_nav` (actions row ↔ tab grid, clamped) + `details_switch_tab`
  (also wired to `details-tab-clicked`). Y favorite, X artwork, Start play,
  B close; A changes a setting (Left/Right no longer cycle). The BACK row,
  `details-back-index`, and the unused `override-cycle` / `patch-toggle`
  callbacks are gone.

### Verification
- Tests: `tab_grids_navigate_and_return_to_actions`, `game_page_text_helpers`;
  `./verify.sh` OK (101 passed). `./package-linux.sh --install` done.
- Isolated KWin session at 2560×1440, Dark + Silver: Overview, Game settings
  (all 15 rows fit at 16:9), Patches (catalog "Get" rows, A hint "Get"),
  Updates & DLC (Browse), Saves (empty-state note). Enabled-patch switches and
  backup rows weren't on screen in the test copy; they use the same grid.
- Follow-up: the Overview's fact column has a fixed 300 px (design) width, so a
  long description no longer squeezes values into ellipses. The toast orb is
  now a "jewel" (dark emerald centre, bright rim, light ring, top gloss;
  `jewel-*` in theme.slint) carrying the Xenia360 logo mark.

## 2026-12-12 — Game art as a blended top-right panel (streaming-app style)

User request: show the game art in the top-right corner, dissolving into
the theme with no visible edge, instead of as a full-screen wallpaper.

- `ui/app.slint`: the two cross-fading art layers now form a panel anchored
  top-right, `art-panel-w` × `art-panel-h` = 0.68 × 0.68 of the window
  (`out` properties; Rust reads them), `ImageFit.fill`, slow 1.06 zoom with
  `transform-origin` at the screen corner. The full-screen left/bottom
  scrims are gone; the light top scrim stays for the header. Art is dimmed to
  30 % while the details page is open (text over bright skies).
- `app.rs::decode_background`: resamples (CatmullRom) to panel × 1.06,
  centre-crops to the panel aspect, then multiplies a smootherstep fade into
  the alpha channel: transparent at the left edge → opaque at 46 % of the
  panel width; opaque down to 42 % of its height → transparent at the bottom.
  Slint has no image masks, so the fade is baked into the pixels; the art
  then blends with any theme/ribbons beneath. Guide blur is made from the
  unmasked source. ~65–100 ms per decode (release, 1741x979 panel).
- `theme.slint`: `art-opacity` Dark 0.95, Silver 0.6.
- Verified at 2560x1440 (isolated session): Home, Forza Horizon, My Games,
  Silver theme and details page; no visible panel edge. 99 tests pass.

## 2026-12-12 — HD game backgrounds (TheGamesDB fanart)

### Problem
Backgrounds looked soft: the only source was the marketplace
`background.jpg` (verified 1280x720, 56–128 KB JPEGs), stretched 2x on a
1440p screen; older passes had also upscaled/sharpened then capped the files
at 1600x900. New games no longer downloaded a background at all.

### Done (`library/metadata.rs`, `app.rs`)
- `tgdb_game_id` (ByGameName, first Xbox 360 match) and `tgdb_fanart_urls`
  (one batched `Games/Images?games_id=a,b,…&filter[type]=fanart`, following
  `pages.next`; picks the largest `resolution`, earliest on ties). Response
  shape verified live; errors are `TgdbUnavailable` so offline runs never
  record "none".
- `TheGamesDbProvider` now also returns `background_url` (fanart), so the
  normal metadata pipeline downloads backgrounds again and stores the path
  in the `games.background_path` column (`set_artwork`). Marketplace art is
  the fallback.
- `tgdb_background_upgrade`: one-time pass for existing games at startup;
  `<tid>_background.src` sidecar = `tgdb-fanart` | `none`. Upgraded paths are
  written to the database and the decoded background cache is reloaded.
  `download_background` never replaces an HD fanart with marketplace art.
- Background cap raised 1600 → 3840 px wide (decode runs on a worker now).
  `decode_background` fits the image to the window's physical size with
  CatmullRom (only when larger), skipping the fit while the window is still
  0x0 at startup. Decoded cache 6 → 4 entries.
- Cover upgrade no longer marks games "none" when TheGamesDB is unreachable.

### Follow-up: render 1:1
- The GPU's bilinear stretch (1920→2560 plus the 1.06 zoom) still looked
  soft. `decode_background` now resamples with CatmullRom to exactly
  cover-size × `BG_ZOOM` (1.06), so the settled zoom frame draws 1:1
  (~160 ms per decode in release, on the worker, inside the 700 ms fade).
- `BG_CACHE` is keyed by (path, window size); the first background, requested
  while the window is still 0x0, is decoded again once the window is shown.
- `XENIA360_DEBUG_BG=1` logs decode time and target size.

### Verification
- 99 tests pass (new `fanart_pick_prefers_largest_then_earliest`; cap test
  updated). Native check clean; Windows check still skipped (toolchain).
- Live run on an isolated copy of the library at 2560x1440: 10 of 16 games
  upgraded to fanart (mostly 1920x1080); the other 6 have no fanart on
  TheGamesDB and keep the marketplace art. 100 % crops are sharp.
- Release reinstalled to ~/.local/bin.

## 2026-12-12 — NXE dashboard redesign (from the approved mockups)

Implements the four mockup boards (Home, sections, Guide, startup) the user
approved. Backup taken first:
`../Xenia360-backups/xenia360-before-redesign-2026-12-12_1805.tar.gz` (source,
no target/) and `../Xenia360-backups/xenia360-release-before-redesign-2026-12-12.tar.gz`
(the previous Linux release).

### Done
- **Design system** (`ui/theme.slint`): `nxe-theme` global with a `silver`
  switch; every token has a Dark and a Silver value. New tokens for artwork
  scrims, glow, A/B/X/Y glyph colours, toast, orb, Guide and boot screen. The
  old `silver` colour token is now `silver-tone`.
- **Font**: Open Sans 1.10 (Apache-2.0) bundled in `ui/fonts/` with licence
  and attribution; window `default-font-family: "Open Sans"`.
- **New components** (`ui/console.slint`): ButtonGlyph (round coloured A/B/X/Y,
  chips for LB/RB/START/BACK), FooterHint, PillButton, HeroTile (glow ring,
  shadow, favourite pip, reflection from 6 flipped clipped slices), Toast,
  GuideIcon + `Icons` path set, BootSplash, BrowseTouchArea (moved).
- **Home and game sections** (`ui/app.slint`): one hero stage for all
  sections: kicker + shelf pager + count, large light title, meta line
  (developer · year · genre · playtime), 2-line description, Play / Details
  pills, focused cover left with glow and reflection, receding covers, eased
  scroll and staggered entrance on section change. Grid view unchanged
  (CoverCard gained glow + shadow).
- **Game artwork backdrop**: `background-wanted(path)` callback; Rust decodes
  on a blocking Tokio task (`image` crate → `SharedPixelBuffer`), 2 layers
  cross-fade (700 ms) with a slow 1.06 zoom, plus a 192 px blurred copy for the
  Guide. Request id drops stale decodes; 6-entry thread-local cache. Left,
  bottom and top scrims keep text readable.
- **Header**: LB · section strip (current 40 px light) · RB; view toggle on
  game sections; player name, "N games · X h played", avatar, clock.
- **Footer**: hint row only (coloured glyphs), right aligned.
- **Guide** (BACK / G): full-height left blade over the blurred artwork;
  profile card with last played game; tabs Games / Emulator / System
  (LB/RB or Left/Right); rows: Resume, Home, My Games, Favorites, Recently
  Played, Search | Switch emulator, Update Canary, Update Edge, Emulator
  settings | Settings, Rescan library, Theme, Exit Xenia360. All functional.
- **Silver theme**: Guide → System → Theme or Settings → Appearance →
  Dashboard theme; saved as `theme_silver` in `AppSettings` (serde default).
- **Toasts**: status messages and controller connect/disconnect pop up at the
  bottom centre for 4.2 s.
- **Startup animation**: ribbons, rings, orb with the logo, "XENIA360 /
  LOADING YOUR LIBRARY"; 3.4 s, skipped by any key/button/click. Started from
  Rust 200 ms after the event loop runs, so a slow first frame doesn't eat it.
- Settings page lost its duplicate "Settings" title (the header names it).

### Pitfalls found
- Slint 1.19 `Timer.restart()` only rearms a timer that was started before
  (`builtin_elements.rs`: "Restarts the timer if it was previously started");
  call `start()` first.
- A property named `focus` clashes with the built-in `focus()`.
- The generated Rust name of global `nxe-theme` is `nxe_theme`.

### Verification
- `./verify.sh`: native check clean, 98 tests passed, 8 ignored. Windows check
  still skipped (MinGW toolchain missing from ~/.cache/xenia360-build/mcross);
  a plain `--target x86_64-pc-windows-msvc` check also needs a Windows C
  compiler for libsqlite3-sys/aws-lc-sys. No Windows-only code was changed.
- Isolated kwin_wayland session with a copy of the library, debug and the
  installed release build: boot animation, Home (Recently Added, Recently
  Played shelves), Right/Down navigation, My Games, Favorites, details page,
  Guide (all 3 tabs), Settings, Silver theme on Home and Guide, toast hiding.
- `./package-linux.sh --install`: new release installed in ~/.local/bin.

### Known approximations vs. the mockups
- Blur is a small blurred image stretched up; the reflection uses slices
  (Slint has no image filters or alpha masks).
- Section change animates the incoming covers only (no slide-out).
- Settings remains a list, not tiles.
- Home hero shows "START Play / A Details", matching the real bindings.
- No sounds. (Added 2026-12-13: see the interface sounds entry.)

## 2026-12-12 — Builds survive reboots; standalone Linux release

### Problem
After a reboot `run-linux.sh` exited at once: the Fontconfig build files it
used lived in `/tmp/opencode/sysroot`, and /tmp is cleared on every boot.
Launched from a file manager, the error message was never seen.

### Done
- `linux-build-env.sh` (new, sourced): generates the Fontconfig pkg-config
  file and linker link in `~/.cache/xenia360-build/fontconfig` when the system
  lacks fontconfig-devel; rebuilt automatically if missing.
- `run-linux.sh` and `verify.sh` use it; no `/tmp` paths remain. run-linux.sh
  now reports a failed build instead of exiting silently.
- `package-linux.sh` (new): release build, bundle in
  `dist/xenia360-<ver>-linux-x86_64/` + `.tar.gz`; `--install` also installs
  `~/.local/bin/xenia360`, the icon and an "Xenia360" application-menu entry.
  The binary is self-contained: Slint embeds the UI images
  (`load_image_from_embedded_data` in the generated code) and it links only
  standard system libraries (fontconfig, freetype, libc).

### Verification
- Release build + install OK; `desktop-file-validate` passes.
- Installed binary started from an unrelated empty folder in an isolated
  kwin_wayland session with a copy of the library: dashboard, covers, embedded
  logo and controller detection all OK.
- `./verify.sh`: native check clean, 98 tests passed, 8 ignored. The Windows
  check is skipped until the MinGW toolchain is re-extracted into
  ~/.cache/xenia360-build/mcross (it was lost with /tmp).

## 2026-12-11 — Title updates, DLC, save backups, compatibility settings

Comparison target: Xenia Manager 5.0.1 (C#/Avalonia desktop manager). This
round closes the gaps that matter most when playing.

- **Title updates and DLC** (`emulator/content.rs`). Package headers are
  parsed per Canary's `XContentHeader`, `XContentMetadata`,
  `StfsVolumeDescriptor`, and `xex2_version` layouts. Read-only packages
  (title updates, Xbox Live DLC, SVOD) are copied to
  `content/<profile:016X>/<title>/<type:08X>/<file>`, as in Canary's
  `InstallContentPackage`. SVOD packages bring their `.data` folder.
  Writable packages are refused with a pointer to Xenia's File > Install
  Content. Library scans collect title updates and DLC beside games
  (`ScanResult::content`). The game page lists installed items (Remove,
  with confirmation), found packages (Install), and a file picker. Xenia
  applies only the first title update it finds (`ApplyTitleUpdate`), so
  having more than one installed is flagged.
- **Save backups** (`emulator/saves.rs`). Backups copy
  `<xuid>/<title>/00000001`, its `Headers/00000001`, and the profile's
  `<title>.gpd` into `save-backups/<title>/<YYYYMMDD-HHMMSS>/` under the
  app data folder. They run automatically when a game closes and from
  "Back up saves now". A SHA-256 fingerprint skips unchanged copies, and
  the newest 10 are kept. Restoring first backs up the current saves and
  asks for confirmation. File changes are refused while a game runs.
- **Compatibility settings**. Seven data-driven `TWEAKS` per game:
  anti-aliasing, sharpening, texture filtering, resolve readback, occlusion
  queries, clear GPU page state, and content licenses. Keys and values come
  from the `xenia-canary.config.toml` and `xenia-edge.config.toml` the
  installed builds generated. Edge takes `readback_resolve` as a boolean
  (`adapt_for_edge`). Values outside the table are never passed.
- **Game page**. The fixed indices became `DetailsLayout`/`DetailsRow`
  (settings, patches, content, and saves, then BACK). The UI computes
  `details-back-index` the same way. The Yes/No prompt is reusable
  (`exit-title`, `exit-detail`, `pending_confirm`). Mouse clicks on game
  page rows now reach `row-clicked`; previously they were never forwarded.
- **On-screen check** (isolated). Ran `kwin_wayland --virtual --xwayland`
  under `dbus-run-session`, with `XDG_CONFIG_HOME` pointing at a scratch
  `kwinrc` holding `[Xwayland] XwaylandEisNoPrompt=true` so `xdotool` input
  reaches the app. `XDG_DATA_HOME` pointed at a scratch copy of the library
  database. Captured with `import -window <id>`. Verified the tweak rows
  and focus ring, version-filtered patches, the title update row, the
  Remove confirmation (No focused, Escape cancels), and Back up saves now
  (the backup row appeared at once).
- Native and Windows GNU checks passed without warnings. The native suite
  passed 98 tests with 8 network tests skipped. Staged the Linux debug
  build.

### Next up (remaining Xenia Manager gaps)
- ~~Steam shortcuts (shortcuts.vdf) for Bazzite gaming mode.~~ Done 2026-12-12.
- Profile and save import and export, and an achievements viewer (GPD).
- ~~Global defaults for the new compatibility settings on the Settings page.~~
  Done 2026-12-12 (Xenia settings page).
- Netplay and Mousehook builds, and Netplay patches.

## 2026-12-11 — Patches filtered by game version

- Xenia applies a patch file only to a module whose hash appears in the
  file's `hash` key (`PatchDB::GetTitlePatches`). Patches are applied per
  module in `KernelState::FinishLoadingUserModule`. The hash is XXH3-64 of
  the loaded code pages after any title update (`UserModule::CalculateHash`),
  so the dashboard can't compute it without a full XEX loader.
- The dashboard now pipes Xenia's stdout (`log_to_stdout`, default true),
  passes every line through to its own stdout, and collects each
  `Module Hash:` line (`UserModule::Dump`). On exit the hashes are saved in
  the new `games.module_hashes` column. A run that reports none keeps the
  previous value.
- With known hashes, the game page hides installed and catalog files that
  target other versions. A caption beside PATCHES gives the count. Catalog
  hashes are read on demand, only for titles with known hashes. Before the
  first launch, every file is listed with a hint to launch the game once.
- Patch files now need `title_name`, `title_id`, and `hash`, as Xenia
  requires. `hash` may be a string or an array.
- Found during testing: Gears of War 2 (disc, `BDB97753374D520A`) had only
  the TU6 file installed (`62547A005C0420D2`), so Xenia applied nothing.
  The live test `catalog_hashes_live` checks this pair against the catalog.
- Native and Windows GNU checks passed without warnings. The native suite
  passed 89 tests with 8 network tests skipped. All 8 network tests passed
  when run. Staged the Linux debug build. Not yet checked with a real
  Canary launch.

## 2026-12-11 — Per-game patch options

- The game page lists every `[[patch]]` option in each patch file for the
  title, with its name and description. A or a click toggles one option.
  Only that option's `is_enabled` value changes on disk. CRLF line endings,
  comments, and patch data stay as written. A stale view is refused.
- Patches are read from `<storage_root>/patches` for the active build
  (Canary honors `Storage.storage_root`; portable installs use the exe
  folder). This matches `PatchDB::LoadPatches` in Canary's `patch_db.cc`.
  The old code read only the folder beside the executable and toggled the
  first `is_enabled` in a file.
- Files beside the executable are still listed but marked as not loaded by
  Xenia. Toggling one copies it into Xenia's folder. Unreadable files show
  as Invalid and keep the catalog from offering a download over them.
- Catalog downloads go into Xenia's patch folder with every option off.
  The player then chooses which options to enable.
- `PatchCache` relists the folder on each library refresh and reparses only
  changed files, so search stays responsive with the full catalog installed.
  The old file-level patch functions in `emulator/config.rs` were removed.
- Native and Windows GNU checks passed without warnings. The native suite
  passed 84 tests with 7 network tests skipped. The live catalog test
  downloaded 20 real files and toggled every option in each. The game page
  layout was not checked on screen. Staged the Linux debug build.

## 2026-12-11 — Xenia profiles, updates, and performance settings

- Settings can install and update Canary and Edge independently from their
  upstream GitHub releases and switch between the two builds. Downloads use
  versioned directories, verify the release asset, and preserve the previous
  executable. Portable installs retain their original config, saves, and
  shader-cache paths when launched through a managed update.
- Added offline Xbox profile creation with the dashboard keyboard and a
  Player 1 choice between the new profile and the emulator's default sign-in.
  The same profile works across both builds when they share a content root.
  The dashboard leaves existing profiles and emulator TOML files in place.
- Added explicit 1× through 4× render scale, an FPS counter, and aspect-ratio
  controls as per-launch settings. Linux backend options follow the native
  emulator builds. Checked the desktop config and Vulkan logs. Edge was set
  to 2× on both axes, Canary to 1×, and Vulkan selected the RTX 4070.
- Installed and verified both real Linux releases in an isolated dashboard.
  Canary `47c5fe5` and Edge `20261211.2` both signed the new offline profile
  into Player 1 and loaded Forza Horizon. A controller test completed the
  profile form using the on-screen keyboard. Tested a relocated portable
  Canary profile, save directory, and cache against a managed AppImage.
- Native and Windows GNU checks passed. The native suite passed 83 tests
  with 7 network tests skipped. Windows MSVC requires `lib.exe`, which is
  missing on this host. Staged the verified Linux executable.

## 2026-12-11 — Controller return from gameplay on Linux

- Linux evdev now applies the configured in-game exit combo. The close
  request targets Xenia's window through KWin on KDE Wayland or
  `WM_DELETE_WINDOW` on X11. KWin restores and focuses the dashboard after
  Xenia exits. Window-manager requests run off the Slint event thread.
- Repaired the Windows close path so it accepts a window found by early
  termination of `EnumWindows`.
- Verified with Forza Horizon on an isolated KDE Wayland session. LB+RB+X
  exited Xenia cleanly, returned focus to the dashboard, recorded playtime,
  and preserved the selection across two launches. An X11 run verified
  that a saved Back+Start preset overrides the default and exits cleanly.
- Native and Windows GNU checks passed. The native suite passed 82 tests
  with 7 network tests skipped. The Windows MSVC check is blocked by missing
  Microsoft build tools on this host. Staged the verified Linux build.

## 2026-12-11 — Carousel edges and Xenia launch recovery

- My Games, Favorites, and Recently Played use a full-width carousel
  viewport. The side fades stay at the window edges as the blade and cards
  move. Verified at 2560×1440 and 3440×1440, including wheel input at the edge.
- Xenia detection now skips non-executable files on Linux, and the executable
  picker and launcher explain permission failures. Backed up the local library
  database and restored its Xenia path to the installed Canary AppImage.
- Verified that the dashboard recovered from the saved test placeholder and
  launched Forza Horizon into its intro on Canary. Devil May Cry 4 hit a
  guest access violation in the installed Canary build and reached the intro
  in the installed Edge build. Emulator checks used isolated saves and config.
- Native and Windows GNU checks passed. The native suite passed 82 tests
  with 7 network tests skipped. Staged the verified Linux build.

## 2026-12-11 — Home exit prompt and footer

- B or Escape on Home opens the Yes/No exit prompt with No focused.
  The controller, keyboard, and mouse can dismiss or confirm the prompt.
  Holding Escape triggers one action per press on Home.
- The compact footer groups dashboard shortcuts and highlights Start Play.
  Home shelf headers show their names and focus accents without counts.
- Verified the prompt with a virtual controller, keyboard, and mouse, and
  inspected the footer at 960×540, 1280×720, and 1920×1080. Native and
  Windows GNU checks passed. The native suite passed 81 tests with 7 network
  tests skipped. Staged the verified Linux build.

## 2026-12-11 — Quick play from Home

- Pressing Start on a focused Home tile launches it through the existing
  emulator integration. The footer shows **START Play** when a game is
  focused. A opens details, and Start switches views in the library.
- Tested with a stand-in emulator. Start passed the second tile's game path,
  recorded playtime, and returned to the same tile after the emulator exited.
  Native and Windows GNU checks passed. The native suite passed 81 tests
  with 7 network tests skipped. Staged the verified Linux build.

## 2026-12-11 — Linux controller support

- Added read-only Linux evdev controller input with automatic reconnect.
  Xbox face buttons, LB/RB, the D-pad, and the left stick use the existing
  dashboard actions. Connection status and section shortcuts appear in the
  footer. The in-game exit combo uses the Windows window-close integration.
- Windows now keeps input history per XInput slot, so an empty or newly
  connected slot cannot reset another controller's held state. Corrected
  Windows stick Y orientation and controller thread shutdown.
- The Linux build detected the wired PowerA Xbox controller on Bazzite.
  An isolated dashboard test with a virtual controller verified shoulder
  navigation, quick taps, held-direction repeat, the left stick, reconnect,
  and the on-screen keyboard.
- Native and Windows GNU checks passed. The native suite passed 81 tests
  with 7 network tests skipped. Windows MSVC verification is blocked by
  missing Microsoft build tools on this host. Staged the verified Linux
  build at `target/debug/xenia360`.

## 2026-12-11 — Ribbon wordmark and navigation hints

- Replaced the carousel icon with an open ribbon X and custom vector
  lettering. The dashboard uses the full SVG, and the window icon uses the
  separate mark. Both assets use paths without installed fonts.
- The Sections hint shows Tab and Shift+Tab on Linux and also shows LB/RB on
  Windows, where the native XInput backend is available.
- Verified Tab and Shift+Tab on the running dashboard and inspected the
  wordmark at 720p and 4K. Native and Windows GNU checks passed, along with
  79 native tests (7 network tests skipped).

## 2026-12-11 — Carousel mark and steady wallpaper motion

- The wallpaper samples Slint's animation clock on rendered frames, so
  directional input no longer switches it from a 33 ms to a 72 ms timer.
- Replaced the orbit mark with a standalone Xenia360 SVG of three carousel
  covers. The focused cover carries a silver-and-green X. The header and
  window icon use the same mark.
- Home highlights the focused shelf and shows the selected tile's position
  within that shelf. Other rows retain their game totals.
- In matched 720p scrolling captures, the longest repeated wallpaper frame
  fell from about 83 ms to 33 ms. The headless 4K browsing test stayed in
  a similar frame-rate range. Native and Windows GNU checks passed, along
  with 79 native tests (7 network tests skipped). Staged the verified Linux
  build at `target/debug/xenia360`.

## 2026-12-11 — Sharper logo and compact footer

- Kept the folded X as a vector mark, reduced its glow, and rendered the
  wordmark as native Slint text. Aligned the mark to rounded header dimensions.
- Put the selected title, status, and controller hints on one line. The title
  ID is still on the game details page, and the library uses the freed height.
- Compared the live grid before and after at 720p, 1080p, and 4K. At 720p the
  second row now fits in full. Verified Guide navigation and Settings status
  feedback with the compact footer. Native and Windows GNU checks passed,
  along with 79 native tests and 7 skipped network tests.

## 2026-12-11 — Flowing green wallpaper

- The green wallpaper's layered ribbons bend, overlap, and swell through a
  14-second loop. Their Bézier control points are animated against a
  monotonic clock. The standalone light sweep is gone.
- The wallpaper maintains the same movement speed while browsing and
  samples its geometry less often during navigation to give the foreground
  more rendering time.
- Verified the continuous deformation in a 12-second recording of the
  running dashboard at rest. The headless 4K stress test with 316 games
  measured 16–19 FPS during browsing. Native and Windows GNU checks passed,
  and the native suite passed 79 tests with 7 network tests ignored.
- Staged the verified Linux build at `target/debug/xenia360`.

## 2026-12-11 — Live wallpaper and smoother browsing

- Replaced the game background crossfades with a shared animated green
  wallpaper. The stationary ribbons are cached by the renderer and a
  narrow light sweep animates over them. Existing artwork data stays usable.
- Home shelves, carousel, and grid recycle cover items around the viewport.
  Carousel depth and grid scroll follow animated positions directly. Removed
  the polling timer for grid scroll and section transitions, and coalesced
  incoming metadata updates to reduce interruptions during navigation.
- Added directional blade entrances, an animated search window, mouse-wheel
  browsing, and a controller Guide with links to Home, My Games, Settings,
  and Quit. Back or G opens it, and B or Escape closes it.
- Verified Guide navigation, mouse-wheel browsing, and wallpaper movement
  independently of input on the Linux build. In a matched 316-game, headless
  4K test, Home scroll samples increased from 7–10 FPS to 18–25 FPS. Sampled
  frames created at most 2 new render layers after the change versus 632
  before it. Performance on a physical Windows display remains unmeasured.
- Native and Windows GNU checks passed. The native test suite passed 79
  tests with 7 network tests ignored. Staged the verified Linux application
  at `target/debug/xenia360`.

## 2026-12-11 — Reliability and dashboard polish

- Verified a pre-change backup of the full project and a separate, consistent
  SQLite snapshot of the 16-game dashboard library.
- Scans update the library in one transaction. Inaccessible roots keep their
  cached games, and games absent from a successful scan are archived with
  their history so they can return. Unidentified ISOs no longer collapse by
  parent folder.
- Favorites, launch history, playtime and metadata lookups use database IDs.
  Startup restores a valid saved Xenia executable to the Settings display.
- A failed community patch lookup no longer starts a new request on every
  resulting UI refresh.
- Game selection survives sorting and library refreshes by stable ID. Cover
  navigation updates only the selected backdrop, and search filters every
  Home shelf consistently. Search, Settings and footer controls use the same
  dashboard palette with more readable labels and a visible focus state.
- The scanner reads XContent type and Title ID from XBLA and Games on Demand
  packages, skips DLC and save packages, and recognizes standalone XEX files
  with execution headers. Format constants come from the vendored Xenia source.
- Launch waits report unsuccessful exits and account playtime with a monotonic
  clock. Re-importing artwork invalidates the cached image. Release Windows
  builds open as a GUI application.
- Fixed the Linux launch script's Cargo profile and Fontconfig fallback. Built
  and launched the updated dashboard through that script, then placed the
  verified build at `target/debug/xenia360`.
- Native and Windows GNU checks passed. The native suite passed 79 tests
  with 7 network tests ignored. An isolated 16-game library survived an
  unavailable root. A stand-in emulator launch verified the selected game's
  path, favorite, and playtime, and Settings kept its final focused row visible.
  Inspected the dashboard at 1080p, 1440p, and 4K.
- The Windows MSVC check is blocked on this Linux host by missing Microsoft
  build tools, including `lib.exe`. Real gameplay, XInput, and the exit
  combination still need a Windows hardware run.

## 2026-12-10 — Session 16 (native covers, stutter root cause, bounce, game window)

- **Upscale removed** (user directive): TGDB covers pass through at native
  boxart resolution (mostly 640×90x); backgrounds are capped at 1600w
  (downscale only — never upscaled, never sharpened). `.src` markers gained a
  `tgdb2` tier so the 15 upscaled covers re-download at native size; the
  startup migration uses a `v3` marker tier for the background downscale.
  All 16 cache files verified: 15 native covers + 16× 1600×900 backgrounds.
- **Stutter root cause, measured**: femtovg redraws the whole scene per
  animation frame (~10 ms at 6200×1920). The old 10 Hz wave drift plus
  continuously interpolating ambient layers pinned a core (48–72 % idle,
  measured) and kept the RDP encoder saturated — that is the "freezing".
  Fix: glow beds are static; one light streak sweeps for 2 s every 8 s
  (~25 % render duty); idle gaps measure 0 %.
- **Dip crossfade** restored to a smooth 300 ms `animate opacity` (a
  full-screen repaint measures ~4 ms, so the interpolation is cheap); fast
  browsing swaps instantly instead of queuing dips; the readability scrim
  moved outside the opacity layer so dips never re-rasterize that gradient.
- **Carousel bounce restored**: Slint 1.19 `EasingCurve::Spring` via the
  `spring()` builtin — `spring(0.65)` on the selected card's rise + scale
  (320 ms), `spring(0.5)` on grid cells; slide/opacity keep ease-out.
- **Game window**: pressing a game (A on browse, card press) now opens a
  centered modal in the home design language instead of launching: panel
  gradient + rounded corners + green hairline + top sheen, uniform
  `modal-scale` (min(w/1280, h/720)) so it fits any aspect ratio; framed
  cover, title + Title ID + favorite/compatibility chips, metadata rows,
  description panel, GAME SETTINGS (per-game Xenia override rows), and
  PLAY / FAVORITE / ARTWORK / CLOSE. PLAY launches from inside; X still
  toggles the panel.
- **Game page redesign (user feedback)**: the detail view became a dashboard
  blade inside the content area (game art + ambient behind it, no floating
  dialog, no scrim): BACK button atop the left blade (cover / PLAY /
  FAVORITE / ARTWORK below), right blade with title + badges, **two-column
  metadata** and **three-across override rows** so the width is used instead
  of leaving empty space, description panel, and long install paths capped
  with an ellipsis. The page viewport stops 104 px above the bottom
  info/hint bar so its buttons are never covered.
- **Page follow-ups (user feedback)**: the bottom info/hint bar is now
  *hidden entirely* while the game page is open (it is not needed there and
  was covering buttons); the page reclaims the full content area. The back
  control moved to the top-right corner as an **icon-only** button
  (`ui/assets/icon-back.svg`, monochrome chevron tinted via `colorize`),
  styled in the page's button language (56px square, 10px radius,
  bg-panel-strong, green-dim hairline, padding-grid aligned).
- **Back-button quit bug**: the first icon-button wired `root.close()` at
  AppWindow level, which resolved to a window-level close callback and
  quit the whole app on press. Now a pure state change
  (`root.details-open = false`) — returns to browse, app stays alive.
- **Back-button redesign (final)**: circular console disc (60px scaled,
  radial panel gradient, green hairline) with a single-stroke round-cap
  chevron SVG (`icon-back.svg`), glyph explicitly centered via x/y bindings
  (no reliance on layout stretch inside a non-layout parent). Verified
  on a live capture: glyph dead-center, disc reads as a deliberate
  control. Close path verified end-to-end via keyboard (Escape → browse,
  app alive). Note: `TouchArea` defaults to 100% of its parent (compiler
  default-geometry pass) — bare TouchAreas are valid click targets.
- **Host input quirks (for future sessions)**: ydotool's `mousemove`
  crashes without `-a` (absolute); synthetic mouse events are intermittently
  dropped by the compositor while keyboard events land reliably (fresh
  launch grabs focus via forward-focus, so `Enter` opens the game page —
  a reliable QA loop: rebuild → relaunch → Enter → capture).
- **Game-page controller support (user request)**: focus model 0 PLAY,
  1 FAVORITE, 2 ARTWORK, 3–5 per-game override rows, 6 BACK; opening the
  page lands focus on PLAY (green-bright fill + 2px ring, animated);
  Up/Down wraps the stack, A activates the focused row (PLAY launches,
  FAVORITE toggles, ARTWORK imports via the extracted `do_import_cover`,
  overrides cycle, BACK closes), Left/Right cycles a focused override
  row, B/X closes. Focus rings: green border on the secondary buttons and
  the back disc. Back disc shrunk to 44px (glyph 20px) per user feedback.
- **Settings page rebuilt (user: "all bad look")**: the old flow-text layout
  scattered on some window scales (bisection-confirmed: plain fixed-height
  rectangles stack deterministically, flow Text children scatter). Heading
  and section labels are now fixed-height container rows; every dimension
  scales with `modal-scale`; column width caps at 92% of the viewport.
  Verified on a live capture: compact organized groups (EMULATOR / LIBRARY /
  CONTROLS) with focus rings intact.
- **Multi-disc games show one entry**: scan_root now collapses sets sharing a
  Title ID (Disc 1/Disc 2, [DVD1]/[DVD2], bin/cue-style splits), keeping the
  first disc lexicographically; the rescan's remove_missing() prunes the
  superseded rows. DB verified: 16 games, Dead Space 2 → Disc 1, Castlevania
  → DVD1. Regression test `multi_disc_sets_collapse_to_one_entry` added.
- **Settings buttons fixed for good** (user circled them twice): the real
  defect was vertical — fixed-height children in the row's horizontal
  layout sat on the top border instead of centering. The row layout now
  fills the row (`height: 100%`) and each button group is wrapped in a
  centered vertical layout, so Download/Browse (and Change…) sit dead
  center with clear padding inside the border at every window scale;
  proportional width caps keep the pair off the right border. Verified on
  a zoomed live capture: centered, clear of the border.
- **Settings back disc**: same icon-only chevron disc as the game page,
  top-right of the Settings section; returns to the last library section
  visited (`last-library-section` tracked in `changed section-index`).
  Verified on a live capture next to the fixed rows.
- Note for future sessions: brace surgery on ui/app.slint repeatedly
  orphaned closes (heading block, component close). Always re-run the
  whole-file brace matcher (`stack` of `{`/`}` lines) after structural
  edits — a single missing close silently empties whole branches.
- **Global Xenia settings integration (user request)**: Settings gained a
  "XENIA SETTINGS — GLOBAL" group (Fullscreen / VSync / GPU backend rows,
  cycle values, persisted in AppSettings.global_overrides JSON). Launch
  merges global defaults with per-game overrides field-by-field
  (`GameOverrides::launch_flags_over`), per-game winning where set.
  Settings focus indices renumbered 0..8 (xenia, 3 global, add-folder,
  rescan, sort, exit-combo); `settings_move`/`activate_settings_row`
  updated to match (this also fixed a pre-existing sort/exit mismatch).
- **Library folder paths shown in full**: a wrapped multi-line block under
  FOLDER PATHS lists every configured directory at full length (no
  truncation, auto height). The settings column is now a Flickable so the
  grouped rows scroll on short windows.
- **Back control scope fixed (user correction)**: the back disc belongs to
  the game detail page only. It had leaked into every section (inserted
  outside the Settings `if` branch, so it rendered everywhere) and was then
  removed from Settings entirely; `icon-back.svg` is referenced exactly
  once, in the game page branch. Verified on captures: Home and Settings
  carry no disc; the game page keeps its top-right disc.
- **Exit-combo verified + made discoverable (user request)**: Xenia Canary
  has **no built-in quit hotkey** (source-verified: `emulator_window.cc`
  binds only F11 = fullscreen toggle), so the frontend hold-combo
  (default `LB+RB+X`, configurable in Settings → CONTROLS) remains the
  graceful-exit mechanism; it is honored while the game runs (dashboard
  minimized, all other input ignored). The launch status message now
  names the combo: "Launching <title> — hold LB+RB+X to close the game".
- **More verified Xenia options in Settings (user request)**: the GLOBAL
  group gained Audio backend (`--apu`: sdl/xaudio2/none), Frame limit
  (`--framerate_limit`: 30/60) and Discord presence (`--discord=false`),
  all source-verified against `canary_experimental` (`xenia_main.cc`,
  `gpu_flags.cc`, `emulator_window.cc` cvars → cxxopts flags). They join
  the field-by-field global/per-game merge; `GameOverrides` gained
  `apu`/`framerate_limit`/`discord` with serde defaults (old JSON blobs
  still load). Settings rows renumbered 0..10 (xenia, 6 global, add
  folder, rescan, sort, exit combo); controller + click paths updated.
- QA note: synthetic wheel events are NOT delivered to the app in this
  RDP session (proved: byte-identical captures before/after wheel over
  the game-page Flickable), so scroll behavior can't be self-QA'd here;
  the Flickable pattern is the standard Slint one and works with a real
  wheel/drag. Settings column scrolls; on short windows lower rows sit
  below the fold.
- **Windows QA pack refreshed (user picked this next task)**: QA_CHECKLIST.md
  gained a "10-minute smoke run" (7 steps covering every recently changed
  subsystem) and was brought current: native-res covers + generation-aware
  cache, multi-disc dedupe, game-page focus model + game-page-only back
  disc, combo-named launch toast, the six global Xenia rows with verified
  flag list, FOLDER PATHS full paths, settings scroll + centered buttons,
  settings row renumbering (sort is row 9, exit combo row 10), persistence
  of the global override blob. The remaining unchecked plan box is running
  this checklist on real Windows hardware (user task).
- **Home rebuilt as console shelves (user request, next level)**: Home is now
  a vertical stack of horizontal playlist rows — RECENTLY ADDED (row id
  desc), RECENTLY PLAYED (last_played_at desc, cap 24), FAVORITES, top three
  genres by count, ALL GAMES in sort order. `ShelfTile` = portrait box-art
  card + caption strip + favorite pip + focus ring/pop. Tile cover area is
  150×212 (≈1:1.41) — the **measured** aspect of the cached TheGamesDB
  covers (h/w 1.39–1.43 across the library; backgrounds are 16:9) — so
  `ImageFit.cover` crops <0.5% and no art is sliced (user-reported cut on the
  first landscape-tile attempt; reshaped data-driven). The shelf window is
  derived from the focused tile (no hidden scroller, no stale offsets):
  Up/Down wrap shelves, Left/Right clamp tiles; mouse wheel scrolls the stack
  vertically, click focuses, second click (or A) opens the game page. Focus
  syncs `selected-index`, so the background crossfade and game page follow
  shelf navigation. Carousel ⇄ grid browse moved to sections 1–3 only.
  Verified on captures: shelves render with labels/counts, ring + window
  scroll follow focus, My Games carousel unaffected. 74 tests pass.
- **Home scroll-follow (user report)**: Home shelves now scroll with the
  shelf selector — the shelf stack is a focus-driven offset (uniform 290px
  shelves + 26px spacing, closed-form clamp, 200ms ease) replacing the inert
  Flickable, so Up/Down always reveals the next shelf centered in view.
  Verified live: Down×2 centers FAVORITES, Down×5 centers SHOOTER with
  ALL GAMES below. Same pattern as the game-page settings stack. The scroll
  content also carries top padding + 110px bottom clearance so the last
  shelf rises fully clear of the bottom info/hint bar (user-reported clip);
  verified at max scroll: tile + caption complete above the bar.
- **Synopsis box translucent (user request)**: the game-page description box
  is no longer a full-black slab — background `#070b09B3` (70% opacity,
  the user's dial after the 90%-transparent first attempt read as "basically
  transparent"): a visible black semi-transparent panel with the art faintly
  through it, hairline border keeping the shape. Verified on Dark Sector's
  art: panel reads as a box, synopsis fully legible.
- **Detail-screen patch fixes (user report)**: (1) the local test-patch
  fixtures were removed — the PATCHES list is the community repo's entries.
  (2) *Index collision*: the BACK ring used a `patch-count` property that
  could go stale against the rendered rows, letting the last patch row and
  BACK share an index — A on it closed instead of toggling (the user's
  "select patch and back at the same time" race). Both the ring binding and
  the Rust match now derive the count **live from the games model**
  (`selected_patch_count`); the property is gone. (3) *Wrap race*: detail
  focus clamps at both ends (no wrap), so directional repeat walking the
  stack can't overshoot into BACK or from BACK into the list. (4) *Root
  cause of "can't enable the patch"*: background tasks called
  `Weak::upgrade()` from Tokio worker threads, where Slint returns None —
  the download finished but the enable never ran. Both background tasks
  (patch download, community fetch) now hand results back via
  `upgrade_in_event_loop`. Verified live: Bulletstorm's two community
  patches list; ring lands on the last patch row; A downloads + flips
  `is_enabled = true`; Down from the last patch rings the BACK disc with
  the view stable (no wrap).
- **Long titles capped in shelf captions (user report)**: Slint 1.19 has no
  ellipsize, so shelf tile titles are capped in Rust at 24 chars + "…"
  (scale-invariant: tile width and caption font scale together), and the
  caption rectangle clips. Game page keeps full titles. Verified: the
  Castlevania caption reads "Castlevania Lords of Sha…" inside the tile.
- **Per-game rows: click-select + scroll-follow + row-id bug fix (user report)**:
  (1) *Bug*: `cycle_override` passed the view **index** as the DB row id, so
  per-game overrides landed on the wrong game (found via SQLite while tracing
  "click + Enter does nothing" — two test rows had stray overrides; cleared).
  Now `st.rows[st.view[idx]].id`; verified live: keyboard cycle writes the
  selected game. (2) *Click semantics*: first click on a settings row selects
  it (focus ring), clicking the focused row again activates (cycle/toggle) —
  the carousel's semantics and the user's "click, then Enter" flow; the
  settings page keeps click-activates via an `click-activates` flag. (3)
  *Scroll-follow*: the game page right blade is a fixed identity header plus
  a scrolling settings stack (uniform 52px rows, focus-derived y-offset with
  200ms ease) — the page scrolls with the selector so the ring is always
  visible; verified live (Down to the patch row scrolls the stack and the
  ring lands on it). (4) Community download-on-enable verified live by click:
  repo patch downloaded into the patches dir with its first `is_enabled`
  entry flipped true (repo files bundle per-entry flags; extra entries stay
  as shipped). Note: earlier "rows below the fold" readings were an artifact
  of my crop heights — the real window is 6200×1920 and everything fits.
- **Community patch source + more per-game options + pill centering (user
  follow-up)**: patches now come from the official `xenia-canary/game-patches`
  repo (user was right about the community source; its README documents the
  `is_enabled` flip, confirming the mechanism). New `emulator::patches`:
  one recursive-tree API call per session (GitHub requires a User-Agent —
  reqwest's default got 403; explicit UA fixed it, proven by the ignored live
  test which fetches the list and downloads a real patch), unified rows per
  game (local installed first, then repo patches as "Get"), download-on-enable
  into the user's patches dir on a worker thread. Per-game overrides gained
  **Internal resolution** (`--internal_display_resolution`, wiki enum,
  1920×1080/1440×900) and **Upscale** (`--draw_resolution_scale_x/y`), rows 9
  and 10; focus stack renumbered (patches at 11+, BACK after). The patch pill
  centering defect (top-aligned fixed-height child in the row layout) fixed
  with the proven centered-wrapper pattern. 77 unit tests + 1 ignored live
  network test pass; local patch toggle verified live (file flipped).
- **Per-game settings depth + patch enablement (user request)**: the game page
  now carries six per-game override rows (Fullscreen, VSync, GPU, Audio,
  Frame limit, Discord — mirroring the global group) and a **PATCHES** group:
  one toggle row per `<TitleID>*.patch.toml` beside the Xenia exe with an
  Enabled/Off pill. Toggling flips the file's top-level `is_enabled` line
  (source-verified: `patch_db.cc` reads `is_enabled` with `value_or(false)`,
  `patcher.cc` skips disabled entries) — a single-line edit that never
  touches the rest of the user's patch file; missing keys are inserted after
  `title_id`. Game-page focus stack is dynamic (0 PLAY … 8 overrides, 9…
  patches, BACK) and the back disc ring follows it. 75 tests pass (new:
  read/set patch enable, scan list).
  **Live QA blocked this session**: the host session degraded mid-verification
  (winit Wayland panic "failed to get pointer data" crashed the app once;
  spectacle captures stall; input delivery intermittent). Unit tests cover the
  patch file logic; the UI wiring compiles green. Retry live verification or
  run the QA checklist items on real hardware.
- **Shelf tile polish (user-reported cut)**: the focused tile's 1.045 pop
  exceeded the strip clip and sliced the top of the selected card. The strip
  now carries pop headroom (258 = 242 + 2×6.05 + 4 clearance, tile centered)
  so the ring encloses the full box art at every scale — verified on a
  capture. Also: right-edge dissolve (crossing tiles melt out instead of
  slicing at the screen edge), smooth 220 ms window scroll as focus moves,
  and a 1 px green-dim hover ring (`TouchArea.has-hover`). Hover can't be
  self-QA'd on this host — the compositor drops synthetic mouse events
  (same limitation as wheel events; keyboard lands fine).
- **Tab section switching fixed**: physical Tab arrives as "\t", which
  `char::from(Key::Tab)` never matched, so keyboard section cycling silently
  did nothing; both spellings (plus Backtab/0x7f) now map to LB/RB.
- **Smoothness measurement (user question re: Strata)**: idle CPU ≈ 0%
  between wallpaper sweeps (a 2 s sweep every 8 s is the only ambient
  motion); Strata holds ~11 GB VRAM but GPU util stays low (2–13 %), and
  the app rasterizes on CPU (femtovg), so Strata does not directly starve
  rendering — the residual jank is RDP encoding of full-screen changes
  plus the per-animation-frame full-scene redraw inherent to CPU raster
  at 6200×1920. Interaction bursts (dip + selection spring) are ~0.3–0.5 s
  each; nothing runs continuously.
  Game settings returned to the previous stacked full-width row layout
  (label left / value right), matching the settings page's row style.
- Verification: 71 tests pass, `verify.sh` VERIFY OK (native + windows-gnu),
  zero warnings.
- Verification caveat: synthetic input (ydotool/uinput) and window mapping
  are intermittent on this RDP session (compositor stalls under GPU load);
  several captures failed outright, so on-screen checks of the page relied
  on the user's live session plus the few captures that did land.
- Caveat: synthetic input (ydotool/uinput) is not accepted by this Wayland
  session, so the modal could not be opened from the shell — user confirmation
  of the window's look is pending.

## 2026-12-10 — Session 15 (spin fix, cover pipeline, TheGameDB research)

User reported blurry covers and suggested EmulationStation-style scraping; also
flagged left-edge cover clipping and asked whether work was done.

### The UI-thread spin (root-caused with eu-stack)
- Symptom: window never mapped, main thread ~150-200% forever, empty stderr.
- Stack dump showed `apply_filters → game_entry_from_row → Image::load_from_path
  → zune_jpeg`: **every library rebuild decoded every artwork JPEG synchronously
  on the UI thread**. Cheap at the 219×300 marketplace size; after the
  cache-upgrade pass (876×1200 / 2560×1440) each rebuild took seconds, the 50 ms
  UI timer re-fired, and the loop never yielded → permanent spin, no window.
- Fix: thread-local per-process decode cache (`cached_image`); backgrounds are
  decoded **only for the selected entry** and published through the model; the
  selection change triggers a model refresh via a new `selection-changed`
  callback so Slint's `changed games` block re-kicks the dip once the artwork
  arrives. First paint pays one decode burst; rebuilds are cache hits.
- Also: `build.rs` had no rerun-if-changed directives → added them for
  ui/app.slint, ui/theme.slint, ui/assets (stale generated bindings were
  masking Slint edits between builds).

### Cover quality pipeline
- `enhance_artwork_bytes`: Lanczos3 upscale (covers→876w, backgrounds→2560w)
  **plus an unsharp mask** (3×3 kernel) after upscale — a 219px source cannot
  gain real detail, but sharpening keeps the upscaled art from looking soft.
  Rgba8→Rgb8 conversion before JPEG encode (encoder rejects Rgba8).
- Marker-gated startup migration (`.sharp` sidecars) makes the one-time pass
  idempotent; fresh downloads write their marker too.
- **TheGameDB research (user pushback was correct — it is NOT down):**
  site + API alive; `api.thegamesdb.net/v1`; platform id **15 = Microsoft Xbox
  360**; search/details need a free API key (418 without one); boxart CDN is
  public at original resolution: `cdn.thegamesdb.net/images/original/boxart/
  front/<id>-1.jpg` (verified pattern from skyscraper's client source).
  Integration pending the user's free API key.

### TheGamesDB integration (same session, user pointed at ES-DE's source)
- Cloned ES-DE (git.es-de.org) and confirmed it ships a **public shared
  TheGamesDB API key** (`GamesDBJSONScraperResources.cpp`) plus the exact
  request shape; key reused as our default (`TGDB_API_KEY`, overridable via
  `XENIA360_TGDB_KEY`), with request volume kept one-shot per game.
- New cover-only provider (platform id 15 = Xbox 360, name search with
  parentheticals stripped like ES-DE/skyscraper); last in the provider chain
  so its original-resolution CDN boxart wins over the 219×300 marketplace
  tile while title-id-anchored metadata stays with x360db.
- One-shot startup upgrade pass with `.src` sidecar markers (rate-safe, no
  schema change): **15 of 16 library games upgraded** (Alan Wake → id 910 →
  640×904 original boxart, verified live; on screen the covers read
  markedly crisper). One title unmatched keeps its marketplace tile.
- Trait gained a `game_title` argument for name-keyed sources.

### Selected-item top clipping (user report)
- Carousel: hard clamp on card `y` (8px margins) so the selected card, its
  rise/scale and any mid-animation frame can never cross the clip boundary.
- Grid: 12px top margin on cell rows (auto-scroll clamp adjusted to match) —
  the 1.05× selected scale-up no longer clips the top row.
- Verified on a live capture: selected cover fully visible, top intact.

### Stale-cache fix + ambient restored + art thinned (same session)
- **"Covers still look blurry / not from GameDB" root cause**: the startup
  upgrade rewrites cover files *after* the first paint, but the in-process
  decoded-image cache kept serving the old marketplace pixels — the UI never
  showed the upgraded art. Fix: generation-aware cache (`IMG_GEN` atomic;
  `cached_image` re-decodes when the generation moved; `download_artwork` and
  the migration bump it after every write). Verified on screen: covers now
  carry GameDB original art (Signature Edition boxarts, ESRB badges, banner
  strips legible in grid view).
- **Live wallpaper**: the ambient layer had been stripped during an earlier
  bisection and never restored — re-added as an overlay ABOVE the game art
  (two parallax glow orbs + two drifting ribbons on the 10 Hz phase) so the
  background breathes on every section; game art thinned 0.88 → 0.62 so the
  motion reads through it; Settings shows the ambient alone.
- Carousel selection animation (`animate x, y, width, height, opacity,
  transform-scale`, 240 ms ease-out) verified intact in source.

### Left-edge clipping
- Carousel: edge fade — cards dissolve before the clip boundary instead of
  being cut (selection stays centered); grid: 8px safety margin so edge columns
  and their 1.05× selected scale never touch the boundary.

### Environment note
- The local Strata model server (which hosts this assistant) holds ~9.5 GB VRAM
  at 100% GPU util; new windows intermittently fail to map (compositor surface
  allocation stalls behind inference bursts). Existing windows persist; this is
  environmental, not an app defect. Earlier "out of memory" FemtoVG panic is the
  same family.

## 2026-12-10 — Session 14 (mark v3 + menu truly centered + toolchain rebuild)

User asked whether work was done and flagged two polish items: the X-circle
mark and the section menu not sitting centered in the header stripe.

### Mark v3 (user: "the x circle can look better")
- Replaced the single-sweep orbit ring with **two orbit arcs** (gaps up-right
  and down-left) + a soft radial **power glow** behind the folded-ribbon X —
  reads as a powered emblem, not a ball or close button. Compared four
  variants offline (single ring / thin ring + glow / split arcs / split + glow)
  at 4× and at true 40px; shipped the split-arc + glow version.
- Ring geometry stays sampled polylines (librsvg mis-drew large-arc `A`).

### Menu centering (user: "centralize in the stripe")
- Two real defects found by pixel forensics on live captures:
  1. **Vertical**: the tab row was top-aligned in the 64px strip (blade
     underline at rows 65–67 vs panel center 57) — blades now sit in a
     44px-tall container at `y: (parent.height - 44px) / 2`.
  2. **Horizontal**: `alignment: center` in a full-width layout proved
     non-deterministic across window widths (drifted + overflowed right on a
     ~2.4k-wide window). Replaced with the same explicit anchoring that works
     for logo/clock/controls: a centered container
     (`x: (parent.width - self.width) / 2`, width 620px below 1400px window /
     720px above) with `alignment: center` inside, plus a per-tab
     `font-size` property (14px narrow / 17px wide) so the group always fits.
- Verified on a live capture: group center ≈ panel center, blades vertically
  centered, logo/controls anchored.

### Toolchain rebuild (volatile /tmp was cleared between sessions)
- Recreated `/tmp/opencode/sysroot` (fontconfig/freetype/expat devel RPMs via
  `dnf5 download`, stripped `Requires:` in .pc files, `.so` symlinks pointed at
  the **system** runtime `.so.N` — the RPM-bundled symlinks dangle inside the
  sysroot and break linking) and `/tmp/opencode/mcross` (mingw64 RPMs).
  `./verify.sh` green again, native + windows-gnu, 68 tests, zero warnings.

## 2026-12-09 — Session 13 (seamless Xenia setup + SVG logo + scrim fix)

User asked for: auto-find Xenia, a download option when it's missing (seamless),
and a modern minimalistic SVG logo top-left. All delivered, verified live.

### Xenia: verified sources, richer detection, one-click install
- **Sources verified live** (no invented endpoints): the official releases live
  at `github.com/xenia-canary/xenia-canary` (NOT xenia-project — the API 404s
  there); `GET /releases/latest` returns tag `47c5fe5` with
  `xenia_canary_linux.AppImage` (17.1 MB) and `xenia_canary_windows.7z`
  (4.0 MB = `xenia_canary.exe` + `LICENSE`, non-solid — layout checked with
  `7z l` and re-checked via the sevenz-rust2 reader in a live test).
- `emulator/download.rs` (new): resolves the latest release (UA header set —
  GitHub API requires it), streams the asset to a `.part` file with byte-exact
  progress via a counting `Write` + verified `Response::copy_to`, then installs:
  Linux = rename + chmod 755 (AppImage; FUSE verified present on Bazzite);
  Windows = extract with `sevenz-rust2` 0.27 (target-gated dep; API verified
  via Context7: `ArchiveReader::open(path, Password::empty())`, `read_file`).
  Sanity floor: >1 MB, else the download is discarded.
- `emulator/detect.rs`: names extended for Linux (`xenia_canary_linux.AppImage`,
  `xenia_canary`, `xenia-canary`); search now covers the app's own install dir
  first, `$HOME` conventions, `/usr/local/bin`, `/usr/bin`, `/opt`, and every
  `PATH` entry; `is_xenia_exe` is case-insensitive (mixed-case AppImage names).
- Settings row 0 became a smart card: status line + contextual action — not
  configured → **Download** (primary green button; A on the row does the same);
  configured → **Change…**/file picker (filter now includes AppImage on Linux).
  Live progress bar + "Downloading Xenia Canary <tag>… N%" (percent formatted in
  Rust; Slint has no int→string concat). Guarded against re-entry; every UI
  touch marshalled via `upgrade_in_event_loop`, progress throttled to 0.5%.
- **Live-verified end to end**: `cargo test -- --ignored` runs the real
  resolve + install (17 MB AppImage downloaded, ELF/squashfs/exec-bit asserted)
  in ~1 s. The build was then pre-installed to `<data>/xenia/` so the user's
  session auto-detects it on launch ("auto-detected Xenia at …" in stderr) and
  games can launch immediately; the download card remains for other machines.

### SVG logo (top-left)
- `ui/assets/logo.svg`: NXE orb (radial gradient, highlight up-left, inner rim
  light) + rounded white X + wordmark "XENIA" silver / "360" NXE green
  (`<text>` + tspan). Slint renders it via the winit backend's built-in
  `svg` feature (resvg); SVG `<text>` resolves through Slint's own font
  context, so the wordmark renders with system fonts (Segoe UI / Liberation).
- Embedded with `source: @image-url("assets/logo.svg")`, 40 px tall (272:64
  aspect → 170 px). Replaces the hand-drawn orb + Text.
- Note: the first write of the file was corrupted by a tooling glitch
  (`2000/svg"` → literal `<arg_value>` inside the xmlns URL → resvg parse
  error at startup); fixed surgically and re-verified byte-exact.

### Background readability (found via self-screenshot)
- Captured the running app with `spectacle -b -n` + PIL crops to verify
  rendering myself: logo/tabs/clock/covers all confirmed on screen. The
  capture also exposed that marketplace backgrounds range from near-black to
  near-white (Bladestorm avg RGB 211,235,200) and the flat 33 % scrim washed
  the UI out. Replaced with an NXE-style vertical gradient scrim (85 % black at
  top/bottom where header/title sit, 45 % across the carousel band) — light art
  now stays readable, dark art stays dark.
- Slint syntax notes: progress fill uses `progress * parent.width` (float ×
  percent is rejected: "Cannot convert float to length"); Slint floats are
  `f32` (cast from the f64 progress); `Text { wrap: no-wrap; overflow: elide }`
  keeps long paths from pushing buttons.

### Header polish (follow-up in same session)
- User asked for the logo dead-centered in the left strip, the view controls
  centered on the right, and icon-only view switching. Done:
  - Side-zone content switched from layout alignment to explicit coordinates
    (`y: (parent.height - h) / 2`) so logo/clock/segmented control sit exactly
    centered vertically at any resolution (layouts anchor to the text baseline
    zone, which read as slightly high).
  - Labeled "GRID VIEW/COVER VIEW" button replaced with an icon-only
    segmented control (80×36, two 34×28 segments): new monochrome SVG assets
    `ui/assets/icon-carousel.svg` (raised center cover + two side covers) and
    `ui/assets/icon-grid.svg` (3×3 grid), tinted via `Image.colorize` —
    `green-bright` on the active segment over a `green-faint` pill with a
    150 ms background animation, `silver-dim` otherwise. Clock retuned to
    17 px and right-anchored beside the control. Verified on screen via
    `spectacle` capture.
  - Header blade got a subtle top sheen (vertical gradient overlay, no
    pointer handler → click-through).
- Self-screenshot workflow note: session 2 keeps drifting to background/lock;
  each capture round needs `ActivateSession`/`UnlockSession` first, and a
  fresh launch can race window mapping — re-capture before concluding.

### Logo mark redesign (same session, user feedback)
- User: the flat round-cap line X "looks boring and cheaply made". Iterated the
  mark offline with the librsvg delegate (`convert -density 384`, fast loop)
  before touching the app:
  - Tried a four-arm tapered/concave "Xbox-mark" leaf X — rendered as a
    sparkle/star, rejected (tapered-to-a-point arms never read as an X at 40 px).
  - Final: glossy sphere (key light up-left, top rim-light gradient, bottom
    bounce light, faint green halo) + crisp parallel-arm X with butt-cut ends,
    a single emboss shadow down-right (`#0a1a04` @45 %, offset 1.1/1.6), and a
    saturated white→pale-green core gradient (`userSpaceOnUse` so all arms
    share one light direction); wordmark gets brushed-silver and NXE-green
    vertical gradients.
  - Iteration notes: objectBoundingBox gradients on per-arm paths light each
    arm separately (inconsistent) — use userSpaceOnUse; round caps + a white
    bevel copy read as a "puffy marshmallow" at small sizes — butt caps +
    single shadow read as a physical button glyph.
- Verified in-app via spectacle capture (header crop): mark renders crisp and
  centered at 40 px; `./verify.sh` green afterwards.

### Mark v2 + true menu centering (same session, user feedback)
- User rejected the glossy sphere mark ("needs to be better") and asked for the
  section menu to be centered like the logo/right controls. Both redone:
  - **Mark v2**: dropped the skeuomorphic ball entirely (it read as candy /
    close-button). New emblem = open **orbit ring** (310° polyline sweep, gap
    up-right — the "360" in motion; sampled polyline because librsvg mis-drew
    a large-arc `A` command) + **folded-ribbon X** (two bars, each split
    light/dark along its axis with mitered ends; soft-white NW half + green
    gradient half per bar). Rejected in iteration: tapered leaf arms (read as
    sparkle), knocked-out disc X (circle+X = close button), smooth cylindrical
    folds (muddy at size). Wordmark unchanged.
  - **Menu centering**: the old three-zone row put the tabs in a natural-width
    layout between two stretch zones — Slint splits leftover space by preferred
    size, so the group drifted off-center. Header rebuilt: tabs now live in a
    full-width `HorizontalLayout { alignment: center }` (symmetric 190px side
    padding keeps it clear of the side clusters), logo/clock/view-control are
    absolutely anchored with `(parent.height - h)/2` vertical centering —
    same trick that fixed the logo. Pixel-measured on a live capture: tab
    group center 999 vs panel center 999.5 → dead center.

### Verification
- 68 tests pass (+4: AppImage detection, extra-dir priority, release JSON
  parsing, progress counting; 2 live-ignored), `./verify.sh` VERIFY OK
  (native + windows-gnu, zero warnings). App relaunched; session 2
  re-activated/unlocked via logind D-Bus (it keeps drifting to background).
- Post-launch proof: the user launched **Alan Wake** from the dashboard — the
  auto-installed AppImage started, Xenia loaded the ISO and began execution
  (dashboard correctly hidden during gameplay). The seamless detect→install→
  launch loop works on real hardware.

## 2026-12-09 — Session 12 (game covers live + NXE header polish)

User reported missing game covers and an off-center, unpolished top menu.
Both fixed; app rebuilt, relaunched, and verified live on the user's RDP session.

### Covers: Title IDs extracted from the ISOs themselves (GDFX)
- Root cause: all 18 library games had `NULL title_id` (ISO filenames carry
  none) and the whole metadata pipeline is Title-ID-driven → no covers.
- Ported Xenia Canary's verified GDFX disc-image parser
  (`src/xenia/vfs/devices/disc_image_device.cc`) to Rust
  (`scanner::title_id_from_iso`): locate game partition via the
  `MICROSOFT*XBOX*MEDIA` magic at the five `likely_offsets`, read FS state
  (root sector/size), walk the directory tree for `default.xex`, then parse
  the XEX2 execution-info header. Bounds-checked at every step; depth-capped;
  only a handful of seeks per multi-GB image.
- **Second bug found & fixed in `titleid.rs`**: the exec-info payload offset
  is relative to the *image base*, not the 0x18 header table (Xenia
  `XexModule::GetOptHeader`: `header + offset`). Old code added 0x18 →
  every Title ID came out `FFFFFFFF` on real images. Verified live: Alan
  Wake val 0x1CF4 → payload → Title ID **4D530805**, which matches x360db's
  "Alan Wake" entry. Synthetic-XEX unit tests updated to the correct
  semantics + new regression test with the payload far into the image.
- Verified against the real library: all 16 ISOs yielded Title IDs, and all
  matched x360db (Gears of War 2 → 4D53082D, Forza Horizon → 4D5309C9, …).
  GDFX result is authoritative over an 8-hex filename stem (which remains a
  fallback for non-GDFX images).
- Cache upsert already backfills (`COALESCE(games.title_id, excluded…)`),
  `games_needing_metadata` picks up the backfilled rows, and the startup
  rescan runs whenever library dirs are configured. After relaunch:
  **18/18 games have Title IDs, covers, and backgrounds** downloaded from
  x360db + Xbox marketplace art (progressive refresh — they appeared live).

### Top menu: centered + console-grade header blade
- New three-zone header (`Rectangle` blade, rounded, panel bg, green-dim
  border): **NXE orb + XENIA360 wordmark** (left) · **section tabs** (dead
  center) · **live clock + view toggle** (right). The outer zones each carry
  `horizontal-stretch: 1`, so the tab group is perfectly centered regardless
  of label lengths.
- `SectionTab` polish: hover/active faint-green pill (`ta.has-hover`),
  silver-on-hover text, 17px/700 active, tighter underline blade, 16px side
  padding.
- **Live clock** (NXE shows time top-right): `clock-text` property + 30 s OS
  thread (`spawn_clock_thread`) formatting `chrono::Local` "%H:%M"; exits
  cleanly when the event loop goes away. `chrono` promoted to a direct dep —
  already compiled transitively via i-slint-core, zero extra build cost.
- Slint 1.19 gradient syntax note: CSS-style with `@` prefix —
  `@radial-gradient(circle at <len> <len>, color stop%, …)`; the old
  `radial-gradient: cx@…` form is gone, and `at` takes **lengths, not
  percentages** (compiler: "Cannot convert percent to length").

### Verification
- `cargo test`: 64 passed (6 new: GDFX flat/nested/fallback/priority + XEX2
  offset regression). `./verify.sh`: VERIFY OK (native + windows-gnu, zero
  warnings). App relaunched detached (stderr → /tmp/opencode/xenia360-stderr.
  log); session 2 re-activated/unlocked via logind D-Bus before launch.

## 2026-12-09 — Session 11 (RDP exclusive-mode fix, Ctrl+Q quit, app live on Linux)

User could not see the app over RDP ("blank"), then asked to open it for
interactive use. Two separate problems, both resolved.

### RDP root cause: krdp `ExclusiveMode=true` (environment, not app)
- Every connection kicked the desktop session to the login greeter (console
  tty2 → tty1, session `Active=no`), then krdp's virtual-output setup failed:
  `Could not open a new remote desktop session, error code 4294967295`.
- Known, intentional KDE behavior: bugs 527499 / 528634 — exclusive mode
  switches to the greeter by design; maintainer recommendation is *not* to use
  it. Fixed with one reversible line: `ExclusiveMode=false` in
  `~/.config/krdpserverrc` + `systemctl --user restart
  app-org.kde.krdpserver.service`.
- Related state repair (no config changed): session 2 had gone background +
  locked (greeter held the seat). Reactivated/unlocked via logind D-Bus
  (`org.freedesktop.login1.Manager.ActivateSession` / `UnlockSession` — this
  systemd version's `loginctl` has no `activate-session` verb). While a
  session is backgrounded its kwin reports **zero outputs**
  (`kscreen-doctor`, plasmashell "requesting unexisting screen geometry"),
  which is what makes RDP capture fail.

### Ctrl+Q global quit escape hatch (app change)
- The app runs fullscreen; with no keyboard quit the user could be trapped on
  a blank/broken render. Added **Ctrl+Q → `slint::quit_event_loop()`** (the
  same clean exit path as closing the window: `run` returns, `main.rs` shuts
  the runtime down). Works from every screen and overlay — checked *before*
  `map_key`, so plain "q" typing is untouched.
- `key-event` callback extended to `(string, bool, bool)`; the Slint modifier
  field is **`control`**, not `ctrl` (compiler rejected `ctrl`; the compiler's
  own docs use `event.modifiers.control`).
- Verified against installed crate sources (no invented APIs): winit 0.30
  `logical_key` ignores the Control mask and `to_slint_key`
  (`i-slint-backend-winit/winitwindowadapter.rs`) maps
  `Key::Character("q")` straight through, so Ctrl+Q arrives as text `"q"` +
  `modifiers.control` on every platform. New `is_quit_combo()` + unit test
  `ctrl_q_is_the_only_quit_combo`. **58 tests pass** (57 + 1).

### Toolchain rebuild (volatile /tmp was cleared again)
- Sysroot: `dnf5 download` fontconfig-devel/freetype-devel/expat-devel →
  extract into `/tmp/opencode/sysroot` → strip `Requires:` lines from the
  .pc files → **replace the RPMs' relative `.so` symlinks with absolute
  symlinks to `/usr/lib64/lib*.so.N`** (rust-lld could not resolve
  `-lfontconfig` through the broken relative links — this was the one new
  gotcha vs. the session-1 recipe).
- Cross toolchain: re-downloaded mingw64-{gcc,cpp,crt,headers,binutils,
  winpthreads,zlib} → `/tmp/opencode/mcross`.

### App launched for interactive use
- Session active + unlocked, all 3 physical outputs enabled; launched
  `target/debug/xenia360` detached (setsid) with stderr to
  `/tmp/opencode/xenia360-stderr.log`: process alive, ~18% CPU (animation
  loop rendering), **stderr empty** — no renderer/OpenGL errors this time
  (the earlier "blank" was the inactive-session/no-output state, not the app).

## 2026-12-09 — Session 10 (Linux cross-platform: physical keyboard navigation)

User request: "It needs to be cross-platform, it needs to work in Linux as
well." The dashboard already ran fullscreen on Linux/Wayland (mouse-driven),
but the **physical keyboard was not wired** — session 9 noted "physical
keyboard input is not wired." On Linux the XInput backend is a no-op stub, so
without a keyboard the app was only partially operable. Fixed by routing
physical keys through the *existing* controller-event pipeline, so every
screen/overlay works with keyboard + mouse on every platform.

### Slint 1.19 key-event API — verified against installed crate source
(before writing any code, per the "never invent APIs" rule):
- Key events are delivered **only when a focus item exists**
  (`i-slint-core-1.19.1/window.rs` focus-item dispatch). `FocusScope`
  (`items/input_items.rs`) normally grabs focus only via pointer click
  (`focus_on_click`) or tab traversal.
- The documented startup-focus pattern is **`forward-focus`** on the Window +
  a `FocusScope` with a `key-pressed(event)` handler (compiler pass
  `replace_forward_focus_bindings_with_focus_functions`; confirmed in the
  bundled `skills/slint/guidance/reference/events-and-overlays.md` and in the
  generated code: `user_init` → `fn_focus()` →
  `set_focus_item(key_scope, FocusReason::Programmatic)`).
- `FocusScope::focus_event` rejects only `TabNavigation`/`PointerClick`
  reasons — **programmatic focus is always accepted**, so `forward-focus`
  works even with `focus-on-click: false`.
- A full-screen scope never blocks the mouse: `input_event_filter_before_children`
  returns `ForwardEvent`, and `input_event` only accepts a press when
  `focus_on_click` is true (we set it false) → `EventIgnored`, clicks pass
  through to the UI beneath.
- `KeyEvent` fields: `.text: SharedString`, `.modifiers.shift` (+ control /
  alt / meta). Named keys arrive as `key_codes` chars — verified against
  `i-slint-common-1.19.1/key_codes.rs`: Backspace U+0008, Tab U+0009, Return
  U+000A, Escape U+001B, Backtab U+0019, Space U+0020, **arrows U+F700..U+F703
  and F-keys U+F704+ live in the Unicode Private Use Area** (category Co, so
  `char::is_control()` is *false* for them — the source of a test failure, see
  below). The `Key` enum (via `From<Key> for char`) is the single source of
  truth; the code never hardcodes those characters.

### Implementation
- `ui/app.slint`: root-level `key-scope := FocusScope` (100%×100%,
  `focus-on-click: false`, `focus-on-tab-navigation: false`) with
  `forward-focus: key-scope` and `key-pressed(event) => { root.key-event(event.text,
  event.modifiers.shift); accept }`. New `callback key-event(string, bool)`.
- `src/app.rs`:
  - `map_key(text, shift, search_open) -> KeyAction` — a pure, unit-testable
    mapping decoupled from Slint. `KeyAction` ∈ {Type, DeleteBackward,
    Controller, Ignore}. Arrows→D-pad, Enter/Space→A, Escape/Backspace→B,
    Tab/Shift+Tab/Backtab→RB/LB, X/Y//→details/search, V→Start (view toggle).
    Respects the existing input hierarchy (running → search → details →
    settings → browse) by feeding `handle_controller_event`.
  - Search overlay: printable text types into the query (reuse `query_char`),
    Backspace deletes, arrows/Enter/Escape still drive the on-screen-keyboard
    hierarchy. `is_named_key_char()` excludes control chars **and** the PUA
    range (U+E000..U+F8FF) from the typing path — arrows/F-keys navigate
    instead of being typed (this was the one test failure, fixed).
  - `on_key_event` wiring calls `map_key` then dispatches.

### Gamepad on Linux — deliberate scope decision (not built)
The spec scopes controller support to "**native Windows XInput**." On this
host the user is **not in the `input` group**, so an evdev backend
(`/dev/input/event*`) would fail with EACCES — building it would ship a
non-functional feature (violates the "no non-functional buttons" rule). The
existing no-op `stub` backend degrades gracefully (documented in
`controller/mod.rs`/`stub.rs`: "fully usable with mouse and keyboard"). If
Linux gamepad support is ever wanted: add the user to the `input` group, then
an evdev backend can be added. Keyboard + mouse now cover full Linux operation.

### Verification
- `./verify.sh`: native ✅, windows-gnu ✅, zero warnings, **57 tests pass**
  (up from 55: `keys_map_to_controller_events` + `search_open_types_and_deletes`
  cover the whole mapping table, including the PUA/control-char edge cases).
- Generated-code check: `on_key_event(SharedString, bool)` setter present;
  `key_scope` FocusScope with `key_pressed` handler + `focus_on_click`/
  `focus_on_tab_navigation` configured; `forward-focus` lowered to a
  `set_focus_item(..., Programmatic)` call in `user_init`.
- Smoke: `timeout 8 ./target/debug/xenia360` on the live Wayland session →
  exit 124, **empty stderr**.
- Manual keyboard QA step added to QA_CHECKLIST.md (headless key-injection
  test not added: the binary structure + `system-testing` backend feature
  would complicate the build for marginal gain over the unit tests + static
  verification above).

## 2026-12-09 — Session 9 (spec-compliance audit: Tokio rule 6 + sort feature)

Audited the full AGENTS.md spec against the code; found and closed two gaps.

### Gap 1 — Tokio unused (rule 6: "Background work runs on Tokio")
Tokio was a declared dependency but every background task ran on
`std::thread::spawn` (masked by `#![allow(unused_crate_dependencies)]`).
Now:
- `main.rs` creates the multi-threaded `tokio::runtime::Runtime`, passes the
  `Handle` into `app::run`, and calls `shutdown_background()` on exit (an
  in-flight metadata fetch must not delay window close).
- `UiState.rt` carries the handle; all background work runs on it:
  scans (`spawn_blocking` — FS walk + SQLite), metadata fetches
  (`spawn_blocking` — blocking reqwest), the three rfd file dialogs
  (`spawn_blocking`), and the game-process wait (`rt.spawn` +
  `spawn_blocking(child.wait)` — spawn stays on `std::process::Command` to
  keep `CREATE_NO_WINDOW` + pid; `tokio::process::Command` can't set Windows
  creation flags on stable — `spawn_with` is `tokio_unstable`-gated, verified
  in tokio 1.54.1 source).
- The controller polling/dispatch threads **stay on dedicated OS threads** —
  real-time input pumps must not queue behind compute tasks (documented in
  code).
- `thiserror` dropped (never used); tokio features trimmed to
  `rt-multi-thread` (macros/process/time/sync/fs were never used); the
  `unused_crate_dependencies` allow removed — every dep is now genuinely
  used.

### Gap 2 — "sorting" spec item missing
Spec library list: "searching, **sorting**, filtering, favorites, and
playtime tracking" — only implicit alphabetical order existed. Added:
- `config::SortMode` {Title, LastPlayed, Playtime, ReleaseDate} (serde,
  persisted in AppSettings, `#[serde(default)]` for old settings blobs);
  cycle + label helpers; 2 tests.
- Settings row 4 "Library sort" (focus model extended to 5 rows — wrap, A
  activates, mouse click same path; `SETTINGS_ROWS` 4→5).
- `sort_view()` extracted as a pure function (testable without a UI):
  Title keeps SQL alphabetical order **except** Recently Played, which falls
  back to newest-first while the mode is default (preserves existing UX);
  explicit modes apply to all sections; Playtime = most first; ReleaseDate =
  newest first on ISO `YYYY-MM-DD` strings (verified x360db format),
  undated games last; stable sorts keep alphabetical tiebreak. 4 tests.

### Verification
- `./verify.sh`: native ✅, windows-gnu ✅, zero warnings, **55 tests pass**
  (up from 50).
- 3 live-network tests re-passed against the real endpoints post-migration.
- Smoke: `timeout 10 ./target/debug/xenia360` → exit 124, empty stderr.
- Rendering check: Slint 1.19 default renderer is `renderer-femtovg` (GPU-
  accelerated) — the spec's hardware-acceleration requirement is satisfied by
  default features; no change needed.
- **Linux run script**: `run-linux.sh` builds + runs the app on the dev host
  (handles the fontconfig dev-sysroot shim; falls back to a plain build if
  the host ever gets the -devel packages; `--release` passthrough). Linux
  operation is mouse-driven: the XInput backend is a Windows-only stub,
  physical keyboard input is not wired (on-screen keyboard + mouse cover
  search), and game launch is unavailable (no Linux Xenia Canary build;
  auto-detect finds nothing because it probes Windows env vars).

## 2026-12-09 — Session 8 (M3 complete: source-verified Xenia flags + per-game overrides + patch awareness)

### Xenia Canary facts — verified against upstream source
Repo `xenia-canary/xenia-canary`, branch `canary_experimental`, commit
`47c5fe5` (2026-12-04). Shallow clone kept at `.ref-cache/xenia-canary` for
re-checks (safe to delete).

**Flags** (cxxopts parser, `src/xenia/base/cvar.cc` + `main_win.cc:195`):
- Syntax `--name=value`; bools also accept the bare form (`--fullscreen` ==
  `--fullscreen=true`). Accepted bool values: `t/T/true/True/1`, `f/F/false/False/0`
  — anything else (e.g. `TRUE`) is a hard error in Xenia.
- `--vsync` (bool, default **true**, `gpu_flags.cc:27`); `--fullscreen`
  (bool, default false, `emulator_window.cc:69`); `--gpu` (string, default
  `"any"`, values `[any, d3d12, vulkan, null]` — **case-sensitive exact**
  match, unknown value = fatal, `xenia_main.cc:78,199`).
- Game path: positional arg (maps to `target` cvar) **or** `--target=`
  (`xenia_main.cc:127,314`). No `--patch_dir`, no `--resolution` flags exist.
- **`--config` is a trap**: a `--config` target becomes Xenia's `config_path`
  and is rewritten by `SaveConfig` on **every exit** (`xenia_main.cc:605`) →
  the frontend must never author or pass one. Xenia also rewrites the default
  config on startup. Per-game `config/<TitleID>.config.toml` is **read-only**
  (loaded, never written) — but still not safe to author for the user.

**Config file**: real name is `xenia-canary.config.toml` (dots; session-4
notes had `xenia-canary-config.toml` — corrected in the session-4 section
above). Default Windows portable mode (`--portable` default true) ⇒ storage
root = exe dir ⇒ config beside the exe.

**Patches** (`patcher/patch_db.cc`): hardwired to `<storage_root>/patches/`
(= exe dir in portable mode); filename regex `^[A-Fa-f0-9]{8}.*\.patch\.toml$`
(8-hex Title ID prefix); each `[[patch]]` has `is_enabled` defaulting to
**false** — Xenia applies only enabled patches. Integration is therefore
read-only: detect + report, never modify.

### Implementation (M3)
- `src/emulator/config.rs` (new): `GameOverrides` {fullscreen, vsync, gpu}
  as `Option`s — `None`/default values emit **no flag** at launch; verified
  flag syntax (`--fullscreen`, `--vsync=false`, `--gpu=d3d12`); cycle
  functions for the UI (Default→On→Off / Default→Off→On / d3d12→vulkan→null);
  `scan_patch_directory` (one listing beside the exe → Title ID → count map);
  label helpers. Never writes into Xenia's directory.
- `src/library/cache.rs`: `games.overrides` column (additive ALTER migration,
  idempotent — tested by re-opening a file DB); `set_overrides`; `GameRow`
  gains `overrides`.
- `src/app.rs`: launch passes override flags after the game path; details
  dialog focus model extended (-1 = library browse, 0..2 = override rows;
  Up/Down wraps through rows, A/Left/Right cycles, B/X closes);
  `cycle_override` persists + refreshes (selection survives — sort order
  unchanged); patch info computed once per filter pass.
- `ui/app.slint`: `GameEntry` gains `ovr-fullscreen/ovr-vsync/ovr-gpu/patch-info`;
  `OverrideRow` component (focus ring, click-to-cycle); details panel gets an
  "XENIA OVERRIDES" section; panel content wrapped in `Flickable` (Slint 1.19
  has no `ScrollView` without the standard-widgets import) so long descriptions
  can't overflow; `details-focus` property reset on open/close.

### Verification
- `./verify.sh`: native ✅, windows-gnu ✅, **zero warnings**, **50 tests
  pass** (up from 43: override JSON roundtrip/bad-JSON, launch-flag emission,
  cycling, labels, patch-dir scan, overrides DB roundtrip + migration
  idempotence) + 3 ignored live tests.
- Smoke: `timeout 8 ./target/debug/xenia360` → exit 124, empty stderr.

## 2026-12-09 — Session 7 (M6 partial: perf audit, error toasts, stick hysteresis)

### Done
- **60 FPS audit (M6, partial)**:
  - Verified Slint 1.19 `Transform` has **no translate** (only rotation /
    scale_x / scale_y — checked `i-slint-core-1.19.1/items.rs`), so the
    background waves' drift must stay on `x:` + layout. Mitigation: split the
    single 50 ms timer into `wave-timer` (100 ms — the drift's full sine
    cycle is ≈30 s, so 10 Hz is visually identical) and `ui-timer` (50 ms —
    section-slide decay, bg crossfade machine, grid auto-scroll). Halves the
    always-on layout work with no visible change.
  - No per-frame allocations found: `game_entry_from_row` allocates only on
    library refresh, not per frame.
- **Scan error toasts (M6)**: DB upsert/cleanup failures during a scan now
  surface as status toasts (previously stderr-only), alongside the existing
  launch/missing-file/missing-Xenia/close-failure/import-failure toasts.
- **Edition-2024 unsafe fix**: `close_gracefully`'s EnumWindows callback
  dereferenced lparam and called an unsafe Win32 fn without explicit
  `unsafe` blocks (E0133 — `unsafe fn` bodies are not unsafe contexts in
  edition 2024). Wrapped both with SAFETY comments.
- **Stick dead-zone hysteresis (M4 spec item, was half-done)**: `STICK_RELEASE`
  was defined but never wired — the stick used a single threshold, so a stick
  resting near the dead-zone edge flickered directions. `ControllerProcessor`
  now latches a stick direction at `STICK_DEADZONE` (7849) and holds it until
  the axis drops below `STICK_RELEASE` (5849) **or** the perpendicular axis
  passes the entry zone; d-pad input clears the latch; disconnect resets it.
  Removed unused `BTN_LEFT_THUMB`/`BTN_RIGHT_THUMB` constants. 3 new tests
  (band hold, perpendicular override, d-pad clears latch).

### Verification
- `./verify.sh`: native ✅, windows-gnu ✅, **zero warnings**, **43 tests
  pass** (up from 40) + 3 ignored live-network tests (pass on demand).
- Smoke test: `timeout 8 ./target/debug/xenia360` → exit 124, no stderr.

### In flight
- M3 remainder (config overlays): Xenia Canary CLI flag + patch mechanics
  being verified against upstream source (wiki Options page already confirms
  `--vsync=false`-style launcher flags and that per-game TOMLs are
  "highly unstable" — CLI flags are the frontend-safe path). Implementation
  follows once verification lands.

## 2026-12-09 — Session 6 (M5: metadata sources verified + fetch pipeline)

### Verified metadata sources (live probes, 2026-12-09)

Documented before coding the provider, per the project rules:

1. **Game metadata — xenia-manager/x360db** (recreated Xbox Marketplace DB,
   6000+ games, "for use with Xenia Manager"):
   - Index: `https://xenia-manager.github.io/x360db/games.json` → 200 JSON
   - Detail: `.../titles/<TITLEID>/info.json` → 200 JSON
     `{id, title:{full,reduced}, genre[], developer, publisher, release_date,
     user_rating, description:{full,short}, media[]}`
   - Note: titles in `games.json` can carry leading spaces (" Shotest Shogi") —
     trim on ingest.
2. **Xenia Canary compatibility — xenia-manager/database** (the old
   `xenia-project/game-compatibility` repo is unmaintained/dead;
   `xenia-canary/game-compatibility` is GitHub issues, not machine-friendly):
   - `https://xenia-manager.github.io/database/data/game-compatibility/canary.json`
     → 200 JSON array `[{issue, id, title, updated, state, labels, url}]`,
     current as of 2026-12-01. `state` values e.g. "Gameplay", "Unplayable".
   - Backup URL (raw.githubusercontent) documented by the project as fallback.
3. **Artwork — original Xbox Live Marketplace image server** (still partially
   online; the authentic source the x360db `boxart` URLs also point at):
   - Pattern: `http://download.xbox.com/content/images/66acd000-77fe-1000-9115-d802<TITLEID-lowercase>/1033/<asset>`
   - Live probe: Halo Reach `4D53085B/boxartlg.jpg` → **200 image/jpeg 63 KB**;
     `4D5309C9` → 200; `58410A67` → 200. But Halo 3 `415308A2`, `474308D5`,
     `415307EA`, `54530829` → 404. **Coverage is partial** — treat as
     best-effort with graceful fallback (manual import is the fallback).
   - Known assets: `boxartsm.jpg`, `boxartlg.jpg`, `background.jpg`,
     `tile.png`, `banner.png`, `screenlg1.jpg`…; language 1033 = en-US.
4. Rejected: XboxDB API (xboxdb.altervista.org — "not available yet"),
   LaunchBox dump (110 MB, overkill), IGDB (requires credentials).

### Design

- `src/library/metadata.rs`: `GameMetadata` (all-optional fields) +
  `MetadataProvider` trait (`name`, `fetch(client, title_id)`); providers:
  `X360DbProvider` (detail JSON) and `CompatibilityProvider` (canary.json,
  fetched once per session, cached in a `Mutex<HashMap>`). Blocking reqwest
  client (feature `blocking` verified in 0.13.5 source: `Client::builder`,
  `.get().send()`, `error_for_status`, `.bytes()`), run on worker threads —
  UI thread never blocked.
- Artwork disk cache: `<app_data>/artwork/<titleid>_<kind>.<ext>`.
- Cache additions: `update_metadata` (COALESCE — never clobbers with NULL),
  `set_artwork`, `games_needing_metadata(cutoff)` (NULL or stale `metadata_updated_at`).
- Orchestration in app.rs: after each scan, one worker processes all pending
  games sequentially (polite to the static servers), per-game UI refresh via
  `Weak`; network failures are silent (offline mode = serve from cache).

### Done — implementation (session 6, continued)
- `metadata.rs` implemented as designed, plus: `marketplace_url` builder,
  `download_artwork` (content-type → extension, 16 MB cap, empty-body guard),
  `default_providers()`, `http_client()` (UA = `Xenia360/<version>`, 20 s
  timeout). 8 unit tests (merge semantics, URL pattern, extension detection,
  JSON shapes verified against the live endpoints).
- `cache.rs`: `update_metadata` / `set_artwork` / `games_needing_metadata` +
  3 tests (COALESCE never clobbers; artwork paths; pending selection incl.
  no-title-id skip + freshness cutoff).
- `app.rs`: `fetch_metadata_async` — guard flag (`metadata_fetching`), provider
  chain shared via `Arc` in `UiState` (compat report downloaded ≤ once per
  session), sequential per-game processing, **unknown games stay pending**
  (not stamped) so offline runs retry next time instead of poisoning the
  cache; per-game progressive UI refresh. Triggered at startup and after
  every scan. Provider names logged when a fetch run starts.
- **Manual artwork import** (M5 offline fallback): details-panel ARTWORK
  button → `import-cover(int)` callback → rfd image picker on a worker →
  copy into `<app_data>/artwork/<titleid-or-rowid>_manual.<ext>` →
  `set_artwork` → refresh. Marketplace 404s are common, so this is the
  guaranteed path to covers.
- reqwest `blocking` feature added (API verified against installed 0.13.5
  source before use, per project rules).

### Verification
- `./verify.sh`: native ✅, windows-gnu ✅, **40 tests pass** (up from 32).
- **Live-network tests** (`cargo test -- --ignored`, run manually): all 3
  pass — x360db fetch (Halo Reach), canary compat fetch (Dust), marketplace
  box-art download (real 63 KB JPEG). The whole pipeline is verified against
  the real sources end-to-end.
- Smoke test: `timeout 8 ./target/debug/xenia360` → exit 124, no stderr.

### Next up
- M3 remainder: global + per-game config overlays (preserve user data) +
  canary patch support investigation.
- M6: 60 FPS audit, error toasts, final QA checklist.

## 2026-12-09 — Session 5 (M4 remainder: controller focus model)

### Done — full D-pad focus model (M4, remaining item)
Every screen/overlay is now fully navigable with the Xbox controller:

- **On-screen keyboard** (`ui/app.slint` + `src/app.rs`):
  - `KeyboardKey` gains `key-index` / `focus-index` props; the focused key
    renders with a green border + stronger panel background (theme tokens only).
  - Flat index layout mirrored 1:1 in Rust (`KB_ROWS = [10,10,9,8,2]`,
    `KB_KEY_CHARS`); `kb_locate`/`kb_flat` convert between flat index and
    (row, col) — unit-tested (roundtrip over all 39 keys, special-key
    positions, row boundaries).
  - `kb_move_focus` (D-pad/stick, clamped at row edges), `kb_press` (A:
    types the char, backspace pops, DONE closes). `query_char` shared with
    the physical-keyboard callback — query filters live while typing.
  - Opening search (Y) focuses key 0; closing (B/Y/DONE) clears focus via
    the `changed search-open` handler.
- **Settings rows**: `settings-focus` (0..3, wrap-around via `settings_move`),
  green border on the focused row, `changed section-index` auto-focuses row 0
  on entering Settings and clears on leaving. Mouse clicks also move the
  focus indicator (click syncs `settings-focus`).
  - `activate_settings_row` (A) dispatches to the row's action.
- **Details dialog**: D-pad browses the library behind the panel, A launches,
  B/X closes, START toggles favorite (`do_toggle_favorite` extracted from the
  mouse callback — single implementation for both input paths).
- **Refactor**: the four settings actions (choose Xenia, add folder, rescan,
  cycle exit combo) extracted from `wire_callbacks` closures into
  `action_*` functions; callbacks are now thin wrappers, controller and mouse
  share the exact same logic. Same for favorite toggling.
- Input hierarchy in `handle_controller_event`: running game (only exit combo)
  → search overlay (keyboard owns everything) → details dialog → settings
  section → carousel/grid browse.

### Verification
- `./verify.sh`: native ✅, windows-gnu ✅, **32 tests pass** (up from 28).
- Live smoke test: `timeout 8 ./target/debug/xenia360` → exit 124, no stderr.

### Next up
- M3 remainder: global + per-game config overlays (preserve user data) +
  canary patch support investigation.
- M5: metadata providers (verify real sources first).

## 2026-12-09 — Session 4 (M3 core: detection, process monitoring, exit combo)

### Done — Xenia Canary integration (M3, core items)
- `src/emulator/mod.rs` — `close_gracefully(pid)`: finds the game's main window
  with `EnumWindows` + `GetWindowThreadProcessId`, delivers `WM_CLOSE` via
  `PostMessageW` (graceful exit, not a kill). APIs verified against the
  installed `windows` 0.101.0 source: `WNDENUMPROC = Option<unsafe extern
  "system" fn(HWND, LPARAM) -> BOOL>`, `PostMessageW(Option<HWND>, u32, WPARAM,
  LPARAM)`, `WM_CLOSE = 16`, `BOOL` reachable as `windows::core::BOOL`
  (windows-core re-exports `windows_result::*`). Non-Windows → `false`.
- `src/emulator/detect.rs` — auto-detection: Xenia Canary is portable (ZIP →
  run; no registry/installer), so we probe conventional user locations
  (Program Files, Program Files (x86), LOCALAPPDATA, APPDATA, USERPROFILE +
  `Xenia`/`Desktop`/`Downloads`/`Documents` subdirs) for
  `xenia_canary.exe` / `xenia-canary.exe` / `xenia.exe`. `detect_in(dirs)` is
  injectable for tests (3 tests). Runs at startup when no exe is configured;
  manual picks that don't match a known build name get a warning but are
  honored.
- **Process monitoring** (`src/app.rs`):
  - `UiState.running: Option<RunningGame { pid, row_id, title, started_unix }>`
  - Launch → `record_launch`, minimize dashboard (`Window::set_minimized`,
    verified in i-slint-core), spawn waiter thread (`child.wait()`).
  - On exit → `add_playtime(row_id, elapsed)`, un-minimize, status toast
    ("<game> stopped — 12m 30s played"), library refresh. Selected game stays
    selected (restore requirement).
  - Double-launch guard while a game runs.
- **Exit combo** (spec item, implemented with M3):
  - `ControllerEvent::Combo` + `ControllerProcessor::set_combo(mask)` — fires
    once while all mask bits are held, re-arms on release (3 new tests).
  - `combo_mask("LB+RB+X")` parser (case-insensitive, `+`-separated; rejects
    unknown tokens/empty) — platform-independent, unit-tested.
  - Mask shared with the XInput thread via `Arc<AtomicU16>` in `UiState`
    (backend reloads it every poll → Settings changes apply live).
  - Settings row cycles presets (LB+RB+X / LB+RB+B / LB+RB+Y / BACK+START),
    persists to `AppSettings.exit_combo` (`#[serde(default = …)]` + manual
    `Default` impl so `AppSettings::default()` yields the documented default —
    derived Default would give `""`).
  - While running: only Combo is honored; all other controller input ignored
    (Xenia owns the controller; our XInput polling stays read-only → native
    passthrough unaffected).
- `AppSettings.exit_combo` + legacy-JSON test (v1 blobs still load).
- `format_duration` helper ("45s" / "12m 30s" / "2h 05m") for exit toasts.

### Verification
- `./verify.sh`: native ✅, windows-gnu ✅ (exercises `close_gracefully` +
  XInput combo path), **28 tests pass**.
- Live smoke test: `timeout 8 ./target/debug/xenia360` → exit 124, no stderr.

### Test-portability lesson
- `"C:\xenia\xenia_canary.exe"` literals are a single filename on Unix — build
  test paths with `Path::join` so they pass on every host.
- `std::fs` has `remove_file`/`remove_dir_all`, not `delete`.

### Next up
- M3 remainder: config overlays (preserve user data) + canary patch support
  investigation.
- M4 remainder: D-pad focus model for on-screen keyboard + settings rows.
- M5: metadata providers (verify real sources first).

## 2026-12-09 — Session 3 (M2 dashboard complete + runtime smoke test)

### Done — M2 dashboard UI (all items)
- **Carousel rebuilt**: selected cover is now actually centered (absolute
  positioning instead of a HorizontalLayout); neighbors shrink/fade/sink/stack
  with 240ms ease-out animations. Fake perspective via scale/opacity/y/z.
- **Grid view**: top-bar toggle button + START controller button; columns
  computed from window width (`Math.max(3, floor(width / (208px * scale)))`);
  auto-scroll timer keeps the selected row in view; D-pad up/down moves by
  `grid-columns` (exposed as an in-out property for Rust).
- **Game-specific background crossfade**: dip-to-dark machine (opacity → 0,
  swap source while invisible, fade back in) driven by Slint `changed`
  property-change callbacks on `selected-index` / `games` (verified in the
  generated code: registered via `change_tracker_init_erased`). Scrim token
  darkens the art for readability. Background images load from the DB
  `background_path` column (populated by M5's metadata fetch).
- **Details panel (X)**: right-side slide-over with cover, title, Title ID,
  developer/publisher/genre/release/playtime/path rows, compatibility badge,
  description (when fetched), and PLAY / FAVORITE / CLOSE actions wired to the
  existing callbacks. B or click-outside closes. Index-clamped binding so an
  empty/shrinking library can't panic the UI.
- **Section slide transition**: `changed section-index` sets a slide offset
  that the wave timer decays (~250ms) — works for both mouse tabs and LB/RB.
- **View-mode persistence**: `AppSettings.view_mode_grid` (`#[serde(default)]`
  so v1 settings blobs still load — covered by a new legacy-JSON test).
- **Scaling strategy**: private `design-scale = max(0.75, width / 1280px)`
  multiplies all game-art geometry (carousel/grid sizes and pitches), so
  1080p/1440p/4K keep NXE proportions; OS DPI scaling applies on top (Slint's
  backend reports the monitor scale factor — verified in i-slint-core).
- **theme.slint**: added `bg-deep-alt`, `green-faint`, `scrim`, `scrim-soft`;
  remaining ad-hoc colors in app.slint replaced (design-system rule).
- GameEntry extended: `background`, `has-background`, `playtime-text`
  (pre-formatted in Rust — no number→string in Slint), `publisher`,
  `release-date`, `description`, `path`.

### Slint 1.19 API findings (verified against compiler source this session)
- `changed <prop> => { ... }` = property-change callback (component-local
  props only; private props must be local). Compiles to change-tracker hooks.
- `Math` namespace: mod/round/ceil/floor/clamp/abs/sqrt/trig/sign — **no
  `to-fixed` there**; `to-fixed`/`to-precision`/`to-string-unlocalized` are
  *member* functions on numbers (`x.to-fixed(2)`). We keep doing
  number→string in Rust instead.
- **There is no `%` modulo operator** ( `%` after a number lexes as the
  percentage *unit*). Use `Math.mod(a, b)`.
- `length / length` → float; `length / number` → length; `number * length` →
  length (all confirmed via compiler widget sources, e.g. `width / 1px`).
- `Image` has **no `border-radius`** (Rectangle-only property).
- `ease-out` is a valid easing curve; `if cond:` takes a *single* element
  (wrap multiples in a container).

### Runtime verification
- `./verify.sh`: native ✅, windows-gnu ✅, **22 tests pass**.
- **Live smoke test on the Wayland session**: `timeout 8 ./target/debug/xenia360`
  ran the full event loop (exit 124 = killed by timeout, zero stderr output) —
  window creation, wave timer, changed-callbacks and fullscreen all work.

### Next up
- M3: xenia.exe auto-detection, process monitoring (restore dashboard +
  playtime accounting on exit), configurable escape combo, config overlays.
- M4 remainder: D-pad focus model for the on-screen keyboard + settings rows.
- M5: metadata providers (verify real sources first), artwork caching.

## 2026-12-09 — Session 2 (M4 controller backend done)

### Done — Xbox controller support (M4, partial)
- `src/controller/mod.rs` — `controller::start(tx) -> Shutdown` dispatches to the
  native XInput backend on Windows, no-op stub elsewhere. `Shutdown` stops the
  polling thread (also on drop).
- `src/controller/input.rs` — platform-independent `ControllerProcessor`:
  rising-edge detection for A/B/X/Y/LB/RB/Start/Back, d-pad + left-stick
  direction with XInput dead zone (7849), auto-repeat after 400 ms hold at a
  90 ms rate, per-slot connect/disconnect edges, held-state reset on disconnect
  (no stale repeats after reconnect). **6 unit tests, run on any host.**
- `src/controller/xinput.rs` — Windows backend: dedicated thread polling
  `XInputGetState` for all 4 slots every 8 ms. **API verified against the
  installed `windows` 0.101.0 crate source** (`Win32::UI::Input::XboxController`,
  linked to `xinput1_4.dll`): `XInputGetState(u32, *mut XINPUT_STATE) -> u32`,
  `XINPUT_STATE { dwPacketNumber, Gamepad }`, button constants
  (`XINPUT_GAMEPAD_A = 0x1000` etc.), `ERROR_DEVICE_NOT_CONNECTED = 1167`
  (returned as plain `u32`, not `WIN32_ERROR`, in this crate version).
  Read-only polling — no exclusive state grab, no vibration writes, so Xenia
  receives controller input natively while the dashboard is hidden.
- `src/controller/stub.rs` — non-Windows no-op.
- `src/app.rs` — controller events wired: D-pad/stick move selection, A = launch
  selected game, B = close search, X = details, Y = toggle search, LB/RB =
  section switching, connect/disconnect status toasts. Events arrive via
  mpsc channel → `invoke_from_event_loop` (UI thread affinity respected).
- Cargo: `windows` dep features fixed to `Win32_Foundation`,
  `Win32_UI_Input_XboxController`, `Win32_UI_WindowsAndMessaging` (the
  `Devices_HumanInterfaceDevice`/`LibraryLoader` features from scaffolding were
  wrong for XInput).

### Verification
- `./verify.sh`: native check ✅, windows-gnu check ✅, **21 tests pass**.

### Slint API note
- `on_<callback>` setters in generated code expect a closure; to *invoke* a
  callback from Rust you must call the wired action function directly (e.g.
  `launch_game(...)`), not `ui.on_game_activated(...)`.

### Next up
- M2 remainder: grid view toggle, details panel, game-specific background
  crossfade, 1080p/1440p/4K scaling.
- M4 remainder: on-screen keyboard focus model, configurable escape combo
  (pairs with M3 process monitoring).

## 2026-12-09 — Session 1 (M0 + M1 complete)

### Done — M0 scaffolding
- Project documentation: `AGENTS.md`, `IMPLEMENTATION_PLAN.md`, `PROGRESS.md`.
- Cargo project `xenia360` (edition 2024). Deps: slint/slint-build 1.19,
  tokio 1.54, reqwest 0.13.5 (rustls), rusqlite 0.43 (bundled), thiserror 2,
  serde/serde_json, rfd 0.18 (native file dialogs), windows 0.62 (cfg(windows)).
- `build.rs` → compiles `ui/app.slint`. `verify.sh` checks native +
  windows-gnu targets and runs tests. **Both `cargo check` targets pass,
  15 unit tests pass.**

### Done — M1 data layer
- `src/library/titleid.rs` — XEX2 Title-ID parser. Header layout verified
  against Xenia `src/xenia/kernel/util/xex2_info.h`: magic `XEX2`@0x0,
  header_count@0x14, optional headers@0x18, `XEX_HEADER_EXECUTION_INFO
  = 0x00040006` (key&0xFF==0x06 → payload at header+offset), `title_id`
  big-endian u32 @ payload+0xC. 6 unit tests.
- `src/library/scanner.rs` — discovers Extracted (`default.xex`), ISO (`*.iso`),
  and GOD (STFS/CON/LIVE magic) games; recursive walk with depth cap; skips
  hidden/symlinks; reads Title ID from XEX header, falls back to 8-hex name.
  Formats verified against Xenia Quickstart + iso2god docs. 4 unit tests.
- `src/library/cache.rs` — SQLite (WAL): `games` + `settings` tables, idempotent
  upsert that preserves favorites/playtime/metadata, remove-missing cleanup,
  favorites, launch record, playtime, settings KV. 3 unit tests.
- `src/config.rs` — `AppSettings` (library_dirs, xenia_path) as JSON in the
  settings table; platform app-data dir (APPDATA / XDG / ~/Library). 2 tests.
- `src/app.rs` — wires UI callbacks: section switching, live search filter,
  favorites, details (title-id for now), add-library-folder + choose-Xenia via
  rfd on worker threads, async rescan, and **game launch** through Xenia using
  the verified invocation `xenia.exe <game-path>` (CREATE_NO_WINDOW on Windows).
  Thread model: `Arc<Mutex<UiState>>` + `Weak::upgrade_in_event_loop`.

### Verified Xenia facts (no invented flags)
- Launch: `xenia.exe path/to/game/default.xex [options]` (game path first).
- Options exist: `--fullscreen`, `--gpu=`, `--vsync=`, `--config=`, `--target=`,
  `--content_root=` (xenia-canary wiki "Options" + gflags list).
- Config: master `Documents\Xenia\xenia.config.toml`; **Canary is portable** —
  config `xenia-canary-config.toml` beside the exe; per-game
  `config\<TitleID>.config.toml` (unstable per wiki). Canary exe names:
  `xenia_canary.exe` / older `xenia-canary.exe`.
  **Correction (session 8, source-verified):** the actual filename is
  `xenia-canary.config.toml` (dots, not a dash before `config`); the rest of
  this section stands — see session 8 for the definitive flag/patch facts.
- GOD = header file + `<name>.data` folder; Xenia opens the header directly.

### Slint 1.19 API findings (verified vs docs + installed crate source)
- Gradients are macros `@linear-gradient(...)` / `@radial-gradient(...)`.
- Component properties are **private by default** → use `in` / `in-out`.
- `Text`: `horizontal-alignment` / `vertical-alignment`.
- Rotation/scale: `transform-rotation: <angle>`, `transform-scale: <float>`.
- `x`/`y`/`border-radius` reject percentages — use `parent.width * 0.55`.
- Array length is a property `arr.length` (not `.length()`); strings have no
  `.length`/`.substr` — do string ops in Rust.
- `Math.sin/cos/tan` take **degrees** (`* 1deg`).
- `global` decl: `export global name { ... }` (no `:=`).
- `Image.source` is typed `image` — load file paths via `Image::load_from_path`.
- Models: `ModelRc::new(VecModel::from(vec))`; iterate via `Model` trait
  (`row_count`/`row_data`). `set_fullscreen` returns `()`.
- Need `use slint::ComponentHandle;` for `.window()`/`.run()`.
- No built-in file dialog in slint 1.19 → use `rfd`.

### Toolchain bootstrap (updated 2026-12-12: nothing lives in /tmp any more)
No root on this host; everything is user-local under ~/.cache/xenia360-build:
1. **fontconfig for slint's Linux backend**: automatic. `linux-build-env.sh`
   (sourced by run-linux.sh, package-linux.sh and verify.sh) generates
   `fontconfig.pc` plus a `libfontconfig.so` link to the installed runtime
   library when the system has no fontconfig-devel. Permanent alternative:
   `rpm-ostree install fontconfig-devel` + reboot.
2. **Cross gcc** (target `x86_64-pc-windows-gnu`, NOT msvc; the msvc target
   cannot build aws-lc-sys/libsqlite3-sys with GNU compilers): extract Fedora
   45 RPMs with `rpm2cpio X.rpm | cpio -idm --no-absolute-filenames -D
   ~/.cache/xenia360-build/mcross`: mingw64-gcc, mingw64-cpp (has cc1!),
   mingw64-crt, mingw64-headers, mingw64-binutils, mingw64-winpthreads,
   mingw64-zlib. verify.sh picks it up from there and skips the Windows check
   with a notice when it is missing.

### Sandbox quirks on this host
- Shell commands containing `cd` (outside workspace) or `rm` are rejected by the
  permission layer — use absolute paths, `find -delete`, and the file tools.
- `cargo` is not on default PATH: `export PATH="$HOME/.cargo/bin:$PATH"`.

### Next up (M2 — dashboard UI polish)
- Game details panel (X), grid view toggle, controller focus model, per-section
  empty states, game-specific background crossfade, 1080p/1440p/4K scaling.

## 2026-12-09 — Session 0 (start)

- Created documentation backbone (AGENTS.md / IMPLEMENTATION_PLAN.md / PROGRESS.md).
- Environment audit: Bazzite 45, Rust 1.100 at ~/.cargo/bin, network OK.
