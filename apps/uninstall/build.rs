//! On Windows (MSVC): links the logo's icon and the version info into
//! `ocw-uninstall.exe` (`ocw-winres`, spec 11.3); nothing on other targets.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    ocw_winres::embed("Open Cycling World uninstall");
    // The manifest: today's look of the controls, no elevation of its own
    // (msiexec asks for it where an installation for all users needs it).
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os == "windows" && env == "msvc" {
        for arg in [
            "/MANIFEST:EMBED",
            "/MANIFESTUAC:level='asInvoker' uiAccess='false'",
            "/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' \
             version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' \
             language='*'",
        ] {
            println!("cargo:rustc-link-arg-bins={arg}");
        }
    }
}
