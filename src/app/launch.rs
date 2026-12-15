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
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{app_data_dir, backups_root, content_root_for, emulator, game_command, prepare_settings, watch_xenia_log};
use crate::config::AppSettings;
use crate::controller::{self, ControllerEvent};
use crate::library::cache::{Cache, GameRow};
use crate::steam::LAUNCH_FLAG;

/// The game named by `--launch <path>` in `args`, if the flag is there.
/// `Some(None)` is the flag without a game.
pub fn requested(args: &[String]) -> Option<Option<&str>> {
    let at = args.iter().position(|a| a == LAUNCH_FLAG)?;
    Some(args.get(at + 1).map(String::as_str).filter(|a| !a.starts_with("--")))
}

/// How long Xenia gets to close after each request before the next, firmer one.
const CLOSE_GRACE: Duration = Duration::from_secs(6);

/// Start the controller and close the game when the exit combo (LB + RB + X
/// by default) is held, as the dashboard does. Dropping the result stops it.
fn listen_for_exit_combo(combo: &str, pid: u32, ended: Arc<AtomicBool>) -> Option<controller::Shutdown> {
    // XENIA360_NO_CONTROLLER=1 leaves controllers alone, as in the dashboard.
    if std::env::var_os("XENIA360_NO_CONTROLLER").is_some_and(|v| v == "1") {
        return None;
    }
    let mask = Arc::new(AtomicU16::new(controller::combo_mask(combo).unwrap_or(0)));
    let (tx, rx) = std::sync::mpsc::channel();
    let shutdown = controller::start(tx, mask);
    std::thread::spawn(move || {
        let closing = AtomicBool::new(false);
        while let Ok(event) = rx.recv() {
            if event == ControllerEvent::Combo && !closing.swap(true, Ordering::Relaxed) {
                let ended = Arc::clone(&ended);
                std::thread::spawn(move || close_game(pid, &ended, emulator::close_gracefully, CLOSE_GRACE));
            }
        }
    });
    Some(shutdown)
}

/// Ask Xenia to close its window. Without a dashboard nobody can "close it
/// manually", and a window manager may not carry the request (gamescope), so
/// if it is still running after `grace` it is asked to end, then ended.
fn close_game(pid: u32, ended: &AtomicBool, graceful: impl Fn(u32) -> bool, grace: Duration) {
    if !graceful(pid) {
        eprintln!("xenia360: could not ask Xenia's window to close");
    }
    if wait_for(ended, grace) {
        return;
    }
    eprintln!("xenia360: Xenia is still running; asking it to end");
    end_process(pid, false);
    if wait_for(ended, grace) {
        return;
    }
    eprintln!("xenia360: ending Xenia");
    end_process(pid, true);
}

/// Wait up to `limit` for `ended`; true once it is set.
fn wait_for(ended: &AtomicBool, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    while Instant::now() < until {
        if ended.load(Ordering::Relaxed) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    ended.load(Ordering::Relaxed)
}

/// SIGTERM (or SIGKILL when `force`); on Windows `taskkill`.
fn end_process(pid: u32, force: bool) {
    let mut cmd;
    if cfg!(windows) {
        cmd = std::process::Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T"]);
        if force {
            cmd.arg("/F");
        }
    } else {
        cmd = std::process::Command::new("kill");
        cmd.args([if force { "-KILL" } else { "-TERM" }, &pid.to_string()]);
    }
    if let Err(e) = cmd.stdout(Stdio::null()).stderr(Stdio::null()).status() {
        eprintln!("xenia360: could not end process {pid}: {e}");
    }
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
    // No dashboard is up to hear the exit combo, so listen for it here.
    let ended = Arc::new(AtomicBool::new(false));
    let _controller = listen_for_exit_combo(&settings.exit_combo, child.id(), Arc::clone(&ended));

    if let Err(e) = cache.record_launch(row.id, super::now_unix()) {
        eprintln!("xenia360: could not record game launch: {e}");
    }
    let status = child.wait();
    ended.store(true, Ordering::Relaxed);
    let status = status.map_err(|e| format!("could not wait for Xenia: {e}"))?;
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

    #[cfg(unix)]
    fn running(script: &str) -> std::process::Child {
        std::process::Command::new("sh").args(["-c", script]).spawn().unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_game_that_ignores_the_window_request_is_ended() {
        use std::os::unix::process::ExitStatusExt;
        // The window request is never delivered (as under gamescope).
        let mut child = running("sleep 30");
        let ended = Arc::new(AtomicBool::new(false));
        let waiter = {
            let ended = Arc::clone(&ended);
            let pid = child.id();
            std::thread::spawn(move || close_game(pid, &ended, |_| false, Duration::from_millis(200)))
        };
        let started = Instant::now();
        let status = child.wait().unwrap();
        ended.store(true, Ordering::Relaxed);
        waiter.join().unwrap();
        assert_eq!(status.signal(), Some(15), "ended by SIGTERM");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn a_game_that_closes_by_itself_is_left_alone() {
        let ended = AtomicBool::new(false);
        let mut child = running("sleep 0.2");
        let pid = child.id();
        std::thread::scope(|scope| {
            scope.spawn(|| close_game(pid, &ended, |_| true, Duration::from_secs(3)));
            let status = child.wait().unwrap();
            ended.store(true, Ordering::Relaxed);
            assert!(status.success(), "not signalled: {status:?}");
        });
    }
}
