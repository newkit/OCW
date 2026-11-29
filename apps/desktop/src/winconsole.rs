//! Windows: the console (spec 3.2 *Launch and restart*).
//!
//! `ocw-desktop.exe` is a console program (no `windows_subsystem =
//! "windows"`): started from a terminal (cmd, PowerShell, Windows
//! Terminal) it stays attached to it – the shell waits until the app quits,
//! the log goes to the terminal, Ctrl+C reaches the app. A GUI-subsystem
//! program would detach at once (the shell returns its prompt and the log
//! is lost), so that is not used.
//!
//! Started from Explorer, a shortcut or the Start menu, Windows makes a new
//! console window just for the app. [`hide_own_console`] closes it at the
//! start: when this process is the only one on its console (a terminal or a
//! script's console also holds the shell), it detaches from it, and the log
//! goes to `%LOCALAPPDATA%\OCW\Logs\ocw-desktop.log` instead (see
//! `logfile`). A restart then starts the new process without a console
//! window too (`restart`). Nothing happens on other systems.
//!
//! The workspace forbids unsafe code; this module alone calls two kernel32
//! functions (as `ocw-devices`' libusb0 link does for its DLL).

use std::sync::atomic::{AtomicBool, Ordering};

/// Whether the app detached from a console of its own.
static DETACHED: AtomicBool = AtomicBool::new(false);
/// Whether the log should go to a file (the detached console was the log's
/// destination; a redirected stderr stays).
static LOG_TO_FILE: AtomicBool = AtomicBool::new(false);

/// Whether this process runs without a console (detached from its own).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn detached() -> bool {
    DETACHED.load(Ordering::SeqCst)
}

/// Whether the log goes to the log file instead of stderr.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn log_to_file() -> bool {
    LOG_TO_FILE.load(Ordering::SeqCst)
}

/// What to do with the console, from the number of processes on it and
/// whether stderr is that console: `(detach, log to a file)`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn decide(processes_on_console: u32, stderr_is_console: bool) -> (bool, bool) {
    match processes_on_console {
        // No console at all (started without one): nothing to close, stderr
        // stays (it may be redirected to a file).
        0 => (true, false),
        // The console was made for this process alone (Explorer).
        1 => (true, stderr_is_console),
        // A terminal, a script or the kiosk shares it: keep it.
        _ => (false, false),
    }
}

/// Closes the console window Windows made for a start from Explorer (see
/// the module docs). Call first thing in `main`.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn hide_own_console() {
    use std::io::IsTerminal;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn FreeConsole() -> i32;
    }
    let mut ids = [0u32; 4];
    // SAFETY: `ids` has room for `ids.len()` process ids; the call writes at
    // most that many and returns the total count.
    let n = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) };
    let (detach, to_file) = decide(n, std::io::stderr().is_terminal());
    if n == 1 && detach {
        // SAFETY: no arguments; it only detaches this process from its
        // console (the standard handles redirected to files stay valid).
        unsafe { FreeConsole() };
    }
    DETACHED.store(detach, Ordering::SeqCst);
    LOG_TO_FILE.store(to_file, Ordering::SeqCst);
}

#[cfg(not(windows))]
pub fn hide_own_console() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_keeps_its_console_and_explorer_loses_its_window() {
        // From cmd / PowerShell / the kiosk: the shell shares the console.
        assert_eq!(decide(2, true), (false, false));
        assert_eq!(decide(3, false), (false, false));
        // From Explorer: the console is the app's own; the log to a file.
        assert_eq!(decide(1, true), (true, true));
        // Its own console but stderr redirected: the file it goes to stays.
        assert_eq!(decide(1, false), (true, false));
        // No console at all.
        assert_eq!(decide(0, false), (true, false));
    }
}
