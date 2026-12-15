//! `xenia360 --launch <game>`: start one game with no dashboard.
//!
//! This is what a per-game Steam shortcut runs. Steam follows the process it
//! started, so it must be the one that stays up for the whole play session,
//! and when it ends Steam sees the game close. The command, emulator choice,
//! options, playtime and module hashes are the dashboard's own
//! ([`super::game_command`], `on_game_exit`'s bookkeeping), so a game starts
//! the same way from either place.

use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::{app_data_dir, backups_root, content_root_for, emulator, game_command, prepare_settings, watch_xenia_log};
use crate::config::AppSettings;
use crate::library::cache::{Cache, GameRow};
use crate::steam::LAUNCH_FLAG;

/// The game named by `--launch <path>` in `args`, if the flag is there.
/// `Some(None)` is the flag without a game.
pub fn requested(args: &[String]) -> Option<Option<&str>> {
    let at = args.iter().position(|a| a == LAUNCH_FLAG)?;
    Some(args.get(at + 1).map(String::as_str).filter(|a| !a.starts_with("--")))
}

/// The library row for the game at `path`.
fn find_game(rows: Vec<GameRow>, path: &str) -> Result<GameRow, String> {
    rows.into_iter()
        .find(|row| Path::new(&row.path) == Path::new(path))
        .ok_or_else(|| format!("{path} isn't in the library. Add its folder in Xenia360 and scan first"))
}

/// Run the game and wait for it. Returns the process exit code: Xenia's own,
/// or non-zero with a reason on stderr when it could not be started.
pub fn run(game: &str) -> i32 {
    match launch(game) {
        Ok(code) => code,
        Err(reason) => {
            eprintln!("xenia360: {reason}");
            2
        }
    }
}

fn launch(game: &str) -> Result<i32, String> {
    launch_in(&app_data_dir(), game)
}

fn launch_in(data_dir: &Path, game: &str) -> Result<i32, String> {
    let db_path = data_dir.join("xenia360.db");
    let cache = Cache::open(&db_path).map_err(|e| format!("failed to open database {}: {e}", db_path.display()))?;
    let settings = prepare_settings(&cache, AppSettings::load(&cache), data_dir);

    let rows = cache.list_games().map_err(|e| format!("could not read the library: {e}"))?;
    let row = find_game(rows, game)?;

    let (mut cmd, _xenia, build) = game_command(&row, &settings)?;
    // Xenia's log is read for the module hashes the patches match against.
    cmd.stdout(Stdio::piped());
    let started_at = Instant::now();
    let mut child = cmd.spawn().map_err(|e| format!("failed to start Xenia: {e}"))?;
    let module_hashes = Arc::new(Mutex::new(Vec::new()));
    let reader = child.stdout.take().and_then(|stdout| watch_xenia_log(stdout, Arc::clone(&module_hashes)));

    if let Err(e) = cache.record_launch(row.id, super::now_unix()) {
        eprintln!("xenia360: could not record game launch: {e}");
    }
    let status = child.wait().map_err(|e| format!("could not wait for Xenia: {e}"))?;
    if let Some(reader) = reader {
        let _ = reader.join();
    }

    let elapsed = i64::try_from(started_at.elapsed().as_secs()).unwrap_or(i64::MAX);
    if let Err(e) = cache.add_playtime(row.id, elapsed) {
        eprintln!("xenia360: playtime update failed: {e}");
    }
    let hashes = std::mem::take(&mut *module_hashes.lock().unwrap());
    if !hashes.is_empty()
        && let Err(e) = cache.set_module_hashes(row.id, &hashes)
    {
        eprintln!("xenia360: could not record the game's module hashes: {e}");
    }
    // Saves are backed up as after a game closed from the dashboard.
    if let Some(title_id) = row.title_id.as_deref().filter(|t| t.len() == 8)
        && let Ok(root) = content_root_for(&settings, build)
        && let Err(e) = emulator::saves::backup(&root, &backups_root(), &title_id.to_ascii_uppercase(), emulator::saves::now())
    {
        eprintln!("xenia360: save backup failed: {e}");
    }
    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn finds_the_game_after_the_flag() {
        assert_eq!(requested(&args(&["xenia360"])), None);
        assert_eq!(requested(&args(&["xenia360", "--launch", "/g/halo.iso"])), Some(Some("/g/halo.iso")));
        assert_eq!(requested(&args(&["xenia360", "--updated-from", "0.1.3", "--launch", "/g/a b.iso"])), Some(Some("/g/a b.iso")));
        assert_eq!(requested(&args(&["xenia360", "--launch"])), Some(None));
        assert_eq!(requested(&args(&["xenia360", "--launch", "--other"])), Some(None));
    }

    #[test]
    fn a_game_outside_the_library_is_refused_with_the_reason() {
        let cache = Cache::open_in_memory().unwrap();
        let reason = find_game(cache.list_games().unwrap(), "/g/halo.iso").unwrap_err();
        assert_eq!(reason, "/g/halo.iso isn't in the library. Add its folder in Xenia360 and scan first");
    }

    #[cfg(unix)]
    #[test]
    fn a_game_runs_headless_and_its_playtime_and_hashes_are_kept() {
        use crate::emulator::download::Build;
        use crate::library::scanner::{FoundGame, GameFormat};
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        // A stand-in for Xenia: logs a module hash, takes a moment, exits 3.
        let xenia = dir.path().join("xenia_edge");
        std::fs::write(&xenia, "#!/bin/sh\necho 'Module Hash: BDB97753374D520A'\nsleep 1\nexit 3\n").unwrap();
        std::fs::set_permissions(&xenia, std::fs::Permissions::from_mode(0o755)).unwrap();
        let game = dir.path().join("halo.iso");
        std::fs::write(&game, b"x").unwrap();

        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let cache = Cache::open(&data.join("xenia360.db")).unwrap();
        cache
            .upsert_discovered(&[FoundGame { launch_path: game.clone(), format: GameFormat::Iso, title_id: None, name_hint: "Halo".into() }])
            .unwrap();
        let mut settings = AppSettings::default();
        settings.active_build = Build::Edge;
        settings.set_build(Build::Edge, xenia, crate::config::InstalledBuild::default());
        settings.save(&cache).unwrap();
        drop(cache);

        let code = launch_in(&data, &game.to_string_lossy()).unwrap();
        assert_eq!(code, 3, "Steam sees Xenia's own exit code");

        let cache = Cache::open(&data.join("xenia360.db")).unwrap();
        let row = cache.list_games().unwrap().remove(0);
        assert!(row.playtime_seconds >= 1, "the session is counted: {}", row.playtime_seconds);
        assert!(row.last_played_at.is_some());
        assert_eq!(row.module_hashes, [0xBDB9_7753_374D_520A]);

        let other = launch_in(&data, "/nowhere.iso").unwrap_err();
        assert!(other.contains("isn't in the library"));
    }
}
