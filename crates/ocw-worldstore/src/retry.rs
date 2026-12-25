//! When a failed download is tried again (spec 4.7.1 *Failure and retry*):
//! one policy for the files over HTTP (`crate::http`) and the far view's
//! tiles ([`crate::farview`]). Pure: the caller has the clock.

use std::time::Duration;

/// The pauses after the 1st, 2nd … failure (s); the last one repeats.
pub const BACKOFF_S: [u64; 6] = [2, 4, 8, 16, 32, 60];

/// Tries per file before it is given up, where a file is given up at all.
pub const TRIES: u32 = 5;

/// The pause after the `failures`-th failure in a row (1, 2, …).
pub fn pause(failures: u32) -> Duration {
    let i = (failures.max(1) as usize - 1).min(BACKOFF_S.len() - 1);
    Duration::from_secs(BACKOFF_S[i])
}

/// Whether an HTTP status is final: the file is not there, asking again
/// does not help.
pub fn is_final(status: u16) -> bool {
    matches!(status, 404 | 410)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pauses_grow_to_a_minute_and_a_missing_file_is_final() {
        let s: Vec<u64> = (0..=8).map(|n| pause(n).as_secs()).collect();
        assert_eq!(s, [2, 2, 4, 8, 16, 32, 60, 60, 60]);
        assert!(is_final(404) && is_final(410));
        assert!(!is_final(500) && !is_final(503) && !is_final(429));
    }
}
