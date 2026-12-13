//! The decision of `build.rs` whether a Git LFS pointer in place of a model
//! file fails the build; shared with `tests/build_rule.rs` (it is `#[path]`
//! included by both, so the rule is tested as it runs).

/// True when the build must fail on LFS pointer files: `OCW_REQUIRE_MODELS`
/// = `1` / `true` forces it, `0` / `false` forces the warning only, unset
/// follows the profile (release builds fail).
#[allow(dead_code)]
pub fn require_models(profile: Option<&str>, require: Option<&str>) -> bool {
    match require.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "true") => true,
        Some("0" | "false") => false,
        _ => profile == Some("release"),
    }
}
