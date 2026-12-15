//! Settings › Update Xenia360, the daily check that offers a new version,
//! and the hand-over to that version (see `crate::selfupdate`).

use super::*;
use crate::selfupdate::{self, Release};

/// Where the update stands, for the Settings row.
#[derive(Debug, Clone, Default)]
pub(super) enum SelfUpdate {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    /// Downloading, then starting the new version.
    Installing,
}

/// The automatic check runs at most this often.
const CHECK_EVERY_SECS: i64 = 24 * 60 * 60;
/// The new version must still be running after this long for the update to
/// count; if it closes sooner the previous version is put back.
const START_GRACE: Duration = Duration::from_secs(4);
/// The new version waits this long before it deletes the previous one, so a
/// crash right after starting can still be rolled back.
const KEEP_OLD_FOR: Duration = Duration::from_secs(10);
/// The command-line flag the previous version starts the new one with.
const UPDATED_FROM: &str = "--updated-from";

fn row_text(update: &SelfUpdate) -> String {
    let here = selfupdate::label(selfupdate::current());
    match update {
        SelfUpdate::Idle => format!("{here} · Check for updates"),
        SelfUpdate::Checking => "Checking…".into(),
        SelfUpdate::UpToDate => format!("{here} · Up to date"),
        SelfUpdate::Available(rel) => format!("{} available · Install", selfupdate::label(rel.version)),
        SelfUpdate::Installing => "Installing…".into(),
    }
}

fn show(ui: &AppWindow, update: &SelfUpdate) {
    ui.set_self_update(row_text(update).into());
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// At startup: fill in the row, finish an update that just happened, and
/// schedule the daily check.
pub(super) fn startup(ui: &AppWindow, state: &Shared) {
    show(ui, &SelfUpdate::Idle);

    let args: Vec<String> = std::env::args().collect();
    if let Some(from) = args.iter().position(|a| a == UPDATED_FROM).and_then(|i| args.get(i + 1)) {
        ui.set_status_message(
            format!("Xenia360 updated from {from} to {}", selfupdate::label(selfupdate::current())).into(),
        );
    }
    // The previous version of an update, or one left by an interrupted one.
    if let Ok(exe) = selfupdate::program_path() {
        if selfupdate::old_path(&exe).exists() {
            std::thread::spawn(move || {
                std::thread::sleep(KEEP_OLD_FOR);
                // On Windows the previous version's file stays locked until
                // its process has closed.
                for _ in 0..120 {
                    if selfupdate::remove_old(&exe) || !selfupdate::old_path(&exe).exists() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                eprintln!("xenia360: could not remove {}", selfupdate::old_path(&exe).display());
            });
        }
    }

    // Development builds don't offer releases over themselves.
    if cfg!(debug_assertions) {
        return;
    }
    let checked = state.lock().unwrap().settings.update_checked_at;
    let since = now() - checked;
    if (0..CHECK_EVERY_SECS).contains(&since) {
        return;
    }
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    // After the boot animation, off the startup path.
    slint::Timer::single_shot(Duration::from_secs(8), move || {
        if let Some(ui) = weak.upgrade() {
            check(&ui, &state, false);
        }
    });
}

/// Settings › Update Xenia360 (A).
pub(super) fn activate(ui: &AppWindow, state: &Shared) {
    let update = state.lock().unwrap().self_update.clone();
    match update {
        SelfUpdate::Idle | SelfUpdate::UpToDate => check(ui, state, true),
        SelfUpdate::Available(rel) => prompt(ui, state, rel),
        SelfUpdate::Checking | SelfUpdate::Installing => {}
    }
}

/// Look for a newer release. A check the player asked for always answers;
/// the daily one only speaks up when there is an update.
fn check(ui: &AppWindow, state: &Shared, manual: bool) {
    let rt = {
        let mut st = state.lock().unwrap();
        if matches!(st.self_update, SelfUpdate::Checking | SelfUpdate::Installing) {
            return;
        }
        st.self_update = SelfUpdate::Checking;
        st.rt.clone()
    };
    show(ui, &SelfUpdate::Checking);
    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let found = emulator::download::download_client().and_then(|client| selfupdate::latest(&client));
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let mut st = state.lock().unwrap();
            st.settings.update_checked_at = now();
            if let Err(e) = st.settings.save(&st.cache) {
                eprintln!("xenia360: could not save settings: {e}");
            }
            let (update, message) = match found {
                Ok(rel) if rel.is_newer() => (SelfUpdate::Available(rel), None),
                Ok(_) => (SelfUpdate::UpToDate, manual.then(|| "Xenia360 is up to date".to_string())),
                Err(e) => {
                    eprintln!("xenia360: update check failed: {e}");
                    (SelfUpdate::Idle, manual.then(|| format!("Could not check for updates: {e}")))
                }
            };
            st.self_update = update.clone();
            let free = st.running.is_none();
            drop(st);
            show(&ui, &update);
            if let Some(message) = message {
                ui.set_status_message(message.into());
            }
            if let SelfUpdate::Available(rel) = update {
                if manual || (free && !ui.get_exit_open() && !ui.get_boot_active()) {
                    prompt(&ui, &state, rel);
                } else {
                    ui.set_status_message(
                        format!("Xenia360 {} is available in Settings", selfupdate::label(rel.version)).into(),
                    );
                }
            }
        });
    });
}

/// Ask whether to install `rel` now.
fn prompt(ui: &AppWindow, state: &Shared, rel: Release) {
    let here = selfupdate::label(selfupdate::current());
    let title = format!("Update Xenia360 to {}?", selfupdate::label(rel.version));
    let notes = selfupdate::notes_summary(&rel.notes);
    let detail = if notes.is_empty() {
        format!("You have {here}. Xenia360 restarts with the new version; your games and settings stay.")
    } else {
        format!("You have {here}. {notes}")
    };
    ask_confirm(ui, state, title, detail, Confirm::UpdateXenia360(rel));
    ui.set_exit_yes_label("Update".into());
    ui.set_exit_no_label("Later".into());
}

/// "Update": download and verify `rel`, swap it in, start it, and close
/// this version once the new one is up. Runs only with no game open.
pub(super) fn install(ui: &AppWindow, state: &Shared, rel: Release) {
    let exe = match selfupdate::program_path() {
        Ok(exe) => exe,
        Err(e) => {
            ui.set_status_message(e.into());
            return;
        }
    };
    let rt = {
        let mut st = state.lock().unwrap();
        if matches!(st.self_update, SelfUpdate::Installing) {
            return;
        }
        st.self_update = SelfUpdate::Installing;
        st.rt.clone()
    };
    let version = selfupdate::label(rel.version);
    ui.set_self_update("Downloading…".into());
    ui.set_status_message(format!("Downloading Xenia360 {version}…").into());

    let weak = ui.as_weak();
    let state = Arc::clone(state);
    rt.spawn_blocking(move || {
        let outcome = (|| -> Result<(), String> {
            let client = emulator::download::download_client()?;
            let mut last = -1.0f64;
            let progress = weak.clone();
            selfupdate::install(&client, &rel, &exe, &mut |frac| {
                if frac - last >= 0.01 {
                    last = frac;
                    let pct = (frac * 100.0).round();
                    let _ = progress.upgrade_in_event_loop(move |ui| {
                        ui.set_self_update(format!("Downloading {pct}%").into());
                    });
                }
            })?;
            let starting = version.clone();
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_self_update(format!("Starting {starting}…").into());
            });
            start_new_version(&exe)
        })();
        let _ = weak.upgrade_in_event_loop(move |ui| match outcome {
            Ok(()) => {
                let _ = slint::quit_event_loop();
            }
            Err(e) => {
                eprintln!("xenia360: update failed: {e}");
                let update = SelfUpdate::Available(rel);
                show(&ui, &update);
                state.lock().unwrap().self_update = update;
                ui.set_status_message(format!("Update failed: {e}").into());
            }
        });
    });
}

/// Start the program now at `exe` (the new version) and make sure it stays
/// up; if it doesn't, put this version back.
fn start_new_version(exe: &Path) -> Result<(), String> {
    let here = selfupdate::label(selfupdate::current());
    let mut child = match std::process::Command::new(exe)
        .arg(UPDATED_FROM)
        .arg(&here)
        // The AppImage's AppRun keeps an inherited APPDIR, which would be the old mount.
        .env_remove("APPDIR")
        .spawn() {
        Ok(child) => child,
        Err(e) => {
            let _ = selfupdate::roll_back(exe);
            return Err(format!("the new version did not start: {e}"));
        }
    };
    let started = Instant::now();
    while started.elapsed() < START_GRACE {
        match child.try_wait() {
            Ok(Some(status)) => {
                return match selfupdate::roll_back(exe) {
                    Ok(()) => Err(format!("the new version closed right away ({status}); kept {here}")),
                    Err(e) => Err(format!("the new version closed right away ({status}) and {here} could not be restored: {e}")),
                };
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            // Can't tell: it was started, so let it take over.
            Err(_) => break,
        }
    }
    Ok(())
}
