// Xenia360 — native Xbox 360 dashboard frontend for Xenia Canary.
// Entry point: create the Tokio runtime, then bootstrap the Slint UI.
//
// Threading model (AGENTS.md rule 6): background work — library scans,
// metadata fetches, native dialogs, and the game-process wait — runs on the
// Tokio runtime below; the Slint event loop (main thread) stays free. The
// controller polling/dispatch threads are real-time input pumps and stay on
// dedicated OS threads (see src/controller).

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

slint::include_modules!();

mod app;
mod cli;
mod config;
mod controller;
mod emulator;
mod library;
mod sound;
mod steam;

fn main() {
    // Command-line tools (e.g. --dump-image for the Patch Studio) exit here.
    if let Some(code) = cli::run_from_args() {
        std::process::exit(code);
    }

    // Multi-threaded runtime for all background work. Held for the lifetime
    // of the app; `app::run` blocks in the Slint event loop until the window
    // closes.
    let runtime = tokio::runtime::Runtime::new()
        .expect("failed to create Tokio runtime for background work");
    let rt = runtime.handle().clone();

    let ui = AppWindow::new().expect("failed to create Xenia360 window");
    app::run(ui, rt);

    // Window closed: shut the runtime down *without* waiting for in-flight
    // blocking tasks (a metadata fetch in progress must not delay exit —
    // process termination reclaims everything).
    runtime.shutdown_background();
}
