//! The rule of `build.rs`: when a Git LFS pointer instead of a model file
//! fails the build (spec 14 Phase 15, Q2).

#[path = "../build_rule.rs"]
mod rule;

use rule::require_models;

#[test]
fn release_fails_debug_warns() {
    assert!(require_models(Some("release"), None));
    assert!(!require_models(Some("debug"), None));
    assert!(!require_models(None, None));
}

#[test]
fn the_variable_overrides_the_profile() {
    assert!(require_models(Some("debug"), Some("1")));
    assert!(require_models(Some("debug"), Some("true")));
    assert!(!require_models(Some("release"), Some("0")));
    assert!(!require_models(Some("release"), Some("false")));
    assert!(require_models(Some("release"), Some("")));
}
