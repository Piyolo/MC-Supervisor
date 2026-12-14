//! Single-instance guard — the desktop app gets exactly one window.
//!
//! The first launch takes an exclusive OS file lock on
//! `<config home>/gui.lock` and holds it for the process lifetime. A second
//! launch finds the lock held, focuses the running window instead of opening
//! another one, and exits. The OS releases the lock when the process dies,
//! so a crash can never leave the app unlaunchable.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// Held for the whole GUI lifetime (binding lives in `main`); dropping it —
/// or killing the process — releases the lock.
pub struct SingleInstance {
    _lock: File,
}

/// The guard files live in the per-user config home (`%APPDATA%\
/// MC-Supervisor\`), not the workspace, so every launch of the app funnels
/// through one lock no matter which `supervisor.toml` it later picks up.
fn guard_dir() -> PathBuf {
    crate::config::appdata_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("MC-Supervisor")
}

/// Try to become the single running instance.
///
/// `Ok(Some(guard))` — this process is alone; hold the guard for the whole
/// GUI lifetime. `Ok(None)` — another instance already holds the lock.
/// `Err` — the guard could not be created at all.
pub fn try_acquire() -> io::Result<Option<SingleInstance>> {
    try_acquire_in(&guard_dir())
}

/// `try_acquire` against an explicit directory — the seam tests use so they
/// never touch the real `%APPDATA%`.
fn try_acquire_in(dir: &Path) -> io::Result<Option<SingleInstance>> {
    std::fs::create_dir_all(dir)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("gui.lock"))?;
    match fs2::FileExt::try_lock_exclusive(&lock) {
        Ok(()) => {
            // Ours: record which process holds it so a later launch can
            // find and focus our window.
            let _ = std::fs::write(dir.join("gui.pid"), std::process::id().to_string());
            Ok(Some(SingleInstance { _lock: lock }))
        }
        Err(e) if crate::process::lock_held_error(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Bring the running instance's window to the foreground. `false` when no
/// window was found even after a short grace period (e.g. the first instance
/// is still starting up), so the caller can tell the user instead of exiting
/// silently.
pub fn focus_running_window() -> bool {
    #[cfg(windows)]
    {
        // The lock (and pid file) are claimed before the first instance's
        // window exists, so a rapid second launch can land in that gap —
        // poll briefly instead of giving up on the first miss.
        for _ in 0..20 {
            if let Some(pid) = running_instance_pid(&guard_dir()) {
                if windows_focus(pid) {
                    return true;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        false
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The PID recorded by the lock holder, if it is some other process.
fn running_instance_pid(dir: &Path) -> Option<u32> {
    let pid = std::fs::read_to_string(dir.join("gui.pid"))
        .ok()?
        .trim()
        .parse::<u32>()
        .ok()?;
    (pid != std::process::id()).then_some(pid)
}

/// Find `pid`'s visible top-level window and raise it. Classic single-instance
/// handoff: the new launch has foreground rights (the user just clicked it),
/// so the OS honors the activation.
#[cfg(windows)]
fn windows_focus(pid: u32) -> bool {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
        ShowWindow, SW_RESTORE,
    };

    struct Target {
        pid: u32,
        found: bool,
    }

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let target = &mut *(lparam as *mut Target);
        let mut window_pid = 0;
        GetWindowThreadProcessId(hwnd, &mut window_pid);
        // eframe spawns hidden helper windows; only a visible main window is
        // worth raising.
        if window_pid != target.pid || IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
        target.found = true;
        0 // the first visible window of the process is enough
    }

    let mut target = Target { pid, found: false };
    unsafe {
        EnumWindows(Some(visit), &mut target as *mut Target as LPARAM);
    }
    target.found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_launch_is_refused_until_the_first_exits() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("nested");

        let first = try_acquire_in(&dir).unwrap();
        assert!(first.is_some(), "the first launch takes the guard");

        let second = try_acquire_in(&dir).unwrap();
        assert!(second.is_none(), "a second launch must be refused");

        // Dropping the guard — what `main` does on exit — frees it again.
        drop(first);
        assert!(
            try_acquire_in(&dir).unwrap().is_some(),
            "the lock must be released when the first instance exits"
        );
    }

    #[test]
    fn the_guard_records_its_pid_for_the_focus_handoff() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let _first = try_acquire_in(dir).unwrap();

        let recorded = std::fs::read_to_string(dir.join("gui.pid")).unwrap();
        assert_eq!(recorded.trim(), std::process::id().to_string());
    }

    #[test]
    fn a_missing_or_foreign_pid_file_yields_no_focus_target() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(running_instance_pid(tmp.path()), None);

        std::fs::write(tmp.path().join("gui.pid"), "not a pid").unwrap();
        assert_eq!(running_instance_pid(tmp.path()), None);

        // Our own PID is not a focus target — that's us.
        std::fs::write(tmp.path().join("gui.pid"), std::process::id().to_string()).unwrap();
        assert_eq!(running_instance_pid(tmp.path()), None);

        // Another process's PID is the handoff target.
        let foreign = std::process::id().wrapping_add(1);
        std::fs::write(tmp.path().join("gui.pid"), foreign.to_string()).unwrap();
        assert_eq!(running_instance_pid(tmp.path()), Some(foreign));
    }
}
