//! The fake issuer as a process for the browser tests (spec 14 Phase 4,
//! 4Q: `scripts/test-workshop-web.py` signs in to it from headless
//! Chromium): prints its issuer URL on the first line, then serves on the
//! loopback interface until stdin closes or the process is killed.
//!
//! `cargo run -p ocw-test-issuer --example serve`

fn main() -> std::io::Result<()> {
    let issuer = ocw_test_issuer::TestIssuer::start()?;
    println!("{}", issuer.issuer);
    // Until the test closes our stdin (or kills us).
    let mut sink = String::new();
    while std::io::stdin().read_line(&mut sink)? > 0 {
        sink.clear();
    }
    Ok(())
}
