//! The plain headless game server (`ocw-server`, spec 6.1): a LAN
//! session, self-hosting and the multiplayer test (spec 11.4.1). Its
//! options and game loop are [`ocw_server::cli`]; the hosted public server
//! (status page, sign-in, hearts credits) is built on the same library in a
//! separate private repository.

/// jemalloc on Linux (spec 11.5 *Memory*): a world load decodes the whole
/// package and frees most of it again; glibc's malloc kept those hundreds
/// of MB (and more in the loading thread's own arena at a world switch),
/// so a 1 GB server ran out of memory. jemalloc returns freed pages
/// to the OS within seconds (its background thread, the workspace's
/// `background_threads` feature, also for arenas that went idle), and keeps
/// its memory out of transparent huge pages (`thp:never`, built in through
/// `.cargo/config.toml`).
#[cfg(target_os = "linux")]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

use clap::Parser as _;

fn main() {
    ocw_server::cli::init_tracing();
    let args = ocw_server::cli::Args::parse();
    ocw_server::cli::run(&args, ocw_server::cli::Extras::default());
}

#[cfg(test)]
mod tests {

    /// The server gives freed memory back to the OS (spec 11.5 *Memory*:
    /// glibc's malloc kept a world load's freed hundreds of MB, and the
    /// 1 GB server ran out of memory at a world switch). Freed small
    /// blocks with a few live ones among them – what a world load leaves –
    /// are returned within jemalloc's decay time; glibc keeps them all.
    #[cfg(target_os = "linux")]
    #[test]
    fn freed_memory_goes_back_to_the_os() {
        use std::thread;
        use std::time::{Duration, Instant};
        fn rss_kb() -> u64 {
            std::fs::read_to_string("/proc/self/status")
                .unwrap()
                .lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
                .unwrap()
        }
        let before = rss_kb();
        // 256 MB in 4 KB blocks, one in 64 kept.
        let mut blocks: Vec<Vec<u8>> = (0..65_536).map(|i| vec![i as u8; 4096]).collect();
        let full = rss_kb();
        assert!(full > before + 200_000, "{before} → {full} kB");
        let kept: Vec<Vec<u8>> = blocks.iter_mut().step_by(64).map(std::mem::take).collect();
        drop(blocks);
        let deadline = Instant::now() + Duration::from_secs(40);
        let mut now = rss_kb();
        while now > before + 60_000 && Instant::now() < deadline {
            // jemalloc's background thread purges; allocations past the
            // thread cache (as the game loop makes) would drive it too.
            for _ in 0..20 {
                std::hint::black_box(vec![1u8; 64 * 1024]);
            }
            thread::sleep(Duration::from_millis(50));
            now = rss_kb();
        }
        assert!(
            now <= before + 60_000,
            "{before} kB at the start, {full} kB full, {now} kB after freeing all but {} blocks",
            kept.len()
        );
    }
}
