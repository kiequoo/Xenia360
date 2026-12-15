<p align="center">
  <img src="ui/assets/logo.svg" alt="Xenia360" width="420">
</p>

<p align="center">
  <b>An Xbox 360-style console dashboard for the Xenia emulator.</b><br>
  Browse your games like it's 2008, launch them in Xenia Canary or Xenia Edge, and do it all with a controller.
</p>

<p align="center">
  <a href="https://github.com/xenia-360/Xenia360/releases/latest"><b>Download</b></a> ·
  <a href="https://xenia-360.github.io">Website</a> ·
  <a href="https://github.com/xenia-360/xenia360-patches">Xenia360 Patches</a> ·
  <a href="https://buymeacoffee.com/jayross">Support the project ☕</a>
</p>

<p align="center">
  <img src="https://xenia-360.github.io/screenshots/home.webp" alt="The Xenia360 home screen" width="900">
</p>

## What it is

Xenia360 is a fullscreen frontend for [Xenia Canary](https://github.com/xenia-canary/xenia-canary)
and [Xenia Edge](https://github.com/has207/xenia-edge). It brings back the feel of the Xbox 360 NXE
dashboard: big cover carousels, animated waves, sliding sections, a guide menu and console sounds.
It is written in Rust with [Slint](https://slint.dev), so it starts instantly and runs on very little
CPU and memory.

Xenia360 does not include any games, firmware or Microsoft software. You bring your own games; the
emulator is downloaded from its official release page when you ask for it.

## Features

**The dashboard**
- Home, My Games, Favorites, Recently Played and Settings, switched with LB / RB.
- Cover carousel with depth and animated selection, or a grid view.
- Each game's own background art fades in as you browse.
- Search with an on-screen keyboard, sorting, favorites and playtime tracking.
- Interface sounds and a choice of gamer pictures.
- Scales cleanly from 1080p to 1440p and 4K.

**Your library**
- Finds games in the folders you choose: ISO, XISO, XEX folders, Games on Demand / XBLA packages
  (STFS / SVOD) and ZArchive (`.zar`).
- Identifies games by their Title ID and fetches covers, backgrounds, descriptions, release dates,
  developers, publishers, genres and compatibility ratings.
- Reads achievements and the game icon straight from the game files, even before you play.
- Everything is cached locally in SQLite, so browsing works offline.

**Xenia integration**
- Installs and updates Xenia Canary and Xenia Edge for you, or uses a copy you already have.
- Pick the emulator per game: Default, Canary or Edge.
- Global and per-game emulator settings, including resolution scale, without touching your own
  Xenia config files.
- Game patches from the Xenia Canary patch collection **and** the
  [Xenia360 patch catalog](https://github.com/xenia-360/xenia360-patches), enabled per game from the
  game page.
- Title updates, offline gamer profiles, an achievements viewer, and save / profile backups.
- Hides itself while you play and comes back when the game closes, with the same game selected.
- A controller combo (LB + RB + X by default) closes the game and returns to the dashboard.

**Made for the couch**
- Every screen works with an Xbox controller: A select, B back, X details, Y search, LB / RB
  sections, START view, plus dead zones and auto-repeat.
- Native XInput on Windows; evdev with hot-plug on Linux. Keyboard and mouse work everywhere.
- Adds itself to Steam as a non-Steam game, with artwork, for Steam Deck-style setups.
- Adds any game to Steam as its own shortcut (the "Add to Steam" button on its game page, or Back on a controller), with its cover
  and background as artwork, so Steam's per-game settings (performance profile, controller layout,
  plugins such as Vela) apply to that game. It works while Steam is running when Steam's remote
  debugging is on (SteamOS and Armada OS have it; elsewhere Xenia360 offers to turn it on), and
  edits Steam's shortcut file when Steam is closed. The shortcut starts `xenia360 --launch <game>`,
  which runs that game with no dashboard, so Steam follows the game itself. The exit combo (LB + RB + X by default) closes it there too, and ends Xenia if its window ignores the request.

## Screenshots

| | |
|---|---|
| ![My Games carousel](https://xenia-360.github.io/screenshots/games.webp) | ![Grid view](https://xenia-360.github.io/screenshots/grid.webp) |
| ![Game page](https://xenia-360.github.io/screenshots/details.webp) | ![Achievements](https://xenia-360.github.io/screenshots/achievements.webp) |
| ![Patches](https://xenia-360.github.io/screenshots/patches.webp) | ![Xenia settings](https://xenia-360.github.io/screenshots/xsettings.webp) |
| ![The guide](https://xenia-360.github.io/screenshots/guide.webp) | ![Gamer pictures](https://xenia-360.github.io/screenshots/gamerpic.webp) |

## arm64 build (this fork)

This fork adds `Xenia360-arm64.AppImage` for arm64 Linux handhelds, tested on an AYN Odin 3
running Armada OS. Get it from [this fork's releases](https://github.com/kiequoo/Xenia360/releases).

It works like upstream, but the emulator is [Xenia Nexus](https://github.com/kiequoo/Xenia-Nexus)
(AGPL-3.0; Xenia parts BSD-3-Clause), the arm64 build of Xenia Edge. On first start the dashboard
downloads the latest Nexus release and checks its sha256, and it tells you when a newer one is out
(Settings > **Update Xenia Edge**). The dashboard updates itself from this fork's releases
(Settings > **Update Xenia360**; run the AppImage from its own file, not unpacked).
Changes from upstream Xenia360:

- Xenia Edge is Xenia Nexus, and there is no Canary. Settings Nexus doesn't have are hidden.
- Files and folders can be browsed with the controller.
- XBLA packages named `.xex` are listed.
- The dashboard isn't scaled twice on a small, dense screen.

HD art from TheGamesDB is disabled in this build. To start one game straight from Steam, add it
from its game page (Game settings › Steam), or run `Xenia360-arm64.AppImage --launch <game path>`.

**Updating from upstream:** `git fetch upstream && git merge upstream/main`. Don't use GitHub's
"Sync fork" button.

## Download and install

Get the latest version from the [Releases page](https://github.com/xenia-360/Xenia360/releases/latest).

**Linux (x86_64)**: download `xenia360-<version>-linux-x86_64.tar.gz`, unpack it and run
`./install.sh`. Xenia360 then appears in your application menu. You can also run `./xenia360`
straight from the folder. Tested on KDE Plasma (Wayland) and Bazzite.

**Windows 10 / 11 (x64), preview**: download `xenia360-<version>-windows-x86_64.zip`, unpack it
anywhere and run `xenia360.exe`. The Windows build is new and has not been through a full test pass
yet, so please [report anything that misbehaves](https://github.com/xenia-360/Xenia360/issues).

On first start, open **Settings** to add your game folders and install Xenia Canary or Edge.

Your library, artwork cache and settings are stored in `~/.local/share/xenia360` (Linux) or
`%APPDATA%\Xenia360` (Windows). Xenia's own settings and saves are left where Xenia keeps them.

## Building from source

You need a stable Rust toolchain (edition 2024).

```sh
git clone https://github.com/xenia-360/Xenia360
cd Xenia360
cargo build --release          # binary at target/release/xenia360
```

On Linux you also need the Fontconfig, FreeType and ALSA development files (on Fedora:
`fontconfig-devel freetype-devel alsa-lib-devel`). The helper scripts set up a build without them
on immutable systems such as Bazzite:

- `./run-linux.sh`: build and run
- `./package-linux.sh [--install]`: release bundle in `dist/`, optionally installed for your user
- `./package-windows.sh`: cross-build the Windows zip from Linux with MinGW
- `./verify.sh`: checks and tests for Linux and Windows

HD covers and backgrounds from [TheGamesDB](https://thegamesdb.net) need an API key. Set
`XENIA360_TGDB_KEY` when building (or when running) to use yours. Without one, Xenia360 uses the
Xbox Marketplace artwork.

## Support the project

Xenia360 is free and open source. If it brought your Xbox 360 collection back to life and you'd
like to say thanks, you can [buy me a coffee](https://buymeacoffee.com/jayross). ☕

## Credits

- [Xenia](https://xenia.jp), [Xenia Canary](https://github.com/xenia-canary/xenia-canary) and
  [Xenia Edge](https://github.com/has207/xenia-edge): the emulators Xenia360 launches.
- [xenia-canary/game-patches](https://github.com/xenia-canary/game-patches): the community patch
  collection.
- [x360db](https://github.com/xenia-manager/x360db) and xenia-manager's compatibility data,
  [XboxUnity](http://xboxunity.net) for title updates, and [TheGamesDB](https://thegamesdb.net).
- [Slint](https://slint.dev) for the UI toolkit, and Open Sans (Apache 2.0) for the typeface.

## License

Xenia360 is free software under the [GNU General Public License v3.0 or later](LICENSE).

Xenia360 is a fan project. It is not affiliated with or endorsed by Microsoft or the Xenia
project. Xbox and Xbox 360 are trademarks of Microsoft Corporation.
