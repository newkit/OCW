//! The Windows side: the user's folders, the page, the running programs.
//! The only `unsafe` of the program: calls into user32, shell32, kernel32.
#![allow(unsafe_code)]

use std::ffi::OsString;
use std::io::Write;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Controls::{BST_CHECKED, CheckDlgButton, IsDlgButtonChecked};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_RoamingAppData, KF_FLAG_DONT_VERIFY,
    SHGetKnownFolderPath,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DialogBoxIndirectParamW, EndDialog, EnumWindows, GetDlgItem, GetWindowThreadProcessId, IDYES,
    IsWindowVisible, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_YESNO,
    MessageBoxW, PostMessageW, SetDlgItemTextW, WM_APP, WM_CLOSE, WM_COMMAND, WM_INITDIALOG,
};
use windows_sys::core::{BOOL, GUID};

use crate::args::{self, Mode};
use crate::data::{self, Folders, Found, Kind};
use crate::page::{self, ID_CANCEL, ID_KIND, ID_OK, ID_PLACES};
use crate::text::{self, Text};

/// The page was cancelled (the low byte of `ERROR_INSTALL_USEREXIT`, 1602).
const CANCELLED: u8 = 66;

pub fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let t = text::for_language(unsafe { GetUserDefaultUILanguage() });
    match args::parse(&args) {
        Ok(Mode::Page { product }) => uninstall(t, &product),
        Ok(Mode::Close { folder }) => {
            close(Path::new(&folder));
            ExitCode::SUCCESS
        }
        Ok(Mode::Delete { kinds, upgrading }) => delete(&kinds, &upgrading),
        Ok(Mode::List) => {
            let Some(f) = folders() else {
                return ExitCode::FAILURE;
            };
            for k in Kind::ALL {
                let d = data::find(&f, k);
                say(&format!(
                    "{}: {} files, {} bytes, {}",
                    k.name(),
                    d.files,
                    d.bytes,
                    data::places(&f, &d.paths)
                ));
            }
            ExitCode::SUCCESS
        }
        Err(e) if args.is_empty() => {
            say(&e);
            message(std::ptr::null_mut(), t, t.no_product, MB_ICONINFORMATION);
            ExitCode::FAILURE
        }
        Err(e) => {
            say(&e);
            ExitCode::FAILURE
        }
    }
}

/// To the caller's output, if it has one (a windowed program without a
/// console has none, which is no error).
fn say(s: &str) {
    let _ = writeln!(std::io::stdout(), "{s}");
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn known(id: &GUID) -> Option<PathBuf> {
    let mut p = std::ptr::null_mut();
    unsafe {
        let hr = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY as u32, std::ptr::null_mut(), &mut p);
        let out = (hr >= 0 && !p.is_null()).then(|| {
            let len = (0..).take_while(|i| *p.add(*i) != 0).count();
            PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(p, len)))
        });
        CoTaskMemFree(p.cast());
        out
    }
}

/// From the system, never from environment variables (anyone can set those).
fn folders() -> Option<Folders> {
    Some(Folders {
        home: known(&FOLDERID_Profile)?,
        roaming: known(&FOLDERID_RoamingAppData)?,
        local: known(&FOLDERID_LocalAppData)?,
    })
}

fn delete(kinds: &str, upgrading: &str) -> ExitCode {
    // The installer's condition says the same; said twice on purpose.
    if !upgrading.is_empty() {
        say("an upgrade: nothing deleted");
        return ExitCode::SUCCESS;
    }
    let kinds = match data::parse_kinds(kinds) {
        Ok(k) => k,
        Err(e) => {
            say(&e);
            return ExitCode::FAILURE;
        }
    };
    let Some(f) = folders() else {
        say("the user's folders are not known: nothing deleted");
        return ExitCode::FAILURE;
    };
    let r = data::delete(&f, &kinds);
    for p in &r.deleted {
        say(&format!("deleted {}", p.display()));
    }
    for x in &r.refused {
        say(&format!("kept: {x}"));
    }
    for (p, e) in &r.failed {
        say(&format!("not deleted: {}: {e}", p.display()));
    }
    if r.failed.is_empty() && r.refused.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn message(parent: HWND, t: &Text, s: &str, style: u32) -> i32 {
    unsafe { MessageBoxW(parent, wide(s).as_ptr(), wide(t.title).as_ptr(), style) }
}

/// The page's state: one page per process.
struct Page {
    text: &'static Text,
    folders: Folders,
}
static PAGE: OnceLock<Page> = OnceLock::new();
/// A kind's [`Found`] arrives from the thread that looks (wparam: the
/// kind's number, lparam: a boxed `Found`); after the last one [`WM_READY`].
const WM_FOUND: u32 = WM_APP + 1;
const WM_READY: u32 = WM_APP + 2;

fn uninstall(t: &'static Text, product: &str) -> ExitCode {
    let Some(folders) = folders() else {
        message(std::ptr::null_mut(), t, t.failed, MB_ICONERROR);
        return ExitCode::FAILURE;
    };
    let moved = data::moved_to(&folders);
    let template = page::template(t, moved.as_deref());
    let _ = PAGE.set(Page { text: t, folders });
    let answer = unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        DialogBoxIndirectParamW(
            GetModuleHandleW(std::ptr::null()),
            template.as_ptr().cast(),
            std::ptr::null_mut(),
            Some(page_proc),
            0,
        )
    };
    // 0 and -1: no dialog; 1: cancelled; else 2 + a bit per ticked kind.
    if answer < 2 {
        return ExitCode::from(CANCELLED);
    }
    let bits = answer - 2;
    let kinds: Vec<Kind> = Kind::ALL
        .into_iter()
        .enumerate()
        .filter(|(i, _)| bits & (1 << i) != 0)
        .map(|(_, k)| k)
        .collect();
    // Not waited for: this program lies in the folder that is removed.
    let started = std::process::Command::new(system_dir().join("msiexec.exe"))
        .arg("/x")
        .arg(product)
        .arg(format!("OCWDELETE={}", data::kinds_value(&kinds)))
        .arg("/qb+")
        .current_dir(system_dir())
        .spawn();
    match started {
        Ok(_) => ExitCode::SUCCESS,
        Err(_) => {
            message(std::ptr::null_mut(), t, t.failed, MB_ICONERROR);
            ExitCode::FAILURE
        }
    }
}

fn system_dir() -> PathBuf {
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    PathBuf::from(OsString::from_wide(&buf[..n.min(buf.len())]))
}

unsafe extern "system" fn page_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    let Some(page) = PAGE.get() else { return 0 };
    match msg {
        WM_INITDIALOG => {
            let window = h as usize;
            std::thread::spawn(move || {
                for (i, k) in Kind::ALL.into_iter().enumerate() {
                    let found = Box::new(data::find(&page.folders, k));
                    unsafe {
                        PostMessageW(window as HWND, WM_FOUND, i, Box::into_raw(found) as LPARAM)
                    };
                }
                unsafe { PostMessageW(window as HWND, WM_READY, 0, 0) };
            });
            1
        }
        WM_FOUND => {
            let found = unsafe { Box::from_raw(l as *mut Found) };
            show(h, page, w, &found);
            1
        }
        WM_READY => {
            unsafe { EnableWindow(GetDlgItem(h, i32::from(ID_OK)), 1) };
            1
        }
        WM_COMMAND => {
            match (w & 0xFFFF) as u16 {
                ID_OK => {
                    if let Some(bits) = chosen(h, page) {
                        unsafe { EndDialog(h, 2 + bits) };
                    }
                }
                ID_CANCEL => unsafe {
                    EndDialog(h, 1);
                },
                _ => return 0,
            }
            1
        }
        _ => 0,
    }
}

/// A kind's line once its data are known.
fn show(h: HWND, page: &Page, i: usize, found: &Found) {
    let (t, kind) = (page.text, Kind::ALL[i]);
    let there = found.files > 0;
    let what = if there {
        data::size(found.bytes, t.german)
    } else {
        t.nothing.to_string()
    };
    let mut places = if there {
        data::places(&page.folders, &found.paths)
    } else {
        String::new()
    };
    if let Some(r) = found.refused.first() {
        let (why, p) = match r {
            data::Refusal::Link(p) => (t.link, p),
            data::Refusal::Base(p) => (t.odd, p),
        };
        places = format!("{} {places}", why.replace("{}", &p.display().to_string()));
    }
    let (id, places_id) = (
        i32::from(ID_KIND) + i as i32,
        i32::from(ID_PLACES) + i as i32,
    );
    unsafe {
        SetDlgItemTextW(
            h,
            id,
            wide(&format!("{} \u{2013} {what}", t.kind(kind))).as_ptr(),
        );
        SetDlgItemTextW(h, places_id, wide(&places).as_ptr());
        EnableWindow(GetDlgItem(h, id), i32::from(there));
        if there && kind.default_on() {
            CheckDlgButton(h, id, BST_CHECKED);
        }
    }
}

/// The ticked kinds as bits; `None`: back to the page. More than the
/// default is asked about once more, with *No* as the answer of Enter.
fn chosen(h: HWND, page: &Page) -> Option<isize> {
    let ticked: Vec<usize> = (0..Kind::ALL.len())
        .filter(|i| unsafe { IsDlgButtonChecked(h, i32::from(ID_KIND) + *i as i32) } == BST_CHECKED)
        .collect();
    if ticked.iter().any(|i| !Kind::ALL[*i].default_on()) {
        let list: Vec<_> = ticked
            .iter()
            .map(|i| format!("\u{2022} {}", page.text.plain(Kind::ALL[*i])))
            .collect();
        let s = page.text.confirm.replace("{}", &list.join("\n"));
        if message(h, page.text, &s, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) != IDYES {
            return None;
        }
    }
    Some(ticked.iter().fold(0, |b, i| b | (1 << i)))
}

/// The programs the installer puts into its folder.
const PROGRAMS: [&str; 6] = [
    "ocw-desktop.exe",
    "ocw-studio.exe",
    "ocw-server.exe",
    "world-builder.exe",
    "livekit-server.exe",
    "ocw-uninstall.exe",
];

/// Whether `exe` is one of ours in `folder` (Windows' case rules).
fn ours(folder: &Path, exe: &Path) -> bool {
    let low = |p: &Path| {
        p.components()
            .collect::<PathBuf>()
            .to_string_lossy()
            .to_lowercase()
    };
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else {
        return false;
    };
    low(dir) == low(folder) && PROGRAMS.contains(&name.to_string_lossy().to_lowercase().as_str())
}

/// Process ids of our programs running from `folder`, not this one.
fn running(folder: &Path) -> Vec<u32> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut e);
        while more != 0 {
            let pid = e.th32ProcessID;
            if pid != std::process::id() && image(pid).is_some_and(|p| ours(folder, &p)) {
                out.push(pid);
            }
            more = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

fn image(pid: u32) -> Option<PathBuf> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 32_768];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(p);
        (ok != 0).then(|| PathBuf::from(OsString::from_wide(&buf[..n as usize])))
    }
}

unsafe extern "system" fn collect(h: HWND, l: LPARAM) -> BOOL {
    let list = unsafe { &mut *(l as *mut Vec<(HWND, u32)>) };
    let mut pid = 0;
    unsafe {
        if IsWindowVisible(h) != 0 {
            GetWindowThreadProcessId(h, &mut pid);
            list.push((h, pid));
        }
    }
    1
}

/// Closes our programs in `folder`: those with a window are asked to close
/// (the game saves the ride) and get 20 s; the others – a first process
/// that waits for its restarted game, the voice server of a hosted ride –
/// end by themselves then and get 3 s; what is left is ended.
fn close(folder: &Path) {
    let started = Instant::now();
    let mut windows: Vec<(HWND, u32)> = Vec::new();
    unsafe { EnumWindows(Some(collect), &raw mut windows as LPARAM) };
    let mut asked = false;
    for pid in running(folder) {
        for (h, _) in windows.iter().filter(|(_, p)| *p == pid) {
            unsafe { PostMessageW(*h, WM_CLOSE, 0, 0) };
            asked = true;
        }
    }
    let wait = Duration::from_secs(if asked { 23 } else { 3 });
    while !running(folder).is_empty() && started.elapsed() < wait {
        std::thread::sleep(Duration::from_millis(200));
    }
    for pid in running(folder) {
        unsafe {
            let p = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
            if p.is_null() {
                say(&format!("process {pid} cannot be ended"));
                continue;
            }
            TerminateProcess(p, 1);
            let gone = WaitForSingleObject(p, 5000) == WAIT_OBJECT_0;
            CloseHandle(p);
            say(&format!("process {pid} ended: {gone}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_programs_in_the_folder_are_closed() {
        let f = Path::new(r"C:\Users\ada\Programs\Open Cycling World\.");
        for (exe, is) in [
            (
                r"C:\Users\ada\Programs\Open Cycling World\ocw-desktop.exe",
                true,
            ),
            (
                r"c:\users\ADA\programs\open cycling world\OCW-Server.exe",
                true,
            ),
            (
                r"C:\Users\ada\Programs\Open Cycling World\notepad.exe",
                false,
            ),
            (
                r"C:\Users\ada\Programs\Open Cycling World\x\ocw-desktop.exe",
                false,
            ),
            (r"D:\portable\ocw-desktop.exe", false),
        ] {
            assert_eq!(ours(f, Path::new(exe)), is, "{exe}");
        }
    }

    /// The real folders of this account pass the check.
    #[test]
    fn the_systems_folders_are_known() {
        let f = folders().unwrap();
        for p in [&f.home, &f.roaming, &f.local] {
            assert!(data::check_base(p).is_ok(), "{}", p.display());
        }
    }
}
