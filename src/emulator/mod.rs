//! Xenia Canary integration.
//!
//! - `detect` — auto-detection of the Xenia Canary executable in common
//!   user locations (Canary is portable: no registry entries, no installer).
//! - `download` — fetch + install the latest official Canary build when
//!   detection finds nothing (GitHub releases; verified asset layout).
//! - `config` — per-game launch overrides (CLI-flag based, never writes into
//!   Xenia's directory).
//! - `content` — title updates and DLC: reads package headers, installs
//!   read-only packages where Xenia looks for them, lists and removes them.
//! - `saves` — save-game backups per title, taken when a game closes, with
//!   restore (which backs up the current saves first).
//! - `patches` — per-game patch files: lists every `[[patch]]` option, toggles
//!   one option at a time, and downloads files from the Canary patch catalog.
//! - `close_gracefully` — request that the emulator close its window.

pub mod config;
pub mod xenia_options;
pub mod achievements;
pub mod gamerpic;
pub mod archive;
pub mod content;
pub mod patches;
pub mod saves;
pub mod detect;
pub mod download;
pub mod bundled;
pub mod nexus;
pub mod profile;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{close_gracefully, restore_dashboard};

/// Deliver a graceful close request (WM_CLOSE) to the main window of the
/// process with `pid`. Returns `true` if the request was delivered.
#[cfg(windows)]
pub fn close_gracefully(pid: u32) -> bool {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
    };
    use windows::core::BOOL;

    struct FindState {
        pid: u32,
        hwnd: HWND,
    }

    // SAFETY: the callback only touches the FindState passed via lparam,
    // which outlives the EnumWindows call (stack-allocated here).
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: lparam is the address of the caller's FindState (see above).
        let state = unsafe { &mut *(lparam.0 as *mut FindState) };
        let mut window_pid: u32 = 0;
        // SAFETY: hwnd is a valid window handle supplied by EnumWindows.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut window_pid)) };
        if window_pid == state.pid && unsafe { IsWindowVisible(hwnd).as_bool() } {
            state.hwnd = hwnd;
            return BOOL(0); // stop enumerating
        }
        BOOL(1) // keep going
    }

    let mut state = FindState {
        pid,
        hwnd: HWND(std::ptr::null_mut()),
    };
    // EnumWindows returns zero when the callback stops after finding a match.
    let _ = unsafe {
        EnumWindows(
            Some(enum_cb),
            LPARAM(std::ptr::addr_of_mut!(state) as isize),
        )
    };
    if state.hwnd.0.is_null() {
        return false;
    }
    // SAFETY: hwnd belongs to the target process; WM_CLOSE is a standard
    // request message any window may receive.
    unsafe { PostMessageW(Some(state.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok() }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn close_gracefully(_pid: u32) -> bool {
    false
}
