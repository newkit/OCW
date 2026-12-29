//! `ocw-uninstall`: the part of the Windows installer that Windows
//! Installer has no way for (spec 11.7).
//!
//! *Settings > Apps > Uninstall* starts an MSI's removal without any page
//! of the package. So the installer writes its own entry there, and that
//! starts this program: a page with a checkbox per kind of the rider's data
//! ([`data`]), then `msiexec /x` with the choice in the property
//! `OCWDELETE`. The package runs its own embedded copy of this program
//!
//! - `--close FOLDER` before files are replaced or removed: closes the
//!   programs running from the install folder, windows first, so a ride is
//!   saved;
//! - `--delete KINDS --upgrading CODE` at the end of an uninstall, as the
//!   user: the page's choice, or the default (the downloaded worlds) for a
//!   silent one.
//!
//! `--list` prints what there is. Everything but the Windows calls is plain
//! Rust and tested on every system.

// No console window beside the page and the installer's progress.
#![cfg_attr(windows, windows_subsystem = "windows")]
// Other systems build it for the tests only.
#![cfg_attr(not(windows), allow(dead_code))]

mod args;
mod data;
mod page;
mod text;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    win::main()
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("ocw-uninstall is part of the Windows installer");
    std::process::ExitCode::FAILURE
}
